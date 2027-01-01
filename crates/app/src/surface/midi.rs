//! MIDI surfaces: any class-compliant USB controller.
//!
//! Input is decoded to the mapper's verbs (Note On/Off, CC) on midir's
//! callback thread; LEDs go back out as Note On / CC on the port of the same
//! name.  The supervisor in `super::start` calls [`MidiSurface::reconcile`]
//! every couple of seconds, so a controller plugged in after launch (or
//! re-plugged) just starts working.
//!
//! `RUST_LOG=opendeck_app::surface=debug` logs every message with the
//! surface name — the way to find a controller's note and CC numbers.
//!
//! Through opendeck-hub (`[surface.midi] udp = ":7000"`), the same messages
//! arrive as UDP datagrams from the machine the controller is plugged into,
//! and LEDs go back to whichever hub last sent one (crates/midihub).
//!
//! Android: midir has no backend there (USB MIDI is a Java API), so
//! `port_names` is empty and no surface ever connects; the mapping and the
//! decoder are shared.

use super::config::{Deck, Surface};
use super::map::Mapper;
use super::Indicators;
use crate::input::Event;
#[cfg(not(target_os = "android"))]
use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

pub struct MidiSurface {
    name: String,
    port: String,
    mapper: Arc<Mutex<Mapper>>,
    tx: Sender<Event>,
    ind: Arc<Indicators>,
    leds: Vec<super::config::Led>,
    led_state: Vec<Option<bool>>,
    input: Option<InConn>,
    output: Option<OutConn>,
    /// Port name we are connected to, to notice it vanishing.
    connected_to: Option<String>,
    announced_missing: bool,
    /// `[surface.midi] udp`: listen for opendeck-hub instead of a port.
    udp: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    net: Option<Net>,
    /// `[surface.midi] hid`: a HID controller translated to MIDI here.
    hid: Option<String>,
    #[cfg(target_os = "linux")]
    hid_dev: Option<HidDev>,
    /// The S2 went away: the next open starts its lamp reports afresh.
    reopened: bool,
    /// `[surface.midi] forward`: every message also goes here.
    fwd: Arc<Forward>,
}

/// Where a surface's messages are copied (`forward = [...]`), as
/// opendeck-hub datagrams.  Empty: nothing is sent.
/// Like opendeck-hub, it sends a keepalive every second and takes back the
/// lamps the decks it feeds send (`[surface.midi] udp` on another deck), so
/// they light on this controller.
#[derive(Default)]
pub struct Forward {
    #[cfg(not(target_arch = "wasm32"))]
    sock: Option<(std::net::UdpSocket, Targets)>,
    /// Lamp messages from the decks fed, waiting for the next LED refresh.
    lamps: Arc<Mutex<Vec<Vec<u8>>>>,
    /// Deck-picker syncs from the decks fed ([`super::map::PICK_SYNC`]):
    /// taken by this deck's picker and passed on to every deck fed.
    syncs: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Forward {
    fn new(name: &str, to: &[String]) -> Forward {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if to.is_empty() { return Forward::default(); }
            let auto = to.iter().any(|a| a.trim().eq_ignore_ascii_case(AUTO));
            let fixed: Vec<_> = to.iter().filter(|a| !a.trim().eq_ignore_ascii_case(AUTO)).filter_map(|a| opendeck_midihub::resolve(a)
                .map_err(|e| log::warn!("surface {name}: forward {a}: {e}")).ok()).collect();
            let targets = Targets { fixed, auto };
            let sock = std::net::UdpSocket::bind("0.0.0.0:0").map_err(|e| log::warn!("surface {name}: forward: {e}")).ok();
            let lamps: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
            let syncs: Arc<Mutex<Vec<Vec<u8>>>> = Arc::default();
            if let Some(s) = &sock {
                log::info!("surface {name}: forwarding to {}{}", targets.fixed.iter().map(ToString::to_string).collect::<Vec<_>>().join(", "),
                    if auto { " + every OpenDeck on Link and the AES67 mixer (auto)" } else { "" });
                if let (Ok(rx), Ok(ka)) = (s.try_clone(), s.try_clone()) {
                    let (lamps2, syncs2, to) = (Arc::clone(&lamps), Arc::clone(&syncs), targets.clone());
                    let _ = std::thread::Builder::new().name("surface-fwd-lamps".into()).spawn(move || {
                        let mut buf = [0u8; 1500];
                        while let Ok((n, from)) = rx.recv_from(&mut buf) {
                            if !to.now().iter().any(|t| t.port() == from.port()) { continue; }
                            let Some(midi) = opendeck_midihub::unframe(&buf[..n]) else { continue };
                            for m in opendeck_midihub::messages(midi) {
                                let q = if m.len() == 3 && m[..2] == super::map::PICK_SYNC { &syncs2 } else { &lamps2 };
                                if let Ok(mut l) = q.lock() { l.push(m.to_vec()); }
                            }
                        }
                    });
                    let to = targets.clone();
                    let _ = std::thread::Builder::new().name("surface-fwd-keepalive".into()).spawn(move || loop {
                        for a in &to.now() { let _ = ka.send_to(opendeck_midihub::MAGIC, a); }
                        std::thread::sleep(opendeck_midihub::KEEPALIVE);
                    });
                }
            }
            Forward { sock: sock.map(|s| (s, targets)), lamps, syncs }
        }
        #[cfg(target_arch = "wasm32")]
        { let _ = (name, to); Forward::default() }
    }

    /// The lamp messages the fed decks sent since the last call.
    fn take_lamps(&self) -> Vec<Vec<u8>> { self.lamps.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default() }
    fn take_syncs(&self) -> Vec<Vec<u8>> { self.syncs.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default() }

    /// Copy one message on.
    pub fn send(&self, msg: &[u8]) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((s, to)) = &self.sock {
            let pkt = opendeck_midihub::frame(msg);
            for a in &to.now() { let _ = s.send_to(&pkt, a); }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = msg;
    }
}

/// `forward = ["auto"]`: send to whatever the deck has found instead of
/// a typed address.
pub const AUTO: &str = "auto";

/// Where `forward = ["auto"]` sends, kept current by the deck from what it
/// hears on Link ([`set_auto_targets`]).
fn auto_targets() -> &'static Mutex<Vec<std::net::SocketAddr>> {
    static T: std::sync::OnceLock<Mutex<Vec<std::net::SocketAddr>>> = std::sync::OnceLock::new();
    T.get_or_init(Default::default)
}

/// The port opendeck-hub's MIDI goes to. The browser build has no sockets
/// and does not link the hub crate, so it carries the figure itself.
#[cfg(not(target_arch = "wasm32"))]
pub const HUB_PORT: u16 = opendeck_midihub::DEFAULT_PORT;
#[cfg(target_arch = "wasm32")]
pub const HUB_PORT: u16 = 7000;

/// The decks and mixer `forward = ["auto"]` reaches now: every other
/// OpenDeck on Link and the host the audio goes to, each at the hub port.
pub fn set_auto_targets(mut to: Vec<std::net::SocketAddr>) {
    to.sort(); to.dedup();
    if let Ok(mut t) = auto_targets().lock() {
        if *t != to { log::info!("controller forward (auto): {}", if to.is_empty() { "nobody yet".into() } else { to.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ") }); }
        *t = to;
    }
}

/// A forward's targets: the typed ones, plus the auto ones when asked.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Default)]
struct Targets { fixed: Vec<std::net::SocketAddr>, auto: bool }

#[cfg(not(target_arch = "wasm32"))]
impl Targets {
    fn now(&self) -> Vec<std::net::SocketAddr> {
        let mut v = self.fixed.clone();
        if self.auto {
            for a in auto_targets().lock().map(|t| t.clone()).unwrap_or_default() { if !v.contains(&a) { v.push(a); } }
        }
        v
    }
}

/// An open S2 MK2: its lamps (shared, see [`shared_lamps`]), and whether
/// its reader still runs.
#[cfg(target_os = "linux")]
struct HidDev {
    lamps: Arc<Mutex<SharedLamps>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
}

/// One S2's two lamp reports and the writer they go out on.
#[cfg(target_os = "linux")]
struct SharedLamps {
    lamps: opendeck_midihub::s2::Lamps,
    writer: opendeck_midihub::s2::hidraw::Writer,
}

/// The lamps of the S2 at `path`, shared by every surface in this process
/// that drives it.  A dual deck opens the S2 once per layer (A drives the
/// left half, B the right), and each writes whole reports: with a report
/// each, every write put the other layer's lamps out.  `fresh` (a surface
/// that just opened the device) starts the reports again, all off.
#[cfg(target_os = "linux")]
fn shared_lamps(path: &std::path::Path, writer: opendeck_midihub::s2::hidraw::Writer, fresh_if_dead: bool) -> Arc<Mutex<SharedLamps>> {
    use std::collections::HashMap;
    static ALL: std::sync::OnceLock<Mutex<HashMap<std::path::PathBuf, Arc<Mutex<SharedLamps>>>>> = std::sync::OnceLock::new();
    let mut all = ALL.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    match all.get(path) {
        Some(l) if !fresh_if_dead => Arc::clone(l),
        _ => {
            let l = Arc::new(Mutex::new(SharedLamps { lamps: opendeck_midihub::s2::Lamps::new(), writer }));
            all.insert(path.to_path_buf(), Arc::clone(&l));
            l
        }
    }
}

/// The UDP side of a hub-fed surface.
#[cfg(not(target_arch = "wasm32"))]
struct Net {
    sock: std::net::UdpSocket,
    /// Where LEDs go: the hub that last sent us anything.
    hub: Arc<Mutex<Option<std::net::SocketAddr>>>,
    /// The hub the LED cache was sent to; a new one gets every LED again.
    sent_to: Option<std::net::SocketAddr>,
}

#[cfg(not(target_os = "android"))]
type InConn = MidiInputConnection<()>;
#[cfg(not(target_os = "android"))]
type OutConn = MidiOutputConnection;
#[cfg(target_os = "android")]
type InConn = ();
#[cfg(target_os = "android")]
struct OutConn;
#[cfg(target_os = "android")]
impl OutConn { fn send(&mut self, _msg: &[u8]) -> Result<(), &'static str> { Err("no MIDI on Android") } }

/// Every MIDI input port name on the system right now.
#[cfg(target_os = "android")]
pub fn port_names() -> Vec<String> { Vec::new() }

/// Every MIDI input port name on the system right now.
#[cfg(not(target_os = "android"))]
pub fn port_names() -> Vec<String> {
    let Ok(mi) = MidiInput::new("opendeck-scan") else { return Vec::new() };
    mi.ports().iter().filter_map(|p| mi.port_name(p).ok()).collect()
}

impl MidiSurface {
    pub fn new(s: Surface, deck: Deck, tx: Sender<Event>, ind: Arc<Indicators>) -> Self {
        let port = s.midi.as_ref().map(|m| m.port.clone()).unwrap_or_default();
        let udp = s.midi.as_ref().and_then(|m| m.udp.clone());
        let hid = s.midi.as_ref().and_then(|m| m.hid.clone());
        let fwd = Arc::new(Forward::new(&s.name, s.midi.as_ref().map(|m| m.forward.as_slice()).unwrap_or(&[])));
        let mapper = Arc::new(Mutex::new(Mapper::new(&s, deck)));
        if let Ok(mut all) = Self::pickers().lock() { all.push(Arc::downgrade(&mapper)); }
        let leds = s.led.iter().filter(|l| l.deck.is_none_or(|d| d == deck)).cloned().collect::<Vec<_>>();
        let led_state = vec![None; leds.len()];
        MidiSurface { name: s.name, port, mapper, tx, ind, leds, led_state, input: None, output: None, connected_to: None, announced_missing: false,
            udp, #[cfg(not(target_arch = "wasm32"))] net: None,
            hid, #[cfg(target_os = "linux")] hid_dev: None, reopened: false, fwd }
    }

    /// Connect if the port is there and we are not; drop a connection whose
    /// port has gone.
    pub fn reconcile(&mut self, available: &[String]) {
        if self.udp.is_some() { self.listen_udp(); return; }
        if self.hid.is_some() { self.open_hid(); return; }
        if let Some(cur) = &self.connected_to {
            if !available.iter().any(|n| n == cur) {
                log::warn!("surface {}: {cur} unplugged", self.name);
                self.input = None; self.output = None; self.connected_to = None;
                self.led_state.iter_mut().for_each(|s| *s = None);
            } else { return; }
        }
        let Some(name) = available.iter().find(|n| n.contains(&self.port)) else {
            if !self.announced_missing {
                log::info!("surface {}: no MIDI port containing {:?} yet{}", self.name, self.port,
                    if available.is_empty() { String::new() } else { format!(" (have: {})", available.join(", ")) });
                self.announced_missing = true;
            }
            return;
        };
        let name = name.clone();
        self.connect(name);
    }

    /// Bind the hub's UDP address once; datagrams are decoded on a thread of
    /// their own, as midir's callback does for a port.
    #[cfg(not(target_arch = "wasm32"))]
    fn listen_udp(&mut self) {
        use opendeck_midihub::{messages, resolve, unframe};
        if self.net.is_some() { return; }
        let spec = self.udp.clone().unwrap_or_default();
        let sock = match resolve(&spec).and_then(std::net::UdpSocket::bind) {
            Ok(s) => s,
            Err(e) => {
                if !self.announced_missing { log::warn!("surface {}: cannot listen on udp {spec}: {e}", self.name); self.announced_missing = true; }
                return;
            }
        };
        let Ok(rx) = sock.try_clone() else { return };
        let hub = Arc::new(Mutex::new(None));
        let (mapper, tx, sname, hub2, fwd) = (Arc::clone(&self.mapper), self.tx.clone(), self.name.clone(), Arc::clone(&hub), Arc::clone(&self.fwd));
        let spawned = std::thread::Builder::new().name(format!("surface-udp-{}", self.name)).spawn(move || {
            let mut buf = [0u8; 1500];
            loop {
                let Ok((n, from)) = rx.recv_from(&mut buf) else { continue };
                let Some(midi) = unframe(&buf[..n]) else { continue };
                if let Ok(mut h) = hub2.lock() {
                    if *h != Some(from) { log::info!("surface {sname}: hub at {from}"); *h = Some(from); }
                }
                for msg in messages(midi) {
                    log::debug!("midi rx [{sname}] udp: {:02X?}", msg);
                    fwd.send(msg);
                    let evs = { let Ok(mut m) = mapper.lock() else { continue }; decode(&mut m, msg) };
                    for ev in evs { if tx.send(ev).is_err() { return; } }
                }
            }
        });
        if spawned.is_err() { return; }
        log::info!("surface {}: listening for opendeck-hub on udp {}", self.name, sock.local_addr().map(|a| a.to_string()).unwrap_or(spec));
        self.connected_to = Some(format!("udp {}", self.udp.as_deref().unwrap_or("")));
        self.announced_missing = false;
        self.net = Some(Net { sock, hub, sent_to: None });
    }

    #[cfg(target_arch = "wasm32")]
    fn listen_udp(&mut self) {}

    /// Find and open the HID controller (the S2 MK2), or notice it gone.
    /// Its reports are decoded to MIDI on a thread of its own and go
    /// through the same mapper as a port's messages.
    #[cfg(target_os = "linux")]
    fn open_hid(&mut self) {
        use opendeck_midihub::s2::{hidraw, Decoder, PID, VID};
        use std::sync::atomic::{AtomicBool, Ordering};
        if let Some(d) = &self.hid_dev {
            if d.alive.load(Ordering::Relaxed) { return; }
            log::warn!("surface {}: S2 MK2 unplugged", self.name);
            self.hid_dev = None; self.connected_to = None; self.reopened = true;
            self.led_state.iter_mut().for_each(|s| *s = None);
        }
        let Some(path) = hidraw::find(VID, PID) else {
            if !self.announced_missing { log::info!("surface {}: no Traktor Kontrol S2 MK2 (USB 17CC:1320) yet", self.name); self.announced_missing = true; }
            return;
        };
        let (mut rd, writer) = match hidraw::open(&path) {
            Ok(p) => p,
            Err(e) => {
                if !self.announced_missing {
                    log::warn!("surface {}: cannot open {}: {e} (needs read/write on it: docs/hardware/control-surfaces.md, S2 MK2)", self.name, path.display());
                    self.announced_missing = true;
                }
                return;
            }
        };
        let alive = Arc::new(AtomicBool::new(true));
        let (mapper, tx, sname, alive2, fwd) = (Arc::clone(&self.mapper), self.tx.clone(), self.name.clone(), Arc::clone(&alive), Arc::clone(&self.fwd));
        let spawned = std::thread::Builder::new().name(format!("surface-hid-{}", self.name)).spawn(move || {
            let mut dec = Decoder::new();
            let mut buf = [0u8; 256];
            while let Ok(n) = rd.next(&mut buf) {
                for msg in dec.report(&buf[..n]) {
                    log::debug!("midi rx [{sname}] s2: {:02X?}", msg);
                    fwd.send(&msg);
                    let evs = { let Ok(mut m) = mapper.lock() else { continue }; decode(&mut m, &msg) };
                    for ev in evs { if tx.send(ev).is_err() { alive2.store(false, Ordering::Relaxed); return; } }
                }
            }
            alive2.store(false, Ordering::Relaxed);
        });
        if spawned.is_err() { return; }
        log::info!("surface {}: Traktor Kontrol S2 MK2 on {}", self.name, path.display());
        self.connected_to = Some(path.display().to_string());
        self.announced_missing = false;
        self.led_state.iter_mut().for_each(|s| *s = None);
        // The first surface to open it (or the first after it was unplugged)
        // starts the lamp reports; another layer's surface shares them.
        let lamps = shared_lamps(&path, writer, self.reopened);
        self.reopened = false;
        self.hid_dev = Some(HidDev { lamps, alive });
    }

    /// The S2 is read through hidraw, Linux only for now.  The built-in
    /// preset is there on every platform, so elsewhere it just stays quiet.
    #[cfg(not(target_os = "linux"))]
    fn open_hid(&mut self) {
        if !self.announced_missing { log::debug!("surface {}: hid = \"s2\" reads hidraw, Linux only for now", self.name); self.announced_missing = true; }
    }

    /// The UDP address a hub-fed surface listens on (tests bind port 0).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn udp_addr(&self) -> Option<std::net::SocketAddr> { self.net.as_ref()?.sock.local_addr().ok() }

    #[cfg(target_os = "android")]
    fn connect(&mut self, _name: String) {}

    #[cfg(not(target_os = "android"))]
    fn connect(&mut self, name: String) {
        // Input.
        let Ok(mi) = MidiInput::new("opendeck") else { return };
        let Some(port) = mi.ports().into_iter().find(|p| mi.port_name(p).ok().as_deref() == Some(&name)) else { return };
        let mapper = Arc::clone(&self.mapper);
        let tx = self.tx.clone();
        let sname = self.name.clone();
        let fwd = Arc::clone(&self.fwd);
        match mi.connect(&port, "opendeck-in", move |_ts, msg, _| {
            log::debug!("midi rx [{sname}]: {:02X?}", msg);
            fwd.send(msg);
            let evs = {
                let Ok(mut m) = mapper.lock() else { return };
                decode(&mut m, msg)
            };
            for ev in evs { let _ = tx.send(ev); }
        }, ()) {
            Ok(c) => self.input = Some(c),
            Err(e) => { log::warn!("surface {}: cannot open {name}: {e}", self.name); return; }
        }
        // Output, for LEDs — optional; a controller without one is fine.
        if !self.leds.is_empty() {
            if let Ok(mo) = MidiOutput::new("opendeck") {
                if let Some(p) = mo.ports().into_iter().find(|p| mo.port_name(p).ok().as_deref() == Some(&name)) {
                    match mo.connect(&p, "opendeck-out") {
                        Ok(c) => self.output = Some(c),
                        Err(e) => log::warn!("surface {}: no LED output on {name}: {e}", self.name),
                    }
                }
            }
        }
        log::info!("surface {}: connected to {name}{}", self.name, if self.output.is_some() { " (with LED feedback)" } else { "" });
        self.connected_to = Some(name);
        self.announced_missing = false;
    }

    /// Send any LED whose state changed.
    pub fn refresh_leds(&mut self) {
        self.pick_tick();
        #[cfg(target_os = "linux")]
        if self.hid_dev.is_some() {
            let msgs = self.led_changes();
            let relayed = self.fwd.take_lamps();
            let Some(d) = &self.hid_dev else { return };
            let Ok(mut sh) = d.lamps.lock() else { return };
            for m in msgs { sh.lamps.midi(&m); }
            for m in relayed { sh.lamps.midi(&m); }
            for r in sh.lamps.reports() {
                if let Err(e) = sh.writer.send(&r) { log::debug!("surface {}: lamps: {e}", self.name); }
            }
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(net) = &self.net {
            let hub = net.hub.lock().ok().and_then(|h| *h);
            let Some(hub) = hub else { return };
            if net.sent_to != Some(hub) {
                self.led_state.iter_mut().for_each(|s| *s = None);
                if let Some(n) = &mut self.net { n.sent_to = Some(hub); }
            }
            let msgs = self.led_changes();
            if msgs.is_empty() { return; }
            let pkt = opendeck_midihub::frame(&msgs.concat());
            if let Some(Err(e)) = self.net.as_ref().map(|n| n.sock.send_to(&pkt, hub)) { log::debug!("surface {}: LED send: {e}", self.name); }
            return;
        }
        if self.output.is_none() { return; }
        let relayed = self.fwd.take_lamps();
        for msg in self.led_changes().iter().map(|m| m.to_vec()).chain(relayed) {
            let Some(out) = self.output.as_mut() else { return };
            if let Err(e) = out.send(&msg) { log::debug!("surface {}: LED send: {e}", self.name); }
        }
    }

    /// Every surface's mapper in this process, for the deck picker's sync:
    /// a dual deck's layers each run a picker on the same knob, in one
    /// process, with forwarding on layer A only, so a sync goes to the
    /// others here directly.
    fn pickers() -> &'static Mutex<Vec<std::sync::Weak<Mutex<Mapper>>>> {
        static ALL: std::sync::OnceLock<Mutex<Vec<std::sync::Weak<Mutex<Mapper>>>>> = std::sync::OnceLock::new();
        ALL.get_or_init(Default::default)
    }

    /// The deck picker's share of the tick: frame the picked deck at the
    /// start, take syncs the fed decks sent back (and pass them on to all of
    /// them), and when this deck is picked, report its browser opening or
    /// closing by itself, upstream (to the hub) and to the decks it feeds.
    fn pick_tick(&mut self) {
        let browsing = self.ind.load() & super::bit::BROWSING != 0;
        let relayed = self.fwd.take_syncs();
        let (ev, sync) = {
            let Ok(mut m) = self.mapper.lock() else { return };
            for r in &relayed { m.picker.sync(r[2]); }
            m.picker.tick(browsing)
        };
        for r in &relayed { self.fwd.send(r); }
        if let Some(e) = ev { let _ = self.tx.send(e); }
        let Some(msg) = sync else { return };
        log::debug!("surface {}: deck picker: browser {}", self.name, if msg[2] > 0 { "open" } else { "closed" });
        if let Ok(mut all) = Self::pickers().lock() {
            all.retain(|w| w.strong_count() > 0);
            for m in all.iter().filter_map(std::sync::Weak::upgrade) {
                if Arc::ptr_eq(&m, &self.mapper) { continue; }
                if let Ok(mut m) = m.lock() { m.picker.sync(msg[2]); }
            }
        }
        self.fwd.send(&msg);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(net) = &self.net {
            if let Some(hub) = net.hub.lock().ok().and_then(|h| *h) { let _ = net.sock.send_to(&opendeck_midihub::frame(&msg), hub); }
        }
    }

    /// The LED messages whose state changed since the last call, marked sent.
    fn led_changes(&mut self) -> Vec<[u8; 3]> {
        let mut out = Vec::new();
        let shift = self.mapper.lock().map(|m| m.shift_held()).unwrap_or(false);
        let local = |i| match i { super::config::Indicator::Shift => Some(shift), super::config::Indicator::On => Some(true), _ => None };
        for (l, st) in self.leds.iter().zip(self.led_state.iter_mut()) {
            let want = self.ind.led_state(l.shows, l.blink_on, local);
            if *st == Some(want) { continue; }
            let v = if want { l.on } else { l.off };
            let msg = match (l.note, l.cc) {
                (Some(n), _) => [0x90 | (l.channel & 0x0F), n, v],
                (_, Some(c)) => [0xB0 | (l.channel & 0x0F), c, v],
                _ => continue,
            };
            out.push(msg);
            *st = Some(want);
        }
        out
    }
}

/// One MIDI message → bus events.
pub fn decode(m: &mut Mapper, msg: &[u8]) -> Vec<Event> {
    if msg.len() < 3 { return Vec::new(); }
    let (status, ch, a, b) = (msg[0] & 0xF0, msg[0] & 0x0F, msg[1], msg[2]);
    match status {
        0x90 => m.note_on(ch, a, b),
        0x80 => m.note_off(ch, a),
        0xB0 => m.cc(ch, a, b),
        0xE0 => m.bend(ch, (((b as i32) << 7) | a as i32) - 8192),   // LSB first
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    //! The DJ2Go preset must do exactly what the hand-written adapter it
    //! replaced did (docs/reference/dj2go-midi-map.md).
    use super::*;
    use super::super::config::SurfaceFile;
    use crate::input::ControlEvent as CE;

    fn dj2go(deck: Deck) -> Mapper {
        let text = super::super::PRESETS.iter().find(|(n, _)| *n == "dj2go").unwrap().1;
        Mapper::new(&SurfaceFile::parse(text).unwrap().surface[0], deck)
    }

    fn ev(m: &mut Mapper, msg: &[u8]) -> Option<CE> {
        let evs = decode(m, msg);
        assert!(evs.len() <= 1, "{evs:?}");
        evs.into_iter().find_map(|e| match e.unmine() { Event::Deck(d) => Some(d), _ => None })
    }

    #[test]
    fn deck_a_controls() {
        let mut m = dj2go(Deck::A);
        assert!(matches!(ev(&mut m, &[0x90, 0x3B, 0x7F]), Some(CE::PlayPause)));
        assert!(matches!(ev(&mut m, &[0x90, 0x33, 0x7F]), Some(CE::Cue { pressed: true })));
        assert!(matches!(ev(&mut m, &[0x80, 0x33, 0x00]), Some(CE::Cue { pressed: false })));
        assert!(matches!(ev(&mut m, &[0x90, 0x40, 0x7F]), Some(CE::SyncToggle)));
        assert!(matches!(ev(&mut m, &[0x90, 0x44, 0x7F]), Some(CE::LoopIn)));
        assert!(matches!(ev(&mut m, &[0x90, 0x43, 0x7F]), Some(CE::LoopOut)));
        assert!(matches!(ev(&mut m, &[0x80, 0x4B, 0x00]), Some(CE::Load)));           // load fires on Note Off
        assert!(ev(&mut m, &[0x90, 0x4B, 0x7F]).is_none());                           // …its Note On is the (unused) shift
        assert!(matches!(ev(&mut m, &[0xB0, 0x19, 5]),    Some(CE::JogDelta { delta: 5, .. })));
        assert!(matches!(ev(&mut m, &[0xB0, 0x19, 123]),  Some(CE::JogDelta { delta: -5, .. })));
        assert!(matches!(ev(&mut m, &[0xB0, 0x0D, 0]),    Some(CE::TempoFader { position }) if position > 0.99));
        assert!(matches!(ev(&mut m, &[0xB0, 0x0D, 64]),   Some(CE::TempoFader { position }) if (position - 0.5).abs() < 1e-6));
        assert!(matches!(ev(&mut m, &[0xB0, 0x0D, 63]),   Some(CE::TempoFader { position }) if (position - 0.5).abs() < 1e-6));
    }

    #[test]
    fn deck_b_uses_its_own_numbers() {
        let mut m = dj2go(Deck::B);
        assert!(matches!(ev(&mut m, &[0x90, 0x42, 0x7F]), Some(CE::PlayPause)));
        assert!(matches!(ev(&mut m, &[0x90, 0x3C, 0x7F]), Some(CE::Cue { pressed: true })));
        assert!(matches!(ev(&mut m, &[0x90, 0x47, 0x7F]), Some(CE::SyncToggle)));
        assert!(matches!(ev(&mut m, &[0xB0, 0x18, 5]),    Some(CE::JogDelta { delta: 5, .. })));
        assert!(matches!(ev(&mut m, &[0xB0, 0x0E, 64]),   Some(CE::TempoFader { .. })));
        assert!(ev(&mut m, &[0x90, 0x3B, 0x7F]).is_none());                           // deck A's play
    }

    /// PLAY, CUE and SYNC light on their own notes, value 1, as Mixxx's
    /// DJ2Go script drives them; each deck lights only its own.
    #[test]
    fn the_dj2go_lamps() {
        let text = super::super::PRESETS.iter().find(|(n, _)| *n == "dj2go").unwrap().1;
        let s = &SurfaceFile::parse(text).unwrap().surface[0];
        use super::super::config::Indicator as I;
        let lamp = |note: u8| s.led.iter().find(|l| l.note == Some(note)).unwrap();
        for (n, d) in [(0x3B, Deck::A), (0x42, Deck::B)] { let l = lamp(n); assert_eq!((l.shows, l.blink_on, l.deck, l.on), (I::Playing, Some(I::Paused), Some(d), 1)); }
        for (n, d) in [(0x33, Deck::A), (0x3C, Deck::B)] { let l = lamp(n); assert_eq!((l.shows, l.blink_on, l.deck), (I::Cue, Some(I::CueSettable), Some(d))); }
        for (n, d) in [(0x40, Deck::A), (0x47, Deck::B)] { let l = lamp(n); assert_eq!((l.shows, l.deck), (I::Sync, Some(d))); }
        assert_eq!(s.led.len(), 6);
    }

    #[test]
    fn browse_controls_are_shared() {
        for d in [Deck::A, Deck::B] {
            let mut m = dj2go(d);
            assert!(matches!(ev(&mut m, &[0xB0, 0x1A, 1]),   Some(CE::BrowseEncoderDelta { delta:  1 })));
            assert!(matches!(ev(&mut m, &[0xB0, 0x1A, 127]), Some(CE::BrowseEncoderDelta { delta: -1 })));
            assert!(matches!(ev(&mut m, &[0x80, 0x59, 0]),   Some(CE::Back)));
            assert!(matches!(ev(&mut m, &[0x80, 0x5A, 0]),   Some(CE::Load)));
        }
    }
}

/// A controller plugged in, played, pulled out and plugged back, as the
/// surfaces thread sees it: through a virtual ALSA MIDI port standing in
/// for the hardware.  Skipped where there is no ALSA sequencer (CI).
#[cfg(all(test, target_os = "linux"))]
mod port_tests {
    use super::*;
    use super::super::config::SurfaceFile;
    use crate::input::ControlEvent as CE;
    use midir::ext::VirtualOutput;
    use std::sync::mpsc;
    use std::time::Duration;

    fn plug(name: &str) -> Option<MidiOutputConnection> {
        MidiOutput::new(name).ok()?.create_virtual(name).ok()
    }

    #[test]
    fn a_controller_is_found_played_unplugged_and_found_again() {
        if !std::path::Path::new("/dev/snd/seq").exists() || MidiInput::new("probe").is_err() {
            eprintln!("skipped: no ALSA sequencer");
            return;
        }
        let name = format!("odtestpad{}", std::process::id());
        let toml = format!("[[surface]]\nname = \"pad\"\n[surface.midi]\nport = \"{name}\"\n\
                            [[surface.button]]\nnote = 0x3B\naction = \"play_pause\"\n");
        let s = SurfaceFile::parse(&toml).unwrap().surface.remove(0);
        let (tx, rx) = mpsc::channel();
        let mut m = MidiSurface::new(s, Deck::A, tx, Arc::new(Indicators::default()));

        m.reconcile(&port_names());
        assert!(m.connected_to.is_none(), "nothing plugged in yet");

        let press = |pad: &mut MidiOutputConnection| pad.send(&[0x90, 0x3B, 0x7F]).unwrap();
        let heard = |rx: &mpsc::Receiver<Event>| matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::Deck(CE::PlayPause)));

        let mut pad = plug(&name).expect("a virtual port");
        m.reconcile(&port_names());
        assert!(m.connected_to.as_deref().is_some_and(|p| p.contains(&name)), "{:?}", m.connected_to);
        press(&mut pad);
        assert!(heard(&rx), "PLAY from the pad");

        drop(pad);
        m.reconcile(&port_names());
        assert!(m.connected_to.is_none(), "unplugged");

        let mut pad = plug(&name).expect("plugged back");
        m.reconcile(&port_names());
        assert!(m.connected_to.is_some(), "found again without a restart");
        press(&mut pad);
        assert!(heard(&rx), "and it plays again");
    }
}

/// One DJ2Go, two decks, through opendeck-hub: the hub sends every message
/// to both, each deck answers only its own half (and the shared browse
/// keys), and each deck's LEDs come back to the hub for the controller.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod hub_tests {
    use super::*;
    use super::super::config::SurfaceFile;
    use crate::input::ControlEvent as CE;
    use opendeck_midihub::Hub;
    use std::sync::mpsc;
    use std::time::Duration;

    /// What a handheld's controllers.toml says: the DJ2Go, through the hub,
    /// plus a PLAY lamp per deck so the return path has something to carry.
    const NET: &str = "[[surface]]\nname = \"dj2go-net\"\nlike = \"dj2go\"\n\
                       [surface.midi]\nudp = \"127.0.0.1:0\"\n\
                       [[surface.led]]\nnote = 0x3B\nshows = \"playing\"\ndeck = \"A\"\n\
                       [[surface.led]]\nnote = 0x42\nshows = \"playing\"\ndeck = \"B\"\n";

    fn deck(d: Deck) -> (MidiSurface, mpsc::Receiver<Event>, Arc<Indicators>) {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("controllers.toml");
        std::fs::write(&p, NET).unwrap();
        let mut f = super::super::load(Some(&p));
        let s = f.surface.drain(..).find(|s| s.name == "dj2go-net").unwrap();
        assert!(!s.button.is_empty(), "like = \"dj2go\" brought the preset's controls");
        let (tx, rx) = mpsc::channel();
        let ind = Arc::new(Indicators::default());
        let mut m = MidiSurface::new(s, d, tx, Arc::clone(&ind));
        m.reconcile(&[]);
        assert!(m.udp_addr().is_some(), "listening");
        (m, rx, ind)
    }

    fn next(rx: &mpsc::Receiver<Event>, wait: Duration) -> Option<CE> {
        match rx.recv_timeout(wait).map(Event::unmine) { Ok(Event::Deck(d)) => Some(d), _ => None }
    }

    #[test]
    fn one_dj2go_drives_two_decks_through_the_hub() {
        let (mut a, rxa, ind_a) = deck(Deck::A);
        let (mut b, rxb, _ind_b) = deck(Deck::B);
        let hub = Hub::new("127.0.0.1:0", vec![a.udp_addr().unwrap(), b.udp_addr().unwrap()]).unwrap();
        let long = Duration::from_secs(2);
        let short = Duration::from_millis(200);

        hub.forward(&[0x90, 0x3B, 0x7F]);                              // deck A's PLAY
        assert!(matches!(next(&rxa, long), Some(CE::PlayPause)), "deck A plays");
        assert!(next(&rxb, short).is_none(), "deck B ignores deck A's PLAY");

        hub.forward(&[0x90, 0x42, 0x7F]);                              // deck B's PLAY
        assert!(matches!(next(&rxb, long), Some(CE::PlayPause)), "deck B plays");
        assert!(next(&rxa, short).is_none());

        hub.forward(&[0xB0, 0x19, 5, 0xB0, 0x0D, 64]);                 // A's jog, then A's pitch, one datagram
        assert!(matches!(next(&rxa, long), Some(CE::JogDelta { delta: 5, .. })));
        assert!(matches!(next(&rxa, long), Some(CE::TempoFader { .. })));

        hub.forward(&[0xB0, 0x1A, 1]);                                 // the shared browse knob
        assert!(matches!(next(&rxa, long), Some(CE::BrowseEncoderDelta { delta: 1 })));
        assert!(matches!(next(&rxb, long), Some(CE::BrowseEncoderDelta { delta: 1 })));

        // LEDs: deck A is playing; its lamp goes to the hub, deck B's stays off.
        ind_a.store(super::super::bit::PLAYING);
        a.refresh_leds();
        b.refresh_leds();
        let mut got = Vec::new();
        for _ in 0..4 { got.extend(hub.recv_return(short)); }
        assert!(got.contains(&vec![0x90, 0x3B, 0x7F]), "deck A's PLAY lamp on: {got:02X?}");
        assert!(got.contains(&vec![0x90, 0x42, 0x00]), "deck B's PLAY lamp off: {got:02X?}");
        assert!(!got.contains(&vec![0x90, 0x42, 0x7F]));

        // Nothing changed: nothing re-sent.  A restarted hub gets every lamp again.
        a.refresh_leds();
        assert!(hub.recv_return(short).is_empty());
        let hub2 = Hub::new("127.0.0.1:0", vec![a.udp_addr().unwrap()]).unwrap();
        hub2.keepalive();
        std::thread::sleep(Duration::from_millis(100));
        a.refresh_leds();
        assert_eq!(hub2.recv_return(long), vec![vec![0x90, 0x3B, 0x7F]], "the new hub hears the lamp");
    }

    /// The S2 stays plugged into this deck and its mixer half goes on to
    /// Overdeck: a surface with `forward` copies every message it gets,
    /// the deck's own and the mixer's, while the deck still acts on its own.
    /// And `name = "s2"`, `like = "s2"` keeps the preset's controls.
    #[test]
    /// deploy/r36/controllers-s2-pair.toml, the file both R36s of an S2
    /// pair carry: the S2 itself forwarding to whoever Link finds, and the
    /// S2 from the other unit over the network, both two-deck.
    fn the_r36_s2_pair_file_loads() {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/r36/controllers-s2-pair.toml");
        let f = super::super::load(Some(&p));
        let hid = f.surface.iter().find(|s| s.name == "s2").unwrap().midi.clone().unwrap();
        let net = f.surface.iter().find(|s| s.name == "s2-net").unwrap();
        assert_eq!((hid.hid.as_deref(), hid.forward.as_slice()), (Some("s2"), &["auto".to_string()][..]));
        assert_eq!(net.midi.as_ref().unwrap().udp.as_deref(), Some("0.0.0.0:7000"));
        assert!(f.surface.iter().filter(|s| s.name.starts_with("s2")).all(|s| s.decks == Some(2) && !s.button.is_empty()));
    }

    #[test]
    /// `forward = ["auto"]`: no address typed; the messages reach whoever
    /// the deck found on Link, and follow when that changes.
    fn an_auto_forward_goes_where_the_deck_found_others() {
        let other = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        other.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let toml = "[[surface]]\nname = \"s2\"\nlike = \"s2\"\n[surface.midi]\nudp = \"127.0.0.1:0\"\nforward = [\"auto\"]\n";
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("controllers.toml");
        std::fs::write(&p, toml).unwrap();
        let mut f = super::super::load(Some(&p));
        let s = f.surface.drain(..).find(|s| s.name == "s2").unwrap();
        let (tx, _rx) = mpsc::channel();
        let mut m = MidiSurface::new(s, Deck::A, tx, Arc::new(Indicators::default()));
        m.reconcile(&[]);
        set_auto_targets(vec![other.local_addr().unwrap()]);
        let hub = Hub::new("127.0.0.1:0", vec![m.udp_addr().unwrap()]).unwrap();
        let mut buf = [0u8; 64];
        let want = opendeck_midihub::frame(&[0xB2, 1, 0]);
        let mut got = false;
        for _ in 0..20 {
            hub.forward(&[0xB2, 1, 0]);
            match other.recv_from(&mut buf) { Ok((n, _)) if buf[..n] == want[..] => { got = true; break; } _ => {} }
        }
        set_auto_targets(Vec::new());
        assert!(got, "the crossfader reached the deck found on Link");
    }

    #[test]
    fn a_surface_forwards_what_it_gets_and_still_plays_its_deck() {
        let mixer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        mixer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let toml = format!("[[surface]]\nname = \"s2\"\nlike = \"s2\"\n[surface.midi]\nudp = \"127.0.0.1:0\"\nforward = [\"{}\"]\n",
            mixer.local_addr().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("controllers.toml");
        std::fs::write(&p, toml).unwrap();
        let mut f = super::super::load(Some(&p));
        assert_eq!(f.surface.iter().filter(|s| s.name == "s2").count(), 1, "the preset replaced, not opened twice");
        let s = f.surface.drain(..).find(|s| s.name == "s2").unwrap();
        assert!(s.midi.as_ref().unwrap().hid.is_none() && !s.button.is_empty(), "the preset's controls on the new transport");
        let (tx, rx) = mpsc::channel();
        let mut m = MidiSurface::new(s, Deck::A, tx, Arc::new(Indicators::default()));
        m.reconcile(&[]);
        let hub = Hub::new("127.0.0.1:0", vec![m.udp_addr().unwrap()]).unwrap();
        hub.forward(&[0x90, 1, 0x7F]);                   // the s2 preset's PLAY A
        hub.forward(&[0xB2, 1, 0]);                      // the crossfader: not a deck control
        assert!(matches!(next(&rx, Duration::from_secs(2)), Some(CE::PlayPause)), "the deck still plays");
        let mut buf = [0u8; 64];
        let mut got = Vec::new();
        let mut from = None;
        while got.len() < 2 {
            let (n, f) = mixer.recv_from(&mut buf).unwrap();
            from = Some(f);
            if n > 4 { got.push(buf[..n].to_vec()); }   // (keepalives between)
        }
        assert_eq!(got, vec![opendeck_midihub::frame(&[0x90, 1, 0x7F]), opendeck_midihub::frame(&[0xB2, 1, 0])], "both went on to the mixer");
        // A deck fed this way sends its lamps back: they come out here.
        mixer.send_to(&opendeck_midihub::frame(&[0x91, 1, 0x7F]), from.unwrap()).unwrap();
        let mut lamps = Vec::new();
        for _ in 0..200 { lamps = m.fwd.take_lamps(); if !lamps.is_empty() { break; } std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!(lamps, vec![vec![0x91, 1, 0x7F]], "deck B's PLAY lamp, relayed to this controller");
    }

    /// A dual deck (an R36 with the S2): both layers' surfaces in one
    /// process, forwarding off on B.  B is picked and opens its browser;
    /// when it closes, A's picker hears it directly, so the next turn picks
    /// on both.
    #[test]
    fn a_dual_decks_layers_share_the_picker_in_process() {
        let toml = "[[surface]]\nname = \"s2\"\nlike = \"s2\"\ndecks = 2\n[surface.midi]\nudp = \"127.0.0.1:0\"\n";
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("controllers.toml");
        std::fs::write(&p, toml).unwrap();
        let mk = |d: Deck| {
            let s = super::super::load(Some(&p)).surface.into_iter().find(|s| s.name == "s2").unwrap();
            let (tx, rx) = mpsc::channel();
            let ind = Arc::new(Indicators::default());
            let mut m = MidiSurface::new(s, d, tx, Arc::clone(&ind));
            m.reconcile(&[]);
            (m, rx, ind)
        };
        let (mut a, rxa, _ia) = mk(Deck::A);
        let (mut b, rxb, ib) = mk(Deck::B);
        let hub = Hub::new("127.0.0.1:0", vec![a.udp_addr().unwrap(), b.udp_addr().unwrap()]).unwrap();
        let all = |rx: &mpsc::Receiver<Event>| { let mut v = Vec::new(); while let Ok(e) = rx.recv_timeout(Duration::from_millis(150)) { v.push(format!("{e:?}")); } v.join(" ") };
        a.refresh_leds(); b.refresh_leds();
        let _ = (all(&rxa), all(&rxb));
        hub.forward(&[0xB2, 4, 1]);                       // turn: B picked
        hub.forward(&[0x92, 1, 0x7F]); hub.forward(&[0x82, 1, 0]);   // push: B's browser opens
        assert!(all(&rxb).contains("ShowBrowse(true)"));
        let _ = all(&rxa);
        ib.store(super::super::bit::BROWSING);
        b.refresh_leds();
        std::thread::sleep(Duration::from_millis(450));
        ib.store(0);                                      // B loaded a track: its browser closed
        b.refresh_leds();
        hub.forward(&[0xB2, 4, 1]);                       // turn: picks again, on both
        assert!(all(&rxa).contains("BrowsePicked(true)"), "A heard B's browser close and takes the pick");
        assert!(all(&rxb).contains("BrowsePicked(false)"));
    }

    #[test]
    fn a_hub_surface_needs_udp_or_a_port_not_both() {
        assert!(SurfaceFile::parse("[[surface]]\nname = \"x\"\n[surface.midi]\n").is_err());
        assert!(SurfaceFile::parse("[[surface]]\nname = \"x\"\n[surface.midi]\nport = \"a\"\nudp = \":7000\"\n").is_err());
        assert!(SurfaceFile::parse("[[surface]]\nname = \"x\"\n[surface.midi]\nudp = \":7000\"\n").is_ok());
    }
}

/// The S2 MK2, report to deck event: its HID reports through the decoder
/// and the `s2` preset, as the surface thread runs them.
#[cfg(test)]
mod s2_tests {
    use super::*;
    use super::super::config::SurfaceFile;
    use crate::input::ControlEvent as CE;
    use opendeck_midihub::s2::Decoder;

    fn s2(deck: Deck) -> Mapper {
        let text = super::super::PRESETS.iter().find(|(n, _)| *n == "s2").unwrap().1;
        Mapper::new(&SurfaceFile::parse(text).unwrap().surface[0], deck)
    }
    fn short() -> Vec<u8> { let mut r = vec![0u8; 17]; r[0] = 1; r }
    fn long() -> Vec<u8> { let mut r = vec![0u8; 51]; r[0] = 2; r }
    fn run(m: &mut Mapper, d: &mut Decoder, r: &[u8]) -> Vec<CE> {
        d.report(r).iter().flat_map(|msg| decode(m, msg)).filter_map(|e| match e.unmine() { Event::Deck(c) => Some(c), _ => None }).collect()
    }

    #[test]
    fn play_cue_and_pads_reach_their_own_deck() {
        let (mut a, mut b) = (s2(Deck::A), s2(Deck::B));
        let (mut da, mut db) = (Decoder::new(), Decoder::new());
        let mut r = short();
        r[0x0B] = 0x01;                                  // PLAY A, the first thing touched
        assert!(matches!(run(&mut a, &mut da, &r)[..], [CE::PlayPause]));
        assert!(run(&mut b, &mut db, &r).is_empty(), "deck B ignores deck A's PLAY");
        r[0x0B] = 0x02;                                  // PLAY up, CUE A down
        assert!(matches!(run(&mut a, &mut da, &r)[..], [CE::Cue { pressed: true }]));
        r[0x0B] = 0; r[0x09] = 0x01;                     // CUE A up, PLAY B down
        assert!(matches!(run(&mut a, &mut da, &r)[..], [CE::Cue { pressed: false }]));
        assert!(matches!(run(&mut b, &mut db, &{ let mut x = short(); x[0x09] = 0x01; x })[..], [CE::PlayPause]));
    }

    /// One turn of the platter (~1024 ticks, measured 1008 by hand on the
    /// unit) is 1.8 s of jog, 90 of the deck's ticks, however the reports
    /// slice it; a still wheel whose timestamp runs on sends nothing.
    #[test]
    fn one_turn_of_the_jog_is_ninety_deck_ticks() {
        let mut a = s2(Deck::A);
        let mut d = Decoder::new();
        let mut r = short();
        r[3] = 0x11; r[4] = 0x22;
        assert!(run(&mut a, &mut d, &r).is_empty());
        let mut total = 0;
        let mut pos: u8 = 0;
        for i in 0..256 {                                // 1024 ticks, 4 per report
            pos = pos.wrapping_add(4);
            r[1] = pos;
            r[3] = (i as u8).wrapping_mul(7); r[4] = 0x22;   // the timestamp runs
            for e in run(&mut a, &mut d, &r) { if let CE::JogDelta { delta, .. } = e { total += delta; } }
        }
        assert!((88..=92).contains(&total), "one turn = {total} deck ticks");
        r[3] = 0x99;                                     // only the timestamp moves
        assert!(run(&mut a, &mut d, &r).is_empty());
    }

    #[test]
    fn the_tempo_fader_spans_its_twelve_bits() {
        let mut a = s2(Deck::A);
        let mut d = Decoder::new();
        let pos = |a: &mut Mapper, d: &mut Decoder, v: u16| {
            let mut r = long();
            r[0x07..0x09].copy_from_slice(&v.to_le_bytes());
            run(a, d, &r).into_iter().find_map(|e| match e { CE::TempoFader { position } => Some(position), _ => None })
        };
        let lo = pos(&mut a, &mut d, 4).unwrap();         // the ends the unit reached: 4 and 4082
        let hi = pos(&mut a, &mut d, 4082).unwrap();
        let mid = pos(&mut a, &mut d, 2048).unwrap();
        assert!(lo.min(hi) < 0.01 && lo.max(hi) > 0.99, "{lo} {hi}");
        assert!((mid - 0.5).abs() < 0.01, "{mid}");
    }
}
