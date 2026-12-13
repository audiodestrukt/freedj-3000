//! Does OpenDeck's beat 1 match rekordbox's?  Runs the beat analyser's
//! downbeat rule (`opendeck_analysis::beat::downbeat_phase`, beat 1 where
//! the bass comes in) on the tracks `phrase_vs_rekordbox_link` cached
//! (rekordbox's grid + our waveform), on rekordbox's own beats, and counts
//! how often it picks rekordbox's beat 1.  No player or stick needed.
//!
//!   cargo run --release -p opendeck-app --example downbeat_vs_rekordbox
//!
//! `PHRASE_LINK_CACHE` overrides the cache dir (default
//! target/phrase-link-cache).  For a whole stick (audio analysed from
//! scratch), `analysis_vs_rekordbox` reports the same as "beat 1".
use opendeck_analysis::WaveformCache;
use std::path::PathBuf;

struct Case { beats: Vec<(u8, f32, u32)>, wave: WaveformCache }
struct R<'a>(&'a [u8], usize);
impl R<'_> {
    fn take(&mut self, n: usize) -> Option<&[u8]> { let s = self.0.get(self.1..self.1 + n)?; self.1 += n; Some(s) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
}
/// A `phrase_vs_rekordbox_link` case file (its layout).
fn get(b: &[u8]) -> Option<Case> {
    let mut r = R(b, 0);
    let _id = r.u32()?;
    let n = r.u32()? as usize; r.take(n)?;
    let n = r.u32()? as usize; r.take(n)?;
    let n = r.u32()? as usize;
    let mut beats = Vec::with_capacity(n);
    for _ in 0..n {
        let e = r.take(9)?;
        beats.push((e[0], f32::from_le_bytes(e[1..5].try_into().ok()?), u32::from_le_bytes(e[5..9].try_into().ok()?)));
    }
    let sr = r.u32()?; let hop = r.u32()? as usize;
    r.take(8)?;
    let n = r.u32()? as usize;
    let cols = r.take(n * 4)?.chunks_exact(4).map(|c| [c[0], c[1], c[2], c[3]]).collect();
    Some(Case { beats, wave: WaveformCache { columns: cols, sample_rate: sr, hop_size: hop } })
}

/// Each beat's mean bass column (the waveform's 20–200 Hz band).
fn bass_per_beat(beats: &[(u8, f32, u32)], w: &WaveformCache) -> Vec<f64> {
    let (sr, hop) = (w.sample_rate as f64, w.hop_size as f64);
    let half = opendeck_analysis::waveform::FFT_SIZE as f64 / 2.0;
    let col = |t: u32| (((t as f64 / 1000.0 * sr - half).max(0.0) / hop) as usize).min(w.columns.len().saturating_sub(1));
    beats.windows(2).map(|p| {
        let (a, b) = (col(p[0].2), col(p[1].2));
        let b = b.max(a + 1).min(w.columns.len()); let a = a.min(b - 1);
        w.columns[a..b].iter().map(|c| c[0] as f64).sum::<f64>() / (b - a) as f64
    }).collect()
}

fn main() -> anyhow::Result<()> {
    let dir = PathBuf::from(std::env::var("PHRASE_LINK_CACHE").unwrap_or_else(|_| "target/phrase-link-cache".into()));
    let mut files: Vec<_> = std::fs::read_dir(&dir)?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "case")).collect();
    files.sort();
    let (mut n, mut ok, mut first) = (0, 0, 0);
    let mut confusion = [[0u32; 4]; 4];
    for f in files {
        let Some(c) = get(&std::fs::read(&f)?) else { continue };
        let Some(truth) = c.beats.iter().take(4).position(|b| b.0 == 1) else { continue };
        let ours = opendeck_analysis::beat::downbeat_phase(&bass_per_beat(&c.beats, &c.wave));
        n += 1;
        if ours == truth { ok += 1; }
        if truth == 0 { first += 1; }
        confusion[truth][ours] += 1;
    }
    println!("{n} tracks: beat 1 as rekordbox's on {ok} ({:.0}%); counting from the first beat would get {first}", 100.0 * ok as f64 / n.max(1) as f64);
    println!("rekordbox's beat 1 at first-beat index (rows) vs ours (columns): {confusion:?}");
    Ok(())
}
