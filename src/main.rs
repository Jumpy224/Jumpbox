//! Jumpbox — a small, fast browser shell in Rust.
//!
//! Rendering is done by the OS web engine (Edge WebView2 on Windows, WebKitGTK on Linux)
//! through `wry`; everything around it — tabs, toolbar, sidebar, ad blocking, session,
//! bookmarks, history, downloads, settings — is this program.
//!
//! Layout (all child webviews of one native window):
//!
//!   +-------------------------------------------------+
//!   | chrome   (tab strip, toolbar, bookmarks bar)    |
//!   +----------+--------------------------------------+
//!   | sidebar  | active tab                           |
//!   | (opt.)   |                                      |
//!   +----------+--------------------------------------+

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod defaultbrowser;
#[cfg(any(windows, test))]
mod der;
mod find;
mod groups;
mod instance;
mod isolate;
mod keystore;
mod pages;
mod palette;
mod passwords;
mod permissions;
mod recon;
mod recon_panel;
mod release;
mod requests;
mod secrets;
mod shared;
mod shield;
mod storage;
mod update;
mod vault;
#[cfg(target_os = "linux")]
mod lin;
#[cfg(target_os = "linux")]
mod netfilter;
#[cfg(windows)]
mod win;

use serde_json::{json, Value};
use shield::Shield;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use storage::{Part, SessionTab, Settings, Store, WindowGeom};
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Fullscreen, Icon, Window, WindowBuilder};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

const TOOLBAR_H: f64 = 84.0;
const BOOKMARKS_H: f64 = 30.0;
/// Width of the sidebar when collapsed to its icon rail.
const RAIL_W: f64 = 47.0;
/// Ad-block counters can tick hundreds of times per page load; the toolbar only
/// needs to repaint them a few times a second.
const COUNTER_INTERVAL: Duration = Duration::from_millis(250);
/// Background tabs are frozen after this long out of view (Windows).
#[cfg_attr(not(windows), allow(dead_code))]
const FREEZE_AFTER: Duration = Duration::from_secs(60);
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub enum UserEvent {
    ChromeIpc(String),
    SidebarIpc(String),
    PaletteIpc(String),
    /// Requests were logged since the panel last showed them.
    RequestsDue,
    /// A website's request to use the camera and so on arrived or went away.
    Permission,
    Recon { tab: u64, data: Box<recon::Data> },
    /// Something about a sign-in form, from ui/login.js.
    #[cfg(target_os = "linux")]
    Login { tab: u64, body: String },
    Keystore(passwords::FromSystem),
    KeystoreSlow(u64),
    Filled { tab: u64, result: String },
    AutoLock,
    ClearCopied,
    Update(update::Event),
    #[cfg(target_os = "linux")]
    FindResult { tab: u64, count: u32 },
    TabIpc { tab: u64, uri: String, body: String },
    Title { tab: u64, title: String },
    PageLoad { tab: u64, started: bool, url: String },
    NewWindow { tab: u64, url: String },
    /// HTTPS-only: an upgraded page couldn't be reached over https.
    HttpsFailed { tab: u64, url: String },
    /// Windows, HTTPS-only: open this https address instead of the http one just stopped.
    #[cfg(windows)]
    Upgrade { tab: u64, url: String },
    /// Linux: the HTTPS-only rules changed; then load this address in this tab.
    #[cfg(target_os = "linux")]
    HttpsReady { result: Result<(), String>, then: Option<(u64, String)> },
    DownloadStarted { url: String, path: PathBuf },
    DownloadDone { url: String, path: Option<PathBuf>, ok: bool },
    Blocked(u64),
    HtmlFullscreen { tab: u64, on: bool },
    ShieldReady(shield::RefreshResult),
    /// Linux: the network filter was loaded or compiled (Ok(0) = nothing stored yet).
    #[cfg(target_os = "linux")]
    NetFilterReady(Result<usize, String>),
    Menu(String),
    /// Another `jumpbox` launch handed us these URLs / files (may be empty = just focus).
    OpenExternal(Vec<String>),
    /// Result of checking / setting the default browser (sent to the settings page).
    DefaultBrowser(Value),
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    /// Name the user gave the tab; shown instead of the title.
    name: String,
    group: Option<u64>,
    /// Isolated session (own cookies and storage).
    session: Option<u64>,
    favicon: String,
    loading: bool,
    can_back: bool,
    can_fwd: bool,
    pinned: bool,
    private: bool,
    zoom: f64,
    audible: bool,
    muted: bool,
    webview: Option<WebView>,
    last_active: Instant,
    /// Frozen by the background-tab saver (Windows).
    suspended: bool,
}

struct App {
    window: Window,
    proxy: EventLoopProxy<UserEvent>,
    ctx: WebContext,
    #[cfg(target_os = "linux")]
    fixed: gtk::Layout,
    /// Colour of the window behind the pages.
    #[cfg(target_os = "linux")]
    backdrop: gtk::CssProvider,
    #[cfg(target_os = "linux")]
    net: Rc<RefCell<netfilter::NetFilter>>,
    #[cfg(target_os = "linux")]
    proto_registered: bool,
    chrome: Option<WebView>,
    sidebar: Option<WebView>,
    tabs: Vec<Tab>,
    groups: Vec<groups::TabGroup>,
    palette: palette::Palette,
    sessions: Vec<isolate::Session>,
    last_session: u64,
    session_ctx: std::collections::HashMap<u64, WebContext>,
    /// Windows: the arguments each session's browser process was started with.
    session_args: std::collections::HashMap<u64, String>,
    /// Windows: a session folder couldn't be deleted yet.
    sweep_due: bool,
    /// Windows: when to try again to open the tab on screen, and how often it has failed.
    reopen: Option<(Instant, u32)>,
    asks: permissions::Asks,
    /// What's showing under the toolbar: (a site's question, something about passwords).
    rows_shown: (bool, bool),
    pw: passwords::Passwords,
    /// Answers given in private and isolated tabs.
    temp_permissions: std::collections::HashMap<String, Vec<permissions::Rule>>,
    log: requests::Shared,
    /// Hosts the user opened without encryption since startup (HTTPS-only).
    http_allowed: Vec<String>,
    find_open: bool,
    find_text: String,
    /// Waiting for the match count of a new search (stepping only ever reports 1).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    find_count_due: bool,
    active: usize,
    next_id: u64,
    store: Store,
    shield: Rc<RefCell<Shield>>,
    adblock_dir: PathBuf,
    page_js: String,
    fullscreen: bool,
    html_fullscreen: bool,
    chrome_dirty: bool,
    sidebar_dirty: bool,
    session_dirty: bool,
    notes_sent: bool,
    history_query: String,
    ctx_menu: Option<muda::Menu>,
    last_flush: Instant,
    last_maintenance: Instant,
    last_list_check: Instant,
    /// Linux: re-run layout once the window has actually been mapped.
    relayout_pending: bool,
    /// The expanded sidebar was opened from the collapsed rail (so "toggle off"
    /// should collapse back to the rail rather than hide it).
    expanded_from_rail: bool,
    /// Linux: tab opened from outside whose first finished load should force a repaint.
    repaint_on_load: Option<u64>,
    /// Only blocked-request counters changed; pushed at most every COUNTER_INTERVAL.
    counter_dirty: bool,
    last_chrome_push: Instant,
    last_chrome_state: String,
    last_sidebar_state: String,
    recon: recon_panel::Recon,
    update: update::State,
    /// This program's path, taken at startup (it changes meaning once we've been replaced).
    program: Option<PathBuf>,
    /// Start again after quitting.
    restart: bool,
    /// Removes instance.json when we exit.
    instance: Option<instance::InstanceGuard>,
    /// Current download folder, read by the Linux download handler when a download starts.
    #[cfg(target_os = "linux")]
    download_dir_cell: Rc<RefCell<PathBuf>>,
}

/// Build a child webview inside the main window (GTK needs a container on Linux).
#[macro_export]
macro_rules! attach {
    ($app:ident, $builder:ident) => {{
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewBuilderExtUnix;
            $builder.build_gtk(&$app.fixed)
        }
        #[cfg(not(target_os = "linux"))]
        {
            $builder.build_as_child(&$app.window)
        }
    }};
}

fn make_builder(ctx: &mut WebContext, register_protocol: bool, private: bool) -> WebViewBuilder<'_> {
    let b = WebViewBuilder::new_with_web_context(ctx).with_incognito(private);
    if register_protocol {
        b.with_custom_protocol(pages::SCHEME.into(), |_id, req| pages::serve(req))
    } else {
        b
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
        position: tao::dpi::LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(w.max(0.0), h.max(0.0)).into(),
    }
}

/// Menu label with its shortcut (Windows right-aligns text after a tab).
fn label(text: &str, accel: &str) -> String {
    if cfg!(windows) && !accel.is_empty() {
        format!("{text}\t{accel}")
    } else {
        text.to_string()
    }
}

/// Shortcuts the browser handles inside web pages. "reserved" always go to the browser;
/// "soft" ones only when the page didn't handle the key itself (so web apps keep their
/// own Ctrl+K, Ctrl+B, ...). On Windows, WebView2 natively provides reload, back/forward,
/// find, print and devtools, so those are only added on Linux.
fn shortcut_keys() -> String {
    let reserved = [
        "C-t", "C-n", "C-S-n", "C-w", "C-S-t", "C-S-p", "C-Tab", "C-S-Tab", "C-l", "A-d", "F11", "C-PageDown", "C-PageUp",
    ];
    let mut soft = vec![
        "C-d", "C-h", "C-j", "C-S-b", "C-=", "C-+", "C-S-+", "C-S-=", "C--", "C-0", "C-1", "C-2", "C-3", "C-4",
        "C-5", "C-6", "C-7", "C-8", "C-9", "A-Home", "C-,", "C-k",
    ];
    if !cfg!(windows) {
        soft.extend(["F5", "C-r", "A-ArrowLeft", "A-ArrowRight", "F12", "C-S-i", "C-p", "C-f", "C-g", "C-S-g", "F3", "S-F3"]);
    }
    json!({ "reserved": reserved, "soft": soft, "reportFailed": cfg!(target_os = "linux") }).to_string()
}

fn app_icon() -> Option<Icon> {
    // Jumpbox mark: a terminal prompt ">_" inside a rounded box.
    let size = 64u32;
    let s = size as f32;
    let green = [62.0f32, 207.0, 142.0];
    let bg = [22.0f32, 24.0, 28.0];
    let seg = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
    };
    // Signed distance to a rounded square centred in the icon.
    let rounded = |px: f32, py: f32, half: f32, r: f32| -> f32 {
        let qx = (px - s / 2.0).abs() - (half - r);
        let qy = (py - s / 2.0).abs() - (half - r);
        let (ox, oy) = (qx.max(0.0), qy.max(0.0));
        (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
    };
    let mut rgba = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = rounded(px, py, 30.0, 13.0);
            let alpha = (0.5 - d).clamp(0.0, 1.0);
            let border = (d + 4.5).clamp(0.0, 1.0);
            let glyph_d = seg(px, py, 18.0, 21.0, 30.0, 32.0)
                .min(seg(px, py, 30.0, 32.0, 18.0, 43.0))
                .min(seg(px, py, 35.0, 43.0, 47.0, 43.0));
            let glyph = (3.3 - glyph_d).clamp(0.0, 1.0);
            let t = border.max(glyph);
            let c = |i: usize| (bg[i] + (green[i] - bg[i]) * t).round() as u8;
            rgba.extend_from_slice(&[c(0), c(1), c(2), (alpha * 255.0).round() as u8]);
        }
    }
    Icon::from_rgba(rgba, size, size).ok()
}

fn file_name_for(suggested: &Path, url: &str) -> String {
    if let Some(n) = suggested.file_name().and_then(|n| n.to_str()) {
        if !n.is_empty() {
            return n.to_string();
        }
    }
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.path_segments().and_then(|mut s| s.next_back().map(str::to_string)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "download".into())
}

fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let clean: String = name
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    let candidate = dir.join(&clean);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(&clean);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    for i in 1..1000 {
        let c = dir.join(format!("{stem} ({i}){ext}"));
        if !c.exists() {
            return c;
        }
    }
    dir.join(clean)
}

/// Open a file, folder or external link with the OS default handler.
fn os_open(target: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(target).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(target).spawn();
}

fn copy_text(text: &str) {
    #[cfg(target_os = "linux")]
    gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(text);
    #[cfg(windows)]
    win::copy_text(text);
}

/// A password: kept out of clipboard histories.
fn copy_secret(text: &str) {
    #[cfg(target_os = "linux")]
    lin::copy_secret(text);
    #[cfg(windows)]
    win::copy(text, true);
}

/// Empty the clipboard, if this is still what's on it.
fn clear_if_copied(text: &str) {
    #[cfg(target_os = "linux")]
    lin::clear_if_copied(text);
    #[cfg(windows)]
    win::clear_if_copied(text);
}

fn os_reveal(path: &str) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
    #[cfg(target_os = "linux")]
    {
        let dir = Path::new(path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn u64_of(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn f64_of(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn bool_of(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

impl App {
    // ------------------------------------------------------------ helpers

    fn settings(&self) -> &Settings {
        &self.store.settings
    }

    fn effective_theme(&self) -> String {
        match self.settings().theme.as_str() {
            "light" => "light".into(),
            "dark" => "dark".into(),
            _ => match self.window.theme() {
                tao::window::Theme::Light => "light".into(),
                _ => "dark".into(),
            },
        }
    }

    /// Colour everything that can show before a page has drawn, to match the theme.
    fn apply_theme(&mut self) {
        pages::set_light(self.effective_theme() == "light");
        let [bg, surface] = pages::base_colors();
        #[cfg(target_os = "linux")]
        lin::set_backdrop(&self.backdrop, bg);
        #[cfg(windows)]
        self.window.set_background_color(Some(bg));
        if let Some(c) = &self.chrome {
            let _ = c.set_background_color(bg);
        }
        for wv in self.sidebar.iter().chain(self.palette.view()) {
            let _ = wv.set_background_color(surface);
        }
        for t in self.tabs.iter().filter(|t| !pages::is_web(&t.url)) {
            if let Some(wv) = &t.webview {
                let _ = wv.set_background_color(bg);
            }
        }
    }

    fn chrome_height(&self) -> f64 {
        if self.fullscreen || self.html_fullscreen {
            0.0
        } else {
            let bar = if self.settings().show_bookmarks_bar { BOOKMARKS_H } else { 0.0 };
            let find = if self.find_open { find::FIND_H } else { 0.0 };
            let ask = permissions::ASK_H * (self.rows_shown.0 as u8 + self.rows_shown.1 as u8) as f64;
            TOOLBAR_H + bar + find + ask
        }
    }

    fn sidebar_width(&self) -> f64 {
        if self.fullscreen || self.html_fullscreen || !self.settings().sidebar_open {
            0.0
        } else if self.settings().sidebar_collapsed {
            RAIL_W
        } else {
            self.settings().sidebar_width as f64
        }
    }

    fn window_size(&self) -> (f64, f64) {
        let s = self.window.inner_size().to_logical::<f64>(self.window.scale_factor());
        (s.width, s.height)
    }

    fn content_geom(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.window_size();
        let top = self.chrome_height();
        let left = self.sidebar_width();
        (left, top, w - left, h - top)
    }

    fn content_rect(&self) -> Rect {
        let (x, y, w, h) = self.content_geom();
        rect(x, y, w, h)
    }

    /// Position a child webview. On Linux wry's `set_bounds` only does a one-off
    /// allocation for GTK containers, so size and position are set on the widget.
    fn place(&self, wv: &WebView, g: (f64, f64, f64, f64)) {
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::*;
            use wry::WebViewExtUnix;
            let widget = wv.webview();
            widget.set_size_request(g.2.max(1.0).round() as i32, g.3.max(1.0).round() as i32);
            self.fixed.move_(&widget, g.0.round() as i32, g.1.round() as i32);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = wv.set_bounds(rect(g.0, g.1, g.2, g.3));
        }
    }

    fn tab_idx(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn resolve_input(&self, input: &str) -> String {
        let s = input.trim();
        if s.is_empty() {
            return String::new();
        }
        if pages::is_internal(s) {
            return pages::to_load(s);
        }
        let lower = s.to_lowercase();
        for scheme in ["http://", "https://", "file://", "about:", "data:", "view-source:", "blob:"] {
            if lower.starts_with(scheme) {
                return s.to_string();
            }
        }
        if shared::looks_like_host(s) {
            let host = s.split(['/', ':']).next().unwrap_or("");
            if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() {
                return format!("http://{s}");
            }
            return format!("https://{s}");
        }
        self.settings().search_url(s)
    }

    // ------------------------------------------------------------ webviews

    /// On Linux the scheme handler lives on the shared WebKit context, so it may only be
    /// registered once (private tabs get a fresh ephemeral context and need their own).
    fn should_register_protocol(&mut self, private: bool) -> bool {
        #[cfg(target_os = "linux")]
        {
            let r = private || !self.proto_registered;
            if !private {
                self.proto_registered = true;
            }
            r
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = private;
            true
        }
    }

    fn create_chrome(&mut self) {
        let (w, _) = self.window_size();
        let bounds = rect(0.0, 0.0, w, self.chrome_height());
        let proxy = self.proxy.clone();
        let reg = self.should_register_protocol(false);
        #[cfg(windows)]
        let args = self.browser_args(false);
        let b = make_builder(&mut self.ctx, reg, false)
            .with_url(pages::url("chrome"))
            .with_bounds(bounds)
            .with_background_color(pages::base_colors()[0])
            .with_ipc_handler(move |req| {
                let _ = proxy.send_event(UserEvent::ChromeIpc(req.into_body()));
            })
            .with_navigation_handler(|u| pages::is_internal(&u))
            .with_devtools(cfg!(debug_assertions));
        #[cfg(windows)]
        let b = {
            use wry::WebViewBuilderExtWindows;
            b.with_browser_accelerator_keys(false).with_default_context_menus(false).with_additional_browser_args(args.as_str())
        };
        match attach!(self, b) {
            Ok(wv) => {
                #[cfg(windows)]
                {
                    self.session_args.insert(0, args);
                    self.reopen = None;
                    win::https_only_ui(&wv, self.shield.clone());
                }
                self.place(&wv, (0.0, 0.0, w, self.chrome_height()));
                #[cfg(target_os = "linux")]
                lin::use_lean_caches(&wv);
                #[cfg(windows)]
                win::forget_old_permissions(&wv);
                self.chrome = Some(wv);
            }
            Err(e) => {
                eprintln!("jumpbox: failed to create toolbar: {e}");
                self.try_later();
            }
        }
    }

    fn ensure_sidebar(&mut self) {
        if self.sidebar.is_some() {
            return;
        }
        let (_, h) = self.window_size();
        let top = self.chrome_height();
        let bounds = rect(0.0, top, self.sidebar_width(), h - top);
        let proxy = self.proxy.clone();
        let reg = self.should_register_protocol(false);
        // Linux: run the sidebar in the toolbar's web process instead of starting another.
        #[cfg(target_os = "linux")]
        let related = self.chrome.as_ref().map(|c| {
            use wry::WebViewExtUnix;
            c.webview()
        });
        #[cfg(windows)]
        let args = self.browser_args(false);
        let b = make_builder(&mut self.ctx, reg, false)
            .with_url(pages::url("sidebar"))
            .with_bounds(bounds)
            .with_background_color(pages::base_colors()[1])
            .with_ipc_handler(move |req| {
                let _ = proxy.send_event(UserEvent::SidebarIpc(req.into_body()));
            })
            .with_navigation_handler(|u| pages::is_internal(&u))
            .with_devtools(cfg!(debug_assertions));
        #[cfg(windows)]
        let b = {
            use wry::WebViewBuilderExtWindows;
            b.with_browser_accelerator_keys(false).with_additional_browser_args(args.as_str())
        };
        #[cfg(target_os = "linux")]
        let b = match related {
            Some(view) => {
                use wry::WebViewBuilderExtUnix;
                b.with_related_view(view)
            }
            None => b,
        };
        match attach!(self, b) {
            Ok(wv) => {
                self.place(&wv, (0.0, top, self.sidebar_width(), h - top));
                #[cfg(target_os = "linux")]
                self.filter_ui(&wv, 1, true);
                #[cfg(windows)]
                win::https_only_ui(&wv, self.shield.clone());
                self.sidebar = Some(wv);
                self.notes_sent = false;
                self.last_sidebar_state.clear();
            }
            Err(e) => eprintln!("jumpbox: failed to create sidebar: {e}"),
        }
    }

    fn create_tab_webview(&mut self, idx: usize) {
        let (id, url, private, zoom) = {
            let t = &self.tabs[idx];
            (t.id, t.url.clone(), t.private, t.zoom)
        };
        let load = if url.is_empty() { pages::url("newtab") } else { pages::to_load(&url) };
        let bounds = self.content_rect();
        let visible = idx == self.active;
        let dl_dir = self.store.download_dir();
        let ua = self.settings().user_agent.trim().to_string();
        let page_js = self.page_js.clone();

        let p_ipc = self.proxy.clone();
        let p_title = self.proxy.clone();
        let p_load = self.proxy.clone();
        #[cfg(windows)]
        let p_up = self.proxy.clone();
        let load_asks = self.asks.clone();
        let load_log = self.log.clone();
        let p_new = self.proxy.clone();
        let p_dl = self.proxy.clone();
        let p_dl_done = self.proxy.clone();
        let nav_shield = self.shield.clone();

        let session = self.tabs[idx].session;
        let proxied = self.proxied(&self.tabs[idx]);
        #[cfg(target_os = "linux")]
        let mut scratch;
        #[cfg(target_os = "linux")]
        let (reg, ctx) = if private {
            // wry gives a private tab its own in-memory context, but checks the builder's one
            // for the jumpbox:// handler and refuses if it's already registered there.
            scratch = WebContext::new(None);
            (true, &mut scratch)
        } else if let Some(s) = session {
            let new = !self.session_ctx.contains_key(&s);
            let dir = self.session_dir(s);
            (new, self.session_ctx.entry(s).or_insert_with(|| WebContext::new(Some(dir))))
        } else {
            (self.should_register_protocol(private), &mut self.ctx)
        };
        #[cfg(windows)]
        let (reg, args) = (self.should_register_protocol(private), self.browser_args(session.is_some()));
        #[cfg(windows)]
        let ctx = match session {
            Some(s) => {
                let dir = self.session_dir(s);
                self.session_ctx.entry(s).or_insert_with(|| WebContext::new(Some(dir)))
            }
            None => &mut self.ctx,
        };
        let b = make_builder(ctx, reg, private);
        // Linux loads the page further down, once the proxy and filters are in place.
        #[cfg(not(target_os = "linux"))]
        let b = b.with_url(&load);
        let mut b = b
            .with_bounds(bounds)
            .with_visible(visible)
            // Without this an empty tab is white until its page draws.
            .with_background_color(pages::base_colors()[0])
            .with_initialization_script(page_js)
            .with_ipc_handler(move |req| {
                let uri = req.uri().to_string();
                let _ = p_ipc.send_event(UserEvent::TabIpc { tab: id, uri, body: req.into_body() });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = p_title.send_event(UserEvent::Title { tab: id, title });
            })
            .with_on_page_load_handler(move |ev, url| {
                let started = matches!(ev, PageLoadEvent::Started);
                if started {
                    // Here rather than later, so the new page's own requests aren't dropped.
                    load_asks.forget(id);
                    load_log.borrow_mut().new_page(id, &url);
                }
                let _ = p_load.send_event(UserEvent::PageLoad { tab: id, started, url });
            })
            .with_navigation_handler(move |url| {
                let lower = url.to_lowercase();
                let web = ["http:", "https:", "about:", "data:", "blob:", "file:", "jumpbox:", "view-source:"]
                    .iter()
                    .any(|s| lower.starts_with(s));
                if web {
                    if let Ok(mut s) = nav_shield.try_borrow_mut() {
                        #[cfg(windows)]
                        if let Some(to) = s.upgrade(id, &url) {
                            let _ = p_up.send_event(UserEvent::Upgrade { tab: id, url: to });
                            return false;
                        }
                        s.pending_nav.insert(id, url);
                    }
                    true
                } else {
                    // mailto:, tel:, magnet: ... hand to the OS; anything else is dropped.
                    if ["mailto:", "tel:", "magnet:", "steam:", "spotify:", "zoommtg:", "msteams:"]
                        .iter()
                        .any(|s| lower.starts_with(s))
                    {
                        os_open(&url);
                    }
                    false
                }
            })
            .with_new_window_req_handler(move |url, _features| {
                let _ = p_new.send_event(UserEvent::NewWindow { tab: id, url });
                NewWindowResponse::Deny
            })
            .with_devtools(true)
            // Not with_clipboard(true): that lets any website read the clipboard unasked.
            .with_back_forward_navigation_gestures(true);
        #[cfg(windows)]
        {
            use wry::WebViewBuilderExtWindows;
            b = b.with_additional_browser_args(args.as_str()).with_initialization_script(passwords::login_script());
        }
        // Downloads: wry's WebKitGTK handler passes a path where WebKit wants a file:// URI
        // and re-registers on the shared context for every tab, so Linux uses lin.rs instead.
        #[cfg(not(target_os = "linux"))]
        {
            b = b
                .with_download_started_handler(move |url, path| {
                    let name = file_name_for(path, &url);
                    let dest = unique_path(&dl_dir, &name);
                    *path = dest.clone();
                    let _ = p_dl.send_event(UserEvent::DownloadStarted { url, path: dest });
                    true
                })
                .with_download_completed_handler(move |url, path, ok| {
                    let _ = p_dl_done.send_event(UserEvent::DownloadDone { url, path, ok });
                });
        }
        #[cfg(target_os = "linux")]
        let _ = (&dl_dir, &p_dl, &p_dl_done);
        if !ua.is_empty() {
            b = b.with_user_agent(ua);
        }
        match attach!(self, b) {
            Ok(wv) => {
                self.place(&wv, self.content_geom());
                #[cfg(target_os = "linux")]
                {
                    lin::apply_cookie_policy(&wv, self.settings().third_party_cookies);
                    self.shield.borrow_mut().set_bypass(id, proxied);
                    lin::apply_proxy(&wv, proxied || (session.is_none() && !private && self.settings().proxy_active() && self.settings().proxy_everywhere()), self.settings());
                    lin::watch_https_failures(&wv, id, self.shield.clone(), self.proxy.clone());
                    lin::watch_downloads(&wv, self.download_dir_cell.clone(), self.proxy.clone());
                    lin::watch_find(&wv, id, self.proxy.clone());
                    lin::filter_requests(&wv, id, self.shield.clone(), self.net.clone());
                    lin::download_unviewable(&wv);
                    lin::watch_permissions(&wv, id, self.asks.clone());
                    lin::watch_logins(&wv, id, self.proxy.clone());
                    lin::watch_requests(&wv, id, self.log.clone());
                    if self.log.borrow().recording {
                        lin::watch_page(&wv, true);
                    }
                    let _ = wv.load_url(&load);
                }
                #[cfg(windows)]
                {
                    self.reopen = None;
                    self.session_args.insert(session.unwrap_or(0), args);
                    self.shield.borrow_mut().set_bypass(id, proxied);
                    win::install_hooks(&wv, id, self.shield.clone(), self.log.clone(), self.proxy.clone());
                    win::watch_https_failures(&wv, id, self.shield.clone(), self.proxy.clone());
                    win::watch_permissions(&wv, id, self.asks.clone());
                    if self.settings().testing_tools {
                        win::watch_requests(&wv, id, self.log.clone());
                    }
                    if proxied && self.settings().proxy_trusted() {
                        win::trust_proxy(&wv);
                    }
                    win::set_theme(&wv, &self.settings().theme);
                    if !visible {
                        win::set_background(&wv, true);
                    }
                }
                if (zoom - 1.0).abs() > f64::EPSILON {
                    let _ = wv.zoom(zoom);
                }
                let t = &mut self.tabs[idx];
                t.webview = Some(wv);
                t.loading = true;
            }
            Err(e) => {
                eprintln!("jumpbox: failed to create tab: {e}");
                if idx == self.active {
                    self.try_later();
                }
            }
        }
    }

    // ------------------------------------------------------------ layout

    fn layout(&mut self) {
        let (w, h) = self.window_size();
        let top = self.chrome_height();
        let side = self.sidebar_width();
        if let Some(c) = &self.chrome {
            let _ = c.set_visible(top > 0.0);
            self.place(c, (0.0, 0.0, w, top.max(1.0)));
        }
        if side > 0.0 {
            self.ensure_sidebar();
        }
        if !self.settings().sidebar_open {
            // Hidden sidebar: free its webview entirely; it's recreated when reopened.
            if self.sidebar.take().is_some() {
                self.last_sidebar_state.clear();
            }
        }
        if let Some(s) = &self.sidebar {
            let _ = s.set_visible(side > 0.0);
            self.place(s, (0.0, top, side.max(1.0), h - top));
        }
        let content = self.content_geom();
        if let Some(wv) = self.tabs.get(self.active).and_then(|t| t.webview.as_ref()) {
            self.place(wv, content);
        }
        self.layout_palette();
    }

    /// WebKitGTK webviews sized before the window is mapped can keep a stale paint
    /// surface; hiding/showing them after mapping forces a fresh one.
    fn kick_layout(&mut self) {
        let active = self.tabs.get(self.active).and_then(|t| t.webview.as_ref());
        for wv in [self.chrome.as_ref(), self.sidebar.as_ref(), active].into_iter().flatten() {
            let _ = wv.set_visible(false);
            let _ = wv.set_visible(true);
        }
        self.layout();
        // Hiding dropped the keyboard focus.
        match self.active_tab().map(|t| pages::is_newtab(&t.url)) {
            Some(false) => self.with_active_webview(|w| {
                let _ = w.focus();
            }),
            _ => self.focus_address(),
        }
    }

    fn update_window_title(&self) {
        let title = self
            .active_tab()
            .map(|t| {
                if !t.name.is_empty() {
                    t.name.clone()
                } else if pages::is_newtab(&t.url) {
                    "New Tab".to_string()
                } else if t.title.is_empty() {
                    pages::display(&t.url)
                } else {
                    t.title.clone()
                }
            })
            .unwrap_or_else(|| "New Tab".into());
        self.window.set_title(&format!("{title} — Jumpbox"));
    }

    // ------------------------------------------------------------ tabs

    fn open_tab(&mut self, url: &str, activate: bool, private: bool) -> usize {
        self.open_tab_at(url, activate, private, None)
    }

    /// `at`: insertion index (default: right after the current tab, outside the pinned group).
    fn open_tab_at(&mut self, url: &str, activate: bool, private: bool, at: Option<usize>) -> usize {
        self.open_in(url, activate, private, at, None)
    }

    fn open_in(&mut self, url: &str, activate: bool, private: bool, at: Option<usize>, session: Option<u64>) -> usize {
        self.next_id += 1;
        let tab = Tab {
            id: self.next_id,
            url: url.to_string(),
            title: String::new(),
            name: String::new(),
            group: None,
            session,
            favicon: String::new(),
            loading: false,
            can_back: false,
            can_fwd: false,
            pinned: false,
            private,
            zoom: self.settings().default_zoom,
            audible: false,
            muted: false,
            webview: None,
            last_active: Instant::now(),
            suspended: false,
        };
        // New tabs open right after the current one, never inside the pinned group.
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        let idx = if self.tabs.is_empty() {
            0
        } else {
            at.unwrap_or(self.active + 1).max(pinned).min(self.tabs.len())
        };
        let id = tab.id;
        self.tabs.insert(idx, tab);
        // Opened from inside a group: goes after it.
        self.normalise();
        let idx = self.tab_idx(id).unwrap_or(idx);
        self.create_tab_webview(idx);
        if activate {
            self.activate(idx);
            if pages::is_newtab(url) {
                self.focus_address();
            }
        }
        self.session_dirty = true;
        self.chrome_dirty = true;
        idx
    }

    fn activate(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if idx != self.active {
            self.close_find(false);
            if let Some(prev) = self.tabs.get_mut(self.active) {
                prev.last_active = Instant::now();
                if let Some(wv) = &prev.webview {
                    let _ = wv.set_visible(false);
                    #[cfg(windows)]
                    win::set_background(wv, true);
                }
            }
        }
        self.active = idx;
        self.sync_permissions();
        if self.tabs[idx].webview.is_none() {
            self.create_tab_webview(idx);
        }
        let content = self.content_geom();
        if let Some(wv) = &self.tabs[idx].webview {
            self.place(wv, content);
            #[cfg(windows)]
            if self.tabs[idx].suspended {
                win::resume(wv);
            }
        }
        self.tabs[idx].suspended = false;
        let t = &mut self.tabs[idx];
        t.last_active = Instant::now();
        if let Some(wv) = &t.webview {
            let _ = wv.set_visible(true);
            #[cfg(windows)]
            win::set_background(wv, false);
            let _ = wv.focus();
        }
        self.update_window_title();
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
        self.session_dirty = true;
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(idx);
        self.forget_tab(tab.id);
        self.temp_permissions.remove(&format!("tab{}", tab.id));
        if !tab.private && !pages::is_newtab(&tab.url) {
            let closed = &mut self.store.session.closed;
            closed.push(SessionTab {
                url: secrets::without_passwords(&pages::display(&tab.url)).into_owned(),
                title: tab.title.clone(),
                pinned: tab.pinned,
                zoom: tab.zoom,
                name: tab.name.clone(),
                group: tab.group,
                session: tab.session,
            });
            if closed.len() > 25 {
                closed.remove(0);
            }
        }
        drop(tab);
        if self.tabs.is_empty() {
            self.active = 0;
            self.groups.clear();
            self.open_tab("", true, false);
            return;
        }
        if idx < self.active {
            self.active -= 1;
        } else if idx == self.active {
            // The nearest tab that isn't tucked away in a collapsed group, if there is one.
            self.find_open = false;
            self.find_text.clear();
            self.active = usize::MAX;
            let shown = self.visible_tabs();
            let next = shown
                .iter()
                .copied()
                .find(|&i| i >= idx)
                .or(shown.last().copied())
                .unwrap_or(idx.min(self.tabs.len() - 1));
            self.active = next;
            self.activate(next);
            self.layout();
        }
        self.normalise();
        self.session_dirty = true;
        self.chrome_dirty = true;
    }

    fn forget_tab(&mut self, id: u64) {
        self.forget_tab_logins(id);
        self.shield.borrow_mut().forget_tab(id);
        self.asks.forget(id);
        self.log.borrow_mut().clear(id);
        #[cfg(target_os = "linux")]
        self.net.borrow_mut().forget(id);
    }

    fn close_tab_id(&mut self, id: u64) {
        if let Some(i) = self.tab_idx(id) {
            self.close_tab(i);
        }
    }

    fn reopen_closed(&mut self) {
        if let Some(t) = self.store.session.closed.pop() {
            // A closed session's cookies are gone; its tab comes back in a fresh session, never
            // among the everyday tabs.
            let session = t.session.map(|s| if self.session(Some(s)).is_some() { s } else { self.new_session() });
            let idx = self.open_in(&t.url, true, false, None, session);
            self.tabs[idx].title = t.title;
            self.tabs[idx].name = t.name;
            let id = self.tabs[idx].id;
            if t.group.is_some_and(|g| self.group(g).is_some()) {
                self.set_tab_group(id, t.group);
            }
            if t.pinned {
                self.toggle_pin(id);
            }
        }
    }

    fn toggle_pin(&mut self, id: u64) {
        let Some(i) = self.tab_idx(id) else { return };
        let active_id = self.tabs[self.active].id;
        let mut tab = self.tabs.remove(i);
        tab.pinned = !tab.pinned;
        // Pinning moves to the end of the pinned group, unpinning to just after it.
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        self.tabs.insert(pinned.min(self.tabs.len()), tab);
        self.active = self.tab_idx(active_id).unwrap_or(0);
        self.normalise();
        self.session_dirty = true;
        self.chrome_dirty = true;
    }

    /// `group`: the group of whatever it was dropped on (None = outside any group).
    fn move_tab(&mut self, id: u64, to: usize, group: Option<u64>) {
        let Some(from) = self.tab_idx(id) else { return };
        let active_id = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        let pinned = self.tabs.iter().filter(|t| t.pinned).count();
        let to = if tab.pinned { to.min(pinned) } else { to.max(pinned) }.min(self.tabs.len());
        self.tabs.insert(to, tab);
        self.active = self.tab_idx(active_id).unwrap_or(0);
        if !self.tabs[to].pinned {
            self.tabs[to].group = group;
        }
        self.normalise();
        self.session_dirty = true;
        self.chrome_dirty = true;
    }

    fn duplicate_tab(&mut self, id: u64) {
        if let Some(i) = self.tab_idx(id) {
            let (url, private) = (self.tabs[i].url.clone(), self.tabs[i].private);
            let url = pages::display(&url);
            let (group, session) = (self.tabs[i].group, self.tabs[i].session);
            self.activate(i);
            let n = self.open_in(&url, true, private, None, session);
            let new = self.tabs[n].id;
            self.set_tab_group(new, group);
        }
    }

    fn close_others(&mut self, id: u64) {
        self.close_find(false);
        let removed: Vec<u64> = self.tabs.iter().filter(|t| t.id != id && !t.pinned).map(|t| t.id).collect();
        for r in removed {
            self.forget_tab(r);
        }
        self.tabs.retain(|t| t.id == id || t.pinned);
        let i = self.tab_idx(id).unwrap_or(0);
        self.active = i;
        self.activate(i);
        self.normalise();
    }

    fn close_right(&mut self, id: u64) {
        self.close_find(false);
        let Some(i) = self.tab_idx(id) else { return };
        let active_id = self.tabs[self.active].id;
        for id in self.tabs[i + 1..].iter().map(|t| t.id).collect::<Vec<_>>() {
            self.forget_tab(id);
        }
        self.tabs.truncate(i + 1);
        match self.tab_idx(active_id) {
            Some(a) => self.active = a,
            None => {
                self.active = i;
                self.activate(i);
            }
        }
        self.normalise();
        self.session_dirty = true;
        self.chrome_dirty = true;
    }

    fn cycle_tab(&mut self, delta: isize) {
        let shown = self.visible_tabs();
        if let Some(at) = shown.iter().position(|&i| i == self.active) {
            let next = (at as isize + delta).rem_euclid(shown.len() as isize) as usize;
            self.activate(shown[next]);
        }
    }

    // ------------------------------------------------------------ navigation

    fn navigate_active(&mut self, input: &str) {
        let target = self.resolve_input(input);
        if target.is_empty() {
            return;
        }
        let idx = self.active;
        let Some(t) = self.tabs.get_mut(idx) else { return };
        t.url = target.clone();
        t.loading = true;
        t.favicon.clear();
        if let Some(wv) = &t.webview {
            let _ = wv.load_url(&target);
            let _ = wv.focus();
        } else {
            self.create_tab_webview(idx);
        }
        self.chrome_dirty = true;
        self.session_dirty = true;
    }

    fn with_active_webview(&self, f: impl FnOnce(&WebView)) {
        if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
            f(wv);
        }
    }

    fn set_zoom(&mut self, z: f64) {
        let z = ((z * 100.0).round() / 100.0).clamp(0.25, 5.0);
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.zoom = z;
            if let Some(wv) = &t.webview {
                let _ = wv.zoom(z);
            }
        }
        self.chrome_dirty = true;
        self.session_dirty = true;
    }

    fn zoom_step(&mut self, up: bool) {
        const STEPS: [f64; 15] = [0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 3.0, 5.0];
        let cur = self.active_tab().map(|t| t.zoom).unwrap_or(1.0);
        let next = if up {
            STEPS.iter().copied().find(|s| *s > cur + 0.001).unwrap_or(5.0)
        } else {
            STEPS.iter().rev().copied().find(|s| *s < cur - 0.001).unwrap_or(0.25)
        };
        self.set_zoom(next);
    }

    fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        self.apply_fullscreen();
    }

    fn apply_fullscreen(&mut self) {
        let on = self.fullscreen || self.html_fullscreen;
        self.window.set_fullscreen(if on { Some(Fullscreen::Borderless(None)) } else { None });
        self.layout();
    }

    fn focus_address(&self) {
        if let Some(c) = &self.chrome {
            let _ = c.focus();
            let _ = c.evaluate_script("window.jumpbox&&jumpbox.focusAddress()");
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(t) = self.active_tab() else { return };
        if !pages::is_web(&t.url) {
            return;
        }
        let (url, title) = (t.url.clone(), t.title.clone());
        if self.store.bookmarks.find_url(&url).is_some() {
            self.store.bookmarks.remove_url(&url);
        } else {
            self.store.bookmarks.add(&title, &url, "");
        }
        self.store.touch(Part::Bookmarks);
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    /// Show a sidebar panel. With `toggle`, asking for the panel that is already showing
    /// puts the sidebar back where it was: collapsed to the rail, or hidden.
    /// An empty panel name toggles the whole sidebar (toolbar button).
    fn open_sidebar(&mut self, panel: &str, toggle: bool) {
        let s = &mut self.store.settings;
        if panel.is_empty() {
            s.sidebar_open = !s.sidebar_open;
        } else if toggle && s.sidebar_open && !s.sidebar_collapsed && s.sidebar_panel == panel {
            if self.expanded_from_rail {
                s.sidebar_collapsed = true;
            } else {
                s.sidebar_open = false;
            }
        } else {
            self.expanded_from_rail = s.sidebar_open && s.sidebar_collapsed;
            s.sidebar_open = true;
            s.sidebar_collapsed = false;
            s.sidebar_panel = panel.to_string();
        }
        self.store.touch(Part::Settings);
        self.notes_sent = false;
        self.layout();
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    fn set_sidebar_collapsed(&mut self, collapsed: bool) {
        let s = &mut self.store.settings;
        s.sidebar_collapsed = collapsed;
        s.sidebar_open = true;
        self.expanded_from_rail = !collapsed;
        self.store.touch(Part::Settings);
        self.notes_sent = false;
        self.layout();
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    fn open_internal(&mut self, page: &str) {
        // Reuse an existing tab for settings / about.
        if let Some(i) = self.tabs.iter().position(|t| pages::page_of(&t.url).as_deref() == Some(page)) {
            self.activate(i);
        } else {
            self.open_tab(&format!("jumpbox://{page}"), true, false);
        }
    }

    // ------------------------------------------------------------ state for the UI

    fn tabs_json(&self) -> Vec<Value> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let display = pages::display(&t.url);
                let title = if !t.name.is_empty() {
                    t.name.clone()
                } else if pages::is_newtab(&t.url) {
                    "New Tab".to_string()
                } else if !t.title.is_empty() {
                    t.title.clone()
                } else {
                    display.clone()
                };
                json!({
                    "id": t.id, "title": title, "url": display, "favicon": t.favicon,
                    "loading": t.loading, "pinned": t.pinned, "private": t.private,
                    "sleeping": t.webview.is_none() && i != self.active,
                    "audible": t.audible, "muted": t.muted, "active": i == self.active,
                    "internal": pages::is_internal(&t.url) || t.url.is_empty(),
                    "session": self.session_json(t), "proxied": self.proxied(t),
                    // The toolbar fetches icons itself, outside the tab's session and proxy.
                    "noIcon": t.session.is_some() || self.proxied(t),
                    "group": t.group, "hidden": self.is_hidden(i),
                })
            })
            .collect()
    }

    fn chrome_state(&self) -> Value {
        let t = self.active_tab();
        let url = t.map(|t| t.url.clone()).unwrap_or_default();
        let shown_url = if pages::is_newtab(&url) { String::new() } else { pages::display(&url) };
        let sh = self.shield.borrow();
        let downloading = self.store.downloads.items.iter().filter(|d| d.status == "progress").count();
        let bar: Vec<Value> = if self.settings().show_bookmarks_bar {
            self.store
                .bookmarks
                .items
                .iter()
                .filter(|b| b.folder.is_empty())
                .map(|b| json!({"title": b.title, "url": b.url}))
                .collect()
        } else {
            vec![]
        };
        json!({
            "tabs": self.tabs_json(),
            "groups": self.groups_json(),
            "findOpen": self.find_open,
            "ask": self.ask_json(),
            "pwRow": self.pw_row(),
            "pwButton": self.pw_button(),
            "session": t.map(|t| self.session_json(t)),
            "proxied": t.is_some_and(|t| self.proxied(t)),
            "update": self.update_json(),
            "proxy": { "show": self.settings().testing_tools, "on": self.settings().proxy_active(),
                       "url": self.settings().proxy_url, "all": self.settings().proxy_everywhere() },
            "compact": self.settings().compact_toolbar,
            "url": shown_url,
            "secure": url.starts_with("https://"),
            "internal": pages::is_internal(&url),
            "loading": t.map(|t| t.loading).unwrap_or(false),
            "canBack": t.map(|t| t.can_back).unwrap_or(false),
            "canFwd": t.map(|t| t.can_fwd).unwrap_or(false),
            "zoom": t.map(|t| t.zoom).unwrap_or(1.0),
            "private": t.map(|t| t.private).unwrap_or(false),
            "bookmarked": self.store.bookmarks.find_url(&url).is_some(),
            "shield": {
                "enabled": sh.enabled,
                "site": shield::host_of(&url).unwrap_or_default(),
                "allowlisted": sh.is_allowlisted(&url),
                "blocked": t.map(|t| sh.blocked_in(t.id)).unwrap_or(0),
                "web": pages::is_web(&url),
            },
            "downloads": downloading,
            "theme": self.effective_theme(),
            "accent": self.settings().accent,
            "bookmarksBar": self.settings().show_bookmarks_bar,
            "bar": bar,
            "sidebarOpen": self.settings().sidebar_open,
            "panel": self.settings().sidebar_panel,
            "platform": if cfg!(windows) { "windows" } else { "linux" },
        })
    }

    fn sidebar_state(&mut self) -> Value {
        let tools = self.settings().testing_tools;
        let mut panel = self.settings().sidebar_panel.clone();
        if ["recon", "requests"].contains(&panel.as_str()) && !tools {
            panel = "tabs".into();
        }
        let mut v = json!({
            "tools": tools,
            "panel": panel,
            "theme": self.effective_theme(),
            "accent": self.settings().accent,
            "collapsed": self.settings().sidebar_collapsed,
            "width": self.settings().sidebar_width,
        });
        match panel.as_str() {
            "bookmarks" => {
                v["bookmarks"] = json!(self.store.bookmarks.items);
                if let Some(t) = self.active_tab() {
                    v["current"] = json!({"url": t.url, "title": t.title, "bookmarkable": pages::is_web(&t.url)});
                }
            }
            "history" => {
                v["query"] = json!(self.history_query);
                v["history"] = json!(self.store.history.query(&self.history_query, 300));
            }
            "downloads" => {
                let items: Vec<_> = self.store.downloads.items.iter().rev().collect();
                v["downloads"] = json!(items);
                v["dir"] = json!(self.store.download_dir().to_string_lossy());
            }
            "shield" => {
                let url = self.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                let tab_id = self.active_tab().map(|t| t.id).unwrap_or(0);
                let sh = self.shield.borrow();
                v["shield"] = json!({
                    "enabled": sh.enabled,
                    "cosmetic": sh.cosmetic,
                    "site": shield::host_of(&url).unwrap_or_default(),
                    "web": pages::is_web(&url),
                    "allowlisted": sh.is_allowlisted(&url),
                    "blocked": sh.blocked_in(tab_id),
                    "total": self.store.stats.total_blocked + sh.unsaved_blocked,
                    "rules": sh.rule_count,
                    "status": sh.status,
                    "updating": sh.updating,
                    "countsAll": cfg!(windows),
                });
            }
            "notes" => {
                if !self.notes_sent {
                    v["notes"] = json!(self.store.notes);
                    self.notes_sent = true;
                }
            }
            "recon" => v["recon"] = self.recon_json(),
            "requests" => v["requests"] = self.requests_json(),
            "tabs" => {
                v["tabs"] = json!(self.tabs_json());
                v["groups"] = json!(self.groups_json());
            }
            _ => {}
        }
        v
    }

    /// Send state to the toolbar / sidebar. Identical states are skipped, and updates
    /// that only bump the blocked counter are rate-limited.
    fn push_ui(&mut self) {
        self.recon_refresh(false);
        self.sync_requests();
        let counter_due = self.counter_dirty && self.last_chrome_push.elapsed() >= COUNTER_INTERVAL;
        if self.chrome_dirty || counter_due {
            self.chrome_dirty = false;
            self.counter_dirty = false;
            self.last_chrome_push = Instant::now();
            let state = self.chrome_state().to_string();
            if state != self.last_chrome_state {
                if let Some(c) = &self.chrome {
                    let _ = c.evaluate_script(&format!("window.jumpbox&&jumpbox.update({state})"));
                }
                self.last_chrome_state = state;
            }
            if self.settings().sidebar_panel == "shield" {
                self.sidebar_dirty = true;
            }
        }
        if self.sidebar_dirty && self.settings().sidebar_open && self.sidebar.is_some() {
            self.sidebar_dirty = false;
            let state = self.sidebar_state().to_string();
            if state != self.last_sidebar_state {
                if let Some(s) = &self.sidebar {
                    let _ = s.evaluate_script(&format!("window.jumpbox&&jumpbox.update({state})"));
                }
                self.last_sidebar_state = state;
            }
        }
    }

    /// When the event loop should wake next: soon if a throttled update is waiting.
    fn next_wake(&self) -> Instant {
        let mut tick = Instant::now() + Duration::from_secs(1);
        if let Some((at, _)) = self.reopen {
            tick = tick.min(at);
        }
        if self.counter_dirty {
            (self.last_chrome_push + COUNTER_INTERVAL).min(tick)
        } else {
            tick
        }
    }

    fn reply_to_tab(&self, tab: u64, func: &str, data: &Value) {
        if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
            let _ = wv.evaluate_script(&format!("window.jumpbox&&jumpbox.{func}({data})"));
        }
    }

    fn newtab_data(&self, tab: u64) -> Value {
        let set = self.settings();
        let hidden = &set.newtab_hidden;
        let tile = |url: &str, title: &str| json!({"url": url, "title": title});
        let bookmarks: Vec<Value> = self
            .store
            .bookmarks
            .items
            .iter()
            .filter(|b| b.folder.is_empty() && !hidden.contains(&b.url))
            .take(12)
            .map(|b| tile(&b.url, &b.title))
            .collect();
        let top: Vec<Value> = self
            .store
            .history
            .top_sites(8, hidden)
            .into_iter()
            .map(|e| tile(&e.url, &e.title))
            .collect();
        // The file's mtime busts the page cache whenever a new image is uploaded.
        let file_stamp = storage::wallpaper_file()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64);
        let wp = set.wallpaper.as_str();
        let (kind, value) = if let Some(p) = wp.strip_prefix("preset:") {
            ("preset", p.to_string())
        } else if wp.starts_with("file:") {
            ("image", format!("/wallpaper?v={}", file_stamp.unwrap_or(0)))
        } else if !wp.is_empty() {
            ("image", wp.to_string())
        } else {
            ("none", String::new())
        };
        let blocked = self.store.stats.total_blocked + self.shield.borrow().unsaved_blocked;
        json!({
            "theme": self.effective_theme(),
            "accent": set.accent,
            "top": top,
            "bookmarks": bookmarks,
            "blocked": blocked,
            "engine": set.search_engine,
            "private": self.tab_idx(tab).map(|i| self.tabs[i].private).unwrap_or(false),
            "show": { "shortcuts": set.newtab_shortcuts, "clock": set.newtab_clock, "stats": set.newtab_stats },
            "hiddenCount": hidden.len(),
            "wallpaper": { "setting": set.wallpaper, "kind": kind, "value": value,
                           "dim": set.wallpaper_dim, "blur": set.wallpaper_blur,
                           "hasFile": file_stamp.is_some(), "fileStamp": file_stamp.unwrap_or(0) },
        })
    }

    /// Ask open new-tab / settings pages to re-request their data.
    fn refresh_internal_pages(&self) {
        for t in &self.tabs {
            if matches!(pages::page_of(&t.url).as_deref(), Some("newtab") | Some("settings")) {
                if let Some(wv) = &t.webview {
                    let _ = wv.evaluate_script("window.jumpbox&&jumpbox.refresh&&jumpbox.refresh()");
                }
            }
        }
    }

    /// Store an uploaded wallpaper (a data: URL from the page's file picker) in the profile.
    fn save_wallpaper(&mut self, data_url: &str) -> Result<(), String> {
        use base64::Engine as _;
        let (meta, b64) = data_url.split_once(',').ok_or("not an image")?;
        let mime = meta
            .strip_prefix("data:")
            .and_then(|m| m.strip_suffix(";base64"))
            .ok_or("not an image")?;
        let ext = match mime {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            "image/avif" => "avif",
            "image/bmp" => "bmp",
            other => return Err(format!("unsupported type {other}")),
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64.trim())
            .map_err(|e| e.to_string())?;
        if bytes.len() > 40 * 1024 * 1024 {
            return Err("larger than 40 MB".into());
        }
        let dir = self.store.dir().to_path_buf();
        let tmp = dir.join("wallpaper.tmp");
        std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
        if let Some(old) = storage::wallpaper_file() {
            let _ = std::fs::remove_file(old);
        }
        std::fs::rename(&tmp, dir.join(format!("wallpaper.{ext}"))).map_err(|e| e.to_string())?;
        let mut s = self.settings().clone();
        s.wallpaper = format!("file:{}", storage::now_secs());
        self.apply_settings(s);
        Ok(())
    }

    fn reply_cosmetic(&self, tab: u64, css: &str) {
        if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
            let _ = wv.evaluate_script(&format!("window.__jumpboxCss&&__jumpboxCss({})", json!(css)));
        }
    }

    fn suggestions(&self, q: &str) -> Value {
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return json!([]);
        }
        let mut out: Vec<(i64, String, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let score = |url: &str, title: &str, base: i64| -> Option<i64> {
            let u = url.to_lowercase();
            let bare = u.trim_start_matches("https://").trim_start_matches("http://").trim_start_matches("www.");
            if bare.starts_with(&q) {
                Some(base + 1000)
            } else if u.contains(&q) || title.to_lowercase().contains(&q) {
                Some(base)
            } else {
                None
            }
        };
        for b in &self.store.bookmarks.items {
            if let Some(s) = score(&b.url, &b.title, 500) {
                if seen.insert(b.url.clone()) {
                    out.push((s, b.url.clone(), b.title.clone()));
                }
            }
        }
        for h in self.store.history.entries.iter().rev().take(5000) {
            if let Some(s) = score(&h.url, &h.title, h.visits.min(400) as i64) {
                if seen.insert(h.url.clone()) {
                    out.push((s, h.url.clone(), h.title.clone()));
                }
            }
        }
        out.sort_by(|a, b| b.0.cmp(&a.0));
        json!(out.into_iter().take(8).map(|(_, u, t)| json!({"url": u, "title": t})).collect::<Vec<_>>())
    }

    // ------------------------------------------------------------ native menus

    fn popup(&mut self, menu: muda::Menu, x: f64, y: f64) {
        use muda::ContextMenu;
        let pos: muda::dpi::Position = muda::dpi::LogicalPosition::new(x, y).into();
        #[cfg(windows)]
        unsafe {
            use tao::platform::windows::WindowExtWindows;
            menu.show_context_menu_for_hwnd(self.window.hwnd(), Some(pos));
        }
        #[cfg(target_os = "linux")]
        {
            use gtk::prelude::Cast;
            use tao::platform::unix::WindowExtUnix;
            menu.show_context_menu_for_gtk_window(self.window.gtk_window().upcast_ref::<gtk::Window>(), Some(pos));
        }
        self.ctx_menu = Some(menu);
    }

    fn tab_menu(&mut self, id: u64, x: f64, y: f64) {
        use muda::{Menu, MenuItem, PredefinedMenuItem, Submenu};
        let Some(i) = self.tab_idx(id) else { return };
        let t = &self.tabs[i];
        let item = |action: &str, text: &str, accel: &str, enabled: bool| {
            MenuItem::with_id(format!("tab:{action}:{id}"), label(text, accel), enabled, None)
        };
        let group_menu = Submenu::new("Add to group", true);
        let _ = group_menu.append(&item("group_new", "New group…", "", true));
        for g in &self.groups {
            let _ = group_menu.append(&item(&format!("group_{}", g.id), &g.label(), "", t.group != Some(g.id)));
        }
        let menu = Menu::new();
        let _ = menu.append_items(&[
            &item("new", "New tab to the right", "", true),
            &PredefinedMenuItem::separator(),
            &item("reload", "Reload", "", true),
            &item("duplicate", "Duplicate", "", true),
            &item("pin", if t.pinned { "Unpin tab" } else { "Pin tab" }, "", true),
            &item("mute", if t.muted { "Unmute tab" } else { "Mute tab" }, "", true),
            &item("bookmark", "Bookmark tab", "", pages::is_web(&t.url)),
            &item("rename", "Rename tab…", "", true),
            &group_menu,
            &item("ungroup", "Remove from group", "", t.group.is_some()),
            &PredefinedMenuItem::separator(),
        ]);
        if self.settings().testing_tools {
            let _ = menu.append(&item("isolate", "Open in a new isolated session", "", !t.private));
        }
        if let Some(s) = self.session(t.session) {
            let _ = menu.append(&item("session_rename", &format!("Rename session “{}”…", s.name), "", true));
        }
        let _ = menu.append_items(&[
            &item("sleep", "Sleep tab (free its memory)", "", i != self.active && t.webview.is_some()),
            &item("sleep_others", "Sleep other tabs", "", self.tabs.iter().enumerate().any(|(j, o)| j != i && o.webview.is_some())),
            &PredefinedMenuItem::separator(),
            &item("close", "Close", "Ctrl+W", true),
            &item("close_others", "Close other tabs", "", self.tabs.len() > 1),
            &item("close_right", "Close tabs to the right", "", i + 1 < self.tabs.len()),
            &PredefinedMenuItem::separator(),
            &item("reopen", "Reopen closed tab", "Ctrl+Shift+T", !self.store.session.closed.is_empty()),
        ]);
        self.popup(menu, x, y);
    }

    fn main_menu(&mut self, x: f64, y: f64) {
        use muda::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
        let item = |action: &str, text: &str, accel: &str| {
            MenuItem::with_id(format!("main:{action}"), label(text, accel), true, None)
        };
        let zoom = self.active_tab().map(|t| t.zoom).unwrap_or(1.0);
        let zoom_in = item("zoom_in", "Zoom in", "Ctrl++");
        let zoom_out = item("zoom_out", "Zoom out", "Ctrl+-");
        let zoom_reset = item("zoom_reset", "Reset zoom", "Ctrl+0");
        let zoom_menu = Submenu::with_items(
            format!("Zoom ({:.0}%)", zoom * 100.0),
            true,
            &[&zoom_in, &zoom_out, &zoom_reset],
        );
        let bm_bar = CheckMenuItem::with_id(
            "main:bookmarks_bar",
            label("Show bookmarks bar", "Ctrl+Shift+B"),
            true,
            self.settings().show_bookmarks_bar,
            None,
        );
        let compact =
            CheckMenuItem::with_id("main:compact", "Hide toolbar buttons", true, self.settings().compact_toolbar, None);
        let adblock = CheckMenuItem::with_id("main:adblock", "Ad blocker", true, self.shield.borrow().enabled, None);
        let menu = Menu::new();
        let _ = menu.append(&item("palette", "Command palette", "Ctrl+K"));
        if !cfg!(windows) {
            let _ = menu.append(&item("find", "Find in page", "Ctrl+F"));
        }
        let _ = menu.append_items(&[
            &PredefinedMenuItem::separator(),
            &item("new_tab", "New tab", "Ctrl+T"),
            &item("new_private", "New private tab", "Ctrl+Shift+N"),
        ]);
        let tools = self.settings().testing_tools;
        if tools {
            let _ = menu.append(&item("isolated", "New isolated tab", ""));
        }
        let _ = menu.append_items(&[
            &item("reopen", "Reopen closed tab", "Ctrl+Shift+T"),
            &PredefinedMenuItem::separator(),
            &item("bookmarks", "Bookmarks", "Ctrl+B"),
            &item("history", "History", "Ctrl+H"),
            &item("downloads", "Downloads", "Ctrl+J"),
            &item("notes", "Notes", ""),
            &item("passwords", "Passwords", ""),
            &bm_bar,
            &compact,
            &PredefinedMenuItem::separator(),
            &adblock,
        ]);
        if tools {
            let text = format!("Proxy ({})", self.settings().proxy_url.trim_start_matches("http://"));
            let _ = menu.append(&CheckMenuItem::with_id("main:proxy", text, true, self.settings().proxy_active(), None));
        }
        {
            let levels = Submenu::new("Security level", true);
            for l in isolate::LEVELS {
                let text = l[..1].to_uppercase() + &l[1..];
                let on = self.settings().level() == l;
                let _ = levels.append(&CheckMenuItem::with_id(format!("main:level_{l}"), text, true, on, None));
            }
            let _ = menu.append(&levels);
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        if let Ok(z) = zoom_menu {
            let _ = menu.append(&z);
        }
        let _ = menu.append_items(&[
            &item("print", "Print…", "Ctrl+P"),
            &item("devtools", "Developer tools", "F12"),
            &item("fullscreen", "Full screen", "F11"),
            &PredefinedMenuItem::separator(),
            &item("settings", "Settings", "Ctrl+,"),
            &item("about", "About Jumpbox", ""),
            &PredefinedMenuItem::separator(),
            &item("quit", "Quit", ""),
        ]);
        self.popup(menu, x, y);
    }

    /// Returns true when the app should quit.
    fn on_menu(&mut self, id: &str) -> bool {
        let parts: Vec<&str> = id.split(':').collect();
        match parts.as_slice() {
            ["tab", action, tid] => {
                let tid: u64 = tid.parse().unwrap_or(0);
                match *action {
                    "new" => {
                        let Some(i) = self.tab_idx(tid) else { return false };
                        self.activate(i);
                        let (group, session) = (self.tabs[i].group, self.tabs[i].session);
                        let n = self.open_in("", true, false, None, session);
                        let new = self.tabs[n].id;
                        self.set_tab_group(new, group);
                    }
                    "reload" => {
                        if let Some(wv) = self.tab_idx(tid).and_then(|i| self.tabs[i].webview.as_ref()) {
                            let _ = wv.reload();
                        }
                    }
                    "duplicate" => self.duplicate_tab(tid),
                    "pin" => self.toggle_pin(tid),
                    "mute" => self.toggle_mute(tid),
                    "bookmark" => {
                        if let Some(i) = self.tab_idx(tid) {
                            let (u, t) = (self.tabs[i].url.clone(), self.tabs[i].title.clone());
                            if self.store.bookmarks.find_url(&u).is_none() {
                                self.store.bookmarks.add(&t, &u, "");
                                self.store.touch(Part::Bookmarks);
                                self.chrome_dirty = true;
                                self.sidebar_dirty = true;
                            }
                        }
                    }
                    "sleep" => {
                        if let Some(i) = self.tab_idx(tid) {
                            self.sleep_tab(i);
                        }
                    }
                    "sleep_others" => {
                        // Keep the clicked tab and the visible one awake.
                        let keep = self.tab_idx(tid);
                        for i in 0..self.tabs.len() {
                            if Some(i) != keep && !self.tabs[i].audible {
                                self.sleep_tab(i);
                            }
                        }
                    }
                    "close" => self.close_tab_id(tid),
                    "close_others" => self.close_others(tid),
                    "close_right" => self.close_right(tid),
                    "reopen" => self.reopen_closed(),
                    "rename" => {
                        if let Some(i) = self.tab_idx(tid) {
                            let t = &self.tabs[i];
                            let cur = if t.name.is_empty() { t.title.clone() } else { t.name.clone() };
                            self.prompt(&format!("tab_rename:{tid}"), "Name this tab (empty = page title)", &cur);
                        }
                    }
                    "isolate" => {
                        if let Some(i) = self.tab_idx(tid) {
                            let url = pages::display(&self.tabs[i].url);
                            self.open_isolated(&url, None);
                        }
                    }
                    "session_rename" => {
                        let s = self.tab_idx(tid).and_then(|i| self.session(self.tabs[i].session)).cloned();
                        if let Some(s) = s {
                            self.prompt(&format!("session_rename:{}", s.id), "Name this session", &s.name);
                        }
                    }
                    "ungroup" => self.set_tab_group(tid, None),
                    "group_new" => self.prompt(&format!("group_new:{tid}"), "Name the new group", ""),
                    a => {
                        if let Some(g) = a.strip_prefix("group_").and_then(|g| g.parse().ok()) {
                            self.set_tab_group(tid, Some(g));
                        }
                    }
                }
            }
            ["pw", rest @ ..] => self.on_pw_menu(&rest.join(":")),
            ["main", "passwords"] => self.open_internal("passwords"),
            ["group", action, gid] => self.group_action(action, gid.parse().unwrap_or(0)),
            ["main", action] => match *action {
                "palette" => self.toggle_palette(),
                "isolated" => self.open_isolated("", None),
                "update" => return self.update_action(),
                "proxy" => self.toggle_proxy(),
                "level_basic" => self.set_level("basic"),
                "level_standard" => self.set_level("standard"),
                "level_strict" => self.set_level("strict"),
                "find" => self.open_find(),
                "tabs" | "shield" | "recon" | "requests" => self.open_sidebar(action, false),
                "back" => return self.shortcut("A-ArrowLeft"),
                "forward" => return self.shortcut("A-ArrowRight"),
                "reload" => return self.shortcut("F5"),
                "home" => return self.shortcut("A-Home"),
                "bookmark" => self.toggle_bookmark(),
                "site_ads" => self.toggle_site_allow(),
                "compact" => {
                    self.store.settings.compact_toolbar = !self.store.settings.compact_toolbar;
                    self.store.touch(Part::Settings);
                    self.refresh_internal_pages();
                    self.chrome_dirty = true;
                }
                "new_tab" => {
                    self.open_tab("", true, false);
                }
                "new_private" => {
                    self.open_tab("", true, true);
                }
                "reopen" => self.reopen_closed(),
                "bookmarks" | "history" | "downloads" | "notes" => self.open_sidebar(action, false),
                "bookmarks_bar" => {
                    self.store.settings.show_bookmarks_bar = !self.store.settings.show_bookmarks_bar;
                    self.store.touch(Part::Settings);
                    self.layout();
                    self.chrome_dirty = true;
                }
                "adblock" => {
                    let on = !self.shield.borrow().enabled;
                    self.set_adblock(on);
                }
                "zoom_in" => self.zoom_step(true),
                "zoom_out" => self.zoom_step(false),
                "zoom_reset" => self.set_zoom(1.0),
                "print" => self.with_active_webview(|w| {
                    let _ = w.print();
                }),
                "devtools" => self.with_active_webview(|w| w.open_devtools()),
                "fullscreen" => self.toggle_fullscreen(),
                "settings" => self.open_internal("settings"),
                "about" => self.open_internal("about"),
                "quit" => return true,
                _ => {}
            },
            _ => {}
        }
        false
    }

    /// Open links handed to us by the OS / another launch. Only the last one is
    /// switched to (showing and hiding webviews in the same instant confuses GTK).
    fn open_many(&mut self, urls: &[String]) {
        let targets: Vec<String> = urls.iter().map(|u| self.resolve_input(u)).filter(|t| !t.is_empty()).collect();
        let n = targets.len();
        let start = self.active + 1;
        for (i, t) in targets.iter().enumerate() {
            // Keep them in the order they were given.
            self.open_tab_at(t, i + 1 == n, false, Some(start + i));
        }
        // WebKitGTK can skip the first paint of a view that is created and shown in the
        // same instant; a hide/show once its page has loaded forces it.
        if cfg!(target_os = "linux") && n > 0 {
            self.repaint_on_load = self.tabs.get(self.active).map(|t| t.id);
        }
    }

    /// Unload a background tab's page (its web process exits). It reloads when selected.
    fn sleep_tab(&mut self, i: usize) {
        if i == self.active {
            return;
        }
        if let Some(t) = self.tabs.get_mut(i) {
            if t.webview.take().is_some() {
                t.suspended = false;
                t.loading = false;
                #[cfg(target_os = "linux")]
                self.net.borrow_mut().forget(t.id);
                self.chrome_dirty = true;
            }
        }
    }

    fn toggle_mute(&mut self, id: u64) {
        if let Some(i) = self.tab_idx(id) {
            let t = &mut self.tabs[i];
            t.muted = !t.muted;
            if let Some(wv) = &t.webview {
                #[cfg(windows)]
                win::set_muted(wv, t.muted);
                #[cfg(target_os = "linux")]
                lin::set_muted(wv, t.muted);
            }
            self.chrome_dirty = true;
        }
    }

    // ------------------------------------------------------------ ad blocker

    /// Add/remove the request hook on every live tab to match the blocker state.
    fn sync_blocking(&self) {
        #[cfg(windows)]
        {
            for t in &self.tabs {
                if let Some(wv) = &t.webview {
                    let on = self.shield.borrow().wants_requests(t.id) || self.log.borrow().recording;
                    win::set_blocking(wv, on);
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            use wry::WebViewExtUnix;
            for (slot, wv) in [&self.chrome, &self.sidebar].into_iter().enumerate() {
                if let Some(wv) = wv {
                    self.filter_ui(wv, slot as u64, false);
                }
            }
            for t in &self.tabs {
                if let Some(wv) = &t.webview {
                    let want = self.shield.borrow().wants_filter(t.id, &t.url);
                    self.net.borrow_mut().sync(t.id, &wv.webview(), want);
                }
            }
        }
    }

    fn set_adblock(&mut self, on: bool) {
        let changed = self.shield.borrow().enabled != on;
        self.shield.borrow_mut().enabled = on;
        if changed {
            self.sync_blocking();
        }
        self.store.settings.adblock_enabled = on;
        self.store.touch(Part::Settings);
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
        if on {
            self.maybe_refresh_lists();
        }
    }

    fn toggle_site_allow(&mut self) {
        let Some(url) = self.active_tab().map(|t| t.url.clone()) else { return };
        let Some(host) = shield::host_of(&url) else { return };
        let allowed = self.shield.borrow().is_allowlisted(&url);
        let list = &mut self.store.settings.allowlist;
        if allowed {
            list.retain(|h| !(host == *h || host.ends_with(&format!(".{h}"))));
        } else {
            list.push(host);
        }
        self.store.settings.sanitize();
        self.shield.borrow_mut().set_allowlist(self.store.settings.allowlist.clone());
        self.store.touch(Part::Settings);
        self.with_active_webview(|w| {
            let _ = w.reload();
        });
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    fn refresh_lists(&mut self, force: bool) {
        {
            let mut sh = self.shield.borrow_mut();
            if sh.updating {
                return;
            }
            sh.updating = true;
            sh.status = "Updating filter lists…".into();
        }
        self.sidebar_dirty = true;
        let proxy = Mutex::new(self.proxy.clone());
        let hours = self.settings().list_update_hours as u64;
        shield::spawn_refresh(
            self.settings().filter_lists.clone(),
            self.adblock_dir.clone(),
            Duration::from_secs(hours * 3600),
            force,
            move |res| {
                if let Ok(p) = proxy.lock() {
                    let _ = p.send_event(UserEvent::ShieldReady(res));
                }
            },
        );
    }

    fn maybe_refresh_lists(&mut self) {
        let hours = self.settings().list_update_hours as u64;
        if self.settings().adblock_enabled
            && shield::needs_refresh(&self.settings().filter_lists, &self.adblock_dir, Duration::from_secs(hours * 3600))
        {
            self.refresh_lists(false);
        }
    }

    // ------------------------------------------------------------ settings

    fn apply_settings(&mut self, mut new: Settings) {
        new.sanitize();
        // The sidebar state is owned by the UI, not the settings page.
        new.sidebar_open = self.store.settings.sidebar_open;
        new.sidebar_collapsed = self.store.settings.sidebar_collapsed;
        new.sidebar_panel = self.store.settings.sidebar_panel.clone();
        new.sidebar_width = self.store.settings.sidebar_width;
        new.newtab_hidden = self.store.settings.newtab_hidden.clone();
        new.site_permissions = self.store.settings.site_permissions.clone();
        let old = std::mem::replace(&mut self.store.settings, new);
        let s = self.store.settings.clone();
        {
            let mut sh = self.shield.borrow_mut();
            sh.enabled = s.adblock_enabled;
            sh.cosmetic = s.cosmetic_filtering;
            sh.set_allowlist(s.allowlist.clone());
        }
        if old.adblock_enabled != s.adblock_enabled {
            self.sync_blocking();
        }
        let lists_changed =
            serde_json::to_string(&old.filter_lists).ok() != serde_json::to_string(&s.filter_lists).ok();
        if lists_changed || old.list_update_hours != s.list_update_hours || (!old.adblock_enabled && s.adblock_enabled) {
            self.maybe_refresh_lists();
        }
        if old.theme != s.theme {
            self.apply_theme();
        }
        #[cfg(windows)]
        if old.theme != s.theme {
            for t in &self.tabs {
                if let Some(wv) = &t.webview {
                    win::set_theme(wv, &s.theme);
                }
            }
        }
        #[cfg(target_os = "linux")]
        if old.third_party_cookies != s.third_party_cookies {
            for t in &self.tabs {
                if let Some(wv) = &t.webview {
                    lin::apply_cookie_policy(wv, s.third_party_cookies);
                }
            }
        }
        if old.https_only != s.https_only {
            self.sync_https(None);
        }
        let route = |s: &Settings| (s.proxy_active(), s.proxy_url.clone(), s.proxy_everywhere(), s.proxy_trust, cfg!(windows) && s.third_party_cookies);
        if route(&old) != route(&s) {
            self.sync_proxy();
        }
        if old.show_bookmarks_bar != s.show_bookmarks_bar || old.sidebar_width != s.sidebar_width {
            self.layout();
        }
        self.store.touch(Part::Settings);
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
        #[cfg(target_os = "linux")]
        {
            let dir = self.store.download_dir();
            *self.download_dir_cell.borrow_mut() = dir;
        }
        self.refresh_internal_pages();
        let look = json!({ "theme": self.effective_theme(), "accent": s.accent });
        for t in &self.tabs {
            if pages::is_internal(&t.url) {
                if let Some(wv) = &t.webview {
                    let _ = wv.evaluate_script(&format!("window.applyLook&&applyLook({look})"));
                }
            }
        }
    }

    fn clear_data(&mut self, what: &str) {
        match what {
            "history" => {
                self.store.history.entries.clear();
                self.store.touch(Part::History);
            }
            "browsing" => {
                // Cookies, cache, local storage... for the whole (non-private) profile.
                if let Some(c) = &self.chrome {
                    let _ = c.clear_all_browsing_data();
                }
                for t in self.tabs.iter().filter(|t| t.session.is_some()) {
                    if let Some(wv) = &t.webview {
                        let _ = wv.clear_all_browsing_data();
                    }
                }
            }
            "downloads" => {
                self.store.downloads.items.retain(|d| d.status == "progress");
                self.store.touch(Part::Downloads);
            }
            "closed" => {
                self.store.session.closed.clear();
                self.session_dirty = true;
            }
            "all" => {
                for w in ["history", "browsing", "downloads", "closed"] {
                    self.clear_data(w);
                }
            }
            _ => {}
        }
        self.sidebar_dirty = true;
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------ keyboard

    /// Returns true when the app should quit.
    fn shortcut(&mut self, k: &str) -> bool {
        match k {
            "C-t" | "C-n" => {
                self.open_tab("", true, false);
            }
            "C-S-n" => {
                self.open_tab("", true, true);
            }
            "C-w" => self.close_tab(self.active),
            "C-S-t" => self.reopen_closed(),
            "C-Tab" | "C-PageDown" => self.cycle_tab(1),
            "C-S-Tab" | "C-PageUp" => self.cycle_tab(-1),
            "C-l" | "A-d" | "C-e" => self.focus_address(),
            "C-k" | "C-S-p" => self.toggle_palette(),
            "C-f" => self.open_find(),
            "C-g" | "F3" => self.find_step(true),
            "C-S-g" | "S-F3" => self.find_step(false),
            "C-d" => self.toggle_bookmark(),
            "C-h" => self.open_sidebar("history", true),
            "C-b" => self.open_sidebar("bookmarks", true),
            "C-j" => self.open_sidebar("downloads", true),
            "C-S-b" => return self.on_menu("main:bookmarks_bar"),
            "C-=" | "C-+" | "C-S-+" | "C-S-=" => self.zoom_step(true),
            "C--" => self.zoom_step(false),
            "C-0" => self.set_zoom(1.0),
            "F11" => self.toggle_fullscreen(),
            "F12" | "C-S-i" => self.with_active_webview(|w| w.open_devtools()),
            "F5" | "C-r" => self.with_active_webview(|w| {
                let _ = w.reload();
            }),
            "A-ArrowLeft" => self.with_active_webview(|w| {
                let _ = w.go_back();
            }),
            "A-ArrowRight" => self.with_active_webview(|w| {
                let _ = w.go_forward();
            }),
            "C-p" => self.with_active_webview(|w| {
                let _ = w.print();
            }),
            "A-Home" => {
                let home = self.settings().homepage.clone();
                self.navigate_active(&home);
            }
            "C-," => self.open_internal("settings"),
            "C-9" => {
                if let Some(&last) = self.visible_tabs().last() {
                    self.activate(last);
                }
            }
            "Escape" => {
                if self.fullscreen {
                    self.toggle_fullscreen();
                }
            }
            _ => {
                if let Some(n) = k.strip_prefix("C-").and_then(|d| d.parse::<usize>().ok()) {
                    if let (true, Some(&i)) = ((1..=8).contains(&n), self.visible_tabs().get(n.wrapping_sub(1))) {
                        self.activate(i);
                    }
                }
            }
        }
        false
    }

    // ------------------------------------------------------------ IPC

    /// Messages from the toolbar. Returns true when the app should quit.
    fn on_chrome_ipc(&mut self, body: &str) -> bool {
        let Ok(m) = serde_json::from_str::<Value>(body) else { return false };
        match str_of(&m, "cmd") {
            "ready" => {
                self.last_chrome_state.clear();
                self.chrome_dirty = true;
            }
            "permission" => self.answer_permission(u64_of(&m, "id"), str_of(&m, "answer")),
            "pw_row" => self.on_pw_row(&m),
            "pw_fill" => self.fill_clicked(f64_of(&m, "x"), f64_of(&m, "y")),
            "navigate" => {
                let input = str_of(&m, "input").to_string();
                self.navigate_active(&input);
            }
            "open" => {
                let url = str_of(&m, "url").to_string();
                if bool_of(&m, "newTab") {
                    let target = self.resolve_input(&url);
                    self.open_tab(&target, !bool_of(&m, "background"), false);
                } else {
                    self.navigate_active(&url);
                }
            }
            "back" => self.with_active_webview(|w| {
                let _ = w.go_back();
            }),
            "forward" => self.with_active_webview(|w| {
                let _ = w.go_forward();
            }),
            "reload" => self.with_active_webview(|w| {
                let _ = w.reload();
            }),
            "stop" => self.with_active_webview(|w| {
                let _ = w.evaluate_script("window.stop()");
            }),
            "home" => {
                let home = self.settings().homepage.clone();
                self.navigate_active(&home);
            }
            "new_tab" => {
                self.open_tab("", true, bool_of(&m, "private"));
            }
            "select_tab" => {
                if let Some(i) = self.tab_idx(u64_of(&m, "id")) {
                    self.activate(i);
                }
            }
            "close_tab" => self.close_tab_id(u64_of(&m, "id")),
            "move_tab" => self.move_tab(u64_of(&m, "id"), u64_of(&m, "to") as usize, m.get("group").and_then(Value::as_u64)),
            "mute_tab" => self.toggle_mute(u64_of(&m, "id")),
            "tab_menu" => self.tab_menu(u64_of(&m, "id"), f64_of(&m, "x"), f64_of(&m, "y")),
            "update" => return self.update_action(),
            "proxy" => self.toggle_proxy(),
            "group_menu" => self.group_menu(u64_of(&m, "id"), f64_of(&m, "x"), f64_of(&m, "y")),
            "group_toggle" => self.toggle_group(u64_of(&m, "id")),
            "group_tab" => self.set_tab_group(u64_of(&m, "id"), Some(u64_of(&m, "group"))),
            "find" => {
                let q = str_of(&m, "q").to_string();
                self.find(&q);
            }
            "find_step" => self.find_step(!bool_of(&m, "back")),
            "find_close" => self.close_find(true),
            "main_menu" => self.main_menu(f64_of(&m, "x"), f64_of(&m, "y")),
            "sidebar" => {
                let panel = str_of(&m, "panel").to_string();
                self.open_sidebar(&panel, true);
            }
            "bookmark" => self.toggle_bookmark(),
            "zoom_reset" => self.set_zoom(1.0),
            "suggest" => {
                let s = self.suggestions(str_of(&m, "q"));
                if let Some(c) = &self.chrome {
                    let _ = c.evaluate_script(&format!("window.jumpbox&&jumpbox.suggest({s})"));
                }
            }
            "key" => return self.shortcut(str_of(&m, "k")),
            "focus_content" => self.with_active_webview(|w| {
                let _ = w.focus();
            }),
            _ => {}
        }
        false
    }

    /// Messages from the sidebar. Returns true when the app should quit.
    fn on_sidebar_ipc(&mut self, body: &str) -> bool {
        let Ok(m) = serde_json::from_str::<Value>(body) else { return false };
        match str_of(&m, "cmd") {
            "ready" => {
                self.notes_sent = false;
                self.last_sidebar_state.clear();
            }
            "panel" => {
                let p = str_of(&m, "panel").to_string();
                self.open_sidebar(&p, false);
            }
            "recon_refresh" => self.recon_refresh(true),
            "requests_clear" => {
                if let Some(t) = self.active_tab() {
                    self.log.borrow_mut().clear(t.id);
                }
            }
            "requests_keep" => self.log.borrow_mut().keep = bool_of(&m, "on"),
            "requests_reload" => self.with_active_webview(|w| {
                let _ = w.reload();
            }),
            "request" => {
                let d = self.request_detail(u64_of(&m, "id"));
                if let Some(s) = &self.sidebar {
                    let _ = s.evaluate_script(&format!("window.jumpbox&&jumpbox.detail({d})"));
                }
                return false;
            }
            "request_copy" => {
                self.copy_curl(u64_of(&m, "id"), bool_of(&m, "cookies"));
                return false;
            }
            "recon_copy" => {
                self.recon_copy();
                return false;
            }
            "collapse" => self.set_sidebar_collapsed(bool_of(&m, "on")),
            "resize" => {
                let w = (f64_of(&m, "w").round() as u32).clamp(220, 700);
                if w != self.store.settings.sidebar_width {
                    self.store.settings.sidebar_width = w;
                    self.store.touch(Part::Settings);
                    self.layout();
                }
                return false;
            }
            "close" => {
                self.store.settings.sidebar_open = false;
                self.store.touch(Part::Settings);
                self.layout();
            }
            "open" => {
                let url = str_of(&m, "url").to_string();
                if bool_of(&m, "newTab") {
                    self.open_tab(&url, true, false);
                } else {
                    self.navigate_active(&url);
                }
            }
            "select_tab" => {
                if let Some(i) = self.tab_idx(u64_of(&m, "id")) {
                    self.activate(i);
                }
            }
            "close_tab" => self.close_tab_id(u64_of(&m, "id")),
            "group_toggle" => self.toggle_group(u64_of(&m, "id")),
            "add_bookmark" => {
                let (title, url, folder) = (str_of(&m, "title"), str_of(&m, "url"), str_of(&m, "folder"));
                if pages::is_web(&url) && self.store.bookmarks.find_url(url).is_none() {
                    self.store.bookmarks.add(title, url, folder.trim());
                    self.store.touch(Part::Bookmarks);
                }
            }
            "edit_bookmark" => {
                let id = u64_of(&m, "id");
                if let Some(b) = self.store.bookmarks.items.iter_mut().find(|b| b.id == id) {
                    b.title = str_of(&m, "title").to_string();
                    let url = str_of(&m, "url");
                    if pages::is_web(&url) {
                        b.url = url.to_string();
                    }
                    b.folder = str_of(&m, "folder").trim().to_string();
                    self.store.touch(Part::Bookmarks);
                }
            }
            "delete_bookmark" => {
                self.store.bookmarks.remove(u64_of(&m, "id"));
                self.store.touch(Part::Bookmarks);
            }
            "history_query" => self.history_query = str_of(&m, "q").to_string(),
            "delete_history" => {
                let url = str_of(&m, "url").to_string();
                self.store.history.entries.retain(|e| e.url != url);
                self.store.touch(Part::History);
            }
            "clear" => {
                let what = str_of(&m, "what").to_string();
                self.clear_data(&what);
            }
            "open_download" => {
                let id = u64_of(&m, "id");
                if let Some(d) = self.store.downloads.items.iter().find(|d| d.id == id) {
                    os_open(&d.path);
                }
            }
            "show_download" => {
                let id = u64_of(&m, "id");
                if let Some(d) = self.store.downloads.items.iter().find(|d| d.id == id) {
                    os_reveal(&d.path);
                }
            }
            "open_download_dir" => os_open(&self.store.download_dir().to_string_lossy()),
            "notes" => {
                self.store.notes = str_of(&m, "text").to_string();
                self.store.touch(Part::Notes);
                return false; // don't echo notes back while typing
            }
            "shield_global" => {
                let on = !self.shield.borrow().enabled;
                self.set_adblock(on);
            }
            "shield_site" => self.toggle_site_allow(),
            "shield_cosmetic" => {
                let on = !self.shield.borrow().cosmetic;
                self.shield.borrow_mut().cosmetic = on;
                self.store.settings.cosmetic_filtering = on;
                self.store.touch(Part::Settings);
            }
            "shield_update" => self.refresh_lists(true),
            "settings" => self.open_internal("settings"),
            "key" => return self.shortcut(str_of(&m, "k")),
            _ => {}
        }
        self.sidebar_dirty = true;
        self.chrome_dirty = true;
        false
    }

    /// Messages from web pages. Returns true when the app should quit.
    fn on_tab_ipc(&mut self, tab: u64, uri: &str, body: &str) -> bool {
        let Ok(m) = serde_json::from_str::<Value>(body) else { return false };
        let cmd = str_of(&m, "cmd");
        let internal = pages::is_internal(uri);

        // Messages any page may send; they only affect that page's own tab.
        match cmd {
            "key" => return self.shortcut(str_of(&m, "k")),
            "favicon" => {
                let href = str_of(&m, "href");
                let ok = (href.starts_with("https://") || href.starts_with("http://") || href.starts_with("data:image/"))
                    && href.len() < 64 * 1024;
                if ok && !internal {
                    if let Some(i) = self.tab_idx(tab) {
                        self.tabs[i].favicon = href.to_string();
                        self.chrome_dirty = true;
                    }
                }
                return false;
            }
            "cosmetic_init" => {
                if !internal {
                    let css = self.shield.borrow_mut().page_css(tab, uri);
                    if let Some(css) = css.filter(|c| !c.is_empty()) {
                        self.reply_cosmetic(tab, &css);
                    }
                }
                return false;
            }
            "sent" => {
                if !internal {
                    self.log.borrow_mut().sent(tab, str_of(&m, "method"), str_of(&m, "url"), str_of(&m, "body"));
                }
                return false;
            }
            // Linux: WebKit's content blocker doesn't report what it stopped, so the page
            // script lists what failed to load and the engine decides which of those were
            // blocked. A page can only affect its own counter with this.
            "failed_loads" => {
                #[cfg(target_os = "linux")]
                let filtering = self.net.borrow().active(tab);
                #[cfg(not(target_os = "linux"))]
                let filtering = false;
                if !internal && filtering {
                    let items = m.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                    let mut sh = self.shield.borrow_mut();
                    let mut any = false;
                    for it in items.iter().take(200) {
                        let kind = match str_of(it, "t") {
                            "script" => "script",
                            "image" => "image",
                            "sub_frame" => "sub_frame",
                            "stylesheet" => "stylesheet",
                            "media" => "media",
                            _ => continue,
                        };
                        if sh.check(str_of(it, "u"), uri, kind) {
                            sh.record_block(tab);
                            any = true;
                        }
                    }
                    if any && self.active_tab().map(|t| t.id) == Some(tab) {
                        self.counter_dirty = true;
                    }
                }
                return false;
            }
            "cosmetic_ids" => {
                if !internal {
                    let list = |k: &str| -> Vec<String> {
                        m.get(k)
                            .and_then(Value::as_array)
                            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).take(5000).collect())
                            .unwrap_or_default()
                    };
                    let css = self.shield.borrow().generic_css(tab, uri, &list("classes"), &list("ids"));
                    if let Some(css) = css {
                        self.reply_cosmetic(tab, &css);
                    }
                }
                return false;
            }
            _ => {}
        }

        #[cfg(windows)]
        if cmd.starts_with("login") {
            if !internal {
                self.on_login(tab, Some(uri), body);
            }
            return false;
        }

        // Everything below is privileged: only jumpbox:// pages may ask, and they prove it with
        // something only they were given, in case the engine's idea of where a message came from
        // is ever a moment out of date.
        if !internal || str_of(&m, "token") != pages::token() {
            return false;
        }
        if cmd.starts_with("pw_") {
            if pages::page_of(uri).as_deref() == Some("passwords") {
                self.on_passwords_page(tab, &m);
            }
            return false;
        }
        match cmd {
            "update" => return self.update_action(),
            "http_allow" => {
                let url = str_of(&m, "url").to_string();
                self.allow_http(tab, &url);
            }
            "look_get" => {
                let look = json!({"theme": self.effective_theme(), "accent": self.settings().accent});
                self.reply_to_tab(tab, "onData", &look);
            }
            "set_level" => {
                let level = str_of(&m, "level").to_string();
                self.set_level(&level);
            }
            "newtab_data" => {
                let data = self.newtab_data(tab);
                self.reply_to_tab(tab, "onData", &data);
            }
            "newtab_set" => {
                // Only these keys may be changed from the new tab page.
                const KEYS: [&str; 6] =
                    ["newtab_shortcuts", "newtab_clock", "newtab_stats", "wallpaper", "wallpaper_dim", "wallpaper_blur"];
                let key = str_of(&m, "key");
                if let (true, Some(v)) = (KEYS.contains(&key), m.get("value")) {
                    let mut cur = serde_json::to_value(self.settings()).unwrap_or_default();
                    cur[key] = v.clone();
                    if let Ok(s) = serde_json::from_value::<Settings>(cur) {
                        self.apply_settings(s);
                    }
                }
            }
            "newtab_hide" => {
                let url = str_of(&m, "url").to_string();
                let hidden = &mut self.store.settings.newtab_hidden;
                if !url.is_empty() && !hidden.contains(&url) {
                    hidden.push(url);
                    self.store.touch(Part::Settings);
                }
                self.refresh_internal_pages();
            }
            "newtab_unhide" => {
                self.store.settings.newtab_hidden.clear();
                self.store.touch(Part::Settings);
                self.refresh_internal_pages();
            }
            "wallpaper_upload" => {
                if let Err(e) = self.save_wallpaper(str_of(&m, "data")) {
                    self.reply_to_tab(tab, "onError", &json!(format!("Couldn't use that image: {e}")));
                }
            }
            "settings_get" => {
                let (status, rules, updating, unsaved) = {
                    let sh = self.shield.borrow();
                    (sh.status.clone(), sh.rule_count, sh.updating, sh.unsaved_blocked)
                };
                let data = json!({
                    "theme": self.effective_theme(),
                    "accent": self.settings().accent,
                    "settings": self.settings(),
                    "level": self.settings().level(),
                    "update": self.update_json(),
                    "proxyLocal": isolate::is_loopback(&self.settings().proxy_url),
                    "defaults": storage::default_filter_lists(),
                    "shield": {"status": status, "rules": rules, "updating": updating,
                               "total": self.store.stats.total_blocked + unsaved},
                    "dataDir": self.store.dir().to_string_lossy(),
                    "downloadDir": self.store.download_dir().to_string_lossy(),
                    "version": VERSION,
                    "engine": if cfg!(windows) { "Microsoft Edge WebView2" } else { "WebKitGTK" },
                    "countsAll": cfg!(windows),
                    "hasWallpaperFile": storage::wallpaper_file().is_some(),
                });
                self.reply_to_tab(tab, "onData", &data);
            }
            "settings_save" => {
                if let Some(v) = m.get("settings") {
                    if let Ok(s) = serde_json::from_value::<Settings>(v.clone()) {
                        self.apply_settings(s);
                    }
                }
            }
            "settings_reset" => {
                self.store.settings.site_permissions.clear();
                self.apply_settings(Settings::default());
            }
            "forget_permission" => self.forget_permission(str_of(&m, "site"), str_of(&m, "kind")),
            "default_status" | "make_default" | "default_unregister" => {
                // Registry / xdg tools can be slow; answer from a worker thread.
                let which = cmd.to_string();
                let proxy = Mutex::new(self.proxy.clone());
                std::thread::spawn(move || {
                    let v = match which.as_str() {
                        "make_default" => defaultbrowser::make_default(),
                        "default_unregister" => defaultbrowser::unregister(),
                        _ => defaultbrowser::status(),
                    };
                    if let Ok(p) = proxy.lock() {
                        let _ = p.send_event(UserEvent::DefaultBrowser(v));
                    }
                });
            }
            "lists_update" => self.refresh_lists(true),
            "clear" => {
                let what = str_of(&m, "what").to_string();
                self.clear_data(&what);
            }
            "navigate" => {
                let input = str_of(&m, "input").to_string();
                if let Some(i) = self.tab_idx(tab) {
                    if i != self.active {
                        self.activate(i);
                    }
                }
                self.navigate_active(&input);
            }
            "open" => {
                let url = str_of(&m, "url").to_string();
                self.open_tab(&url, true, false);
            }
            _ => {}
        }
        false
    }

    // ------------------------------------------------------------ engine events

    fn refresh_nav(&mut self, i: usize) {
        let t = &mut self.tabs[i];
        if let Some(wv) = &t.webview {
            if let Ok(u) = wv.url() {
                if !u.is_empty() && u != "about:blank" {
                    t.url = u;
                }
            }
            t.can_back = wv.can_go_back().unwrap_or(false);
            t.can_fwd = wv.can_go_forward().unwrap_or(false);
        }
    }

    fn on_title(&mut self, tab: u64, title: String) {
        let Some(i) = self.tab_idx(tab) else { return };
        self.refresh_nav(i);
        let testing = self.tabs[i].session.is_some() || self.proxied(&self.tabs[i]);
        let t = &mut self.tabs[i];
        t.title = title;
        // Testing tabs stay out of history (whose icons would be fetched outside the proxy).
        if !t.private && !testing && pages::is_web(&t.url) && !t.title.is_empty() {
            self.store.history.set_title(&t.url, &t.title);
            self.store.touch(Part::History);
        }
        if i == self.active {
            self.update_window_title();
        }
        self.chrome_dirty = true;
        self.session_dirty = true;
    }

    fn on_page_load(&mut self, tab: u64, started: bool, url: String) {
        let Some(i) = self.tab_idx(tab) else { return };
        {
            let t = &mut self.tabs[i];
            if !url.is_empty() && url != "about:blank" {
                if started && pages::display(&url) != pages::display(&t.url) {
                    t.favicon.clear();
                }
                t.url = url;
            }
            t.loading = started;
        }
        if started {
            // Websites that don't set a background expect white under them.
            let t = &self.tabs[i];
            let bg = if pages::is_web(&t.url) { (255, 255, 255, 255) } else { pages::base_colors()[0] };
            if let Some(wv) = &t.webview {
                let _ = wv.set_background_color(bg);
            }
        }
        if !started && self.repaint_on_load == Some(tab) && i == self.active {
            self.repaint_on_load = None;
            if let Some(wv) = &self.tabs[i].webview {
                let _ = wv.set_visible(false);
                let _ = wv.set_visible(true);
                let _ = wv.focus();
            }
        }
        if started {
            self.page_changed(tab);
        }
        if started && i == self.active {
            self.close_find(false);
        }
        if started {
            // Windows resets the counter in the request hook; elsewhere do it here.
            #[cfg(not(windows))]
            self.shield.borrow_mut().reset_tab(tab);
        } else {
            self.refresh_nav(i);
            let t = &self.tabs[i];
            if !t.private && t.session.is_none() && !self.proxied(t) && pages::is_web(&t.url) {
                let (u, ti) = (t.url.clone(), t.title.clone());
                self.store.history.visit(&u, &ti);
                self.store.touch(Part::History);
                if self.settings().sidebar_panel == "history" {
                    self.sidebar_dirty = true;
                }
            }
        }
        if i == self.active {
            self.update_window_title();
            self.sidebar_dirty = true;
            if !started {
                // Also after a reload, where the address stays the same.
                self.recon_refresh(true);
            }
        }
        self.chrome_dirty = true;
        self.session_dirty = true;
    }

    fn on_download_started(&mut self, url: String, path: PathBuf) {
        let d = &mut self.store.downloads;
        d.next_id += 1;
        d.items.push(storage::DownloadEntry {
            id: d.next_id,
            url,
            file_name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            path: path.to_string_lossy().to_string(),
            status: "progress".into(),
            started: storage::now_secs(),
        });
        if d.items.len() > 300 {
            d.items.remove(0);
        }
        self.store.touch(Part::Downloads);
        if !self.settings().sidebar_open {
            self.open_sidebar("downloads", false);
        }
        self.sidebar_dirty = true;
        self.chrome_dirty = true;
    }

    fn on_download_done(&mut self, url: String, path: Option<PathBuf>, ok: bool) {
        let entry = self
            .store
            .downloads
            .items
            .iter_mut()
            .rev()
            .find(|d| d.status == "progress" && (d.url == url || url.is_empty()));
        if let Some(d) = entry {
            d.status = if ok { "done".into() } else { "failed".into() };
            if let Some(p) = path {
                d.path = p.to_string_lossy().to_string();
                d.file_name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            }
        }
        self.store.touch(Part::Downloads);
        self.sidebar_dirty = true;
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------ periodic work

    fn save_session(&mut self) {
        let mut active = 0;
        let mut tabs = Vec::new();
        for (i, t) in self.tabs.iter().enumerate() {
            if t.private {
                continue;
            }
            if i == self.active {
                active = tabs.len();
            }
            tabs.push(SessionTab {
                url: secrets::without_passwords(&pages::display(&t.url)).into_owned(),
                title: t.title.clone(),
                pinned: t.pinned,
                zoom: t.zoom,
                name: t.name.clone(),
                group: t.group,
                session: t.session,
            });
        }
        self.store.session.sessions = self.sessions.clone();
        // Groups that only hold private tabs aren't saved.
        self.store.session.groups =
            self.groups.iter().filter(|g| tabs.iter().any(|t| t.group == Some(g.id))).cloned().collect();
        self.store.session.tabs = tabs;
        self.store.session.active = active;
        if !self.fullscreen && !self.html_fullscreen && !self.window.is_minimized() {
            if self.window.is_maximized() {
                // Keep the pre-maximize size so un-maximizing after a restart looks right.
                if let Some(g) = self.store.session.window.as_mut() {
                    g.maximized = true;
                }
            } else {
                let pos = self.window.outer_position().unwrap_or(PhysicalPosition::new(100, 100));
                let size = self.window.inner_size();
                self.store.session.window = Some(WindowGeom {
                    x: pos.x,
                    y: pos.y,
                    width: size.width,
                    height: size.height,
                    maximized: false,
                });
            }
        }
        self.store.touch(Part::Session);
        self.session_dirty = false;
    }

    fn flush(&mut self) {
        if self.session_dirty {
            self.save_session();
        }
        let unsaved = std::mem::take(&mut self.shield.borrow_mut().unsaved_blocked);
        if unsaved > 0 {
            self.store.stats.total_blocked += unsaved;
            self.store.touch(Part::Stats);
        }
        self.store.flush();
        self.last_flush = Instant::now();
    }

    /// Windows: a browser process can't restart with other settings until the old one has gone.
    /// Never opened without them instead.
    fn try_later(&mut self) {
        if cfg!(windows) {
            let tries = self.reopen.map_or(0, |(_, n)| n) + 1;
            let wait = if tries < 40 { 250 } else { 3000 };
            self.reopen = Some((Instant::now() + Duration::from_millis(wait), tries));
        }
    }

    /// Windows: open what should be on screen but isn't.
    fn retry_open(&mut self) {
        if self.chrome.is_none() {
            self.create_chrome();
            if self.chrome.is_none() {
                return;
            }
        }
        self.layout(); // brings back the sidebar
        if self.active_tab().is_some_and(|t| t.webview.is_none()) {
            self.activate(self.active);
        } else {
            self.reopen = None;
        }
    }

    fn maintenance(&mut self) {
        self.last_maintenance = Instant::now();
        if self.sweep_due {
            self.sweep_sessions();
        }
        for t in self.tabs.iter_mut() {
            if let Some(wv) = &t.webview {
                #[cfg(windows)]
                let (playing, muted) = win::audio_state(wv);
                #[cfg(target_os = "linux")]
                let (playing, muted) = lin::audio_state(wv);
                if playing != t.audible || muted != t.muted {
                    t.audible = playing;
                    t.muted = muted;
                    self.chrome_dirty = true;
                }
            }
        }
        // Freeze background tabs (scripts and timers stop; memory is kept so switching
        // back is instant). WebKitGTK already throttles hidden views on its own.
        #[cfg(windows)]
        if self.settings().freeze_background_tabs {
            let active = self.active;
            for (i, t) in self.tabs.iter_mut().enumerate() {
                if i != active && !t.suspended && !t.loading && !t.audible && t.last_active.elapsed() > FREEZE_AFTER {
                    if let Some(wv) = &t.webview {
                        win::suspend(wv);
                        t.suspended = true;
                    }
                }
            }
        }
        // Unload background tabs that haven't been looked at for a while.
        let mins = self.settings().tab_sleep_minutes as u64;
        if mins > 0 {
            let limit = Duration::from_secs(mins * 60);
            let active = self.active;
            for (i, t) in self.tabs.iter_mut().enumerate() {
                if i != active && t.webview.is_some() && !t.loading && !t.audible && t.last_active.elapsed() > limit {
                    t.webview = None;
                    t.suspended = false;
                    #[cfg(target_os = "linux")]
                    self.net.borrow_mut().forget(t.id);
                    self.chrome_dirty = true;
                }
            }
        }
        if self.last_list_check.elapsed() > Duration::from_secs(3600) {
            self.last_list_check = Instant::now();
            self.maybe_refresh_lists();
            self.maybe_check_updates();
        }
    }

    /// Returns true when the app should quit.
    fn handle(&mut self, ev: UserEvent) -> bool {
        match ev {
            UserEvent::ChromeIpc(b) => return self.on_chrome_ipc(&b),
            UserEvent::SidebarIpc(b) => return self.on_sidebar_ipc(&b),
            UserEvent::Permission => self.sync_permissions(),
            UserEvent::RequestsDue => self.log.borrow_mut().due = true,
            UserEvent::Recon { tab, data } => self.on_recon(tab, *data),
            #[cfg(target_os = "linux")]
            UserEvent::Login { tab, body } => self.on_login(tab, None, &body),
            UserEvent::Keystore(k) => self.on_keystore(k),
            UserEvent::KeystoreSlow(n) => self.on_keystore_slow(n),
            UserEvent::Filled { tab, result } => self.on_filled(tab, &result),
            UserEvent::AutoLock => self.auto_lock(),
            UserEvent::ClearCopied => self.clear_copied(),
            UserEvent::Update(ev) => self.on_update(ev),
            UserEvent::PaletteIpc(b) => return self.on_palette_ipc(&b),
            #[cfg(target_os = "linux")]
            UserEvent::FindResult { tab, count } => {
                if self.find_open && self.active_tab().map(|t| t.id) == Some(tab) && std::mem::take(&mut self.find_count_due) {
                    self.on_find_result(count);
                }
            }
            UserEvent::TabIpc { tab, uri, body } => return self.on_tab_ipc(tab, &uri, &body),
            UserEvent::Title { tab, title } => self.on_title(tab, title),
            UserEvent::PageLoad { tab, started, url } => self.on_page_load(tab, started, url),
            #[cfg(windows)]
            UserEvent::Upgrade { tab, url } => {
                if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
                    let _ = wv.load_url(&url);
                }
            }
            UserEvent::HttpsFailed { tab, url } => {
                if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
                    let _ = wv.load_url(&format!("{}?u={}", pages::url("insecure"), shared::encode_query(&url)));
                }
            }
            #[cfg(target_os = "linux")]
            UserEvent::HttpsReady { result, then } => {
                if let Err(e) = result {
                    eprintln!("jumpbox: HTTPS-only rules: {e}");
                }
                self.sync_blocking();
                if let Some((tab, url)) = then {
                    if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
                        let _ = wv.load_url(&url);
                    }
                }
            }
            UserEvent::NewWindow { tab, url } => {
                if url.starts_with("http") || pages::is_internal(&url) {
                    let bg = self.settings().open_links_in_background;
                    // Belongs with the tab that opened it, which may not be the one on screen.
                    let Some(i) = self.tab_idx(tab) else { return false };
                    let (private, group, session) = (self.tabs[i].private, self.tabs[i].group, self.tabs[i].session);
                    let n = self.open_in(&url, !bg, private, None, session);
                    let new = self.tabs[n].id;
                    self.set_tab_group(new, group);
                }
            }
            UserEvent::DownloadStarted { url, path } => self.on_download_started(url, path),
            UserEvent::DownloadDone { url, path, ok } => self.on_download_done(url, path, ok),
            UserEvent::Blocked(tab) => {
                if self.active_tab().map(|t| t.id) == Some(tab) {
                    self.counter_dirty = true;
                }
            }
            UserEvent::HtmlFullscreen { tab, on } => {
                if self.active_tab().map(|t| t.id) == Some(tab) {
                    self.html_fullscreen = on;
                    self.apply_fullscreen();
                }
            }
            #[cfg(target_os = "linux")]
            UserEvent::NetFilterReady(res) => {
                match res {
                    Ok(_) => self.sync_blocking(),
                    Err(e) => {
                        eprintln!("jumpbox: network filter: {e}");
                        self.shield.borrow_mut().status = format!("Network blocking unavailable: {e}");
                    }
                }
                self.sidebar_dirty = true;
            }
            UserEvent::ShieldReady(res) => {
                #[cfg(target_os = "linux")]
                {
                    let (proxy, dir, sig) = (self.proxy.clone(), self.adblock_dir.clone(), res.signature.clone());
                    netfilter::NetFilter::compile(&self.net, res.net_rules, move |r| {
                        if matches!(r, Ok(n) if n > 0) {
                            shield::mark_net_compiled(&dir, &sig);
                        }
                        let _ = proxy.send_event(UserEvent::NetFilterReady(r));
                    });
                }
                {
                    let mut sh = self.shield.borrow_mut();
                    sh.updating = false;
                    if sh.install(&res.engine) {
                        sh.rule_count = res.rule_count;
                        sh.status = res.status;
                    } else {
                        sh.status = "Failed to load compiled filter lists".into();
                    }
                }
                self.sidebar_dirty = true;
                for t in &self.tabs {
                    if pages::page_of(&t.url).as_deref() == Some("settings") {
                        if let Some(wv) = &t.webview {
                            let _ = wv.evaluate_script("window.jumpbox&&jumpbox.refresh&&jumpbox.refresh()");
                        }
                    }
                }
            }
            UserEvent::OpenExternal(urls) => {
                self.open_many(&urls);
                self.window.set_minimized(false);
                self.window.set_visible(true);
                self.window.set_focus();
            }
            UserEvent::DefaultBrowser(v) => {
                for t in &self.tabs {
                    if pages::page_of(&t.url).as_deref() == Some("settings") {
                        if let Some(wv) = &t.webview {
                            let _ = wv.evaluate_script(&format!("window.jumpbox&&jumpbox.onDefault&&jumpbox.onDefault({v})"));
                        }
                    }
                }
            }
            UserEvent::Menu(id) => {
                self.ctx_menu = None;
                return self.on_menu(&id);
            }
        }
        false
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        // WebKitGTK's DMA-BUF renderer misbehaves on some GPU drivers and VMs.
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }

    // If Jumpbox is already running, give it our URLs and quit.
    let cli_urls = instance::normalise_args(std::env::args().skip(1));
    let primary = match instance::acquire(&storage::data_dir(), &cli_urls) {
        instance::Launch::Forwarded => return,
        instance::Launch::Primary(p) => p,
    };

    let program = std::env::current_exe().ok();
    let store = Store::load();
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // Native menu clicks -> event loop.
    {
        let p = Mutex::new(proxy.clone());
        muda::MenuEvent::set_event_handler(Some(move |e: muda::MenuEvent| {
            if let Ok(p) = p.lock() {
                let _ = p.send_event(UserEvent::Menu(e.id.0.clone()));
            }
        }));
    }

    let mut wb = WindowBuilder::new()
        .with_title("Jumpbox")
        .with_window_icon(app_icon())
        .with_min_inner_size(LogicalSize::new(480.0, 360.0))
        .with_inner_size(LogicalSize::new(1280.0, 820.0));
    if let Some(g) = &store.session.window {
        if g.width >= 480 && g.height >= 360 {
            wb = wb
                .with_inner_size(PhysicalSize::new(g.width, g.height))
                .with_position(PhysicalPosition::new(g.x.max(-8), g.y.max(0)))
                .with_maximized(g.maximized);
        }
    }
    let window = wb.build(&event_loop).expect("failed to create window");

    #[cfg(target_os = "linux")]
    let fixed = {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        // A Layout (not a Fixed) so child webviews don't impose a minimum window size.
        let layout = gtk::Layout::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        let vbox = window.default_vbox().expect("tao default vbox");
        vbox.pack_start(&layout, true, true, 0);
        layout.show_all();
        layout
    };

    let webdata = store.dir().join("webdata");
    let adblock_dir = store.dir().join("adblock");
    let _ = std::fs::create_dir_all(&adblock_dir);

    let mut shield = Shield::new(
        store.settings.adblock_enabled,
        store.settings.cosmetic_filtering,
        store.settings.allowlist.clone(),
    );
    shield.load_cached(&adblock_dir);

    #[cfg(target_os = "linux")]
    let net = {
        let net = netfilter::NetFilter::new(&adblock_dir);
        let p = proxy.clone();
        netfilter::NetFilter::load(&net, move |r| {
            let _ = p.send_event(UserEvent::NetFilterReady(r));
        });
        net
    };

    #[cfg(target_os = "linux")]
    let backdrop = lin::backdrop(&window);
    let asks = permissions::Asks(Default::default(), proxy.clone());
    let mut app = App {
        #[cfg(target_os = "linux")]
        backdrop,
        window,
        proxy,
        ctx: WebContext::new(Some(webdata)),
        #[cfg(target_os = "linux")]
        fixed,
        #[cfg(target_os = "linux")]
        net,
        #[cfg(target_os = "linux")]
        proto_registered: false,
        chrome: None,
        sidebar: None,
        tabs: Vec::new(),
        groups: Vec::new(),
        palette: palette::Palette::default(),
        sessions: Vec::new(),
        last_session: 0,
        session_ctx: Default::default(),
        session_args: Default::default(),
        sweep_due: false,
        reopen: None,
        asks,
        rows_shown: (false, false),
        pw: passwords::Passwords::new(),
        temp_permissions: Default::default(),
        log: Default::default(),
        http_allowed: Vec::new(),
        find_open: false,
        find_text: String::new(),
        find_count_due: false,
        active: 0,
        next_id: 0,
        store,
        shield: Rc::new(RefCell::new(shield)),
        adblock_dir,
        page_js: pages::page_script(&shortcut_keys()),
        fullscreen: false,
        html_fullscreen: false,
        chrome_dirty: true,
        sidebar_dirty: true,
        session_dirty: false,
        notes_sent: false,
        history_query: String::new(),
        ctx_menu: None,
        last_flush: Instant::now(),
        last_maintenance: Instant::now(),
        last_list_check: Instant::now(),
        relayout_pending: cfg!(target_os = "linux"),
        expanded_from_rail: false,
        repaint_on_load: None,
        counter_dirty: false,
        last_chrome_push: Instant::now(),
        last_chrome_state: String::new(),
        last_sidebar_state: String::new(),
        recon: Default::default(),
        update: Default::default(),
        program: program.clone(),
        restart: false,
        instance: None,
        #[cfg(target_os = "linux")]
        download_dir_cell: Rc::new(RefCell::new(PathBuf::new())),
    };

    #[cfg(target_os = "linux")]
    {
        let dir = app.store.download_dir();
        *app.download_dir_cell.borrow_mut() = dir;
    }
    app.log.borrow_mut().wake = Some({
        let p = app.proxy.clone();
        Box::new(move || {
            // A busy page makes hundreds of requests a second, so gather them up first.
            let p = p.clone();
            std::thread::spawn(move || {
                std::thread::sleep(COUNTER_INTERVAL);
                let _ = p.send_event(UserEvent::RequestsDue);
            });
        })
    });
    app.instance = Some(primary.serve({
        let p = Mutex::new(app.proxy.clone());
        move |urls| {
            if let Ok(p) = p.lock() {
                let _ = p.send_event(UserEvent::OpenExternal(urls));
            }
        }
    }));
    app.apply_theme();
    app.create_chrome();
    if app.settings().sidebar_open {
        app.ensure_sidebar();
    }

    #[cfg(windows)]
    {
        app.shield.borrow_mut().https_only = app.settings().https_only;
    }

    // Rules and proxy must be in place before any page loads.
    #[cfg(target_os = "linux")]
    {
        app.sync_proxy();
        if app.settings().https_only {
            app.shield.borrow_mut().https_only = true;
            let ready = Rc::new(std::cell::Cell::new(false));
            let flag = ready.clone();
            netfilter::NetFilter::set_https(&app.net, Some(isolate::https_rules(&[])), move |r| {
                if let Err(e) = r {
                    eprintln!("jumpbox: HTTPS-only rules: {e}");
                }
                flag.set(true);
            });
            while !ready.get() {
                gtk::glib::MainContext::default().iteration(true);
            }
        }
    }

    #[cfg(target_os = "linux")]
    app.sync_blocking();

    // ---- initial tabs
    let restore = app.settings().startup == "restore" && !app.store.session.tabs.is_empty();
    if restore {
        let saved = app.store.session.tabs.clone();
        let active = app.store.session.active.min(saved.len() - 1);
        for s in &saved {
            app.next_id += 1;
            app.tabs.push(Tab {
                id: app.next_id,
                url: s.url.clone(),
                title: s.title.clone(),
                name: s.name.clone(),
                group: s.group,
                session: s.session.filter(|id| app.store.session.sessions.iter().any(|x| x.id == *id)),
                favicon: String::new(),
                loading: false,
                can_back: false,
                can_fwd: false,
                pinned: s.pinned,
                private: false,
                zoom: s.zoom,
                audible: false,
                muted: false,
                webview: None,
                last_active: Instant::now(),
                suspended: false,
            });
        }
        app.active = active;
        app.groups = app.store.session.groups.clone();
        app.sessions = app.store.session.sessions.clone();
        app.normalise();
        let active = app.active;
        if !app.settings().lazy_restore {
            for i in 0..app.tabs.len() {
                if i != active {
                    app.create_tab_webview(i);
                }
            }
        }
        app.activate(active);
    } else {
        let start = if app.settings().startup == "home" { app.settings().homepage.clone() } else { String::new() };
        app.open_tab(&start, true, false);
    }
    app.sweep_sessions();
    app.open_many(&cli_urls);
    app.layout();
    app.update_window_title();
    app.maybe_refresh_lists();
    app.maybe_check_updates();
    std::thread::spawn(defaultbrowser::refresh_if_registered);

    event_loop.run(move |event, _target, control_flow| {
        *control_flow = ControlFlow::WaitUntil(app.next_wake());
        let mut quit = false;
        match event {
            Event::NewEvents(StartCause::ResumeTimeReached { .. }) => {
                if app.reopen.is_some_and(|(at, _)| at <= Instant::now()) {
                    app.retry_open();
                }
                if app.last_flush.elapsed() > Duration::from_secs(3) {
                    app.flush();
                }
                if app.last_maintenance.elapsed() > Duration::from_secs(5) {
                    app.maintenance();
                }
            }
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => app.layout(),
                WindowEvent::ThemeChanged(_) => {
                    app.apply_theme();
                    app.chrome_dirty = true;
                    app.sidebar_dirty = true;
                }
                WindowEvent::Moved(_) => app.session_dirty = true,
                WindowEvent::CloseRequested => quit = true,
                _ => {}
            },
            Event::UserEvent(ev) => quit = app.handle(ev),
            Event::MainEventsCleared => {
                if app.relayout_pending && app.window.is_visible() {
                    app.relayout_pending = false;
                    app.kick_layout();
                }
                app.push_ui();
            }
            _ => {}
        }
        if quit {
            app.session_dirty = true;
            app.flush();
            app.clear_copied();
            app.instance.take();
            if let (true, Some(p)) = (std::mem::take(&mut app.restart), &app.program) {
                update::relaunch(p);
            }
            *control_flow = ControlFlow::Exit;
        }
    });
}
