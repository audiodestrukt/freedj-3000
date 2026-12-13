//! What the operating system adds around the deck: the iPad's screen lock,
//! audio session and memory warnings, and where a phone or tablet keeps the
//! log files nobody can read from stderr. The platform `cfg`s are here,
//! one implementation per platform, so the app calls plain functions.

use std::path::PathBuf;

/// Keep the screen awake (iOS: `idleTimerDisabled`; a locked screen means
/// no touch control). iOS resets it on backgrounding, so it is re-asserted
/// on every foreground. Nothing elsewhere.
pub fn set_idle_timer_disabled(disabled: bool) { imp::set_idle_timer_disabled(disabled) }

/// Memory warnings so far (iOS counts them in main.m); 0 elsewhere.
pub fn memory_warnings() -> i32 { imp::memory_warnings() }

/// Open the audio session for input while DVS is on (iOS: PlayAndRecord in
/// measurement mode, Playback when off). Nothing elsewhere.
pub fn audio_session_input(on: bool) { imp::audio_session_input(on) }

/// How many times the system has asked for the audio output to be rebuilt
/// (iOS: media services reset, a route change to or from a device, an
/// interruption ended, back in the foreground); 0 elsewhere.  The output's
/// supervisor rebuilds when it moves (#78).
pub fn audio_restarts() -> u64 { imp::audio_restarts() }

/// A phone rather than a tablet (iOS); false elsewhere.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub fn is_phone() -> bool { imp::is_phone() }

/// Where a device with no terminal keeps the files written beside the log
/// (the stems trace): the app's Documents folder on iOS and
/// Android, visible in the Files app; `None` on a desktop, whose stderr is
/// read instead.
pub fn device_files() -> Option<PathBuf> { imp::device_files() }

/// Where the CPU meter also writes (iOS: `opendeck-perf.log` in Documents,
/// since no profiler reaches an App Store build); `None` elsewhere.
pub fn perf_log() -> Option<PathBuf> { imp::perf_log() }

/// The log's own file on a device with no terminal (iOS: this launch's
/// `opendeck-log.txt`, the previous kept beside it, capped at 4 MiB so a long
/// set cannot fill the iPad); `None` logs to stderr.
pub fn log_file() -> Option<Box<dyn std::io::Write + Send>> { imp::log_file() }

/// Whether the deck asks for a window size. Not on iOS: the size asked for
/// is applied to the UIWindow, so 860x1090 drew the deck into a box that size
/// in the corner of the iPad instead of filling it. Not in a browser either:
/// winit writes the size onto the canvas's style while the page sizes the
/// canvas to the window, and the layout (from the size asked for) and the
/// pointer (on the canvas as shown) then disagreed, so clicks landed off by
/// a growing amount away from the top-left. The layout aspect-fits whatever
/// it is given.
pub const SIZES_WINDOW: bool = !cfg!(any(target_os = "ios", target_arch = "wasm32"));

/// Settle a new window with the system. iOS claims a swipe from the top edge
/// (Control Center) and the bottom (home); the phone's BROWSE knob is at the
/// top and the page pill at the bottom, so those edges are deferred (the
/// system gesture then takes a second swipe, as in games) and the home
/// indicator hidden. Nothing elsewhere.
pub fn window_created(window: &winit::window::Window) { imp::window_created(window) }

/// The event loop. `any_thread`: it may run off the process's main thread,
/// as in a plugin host (X11 and Wayland allow it when asked; macOS and iOS
/// never do). Android's is built on the activity `android_main` stored.
pub fn event_loop(any_thread: bool) -> anyhow::Result<winit::event_loop::EventLoop<()>> {
    use anyhow::Context;
    imp::event_loop(any_thread).context("failed to create event loop")
}

#[cfg(target_os = "ios")]
mod imp {
    use std::path::PathBuf;

    // ios/freedj/main.m.
    extern "C" {
        fn freedj_set_idle_timer_disabled(disabled: bool);
        fn freedj_is_phone() -> bool;
        fn freedj_memory_warnings() -> i32;
        fn freedj_audio_session_input(on: bool);
        fn freedj_audio_restarts() -> u64;
    }

    /// main.m's audio-session errors and events, into the deck's log
    /// (`opendeck-log.txt`, which users can send) instead of only NSLog.
    #[no_mangle]
    pub extern "C" fn opendeck_log_warn(msg: *const std::ffi::c_char) {
        if msg.is_null() { return; }
        let s = unsafe { std::ffi::CStr::from_ptr(msg) }.to_string_lossy();
        log::warn!("ios: {s}");
    }

    pub fn window_created(window: &winit::window::Window) {
        use winit::platform::ios::{ScreenEdge, WindowExtIOS};
        window.set_preferred_screen_edges_deferring_system_gestures(ScreenEdge::TOP | ScreenEdge::BOTTOM);
        window.set_prefers_home_indicator_hidden(true);
    }
    pub fn event_loop(_any_thread: bool) -> anyhow::Result<winit::event_loop::EventLoop<()>> {
        Ok(winit::event_loop::EventLoop::new()?)
    }

    pub fn set_idle_timer_disabled(disabled: bool) { unsafe { freedj_set_idle_timer_disabled(disabled) } }
    pub fn memory_warnings() -> i32 { unsafe { freedj_memory_warnings() } }
    pub fn audio_session_input(on: bool) { unsafe { freedj_audio_session_input(on) } }
    pub fn audio_restarts() -> u64 { unsafe { freedj_audio_restarts() } }
    pub fn is_phone() -> bool { unsafe { freedj_is_phone() } }
    pub fn device_files() -> Option<PathBuf> { Some(crate::taglist::documents_dir()) }
    pub fn perf_log() -> Option<PathBuf> { Some(crate::taglist::documents_dir().join("opendeck-perf.log")) }

    pub fn log_file() -> Option<Box<dyn std::io::Write + Send>> {
        let dir = crate::taglist::documents_dir();
        let (cur, old) = (dir.join("opendeck-log.txt"), dir.join("opendeck-log-previous.txt"));
        let _ = std::fs::rename(&cur, &old);
        let file = std::fs::File::create(&cur).ok()?;
        Some(Box::new(CappedLog { file, left: 4 << 20 }))
    }

    /// A log file that stops growing at a size limit.
    struct CappedLog { file: std::fs::File, left: usize }
    impl std::io::Write for CappedLog {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.left > 0 {
                let n = buf.len().min(self.left);
                self.left -= n;
                let _ = self.file.write_all(&buf[..n]);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { self.file.flush() }
    }
}

#[cfg(not(target_os = "ios"))]
mod imp {
    use std::path::PathBuf;

    use winit::event_loop::EventLoop;

    pub fn window_created(_window: &winit::window::Window) {}

    #[cfg(all(unix, not(any(target_os = "android", target_os = "macos"))))]
    pub fn event_loop(any_thread: bool) -> anyhow::Result<EventLoop<()>> {
        let mut b = EventLoop::builder();
        if any_thread {
            use winit::platform::{wayland::EventLoopBuilderExtWayland, x11::EventLoopBuilderExtX11};
            EventLoopBuilderExtX11::with_any_thread(&mut b, true);
            EventLoopBuilderExtWayland::with_any_thread(&mut b, true);
        }
        Ok(b.build()?)
    }
    #[cfg(target_os = "android")]
    pub fn event_loop(_any_thread: bool) -> anyhow::Result<EventLoop<()>> {
        use anyhow::Context;
        use winit::platform::android::EventLoopBuilderExtAndroid;
        let app = crate::android::APP.get().context("android_main did not store the activity")?.clone();
        Ok(EventLoop::builder().with_android_app(app).build()?)
    }
    #[cfg(not(any(target_os = "android", all(unix, not(target_os = "macos")))))]
    pub fn event_loop(_any_thread: bool) -> anyhow::Result<EventLoop<()>> { Ok(EventLoop::new()?) }

    pub fn set_idle_timer_disabled(_disabled: bool) {}
    pub fn memory_warnings() -> i32 { 0 }
    pub fn audio_session_input(_on: bool) {}
    pub fn audio_restarts() -> u64 { 0 }
    pub fn is_phone() -> bool { false }
    pub fn log_file() -> Option<Box<dyn std::io::Write + Send>> { None }
    pub fn perf_log() -> Option<PathBuf> { None }

    #[cfg(target_os = "android")]
    pub fn device_files() -> Option<PathBuf> { Some(crate::taglist::documents_dir()) }
    #[cfg(not(target_os = "android"))]
    pub fn device_files() -> Option<PathBuf> { None }
}
