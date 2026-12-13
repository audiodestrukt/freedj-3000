//! How exact is the analysed tempo?  Synthetic grooves (kick on the beat,
//! optional open hats off it) at known tempos, round and fractional, at
//! 44.1 and 48 kHz, through the same analyser a deck runs on a plain file.
//! The ground truth is the tempo the groove was built at, so this measures
//! the analyser itself, not agreement with rekordbox.
//!
//!   cargo run --release -p opendeck-analysis --example grid_precision
//!
//! Prints one line per case and a summary line for `tools/bench/vs_pioneer.py`:
//!   grid_precision: cases=N worst_ppm=X worst_drift_ms_per_6min=Y

use opendeck_analysis::BeatAnalyzerImpl;
use opendeck_types::BeatAnalyzer;

/// A kick on every beat from `first` s, hats (level `hats`) half a beat
/// later, `secs` long, stereo interleaved.
fn groove(sr: u32, bpm: f64, first: f64, secs: f64, hats: f32) -> Vec<f32> {
    let n = (secs * sr as f64) as usize;
    let mut x = vec![0f32; n];
    let per = 60.0 / bpm;
    let mut lcg: u32 = 7;
    let mut k = 0;
    loop {
        let t0 = first + k as f64 * per;
        if t0 + per >= secs { break; }
        let s = (t0 * sr as f64).round() as usize;
        for i in 0..(0.25 * sr as f64) as usize {
            let t = i as f32 / sr as f32;
            let v = (2.0 * std::f32::consts::PI * (50.0 + 110.0 * (-t * 35.0).exp()) * t).sin() * (-t * 14.0).exp()
                  + 0.5 * (2.0 * std::f32::consts::PI * 1500.0 * t).sin() * (-t * 250.0).exp();
            if s + i < n { x[s + i] += v; }
        }
        let h = ((t0 + per / 2.0) * sr as f64).round() as usize;
        let mut prev = 0f32;
        for i in 0..(0.2 * sr as f64) as usize {
            lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (lcg >> 9) as f32 / (1u32 << 23) as f32 - 0.5;
            let hp = noise - prev;
            prev = noise;
            if h + i < n { x[h + i] += hats * hp * (-(i as f32) / sr as f32 * 15.0).exp(); }
        }
        k += 1;
    }
    x.into_iter().flat_map(|v| [0.5 * v, 0.5 * v]).collect()
}

fn main() {
    let cases: &[(u32, f64, f32)] = &[
        (44_100, 120.0, 0.0), (48_000, 120.0, 0.0), (48_000, 124.0, 1.0), (44_100, 127.5, 1.0),
        (48_000, 123.37, 0.5), (44_100, 96.0, 0.0), (44_100, 128.0, 0.5), (48_000, 132.25, 1.0),
        (44_100, 140.0, 0.0), (48_000, 174.0 / 2.0, 0.5),
    ];
    let mut worst = 0f64;
    for &(sr, bpm, hats) in cases {
        let pcm = groove(sr, bpm, 0.2, 90.0, hats);
        let mut a = BeatAnalyzerImpl::new(sr);
        a.push(&pcm, sr);
        match a.beat_grid() {
            Some(g) => {
                let ppm = (g.bpm / bpm - 1.0) * 1e6;
                worst = worst.max(ppm.abs());
                println!("{bpm:>7.2} BPM @ {sr} Hz, hats {hats:.1}: {:.6} BPM ({ppm:+.2} ppm, {:+.3} ms over 6 min)",
                         g.bpm, ppm * 360.0 / 1000.0);
            }
            None => { println!("{bpm:>7.2} BPM @ {sr} Hz: no grid"); worst = f64::INFINITY; }
        }
    }
    println!("grid_precision: cases={} worst_ppm={worst:.2} worst_drift_ms_per_6min={:.3}", cases.len(), worst * 360.0 / 1000.0);
}
