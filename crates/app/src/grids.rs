//! GRID ADJUST: shifting a track's beat grid by hand, and remembering it.
//!
//! The unit's GRID ADJUST mode (the "– GRID" half of the ZOOM pill) turns the
//! browse knob into a grid nudge and offers three touch keys: RESET (back to
//! the analysed grid), SNAP GRID (CUE) (the nearest beat moves onto the cue
//! point) and SHIFT GRID (CUE) (the cue point becomes beat 1 of a bar).  A
//! corrected grid is written back to the library on the unit; here it goes
//! to `grids.json` in the app data dir, keyed by the track path, and wins over
//! the analysis on the next load.
//!
//! The file keeps beats in seconds, as rekordbox keeps them in milliseconds,
//! so a deck at another sample rate (another output, another machine) puts
//! them on the same audio.  The deck itself works in frames at its own rate;
//! the store converts on the way in and out.  Entries written before this
//! (frames, no rate) are read at the deck's rate, which is where they were
//! heard if the deck has not changed rate since, and rewritten in seconds.

use std::collections::HashMap;
use std::path::PathBuf;
use opendeck_types::BeatGrid;
use serde::{Deserialize, Serialize};
use crate::taglist::app_data_dir;

/// Grid period in frames for a constant-tempo grid.
pub fn period_frames(g: &BeatGrid, sample_rate: u32) -> f64 {
    sample_rate as f64 * 60.0 / g.bpm
}

/// Move every beat by `delta` frames (negative = earlier).  The anchor stays
/// non-negative by wrapping whole periods; the downbeat offset follows so
/// beat-in-bar numbering is unchanged (anchor + period ⇒ every frame's beat
/// index drops by one ⇒ offset + 1).
pub fn shift(g: &mut BeatGrid, delta: i64, period: f64) {
    let per = period.round().max(1.0) as i64;
    let mut a = g.anchor_sample as i64 + delta;
    let mut off = g.downbeat_offset as i64;
    while a < 0 { a += per; off += 1; }
    g.anchor_sample = a as u64;
    g.downbeat_offset = off.rem_euclid(4) as u8;
    for b in &mut g.beats {
        *b = (*b as i64 + delta).max(0) as u64;
    }
    g.locked = true;
}

/// SNAP GRID (CUE): slide the grid so its nearest beat lands on `frame`.
/// With `downbeat`, that beat also becomes beat 1 (SHIFT GRID (CUE)).
pub fn snap_to(g: &mut BeatGrid, frame: u64, period: f64, downbeat: bool) {
    let rel = frame as f64 - g.anchor_sample as f64;
    let k = (rel / period).round();
    let residual = rel - k * period;
    shift(g, residual.round() as i64, period);
    if downbeat {
        // beat_in_bar = ((k + offset) mod 4) + 1 == 1  ⇒  offset ≡ −k (mod 4).
        // k counted from the anchor as it is now: the shift may have wrapped
        // it a period later (a grid starting near 0 slid earlier).
        let k = ((frame as f64 - g.anchor_sample as f64) / period).round() as i64;
        g.downbeat_offset = (-k).rem_euclid(4) as u8;
    }
}

/// SHIFT GRID: SYNC held the deck `beats` past each of its own beats when the
/// master's landed (a jog nudge while synced). Move the beats there, so with
/// the offset cleared SYNC keeps the deck exactly where it was heard.
pub fn shift_by_beats(g: &mut BeatGrid, beats: f64, period: f64) {
    shift(g, (beats * period).round() as i64, period);
}

/// A grid as `grids.json` keeps it: positions in seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedGrid {
    /// Beat 0, seconds from the start of the track.
    pub anchor_s: f64,
    pub bpm: f64,
    /// Every beat, seconds (variable-tempo grids; empty for constant).
    #[serde(default)]
    pub beats_s: Vec<f64>,
    pub downbeat_offset: u8,
    pub confidence: f32,
    pub locked: bool,
}

impl SavedGrid {
    pub fn from_grid(g: &BeatGrid, sample_rate: u32) -> Self {
        let sr = sample_rate as f64;
        SavedGrid {
            anchor_s: g.anchor_sample as f64 / sr,
            bpm: g.bpm,
            beats_s: g.beats.iter().map(|&b| b as f64 / sr).collect(),
            downbeat_offset: g.downbeat_offset,
            confidence: g.confidence,
            locked: g.locked,
        }
    }

    pub fn to_grid(&self, sample_rate: u32) -> BeatGrid {
        let sr = sample_rate as f64;
        let frames = |s: f64| (s * sr).round().max(0.0) as u64;
        BeatGrid {
            anchor_sample: frames(self.anchor_s),
            bpm: self.bpm,
            beats: self.beats_s.iter().map(|&s| frames(s)).collect(),
            downbeat_offset: self.downbeat_offset,
            confidence: self.confidence,
            locked: self.locked,
        }
    }
}

/// One track's entry: seconds, or frames at an unrecorded rate (written
/// before grids were kept in seconds).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum Entry {
    Seconds(SavedGrid),
    Frames(BeatGrid),
}

/// Hand-corrected grids, persisted across launches.
pub struct GridStore {
    path: PathBuf,
    map:  HashMap<String, Entry>,
}

impl GridStore {
    pub fn open() -> Self { Self::at(app_data_dir().join("grids.json")) }

    pub fn at(path: PathBuf) -> Self {
        let map = std::fs::read(&path).ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        GridStore { path, map }
    }

    pub fn contains(&self, key: &str) -> bool { self.map.contains_key(key) }

    /// The track's corrected grid in frames at the deck's `sample_rate`.
    /// An old frames entry is taken at this rate and rewritten in seconds.
    pub fn get(&mut self, key: &str, sample_rate: u32) -> Option<BeatGrid> {
        match self.map.get(key)? {
            Entry::Seconds(s) => Some(s.to_grid(sample_rate)),
            Entry::Frames(g) => {
                let g = g.clone();
                log::info!("grids.json: old entry in frames, kept at {sample_rate} Hz and saved in seconds");
                self.set(key, &g, sample_rate);
                Some(g)
            }
        }
    }

    pub fn set(&mut self, key: &str, g: &BeatGrid, sample_rate: u32) {
        self.map.insert(key.to_string(), Entry::Seconds(SavedGrid::from_grid(g, sample_rate)));
        self.save();
    }

    pub fn remove(&mut self, key: &str) {
        if self.map.remove(key).is_some() { self.save(); }
    }

    fn save(&self) {
        if let Some(dir) = self.path.parent() { let _ = std::fs::create_dir_all(dir); }
        match serde_json::to_vec_pretty(&self.map) {
            Ok(b) => if let Err(e) = std::fs::write(&self.path, b) {
                log::warn!("grids.json: {e}");
            },
            Err(e) => log::warn!("grids.json: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(anchor: u64, off: u8) -> BeatGrid {
        let mut g = BeatGrid::new_constant(anchor, 120.0);
        g.downbeat_offset = off;
        g
    }
    const P: f64 = 22050.0;   // 120 BPM @ 44.1k

    fn beat_in_bar(g: &BeatGrid, frame: u64) -> u8 {
        let beat = ((frame as f64 - g.anchor_sample as f64) / P).floor() as i64;
        ((beat + g.downbeat_offset as i64).rem_euclid(4) + 1) as u8
    }

    /// SHIFT GRID keeps what you hear: the frame the deck was playing when the
    /// master's beat landed (held offset past our beat) becomes a beat.
    #[test]
    fn shift_by_beats_puts_the_heard_point_on_the_beat() {
        for held in [0.2, -0.15, 0.49] {
            let mut g = grid(1000, 1);
            let k = 7.0;
            let heard = (1000.0 + (k + held) * P).round() as u64;
            let before_bar = beat_in_bar(&g, 1000 + 7 * 22050 + 10);
            shift_by_beats(&mut g, held, P);
            let rel = (heard as f64 - g.anchor_sample as f64) / P;
            assert!((rel - rel.round()).abs() < 1e-3, "held {held}: heard point now {rel:.4} beats");
            // Same beat number in the bar for that beat (shifted along with it).
            let after = beat_in_bar(&g, heard + 10);
            assert_eq!(after, before_bar, "held {held}: bar position kept");
        }
        // A zero offset changes nothing.
        let mut g = grid(1000, 0);
        shift_by_beats(&mut g, 0.0, P);
        assert_eq!(g.anchor_sample, 1000);
    }

    #[test]
    fn shift_moves_anchor_and_locks() {
        let mut g = grid(1000, 0);
        shift(&mut g, 250, P);
        assert_eq!(g.anchor_sample, 1250);
        assert!(g.locked);
        shift(&mut g, -50, P);
        assert_eq!(g.anchor_sample, 1200);
    }

    #[test]
    fn shift_wraps_negative_anchor_keeping_bar_numbering() {
        let mut g = grid(1000, 2);
        let before = beat_in_bar(&g, 100_000);
        shift(&mut g, -1500, P);            // anchor would be −500
        assert_eq!(g.anchor_sample, 22050 - 500);
        // Same frame, same beat-in-bar (allowing that the beat itself moved 1500
        // frames earlier: probe a frame well inside its beat).
        assert_eq!(beat_in_bar(&g, 100_000 - 1500), before);
    }

    #[test]
    fn snap_puts_nearest_beat_on_frame() {
        let mut g = grid(1000, 0);
        // Frame just after beat 3 (anchor + 3P + 300): grid slides +300.
        snap_to(&mut g, 1000 + 3 * 22050 + 300, P, false);
        assert_eq!(g.anchor_sample, 1300);
        assert_eq!(g.downbeat_offset, 0);
        // Frame just before beat 3: grid slides −200.
        let mut g = grid(1000, 0);
        snap_to(&mut g, 1000 + 3 * 22050 - 200, P, false);
        assert_eq!(g.anchor_sample, 800);
    }

    /// SHIFT GRID (CUE) when the slide takes the anchor below 0 (it wraps a
    /// period later): the cue point is still beat 1, not beat 4.
    #[test]
    fn shift_grid_cue_is_beat_one_when_the_anchor_wraps() {
        for off in 0..4 {
            let mut g = grid(1000, off);
            let f = 1000 + 9 * 22050 - 5000;      // slides the grid 5000 frames earlier
            snap_to(&mut g, f, P, true);
            assert!(g.anchor_sample > 1000, "wrapped");
            assert_eq!(beat_in_bar(&g, f + 10), 1, "offset {off}");
        }
    }

    #[test]
    fn shift_grid_cue_makes_frame_beat_one() {
        let mut g = grid(1000, 1);
        let f = 1000 + 5 * 22050 + 100;
        snap_to(&mut g, f, P, true);
        assert_eq!(beat_in_bar(&g, f + 10), 1);
        assert_eq!(beat_in_bar(&g, f + 10 + 22050), 2);
    }

    /// A grid saved at 44.1 kHz lands on the same audio at 48 kHz: the file
    /// keeps seconds, as rekordbox keeps milliseconds.
    #[test]
    fn a_saved_grid_lands_on_the_same_audio_at_another_rate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grids.json");
        let mut g = BeatGrid::new_constant(44_100 * 3 / 2, 124.0);   // beat 0 at 1.5 s
        g.downbeat_offset = 3;
        g.locked = true;
        GridStore::at(path.clone()).set("t.flac", &g, 44_100);
        let at48 = GridStore::at(path.clone()).get("t.flac", 48_000).unwrap();
        assert_eq!(at48.anchor_sample, 72_000, "1.5 s at 48 kHz");
        assert_eq!((at48.bpm, at48.downbeat_offset, at48.locked), (124.0, 3, true));
        let back = GridStore::at(path).get("t.flac", 44_100).unwrap();
        assert_eq!(back.anchor_sample, g.anchor_sample, "and back without losing a frame");
    }

    /// An entry from before (frames, no rate) is read at the deck's rate,
    /// as it always was, and rewritten in seconds so it holds from then on.
    #[test]
    fn an_old_frames_entry_is_read_at_the_decks_rate_and_converted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grids.json");
        let old = r#"{"t.wav":{"anchor_sample":22050,"bpm":120.0,"beats":[],"downbeat_offset":1,"confidence":0.9,"locked":true}}"#;
        std::fs::write(&path, old).unwrap();
        let mut s = GridStore::at(path.clone());
        assert!(s.contains("t.wav"));
        let g = s.get("t.wav", 44_100).unwrap();
        assert_eq!((g.anchor_sample, g.downbeat_offset), (22_050, 1));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("anchor_s") && !text.contains("anchor_sample"), "rewritten in seconds: {text}");
        assert_eq!(GridStore::at(path).get("t.wav", 48_000).unwrap().anchor_sample, 24_000, "0.5 s from now on");
    }
}
