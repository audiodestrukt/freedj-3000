//! The network instead of a sound card: the deck as an AES67 stream, for a
//! networked mixer (or anything that takes AES67: Dante in AES67 mode,
//! PipeWire, Ravenna).
//!
//! `OPENDECK_OUT=aes67` picks it.  The deck runs at 48 kHz stereo and
//! sends 1 ms packets of L24, timestamped in the network's PTP time (the
//! mixer is normally the grandmaster), so the deck runs at the mixer's
//! clock rate: no rate conversion on either side.  With no grandmaster the
//! host's own clock paces it, which PipeWire and GStreamer accept.
//!
//! | variable | default | |
//! |---|---|---|
//! | `OPENDECK_AES67_IF` | the first LAN interface | interface name or IPv4 address |
//! | `OPENDECK_AES67_DEST` | `239.69.<c>.<d>:5004` | group (or unicast host) and port; c.d from the interface address |
//! | `OPENDECK_AES67_NAME` | `OpenDeck <host>` | the name the mixer lists |
//! | `OPENDECK_PTP` | on | `off`: never follow a grandmaster |
//! | `OPENDECK_PTP_DOMAIN` | 0 | |
//!
//! A multi-layer deck (`--deck-b` … `--deck-d`) sends one stream per layer,
//! named `<name> A` … `<name> D`, each to its own group: layer i to the
//! group's last number + i (`239.69.c.d`, `239.69.c.d+1`, …).  The layers
//! share one PTP follower.

use crate::audio::try_realtime;
use crate::audio_out::{AudioOut, Format, RenderSource, Running};
use anyhow::{Context, Result};
use opendeck_aes67::{sdp, Clock, ClockState, PtpConfig, Stream, StreamConfig, FRAMES_PER_PACKET, SAMPLE_RATE};
use std::{
    net::{Ipv4Addr, SocketAddrV4},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

/// The AES67 output.
pub struct Aes67Out {
    pub stream: StreamConfig,
    /// `None`: the host's clock only.
    pub ptp: Option<PtpConfig>,
}

/// A timeline this far from where the packets are (a grandmaster found,
/// or a step) starts the packets again from the network's time: 20 ms.
const RESYNC_FRAMES: i128 = 960;
/// How long to wait for a grandmaster before sending on the host's clock.
const LOCK_WAIT: Duration = Duration::from_secs(2);

impl AudioOut for Aes67Out {
    fn format(&self) -> Format { Format { sample_rate: SAMPLE_RATE, channels: self.stream.channels as usize } }

    fn start(self: Box<Self>, src: RenderSource) -> Result<Running> {
        let clock = match self.ptp.clone() {
            Some(p) => shared_clock(p),
            None => Clock::free(),
        };
        let wait = self.ptp.is_some();
        let cfg = self.stream;
        log::info!("aes67: \"{}\" to {} from {}", cfg.name, cfg.dest, cfg.source);
        let mut stream = Stream::open(cfg.clone(), clock.clone()).context("aes67: can't open the stream")?;
        let stop = Arc::new(AtomicBool::new(false));
        let sd = Arc::clone(&stop);
        let ch = cfg.channels as usize;
        let fpp = cfg.frames_per_packet;
        let mut fill = src.render();
        std::thread::Builder::new().name("audio-aes67".into()).spawn(move || {
            try_realtime("aes67 output", 30);
            if wait {
                let t = Instant::now();
                while t.elapsed() < LOCK_WAIT && !matches!(clock.state(), ClockState::Locked { .. }) {
                    if sd.load(Ordering::Relaxed) { return; }
                    std::thread::sleep(Duration::from_millis(20));
                }
                match clock.state() {
                    ClockState::Locked { grandmaster, .. } => log::info!("aes67: on PTP grandmaster {grandmaster:02x?}"),
                    _ => log::info!("aes67: no PTP grandmaster yet; on the host's clock"),
                }
            }
            let frames = |ns: i128| ns * SAMPLE_RATE as i128 / 1_000_000_000;
            let mut buf = vec![0f32; fpp * ch];
            let mut next = frames(clock.now_ns());
            while !sd.load(Ordering::Relaxed) {
                let now = frames(clock.now_ns());
                if (now - next).abs() > RESYNC_FRAMES {
                    log::info!("aes67: media clock moved {:+.1} ms; restarting the timestamps",
                               (now - next) as f64 / 48.0);
                    next = now;
                }
                // Everything due: one packet a millisecond, a few at once
                // after a late wake-up.
                while next <= now {
                    fill.fill(&mut buf);
                    if let Err(e) = stream.send(next as u32, &buf) { log::debug!("aes67: send: {e}"); }
                    next += fpp as i128;
                }
                let us = ((next - now) * 1_000_000 / SAMPLE_RATE as i128).clamp(100, 2_000) as u64;
                std::thread::sleep(Duration::from_micros(us));
            }
        }).context("failed to spawn the aes67 thread")?;
        Ok(Running::stop_on_drop(stop))
    }
}

/// One PTP follower per process, whatever number of streams it sends: the
/// layers of a multi-layer deck all run on it.
fn shared_clock(p: PtpConfig) -> Clock {
    static SHARED: std::sync::Mutex<Option<Clock>> = std::sync::Mutex::new(None);
    let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| Clock::follow(p).unwrap_or_else(|e| {
        log::warn!("aes67: can't listen for PTP ({e}); sending on the host's clock. \
                    On Linux ports 319/320 need net.ipv4.ip_unprivileged_port_start <= 319");
        Clock::free()
    })).clone()
}

/// `OPENDECK_OUT=aes67`: the output from the environment.  `layer`: which
/// layer of a multi-layer deck this is (its own stream), None for a deck on
/// its own.
pub fn from_env(layer: Option<u8>) -> Option<Result<Box<dyn AudioOut>>> {
    if !std::env::var("OPENDECK_OUT").is_ok_and(|v| v.eq_ignore_ascii_case("aes67")) { return None; }
    Some(build_from_env(layer).map(|o| Box::new(o) as Box<dyn AudioOut>))
}

/// Layer `layer`'s stream: its group (the last number + the layer) and its
/// name (the letter after it).  A deck on its own keeps both as given.
/// Sent to one host instead of a group (`OPENDECK_AES67_DEST=<mixer>:5004`),
/// the layers keep the host and step the port by 2: 5004, 5006, ... where
/// Overdeck's `net_input` listens for players 1, 2, ...  (The last number + 1
/// would be another machine: a TrimUI mixing an R36's two decks got deck A
/// only, deck B's stream going to the address after it.)
pub fn for_layer(dest: SocketAddrV4, name: &str, layer: Option<u8>) -> (SocketAddrV4, String) {
    let Some(i) = layer else { return (dest, name.to_string()) };
    let named = format!("{name} {}", (b'A' + i) as char);
    if !dest.ip().is_multicast() {
        return (SocketAddrV4::new(*dest.ip(), dest.port().wrapping_add(2 * u16::from(i))), named);
    }
    let o = dest.ip().octets();
    let ip = Ipv4Addr::new(o[0], o[1], o[2], o[3].wrapping_add(i));
    (SocketAddrV4::new(ip, dest.port()), named)
}

fn build_from_env(layer: Option<u8>) -> Result<Aes67Out> {
    let want = std::env::var("OPENDECK_AES67_IF").ok().filter(|s| !s.is_empty());
    let (iface, ip) = pick_iface(want.as_deref())?;
    let dest = match std::env::var("OPENDECK_AES67_DEST").ok().filter(|s| !s.is_empty()) {
        Some(d) => parse_dest(&d)?,
        None => default_dest(ip),
    };
    let name = std::env::var("OPENDECK_AES67_NAME").ok().filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("OpenDeck {}", opendeck_net::host_label()));
    let (dest, name) = for_layer(dest, &name, layer);
    let mac = opendeck_net::mac(&iface).unwrap_or_else(|| { let o = ip.octets(); [0x02, 0, o[0], o[1], o[2], o[3]] });
    let ptp_on = !std::env::var("OPENDECK_PTP").is_ok_and(|v| v == "0" || v.eq_ignore_ascii_case("off"));
    let ptp = ptp_on.then(|| {
        let mut p = PtpConfig::on(ip, mac);
        if let Some(d) = std::env::var("OPENDECK_PTP_DOMAIN").ok().and_then(|d| d.parse().ok()) { p.domain = d; }
        p
    });
    Ok(Aes67Out {
        stream: StreamConfig {
            name, source: ip, dest, channels: 2, frames_per_packet: FRAMES_PER_PACKET, mac,
            sap: Some(sdp::SAP_ADDR), sap_interval: Duration::from_secs(5),
        },
        ptp,
    })
}

/// The default group: 239.69.c.d from the interface's a.b.c.d, so two
/// decks on one network never share one.
pub fn default_dest(ip: Ipv4Addr) -> SocketAddrV4 {
    let o = ip.octets();
    SocketAddrV4::new(Ipv4Addr::new(239, 69, o[2], o[3]), 5004)
}

/// `ip` or `ip:port` (5004 when left out).
pub fn parse_dest(s: &str) -> Result<SocketAddrV4> {
    if let Ok(a) = s.parse::<SocketAddrV4>() { return Ok(a); }
    let ip: Ipv4Addr = s.parse().with_context(|| format!("OPENDECK_AES67_DEST {s:?}: not an address"))?;
    Ok(SocketAddrV4::new(ip, 5004))
}

/// The interface to send on: the one named (by name or address), else the
/// first that looks like the LAN (not loopback, a container bridge or a VPN).
fn pick_iface(want: Option<&str>) -> Result<(String, Ipv4Addr)> {
    let all = opendeck_net::interfaces();
    if let Some(w) = want {
        return all.iter().find(|i| i.name == w || i.ip.to_string() == w)
            .map(|i| (i.name.clone(), i.ip))
            .with_context(|| format!("OPENDECK_AES67_IF {w:?}: no such interface"));
    }
    let virt = ["docker", "veth", "br-", "virbr", "tailscale", "lxc", "tun", "wg", "zt"];
    all.iter()
        .find(|i| !i.loopback && !virt.iter().any(|v| i.name.starts_with(v)))
        .map(|i| (i.name.clone(), i.ip))
        .context("aes67: no network interface to send on (set OPENDECK_AES67_IF)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::AudioHandle;
    use opendeck_aes67::rtp;
    use std::net::UdpSocket;

    #[test]
    fn the_default_group_comes_from_the_interface() {
        assert_eq!(default_dest(Ipv4Addr::new(192, 168, 68, 63)).to_string(), "239.69.68.63:5004");
        assert_eq!(parse_dest("239.69.1.2").unwrap().to_string(), "239.69.1.2:5004");
        assert_eq!(parse_dest("127.0.0.1:6000").unwrap().to_string(), "127.0.0.1:6000");
        assert!(parse_dest("nope").is_err());
    }

    #[test]
    fn each_layer_gets_its_own_group_and_name() {
        let d = parse_dest("239.69.68.63").unwrap();
        assert_eq!(for_layer(d, "OpenDeck pi", None), (d, "OpenDeck pi".to_string()));
        // To one host (a TrimUI's Overdeck): the next port pair, same host.
        let u = parse_dest("192.168.68.61:5004").unwrap();
        assert_eq!(for_layer(u, "R36", Some(0)).0.to_string(), "192.168.68.61:5004");
        assert_eq!(for_layer(u, "R36", Some(1)).0.to_string(), "192.168.68.61:5006");
        let (g, n) = for_layer(d, "OpenDeck pi", Some(0));
        assert_eq!((g.to_string(), n.as_str()), ("239.69.68.63:5004".into(), "OpenDeck pi A"));
        let (g, n) = for_layer(d, "OpenDeck pi", Some(3));
        assert_eq!((g.to_string(), n.as_str()), ("239.69.68.66:5004".into(), "OpenDeck pi D"));
    }

    /// Four layers to one host, four streams: each layer's audio reaches
    /// its own receiver (layer i at the base port + 2i, where Overdeck
    /// listens for player i + 1), and only its own.
    #[test]
    fn four_layers_send_four_streams() {
        let (port, rxs) = (0..50).find_map(|_| {
            let first = UdpSocket::bind("127.0.0.1:0").ok()?;
            let port = first.local_addr().ok()?.port();
            let mut rxs = vec![first];
            for i in 1..4u16 { rxs.push(UdpSocket::bind(("127.0.0.1", port.checked_add(2 * i)?)).ok()?); }
            Some((port, rxs))
        }).expect("four free ports two apart");
        let sap = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sap_at = match sap.local_addr().unwrap() { std::net::SocketAddr::V4(a) => a, _ => unreachable!() };
        let base = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let sr = 48_000usize;
        let decks: Vec<AudioHandle> = (0..4u8).map(|i| {
            let (dest, name) = for_layer(base, "OpenDeck test", Some(i));
            let out = Aes67Out {
                stream: StreamConfig { name, source: Ipv4Addr::LOCALHOST, dest, channels: 2, frames_per_packet: FRAMES_PER_PACKET,
                                       mac: [2, 0, 0, 0, 0, i], sap: Some(sap_at), sap_interval: Duration::from_secs(30) },
                ptp: None,
            };
            let h = AudioHandle::open(Box::new(out), None).unwrap();
            // Each its own level: 0.1, 0.2, 0.3, 0.4.
            h.load_samples(Arc::new(crate::pcm::Pcm::new(vec![0.1 * (i + 1) as f32; sr * 2 * 4])), sr as u32, 2).unwrap();
            h.set_playing(true);
            h
        }).collect();
        std::thread::sleep(Duration::from_millis(400));
        let mut buf = [0u8; 2048];
        for (i, rx) in rxs.iter().enumerate() {
            rx.set_nonblocking(true).unwrap();
            while rx.recv_from(&mut buf).is_ok() {}
            rx.set_nonblocking(false).unwrap();
            rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let (n, _) = rx.recv_from(&mut buf).unwrap();
            let p = rtp::parse(&buf[..n]).unwrap();
            let level = rtp::samples(p.payload)[0];
            assert!((level - 0.1 * (i + 1) as f32).abs() < 0.01, "receiver {i} hears {level}, layer {i}'s level is {}", 0.1 * (i + 1) as f32);
        }
        drop(decks);
    }

    /// A deck playing a 1 kHz tone to the network: a receiver gets 1 ms
    /// packets in order at real time, their timestamps one packet apart and
    /// on the clock's timeline, carrying the tone at its level; SAP names
    /// the stream.
    #[test]
    fn a_playing_deck_streams_its_audio() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sap = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        sap.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let v4 = |s: &UdpSocket| match s.local_addr().unwrap() { std::net::SocketAddr::V4(a) => a, _ => unreachable!() };
        let out = Aes67Out {
            stream: StreamConfig {
                name: "OpenDeck test deck".into(), source: Ipv4Addr::LOCALHOST, dest: v4(&rx),
                channels: 2, frames_per_packet: FRAMES_PER_PACKET, mac: [2, 0, 0, 0, 0, 7],
                sap: Some(v4(&sap)), sap_interval: Duration::from_secs(30),
            },
            ptp: None,
        };
        let h = AudioHandle::open(Box::new(out), None).unwrap();
        let sr = 48_000usize;
        let tone: Vec<f32> = (0..sr * 4).flat_map(|i| {
            let v = 0.5 * (i as f32 * 1000.0 * std::f32::consts::TAU / sr as f32).sin();
            [v, v]
        }).collect();
        h.load_samples(Arc::new(crate::pcm::Pcm::new(tone)), sr as u32, 2).unwrap();
        h.set_playing(true);

        let mut buf = [0u8; 2048];
        let (n, _) = sap.recv_from(&mut buf).unwrap();
        let (_, text) = sdp::parse_sap(&buf[..n]).unwrap();
        assert!(text.contains("s=OpenDeck test deck\r\n") && text.contains("a=rtpmap:96 L24/48000/2"), "{text}");

        // Let the tone reach the output, then take 500 ms.
        std::thread::sleep(Duration::from_millis(300));
        while rx.set_nonblocking(true).is_ok() && rx.recv_from(&mut buf).is_ok() {}
        rx.set_nonblocking(false).unwrap();
        let t0 = Instant::now();
        let mut pkts = Vec::new();
        while t0.elapsed() < Duration::from_millis(500) {
            let (n, _) = rx.recv_from(&mut buf).unwrap();
            let p = rtp::parse(&buf[..n]).unwrap();
            pkts.push((p.seq, p.ts, rtp::samples(p.payload)));
        }
        let wall = t0.elapsed().as_secs_f64();
        let rate = pkts.len() as f64 / wall;
        assert!((900.0..1100.0).contains(&rate), "{rate:.0} packets a second");
        for w in pkts.windows(2) {
            assert_eq!(w[1].0, w[0].0.wrapping_add(1), "sequence");
            assert_eq!(w[1].1, w[0].1.wrapping_add(48), "timestamps a packet apart");
        }
        // On the clock's timeline (the free clock: Unix + 37 s, in samples).
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as i128;
        let expect = ((unix + 37_000_000_000) * 48_000 / 1_000_000_000) as u32;
        let last = pkts.last().unwrap().1;
        let behind = expect.wrapping_sub(last) as i32;
        assert!((0..48 * 20).contains(&behind), "timestamp {behind} frames from the clock");
        // The tone: level 0.5, 1 kHz (two zero crossings a millisecond).
        let left: Vec<f32> = pkts.iter().flat_map(|p| p.2.iter().step_by(2).copied()).collect();
        let peak = left.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((peak - 0.5).abs() < 0.02, "peak {peak}");
        let crossings = left.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        let per_ms = crossings as f64 / pkts.len() as f64;
        assert!((1.9..2.1).contains(&per_ms), "{per_ms:.2} crossings a ms");
    }
}
