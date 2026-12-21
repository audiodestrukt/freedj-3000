//! DVS: a timecode record on a turntable drives the deck (MENU → DVS).
//!
//! ```text
//! interface input ─► DvsInput (cpal input callback)
//!                      opendeck_timecode::Vinyl: armed, speed, position
//!                      │ DvsShared (atomics, every 10 ms)
//!                      ▼
//! output callback ─► DvsRender: while the record has the deck, the track
//!                    is read here at the record's signed speed (varispeed,
//!                    backwards, still), not through the processor and ring:
//!                    the sound is one output buffer behind the hand.
//! ```
//!
//! The decoder and the arm / needle-drop / follow rules are freedj-esp's,
//! from its P4 deck (crates/timecode). Modes as Serato's: ABS (needle
//! position is track position, 0:00 at the first groove), REL (speed and
//! direction only; cues and jumps on the deck still work) and INT (the
//! record is ignored, the deck plays on at the record's last speed).
//!
//! While the record drives: key lock is off (the pitch follows the
//! platter), stems and SLIP are not applied, loops wrap going forward and
//! win over ABS, as in Serato.

use crate::audio::NO_SEEK_PUB as NO_SEEK;
use arc_swap::ArcSwap;
use opendeck_timecode::vinyl::{Drive, VinylState};
use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering},
    Arc,
};

/// MENU → DVS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum DvsMode {
    #[default]
    Off,
    Abs,
    Rel,
    Int,
}

impl DvsMode {
    pub fn label(self) -> &'static str {
        match self { DvsMode::Off => "OFF", DvsMode::Abs => "ABS", DvsMode::Rel => "REL", DvsMode::Int => "INT" }
    }
    pub const ALL: [DvsMode; 4] = [DvsMode::Off, DvsMode::Abs, DvsMode::Rel, DvsMode::Int];
    fn from_u8(v: u8) -> DvsMode { *Self::ALL.get(v as usize).unwrap_or(&DvsMode::Off) }
    fn to_u8(self) -> u8 { Self::ALL.iter().position(|m| *m == self).unwrap_or(0) as u8 }
}

/// Between the input callback, the output callback and the app.
#[derive(Default)]
pub struct DvsShared {
    mode: AtomicU8,
    // The record (input → output, app), every 10 ms; a torn read across
    // two windows is harmless.
    armed: AtomicBool,
    signal: AtomicBool,
    locked: AtomicBool,
    settling: AtomicBool,
    speed: AtomicU32,
    peak: AtomicU32,
    pos_ms: AtomicI32,
    raw_ms: AtomicI32,
    drops: AtomicU32,
    /// Input buffer length, µs (half the sound's lag behind the record).
    pub in_us: AtomicU32,
    /// Bumped on every input buffer: the app sees the input is alive.
    pub in_seq: AtomicU64,
    // The output (output → app, processor).
    /// The record has the deck: the output callback renders it, the
    /// processor stands aside.
    pub driving: AtomicBool,
    /// The deck's signed speed as the record drives it (f32 bits).
    pub drive_speed: AtomicU32,
    /// ABS: jumps to the needle, and of those needle drops.
    pub seeks: AtomicU32,
    pub drop_jumps: AtomicU32,
}

impl DvsShared {
    pub fn mode(&self) -> DvsMode { DvsMode::from_u8(self.mode.load(Ordering::Relaxed)) }
    pub fn set_mode(&self, m: DvsMode) { self.mode.store(m.to_u8(), Ordering::Relaxed) }

    pub fn store(&self, s: &VinylState) {
        self.armed.store(s.armed, Ordering::Relaxed);
        self.signal.store(s.signal, Ordering::Relaxed);
        self.locked.store(s.locked, Ordering::Relaxed);
        self.settling.store(s.settling, Ordering::Relaxed);
        self.speed.store(s.speed.to_bits(), Ordering::Relaxed);
        self.peak.store(s.peak.to_bits(), Ordering::Relaxed);
        self.pos_ms.store(s.pos_ms.unwrap_or(-1), Ordering::Relaxed);
        self.raw_ms.store(s.raw_ms.unwrap_or(-1), Ordering::Relaxed);
        self.drops.store(s.drops, Ordering::Relaxed);
    }

    pub fn load(&self) -> VinylState {
        let opt = |v: i32| (v >= 0).then_some(v);
        VinylState {
            armed: self.armed.load(Ordering::Relaxed),
            signal: self.signal.load(Ordering::Relaxed),
            locked: self.locked.load(Ordering::Relaxed),
            settling: self.settling.load(Ordering::Relaxed),
            speed: f32::from_bits(self.speed.load(Ordering::Relaxed)),
            peak: f32::from_bits(self.peak.load(Ordering::Relaxed)),
            pos_ms: opt(self.pos_ms.load(Ordering::Relaxed)),
            raw_ms: opt(self.raw_ms.load(Ordering::Relaxed)),
            drops: self.drops.load(Ordering::Relaxed),
        }
    }

    /// The input went away (or DVS is off): forget the record.
    pub fn clear(&self) { self.store(&VinylState::default()); }

    pub fn driving(&self) -> bool { self.driving.load(Ordering::Relaxed) }
    pub fn drive_speed(&self) -> f32 { f32::from_bits(self.drive_speed.load(Ordering::Relaxed)) }

    /// What MENU → DVS shows beside the mode: the record's state.
    pub fn status(&self) -> &'static str {
        let s = self.load();
        if self.mode() == DvsMode::Off { return ""; }
        if self.in_seq.load(Ordering::Relaxed) == 0 { return "NO INPUT"; }
        match (s.armed, s.signal, s.locked) {
            (false, _, _) => "NO SIGNAL",
            (true, false, _) => "STOPPED",
            (true, true, true) => "LOCKED",
            (true, true, false) => "SPEED",
        }
    }
}

/// What the output callback needs to play the track itself.
pub(crate) struct DvsRender {
    pub shared: Arc<DvsShared>,
    pub samples: Arc<ArcSwap<crate::pcm::Pcm>>,
    pub position: Arc<AtomicU64>,
    pub in_flight: Arc<crate::audio::InFlight>,
    /// The deck reads backwards (reverse play).
    pub reading_rev: Arc<AtomicBool>,
    pub seek_request: Arc<AtomicU64>,
    pub loop_start: Arc<AtomicU64>,
    pub loop_end: Arc<AtomicU64>,
    pub loop_active: Arc<AtomicBool>,
    pub file_ch: usize,
    pub sample_rate: u32,
    // Callback-owned.
    pub drive: Drive,
    /// Read cursor, frames.
    pub cur: Option<f64>,
    /// Which buffer `cur` is in (its pointer): a LOAD starts again.
    pub buf_id: usize,
    /// Output frames rendered, ever: the drive's clock.
    pub clock: u64,
    /// The speed the last block ended on: the next ramps from it.
    pub last_speed: Option<f64>,
}

impl DvsRender {
    /// Render `out` (interleaved, `device_ch`) if the record has the deck.
    /// False: the ring plays as usual. Real-time safe.
    pub fn fill(&mut self, out: &mut [f32], device_ch: usize) -> bool {
        let mode = self.shared.mode();
        let st = self.shared.load();
        let wants = matches!(mode, DvsMode::Abs | DvsMode::Rel) && st.armed;
        let buf = self.samples.load();
        let ch = self.file_ch.max(1);
        let frames = buf.len() / ch;
        if !wants || frames < 2 {
            if let Some(c) = self.cur.take() {
                // Hand back: the processor carries on from the record's spot.
                let at = (c.round().max(0.0) as u64).min(frames as u64) * ch as u64;
                self.seek_request.store(at, Ordering::Release);
                self.position.store(at, Ordering::Relaxed);
                self.shared.driving.store(false, Ordering::Release);
                self.drive.reset();
                self.last_speed = None;
                log::info!("dvs: the deck has it back at frame {}", at / ch as u64);
            }
            return false;
        }
        let id = buf.id() as usize;
        let mut cur = match self.cur {
            Some(c) if id == self.buf_id => c,
            _ => {
                // Starting (or a new track): from the heard playhead, or a
                // pending jump.
                let req = self.seek_request.swap(NO_SEEK, Ordering::AcqRel);
                let p = if req != NO_SEEK { req } else {
                    let lp = self.loop_active.load(Ordering::Relaxed).then(|| (
                        self.loop_start.load(Ordering::Relaxed), self.loop_end.load(Ordering::Relaxed)));
                    crate::audio::heard_sample_in(self.position.load(Ordering::Relaxed), self.in_flight.load(Ordering::Relaxed),
                                                  self.reading_rev.load(Ordering::Relaxed), lp)
                };
                if self.cur.is_none() { log::info!("dvs: the record drives the deck ({:?})", mode); }
                else { log::info!("dvs: new buffer under the record: from frame {} (was {:.0})", p / ch as u64, self.cur.unwrap_or(0.0)); }
                self.buf_id = id;
                self.shared.driving.store(true, Ordering::Release);
                (p / ch as u64) as f64
            }
        };
        // A jump on the deck (cue, hot cue, search): REL takes it; in ABS
        // the needle decides.
        let req = self.seek_request.swap(NO_SEEK, Ordering::AcqRel);
        if req != NO_SEEK {
            log::info!("dvs: a deck jump to frame {} {}", req / ch as u64, if mode == DvsMode::Rel { "taken (REL)" } else { "ignored (ABS)" });
            if mode == DvsMode::Rel { cur = (req / ch as u64) as f64; }
        }

        let n = out.len() / device_ch.max(1);
        let sr = self.sample_rate as f64;
        let dt_ms = n as f64 * 1000.0 / sr;
        let now_ms = self.clock as f64 * 1000.0 / sr;
        let lead_ms = dt_ms + self.shared.in_us.load(Ordering::Relaxed) as f64 / 1000.0;
        let looping = self.loop_active.load(Ordering::Relaxed);
        let o = self.drive.step(&st, mode == DvsMode::Abs && !looping, now_ms, dt_ms,
                                cur * 1000.0 / sr, lead_ms, frames as f64 * 1000.0 / sr);
        if let Some(ms) = o.seek_ms {
            log::info!("dvs: ABS jump {:+.0} ms", ms - cur * 1000.0 / sr);
            cur = ms * sr / 1000.0;
        }
        let (ls, le) = (self.loop_start.load(Ordering::Relaxed) / ch as u64, self.loop_end.load(Ordering::Relaxed) / ch as u64);
        let lp = (looping && le > ls).then_some((ls as f64, le as f64));
        // The speed ramps across the block from where the last one ended: a
        // step each block put a ~100 Hz staircase on the pitch (a warble
        // like a low bit-rate file, 2026-11-24).
        let from = self.last_speed.unwrap_or(o.speed);
        // Below a crawl the sound fades out: a still record is silence, not
        // a held sample. The level glides with the speed, frame by frame: set
        // once a block, a held sample under a hand (the reading wandering
        // about zero) stepped in level every buffer and clicked.
        let level = |v: f64| (v.abs() / 0.05).min(1.0) as f32;
        read(&buf, ch, &mut cur, from, o.speed, (level(from), level(o.speed)), lp, out, device_ch);
        self.clock += n as u64;
        self.cur = Some(cur);
        self.last_speed = Some(o.speed);
        self.position.store(cur as u64 * ch as u64, Ordering::Relaxed);
        self.in_flight.store(0, Ordering::Relaxed);
        self.shared.drive_speed.store((o.speed as f32).to_bits(), Ordering::Relaxed);
        self.shared.seeks.store(self.drive.seeks, Ordering::Relaxed);
        self.shared.drop_jumps.store(self.drive.drops, Ordering::Relaxed);
        true
    }
}

/// Read `out` (interleaved, `device_ch`) from `buf` (`ch` channels) at
/// `cur`, the speed going from `from` to `to` frame by frame, looping in
/// `lp` going forward, the level going from `gain.0` to `gain.1`.
#[allow(clippy::too_many_arguments)]
fn read(buf: &[f32], ch: usize, cur: &mut f64, from: f64, to: f64, gain: (f32, f32), lp: Option<(f64, f64)>, out: &mut [f32], device_ch: usize) {
    let frames = buf.len() / ch;
    let last = (frames - 1) as f64;
    let n = out.len() / device_ch.max(1);
    let step = (to - from) / n.max(1) as f64;
    let mut speed = from;
    let mut nth = 0usize;
    // 4-point Hermite between samples: linear dulled the top end and let
    // images of it fold back down.
    for f in out.chunks_mut(device_ch.max(1)) {
        let i = cur.floor() as usize;
        let (h, j, k) = (i.saturating_sub(1), (i + 1).min(frames - 1), (i + 2).min(frames - 1));
        let t = (*cur - i as f64) as f32;
        nth += 1;
        let gain = gain.0 + (gain.1 - gain.0) * nth as f32 / n.max(1) as f32;
        for (d, s) in f.iter_mut().enumerate() {
            let c = d.min(ch - 1);
            *s = hermite(buf[h * ch + c], buf[i * ch + c], buf[j * ch + c], buf[k * ch + c], t) * gain;
        }
        speed += step;
        *cur += speed;
        if let Some((s, e)) = lp { if speed > 0.0 && *cur >= e { *cur -= e - s; } }
        *cur = cur.clamp(0.0, last);
    }
}

/// Catmull-Rom through y0..y3, at t in [0, 1) between y1 and y2.
#[inline]
fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, t: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * t + c2) * t + c1) * t + y1
}

/// The interface's input, decoded. Dropping it closes the stream.
pub struct DvsInput {
    _stream: cpal::Stream,
    pub device: String,
}

/// A setting for one layer of a multi-layer deck: `OPENDECK_DVS_INPUTS_B`
/// for layer B, else the plain name (layer A, or a deck on its own).
fn layer_env(name: &str, layer: Option<char>) -> Option<String> {
    layer.filter(|&c| c != 'A')
        .and_then(|c| std::env::var(format!("{name}_{c}")).ok())
        .or_else(|| std::env::var(name).ok())
        .filter(|v| !v.trim().is_empty())
}

/// Which input pair carries this layer's record (0 = inputs 1/2), from
/// OPENDECK_DVS_INPUTS ("3/4" or "3"; `_B` for layer B).  Unset, each layer
/// takes its own pair when the input has one (A 1/2, B 3/4: two turntables
/// into one 4-input interface), else 1/2.
fn input_pair(layer: Option<char>, setting: Option<&str>, channels: usize) -> usize {
    let pairs = (channels / 2).max(1);
    match setting.and_then(|v| v.split(['/', '-']).next().and_then(|n| n.trim().parse::<usize>().ok())) {
        Some(n) => n.saturating_sub(1),
        None => {
            let i = layer.map_or(0, |c| (c as usize).saturating_sub('A' as usize));
            if i < pairs { 2 * i } else { 0 }
        }
    }
}

impl DvsInput {
    /// Open the input (OPENDECK_DVS_DEVICE: part of its name; else the
    /// default; `_B` and so on for a later layer) and decode it into `shared`.
    pub fn open(shared: Arc<DvsShared>, layer: Option<char>) -> anyhow::Result<DvsInput> {
        use anyhow::Context;
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let device = match layer_env("OPENDECK_DVS_DEVICE", layer).ok_or(()) {
            Ok(want) => host.input_devices()?.find(|d| d.name().is_ok_and(|n| n.to_lowercase().contains(&want.to_lowercase())))
                .with_context(|| format!("no input device matching {want:?}"))?,
            Err(_) => host.default_input_device().context("no audio input")?,
        };
        let name = device.name().unwrap_or_else(|_| "?".into());
        let cfg = device.default_input_config().context("input config")?;
        let ch = cfg.channels() as usize;
        let rate = cfg.sample_rate().0;
        let left = input_pair(layer, layer_env("OPENDECK_DVS_INPUTS", layer).as_deref(), ch).min(ch.saturating_sub(2));
        let fmt = timecode_format();
        let mut vinyl = opendeck_timecode::Vinyl::new(rate, fmt);
        log::info!("dvs: input {name:?}, {ch} ch at {rate} Hz, record on inputs {}/{}, {}", left + 1, left + 2, fmt.label());
        let err = |e| log::warn!("dvs: input stream: {e}");
        let sh = Arc::clone(&shared);
        // OPENDECK_DVS_SWAP(_B)=1: the record's left and right swapped (a
        // crossed cable plays the deck backwards).
        let swap = layer_env("OPENDECK_DVS_SWAP", layer).is_some_and(|v| v.trim() == "1");
        if swap { log::info!("dvs: left and right swapped (OPENDECK_DVS_SWAP)"); }
        let mut swapped: Vec<f32> = Vec::with_capacity(if swap { 16384 } else { 0 });
        // The input is as time-critical as the output: a late callback
        // overruns the device and the decoder loses the record (the Brick,
        // its CPU busy drawing, re-found the needle every few seconds).
        // RT priority from inside cpal's thread, once, as the output does.
        let mut rt_asked = false;
        // Every 10 s: the frames that came in against the frames the clock
        // says should have.  Short = the input dropped audio (overruns).
        let mut count = (opendeck_types::time::Instant::now(), 0u64);
        let tag = layer.map_or(String::new(), |c| format!(" {c}"));
        let mut feed = move |data: &[f32]| {
            if !rt_asked { rt_asked = true; crate::audio::try_realtime("dvs input", 29); }
            count.1 += (data.len() / ch.max(1)) as u64;
            let secs = count.0.elapsed().as_secs_f64();
            if secs >= 10.0 {
                let pct = count.1 as f64 / (secs * rate as f64) * 100.0;
                if pct < 99.0 { log::warn!("dvs input{tag}: {pct:.1} % of the audio arrived in {secs:.0} s: the input is dropping blocks"); }
                else { log::info!("dvs input{tag}: {pct:.1} % of the audio arrived in {secs:.0} s"); }
                count = (opendeck_types::time::Instant::now(), 0);
            }
            if swap {
                swapped.clear();
                swapped.extend_from_slice(data);
                swap_pair(&mut swapped, ch, left);
                decode(&mut vinyl, &sh, &swapped, ch, left);
            } else {
                decode(&mut vinyl, &sh, data, ch, left);
            }
        };
        let config: cpal::StreamConfig = cfg.clone().into();
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::I16 => {
                let mut tmp: Vec<f32> = Vec::with_capacity(8192);
                device.build_input_stream(&config, move |d: &[i16], _: &_| {
                    tmp.clear();
                    tmp.extend(d.iter().map(|&s| s as f32 / 32768.0));
                    feed(&tmp);
                }, err, None)?
            }
            _ => device.build_input_stream(&config, move |d: &[f32], _: &_| feed(d), err, None)?,
        };
        stream.play()?;
        Ok(DvsInput { _stream: stream, device: name })
    }
}

/// OPENDECK_DVS_FORMAT=cd: a Serato control CD; else the record.
fn timecode_format() -> opendeck_timecode::Format {
    match std::env::var("OPENDECK_DVS_FORMAT").as_deref() {
        Ok("cd") | Ok("CD") => opendeck_timecode::Format::SeratoCd,
        _ => opendeck_timecode::Format::SeratoVinyl,
    }
}

/// Swap channels `left` and `left + 1` of every frame (interleaved, `ch`).
fn swap_pair(data: &mut [f32], ch: usize, left: usize) {
    if ch < 2 || left + 1 >= ch { return; }
    for f in data.chunks_exact_mut(ch) { f.swap(left, left + 1); }
}

/// One block of the input (interleaved, `ch` channels, the record on
/// `left`/`left + 1`) through the decoder into `shared`.
fn decode(vinyl: &mut opendeck_timecode::Vinyl, sh: &DvsShared, data: &[f32], ch: usize, left: usize) {
    vinyl.set_absolute(sh.mode() == DvsMode::Abs);
    vinyl.push_f32(data, ch, left);
    sh.store(&vinyl.state());
    let frames = data.len() / ch.max(1);
    sh.in_us.store((frames as u64 * 1_000_000 / vinyl.rate().max(1) as u64) as u32, Ordering::Relaxed);
    sh.in_seq.fetch_add(1, Ordering::Relaxed);
}

/// DVS in a plugin host: the host owns the interface and hands the deck's
/// audio input port here each block, so every hosted deck can have its own
/// input pair (Overdeck's `input = [a, b]`).  The decoder is made when the
/// deck starts, so the audio thread never allocates.
pub struct HostDvs { vinyl: opendeck_timecode::Vinyl, shared: Arc<DvsShared> }

impl HostDvs {
    pub fn new(shared: Arc<DvsShared>, rate: u32) -> HostDvs {
        HostDvs { vinyl: opendeck_timecode::Vinyl::new(rate, timecode_format()), shared }
    }

    /// One block of the input port, interleaved stereo.  Nothing while DVS
    /// is OFF (the port may hold anything then).
    pub fn feed(&mut self, stereo: &[f32]) {
        if self.shared.mode() == DvsMode::Off { return; }
        decode(&mut self.vinyl, &self.shared, stereo, 2, 0);
    }
}

/// Feed a test's record straight into `shared`, as the input callback does.
#[cfg(test)]
pub fn feed_for_test(vinyl: &mut opendeck_timecode::Vinyl, shared: &DvsShared, stereo: &[i16]) {
    vinyl.set_absolute(shared.mode() == DvsMode::Abs);
    vinyl.push_i16(stereo);
    shared.store(&vinyl.state());
    shared.in_us.store((stereo.len() as u64 / 2 * 1_000_000 / vinyl.rate() as u64) as u32, Ordering::Relaxed);
    shared.in_seq.fetch_add(1, Ordering::Relaxed);
}

/// Tests: a record on a turntable, feeding a deck's DVS input in real time.
#[cfg(test)]
pub(crate) mod turntable {
    use super::*;
    use opendeck_timecode::{decoder::synth::Signal, vinyl::START_MS, Format, Vinyl};
    use opendeck_types::time::Instant;
    use std::time::Duration;

    pub const SR: u32 = 48_000;

    /// A record on the turntable: renders `speed(t)` into the deck's DVS
    /// input in real time, 10 ms at a time, until told to stop.
    pub struct Turntable { stop: Arc<AtomicBool>, t: Option<std::thread::JoinHandle<()>> }

    impl Turntable {
        pub fn play(shared: Arc<DvsShared>, at_ms: f64, speed: impl Fn(f64) -> Option<(f64, f64)> + Send + 'static) -> Turntable {
            let stop = Arc::new(AtomicBool::new(false));
            let sd = Arc::clone(&stop);
            let t = std::thread::spawn(move || {
                let mut v = Vinyl::new(SR, Format::SeratoVinyl);
                let mut sig = Signal::new(Format::SeratoVinyl, SR, START_MS as f64 + at_ms);
                let mut buf = Vec::new();
                let t0 = Instant::now();
                let mut n = 0u32;
                while !sd.load(Ordering::Relaxed) {
                    let t = n as f64 / 100.0;
                    buf.clear();
                    match speed(t) {
                        // (speed, needle jump to ms: NaN = none)
                        Some((s, jump)) => {
                            if !jump.is_nan() { sig = Signal::new(Format::SeratoVinyl, SR, START_MS as f64 + jump); }
                            sig.render(s, SR as usize / 100, &mut buf);
                        }
                        None => buf.resize(SR as usize / 100 * 2, 0),   // needle up
                    }
                    feed_for_test(&mut v, &shared, &buf);
                    n += 1;
                    if let Some(w) = (t0 + Duration::from_millis(10) * n).checked_duration_since(Instant::now()) { std::thread::sleep(w); }
                }
            });
            Turntable { stop, t: Some(t) }
        }
    }
    impl Drop for Turntable {
        fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); if let Some(t) = self.t.take() { let _ = t.join(); } }
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use super::turntable::{Turntable, SR};

    /// Two turntables into one 4-input interface: deck A reads 1/2 and
    /// deck B 3/4 with nothing set; a setting wins; a 2-input card is 1/2 for all.
    /// A crossed cable: swapping the pair turns a backwards record forwards.
    #[test]
    fn a_swapped_pair_plays_forwards() {
        use opendeck_timecode::{decoder::synth::Signal, vinyl::START_MS, Format, Vinyl};
        let mut sig = Signal::new(Format::SeratoVinyl, SR, START_MS as f64 + 10_000.0);
        let mut buf = Vec::new();
        sig.render(1.0, SR as usize * 2, &mut buf);               // 2 s forward
        let mut crossed: Vec<f32> = buf.iter().map(|&v| v as f32 / 32768.0).collect();
        let speed = |data: &[f32]| { let mut v = Vinyl::new(SR, Format::SeratoVinyl); v.push_f32(data, 2, 0); v.state().speed };
        assert!(speed(&crossed) > 0.9, "as recorded, forwards: {}", speed(&crossed));
        swap_pair(&mut crossed, 2, 0);                            // the cable crossed
        assert!(speed(&crossed) < -0.9, "crossed, backwards: {}", speed(&crossed));
        swap_pair(&mut crossed, 2, 0);                            // OPENDECK_DVS_SWAP=1
        assert!(speed(&crossed) > 0.9, "swapped back, forwards: {}", speed(&crossed));
    }

    #[test]
    fn each_layer_reads_its_own_input_pair() {
        assert_eq!(input_pair(Some('A'), None, 4), 0);
        assert_eq!(input_pair(Some('B'), None, 4), 2);
        assert_eq!(input_pair(None, None, 4), 0, "a deck on its own: 1/2");
        assert_eq!(input_pair(Some('B'), None, 2), 0, "only one pair: 1/2");
        assert_eq!(input_pair(Some('C'), None, 4), 0, "no third pair: 1/2");
        assert_eq!(input_pair(Some('B'), Some("1/2"), 4), 0, "set: wins");
        assert_eq!(input_pair(Some('A'), Some("3/4"), 4), 2);
        assert_eq!(input_pair(Some('A'), Some("3"), 4), 2);
    }
    use crate::audio::AudioHandle;
    use opendeck_types::time::Instant;
    use std::time::Duration;

    fn track() -> Vec<f32> {
        // 5 minutes of a 10 Hz ramp, ±0.1.
        let frames = SR as usize * 300;
        let mut s = Vec::with_capacity(frames * 2);
        for i in 0..frames { let v = ((i % 4800) as f32 / 4800.0 - 0.5) * 0.2; s.push(v); s.push(v); }
        s
    }

    fn deck() -> AudioHandle { AudioHandle::open_test(track(), SR).unwrap() }

    /// A deck whose stand-in device records each 10 ms pull's loudest sample.
    fn traced() -> (AudioHandle, crate::audio::Trace) {
        let trace: crate::audio::Trace = Default::default();
        (AudioHandle::open_test_traced(track(), SR, 480, 10_000, Arc::clone(&trace)).unwrap(), trace)
    }

    /// Loudest sample heard in the last `secs`.
    fn heard(trace: &crate::audio::Trace, secs: f64) -> f32 {
        let since = Instant::now() - Duration::from_secs_f64(secs);
        trace.lock().unwrap().iter().filter(|(t, _)| *t >= since).fold(0.0, |m, (_, p)| m.max(*p))
    }

    fn pos_ms(d: &AudioHandle) -> f64 { d.position.load(Ordering::Relaxed) as f64 / 2.0 / SR as f64 * 1000.0 }

    fn wait(secs: f64) { std::thread::sleep(Duration::from_secs_f64(secs)); }

    /// A 10 kHz tone read at 33 +3 %: linear interpolation put it out
    /// 1–2 dB low with images folded back; Hermite keeps it within 0.5 dB.
    #[test]
    fn varispeed_keeps_the_top_end() {
        let sr = 48_000.0f64;
        let src: Vec<f32> = (0..48_000).map(|n| (n as f64 * 10_000.0 / sr * std::f64::consts::TAU).sin() as f32).collect();
        let sp = 1.03;
        let out: Vec<f32> = (100..20_000).map(|n| {
            let x = n as f64 * sp; let i = x.floor() as usize; let t = (x - i as f64) as f32;
            super::hermite(src[i - 1], src[i], src[i + 1], src[i + 2], t)
        }).collect();
        let rms = (out.iter().map(|v| v * v).sum::<f32>() / out.len() as f32).sqrt();
        let db = 20.0 * (rms / std::f32::consts::FRAC_1_SQRT_2).log10();
        assert!(db.abs() < 0.5, "10 kHz at +3 %: {db:.2} dB");
    }

    /// The record's speed changes every block; inside the renderer it must
    /// glide frame by frame, never step at a block edge. The track here is
    /// its own frame number, so what comes out is where it was read.
    #[test]
    fn the_speed_glides_across_blocks() {
        let buf: Vec<f32> = (0..20_000).map(|i| i as f32).collect();
        let (mut cur, mut out, mut heard) = (100.0, vec![0.0f32; 480], Vec::new());
        let mut last = 1.0;
        for (b, sp) in [1.0, 1.003, 0.997, 1.003, 1.0].into_iter().enumerate() {
            let _ = b;
            super::read(&buf, 1, &mut cur, last, sp, (1.0, 1.0), None, &mut out, 1);
            heard.extend_from_slice(&out);
            last = sp;
        }
        let steps: Vec<f64> = heard.windows(2).map(|w| (w[1] - w[0]) as f64).collect();
        let worst = steps.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max);
        // 0.6 % over a block of 480 frames, at most, and f32 rounding.
        assert!(worst < 0.006 / 480.0 + 2e-3, "the speed stepped by {worst:.5} between frames");
        assert!(steps.iter().all(|s| (0.996..1.004).contains(s)));
    }

    #[test]
    fn rel_the_record_plays_the_deck_forward_backward_and_still() {
        let (d, trace) = traced();
        d.dvs.set_mode(DvsMode::Rel);
        d.seek(SR as u64 * 2 * 10);             // the deck sits at 0:10
        let _tt = Turntable::play(Arc::clone(&d.dvs), 100_000.0, |t| Some((if t < 1.5 { 1.0 } else if t < 2.0 { -1.0 } else { 0.0 }, f64::NAN)));
        wait(0.6);
        assert!(d.dvs.driving(), "armed after 0.3 s of carrier");
        let a = pos_ms(&d);
        assert!((9_900.0..10_700.0).contains(&a), "REL starts where the deck was, not at the needle: {a}");
        wait(0.8);
        let b = pos_ms(&d);
        assert!((b - a - 800.0).abs() < 60.0, "forward at 1x: moved {} ms in 800", b - a);
        assert!(heard(&trace, 0.3) > 0.09, "the track is heard while the record turns");
        wait(0.5);                               // 1.4 → 1.9 s: backwards from 1.5
        let c = pos_ms(&d);
        assert!(c < b, "backwards: {b} → {c}");
        wait(0.5);
        let e = pos_ms(&d);
        wait(0.3);
        assert!((pos_ms(&d) - e).abs() < 5.0, "a still record holds the deck");
        assert!(heard(&trace, 0.2) < 1e-4, "and is silent");
        assert!(d.dvs.drive_speed().abs() < 0.01);
    }

    /// A deck in a plugin host (Overdeck): the host owns the interface and
    /// hands the deck its input port each block.  With DVS on, the record on
    /// that port plays the deck; OFF, the port is ignored.
    #[test]
    fn a_hosted_deck_plays_from_the_record_on_its_input_port() {
        use opendeck_timecode::{decoder::synth::Signal, vinyl::START_MS, Format};
        use crate::audio_out::{HostOut, HostOutput, HostSlot};
        let slot: HostSlot = Arc::new(std::sync::Mutex::new(None));
        let d = AudioHandle::open(Box::new(HostOut { sample_rate: SR, slot: Arc::clone(&slot) }), None).unwrap();
        d.load_samples(Arc::new(crate::pcm::Pcm::new(track())), SR, 2).unwrap();
        let mut out = slot.lock().unwrap().take().expect("the deck leaves its output for the host");
        let mut sig = Signal::new(Format::SeratoVinyl, SR, START_MS as f64 + 100_000.0);
        let (mut rec, mut input, mut buf) = (Vec::new(), Vec::new(), vec![0f32; SR as usize / 100 * 2]);
        // The host's callback, 10 ms a block in real time.
        let mut host = |secs: f64, out: &mut HostOutput| {
            let t0 = Instant::now();
            for n in 1..=(secs * 100.0) as u32 {
                rec.clear();
                sig.render(1.0, SR as usize / 100, &mut rec);
                input.clear();
                input.extend(rec.iter().map(|&v| v as f32 / 32768.0));
                out.feed_input(&input);
                out.fill(&mut buf);
                if let Some(w) = (t0 + Duration::from_millis(10) * n).checked_duration_since(Instant::now()) { std::thread::sleep(w); }
            }
        };

        host(0.6, &mut out);
        assert!(!d.dvs.driving(), "DVS OFF: the record on the input port is ignored");
        assert!(pos_ms(&d) < 50.0, "and the deck stays put: {}", pos_ms(&d));

        d.dvs.set_mode(DvsMode::Rel);
        host(0.6, &mut out);
        assert!(d.dvs.driving(), "DVS REL: the record on the input port takes the deck");
        let a = pos_ms(&d);
        host(0.8, &mut out);
        let b = pos_ms(&d);
        assert!((b - a - 800.0).abs() < 60.0, "and plays it at the record's speed: moved {} ms in 800", b - a);
    }

    /// A hand holding the record: the decoder's speed jitters about zero,
    /// and the level that fades a still record out must glide, not step at
    /// each buffer (a held sample whose level jumps every 10 ms clicks).
    #[test]
    fn a_held_record_fades_without_clicks() {
        use crate::audio_out::{HostOut, HostSlot};
        let slot: HostSlot = Arc::new(std::sync::Mutex::new(None));
        let d = AudioHandle::open(Box::new(HostOut { sample_rate: SR, slot: Arc::clone(&slot) }), None).unwrap();
        // A steady level, so the output shows the gain alone.
        d.load_samples(Arc::new(crate::pcm::Pcm::new(vec![0.5f32; SR as usize * 20])), SR, 2).unwrap();
        let mut out = slot.lock().unwrap().take().expect("the deck leaves its output for the host");
        d.dvs.set_mode(DvsMode::Rel);
        let mut buf = vec![0f32; SR as usize / 100 * 2];
        let mut heard = Vec::new();
        // Playing, then held: the reading wanders about a standstill.
        let speeds = [1.0; 10].into_iter().chain([0.0, 0.03, -0.02, 0.04, 0.0, 0.05, -0.03, 0.01, 0.0, 0.04, -0.01, 0.0].into_iter().cycle().take(60));
        for sp in speeds {
            d.dvs.store(&opendeck_timecode::VinylState { armed: true, signal: sp != 0.0, speed: sp, ..Default::default() });
            out.fill(&mut buf);
            heard.extend(buf.chunks(2).map(|f| f[0]));
        }
        assert!(d.dvs.driving());
        let step = heard.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(step < 0.005, "the level glides: largest step {step:.4} (0.5 full scale)");
    }

    /// A streaming load grows the track under a playing record: the record
    /// reads on through it, never back, and past where the first buffer
    /// ended.  (The track is known by its id, which a grow keeps.)
    #[test]
    fn the_record_plays_on_through_a_track_that_is_still_loading() {
        use crate::audio_out::{HostOut, HostSlot};
        let slot: HostSlot = Arc::new(std::sync::Mutex::new(None));
        let d = AudioHandle::open(Box::new(HostOut { sample_rate: SR, slot: Arc::clone(&slot) }), None).unwrap();
        // A rising ramp: anything read twice shows as a step down.
        let frames = SR as usize * 20;
        let ramp: Vec<f32> = (0..frames).flat_map(|i| { let v = i as f32 / frames as f32; [v, v] }).collect();
        let id = crate::pcm::new_id();
        d.load_streaming(Arc::new(crate::pcm::Pcm::of(id, ramp[..SR as usize * 2 * 4].to_vec())), ramp.len() as u64, SR, 2).unwrap();
        let mut out = slot.lock().unwrap().take().expect("the deck leaves its output for the host");
        d.dvs.set_mode(DvsMode::Rel);
        let mut buf = vec![0f32; SR as usize / 100 * 2];
        let mut heard = Vec::new();
        for n in 0..200 {
            if n == 100 { d.extend_samples(Arc::new(crate::pcm::Pcm::of(id, ramp.clone())), true); }
            d.dvs.store(&opendeck_timecode::VinylState { armed: true, signal: true, speed: 1.0, ..Default::default() });
            out.fill(&mut buf);
            heard.extend(buf.chunks(2).map(|f| f[0]));
        }
        assert!(d.dvs.driving());
        let start = heard.iter().position(|v| *v > 0.0).expect("the record plays");
        let back = heard[start..].windows(2).map(|w| w[0] - w[1]).fold(0f32, f32::max);
        assert!(back < 1e-5, "never reads back: largest step down {back:e}");
        assert!(heard.last().unwrap() * 20.0 > 1.5, "and got past the first grow's 4 s... at {} s", heard.last().unwrap() * 20.0);
    }

    #[test]
    fn abs_needle_position_is_track_position_and_a_drop_jumps() {
        let d = deck();
        d.dvs.set_mode(DvsMode::Abs);
        let _tt = Turntable::play(Arc::clone(&d.dvs), 30_000.0, |t| {
            if t < 1.0 { Some((1.0, f64::NAN)) }
            else if t < 1.3 { None }                                     // lift
            else if t < 1.31 { Some((1.0, 120_000.0)) }                  // drop at 2:00
            else { Some((1.0, f64::NAN)) }
        });
        wait(0.9);
        let p = pos_ms(&d);
        assert!((p - 30_900.0).abs() < 120.0, "ABS: the needle's place, 0:30 + 0.9 s: {p}");
        wait(1.0);                                // 1.9 s: landed at 2:00 + ~0.6 s
        let q = pos_ms(&d);
        assert!((q - 120_600.0).abs() < 200.0, "after the drop: {q}");
    }

    /// Back-cueing in ABS: the hand rocks the record back and forth over a
    /// beat; the deck follows the hand and never jumps.
    #[test]
    fn abs_back_cueing_follows_the_hand_without_jumps() {
        let d = deck();
        d.dvs.set_mode(DvsMode::Abs);
        let _tt = Turntable::play(Arc::clone(&d.dvs), 30_000.0, |t| {
            Some((if t < 0.6 { 1.0 } else if t < 2.6 { 1.8 * (t * 6.0).sin() } else { 1.0 }, f64::NAN))
        });
        wait(0.6);
        let placed = d.dvs.seeks.load(Ordering::Relaxed);
        let mut last = (pos_ms(&d), Instant::now());
        // Each step against the time it really took: the hand is at most
        // 1.8x, so a step may be ~2x the wall-clock gap plus a buffer's
        // slack. (A fixed 40 ms per "10 ms" failed when a loaded machine
        // slept the test 40-50 ms between looks.)
        let mut worst = (0.0f64, 0.0f64);   // (step, its gap), the most over
        for _ in 0..200 {
            wait(0.01);
            let (p, at) = (pos_ms(&d), Instant::now());
            let gap = at.duration_since(last.1).as_secs_f64() * 1000.0;
            let step = (p - last.0).abs();
            if step - 2.0 * gap > worst.0 - 2.0 * worst.1 { worst = (step, gap); }
            last = (p, at);
        }
        assert_eq!(d.dvs.seeks.load(Ordering::Relaxed), placed, "no jumps while rocking");
        assert!(worst.0 < 2.0 * worst.1 + 20.0,
                "the playhead only moved as the hand did: a {:.1} ms step in {:.1} ms", worst.0, worst.1);
    }

    #[test]
    fn int_and_off_hand_the_deck_back_where_the_record_left_it() {
        let d = deck();
        d.dvs.set_mode(DvsMode::Rel);
        let _tt = Turntable::play(Arc::clone(&d.dvs), 50_000.0, |_| Some((1.0, f64::NAN)));
        wait(1.0);
        assert!(d.dvs.driving());
        d.dvs.set_mode(DvsMode::Int);
        wait(0.1);
        assert!(!d.dvs.driving());
        let at = pos_ms(&d);
        d.set_playing(true);
        wait(0.5);
        let later = pos_ms(&d);
        assert!(later > at + 300.0 && later < at + 700.0, "the deck plays on from there: {at} → {later}");
    }

    #[test]
    fn music_on_the_input_never_takes_the_deck() {
        let d = deck();
        d.dvs.set_mode(DvsMode::Abs);
        // A wobbly 1 kHz-ish tone that is no steady record: 0.3x..2.7x.
        let _tt = Turntable::play(Arc::clone(&d.dvs), 0.0, |t| Some((1.5 + 1.2 * (t * 40.0).sin(), f64::NAN)));
        wait(1.0);
        assert!(!d.dvs.driving());
    }
}
