//! GNOME: idle time from Mutter's IdleMonitor (X11 and Wayland), and on
//! Wayland the focused window from a small bundled Shell extension, since
//! GNOME offers no focused-window API to applications.

use std::path::Path;

const UUID: &str = "timewise@timewise.app";
const OBJECT_PATH: &str = "/com/timewise/FocusedWindow";
const IFACE: &str = "com.timewise.FocusedWindow";

const NOTICE_RELOGIN: &str =
    "To finish setting up app tracking on GNOME, log out and back in once.";
const NOTICE_EXTENSIONS_OFF: &str = "App tracking needs GNOME extensions: turn on \
    \"Use Extensions\" in the Extensions app, then log out and back in.";

/// GNOME 45+ (ES modules).
const EXTENSION_ESM: &str = r#"import Gio from 'gi://Gio';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

const IFACE = `@IFACE_XML@`;

export default class TimeWiseFocus extends Extension {
    enable() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._dbus.export(Gio.DBus.session, '@PATH@');
    }

    disable() {
        this._dbus.unexport();
        this._dbus = null;
    }

    Get() {
        const w = global.display.get_focus_window();
        return w ? [w.get_wm_class() || '', w.get_title() || ''] : ['', ''];
    }
}
"#;

/// GNOME 3.36–44 (legacy imports).
const EXTENSION_LEGACY: &str = r#"'use strict';
const { Gio } = imports.gi;

const IFACE = `@IFACE_XML@`;

class TimeWiseFocus {
    enable() {
        this._dbus = Gio.DBusExportedObject.wrapJSObject(IFACE, this);
        this._dbus.export(Gio.DBus.session, '@PATH@');
    }

    disable() {
        this._dbus.unexport();
        this._dbus = null;
    }

    Get() {
        const w = global.display.get_focus_window();
        return w ? [w.get_wm_class() || '', w.get_title() || ''] : ['', ''];
    }
}

function init() {
    return new TimeWiseFocus();
}
"#;

const IFACE_XML: &str = r#"<node><interface name="com.timewise.FocusedWindow"><method name="Get"><arg type="s" direction="out" name="app"/><arg type="s" direction="out" name="title"/></method></interface></node>"#;

pub fn is_running() -> bool {
    super::name_has_owner("org.gnome.Shell")
}

pub fn idle_seconds() -> Option<f64> {
    let ms: u64 = super::session_bus()?
        .call_method(
            Some("org.gnome.Mutter.IdleMonitor"),
            "/org/gnome/Mutter/IdleMonitor/Core",
            Some("org.gnome.Mutter.IdleMonitor"),
            "GetIdletime",
            &(),
        )
        .ok()?
        .body()
        .deserialize()
        .ok()?;
    Some(ms as f64 / 1000.0)
}

/// Ok(None) = extension running, nothing focused.
fn query() -> Option<zbus::Result<Option<(String, String)>>> {
    let reply = super::session_bus()?.call_method(Some("org.gnome.Shell"), OBJECT_PATH, Some(IFACE), "Get", &());
    Some(reply.and_then(|m| m.body().deserialize::<(String, String)>()).map(|(app, title)| {
        (!app.is_empty() || !title.is_empty()).then_some((app, title))
    }))
}

pub fn focused_window() -> Option<(String, String)> {
    query()?.ok()?
}

/// Install and enable the focus extension if it is not running yet. Returns a
/// notice for the user when they must act before tracking works.
pub fn ensure_extension() -> Option<&'static str> {
    if matches!(query(), Some(Ok(_))) {
        return None;
    }
    let version = shell_version()?;
    if let Err(e) = install(&version) {
        eprintln!("[timewise] cannot install the GNOME focus extension: {e}");
        return None;
    }
    // Works when the shell already knows the extension (installed earlier in
    // this login session); otherwise mark it enabled for the next login.
    if enable_now() && matches!(query(), Some(Ok(_))) {
        return None;
    }
    if gsettings(&["get", "org.gnome.shell", "disable-user-extensions"]).as_deref() == Some("true") {
        return Some(NOTICE_EXTENSIONS_OFF);
    }
    let enabled = gsettings(&["get", "org.gnome.shell", "enabled-extensions"])?;
    if !enabled.contains(&format!("'{UUID}'")) {
        let updated = match enabled.strip_suffix(']') {
            Some(list) if list.trim_start_matches("@as").trim() != "[" => format!("{list}, '{UUID}']"),
            _ => format!("['{UUID}']"),
        };
        gsettings(&["set", "org.gnome.shell", "enabled-extensions", &updated])?;
    }
    Some(NOTICE_RELOGIN)
}

fn shell_version() -> Option<String> {
    let reply = super::session_bus()?
        .call_method(
            Some("org.gnome.Shell"),
            "/org/gnome/Shell",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.gnome.Shell", "ShellVersion"),
        )
        .ok()?;
    let value: zbus::zvariant::OwnedValue = reply.body().deserialize().ok()?;
    String::try_from(value).ok()
}

fn install(shell_version: &str) -> std::io::Result<()> {
    let mut parts = shell_version.split('.');
    let major: u32 = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    // Advertise exactly the running version so the shell never rejects it as
    // out of date (pre-40 versions are listed as "3.minor").
    let (advertised, template) = match major {
        45.. => (major.to_string(), EXTENSION_ESM),
        40.. => (major.to_string(), EXTENSION_LEGACY),
        _ => (format!("{major}.{}", parts.next().unwrap_or("0")), EXTENSION_LEGACY),
    };
    let metadata = format!(
        r#"{{
  "uuid": "{UUID}",
  "name": "TimeWise focus reporter",
  "description": "Lets the TimeWise screen-time tracker see which app is focused.",
  "shell-version": ["{advertised}"],
  "version": 1
}}
"#
    );
    let script = template.replace("@IFACE_XML@", IFACE_XML).replace("@PATH@", OBJECT_PATH);
    let base = directories::BaseDirs::new()
        .ok_or_else(|| std::io::Error::other("no home directory"))?;
    let dir = base.data_dir().join("gnome-shell/extensions").join(UUID);
    std::fs::create_dir_all(&dir)?;
    write_if_changed(&dir.join("metadata.json"), &metadata)?;
    write_if_changed(&dir.join("extension.js"), &script)
}

fn write_if_changed(path: &Path, contents: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|current| current == contents) {
        return Ok(());
    }
    std::fs::write(path, contents)
}

fn enable_now() -> bool {
    super::session_bus()
        .and_then(|bus| {
            bus.call_method(
                Some("org.gnome.Shell"),
                "/org/gnome/Shell",
                Some("org.gnome.Shell.Extensions"),
                "EnableExtension",
                &(UUID,),
            )
            .ok()
        })
        .and_then(|m| m.body().deserialize::<bool>().ok())
        .unwrap_or(false)
}

fn gsettings(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("gsettings").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
