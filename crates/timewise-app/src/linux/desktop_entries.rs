//! Map raw window ids (X11 WM_CLASS, Wayland app_id) to the app's display
//! name from its `.desktop` entry: "org.mozilla.firefox" → "Firefox",
//! "Google-chrome" → "Google Chrome", "steam_app_105600" → "Terraria".

use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Default)]
pub struct AppNames {
    /// Built on first use: one scan of the applications directories.
    index: Option<Index>,
    resolved: HashMap<String, String>,
}

impl AppNames {
    pub fn resolve(&mut self, id: &str) -> String {
        if let Some(name) = self.resolved.get(id) {
            return name.clone();
        }
        let index = self.index.get_or_insert_with(|| Index::scan(&application_dirs()));
        let name = index.lookup(id).unwrap_or_else(|| short_id(id).unwrap_or(id).to_owned());
        self.resolved.insert(id.to_owned(), name.clone());
        name
    }
}

/// All keys lowercase; the first directory in XDG precedence order wins.
#[derive(Default)]
struct Index {
    by_file_id: HashMap<String, String>,
    by_wm_class: HashMap<String, String>,
    by_short_id: HashMap<String, String>,
    by_steam_game: HashMap<String, String>,
}

impl Index {
    fn scan(dirs: &[PathBuf]) -> Index {
        let mut index = Index::default();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_none_or(|ext| ext != "desktop") {
                    continue;
                }
                let (Some(stem), Ok(contents)) =
                    (path.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&path))
                else {
                    continue;
                };
                if let Some(entry) = parse(&contents) {
                    index.add(&stem.to_lowercase(), entry);
                }
            }
        }
        index
    }

    fn add(&mut self, file_id: &str, entry: Entry) {
        let Entry { name, wm_class, steam_game } = entry;
        if let Some(class) = wm_class {
            self.by_wm_class.entry(class.to_lowercase()).or_insert_with(|| name.clone());
        }
        if let Some(game) = steam_game {
            self.by_steam_game.entry(game).or_insert_with(|| name.clone());
        }
        if let Some(short) = short_id(file_id) {
            self.by_short_id.entry(short.to_owned()).or_insert_with(|| name.clone());
        }
        self.by_file_id.entry(file_id.to_owned()).or_insert(name);
    }

    fn lookup(&self, id: &str) -> Option<String> {
        let key = id.to_lowercase();
        if let Some(game) = key.strip_prefix("steam_app_") {
            // Unknown Steam games still count as games.
            return Some(self.by_steam_game.get(game).cloned().unwrap_or_else(|| "Steam".into()));
        }
        self.by_file_id
            .get(&key)
            .or_else(|| self.by_wm_class.get(&key))
            .or_else(|| self.by_short_id.get(&key))
            .cloned()
    }
}

struct Entry {
    name: String,
    wm_class: Option<String>,
    /// Steam's game shortcuts launch `steam steam://rungameid/<appid>`.
    steam_game: Option<String>,
}

fn parse(contents: &str) -> Option<Entry> {
    let (mut name, mut wm_class, mut steam_game) = (None, None, None);
    let mut in_main_group = false;
    for line in contents.lines().map(str::trim) {
        if line.starts_with('[') {
            if in_main_group {
                break; // only [Desktop Entry] matters; actions follow it
            }
            in_main_group = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_main_group) else { continue };
        let value = value.trim();
        match key.trim() {
            "Name" => name = Some(value.to_owned()),
            "StartupWMClass" => wm_class = Some(value.to_owned()),
            "Exec" => {
                steam_game = value.split_once("steam://rungameid/").map(|(_, rest)| {
                    rest.chars().take_while(char::is_ascii_digit).collect::<String>()
                });
            }
            _ => {}
        }
    }
    Some(Entry { name: name.filter(|n| !n.is_empty())?, wm_class, steam_game })
}

/// Last segment of a reverse-DNS id ("org.kde.dolphin" → "dolphin"). Needs
/// three segments so names like "zoom.us" stay intact.
fn short_id(id: &str) -> Option<&str> {
    let mut parts = id.rsplit('.');
    let last = parts.next()?;
    (parts.count() >= 2 && !last.is_empty()).then_some(last)
}

/// `$XDG_DATA_HOME/applications` then each `$XDG_DATA_DIRS/applications`
/// (covers distro packages, Flatpak exports and Snap when the session sets
/// XDG_DATA_DIRS, which all mainstream desktops do).
fn application_dirs() -> Vec<PathBuf> {
    let data_home = directories::BaseDirs::new().map(|b| b.data_dir().to_path_buf());
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    data_home
        .into_iter()
        .chain(data_dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .map(|d| d.join("applications"))
        .collect()
}
