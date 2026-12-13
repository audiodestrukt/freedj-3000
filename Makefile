# FreeDJ-3000 — build and run
#
#   make            list targets
#   make run        build release and play the default track
#   make two-deck   run a deck plus a simulated second deck over ProDJ Link
#
# Override the track on any run target:
#   make run TRACK=~/music/something.flac

BIN        := target/release/opendeck
CARGO      := cargo
PKG        := opendeck-app
TRACK      ?= techno.mp3

# Second-deck simulation (ProDJ Link beat sender)
BPM        ?= 130.0
HOST       ?= 127.0.0.1
PORT       ?= 50001

# Virtual CDJ harness (prolink-cpp); see docs/reference/link-test-harness.md
PROLINK    ?= $(HOME)/sandbox/thirdparty/prolink-cpp/build
IFACE      ?= eno1
VCDJ_DEV   ?= 5
VCDJ_NAME  ?= VirtualCDJ

# Manual page range to extract for local visual reference
REF_PDF    := reference/pioneer/CDJ-3000X_manual.pdf
REF_URL    := https://downloads.support.alphatheta.com/manuals/dj-players/CDJ-3000X/CDJ-3000X_DRI1956B_manual.pdf

RUST_LOG   ?= info,wgpu=warn,naga=warn

# iOS / iPad app (macOS host only; see ios/README.md).
#   IOS_SIM     simulator name or UDID   (xcrun simctl list devices)
#   IOS_DEVICE  a real iPad's identifier (xcrun devicectl list devices);
#               defaults to the first connected iPad
#   MULTICAST=1 include the Link multicast entitlement — only once Apple has
#               granted it for the App ID, otherwise signing fails
IOS_CONFIG    ?= Debug
IOS_SIM       ?= iPad Pro 11-inch (M4)
IOS_BUNDLE_ID ?= com.audiodestrukt.opendeck
IOS_DEVICE    ?= $(shell xcrun devicectl list devices 2>/dev/null | grep -i ipad | \
                   grep -oE '[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}' | head -1)
IOS_ENT        = $(if $(MULTICAST),FREEDJ_ENTITLEMENTS=freedj/freedj.entitlements,)
# Only override the track if TRACK actually names a file — otherwise let
# bundle-track.sh do its own look in the repo root (TRACK's default, techno.mp3,
# is gitignored and often absent).
IOS_TRACK      = $(if $(wildcard $(TRACK)),FREEDJ_TRACK="$(abspath $(TRACK))",)
IOS_SIM_APP    = $(call ios_app,iphonesimulator)
IOS_APP        = $(call ios_app,iphoneos)
# Ask xcodebuild where it put the .app rather than hardcoding a DerivedData path.
ios_app        = $(shell cd ios && xcodebuild -project freedj.xcodeproj -scheme freedj \
                   -configuration $(IOS_CONFIG) -sdk $(1) -showBuildSettings 2>/dev/null \
                   | awk '/ BUILT_PRODUCTS_DIR =/{print $$3}')/freedj.app

.DEFAULT_GOAL := help
.PHONY: deckbench link-pair-suite link-drift-suite mini7 help build debug web web-serve tidy relink plugin reaper-demo reaper-mixer reaper-mixer-check reaper-routine ios ios-device ios-sim run chrome dev two-deck link-pair beat virtual-cdj shot shots-appstore check fmt clippy test perf bench-vs-pioneer cad clean reference distclean

## ── Build ──────────────────────────────────────────────────────────────────

build: ## Release build (this is what you want for audio)
	$(CARGO) build --release -p $(PKG)

debug: ## Debug build — faster to compile, audio may glitch
	$(CARGO) build -p $(PKG)

plugin: ## Build OpenDeck as a VST3 / CLAP plugin and install it in ~/.vst3 and ~/.clap
	tools/bundle-plugin.sh

reaper-demo: plugin ## REAPER with OpenDeck on a track playing TRACK, its Pitch automated (REAPER=/opt/REAPER/reaper)
	OPENDECK_TRACK="$$(realpath -m "$(TRACK)")" OPENDECK_AUTOPLAY=1 $(or $(REAPER),/opt/REAPER/reaper) -new $(CURDIR)/tools/reaper/opendeck_demo.lua

REAPER_FX = $(HOME)/.config/REAPER/Effects/OpenDeck
REAPER_BIN = $(or $(REAPER),/opt/REAPER/reaper)

reaper-mixer: plugin ## REAPER: two OpenDeck decks (TRACK_A, TRACK_B) into an automated crossfader
	mkdir -p $(REAPER_FX) && cp tools/reaper/opendeck_xfader.jsfx $(REAPER_FX)/
	OPENDECK_TRACK_A="$$(realpath -m "$(TRACK_A)")" OPENDECK_TRACK_B="$$(realpath -m "$(TRACK_B)")" OPENDECK_AUTOPLAY=1 $(REAPER_BIN) -new $(CURDIR)/tools/reaper/opendeck_mixer.lua

reaper-mixer-check: plugin ## Run reaper-mixer for 60 s and check its meters (needs a display and an audio device)
	mkdir -p $(REAPER_FX) target/tmp && cp tools/reaper/opendeck_xfader.jsfx $(REAPER_FX)/
	@if pgrep -x reaper >/dev/null; then echo "another REAPER is running: close it first (it holds the audio device)"; exit 1; fi
	: > target/tmp/reaper-mixer.log
	@OPENDECK_MIXER_LOG=$(CURDIR)/target/tmp/reaper-mixer.log OPENDECK_QUIT_AFTER=62 \
	OPENDECK_TRACK_A="$$(realpath -m "$(TRACK_A)")" OPENDECK_TRACK_B="$$(realpath -m "$(TRACK_B)")" OPENDECK_AUTOPLAY=1 \
	  timeout 120 $(REAPER_BIN) -new $(CURDIR)/tools/reaper/opendeck_mixer.lua >target/tmp/reaper-mixer.out 2>&1; \
	  st=$$?; echo "REAPER exit status $$st (non-zero: a crash at quit, see target/tmp/reaper-mixer.out)"; \
	  python3 tools/reaper/check_meters.py target/tmp/reaper-mixer.log target/tmp/reaper-mixer.out && [ $$st -eq 0 ]

reaper-routine: plugin ## REAPER: a beat-juggle and scratch routine on two decks of TRACK at BPM, all automation
	mkdir -p $(REAPER_FX) && cp tools/reaper/opendeck_xfader.jsfx $(REAPER_FX)/
	OPENDECK_TRACK="$$(realpath -m "$(TRACK)")" OPENDECK_BPM=$(or $(BPM),130) $(REAPER_BIN) -new $(CURDIR)/tools/reaper/opendeck_routine.lua

# The browser build: its one-thread and threaded builds (crates/web/build.sh
# says what each needs: wasm-pack, rustup's stable and a dated nightly).
web: ## Build the browser version into crates/web/www (then: make web-serve)
	crates/web/build.sh --dev

DEMO ?= amplificate.mp3
web-serve: web ## Serve the browser version at http://127.0.0.1:8765 with DEMO loaded (Chrome / Edge / Safari: needs WebGPU)
	ln -sf $(CURDIR)/$(DEMO) crates/web/www/demo.mp3
	cd crates/web/www && python3 -m http.server 8765 --bind 127.0.0.1

relink: ## Force a relink — fixes "librubberband.so.N: cannot open shared object file"
	@touch crates/timestretch/build.rs crates/app/src/main.rs
	@rm -f $(BIN)
	$(CARGO) build --release -p $(PKG)
	@ldd $(BIN) | grep -E 'rubberband|not found' || true

## ── iOS (macOS host only; see ios/README.md) ───────────────────────────────

ios: ## Build the signed iPad app, bundling TRACK into it
	cd ios && xcodebuild -project freedj.xcodeproj -scheme freedj \
	    -configuration $(IOS_CONFIG) -sdk iphoneos -arch arm64 \
	    -allowProvisioningUpdates $(IOS_TRACK) $(IOS_ENT) build

ios-device: ios ## Install + launch on a connected iPad, streaming its log
	@test -n "$(IOS_DEVICE)" || { echo "no iPad found — connect one over USB-C, or set IOS_DEVICE="; exit 1; }
	xcrun devicectl device install app --device $(IOS_DEVICE) "$(IOS_APP)"
	xcrun devicectl device process launch --console --terminate-existing \
	    --device $(IOS_DEVICE) $(IOS_BUNDLE_ID)

ios-sim: ## Build + run the iPad app in IOS_SIM (see: xcrun simctl list devices)
	cd ios && xcodebuild -project freedj.xcodeproj -scheme freedj \
	    -configuration $(IOS_CONFIG) -sdk iphonesimulator -arch arm64 \
	    CODE_SIGNING_ALLOWED=NO build
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK) — set TRACK=path/to/file.mp3"; exit 1; }
	@cp "$(TRACK)" "$(IOS_SIM_APP)/$(notdir $(TRACK))"
	xcrun simctl bootstatus "$(IOS_SIM)" -b
	xcrun simctl install "$(IOS_SIM)" "$(IOS_SIM_APP)"
	xcrun simctl launch --console-pty "$(IOS_SIM)" $(IOS_BUNDLE_ID)

## ── Run ────────────────────────────────────────────────────────────────────

run: build ## Play TRACK (default: techno.mp3)
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK)"; echo "usage: make run TRACK=path/to/file.mp3"; exit 1; }
	RUST_LOG=$(RUST_LOG) ./$(BIN) "$(TRACK)"

chrome: build ## Play TRACK with the full deck faceplate (jog, fader, buttons)
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK)"; echo "usage: make chrome TRACK=path/to/file.mp3"; exit 1; }
	RUST_LOG=$(RUST_LOG) ./$(BIN) "$(TRACK)" --faceplate

portrait: build ## Local iPad 13" portrait chrome dev loop (TRACK optional, empty deck if none)
	RUST_LOG=$(RUST_LOG) ./$(BIN) $(if $(wildcard $(TRACK)),"$(TRACK)",) --portrait

dev: debug ## Play TRACK with debug logging (verbose: MIDI + ProDJ packets)
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK)"; exit 1; }
	RUST_LOG=debug,wgpu=warn,naga=warn ./target/debug/opendeck "$(TRACK)"

## ── Two-deck testing ───────────────────────────────────────────────────────

two-deck: build ## Run a deck + a simulated CDJ sending beats at BPM
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK)"; exit 1; }
	@echo "Deck A: $(TRACK)"
	@echo "Deck B: simulated CDJ at $(BPM) BPM -> $(HOST):$(PORT)"
	@echo "Match deck A's pitch to $(BPM) and watch the cyan strip lock."
	@python3 tools/send_beat.py $(BPM) $(HOST) $(PORT) & \
	  SENDER=$$!; \
	  trap "kill $$SENDER 2>/dev/null" EXIT INT TERM; \
	  RUST_LOG=$(RUST_LOG) ./$(BIN) "$(TRACK)"

link-pair: build ## Two freedj instances (players 1 and 2) linked to each other — TRACK, TRACK2
	@test -f "$(TRACK)" || { echo "no such track: $(TRACK)"; exit 1; }
	@T2="$(TRACK2)"; test -n "$$T2" || T2="$(TRACK)"; \
	 echo "player 1: $(TRACK)"; echo "player 2: $$T2"; \
	 RUST_LOG=$(RUST_LOG) ./$(BIN) "$(TRACK)" --player 1 --deck A & P1=$$!; \
	 trap "kill $$P1 2>/dev/null" EXIT INT TERM; \
	 sleep 1; RUST_LOG=$(RUST_LOG) ./$(BIN) "$$T2" --player 2 --deck B

beat: ## Send ProDJ Link beat packets only (no deck) — BPM=130.0
	python3 tools/send_beat.py $(BPM) $(HOST) $(PORT)

virtual-cdj: ## Run prolink-cpp's virtual CDJ on IFACE (announce+beat+status) — BPM, VCDJ_DEV
	@test -x $(PROLINK)/prolink_virtual_cdj || { echo "prolink_virtual_cdj not built in $(PROLINK) — see docs/reference/link-test-harness.md"; exit 1; }
	@IP=$$(ip -4 -o addr show $(IFACE) | awk '{print $$4}' | cut -d/ -f1); \
	 BC=$$(ip -4 -o addr show $(IFACE) | awk '{print $$6}'); \
	 test -n "$$IP" || { echo "no IPv4 on $(IFACE) — set IFACE=..."; exit 1; }; \
	 echo "virtual CDJ: device $(VCDJ_DEV) '$(VCDJ_NAME)' @ $(BPM) BPM on $$IP (bcast $$BC)"; \
	 sleep 100000 | $(PROLINK)/prolink_virtual_cdj $$IP $$BC 02:fd:00:00:00:0$(VCDJ_DEV) $(VCDJ_DEV) $(VCDJ_NAME) $(BPM)

## ── Screenshots ────────────────────────────────────────────────────────────

SHOT ?= docs/screenshots/playback.png

shot: build ## Capture the playback screen to SHOT (default docs/screenshots/playback.png)
	@mkdir -p $(dir $(SHOT))
	OPENDECK_SCREENSHOT=$(SHOT) RUST_LOG=opendeck=info,wgpu=off,naga=off,egui=off ./$(BIN) "$(TRACK)" 2>&1 | grep -E "captured|error" || true

shot-portrait: build ## Capture the iPad portrait chrome to SHOT (TRACK optional)
	@mkdir -p $(dir $(SHOT))
	OPENDECK_PORTRAIT=1 OPENDECK_SCREENSHOT=$(SHOT) RUST_LOG=opendeck=info,wgpu=off,naga=off,egui=off ./$(BIN) $(if $(wildcard $(TRACK)),"$(TRACK)",) 2>&1 | grep -E "captured|error" || true

MUSIC ?= $(dir $(TRACK))
shots-appstore: build ## App Store screenshots (iPad 13", 2064x2752) from MUSIC folder + TRACK
	TRACK="$(TRACK)" ios/appstore/capture.sh "$(MUSIC)" ios/appstore/screenshots/ipad-13

shots-appstore-iphone: build ## App Store screenshots (iPhone 6.9", 2868x1320 landscape) from MUSIC folder + TRACK
	DEVICE=iphone TRACK="$(TRACK)" ios/appstore/capture.sh "$(MUSIC)" ios/appstore/screenshots/iphone-6.9

## ── Quality ────────────────────────────────────────────────────────────────

test-shift-grid: debug ## End-to-end SYNC/SHIFT GRID test against cdj3k-emu on the djlink0 bridge (skips without the rig)
	python3 tools/test_shift_grid.py

deckbench: ## Pro DJ Link suite on Deckbench (loopback): SYNC, track info, waveform, MASTER, loop beats
	$(CARGO) build --release -p opendeck-app
	python3 tools/deckbench/suite.py

link-pair-suite: ## Two OpenDecks on Link with each other (loopback): AUTO master clash, handoff, a master leaving and coming back
	$(CARGO) build --release -p opendeck-app
	python3 tools/deckbench/pair.py

link-drift-suite: ## SYNC over minutes: a synced OpenDeck's Link beats AND its audio against a CDJ master (desktop, R36 settings, Bungee)
	$(CARGO) build --release -p opendeck-app
	python3 tools/deckbench/drift.py

check: ## Type-check the whole workspace
	$(CARGO) check --workspace

fmt: ## Format
	$(CARGO) fmt --all

clippy: ## Lint
	$(CARGO) clippy --workspace -- -D warnings

test: ## Run tests
	$(CARGO) test --workspace

perf: ## Run the DSP real-time-factor guard, printing the measured RTF
	$(CARGO) test --release -p opendeck-timestretch perf -- --nocapture

bench-vs-pioneer: build ## Measure OpenDeck against stock Pioneer figures; rewrites docs/benchmarks-vs-pioneer.md + the README table (PROBES=grid,downbeat,load,drift)
	python3 tools/bench/vs_pioneer.py --write $(if $(PROBES),--probes $(PROBES),) $(if $(TRACK),--track $(TRACK),)
	python3 tools/bench/test_vs_pioneer.py

cad: ## Build the hardware CAD parts to STL (hardware/cad/build/)
	python3 hardware/cad/jog_wheel.py

deck5: ## Check the 5" deck's parts (watertight, bed fit, no clashes) and export print/ STLs
	cd hardware/cad/deck5 && python3 make_print.py

deck7: ## Check the full-size deck's parts (XDJ-1000 size, 206 mm jog, 7" display; 256 mm bed) and export print/ STLs
	cd hardware/cad/deck7 && python3 make_print.py

mini7: ## Check the mini flagship deck (5" ring jog, 7" display, CDJ-style shell; 256 mm bed) and export print/ STLs
	cd hardware/cad/mini7 && python3 make_print.py

jogring: ## Check the ring-jog test rig (206 mm versions + the 5" mini) and export print/ STLs
	cd hardware/cad/jogring && python3 rig.py

## ── Reference material ─────────────────────────────────────────────────────

reference: ## Download the CDJ-3000X manual and extract screen pages (local only)
	./tools/fetch-reference.sh

## ── Housekeeping ───────────────────────────────────────────────────────────

tidy: ## Clean target/ if it has grown past TIDY_LIMIT_GB (default 25); cargo never prunes it
	tools/tidy-target.sh

clean: ## Remove build artifacts
	$(CARGO) clean

distclean: clean ## Also remove downloaded reference material
	rm -rf reference/pioneer

help: ## Show this help
	@echo "FreeDJ-3000"
	@echo ""
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) \
	  | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'
	@echo ""
	@echo "Variables:  TRACK=$(TRACK)  BPM=$(BPM)  PORT=$(PORT)"
