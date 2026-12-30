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
//! proxy when that process starts. So only isolated tabs can use it there, and switching it
//! restarts them. The levels need WebKitGTK (HTTPS-only and the cookie policy).

use crate::groups::COLORS;
use crate::storage::Settings;
use crate::{App, Tab};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Security levels, HTTPS-only and sending every tab through the proxy.
pub const FULL: bool = cfg!(target_os = "linux");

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
        FULL && self.proxy_all_tabs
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

/// Setting these replaces wry's own arguments, so those come first.
#[cfg_attr(not(windows), allow(dead_code))]
fn browser_args(s: &Settings) -> String {
    let mut a = String::from("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --autoplay-policy=no-user-gesture-required");
    if s.proxy_active() {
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
            // Close every tab whose session started with other proxy settings. The one on
            // screen comes back at once, the rest when they're selected.
            let want = self.browser_args();
            for t in self.tabs.iter_mut().filter(|t| t.webview.is_some()) {
                let Some(s) = t.session else { continue };
                if self.session_args.get(&s).is_some_and(|a| *a != want) {
                    t.webview = None;
                    t.suspended = false;
                    self.asks.forget(t.id);
                }
            }
            if self.active_tab().is_some_and(|t| t.webview.is_none()) {
                self.activate(self.active);
            }
        }
        self.chrome_dirty = true;
        self.sidebar_dirty = true;
    }

    /// Windows: what an isolated session's browser process is started with.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn browser_args(&self) -> String {
        browser_args(self.settings())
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
        #[cfg(target_os = "linux")]
        self.sync_https(Some((tab, url.to_string())));
        #[cfg(not(target_os = "linux"))]
        let _ = tab;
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
        let on = browser_args(&s);
        assert!(on.contains(" --proxy-server=http://127.0.0.1:8080 ") && on.contains("trust"));
        s.proxy_url = "socks://10.0.0.5:9050".into();
        assert!(browser_args(&s).contains("=socks5://10.0.0.5:9050 ") && !browser_args(&s).contains("trust"));
        // Something that slipped past sanitize() must neither add a flag nor go direct.
        for bad in ["http://x:1/ --no-sandbox", "x y", ""] {
            s.proxy_url = bad.into();
            let a = browser_args(&s);
            assert!(!a.contains("sandbox") && a.contains("--proxy-server=http://127.0.0.1:9 "), "{a}");
        }
        s.proxy_on = false;
        assert!(!browser_args(&s).contains("proxy"));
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
}
