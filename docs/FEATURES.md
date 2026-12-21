# OpenDeck features

Everything the deck does today, by area. Keep it current: a change that adds,
removes or changes a feature updates this file in the same commit as its
CHANGELOG entry. The CHANGELOG says *when* something changed; this file says
*what there is now*.

✅ works · 🧪 experimental / not yet tested on real hardware · 📋 planned

Platforms: **D** desktop (Linux x86_64/aarch64, Windows, macOS) · **Pi**
Raspberry Pi (5, and Zero W via the SDL backend) · **iOS** iPhone and iPad
(App Store: OpenDeck DJ) · **And** Android (.apk). "All" = every one.

## Tracks and library

Formats, bit depths, sample rates, tags and key-lock accuracy in detail:
[AUDIO-FORMATS.md](AUDIO-FORMATS.md).

| Feature | Status | Where |
|---|---|---|
| Formats: MP3, AAC/M4A, ALAC, FLAC, WAV, AIFF, OGG Vorbis; mono and multichannel play as stereo | ✅ | All |
| Instant load: playable once 4 s past the cue are decoded, the rest streams in behind playback (8.8-min MP3: 19 ms on a desktop) | ✅ desktop measured; iOS / emulator not yet timed | All |
| Any sample rate (44.1, 48, 96, 192 kHz…), converted to the output's rate on load; the same grid at every rate | ✅ | All |
| Bit depth: WAV / AIFF 16, 24, 32-bit integer and 32 / 64-bit float; FLAC 16, 24 and 32-bit (FLAC 1.4+, bit-exact against `flac`); ALAC 16 and 24-bit (32-bit untested) | ✅ | All |
| BROWSE a music folder; LOAD; LOAD PREVIOUS TRACK; TAG LIST; track INFO; cover art | ✅ | All |
| BROWSE remembers its place: per source (home folder, each stick), across launches (saved as you move, no LOAD needed; SOURCE or BROWSE after launch opens it, including a folder reached by BACK above the music folder), BACK lands on the folder it left; a new stick does not take over the USB key | ✅ | All |
| SEARCH with the on-screen keyboard (CDJ-3000 skin; `/` on the desktop) | ✅ | All |
| rekordbox USB sticks: export.pdb categories (ARTIST, ALBUM, TRACK, KEY, PLAYLIST, HISTORY, FOLDER), beat grids, memory and hot cues, preview waveforms, covers | ✅ | All |
| USB drives plugged into the device (iOS: "USB: ADD DRIVE…" picker, remembered; Android: "All files access") | ✅ | iOS, And, D, Pi |
| Files-app music folder with a bundled demo track | ✅ | iOS (Android: Music folder) |
| Stems prepared with OverCue Desktop, on a local stick or on a linked player's USB / SD (read over NFS, any player, stock or OverCue; found by rekordbox ID through index-v2): mute / solo / level per stem (STEMS on by default; MENU → STEMS turns it off); the enlarged waveform follows the stem mix; BROWSE marks stem tracks "S", local and on linked players (looked up in the background). Found through index-v2 by rekordbox ID when the stick has it. Read page by page from the playhead (the cue after a load), then the rest: stems play about 0.15 s after a load, before the whole bank is in | ✅ | All |
| Stems split on the device with HTDemucs when a track has none prepared, starting when its STEMS panel is opened (never on load), just ahead of the playhead and following its jumps, then the rest of the track; the stems play wherever the split has been ("SPLITTING n%"), the original elsewhere; on the CDJ-3000 screen the overview dims the parts not split yet and the STEMS panel says ORIGINAL HERE when the playhead is in one. iOS: the model downloads by itself the first time the STEMS panel is opened (287 MB, "DOWNLOADING n%", checked against a pinned hash); a device without the memory for it says "NEEDS MORE MEMORY" and fetches nothing; the model stays loaded while STEMS is open and is let go 10 s after it closes | 🧪 Linux desktop (`separate-onnx`, or `separate-native`: HTDemucs in plain Rust, no ONNX Runtime) measured; Raspberry Pi 5 (`separate-native`, in the aarch64 Pi build; fp16 transformer by default) splits a chunk in 6.0 s, real time when cool, but a whole track without a cooler throttles to 0.8x; splits on iPad Air 13" (CPU + GPU, increased memory limit); the download untested on a device | iOS, D (Linux) |
| Live stems from another OpenDeck: a track loaded from an OpenDeck with no prepared stems is split there when this deck's STEMS panel opens, and its stems play here as the source splits them (pages over NFS from `CDJMODS/live/<id>/`, the original where none yet); a source without live stems means this deck splits it; the source splits from this deck's playhead, keeps finished splits (2 / 4 GB), and its own deck always comes first; off by default on a Pi (`OPENDECK_LIVE_STEMS`) | 🧪 loopback tests only, not yet between two devices | All (source: iOS, D) |
| stemd server: CDJ-3000s running cdj3k-mods' Server Stems (and any stemd client) find OpenDeck over mDNS (`_stemd._tcp`, port 8420) and get stems split by its model; the CDJ-3000's own 96 kHz filter (dsp mode 1) so drums rebuild exactly; the deck's own split first; `OPENDECK_STEMD=0` turns it off | 🧪 works on an emulated CDJ-3000 with cdj3k-mods v0.1.1 (found over mDNS, stems played, drums muted); real model 2.8x real time; not yet on a real deck | D, iOS (not a Pi by default) |
| stemd client: stems for a track with none prepared from a stemd server on the network (another OpenDeck, or stemd on a GPU), through stemd sessions so the stretch at the playhead comes first; `OPENDECK_STEMD_SERVER` or mDNS; `OPENDECK_STEMD_CLIENT=0` off | 🧪 two OpenDeck instances on one desktop, real model: stems at a 60 s playhead in 2.4 s; not yet between two devices | All |
| Sorting, TRACK FILTER, KEY SYNC (CDJ-3000 screen) | 📋 | — |
| From rekordbox sticks: hot cue colours, memory cue colours and comments, read from the `.EXT` (USB and LINK) and passed on to CDJs | ✅ byte-built tests; a CDJ-3000 (emulator) draws the colours | All |
| From rekordbox sticks, local or on a linked player: hot loops as loops (the pad starts the loop), memory loops (CALL sets the loop RELOOP enters), both served on to other players as loops; rekordbox's phrases on screen | ✅ | All |
| From rekordbox sticks: its colour waveforms on load (today OpenDeck shows its own analysis), cue comments on screen | 📋 | — |
| OneLibrary sticks (rekordbox's new encrypted USB library, read by the CDJ-3000X); today OpenDeck reads the Device Library (`export.pdb`) that rekordbox 7.2.11+ writes alongside it | 📋 | — |

## Analysis

| Feature | Status | Where |
|---|---|---|
| BPM and beat grid for tracks without rekordbox data: tempo and phase fitted together, rekordbox's beat timing; 222/226 tempos exact on a test stick, grids 1.3 ms median from rekordbox's | ✅ | All |
| rekordbox's own grid and cues used when present (stick or LINK) | ✅ | All |
| GRID ADJUST: SNAP GRID, SHIFT GRID (folds a synced jog nudge into the grid), reset; kept per track in seconds, so any sample rate | ✅ | All |
| Waveforms: detail (zoomable, beat and bar markers) and full-track overview with needle search | ✅ | All |
| Waveforms for other players: blue, RGB (PWV4/PWV5) and 3-band (PWV6/PWV7), fitted to rekordbox's | ✅ | All |
| Analysis cache (a track is analysed once) | ✅ | All |
| Key detection for untagged tracks (72 % exact vs rekordbox on a house stick) | ✅ | All |
| Phrase analysis served as rekordbox PSSI (phrase starts P 0.70 / R 0.73 vs rekordbox on 31 house tracks; mood needs more genres) | 🧪 a CDJ-3000 (fw 3.22, emulator) fetches it but draws no phrases: its WAVEFORM DIVISIONS setting does not appear, for OpenDeck or for a rekordbox 6.8 stick | All |
| Phrases on OpenDeck's screen (CDJ-3000 screen, MENU → WAVEFORM DIVISIONS: PHRASE, the default, or TIME SCALE): the strip under the overall waveform shows each phrase in rekordbox's colours with its label (Intro, Up, Down, Chorus, Outro; Verse / Bridge for mid and low moods) and the fill-ins; from the stick's rekordbox analysis (`.EXT` PSSI) when it has it, else OpenDeck's own | ✅ | All (CDJ-3000 screen) |
| Downbeat (bar 1): beat 1 where the bass comes in (27 of 31 as rekordbox's on house tracks; a pickup intro counts in) | ✅ | All |
| Drum & bass at full tempo; 4:5 / 2:3 tempo mistakes | 📋 | — |

## Playing

| Feature | Status | Where |
|---|---|---|
| PLAY / CUE with hold-to-preview and back-cue, AUTO CUE (with level setting) | ✅ | All |
| Hot cues (A–D on the XDJ screen, A–H on the CDJ-3000 faceplate), memory cues; rekordbox's hot cue colours on pads and waveforms; cues set on OpenDeck kept per track across launches (`cues.json`; the file and the stick are never written) | ✅ | All |
| Loops: manual IN / OUT (IN sets the cue point too, as IN/CUE), RELOOP / EXIT, beat loops 1/2–16, BEAT JUMP; keyboard 1 / 2 / 3 / 4 (IN, OUT, RELOOP/EXIT, 4 beats), on a handheld SELECT + L2 / R2 / Y / X; the TrimUI Brick's green buttons are LOOP IN / OUT (`OPENDECK_EVDEV_KEYS`) | ✅ | All |
| Direction lever: REV, SLIP REV (on the grid with QUANTIZE); BEAT JUMP and QUANTIZE values; WAVEFORM CURRENT POSITION (CENTER / LEFT) | ✅ | All |
| QUANTIZE for cues and loops | ✅ | All |
| SLIP mode: loops, held hot cues, VINYL scratches (the track runs on underneath and returns) | ✅ | All |
| Jog wheel: VINYL (scratch) and CDJ (nudge) modes; the platter turns under the finger, one turn = one record turn | ✅ | All |
| Scrub audio: a paused jog (or a VINYL scratch) plays the audio under the playhead, one output buffer behind the wheel (read in the output callback, as DVS is) | ✅ | All |
| Drag the big waveform to seek | ✅ | All |
| Tempo fader ±6 / ±10 / ±16 / WIDE; MASTER TEMPO key lock | ✅ | All |
| KEY SHIFT (CDJ-3000 screen): ±1 semitone per tap up to an octave, RESET; the tempo stays put; the KEY readouts show the shifted key; a new track starts unshifted. Within 0.2 cents in all three key-lock engines, MASTER TEMPO on or off | ✅ | All (CDJ-3000 screen) |
| Key-lock engines: Rubber Band R3 (default), Bungee, WSOLA (low-power boards), Rubber Band R3 with the short window (`OPENDECK_STRETCH=r3-short`, about half R3's cost, beats as exact), Rubber Band R2 (`OPENDECK_STRETCH=r2`; beats placed up to ~10 ms off, not for SYNC); a tone holds its pitch within 0.2 cents from −16 % to +16 % in all three | ✅ | All (WSOLA for Pi Zero) |
| DVS: Serato Control Vinyl / CD on a turntable plays the deck (MENU → DVS: ABS / REL / INT), forward, backward and still, from the interface's input; needle drops in ABS; the record is the tempo on Link. Tested with synthetic records in real time, and on a turntable with Serato Control Vinyl through a PCM2902 (2026-11-24): play at 33 and 45, needle drops, backwards and back-cueing without skips. On a dual deck each layer reads its own input pair (A 1/2, B 3/4; `OPENDECK_DVS_INPUTS_B`). As a plugin, the timecode comes in on the plugin's stereo input, so the host routes each deck its own input pair (tested with a synthetic record fed through the host's block callback) | ✅ desktop; 🧪 iPad (untested on a device) | Desktop, iOS |
| Vinyl brake, key lock off (varispeed), real-time sample-rate conversion | 📋 | — |

## Screens and controls

| Feature | Status | Where |
|---|---|---|
| XDJ-1000MK2 screen: waveforms, grid, INFO, BROWSE, PERFORM pads, MENU / UTILITY | ✅ | All |
| Waveform Color BLUE / RGB / 3BAND (MENU, saved; 3BAND default, as the CDJ-3000) | ✅ | All |
| LIGHT MODE: the screen on a white ground, anti-aliased waveform edges (MENU, saved; off by default) | ✅ | All |
| OUTPUT LATENCY (MENU, saved per output device): what the output hides beyond what it reports, −100 to +250 ms in 1 ms steps, left / right (arrow keys, D-pad) or the row's left / right half to step back / on; counted live, so a synced deck slides to match while you listen (both decks on a click track, until the clicks fuse). `OPENDECK_OUTPUT_LATENCY_MS` is the figure for an output with nothing saved | ✅ | All |
| OUTPUT GAIN (MENU, saved): turns the deck's output down, 0 to −30 dB, independent of the device's volume; never a boost, applied last (the deck's own levels and analysis unchanged), ramped so a change never clicks | ✅ | All |
| AES67 network output instead of a sound card (`OPENDECK_OUT=aes67`): L24 / 48 kHz / 1 ms RTP to a multicast group, SAP announcement, timed by a PTPv2 follower on the mixer's grandmaster; a multi-layer deck sends one stream per layer (its own group and name, one shared PTP follower); streams to the Overdeck that asks for it (ODAS requests), so no address and no DHCP needed; [design/aes67-output.md](design/aes67-output.md) | 🧪 received by GStreamer on loopback; four layers' streams counted on loopback; PTP tested against a test master, no real mixer yet | D, Pi |
| Dual / multi deck (`--deck-b <track>`, up to four with `--deck-c`, `--deck-d`): whole decks behind one screen, each its own track, audio and Link player. The layer with the screen has the main waveform, controls and jog; the other plays on in the CDJ-3000 WAVEFORM view's stacked strip, labelled with its letter, title and tempo. TAB flips to the next layer, Shift+TAB back, F1-F4 straight to one (the dev script's `layer`; a game controller's left-stick click, SELECT + click back); the layer flipped from is the one shown behind; neither layer stops. `--audio-device-b` gives layer B its own sound card. No crossfader. Both Link players share one socket per port (a peer's unicast reaches both) and one media server (both tracks served); deck-A controllers follow the layer in front. Runs on the wgpu and SDL renderers ([design/dual-deck.md](design/dual-deck.md)) | 🧪 flipped and played headless on a desktop, wgpu and SDL, with a single-deck peer on `lo` (scripted, screenshots); not tried by hand, on a Pi or an R36 | D, R36 |
| Deck flip views (`--flip-view meter` or `waveforms`, OPENDECK_FLIP_VIEW): *meter* (the default) is the main screen with the layer behind in the WAVEFORM strip; *waveforms* gives the two decks on screen a waveform each, equal heights, each with its overview and a header (letter, title, time, tempo, pitch), mirrored about the middle (top deck's overview above, bottom deck's below). A flip moves the controls, not the waveforms; the deck in front is lit; a tap on the other half flips to it. `--audio-channels(-b) 3-4` puts a layer on that stereo pair of a multi-output interface ([design/dual-deck.md](design/dual-deck.md)) | 🧪 drawn headless (CDJ-3000 screen, wgpu) and unit-tested (layout, taps, the second slot, the pair's placement); the pair not yet heard on a real 4-out interface; drawn on the SDL renderer in the arm64 R36 container (720x720, the halves taking the panel under the screen); XDJ screen unchecked | D, R36 |
| Choose the sound card and its period: `--audio-device <part of its name>` (exact match first, else a substring; `--list-audio-devices` prints them with their period ranges), `--audio-period <frames>` clamped to what the device takes. A named interface is what the deck waits for when it is not plugged in yet, and what the stream rebuild re-opens. Without them the host's default device is used, as before | ✅ listed and opened on a desktop (PipeWire, ALSA `hw:` cards); not yet run on the Pi appliance | D, Pi |
| Locked-resident memory (`mlockall(MCL_CURRENT\|MCL_FUTURE)`) so no page in the playback path, the decoded track included, can be paged out — the one glitch real-time priority cannot prevent. Needs the memlock limit in `deploy/pi/rt-audio`; without it the deck says so and plays on. `OPENDECK_MLOCK=0` opts out | ✅ taken where the limit allows; the unlocked fall-back verified on a desktop | D, Pi |
| Boot into the deck at power on (`deploy/pi/autostart/install.sh`): audiodestrukt boot splash, then the deck fullscreen with no desktop (systemd + cage), restarted if it stops, silent until its USB sound interface appears, `--screen` for one display; `--desktop` keeps the desktop | ✅ booted on a Pi 5 (7" panel, UCA202) | Pi |
| `OPENDECK_APPLIANCE=1` (the hardware deck): fullscreen, the panel filled with no bars on the GPU renderer, CDJ keys along the top as on the unit, no mouse pointer | ✅ Pi 5, 7" panel | Pi |
| Fullscreen on a small panel fills it, no letterbox (`OPENDECK_FULLSCREEN=1`, either renderer; Pi 7" touch display 800 × 480); [design/display-fitting.md](design/display-fitting.md) | 🧪 text slightly squeezed, rotary drawn oval, touch untested | Pi |
| CDJ-3000 screen and faceplate (the default screen; MENU → SCREEN switches; the full deck by default on the Mac, Windows, iPad and in the browser, `F` / MENU → DECK VIEW toggles it on the desktop; the browser page has a SHOW / HIDE CONTROLS button, remembered per browser, `?controls=0` / `1` in the URL): playback, BEAT LOOP / BEAT JUMP panels, SOURCE, BROWSE, TAG LIST, UTILITY, SEARCH, phase meter and master badge, STEMS panel | ✅ | D, Pi, iPad, Android tablet |
| iPhone / Android phone: two landscape pages (SCREEN, CONTROLS) | ✅ | iOS, And |
| MENU → ABOUT (the last row, the version as its value): a screen with the version, the support address and every address the deck has on the network; BACK returns to the list | ✅ | All |
| Keyboard control | ✅ | D |
| USB MIDI controllers mapped in `controllers.toml` with LED feedback (DJ2Go preset); `opendeck --midi-learn` maps a controller by pressing its controls (buttons, encoders, 14-bit and Pitch Bend faders) | ✅ | D, Pi (not yet iOS / Android) |
| One controller for several devices: `opendeck-hub` forwards a MIDI controller over UDP to each deck (`[surface.midi] udp`, `like = "dj2go"`) and the decks' LEDs back; the mixer box is Overdeck (`[[midi]] udp`); `dj2go-emu` stands in for the controller | ✅ | D, Pi, handhelds (hub on the machine the controller is plugged into) |
| Traktor Kontrol S2 MK2 as HID (`hid = "s2"`), lamps included; a deck forwards its controller to other decks and the Overdeck mixer (`forward`, or `["auto"]`: every OpenDeck on Link + the AES67 mixer); two-deck controllers split by player number; browse knob picks the deck | ✅ desktop; 🧪 R36 pair (built, not yet played) | Linux (D, Pi, handhelds) |
| PCF8574 I2C button boards | 🧪 built and unit-tested, no board yet | Pi |
| A CDJ-3000 as OpenDeck's control surface and screen (HID over LINK, Control Mode) | 🧪 emulator only | D |
| The CDJ-3000's own panel over its sub-CPU SPI device (`OPENDECK_SUBUCOM`): keys, jog, fader, rotary, LCD touch, LEDs | 🧪 unit-tested, not yet run in the emulator | Linux |
| OpenDeck as cdj3k-emu firmware: emulator UPD, bare 1280×720 CDJ-3000 screen, framebuffer output (`OPENDECK_FBDEV`) | 🧪 the release `.iso` installs (`--provision`) and boots to OpenDeck's screen, 0.3.30+ (earlier releases fail to install, #60); small text clipped (#61) | cdj3k-emu |
| ADK-1000 hardware panel (RP2350 hub) | 📋 PCB routed, not made | — |
| 5" deck enclosure: Pi 5, 5" display, 140 mm jog, 100 mm fader; prints on a 220 mm bed ([hardware/cad/deck5](../hardware/cad/deck5/README.md)) | 🧪 designed and checked in CAD, not printed; switch board not designed | — |
| Ring jog with a fixed centre display: 206 mm ring on V-wheels, round watch LCD (1.28"–2.1") in the hub, roller-driven AS5600; a 5" mini with snap-on 10 mm bearings for fast test prints ([hardware/cad/jogring](../hardware/cad/jogring/README.md)) | 🧪 test rig designed and checked in CAD, not printed; jog touch undecided | — |

## Pro DJ Link

| Feature | Status | Where |
|---|---|---|
| Appears as a player: announce, beats, status (the CDJ-3000's long status with the active loop, the shorter one to older players) | ✅ tested on an XDJ-1000MK2 | All |
| PLAYER No. AUTO: claims a free player number like a CDJ (tries 4, 5, 6, 3, 2, 1), defends it, moves on a collision; or set 1–6 (5–6 need a 6-player network) | 🧪 tested between OpenDecks, not yet real players | All |
| SYNC to the master's tempo and phase, whatever the TEMPO RANGE; the slider is ignored while synced and picked up after, as on a CDJ; a jog nudge while synced is kept as an offset | ✅ beats on Link and by ear (the ALSA queue counted even where PipeWire reports none; MENU → OUTPUT LATENCY for outboard delay); on Wi-Fi timed by the earliest beat packets (carried through a moving master tempo), ⚠️ a slow part of the beacon wait remains (~15-35 ms in the test model), `make link-drift-suite` | All |
| MASTER, handoff both ways | ✅ tested on an XDJ-1000MK2; OpenDeck↔OpenDeck both ways with the pitch followed, a master leaving and a deck coming back (`make link-pair-suite`) | All |
| LINK: browse and load from other players' USB / SD and from rekordbox (dbserver + NFS), with their grids, cues, cue colours, loops and phrases (a CDJ-3000 serves no cues over dbserver, so a player's are read from the stick's ANLZ files over NFS, as a player does; rekordbox's come from its dbserver cue list): every category a CDJ-3000 lists, its BROWSE table with PREVIEW waveforms and covers, the right-hand pane, metadata for tracks whose tags lack it; connecting never blocks the deck | ✅ two CDJ-3000s and the emulator; blue previews checked row by row against the unit; 3-band previews drawn short (#59); rekordbox's cues tested against our own dbserver and a captured CDJ-3000 cue list, not yet a live rekordbox | All |
| Players browsing OpenDeck: ARTIST, ALBUM, TRACK, KEY, PLAYLIST, HISTORY, MATCHING, FILE NAME | ✅ CDJ-3000 (emulator); menu rows are the CDJ-3000's 16-field shape, older players unchecked (#62) | All |
| Takes tempo master by itself when playing with no master on the network (2 s), as a CDJ does; two that took it at once settle on one within a second or so | ✅ unit tests; two OpenDecks pressing PLAY together over a 150 ms link (`make link-pair-suite`); CDJ behaviour seen on the emulator | All |
| WAVEFORM view ("stacked waveform") on our CDJ-3000 screen: the tempo master's waveform, beat grid and loop above ours, fetched from its database; INFO tabs per player; MASTER PLAYER while we are master | ✅ a real CDJ-3000 (fw 6.66, PR #54) and the emulator | All (CDJ-3000 screen) |
| As tempo master, our waveform in other CDJ-3000s' WAVEFORM view ("stacked waveform"): they fetch our waveform, grid and cues on each track we load | ✅ two emulated CDJ-3000s (2026-11-20); real unit untested | All |
| Serve our own music to other decks (metadata, grid, waveforms, art, hot and memory cues: the loaded track's as set on OpenDeck, every other track's as last set on OpenDeck, else from a rekordbox export on the served stick) | ✅ OpenDeck→OpenDeck; a CDJ-3000 lists, browses (ARTIST, ALBUM, TRACK, PLAYLIST, FILE NAME, with PREVIEW, BPM and KEY columns), loads and plays it with its waveforms, shows the hot cues (A–H) and memory cues set on OpenDeck, and its hot cue pads jump to them (emulator, 2026-11-14); a stick's rekordbox cues for any track: end-to-end test over dbserver, not yet on a unit; Deckbench reads OpenDeck's waveform and grid (`make deckbench`); XDJ untested | All |
| The playing track's metadata, grid, waveforms and phrases answer a lookup by the ID our status names, from the moment it loads, wherever the file came from (for other players and Pro DJ Link lighting controllers) | ✅ unit-tested; lighting hardware untested | All |
| CDJ-3000 Absolute Position packets (playhead ms, length, pitch, BPM every 30 ms on 50001, to each device as a CDJ-3000 sends them) for lighting / video / timecode tools | ✅ measured on a test network; untested with the tester's tool | All |
| Works over Wi-Fi or ethernet; survives iOS backgrounding | ✅ | All |
| Sound keeps going when the output changes or dies: headphones in or out, AirPlay or Bluetooth on or off, a USB card pulled and put back, the iOS media server reset, a call ending; the output is rebuilt (on an error, on callbacks stopping for 2 s, or when iOS says the route changed) | ✅ Linux on hardware; 🧪 others unit-tested, not yet tried on a device | All |
| FOLLOW: mirror another player (`--follow N`): load what it loads over LINK, show its playhead, PLAY, pitch, MASTER, SYNC; never plays, sends nothing | 🧪 end-to-end test over loopback; a recorded XDJ-1000MK2 replayed (every beat within 2.5 ms); an emulated CDJ-3000 3.22 on its beats alone: median 2.5 ms, p95 22 ms, no beat slips over six pauses; from its position packets: median 0 ms, p95 7 ms; an emulated XDJ-1000MK2 1.45 (cdj-nxs2-qemu) through pauses and ±2.5 %: every beat run on to within a median of 0.9 ms, p95 2.6 ms. An original CDJ-2000 (pre-nexus) names no beat: track and PLAY only, no playhead. A player with no dbserver that shares its stick over NFS (freedj-esp's CDJ-2000 firmware) loads through the stick's export.pdb by rekordbox ID: unit-tested on our NFS server; end to end against the firmware on its emulator (djlink0): the 10.6 MB track in 2.4 s with the stick's grid, the playhead within ±1.2 ms of its beat packets, pause held within 1.2 ms of the deck's A real XDJ not yet | All |
| DJM mixer channel assignment of player numbers | 📋 | — |
| Read a CDJ-3000's USB over LINK | ✅ emulator: 226 tracks, audio, analysis, KEY's related-key levels | All |

## Platforms and releases

| Feature | Status |
|---|---|
| Linux x86_64 / aarch64, Windows x64, macOS universal app, Android APK, iOS IPA: one `v*` tag publishes all on one GitHub release | ✅ |
| App Store: OpenDeck DJ (iPhone + iPad) | ✅ |
| Raspberry Pi 5 (60 fps, ~0.6 of a core playing) | ✅ |
| Raspberry Pi Zero W (SDL renderer on KMSDRM, WSOLA): 50 fps in the XDJ-1000MK2 layout, 21 in the CDJ-3000 one (BENCHMARKS.md, 2026-11-24) | ✅ |
| R36 handhelds (RK3326, R36S / R36 Ultra): glibc-2.31 aarch64 build, a Ports-menu port (PortMaster optional), SDL on the Mali (GLES2), the pad as the controls (deploy/r36/); `OpenDeck-<v>-r36.zip` on every release (laid out like the card's roms folder: ArkOS, dArkOS, ROCKNIX, EmuELEC), smoke-tested under qemu | 🧪 run on an R36 (720×720, EmuELEC 4.7): two decks, ~58 fps, DJ Link beside an XDJ-1000MK2 over a USB Ethernet adapter; ArkOS images not tried on a device |
| TrimUI handhelds (Brick, Brick Pro, Smart Pro; stock firmware; `OpenDeck-<version>-trimui.zip` in releases, an Apps menu entry): the R36 build with a busybox-sh launcher, key lock on Rubber Band R3 short (0.36 of a core per deck), TrimUI's own SDL for the display, two decks with both waveforms on screen; a 4-output USB interface (MAYA44) gets deck A on 1-2 and deck B on 3-4 through a launcher-written 4-channel dmix (deploy/trimui/) | ✅ Brick (SYNC against an XDJ within 2.3 ms of a constant offset, MAYA44 DVS on both decks); 🧪 Brick Pro, Smart Pro untried |
| Handheld screen (a panel taller than 16:9): the CDJ-3000 screen on top, the other deck below (dual deck's layer behind, or a Link player) drawn by the same waveform renderer as the deck's own, with a header (number, title, time, BPM, pitch) | 🧪 on an R36 with an XDJ-1000MK2 coming in over Link (INCOMING / LOCAL as the cable goes in and out); screenshots on desktop (wgpu and SDL, 720×720 and 640×480) |
| Game controllers (SDL backend): each button is the key that does the same thing (A = CUE, B = PLAY, D-pad, shoulders = BEAT JUMP / memory CALL, SELECT = SHIFT) | ✅ (user-level test; on a real pad untested) |
| Running on a CDJ-3000 itself | 📋 designed, not built |
| VST3 / CLAP plugin: the deck inside a DAW, its audio into the mixer, Pitch automatable; any number of decks per host, each in its own window or drawn into the host's screen (Overdeck's display contract), track saved with the project; Play / Cue / Platter automation for juggling and scratching (docs/design/plugin.md) | 🧪 REAPER 7.60 on Linux: two decks into a crossfader, a juggle + scratch routine; a crash at quit still open. Linux, Windows and universal macOS bundles on every release since 0.3.42; neither of the two new ones has been loaded in a host yet |

## Planned

- Sampler deck: auto one-shots, quantized triggers, cue sequencing ([#24](https://github.com/audiodestrukt/freedj-3000/issues/24)).
- OpenDeck as an engine with players and features as mods (the CDJ-3000 and XDJ-1000MK2 players among them), without mods ever reaching the audio path: proposal in [design/mods.md](design/mods.md).
- The remaining CDJ-3000 screen work: [TODO-cdj-3000.md](TODO-cdj-3000.md).
- Analysis improvements (phrases, mood, downbeats, key): [TODO-analysis.md](TODO-analysis.md).
