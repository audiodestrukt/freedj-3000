//! `opendeck-hub`: one MIDI controller, many decks.  See the crate docs.
//!
//! ```text
//! opendeck-hub --midi DJ2Go --to deck-a.local --to deck-b.local --to mixer.local
//! opendeck-hub --list
//! ```
//!
//! The controller may be plugged in before or after the hub starts, and
//! pulled out and back: the hub looks for it every two seconds.

use midir::{MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use opendeck_midihub::{resolve, Hub, KEEPALIVE};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const USAGE: &str = "\
opendeck-hub: send one MIDI controller to several decks over UDP

  opendeck-hub --midi NAME --to HOST[:PORT] [--to HOST[:PORT] ...] [--bind ADDR]
  opendeck-hub --hid s2 --to ...
  opendeck-hub --list

  --midi NAME   part of the controller's MIDI port name (default: DJ2Go)
  --hid s2      a Traktor Kontrol S2 MK2 instead (HID, Linux): sent as the
                MIDI of OpenDeck's s2 preset (decks: like = \"s2\")
  --to HOST     a deck or mixer listening with [surface.midi] udp = \":7000\"
                (port 7000 when left out); give one --to per device
  --bind ADDR   the hub's own address (default: any interface, any port)
  --list        print the MIDI ports and exit
  -v            print every message

Each deck keeps only its own controls (the preset's deck = \"A\" / \"B\"),
and the LEDs the decks send come back to the controller.";

fn main() {
    let mut midi = "DJ2Go".to_string();
    let mut to = Vec::new();
    let mut bind = "0.0.0.0:0".to_string();
    let mut verbose = false;
    let mut hid = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--midi" => midi = args.next().unwrap_or_else(|| die("--midi needs a name")),
            "--to" => {
                let spec = args.next().unwrap_or_else(|| die("--to needs an address"));
                to.push(resolve(&spec).unwrap_or_else(|e| die(&format!("--to {spec}: {e}"))));
            }
            "--hid" => match args.next().as_deref() {
                Some("s2") => hid = true,
                other => die(&format!("--hid {}: the one known is s2 (Traktor Kontrol S2 MK2)", other.unwrap_or(""))),
            },
            "--bind" => bind = args.next().unwrap_or_else(|| die("--bind needs an address")),
            "--list" => { list(); return; }
            "-v" | "--verbose" => verbose = true,
            "-h" | "--help" => { println!("{USAGE}"); return; }
            other => die(&format!("unknown argument {other}\n\n{USAGE}")),
        }
    }
    if to.is_empty() { die(&format!("give at least one --to\n\n{USAGE}")); }

    let hub = Hub::new(&bind, to).unwrap_or_else(|e| die(&format!("cannot bind {bind}: {e}")));
    eprintln!("opendeck-hub: {} → {}", midi,
        hub.targets().iter().map(ToString::to_string).collect::<Vec<_>>().join(", "));
    let hub = Arc::new(hub);
    if hid { run_s2(hub, verbose); }

    // LEDs: whatever the decks send goes out to the controller.
    let out: Arc<Mutex<Option<MidiOutputConnection>>> = Arc::new(Mutex::new(None));
    {
        let (hub, out) = (hub.try_clone().expect("socket"), Arc::clone(&out));
        std::thread::spawn(move || loop {
            for m in hub.recv_return(Duration::from_millis(500)) {
                if opendeck_midihub::is_pick_sync(&m) { hub.forward(&m); continue; }   // deck picker: to every deck
                if verbose { eprintln!("led  {m:02X?}"); }
                if let Some(o) = out.lock().unwrap().as_mut() { let _ = o.send(&m); }
            }
        });
    }

    let mut input: Option<(String, MidiInputConnection<()>)> = None;
    let mut tick: u64 = 0;
    let mut announced = false;
    loop {
        hub.keepalive();
        // Look for the controller every other keepalive (two seconds).
        if tick.is_multiple_of(2) {
            let names = ports();
            if let Some((cur, _)) = &input {
                if !names.iter().any(|n| n == cur) {
                    eprintln!("opendeck-hub: {cur} unplugged");
                    input = None;
                    *out.lock().unwrap() = None;
                }
            }
            if input.is_none() {
                match names.iter().find(|n| n.contains(&midi)) {
                    Some(name) => {
                        if let Some(c) = connect(name, &hub, verbose) {
                            *out.lock().unwrap() = open_out(name, &midi);
                            eprintln!("opendeck-hub: connected to {name}");
                            input = Some((name.clone(), c));
                            announced = false;
                        }
                    }
                    None if !announced => {
                        eprintln!("opendeck-hub: no MIDI port containing {midi:?} yet{}",
                            if names.is_empty() { String::new() } else { format!(" (have: {})", names.join(", ")) });
                        announced = true;
                    }
                    None => {}
                }
            }
        }
        tick += 1;
        std::thread::sleep(KEEPALIVE);
    }
}

fn connect(name: &str, hub: &Arc<Hub>, verbose: bool) -> Option<MidiInputConnection<()>> {
    let mi = MidiInput::new("opendeck-hub").ok()?;
    let port = mi.ports().into_iter().find(|p| mi.port_name(p).ok().as_deref() == Some(name))?;
    let hub = Arc::clone(hub);
    mi.connect(&port, "opendeck-hub-in", move |_ts, msg, _| {
        if verbose { eprintln!("midi {msg:02X?}"); }
        hub.forward(msg);
    }, ()).map_err(|e| eprintln!("opendeck-hub: cannot open {name}: {e}")).ok()
}

/// The controller's LED side: the output port of the same name, else (a
/// software controller whose two ports are separate clients) the first one
/// matching `--midi`.
fn open_out(name: &str, pattern: &str) -> Option<MidiOutputConnection> {
    let mo = MidiOutput::new("opendeck-hub").ok()?;
    let ports = mo.ports();
    let p = ports.iter().find(|p| mo.port_name(p).ok().as_deref() == Some(name))
        .or_else(|| ports.iter().find(|p| mo.port_name(p).is_ok_and(|n| n.contains(pattern) && !n.contains("opendeck-hub"))))?;
    mo.connect(&p, "opendeck-hub-out").ok()
}

fn ports() -> Vec<String> {
    let Ok(mi) = MidiInput::new("opendeck-hub-scan") else { return Vec::new() };
    mi.ports().iter().filter_map(|p| mi.port_name(p).ok()).collect()
}

fn list() {
    let p = ports();
    if p.is_empty() { println!("no MIDI input ports"); }
    for n in p { println!("{n}"); }
}

fn die(msg: &str) -> ! {
    eprintln!("opendeck-hub: {msg}");
    std::process::exit(2)
}

/// `--hid s2`: the S2 MK2's reports, decoded to the s2 preset's MIDI, to
/// every deck; their lamps back to its output reports.  Re-found every two
/// seconds while it is away.
#[cfg(target_os = "linux")]
fn run_s2(hub: Arc<Hub>, verbose: bool) -> ! {
    use opendeck_midihub::s2::{hidraw, Decoder, Lamps, PID, VID};
    let lamps: Arc<Mutex<(Lamps, Option<hidraw::Writer>)>> = Arc::new(Mutex::new((Lamps::new(), None)));
    {
        let (hub, lamps) = (hub.try_clone().expect("socket"), Arc::clone(&lamps));
        std::thread::spawn(move || loop {
            let msgs = hub.recv_return(Duration::from_millis(500));
            let mut g = lamps.lock().unwrap();
            let (l, w) = &mut *g;
            for m in &msgs {
                if opendeck_midihub::is_pick_sync(m) { hub.forward(m); continue; }   // deck picker: to every deck
                if verbose { eprintln!("led  {m:02X?}"); }
                l.midi(m);
            }
            if let Some(w) = w.as_mut() { for r in l.reports() { let _ = w.send(&r); } }
        });
    }
    {
        let hub = Arc::clone(&hub);
        std::thread::spawn(move || loop { hub.keepalive(); std::thread::sleep(KEEPALIVE); });
    }
    let mut announced = false;
    loop {
        let Some(path) = hidraw::find(VID, PID) else {
            if !announced { eprintln!("opendeck-hub: no Traktor Kontrol S2 MK2 yet"); announced = true; }
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let (mut rd, w) = match hidraw::open(&path) {
            Ok(p) => p,
            Err(e) => { if !announced { eprintln!("opendeck-hub: {}: {e}", path.display()); announced = true; } std::thread::sleep(Duration::from_secs(2)); continue; }
        };
        eprintln!("opendeck-hub: S2 MK2 on {}", path.display());
        announced = false;
        {
            let mut g = lamps.lock().unwrap();
            g.0 = Lamps::new();   // every lamp written again
            g.1 = Some(w);
            let (l, w) = &mut *g;
            if let Some(w) = w.as_mut() { for r in l.reports() { let _ = w.send(&r); } }
        }
        let mut dec = Decoder::new();
        let mut buf = [0u8; 256];
        while let Ok(n) = rd.next(&mut buf) {
            for m in dec.report(&buf[..n]) {
                if verbose { eprintln!("s2   {m:02X?}"); }
                hub.forward(&m);
            }
        }
        eprintln!("opendeck-hub: S2 MK2 unplugged");
        lamps.lock().unwrap().1 = None;
    }
}

#[cfg(not(target_os = "linux"))]
fn run_s2(_hub: Arc<Hub>, _verbose: bool) -> ! { die("--hid s2 reads hidraw: Linux only for now") }
