//! How an output device's callbacks arrive: plays silence for a while and
//! counts the late wakes, the ones that find the device all but empty and
//! fill all of it.  For bringing up a board whose sound runs through a
//! dmix (TrimUI's runs the codec in 2 048-frame periods): a stream whose
//! periods don't sit on the dmix's misses one of its wake-ups now and then.
//!
//!   alsa_wakes [--device <part of name>] [--period <frames>] [--secs 60]
//!
//! `--period` is what `opendeck --audio-period` passes (cpal: that buffer,
//! a quarter of it per period); without it, cpal's default (25 ms periods
//! in 100 ms).  Prints the callbacks' sizes, how many came with under 5 ms
//! left in the device, and the lead (ms ahead of the callback its first
//! frame is heard) at the 1st / 50th percentile.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let (mut name, mut period, mut secs) = (None::<String>, None::<u32>, 60u64);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--device" => name = args.next(),
            "--period" => period = args.next().and_then(|v| v.parse().ok()),
            "--secs" => secs = args.next().and_then(|v| v.parse().ok()).unwrap_or(60),
            _ => anyhow::bail!("alsa_wakes [--device <name>] [--period <frames>] [--secs N]"),
        }
    }
    let host = cpal::default_host();
    let dev = match &name {
        Some(n) => host.output_devices()?.find(|d| d.name().map_or(false, |m| m.contains(n.as_str())))
            .ok_or_else(|| anyhow::anyhow!("no output device named like {n}"))?,
        None => host.default_output_device().ok_or_else(|| anyhow::anyhow!("no default output"))?,
    };
    let mut cfg: cpal::StreamConfig = dev.default_output_config()?.into();
    cfg.sample_rate = cpal::SampleRate(48_000);
    cfg.channels = 2;
    if let Some(p) = period { cfg.buffer_size = cpal::BufferSize::Fixed(p); }
    println!("{} at {} Hz, buffer {:?}", dev.name()?, cfg.sample_rate.0, cfg.buffer_size);
    // (frames asked, lead in seconds) per callback.
    let seen: Arc<Mutex<Vec<(usize, f64)>>> = Arc::new(Mutex::new(Vec::with_capacity(100_000)));
    let s2 = Arc::clone(&seen);
    let ch = cfg.channels as usize;
    let stream = dev.build_output_stream::<f32, _, _>(&cfg, move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
        out.fill(0.0);
        let ts = info.timestamp();
        let lead = ts.playback.duration_since(&ts.callback).map_or(0.0, |d| d.as_secs_f64());
        if let Ok(mut v) = s2.try_lock() { v.push((out.len() / ch, lead)); }
    }, |e| eprintln!("stream error: {e}"), None)?;
    stream.play()?;
    std::thread::sleep(Duration::from_secs(secs));
    drop(stream);
    let v = seen.lock().unwrap().clone();
    // The first callback fills the whole buffer: that is its size.
    let most = v.iter().map(|c| c.0).max().unwrap_or(0);
    let v = &v[v.len().min(20)..];
    let mut sizes: Vec<(usize, usize)> = vec![];
    for c in v { match sizes.iter_mut().find(|s| s.0 == c.0) { Some(s) => s.1 += 1, None => sizes.push((c.0, 1)) } }
    sizes.sort();
    // The device's queue at each callback: what cpal's ALSA leaves as lead
    // is 0 through some plugins, so take the larger of it and the buffer
    // less this request (the deck's own reckoning, audio_cpal::alsa_lead_s).
    let mut leads: Vec<f64> = v.iter().map(|&(f, l)| l.max(most.saturating_sub(f) as f64 / 48_000.0) * 1000.0).collect();
    let late = leads.iter().filter(|&&l| l < 5.0).count();
    leads.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pc = |p: f64| leads.get(((leads.len() as f64 - 1.0) * p) as usize).copied().unwrap_or(0.0);
    println!("{} callbacks in {secs} s; sizes (frames × count): {sizes:?}", v.len());
    println!("late wakes (under 5 ms left): {late}  ({:.1} a minute)", late as f64 * 60.0 / secs as f64);
    println!("lead: 1st percentile {:.1} ms, median {:.1} ms", pc(0.01), pc(0.5));
    Ok(())
}
