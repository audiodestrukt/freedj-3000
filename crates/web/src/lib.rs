//! OpenDeck in a browser.
//!
//! The deck is the same `opendeck-app` the desktop runs; this crate is the
//! platform under it ([`opendeck_app::Platform`]): its sound goes out
//! through Web Audio ([`audio`]), its background jobs run on Web Workers
//! or the page's event loop (below), its renderer is made when the
//! browser's GPU answers, and its window is a canvas on the page.  Built with `make web` (see www/).
//!
//! Two builds of it: the threaded one (wasm atomics; `make web` builds it
//! into `pkg-mt`), used where the page is cross-origin isolated, runs the
//! background jobs on Web Workers ([`workers`]) and the sound in an
//! AudioWorklet ([`worklet`]), all on one shared memory; the plain one
//! (`pkg`), for a page that isn't, runs both on the page's thread. The page
//! picks (index.html). Only this crate knows the difference.

#![cfg(target_arch = "wasm32")]

mod audio;
mod audius;
mod logs;
#[cfg(target_feature = "atomics")]
mod workers;
#[cfg(target_feature = "atomics")]
mod worklet;
#[cfg(target_feature = "atomics")]
mod stems;

use opendeck_app::{Config, Event, EventSlot, Platform, Spawn, TrackData, UiEvent};
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use winit::platform::web::WindowAttributesExtWebSys;

/// Background jobs in the plain build, on the page's event loop: there is
/// one thread, so a job runs after the frame that started it, not beside it.
#[allow(dead_code)]   // the threaded build runs jobs on workers
struct PageJobs;

impl Spawn for PageJobs {
    fn spawn(&self, name: &str, job: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        log::debug!("job {name}");
        wasm_bindgen_futures::spawn_local(async move { job() });
        Ok(())
    }
}

thread_local! {
    /// The deck's event channel, for the page's calls into it.
    static EVENTS: RefCell<Option<EventSlot>> = const { RefCell::new(None) };
    /// A CONTROLS setting made before the deck was up, sent once it is.
    static PENDING_CONTROLS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// The page's CONTROLS button: the whole deck (jog, keys, tempo fader)
/// around the screen, or the screen alone.
#[wasm_bindgen]
pub fn set_controls(on: bool) {
    let tx = EVENTS.with(|e| e.borrow().as_ref().and_then(|s| s.lock().unwrap().clone()));
    match tx {
        Some(tx) => { let _ = tx.send(Event::Ui(UiEvent::SetDeckView(on))); }
        None => PENDING_CONTROLS.with(|p| p.set(Some(on))),
    }
}

/// The settings, kept in the browser's localStorage (MENU's choices, STEMS,
/// DECK VIEW survive a reload). Where it can't be had (a private window
/// that refuses it), nothing is kept, as before.
struct LocalStore;

impl LocalStore {
    fn storage() -> Option<web_sys::Storage> { web_sys::window()?.local_storage().ok()? }
}

impl opendeck_app::Store for LocalStore {
    fn get(&self, key: &str) -> Option<String> { Self::storage()?.get_item(key).ok()? }
    fn set(&self, key: &str, value: &str) {
        if let Some(s) = Self::storage() {
            if let Err(e) = s.set_item(key, value) { log::warn!("settings: not saved: {e:?}"); }
        }
    }
}

/// Where background jobs run: Web Workers in the threaded build (two kept
/// warm, more as jobs need them), the page's event loop in the plain one.
#[cfg(target_feature = "atomics")]
fn jobs() -> Arc<dyn Spawn> { Arc::new(workers::Workers::new(2)) }
#[cfg(not(target_feature = "atomics"))]
fn jobs() -> Arc<dyn Spawn> { Arc::new(PageJobs) }

/// The stem model: HTDemucs on WebGPU in the threaded build (a split waits
/// on the page's model from a worker); none in the plain one, whose jobs run
/// on the page's thread and could not wait for it.
#[cfg(target_feature = "atomics")]
fn stem_model() -> Option<Arc<dyn opendeck_app::PlatformModel>> { Some(stems::WebStems::start()) }
#[cfg(not(target_feature = "atomics"))]
fn stem_model() -> Option<Arc<dyn opendeck_app::PlatformModel>> { None }

#[wasm_bindgen(start)]
pub fn start() {
    // The threaded build's workers and worklet instantiate this module too:
    // the deck starts on the page's thread only.
    if js_sys::global().dyn_into::<web_sys::Window>().is_err() { return; }
    console_error_panic_hook::set_once();
    logs::init();
    log::info!("OpenDeck in the browser ({})", if cfg!(target_feature = "atomics") { "threaded: jobs on workers, sound in an AudioWorklet" } else { "one thread" });

    let cfg = Config {
        track: None,
        player: None,
        default_player: 1,
        deck_channel: 0,
        link_send: false,
        browse_root: None,
        autoplay: false,
        controllers: None,
        host: None,
        follow: None,
        audio_device: None,
        audio_channels: None,
        flip_view: None,
        layer: None,
    };
    let events: EventSlot = Arc::new(Mutex::new(None));
    EVENTS.with(|e| *e.borrow_mut() = Some(Arc::clone(&events)));
    // The page's CONTROLS state at load (`window.opendeckControls`), sent
    // once the deck is up.
    if let Some(on) = web_sys::window()
        .and_then(|w| js_sys::Reflect::get(&w, &JsValue::from_str("opendeckControls")).ok())
        .and_then(|v| v.as_bool())
    {
        PENDING_CONTROLS.with(|p| p.set(Some(on)));
    }
    let platform = Platform {
        audio_out: Some(Box::new(audio::WebAudioOut::new())),
        spawn: jobs(),
        run_future: |f| wasm_bindgen_futures::spawn_local(f),
        window: |a| a.with_append(true).with_prevent_default(true).with_focusable(true),
        events: Some(Arc::clone(&events)),
        // Audius, as a SOURCE row (the native apps have no catalogue).
        catalog: Some(std::rc::Rc::new(audius::Audius)),
        stem_model: stem_model(),
        store: Some(Arc::new(LocalStore)),
    };
    // The demo track, once the deck is up (run_on fills `events` first).
    wasm_bindgen_futures::spawn_local(load_demo(events));
    if let Err(e) = opendeck_app::run_on(cfg, platform) {
        log::error!("OpenDeck: {e:#}");
    }
}

/// The track the page serves beside it (`demo.mp3`, or `?track=NAME`),
/// fetched and handed to the deck.  PLAY after any touch of the page
/// (browsers start audio only then).
async fn load_demo(events: EventSlot) {
    let name = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .and_then(|q| q.trim_start_matches('?').split('&').find_map(|kv| kv.strip_prefix("track=").map(str::to_owned)))
        .unwrap_or_else(|| "demo.mp3".into());
    match fetch(&name).await {
        Ok(data) => {
            log::info!("{name}: {} bytes fetched", data.len());
            let Some(tx) = events.lock().unwrap().clone() else { log::error!("the deck is not up"); return };
            let _ = tx.send(Event::LoadData { name, data: TrackData(data), play: false });
        }
        Err(e) => log::warn!("{name}: {e}"),
    }
    // The deck is up by now: a CONTROLS setting the page made before it was.
    if let Some(on) = PENDING_CONTROLS.with(|p| p.take()) { set_controls(on); }
}

async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    use wasm_bindgen_futures::JsFuture;
    let window = web_sys::window().ok_or("no window")?;
    let resp: web_sys::Response = JsFuture::from(window.fetch_with_str(url)).await
        .map_err(|e| format!("{e:?}"))?.dyn_into().map_err(|_| "not a Response")?;
    if !resp.ok() { return Err(format!("HTTP {}", resp.status())); }
    let buf = JsFuture::from(resp.array_buffer().map_err(|e| format!("{e:?}"))?).await.map_err(|e| format!("{e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}
