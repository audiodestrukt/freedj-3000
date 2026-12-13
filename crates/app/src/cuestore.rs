//! Cues set on the deck, remembered per track across launches (#65).
//!
//! Hot cues A–H and memory points live on the deck only while the track is
//! loaded; a CDJ writes the ones you set to the stick's library.  Here they go
//! to `cues.json` in the app data dir, keyed by the track's path like
//! `grids.json`, and win over the stick's on the next load.  The audio file is
//! never touched.  Positions are kept in seconds, so a deck at another sample
//! rate (another device, another output) puts them in the same place.
//!
//! An entry is the deck's whole cue state for the track as last edited:
//! rekordbox's own cues are in it as they were, and `plain` says which pads
//! were set on the deck (they lose rekordbox's colour and comment, as they do
//! when set).  The file is read before every write, so two decks (dual deck,
//! plugin instances) never drop each other's entries.

use std::collections::HashMap;
use std::path::PathBuf;
use serde::{Deserialize, Serialize};
use crate::taglist::app_data_dir;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedCues {
    /// Hot cues A–H, seconds.
    pub hot: [Option<f64>; 8],
    /// A hot loop's end, seconds, by pad.
    #[serde(default)]
    pub hot_loop_end: [Option<f64>; 8],
    /// Pads set on the deck: shown as plain cues, not in rekordbox's colours.
    #[serde(default)]
    pub plain: [bool; 8],
    /// Memory points, seconds, sorted.
    #[serde(default)]
    pub memory: Vec<f64>,
}

impl SavedCues {
    /// From the deck's interleaved sample positions (`ch` channels at `sr`).
    pub fn from_samples(hot: &[Option<u64>; 8], hot_loop_end: &[Option<u64>; 8], plain: [bool; 8], memory: &[u64], sr: u32, ch: u32) -> Self {
        let secs = |p: u64| p as f64 / (sr.max(1) as f64 * ch.max(1) as f64);
        SavedCues {
            hot: hot.map(|p| p.map(secs)),
            hot_loop_end: hot_loop_end.map(|p| p.map(secs)),
            plain,
            memory: memory.iter().map(|&p| secs(p)).collect(),
        }
    }

    /// An interleaved sample position (frame-aligned) at `sr` × `ch`.
    pub fn to_samples(secs: f64, sr: u32, ch: u32) -> u64 {
        (secs.max(0.0) * sr as f64).round() as u64 * ch as u64
    }
}

/// The key a track is remembered by: its canonical path, so the deck (a
/// browser LOAD, a startup argument) and the media server's scan agree.
pub fn key(path: &std::path::Path) -> String {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().into_owned()
}

/// The cue list a player browsing us gets for a track that is not loaded:
/// the saved cues, dressed in the stick's colours, comments and loops where
/// they are the stick's own (a pad not set on the deck; a memory point
/// within 2 ms of one of the stick's).  Memory points first, then A–H.
pub fn served(saved: &SavedCues, stick: &[opendeck_dbserver::server::Cue]) -> Vec<opendeck_dbserver::server::Cue> {
    use opendeck_dbserver::server::Cue;
    let ms = |t: f64| (t * 1000.0).round() as u32;
    let mut v: Vec<Cue> = saved.memory.iter().map(|&t| {
        let m = ms(t);
        stick.iter().find(|c| c.hot == 0 && c.ms.abs_diff(m) <= 2).cloned().unwrap_or(Cue { hot: 0, ms: m, ..Default::default() })
    }).collect();
    for i in 0..8 {
        let Some(t) = saved.hot[i] else { continue };
        let own = Cue { hot: i as u8 + 1, ms: ms(t), loop_end_ms: saved.hot_loop_end[i].map(ms), ..Default::default() };
        let rb = (!saved.plain[i]).then(|| stick.iter().find(|c| c.hot == i as u8 + 1)).flatten();
        v.push(rb.map(|c| Cue { ms: own.ms, loop_end_ms: own.loop_end_ms, ..c.clone() }).unwrap_or(own));
    }
    v
}

pub struct CueStore {
    path: PathBuf,
}

impl CueStore {
    pub fn open() -> Self { Self::at(app_data_dir().join("cues.json")) }

    pub fn at(path: PathBuf) -> Self { CueStore { path } }

    fn read(&self) -> HashMap<String, SavedCues> {
        std::fs::read(&self.path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn get(&self, key: &str) -> Option<SavedCues> { self.read().remove(key) }

    /// Remember `cues` for `key`; an empty set forgets the track.
    pub fn set(&self, key: &str, cues: &SavedCues) {
        let mut map = self.read();
        if cues.hot.iter().all(Option::is_none) && cues.memory.is_empty() { map.remove(key); }
        else { map.insert(key.to_string(), cues.clone()); }
        if let Some(dir) = self.path.parent() { let _ = std::fs::create_dir_all(dir); }
        // Write beside it and rename, so a crash mid-write never leaves half a file.
        let tmp = self.path.with_extension("json.tmp");
        let r = serde_json::to_vec_pretty(&map).map_err(std::io::Error::other)
            .and_then(|b| std::fs::write(&tmp, b))
            .and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = r { log::warn!("cues.json: {e}"); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_stores_on_one_file_keep_each_others_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (CueStore::at(dir.path().join("cues.json")), CueStore::at(dir.path().join("cues.json")));
        let one = SavedCues { hot: [Some(1.5), None, None, None, None, None, None, None], ..Default::default() };
        let two = SavedCues { memory: vec![2.0, 30.25], ..Default::default() };
        a.set("/music/one.mp3", &one);
        b.set("/music/two.mp3", &two);
        assert_eq!(a.get("/music/one.mp3"), Some(one));
        assert_eq!(a.get("/music/two.mp3"), Some(two));
        b.set("/music/two.mp3", &SavedCues::default());
        assert_eq!(a.get("/music/two.mp3"), None, "every cue deleted: the track is forgotten");
    }

    /// A player browsing us gets a track's saved cues without it being
    /// loaded: the deck's pad plain, the stick's pad and memory point in
    /// their colours and with their comments.
    #[test]
    fn served_keeps_the_sticks_looks_on_its_own_cues() {
        use opendeck_dbserver::server::Cue;
        let stick = vec![Cue { hot: 0, ms: 1_000, color_code: 2, comment: "intro".into(), ..Default::default() },
                         Cue { hot: 1, ms: 4_000, rgb: Some((230, 40, 40)), comment: "drop".into(), ..Default::default() },
                         Cue { hot: 2, ms: 8_000, rgb: Some((0, 224, 255)), ..Default::default() }];
        let mut saved = SavedCues { hot: [Some(6.0), Some(8.0), None, None, None, None, None, None], memory: vec![1.0, 30.0], ..Default::default() };
        saved.plain[0] = true;
        let got = served(&saved, &stick);
        assert_eq!(got, vec![stick[0].clone(), Cue { hot: 0, ms: 30_000, ..Default::default() },
                             Cue { hot: 1, ms: 6_000, ..Default::default() }, stick[2].clone()]);
    }

    #[test]
    fn positions_survive_another_sample_rate() {
        let at48 = 48_000 * 2 * 10 + 2 * 480;   // 10.01 s, stereo, 48 kHz
        let s = SavedCues::from_samples(&[Some(at48), None, None, None, None, None, None, None], &[None; 8], [true; 8], &[], 48_000, 2);
        assert_eq!(SavedCues::to_samples(s.hot[0].unwrap(), 44_100, 2), (10.01f64 * 44_100.0).round() as u64 * 2);
    }
}
