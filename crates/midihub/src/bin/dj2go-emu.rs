//! `dj2go-emu`: a Numark DJ2Go in software, for testing without the hardware.
//!
//! It opens a virtual MIDI port named "DJ2Go Emulator" (ALSA / CoreMIDI) that
//! sends exactly what the controller sends (docs/reference/dj2go-midi-map.md),
//! and a virtual input of the same name that prints the LEDs it is sent.
//! Anything that finds a controller by "DJ2Go" (OpenDeck's preset,
//! opendeck-hub --midi DJ2Go) finds it.
//!
//! Commands, one per line on stdin (or `-c "play A; wait 500; play A"`):
//!
//! ```text
//! play A|B        cue A|B          cue-down A|B   cue-up A|B
//! sync A|B        loop-in A|B      loop-out A|B   load A|B      pfl A|B
//! jog A|B N       (N detents, negative = back)
//! pitch A|B V     vol A|B V        (0..127; pitch 64 = centre)
//! xfader V        master V         phones V
//! browse N        back             enter
//! raw 90 3B 7F    wait MS          quit
//! ```
//!
//! LEDs print as `led PLAY-A on` (unknown notes as raw bytes).

#![cfg_attr(not(unix), allow(dead_code, unused_imports))]

#[cfg(not(unix))]
fn main() { eprintln!("dj2go-emu needs virtual MIDI ports (Linux or macOS)"); }

#[cfg(unix)]
use midir::os::unix::{VirtualInput, VirtualOutput};
#[cfg(unix)]
use midir::{MidiInput, MidiOutput, MidiOutputConnection};
#[cfg(unix)]
use std::io::BufRead;
use std::time::Duration;

#[cfg(unix)]
const NAME: &str = "DJ2Go Emulator";

#[cfg(unix)]
fn main() {
    let mut script = None;
    let mut name = NAME.to_string();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" => script = args.next(),
            "--name" => name = args.next().unwrap_or(name),
            _ => {
                eprintln!("usage: dj2go-emu [--name PORT] [-c \"play A; wait 500; cue A\"]   (else commands on stdin)\n\
                           --name: the port's name (default \"{NAME}\"; one without \"DJ2Go\" in it is\n\
                           found only by opendeck-hub --midi PORT, not by OpenDeck's own preset)");
                std::process::exit(2)
            }
        }
    }
    
    let mut out = MidiOutput::new(name.as_str()).expect("MIDI").create_virtual(name.as_str()).expect("a virtual output port");
    let _leds = MidiInput::new(name.as_str()).expect("MIDI").create_virtual(name.as_str(), |_ts, msg, _| {
        use std::io::Write;
        println!("led {}", led_name(msg));
        let _ = std::io::stdout().flush();
    }, ()).expect("a virtual input port");
    eprintln!("dj2go-emu: \"{name}\" is up");

    let run = |line: &str, out: &mut MidiOutputConnection| -> bool {
        let line = line.trim();
        if line.is_empty() { return true; }
        // A comment is echoed as a marker, so a log can be cut into steps.
        if let Some(c) = line.strip_prefix('#') { use std::io::Write; println!("== {}", c.trim()); let _ = std::io::stdout().flush(); return true; }
        if line == "quit" { return false; }
        if !line.starts_with("wait") { use std::io::Write; println!("> {line}"); let _ = std::io::stdout().flush(); }
        match command(line) {
            Ok(Step::Send(msgs)) => for m in msgs {
                let _ = out.send(&m);
                std::thread::sleep(Duration::from_millis(5));
            },
            Ok(Step::Wait(ms)) => std::thread::sleep(Duration::from_millis(ms)),
            Err(e) => eprintln!("dj2go-emu: {line}: {e}"),
        }
        true
    };
    if let Some(s) = script {
        for l in s.split(';') { if !run(l, &mut out) { return; } }
        std::thread::sleep(Duration::from_millis(300));   // let the last LEDs arrive
        return;
    }
    for l in std::io::stdin().lock().lines().map_while(Result::ok) {
        if !run(&l, &mut out) { return; }
    }
}

#[allow(dead_code)]
enum Step { Send(Vec<Vec<u8>>), Wait(u64) }

/// The deck A / deck B numbers of a per-deck control.
fn per_deck(cmd: &str) -> Option<(u8, u8, &'static str)> {
    Some(match cmd {
        "play" => (0x3B, 0x42, "n"), "cue" => (0x33, 0x3C, "n"), "sync" => (0x40, 0x47, "n"),
        "loop-in" => (0x44, 0x46, "n"), "loop-out" => (0x43, 0x45, "n"), "pfl" => (0x65, 0x66, "n"),
        "cue-down" => (0x33, 0x3C, "d"), "cue-up" => (0x33, 0x3C, "u"),
        "load" => (0x4B, 0x34, "load"),
        "jog" => (0x19, 0x18, "jog"), "pitch" => (0x0D, 0x0E, "cc"), "vol" => (0x08, 0x09, "cc"),
        _ => return None,
    })
}

fn command(line: &str) -> Result<Step, String> {
    let w: Vec<&str> = line.split_whitespace().collect();
    let num = |i: usize| -> Result<i32, String> { w.get(i).ok_or("missing number")?.parse::<i32>().map_err(|e| e.to_string()) };
    let v7 = |i: usize| -> Result<u8, String> { let v = num(i)?; if (0..=127).contains(&v) { Ok(v as u8) } else { Err("0..127".into()) } };
    let rel = |n: i32| -> u8 { if n >= 0 { n.min(63) as u8 } else { (128 + n.max(-63)) as u8 } };
    let press = |n: u8| vec![vec![0x90, n, 0x7F], vec![0x80, n, 0x00]];
    if let Some((a, b, kind)) = per_deck(w[0]) {
        let n = match w.get(1).map(|s| s.to_ascii_uppercase()).as_deref() { Some("A") => a, Some("B") => b, _ => return Err("which deck, A or B?".into()) };
        return Ok(Step::Send(match kind {
            "n" => press(n),
            "d" => vec![vec![0x90, n, 0x7F]],
            "u" => vec![vec![0x80, n, 0x00]],
            "load" => vec![vec![0x80, n, 0x00]],            // LOAD fires on Note Off only
            "jog" => {
                let d = num(2)?;
                // One CC per detent, as the wheel sends while it turns.
                (0..d.unsigned_abs()).map(|_| vec![0xB0, n, rel(d.signum())]).collect()
            }
            _ => vec![vec![0xB0, n, v7(2)?]],
        }));
    }
    Ok(match w[0] {
        "xfader" => Step::Send(vec![vec![0xB0, 0x0A, v7(1)?]]),
        "master" => Step::Send(vec![vec![0xB0, 0x17, v7(1)?]]),
        "phones" => Step::Send(vec![vec![0xB0, 0x0B, v7(1)?]]),
        "browse" => Step::Send(vec![vec![0xB0, 0x1A, rel(num(1)?)]]),
        "back" => Step::Send(vec![vec![0x80, 0x59, 0]]),
        "enter" => Step::Send(vec![vec![0x80, 0x5A, 0]]),
        "wait" => Step::Wait(num(1)?.max(0) as u64),
        "raw" => Step::Send(vec![w[1..].iter().map(|h| u8::from_str_radix(h, 16).map_err(|e| e.to_string())).collect::<Result<_, _>>()?]),
        other => return Err(format!("unknown command {other}")),
    })
}

fn led_name(msg: &[u8]) -> String {
    if msg.len() == 3 && msg[0] & 0xF0 == 0x90 {
        let n = match msg[1] {
            0x3B => "PLAY-A", 0x42 => "PLAY-B", 0x33 => "CUE-A", 0x3C => "CUE-B",
            0x40 => "SYNC-A", 0x47 => "SYNC-B", 0x65 => "PFL-A", 0x66 => "PFL-B",
            _ => return format!("{msg:02X?}"),
        };
        return format!("{n} {}", if msg[2] > 0 { "on" } else { "off" });
    }
    format!("{msg:02X?}")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sent(line: &str) -> Vec<Vec<u8>> { match command(line).unwrap() { Step::Send(m) => m, Step::Wait(_) => panic!() } }

    #[test]
    fn speaks_the_dj2go_map() {
        assert_eq!(sent("play A"), vec![vec![0x90, 0x3B, 0x7F], vec![0x80, 0x3B, 0]]);
        assert_eq!(sent("play b"), vec![vec![0x90, 0x42, 0x7F], vec![0x80, 0x42, 0]]);
        assert_eq!(sent("load B"), vec![vec![0x80, 0x34, 0]]);
        assert_eq!(sent("jog A -2"), vec![vec![0xB0, 0x19, 127]; 2]);
        assert_eq!(sent("pitch B 64"), vec![vec![0xB0, 0x0E, 64]]);
        assert_eq!(sent("xfader 0"), vec![vec![0xB0, 0x0A, 0]]);
        assert_eq!(sent("browse 1"), vec![vec![0xB0, 0x1A, 1]]);
        assert_eq!(sent("raw 90 3B 7F"), vec![vec![0x90, 0x3B, 0x7F]]);
        assert!(command("play").is_err());
        assert_eq!(led_name(&[0x90, 0x3B, 1]), "PLAY-A on");
    }
}
