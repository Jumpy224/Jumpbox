//! Recon panel: what the current page reveals about how it's set up.
//!
//! Passive only. Everything comes from the response the browser already has, its cookie jar,
//! the certificate and the page's own markup; no extra request is ever sent to the site.
//! Findings are leads to look into, not proof of a vulnerability.
//!
//! What the page script returns is under the page's control, so it's parsed into plain
//! capped data here and escaped wherever it's shown. Cookie values are never collected.

use crate::App;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Collected data for one page.
#[derive(Default, Clone, Debug)]
pub struct Data {
    pub url: String,
    pub status: u32,
    pub headers: Vec<(String, String)>,
    pub cookies: Vec<Cookie>,
    pub cert: Option<Cert>,
    /// Read through the testing proxy: the certificate is the proxy's.
    pub proxied: bool,
    pub page: Page,
}

#[derive(Serialize, Default, Clone, Debug)]
pub struct Cookie {
    pub name: String,
    pub domain: String,
    pub secure: bool,
    pub http_only: bool,
    /// "Strict" | "Lax" | "None"
    pub same_site: String,
    /// Survives closing the browser.
    pub persistent: bool,
}

#[derive(Serialize, Default, Clone, Debug)]
pub struct Cert {
    pub subject: String,
    pub issuer: String,
    pub names: Vec<String>,
    pub from: String,
    pub until: String,
    pub days_left: i64,
}

/// What the page's markup shows (see SCRIPT).
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Page {
    pub scripts: Vec<Script>,
    pub inline_scripts: u32,
    pub inline_handlers: u32,
    pub forms: Vec<Form>,
    pub frames: Vec<String>,
    pub hosts: Vec<String>,
    pub libraries: Vec<String>,
    pub generator: String,
    pub meta_csp: String,
    pub comments: Vec<String>,
    pub storage_keys: Vec<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Script {
    pub src: String,
    pub integrity: bool,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Form {
    pub action: String,
    pub method: String,
    pub fields: Vec<Field>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
#[serde(default)]
pub struct Field {
    pub name: String,
    pub kind: String,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    High,
    Medium,
    Low,
    Info,
    Good,
}

#[derive(Serialize, Clone, Debug)]
pub struct Finding {
    pub level: Level,
    pub title: String,
    pub detail: String,
}

/// Runs in the page. Read-only, and everything is cut to size.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const SCRIPT: &str = r#"(() => {
  const cut = (s, n) => String(s == null ? '' : s).slice(0, n || 300);
  const all = (q, n) => Array.from(document.querySelectorAll(q)).slice(0, n);
  const host = u => { try { const x = new URL(u, location.href); return /^(https?|wss?):$/.test(x.protocol) ? x.host : ''; } catch { return ''; } };
  const libs = [], lib = (n, f) => { try { const v = f(); if (v) libs.push(cut(n + ' ' + v, 60)); } catch {} };
  lib('jQuery', () => window.jQuery.fn.jquery); lib('AngularJS', () => window.angular.version.full);
  lib('Angular', () => document.querySelector('[ng-version]').getAttribute('ng-version'));
  lib('React', () => window.React.version); lib('Vue', () => window.Vue.version);
  lib('Lodash/Underscore', () => window._.VERSION); lib('Bootstrap', () => window.bootstrap.Tooltip.VERSION);
  lib('Moment', () => window.moment.version); lib('Handlebars', () => window.Handlebars.VERSION);
  const comments = [], walk = document.createTreeWalker(document, NodeFilter.SHOW_COMMENT);
  while (comments.length < 30 && walk.nextNode()) { const t = walk.currentNode.data.trim(); if (t.length > 2) comments.push(cut(t, 200)); }
  let keys = []; try { keys = Object.keys(localStorage).slice(0, 40).map(k => cut(k, 80)); } catch {}
  const hosts = new Set();
  all('[src],link[href]', 3000).forEach(e => hosts.add(host(e.src || e.href)));
  performance.getEntriesByType('resource').slice(0, 3000).forEach(e => hosts.add(host(e.name)));
  hosts.delete(''); hosts.delete(location.host);
  return {
    scripts: all('script[src]', 200).map(s => ({ src: cut(s.src), integrity: !!s.integrity })),
    inline_scripts: all('script:not([src])', 5000).filter(s => !/json/i.test(s.type)).length,
    inline_handlers: all('[onclick],[onload],[onerror],[onsubmit],[onchange],[onmouseover]', 5000).length,
    forms: all('form', 40).map(f => ({
      action: cut(new URL(f.getAttribute('action') || '', location.href).href), method: cut(f.getAttribute('method') || 'get', 10).toUpperCase(),
      fields: Array.from(f.elements).filter(e => e.name || e.type === 'password').slice(0, 40).map(e => ({ name: cut(e.name, 80), kind: cut(e.type, 20) })),
    })),
    frames: all('iframe', 40).map(f => cut(f.src || '(no address)')),
    hosts: Array.from(hosts).sort().slice(0, 100).map(h => cut(h, 120)),
    libraries: libs,
    generator: cut(document.querySelector('meta[name=generator i]')?.content, 100),
    meta_csp: cut(document.querySelector('meta[http-equiv="content-security-policy" i]')?.content, 2000),
    comments, storage_keys: keys,
  };
})()"#;

impl Data {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn host(&self) -> String {
        url::Url::parse(&self.url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default()
    }
}

/// Addresses that are normally only reachable on the user's own network.
fn is_local(host: &str) -> bool {
    if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v) => v.is_loopback() || v.is_private() || v.is_link_local(),
            std::net::IpAddr::V6(v) => v.is_loopback() || (v.segments()[0] & 0xfe00) == 0xfc00,
        };
    }
    !host.contains('.') || [".local", ".lan", ".home", ".internal", ".localhost", ".test"].iter().any(|s| host.ends_with(s))
}

/// The sources that apply to scripts: script-src, or default-src when it isn't given.
fn script_sources(csp: &str) -> Option<Vec<String>> {
    let find = |name: &str| {
        csp.split(';').find_map(|d| {
            let mut words = d.split_whitespace();
            words.next().filter(|w| w.eq_ignore_ascii_case(name)).map(|_| words.map(str::to_lowercase).collect::<Vec<_>>())
        })
    };
    find("script-src").or_else(|| find("default-src"))
}

fn has_directive(csp: &str, name: &str) -> bool {
    csp.split([';', ',']).any(|d| d.split_whitespace().next().is_some_and(|w| w.eq_ignore_ascii_case(name)))
}

fn looks_like_session(name: &str) -> bool {
    let n = name.to_lowercase();
    ["sess", "sid", "auth", "token", "jwt", "login"].iter().any(|k| n.contains(k)) && !n.contains("csrf") && !n.contains("xsrf")
}

pub fn analyse(d: &Data) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut add = |level, title: &str, detail: String| out.push(Finding { level, title: title.into(), detail });
    use Level::*;
    let https = d.url.starts_with("https://");
    let host = d.host();

    if https {
        match d.header("strict-transport-security") {
            None => add(Medium, "No HSTS", "Without Strict-Transport-Security, a first visit over http can be intercepted.".into()),
            Some(v) => {
                let age = v
                    .split(';')
                    .find_map(|p| p.trim().to_lowercase().strip_prefix("max-age=").map(|n| n.trim_matches('"').to_string()))
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(0);
                if age < 15_552_000 {
                    add(Low, "Short HSTS", format!("max-age is {} days; 180 or more is usual.", age / 86_400));
                } else {
                    add(Good, "HSTS", v.into());
                }
            }
        }
    } else {
        let level = if is_local(&host) { Low } else { High };
        add(level, "Not encrypted", "The page was loaded over http, so anyone on the network path can read or change it.".into());
    }

    let csp: String = d
        .headers
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_, v)| v.as_str())
        .chain((!d.page.meta_csp.is_empty()).then_some(d.page.meta_csp.as_str()))
        .collect::<Vec<_>>()
        .join("; ");
    if csp.is_empty() {
        let extra = if d.header("content-security-policy-report-only").is_some() { " There is a report-only policy, which blocks nothing." } else { "" };
        add(Medium, "No Content-Security-Policy", format!("Nothing limits which scripts can run if there's an injection.{extra}"));
    } else {
        let src = script_sources(&csp);
        let strict = src.as_ref().is_some_and(|s| s.iter().any(|x| x.starts_with("'nonce-") || x.starts_with("'sha")));
        let mut weak: Vec<&str> = Vec::new();
        match &src {
            None => weak.push("it doesn't restrict scripts"),
            Some(s) => {
                let has = |w: &str| s.iter().any(|x| x == w);
                // Browsers ignore 'unsafe-inline' when a nonce or hash is present.
                if has("'unsafe-inline'") && !strict {
                    weak.push("'unsafe-inline' scripts are allowed");
                }
                if has("'unsafe-eval'") {
                    weak.push("'unsafe-eval' is allowed");
                }
                if (has("*") || has("http:") || has("https:")) && !has("'strict-dynamic'") {
                    weak.push("scripts can come from any site");
                }
                if has("data:") {
                    weak.push("data: scripts are allowed");
                }
            }
        }
        if weak.is_empty() {
            add(Good, "Content-Security-Policy", "Restricts scripts, with no obvious weak spots.".into());
        } else {
            add(Medium, "Weak Content-Security-Policy", format!("{}.", weak.join("; ")));
        }
    }

    // frame-ancestors only counts in the header, not in a <meta> tag.
    let framed = d.headers.iter().any(|(n, v)| n.eq_ignore_ascii_case("content-security-policy") && has_directive(v, "frame-ancestors"));
    if framed || d.header("x-frame-options").is_some() {
        add(Good, "Framing restricted", "Other sites can't freely embed this page.".into());
    } else {
        add(Low, "Can be framed", "No X-Frame-Options or frame-ancestors, so clickjacking may be possible.".into());
    }
    if d.header("x-content-type-options").is_some_and(|v| v.trim().eq_ignore_ascii_case("nosniff")) {
        add(Good, "nosniff", "X-Content-Type-Options is set.".into());
    } else {
        add(Low, "No nosniff", "X-Content-Type-Options isn't set, so file types can be guessed.".into());
    }
    if d.header("referrer-policy").is_none() {
        add(Info, "No Referrer-Policy", "The browser's default applies.".into());
    }
    if d.header("access-control-allow-origin").map(str::trim) == Some("*") {
        add(Info, "CORS open to all", "Any site can read this response, without the visitor's cookies.".into());
    }
    for name in ["server", "x-powered-by", "x-aspnet-version", "x-generator"] {
        if let Some(v) = d.header(name).filter(|v| name != "server" || v.bytes().any(|b| b.is_ascii_digit())) {
            add(Info, "Software revealed", format!("{name}: {v}"));
        }
    }

    for c in &d.cookies {
        let mut missing = Vec::new();
        if https && !c.secure {
            missing.push("Secure");
        }
        if !c.http_only {
            missing.push("HttpOnly");
        }
        if c.same_site == "None" {
            missing.push("SameSite");
        }
        let session = looks_like_session(&c.name);
        // A script-readable preference cookie is normal; a session cookie isn't.
        if session && !missing.is_empty() {
            add(Medium, "Session cookie not locked down", format!("{} has no {}.", c.name, missing.join(", ")));
        } else if missing.contains(&"Secure") {
            add(Low, "Cookie without Secure", format!("{} can be sent over http.", c.name));
        }
    }

    for f in &d.page.forms {
        let password = f.fields.iter().any(|x| x.kind == "password");
        if password && (!https || f.action.starts_with("http://")) && !is_local(&host) {
            add(High, "Password sent without encryption", format!("Form to {}", f.action));
        }
        if password && f.method == "GET" {
            add(High, "Password in the address", format!("The form to {} uses GET, so the password ends up in logs and history.", f.action));
        }
        let token = f.fields.iter().any(|x| {
            let n = x.name.to_lowercase();
            x.kind == "hidden" && ["csrf", "xsrf", "token", "nonce", "authenticity"].iter().any(|k| n.contains(k))
        });
        if f.method == "POST" && !token {
            add(Info, "Form without a visible CSRF token", format!("{} may rely on SameSite cookies or a header instead.", f.action));
        }
    }

    let script_host = |s: &Script| url::Url::parse(&s.src).ok().and_then(|u| u.host_str().map(str::to_string));
    let outside: Vec<&Script> = d.page.scripts.iter().filter(|s| script_host(s).is_some_and(|h| h != host)).collect();
    let unchecked = outside.iter().filter(|s| !s.integrity).count();
    if unchecked > 0 {
        add(Info, "Outside scripts without integrity checks", format!("{unchecked} of {} scripts from other hosts have no integrity attribute.", outside.len()));
    }
    if https && d.page.scripts.iter().any(|s| s.src.starts_with("http://")) {
        add(Medium, "Mixed content", "The page refers to scripts over http.".into());
    }
    if let Some(c) = d.cert.as_ref().filter(|_| !d.proxied) {
        if c.days_left < 0 {
            add(High, "Certificate expired", format!("It ran out on {}.", c.until));
        } else if c.days_left < 14 {
            add(Low, "Certificate expires soon", format!("{} days left.", c.days_left));
        }
    }
    out.sort_by_key(|f| f.level);
    out
}

/// One line of text, safe inside Markdown.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn line(s: &str) -> String {
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().replace('|', "\\|").replace('<', "&lt;").replace('[', "\\[").replace('`', "'")
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn markdown(d: &Data, when: &str) -> String {
    let mut o = format!("# Recon: {}\n\n- URL: {}\n- Status: {}\n- Date: {when}\n", line(&d.host()), line(&d.url), d.status);
    o += "- Method: passive, from a normal page load. These are leads to check, not confirmed vulnerabilities.\n";
    if d.proxied {
        o += "- Loaded through a proxy, which may have changed the response.\n";
    }
    o += "\n## Findings\n\n| Level | Finding | Detail |\n|---|---|---|\n";
    for f in analyse(d) {
        o += &format!("| {:?} | {} | {} |\n", f.level, line(&f.title), line(&f.detail));
    }
    let mut section = |title: &str, items: Vec<String>| {
        if !items.is_empty() {
            o += &format!("\n## {title}\n\n{}\n", items.iter().map(|i| format!("- {}", line(i))).collect::<Vec<_>>().join("\n"));
        }
    };
    // Set-Cookie carries the values.
    section("Response headers", d.headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("set-cookie")).map(|(n, v)| format!("{n}: {v}")).collect());
    section("Cookies (values left out)", d.cookies.iter().map(|c| {
        let flags = [(c.secure, "Secure"), (c.http_only, "HttpOnly"), (c.persistent, "persistent")];
        let on: Vec<&str> = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
        format!("{} ({}) SameSite={} {}", c.name, c.domain, c.same_site, on.join(" "))
    }).collect());
    if let Some(c) = &d.cert {
        section("Certificate", vec![format!("Subject: {}", c.subject), format!("Issuer: {}", c.issuer), format!("Valid: {} to {}", c.from, c.until), format!("Names: {}", c.names.join(", "))]);
    }
    section("Forms", d.page.forms.iter().map(|f| {
        format!("{} {} ({})", f.method, f.action, f.fields.iter().map(|x| format!("{}:{}", x.name, x.kind)).collect::<Vec<_>>().join(", "))
    }).collect());
    section("Scripts", d.page.scripts.iter().map(|s| s.src.clone()).collect());
    section("Other hosts contacted", d.page.hosts.clone());
    section("Libraries", d.page.libraries.iter().cloned().chain((!d.page.generator.is_empty()).then(|| d.page.generator.clone())).collect());
    section("HTML comments", d.page.comments.clone());
    o
}

#[derive(Default)]
pub struct Recon {
    /// (tab, url) that `data` is for, or that's being collected.
    target: Option<(u64, String)>,
    pub data: Option<Data>,
}

impl App {
    pub fn recon_open(&self) -> bool {
        let s = self.settings();
        crate::isolate::SUPPORTED && s.testing_tools && s.sidebar_open && !s.sidebar_collapsed && s.sidebar_panel == "recon"
    }

    /// Collect for the page on screen, if the panel is showing and hasn't got it yet.
    pub fn recon_refresh(&mut self, again: bool) {
        if !self.recon_open() {
            self.recon = Recon::default();
            return;
        }
        let now = self
            .active_tab()
            .filter(|t| crate::pages::is_web(&t.url) && !t.loading && t.webview.is_some())
            .map(|t| (t.id, t.url.clone()));
        if now == self.recon.target && !again {
            return;
        }
        self.recon = Recon { target: now.clone(), data: None };
        self.sidebar_dirty = true;
        #[cfg(target_os = "linux")]
        if let Some((tab, _)) = now {
            let proxied = self.active_tab().is_some_and(|t| self.proxied(t));
            self.with_active_webview(|wv| crate::lin::recon(wv, tab, proxied, self.proxy.clone()));
        }
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn on_recon(&mut self, tab: u64, data: Data) {
        // Too late if the tab moved on in the meantime.
        if self.recon.target.as_ref().is_some_and(|(t, u)| *t == tab && *u == data.url) {
            self.recon.data = Some(data);
            self.sidebar_dirty = true;
        }
    }

    pub fn recon_json(&self) -> Value {
        let Some(d) = &self.recon.data else { return json!({ "waiting": self.recon.target.is_some() }) };
        if d.status == 0 && d.headers.is_empty() {
            return json!({ "failed": true });
        }
        let headers: Vec<_> = d.headers.iter().filter(|(n, _)| !n.eq_ignore_ascii_case("set-cookie")).collect();
        json!({
            "url": d.url, "host": d.host(), "status": d.status, "proxied": d.proxied,
            "findings": analyse(d), "headers": headers, "cookies": d.cookies, "cert": d.cert, "page": d.page,
        })
    }

    /// Put the report on the clipboard.
    pub fn recon_copy(&self) {
        #[cfg(target_os = "linux")]
        if let Some(d) = self.recon.data.as_ref().filter(|d| d.status != 0) {
            let when = crate::shield::format_local_time();
            gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_text(&markdown(d, &when));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(url: &str, headers: &[(&str, &str)]) -> Data {
        Data { url: url.into(), status: 200, headers: headers.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(), ..Default::default() }
    }
    fn level(d: &Data, title: &str) -> Option<Level> {
        analyse(d).into_iter().find(|f| f.title == title).map(|f| f.level)
    }

    #[test]
    fn bare_and_hardened_sites() {
        let bare = data("https://shop.example/", &[("Server", "nginx/1.18.0")]);
        for t in ["No HSTS", "No Content-Security-Policy", "Can be framed", "No nosniff", "Software revealed"] {
            assert!(level(&bare, t).is_some(), "{t}");
        }
        let good = data("https://shop.example/", &[
            ("strict-transport-security", "max-age=31536000; includeSubDomains"),
            ("content-security-policy", "default-src 'self'; frame-ancestors 'none'"),
            ("x-content-type-options", "nosniff"), ("referrer-policy", "no-referrer"), ("server", "nginx"),
        ]);
        assert!(analyse(&good).iter().all(|f| f.level == Level::Good), "{:?}", analyse(&good));
    }

    #[test]
    fn csp_weak_spots() {
        let weak = |csp: &str| level(&data("https://a.example/", &[("Content-Security-Policy", csp)]), "Weak Content-Security-Policy").is_some();
        assert!(weak("script-src 'self' 'unsafe-inline'"));
        assert!(weak("default-src *"));
        assert!(weak("img-src 'self'"));
        assert!(!weak("script-src 'nonce-abc' 'unsafe-inline'"), "ignored next to a nonce");
        assert!(!weak("default-src *; script-src 'self'"), "script-src wins");
        // frame-ancestors has no effect in a meta tag.
        let mut d = data("https://a.example/", &[]);
        d.page.meta_csp = "default-src 'self'; frame-ancestors 'none'".into();
        assert!(level(&d, "Can be framed").is_some() && level(&d, "No Content-Security-Policy").is_none());
    }

    #[test]
    fn encryption_and_local_addresses() {
        assert_eq!(level(&data("http://shop.example/", &[]), "Not encrypted"), Some(Level::High));
        for u in ["http://192.168.1.10:8006/", "http://localhost/", "http://pi.local/", "http://router/"] {
            assert_eq!(level(&data(u, &[]), "Not encrypted"), Some(Level::Low), "{u}");
        }
        assert!(!is_local("192.168.1.10.evil.example"));
    }

    #[test]
    fn cookies_and_forms() {
        let mut d = data("https://a.example/", &[]);
        let c = |name: &str, secure, http_only| Cookie { name: name.into(), secure, http_only, same_site: "Lax".into(), ..Default::default() };
        d.cookies = vec![c("theme", true, false)];
        assert!(level(&d, "Session cookie not locked down").is_none());
        d.cookies = vec![c("PHPSESSID", true, false)];
        assert_eq!(level(&d, "Session cookie not locked down"), Some(Level::Medium));
        d.cookies = vec![c("PHPSESSID", true, true)];
        assert!(level(&d, "Session cookie not locked down").is_none());
        let f = |n: &str, k: &str| Field { name: n.into(), kind: k.into() };
        d.page.forms = vec![Form { action: "https://a.example/login".into(), method: "GET".into(), fields: vec![f("p", "password")] }];
        assert_eq!(level(&d, "Password in the address"), Some(Level::High));
        d.page.forms = vec![Form { action: "https://a.example/x".into(), method: "POST".into(), fields: vec![f("csrf_token", "hidden")] }];
        assert!(level(&d, "Form without a visible CSRF token").is_none());
    }

    #[test]
    fn report_has_no_cookie_values_or_broken_tables() {
        let mut d = data("https://a.example/", &[("set-cookie", "sid=SECRET"), ("x-powered-by", "a|b\n<script>"), ("x-a", "![](https://evil.example/i.png)")]);
        d.page.comments = vec!["one\n# two".into()];
        let md = markdown(&d, "today");
        assert!(!md.contains("SECRET") && !md.contains("<script>") && !md.contains("\n# two"));
        assert!(md.contains("a\\|b") && !md.contains("![]"));
    }

    #[test]
    fn odd_page_data_is_harmless() {
        assert!(serde_json::from_str::<Page>(r#"{"forms":[{}],"extra":1}"#).is_ok());
        assert!(serde_json::from_str::<Page>(r#"{"forms":"nope"}"#).is_err()); // falls back to empty
    }
}
