//! Linux desktop integration. Linux has no single API for "which window is
//! focused" or "how long has the user been idle", so a backend is picked per
//! session:
//!
//! | Session                               | Focused window                    | Idle                      |
//! |---------------------------------------|-----------------------------------|---------------------------|
//! | X11 (any desktop)                     | EWMH via active-win-pos-rs        | XScreenSaver (libXss)     |
//! | Wayland, wlroots-style (Sway, Hyprland, niri, labwc, Wayfire, …) | wlr-foreign-toplevel-management | ext-idle-notify-v1 |
//! | Wayland, KDE Plasma                   | KWin script calling back over D-Bus | ext-idle-notify-v1      |
//! | Wayland, GNOME                        | bundled Shell extension over D-Bus | Mutter IdleMonitor (D-Bus) |
//!
//! Raw window ids (WM_CLASS / Wayland app_id) are mapped to the human app name
//! from the matching `.desktop` entry, so "org.mozilla.firefox" is recorded as
//! "Firefox" and categorizes like on macOS/Windows.

mod desktop_entries;
mod gnome;
mod kwin;
mod wayland;
mod x11;

use crate::idle::is_self_app;
use crate::tracker::ActiveWindow;
use std::sync::LazyLock;
use zbus::blocking::Connection;

pub fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
}

/// XDG_CURRENT_DESKTOP is a colon-separated list, e.g. "ubuntu:GNOME".
fn desktop_is(name: &str) -> bool {
    std::env::var("XDG_CURRENT_DESKTOP")
        .is_ok_and(|d| d.split(':').any(|part| part.eq_ignore_ascii_case(name)))
}

/// Process-wide session-bus connection (None without a D-Bus session).
/// Calls time out so a hung desktop service cannot stall tracking.
fn session_bus() -> Option<&'static Connection> {
    static BUS: LazyLock<Option<Connection>> = LazyLock::new(|| {
        zbus::blocking::connection::Builder::session()
            .map(|b| b.method_timeout(std::time::Duration::from_secs(5)))
            .and_then(|b| b.build())
            .map_err(|e| eprintln!("[timewise] no D-Bus session bus: {e}"))
            .ok()
    });
    BUS.as_ref()
}

/// Whether a desktop notification server answers. Without one (e.g. after
/// plasmashell was restarted by hand and did not reclaim the service) every
/// notification is silently dropped, so callers surface this to the user.
pub fn notifications_available() -> bool {
    let Some(bus) = session_bus() else { return false };
    // Activates the server if it is D-Bus activatable (dunst, mako, …).
    match bus.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "GetServerInformation",
        &(),
    ) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("[timewise] no desktop notification server, reminders cannot pop up: {e}");
            false
        }
    }
}

fn name_has_owner(name: &str) -> bool {
    let Some(bus) = session_bus() else { return false };
    bus.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &(name,),
    )
    .and_then(|m| m.body().deserialize::<bool>())
    .unwrap_or(false)
}

enum WindowBackend {
    Wlr(&'static wayland::WaylandSession),
    Kwin(kwin::KwinWindows),
    Gnome,
    X11,
}

pub struct WindowTracker {
    backend: WindowBackend,
    names: desktop_entries::AppNames,
    notice: Option<&'static str>,
}

impl WindowTracker {
    pub fn detect() -> Self {
        let mut notice = None;
        let (backend, label) = if !is_wayland_session() {
            (WindowBackend::X11, "X11")
        } else if let Some(s) = wayland::session().filter(|s| s.has_toplevels) {
            (WindowBackend::Wlr(s), "wlr-foreign-toplevel")
        } else if let Some(k) = kwin::start() {
            (WindowBackend::Kwin(k), "KWin script")
        } else if gnome::is_running() {
            notice = gnome::ensure_extension();
            (WindowBackend::Gnome, "GNOME Shell extension")
        } else {
            eprintln!(
                "[timewise] this Wayland compositor offers no focused-window API; \
                 only X11 (XWayland) apps will be tracked"
            );
            (WindowBackend::X11, "XWayland only")
        };
        println!("[timewise] window tracking via {label}");
        WindowTracker { backend, names: desktop_entries::AppNames::default(), notice }
    }

    /// User-facing message when tracking needs a one-time action (GNOME:
    /// re-login after the focus extension is installed).
    pub fn setup_notice(&self) -> Option<&'static str> {
        self.notice
    }

    pub fn active_window(&mut self) -> Option<ActiveWindow> {
        let (id, title) = match &self.backend {
            WindowBackend::Wlr(s) => s.active_window()?,
            WindowBackend::Kwin(k) => k.active_window()?,
            WindowBackend::Gnome => gnome::focused_window()?,
            WindowBackend::X11 => {
                let w = active_win_pos_rs::get_active_window().ok()?;
                (w.app_name, w.title)
            }
        };
        if id.is_empty() && title.is_empty() {
            return None; // e.g. XWayland reporting a native Wayland window
        }
        let app_name = if id.is_empty() {
            "Unknown".to_owned()
        } else if is_self_app(&id) {
            id // keep our own raw id so the tracking gate recognizes it
        } else {
            self.names.resolve(&id)
        };
        Some(ActiveWindow { app_name, title })
    }
}

enum IdleBackend {
    Wayland(&'static wayland::WaylandSession),
    Mutter,
    Xss(x11::XssIdle),
    Unknown,
}

pub struct Idle(IdleBackend);

impl Idle {
    pub fn detect() -> Self {
        let wayland = is_wayland_session();
        let (backend, label) = if let Some(s) = wayland::session().filter(|s| s.has_idle) {
            (IdleBackend::Wayland(s), "ext-idle-notify")
        } else if gnome::idle_seconds().is_some() {
            (IdleBackend::Mutter, "Mutter IdleMonitor")
        } else if let Some(x) = (!wayland).then(x11::XssIdle::open).flatten() {
            (IdleBackend::Xss(x), "XScreenSaver")
        } else {
            eprintln!("[timewise] no idle-time API found; idle pause is disabled");
            (IdleBackend::Unknown, "none")
        };
        println!("[timewise] idle detection via {label}");
        Idle(backend)
    }

    /// Seconds since last input; 0.0 when unknown (fail-open, see IdleSource).
    pub fn idle_seconds(&mut self) -> f64 {
        match &mut self.0 {
            IdleBackend::Wayland(s) => Some(s.idle_seconds()),
            IdleBackend::Mutter => gnome::idle_seconds(),
            IdleBackend::Xss(x) => x.idle_seconds(),
            IdleBackend::Unknown => None,
        }
        .unwrap_or(0.0)
    }
}

/// System tray on Linux. tray-icon dlopens libappindicator and panics when it
/// is missing, and even then the icon only appears where a StatusNotifier host
/// runs (KDE and most panels; GNOME only with the AppIndicator extension;
/// classic X11 panels via the XEmbed fallback).
pub struct TraySupport {
    pub can_create: bool,
    pub visible: bool,
}

pub fn tray_support() -> TraySupport {
    // Same names, same order as libappindicator-sys tries.
    const LIBS: [&str; 4] = [
        "libayatana-appindicator3.so.1",
        "libappindicator3.so.1",
        "libayatana-appindicator3.so",
        "libappindicator3.so",
    ];
    // SAFETY: loading a well-known system library; its initializers are benign.
    let can_create = LIBS.iter().any(|lib| unsafe { libloading::Library::new(lib) }.is_ok());
    let visible = can_create
        && (name_has_owner("org.kde.StatusNotifierWatcher")
            || (!is_wayland_session() && !desktop_is("GNOME")));
    if !can_create {
        eprintln!("[timewise] libayatana-appindicator3 not installed; running without a tray icon");
    }
    TraySupport { can_create, visible }
}

/// WebKitGTK's DMA-BUF renderer shows a blank window on the proprietary NVIDIA
/// driver. Must run before any thread starts (it mutates the environment).
pub fn apply_webkit_workarounds() {
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
        && std::path::Path::new("/sys/module/nvidia").exists()
    {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
}
