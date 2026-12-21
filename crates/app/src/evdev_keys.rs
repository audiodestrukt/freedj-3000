//! Buttons SDL never reports: a handheld's extra keys read straight from
//! the Linux input device.
//!
//! The TrimUI Brick's two green buttons send KEY_F1 / KEY_F2 (codes 59 /
//! 60) on the same device as the pad ("TRIMUI Player1"), and SDL opens that
//! device as a game controller only, so they never arrive.  Reading the
//! device alongside SDL (no grab) costs nothing and takes nothing from it.
//!
//! ```text
//! OPENDECK_EVDEV_KEYS="TRIMUI Player1:59=loop_in,60=loop_out"
//! ```
//!
//! The device by part of its name, then `code=action` pairs.  Actions:
//! `loop_in`, `loop_out`, `reloop`, `loop4`.  Each press goes to the deck in
//! front, on any screen.

use crate::ControlEvent;

/// One mapped key: its evdev code and what a press does.
#[derive(Clone, Debug)]
pub struct Binding { pub code: u16, pub event: ControlEvent }

/// The setting: the device's name (part of it) and the bindings.  None when
/// it names no device or binds nothing it knows.
pub fn parse(spec: &str) -> Option<(String, Vec<Binding>)> {
    let (dev, keys) = spec.rsplit_once(':')?;
    let dev = dev.trim();
    if dev.is_empty() { return None; }
    let binds: Vec<Binding> = keys.split(',').filter_map(|kv| {
        let (code, action) = kv.split_once('=')?;
        let code = code.trim().parse::<u16>().ok()?;
        let event = match action.trim().to_ascii_lowercase().as_str() {
            "loop_in"  => ControlEvent::LoopIn,
            "loop_out" => ControlEvent::LoopOut,
            "reloop"   => ControlEvent::Reloop,
            "loop4"    => ControlEvent::BeatLoop { beats: 4.0, held: false },
            other => { log::warn!("evdev keys: no action {other:?}"); return None; }
        };
        Some(Binding { code, event })
    }).collect();
    (!binds.is_empty()).then(|| (dev.to_string(), binds))
}

/// Start reading, if OPENDECK_EVDEV_KEYS is set and names a device that is
/// there.  Presses come out of the receiver as the deck's events.
#[cfg(target_os = "linux")]
pub fn start() -> Option<std::sync::mpsc::Receiver<ControlEvent>> {
    let spec = std::env::var("OPENDECK_EVDEV_KEYS").ok()?;
    let (want, binds) = parse(&spec).or_else(|| { log::warn!("evdev keys: can't read {spec:?}"); None })?;
    let path = find(&want).or_else(|| { log::warn!("evdev keys: no input device named like {want:?}"); None })?;
    let mut f = std::fs::File::open(&path).map_err(|e| log::warn!("evdev keys: {}: {e}", path.display())).ok()?;
    log::info!("evdev keys: {} ({want}), {} key(s)", path.display(), binds.len());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("evdev-keys".into()).spawn(move || {
        use std::io::Read;
        const EV_KEY: u16 = 1;
        let size = std::mem::size_of::<libc::input_event>();
        let mut buf = vec![0u8; size * 16];
        loop {
            let n = match f.read(&mut buf) { Ok(0) | Err(_) => return, Ok(n) => n };
            for chunk in buf[..n].chunks_exact(size) {
                // SAFETY: a whole input_event, as the kernel wrote it.
                let ev: libc::input_event = unsafe { std::ptr::read_unaligned(chunk.as_ptr().cast()) };
                if ev.type_ != EV_KEY || ev.value != 1 { continue; }   // presses only (not release, repeat)
                if let Some(b) = binds.iter().find(|b| b.code == ev.code) {
                    if tx.send(b.event.clone()).is_err() { return; }
                }
            }
        }
    }).ok()?;
    Some(rx)
}

#[cfg(not(target_os = "linux"))]
pub fn start() -> Option<std::sync::mpsc::Receiver<ControlEvent>> { None }

/// /dev/input/eventN whose device name contains `want` (case-insensitive).
#[cfg(target_os = "linux")]
fn find(want: &str) -> Option<std::path::PathBuf> {
    let want = want.to_lowercase();
    let mut found: Vec<_> = std::fs::read_dir("/sys/class/input").ok()?.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("event"))
        .filter(|e| std::fs::read_to_string(e.path().join("device/name"))
            .is_ok_and(|n| n.trim().to_lowercase().contains(&want)))
        .map(|e| std::path::Path::new("/dev/input").join(e.file_name()))
        .collect();
    found.sort();
    found.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Brick's setting: its green buttons, F1 / F2, as LOOP IN / OUT.
    #[test]
    fn the_green_buttons_are_loop_in_and_out() {
        let (dev, b) = parse("TRIMUI Player1:59=loop_in,60=loop_out").unwrap();
        assert_eq!(dev, "TRIMUI Player1");
        assert_eq!(b.len(), 2);
        assert!(b[0].code == 59 && matches!(b[0].event, ControlEvent::LoopIn));
        assert!(b[1].code == 60 && matches!(b[1].event, ControlEvent::LoopOut));
        let (_, b) = parse("pad: 1 = reloop , 2=LOOP4").unwrap();
        assert!(matches!(b[0].event, ControlEvent::Reloop));
        assert!(matches!(b[1].event, ControlEvent::BeatLoop { beats, held: false } if beats == 4.0));
        assert!(parse("TRIMUI Player1:59=fly").is_none(), "nothing it knows");
        assert!(parse(":59=loop_in").is_none(), "no device");
        assert!(parse("no colon").is_none());
    }
}
