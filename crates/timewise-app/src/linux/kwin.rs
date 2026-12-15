//! KDE Plasma on Wayland: KWin exposes no focused-window query to ordinary
//! clients, so we load a tiny KWin script that calls back into this process
//! over D-Bus whenever the active window or its caption changes.

use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

const OBJECT_PATH: &str = "/com/timewise/KWinTracker";
const SCRIPT_NAME: &str = "timewise-focus";

/// ES5 only: Plasma 5's script engine predates let/const and arrow functions.
const SCRIPT: &str = r#"// TimeWise: report the focused window to the TimeWise tracker.
var service = "@SERVICE@";
var tracked = null;
function report() {
    var w = tracked;
    callDBus(service, "/com/timewise/KWinTracker", "com.timewise.KWinTracker", "Update",
             w ? String(w.resourceClass || "") : "", w ? String(w.caption || "") : "");
}
function activated(w) {
    if (tracked) {
        try { tracked.captionChanged.disconnect(report); } catch (e) {}
    }
    tracked = w;
    if (w) { w.captionChanged.connect(report); }
    report();
}
if (workspace.windowActivated) { // Plasma 6
    workspace.windowActivated.connect(activated);
    activated(workspace.activeWindow);
} else { // Plasma 5
    workspace.clientActivated.connect(activated);
    activated(workspace.activeClient);
}
"#;

type Current = Arc<Mutex<Option<(String, String)>>>;

struct Receiver(Current);

#[zbus::interface(name = "com.timewise.KWinTracker")]
impl Receiver {
    fn update(&self, app: String, title: String) {
        *self.0.lock() = (!app.is_empty() || !title.is_empty()).then_some((app, title));
    }
}

pub struct KwinWindows(Current);

impl KwinWindows {
    pub fn active_window(&self) -> Option<(String, String)> {
        self.0.lock().clone()
    }
}

/// Install the script once per process; None when KWin is not running.
pub fn start() -> Option<KwinWindows> {
    static CURRENT: LazyLock<Option<Current>> = LazyLock::new(|| {
        if !super::name_has_owner("org.kde.KWin") {
            return None;
        }
        setup().map_err(|e| eprintln!("[timewise] KWin script setup failed: {e}")).ok()
    });
    CURRENT.clone().map(KwinWindows)
}

fn setup() -> Result<Current, Box<dyn std::error::Error>> {
    let bus = super::session_bus().ok_or("no session bus")?;
    let current = Current::default();
    bus.object_server().at(OBJECT_PATH, Receiver(current.clone()))?;
    let service = bus.unique_name().ok_or("no unique bus name")?.to_string();

    let path = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("timewise-kwin-focus.js");
    std::fs::write(&path, SCRIPT.replace("@SERVICE@", &service))?;
    let path = path.to_str().ok_or("non-UTF-8 script path")?;

    const KWIN: Option<&str> = Some("org.kde.KWin");
    const SCRIPTING: Option<&str> = Some("org.kde.kwin.Scripting");
    // A previous run's script calls a bus name that no longer exists.
    bus.call_method(KWIN, "/Scripting", SCRIPTING, "unloadScript", &(SCRIPT_NAME,))?;
    let id: i32 = bus
        .call_method(KWIN, "/Scripting", SCRIPTING, "loadScript", &(path, SCRIPT_NAME))?
        .body()
        .deserialize()?;
    if id < 0 {
        return Err(format!("loadScript returned {id}").into());
    }
    // Plasma 6 exposes the script at /Scripting/Script<id>, Plasma 5 at /<id>.
    let run = |object: String| {
        bus.call_method(KWIN, object.as_str(), Some("org.kde.kwin.Script"), "run", &())
    };
    run(format!("/Scripting/Script{id}")).or_else(|_| run(format!("/{id}")))?;
    Ok(current)
}
