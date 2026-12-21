//! Controls → bus events, independent of how the control arrived.
//!
//! A transport (MIDI, I2C) reduces its traffic to four verbs on a
//! [`Key`] — press, release, delta, absolute — and the [`Mapper`] turns them
//! into [`Event`]s from the surface's bindings.  It holds the little state a
//! surface needs and the deck must not: the SHIFT layer, which binding a held
//! button was pressed under, the MSB of a 14-bit fader.  Nothing here touches
//! deck state; `DeckApp::apply` does that.

use super::config::{self, Action, Deck, EncoderMode, Surface};
use crate::input::{self, ControlEvent, Event, UiEvent};

/// A control's address on its transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// MIDI note number + channel.
    Note(u8, u8),
    /// MIDI CC number + channel.
    Cc(u8, u8),
    /// MIDI Pitch Bend on a channel.
    Bend(u8),
    /// Expander pin.
    Pin(u8),
    /// Quadrature pair.
    Pins(u8, u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MidiSrc { Note(u8), NoteOff(u8), Cc(u8) }

#[derive(Debug, Clone)]
struct ButtonBind {
    midi: Option<(MidiSrc, Option<u8>)>,
    pin: Option<u8>,
    action: Action,
    shift: bool,
    /// Tagged `deck = "A"` / `"B"`: its events stay on its own layer.
    tagged: bool,
}

#[derive(Debug, Clone)]
struct EncoderBind {
    cc: Option<(u8, Option<u8>)>,
    mode: EncoderMode,
    pins: Option<[u8; 2]>,
    reverse: bool,
    scale: f32,
    action: Action,
    shift: bool,
    tagged: bool,
    /// With `scale` below 1: the part of a step not sent yet, so 0.25 is one
    /// step every four ticks rather than every tick rounded up to one.
    carry: f32,
}

#[derive(Debug, Clone)]
struct FaderBind {
    cc: u8,
    /// Pitch Bend instead of the CC: the values at its two ends.
    bend: Option<[i32; 2]>,
    cc_lsb: Option<u8>,
    channel: Option<u8>,
    invert: bool,
    center_detent: bool,
    action: Action,
    tagged: bool,
    /// Last MSB seen, for 14-bit pairs.
    msb: u8,
}

/// Bindings for one surface, filtered to the deck this instance runs as.
pub struct Mapper {
    buttons:  Vec<ButtonBind>,
    encoders: Vec<EncoderBind>,
    faders:   Vec<FaderBind>,
    shift: bool,
    /// Buttons currently down: which bindings fired on their press, so the
    /// release goes to the same ones even if SHIFT changed in between.
    held: Vec<(Key, Vec<usize>)>,
    /// One browse knob for several decks (`deck_pick`).
    pub picker: Picker,
}

/// The sync message of the deck picker: CC 127 on channel 16, value 0 =
/// the picked deck's browser closed, 1 = open.  The picked deck sends it
/// back (as a lamp would go) when its browser opens or closes by itself
/// (a track loaded, BACK, the screen); forward and opendeck-hub relay it
/// to every deck, so they all agree whether a turn picks or scrolls.
pub const PICK_SYNC: [u8; 2] = [0xBF, 0x7F];

/// `deck_pick` / `deck_pick_push`: which of `decks` decks the shared browse
/// knob drives.  Every deck runs the same machine on the same messages, so
/// they agree without talking, except for the one thing only the picked
/// deck can see, its browser closing, which [`PICK_SYNC`] carries.
pub struct Picker {
    decks: u8,
    me: u8,
    picked: u8,
    open: bool,
    /// When this deck opened its browser from the knob: its screen takes a
    /// frame or two to show it, so a closed browser isn't believed at once.
    opened_at: Option<opendeck_types::time::Instant>,
    pushed_at: Option<opendeck_types::time::Instant>,
    used: bool,
    started: bool,
}

/// A push held this long is BACK, not LOAD.
const LONG_PUSH: std::time::Duration = std::time::Duration::from_millis(500);

impl Picker {
    fn new(s: &Surface, deck: Deck) -> Picker {
        let used = s.encoder.iter().any(|e| e.action().is_ok_and(|a| a == Action::DeckPick));
        Picker { decks: s.decks.unwrap_or(1).max(1), me: if deck == Deck::A { 0 } else { 1 }, picked: 0, open: false,
            opened_at: None, pushed_at: None, used, started: false }
    }
    pub fn mine(&self) -> bool { self.picked == self.me }
    pub fn is_open(&self) -> bool { self.open }

    fn turn(&mut self, d: i32) -> Vec<Event> {
        if self.open {
            return if self.mine() { vec![deck(ControlEvent::BrowseEncoderDelta { delta: d })] } else { Vec::new() };
        }
        let was = self.mine();
        self.picked = (i32::from(self.picked) + d).rem_euclid(i32::from(self.decks)) as u8;
        if self.mine() != was { vec![ui(UiEvent::BrowsePicked(self.mine()))] } else { Vec::new() }
    }

    fn press(&mut self) -> Vec<Event> {
        if !self.open {
            self.open = true;
            self.opened_at = Some(opendeck_types::time::Instant::now());
            self.pushed_at = None;   // this press opened it: its release does nothing
            return if self.mine() { vec![ui(UiEvent::ShowBrowse(true))] } else { Vec::new() };
        }
        self.pushed_at = Some(opendeck_types::time::Instant::now());
        Vec::new()
    }

    fn release(&mut self) -> Vec<Event> {
        let Some(t) = self.pushed_at.take() else { return Vec::new() };
        if !self.mine() { return Vec::new(); }
        vec![deck(if t.elapsed() >= LONG_PUSH { ControlEvent::Back } else { ControlEvent::Load })]
    }

    /// The picked deck reported its browser open (1) or closed (0).
    pub fn sync(&mut self, v: u8) {
        self.open = v > 0;
        if !self.open { self.opened_at = None; self.pushed_at = None; }
    }

    /// Once per LED refresh, with whether this deck's browser is showing.
    /// The first call frames the picked deck; after that, the picked deck
    /// reports its browser opening or closing by itself (a load, BACK at the
    /// top, the screen): the [`PICK_SYNC`] message to send, if any.
    pub fn tick(&mut self, browsing: bool) -> (Option<Event>, Option<[u8; 3]>) {
        if !self.used { return (None, None); }
        let first = (!self.started).then(|| { self.started = true; ui(UiEvent::BrowsePicked(self.mine() && self.decks > 1)) });
        if !self.mine() { return (first, None); }
        let settling = self.opened_at.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400));
        if self.open && !browsing && !settling {
            self.open = false; self.opened_at = None; self.pushed_at = None;
            return (first, Some([PICK_SYNC[0], PICK_SYNC[1], 0]));
        }
        if !self.open && browsing {
            self.open = true;
            return (first, Some([PICK_SYNC[0], PICK_SYNC[1], 1]));
        }
        (first, None)
    }
}

fn deck_ok(d: Option<Deck>, mine: Deck) -> bool { d.is_none_or(|d| d == mine) }

impl Mapper {
    pub fn new(s: &Surface, deck: Deck) -> Self {
        let buttons = s.button.iter().filter(|b| deck_ok(b.deck, deck)).map(|b| ButtonBind {
            midi: b.note.map(MidiSrc::Note).or(b.note_off.map(MidiSrc::NoteOff)).or(b.cc.map(MidiSrc::Cc)).map(|m| (m, b.channel)),
            pin: b.pin,
            action: b.action().expect("validated at parse"),
            shift: b.shift,
            tagged: b.deck.is_some(),
        }).collect();
        let encoders = s.encoder.iter().filter(|e| deck_ok(e.deck, deck)).map(|e| EncoderBind {
            cc: e.cc.map(|c| (c, e.channel)), mode: e.cc_mode, pins: e.pins, reverse: e.reverse, scale: e.scale,
            action: e.action().expect("validated at parse"), shift: e.shift, tagged: e.deck.is_some(), carry: 0.0,
        }).collect();
        let faders = s.fader.iter().filter(|f| deck_ok(f.deck, deck)).filter_map(|f| Some(FaderBind {
            cc: if f.pitch_bend { 0 } else { f.cc? },
            bend: f.pitch_bend.then(|| f.bend_range.unwrap_or([-8192, 8191])),
            cc_lsb: f.cc_lsb, channel: f.channel, invert: f.invert, center_detent: f.center_detent,
            action: f.action().expect("validated at parse"), tagged: f.deck.is_some(), msb: 0,
        })).collect();
        Mapper { buttons, encoders, faders, shift: false, held: Vec::new(), picker: Picker::new(s, deck) }
    }

    pub fn shift_held(&self) -> bool { self.shift }

    // ── the four verbs ───────────────────────────────────────────────────────

    /// A button went down.  `as_note_off`: this is a MIDI Note Off, which is
    /// the *press* of a `note_off` binding (and the release of a `note` one —
    /// the transport calls [`Mapper::release`] for that side itself).
    pub fn press(&mut self, key: Key, as_note_off: bool) -> Vec<Event> {
        let idx = self.pick_buttons(key, as_note_off);
        let mut out = Vec::new();
        for &i in &idx {
            let action = self.buttons[i].action.clone();
            if action == Action::Shift { self.shift = true; }
            if action == Action::DeckPickPush { out.extend(mine(self.picker.press(), true)); continue; }
            out.extend(mine(press_events(&action), self.buttons[i].tagged));
        }
        if !idx.is_empty() && !as_note_off {
            self.held.retain(|(k, _)| *k != key);
            self.held.push((key, idx));
        }
        out
    }

    pub fn release(&mut self, key: Key) -> Vec<Event> {
        let Some(pos) = self.held.iter().position(|(k, _)| *k == key) else { return Vec::new() };
        let (_, idx) = self.held.remove(pos);
        let mut out = Vec::new();
        for i in idx {
            let action = self.buttons[i].action.clone();
            if action == Action::Shift { self.shift = false; }
            if action == Action::DeckPickPush { out.extend(mine(self.picker.release(), true)); continue; }
            out.extend(mine(release_events(&action), self.buttons[i].tagged));
        }
        out
    }

    /// An encoder moved by `steps` detents (sign = direction, before `reverse`).
    pub fn delta(&mut self, key: Key, steps: i32) -> Vec<Event> {
        if steps == 0 { return Vec::new(); }
        let shift = self.shift;
        let cands: Vec<usize> = self.encoders.iter().enumerate().filter(|(_, e)| e.matches(key)).map(|(i, _)| i).collect();
        let chosen = layer(&cands, |i| self.encoders[i].shift, shift);
        let mut out = Vec::new();
        for i in chosen {
            let e = &mut self.encoders[i];
            let d = if e.reverse { -steps } else { steps };
            if e.action == Action::DeckPick { out.extend(mine(self.picker.turn(d), true)); continue; }
            let tagged = e.tagged;
            if e.scale < 1.0 && matches!(e.action, Action::Jog | Action::Browse) {
                // Less than a step per tick: add up, send the whole steps.
                if e.carry != 0.0 && (e.carry > 0.0) != (d > 0) { e.carry = 0.0; }   // turned back
                e.carry += d as f32 * e.scale;
                let whole = e.carry.trunc();
                e.carry -= whole;
                if whole != 0.0 { out.extend(mine(delta_events(&e.action, whole as i32, 1.0), tagged)); }
            } else {
                out.extend(mine(delta_events(&e.action, d, e.scale), tagged));
            }
        }
        out
    }

    /// An absolute control sits at `v` ∈ 0..=1.
    pub fn absolute(&mut self, key: Key, v: f32) -> Vec<Event> {
        let mut out = Vec::new();
        for f in &self.faders {
            if !f.matches(key) { continue; }
            let p = if f.invert { 1.0 - v } else { v };
            out.extend(mine(abs_events(&f.action, p.clamp(0.0, 1.0)), f.tagged));
        }
        out
    }

    // ── MIDI conveniences (CC dispatch depends on what the CC is bound as) ───

    pub fn note_on(&mut self, ch: u8, note: u8, vel: u8) -> Vec<Event> {
        let key = Key::Note(note, ch);
        if vel == 0 { self.note_off(ch, note) } else { self.press(key, false) }
    }

    pub fn note_off(&mut self, ch: u8, note: u8) -> Vec<Event> {
        let key = Key::Note(note, ch);
        let mut out = self.release(key);
        out.extend(self.press(key, true));
        out
    }

    pub fn cc(&mut self, ch: u8, cc: u8, value: u8) -> Vec<Event> {
        if [0xB0 | ch, cc] == PICK_SYNC { self.picker.sync(value); return Vec::new(); }
        let key = Key::Cc(cc, ch);
        let mut out = Vec::new();
        // Buttons on a CC: ≥ 64 is down.
        if self.buttons.iter().any(|b| b.matches(key, false)) {
            if value >= 64 { out.extend(self.press(key, false)); } else { out.extend(self.release(key)); }
        }
        // Relative encoders.
        if let Some(mode) = self.encoders.iter().find(|e| e.matches(key)).map(|e| e.mode) {
            let steps = match mode {
                EncoderMode::TwosComplement => if value < 64 { value as i32 } else { value as i32 - 128 },
                EncoderMode::Offset64       => value as i32 - 64,
                EncoderMode::SignBit        => if value & 0x40 != 0 { -((value & 0x3F) as i32) } else { value as i32 },
            };
            out.extend(self.delta(key, steps));
        }
        // Absolute faders, 7- or 14-bit.
        let mut fire: Vec<(Key, f32)> = Vec::new();
        for f in &mut self.faders {
            if f.matches(key) {
                f.msb = value;
                if f.cc_lsb.is_none() {
                    let v = if f.center_detent && (value == 63 || value == 64) { 0.5 } else { value as f32 / 127.0 };
                    fire.push((key, v));
                }
            } else if f.matches_lsb(key) {
                let raw = ((f.msb as u32) << 7) | value as u32;
                let v = if f.center_detent && (8191..=8192).contains(&raw) { 0.5 } else { raw as f32 / 16383.0 };
                fire.push((Key::Cc(f.cc, ch), v));
            }
        }
        for (k, v) in fire { out.extend(self.absolute(k, v)); }
        out
    }

    /// A Pitch Bend, as signed -8192..8191 (0 = centre).
    pub fn bend(&mut self, ch: u8, raw: i32) -> Vec<Event> {
        let key = Key::Bend(ch);
        let vals: Vec<f32> = self.faders.iter().filter(|f| f.matches(key))
            .filter_map(|f| f.bend.map(|r| bend_pos(raw, r, f.center_detent))).collect();
        vals.into_iter().flat_map(|v| self.absolute(key, v)).collect()
    }

    fn pick_buttons(&self, key: Key, as_note_off: bool) -> Vec<usize> {
        let cands: Vec<usize> = self.buttons.iter().enumerate()
            .filter(|(_, b)| b.matches(key, as_note_off)).map(|(i, _)| i).collect();
        layer(&cands, |i| self.buttons[i].shift, self.shift)
    }
}

/// Events from a deck-tagged control (or the deck picker) are wrapped in
/// [`Event::Mine`]: on a dual deck they stay on the layer the control
/// belongs to.  Untagged controls (a one-deck controller) follow the layer
/// in front, as before.
fn mine(evs: Vec<Event>, tagged: bool) -> Vec<Event> {
    if tagged { evs.into_iter().map(|e| Event::Mine(Box::new(e))).collect() } else { evs }
}

/// Shift layering: while SHIFT is held, bindings marked `shift` win and
/// shadow the plain ones for the same control; otherwise plain bindings fire.
/// A control with only plain bindings keeps working under SHIFT — a board
/// that has SHIFT does not lose its unshifted buttons.
fn layer(cands: &[usize], is_shift: impl Fn(usize) -> bool, shift: bool) -> Vec<usize> {
    if shift && cands.iter().any(|&i| is_shift(i)) {
        cands.iter().copied().filter(|&i| is_shift(i)).collect()
    } else {
        cands.iter().copied().filter(|&i| !is_shift(i)).collect()
    }
}

impl ButtonBind {
    fn matches(&self, key: Key, as_note_off: bool) -> bool {
        match (key, self.midi, self.pin) {
            (Key::Pin(p), _, Some(q)) => p == q,
            (Key::Note(n, ch), Some((MidiSrc::Note(m), c)), _) => !as_note_off && n == m && c.is_none_or(|c| c == ch),
            (Key::Note(n, ch), Some((MidiSrc::NoteOff(m), c)), _) => as_note_off && n == m && c.is_none_or(|c| c == ch),
            (Key::Cc(n, ch), Some((MidiSrc::Cc(m), c)), _) => n == m && c.is_none_or(|c| c == ch),
            _ => false,
        }
    }
}

impl EncoderBind {
    fn matches(&self, key: Key) -> bool {
        match (key, self.cc, self.pins) {
            (Key::Pins(a, b), _, Some([x, y])) => a == x && b == y,
            (Key::Cc(n, ch), Some((m, c)), _) => n == m && c.is_none_or(|c| c == ch),
            _ => false,
        }
    }
}

impl FaderBind {
    fn matches(&self, key: Key) -> bool {
        match (key, self.bend) {
            (Key::Bend(ch), Some(_)) => self.channel.is_none_or(|c| c == ch),
            (Key::Cc(n, ch), None) => n == self.cc && self.channel.is_none_or(|c| c == ch),
            _ => false,
        }
    }
    fn matches_lsb(&self, key: Key) -> bool {
        matches!((key, self.cc_lsb), (Key::Cc(n, ch), Some(l)) if n == l && self.channel.is_none_or(|c| c == ch))
    }
}

/// Where a Pitch Bend value sits between the fader's two ends, 0..=1.  When
/// its centre (0) is inside the range, each half maps to its own half, so a
/// lopsided range (-492..488) still puts the detent at exactly 0.5.
fn bend_pos(raw: i32, [a, b]: [i32; 2], detent: bool) -> f32 {
    let (lo, hi) = (a.min(b), a.max(b));
    let v = if lo < 0 && hi > 0 {
        if detent && raw == 0 { return 0.5; }
        if raw < 0 { 0.5 * (raw - lo) as f32 / -lo as f32 } else { 0.5 + 0.5 * raw as f32 / hi as f32 }
    } else {
        (raw - lo) as f32 / (hi - lo) as f32
    };
    let v = v.clamp(0.0, 1.0);
    if a > b { 1.0 - v } else { v }
}

fn deck(e: ControlEvent) -> Event { Event::Deck(e) }
fn ui(e: UiEvent) -> Event { Event::Ui(e) }

fn press_events(a: &Action) -> Vec<Event> {
    use Action::*;
    let one = |e| vec![e];
    match a {
        PlayPause => one(deck(ControlEvent::PlayPause)),
        Play      => one(deck(ControlEvent::Play)),
        Pause     => one(deck(ControlEvent::Pause)),
        Sync      => one(deck(ControlEvent::SyncToggle)),
        Master    => one(deck(ControlEvent::MasterRequest)),
        Slip      => one(deck(ControlEvent::SlipToggle)),
        KeyLock   => one(deck(ControlEvent::KeyLockToggle)),
        JogMode   => one(deck(ControlEvent::JogModeToggle)),
        LoopIn    => one(deck(ControlEvent::LoopIn)),
        LoopOut   => one(deck(ControlEvent::LoopOut)),
        Loop      => one(deck(ControlEvent::LoopToggle)),
        Reloop    => one(deck(ControlEvent::Reloop)),
        BeatLoop { beats } => one(deck(ControlEvent::BeatLoop { beats: *beats, held: true })),
        BeatJump { beats } => one(deck(ControlEvent::BeatJump { beats: *beats })),
        HotCueSet { slot }    => one(deck(ControlEvent::HotCueSet { slot: *slot })),
        HotCueDelete { slot } => one(deck(ControlEvent::HotCueDelete { slot: *slot })),
        MemorySet    => one(deck(ControlEvent::MemoryCueSet)),
        MemoryPrev   => one(deck(ControlEvent::MemoryCueCall { next: false })),
        MemoryNext   => one(deck(ControlEvent::MemoryCueCall { next: true })),
        MemoryDelete => one(deck(ControlEvent::MemoryCueDelete)),
        TempoNudge { delta } => one(deck(ControlEvent::TempoNudge { delta: *delta })),
        Load  => one(deck(ControlEvent::Load)),
        Back  => one(deck(ControlEvent::Back)),
        Eject => one(deck(ControlEvent::Eject)),
        Shift => Vec::new(),
        Cue   => one(deck(ControlEvent::Cue { pressed: true })),
        HotCue { slot } => one(deck(ControlEvent::HotCueTrigger { slot: *slot, held: true })),
        JogTouch => one(deck(ControlEvent::JogTouch { touched: true })),
        SlipReverse => one(deck(ControlEvent::SlipReverse { held: true })),
        Reverse => one(deck(ControlEvent::ReverseToggle)),
        Forward => one(deck(ControlEvent::Forward)),
        BeatJumpBack => one(deck(ControlEvent::BeatJumpKey { forward: false })),
        BeatJumpForward => one(deck(ControlEvent::BeatJumpKey { forward: true })),
        Quantize => one(ui(UiEvent::CycleSetting(crate::settings::Setting::Quantize))),
        TimeMode  => one(ui(UiEvent::TimeMode)),
        AutoCue   => one(ui(UiEvent::AutoCue)),
        WaveColor => one(ui(UiEvent::CycleColor)),
        PhaseView => one(ui(UiEvent::PhaseMeterView)),
        Zoom { step } => one(ui(UiEvent::ZoomStep(*step))),
        Screen { name } => one(ui(UiEvent::Screen(match name {
            config::ScreenName::Browse  => input::Screen::Browse,
            config::ScreenName::TagList => input::Screen::TagList,
            config::ScreenName::Info    => input::Screen::Info,
            config::ScreenName::Menu    => input::Screen::Menu,
            config::ScreenName::Perform => input::Screen::Perform,
        }))),
        PerformMode { mode } => one(ui(UiEvent::PerformMode(match mode {
            config::PerformModeName::HotCue   => input::PerformMode::HotCue,
            config::PerformModeName::BeatJump => input::PerformMode::BeatJump,
        }))),
        PerformBank   => one(ui(UiEvent::PerformBank)),
        PerformDelete => one(ui(UiEvent::PerformDelete)),
        TagTrack      => one(ui(UiEvent::TagTrack)),
        // Continuous actions have no press.
        Jog | Browse | Tempo | Needle | DeckPick => Vec::new(),
        DeckPickPush => Vec::new(),   // the Mapper's picker handles it
    }
}

fn release_events(a: &Action) -> Vec<Event> {
    match a {
        Action::Cue => vec![deck(ControlEvent::Cue { pressed: false })],
        Action::HotCue { slot } => vec![deck(ControlEvent::HotCueRelease { slot: *slot })],
        Action::JogTouch => vec![deck(ControlEvent::JogTouch { touched: false })],
        Action::SlipReverse => vec![deck(ControlEvent::SlipReverse { held: false })],
        // Not BeatLoop: the deck takes every beat-loop event as a press, so
        // a release would be the same pad again and end the loop at once.
        _ => Vec::new(),
    }
}

fn delta_events(a: &Action, steps: i32, scale: f32) -> Vec<Event> {
    let scaled = ((steps as f32) * scale).round() as i32;
    match a {
        Action::Jog => {
            let d = if scaled == 0 { steps.signum() } else { scaled };
            vec![deck(ControlEvent::JogDelta { delta: d, velocity_rpm: d as f32 * 2.0 })]
        }
        Action::Browse => vec![deck(ControlEvent::BrowseEncoderDelta { delta: if scaled == 0 { steps.signum() } else { scaled } })],
        Action::Zoom { step } => vec![ui(UiEvent::ZoomStep(step * steps.signum()))],
        Action::TempoNudge { delta } => vec![deck(ControlEvent::TempoNudge { delta: delta * steps as f32 })],
        Action::BeatJump { beats } => vec![deck(ControlEvent::BeatJump { beats: beats * steps.signum() as f32 })],
        _ => Vec::new(),
    }
}

fn abs_events(a: &Action, p: f32) -> Vec<Event> {
    match a {
        Action::Tempo  => vec![deck(ControlEvent::TempoFader { position: p })],
        Action::Needle => vec![deck(ControlEvent::NeedleSearch { position: p })],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::ControlEvent as CE;
    use super::super::config::SurfaceFile;

    fn mapper(toml: &str, deck: Deck) -> Mapper {
        let f = SurfaceFile::parse(toml).unwrap();
        Mapper::new(&f.surface[0], deck)
    }

    fn decks(evs: Vec<Event>) -> Vec<CE> {
        evs.into_iter().filter_map(|e| match e.unmine() { Event::Deck(d) => Some(d), _ => None }).collect()
    }

    const BOARD: &str = r#"
        [[surface]]
        name = "board"
        [surface.i2c]
        address = 0x20
        [[surface.button]]
        pin = 0
        action = "play_pause"
        [[surface.button]]
        pin = 0
        action = "cue"
        shift = true
        [[surface.button]]
        pin = 1
        action = "shift"
        [[surface.button]]
        pin = 2
        action = "hot_cue"
        slot = 3
        [[surface.encoder]]
        pins = [4, 5]
        action = "browse"
        [[surface.encoder]]
        pins = [4, 5]
        action = "zoom"
        step = 1
        shift = true
        [[surface.encoder]]
        pins = [6, 7]
        action = "jog"
        scale = 3
        reverse = true
    "#;

    /// A Pitch Bend tempo fader with a lopsided range (the DevAudio panel's
    /// -492..488): its centre is exactly the middle, its ends are the ends,
    /// and a value past an end stays at it.
    #[test]
    fn a_pitch_bend_fader_spans_its_measured_range() {
        let mut m = mapper(r#"
            [[surface]]
            name = "panel"
            [surface.midi]
            port = "x"
            [[surface.fader]]
            pitch_bend = true
            bend_range = [-492, 488]
            channel = 0
            action = "tempo"
        "#, Deck::A);
        let pos = |m: &mut Mapper, ch: u8, raw: i32| match decks(m.bend(ch, raw))[..] { [CE::TempoFader { position }] => Some(position), _ => None };
        assert_eq!(pos(&mut m, 0, 0), Some(0.5));
        assert_eq!(pos(&mut m, 0, -492), Some(0.0));
        assert_eq!(pos(&mut m, 0, 488), Some(1.0));
        assert_eq!(pos(&mut m, 0, -246), Some(0.25));
        assert_eq!(pos(&mut m, 0, 900), Some(1.0), "past the end");
        assert_eq!(pos(&mut m, 1, 0), None, "another channel");
        // From the wire: E0 LSB MSB, 0x2000 is the centre.
        assert!(matches!(decks(super::super::midi::decode(&mut m, &[0xE0, 0x00, 0x40]))[..], [CE::TempoFader { position }] if position == 0.5));
    }

    /// A tap on a beat-loop button sets the loop and leaves it running: the
    /// release sends nothing, which the deck would take as the same pad again.
    #[test]
    fn a_beat_loop_tap_is_one_press() {
        let mut m = mapper(r#"
            [[surface]]
            name = "board"
            [surface.i2c]
            address = 0x20
            [[surface.button]]
            pin = 0
            action = "beat_loop"
            beats = 4
        "#, Deck::A);
        assert!(matches!(decks(m.press(Key::Pin(0), false))[..], [CE::BeatLoop { beats, .. }] if beats == 4.0));
        assert!(decks(m.release(Key::Pin(0))).is_empty());
    }

    #[test]
    fn shift_layers_a_button_and_releases_what_was_pressed() {
        let mut m = mapper(BOARD, Deck::A);
        assert!(matches!(decks(m.press(Key::Pin(0), false))[..], [CE::PlayPause]));
        assert!(m.release(Key::Pin(0)).is_empty());
        // Hold SHIFT: the same pin is now CUE, and its release is CUE's release
        // even though SHIFT let go first.
        m.press(Key::Pin(1), false);
        assert!(m.shift_held());
        assert!(matches!(decks(m.press(Key::Pin(0), false))[..], [CE::Cue { pressed: true }]));
        m.release(Key::Pin(1));
        assert!(!m.shift_held());
        assert!(matches!(decks(m.release(Key::Pin(0)))[..], [CE::Cue { pressed: false }]));
        // A pin with only a plain binding still works under SHIFT.
        m.press(Key::Pin(1), false);
        assert!(matches!(decks(m.press(Key::Pin(2), false))[..], [CE::HotCueTrigger { slot: 3, held: true }]));
        assert!(matches!(decks(m.release(Key::Pin(2)))[..], [CE::HotCueRelease { slot: 3 }]));
    }

    /// A jog with `scale` below 1 adds its ticks up: 0.25 sends one step
    /// every fourth tick, and turning back starts the count again.
    #[test]
    fn a_jog_below_one_step_per_tick_adds_up() {
        let mut m = mapper(r#"
            [[surface]]
            name = "ctl"
            [surface.midi]
            port = "X"
            [[surface.encoder]]
            cc = 0x20
            cc_mode = "offset64"
            action = "jog"
            scale = 0.25
        "#, Deck::A);
        let jog = |m: &mut Mapper, v: u8| -> Vec<i32> {
            decks(m.cc(0, 0x20, v)).into_iter().filter_map(|e| match e { CE::JogDelta { delta, .. } => Some(delta), _ => None }).collect()
        };
        let sent: Vec<Vec<i32>> = (0..8).map(|_| jog(&mut m, 65)).collect();
        assert_eq!(sent.concat(), vec![1, 1], "two steps from eight ticks");
        assert!(sent[..3].iter().all(|v| v.is_empty()) && sent[3] == vec![1]);
        jog(&mut m, 65); jog(&mut m, 65); jog(&mut m, 65);   // 0.75 forward …
        assert!(jog(&mut m, 63).is_empty(), "… is dropped when it turns back");
        assert!(jog(&mut m, 63).is_empty() && jog(&mut m, 63).is_empty());
        assert_eq!(jog(&mut m, 63), vec![-1]);
        // A fast turn: 8 ticks in one message is 2 steps at once.
        assert_eq!(jog(&mut m, 72), vec![2]);
    }

    #[test]
    fn encoders_scale_reverse_and_layer() {
        let mut m = mapper(BOARD, Deck::A);
        assert!(matches!(decks(m.delta(Key::Pins(4, 5), 1))[..], [CE::BrowseEncoderDelta { delta: 1 }]));
        assert!(matches!(decks(m.delta(Key::Pins(6, 7), 2))[..], [CE::JogDelta { delta: -6, .. }]));
        m.press(Key::Pin(1), false);
        assert!(matches!(m.delta(Key::Pins(4, 5), -1)[..], [Event::Ui(UiEvent::ZoomStep(-1))]));
    }

    const MIDI: &str = r#"
        [[surface]]
        name = "ctl"
        [surface.midi]
        port = "X"
        [[surface.button]]
        note = 0x10
        action = "cue"
        deck = "A"
        [[surface.button]]
        note = 0x11
        action = "cue"
        deck = "B"
        [[surface.button]]
        note_off = 0x20
        action = "load"
        [[surface.button]]
        cc = 0x30
        action = "sync"
        [[surface.encoder]]
        cc = 0x40
        action = "browse"
        cc_mode = "offset64"
        [[surface.fader]]
        cc = 0x50
        action = "tempo"
        invert = true
        [[surface.fader]]
        cc = 0x51
        cc_lsb = 0x52
        action = "needle"
        center_detent = false
    "#;

    #[test]
    fn midi_verbs() {
        let mut m = mapper(MIDI, Deck::A);
        assert!(matches!(decks(m.note_on(0, 0x10, 100))[..], [CE::Cue { pressed: true }]));
        assert!(matches!(decks(m.note_on(0, 0x10, 0))[..], [CE::Cue { pressed: false }]));   // vel 0 = release
        assert!(m.note_on(0, 0x11, 100).is_empty());                                        // deck B's note
        assert!(m.note_on(0, 0x20, 100).is_empty());                                        // note_off source: the On is not it
        assert!(matches!(decks(m.note_off(0, 0x20))[..], [CE::Load]));
        assert!(matches!(decks(m.cc(0, 0x30, 127))[..], [CE::SyncToggle]));
        assert!(m.cc(0, 0x30, 0).is_empty());
        assert!(matches!(decks(m.cc(0, 0x40, 62))[..], [CE::BrowseEncoderDelta { delta: -2 }]));
        assert!(matches!(decks(m.cc(0, 0x50, 127))[..], [CE::TempoFader { position }] if position < 0.001));
        assert!(matches!(decks(m.cc(0, 0x50, 64))[..], [CE::TempoFader { position }] if (position - 0.5).abs() < 1e-6));
        // 14-bit: MSB arms, LSB fires.
        assert!(m.cc(0, 0x51, 0x7F).is_empty());
        assert!(matches!(decks(m.cc(0, 0x52, 0x7F))[..], [CE::NeedleSearch { position }] if (position - 1.0).abs() < 1e-6));
    }

    #[test]
    fn deck_b_sees_its_own_table() {
        let mut m = mapper(MIDI, Deck::B);
        assert!(m.note_on(0, 0x10, 100).is_empty());
        assert!(matches!(decks(m.note_on(0, 0x11, 100))[..], [CE::Cue { pressed: true }]));
        assert!(matches!(decks(m.note_off(0, 0x20))[..], [CE::Load]));                       // untagged: both decks
    }
}


/// One browse knob, two decks (Dan's rig: an S2 on deck A, deck B through
/// it): both decks hear every message and must agree which one a turn
/// drives.  Only the picked deck can see its browser close, so it says so.
#[cfg(test)]
mod picker_tests {
    use super::*;
    use crate::surface::config::SurfaceFile;

    const S: &str = "[[surface]]\nname = \"x\"\ndecks = 2\n[surface.midi]\nport = \"x\"\n\
        [[surface.encoder]]\ncc = 4\nchannel = 2\naction = \"deck_pick\"\n\
        [[surface.button]]\nnote = 1\nchannel = 2\naction = \"deck_pick_push\"\n";

    fn pair() -> (Mapper, Mapper) {
        let s = &SurfaceFile::parse(S).unwrap().surface[0];
        (Mapper::new(s, Deck::A), Mapper::new(s, Deck::B))
    }
    fn both(a: &mut Mapper, b: &mut Mapper, f: impl Fn(&mut Mapper) -> Vec<Event>) -> (Vec<Event>, Vec<Event>) { (f(a), f(b)) }
    fn turn(m: &mut Mapper, n: i32) -> Vec<Event> { m.cc(2, 4, if n >= 0 { n as u8 } else { (128 + n) as u8 }) }
    fn push(m: &mut Mapper) -> Vec<Event> { let mut v = m.note_on(2, 1, 127); v.extend(m.note_off(2, 1)); v }
    fn is(e: &[Event], want: &str) -> bool { format!("{e:?}").contains(want) }

    #[test]
    fn turn_picks_push_opens_turn_scrolls_push_loads() {
        let (mut a, mut b) = pair();
        // At the start deck A is picked: framed, B not.
        assert!(matches!(a.picker.tick(false).0, Some(Event::Ui(UiEvent::BrowsePicked(true)))));
        assert!(matches!(b.picker.tick(false).0, Some(Event::Ui(UiEvent::BrowsePicked(false)))));
        // Turn: B is picked.
        let (ea, eb) = both(&mut a, &mut b, |m| turn(m, 1));
        assert!(is(&ea, "BrowsePicked(false)") && is(&eb, "BrowsePicked(true)"));
        // Push: B's browser opens, A does nothing.
        let (ea, eb) = both(&mut a, &mut b, push);
        assert!(ea.is_empty() && is(&eb, "ShowBrowse(true)"), "{ea:?} {eb:?}");
        // Turn: B scrolls, A stays put (and doesn't change the pick).
        let (ea, eb) = both(&mut a, &mut b, |m| turn(m, 2));
        assert!(ea.is_empty() && is(&eb, "BrowseEncoderDelta { delta: 2 }"), "{ea:?} {eb:?}");
        // Push: B loads.
        let (ea, eb) = both(&mut a, &mut b, push);
        assert!(ea.is_empty() && is(&eb, "Load"), "{ea:?} {eb:?}");
        // B's track loaded, its browser closed: B tells everyone (after the settle time).
        std::thread::sleep(std::time::Duration::from_millis(420));
        let (_, sync) = b.picker.tick(false);
        let sync = sync.expect("B reports its browser closed");
        assert_eq!(sync, [0xBF, 0x7F, 0]);
        assert!(a.cc(15, 0x7F, sync[2]).is_empty());       // A hears it (through forward / the hub)
        // Turn picks again, on both: A.
        let (ea, eb) = both(&mut a, &mut b, |m| turn(m, -1));
        assert!(is(&ea, "BrowsePicked(true)") && is(&eb, "BrowsePicked(false)"), "{ea:?} {eb:?}");
    }

    #[test]
    fn a_long_push_is_back_and_the_browser_just_opened_is_not_taken_for_closed() {
        let (mut a, _) = pair();
        a.picker.tick(false);
        assert!(is(&push(&mut a), "ShowBrowse(true)"));
        // The screen hasn't shown it yet: not reported closed.
        assert_eq!(a.picker.tick(false).1, None);
        assert_eq!(a.picker.tick(true).1, None, "open and showing: nothing to say");
        let _ = a.note_on(2, 1, 127);
        std::thread::sleep(LONG_PUSH + std::time::Duration::from_millis(20));
        assert!(is(&a.note_off(2, 1), "Back"));
        // A browser opened from the screen is reported open, so turns scroll it.
        let (mut a, _) = pair();
        a.picker.tick(false);
        assert_eq!(a.picker.tick(true).1, Some([0xBF, 0x7F, 1]));
        assert!(is(&turn(&mut a, 1), "BrowseEncoderDelta"));
    }
}
