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
  opendeck-hub --list

  --midi NAME   part of the controller's MIDI port name (default: DJ2Go)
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
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--midi" => midi = args.next().unwrap_or_else(|| die("--midi needs a name")),
            "--to" => {
                let spec = args.next().unwrap_or_else(|| die("--to needs an address"));
                to.push(resolve(&spec).unwrap_or_else(|e| die(&format!("--to {spec}: {e}"))));
            }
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

    // LEDs: whatever the decks send goes out to the controller.
    let out: Arc<Mutex<Option<MidiOutputConnection>>> = Arc::new(Mutex::new(None));
    {
        let (hub, out) = (hub.try_clone().expect("socket"), Arc::clone(&out));
        std::thread::spawn(move || loop {
            for m in hub.recv_return(Duration::from_millis(500)) {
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
