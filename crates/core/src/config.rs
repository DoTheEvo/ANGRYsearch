//! Settings and file locations shared by the front ends.

use serde::Deserialize;
use std::io;
use std::io::Write;
use std::path::{Path, PathBuf};
use toml_edit::{Array, DocumentMut, Item, Value};

/// What a new settings file says: the defaults, explained.
pub const DEFAULTS: &str = include_str!("defaults.toml");

#[derive(Deserialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

/// How the elements of the Qt window are drawn, in any colors.
#[derive(Deserialize, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Ember,
    Soft,
    Terminal,
    Monokai,
}

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(from = "File")]
pub struct Config {
    /// Where scanning starts.
    pub root: PathBuf,
    pub exclude: Vec<String>,
    /// Index every network drive.
    pub include_network: bool,
    /// Index the network drives mounted at or below these folders.
    pub network: Vec<PathBuf>,
    pub style: Style,
    /// For the Qt window. The terminal version uses the terminal's colors.
    pub theme: Theme,
    /// In points, also for the window only. 0 means the desktop's.
    pub text_size: u32,
    /// How the window opens things, and how the terminal version does.
    pub desktop: Opening,
    pub terminal: Opening,
}

#[derive(Deserialize, Debug, Default, Clone, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct Opening {
    /// Command given the folder to open, with options. Empty means the desktop's
    /// default.
    pub file_manager: String,
    /// Quit once a file or folder was opened.
    pub close_on_open: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            root: "/".into(),
            exclude: Vec::new(),
            include_network: false,
            network: Vec::new(),
            style: Style::Ember,
            theme: Theme::System,
            text_size: 0,
            desktop: Opening::default(),
            terminal: Opening::default(),
        }
    }
}

/// The settings the way the file groups them.
#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct File {
    index: IndexPart,
    desktop: DesktopPart,
    terminal: Opening,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct IndexPart {
    root: Option<PathBuf>,
    exclude: Vec<String>,
    network: Vec<PathBuf>,
    include_network: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct DesktopPart {
    style: Style,
    theme: Theme,
    text_size: u32,
    file_manager: String,
    close_on_open: bool,
}

impl From<File> for Config {
    fn from(File { index, desktop, terminal }: File) -> Config {
        Config {
            root: index.root.unwrap_or_else(|| Config::default().root),
            exclude: index.exclude,
            include_network: index.include_network,
            network: index.network,
            style: desktop.style,
            theme: desktop.theme,
            text_size: desktop.text_size,
            desktop: Opening { file_manager: desktop.file_manager, close_on_open: desktop.close_on_open },
            terminal,
        }
    }
}

/// Where the settings that the window can change are in the file.
const SECTIONS: [(&str, &[&str]); 2] = [
    ("index", &["root", "exclude", "network", "include_network"]),
    ("desktop", &["style", "theme", "text_size", "file_manager", "close_on_open"]),
];

impl Config {
    /// The user's settings.
    pub fn open() -> io::Result<Config> {
        Config::open_at(&config_path()?)
    }

    pub fn open_at(path: &Path) -> io::Result<Config> {
        // Development versions called it config.toml.
        let earlier = path.with_file_name("config.toml");
        if !path.exists() && earlier.exists() {
            std::fs::rename(earlier, path)?;
        }
        Config::load(path)
    }

    /// Write the settings that differ from what the file says. Everything else
    /// in it stays, comments too.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let invalid = |e: String| io::Error::new(io::ErrorKind::InvalidData, e);
        let old = Config::load(path)?;
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => DEFAULTS.to_string(),
            text => text?,
        };
        let text = with_sections(&text).unwrap_or(text);
        let mut doc: DocumentMut = text.parse().map_err(|e| invalid(format!("{e}")))?;
        let string = |p: &Path| p.to_string_lossy().into_owned();
        if self.root != old.root {
            set(&mut doc, "root", string(&self.root).into());
        }
        if self.exclude != old.exclude {
            set(&mut doc, "exclude", self.exclude.iter().collect::<Array>().into());
        }
        if self.network != old.network {
            set(&mut doc, "network", self.network.iter().map(|p| string(p)).collect::<Array>().into());
        }
        if self.include_network != old.include_network {
            set(&mut doc, "include_network", self.include_network.into());
        }
        if self.desktop.file_manager != old.desktop.file_manager {
            set(&mut doc, "file_manager", self.desktop.file_manager.as_str().into());
        }
        if self.style != old.style {
            let style = match self.style {
                Style::Ember => "ember",
                Style::Soft => "soft",
                Style::Terminal => "terminal",
                Style::Monokai => "monokai",
            };
            set(&mut doc, "style", style.into());
        }
        if self.theme != old.theme {
            let theme = match self.theme {
                Theme::System => "system",
                Theme::Dark => "dark",
                Theme::Light => "light",
            };
            set(&mut doc, "theme", theme.into());
        }
        if self.text_size != old.text_size {
            set(&mut doc, "text_size", i64::from(self.text_size).into());
        }
        if self.desktop.close_on_open != old.desktop.close_on_open {
            set(&mut doc, "close_on_open", self.desktop.close_on_open.into());
        }
        let text = doc.to_string();
        if toml_edit::de::from_str::<Config>(&text).ok().as_ref() != Some(self) {
            return Err(invalid("these settings cannot be written to the file".into()));
        }
        write(path, &text)
    }

    /// A missing file means defaults. A broken one is an error, because
    /// ignoring it would index folders the user meant to exclude.
    pub fn load(path: &Path) -> io::Result<Config> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml_edit::de::from_str(&with_sections(&text).unwrap_or(text))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
        }
    }

    pub fn wants_network(&self, mount: &Path) -> bool {
        self.include_network || self.network.iter().any(|n| mount.starts_with(n))
    }

    /// Changes whenever earlier scans no longer say what a new one would.
    pub fn fingerprint(&self) -> u32 {
        crc32fast::hash(format!("{:?}{:?}", self.root, self.exclude).as_bytes())
    }
}

fn set(doc: &mut DocumentMut, key: &str, mut value: Value) {
    let (section, _) = SECTIONS.iter().find(|(_, keys)| keys.contains(&key)).expect("every setting has one");
    let Some(table) = doc.entry(section).or_insert_with(toml_edit::table).as_table_like_mut() else { return };
    // Spaces and a comment behind the old value.
    if let Some(old) = table.get(key).and_then(|item| item.as_value()) {
        let behind = old.decor().suffix().and_then(|s| s.as_str()).unwrap_or("");
        let comment = behind.trim_start_matches(' ');
        let spaces = behind.len() - comment.len();
        let width = |value: &Value| value.clone().decorated("", "").to_string().chars().count();
        // Comments in a column stay in it, if there is room.
        let spaces = if spaces > 1 && comment.starts_with('#') {
            (width(old) + spaces).saturating_sub(width(&value)).max(2)
        } else {
            spaces
        };
        let behind = format!("{}{comment}", " ".repeat(spaces));
        *value.decor_mut() = old.decor().clone();
        value.decor_mut().set_suffix(behind);
    }
    // Keeps the comment above, unlike `insert`.
    match table.get_mut(key) {
        Some(item) => *item = Item::Value(value),
        None => _ = table.insert(key, Item::Value(value)),
    }
}

/// Development versions had no sections, then one named "open" for both front
/// ends, and "window" for what is "desktop" now. Moves such settings to
/// where they belong, with their comments. `None` if there is nothing to move.
fn with_sections(text: &str) -> Option<String> {
    let mut doc: DocumentMut = text.parse().ok()?;
    let renamed = doc.contains_key("window") && !doc.contains_key("desktop");
    if renamed {
        let rename = |line: &str| match line.trim_start().strip_prefix("[window]") {
            Some(rest) => format!("[desktop]{rest}"),
            None => line.to_string(),
        };
        doc = text.split('\n').map(rename).collect::<Vec<_>>().join("\n").parse().ok()?;
    }
    let is_flat = |doc: &DocumentMut, key: &str| doc.get(key).is_some_and(Item::is_value);
    // What comes before the first setting and a blank line is about the file.
    let mut heading = String::new();
    let first = doc.iter().next().map(|(key, _)| key.to_string())?;
    let mut moved = renamed;
    let order: Vec<String> = doc.iter().map(|(key, _)| key.to_string()).collect();
    for (section, keys) in SECTIONS {
        let mut fresh = true;
        for name in order.iter().filter(|k| keys.contains(&k.as_str())) {
            if !is_flat(&doc, name) || doc.get(section).is_some_and(|s| s.get(name).is_some()) {
                continue;
            }
            let (mut key, item) = doc.remove_entry(name)?;
            let above = key.leaf_decor().prefix().and_then(|p| p.as_str()).unwrap_or("").to_string();
            let mut above = above.as_str();
            if *name == first
                && let Some(end) = above.rfind("\n\n")
            {
                heading = above[..end + 2].to_string();
                above = &above[end + 2..];
            }
            let is_new = doc.get(section).is_none();
            if fresh && is_new {
                above = above.trim_start_matches('\n');
            }
            fresh = false;
            key.leaf_decor_mut().set_prefix(above);
            let table = doc.entry(section).or_insert_with(toml_edit::table).as_table_mut()?;
            table.insert_formatted(&key, item);
            moved = true;
        }
    }
    if let Some(open) = doc.remove("open") {
        let open = open.into_table().ok()?;
        for section in ["desktop", "terminal"] {
            let table = doc.entry(section).or_insert_with(toml_edit::table).as_table_mut()?;
            let mut fresh = table.is_empty();
            for (name, _) in open.iter() {
                let (key, item) = open.get_key_value(name)?;
                if table.contains_key(name) {
                    continue;
                }
                let mut key = key.clone();
                let above = key.leaf_decor().prefix().and_then(|p| p.as_str()).unwrap_or("");
                let above = above.trim_start_matches('\n');
                let above = if fresh { above.to_string() } else { format!("\n{above}") };
                key.leaf_decor_mut().set_prefix(above);
                table.insert_formatted(&key, item.clone());
                fresh = false;
            }
        }
        moved = true;
    }
    for section in ["index", "desktop", "terminal"] {
        let is_first = doc.iter().next().is_some_and(|(key, _)| key == section);
        if let Some(table) = doc.get_mut(section).and_then(Item::as_table_mut)
            && table.position().is_none()
        {
            let heading = std::mem::take(&mut heading);
            table.decor_mut().set_prefix(if heading.is_empty() && !is_first { "\n".into() } else { heading });
        }
    }
    moved.then(|| doc.to_string())
}

/// Give a file of a development version its sections. If that does not work,
/// it is still understood.
pub fn upgrade(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    if let Some(new) = with_sections(&text)
        && toml_edit::de::from_str::<Config>(&new).is_ok()
    {
        let _ = write(path, &new);
    }
}

/// Replaces the file in one go, so it is never half written.
fn write(path: &Path, text: &str) -> io::Result<()> {
    // Some keep their settings elsewhere and only link to them.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(format!(".tmp{}", std::process::id()));
    let result = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| match std::fs::metadata(&path) {
            Ok(old) => std::fs::set_permissions(&tmp, old.permissions()),
            Err(_) => Ok(()),
        })
        .and_then(|()| std::fs::rename(&tmp, &path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Make a settings file to start from, unless there is one.
pub fn create_defaults(path: &Path) -> io::Result<()> {
    if path.symlink_metadata().is_ok() { Ok(()) } else { write(path, DEFAULTS) }
}

fn base(var: &str, fallback: &str) -> io::Result<PathBuf> {
    // The XDG specification says relative values must be ignored.
    if let Some(p) = std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
        return Ok(p.join("angrysearch"));
    }
    let home = std::env::home_dir().ok_or_else(|| io::Error::other("no home directory"))?;
    Ok(home.join(fallback).join("angrysearch"))
}

/// Separate from version 1's `angrysearch.conf`, which stays untouched.
pub fn config_path() -> io::Result<PathBuf> {
    Ok(base("XDG_CONFIG_HOME", ".config")?.join("angrysearch.toml"))
}

/// Separate from version 1's `angry_database.db`, which stays untouched.
pub fn index_path() -> io::Result<PathBuf> {
    Ok(base("XDG_CACHE_HOME", ".cache")?.join("index"))
}

/// Remembered between starts, such as the sort order.
pub fn state_path(name: &str) -> io::Result<PathBuf> {
    Ok(base("XDG_STATE_HOME", ".local/state")?.join(name))
}
