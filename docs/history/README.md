# Development history

Dated write-ups of working sessions: what was done, why, what was measured,
what was decided and what was left open, with commit references.  For one
bug's full story see [`../bugfixes/`](../bugfixes/); for what changed per
release, [`../../CHANGELOG.md`](../../CHANGELOG.md).

| Period | Covers |
|---|---|
| [2026-12-17 to 18](2026-12-17-to-18.md) | The fixed SYNC offset: the plan to read it from the system (four parts, DAW-style), MENU → OUTPUT LATENCY by ear meanwhile; the TrimUI zip in releases; all of SYNC's history gathered in `bugfixes/sync-stability.md` |
| [2026-12-16 to 17](2026-12-16.md) | SYNC on the TrimUI Brick against a real XDJ: the sawtooth's nine causes (power save, sleep, the beat filter, the stretcher, the ring, TrimUI's dmix, the heard position, PLAY from a cue, late Wi-Fi copies of beats), measured by recording both decks' clicks; per-device latency left |
| [2026-12-14](2026-12-14.md) | The R36 on Ethernet and DVS on the MAYA44; one deck on handhelds; SYNC against the real XDJ (+77 ms by ear, steady); Wi-Fi in the bench; the ALSA queue PipeWire hides, Bungee's lag and Wi-Fi beats timed by the earliest packets, fixed (v1.0.1) |
| [2026-11-24](2026-11-24.md) | The Pi Zero W measured again (50 / 21 fps by layout); the README feature list; the LM393 jog carrier; FOLLOW of freedj-esp's firmware decks over NFS without a dbserver; freedj-esp on the XDJ-1000MK2 (board split, LCDC screen); Overdeck as the booth's host, stems for every deck |
| [2026-11-19 to 20](2026-11-19-to-20.md) | deck7 top_fr rework; cues served for every library track; CDJ-3000 "older firmware" fix; the stacked waveform (status byte 0xcd), bisected on two emulated units; method notes |
| [2026-11-15 to 18](2026-11-15-to-18.md) | Tests for Link and LINK loads; the tempo-key bug; App Store 0.3.28 live and 0.3.32 submitted; the Pi as an appliance (cage, splash, USB sound, panel fill, keys on top); USB stick pulls; CDJ-3000 MASTER and WAVEFORM view on two emulated units, PR #54; OpenDeck-as-master; the iPad mute; Pi dropouts; colour previews; latency tests; product ideas; rekordbox 7 under Wine |
