//! Pipeline stage implementations:
//!
//! - `ResampleStage`:      speed change without pitch change (no key-lock).
//!                         Uses `rubato` (pure Rust, sinc interpolation).
//!
//! - `TimestretechStage`:  speed change with constant pitch (key-lock).
//!                         Wraps Rubber Band Library R3 engine via C FFI.
//! - `BungeeStage`:        the same contract over Bungee (feature `bungee`,
//!                         on by default): an adaptive phase vocoder that is
//!                         much cheaper than R3.
//! - `WsolaStage`:         time-domain WSOLA (`wsola.rs`), pure Rust, a few
//!                         percent of a core: for boards that cannot afford
//!                         either of the above.  `Stretcher::from_env` picks
//!                         one at runtime from `OPENDECK_STRETCH`.

// The C++ engines are built only where build.rs can build them: it sets
// `cfg(rubberband)` and `cfg(bungee)` (not in a browser; Bungee also needs
// the `bungee` feature).  WSOLA, pure Rust, is always here.
#[cfg(rubberband)]
mod rubberband_sys;
#[cfg(rubberband)]
mod rubberband;
#[cfg(rubberband)]
pub use rubberband::{RbMode, TimestretechStage};
#[cfg(bungee)]
mod bungee_sys;
#[cfg(bungee)]
mod bungee;
#[cfg(bungee)]
pub use bungee::BungeeStage;
mod wsola;
pub use wsola::WsolaStage;

use opendeck_types::PipelineStage;

/// Block size fed to an engine at a time (frames, not samples).  512 gives
/// good latency at 44.1 kHz (~11 ms).
#[allow(dead_code)]   // no C++ engine in this build
pub(crate) const BLOCK_FRAMES: usize = 512;

// ── Engine selection ──────────────────────────────────────────────────────────

/// Which key-lock engine the deck runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// Rubber Band R3 ("Finer"): the reference quality, ~0.7 of a Pi 4 core.
    RubberBand,
    /// Rubber Band R2 ("Faster"): the same library's real-time engine for
    /// small CPUs; a phase vocoder like R3, several times cheaper.
    RubberBandR2,
    /// Rubber Band R3 with its short window: R3's engine at about half the
    /// cost, the one that fits a handheld (0.6 of a Brick core, est.).
    RubberBandR3Short,
    /// Bungee Basic: adaptive phase vocoder, a fraction of R3's cost.
    Bungee,
    /// WSOLA: time-domain, the SoundTouch family; cheapest, lowest quality.
    Wsola,
}

impl Engine {
    /// Whether this build has the engine: the C++ ones are not built in a
    /// browser, and Bungee only with the `bungee` feature.
    pub fn built(self) -> bool {
        match self { Engine::RubberBand | Engine::RubberBandR2 | Engine::RubberBandR3Short => cfg!(rubberband), Engine::Bungee => cfg!(bungee), Engine::Wsola => true }
    }

    /// The best engine this build has: Rubber Band, else Bungee, else WSOLA.
    pub fn best() -> Engine {
        [Engine::RubberBand, Engine::Bungee, Engine::Wsola].into_iter().find(|e| e.built()).unwrap_or(Engine::Wsola)
    }

    /// `OPENDECK_STRETCH=rubberband|rb|r3`, `r3-short`, `r2` (`rubberband-faster`),
    /// `bungee` or `wsola`; default the
    /// best this build has ([`Engine::best`]).  Unknown values, and engines
    /// this build lacks, fall back to that with a warning.
    pub fn from_env() -> Engine {
        let want = match std::env::var("OPENDECK_STRETCH").ok().as_deref().map(|v| v.trim().to_ascii_lowercase()) {
            None => return Engine::best(),
            Some(v) => match v.as_str() {
                "rubberband" | "rb" | "r3" | "" => Engine::RubberBand,
                "r2" | "rubberband-faster" | "rb2" => Engine::RubberBandR2,
                "r3-short" | "r3short" | "r3s" => Engine::RubberBandR3Short,
                "bungee" => Engine::Bungee,
                "wsola" | "soundtouch" => Engine::Wsola,
                other => {
                    log::warn!("OPENDECK_STRETCH={other:?} unknown (rubberband|r3-short|r2|bungee|wsola); using {}", Engine::best().name());
                    return Engine::best();
                }
            },
        };
        if want.built() { return want; }
        log::warn!("OPENDECK_STRETCH asks for {} but this build has none; using {}", want.name(), Engine::best().name());
        Engine::best()
    }

    pub fn name(self) -> &'static str {
        match self { Engine::RubberBand => "Rubber Band R3", Engine::RubberBandR2 => "Rubber Band R2", Engine::RubberBandR3Short => "Rubber Band R3 short", Engine::Bungee => "Bungee", Engine::Wsola => "WSOLA" }
    }
}

/// A key-lock stage of whichever engine.
pub enum Stretcher {
    #[cfg(rubberband)]
    RubberBand(TimestretechStage),
    #[cfg(bungee)]
    Bungee(BungeeStage),
    Wsola(WsolaStage),
}

impl Stretcher {
    /// A stage of `engine`, or of [`Engine::best`] if this build lacks it.
    pub fn new(engine: Engine, sample_rate: u32, channels: u8) -> Self {
        let engine = if engine.built() { engine } else { Engine::best() };
        match engine {
            #[cfg(rubberband)]
            Engine::RubberBand => Stretcher::RubberBand(TimestretechStage::new(sample_rate, channels)),
            #[cfg(rubberband)]
            Engine::RubberBandR2 => Stretcher::RubberBand(TimestretechStage::with_mode(sample_rate, channels, RbMode::R2)),
            #[cfg(rubberband)]
            Engine::RubberBandR3Short => Stretcher::RubberBand(TimestretechStage::with_mode(sample_rate, channels, RbMode::R3Short)),
            #[cfg(bungee)]
            Engine::Bungee => Stretcher::Bungee(BungeeStage::new(sample_rate, channels)),
            // WSOLA, and (never chosen above) an engine not built.
            #[allow(unreachable_patterns)]
            _ => Stretcher::Wsola(WsolaStage::new(sample_rate, channels)),
        }
    }

    /// The engine named by `OPENDECK_STRETCH` (see `Engine::from_env`).
    pub fn from_env(sample_rate: u32, channels: u8) -> Self {
        let engine = Engine::from_env();
        log::info!("key-lock engine: {}", engine.name());
        Self::new(engine, sample_rate, channels)
    }

    pub fn engine(&self) -> Engine {
        match self {
            #[cfg(rubberband)]
            Stretcher::RubberBand(s) => match s.mode() { RbMode::R3 => Engine::RubberBand, RbMode::R3Short => Engine::RubberBandR3Short, RbMode::R2 => Engine::RubberBandR2 },
            #[cfg(bungee)]
            Stretcher::Bungee(_) => Engine::Bungee,
            Stretcher::Wsola(_) => Engine::Wsola,
        }
    }

    fn inner(&mut self) -> &mut dyn PipelineStage {
        match self {
            #[cfg(rubberband)]
            Stretcher::RubberBand(s) => s,
            #[cfg(bungee)]
            Stretcher::Bungee(s) => s,
            Stretcher::Wsola(s) => s,
        }
    }

    fn inner_ref(&self) -> &dyn PipelineStage {
        match self {
            #[cfg(rubberband)]
            Stretcher::RubberBand(s) => s,
            #[cfg(bungee)]
            Stretcher::Bungee(s) => s,
            Stretcher::Wsola(s) => s,
        }
    }
}

impl PipelineStage for Stretcher {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) { self.inner().process(input, output) }
    fn set_speed(&mut self, speed: f32) { self.inner().set_speed(speed) }
    fn set_pitch_semitones(&mut self, semitones: f32) { self.inner().set_pitch_semitones(semitones) }
    fn latency_frames(&self) -> usize { self.inner_ref().latency_frames() }
    fn output_delay_frames(&self) -> usize { self.inner_ref().output_delay_frames() }
    fn reset(&mut self) { self.inner().reset() }
}

// ── ResampleStage (no key-lock) ───────────────────────────────────────────────

pub struct ResampleStage {
    speed:   f32,
}

impl ResampleStage {
    pub fn new(_sample_rate: u32, _channels: u8) -> Self {
        Self { speed: 1.0 }
    }
}

impl PipelineStage for ResampleStage {
    fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        // TODO: run rubato SincFixedOut resampler at self.speed ratio.
        output.extend_from_slice(input);
    }

    fn set_speed(&mut self, speed: f32) {
        self.speed = speed;
    }

    fn set_pitch_semitones(&mut self, _semitones: f32) {
        // No pitch shifting — pitch follows speed.
    }

    fn latency_frames(&self) -> usize {
        256 // rubato SincFixedOut at quality 5
    }

    fn reset(&mut self) {
        // TODO: flush rubato internal state
    }
}

// ── Performance regression guard ──────────────────────────────────────────────
#[cfg(all(test, rubberband))]
mod perf {
    use super::*;
    use opendeck_types::PipelineStage;
    use opendeck_types::time::Instant;

    const SR: u32 = 48_000;
    const CH: usize = 2;
    const BLOCK: usize = 512;          // matches the app's BLOCK_FRAMES

    /// Deterministic broadband stereo test signal (interleaved f32), `secs` long.
    /// A handful of detuned partials plus a cheap LCG "noise" floor so Rubber Band
    /// does representative work (silence would let it short-circuit).
    fn signal(secs: f32) -> Vec<f32> {
        let n = (secs * SR as f32) as usize;
        let mut out = Vec::with_capacity(n * CH);
        let mut lcg: u32 = 0x1234_5678;
        for i in 0..n {
            let t = i as f32 / SR as f32;
            let mut s = 0.0f32;
            for (f, a) in [(110.0, 0.30), (277.3, 0.22), (523.7, 0.16), (1500.9, 0.10)] {
                s += a * (2.0 * std::f32::consts::PI * f * t).sin();
            }
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (lcg >> 9) as f32 / (1u32 << 23) as f32 - 0.5; // ~[-0.5,0.5)
            s += 0.05 * noise;
            out.push(s * 0.9);       // L
            out.push(s * 0.9);       // R
        }
        out
    }

    /// Process `input` through the stage in BLOCK-frame chunks; return wall time.
    fn run(stage: &mut dyn PipelineStage, input: &[f32]) -> std::time::Duration {
        let mut scratch = Vec::with_capacity(BLOCK * CH * 8);
        let t0 = Instant::now();
        for chunk in input.chunks(BLOCK * CH) {
            scratch.clear();
            stage.process(chunk, &mut scratch);
        }
        t0.elapsed()
    }

    /// Machine-speed calibration independent of Rubber Band: time a fixed batch
    /// of 1024-point FFTs (rustfft), the same class of SIMD/FP DSP work R3 does.
    /// Normalising the timestretch time by this makes the guard roughly
    /// machine-independent — a real R3 regression shifts `rb_time / calib` on any
    /// box, while a faster/slower CPU moves both together and cancels out.
    fn calibrate() -> std::time::Duration {
        use rustfft::{num_complex::Complex, FftPlanner};
        const N: usize = 1024;
        // Sized so the calibration takes ~200 ms — comparable to the R3
        // measurement, so both are equally stable. A too-short calibration is
        // dominated by turbo-ramp / scheduling noise and the ratio jitters.
        const ITERS: usize = 160_000;
        let fft = FftPlanner::<f32>::new().plan_fft_forward(N);
        let mut buf: Vec<Complex<f32>> = (0..N)
            .map(|i| Complex::new((i as f32 * 0.017).sin(), 0.0))
            .collect();
        let t0 = Instant::now();
        for _ in 0..ITERS {
            fft.process(&mut buf);
            // Re-normalise so values don't blow up over 4000 forward FFTs
            // (keeps the work honest without allocating).
            let s = 1.0 / N as f32;
            for c in buf.iter_mut() { *c *= s; }
        }
        t0.elapsed()
    }

    /// Two guards on the R3 timestretch cost, checked at 1.0×, 0.5× (heaviest —
    /// it emits ~2× frames), and 2.0×:
    ///
    /// 1. **Normalised ratio** `rb_time / fft_calibration` — the primary
    ///    regression catch. Because both are f32 DSP measured on the same box in
    ///    the same run, a faster/slower CPU cancels out and the ratio is stable
    ///    to ~1% (desktop: 2.49 / 4.57 / 1.94). A real R3 regression shifts it on
    ///    *any* machine, so the band can be tight (≈1.7× the desktop value —
    ///    catches a ~70% slowdown while tolerating cross-CPU drift).
    /// 2. **Absolute RTF** `rb_time / audio_duration` — the viability floor:
    ///    < 1.0 means the DSP keeps up. Sized for the Pi 5 target with margin;
    ///    also the backstop if the FFT calibration itself ever regressed.
    ///
    /// Both are always printed (`make perf` / `--nocapture`) so a sub-threshold
    /// creep shows as a trend. `OPENDECK_RTF_CEIL=<scale>` relaxes/tightens both
    /// (e.g. on hardware slower than the Pi 5, or for a stricter local check).
    #[test]
    fn timestretch_realtime_factor() {
        let secs = 8.0f32;
        let audio = signal(secs);

        let scale: f64 = std::env::var("OPENDECK_RTF_CEIL")
            .ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);

        // Warm the calibration path once, then measure it — the machine-speed
        // reference the R3 cost is normalised against.
        calibrate();
        let calib = calibrate().as_secs_f64();

        // speed, normalised-ratio ceiling, absolute-RTF ceiling.
        for (speed, norm_ceil, rtf_ceil) in
            [(1.0f32, 4.2f64, 0.80f64), (0.5, 7.5, 1.10), (2.0, 3.3, 0.60)]
        {
            let mut stage = TimestretechStage::new(SR, CH as u8);
            stage.set_speed(speed);
            run(&mut stage, &signal(1.0));            // warm up

            let elapsed = run(&mut stage, &audio).as_secs_f64();
            let rtf  = elapsed / secs as f64;
            let norm = elapsed / calib;
            let (nc, rc) = (norm_ceil * scale, rtf_ceil * scale);
            println!(
                "@ {:.2}x  norm(rb/fft) = {:.3} (ceil {:.2})   RTF = {:.4} (ceil {:.2})   \
                 rb {:.0}ms calib {:.0}ms",
                speed, norm, nc, rtf, rc, elapsed * 1000.0, calib * 1000.0,
            );
            assert!(
                norm < nc,
                "timestretch regression @ {speed:.2}x: normalised cost {norm:.2} ≥ {nc:.2} \
                 — R3 got slower relative to the FFT calibration (a DSP change or a \
                 heavier Rubber Band config; independent of CPU speed)",
            );
            assert!(
                rtf < rc,
                "timestretch not real-time @ {speed:.2}x: RTF {rtf:.3} ≥ {rc:.2} \
                 — either an un-optimised build or hardware slower than the Pi 5 target",
            );
        }
    }

    /// R2, the handhelds' Rubber Band: it must cost well under R3 on the
    /// same machine (the point of it), be real-time, and keep the frame
    /// accounting every engine keeps (output = input / speed), since SYNC
    /// counts on it.
    #[test]
    fn r2_and_r3_short_are_cheaper_than_r3_and_keep_count() {
        let secs = 8.0f32;
        let audio = signal(secs);
        let cost = |mode: RbMode, speed: f32| {
            let mut stage = TimestretechStage::with_mode(SR, CH as u8, mode);
            stage.set_speed(speed);
            run(&mut stage, &signal(1.0));
            run(&mut stage, &audio).as_secs_f64()
        };
        for speed in [1.0f32, 0.92, 1.08] {
            let (r3, r2, r3s) = (cost(RbMode::R3, speed), cost(RbMode::R2, speed), cost(RbMode::R3Short, speed));
            println!("r3 short @ {speed:.2}x  {:.0} ms vs r3 {:.0} ms ({:.2}x)", r3s * 1000.0, r3 * 1000.0, r3 / r3s);
            assert!(r3s < r3 * 0.75, "R3 short {r3s:.3}s is not cheaper than R3 {r3:.3}s @ {speed}");
            println!("r2 @ {speed:.2}x  {:.0} ms vs r3 {:.0} ms ({:.2}x)   RTF {:.4}", r2 * 1000.0, r3 * 1000.0, r3 / r2, r2 / secs as f64);
            assert!(r2 < r3 * 0.85, "R2 {r2:.3}s is not cheaper than R3 {r3:.3}s @ {speed}");
            assert!(r2 / (secs as f64) < 0.5, "R2 not real-time @ {speed}");
        }
        // Frame accounting: R2 holds back no more than R3 does.
        let short = |mode: RbMode| {
            let mut st = TimestretechStage::with_mode(SR, CH as u8, mode);
            assert_eq!(st.mode(), mode);
            st.set_speed(1.08);
            let mut out = Vec::new();
            let input = signal(4.0);
            for c in input.chunks(BLOCK_FRAMES * CH) { st.process(c, &mut out); }
            (input.len() / CH) as f64 / 1.08 - (out.len() / CH) as f64
        };
        let (s3, s2, s3s) = (short(RbMode::R3), short(RbMode::R2), short(RbMode::R3Short));
        println!("held back at 1.08x: r3 {s3:.0} frames, r2 {s2:.0}, r3 short {s3s:.0}");
        assert!(s2 <= s3.max(0.0) + BLOCK_FRAMES as f64, "R2 holds back {s2:.0} frames, R3 {s3:.0}");
        assert!(s3s <= s3.max(0.0) + BLOCK_FRAMES as f64, "R3 short holds back {s3s:.0} frames, R3 {s3:.0}");
    }

    /// The tests that set OPENDECK_STRETCH, one at a time.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn opendeck_stretch_picks_r2_and_r3_short() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for v in ["r2", "R2", "rubberband-faster"] {
            std::env::set_var("OPENDECK_STRETCH", v);
            assert_eq!(Engine::from_env(), Engine::RubberBandR2, "{v}");
            assert_eq!(Stretcher::from_env(SR, CH as u8).engine(), Engine::RubberBandR2, "{v}");
        }
        std::env::set_var("OPENDECK_STRETCH", "r3-short");
        assert_eq!(Stretcher::from_env(SR, CH as u8).engine(), Engine::RubberBandR3Short);
        std::env::set_var("OPENDECK_STRETCH", "r3");
        assert_eq!(Stretcher::from_env(SR, CH as u8).engine(), Engine::RubberBand);
        std::env::remove_var("OPENDECK_STRETCH");
    }

    /// Bungee's cost next to R3's, same signal, same chunking.  Printed by
    /// `make perf`; asserted only against the real-time floor (it is the
    /// cheap engine, so the ceilings are the R3 ones).
    #[cfg(bungee)]
    #[test]
    fn bungee_realtime_factor() {
        let secs = 8.0f32;
        let audio = signal(secs);
        calibrate();
        let calib = calibrate().as_secs_f64();
        for (speed, rtf_ceil) in [(1.0f32, 0.80f64), (0.5, 1.10), (2.0, 0.60)] {
            let mut stage = BungeeStage::new(SR, CH as u8);
            stage.set_speed(speed);
            run(&mut stage, &signal(1.0));
            let elapsed = run(&mut stage, &audio).as_secs_f64();
            let rtf = elapsed / secs as f64;
            println!(
                "bungee @ {:.2}x  norm(bungee/fft) = {:.3}   RTF = {:.4} (ceil {:.2})   bungee {:.0}ms calib {:.0}ms",
                speed, elapsed / calib, rtf, rtf_ceil, elapsed * 1000.0, calib * 1000.0,
            );
            assert!(rtf < rtf_ceil, "bungee not real-time @ {speed:.2}x: RTF {rtf:.3}");
        }
    }

    /// WSOLA: the cheap engine.  Printed alongside the others under
    /// `make perf`; asserted against a tight real-time floor since being
    /// cheap is its whole point.
    #[test]
    fn wsola_realtime_factor() {
        let secs = 8.0f32;
        let audio = signal(secs);
        calibrate();
        let calib = calibrate().as_secs_f64();
        for (speed, rtf_ceil) in [(1.0f32, 0.10f64), (0.5, 0.15), (2.0, 0.10), (0.92, 0.15)] {
            let mut stage = WsolaStage::new(SR, CH as u8);
            stage.set_speed(speed);
            run(&mut stage, &signal(1.0));
            let elapsed = run(&mut stage, &audio).as_secs_f64();
            let rtf = elapsed / secs as f64;
            println!(
                "wsola @ {:.2}x  norm(wsola/fft) = {:.3}   RTF = {:.4} (ceil {:.2})   wsola {:.1}ms calib {:.0}ms",
                speed, elapsed / calib, rtf, rtf_ceil, elapsed * 1000.0, calib * 1000.0,
            );
            assert!(rtf < rtf_ceil, "wsola not cheap @ {speed:.2}x: RTF {rtf:.3}");
        }
    }

    /// WSOLA keeps the same frame contract as the other engines.
    #[test]
    fn wsola_frame_accounting_and_signal() {
        for speed in [0.5f32, 0.92, 1.0, 1.08, 2.0] {
            let mut stage = WsolaStage::new(SR, CH as u8);
            frame_accounting_and_signal(&mut stage, speed);
        }
    }

    /// Bungee renders `in / speed` frames per push and real audio, not silence.
    #[cfg(bungee)]
    #[test]
    fn bungee_frame_accounting_and_signal() {
        for speed in [0.5f32, 0.92, 1.0, 1.08, 2.0] {
            let mut stage = BungeeStage::new(SR, CH as u8);
            frame_accounting_and_signal(&mut stage, speed);
        }
    }

    /// A CUE on a kick: after a reset the stream starts on a hard attack at
    /// its very first frame (no history).  The output's first 5 ms must carry
    /// that attack at full level and on time, at the speeds a DJ plays at.
    /// Before the start pad / trim, R3 output nothing for the first ~53 ms.
    #[test]
    fn rubberband_keeps_the_transient_at_a_cue() {
        let kick = |n: usize| -> Vec<f32> {
            (0..n).flat_map(|i| {
                let t = i as f32 / SR as f32;
                let f = 55.0 + 120.0 * (-t * 40.0).exp();
                let v = 0.7 * (2.0 * std::f32::consts::PI * f * t).sin() * (-t * 12.0).exp()
                      + if i < 40 { 0.4 * (1.0 - i as f32 / 40.0) } else { 0.0 };
                [v, v]
            }).collect()
        };
        let input = kick(SR as usize / 2);
        let peak_in = input[..(SR as usize / 200) * CH].iter().fold(0f32, |m, x| m.max(x.abs()));
        for speed in [0.92f32, 1.0, 1.08] {
            let mut stage = TimestretechStage::new(SR, CH as u8);
            // Something else played first, then CUE: set speed, reset, play.
            stage.set_speed(speed);
            let mut junk = Vec::new();
            stage.process(&signal(0.5), &mut junk);
            stage.reset();
            let mut out = Vec::new();
            for chunk in input.chunks(BLOCK * CH) {
                stage.set_speed(speed);
                stage.process(chunk, &mut out);
            }
            let head = &out[..(SR as usize / 200) * CH];   // first 5 ms
            let peak = head.iter().fold(0f32, |m, x| m.max(x.abs()));
            // R3 softens any attack a little (~0.75× here, as mid-track);
            // the bug was losing it outright (silence for the first 50 ms).
            assert!(peak > 0.6 * peak_in, "@{speed}x: attack peak {peak:.3} vs input {peak_in:.3}");
            let onset = out.iter().position(|x| x.abs() > 0.5 * peak_in).unwrap() / CH;
            assert!(onset < SR as usize / 500, "@{speed}x: attack {onset} frames late");
        }
    }

    /// `in / speed` frames per push, real audio, and after a reset full
    /// level from the seek point.
    /// Key lock: a 440 Hz tone stays 440 Hz at every tempo a DJ plays at,
    /// steady over time, in all three engines.  Pitch is measured from
    /// interpolated zero crossings in 100 ms windows, after 0.5 s of warm-up.
    /// `cargo test --release -p opendeck-timestretch key_lock -- --nocapture`
    /// prints the table.
    #[test]
    fn key_lock_holds_pitch() {
        const HZ: f64 = 440.0;
        let tone: Vec<f32> = (0..SR as usize * 4)
            .flat_map(|i| { let v = 0.5 * (2.0 * std::f64::consts::PI * HZ * i as f64 / SR as f64).sin() as f32; [v, v] })
            .collect();
        let mut engines: Vec<(&str, fn() -> Box<dyn PipelineStage>)> = vec![
            ("rubberband", || Box::new(TimestretechStage::new(SR, CH as u8))),
            ("wsola", || Box::new(WsolaStage::new(SR, CH as u8))),
        ];
        #[cfg(bungee)]
        engines.push(("bungee", || Box::new(BungeeStage::new(SR, CH as u8))));
        for (name, make) in engines {
            for speed in [0.84f32, 0.92, 0.97, 1.03, 1.08, 1.16] {
                let mut st = make();
                let mut out = Vec::new();
                for chunk in tone.chunks(BLOCK * CH) { st.set_speed(speed); st.process(chunk, &mut out); }
                let left: Vec<f32> = out.chunks(CH).map(|f| f[0]).collect();
                let left = &left[SR as usize / 2..];
                // Rising zero crossings, to a fraction of a sample.
                let xs: Vec<f64> = left.windows(2).enumerate()
                    .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
                    .map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64)
                    .collect();
                let win = SR as f64 / 10.0;
                let mut cents = Vec::new();
                let mut k = 0;
                while k < xs.len() {
                    let end = xs[k] + win;
                    let j = xs[k..].iter().position(|&x| x >= end).map_or(xs.len(), |p| k + p);
                    if j >= xs.len() { break; }
                    let f = (j - 1 - k) as f64 / ((xs[j - 1] - xs[k]) / SR as f64);
                    cents.push(1200.0 * (f / HZ).log2());
                    k = j;
                }
                let mean = cents.iter().sum::<f64>() / cents.len() as f64;
                let worst = cents.iter().fold(0f64, |m, c| m.max(c.abs()));
                println!("{name:<10} {:+5.1} %  mean {mean:+6.2} cents  worst 100 ms {worst:5.2} cents  ({} windows)",
                         (speed - 1.0) * 100.0, cents.len());
                assert!(cents.len() >= 10, "{name} at {speed}: too little output");
                assert!(mean.abs() < 1.0, "{name} at {speed}: pitch {mean:+.2} cents off");
                assert!(worst < 5.0, "{name} at {speed}: a 100 ms window {worst:.2} cents off");
            }
        }
    }

    /// KEY SHIFT: a 440 Hz tone moved by n semitones comes out at 440·2^(n/12)
    /// at the tempo the fader sets (the length still follows the speed), in
    /// all three engines, with key lock on as the deck plays it.
    #[test]
    fn key_shift_moves_pitch_by_semitones() {
        const HZ: f64 = 440.0;
        let tone: Vec<f32> = (0..SR as usize * 4)
            .flat_map(|i| { let v = 0.5 * (2.0 * std::f64::consts::PI * HZ * i as f64 / SR as f64).sin() as f32; [v, v] })
            .collect();
        let mut engines: Vec<(&str, fn() -> Box<dyn PipelineStage>)> = vec![
            ("rubberband", || Box::new(TimestretechStage::new(SR, CH as u8))),
            ("wsola", || Box::new(WsolaStage::new(SR, CH as u8))),
        ];
        #[cfg(bungee)]
        engines.push(("bungee", || Box::new(BungeeStage::new(SR, CH as u8))));
        for (name, make) in engines {
            for speed in [1.0f32, 1.08] {
                for shift in [-2i32, 1, 3] {
                    let mut st = make();
                    let mut out = Vec::new();
                    for chunk in tone.chunks(BLOCK * CH) {
                        st.set_speed(speed);
                        st.set_pitch_semitones(shift as f32);
                        st.process(chunk, &mut out);
                    }
                    let left: Vec<f32> = out.chunks(CH).map(|f| f[0]).collect();
                    let body = &left[SR as usize / 2..left.len() - SR as usize / 4];
                    let xs: Vec<f64> = body.windows(2).enumerate()
                        .filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0)
                        .map(|(i, w)| i as f64 + (w[0] / (w[0] - w[1])) as f64)
                        .collect();
                    let hz = (xs.len() - 1) as f64 / ((xs[xs.len() - 1] - xs[0]) / SR as f64);
                    let cents = 1200.0 * (hz / HZ).log2() - 100.0 * shift as f64;
                    let want_frames = (tone.len() / CH) as f64 / speed as f64;
                    let frames = out.len() as f64 / CH as f64;
                    println!("{name:<10} {:+4.0} %  shift {shift:+}  {hz:7.2} Hz  {cents:+6.2} cents off  {frames:.0}/{want_frames:.0} frames",
                             (speed - 1.0) * 100.0);
                    assert!(cents.abs() < 3.0, "{name} @{speed} shift {shift:+}: {hz:.2} Hz, {cents:+.2} cents off");
                    assert!((frames - want_frames).abs() < 0.05 * want_frames, "{name} @{speed} shift {shift:+}: tempo changed ({frames} frames, want ~{want_frames})");
                }
            }
        }
    }

    fn frame_accounting_and_signal(stage: &mut dyn PipelineStage, speed: f32) {
        {
            stage.set_speed(speed);
            let input = signal(2.0);
            let mut out = Vec::new();
            for chunk in input.chunks(BLOCK * CH) {
                stage.process(chunk, &mut out);
            }
            let in_frames = input.len() / CH;
            let out_frames = out.len() / CH;
            let latency = stage.latency_frames();
            let expect = (in_frames - latency) as f32 / speed;
            assert!(
                (out_frames as f32 - expect).abs() < 0.01 * expect + 2.0,
                "@{speed}x: {out_frames} frames out, expected ~{expect} (latency {latency})",
            );
            // Skip the lead-in (the stretcher starts from muted history), then
            // the output must carry energy comparable to the input.
            let tail = &out[out.len() / 2..];
            let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
            let in_rms = (input.iter().map(|x| x * x).sum::<f32>() / input.len() as f32).sqrt();
            assert!(rms > 0.3 * in_rms, "@{speed}x: output rms {rms} vs input {in_rms}");
            let peak = tail.iter().fold(0f32, |m, x| m.max(x.abs()));
            assert!(peak < 2.0, "@{speed}x: peak {peak}, output blew up");
            // After a reset nothing comes out until the latency is covered —
            // then the first frames are the seek point at full level, not a
            // fade-in (a CUE press must hit the transient).
            stage.reset();
            let latency = stage.latency_frames();
            let mut after = Vec::new();
            stage.process(&input[..BLOCK * CH], &mut after);
            let mut fed = BLOCK;
            while fed < latency + 4 * BLOCK {
                stage.process(&input[fed * CH..(fed + BLOCK) * CH], &mut after);
                fed += BLOCK;
            }
            let head = &after[..256 * CH];
            let head_rms = (head.iter().map(|x| x * x).sum::<f32>() / head.len() as f32).sqrt();
            assert!(head_rms > 0.5 * in_rms, "@{speed}x: weak start after reset, rms {head_rms} vs input {in_rms}");
        }
    }
}

// ── How the engines scale with channel count ─────────────────────────────────
/// Printed by `make perf`. The question this answers: sending stems out of the
/// deck on their own channels means one stretcher running on 6 or 8 channels
/// instead of 2 (see docs/design/stems-out.md). WSOLA's correlation search
/// runs once on a mono downmix whatever the width, so only its overlap-add
/// scales; the FFT engines do per-channel work throughout. This measures which
/// is which instead of assuming.
#[cfg(test)]
mod perf_channels {
    use super::*;
    use opendeck_types::time::Instant;
    use opendeck_types::PipelineStage;

    const SR: u32 = 48_000;
    const BLOCK: usize = 512;
    const SECS: f32 = 4.0;

    /// `ch` channels of *decorrelated* broadband audio: stems are different
    /// signals, so a signal duplicated across channels would make the downmix
    /// search unrealistically easy and the memory traffic unrealistically
    /// friendly.
    fn signal(ch: usize) -> Vec<f32> {
        let n = (SECS * SR as f32) as usize;
        let mut out = Vec::with_capacity(n * ch);
        let mut lcg: u32 = 0x1234_5678;
        for i in 0..n {
            let t = i as f32 / SR as f32;
            for c in 0..ch {
                let detune = 1.0 + c as f32 * 0.013;
                let mut s = 0.0f32;
                for (f, a) in [(110.0, 0.30), (277.3, 0.22), (523.7, 0.16), (1500.9, 0.10)] {
                    s += a * (2.0 * std::f32::consts::PI * f * detune * t).sin();
                }
                lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                s += 0.05 * ((lcg >> 9) as f32 / (1u32 << 23) as f32 - 0.5);
                out.push(s * 0.9);
            }
        }
        out
    }

    fn run(stage: &mut dyn PipelineStage, input: &[f32], ch: usize) -> f64 {
        let mut scratch = Vec::with_capacity(BLOCK * ch * 8);
        let t0 = Instant::now();
        for chunk in input.chunks(BLOCK * ch) {
            scratch.clear();
            stage.process(chunk, &mut scratch);
        }
        t0.elapsed().as_secs_f64()
    }

    #[test]
    fn perf_channel_scaling() {
        let widths = [2usize, 6, 8];
        #[allow(clippy::type_complexity)]
        let mut engines: Vec<(&str, Box<dyn Fn(usize) -> Box<dyn PipelineStage>>)> = vec![
            ("wsola", Box::new(|ch: usize| Box::new(WsolaStage::new(SR, ch as u8)) as Box<dyn PipelineStage>)),
        ];
        #[cfg(bungee)]
        engines.push(("bungee", Box::new(|ch: usize| Box::new(BungeeStage::new(SR, ch as u8)) as Box<dyn PipelineStage>)));
        #[cfg(rubberband)]
        engines.push(("rubberband", Box::new(|ch: usize| Box::new(TimestretechStage::new(SR, ch as u8)) as Box<dyn PipelineStage>)));

        println!("\nchannel scaling at 0.95x ({SECS} s of audio, RTF = cost / audio length)");
        for (name, make) in &engines {
            let mut base = 0.0;
            for ch in widths {
                let audio = signal(ch);
                let mut stage = make(ch);
                stage.set_speed(0.95);
                run(&mut *stage, &signal(ch)[..BLOCK * ch * 8], ch);   // warm up
                let mut stage = make(ch);
                stage.set_speed(0.95);
                let secs = run(&mut *stage, &audio, ch);
                let rtf = secs / SECS as f64;
                if ch == 2 { base = rtf; }
                println!(
                    "  {name:11} {ch}ch  RTF {rtf:.4}  = {:.2}x stereo  ({:.0} ms)",
                    rtf / base, secs * 1000.0,
                );
            }
        }
        println!();
    }
}

// ── One stretcher, N channels: is it a linear operator? ──────────────────────
/// The "send the mix plus N-1 stems and derive the last by subtraction" plan
/// (docs/design/stems-out.md §3) is only sound if the stretcher is linear
/// across its channels — if `stretch(a + b) == stretch(a) + stretch(b)` when
/// a and b ride in one instance and therefore share one splice schedule.
///
/// For WSOLA it must hold exactly: the correlation picks one offset for the
/// whole frame, and everything after is a per-channel crossfade and copy, both
/// affine in the sample value. This pins that down, because if a future change
/// made any per-channel decision (a per-channel search, a limiter, a
/// normaliser) the derived stem would quietly stop reconstructing and the
/// residual would show up as a ghost in a mixer channel, not as a test failure
/// anywhere else.
#[cfg(test)]
mod linearity {
    use super::*;
    use opendeck_types::PipelineStage;

    const SR: u32 = 48_000;
    const BLOCK: usize = 512;

    #[test]
    fn wsola_sums_across_channels() {
        // 6 channels: mix L R, A L R, B L R, with mix == A + B by construction.
        let n = SR as usize * 2;
        let mut audio = Vec::with_capacity(n * 6);
        let mut lcg: u32 = 0xC0FF_EE11;
        for i in 0..n {
            let t = i as f32 / SR as f32;
            let mut f = [0.0f32; 4];
            for (k, (freq, amp)) in [(110.0, 0.30), (277.3, 0.22), (523.7, 0.16), (1500.9, 0.10)].iter().enumerate() {
                f[k] = amp * (2.0 * std::f32::consts::PI * freq * t).sin();
            }
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = 0.05 * ((lcg >> 9) as f32 / (1u32 << 23) as f32 - 0.5);
            let (a_l, a_r) = (f[0] + f[2], f[0] - f[2] * 0.5);      // "A": lows + a mid
            let (b_l, b_r) = (f[1] + f[3] + noise, f[1] * 0.7 + f[3]); // "B": the rest
            audio.extend_from_slice(&[a_l + b_l, a_r + b_r, a_l, a_r, b_l, b_r]);
        }

        // The residual, for whichever engines this build has.  Only WSOLA is
        // asserted: the FFT engines are measured so the numbers are on record,
        // and whether they are good enough to derive a stem from is a product
        // decision, not a regression.
        let measure = |stage: &mut dyn PipelineStage| -> (f32, f32) {
            let mut out = Vec::new();
            let mut block = Vec::new();
            for chunk in audio.chunks(BLOCK * 6) {
                block.clear();
                stage.process(chunk, &mut block);
                out.extend_from_slice(&block);
            }
            assert!(!out.is_empty(), "the stretcher produced nothing");
            let (mut worst, mut energy) = (0.0f32, 0.0f32);
            for fr in out.chunks_exact(6) {
                for c in 0..2 {
                    worst = worst.max((fr[c] - (fr[2 + c] + fr[4 + c])).abs());
                    energy += fr[c] * fr[c];
                }
            }
            (worst, (energy / (out.len() / 3) as f32).sqrt())
        };

        let mut stage = WsolaStage::new(SR, 6);
        stage.set_speed(0.93);                  // a ratio that makes it search
        let (worst, rms) = measure(&mut stage);
        println!("wsola 6ch: worst residual {worst:.3e}, rms {rms:.3} ({:.1} dB below signal)",
                 20.0 * (worst / rms).log10());
        assert!(
            worst < 1e-5 * rms.max(1e-3),
            "WSOLA is not linear across its channels: worst residual {worst:.3e} against rms \
             {rms:.3}. A derived stem would not reconstruct — see docs/design/stems-out.md",
        );

        #[cfg(bungee)]
        {
            let mut stage = BungeeStage::new(SR, 6);
            stage.set_speed(0.93);
            let (worst, rms) = measure(&mut stage);
            println!("bungee 6ch: worst residual {worst:.3e}, rms {rms:.3} ({:.1} dB below signal)",
                     20.0 * (worst / rms).log10());
        }
        #[cfg(rubberband)]
        {
            let mut stage = TimestretechStage::new(SR, 6);
            stage.set_speed(0.93);
            let (worst, rms) = measure(&mut stage);
            println!("rubberband 6ch: worst residual {worst:.3e}, rms {rms:.3} ({:.1} dB below signal)",
                     20.0 * (worst / rms).log10());
        }
    }
}
