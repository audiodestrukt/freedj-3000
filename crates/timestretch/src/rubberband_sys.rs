#![allow(dead_code)] // complete FFI surface; not every binding is called yet
//! Raw FFI bindings for rubberband-c.h (Rubber Band Library 3.x).
//!
//! Only the subset of the API that we actually use is bound here.
//! See /usr/include/rubberband/rubberband-c.h for the full API.

use std::os::raw::{c_double, c_float, c_int, c_uint};

// Opaque handle.
#[repr(C)]
pub struct RubberBandState_ {
    _private: [u8; 0],
}
pub type RubberBandState = *mut RubberBandState_;

// ── Option flags (subset) ───────────────────────────────────────────────────

pub const OPTION_PROCESS_REAL_TIME:       c_int = 0x00000001;
pub const OPTION_TRANSIENTS_CRISP:        c_int = 0x00000000;
pub const OPTION_PHASE_LAMINAR:           c_int = 0x00000000;
pub const OPTION_THREADING_NEVER:         c_int = 0x00010000;
pub const OPTION_PITCH_HIGH_CONSISTENCY:  c_int = 0x04000000;
pub const OPTION_CHANNELS_TOGETHER:       c_int = 0x10000000;
pub const OPTION_ENGINE_FINER:            c_int = 0x20000000; // R3 engine
pub const OPTION_WINDOW_SHORT:            c_int = 0x00100000;

/// Default high-quality real-time options for key-lock use.
pub const REALTIME_R3_OPTIONS: c_int =
    OPTION_PROCESS_REAL_TIME
    | OPTION_TRANSIENTS_CRISP
    | OPTION_PHASE_LAMINAR
    | OPTION_THREADING_NEVER
    | OPTION_PITCH_HIGH_CONSISTENCY
    | OPTION_CHANNELS_TOGETHER
    | OPTION_ENGINE_FINER;

/// The same without the R3 flag: Rubber Band's R2 ("Faster") engine, the
/// one its own docs recommend for real-time on modest CPUs.  Several times
/// cheaper than R3; still a phase vocoder (no splices), so beats keep their
/// place.
pub const REALTIME_R2_OPTIONS: c_int = REALTIME_R3_OPTIONS & !OPTION_ENGINE_FINER;

/// R3 with its short window: R3 without its longest analysis band, about
/// half the cost (measured: 2.15x cheaper on a desktop), lower latency.
/// What makes R3 fit a handheld's core.
pub const REALTIME_R3_SHORT_OPTIONS: c_int = REALTIME_R3_OPTIONS | OPTION_WINDOW_SHORT;

// ── Extern declarations ─────────────────────────────────────────────────────

#[link(name = "rubberband")]
extern "C" {
    pub fn rubberband_new(
        sample_rate:       c_uint,
        channels:          c_uint,
        options:           c_int,
        initial_time_ratio: c_double,
        initial_pitch_scale: c_double,
    ) -> RubberBandState;

    pub fn rubberband_delete(state: RubberBandState);

    pub fn rubberband_reset(state: RubberBandState);

    pub fn rubberband_set_time_ratio(state: RubberBandState, ratio: c_double);
    pub fn rubberband_set_pitch_scale(state: RubberBandState, scale: c_double);

    pub fn rubberband_get_samples_required(state: RubberBandState) -> c_uint;

    pub fn rubberband_process(
        state:   RubberBandState,
        input:   *const *const c_float,
        samples: c_uint,
        r#final: c_int,
    );

    pub fn rubberband_available(state: RubberBandState) -> c_int;

    pub fn rubberband_retrieve(
        state:   RubberBandState,
        output:  *const *mut c_float,
        samples: c_uint,
    ) -> c_uint;

    pub fn rubberband_get_latency(state: RubberBandState) -> c_uint;

    /// Silent frames to feed after a reset, before the real input (v3.0+).
    pub fn rubberband_get_preferred_start_pad(state: RubberBandState) -> c_uint;
    /// Output frames to drop after that pad, so output lines up with input.
    pub fn rubberband_get_start_delay(state: RubberBandState) -> c_uint;

    pub fn rubberband_set_max_process_size(state: RubberBandState, samples: c_uint);
}
