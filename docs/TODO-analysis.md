# Analysis: what to improve next

Where OpenDeck's own analysis stands against rekordbox, and what to dig
into later. Measuring tools are in `crates/app/examples/*_vs_rekordbox*`.

## Phrases

Measured on 31 house tracks from rekordbox over LINK
(`phrase_vs_rekordbox_link <rekordbox-ip> all`; cases cached in
`target/phrase-link-cache`, `-` reruns offline, `PHRASE_SWEEP=1` grid-searches
`PhraseConfig`): phrase starts within a bar precision 0.70 / recall 0.73,
mood 25/31, coarse phrase type 65 %.

- [ ] Check the settings on tracks they weren't tuned on (the rest of the
      playlist Dan analysed) before retuning.
- [ ] Mood: calibrate on Mid / Low material (vocal, downtempo, non-house).
      On house the bass features can't separate rekordbox's Mid tracks.
- [ ] Phrase types: 65 % agreement; intro/outro and up/down/chorus rules.
- [ ] Short phrases (1–5 bars, ~20 % of rekordbox's) are never produced.
- [x] Phrases use the grid's beat 1 (rekordbox's, hand-set or analysed):
      `detect_with(.., true)` in the media server.  On the 31-track set,
      phrase-start F1 0.69 with the analysed beat 1 (0.68 guessed in the
      phrase detector, 0.71 with rekordbox's).

## Beats, key, waveforms

- [x] Downbeat (bar 1) in the beat analyzer: where the bass comes in
      (`beat::downbeat_phase`), 27/31 vs rekordbox.  Left: tracks whose bass
      enters mid-bar or that have bass from the first beat but a pickup in
      the arrangement (2 + 2 of 31); a whole-stick run
      (`analysis_vs_rekordbox`, "beat 1") to confirm on 226.
- [ ] Drum & bass at full tempo; 4:5 / 2:3 tempo mistakes.
- [ ] Key: 72 % exact on a house stick; check relative/fifth confusions.
- [ ] RGB waveform green band fit is weak (0.45).
