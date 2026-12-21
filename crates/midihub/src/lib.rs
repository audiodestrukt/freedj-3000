//! One MIDI controller, many decks.
//!
//! A DJ2Go (or any MIDI controller) plugs into one machine.  `opendeck-hub`
//! on that machine sends every message it plays to each deck over UDP, and
//! sends what the decks send back (their LEDs) to the controller.  Each deck
//! reads the datagrams through an ordinary controllers.toml surface with
//! `[surface.midi] udp = ":7000"`, so the preset's deck tags (`deck = "A"`)
//! decide which half of the controller each deck answers to, exactly as when
//! the controller is plugged straight into it.  A mixer listens the same way
//! for the crossfader and channel faders.
//!
//! The wire is deliberately dumb: raw MIDI, so mapping, MIDI learn and LEDs
//! work unchanged and any controller works.
//!
//! ```text
//! datagram = "ODMI" , midi-bytes*
//! ```
//!
//! `midi-bytes` are complete MIDI messages back to back (no running status).
//! A datagram with no messages is a keepalive: the hub sends one every
//! [`KEEPALIVE`], so a deck knows where to send its LEDs before the first
//! control moves, and finds a hub that restarted.

pub mod s2;

use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::Duration;

pub const MAGIC: &[u8; 4] = b"ODMI";
/// The deck picker's sync (CC 127 on channel 16; value 0 closed, 1 open):
/// a deck sends it back like a lamp, and the hub passes it on to every deck
/// instead of to the controller.  (OpenDeck's surface/map.rs has the same.)
pub const PICK_SYNC: [u8; 2] = [0xBF, 0x7F];

/// Is this message from a deck the picker's sync (for every deck) rather
/// than a lamp (for the controller)?
pub fn is_pick_sync(m: &[u8]) -> bool { m.len() == 3 && m[..2] == PICK_SYNC }
/// The port decks listen on when an address leaves it out.
pub const DEFAULT_PORT: u16 = 7000;
/// How often the hub tells each deck it is there.
pub const KEEPALIVE: Duration = Duration::from_secs(1);

/// Wrap MIDI messages in a datagram.
pub fn frame(midi: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(4 + midi.len());
    v.extend_from_slice(MAGIC);
    v.extend_from_slice(midi);
    v
}

/// The MIDI bytes of a datagram, or `None` if it isn't one of ours.
pub fn unframe(pkt: &[u8]) -> Option<&[u8]> {
    pkt.strip_prefix(MAGIC.as_slice())
}

/// The complete messages in `bytes`, one slice each.  Stray data bytes and a
/// cut-off last message are skipped.
pub fn messages(bytes: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let s = bytes[i];
        let len = match s {
            0x80..=0xBF | 0xE0..=0xEF => 3,
            0xC0..=0xDF => 2,
            0xF0 => match bytes[i..].iter().position(|&b| b == 0xF7) { Some(p) => p + 1, None => break },
            0xF1 | 0xF3 => 2,
            0xF2 => 3,
            0xF4..=0xFF => 1,
            _ => { i += 1; continue; }   // a data byte with no status
        };
        if i + len > bytes.len() { break; }
        out.push(&bytes[i..i + len]);
        i += len;
    }
    out
}

/// `":7000"`, `"7000"`, `"0.0.0.0:7000"`, `"deck-a.local"`, `"10.0.0.2:7001"`
/// → an address.  A missing host is every interface; a missing port is
/// [`DEFAULT_PORT`].
pub fn resolve(spec: &str) -> std::io::Result<SocketAddr> {
    let spec = spec.trim();
    let full = if let Some(p) = spec.strip_prefix(':') {
        format!("0.0.0.0:{p}")
    } else if spec.parse::<u16>().is_ok() {
        format!("0.0.0.0:{spec}")
    } else if spec.parse::<SocketAddr>().is_ok() || spec.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok()) {
        spec.to_string()
    } else {
        format!("{spec}:{DEFAULT_PORT}")
    };
    full.to_socket_addrs()?.find(|a| a.is_ipv4()).or_else(|| full.to_socket_addrs().ok()?.next())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("no address for {spec}")))
}

/// The hub's network side: everything except the controller itself, so it
/// can be driven by a test as well as by midir.
pub struct Hub {
    sock: UdpSocket,
    targets: Vec<SocketAddr>,
}

impl Hub {
    /// Bind `bind` (use `"0.0.0.0:0"` for any port) and send to `targets`.
    pub fn new(bind: &str, targets: Vec<SocketAddr>) -> std::io::Result<Hub> {
        let sock = UdpSocket::bind(bind)?;
        Ok(Hub { sock, targets })
    }

    pub fn targets(&self) -> &[SocketAddr] { &self.targets }
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> { self.sock.local_addr() }
    /// A second handle on the socket, for a thread of its own.
    pub fn try_clone(&self) -> std::io::Result<Hub> {
        Ok(Hub { sock: self.sock.try_clone()?, targets: self.targets.clone() })
    }

    /// Send one message (or several back to back) from the controller to
    /// every deck.  A deck that is down is not an error: it gets the next one.
    pub fn forward(&self, midi: &[u8]) {
        let pkt = frame(midi);
        for t in &self.targets { let _ = self.sock.send_to(&pkt, t); }
    }

    /// Tell every deck the hub is here (and where to send LEDs).
    pub fn keepalive(&self) { self.forward(&[]); }

    /// Wait up to `timeout` for a datagram from a deck; its MIDI messages
    /// (for the controller's LEDs), or empty if none came.  Only the decks
    /// the hub sends to are listened to.
    pub fn recv_return(&self, timeout: Duration) -> Vec<Vec<u8>> {
        let _ = self.sock.set_read_timeout(Some(timeout.max(Duration::from_millis(1))));
        let mut buf = [0u8; 1500];
        let Ok((n, from)) = self.sock.recv_from(&mut buf) else { return Vec::new() };
        if !self.targets.iter().any(|t| t.port() == from.port() && (t.ip() == from.ip() || t.ip().is_unspecified() || t.ip().is_loopback())) {
            return Vec::new();
        }
        unframe(&buf[..n]).map(|m| messages(m).into_iter().map(<[u8]>::to_vec).collect()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = frame(&[0x90, 0x3B, 0x7F]);
        assert_eq!(&f[..4], b"ODMI");
        assert_eq!(unframe(&f), Some(&[0x90, 0x3B, 0x7F][..]));
        assert_eq!(unframe(b"junk"), None);
        assert_eq!(unframe(&frame(&[])), Some(&[][..]), "a keepalive");
    }

    #[test]
    fn messages_split_on_status() {
        let b = [0x90, 1, 2, 0xC0, 5, 0xB0, 7, 8, 0x42, 0xF0, 1, 2, 0xF7, 0xF8, 0xE0, 0, 0x40, 0x80, 9];
        let m = messages(&b);
        assert_eq!(m, vec![&[0x90, 1, 2][..], &[0xC0, 5], &[0xB0, 7, 8], &[0xF0, 1, 2, 0xF7], &[0xF8], &[0xE0, 0, 0x40]]);
    }

    #[test]
    fn addresses() {
        assert_eq!(resolve(":7000").unwrap(), "0.0.0.0:7000".parse().unwrap());
        assert_eq!(resolve("7001").unwrap(), "0.0.0.0:7001".parse().unwrap());
        assert_eq!(resolve("127.0.0.1").unwrap(), "127.0.0.1:7000".parse().unwrap());
        assert_eq!(resolve("10.1.2.3:9").unwrap(), "10.1.2.3:9".parse().unwrap());
        assert_eq!(resolve("localhost:7002").unwrap().port(), 7002);
    }

    #[test]
    fn the_hub_sends_to_every_deck_and_hears_them_back() {
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let b = UdpSocket::bind("127.0.0.1:0").unwrap();
        let hub = Hub::new("127.0.0.1:0", vec![a.local_addr().unwrap(), b.local_addr().unwrap()]).unwrap();
        hub.forward(&[0x90, 0x3B, 0x7F]);
        let mut buf = [0u8; 64];
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let (n, from) = s.recv_from(&mut buf).unwrap();
            assert_eq!(unframe(&buf[..n]), Some(&[0x90, 0x3B, 0x7F][..]));
            assert_eq!(from, hub.local_addr().unwrap());
        }
        b.send_to(&frame(&[0x90, 0x3B, 0x7F, 0x90, 0x42, 0x00]), hub.local_addr().unwrap()).unwrap();
        assert_eq!(hub.recv_return(Duration::from_secs(2)), vec![vec![0x90, 0x3B, 0x7F], vec![0x90, 0x42, 0x00]]);
        let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
        stranger.send_to(&frame(&[0x90, 1, 1]), hub.local_addr().unwrap()).unwrap();
        assert!(hub.recv_return(Duration::from_millis(300)).is_empty(), "only the decks drive the LEDs");
    }
}
