//! Testing tools and security levels.
//!
//! * Isolated sessions: tabs with their own cookies, storage and cache, so you can be signed
//!   in to one site as several users. Links opened from a tab stay in its session. A session's
//!   data lives in `sessions/<id>/` and is deleted when its last tab closes.
//! * Proxy switch: sends traffic through an intercepting proxy such as Burp. By default only
//!   isolated tabs use it, so everyday tabs never end up in the proxy's history.
//! * Security level: a preset over the individual settings.
//!
//! On Windows a session is a browser process with its own profile folder, and WebView2 fixes the
//! proxy and the cookie policy when a process starts. So changing those restarts it.

use crate::groups::COLORS;
use crate::shield::{Shield, Upgrading};
use crate::storage::Settings;
use crate::{App, Tab};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Session {
    pub id: u64,
    pub name: String,
    pub color: String,
}

pub const LEVELS: [&str; 3] = ["basic", "standard", "strict"];

impl Settings {
    /// "basic" | "standard" | "strict", or "custom" when the settings match no preset.
    pub fn level(&self) -> &'static str {
        match (self.third_party_cookies, self.https_only, self.testing_tools) {
            (true, false, false) => "basic",
            (true, false, true) => "standard",
            (false, true, true) => "strict",
            _ => "custom",
        }
    }

    pub fn set_level(&mut self, level: &str) {
        let (cookies, https, tools) = match level {
            "basic" => (true, false, false),
            "standard" => (true, false, true),
            "strict" => (false, true, true),
            _ => return,
        };
        self.third_party_cookies = cookies;
        self.https_only = https;
        self.testing_tools = tools;
    }

    /// The proxy only runs while the testing tools are shown, so it can't be left on unseen.
    pub fn proxy_active(&self) -> bool {
        self.proxy_on && self.testing_tools
    }

    /// Everyday tabs too, not only isolated ones.
    pub fn proxy_everywhere(&self) -> bool {
        self.proxy_all_tabs
    }

    /// Accept the proxy's own certificates? Only when the proxy is on this machine: then the
    /// unchecked hop never leaves the computer.
    pub fn proxy_trusted(&self) -> bool {
        self.proxy_trust && is_loopback(&self.proxy_url)
    }
}

/// Canonical "scheme://host:port", or None if it isn't a usable proxy address.
pub fn clean_proxy(input: &str) -> Option<String> {
    let s = input.trim();
    let s = if s.contains("://") { s.to_string() } else { format!("http://{s}") };
    let u = url::Url::parse(&s).ok()?;
    if !["http", "socks5", "socks"].contains(&u.scheme()) || !matches!(u.path(), "" | "/") {
        return None;
    }
    let port = u.port().unwrap_or(if u.scheme() == "http" { 8080 } else { 1080 });
    Some(format!("{}://{}:{port}", u.scheme(), u.host_str().filter(|h| !h.is_empty())?))
}

pub fn is_loopback(proxy: &str) -> bool {
    url::Url::parse(proxy).ok().is_some_and(|u| {
        let h = u.host_str().unwrap_or("").trim_matches(['[', ']']).to_string();
        h == "localhost" || h.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

/// Windows: what a browser process is started with; `through`: its tabs use the proxy. Setting
/// these replaces wry's own arguments, so those come first.
#[cfg_attr(not(windows), allow(dead_code))]
fn browser_args(s: &Settings, through: bool) -> String {
    let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required");
    if !s.third_party_cookies {
        a += " --test-third-party-cookie-phaseout";
    }
    if through && s.proxy_active() {
        // Clean by now, but nothing that ends up on a command line is taken on trust.
        let to = clean_proxy(&s.proxy_url).unwrap_or_else(|| "http://127.0.0.1:9".into()).replacen("socks://", "socks5://", 1);
        a += &format!(" --proxy-server={to} --proxy-bypass-list=<-loopback> --force-webrtc-ip-handling-policy=disable_non_proxied_udp");
        if s.proxy_trusted() {
            // Read by nobody but us: turning trust off has to start a new process, because
            // WebView2 remembers which certificates were accepted.
            a += " --jumpbox-trust-proxy";
        }
    }
    a
}

/// HTTPS-only on Windows: the https address to use instead, or None if this one may stay http.
/// The same exceptions as `https_rules`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn upgraded(address: &str, allowed: &[String]) -> Option<String> {
    let mut u = url::Url::parse(address).ok().filter(|u| u.scheme() == "http" && u.port().is_none())?;
    let host = match u.host()? {
        url::Host::Domain(d) => d.to_ascii_lowercase(),
        _ => return None,
    };
    let local = [".local", ".lan", ".home", ".internal", ".localhost", ".test", ".home.arpa"];
    if !host.contains('.') || local.iter().any(|l| host.ends_with(l)) || allowed.contains(&host) || crate::pages::is_internal(address) {
        return None;
    }
    u.set_scheme("https").ok()?;
    Some(u.into())
}

/// WebKit rules that turn http:// into https:// before anything is sent. Local names and
/// addresses are left alone (routers, homelab), as are hosts the user chose to allow.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn https_rules(allowed: &[String]) -> String {
    let rule = |filter: String, action: &str| json!({"trigger": {"url-filter": filter}, "action": {"type": action}});
    let mut v = vec![rule("^http://".into(), "make-https")];
    let mut keep = |f: String| v.push(rule(f, "ignore-previous-rules"));
    keep("^http://[0-9.]+[:/]".into());
    keep(r"^http://\[".into());
    keep("^http://[^./:]+[:/]".into());
    for s in ["local", "lan", "home", "internal", "localhost", "test", r"home\.arpa"] {
        keep(format!(r"^http://[^/:]+\.{s}[:/]"));
    }
    for h in allowed.iter().filter(|h| h.is_ascii()) {
        keep(format!("^http://{}[:/]", h.replace('.', r"\.")));
    }
    Value::Array(v).to_string()
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Shield {
    /// Windows, HTTPS-only: a page is about to open. The address to use instead, if it should
    /// be encrypted.
    pub fn upgrade(&mut self, tab: u64, url: &str) -> Option<String> {
        let to = if self.https_only { upgraded(url, &self.http_allowed) } else { None };
        let Some(to) = to else {
            // Somewhere else now: if that fails, it isn't because of us.
            if self.upgrading.get(&tab).is_some_and(|u| u.https != url) {
                self.upgrading.remove(&tab);
            }
            return None;
        };
        let tries = self.upgrading.get(&tab).filter(|u| u.http == url).map_or(0, |u| u.tries) + 1;
        if tries > 3 {
            // The https page keeps sending us back to http.
            self.upgrading.remove(&tab);
            return Some(format!("{}?u={}", crate::pages::url("insecure"), crate::shared::encode_query(url)));
        }
        self.upgrading.insert(tab, Upgrading { http: url.into(), https: to.clone(), tries, nav: None });
        Some(to)
    }

    pub fn upgrade_started(&mut self, tab: u64, url: &str, nav: u64) {
        if let Some(u) = self.upgrading.get_mut(&tab).filter(|u| u.https == url) {
            u.nav = Some(nav);
        }
    }

    /// A page finished opening, or failed to. The http address to warn about, if it was one we
    /// had upgraded that couldn't be reached.
    pub fn upgrade_ended(&mut self, tab: u64, nav: u64, ok: bool) -> Option<String> {
        if self.upgrading.get(&tab)?.nav != Some(nav) {
            return None; // the http attempt we stopped, or the page before
        }
        self.upgrading.remove(&tab).filter(|_| !ok).map(|u| u.http)
    }
}

impl App {
    pub fn proxied(&self, t: &Tab) -> bool {
        let s = self.settings();
        s.proxy_active() && (t.session.is_some() || s.proxy_everywhere())
    }

    pub fn session(&self, id: Option<u64>) -> Option<&Session> {
        id.and_then(|id| self.sessions.iter().find(|s| s.id == id))
    }

    pub fn session_json(&self, t: &Tab) -> Value {
        self.session(t.session).map_or(Value::Null, |s| json!({"name": s.name, "color": s.color}))
    }

    pub fn new_session(&mut self) -> u64 {
        // Never reuse an id: an old session's processes may still be shutting down.
        let id = self.sessions.iter().map(|s| s.id + 1).max().unwrap_or(0).max(self.last_session + 1);
        let id = id.max(crate::storage::now_secs());
        self.last_session = id;
        let n = (1..).find(|n| !self.sessions.iter().any(|s| s.name == format!("Session {n}"))).unwrap_or(1);
        let color = COLORS[(n + 1) % COLORS.len()].to_string();
        self.sessions.push(Session { id, name: format!("Session {n}"), color });
        id
    }

    /// Open a tab in an isolated session (a new one if `session` is None).
    pub fn open_isolated(&mut self, url: &str, session: Option<u64>) {
        let id = session.filter(|_| self.session(session).is_some()).unwrap_or_else(|| self.new_session());
        self.open_in(url, true, false, None, Some(id));
    }

    fn sessions_dir(&self) -> std::path::PathBuf {
        self.store.dir().join("sessions")
    }

    pub fn session_dir(&self, id: u64) -> std::path::PathBuf {
        self.sessions_dir().join(id.to_string())
    }

    /// Forget sessions that no longer have a tab, and delete their data.
    pub fn prune_sessions(&mut self) {
        let gone: Vec<u64> =
            self.sessions.iter().map(|s| s.id).filter(|id| !self.tabs.iter().any(|t| t.session == Some(*id))).collect();
        for id in gone {
            self.sessions.retain(|s| s.id != id);
            self.temp_permissions.remove(&id.to_string());
            self.session_ctx.remove(&id);
            self.session_args.remove(&id);
            if std::fs::remove_dir_all(self.session_dir(id)).is_err() {
                // Windows: its browser process is still closing and holds the files.
                self.sweep_due = cfg!(windows);
            }
        }
    }

    /// At startup: delete data left by sessions that ended (or by a crash).
    pub fn sweep_sessions(&mut self) {
        self.sweep_due = false;
        for e in std::fs::read_dir(self.sessions_dir()).into_iter().flatten().flatten() {
            let known = e.file_name().to_str().and_then(|n| n.parse().ok()).is_some_and(|id: u64| self.session(Some(id)).is_some());
            if !known {
                self.sweep_due |= std::fs::remove_dir_all(e.path()).is_err() && cfg!(windows);
            }
        }
    }

    pub fn set_level(&mut self, level: &str) {
        let mut s = self.settings().clone();
        s.set_level(level);
        self.apply_settings(s);
    }

    pub fn toggle_proxy(&mut self) {
        let mut s = self.settings().clone();
        if !s.testing_tools {
            return;
        }
        s.proxy_on = !s.proxy_on;
        self.apply_settings(s);
    }

    /// Bring every live tab in line with the proxy settings.
    pub fn sync_proxy(&mut self) {
        #[cfg(target_os = "linux")]
        {
            use crate::lin;
            let s = self.settings().clone();
            // Everyday tabs share one network session with the toolbar.
            if let Some(c) = &self.chrome {
                lin::apply_proxy(c, s.proxy_active() && s.proxy_everywhere(), &s);
            }
            let on: Vec<bool> = self.tabs.iter().map(|t| self.proxied(t)).collect();
            for (t, on) in self.tabs.iter().zip(on) {
                self.shield.borrow_mut().set_bypass(t.id, on);
                if let Some(wv) = &t.webview {
                    lin::apply_proxy(wv, on, &s);
                }
            }
            self.sync_blocking();
        }
        #[cfg(windows)]
        {
            // Close everything in a browser process that was started with other settings. What's
            // on screen comes back at once, other tabs when they're selected.
            let stale = |args: &std::collections::HashMap<u64, String>, key: u64, want: &str| args.get(&key).is_some_and(|a| a != want);
            let (isolated, main) = (self.browser_args(true), self.browser_args(false));
            let restart = stale(&self.session_args, 0, &main);
            for t in self.tabs.iter_mut().filter(|t| t.webview.is_some()) {
                if t.session.map_or(restart, |s| stale(&self.session_args, s, &isolated)) {
                    t.webview = None;
                    t.suspended = false;
                    self.asks.forget(t.id);
                }
            }
            if restart {
                self.close_palette(false);
                self.sidebar = None;
                self.chrome = None;
                self.last_chrome_state.clear();
                self.last_sidebar_state.clear();
            }
            self.retry_open();
        }
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    /// Windows: what the browser process of isolated or everyday tabs is started with.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn browser_args(&self, isolated: bool) -> String {
        let s = self.settings();
        let mut a = browser_args(s, isolated || s.proxy_everywhere());
        // For tests/windows.py. Never in a release: it can open the browser up to other programs.
        if let (true, Ok(more)) = (cfg!(debug_assertions), std::env::var("JUMPBOX_ENGINE_ARGS")) {
            a = format!("{a} {more}");
        }
        a
    }

    /// (Re)build the HTTPS-only rules; afterwards load `then` in its tab.
    #[cfg(target_os = "linux")]
    pub fn sync_https(&mut self, then: Option<(u64, String)>) {
        use crate::{netfilter::NetFilter, UserEvent};
        self.shield.borrow_mut().https_only = self.settings().https_only;
        let rules = self.settings().https_only.then(|| https_rules(&self.http_allowed));
        let proxy = self.proxy.clone();
        NetFilter::set_https(&self.net, rules, move |r| {
            let _ = proxy.send_event(UserEvent::HttpsReady { result: r.map(|_| ()), then });
        });
    }

    /// Windows checks each request itself, so there's nothing to build.
    #[cfg(windows)]
    pub fn sync_https(&mut self, then: Option<(u64, String)>) {
        {
            let mut sh = self.shield.borrow_mut();
            sh.https_only = self.settings().https_only;
            sh.http_allowed = self.http_allowed.clone();
        }
        self.sync_blocking();
        if let Some((tab, url)) = then {
            if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
                let _ = wv.load_url(&url);
            }
        }
    }

    /// The toolbar, sidebar and palette fetch site icons, so HTTPS-only covers them too.
    #[cfg(target_os = "linux")]
    pub fn filter_ui(&self, wv: &wry::WebView, slot: u64, fresh: bool) {
        use wry::WebViewExtUnix;
        let mut net = self.net.borrow_mut();
        let id = u64::MAX - slot; // never a real tab id
        if fresh {
            net.forget(id);
        }
        net.sync(id, &wv.webview(), false);
    }

    /// The user chose to open a site without encryption (until Jumpbox is closed).
    pub fn allow_http(&mut self, tab: u64, url: &str) {
        let host = url::Url::parse(url).ok().filter(|u| u.scheme() == "http").and_then(|u| u.host_str().map(str::to_string));
        let Some(host) = host else { return };
        if !self.http_allowed.contains(&host) {
            self.http_allowed.push(host);
        }
        self.sync_https(Some((tab, url.to_string())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_round_trip() {
        let mut s = Settings::default();
        assert_eq!(s.level(), "standard");
        for l in LEVELS {
            s.set_level(l);
            assert_eq!(s.level(), l);
        }
        s.third_party_cookies = true;
        assert_eq!(s.level(), "custom");
        s.set_level("basic");
        s.proxy_on = true;
        assert!(!s.proxy_active(), "a hidden proxy switch must not route traffic");
    }

    #[test]
    fn windows_arguments() {
        let mut s = Settings { proxy_on: true, ..Default::default() };
        let on = browser_args(&s, true);
        assert!(on.contains(" --proxy-server=http://127.0.0.1:8080 ") && on.contains("trust"));
        s.proxy_url = "socks://10.0.0.5:9050".into();
        assert!(browser_args(&s, true).contains("=socks5://10.0.0.5:9050 ") && !browser_args(&s, true).contains("trust"));
        // Something that slipped past sanitize() must neither add a flag nor go direct.
        for bad in ["http://x:1/ --no-sandbox", "x y", ""] {
            s.proxy_url = bad.into();
            let a = browser_args(&s, true);
            assert!(!a.contains("sandbox") && a.contains("--proxy-server=http://127.0.0.1:9 "), "{a}");
        }
        assert!(!browser_args(&s, false).contains("proxy"), "everyday tabs");
        s.proxy_on = false;
        assert!(!browser_args(&s, true).contains("proxy") && !browser_args(&s, true).contains("cookie"));
        s.third_party_cookies = false;
        assert!(browser_args(&s, false).contains("cookie"));
    }

    #[test]
    fn https_only_exceptions() {
        let up = |u: &str| upgraded(u, &["old.example".to_string()]);
        assert_eq!(up("http://a.example/x?y=1#z").as_deref(), Some("https://a.example/x?y=1#z"));
        assert_eq!(up("HTTP://A.example:80/").as_deref(), Some("https://a.example/"));
        assert_eq!(up("http://127.0.0.1.evil.example/").as_deref(), Some("https://127.0.0.1.evil.example/"));
        for same in ["http://old.example/", "http://192.168.1.1/", "http://[::1]/", "http://nas/", "http://nas.local/", "http://a.example:8080/", "https://a.example/", "about:blank"] {
            assert_eq!(up(same), None, "{same}");
        }
    }

    #[test]
    fn proxy_addresses() {
        assert_eq!(clean_proxy("127.0.0.1:8080").as_deref(), Some("http://127.0.0.1:8080"));
        assert_eq!(clean_proxy("localhost").as_deref(), Some("http://localhost:8080"));
        assert_eq!(clean_proxy("socks5://10.0.0.5:9050").as_deref(), Some("socks5://10.0.0.5:9050"));
        assert_eq!(clean_proxy("ftp://x"), None);
        assert_eq!(clean_proxy("http://x/path"), None);
        assert!(is_loopback("http://127.0.0.1:8080") && is_loopback("http://[::1]:8080") && is_loopback("http://localhost:1"));
        assert!(!is_loopback("http://192.168.1.5:8080") && !is_loopback("http://127.0.0.1.evil.example:8080"));
    }

    #[test]
    fn https_only_upgrades_and_warns() {
        let mut s = Shield::new(false, false, vec![]);
        let (http, https) = ("http://a.example/x", "https://a.example/x");
        assert_eq!(s.upgrade(1, http), None, "off");
        s.https_only = true;
        // Works over https.
        assert_eq!(s.upgrade(1, http).as_deref(), Some(https));
        assert_eq!(s.upgrade_ended(1, 10, false), None, "that was the http attempt being stopped");
        assert_eq!(s.upgrade(1, https), None);
        s.upgrade_started(1, https, 11);
        assert_eq!(s.upgrade_ended(1, 11, true), None);
        // Doesn't, and the page before it was still finishing.
        s.upgrade(1, http);
        s.upgrade(1, https);
        s.upgrade_started(1, https, 21);
        assert_eq!(s.upgrade_ended(1, 19, true), None);
        assert_eq!(s.upgrade_ended(1, 21, false).as_deref(), Some(http));
        assert_eq!(s.upgrade_ended(1, 21, false), None, "only once");
        // A redirect elsewhere fails: not ours to warn about.
        s.upgrade(1, http);
        s.upgrade(1, https);
        s.upgrade_started(1, https, 31);
        s.upgrade(1, "https://b.example/");
        assert_eq!(s.upgrade_ended(1, 31, false), None);
        // https that redirects to http for ever.
        for _ in 0..3 {
            assert_eq!(s.upgrade(1, http).as_deref(), Some(https));
            s.upgrade(1, https);
        }
        assert!(s.upgrade(1, http).unwrap().contains("insecure"));
        s.http_allowed.push("a.example".into());
        assert_eq!(s.upgrade(1, http), None);
    }
}
