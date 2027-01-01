//! Persistent browser state: settings, session, bookmarks, history, downloads, notes.
//! Everything is plain JSON under the platform data dir:
//!   Windows: %APPDATA%\Jumpbox\      Linux: ~/.local/share/Jumpbox/
//! (an older `Ferrite` profile folder is moved over automatically)

use crate::bookmark_file::{self, Mark};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::shared;
pub use crate::shared::{default_filter_lists, now_secs, FilterList};

pub fn data_dir() -> PathBuf {
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    let dir = base.join("Jumpbox");
    // Carry over a profile from when the browser was called Ferrite.
    let legacy = base.join("Ferrite");
    if !dir.exists() && legacy.is_dir() {
        let _ = fs::rename(&legacy, &dir);
    }
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn load_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Write via temp file + rename so a crash mid-write never corrupts the file.
pub fn save_json<T: Serialize>(path: &Path, value: &T) {
    if let Ok(text) = serde_json::to_string_pretty(value) {
        let tmp = path.with_extension("tmp");
        if fs::write(&tmp, text).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

// ---------------------------------------------------------------- settings

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// "restore" | "newtab" | "home"
    pub startup: String,
    pub homepage: String,
    /// "duckduckgo" | "google" | "bing" | "brave" | "startpage" | "ecosia" | "custom"
    pub search_engine: String,
    /// Custom search URL, `%s` is replaced by the query.
    pub custom_search: String,
    /// "dark" | "light" | "system"
    pub theme: String,
    /// "green" | "orange" | "cyan" | "purple" | "red"
    pub accent: String,
    pub show_bookmarks_bar: bool,
    /// Only the address bar, shield and menu; everything else is on the keyboard / palette.
    pub compact_toolbar: bool,
    pub sidebar_open: bool,
    /// Collapsed = only the icon rail is shown.
    pub sidebar_collapsed: bool,
    pub sidebar_panel: String,
    pub sidebar_width: u32,
    pub adblock_enabled: bool,
    pub cosmetic_filtering: bool,
    pub filter_lists: Vec<FilterList>,
    /// Hosts where the ad blocker is switched off.
    pub allowlist: Vec<String>,
    /// Hours between automatic filter list refreshes.
    pub list_update_hours: u32,
    /// Unload background tabs after this many minutes (0 = never).
    pub tab_sleep_minutes: u32,
    /// Restored tabs only load when first selected.
    pub lazy_restore: bool,
    /// Look for new versions every 12 hours. Installing always takes a click.
    pub update_check: bool,
    /// Freeze scripts/timers in tabs that have been in the background for a minute (Windows).
    pub freeze_background_tabs: bool,
    /// Empty = system Downloads folder.
    pub download_dir: String,
    pub default_zoom: f64,
    /// Empty = engine default.
    pub user_agent: String,
    /// Let embedded sites use their own cookies (Teams/SharePoint, embedded sign-ins, comment widgets).
    /// WebView2 allows them unless told otherwise; WebKitGTK blocks them by default.
    pub third_party_cookies: bool,
    pub open_links_in_background: bool,
    // ---- security (see isolate.rs; the security level is a preset over the first three)
    pub https_only: bool,
    /// Show the proxy switch and isolated sessions.
    pub testing_tools: bool,
    pub proxy_on: bool,
    pub proxy_url: String,
    /// false = only isolated tabs go through the proxy.
    pub proxy_all_tabs: bool,
    /// Accept the proxy's certificates (only honoured for a proxy on this machine).
    pub proxy_trust: bool,
    /// What websites may use (see permissions.rs).
    pub site_permissions: Vec<crate::permissions::Rule>,
    // ---- new tab page
    pub newtab_shortcuts: bool,
    pub newtab_clock: bool,
    pub newtab_stats: bool,
    /// Shortcut tiles the user removed.
    pub newtab_hidden: Vec<String>,
    /// "" = none, "preset:<name>", "file:<stamp>" (uploaded image in the profile), or an image URL.
    pub wallpaper: String,
    /// Darken the wallpaper by this many percent (keeps text readable).
    pub wallpaper_dim: u32,
    /// Blur radius in px.
    pub wallpaper_blur: u32,
}

pub const WALLPAPER_PRESETS: [&str; 4] = ["aurora", "dusk", "grid", "ocean"];

/// The uploaded wallpaper file in the profile folder, if any.
pub fn wallpaper_file() -> Option<PathBuf> {
    let dir = data_dir();
    fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).find(|p| {
        p.file_stem().and_then(|s| s.to_str()) == Some("wallpaper")
            && p.extension().and_then(|e| e.to_str()).map(|e| e != "tmp").unwrap_or(false)
    })
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            startup: "restore".into(),
            homepage: "jumpbox://newtab".into(),
            search_engine: "duckduckgo".into(),
            custom_search: String::new(),
            theme: "dark".into(),
            accent: "green".into(),
            show_bookmarks_bar: true,
            compact_toolbar: false,
            sidebar_open: false,
            sidebar_collapsed: false,
            sidebar_panel: "bookmarks".into(),
            sidebar_width: 320,
            adblock_enabled: true,
            cosmetic_filtering: true,
            filter_lists: default_filter_lists(),
            allowlist: Vec::new(),
            list_update_hours: 12,
            tab_sleep_minutes: 30,
            lazy_restore: true,
            update_check: true,
            freeze_background_tabs: true,
            download_dir: String::new(),
            default_zoom: 1.0,
            user_agent: String::new(),
            third_party_cookies: true,
            open_links_in_background: false,
            https_only: false,
            testing_tools: true,
            proxy_on: false,
            proxy_url: "http://127.0.0.1:8080".into(),
            proxy_all_tabs: false,
            proxy_trust: true,
            site_permissions: Vec::new(),
            newtab_shortcuts: true,
            newtab_clock: true,
            newtab_stats: true,
            newtab_hidden: Vec::new(),
            wallpaper: String::new(),
            wallpaper_dim: 30,
            wallpaper_blur: 0,
        }
    }
}

impl Settings {
    pub fn search_url(&self, query: &str) -> String {
        shared::search_url(&self.search_engine, &self.custom_search, query)
    }

    /// Clamp anything a settings page could send that would break layout.
    pub fn sanitize(&mut self) {
        self.wallpaper_dim = self.wallpaper_dim.min(85);
        self.proxy_url =
            crate::isolate::clean_proxy(&self.proxy_url).unwrap_or_else(|| "http://127.0.0.1:8080".into());
        if !self.testing_tools {
            self.proxy_on = false;
        }
        self.wallpaper_blur = self.wallpaper_blur.min(30);
        let w = self.wallpaper.trim().to_string();
        self.wallpaper = if w.is_empty() {
            w
        } else if let Some(p) = w.strip_prefix("preset:") {
            if WALLPAPER_PRESETS.contains(&p) { w } else { String::new() }
        } else if w.starts_with("file:") {
            if wallpaper_file().is_some() { w } else { String::new() }
        } else if w.starts_with("https://") || w.starts_with("http://") {
            w
        } else {
            String::new()
        };
        if let Some(rest) = self.homepage.strip_prefix("ferrite://") {
            self.homepage = format!("jumpbox://{rest}");
        }
        if !["green", "orange", "cyan", "purple", "red"].contains(&self.accent.as_str()) {
            self.accent = "green".into();
        }
        self.sidebar_width = self.sidebar_width.clamp(220, 700);
        if !(0.25..=5.0).contains(&self.default_zoom) {
            self.default_zoom = 1.0;
        }
        self.list_update_hours = self.list_update_hours.clamp(1, 24 * 14);
        self.allowlist.retain(|h| !h.trim().is_empty());
        for h in self.allowlist.iter_mut() {
            *h = h.trim().to_lowercase();
        }
        self.allowlist.sort();
        self.allowlist.dedup();
        self.filter_lists
            .retain(|l| l.url.starts_with("https://") || l.url.starts_with("http://"));
    }
}

// ---------------------------------------------------------------- session

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SessionTab {
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default = "one")]
    pub zoom: f64,
    /// Name the user gave the tab ("" = use the page title).
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub group: Option<u64>,
    /// Isolated session the tab belongs to.
    #[serde(default)]
    pub session: Option<u64>,
}

fn one() -> f64 {
    1.0
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct WindowGeom {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active: usize,
    pub groups: Vec<crate::groups::TabGroup>,
    pub sessions: Vec<crate::isolate::Session>,
    /// Recently closed tabs, newest last.
    pub closed: Vec<SessionTab>,
    pub window: Option<WindowGeom>,
}

// ---------------------------------------------------------------- bookmarks

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Bookmark {
    pub id: u64,
    pub title: String,
    pub url: String,
    /// "" = top level (shown on the bookmarks bar).
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub added: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Bookmarks {
    pub items: Vec<Bookmark>,
    pub next_id: u64,
}

impl Bookmarks {
    /// Add what isn't there yet. Returns how many that was.
    pub fn import(&mut self, marks: Vec<Mark>) -> usize {
        let have: HashSet<String> = self.items.iter().map(|b| b.url.clone()).collect();
        let before = self.items.len();
        for m in marks.into_iter().filter(|m| !have.contains(&m.url) && crate::pages::is_web(&m.url)) {
            self.add(&m.title, &m.url, &m.folder);
            if let (Some(b), true) = (self.items.last_mut(), m.added > 0) {
                b.added = m.added;
            }
        }
        self.items.len() - before
    }
    pub fn export(&self) -> String {
        let mark = |b: &Bookmark| Mark { title: b.title.clone(), url: b.url.clone(), folder: b.folder.clone(), added: b.added };
        bookmark_file::write(&self.items.iter().map(mark).collect::<Vec<_>>())
    }
    pub fn find_url(&self, url: &str) -> Option<&Bookmark> {
        self.items.iter().find(|b| b.url == url)
    }
    pub fn add(&mut self, title: &str, url: &str, folder: &str) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Bookmark {
            id,
            title: if title.is_empty() { url.to_string() } else { title.to_string() },
            url: url.to_string(),
            folder: folder.to_string(),
            added: now_secs(),
        });
        id
    }
    pub fn remove_url(&mut self, url: &str) {
        self.items.retain(|b| b.url != url);
    }
    pub fn remove(&mut self, id: u64) {
        self.items.retain(|b| b.id != id);
    }
}

// ---------------------------------------------------------------- history

const HISTORY_CAP: usize = 10_000;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visits: u32,
    pub last_visit: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
}

impl History {
    pub fn visit(&mut self, url: &str, title: &str) {
        let now = now_secs();
        if let Some(pos) = self.entries.iter().position(|e| e.url == url) {
            let mut e = self.entries.remove(pos);
            e.visits += 1;
            e.last_visit = now;
            if !title.is_empty() {
                e.title = title.to_string();
            }
            self.entries.push(e);
        } else {
            self.entries.push(HistoryEntry {
                url: url.to_string(),
                title: title.to_string(),
                visits: 1,
                last_visit: now,
            });
            if self.entries.len() > HISTORY_CAP {
                let excess = self.entries.len() - HISTORY_CAP;
                self.entries.drain(0..excess);
            }
        }
    }

    pub fn set_title(&mut self, url: &str, title: &str) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.url == url) {
            e.title = title.to_string();
        }
    }

    /// Newest first, optionally filtered.
    pub fn query(&self, q: &str, limit: usize) -> Vec<&HistoryEntry> {
        let q = q.to_lowercase();
        self.entries
            .iter()
            .rev()
            .filter(|e| {
                q.is_empty() || e.url.to_lowercase().contains(&q) || e.title.to_lowercase().contains(&q)
            })
            .take(limit)
            .collect()
    }

    /// Most-visited pages, one per site, skipping `exclude`d URLs (removed shortcuts).
    pub fn top_sites(&self, limit: usize, exclude: &[String]) -> Vec<&HistoryEntry> {
        let mut v: Vec<&HistoryEntry> = self.entries.iter().filter(|e| !exclude.contains(&e.url)).collect();
        v.sort_by(|a, b| b.visits.cmp(&a.visits).then(b.last_visit.cmp(&a.last_visit)));
        let mut seen_hosts = std::collections::HashSet::new();
        v.into_iter()
            .filter(|e| {
                let host = url::Url::parse(&e.url)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_string))
                    .unwrap_or_default();
                seen_hosts.insert(host)
            })
            .take(limit)
            .collect()
    }
}

// ---------------------------------------------------------------- downloads

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DownloadEntry {
    pub id: u64,
    pub url: String,
    pub path: String,
    pub file_name: String,
    /// "progress" | "done" | "failed"
    pub status: String,
    pub started: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Downloads {
    pub items: Vec<DownloadEntry>,
    pub next_id: u64,
}

// ---------------------------------------------------------------- store

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Stats {
    pub total_blocked: u64,
    /// When we last looked for a new version (Unix time).
    pub last_update_check: u64,
    /// The version that ran last, to tell what's new after an update.
    pub last_version: String,
}

pub struct Store {
    dir: PathBuf,
    pub settings: Settings,
    pub session: Session,
    pub bookmarks: Bookmarks,
    pub history: History,
    pub downloads: Downloads,
    pub notes: String,
    pub stats: Stats,
    dirty: [bool; 7],
}

#[derive(Clone, Copy)]
pub enum Part {
    Settings = 0,
    Session = 1,
    Bookmarks = 2,
    History = 3,
    Downloads = 4,
    Notes = 5,
    Stats = 6,
}

impl Store {
    pub fn load() -> Self {
        let dir = data_dir();
        let mut settings: Settings = load_json(&dir.join("settings.json"));
        settings.sanitize();
        if settings.filter_lists.is_empty() {
            settings.filter_lists = default_filter_lists();
        }
        // Older builds recorded our own pages (http://jumpbox.newtab/ ...) on Windows.
        let mut history: History = load_json(&dir.join("history.json"));
        history.entries.retain(|e| crate::pages::is_web(&e.url));
        let mut bookmarks: Bookmarks = load_json(&dir.join("bookmarks.json"));
        bookmarks.items.retain(|b| crate::pages::is_web(&b.url));
        Self {
            settings,
            session: load_json(&dir.join("session.json")),
            bookmarks,
            history,
            downloads: load_json(&dir.join("downloads.json")),
            notes: fs::read_to_string(dir.join("notes.md")).unwrap_or_default(),
            stats: load_json(&dir.join("stats.json")),
            dir,
            dirty: [false; 7],
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn touch(&mut self, part: Part) {
        self.dirty[part as usize] = true;
    }

    pub fn flush(&mut self) {
        let d = &self.dir;
        for i in 0..self.dirty.len() {
            if !self.dirty[i] {
                continue;
            }
            self.dirty[i] = false;
            match i {
                0 => save_json(&d.join("settings.json"), &self.settings),
                1 => save_json(&d.join("session.json"), &self.session),
                2 => save_json(&d.join("bookmarks.json"), &self.bookmarks),
                3 => save_json(&d.join("history.json"), &self.history),
                4 => save_json(&d.join("downloads.json"), &self.downloads),
                5 => {
                    let _ = fs::write(d.join("notes.md"), &self.notes);
                }
                _ => save_json(&d.join("stats.json"), &self.stats),
            }
        }
    }

    pub fn download_dir(&self) -> PathBuf {
        if !self.settings.download_dir.trim().is_empty() {
            let p = PathBuf::from(self.settings.download_dir.trim());
            if fs::create_dir_all(&p).is_ok() {
                return p;
            }
        }
        dirs::download_dir().unwrap_or_else(|| self.dir.join("Downloads"))
    }
}
