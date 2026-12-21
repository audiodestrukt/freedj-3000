//! `opendeck --midi-learn`: map a MIDI controller by pressing its controls.
//!
//! Lists the MIDI inputs, lets the user pick one, then walks through the
//! deck's functions — PLAY, CUE, the direction lever, the jog wheel, the
//! tempo fader, hot cues, loops, … — asking for each control in turn.  Enter
//! skips one, `q` saves what has been learned so far.  The result is that
//! controller's `[[surface]]` in `controllers.toml` (the app data dir's, or
//! `--controllers PATH`): written in place of a surface of the same name, or
//! added; the rest of the file is left as it was, and the whole file is
//! checked by the same parser the deck uses before it is saved.
//!
//! What a control is, is read from what it sends: a Note On is a `note`
//! button, a lone Note Off a `note_off` one, a Control Change ≥ 64 a `cc`
//! button.  An encoder is turned clockwise and then counter-clockwise, which
//! tells its `cc_mode` and direction; the tempo fader is pushed to its +
//! end, which tells `invert` (and a second CC moving with it, 32 higher, is
//! its 14-bit LSB).

use super::config::{ActionName, Button, Deck, Encoder, EncoderMode, Fader, Led, Surface, SurfaceFile};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use opendeck_types::time::Instant;
use std::time::Duration;

// ── What the controller sent ─────────────────────────────────────────────────

/// One channel message, decoded.  Everything else (clock, active sensing,
/// SysEx) is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msg {
    NoteOn { ch: u8, note: u8 },
    NoteOff { ch: u8, note: u8 },
    Cc { ch: u8, cc: u8, value: u8 },
    /// Pitch Bend, signed -8192..8191 (0 = centre).
    Bend { ch: u8, value: i32 },
}

pub fn decode(bytes: &[u8]) -> Option<Msg> {
    let (&status, rest) = bytes.split_first()?;
    let ch = status & 0x0F;
    match (status & 0xF0, rest) {
        (0x90, [n, v, ..]) if *v > 0 => Some(Msg::NoteOn { ch, note: *n }),
        (0x90, [n, _, ..]) | (0x80, [n, _, ..]) => Some(Msg::NoteOff { ch, note: *n }),
        (0xB0, [c, v, ..]) => Some(Msg::Cc { ch, cc: *c, value: *v }),
        (0xE0, [l, m, ..]) => Some(Msg::Bend { ch, value: (((*m as i32) << 7) | *l as i32) - 8192 }),
        _ => None,
    }
}

/// A control's address: its message kind, number and channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Note(u8, u8),
    NoteOff(u8, u8),
    Cc(u8, u8),
}

impl Source {
    fn label(self) -> String {
        match self {
            Source::Note(n, ch) => format!("note 0x{n:02X} on channel {}", ch + 1),
            Source::NoteOff(n, ch) => format!("note off 0x{n:02X} on channel {}", ch + 1),
            Source::Cc(c, ch) => format!("CC 0x{c:02X} on channel {}", ch + 1),
        }
    }
    /// The same physical control (a note's on and off are one).
    fn same_control(self, m: Msg) -> bool {
        match (self, m) {
            (Source::Note(n, c) | Source::NoteOff(n, c), Msg::NoteOn { ch, note } | Msg::NoteOff { ch, note }) => n == note && c == ch,
            (Source::Cc(n, c), Msg::Cc { ch, cc, .. }) => n == cc && c == ch,
            _ => false,
        }
    }
}

/// What a button step makes of a message: a Note On is a `note` button, a
/// Note Off with no Note On before it in this step a `note_off` one (a lever
/// moved back, or a DJ2Go-style button), a CC at 64 or more a `cc` button.
/// CCs already learned as an encoder or fader are not buttons.
pub fn as_button(m: Msg, continuous: &[(u8, u8)]) -> Option<Source> {
    match m {
        Msg::NoteOn { ch, note } => Some(Source::Note(note, ch)),
        Msg::NoteOff { ch, note } => Some(Source::NoteOff(note, ch)),
        Msg::Cc { ch, cc, value } if value >= 64 && !continuous.contains(&(cc, ch)) => Some(Source::Cc(cc, ch)),
        _ => None,
    }
}

/// An encoder's `cc_mode` and `reverse`, from the values it sent turned
/// clockwise (`cw`) and counter-clockwise (`ccw`).  None when the two turns
/// look alike (an absolute knob, or one direction missing).
pub fn encoder_mode(cw: &[u8], ccw: &[u8]) -> Option<(EncoderMode, bool)> {
    let med = |v: &[u8]| -> Option<u8> {
        let mut v: Vec<u8> = v.iter().copied().filter(|&x| x != 64 && x != 0).collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied()
    };
    let (a, b) = (med(cw)?, med(ccw)?);
    if (a > 64) == (b > 64) { return None; }
    let (lo, hi) = if a < 64 { (a, b) } else { (b, a) };
    let mode = if lo >= 48 && hi <= 80 { EncoderMode::Offset64 }       // both sides hug 64
               else if hi >= 96 { EncoderMode::TwosComplement }        // −1 is 127
               else { EncoderMode::SignBit };                          // −1 is 65
    let steps = |v: u8| match mode {
        EncoderMode::TwosComplement => if v < 64 { v as i32 } else { v as i32 - 128 },
        EncoderMode::Offset64 => v as i32 - 64,
        EncoderMode::SignBit => if v & 0x40 != 0 { -((v & 0x3F) as i32) } else { v as i32 },
    };
    Some((mode, steps(a) < 0))
}

/// A fader's CC (and its 14-bit LSB) from the CCs that moved: a pair n and
/// n + 32 is a 14-bit fader, MSB n.
pub fn fader_ccs(seen: &[(u8, u8)]) -> Option<(u8, u8, Option<u8>)> {
    let &(first, ch) = seen.first()?;
    for &(c, ch2) in seen {
        if ch2 != ch { continue; }
        if seen.contains(&(c + 32, ch)) && c < 32 { return Some((c, ch, Some(c + 32))); }
    }
    let msb = if first >= 32 && seen.contains(&(first - 32, ch)) { first - 32 } else { first };
    Some((msb, ch, None))
}

// ── The functions to learn ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind { Button, Encoder, Fader }

#[derive(Debug, Clone, Copy)]
struct Step {
    title: &'static str,
    /// What to do, after "press it" / "turn it" for the kind.
    how: &'static str,
    kind: Kind,
    action: ActionName,
    slot: Option<u8>,
    beats: Option<f32>,
}

const fn b(title: &'static str, how: &'static str, action: ActionName) -> Step {
    Step { title, how, kind: Kind::Button, action, slot: None, beats: None }
}

fn steps() -> Vec<Step> {
    use ActionName as A;
    let mut v = vec![
        b("PLAY / PAUSE", "", A::PlayPause),
        b("CUE", "", A::Cue),
        b("SLIP REV", "hold the direction lever at SLIP REV (or press the SLIP REV button)", A::SlipReverse),
        b("REV", "move the direction lever to REV and leave it there (or press REV)", A::Reverse),
        b("FWD (back to normal play)", "move the lever back to FWD", A::Forward),
        Step { title: "PLATTER (scratch)", how: "spin the top of the platter", kind: Kind::Encoder, action: A::Jog, slot: None, beats: None },
        Step { title: "JOG RING (nudge)", how: "turn the jog wheel by its outer ring, not touching the top", kind: Kind::Encoder, action: A::Jog, slot: None, beats: None },
        b("PLATTER TOUCH", "rest your hand on top of the platter, then lift it", A::JogTouch),
        b("JOG MODE (VINYL / CDJ)", "", A::JogMode),
        Step { title: "TEMPO fader", how: "move it from end to end, then leave it at its + (faster) end", kind: Kind::Fader, action: A::Tempo, slot: None, beats: None },
        b("MASTER TEMPO (key lock)", "", A::KeyLock),
        b("BEAT SYNC", "", A::Sync),
        b("MASTER", "", A::Master),
        b("SLIP", "", A::Slip),
        b("QUANTIZE", "", A::Quantize),
    ];
    const HOT: [&str; 8] = ["HOT CUE A", "HOT CUE B", "HOT CUE C", "HOT CUE D", "HOT CUE E", "HOT CUE F", "HOT CUE G", "HOT CUE H"];
    for (i, t) in HOT.iter().enumerate() {
        v.push(Step { title: *t, how: "", kind: Kind::Button, action: A::HotCue, slot: Some(i as u8), beats: None });
    }
    v.extend([
        b("LOOP IN / CUE IN", "", A::LoopIn),
        b("LOOP OUT", "", A::LoopOut),
        b("RELOOP / EXIT", "", A::Reloop),
        Step { title: "4-BEAT LOOP", how: "", kind: Kind::Button, action: A::BeatLoop, slot: None, beats: Some(4.0) },
        Step { title: "8-BEAT LOOP", how: "", kind: Kind::Button, action: A::BeatLoop, slot: None, beats: Some(8.0) },
        b("BEAT JUMP ◀", "", A::BeatJumpBack),
        b("BEAT JUMP ▶", "", A::BeatJumpForward),
        b("CALL ◀ (memory)", "", A::MemoryPrev),
        b("CALL ▶ (memory)", "", A::MemoryNext),
        b("MEMORY", "", A::MemorySet),
        b("DELETE (memory)", "", A::MemoryDelete),
        Step { title: "BROWSE knob", how: "turn it", kind: Kind::Encoder, action: A::Browse, slot: None, beats: None },
        b("LOAD (knob push)", "", A::Load),
        b("BACK", "", A::Back),
        b("SHIFT", "", A::Shift),
    ]);
    v
}

// ── What was learned, as the config's own tables ─────────────────────────────

/// A learned binding: the step it answers and the control.
enum Learned { Button(Button), Encoder(Encoder), Fader(Fader) }

fn button(s: &Step, src: Source, deck: Option<Deck>) -> Button {
    let (mut note, mut note_off, mut cc, ch) = (None, None, None, match src { Source::Note(_, c) | Source::NoteOff(_, c) | Source::Cc(_, c) => c });
    match src { Source::Note(n, _) => note = Some(n), Source::NoteOff(n, _) => note_off = Some(n), Source::Cc(c, _) => cc = Some(c) }
    Button { note, note_off, cc, channel: Some(ch), pin: None, action: s.action, slot: s.slot, beats: s.beats,
             step: None, delta: None, name: None, mode: None, shift: false, deck }
}

// ── Rendering ────────────────────────────────────────────────────────────────

fn snake<T: std::fmt::Debug>(v: T) -> String {
    let d = format!("{v:?}");
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if c.is_uppercase() && i > 0 { out.push('_'); }
        out.push(c.to_ascii_lowercase());
    }
    out
}

fn hex(v: u8) -> String { format!("0x{v:02X}") }
fn q(s: &str) -> String { format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")) }

fn render_button(b: &Button, title: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(t) = title { s += &format!("# {t}\n"); }
    s += "[[surface.button]]\n";
    if let Some(v) = b.note { s += &format!("note = {}\n", hex(v)); }
    if let Some(v) = b.note_off { s += &format!("note_off = {}\n", hex(v)); }
    if let Some(v) = b.cc { s += &format!("cc = {}\n", hex(v)); }
    if let Some(v) = b.pin { s += &format!("pin = {v}\n"); }
    if let Some(v) = b.channel { s += &format!("channel = {v}\n"); }
    s += &format!("action = {}\n", q(&snake(b.action)));
    if let Some(v) = b.slot { s += &format!("slot = {v}\n"); }
    if let Some(v) = b.beats { s += &format!("beats = {v:?}\n"); }
    if let Some(v) = b.step { s += &format!("step = {v}\n"); }
    if let Some(v) = b.delta { s += &format!("delta = {v:?}\n"); }
    if let Some(v) = b.name { s += &format!("name = {}\n", q(&snake(v))); }
    if let Some(v) = b.mode { s += &format!("mode = {}\n", q(&snake(v))); }
    if b.shift { s += "shift = true\n"; }
    if let Some(d) = b.deck { s += &format!("deck = \"{d:?}\"\n"); }
    s
}

fn render_encoder(e: &Encoder, title: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(t) = title { s += &format!("# {t}\n"); }
    s += "[[surface.encoder]]\n";
    if let Some(v) = e.cc { s += &format!("cc = {}\n", hex(v)); }
    if let Some([a, b]) = e.pins { s += &format!("pins = [{a}, {b}]\n"); }
    if let Some(v) = e.channel { s += &format!("channel = {v}\n"); }
    if e.cc.is_some() { s += &format!("cc_mode = {}\n", q(&snake(e.cc_mode))); }
    if e.pins.is_some() && e.steps_per_detent != 4 { s += &format!("steps_per_detent = {}\n", e.steps_per_detent); }
    if e.reverse { s += "reverse = true\n"; }
    if e.scale != 1.0 { s += &format!("scale = {:?}\n", e.scale); }
    s += &format!("action = {}\n", q(&snake(e.action)));
    if let Some(v) = e.beats { s += &format!("beats = {v:?}\n"); }
    if let Some(v) = e.step { s += &format!("step = {v}\n"); }
    if let Some(v) = e.delta { s += &format!("delta = {v:?}\n"); }
    if e.shift { s += "shift = true\n"; }
    if let Some(d) = e.deck { s += &format!("deck = \"{d:?}\"\n"); }
    s
}

fn render_fader(f: &Fader, title: Option<&str>) -> String {
    let mut s = String::new();
    if let Some(t) = title { s += &format!("# {t}\n"); }
    s += "[[surface.fader]]\n";
    if let Some(v) = f.cc { s += &format!("cc = {}\n", hex(v)); }
    if let Some(v) = f.cc_lsb { s += &format!("cc_lsb = {}\n", hex(v)); }
    if f.pitch_bend { s += "pitch_bend = true\n"; }
    if let Some([a, b]) = f.bend_range { s += &format!("bend_range = [{a}, {b}]\n"); }
    if let Some(v) = f.channel { s += &format!("channel = {v}\n"); }
    if f.invert { s += "invert = true\n"; }
    if !f.center_detent { s += "center_detent = false\n"; }
    s += &format!("action = {}\n", q(&snake(f.action)));
    if let Some(d) = f.deck { s += &format!("deck = \"{d:?}\"\n"); }
    s
}

fn render_led(l: &Led) -> String {
    let mut s = String::from("[[surface.led]]\n");
    if let Some(v) = l.note { s += &format!("note = {}\n", hex(v)); }
    if let Some(v) = l.cc { s += &format!("cc = {}\n", hex(v)); }
    if let Some(v) = l.pin { s += &format!("pin = {v}\n"); }
    if l.channel != 0 { s += &format!("channel = {}\n", l.channel); }
    if l.on != 127 { s += &format!("on = {}\n", l.on); }
    if l.off != 0 { s += &format!("off = {}\n", l.off); }
    if !l.active_low { s += "active_low = false\n"; }
    s += &format!("shows = {}\n", q(&snake(l.shows)));
    if let Some(v) = l.blink_on { s += &format!("blink_on = {}\n", q(&snake(v))); }
    if let Some(d) = l.deck { s += &format!("deck = \"{d:?}\"\n"); }
    s
}

/// The `[[surface]]` text for a MIDI controller: what was learned, with the
/// controls of an earlier surface of that name that were not learned again
/// (`keep`) and its LEDs.
fn render_surface(name: &str, port: &str, learned: &[(Step, Learned)], keep: Option<&Surface>) -> String {
    let mut s = format!("# Learned with `opendeck --midi-learn`.\n[[surface]]\nname = {}\n\n[surface.midi]\nport = {}\n", q(name), q(port));
    for (step, l) in learned {
        s.push('\n');
        s += &match l {
            Learned::Button(b) => render_button(b, Some(step.title)),
            Learned::Encoder(e) => render_encoder(e, Some(step.title)),
            Learned::Fader(f) => render_fader(f, Some(step.title)),
        };
    }
    if let Some(old) = keep {
        let relearned = |a: ActionName, slot: Option<u8>, beats: Option<f32>| learned.iter().any(|(st, _)| st.action == a && st.slot == slot && st.beats == beats);
        let kept_b: Vec<&Button> = old.button.iter().filter(|b| !relearned(b.action, b.slot, b.beats)).collect();
        let kept_e: Vec<&Encoder> = old.encoder.iter().filter(|e| !relearned(e.action, None, e.beats)).collect();
        let kept_f: Vec<&Fader> = old.fader.iter().filter(|f| !relearned(f.action, None, None)).collect();
        if !(kept_b.is_empty() && kept_e.is_empty() && kept_f.is_empty() && old.led.is_empty()) {
            s += "\n# ── Kept from before ──\n";
        }
        for b in kept_b { s.push('\n'); s += &render_button(b, None); }
        for e in kept_e { s.push('\n'); s += &render_encoder(e, None); }
        for f in kept_f { s.push('\n'); s += &render_fader(f, None); }
        for l in &old.led { s.push('\n'); s += &render_led(l); }
    }
    s
}

/// `file` with the `[[surface]]` named `name` replaced by `block`, or with
/// `block` added at the end.  Everything else stays as it was, comments
/// included.
pub fn splice(file: &str, name: &str, block: &str) -> String {
    // Split at each `[[surface]]` header; part 0 is what comes before the first.
    let mut parts: Vec<String> = vec![String::new()];
    for line in file.split_inclusive('\n') {
        if line.trim_start().starts_with("[[surface]]") { parts.push(String::new()); }
        parts.last_mut().expect("never empty").push_str(line);
    }
    let named = |p: &str| p.lines().any(|l| {
        let l = l.trim();
        l.strip_prefix("name").map(|r| r.trim_start()).and_then(|r| r.strip_prefix('=')).map(|r| r.trim())
            .is_some_and(|v| v.trim_matches('"') == name && v.starts_with('"'))
    });
    let mut out = String::new();
    let mut done = false;
    for (i, p) in parts.iter().enumerate() {
        if i > 0 && !done && named(p) {
            // A comment that heads this surface (`# Learned with …`) sits at the
            // end of the part before; drop the stale one.
            let trail = out.rfind("# Learned with `opendeck --midi-learn`.\n").filter(|&at| out[at..].lines().count() == 1);
            if let Some(at) = trail { out.truncate(at); }
            out += block;
            if !block.ends_with('\n') { out.push('\n'); }
            // Keep the blank line before whatever follows.
            out.push('\n');
            done = true;
        } else {
            out += p;
        }
    }
    if !done {
        if !out.is_empty() && !out.ends_with("\n\n") { out += if out.ends_with('\n') { "\n" } else { "\n\n" }; }
        out += block;
    }
    out
}

/// A surface name from a port name: "DDJ-400:DDJ-400 MIDI 1 28:0" → "ddj-400".
fn surface_name(port: &str) -> String {
    let base = port.split(':').next().unwrap_or(port);
    let s: String = base.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "controller".into() } else { s }
}

/// The part of a port name to match: without ALSA's client:port numbers,
/// which change from boot to boot.
fn port_match(port: &str) -> String {
    let t = port.trim();
    match t.rsplit_once(' ') {
        Some((head, tail)) if tail.split(':').count() == 2 && tail.split(':').all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())) => head.trim().to_string(),
        _ => t.to_string(),
    }
}

// ── The interactive part ─────────────────────────────────────────────────────

enum In { Midi(Msg), Line(String) }

/// What a step's wait ended with.
enum Got<T> { Some(T), Skip, Quit }

struct Session {
    rx: Receiver<In>,
    /// CCs already learned as encoders or faders: not buttons.
    continuous: Vec<(u8, u8)>,
    /// Channels whose Pitch Bend is already a fader.
    bends: Vec<u8>,
    /// Controls already bound, to warn about a second use.
    used: Vec<(Source, &'static str)>,
    /// Notes pressed in a step whose release has not come yet (a lever left
    /// at REV, a button held long): their Note Off is that release, not a
    /// `note_off` button — except where the release is the answer (FWD).
    down: Vec<(u8, u8)>,
}

impl Session {
    /// Wait for a line or a MIDI message.
    fn next(&self) -> Result<In> { self.rx.recv().context("input closed") }

    /// Ignore whatever arrives for `quiet` (the release of the control just
    /// learned, a knob still turning), at most `cap` in all.
    fn settle(&self, quiet: Duration, cap: Duration) {
        let end = Instant::now() + cap;
        while Instant::now() < end {
            match self.rx.recv_timeout(quiet) {
                Ok(In::Line(_)) | Ok(In::Midi(_)) => continue,
                Err(RecvTimeoutError::Timeout) | Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn line_means<T>(l: &str) -> Option<Got<T>> {
        match l.trim() {
            "" => Some(Got::Skip),
            "q" | "Q" => Some(Got::Quit),
            _ => None,
        }
    }

    /// `release_ok`: the Note Off of a note still down answers this step
    /// (the lever moved back to FWD from REV).
    fn button(&mut self, title: &'static str, release_ok: bool) -> Result<Got<Source>> {
        loop {
            match self.next()? {
                In::Line(l) => if let Some(g) = Self::line_means(&l) { return Ok(g) } else { println!("  (Enter skips, q saves and stops)"); },
                In::Midi(m) => {
                    if let Msg::NoteOff { ch, note } = m {
                        if let Some(i) = self.down.iter().position(|&d| d == (note, ch)) {
                            self.down.remove(i);
                            if !release_ok { continue; }
                        }
                    }
                    let Some(src) = as_button(m, &self.continuous) else { continue };
                    if let Some((_, other)) = self.used.iter().find(|(s, _)| *s == src) {
                        println!("  That is {} — already {other}. Press another control, or Enter to skip.", src.label());
                        self.settle(Duration::from_millis(300), Duration::from_millis(1500));
                        continue;
                    }
                    self.used.push((src, title));
                    // Its release is not the next answer: wait for it (a held
                    // SLIP REV), or remember it is still down (a lever left at
                    // REV) when it has not come in 3 s.
                    let end = Instant::now() + Duration::from_secs(3);
                    let mut released = matches!(src, Source::NoteOff(..));
                    while !released && Instant::now() < end {
                        match self.rx.recv_timeout(Duration::from_millis(100)) {
                            Ok(In::Midi(m)) if src.same_control(m) =>
                                released = matches!(m, Msg::NoteOff { .. }) || matches!(m, Msg::Cc { value, .. } if value < 64),
                            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    }
                    if !released { if let Source::Note(n, ch) = src { self.down.push((n, ch)); } }
                    self.settle(Duration::from_millis(250), Duration::from_millis(1000));
                    return Ok(Got::Some(src));
                }
            }
        }
    }

    /// Collect the values of the first CC that moves, until it rests.
    fn turn(&self, want: Option<(u8, u8)>) -> Result<Got<((u8, u8), Vec<u8>)>> {
        let (key, first) = loop {
            match self.next()? {
                In::Line(l) => if let Some(g) = Self::line_means(&l) { return Ok(g) },
                In::Midi(Msg::Cc { ch, cc, value }) if want.is_none_or(|w| w == (cc, ch)) => break ((cc, ch), value),
                In::Midi(_) => {}
            }
        };
        let mut vals = vec![first];
        let end = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < end {
            match self.rx.recv_timeout(Duration::from_millis(400)) {
                Ok(In::Midi(Msg::Cc { ch, cc, value })) if (cc, ch) == key => vals.push(value),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        Ok(Got::Some((key, vals)))
    }

    fn encoder(&mut self, s: &Step, deck: Option<Deck>, jog_ccs: &[(u8, u8)]) -> Result<Got<Encoder>> {
        println!("  Turn it CLOCKWISE (Enter = skip, q = save and stop) …");
        let (key, cw) = match self.turn(None)? { Got::Some(v) => v, Got::Skip => return Ok(Got::Skip), Got::Quit => return Ok(Got::Quit) };
        if s.action == ActionName::Jog && jog_ccs.contains(&key) {
            println!("  CC 0x{:02X} on channel {} — the same control as the platter: one binding covers both.", key.0, key.1 + 1);
            self.settle(Duration::from_millis(400), Duration::from_millis(2000));
            return Ok(Got::Skip);
        }
        self.settle(Duration::from_millis(400), Duration::from_millis(2000));
        println!("  CC 0x{:02X} on channel {}. Now turn it COUNTER-CLOCKWISE …", key.0, key.1 + 1);
        let ccw = match self.turn(Some(key))? { Got::Some((_, v)) => v, Got::Skip => return Ok(Got::Skip), Got::Quit => return Ok(Got::Quit) };
        self.settle(Duration::from_millis(400), Duration::from_millis(2000));
        let (mode, reverse) = encoder_mode(&cw, &ccw).unwrap_or_else(|| {
            println!("  (Could not tell its encoding from {cw:?} / {ccw:?}; using twos_complement — change cc_mode in the file if it runs wrong.)");
            (EncoderMode::TwosComplement, false)
        });
        println!("  → {} {}", snake(mode), if reverse { "(reversed)" } else { "" });
        self.continuous.push(key);
        Ok(Got::Some(Encoder { cc: Some(key.0), channel: Some(key.1), cc_mode: mode, pins: None, steps_per_detent: 4,
                              reverse, scale: 1.0, action: s.action, beats: s.beats, step: None, delta: None, shift: false, deck }))
    }

    fn fader(&mut self, s: &Step, deck: Option<Deck>) -> Result<Got<Fader>> {
        // The first fader message decides what it is: a CC (7- or 14-bit)
        // or Pitch Bend.
        let mut seen: Vec<(u8, u8)> = Vec::new();
        let mut last: Vec<((u8, u8), u8)> = Vec::new();
        let mut bend: Option<(u8, i32, i32, i32)> = None;   // channel, min, max, last
        loop {
            match self.next()? {
                In::Line(l) => if let Some(g) = Self::line_means(&l) { return Ok(g) },
                In::Midi(Msg::Cc { ch, cc, value }) if !self.continuous.contains(&(cc, ch)) => {
                    seen.push((cc, ch)); last.push(((cc, ch), value)); break;
                }
                In::Midi(Msg::Bend { ch, value }) if !self.bends.contains(&ch) => { bend = Some((ch, value, value, value)); break; }
                In::Midi(_) => {}
            }
        }
        // Until it has rested 1.5 s (end to end and back takes a while).
        let end = Instant::now() + Duration::from_secs(15);
        while Instant::now() < end {
            match self.rx.recv_timeout(Duration::from_millis(1500)) {
                Ok(In::Midi(Msg::Cc { ch, cc, value })) if bend.is_none() && !self.continuous.contains(&(cc, ch)) => {
                    if !seen.contains(&(cc, ch)) { seen.push((cc, ch)); }
                    last.retain(|(k, _)| *k != (cc, ch));
                    last.push(((cc, ch), value));
                }
                Ok(In::Midi(Msg::Bend { ch, value })) => if let Some((c, lo, hi, at)) = bend.as_mut() {
                    if *c == ch { *lo = (*lo).min(value); *hi = (*hi).max(value); *at = value; }
                },
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if let Some((ch, lo, hi, at)) = bend {
            // Position 0 is the + end (input::fader_to_speed): the end it
            // rests nearer now comes first.
            let range = if (at - lo).abs() <= (hi - at).abs() { [lo, hi] } else { [hi, lo] };
            println!("  Pitch Bend on channel {}, {} at the + end, {} at the other", ch + 1, range[0], range[1]);
            if hi - lo < 256 { println!("  (It moved only {lo}..{hi}: if it did not go end to end, learn it again.)"); }
            self.bends.push(ch);
            return Ok(Got::Some(Fader { cc: None, cc_lsb: None, pitch_bend: true, bend_range: Some(range), channel: Some(ch),
                                        invert: false, center_detent: true, action: s.action, deck }));
        }
        let (cc, ch, lsb) = fader_ccs(&seen).expect("one seen");
        let at = last.iter().find(|(k, _)| *k == (cc, ch)).map(|(_, v)| *v).unwrap_or(0);
        // Position 0 is the + end (input::fader_to_speed); the fader resting
        // near 127 there runs the other way round.
        let invert = at > 64;
        println!("  CC 0x{cc:02X} on channel {}{}{}", ch + 1, lsb.map_or(String::new(), |l| format!(", 14-bit with LSB 0x{l:02X}")),
                 if invert { ", inverted" } else { "" });
        self.continuous.push((cc, ch));
        if let Some(l) = lsb { self.continuous.push((l, ch)); }
        Ok(Got::Some(Fader { cc: Some(cc), cc_lsb: lsb, pitch_bend: false, bend_range: None, channel: Some(ch), invert,
                             center_detent: true, action: s.action, deck }))
    }
}

fn prompt(text: &str) -> Result<String> {
    use std::io::Write;
    print!("{text}");
    std::io::stdout().flush()?;
    let mut l = String::new();
    std::io::stdin().read_line(&mut l)?;
    Ok(l.trim().to_string())
}

/// `opendeck --midi-learn [--controllers PATH] [--deck A|B]`.
#[cfg(not(target_os = "android"))]
pub fn run(file: Option<&Path>, deck: Option<Deck>) -> Result<()> {
    use midir::MidiInput;

    let path: PathBuf = file.map(Path::to_path_buf).unwrap_or_else(super::default_path);
    let mi = MidiInput::new("opendeck-learn").context("MIDI is not available")?;
    let ports = mi.ports();
    let names: Vec<String> = ports.iter().map(|p| mi.port_name(p).unwrap_or_else(|_| "?".into())).collect();
    if names.is_empty() { bail!("no MIDI input found — plug the controller in and run this again"); }

    println!("OpenDeck MIDI learn — writes {}\n", path.display());
    println!("MIDI inputs:");
    for (i, n) in names.iter().enumerate() { println!("  {}. {n}", i + 1); }
    let pick = loop {
        let a = prompt(&format!("Which one? [1-{}, Enter = 1]: ", names.len()))?;
        if a.is_empty() { break 0; }
        match a.parse::<usize>() { Ok(n) if (1..=names.len()).contains(&n) => break n - 1, _ => println!("  A number from 1 to {}.", names.len()) }
    };
    let port_name = names[pick].clone();
    let matcher = port_match(&port_name);

    let existing_text = std::fs::read_to_string(&path).unwrap_or_default();
    let existing = if existing_text.trim().is_empty() { SurfaceFile::default() } else {
        SurfaceFile::parse(&existing_text).with_context(|| format!("{} does not parse; fix it first", path.display()))?
    };
    let default_name = existing.surface.iter().find(|s| s.midi.as_ref().is_some_and(|m| !m.port.is_empty() && port_name.contains(&m.port))).map(|s| s.name.clone())
        .unwrap_or_else(|| surface_name(&port_name));
    let a = prompt(&format!("Name for this controller [{default_name}]: "))?;
    let name = if a.is_empty() { default_name } else { a };
    let old = existing.surface.iter().find(|s| s.name == name).cloned();
    if old.is_some() {
        println!("  {name} is in the file already: what you learn now replaces those functions; what you skip keeps its old binding.");
    }

    // MIDI and the keyboard, on one channel.
    let (tx, rx) = mpsc::channel::<In>();
    let mtx = tx.clone();
    let _conn = mi.connect(&ports[pick], "opendeck-learn", move |_, bytes, _| {
        if let Some(m) = decode(bytes) { let _ = mtx.send(In::Midi(m)); }
    }, ()).map_err(|e| anyhow::anyhow!("cannot open {port_name}: {e}"))?;
    std::thread::spawn(move || {
        let mut l = String::new();
        while std::io::stdin().read_line(&mut l).is_ok_and(|n| n > 0) {
            if tx.send(In::Line(std::mem::take(&mut l))).is_err() { break; }
        }
    });

    println!("\nFor each function, use the control on the controller.  Enter skips it, q saves and stops.\n");
    let learned = learn_steps(&mut Session::new(rx), &steps(), deck)?;
    save(&path, &existing_text, &name, &matcher, &learned, old.as_ref(), deck)
}

impl Session {
    fn new(rx: Receiver<In>) -> Self {
        Session { rx, continuous: Vec::new(), bends: Vec::new(), used: Vec::new(), down: Vec::new() }
    }
}

/// Walk `all` in turn, each answered from the session's MIDI and keyboard
/// input, until the last or a `q`.
fn learn_steps(sess: &mut Session, all: &[Step], deck: Option<Deck>) -> Result<Vec<(Step, Learned)>> {
    let mut learned: Vec<(Step, Learned)> = Vec::new();
    let mut jog_ccs: Vec<(u8, u8)> = Vec::new();
    'steps: for (i, s) in all.iter().enumerate() {
        let how = if !s.how.is_empty() { s.how } else { match s.kind { Kind::Button => "press it", Kind::Encoder => "turn it", Kind::Fader => "move it" } };
        println!("[{:>2}/{}] {} — {how}", i + 1, all.len(), s.title);
        // A step starts clean: nothing from the last one carries over.
        sess.settle(Duration::from_millis(150), Duration::from_millis(600));
        let got = match s.kind {
            Kind::Button => match sess.button(s.title, s.action == ActionName::Forward)? {
                Got::Some(src) => { println!("  → {}", src.label()); Got::Some(Learned::Button(button(s, src, deck))) }
                Got::Skip => Got::Skip, Got::Quit => Got::Quit,
            },
            Kind::Encoder => match sess.encoder(s, deck, &jog_ccs)? {
                Got::Some(e) => {
                    if s.action == ActionName::Jog { jog_ccs.push((e.cc.unwrap_or(0), e.channel.unwrap_or(0))); }
                    Got::Some(Learned::Encoder(e))
                }
                Got::Skip => Got::Skip, Got::Quit => Got::Quit,
            },
            Kind::Fader => match sess.fader(s, deck)? {
                Got::Some(f) => Got::Some(Learned::Fader(f)), Got::Skip => Got::Skip, Got::Quit => Got::Quit,
            },
        };
        match got {
            Got::Some(l) => learned.push((*s, l)),
            Got::Skip => println!("  skipped"),
            Got::Quit => { println!("  stopping here"); break 'steps; }
        }
    }
    Ok(learned)
}

/// Write what was learned as `name`'s surface into `path` (whose text was
/// `existing_text`), keeping the old file as `.toml.bak`; the new text must
/// parse first.  Nothing learned and no surface of that name: no change.
fn save(path: &Path, existing_text: &str, name: &str, matcher: &str, learned: &[(Step, Learned)],
        old: Option<&Surface>, deck: Option<Deck>) -> Result<()> {
    if learned.is_empty() && old.is_none() {
        println!("\nNothing learned; {} is unchanged.", path.display());
        return Ok(());
    }
    let block = render_surface(name, matcher, learned, old);
    let text = splice(existing_text, name, &block);
    SurfaceFile::parse(&text).map_err(|e| anyhow::anyhow!("the new file does not check out ({e}); nothing was written. This is a bug — the text was:\n{text}"))?;
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir).ok(); }
    if !existing_text.is_empty() {
        let bak = path.with_extension("toml.bak");
        std::fs::write(&bak, existing_text).with_context(|| format!("cannot back up to {}", bak.display()))?;
        println!("\nThe old file is in {}.", bak.display());
    }
    std::fs::write(path, &text).with_context(|| format!("cannot write {}", path.display()))?;
    println!("Saved {} control(s) for \"{name}\" (port {:?}) to {}.", learned.len(), matcher, path.display());
    println!("OpenDeck picks it up at its next start{}.", deck.map_or(String::new(), |d| format!(" as deck {d:?}")));
    Ok(())
}

#[cfg(target_os = "android")]
pub fn run(_file: Option<&Path>, _deck: Option<Deck>) -> Result<()> { bail!("MIDI learn needs a desktop or the Pi") }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_notes_and_ccs() {
        assert_eq!(decode(&[0x91, 0x3B, 0x7F]), Some(Msg::NoteOn { ch: 1, note: 0x3B }));
        assert_eq!(decode(&[0x90, 0x3B, 0x00]), Some(Msg::NoteOff { ch: 0, note: 0x3B }), "velocity 0 is an off");
        assert_eq!(decode(&[0x80, 0x3B, 0x40]), Some(Msg::NoteOff { ch: 0, note: 0x3B }));
        assert_eq!(decode(&[0xB2, 0x19, 0x01]), Some(Msg::Cc { ch: 2, cc: 0x19, value: 1 }));
        assert_eq!(decode(&[0xF8]), None, "clock");
        assert_eq!(decode(&[0xE0, 0, 64]), Some(Msg::Bend { ch: 0, value: 0 }), "pitch bend at its centre");
    }

    #[test]
    fn buttons_are_read_from_what_they_send() {
        assert_eq!(as_button(Msg::NoteOn { ch: 0, note: 1 }, &[]), Some(Source::Note(1, 0)));
        assert_eq!(as_button(Msg::NoteOff { ch: 0, note: 1 }, &[]), Some(Source::NoteOff(1, 0)), "a lever moved back");
        assert_eq!(as_button(Msg::Cc { ch: 0, cc: 9, value: 127 }, &[]), Some(Source::Cc(9, 0)));
        assert_eq!(as_button(Msg::Cc { ch: 0, cc: 9, value: 0 }, &[]), None, "a CC release is not a press");
        assert_eq!(as_button(Msg::Cc { ch: 0, cc: 9, value: 127 }, &[(9, 0)]), None, "the jog's CC is not a button");
    }

    #[test]
    fn encoder_modes_from_both_turns() {
        use EncoderMode::*;
        assert_eq!(encoder_mode(&[1, 2, 1], &[127, 126, 127]), Some((TwosComplement, false)));
        assert_eq!(encoder_mode(&[127, 127], &[1, 1]), Some((TwosComplement, true)), "wired backwards");
        assert_eq!(encoder_mode(&[65, 66, 65], &[63, 62]), Some((Offset64, false)));
        assert_eq!(encoder_mode(&[63, 63], &[65, 65]), Some((Offset64, true)));
        assert_eq!(encoder_mode(&[1, 3], &[65, 67]), Some((SignBit, false)));
        assert_eq!(encoder_mode(&[10, 20, 30], &[40, 50]), None, "an absolute knob");
    }

    #[test]
    fn a_fader_and_its_lsb() {
        assert_eq!(fader_ccs(&[(0x0D, 0)]), Some((0x0D, 0, None)));
        assert_eq!(fader_ccs(&[(0x00, 1), (0x20, 1)]), Some((0x00, 1, Some(0x20))));
        assert_eq!(fader_ccs(&[(0x20, 1), (0x00, 1)]), Some((0x00, 1, Some(0x20))), "the LSB first");
    }

    #[test]
    fn names_from_ports() {
        assert_eq!(surface_name("DDJ-400:DDJ-400 MIDI 1 28:0"), "ddj-400");
        assert_eq!(surface_name("Numark DJ2Go"), "numark-dj2go");
        assert_eq!(port_match("DDJ-400:DDJ-400 MIDI 1 28:0"), "DDJ-400:DDJ-400 MIDI 1");
        assert_eq!(port_match("DDJ-FLX4"), "DDJ-FLX4");
    }

    fn step(action: ActionName) -> Step { b("X", "", action) }

    #[test]
    fn a_learned_surface_parses_and_maps() {
        let mut s = steps().into_iter().find(|s| s.action == ActionName::HotCue).unwrap();
        s.slot = Some(2);
        let learned = vec![
            (step(ActionName::PlayPause), Learned::Button(button(&step(ActionName::PlayPause), Source::Note(0x0B, 0), None))),
            (step(ActionName::Forward), Learned::Button(button(&step(ActionName::Forward), Source::NoteOff(0x38, 0), Some(Deck::A)))),
            (s, Learned::Button(button(&s, Source::Cc(0x20, 7), None))),
            (step(ActionName::Jog), Learned::Encoder(Encoder { cc: Some(0x21), channel: Some(0), cc_mode: EncoderMode::Offset64, pins: None,
                steps_per_detent: 4, reverse: true, scale: 1.0, action: ActionName::Jog, beats: None, step: None, delta: None, shift: false, deck: None })),
            (step(ActionName::Tempo), Learned::Fader(Fader { cc: Some(0x00), cc_lsb: Some(0x20), pitch_bend: false, bend_range: None, channel: Some(0), invert: true,
                center_detent: true, action: ActionName::Tempo, deck: None })),
        ];
        let text = render_surface("ddj", "DDJ-400", &learned, None);
        let f = SurfaceFile::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let sf = &f.surface[0];
        assert_eq!(sf.midi.as_ref().unwrap().port, "DDJ-400");
        assert_eq!(sf.button.len(), 3);
        assert_eq!(sf.button[1].note_off, Some(0x38));
        assert_eq!(sf.button[1].deck, Some(Deck::A));
        assert_eq!(sf.button[2].slot, Some(2));
        assert_eq!(sf.encoder[0].cc_mode, EncoderMode::Offset64);
        assert!(sf.encoder[0].reverse);
        assert_eq!(sf.fader[0].cc_lsb, Some(0x20));
        assert!(text.contains("# PLAY / PAUSE") || text.contains("# X"));
    }

    /// The DevAudio panel's tempo fader is Pitch Bend over -492..488: what the
    /// learn step writes parses, and its + end is position 0 (faster).
    #[test]
    fn a_pitch_bend_tempo_fader_is_written_and_maps() {
        assert_eq!(decode(&[0xE0, 0x00, 0x40]), Some(Msg::Bend { ch: 0, value: 0 }));
        assert_eq!(decode(&[0xE1, 0x14, 0x3C]), Some(Msg::Bend { ch: 1, value: -492 }));
        let f = Fader { cc: None, cc_lsb: None, pitch_bend: true, bend_range: Some([-492, 488]), channel: Some(0), invert: false,
                        center_detent: true, action: ActionName::Tempo, deck: None };
        let text = render_surface("panel", "DevAudio Panel MIDI", &[(step(ActionName::Tempo), Learned::Fader(f))], None);
        assert!(text.contains("pitch_bend = true") && text.contains("bend_range = [-492, 488]"), "{text}");
        let sf = SurfaceFile::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let mut m = super::super::map::Mapper::new(&sf.surface[0], Deck::A);
        let at = |m: &mut super::super::map::Mapper, raw: i32| match m.bend(0, raw)[..] {
            [crate::input::Event::Deck(crate::input::ControlEvent::TempoFader { position })] => position,
            ref e => panic!("{e:?}"),
        };
        assert_eq!(at(&mut m, -492), 0.0, "the + end");
        assert_eq!(at(&mut m, 0), 0.5);
        assert_eq!(at(&mut m, 488), 1.0);
    }

    #[test]
    fn relearning_keeps_what_was_skipped() {
        let old = SurfaceFile::parse(r#"
            [[surface]]
            name = "ddj"
            [surface.midi]
            port = "DDJ"
            [[surface.button]]
            note = 1
            action = "play_pause"
            [[surface.button]]
            note = 2
            action = "cue"
            [[surface.led]]
            note = 1
            shows = "playing"
        "#).unwrap();
        let learned = vec![(step(ActionName::PlayPause), Learned::Button(button(&step(ActionName::PlayPause), Source::Note(9, 0), None)))];
        let text = render_surface("ddj", "DDJ", &learned, Some(&old.surface[0]));
        let f = SurfaceFile::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let s = &f.surface[0];
        assert_eq!(s.button.len(), 2, "{text}");
        assert_eq!(s.button.iter().find(|b| b.action == ActionName::PlayPause).unwrap().note, Some(9), "relearned");
        assert_eq!(s.button.iter().find(|b| b.action == ActionName::Cue).unwrap().note, Some(2), "kept");
        assert_eq!(s.led.len(), 1, "LEDs kept");
    }

    #[test]
    fn splicing_replaces_one_surface_and_keeps_the_rest() {
        let file = "# my controllers\n\n[[surface]]\nname = \"board\"\n[surface.i2c]\naddress = 0x20\n\n[[surface]]\nname = \"ddj\"\n[surface.midi]\nport = \"old\"\n\n[[surface]]\nname = \"other\"\n[surface.midi]\nport = \"x\"\n";
        let block = "[[surface]]\nname = \"ddj\"\n\n[surface.midi]\nport = \"new\"\n";
        let out = splice(file, "ddj", block);
        let f = SurfaceFile::parse(&out).unwrap_or_else(|e| panic!("{e}\n{out}"));
        assert_eq!(f.surface.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["board", "ddj", "other"]);
        assert_eq!(f.surface[1].midi.as_ref().unwrap().port, "new");
        assert!(out.starts_with("# my controllers\n"), "{out}");
        // A new one is added at the end, and an empty file just gets it.
        let out = splice(file, "fresh", "[[surface]]\nname = \"fresh\"\n[surface.midi]\nport = \"f\"\n");
        assert_eq!(SurfaceFile::parse(&out).unwrap().surface.len(), 4);
        assert_eq!(splice("", "a", "B\n"), "B\n");
        // Learning twice does not pile up the heading comment.
        let block = render_surface("ddj", "DDJ", &[], None);
        let once = splice(file, "ddj", &block);
        let twice = splice(&once, "ddj", &block);
        assert_eq!(once, twice);
    }

    /// The lever as a controller sends it: SLIP REV held, REV a note on, FWD
    /// that note's off.
    #[test]
    fn the_lever_maps_to_the_deck() {
        use super::super::map::Mapper;
        use crate::input::{ControlEvent as CE, Event};
        let f = SurfaceFile::parse(r#"
            [[surface]]
            name = "c"
            [surface.midi]
            port = "c"
            [[surface.button]]
            note = 1
            action = "slip_reverse"
            [[surface.button]]
            note = 2
            action = "reverse"
            [[surface.button]]
            note_off = 2
            action = "forward"
            [[surface.button]]
            note = 3
            action = "beat_jump_forward"
        "#).unwrap();
        let mut m = Mapper::new(&f.surface[0], Deck::A);
        let deck = |v: Vec<Event>| v.into_iter().filter_map(|e| match e { Event::Deck(d) => Some(d), _ => None }).collect::<Vec<_>>();
        assert!(matches!(deck(m.note_on(0, 1, 127))[..], [CE::SlipReverse { held: true }]));
        assert!(matches!(deck(m.note_off(0, 1))[..], [CE::SlipReverse { held: false }]));
        assert!(matches!(deck(m.note_on(0, 2, 127))[..], [CE::ReverseToggle]));
        assert!(matches!(deck(m.note_on(0, 2, 0))[..], [CE::Forward]), "the lever back: velocity-0 note on");
        assert!(matches!(deck(m.note_on(0, 3, 127))[..], [CE::BeatJumpKey { forward: true }]));
    }

    #[test]
    fn every_step_resolves_to_an_action_its_control_takes() {
        use super::super::config::{resolve, Kind as K, Params};
        for s in steps() {
            let a = resolve(s.action, Params { slot: s.slot, beats: s.beats, ..Params::default() }).unwrap_or_else(|e| panic!("{}: {e}", s.title));
            let k = match s.kind { Kind::Button => K::Button, Kind::Encoder => K::Encoder, Kind::Fader => K::Fader };
            assert!(a.allowed_on(k), "{}", s.title);
        }
    }

    // ── The session, driven as a person at a controller would ────────────────
    //
    // A thread plays a script into the session's input: MIDI messages and
    // typed lines, each after a pause.  The session's own waits are real
    // (it lets a control settle for 150–400 ms between steps, waits up to
    // 3 s for a release, and 1.5 s for a fader to rest), so the pauses
    // leave each wait room to end before the next control is used.

    /// Between one step's last message and the next step's first.
    const GAP: u64 = 1000;

    fn on(note: u8) -> In { In::Midi(Msg::NoteOn { ch: 0, note }) }
    fn off(note: u8) -> In { In::Midi(Msg::NoteOff { ch: 0, note }) }
    fn cc(cc: u8, value: u8) -> In { In::Midi(Msg::Cc { ch: 0, cc, value }) }
    fn bend(value: i32) -> In { In::Midi(Msg::Bend { ch: 0, value }) }
    fn line(l: &str) -> In { In::Line(format!("{l}\n")) }

    /// Run `all` against a script of (pause in ms, input).
    fn session(all: &[Step], script: Vec<(u64, In)>) -> Vec<(Step, Learned)> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for (ms, i) in script {
                std::thread::sleep(Duration::from_millis(ms));
                if tx.send(i).is_err() { return; }
            }
            // Keep the input open until the session is done with it.
            std::thread::sleep(Duration::from_secs(10));
        });
        learn_steps(&mut Session::new(rx), all, None).expect("session")
    }

    fn step_of(action: ActionName) -> Step { *steps().iter().find(|s| s.action == action).unwrap() }
    fn as_button_of(l: &Learned) -> &Button { match l { Learned::Button(b) => b, _ => panic!("not a button") } }

    /// Buttons: a press is learned with its channel; the same control for a
    /// second function is refused and the next one taken; Enter skips a
    /// function, q stops and keeps what was learned.
    #[test]
    fn a_session_learns_buttons_refuses_a_repeat_skips_and_stops() {
        use ActionName as A;
        let all = [step_of(A::PlayPause), step_of(A::Cue), step_of(A::Sync), step_of(A::Master), step_of(A::Slip)];
        let got = session(&all, vec![
            (300, on(0x0B)), (30, off(0x0B)),                 // PLAY
            (GAP, on(0x0B)), (30, off(0x0B)),                 // CUE: PLAY's button again, refused
            (GAP, on(0x0C)), (30, off(0x0C)),                 //      then another
            (GAP, line("")),                                  // BEAT SYNC: skipped
            (GAP, line("q")),                                 // MASTER: stop
            (GAP, on(0x0D)),                                  // never asked for
        ]);
        let got: Vec<(A, Option<u8>)> = got.iter().map(|(s, l)| (s.action, as_button_of(l).note)).collect();
        assert_eq!(got, [(A::PlayPause, Some(0x0B)), (A::Cue, Some(0x0C))]);
    }

    /// The direction lever: SLIP REV held and let go is a button; REV left
    /// down is a note whose release is not taken for anything else, until
    /// FWD, which is learned as that note's release.
    #[test]
    fn a_session_learns_the_direction_lever() {
        use ActionName as A;
        let all = [step_of(A::SlipReverse), step_of(A::Reverse), step_of(A::Forward)];
        let got = session(&all, vec![
            (300, on(1)), (200, off(1)),                      // SLIP REV, held a moment
            (GAP, on(2)),                                     // REV, left there
            (3000 + GAP, off(2)),                             // FWD: back from REV
        ]);
        let got: Vec<(A, Option<u8>, Option<u8>)> =
            got.iter().map(|(s, l)| { let b = as_button_of(l); (s.action, b.note, b.note_off) }).collect();
        assert_eq!(got, [(A::SlipReverse, Some(1), None), (A::Reverse, Some(2), None), (A::Forward, None, Some(2))]);
    }

    /// The jog and faders: an encoder's mode and direction from a turn each
    /// way; a ring sending the platter's CC is one binding, not two; a Pitch
    /// Bend fader's range, + end first; a CC fader resting at 127 at its +
    /// end is inverted, with the CC 32 above moving with it as its LSB.
    #[test]
    fn a_session_learns_the_jog_and_the_faders() {
        let st = steps();
        let platter = *st.iter().find(|s| s.title.starts_with("PLATTER (")).unwrap();
        let ring = *st.iter().find(|s| s.title.starts_with("JOG RING")).unwrap();
        let tempo = step_of(ActionName::Tempo);
        let all = [platter, ring, tempo, tempo];
        let mut script = vec![(300, cc(0x21, 1)), (20, cc(0x21, 2)), (20, cc(0x21, 1)),            // clockwise
                              (1200, cc(0x21, 127)), (20, cc(0x21, 126)), (20, cc(0x21, 127)),     // and back
                              (1500, cc(0x21, 1)), (20, cc(0x21, 1))];                             // the ring: the same CC
        // The Pitch Bend fader: end to end, left at its + end (-492).
        script.push((2500, bend(0)));
        for v in [200, 488, 300, 0, -300, -492] { script.push((30, bend(v))); }
        // The CC fader: MSB 0x00 and LSB 0x20, left at 127 (its + end).
        script.push((2500, cc(0x00, 64)));
        for v in [0, 40, 100, 127] { script.push((30, cc(0x20, 5))); script.push((0, cc(0x00, v))); }
        let got = session(&all, script);

        assert_eq!(got.len(), 3, "the ring was not learned a second time");
        let Learned::Encoder(e) = &got[0].1 else { panic!("the platter is an encoder") };
        assert_eq!((e.cc, e.cc_mode, e.reverse), (Some(0x21), EncoderMode::TwosComplement, false));
        let Learned::Fader(f) = &got[1].1 else { panic!("a fader") };
        assert!(f.pitch_bend);
        assert_eq!(f.bend_range, Some([-492, 488]), "+ end first");
        let Learned::Fader(f) = &got[2].1 else { panic!("a fader") };
        assert_eq!((f.cc, f.cc_lsb, f.invert, f.pitch_bend), (Some(0x00), Some(0x20), true, false));
    }

    /// Saving: the learned surface goes into the file beside the others, the
    /// old file is kept as .toml.bak, and learning nothing new changes nothing.
    #[test]
    fn saving_keeps_the_other_surfaces_and_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("controllers.toml");
        let old = "[[surface]]\nname = \"board\"\n[surface.i2c]\naddress = 0x20\n";
        std::fs::write(&path, old).unwrap();
        let play = step_of(ActionName::PlayPause);
        let learned = vec![(play, Learned::Button(button(&play, Source::Note(0x0B, 0), Some(Deck::B))))];

        save(&path, old, "ddj", "DDJ-400", &learned, None, Some(Deck::B)).unwrap();
        let f = SurfaceFile::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(f.surface.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["board", "ddj"]);
        let ddj = &f.surface[1];
        assert_eq!(ddj.midi.as_ref().unwrap().port, "DDJ-400");
        assert_eq!((ddj.button[0].action, ddj.button[0].note, ddj.button[0].deck), (ActionName::PlayPause, Some(0x0B), Some(Deck::B)));
        assert_eq!(std::fs::read_to_string(path.with_extension("toml.bak")).unwrap(), old);

        // And the file it wrote then drives the deck: the learned note is PLAY.
        let mut m = super::super::map::Mapper::new(ddj, Deck::B);
        assert!(m.note_on(0, 0x0B, 127).into_iter().any(|e| matches!(e.unmine(), crate::input::Event::Deck(crate::input::ControlEvent::PlayPause))));

        let before = std::fs::read_to_string(&path).unwrap();
        save(&path, &before, "fresh", "Fresh", &[], None, None).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before, "nothing learned: unchanged");
    }
}
