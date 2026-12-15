//! Native Wayland protocols, on a dedicated connection and thread:
//! - wlr-foreign-toplevel-management: app_id + title of the activated window
//!   (Sway, Hyprland, niri, labwc, Wayfire, river, …).
//! - ext-idle-notify-v1: input idle time (KWin, Sway, Hyprland, niri, COSMIC, …).

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use wayland_client::backend::ObjectId;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notification_v1::{
    self, ExtIdleNotificationV1,
};
use wayland_protocols::ext::idle_notify::v1::client::ext_idle_notifier_v1::ExtIdleNotifierV1;
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self as toplevel_handle, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self as toplevel_manager, ZwlrForeignToplevelManagerV1,
};

/// The compositor reports "idled" after this much inactivity; idle time is
/// counted from there. Far below any useful idle threshold.
const IDLE_NOTIFY_AFTER: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Toplevel {
    app_id: String,
    title: String,
    activated: bool,
}

#[derive(Default)]
struct Shared {
    toplevels: HashMap<ObjectId, Toplevel>,
    idle_since: Option<Instant>,
}

pub struct WaylandSession {
    shared: Arc<Mutex<Shared>>,
    pub has_toplevels: bool,
    pub has_idle: bool,
}

/// The process-wide session, shared by window tracking and idle detection.
pub fn session() -> Option<&'static WaylandSession> {
    static SESSION: LazyLock<Option<WaylandSession>> = LazyLock::new(connect);
    SESSION.as_ref()
}

impl WaylandSession {
    /// (app_id, title) of the activated toplevel.
    pub fn active_window(&self) -> Option<(String, String)> {
        let shared = self.shared.lock();
        let active = shared.toplevels.values().find(|t| t.activated)?;
        Some((active.app_id.clone(), active.title.clone()))
    }

    pub fn idle_seconds(&self) -> f64 {
        self.shared
            .lock()
            .idle_since
            .map_or(0.0, |since| (since.elapsed() + IDLE_NOTIFY_AFTER).as_secs_f64())
    }
}

fn connect() -> Option<WaylandSession> {
    if !super::is_wayland_session() {
        return None;
    }
    let conn = Connection::connect_to_env()
        .map_err(|e| eprintln!("[timewise] cannot connect to the Wayland compositor: {e}"))
        .ok()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn).ok()?;
    let qh = queue.handle();

    let has_toplevels =
        globals.bind::<ZwlrForeignToplevelManagerV1, _, _>(&qh, 1..=3, ()).is_ok();
    let notifier = globals.bind::<ExtIdleNotifierV1, _, _>(&qh, 1..=2, ());
    let seat = globals.bind::<wl_seat::WlSeat, _, _>(&qh, 1..=1, ());
    let has_idle = match (notifier, seat) {
        (Ok(notifier), Ok(seat)) => {
            let timeout_ms = IDLE_NOTIFY_AFTER.as_millis() as u32;
            // v2 ignores idle inhibitors (video players), matching the
            // input-only idle semantics used on macOS/Windows.
            if notifier.version() >= 2 {
                notifier.get_input_idle_notification(timeout_ms, &seat, &qh, ());
            } else {
                notifier.get_idle_notification(timeout_ms, &seat, &qh, ());
            }
            true
        }
        _ => false,
    };
    if !has_toplevels && !has_idle {
        return None;
    }

    let shared = Arc::new(Mutex::new(Shared::default()));
    let mut state = State(shared.clone());
    std::thread::Builder::new()
        .name("timewise-wayland".into())
        .spawn(move || {
            let _conn = conn;
            while queue.blocking_dispatch(&mut state).is_ok() {}
            eprintln!("[timewise] Wayland connection lost; window/idle tracking stopped");
            *state.0.lock() = Shared::default();
        })
        .ok()?;
    Some(WaylandSession { shared, has_toplevels, has_idle })
}

struct State(Arc<Mutex<Shared>>);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ExtIdleNotifierV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtIdleNotifierV1,
        _: <ExtIdleNotifierV1 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut shared = state.0.lock();
        match event {
            ext_idle_notification_v1::Event::Idled => shared.idle_since = Some(Instant::now()),
            ext_idle_notification_v1::Event::Resumed => shared.idle_since = None,
            _ => {}
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwlrForeignToplevelManagerV1,
        event: toplevel_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let toplevel_manager::Event::Toplevel { toplevel } = event {
            state.0.lock().toplevels.entry(toplevel.id()).or_default();
        }
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        toplevel_manager::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ())
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: toplevel_handle::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut shared = state.0.lock();
        if let toplevel_handle::Event::Closed = event {
            shared.toplevels.remove(&handle.id());
            handle.destroy();
            return;
        }
        let toplevel = shared.toplevels.entry(handle.id()).or_default();
        match event {
            toplevel_handle::Event::Title { title } => toplevel.title = title,
            toplevel_handle::Event::AppId { app_id } => toplevel.app_id = app_id,
            toplevel_handle::Event::State { state } => {
                let activated = toplevel_handle::State::Activated as u32;
                toplevel.activated = state
                    .chunks_exact(4)
                    .any(|v| u32::from_ne_bytes([v[0], v[1], v[2], v[3]]) == activated);
            }
            _ => {}
        }
    }
}
