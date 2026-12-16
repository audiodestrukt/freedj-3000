//! What can run in real time on this machine: each of the deck's heavy jobs
//! timed against the audio it produces, plus the process's peak memory.
//! Written for a new board (the R36 handhelds first): copy the binary over,
//! run it, read the table.
//!
//!     cargo run --release -p opendeck-app --features separate-native --example rt_budget -- track.mp3 [htdemucs.safetensors]
//!
//! For every job it prints CPU seconds per second of audio ("load": 0.25 =
//! a quarter of one core) and, for the multi-threaded stems split, wall time
//! as a real-time factor (≥ 1.0 = keeps up with playback).  `OPENDECK_RT_SECS`
//! limits the track to its first N seconds (default 30).
//!
//! Under an emulator (qemu-user) the times are the emulator's, not the
//! board's: only the memory and "it runs" columns mean anything there.

use opendeck_decode::SymphoniaDecoder;
use opendeck_timestretch::{Engine, Stretcher};
use opendeck_types::{Decoder, PipelineStage};
use std::path::Path;
use opendeck_types::time::Instant;

/// CPU time of this process (all threads) and of the calling thread, seconds.
fn cpu() -> (f64, f64) {
    #[cfg(unix)]
    unsafe {
        let mut p: libc::timespec = std::mem::zeroed();
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut p);
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t);
        let s = |x: libc::timespec| x.tv_sec as f64 + x.tv_nsec as f64 * 1e-9;
        (s(p), s(t))
    }
    #[cfg(not(unix))]
    { (0.0, 0.0) }
}

/// Peak resident memory so far, MB (Linux).
fn peak_mb() -> f64 {
    std::fs::read_to_string("/proc/self/status").ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmHWM:"))
            .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()))
        .map_or(0.0, |kb| kb / 1024.0)
}

/// `load` against one core decides a single-threaded job; a job spread over
/// every core (`all_cores`) is judged by its wall time instead.
fn row(job: &str, audio_s: f64, wall: f64, cpu: f64, all_cores: bool, note: &str) {
    let load = cpu / audio_s;
    let x = if all_cores { wall / audio_s } else { load };
    let verdict = if x < 0.5 { "real time" } else if x < 1.0 { "real time, tight" } else { "NOT real time" };
    println!("{job:28} {audio_s:7.1} s  wall {wall:7.2} s  cpu {cpu:7.2} s  load {load:6.3}  {verdict:16} peak {:6.0} MB  {note}",
             peak_mb());
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(track) = args.first() else {
        eprintln!("usage: rt_budget <track> [htdemucs.safetensors]");
        std::process::exit(2);
    };
    let limit: f64 = std::env::var("OPENDECK_RT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(30.0);
    println!("cores: {}  arch: {}", std::thread::available_parallelism().map_or(1, |n| n.get()), std::env::consts::ARCH);

    // ── Decode ──────────────────────────────────────────────────────────────
    let (w0, (c0, _)) = (Instant::now(), cpu());
    let mut d = SymphoniaDecoder::open(Path::new(track)).expect("open track");
    let (sr, ch) = (d.sample_rate(), d.channels() as usize);
    let max = (limit * sr as f64) as usize * ch;
    let mut pcm = Vec::new();
    let mut buf = vec![0f32; 4096 * ch];
    while pcm.len() < max {
        match d.decode(&mut buf).expect("decode") { 0 => break, n => pcm.extend_from_slice(&buf[..n * ch]) }
    }
    pcm.truncate(max);
    let secs = pcm.len() as f64 / ch as f64 / sr as f64;
    row("decode", secs, w0.elapsed().as_secs_f64(), cpu().0 - c0, false, &format!("{sr} Hz {ch} ch"));

    // ── Key lock: each engine at +8 %, in the deck's 512-frame blocks ───────
    for engine in [Engine::Wsola, Engine::Bungee, Engine::RubberBandR2, Engine::RubberBandR3Short, Engine::RubberBand] {
        if !engine.built() { continue }
        let mut st = Stretcher::new(engine, sr, ch as u8);
        st.set_speed(1.08);
        let mut out = Vec::with_capacity(pcm.len() + 8192);
        let (w, (_, t)) = (Instant::now(), cpu());
        for block in pcm.chunks(512 * ch) { st.process(block, &mut out); }
        // The audio it made, not what it read: that is what the deck must keep up with.
        let made = out.len() as f64 / ch as f64 / sr as f64;
        row(&format!("key lock {} +8%", engine.name()), made, w.elapsed().as_secs_f64(), cpu().1 - t, false, "one thread");
    }

    // ── Stems: one HTDemucs chunk ───────────────────────────────────────────
    #[cfg(feature = "separate-native")]
    match args.get(1) {
        Some(model) => stems(Path::new(model), &pcm, sr, ch),
        None => println!("stems: pass the htdemucs.safetensors path to time a split"),
    }
    #[cfg(not(feature = "separate-native"))]
    println!("stems: built without separate-native");
}

#[cfg(feature = "separate-native")]
fn stems(model: &Path, pcm: &[f32], sr: u32, ch: usize) {
    use opendeck_demucs::{HtDemucs, SEGMENT, SOURCES};
    let (w, (c, _)) = (Instant::now(), cpu());
    let m = HtDemucs::load(model).expect("load model");
    println!("stems: model loaded in {:.2} s, peak {:.0} MB", w.elapsed().as_secs_f64(), peak_mb());
    // Planar stereo, one segment, from the track (looped if it is short).
    let frames = pcm.len() / ch;
    let mut mix = vec![0f32; 2 * SEGMENT];
    for i in 0..SEGMENT {
        let f = i % frames.max(1);
        mix[i] = pcm[f * ch];
        mix[SEGMENT + i] = pcm[f * ch + (ch - 1)];
    }
    let mut out = vec![0f32; SOURCES.len() * 2 * SEGMENT];
    let (w, (c, _)) = (Instant::now(), cpu());
    m.run(&mix, &mut out);
    let wall = w.elapsed().as_secs_f64();
    // The app overlaps chunks by 25 %: each one yields 3/4 of a segment.
    let yields = SEGMENT as f64 * 0.75 / 44_100.0;
    row("stems: one chunk", yields, wall, cpu().0 - c, true,
        &format!("{:.2}x real time on all cores (needs ≥ 1; HTDemucs runs at 44.1 kHz, input {sr} Hz)", yields / wall));
}
