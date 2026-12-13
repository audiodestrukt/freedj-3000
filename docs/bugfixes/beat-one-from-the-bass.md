# Beat 1 was the file's first beat

**Status:** fixed 2026-12-13 (#7).
**Affected:** every analysed track (no rekordbox grid) since the start; the
ones that open on a pickup visibly.

## What was wrong

The beat analyser found the tempo and the beat phase but never the bar: the
grid's `downbeat_offset` stayed 0, so the first grid beat in the file was
beat 1. Since the grid fit (fba9b99) that first beat is the one nearest the
start of the file, which is rekordbox's convention too, so most house tracks
came out right by accident. A track that opens on a one- to three-beat
pickup (a snare fill, a vocal, a riser into the first kick) had every bar
line, the phase meter's bar position, the bar numbers sent on Link and the
phrase starts off by the pickup's length.

## Measuring it

No stick was to hand, but `target/phrase-link-cache` held 31 house tracks
fetched from rekordbox over LINK for the phrase work: rekordbox's beat grid
(beat-in-bar per beat) and our waveform columns.
`examples/downbeat_vs_rekordbox` scores a rule against them.

| Rule | Same beat 1 as rekordbox |
|---|---|
| The file's first beat (what we did) | 25 / 31 |
| The phrase detector's guess (rise in bass + highs, summed per beat of the bar) | 20 / 31 |
| Section-change vote (features 1, 2, 4 bars after vs before each beat) | 23 / 31 |
| First beat with bass ≥ 0.5–0.8 × the track's median | 26–27 / 31 |

rekordbox put beat 1 two beats into the file on 6 tracks; all six have a
two-beat lead-in before the kick and bass. The bass-entry rule gets four of
them, and costs two of the 25 that start on beat 1 (bass entering on the
fourth beat of a bar).

## The fix

`beat::downbeat_phase`: each beat's mean bass (the analyser's FFT, bins to
200 Hz, the waveform's bass band) from the grid's first beat; the first beat
at or above 0.6 × the median is beat 1. Without bass, the file's first beat
as before. The media server's phrase detection now trusts the grid's bars
(`detect_with(.., true)`), so phrase markers sit on the deck's bar lines
(phrase-start F1 0.69; 0.68 guessed, 0.71 with rekordbox's beat 1).
Analysis cache v9 re-analyses once.

Tests: `beat::tests::beat_one_is_where_the_bass_comes_in` (one-, two- and
three-beat pickups, 122 and 128 BPM), and the deck-level
`a_track_with_a_pickup_counts_bar_one_where_the_groove_lands` (load through
the streaming loader, the deck's bar count and the grid a peer reads, then
again from the cache), which fails on the old analyser.

## Left

- 31 tracks, all house. `analysis_vs_rekordbox` now prints "beat 1" for a
  whole stick: run it on the 226-track stick to confirm.
- A bass that enters mid-bar, or a track with bass from its first beat but a
  pickup in the arrangement, still gets the wrong bar; SHIFT GRID (CUE) fixes
  it by hand and the fix is kept (`grids.json`).
