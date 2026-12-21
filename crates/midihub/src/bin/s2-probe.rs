//! `s2-probe`: watch a Traktor Kontrol S2 MK2 through OpenDeck's decoder.
//!
//! ```text
//! s2-probe            # every control, by name, as it moves (Ctrl-C to stop)
//! s2-probe --raw      # also the report bytes that changed
//! s2-probe --lamps    # light each lamp in turn, named on the terminal
//! ```
//!
//! Linux only (hidraw).  Checks the decoder's map against a real unit: what
//! it prints for each control should be that control.

#[cfg(not(target_os = "linux"))]
fn main() { eprintln!("s2-probe reads hidraw: Linux only"); }

#[cfg(target_os = "linux")]
fn main() {
    use opendeck_midihub::s2::{hidraw, Decoder, Lamps, PID, VID};
    let raw = std::env::args().any(|a| a == "--raw");
    let lamps = std::env::args().any(|a| a == "--lamps");
    let Some(path) = hidraw::find(VID, PID) else { eprintln!("s2-probe: no S2 MK2 (17CC:1320) found"); std::process::exit(1) };
    let (mut rd, mut wr) = hidraw::open(&path).unwrap_or_else(|e| { eprintln!("s2-probe: {}: {e}", path.display()); std::process::exit(1) });
    eprintln!("s2-probe: {}", path.display());

    if lamps {
        let mut l = Lamps::new();
        for r in l.reports() { let _ = wr.send(&r); }
        for (ch, note, name) in LAMP_NAMES {
            eprintln!("lamp: {name}");
            l.midi(&[0x90 | ch, *note, 0x7F]);
            for r in l.reports() { let _ = wr.send(&r); }
            std::thread::sleep(std::time::Duration::from_millis(700));
            l.midi(&[0x80 | ch, *note, 0]);
            for r in l.reports() { let _ = wr.send(&r); }
        }
        return;
    }

    let mut d = Decoder::new();
    let mut prev: [Vec<u8>; 3] = Default::default();
    let mut buf = [0u8; 256];
    loop {
        let n = match rd.next(&mut buf) { Ok(n) => n, Err(e) => { eprintln!("s2-probe: {e}"); return; } };
        let r = &buf[..n];
        if raw {
            let k = usize::from(r[0]).min(2);
            if prev[k].len() == n {
                let diff: Vec<String> = (0..n).filter(|&i| prev[k][i] != r[i]).map(|i| format!("[{i:#04x}] {:02X}->{:02X}", prev[k][i], r[i])).collect();
                if !diff.is_empty() { println!("raw {:#04x}: {}", r[0], diff.join(" ")); }
            } else {
                println!("raw {:#04x} ({n} bytes): {:02X?}", r[0], r);
            }
            prev[k] = r.to_vec();
        }
        for m in d.report(r) { println!("{}", name(&m)); }
    }
}

#[cfg(target_os = "linux")]
const LAMP_NAMES: &[(u8, u8, &str)] = &[
    (0, 1, "PLAY A"), (0, 2, "CUE A"), (0, 3, "SYNC A"), (0, 4, "SHIFT A"),
    (0, 5, "pad 1 A"), (0, 6, "pad 2 A"), (0, 7, "pad 3 A"), (0, 8, "pad 4 A"),
    (0, 9, "LOOP IN A"), (0, 10, "LOOP OUT A"), (0, 11, "REMIX A"), (0, 12, "FLUX A"), (0, 16, "loaded A"), (0, 18, "PFL A"),
    (1, 1, "PLAY B"), (1, 2, "CUE B"), (1, 3, "SYNC B"), (1, 4, "SHIFT B"),
    (1, 5, "pad 1 B"), (1, 6, "pad 2 B"), (1, 7, "pad 3 B"), (1, 8, "pad 4 B"),
    (1, 9, "LOOP IN B"), (1, 10, "LOOP OUT B"), (1, 11, "REMIX B"), (1, 12, "FLUX B"), (1, 16, "loaded B"), (1, 18, "PFL B"),
    (0, 19, "FX1 focus"), (0, 20, "FX1 1"), (0, 21, "FX1 2"), (0, 22, "FX1 3"),
    (1, 19, "FX2 focus"), (1, 20, "FX2 1"), (1, 21, "FX2 2"), (1, 22, "FX2 3"),
    (0, 23, "FX1 on ch A"), (0, 24, "FX2 on ch A"), (1, 23, "FX1 on ch B"), (1, 24, "FX2 on ch B"),
    (2, 1, "USB"),
];

/// A decoded message, named.
fn name(m: &[u8]) -> String {
    let ch = m[0] & 0x0F;
    let side = match ch { 0 => "A", 1 => "B", _ => "" };
    let notes = ["", "PLAY", "CUE", "SYNC", "SHIFT", "pad 1", "pad 2", "pad 3", "pad 4", "LOOP IN", "LOOP OUT", "REMIX", "FLUX",
        "left encoder push", "right encoder push", "jog touch", "LOAD", "top encoder push", "PFL", "FX focus", "FX 1", "FX 2", "FX 3", "FX unit 1 assign", "FX unit 2 assign"];
    let shared_notes = ["", "maximise library", "talkover"];
    let rel = |v: u8| if v < 64 { i32::from(v) } else { i32::from(v) - 128 };
    match (m[0] & 0xF0, ch) {
        (0x90, 2) | (0x80, 2) => format!("{} {}", shared_notes.get(usize::from(m[1])).unwrap_or(&"?"), if m[0] & 0xF0 == 0x90 { "down" } else { "up" }),
        (0x90, _) | (0x80, _) => format!("{} {side} {}", notes.get(usize::from(m[1])).unwrap_or(&"?"), if m[0] & 0xF0 == 0x90 { "down" } else { "up" }),
        (0xB0, 2) => match m[1] { 1 => format!("crossfader {}", m[2]), 2 => format!("cue mix {}", m[2]), 3 => format!("sampler gain {}", m[2]), 4 => format!("browse {:+}", rel(m[2])), c => format!("cc {c} {}", m[2]) },
        (0xB0, _) => match m[1] {
            1 => format!("jog {side} {:+}", rel(m[2])), 2 => format!("left encoder {side} {:+}", rel(m[2])),
            3 => format!("right encoder {side} {:+}", rel(m[2])), 4 => format!("top encoder {side} {:+}", rel(m[2])),
            7 => format!("volume {side} {}", m[2]), 8 => format!("EQ high {side} {}", m[2]), 9 => format!("EQ mid {side} {}", m[2]),
            10 => format!("EQ low {side} {}", m[2]), 11 => format!("FX{} mix {}", ch + 1, m[2]),
            c @ 12..=14 => format!("FX{} knob {} {}", ch + 1, c - 11, m[2]), c => format!("cc {c} {side} {}", m[2]),
        },
        (0xE0, _) => format!("tempo {side} {}", (u16::from(m[2]) << 7 | u16::from(m[1])) >> 2),
        _ => format!("{m:02X?}"),
    }
}
