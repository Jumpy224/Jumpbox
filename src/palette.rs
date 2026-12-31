//! Command palette (Ctrl+K / Ctrl+Shift+P) and the one-line prompt used for naming things.
//!
//! It's a small webview laid over the page. It's created when opened and dropped when
//! closed, so it costs nothing while it isn't on screen; on Linux it shares the toolbar's
//! web process.

use crate::{attach, make_builder, pages, rect, u64_of, App, UserEvent};
use serde_json::{json, Value};
use wry::WebView;

const W: f64 = 640.0;
const H: f64 = 432.0;
const PROMPT_H: f64 = 104.0;
/// Most recent history entries offered to the palette.
const HISTORY: usize = 1500;

/// What a prompt's answer is for.
pub struct Prompt {
    action: String,
    title: String,
    value: String,
}

#[derive(Default)]
pub struct Palette {
    view: Option<WebView>,
    prompt: Option<Prompt>,
    /// Height the current results need.
    height: f64,
}

impl Palette {
    pub fn view(&self) -> Option<&WebView> {
        self.view.as_ref()
    }
}

impl App {
    pub fn toggle_palette(&mut self) {
        if self.palette.view.is_some() && self.palette.prompt.is_none() {
            self.close_palette(true);
        } else {
            self.show_palette(None);
        }
    }

    pub fn prompt(&mut self, action: &str, title: &str, value: &str) {
        self.show_palette(Some(Prompt { action: action.into(), title: title.into(), value: value.into() }));
    }

    fn palette_geom(&self) -> (f64, f64, f64, f64) {
        let (w, h) = self.window_size();
        let top = self.chrome_height() + 10.0;
        let pw = W.min(w - 24.0);
        let want = if self.palette.prompt.is_some() { PROMPT_H } else { self.palette.height.clamp(96.0, H) };
        (((w - pw) / 2.0).max(0.0), top, pw, want.min(h - top - 12.0).max(60.0))
    }

    fn show_palette(&mut self, prompt: Option<Prompt>) {
        self.palette.view = None;
        self.palette.prompt = prompt;
        self.palette.height = H;
        let geom = self.palette_geom();
        let proxy = self.proxy.clone();
        let reg = self.should_register_protocol(false);
        #[cfg(target_os = "linux")]
        let related = self.chrome.as_ref().map(|c| {
            use wry::WebViewExtUnix;
            c.webview()
        });
        #[cfg(windows)]
        let args = self.browser_args(false);
        let b = make_builder(&mut self.ctx, reg, false)
            .with_url(pages::url("palette"))
            .with_bounds(rect(geom.0, geom.1, geom.2, geom.3))
            .with_background_color(pages::base_colors()[1])
            .with_ipc_handler(move |req| {
                let _ = proxy.send_event(UserEvent::PaletteIpc(req.into_body()));
            })
            .with_navigation_handler(|u| pages::is_internal(&u))
            .with_devtools(cfg!(debug_assertions));
        #[cfg(windows)]
        let b = {
            use wry::WebViewBuilderExtWindows;
            b.with_browser_accelerator_keys(false).with_default_context_menus(false).with_additional_browser_args(args.as_str())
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
                self.place(&wv, geom);
                #[cfg(target_os = "linux")]
                self.filter_ui(&wv, 2, true);
                #[cfg(windows)]
                crate::win::https_only_ui(&wv, self.shield.clone());
                let _ = wv.focus();
                self.palette.view = Some(wv);
            }
            Err(e) => eprintln!("jumpbox: failed to create palette: {e}"),
        }
    }

    pub fn layout_palette(&self) {
        if let Some(wv) = &self.palette.view {
            self.place(wv, self.palette_geom());
        }
    }

    pub fn close_palette(&mut self, focus_page: bool) {
        self.palette.prompt = None;
        if self.palette.view.take().is_some() && focus_page {
            self.with_active_webview(|w| {
                let _ = w.focus();
            });
        }
    }

    /// (id for `on_menu`, label, shortcut)
    fn commands(&self) -> Vec<(String, String, &'static str)> {
        let Some(t) = self.active_tab() else { return Vec::new() };
        let id = t.id;
        let web = pages::is_web(&t.url);
        let s = self.settings();
        let mut v: Vec<(String, String, &'static str)> = Vec::new();
        let mut add = |id: String, label: &str, keys: &'static str| v.push((id, label.to_string(), keys));
        let onoff = |on: bool| if on { "Turn off" } else { "Turn on" };
        let showhide = |on: bool| if on { "Hide" } else { "Show" };

        add("main:new_tab".into(), "New tab", "Ctrl+T");
        add("main:new_private".into(), "New private tab", "Ctrl+Shift+N");
        if s.testing_tools {
            add("main:isolated".into(), "New isolated tab", "");
            if web && !t.private {
                add(format!("tab:isolate:{id}"), "Open this page in a new isolated session", "");
            }
            add("main:recon".into(), "Recon panel", "");
            add("main:requests".into(), "Request log", "");
            let addr = s.proxy_url.trim_start_matches("http://");
            add("main:proxy".into(), &format!("{} proxy ({addr})", onoff(s.proxy_active())), "");
        }
        if let Some(x) = self.session(t.session) {
            add(format!("tab:new:{id}"), &format!("New tab in {}", x.name), "");
            add(format!("tab:session_rename:{id}"), &format!("Rename session: {}", x.name), "");
        }
        {
            for l in crate::isolate::LEVELS.iter().filter(|l| **l != s.level()) {
                add(format!("main:level_{l}"), &format!("Security level: {}{}", l[..1].to_uppercase(), &l[1..]), "");
            }
        }
        add(format!("tab:close:{id}"), "Close tab", "Ctrl+W");
        add("main:reopen".into(), "Reopen closed tab", "Ctrl+Shift+T");
        add(format!("tab:rename:{id}"), "Rename tab", "");
        add(format!("tab:pin:{id}"), if t.pinned { "Unpin tab" } else { "Pin tab" }, "");
        add(format!("tab:duplicate:{id}"), "Duplicate tab", "");
        add(format!("tab:mute:{id}"), if t.muted { "Unmute tab" } else { "Mute tab" }, "");
        add(format!("tab:sleep_others:{id}"), "Sleep other tabs", "");
        add(format!("tab:close_others:{id}"), "Close other tabs", "");
        add(format!("tab:group_new:{id}"), "Add tab to a new group", "");
        for g in self.groups.iter().filter(|g| t.group != Some(g.id)) {
            add(format!("tab:group_{}:{id}", g.id), &format!("Add tab to group: {}", g.label()), "");
        }
        if t.group.is_some() {
            add(format!("tab:ungroup:{id}"), "Remove tab from its group", "");
        }
        for g in &self.groups {
            let (gid, name) = (g.id, g.label());
            let verb = if g.collapsed { "Expand" } else { "Collapse" };
            add(format!("group:toggle:{gid}"), &format!("{verb} group: {name}"), "");
            add(format!("group:rename:{gid}"), &format!("Rename group: {name}"), "");
            add(format!("group:sleep:{gid}"), &format!("Sleep group: {name}"), "");
            add(format!("group:ungroup:{gid}"), &format!("Ungroup: {name}"), "");
            add(format!("group:close:{gid}"), &format!("Close group: {name}"), "");
        }
        if !cfg!(windows) {
            add("main:find".into(), "Find in page", "Ctrl+F");
        }
        if web {
            let marked = self.store.bookmarks.find_url(&t.url).is_some();
            add("main:bookmark".into(), if marked { "Remove bookmark" } else { "Bookmark this page" }, "Ctrl+D");
            let allowed = self.shield.borrow().is_allowlisted(&t.url);
            add("main:site_ads".into(), if allowed { "Block ads on this site" } else { "Allow ads on this site" }, "");
        }
        add("main:adblock".into(), &format!("{} ad blocker", onoff(self.shield.borrow().enabled)), "");
        add("main:back".into(), "Back", "Alt+Left");
        add("main:forward".into(), "Forward", "Alt+Right");
        add("main:reload".into(), "Reload", "F5");
        add("main:home".into(), "Home", "Alt+Home");
        add("main:bookmarks".into(), "Bookmarks", "Ctrl+B");
        add("main:history".into(), "History", "Ctrl+H");
        add("main:downloads".into(), "Downloads", "Ctrl+J");
        add("main:notes".into(), "Notes", "");
        add("main:passwords".into(), "Passwords", "");
        add("main:tabs".into(), "Tab list", "");
        add("main:shield".into(), "Ad blocker panel", "");
        add("main:compact".into(), &format!("{} toolbar buttons", showhide(!s.compact_toolbar)), "");
        add("main:bookmarks_bar".into(), &format!("{} bookmarks bar", showhide(s.show_bookmarks_bar)), "Ctrl+Shift+B");
        add("main:zoom_in".into(), "Zoom in", "Ctrl++");
        add("main:zoom_out".into(), "Zoom out", "Ctrl+-");
        add("main:zoom_reset".into(), "Reset zoom", "Ctrl+0");
        add("main:print".into(), "Print", "Ctrl+P");
        add("main:devtools".into(), "Developer tools", "F12");
        add("main:fullscreen".into(), "Full screen", "F11");
        add("main:settings".into(), "Settings", "Ctrl+,");
        if crate::update::supported() {
            use crate::update::State;
            let label = match &self.update {
                State::Available(m) | State::Failed(_, Some(m)) => format!("Update Jumpbox to {}", m.version),
                State::Ready(v) => format!("Restart to finish updating to {v}"),
                _ => "Check for updates".into(),
            };
            add("main:update".into(), &label, "");
        }
        add("main:about".into(), "About Jumpbox", "");
        add("main:quit".into(), "Quit Jumpbox", "");
        v
    }

    fn palette_data(&self) -> Value {
        let look = json!({"theme": self.effective_theme(), "accent": self.settings().accent});
        if let Some(p) = &self.palette.prompt {
            return json!({"look": look, "prompt": {"title": p.title, "value": p.value}});
        }
        // Most recently used first, so Ctrl+K, Enter flips back to the previous tab.
        let mut order: Vec<usize> = (0..self.tabs.len()).filter(|&i| i != self.active).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.tabs[i].last_active));
        let all = self.tabs_json();
        let tabs: Vec<Value> = order
            .into_iter()
            .map(|i| {
                let mut t = all[i].clone();
                let g = self.tabs[i].group.and_then(|g| self.group(g));
                t["groupName"] = json!(g.map(|g| g.name.clone()).unwrap_or_default());
                t["groupColor"] = json!(g.map(|g| g.color.clone()).unwrap_or_default());
                t
            })
            .collect();
        let bookmarks: Vec<Value> =
            self.store.bookmarks.items.iter().map(|b| json!({"title": b.title, "url": b.url})).collect();
        let history: Vec<Value> = self
            .store
            .history
            .query("", HISTORY)
            .into_iter()
            .map(|h| json!({"title": h.title, "url": h.url}))
            .collect();
        let commands: Vec<Value> =
            self.commands().into_iter().map(|(id, label, keys)| json!({"id": id, "label": label, "keys": keys})).collect();
        json!({"look": look, "tabs": tabs, "commands": commands, "bookmarks": bookmarks, "history": history})
    }

    /// Messages from the palette. Returns true when the app should quit.
    pub fn on_palette_ipc(&mut self, body: &str) -> bool {
        // A late message from a palette that has already closed (it closes on losing focus).
        if self.palette.view.is_none() {
            return false;
        }
        let Ok(m) = serde_json::from_str::<Value>(body) else { return false };
        let text = |k: &str| m.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match text("cmd").as_str() {
            "ready" => {
                let data = self.palette_data();
                if let Some(wv) = &self.palette.view {
                    let _ = wv.focus();
                    let _ = wv.evaluate_script(&format!("window.jumpbox&&jumpbox.onData({data})"));
                }
            }
            "height" => {
                self.palette.height = crate::f64_of(&m, "h");
                self.layout_palette();
            }
            "close" => self.close_palette(true),
            "blur" => self.close_palette(false),
            "run" => {
                self.close_palette(true);
                return self.on_menu(&text("id"));
            }
            "key" => {
                let k = text("k");
                self.close_palette(true);
                if k != "C-k" && k != "C-S-p" {
                    return self.shortcut(&k);
                }
            }
            "select_tab" => {
                self.close_palette(false);
                if let Some(i) = self.tab_idx(u64_of(&m, "id")) {
                    self.activate(i);
                }
            }
            "go" => {
                self.close_palette(false);
                let input = text("input");
                if m.get("newTab").and_then(Value::as_bool).unwrap_or(false) {
                    let target = self.resolve_input(&input);
                    self.open_tab(&target, true, false);
                } else {
                    self.navigate_active(&input);
                }
            }
            "answer" => {
                let value = text("value");
                let action = self.palette.prompt.take().map(|p| p.action).unwrap_or_default();
                self.close_palette(true);
                let (what, id) = action.split_once(':').unwrap_or((&action, ""));
                let id: u64 = id.parse().unwrap_or(0);
                match what {
                    "tab_rename" => self.rename_tab(id, &value),
                    "session_rename" => {
                        let v = value.trim();
                        if let Some(s) = self.sessions.iter_mut().find(|s| s.id == id && !v.is_empty()) {
                            s.name = v.chars().filter(|c| !c.is_control()).take(40).collect();
                        }
                        self.session_dirty = true;
                        self.chrome_dirty = true;
                        self.sidebar_dirty = true;
                    }
                    "group_new" => self.new_group(id, &value),
                    "group_rename" => self.edit_group(id, |g| g.name = value),
                    _ => {}
                }
            }
            _ => {}
        }
        false
    }
}
