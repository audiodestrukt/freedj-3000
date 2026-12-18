//! The sound card, through cpal: the native platforms' [`AudioOut`].
//!
//! The device stream is owned by a supervisor thread (`keep_alive`) so it
//! can be rebuilt when it dies: after an xrun on a direct ALSA hw device (a
//! loaded single-core Pi, an HDMI sink) cpal reports POLLERR from every poll
//! and never recovers; on iOS, RemoteIO can stop calling back after a route
//! change or a media-server reset without reporting anything.  So it
//! rebuilds on an error, on callbacks stopping for 2 s, and when the system
//! asks (`os::audio_restarts`: iOS route changes, media services reset, an
//! interruption ended).  The ring consumer lives behind a lock only the live
//! callback ever takes (uncontended, try_lock, never blocks the RT path) so
//! the next stream's callback picks it up where the dead one left off.
//!
//! **Which device, at what period.**  The default output is whatever the host
//! hands back, which on the Pi once opened a device that did not route through
//! PipeWire and played nothing at all.  A deck wants a named interface at a
//! known period instead:
//!
//! - `--audio-device <name>` / `OPENDECK_AUDIO_DEVICE` — the first output
//!   device whose name contains that text (case-insensitive; an exact match
//!   wins).  With no match the error lists what there is; on Linux a named
//!   device that is not plugged in yet is waited for, like the default one.
//! - `--audio-period <frames>` / `OPENDECK_AUDIO_PERIOD` — a fixed period,
//!   clamped to what the device supports, instead of cpal's default.  Latency
//!   is this period plus the ring's fill target, so a USB interface at 128
//!   frames is the low-latency case and HDMI's 1 024+ is not.
//! - `--list-audio-devices` — print the outputs and their default configs.
//!
//! Both are read once, here, so every path that opens a device (first open,
//! the supervisor's rebuild, and the wait-for-a-device loop) asks for the
//! same one.  See `docs/design/rt-audio-isolation.md`.

use crate::audio::try_realtime;
use crate::audio_out::{AudioOut, Format, RenderSource, Running};
use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{atomic::{AtomicBool, AtomicU64, Ordering}, Arc};
use std::time::Duration;

/// The chosen output device (the host's default unless one was named), at
/// its default config.
pub struct CpalOut {
    device: cpal::Device,
    config: cpal::SupportedStreamConfig,
    /// The deck on one stereo pair of a multi-output interface: the first
    /// channel of the pair (0-based; outputs 3-4 = 2).  None = the device's
    /// own layout from its first channel, as always.
    pair:   Option<u16>,
}

/// The output device to play to.  A deck that boots without its sound
/// interface (a USB card not plugged in, or dropped in a supply dip) still
/// comes up on Linux (the Pi appliance): silent, and on the interface as
/// soon as it appears.  Elsewhere a missing device is an error.
///
/// `want` is part of a device's name, `None` the host's default; the caller
/// passes [`wanted_device`] (`--audio-device`) unless it names its own (a
/// dual deck's second layer, `--audio-device-b`).
pub fn output(want: Option<String>, pair: Option<u16>) -> Result<Box<dyn AudioOut>> {
    match open_device(want.as_deref()).and_then(|(d, c)| with_pair(&d, c, pair).map(|c| (d, c))) {
        Ok((device, config)) => {
            log::info!(
                "audio output: {} — {} Hz, {} ch{}",
                device.name().unwrap_or_else(|_| "?".into()),
                config.sample_rate().0,
                config.channels(),
                match wanted_period() { Some(n) => format!(", asking for {n}-frame periods"), None => String::new() },
            );
            if let Some(f) = pair { log::info!("audio output: this deck on outputs {}-{}", f + 1, f + 2); }
            Ok(Box::new(CpalOut { device, config, pair }))
        }
        // A named device is waited for exactly as the default one is: on an
        // appliance the USB interface may come up after the deck does.
        #[cfg(target_os = "linux")]
        Err(e) => {
            log::warn!("no audio output ({e:#}): starting silent, waiting for a device");
            Ok(Box::new(Waiting { want }))
        }
        #[cfg(not(target_os = "linux"))]
        Err(e) => Err(e),
    }
}

/// `OPENDECK_AUDIO_DEVICE`, if it names anything.
pub(crate) fn wanted_device() -> Option<String> {
    std::env::var("OPENDECK_AUDIO_DEVICE").ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// `OPENDECK_AUDIO_CHANNELS` (`--audio-channels`): the stereo pair the
/// deck plays out of, as [`parse_pair`] reads it.
pub(crate) fn wanted_pair() -> Option<u16> {
    std::env::var("OPENDECK_AUDIO_CHANNELS").ok().and_then(|v| parse_pair(&v))
}

/// "3-4" (or "3"): outputs 3 and 4 of the interface, as its own labels
/// count them, from 1.  The pair's first channel, 0-based; None for
/// anything else, "1-2" included (that is where a deck plays anyway).
pub(crate) fn parse_pair(v: &str) -> Option<u16> {
    let v = v.trim();
    let (a, b) = v.split_once('-').map_or((v, None), |(a, b)| (a, Some(b)));
    let first: u16 = a.trim().parse().ok().filter(|&n: &u16| n >= 1)?;
    if let Some(b) = b { if b.trim().parse::<u16>().ok()? != first + 1 { return None; } }
    (first > 1).then_some(first - 1)
}

/// The device's config with room for the pair: its own when it has the
/// outputs, else the same rate and format with as many channels as the
/// pair needs.  An interface without them is an error, never a quiet
/// fall back to outputs 1-2 (that is the other deck's pair).
fn with_pair(device: &cpal::Device, c: cpal::SupportedStreamConfig, pair: Option<u16>) -> Result<cpal::SupportedStreamConfig> {
    let Some(first) = pair else { return Ok(c) };
    let need = first + 2;
    if c.channels() >= need { return Ok(c); }
    let rate = c.sample_rate();
    let mut best: Option<cpal::SupportedStreamConfigRange> = None;
    let mut most = c.channels();
    for r in device.supported_output_configs().context("cannot read the device's configs")? {
        most = most.max(r.channels());
        if r.channels() >= need && r.sample_format() == c.sample_format() && r.min_sample_rate() <= rate && rate <= r.max_sample_rate()
            && best.as_ref().is_none_or(|b| r.channels() < b.channels()) {
            best = Some(r);
        }
    }
    best.map(|r| r.with_sample_rate(rate))
        .with_context(|| format!("outputs {}-{} asked for, but the device has {most}", first + 1, first + 2))
}

/// Stereo `src` (L R L R ...) onto `out`'s channels `first` and `first + 1`,
/// every other channel silent.  `out` is `device_ch` channels a frame.
pub(crate) fn scatter_pair(src: &[f32], out: &mut [f32], device_ch: usize, first: usize) {
    out.fill(0.0);
    if device_ch < first + 2 { return; }
    for (frame, lr) in out.chunks_exact_mut(device_ch).zip(src.chunks_exact(2)) {
        frame[first] = lr[0];
        frame[first + 1] = lr[1];
    }
}

/// `OPENDECK_AUDIO_PERIOD` in frames, if it is a usable number.
fn wanted_period() -> Option<u32> {
    std::env::var("OPENDECK_AUDIO_PERIOD").ok().and_then(|v| v.trim().parse::<u32>().ok()).filter(|&n| n > 0)
}

/// Index of the device to use out of `names`: an exact match (ignoring case)
/// if there is one, else the first that contains `query`.  Exact first so a
/// device whose name is a prefix of another's ("UCA202" beside
/// "UCA202 Digital") can still be picked precisely.
pub(crate) fn match_device(names: &[String], query: &str) -> Option<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() { return None; }
    names.iter().position(|n| n.to_lowercase() == q)
        .or_else(|| names.iter().position(|n| n.to_lowercase().contains(&q)))
}

/// A device that is a sound server's mixing point rather than a card.
pub(crate) fn is_sound_server(name: &str) -> bool {
    matches!(name, "pipewire" | "pulse" | "jack" | "default" | "sysdefault")
}

/// The fixed period to ask the device for: `want` brought inside the range
/// the device supports, or `None` when it reports no range (then cpal's
/// default period is used, since a size it rejects fails the whole stream).
pub(crate) fn period_in_range(want: u32, range: Option<(u32, u32)>) -> Option<u32> {
    range.map(|(min, max)| want.clamp(min, max.max(min)))
}

/// Print the output devices, for `--list-audio-devices`.
pub fn print_devices() -> Result<()> {
    let host = cpal::default_host();
    let default = host.default_output_device().and_then(|d| d.name().ok());
    println!("Output devices on {}:", host.id().name());
    let mut any = false;
    for d in host.output_devices().context("cannot list the output devices")? {
        any = true;
        let name = d.name().unwrap_or_else(|_| "?".into());
        let mark = if Some(&name) == default.as_ref() { "  (default)" } else { "" };
        match d.default_output_config() {
            Ok(c) => {
                let period = match c.buffer_size() {
                    cpal::SupportedBufferSize::Range { min, max } => format!("periods {min}..{max} frames"),
                    cpal::SupportedBufferSize::Unknown => "period not reported".into(),
                };
                println!("  {name}{mark}\n      {} Hz, {} ch, {:?}, {period}", c.sample_rate().0, c.channels(), c.sample_format());
            }
            Err(e) => println!("  {name}{mark}\n      no default config ({e})"),
        }
    }
    if !any { println!("  (none)"); }
    println!("\nPlay to one with  --audio-device <part of its name>  [--audio-period <frames>]");
    Ok(())
}

impl AudioOut for CpalOut {
    fn name(&self) -> String { self.device.name().unwrap_or_else(|_| "default".into()) }
    fn format(&self) -> Format {
        // On a pair the deck renders stereo; the callback places it.
        let channels = if self.pair.is_some() { 2 } else { self.config.channels() as usize };
        Format { sample_rate: self.config.sample_rate().0, channels }
    }

    fn start(self: Box<Self>, src: RenderSource) -> Result<Running> {
        let mut config = stream_config(src.format());
        if self.pair.is_some() { config.channels = self.config.channels(); }
        start_device(self.device, config, src, self.pair)
    }
}

/// The stream lives on its own thread, which keeps it alive (`keep_alive`):
/// rebuilt when it errors, stalls, or the system asks (iOS route changes).
/// The stream is made and dropped on that thread, so a `!Send` one is fine.
fn start_device(device: cpal::Device, config: cpal::StreamConfig, src: RenderSource, pair: Option<u16>) -> Result<Running> {
    let health = Arc::new(Health::default());
    let (tx, rx) = std::sync::mpsc::channel::<Result<()>>();
    let stop = Arc::new(AtomicBool::new(false));
    let sd = Arc::clone(&stop);
    std::thread::Builder::new().name("audio-dev".into()).spawn(move || {
        let stream = match build_stream(&device, &config, &src, &health, pair) {
            Ok(st) => { let _ = tx.send(Ok(())); st }
            Err(e) => { let _ = tx.send(Err(e)); return; }
        };
        keep_alive(|| build_stream(&device, &config, &src, &health, pair), stream, &health,
                   crate::os::audio_restarts, &sd, Pace::DEVICE);
    }).context("failed to spawn audio-dev thread")?;
    rx.recv().context("audio-dev thread died")??;
    Ok(Running::stop_on_drop(stop))
}

/// No device at start (Linux): keep time at real time, silently (the deck
/// plays, its playhead moves), and look for the device every 2 s; once it
/// opens, it is supervised like any other.  `want` is the named device, so
/// the loop waits for *that* interface rather than taking whatever appears.
#[cfg(target_os = "linux")]
pub struct Waiting { pub want: Option<String> }

#[cfg(target_os = "linux")]
impl Waiting {
    /// Wait for whatever the host's default is.
    #[cfg(test)]
    pub fn any() -> Waiting { Waiting { want: None } }
}

#[cfg(target_os = "linux")]
impl AudioOut for Waiting {
    // The rate a CD-sourced library plays at; a device that turns up later
    // is opened at this rate (ALSA's plug converts if it must).
    fn format(&self) -> Format { Format { sample_rate: 44_100, channels: 2 } }

    fn start(self: Box<Self>, src: RenderSource) -> Result<Running> {
        use opendeck_types::time::Instant;
        let stop = Arc::new(AtomicBool::new(false));
        let sd = Arc::clone(&stop);
        let format = src.format();
        let config = stream_config(format);
        let want = self.want;
        std::thread::Builder::new().name("audio-dev".into()).spawn(move || {
            let health = Arc::new(Health::default());
            let mut fill = src.render();
            let mut buf = vec![0f32; format.sample_rate as usize / 100 * format.channels];
            let t0 = Instant::now();
            let mut n = 0u32;
            loop {
                if sd.load(Ordering::Relaxed) { return; }
                if n % 200 == 0 && n > 0 {
                    if let Some((dev, st)) = open_device(want.as_deref()).ok()
                        .and_then(|(d, _)| build_stream(&d, &config, &src, &health, None).ok().map(|st| (d, st))) {
                        log::info!("audio output appeared ({}): playing to it",
                                   dev.name().unwrap_or_else(|_| "?".into()));
                        drop(fill);
                        keep_alive(|| build_stream(&dev, &config, &src, &health, None), st, &health,
                                   crate::os::audio_restarts, &sd, Pace::DEVICE);
                        return;
                    }
                }
                fill.fill(&mut buf);
                n += 1;
                let due = t0 + Duration::from_millis(10) * n;
                if let Some(w) = due.checked_duration_since(Instant::now()) { std::thread::sleep(w); }
            }
        }).context("failed to spawn audio-dev thread")?;
        Ok(Running::stop_on_drop(stop))
    }
}

fn stream_config(f: Format) -> cpal::StreamConfig {
    cpal::StreamConfig {
        channels:    f.channels as u16,
        sample_rate: cpal::SampleRate(f.sample_rate),
        // Clamped against the device in `build_stream`, which has the device.
        buffer_size: match wanted_period() {
            Some(n) => cpal::BufferSize::Fixed(n),
            None    => cpal::BufferSize::Default,
        },
    }
}

/// The buffer-size range the device reports for this rate and channel count,
/// if it reports one.
fn device_period_range(device: &cpal::Device, config: &cpal::StreamConfig) -> Option<(u32, u32)> {
    device.supported_output_configs().ok()?.find_map(|c| {
        (c.channels() == config.channels
            && c.min_sample_rate() <= config.sample_rate
            && config.sample_rate <= c.max_sample_rate())
            .then(|| match c.buffer_size() {
                cpal::SupportedBufferSize::Range { min, max } => Some((*min, *max)),
                cpal::SupportedBufferSize::Unknown => None,
            })
            .flatten()
    })
}

/// The output device named by `want` (or the host's default) and its default
/// config.  An unmatched name is an error that lists what there is, never a
/// silent fall back to the default device: playing a set out of the wrong
/// output is worse than not starting.
fn open_device(want: Option<&str>) -> Result<(cpal::Device, cpal::SupportedStreamConfig)> {
    let host = cpal::default_host();
    let device = match want {
        None => host.default_output_device().context("no output audio device found")?,
        Some(q) => {
            let devices: Vec<cpal::Device> =
                host.output_devices().context("cannot list the output devices")?.collect();
            let names: Vec<String> =
                devices.iter().map(|d| d.name().unwrap_or_else(|_| "?".into())).collect();
            let i = match_device(&names, q).with_context(|| {
                let have = if names.is_empty() { "(none)".to_string() } else { names.join(", ") };
                format!("no output device matching {q:?} — available: {have}")
            })?;
            devices.into_iter().nth(i).expect("an index from the list it was found in")
        }
    };
    let supported = device
        .default_output_config()
        .context("failed to get default output config")?;
    // OPENDECK_SAMPLE_RATE: the device at this rate when it offers it, e.g.
    // 48000 for a library of 48 kHz files, which then play without being
    // resampled at load (two cores for 15 s on a handheld).
    if let Some(rate) = std::env::var("OPENDECK_SAMPLE_RATE").ok().and_then(|v| v.parse::<u32>().ok()) {
        let fits = device.supported_output_configs().ok().and_then(|mut cs| cs.find(|c| {
            c.channels() == supported.channels() && c.sample_format() == supported.sample_format()
                && c.min_sample_rate().0 <= rate && rate <= c.max_sample_rate().0
        }));
        match fits {
            Some(c) => return Ok((device, c.with_sample_rate(cpal::SampleRate(rate)))),
            None => log::warn!("OPENDECK_SAMPLE_RATE={rate}: the device doesn't offer it; at {} Hz", supported.sample_rate().0),
        }
    }
    Ok((device, supported))
}

/// What the live stream's callbacks report to its supervisor.
#[derive(Default)]
pub(crate) struct Health {
    /// The stream reported an error (cpal's error callback).
    pub failed: AtomicBool,
    /// Callbacks so far: a count that stops moving is a dead stream that
    /// never said so (iOS RemoteIO after a route change or a media-server
    /// reset, an AAudio stream on a disconnected device).
    pub callbacks: AtomicU64,
}

/// The supervisor's timings.
#[derive(Clone, Copy)]
pub(crate) struct Pace {
    /// How often it looks.
    pub tick: Duration,
    /// No callback for this long is a stall.
    pub stall: Duration,
    /// The wait after a failed rebuild, doubling up to `max_wait`.
    pub first_wait: Duration,
    pub max_wait: Duration,
}

impl Pace {
    pub const DEVICE: Pace = Pace {
        tick: Duration::from_millis(100), stall: Duration::from_secs(2),
        first_wait: Duration::from_millis(100), max_wait: Duration::from_secs(2),
    };
}

/// Why `keep_alive` rebuilt a stream (for its log line, and the tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rebuild { Error, Stalled, Asked }

/// Keep a device stream alive until `sd` is set: rebuild it with `build`
/// when its callback reports an error (an xrun storm, a USB card pulled and
/// put back), when its callbacks stop for `pace.stall` (a stream that died
/// silently), or when `restarts` moves (the system asking: iOS route
/// changes, media services reset).  The old stream is dropped before the new
/// one is built; a failing build is retried, backing off.  A supervisor that
/// itself slept far past its tick (the app suspended) does not count that
/// time as a stall.  Returns what it rebuilt, and why.
pub(crate) fn keep_alive<S>(mut build: impl FnMut() -> Result<S>, stream: S, health: &Health,
                            restarts: impl Fn() -> u64, sd: &AtomicBool, pace: Pace) -> Vec<Rebuild> {
    use opendeck_types::time::Instant;
    let mut stream = Some(stream);
    let mut done = Vec::new();
    let mut asked = restarts();
    let (mut seen, mut moved) = (health.callbacks.load(Ordering::Relaxed), Instant::now());
    let mut looked = Instant::now();
    while !sd.load(Ordering::Relaxed) {
        std::thread::sleep(pace.tick);
        let now = Instant::now();
        // Suspended (or descheduled for long): start the stall clock afresh.
        if now.duration_since(looked) > pace.tick * 5 { moved = now; }
        looked = now;
        let n = health.callbacks.load(Ordering::Relaxed);
        if n != seen { seen = n; moved = now; }
        let why = if health.failed.load(Ordering::Relaxed) { Rebuild::Error }
            else if restarts() != asked { Rebuild::Asked }
            else if now.duration_since(moved) > pace.stall { Rebuild::Stalled }
            else { continue };
        log::warn!("audio output: {} — rebuilding the device stream", match why {
            Rebuild::Error => "the stream failed",
            Rebuild::Stalled => "no callback for a while (a dead stream)",
            Rebuild::Asked => "the system changed the audio route",
        });
        drop(stream.take());
        let mut wait = pace.first_wait;
        let st = loop {
            asked = restarts();
            match build() {
                Ok(st) => break st,
                Err(e) => {
                    log::warn!("audio stream rebuild failed ({e:#}); retrying in {} ms", wait.as_millis());
                    std::thread::sleep(wait);
                    wait = (wait * 2).min(pace.max_wait);
                    if sd.load(Ordering::Relaxed) { return done; }
                }
            }
        };
        stream = Some(st);
        health.failed.store(false, Ordering::Relaxed);
        (seen, moved) = (health.callbacks.load(Ordering::Relaxed), Instant::now());
        done.push(why);
        log::info!("audio stream rebuilt");
    }
    done
}

fn build_stream(device: &cpal::Device, config: &cpal::StreamConfig, src: &RenderSource, health: &Arc<Health>, pair: Option<u16>) -> Result<cpal::Stream> {
    // A fixed period the device cannot take fails the stream outright, and on
    // Linux the supervisor would then rebuild it for ever.  Bring it inside
    // the device's range, or give up on it and take the device's own.
    let mut config = config.clone();
    // Through a sound server the period is its quantum, not ours: forced, it
    // ran at 64 frames and logged 13 xruns in 16 s here (PipeWire, asked for
    // 256), dropouts our ring never sees.  A fixed period is for a hw: card.
    if let (cpal::BufferSize::Fixed(n), Ok(name)) = (config.buffer_size, device.name()) {
        if is_sound_server(&name) {
            log::warn!("--audio-period {n} through \"{name}\": the sound server sets its own period, and forcing one can drop out where this deck cannot see it; name a hw: card for a fixed period");
        }
    }
    if let cpal::BufferSize::Fixed(n) = config.buffer_size {
        config.buffer_size = match period_in_range(n, device_period_range(device, &config)) {
            Some(p) => {
                if p != n { log::warn!("audio period {n} frames is outside what the device takes: using {p}"); }
                cpal::BufferSize::Fixed(p)
            }
            None => {
                log::warn!("the device reports no period range: using its default period, not {n} frames");
                cpal::BufferSize::Default
            }
        };
    }
    let (beat, failed) = (Arc::clone(health), Arc::clone(health));
    let mut fill = src.render();
    let mut rt_asked = false;
    let (channels, rate) = ((config.channels as usize).max(1), config.sample_rate.0);
    // On a pair: the deck's stereo, rendered here, then placed.  Sized for
    // any period a device hands out; it grows (once) only past that.
    let mut stereo = vec![0f32; if pair.is_some() { 16_384 } else { 0 }];
    // The largest buffer asked for: the first callback fills the whole
    // device buffer, so this is its size (see `alsa_lead_s`).
    let mut most = 0usize;
    let stream = device
        .build_output_stream::<f32, _, _>(
            &config,
            move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                // The device thread is cpal's; ask for RT priority from inside
                // it, once (a syscall, no allocation).
                if !rt_asked { rt_asked = true; try_realtime("cpal output", 30); }
                beat.callbacks.fetch_add(1, Ordering::Relaxed);
                // When this buffer is heard: the device's latency, which the
                // heard position (and so SYNC and Link) must count.
                let ts = info.timestamp();
                let to_play = ts.playback.duration_since(&ts.callback).map_or(0.0, |d| d.as_secs_f64());
                let frames = out.len() / channels;
                most = most.max(frames);
                fill.report_latency(alsa_lead_s(to_play, most, frames, rate), frames, rate);
                match pair {
                    None => fill.fill(out),
                    Some(first) => {
                        let n = out.len() / channels * 2;
                        if stereo.len() < n { stereo.resize(n, 0.0); }
                        fill.fill(&mut stereo[..n]);
                        scatter_pair(&stereo[..n], out, channels, first as usize);
                    }
                }
            },
            move |err| {
                // Once per failure: cpal repeats the error on every poll of a
                // dead ALSA stream, which would flood the log.
                if !failed.failed.swap(true, Ordering::Relaxed) {
                    log::error!("audio stream error: {err}");
                }
            },
            None,
        )
        .context("failed to build output stream")?;
    stream.play().context("failed to start audio stream")?;
    Ok(stream)
}

#[cfg(all(test, target_os = "linux"))]
mod no_device_tests {
    use super::*;
    use crate::audio::AudioHandle;
    use std::time::Duration;

    /// A deck that boots without its sound interface (the Pi appliance with
    /// the USB card unplugged) still runs: silent, keeping real time, so the
    /// screen comes up and a track plays on; before, the app exited and the
    /// service restarted it until systemd gave up.
    #[test]
    fn starts_silent_without_a_device_and_keeps_time() {
        let sr = 44_100;
        let h = AudioHandle::open(Box::new(Waiting::any()), None).unwrap();
        h.load_samples(Arc::new(crate::pcm::Pcm::new(vec![0.1f32; sr as usize * 2 * 4])), sr, 2).unwrap();   // 4 s stereo
        h.set_playing(true);
        std::thread::sleep(Duration::from_millis(300));
        let p1 = h.position.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(500));
        let p2 = h.position.load(Ordering::Relaxed);
        assert!(p1 > 0, "the playhead moves with no device");
        // Real time, not as fast as the CPU can go: 0.5 s is 22 050 frames
        // (44 100 samples); allow the ring's slack either way.
        let d = p2 - p1;
        assert!(d > 10_000 && d < 60_000, "advanced {d} in 0.5 s");
    }
}

/// When the first frame of this callback's buffer is heard, in seconds.
/// cpal's ALSA backend asks for whatever the buffer has room for (`avail`,
/// a period or more) and fills it all, so everything else in the buffer
/// (`buffer − avail`; the largest request is the buffer, which the first
/// callback fills whole) plays first.  cpal's own figure comes from the
/// status delay, which PipeWire's ALSA plugin leaves at 0: that hid 73 ms
/// of a 100 ms buffer, and a synced deck was heard that much late
/// (tools/deckbench/drift.py).  The larger of the two, so an output that
/// reports more keeps it.
pub(crate) fn alsa_lead_s(reported_s: f64, most_frames: usize, frames: usize, rate: u32) -> f64 {
    let queued = most_frames.saturating_sub(frames) as f64 / rate.max(1) as f64;
    if reported_s.is_finite() { reported_s.max(queued) } else { queued }
}

#[cfg(test)]
mod lead_tests {
    use super::*;

    /// PipeWire through ALSA: a 4 800-frame buffer topped up 1 280 frames
    /// at a time, the status delay 0.  The 3 520 frames already queued
    /// play first: 73 ms, not 0.
    #[test]
    fn what_is_already_queued_plays_first() {
        let ms = |s: f64| (s * 1000.0 * 10.0).round() / 10.0;
        assert_eq!(ms(alsa_lead_s(0.0, 4_800, 4_800, 48_000)), 0.0, "the first fill: nothing ahead of it");
        assert_eq!(ms(alsa_lead_s(0.0, 4_800, 1_280, 48_000)), 73.3);
        assert_eq!(ms(alsa_lead_s(0.090, 4_800, 1_280, 48_000)), 90.0, "a device that reports more keeps it");
        assert_eq!(ms(alsa_lead_s(f64::NAN, 2_048, 512, 48_000)), 32.0);
        // CoreAudio, AAudio: the same buffer every time, their own figure.
        assert_eq!(ms(alsa_lead_s(0.012, 512, 512, 48_000)), 12.0);
    }
}

#[cfg(test)]
mod pair_tests {
    use super::*;

    /// Two decks out of one four-output interface: B on 3-4 reads "3-4"
    /// (or "3"), plays nothing on 1-2, and "1-2" means the usual place.
    #[test]
    fn a_deck_on_outputs_3_4_leaves_1_2_to_the_other() {
        assert_eq!(parse_pair("3-4"), Some(2));
        assert_eq!(parse_pair(" 3 "), Some(2));
        assert_eq!(parse_pair("5-6"), Some(4));
        assert_eq!(parse_pair("1-2"), None, "where it plays anyway");
        assert_eq!(parse_pair("3-5"), None, "not a pair");
        assert_eq!(parse_pair("0"), None);
        assert_eq!(parse_pair("x"), None);
        let src = [0.1, 0.2, 0.3, 0.4];          // two stereo frames
        let mut out = [9.0f32; 8];               // a 4-channel device
        scatter_pair(&src, &mut out, 4, 2);
        assert_eq!(out, [0.0, 0.0, 0.1, 0.2, 0.0, 0.0, 0.3, 0.4]);
        let mut short = [9.0f32; 4];             // a stereo device: no 3-4
        scatter_pair(&src, &mut short, 2, 2);
        assert_eq!(short, [0.0; 4], "silent, never on the other deck's pair");
    }
}

#[cfg(test)]
mod device_choice_tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }

    /// `--audio-device uca` finds the UCA202 wherever the host lists it, so a
    /// deck can name its interface without typing ALSA's full name.
    #[test]
    fn a_substring_names_the_interface() {
        let have = names(&["default", "sysdefault:CARD=HDMI", "front:CARD=CODEC,DEV=0 USB Audio UCA202"]);
        assert_eq!(match_device(&have, "uca"), Some(2));
        assert_eq!(match_device(&have, "UCA202"), Some(2), "case does not matter");
        assert_eq!(match_device(&have, "hdmi"), Some(1));
    }

    /// An exact name wins over a longer one that merely contains it: picking
    /// "UCA202" must not land on "UCA202 Digital" listed before it.
    #[test]
    fn an_exact_name_beats_a_longer_match() {
        let have = names(&["UCA202 Digital", "UCA202"]);
        assert_eq!(match_device(&have, "UCA202"), Some(1));
        assert_eq!(match_device(&have, "uca202 digital"), Some(0));
    }

    /// A forced period is warned about through a sound server, not on a card.
    #[test]
    fn a_sound_server_is_not_a_card() {
        for n in ["pipewire", "pulse", "default"] { assert!(is_sound_server(n), "{n}"); }
        for n in ["hw:CARD=XDJ1000MK2,DEV=0", "plughw:CARD=PCH,DEV=0", "front:CARD=CODEC,DEV=0"] { assert!(!is_sound_server(n), "{n}"); }
    }

    /// No match is no device — never a silent fall back to the default
    /// output, which would play the set out of the wrong socket.
    #[test]
    fn no_match_is_none() {
        let have = names(&["default", "HDMI"]);
        assert_eq!(match_device(&have, "scarlett"), None);
        assert_eq!(match_device(&have, "   "), None, "an empty query matches nothing");
        assert_eq!(match_device(&[], "anything"), None);
    }

    /// The asked-for period is brought inside the device's range rather than
    /// failing the stream; a device that reports no range keeps its own
    /// period (asking for a size it rejects would leave the deck silent,
    /// rebuilding for ever on Linux).
    #[test]
    fn the_period_is_clamped_to_the_device() {
        assert_eq!(period_in_range(128, Some((64, 2048))), Some(128), "a period it takes is kept");
        assert_eq!(period_in_range(16,  Some((64, 2048))), Some(64),  "too small → its minimum");
        assert_eq!(period_in_range(8192, Some((64, 2048))), Some(2048), "too big → its maximum");
        assert_eq!(period_in_range(128, None), None, "no range → the device's default period");
    }
    /// A name that matches nothing is an error naming what there is, so a
    /// typo is diagnosable.  (On Linux `output` then waits for the
    /// device, as it does for a default one that is not there yet — an
    /// appliance's USB interface may appear after the deck does — and this
    /// message is what the log shows.)
    #[test]
    fn an_unmatched_name_lists_the_devices() {
        let Err(e) = open_device(Some("no-such-interface-xyzzy")) else {
            panic!("a name that matches nothing must not open a device");
        };
        let msg = format!("{e:#}");
        assert!(msg.contains("no-such-interface-xyzzy"), "says what was asked for: {msg}");
        assert!(msg.contains("available:"), "lists what there is: {msg}");
    }
}

/// The output's supervisor, with a fake stream: what iOS, macOS, Windows
/// and Android now get, as Linux had (#78).
#[cfg(test)]
mod keep_alive_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    const FAST: Pace = Pace {
        tick: Duration::from_millis(5), stall: Duration::from_millis(150),
        first_wait: Duration::from_millis(5), max_wait: Duration::from_millis(40),
    };

    /// A stream that "calls back" from its own thread while it lives, like a
    /// device's, unless `mute` (a stream that died without saying so).
    struct Fake { stop: Arc<AtomicBool>, live: Arc<AtomicUsize> }
    impl Drop for Fake {
        fn drop(&mut self) { self.stop.store(true, Ordering::Relaxed); self.live.fetch_sub(1, Ordering::SeqCst); }
    }

    struct Rig {
        health: Arc<Health>,
        live: Arc<AtomicUsize>,
        most_live: Arc<AtomicUsize>,
        built: Arc<AtomicUsize>,
        mute: Arc<AtomicBool>,
        restarts: Arc<AtomicU64>,
        sd: Arc<AtomicBool>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig { health: Default::default(), live: Default::default(), most_live: Default::default(), built: Default::default(),
                  mute: Default::default(), restarts: Default::default(), sd: Default::default() }
        }
        fn fake(&self) -> Fake {
            let n = self.live.fetch_add(1, Ordering::SeqCst) + 1;
            self.most_live.fetch_max(n, Ordering::SeqCst);
            let stop = Arc::new(AtomicBool::new(false));
            let (st, h, mute) = (Arc::clone(&stop), Arc::clone(&self.health), Arc::clone(&self.mute));
            std::thread::spawn(move || while !st.load(Ordering::Relaxed) {
                if !mute.load(Ordering::Relaxed) { h.callbacks.fetch_add(1, Ordering::Relaxed); }
                std::thread::sleep(Duration::from_millis(2));
            });
            Fake { stop, live: Arc::clone(&self.live) }
        }
        /// Run the supervisor on its own thread; `fail_builds` rebuilds fail first.
        fn run(&self, fail_builds: usize) -> std::thread::JoinHandle<Vec<Rebuild>> {
            let first = self.fake();
            let me = Rig { health: Arc::clone(&self.health), live: Arc::clone(&self.live), most_live: Arc::clone(&self.most_live),
                           built: Arc::clone(&self.built), mute: Arc::clone(&self.mute), restarts: Arc::clone(&self.restarts),
                           sd: Arc::clone(&self.sd) };
            std::thread::spawn(move || {
                let tries = AtomicUsize::new(0);
                let build = || {
                    if tries.fetch_add(1, Ordering::SeqCst) < fail_builds { anyhow::bail!("device busy") }
                    me.built.fetch_add(1, Ordering::SeqCst);
                    me.mute.store(false, Ordering::Relaxed);          // the new stream calls back
                    Ok(me.fake())
                };
                let r = Arc::clone(&me.restarts);
                keep_alive(build, first, &me.health, move || r.load(Ordering::Relaxed), &me.sd, FAST)
            })
        }
        fn stop(&self, h: std::thread::JoinHandle<Vec<Rebuild>>) -> Vec<Rebuild> {
            self.sd.store(true, Ordering::Relaxed);
            h.join().unwrap()
        }
    }

    fn wait() { std::thread::sleep(Duration::from_millis(400)); }

    /// A healthy stream is left alone.
    #[test]
    fn a_stream_that_keeps_calling_back_is_left_alone() {
        let r = Rig::new();
        let h = r.run(0);
        wait();
        assert_eq!(r.stop(h), vec![]);
        assert_eq!(r.live.load(Ordering::SeqCst), 0, "the stream is dropped at shutdown");
    }

    /// The stream reports an error: rebuilt once, the old one gone first.
    #[test]
    fn a_failed_stream_is_rebuilt() {
        let r = Rig::new();
        let h = r.run(0);
        r.health.failed.store(true, Ordering::Relaxed);
        wait();
        assert_eq!(r.stop(h), vec![Rebuild::Error]);
        assert!(!r.health.failed.load(Ordering::Relaxed), "cleared for the next failure");
        assert_eq!(r.most_live.load(Ordering::SeqCst), 1, "never two streams at once (RemoteIO allows one)");
    }

    /// iOS: RemoteIO stops calling back after a route change or a media
    /// server reset and reports nothing; a silent stream is a dead one.
    #[test]
    fn a_stream_that_stops_calling_back_is_rebuilt() {
        let r = Rig::new();
        let h = r.run(0);
        std::thread::sleep(Duration::from_millis(50));
        r.mute.store(true, Ordering::Relaxed);
        wait();
        assert_eq!(r.stop(h), vec![Rebuild::Stalled], "rebuilt once, then the new stream calls back");
    }

    /// The system asks (headphones out, AirPlay on, media services reset):
    /// rebuilt once per ask.
    #[test]
    fn a_route_change_rebuilds_the_stream() {
        let r = Rig::new();
        let h = r.run(0);
        std::thread::sleep(Duration::from_millis(50));
        r.restarts.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        r.restarts.fetch_add(1, Ordering::Relaxed);
        wait();
        assert_eq!(r.stop(h), vec![Rebuild::Asked, Rebuild::Asked]);
    }

    /// The device isn't ready yet (AirPlay still connecting): keep trying,
    /// backing off, until it builds.
    #[test]
    fn a_rebuild_that_fails_is_retried_until_it_builds() {
        let r = Rig::new();
        let h = r.run(3);
        r.health.failed.store(true, Ordering::Relaxed);
        wait();
        assert_eq!(r.stop(h), vec![Rebuild::Error]);
        assert_eq!(r.built.load(Ordering::SeqCst), 1, "built on the fourth try");
        assert_eq!(r.live.load(Ordering::SeqCst), 0);
    }

    /// iOS suspends the whole app in the background, supervisor and stream
    /// alike: the gap is not a stall, so coming back does not rebuild.
    #[test]
    fn a_suspended_app_is_not_a_stalled_stream() {
        let r = Rig::new();
        let first = r.fake();
        let (health, mute, sd, built) = (Arc::clone(&r.health), Arc::clone(&r.mute), Arc::clone(&r.sd), Arc::clone(&r.built));
        let h = std::thread::spawn(move || {
            let calls = AtomicUsize::new(0);
            // The tenth look sleeps through a "suspension" with no callbacks.
            let restarts = || {
                if calls.fetch_add(1, Ordering::SeqCst) == 10 {
                    mute.store(true, Ordering::Relaxed);
                    std::thread::sleep(FAST.stall * 3);
                    // The stream wakes a little after the supervisor does.
                    let m = Arc::clone(&mute);
                    std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(20)); m.store(false, Ordering::Relaxed); });
                }
                0
            };
            let build = || { built.fetch_add(1, Ordering::SeqCst); anyhow::bail!("tried to rebuild") };
            keep_alive(build, first, &health, restarts, &sd, FAST)
        });
        std::thread::sleep(FAST.stall * 3 + Duration::from_millis(400));   // through it and after
        assert_eq!(r.stop(h), vec![]);
        assert_eq!(r.built.load(Ordering::SeqCst), 0, "no rebuild was even tried");
    }

    /// Shutdown while the device keeps failing: the supervisor returns.
    #[test]
    fn shutdown_ends_the_retries() {
        let r = Rig::new();
        let h = r.run(usize::MAX);
        r.health.failed.store(true, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(r.stop(h), vec![], "never built, returned on shutdown");
        assert_eq!(r.live.load(Ordering::SeqCst), 0);
    }
}
