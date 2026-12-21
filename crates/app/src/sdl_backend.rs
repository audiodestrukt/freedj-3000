//! SDL2 render backend (cargo feature `renderer-sdl`, `OPENDECK_RENDERER=sdl`).
//!
//! For boards wgpu cannot drive: the VideoCore IV (OpenGL ES 2.0 only) in the
//! Pi Zero / Zero 2 W / Pi 3, a CDJ-3000's fbdev rootfs, and bare KMSDRM with
//! no compositor.  SDL's 2D renderer runs on GLES2, software, KMSDRM, X11 and
//! Wayland alike, and `SDL_RenderGeometry` (SDL ≥ 2.0.18) draws exactly what
//! egui emits: textured, vertex-coloured triangle lists.
//!
//! Three parts:
//! - `run`: the event loop.  SDL owns the window and events; keys go through
//!   the same `DeckApp::key_input` as winit's, pointer and touch become egui
//!   events, and `DeckApp::render_frame` runs once per loop, paced by vsync
//!   (`present_vsync`) or a timer.
//! - `SdlHost`: the `Host` side — size, scale, egui `RawInput`.
//! - `SdlRenderer`: the `Renderer` side — the waveform rects rasterised on the
//!   CPU (`waveform_cpu`) into streaming textures, egui meshes through
//!   `render_geometry` with the font atlas and chrome sprites as SDL textures.
//!
//! Colour: egui's vertex colours and textures are premultiplied and, on the
//! wgpu path, blended in linear light against an sRGB surface.  SDL blends in
//! the framebuffer's own (gamma) space with straight alpha, so both are
//! un-premultiplied here and `BlendMode::Blend` does the rest — the same
//! arithmetic, differing only where the gamma-vs-linear blend of an anti-
//! aliased edge or a translucent fill lands a level or two apart.

use crate::renderer::{display_gain, ColorMode, Renderer, Viewports, WaveformParams};
use crate::snapshot::DeckSnapshot;
use crate::waveform_cpu::{self, Kind, Lut, OverviewKey, PxRect, WaveCache, WaveUpdate};
use crate::Host;
use anyhow::{anyhow, Context, Result};
use opendeck_analysis::WaveformCache;
use opendeck_analysis::waveform::WaveformColumn;
use sdl2::event::{Event as SdlEvent, WindowEvent};
use sdl2::keyboard::Scancode;
use sdl2::pixels::{Color, PixelFormatEnum};
use sdl2::rect::{FPoint, Rect};
use sdl2::render::{BlendMode, Canvas, RenderTarget, ScaleMode, Texture, TextureCreator, Vertex, VertexIndices};
use sdl2::surface::Surface;
use sdl2::video::{Window, WindowContext};
use std::collections::HashMap;
use opendeck_types::time::Instant;
use std::time::Duration;
use winit::keyboard::KeyCode;

// ── Event loop ────────────────────────────────────────────────────────────────

/// Run the deck under SDL until the window closes, Q/Esc, or a capture exits.
/// `layers` is one deck, or a dual deck's two (the screen goes to the front
/// one; TAB or the pad's flip button moves it).
pub fn run(layers: &mut dyn crate::Layers) -> Result<()> {
    let dual = layers.is_dual();
    let app = layers.front();
    // KMSDRM / software hints are the user's call through SDL's own env
    // (SDL_VIDEODRIVER, SDL_RENDER_DRIVER); nothing is forced here.
    let sdl   = sdl2::init().map_err(|e| anyhow!("SDL init: {e}"))?;
    let video = sdl.video().map_err(|e| anyhow!("SDL video: {e}"))?;
    let (win_w, win_h) = app.initial_window_size();
    let mut wb = video.window("freedj-3000", win_w, win_h);
    wb.position_centered().allow_highdpi();
    // OPENDECK_FULLSCREEN=1: the appliance case.  A true fullscreen window
    // makes SDL pick the display mode closest to the design size (a 1024x600
    // panel gets its own mode; a 1080p monitor gets 1024x768).
    if crate::fullscreen() { wb.fullscreen(); }
    let window = wb.build().context("SDL window")?;

    // Vsync paces the loop: present() blocks until the flip, so one frame per
    // refresh with no timer.  OPENDECK_PRESENT=immediate turns it off (then
    // the FRAME_INTERVAL timer below paces instead), as on the wgpu path.
    let vsync = !matches!(std::env::var("OPENDECK_PRESENT").ok().as_deref(), Some("immediate"));
    let fullscreen = crate::fullscreen();
    let mut cb = window.into_canvas();
    if vsync { cb = cb.present_vsync(); }
    let mut canvas = cb.build().context("SDL renderer")?;
    // Fullscreen on a panel no taller than the design (the 800x480 7"
    // touch display under the CDJ-3000 layout): fill it, no letterbox.  The
    // deck is laid out at the panel's height with the design's shape and
    // squeezed sideways to the panel's width as it is drawn (`Fill`), so
    // text and lines are drawn at the panel's own pixels, not shrunk.
    // Only for a panel near the design's shape: a squeeze to 56 % (a square
    // handheld panel under the 16:9 screen) is no longer the same screen.
    let (out_w, out_h) = canvas.output_size().unwrap_or((0, 0));
    let near_shape = out_h > 0 && out_w as f32 / out_h as f32 >= 0.85 * win_w as f32 / win_h as f32;
    let fill = fullscreen && out_h > 0 && out_h <= win_h && near_shape;
    // A panel no bigger than the design but a different shape (the 720x720
    // and 640x480 handhelds): lay out at the panel's own pixels; the bare
    // CDJ-3000 screen then takes the top at the panel's width
    // (cdj3000::handheld_split) and the space below gets readouts.
    let native = fullscreen && !fill && out_w <= win_w && out_h <= win_h;
    // Fullscreen on a bigger display: keep rendering at the design size and
    // let the GPU scale it, letterboxed — a 1080p HDMI monitor costs the
    // same CPU as the 7" panel.  SDL maps pointer and touch into logical
    // units too.
    if native {
        log::info!("fullscreen: {out_w}x{out_h} output, laid out at its own pixels");
    } else if fullscreen && !fill {
        let (ow, oh) = canvas.output_size().unwrap_or((0, 0));
        // Integer scale where the mode allows it (1:1 on the closest mode),
        // linear only when the output is not a multiple of the design size.
        let integer = ow % win_w == 0 && (ow / win_w) * win_h <= oh;
        sdl2::hint::set("SDL_RENDER_SCALE_QUALITY", if integer { "nearest" } else { "linear" });
        canvas.set_logical_size(win_w, win_h).map_err(|e| anyhow!("SDL logical size: {e}"))?;
        log::info!("fullscreen: {ow}x{oh} output, rendering at {win_w}x{win_h} logical ({} scale, letterboxed)",
                   if integer { format!("{}x integer", ow / win_w) } else { "linear".into() });
    }
    let info = canvas.info();
    log::info!("SDL renderer: {} (video driver {}), vsync {}", info.name, video.current_video_driver(), vsync);
    log::info!("present mode: {}", if vsync { "vsync" } else { "immediate (timer-paced)" });

    if let Ok(mode) = video.current_display_mode(0) {
        if mode.refresh_rate > 0 {
            app.refresh_interval = Duration::from_secs_f64(1.0 / mode.refresh_rate as f64);
            log::info!("display refresh {} Hz → {:.3} ms per frame", mode.refresh_rate, app.refresh_interval.as_secs_f64() * 1000.0);
        }
    }

    let mut renderer = SdlRenderer::new(canvas, &app.waveform)?;
    if fill {
        renderer.fill = Some(Fill { aspect: win_w as f32 / win_h as f32, xs: 1.0, out_w: 0 });
        renderer.resize(0, 0);
        let f = renderer.fill.unwrap();
        log::info!("fullscreen: {}x{} output, laid out at {}x{} and squeezed x{:.3} to fill it",
                   f.out_w, renderer.size.1, renderer.size.0, renderer.size.1, f.xs);
    }
    let (pw, ph) = renderer.size;
    let (_lw, lh) = renderer.canvas.window().size();
    // Points per pixel from the heights: a filled panel is wider in layout
    // pixels than the window is in points.
    let ppp = if lh > 0 { ph as f32 / lh as f32 } else { 1.0 };
    let xs = renderer.fill.map_or(1.0, |f| f.xs);
    crate::renderer::set_squeeze_x(xs);
    log::info!("window {}x{} px, scale {:.2}", pw, ph, ppp);
    // A handheld's buttons (gamepad.rs).  SDL opens each pad as it
    // appears (ControllerDeviceAdded fires for those present at start too)
    // and knows its layout from its database, extended by
    // SDL_GAMECONTROLLERCONFIG (PortMaster sets it per device).
    let pads = sdl.game_controller().map_err(|e| log::warn!("SDL game controllers: {e}")).ok();
    let mut open_pads: Vec<sdl2::controller::GameController> = Vec::new();
    // L2 / R2 are analogue triggers to SDL: a press is crossing half way.
    let mut triggers = [false; 2];
    let pump = sdl.event_pump().map_err(|e| anyhow!("SDL event pump: {e}"))?;

    // On a one-core board the render loop and the audio threads share the
    // CPU; a frame here is tens of milliseconds of work, and the audio ring
    // starves when it waits behind one.  Lowering this thread's priority
    // (raising its nice value needs no privilege) lets audio-proc and the
    // device callback pre-empt rendering.  OPENDECK_RENDER_NICE overrides
    // (0 = leave it alone).
    #[cfg(target_os = "linux")]
    {
        let nice: i32 = std::env::var("OPENDECK_RENDER_NICE").ok().and_then(|v| v.parse().ok()).unwrap_or(10);
        if nice != 0 {
            let tid = unsafe { libc::syscall(libc::SYS_gettid) } as libc::id_t;
            if unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, nice) } == 0 {
                log::info!("render thread nice {nice}");
            }
        }
    }
    // OPENDECK_MAX_FPS caps the loop below the display rate — on a slow board
    // a frame budget the CPU can meet beats chasing vsync and missing it.
    let max_fps: Option<f32> = std::env::var("OPENDECK_MAX_FPS").ok().and_then(|v| v.parse().ok()).filter(|f: &f32| *f > 0.0);
    if let Some(f) = max_fps { log::info!("frame rate capped at {f} fps"); }
    app.host     = Some(Host::Sdl(SdlHost { pump, events: Vec::new(), modifiers: egui::Modifiers::default(),
                                            size_px: (pw, ph), ppp, xs, start: Instant::now(), focused: true }));
    app.renderer = Some(Box::new(renderer));
    app.apply_wave_color();

    // Keys SDL doesn't report (OPENDECK_EVDEV_KEYS: the Brick's green buttons).
    let evdev_keys = crate::evdev_keys::start();
    loop {
        // The layer behind: its queue, loads and DVS; a flip it asked for.
        layers.between_frames();
        let mut quit = false;
        let mut resized = false;
        // ── Events ───────────────────────────────────────────────────────
        let pending: Vec<SdlEvent> = match layers.front().host.as_mut() {
            Some(Host::Sdl(h)) => h.pump.poll_iter().collect(),
            _ => Vec::new(),
        };
        for ev in pending {
            // A flip moves the screen at once, mid-batch: the keys after
            // it are the new front layer's.  (A slow frame, a flip's own
            // above all, gathers several presses into one batch; those after
            // the flip went to the layer now behind, which never reads
            // them, and so were lost.)
            // TAB / Shift+TAB / F1-F4 (see `flip_key`).
            if dual {
                if let SdlEvent::KeyDown { scancode: Some(sc), keymod, repeat: false, .. } = &ev {
                    let shift = keymod.intersects(sdl2::keyboard::Mod::LSHIFTMOD | sdl2::keyboard::Mod::RSHIFTMOD);
                    let code = match sc { Scancode::F1 => Some(KeyCode::F1), Scancode::F2 => Some(KeyCode::F2),
                                          Scancode::F3 => Some(KeyCode::F3), Scancode::F4 => Some(KeyCode::F4), s => keycode(*s) };
                    if let Some(f) = code.and_then(|c| crate::flip_key(c, shift)) {
                        layers.flip_by(f);
                        continue;
                    }
                }
            }
            let app = layers.front();
            match &ev {
                SdlEvent::Quit { .. } => quit = true,
                SdlEvent::KeyDown { scancode: Some(sc), repeat, .. } => {
                    if let Some(code) = keycode(*sc) { if app.key_input(code, true, *repeat) { quit = true; } }
                }
                SdlEvent::KeyUp { scancode: Some(sc), .. } => {
                    if let Some(code) = keycode(*sc) { if app.key_input(code, false, false) { quit = true; } }
                }
                SdlEvent::Window { win_event: WindowEvent::SizeChanged(..) | WindowEvent::Resized(..), .. } => resized = true,
                SdlEvent::ControllerDeviceAdded { which, .. } => {
                    if let Some(gc) = pads.as_ref().and_then(|p| p.open(*which).map_err(|e| log::warn!("pad {which}: {e}")).ok()) {
                        log::info!("pad: {}", gc.name());
                        open_pads.push(gc);
                    }
                }
                // SDL's y is down-positive: up is zoom in.
                SdlEvent::ControllerAxisMotion { axis: sdl2::controller::Axis::RightY, value, .. } => {
                    app.pad_zoom_axis(-(*value as f32) / i16::MAX as f32);
                }
                SdlEvent::ControllerAxisMotion { axis: sdl2::controller::Axis::LeftX, value, .. } => {
                    app.pad_axis(*value as f32 / i16::MAX as f32);
                }
                SdlEvent::ControllerAxisMotion { axis: axis @ (sdl2::controller::Axis::TriggerLeft | sdl2::controller::Axis::TriggerRight), value, .. } => {
                    let (i, b) = if *axis == sdl2::controller::Axis::TriggerLeft { (0, crate::gamepad::Button::L2) } else { (1, crate::gamepad::Button::R2) };
                    let down = *value > i16::MAX / 2;
                    if down != triggers[i] {
                        triggers[i] = down;
                        if app.pad_input(b, down) { quit = true; }
                    }
                }
                SdlEvent::ControllerDeviceRemoved { which, .. } => open_pads.retain(|g| g.instance_id() != *which),
                SdlEvent::ControllerButtonDown { button, .. } | SdlEvent::ControllerButtonUp { button, .. } => {
                    let pressed = matches!(ev, SdlEvent::ControllerButtonDown { .. });
                    if let Some(b) = pad_button(*button) { if app.pad_input(b, pressed) { quit = true; } }
                }
                _ => {}
            }
            if let Some(Host::Sdl(h)) = app.host.as_mut() { h.translate(&ev); }
            // The pad's flip button, at once too.
            layers.flip_if_asked();
        }
        if let Some(rx) = &evdev_keys {
            for ev in rx.try_iter() {
                let app = layers.front();
                app.events.push(crate::Event::Deck(ev));
                app.request_redraw();
            }
        }
        if resized {
            // The canvas is the truth for the pixel size; the host caches it.
            let app = layers.front();
            let px = app.renderer.as_mut().map(|r| { r.resize(0, 0); r.surface_size() });
            if let (Some(px), Some(Host::Sdl(h))) = (px, app.host.as_mut()) {
                if px.0 > 0 && px.1 > 0 { h.size_px = px; }
            }
        }
        if quit { break; }

        // ── Frame ────────────────────────────────────────────────────────
        layers.before_frame();
        let app = layers.front();
        app.render_frame();
        if app.exit_after_capture { break; }

        // ── Pacing ───────────────────────────────────────────────────────
        // Idle (nothing moving): sleep to the idle rate.  Otherwise vsync in
        // present() already paced us; without vsync, hold the frame interval.
        let period = match (app.full_rate, app.idle_fps) {
            (false, Some(fps)) => Some(Duration::from_secs_f32(1.0 / fps)),
            _ if max_fps.is_some() => max_fps.map(|f| Duration::from_secs_f32(1.0 / f)),
            _ if !vsync        => Some(app.refresh_interval),
            _                  => None,
        };
        // A layer behind has no window to wake the loop for it: never
        // sleep past its tick.
        let period = match (period, dual) {
            (Some(p), true) => Some(p.min(Duration::from_millis(50))),
            (p, _) => p,
        };
        if let Some(period) = period {
            let due = app.last_render + period;
            let now = Instant::now();
            if due > now { std::thread::sleep(due - now); }
        }
    }
    Ok(())
}

/// SDL's standard pad buttons as gamepad.rs names them.
fn pad_button(b: sdl2::controller::Button) -> Option<crate::gamepad::Button> {
    use crate::gamepad::Button as P;
    use sdl2::controller::Button as S;
    Some(match b {
        S::A => P::A, S::B => P::B, S::X => P::X, S::Y => P::Y,
        S::DPadUp => P::Up, S::DPadDown => P::Down, S::DPadLeft => P::Left, S::DPadRight => P::Right,
        S::LeftShoulder => P::L1, S::RightShoulder => P::R1,
        S::LeftStick => P::L3, S::RightStick => P::R3,
        S::Back => P::Select, S::Start => P::Start, S::Guide => P::Guide,
        _ => return None,
    })
}

/// This thread's CPU time, to tell work from waiting in the instrument.
#[cfg(target_os = "linux")]
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}
#[cfg(not(target_os = "linux"))]
fn thread_cpu_ns() -> u64 { 0 }

/// SDL scancode → winit physical key, for the keys the deck binds.  Only the
/// shortcut set is mapped; anything else is ignored, as it is on winit.
fn keycode(sc: Scancode) -> Option<KeyCode> {
    use Scancode as S;
    Some(match sc {
        S::Return => KeyCode::Enter,   S::KpEnter => KeyCode::NumpadEnter,
        S::Space => KeyCode::Space,    S::Tab => KeyCode::Tab,
        S::Backspace => KeyCode::Backspace, S::Escape => KeyCode::Escape, S::Delete => KeyCode::Delete,
        S::Up => KeyCode::ArrowUp,     S::Down => KeyCode::ArrowDown,
        S::Left => KeyCode::ArrowLeft, S::Right => KeyCode::ArrowRight,
        S::Equals => KeyCode::Equal,   S::KpPlus => KeyCode::NumpadAdd,
        S::Minus => KeyCode::Minus,    S::KpMinus => KeyCode::NumpadSubtract,
        S::Num0 => KeyCode::Digit0,    S::Kp0 => KeyCode::Numpad0,
        S::LeftBracket => KeyCode::BracketLeft, S::RightBracket => KeyCode::BracketRight,
        S::Comma => KeyCode::Comma,    S::Period => KeyCode::Period,
        S::Slash => KeyCode::Slash,
        S::LShift => KeyCode::ShiftLeft, S::RShift => KeyCode::ShiftRight,
        S::A => KeyCode::KeyA, S::B => KeyCode::KeyB, S::C => KeyCode::KeyC, S::D => KeyCode::KeyD,
        S::E => KeyCode::KeyE, S::F => KeyCode::KeyF, S::G => KeyCode::KeyG, S::H => KeyCode::KeyH,
        S::I => KeyCode::KeyI, S::J => KeyCode::KeyJ, S::K => KeyCode::KeyK, S::L => KeyCode::KeyL,
        S::M => KeyCode::KeyM, S::N => KeyCode::KeyN, S::O => KeyCode::KeyO, S::P => KeyCode::KeyP,
        S::Q => KeyCode::KeyQ, S::R => KeyCode::KeyR, S::S => KeyCode::KeyS, S::T => KeyCode::KeyT,
        S::U => KeyCode::KeyU, S::V => KeyCode::KeyV, S::W => KeyCode::KeyW, S::X => KeyCode::KeyX,
        S::Y => KeyCode::KeyY, S::Z => KeyCode::KeyZ,
        S::Num1 => KeyCode::Digit1, S::Num2 => KeyCode::Digit2, S::Num3 => KeyCode::Digit3,
        S::Num4 => KeyCode::Digit4, S::Num5 => KeyCode::Digit5, S::Num6 => KeyCode::Digit6,
        S::Num7 => KeyCode::Digit7, S::Num8 => KeyCode::Digit8, S::Num9 => KeyCode::Digit9,
        _ => return None,
    })
}

// ── Host ──────────────────────────────────────────────────────────────────────

/// The window/input side: an SDL event pump and the egui events translated
/// from it since the last frame.
pub struct SdlHost {
    pump:      sdl2::EventPump,
    events:    Vec<egui::Event>,
    modifiers: egui::Modifiers,
    size_px:   (u32, u32),
    ppp:       f32,
    /// Output pixels per layout pixel across (`Fill`; 1 otherwise).
    xs:        f32,
    start:     Instant,
    focused:   bool,
}

impl SdlHost {
    pub fn scale_factor(&self) -> f32 { self.ppp }
    pub fn size_px(&self) -> (u32, u32) { self.size_px }

    pub fn take_egui_input(&mut self) -> egui::RawInput {
        let (w, h) = self.size_px;
        let mut raw = egui::RawInput {
            time: Some(self.start.elapsed().as_secs_f64()),
            screen_rect: (w > 0 && h > 0).then(|| egui::Rect::from_min_size(
                egui::Pos2::ZERO, egui::Vec2::new(w as f32 / self.ppp, h as f32 / self.ppp))),
            modifiers: self.modifiers,
            events: std::mem::take(&mut self.events),
            focused: self.focused,
            ..Default::default()
        };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.ppp);
        raw
    }

    /// Logical (point) coordinates: SDL reports mouse positions in window
    /// units, which with allow_highdpi are points, and touch as 0..1 of the
    /// window — both what egui wants once scaled by the window's point size.
    fn translate(&mut self, ev: &SdlEvent) {
        let (w, h) = self.size_px;
        let (pw, ph) = (w as f32 / self.ppp, h as f32 / self.ppp);
        match ev {
            SdlEvent::MouseMotion { x, y, .. } => self.events.push(egui::Event::PointerMoved(egui::pos2(*x as f32 / self.xs, *y as f32))),
            SdlEvent::MouseButtonDown { x, y, mouse_btn, .. } | SdlEvent::MouseButtonUp { x, y, mouse_btn, .. } => {
                let pressed = matches!(ev, SdlEvent::MouseButtonDown { .. });
                let button = match mouse_btn {
                    sdl2::mouse::MouseButton::Left   => egui::PointerButton::Primary,
                    sdl2::mouse::MouseButton::Right  => egui::PointerButton::Secondary,
                    sdl2::mouse::MouseButton::Middle => egui::PointerButton::Middle,
                    _ => return,
                };
                self.events.push(egui::Event::PointerButton { pos: egui::pos2(*x as f32 / self.xs, *y as f32), button, pressed, modifiers: self.modifiers });
            }
            SdlEvent::MouseWheel { precise_x, precise_y, .. } => {
                self.events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Line, delta: egui::vec2(*precise_x, *precise_y), modifiers: self.modifiers });
            }
            SdlEvent::FingerDown { touch_id, finger_id, x, y, pressure, .. }
            | SdlEvent::FingerUp { touch_id, finger_id, x, y, pressure, .. }
            | SdlEvent::FingerMotion { touch_id, finger_id, x, y, pressure, .. } => {
                let phase = match ev {
                    SdlEvent::FingerDown { .. }   => egui::TouchPhase::Start,
                    SdlEvent::FingerMotion { .. } => egui::TouchPhase::Move,
                    _                             => egui::TouchPhase::End,
                };
                // SDL also synthesises mouse events from the first finger (its
                // default), which is the pointer egui clicks with — the same
                // pairing egui-winit produces.
                self.events.push(egui::Event::Touch {
                    device_id: egui::TouchDeviceId(*touch_id as u64),
                    id: egui::TouchId(*finger_id as u64),
                    phase,
                    pos: egui::pos2(x * pw, y * ph),
                    force: Some(*pressure),
                });
            }
            SdlEvent::KeyDown { keymod, .. } | SdlEvent::KeyUp { keymod, .. } => {
                use sdl2::keyboard::Mod;
                self.modifiers = egui::Modifiers {
                    alt:     keymod.intersects(Mod::LALTMOD | Mod::RALTMOD),
                    ctrl:    keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD),
                    shift:   keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
                    mac_cmd: false,
                    command: keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD),
                };
            }
            SdlEvent::Window { win_event, .. } => match win_event {
                WindowEvent::Leave => self.events.push(egui::Event::PointerGone),
                WindowEvent::FocusGained => { self.focused = true;  self.events.push(egui::Event::WindowFocused(true)); }
                WindowEvent::FocusLost   => { self.focused = false; self.events.push(egui::Event::WindowFocused(false)); }
                _ => {}
            },
            _ => {}
        }
    }
}

// ── Renderer ──────────────────────────────────────────────────────────────────

/// The other deck's columns (as `SdlRenderer::cols` lays them out) and its
/// textures.
struct SdlPeer {
    cols:     Vec<u32>,
    num_cols: u32,
    amp_gain: f32,
    rb:       bool,
    wave_tex: Option<(Texture, u32, u32)>,
    over_tex: Option<(Texture, u32, u32)>,
    pix:      Vec<u32>,
    over_pix: Vec<u32>,
    /// What the overview texture shows (the params it was drawn with) and
    /// when: unchanged = no re-raster, a moving one at most `PEER_OVERVIEW_HZ`.
    over_drawn: Option<(WaveformParams, Instant)>,
    /// The waveform scrolls by whole pixels through the same cache as this
    /// deck's own (`draw_wave_cached`): only the columns that entered are
    /// drawn, and the picture keeps its shape.  Re-rasterised at a
    /// fractional playhead each frame, its peaks were binned differently
    /// every time and shimmered as it moved ("waving", R36, 2026-12-07).
    cache:      waveform_cpu::WaveCache,
}

/// The other deck's overview is redrawn at most this often while it moves:
/// its needle crosses a pixel every second or so.
const PEER_OVERVIEW_HZ: f32 = 10.0;

/// A window's canvas (`T = Window`), or a memory surface's: SDL's software
/// renderer with no display at all, for a deck drawing into a plugin host's
/// screen where no GPU path works (`SdlRenderer::offscreen`).
pub struct SdlRenderer<T: RenderTarget = Window> {
    canvas:   Canvas<T>,
    tc:       TextureCreator<T::Context>,
    /// Off-screen: each finished frame goes here (RGBA, packed rows).
    sink:     Option<crate::renderer::FrameSink>,
    /// Output size in pixels.
    size:     (u32, u32),
    /// egui textures (font atlas, chrome sprites) by id, with their size.
    textures: HashMap<egui::TextureId, (Texture, [usize; 2])>,
    /// Scratch for a mesh's vertices, reused across draws.
    verts:    Vec<Vertex>,

    // Waveform
    cols:       Vec<u32>,
    /// The stem mix the enlarged waveform draws instead of `cols` (`set_detail`).
    detail:     Option<Vec<u32>>,
    num_cols:   u32,
    /// The track's rekordbox RGB entries (`set_rgb`), laid on the column
    /// grid after the track's columns in `cols` (from `num_cols` on).
    rb_rgb:     Option<std::sync::Arc<crate::waveform_cpu::RbWave>>,
    col_hop:    (usize, u32),
    amp_gain:   f32,
    color_mode: ColorMode,
    cols_visible: f32,
    wave_tex:   Option<(Texture, u32, u32)>,
    over_tex:   Option<(Texture, u32, u32)>,
    /// What the overview texture currently shows; unchanged = no re-raster.
    over_key:   Option<OverviewKey>,
    /// Whole-pixel scroll cache for the enlarged waveform (`OPENDECK_WAVE_SCROLL`
    /// = pixel, the default here; `smooth` re-rasterises every frame).
    wave_cache: Option<WaveCache>,
    /// The other deck (`set_peer`), drawn by the same rasteriser.
    peer:       Option<SdlPeer>,
    /// GPU scroll: two render targets the field ping-pongs between (the
    /// previous one copied across by the pixel delta, the new columns
    /// uploaded as a strip), when the renderer supports targets.
    wave_tgt:   Option<([Texture; 2], Texture, u32, u32, usize)>,   // targets, strip, w, h, current
    pix:        Vec<u32>,
    lut:        Lut,

    capture:    Option<std::path::PathBuf>,
    /// Fullscreen fill: `size` is the layout (the design's shape at the
    /// panel's height), drawn squeezed across to the panel's width.
    pub fill:   Option<Fill>,
    /// OPENDECK_FBDEV: each finished frame is also copied to this framebuffer.
    #[cfg(target_os = "linux")]
    fb:         Option<crate::fbdev::Fb>,
}

impl SdlRenderer<Surface<'static>> {
    /// No window: draw `width` × `height` pixels in software into memory,
    /// and hand every frame to `sink` (a plugin host showing the deck's
    /// screen inside its own; see the app's `PluginHost::display`).
    pub fn offscreen(width: u32, height: u32, waveform: &WaveformCache, sink: crate::renderer::FrameSink) -> Result<Self> {
        let surface = Surface::new(width, height, PixelFormatEnum::ABGR8888).map_err(|e| anyhow!("SDL surface: {e}"))?;
        let canvas = surface.into_canvas().map_err(|e| anyhow!("SDL software renderer: {e}"))?;
        let tc = canvas.texture_creator();
        let mut r = Self::with_canvas(canvas, tc, waveform)?;
        r.sink = Some(sink);
        log::info!("renderer: off-screen {width}x{height}, SDL software");
        Ok(r)
    }
}

impl SdlRenderer<Window> {
    pub fn new(canvas: Canvas<Window>, waveform: &WaveformCache) -> Result<Self> {
        let tc = canvas.texture_creator();
        Self::with_canvas(canvas, tc, waveform)
    }
}

impl<T: RenderTarget> SdlRenderer<T> {
    /// `cols` = the track's columns, then its RGB levels (`rgb_for`:
    /// rekordbox's or ours, converted once here, not per frame), then the
    /// overall waveform's RGB data (`preview_for`).
    /// The other deck's waveform or overview, rasterised as this deck's
    /// are (no scroll cache: it is the smaller of the two).
    fn draw_peer(&mut self, p: &WaveformParams, kind: Kind, rect: [f32; 4]) -> Result<()> {
        let Some(px) = PxRect::from_f32(rect) else { return Ok(()) };
        let Some(peer) = self.peer.as_mut() else { return Ok(()) };
        let slot = match kind { Kind::Wave => &mut peer.wave_tex, Kind::Overview => &mut peer.over_tex };
        let mut fresh_tex = false;
        if !matches!(slot, Some((_, w, h)) if *w == px.w && *h == px.h) {
            if let Some((old, _, _)) = slot.take() { unsafe { old.destroy(); } }
            let tex = self.tc.create_texture_streaming(PixelFormatEnum::ABGR8888, px.w, px.h)
                .map_err(|e| anyhow!("peer waveform texture {}x{}: {e}", px.w, px.h))?;
            *slot = Some((tex, px.w, px.h));
            fresh_tex = true;   // a new texture has nothing in it yet
        }
        let now = Instant::now();
        let (tex, _, _) = slot.as_mut().expect("just made");
        let changed = match kind {
            Kind::Wave => {
                if fresh_tex { peer.cache.invalidate(); }
                waveform_cpu::draw_wave_cached(&self.lut, p, &peer.cols, px, &mut peer.cache, &mut peer.pix)
            }
            Kind::Overview => {
                let stale = match &peer.over_drawn {
                    Some((q, at)) => bytemuck::bytes_of(q) != bytemuck::bytes_of(p)
                        && now.duration_since(*at).as_secs_f32() >= 1.0 / PEER_OVERVIEW_HZ,
                    None => true,
                } || fresh_tex;
                if stale {
                    waveform_cpu::draw(&self.lut, p, &peer.cols, kind, px, &mut peer.over_pix);
                    peer.over_drawn = Some((*p, now));
                }
                stale
            }
        };
        if changed {
            crate::perf_accum("peer_wave_cpu", now.elapsed());
            let pix = if kind == Kind::Wave { &peer.pix } else { &peer.over_pix };
            tex.update(None, bytemuck::cast_slice(pix), px.w as usize * 4).map_err(|e| anyhow!("peer waveform upload: {e}"))?;
        }
        self.canvas.copy(tex, None, Rect::new(px.x, px.y, px.w, px.h)).map_err(|e| anyhow!("peer waveform blit: {e}"))?;
        Ok(())
    }

    fn append_rgb(&mut self) {
        let n = self.num_cols as usize;
        self.cols.truncate(n);
        let rgb = crate::waveform_cpu::rgb_for(&self.cols, self.rb_rgb.as_deref(), self.col_hop.0, self.col_hop.1);
        let prev = crate::waveform_cpu::preview_for(self.rb_rgb.as_deref(), &self.cols, self.col_hop.0, self.col_hop.1);
        self.cols.extend(rgb);
        self.cols.extend(prev);
    }

    fn with_canvas(mut canvas: Canvas<T>, tc: TextureCreator<T::Context>, waveform: &WaveformCache) -> Result<Self> {
        let size = Self::drawable_size(&canvas)?;
        canvas.set_blend_mode(BlendMode::Blend);
        let cols: Vec<u32> = waveform.columns.iter().map(|c| u32::from_le_bytes(*c)).collect();
        let (peak, amp_gain) = display_gain(&cols);
        log::info!("waveform peak {:.2} → display gain {:.2}", peak, amp_gain);
        let mut me = Self {
            canvas, tc, size, sink: None,
            textures: HashMap::new(),
            verts: Vec::new(),
            num_cols: cols.len() as u32,
            rb_rgb: None,
            col_hop: (waveform.hop_size, waveform.sample_rate),
            detail: None,
            cols,
            amp_gain,
            color_mode: ColorMode::Blue,
            cols_visible: crate::input::ZOOM_LEVELS[crate::input::ZOOM_DEFAULT],
            wave_tex: None,
            over_tex: None,
            over_key: None,
            wave_cache: match std::env::var("OPENDECK_WAVE_SCROLL").ok().as_deref() {
                Some("smooth") => None,
                _ => Some(WaveCache::default()),
            },
            wave_tgt: None,
            pix: Vec::new(),
            peer: None,
            lut: Lut::new(),
            capture: None,
            fill: None,
            #[cfg(target_os = "linux")]
            fb: std::env::var("OPENDECK_FBDEV").ok().filter(|p| !p.is_empty()).and_then(|p| {
                crate::fbdev::Fb::open(&p).map_err(|e| log::error!("fbdev: {e:#}")).ok()
            }),
        };
        me.append_rgb();
        Ok(me)
    }

    /// What we draw into: the logical size when one is set (fullscreen on a
    /// panel of another size), else the output in pixels.
    fn drawable_size(canvas: &Canvas<T>) -> Result<(u32, u32)> {
        let logical = canvas.logical_size();
        if logical.0 > 0 && logical.1 > 0 { return Ok(logical); }
        canvas.output_size().map_err(|e| anyhow!("SDL output size: {e}"))
    }

    /// Create or update an egui texture from an atlas delta.  Premultiplied
    /// egui pixels become straight-alpha RGBA for SDL's blend.
    fn update_texture(&mut self, id: egui::TextureId, delta: &egui::epaint::ImageDelta) -> Result<()> {
        let [w, h] = delta.image.size();
        let mut bytes = Vec::with_capacity(w * h * 4);
        match &delta.image {
            egui::ImageData::Color(img) => for c in &img.pixels { bytes.extend_from_slice(&unmultiply(*c)); },
            egui::ImageData::Font(img)  => for c in img.srgba_pixels(None) { bytes.extend_from_slice(&unmultiply(c)); },
        }
        let scale = match delta.options.magnification {
            egui::TextureFilter::Nearest => ScaleMode::Nearest,
            egui::TextureFilter::Linear  => ScaleMode::Linear,
        };
        match delta.pos {
            None => {
                // Whole texture: (re)create at this size.
                let mut tex = self.tc.create_texture_static(PixelFormatEnum::ABGR8888, w as u32, h as u32)
                    .map_err(|e| anyhow!("egui texture {w}x{h}: {e}"))?;
                tex.set_blend_mode(BlendMode::Blend);
                tex.set_scale_mode(scale);
                tex.update(None, &bytes, w * 4).map_err(|e| anyhow!("egui texture upload: {e}"))?;
                if let Some((old, _)) = self.textures.insert(id, (tex, [w, h])) { unsafe { old.destroy(); } }
            }
            Some([x, y]) => {
                let (tex, _) = self.textures.get_mut(&id).ok_or_else(|| anyhow!("egui patched a texture it never created"))?;
                tex.update(Rect::new(x as i32, y as i32, w as u32, h as u32), &bytes, w * 4)
                    .map_err(|e| anyhow!("egui texture patch: {e}"))?;
            }
        }
        Ok(())
    }

    /// Rasterise one waveform rect into its streaming texture and blit it.
    fn draw_waveform(&mut self, p: &WaveformParams, kind: Kind, rect: [f32; 4]) -> Result<()> {
        let Some(px) = PxRect::from_f32(rect) else { return Ok(()) };
        if kind == Kind::Wave && self.wave_cache.is_some() && self.canvas.render_target_supported() {
            return self.draw_wave_gpu_scroll(p, px);
        }
        let slot = match kind { Kind::Wave => &mut self.wave_tex, Kind::Overview => &mut self.over_tex };
        let fresh = !matches!(slot, Some((_, w, h)) if *w == px.w && *h == px.h);
        if fresh {
            if let Some((old, _, _)) = slot.take() { unsafe { old.destroy(); } }
            let tex = self.tc.create_texture_streaming(PixelFormatEnum::ABGR8888, px.w, px.h)
                .map_err(|e| anyhow!("waveform texture {}x{}: {e}", px.w, px.h))?;
            *slot = Some((tex, px.w, px.h));
            if kind == Kind::Overview { self.over_key = None; }
        }
        // The overview only changes when a marker crosses a pixel; the
        // enlarged waveform scrolls every frame.
        let redraw = match kind {
            Kind::Wave => true,
            Kind::Overview => {
                let key = OverviewKey::new(p, px);
                let changed = self.over_key != Some(key);
                if changed { self.over_key = Some(key); }
                changed
            }
        };
        let (tex, _, _) = slot.as_mut().expect("just created");
        if redraw {
            let t = Instant::now();
            let changed = match (kind, self.wave_cache.as_mut()) {
                (Kind::Wave, Some(cache)) => waveform_cpu::draw_wave_cached(&self.lut, p, self.detail.as_deref().unwrap_or(&self.cols), px, cache, &mut self.pix),
                (Kind::Wave, None) => { waveform_cpu::draw(&self.lut, p, self.detail.as_deref().unwrap_or(&self.cols), kind, px, &mut self.pix); true }
                _ => { waveform_cpu::draw(&self.lut, p, &self.cols, kind, px, &mut self.pix); true }
            };
            crate::perf_accum("wave_cpu", t.elapsed());
            // A frame where nothing scrolled keeps last frame's texture.
            if changed || fresh {
                let t = Instant::now();
                tex.update(None, bytemuck::cast_slice(&self.pix), px.w as usize * 4).map_err(|e| anyhow!("waveform upload: {e}"))?;
                crate::perf_accum("wave_upload", t.elapsed());
            }
        }
        self.canvas.copy(tex, None, Rect::new(px.x, px.y, px.w, px.h)).map_err(|e| anyhow!("waveform blit: {e}"))?;
        Ok(())
    }

    /// The enlarged waveform with the scroll done on the GPU: the cached
    /// field decides how the picture moved; a shift is a texture-to-texture
    /// copy of last frame's target offset by the delta plus an upload of only
    /// the columns that entered; the playhead is a filled rect on top.  The
    /// CPU never touches the whole field once it is built.
    fn draw_wave_gpu_scroll(&mut self, p: &WaveformParams, px: PxRect) -> Result<()> {
        let (w, h) = (px.w, px.h);
        let fresh_tex = !matches!(&self.wave_tgt, Some((_, _, tw, th, _)) if *tw == w && *th == h);
        if fresh_tex {
            if let Some((t, strip, _, _, _)) = self.wave_tgt.take() {
                for x in t { unsafe { x.destroy(); } }
                unsafe { strip.destroy(); }
            }
            let mk = || self.tc.create_texture_target(PixelFormatEnum::ABGR8888, w, h).map_err(|e| anyhow!("waveform target {w}x{h}: {e}"));
            let (a, b) = (mk()?, mk()?);
            let strip = self.tc.create_texture_streaming(PixelFormatEnum::ABGR8888, w, h).map_err(|e| anyhow!("waveform strip: {e}"))?;
            self.wave_tgt = Some(([a, b], strip, w, h, 0));
            if let Some(c) = self.wave_cache.as_mut() { c.invalidate(); }
        }
        let t = Instant::now();
        let c0 = thread_cpu_ns();
        let cache = self.wave_cache.as_mut().expect("checked by caller");
        let update = waveform_cpu::update_wave_cache(&self.lut, p, self.detail.as_deref().unwrap_or(&self.cols), px, cache, false);
        // Wall vs this thread's CPU time: on a one-core board the gap is the
        // compositor and the audio threads taking their turn right after
        // present, not the raster (measured 12 ms vs 0.3 ms on a Zero W).
        crate::perf_accum("wave_cpu", t.elapsed());
        crate::perf_accum("wave_cpu_thread", Duration::from_nanos(thread_cpu_ns().saturating_sub(c0)));
        let (targets, strip, _, _, cur) = self.wave_tgt.as_mut().expect("just created");
        let t = Instant::now();
        match update {
            WaveUpdate::Unchanged => {}
            WaveUpdate::Full => {
                targets[*cur].update(None, bytemuck::cast_slice(&cache.pix), w as usize * 4)
                    .map_err(|e| anyhow!("waveform upload: {e}"))?;
            }
            WaveUpdate::Shifted(d) => {
                let dd = d.unsigned_abs() as u32;
                // The strip of new columns, row-major, `dd` pixels wide — the
                // only pixels the CPU rasterised this frame.
                strip.update(Rect::new(0, 0, dd, h), bytemuck::cast_slice(&cache.strip), dd as usize * 4)
                    .map_err(|e| anyhow!("waveform strip upload: {e}"))?;
                let next = 1 - *cur;
                let (keep_src, keep_dst, new_dst) = if d > 0 {
                    (Rect::new(dd as i32, 0, w - dd, h), Rect::new(0, 0, w - dd, h), Rect::new((w - dd) as i32, 0, dd, h))
                } else {
                    (Rect::new(0, 0, w - dd, h), Rect::new(dd as i32, 0, w - dd, h), Rect::new(0, 0, dd, h))
                };
                let (prev, nxt) = if next == 1 { let (a, b) = targets.split_at_mut(1); (&a[0], &mut b[0]) } else { let (a, b) = targets.split_at_mut(1); (&b[0], &mut a[0]) };
                let strip_ref: &Texture = strip;
                let mut err = None;
                self.canvas.with_texture_canvas(nxt, |c| {
                    if let Err(e) = c.copy(prev, keep_src, keep_dst) { err = Some(e); }
                    if let Err(e) = c.copy(strip_ref, Rect::new(0, 0, dd, h), new_dst) { err = Some(e); }
                }).map_err(|e| anyhow!("waveform target: {e}"))?;
                if let Some(e) = err { return Err(anyhow!("waveform scroll: {e}")); }
                *cur = next;
            }
        }
        crate::perf_accum("wave_upload", t.elapsed());
        self.canvas.copy(&targets[*cur], None, Rect::new(px.x, px.y, w, h)).map_err(|e| anyhow!("waveform blit: {e}"))?;
        // Playhead: the shader paints it over every column it covers.
        let cols = waveform_cpu::playhead_columns(p, px);
        if !cols.is_empty() {
            let [r, g, b, _] = waveform_cpu::playhead_rgb(&self.lut, p);
            self.canvas.set_draw_color(Color::RGB(r, g, b));
            self.canvas.fill_rect(Rect::new(px.x + cols.start as i32, px.y, (cols.end - cols.start) as u32, h))
                .map_err(|e| anyhow!("playhead: {e}"))?;
        }
        Ok(())
    }

    fn write_capture(&mut self, path: &std::path::Path) -> Result<()> {
        // The real output (with a logical size, the scaled, letterboxed frame).
        let (w, h) = self.canvas.output_size().map_err(|e| anyhow!("SDL output size: {e}"))?;
        let rgba = self.canvas.read_pixels(None, PixelFormatEnum::ABGR8888).map_err(|e| anyhow!("read pixels: {e}"))?;
        let f = std::fs::File::create(path)?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header()?;
        // The framebuffer has no meaningful alpha; store opaque like the wgpu path.
        let mut opaque = rgba;
        for px in opaque.chunks_exact_mut(4) { px[3] = 255; }
        wr.write_image_data(&opaque)?;
        Ok(())
    }
}

/// Fullscreen fill (`OPENDECK_FULLSCREEN=1` on a panel no taller than the
/// design): the deck is laid out at the panel's height in the design's own
/// shape, and drawn squeezed (or stretched) across to the panel's width.
#[derive(Clone, Copy, Debug)]
pub struct Fill {
    /// The design's width / height (the CDJ-3000 side layout: 2.25).
    pub aspect: f32,
    /// Output pixels per layout pixel across.
    pub xs: f32,
    /// The panel's width in pixels.
    pub out_w: u32,
}

impl Fill {
    /// The layout size for an `out` (w, h) panel; updates `xs` and `out_w`.
    pub fn layout(&mut self, out: (u32, u32)) -> (u32, u32) {
        let (ow, oh) = out;
        let lw = ((oh as f32 * self.aspect).round() as u32).max(1);
        self.xs = ow as f32 / lw as f32;
        self.out_w = ow;
        (lw, oh)
    }
}

/// Premultiplied egui colour → straight RGBA bytes.
#[inline]
fn unmultiply(c: egui::Color32) -> [u8; 4] {
    let [r, g, b, a] = c.to_array();
    if a == 0 { return [0, 0, 0, 0]; }
    if a == 255 { return [r, g, b, 255]; }
    let f = |v: u8| ((v as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
    [f(r), f(g), f(b), a]
}

impl<T: RenderTarget> Renderer for SdlRenderer<T> {
    fn set_color_mode(&mut self, mode: ColorMode) { self.color_mode = mode; }
    fn set_cols_visible(&mut self, cols: f32) { self.cols_visible = cols; }
    fn surface_size(&self) -> (u32, u32) { self.size }

    fn set_waveform(&mut self, waveform: &WaveformCache) {
        self.cols = waveform.columns.iter().map(|c| u32::from_le_bytes(*c)).collect();
        self.num_cols = self.cols.len() as u32;
        self.col_hop = (waveform.hop_size, waveform.sample_rate);
        let (peak, gain) = display_gain(&self.cols);
        self.append_rgb();
        self.amp_gain = gain;
        self.over_key = None;   // new columns: both waveforms must be drawn again
        self.detail = None;     // the app sends the stem mix again
        if let Some(c) = self.wave_cache.as_mut() { c.invalidate(); }
        log::info!("waveform reloaded: {} columns, peak {:.2} → gain {:.2}", self.num_cols, peak, gain);
    }

    fn set_peer(&mut self, peer: Option<(&WaveformCache, Option<std::sync::Arc<crate::waveform_cpu::RbWave>>)>) {
        if let Some(old) = self.peer.take() {
            for (t, _, _) in [old.wave_tex, old.over_tex].into_iter().flatten() { unsafe { t.destroy(); } }
        }
        self.peer = peer.filter(|(w, _)| !w.columns.is_empty()).map(|(w, rb)| {
            let mut cols: Vec<u32> = w.columns.iter().map(|c| u32::from_le_bytes(*c)).collect();
            let n = cols.len() as u32;
            let (_, amp_gain) = display_gain(&cols);
            let rgb = crate::waveform_cpu::rgb_for(&cols, rb.as_deref(), w.hop_size, w.sample_rate);
            let prev = crate::waveform_cpu::preview_for(rb.as_deref(), &cols, w.hop_size, w.sample_rate);
            cols.extend(rgb);
            cols.extend(prev);
            SdlPeer { cols, num_cols: n, amp_gain, rb: rb.is_some_and(|r| !r.detail.is_empty()), wave_tex: None, over_tex: None, pix: Vec::new(), over_pix: Vec::new(), over_drawn: None, cache: Default::default() }
        });
    }

    fn set_rgb(&mut self, rgb: Option<std::sync::Arc<crate::waveform_cpu::RbWave>>) {
        self.rb_rgb = rgb;
        self.append_rgb();
        self.over_key = None;
        if let Some(c) = self.wave_cache.as_mut() { c.invalidate(); }
    }

    fn set_detail(&mut self, detail: Option<&[WaveformColumn]>) {
        let n = self.num_cols as usize;
        self.detail = detail.map(|d| {
            let mut v: Vec<u32> = d.iter().take(n).map(|c| u32::from_le_bytes(*c)).collect();
            v.resize(n, 0);
            v.extend_from_slice(&self.cols[n..]);   // the track's RGB levels after it, as in `cols`
            v
        });
        if let Some(c) = self.wave_cache.as_mut() { c.invalidate(); }
    }

    /// The canvas tracks the window itself; this just refreshes the cached
    /// pixel size (the arguments are ignored, the canvas is the truth).
    fn resize(&mut self, _width: u32, _height: u32) {
        if let Ok(sz) = Self::drawable_size(&self.canvas) {
            self.size = match self.fill.as_mut() {
                Some(f) => f.layout(sz),
                None => sz,
            };
        }
    }

    fn request_capture(&mut self, path: std::path::PathBuf) { self.capture = Some(path); }

    fn render(&mut self, snap: &DeckSnapshot, vp: &Viewports, egui_ctx: &egui::Context, full_output: egui::FullOutput) {
        let ppp = full_output.pixels_per_point;
        let (sw, sh) = self.size;
        // Filled: the waveforms are drawn straight at their squeezed size
        // (output pixels), everything else is squeezed as it is drawn.
        let (xs, out_w) = self.fill.map_or((1.0, sw), |f| (f.xs, f.out_w));
        let sq = |r: [f32; 4]| [r[0] * xs, r[1], r[2] * xs, r[3]];
        let vp = &Viewports { wave: sq(vp.wave), overview: sq(vp.overview),
                              peer: vp.peer.map(|f| crate::renderer::PeerFrame { wave: sq(f.wave), overview: sq(f.overview), ..f }), ..*vp };
        let mut params = WaveformParams::from_frame(snap, vp, self.cols_visible, self.color_mode, self.amp_gain,
                                                    self.num_cols, out_w, sh);
        if self.detail.is_some() { params.detail_off = self.num_cols as f32; }
        params.rgb_off = self.num_cols as f32;
        params.ov_off = self.num_cols as f32 * 2.0;
        if self.rb_rgb.is_some() { params.rgb_heights = 1.0; }

        // ── Ground + waveforms (the shader's pass 1) ─────────────────────
        self.canvas.set_clip_rect(None);
        self.canvas.set_draw_color(Color::RGB(3, 4, 6));   // ground(), as screen.rs BG
        self.canvas.clear();
        if let Err(e) = self.draw_waveform(&params, Kind::Wave, vp.wave) { log::warn!("{e:#}"); }
        if let Err(e) = self.draw_waveform(&params, Kind::Overview, vp.overview) { log::warn!("{e:#}"); }
        if let (Some(f), Some(peer)) = (vp.peer, self.peer.as_ref()) {
            let mut pp = WaveformParams::for_peer(&params, &f, peer.num_cols, peer.amp_gain, peer.rb);
            pp.rgb_off = peer.num_cols as f32;
            pp.ov_off = peer.num_cols as f32 * 2.0;
            if let Err(e) = self.draw_peer(&pp, Kind::Wave, f.wave) { log::warn!("{e:#}"); }
            if let Err(e) = self.draw_peer(&pp, Kind::Overview, f.overview) { log::warn!("{e:#}"); }
        }

        // ── egui (pass 2) ────────────────────────────────────────────────
        for (id, delta) in &full_output.textures_delta.set {
            if let Err(e) = self.update_texture(*id, delta) { log::warn!("{e:#}"); }
        }
        let _t_tess = Instant::now();
        let primitives = egui_ctx.tessellate(full_output.shapes, ppp);
        crate::perf_accum("tessellate", _t_tess.elapsed());
        let _t_draw = Instant::now();
        for prim in &primitives {
            let egui::epaint::Primitive::Mesh(mesh) = &prim.primitive else { continue };
            if mesh.indices.is_empty() { continue; }
            // Clip rect in pixels, intersected with the surface.
            let c = prim.clip_rect;
            let x0 = (c.min.x * ppp * xs).floor().max(0.0) as i32;
            let y0 = (c.min.y * ppp).floor().max(0.0) as i32;
            let x1 = ((c.max.x * ppp * xs).ceil() as i32).min(out_w as i32);
            let y1 = ((c.max.y * ppp).ceil() as i32).min(sh as i32);
            if x1 <= x0 || y1 <= y0 { continue; }
            self.canvas.set_clip_rect(Rect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32));
            self.verts.clear();
            self.verts.extend(mesh.vertices.iter().map(|v| {
                let [r, g, b, a] = unmultiply(v.color);
                Vertex { position: FPoint::new(v.pos.x * ppp * xs, v.pos.y * ppp), color: Color::RGBA(r, g, b, a), tex_coord: FPoint::new(v.uv.x, v.uv.y) }
            }));
            let tex = self.textures.get(&mesh.texture_id).map(|(t, _)| t);
            if let Err(e) = self.canvas.render_geometry(&self.verts, tex, VertexIndices::U32(&mesh.indices)) {
                log::warn!("render_geometry: {e}");
            }
        }
        self.canvas.set_clip_rect(None);
        crate::perf_accum("egui_draw", _t_draw.elapsed());
        for id in &full_output.textures_delta.free {
            if let Some((t, _)) = self.textures.remove(id) { unsafe { t.destroy(); } }
        }

        // ── Capture ──────────────────────────────────────────────────────
        if let Some(path) = self.capture.take() {
            match self.write_capture(&path) {
                Ok(())  => log::info!("captured {}x{} frame → {}", sw, sh, path.display()),
                Err(e)  => log::error!("capture failed: {e:#}"),
            }
        }

        let t_present = Instant::now();
        #[cfg(target_os = "linux")]
        if let Some(fb) = self.fb.as_mut() {
            if let Ok((w, h)) = self.canvas.output_size() {
                match self.canvas.read_pixels(None, PixelFormatEnum::ARGB8888) {
                    Ok(px) => fb.blit_argb(&px, w, h),
                    Err(e) => log::warn!("fbdev read pixels: {e}"),
                }
            }
        }
        if let Some(sink) = self.sink.as_mut() {
            if let Ok((w, h)) = self.canvas.output_size() {
                match self.canvas.read_pixels(None, PixelFormatEnum::ABGR8888) {
                    Ok(px) => sink(&px, w, h, w * 4),
                    Err(e) => log::warn!("off-screen read pixels: {e}"),
                }
            }
        }
        self.canvas.present();
        crate::perf_accum("present", t_present.elapsed());
    }
}

impl<T: RenderTarget> Drop for SdlRenderer<T> {
    fn drop(&mut self) {
        for (_, (t, _)) in self.textures.drain() { unsafe { t.destroy(); } }
        if let Some((t, _, _)) = self.wave_tex.take() { unsafe { t.destroy(); } }
        if let Some((t, _, _)) = self.over_tex.take() { unsafe { t.destroy(); } }
        if let Some(p) = self.peer.take() {
            for (t, _, _) in [p.wave_tex, p.over_tex].into_iter().flatten() { unsafe { t.destroy(); } }
        }
        if let Some((t, strip, _, _, _)) = self.wave_tgt.take() {
            for x in t { unsafe { x.destroy(); } }
            unsafe { strip.destroy(); }
        }
    }
}

#[cfg(test)]
mod fill_tests {
    use super::Fill;

    /// The 7" touch display (800 x 480) under the CDJ-3000 side layout
    /// (1620 x 720): laid out at the panel's full height in the layout's
    /// shape, then squeezed across to exactly the panel's width — no
    /// letterbox either way.
    #[test]
    fn a_small_panel_is_filled_not_letterboxed() {
        let mut f = Fill { aspect: 1620.0 / 720.0, xs: 1.0, out_w: 0 };
        let (lw, lh) = f.layout((800, 480));
        assert_eq!((lw, lh), (1080, 480), "full height, the layout's own shape");
        assert_eq!(f.out_w, 800);
        assert!((lw as f32 * f.xs - 800.0).abs() < 0.01, "squeezed to the full width");
        // A panel of the design's own shape is drawn 1:1.
        let mut f = Fill { aspect: 1024.0 / 600.0, xs: 1.0, out_w: 0 };
        assert_eq!(f.layout((1024, 600)), (1024, 600));
        assert_eq!(f.xs, 1.0);
    }
}

