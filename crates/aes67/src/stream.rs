//! One outgoing stream: its RTP socket, and a thread announcing it on SAP.

use crate::{ptp::{Clock, ClockState}, rtp, sdp::{self, Description, RefClock}};
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// What to send, where.
#[derive(Clone, Debug)]
pub struct StreamConfig {
    /// The name mixers list it under.
    pub name: String,
    /// The interface's address: the SDP's origin, and where multicast leaves.
    pub source: Ipv4Addr,
    /// The stream's address (an AES67 multicast group, or a unicast host).
    pub dest: SocketAddrV4,
    pub channels: u16,
    pub frames_per_packet: usize,
    /// The interface's MAC, naming the clock when it runs free.
    pub mac: [u8; 6],
    /// Where SAP goes ([`sdp::SAP_ADDR`]); `None` announces nothing.
    pub sap: Option<SocketAddrV4>,
    pub sap_interval: Duration,
}

/// An open stream.  Dropping it withdraws the announcement.
pub struct Stream {
    sock: UdpSocket,
    dest: SocketAddrV4,
    seq: u16,
    ssrc: u32,
    buf: Vec<u8>,
    stop: Arc<AtomicBool>,
    sap: Option<std::thread::JoinHandle<()>>,
}

impl Stream {
    /// Open the RTP socket and start announcing the stream.
    pub fn open(cfg: StreamConfig, clock: Clock) -> io::Result<Stream> {
        let sock = socket(cfg.source)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let seed = mix(now.as_nanos() as u64 ^ (u64::from(u32::from(cfg.source)) << 16) ^ u64::from(cfg.dest.port()));
        let stop = Arc::new(AtomicBool::new(false));
        let dest = cfg.dest;
        let sap = match cfg.sap {
            Some(to) => {
                let s = socket(cfg.source)?;
                let st = Arc::clone(&stop);
                // NTP-style session id (seconds), unique enough per start.
                let session = now.as_secs() + 2_208_988_800;
                Some(std::thread::Builder::new().name("aes67-sap".into())
                    .spawn(move || announce(s, to, cfg, clock, session, &st))?)
            }
            None => None,
        };
        Ok(Stream { sock, dest, seq: seed as u16, ssrc: (seed >> 32) as u32, buf: Vec::with_capacity(1500), stop, sap })
    }

    /// Send one packet: `samples` interleaved, the first frame at media
    /// time `ts` (the network's time in samples, mod 2³²).
    pub fn send(&mut self, ts: u32, samples: &[f32]) -> io::Result<()> {
        rtp::packet(&mut self.buf, self.seq, ts, self.ssrc, samples);
        self.seq = self.seq.wrapping_add(1);
        self.sock.send_to(&self.buf, self.dest).map(|_| ())
    }

    pub fn ssrc(&self) -> u32 { self.ssrc }

    /// Where the packets go now.
    pub fn dest(&self) -> SocketAddrV4 { self.dest }

    /// Send the packets somewhere else from the next one (a mixer that
    /// asked for the stream).  The SAP announcement keeps the first one.
    pub fn set_dest(&mut self, dest: SocketAddrV4) { self.dest = dest; }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.sap.take() { let _ = t.join(); }
    }
}

fn mix(mut x: u64) -> u64 {
    x ^= x >> 33; x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33; x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^ (x >> 33)
}

fn socket(source: Ipv4Addr) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let raw = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    raw.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)).into())?;
    if !source.is_unspecified() { raw.set_multicast_if_v4(&source).ok(); }
    raw.set_multicast_ttl_v4(32).ok();
    raw.set_multicast_loop_v4(true).ok();   // a receiver on this host hears it too
    raw.set_tos(34 << 2).ok();              // DSCP AF41, AES67's media class
    Ok(raw.into())
}

/// Announce every `sap_interval`, and at once when the clock changes
/// (a grandmaster found or lost); withdraw on the way out.
fn announce(s: UdpSocket, to: SocketAddrV4, cfg: StreamConfig, clock: Clock, session: u64, stop: &AtomicBool) {
    let mut version = 1u64;
    let mut desc = describe(&cfg, clock.state(), session, version);
    let mut next = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        let d = describe(&cfg, clock.state(), session, version);
        if d.clock != desc.clock {
            version += 1;
            desc = describe(&cfg, clock.state(), session, version);
            next = Instant::now();
        }
        if Instant::now() >= next {
            if let Err(e) = s.send_to(&sdp::sap(cfg.source, &desc.sdp(), false), to) {
                log::debug!("aes67: SAP send failed: {e}");
            }
            next = Instant::now() + cfg.sap_interval;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = s.send_to(&sdp::sap(cfg.source, &desc.sdp(), true), to);
}

/// The description for the clock's state now.
pub fn describe(cfg: &StreamConfig, state: ClockState, session_id: u64, version: u64) -> Description {
    let clock = match state.grandmaster() {
        Some((grandmaster, domain)) => RefClock::Ptp { grandmaster, domain },
        None => RefClock::Local { mac: cfg.mac },
    };
    Description {
        name: cfg.name.clone(), session_id, version, source: cfg.source, dest: cfg.dest,
        channels: cfg.channels, frames_per_packet: cfg.frames_per_packet, clock,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream on loopback: packets arrive in order with the timestamps
    /// given, and SAP announces it by name, then withdraws it on drop.
    #[test]
    fn sends_packets_and_announces_itself() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sap = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        sap.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let port = |s: &UdpSocket| match s.local_addr().unwrap() { SocketAddr::V4(a) => a, _ => unreachable!() };
        let cfg = StreamConfig {
            name: "OpenDeck loop".into(), source: Ipv4Addr::LOCALHOST, dest: port(&rx),
            channels: 2, frames_per_packet: 48, mac: [2, 0, 0, 0, 0, 1],
            sap: Some(port(&sap)), sap_interval: Duration::from_secs(30),
        };
        let mut st = Stream::open(cfg, Clock::free()).unwrap();
        let mut buf = [0u8; 2048];
        let (n, _) = sap.recv_from(&mut buf).unwrap();
        let (del, text) = sdp::parse_sap(&buf[..n]).unwrap();
        assert!(!del);
        assert!(text.contains("s=OpenDeck loop\r\n"), "{text}");
        assert!(text.contains("a=ts-refclk:localmac=02-00-00-00-00-01"), "{text}");

        let frames = vec![0.25f32; 96];
        let mut seqs = Vec::new();
        for i in 0..5u32 {
            st.send(1000 + 48 * i, &frames).unwrap();
            let (n, _) = rx.recv_from(&mut buf).unwrap();
            let p = rtp::parse(&buf[..n]).unwrap();
            assert_eq!(p.ts, 1000 + 48 * i);
            assert_eq!(p.ssrc, st.ssrc());
            assert_eq!(p.payload.len(), 96 * 3);
            assert!(rtp::samples(p.payload).iter().all(|&s| (s - 0.25).abs() < 1e-6));
            seqs.push(p.seq);
        }
        assert!(seqs.windows(2).all(|w| w[1] == w[0].wrapping_add(1)), "{seqs:?}");
        drop(st);
        let (n, _) = sap.recv_from(&mut buf).unwrap();
        assert!(sdp::parse_sap(&buf[..n]).unwrap().0, "withdrawn on drop");
    }
}
