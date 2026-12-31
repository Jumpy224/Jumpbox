//! Request log: what a page asks for while the panel is open, and "Copy as curl".
//!
//! Kept in memory only, capped, and only recorded while the panel is showing. Cookies and
//! sign-in headers are in here (that's what makes a copied command work), and so is whatever was
//! typed into a form, so the panel hides those values and passwords, and the command leaves them
//! out unless asked.

use crate::{secrets, App};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;

const MAX: usize = 1000;
pub const MAX_BODY: usize = 64 * 1024;

#[derive(Default, Clone, Debug)]
pub struct Entry {
    pub id: u64,
    pub tab: u64,
    pub method: String,
    pub url: String,
    pub request: Vec<(String, String)>,
    /// What was sent, when the engine lets us see it.
    pub body: Option<String>,
    /// 0 while waiting.
    pub status: u32,
    pub response: Vec<(String, String)>,
    pub mime: String,
    pub ms: Option<u64>,
    pub error: String,
    /// Windows: when it was sent.
    pub started: Option<std::time::Instant>,
}

#[derive(Default)]
pub struct Log {
    pub recording: bool,
    /// Keep earlier pages' requests.
    pub keep: bool,
    changed: bool,
    /// Time to show the changes.
    pub due: bool,
    /// Called on the first change since the panel last caught up: engine callbacks don't wake
    /// the event loop by themselves.
    pub wake: Option<Box<dyn Fn()>>,
    /// Windows: the latest page responses in each tab, for the recon panel.
    #[cfg(windows)]
    pub pages: std::collections::VecDeque<Entry>,
    next: u64,
    entries: std::collections::VecDeque<Entry>,
    /// Sent with requests that haven't been reported yet: (tab, method, url, body).
    bodies: std::collections::VecDeque<(u64, String, String, String)>,
}

pub type Shared = Rc<RefCell<Log>>;

impl Log {
    fn touch(&mut self) {
        if !std::mem::replace(&mut self.changed, true) && self.recording {
            if let Some(f) = &self.wake {
                f();
            }
        }
    }

    pub fn add(&mut self, mut e: Entry) -> u64 {
        self.next += 1;
        e.id = self.next;
        for h in e.request.iter_mut().chain(e.response.iter_mut()) {
            cap(&mut h.1, 8000);
        }
        cap(&mut e.url, 8000);
        if e.body.is_none() {
            let at = self.bodies.iter().position(|(t, m, u, _)| *t == e.tab && *m == e.method && same_page(u, &e.url));
            e.body = at.and_then(|i| self.bodies.remove(i)).map(|b| b.3);
        }
        if let Some(b) = &mut e.body {
            cap(b, MAX_BODY);
        }
        self.entries.push_back(e);
        if self.entries.len() > MAX {
            self.entries.pop_front();
        }
        self.touch();
        self.next
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn edit(&mut self, id: u64, f: impl FnOnce(&mut Entry)) {
        if let Some(e) = self.entries.iter_mut().rev().find(|e| e.id == id) {
            f(e);
            self.touch();
        }
    }

    /// Windows: the answer to a request logged earlier, or one that wasn't.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn answered(&mut self, mut e: Entry) {
        let same = |o: &&mut Entry| o.tab == e.tab && o.status == 0 && o.error.is_empty() && o.method == e.method && same_page(&o.url, &e.url);
        let Some(old) = self.entries.iter_mut().find(same) else {
            self.add(e);
            return;
        };
        e.id = old.id;
        e.ms = old.started.map(|t| t.elapsed().as_millis() as u64);
        e.body = e.body.or(old.body.take());
        *old = e;
        self.touch();
    }

    /// Linux: a page saying what it sent with a request (see ui/watch.js). It can arrive before
    /// or after the request itself.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn sent(&mut self, tab: u64, method: &str, url: &str, body: &str) {
        if !self.recording {
            return;
        }
        let mut body = body.to_string();
        cap(&mut body, MAX_BODY);
        let same = |e: &&mut Entry| e.tab == tab && e.body.is_none() && e.method == method && same_page(&e.url, url);
        if let Some(e) = self.entries.iter_mut().rev().find(same) {
            e.body = Some(body);
            self.touch();
        } else {
            self.bodies.push_back((tab, method.to_string(), url.to_string(), body));
            if self.bodies.len() > 50 {
                self.bodies.pop_front();
            }
        }
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn clear(&mut self, tab: u64) {
        self.entries.retain(|e| e.tab != tab);
        self.bodies.retain(|b| b.0 != tab);
        self.touch();
    }

    /// A new page opened: drop the last page's requests, but not the ones that led here.
    pub fn new_page(&mut self, tab: u64, url: &str) {
        if self.keep {
            return;
        }
        let first = self.entries.iter().rev().find(|e| e.tab == tab && same_page(&e.url, url)).map_or(u64::MAX, |e| e.id);
        self.entries.retain(|e| e.tab != tab || e.id >= first);
        self.touch();
    }

    fn view(&self, tab: u64) -> Vec<Value> {
        self.entries.iter().filter(|e| e.tab == tab).map(|e| {
            json!({"id": e.id, "method": e.method, "url": secrets::hide_in_url(&e.url, &[]), "status": e.status, "type": kind(e), "ms": e.ms, "error": e.error})
        }).collect()
    }
}

fn cap(s: &mut String, max: usize) {
    if s.len() > max {
        let end = (0..=max).rev().find(|&i| s.is_char_boundary(i)).unwrap_or(0);
        s.truncate(end);
    }
}

fn same_page(a: &str, b: &str) -> bool {
    a.split('#').next() == b.split('#').next()
}

/// Values worth hiding: anyone holding one is signed in as the user.
pub fn is_secret(header: &str) -> bool {
    ["cookie", "set-cookie", "authorization", "proxy-authorization"].iter().any(|h| header.eq_ignore_ascii_case(h))
}

fn kind(e: &Entry) -> &'static str {
    let mime = e.mime.to_ascii_lowercase();
    let has = |s: &str| mime.contains(s);
    if has("html") {
        "page"
    } else if has("javascript") {
        "script"
    } else if has("css") {
        "style"
    } else if has("json") || has("xml") && !has("svg") {
        "data"
    } else if mime.starts_with("image/") {
        "image"
    } else if has("font") {
        "font"
    } else if mime.starts_with("audio/") || mime.starts_with("video/") {
        "media"
    } else {
        "other"
    }
}

/// Quote for bash. Pages choose addresses and bodies, so nothing in them may run or move the
/// cursor when the command is pasted.
fn quote(s: &str) -> String {
    if s.chars().any(char::is_control) {
        let mut o = String::from("$'");
        for c in s.chars() {
            match c {
                '\'' => o += "\\'",
                '\\' => o += "\\\\",
                c if c.is_control() => {
                    let mut buf = [0; 4];
                    for b in c.encode_utf8(&mut buf).bytes() {
                        o += &format!("\\x{b:02x}");
                    }
                }
                c => o.push(c),
            }
        }
        o + "'"
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// The same request without the values of passwords.
fn without_secrets(mut e: Entry, known: &[&str]) -> Entry {
    e.url = secrets::hide_in_url(&e.url, known);
    e.body = e.body.map(|b| secrets::hide_in_body(&b, known));
    for (n, v) in &mut e.request {
        if n.eq_ignore_ascii_case("referer") {
            *v = secrets::hide_in_url(v, known);
        }
    }
    e
}

/// The request as a curl command. `secrets`: include cookies and sign-in headers.
pub fn curl(e: &Entry, secrets: bool) -> String {
    let mut parts = vec![format!("curl {}", quote(&e.url))];
    let default = if e.body.is_some() { "POST" } else { "GET" };
    if e.method != default {
        parts.push(if e.method == "HEAD" { "--head".into() } else { format!("-X {}", quote(&e.method)) });
    }
    let mut packed = false;
    for (n, v) in &e.request {
        let l = n.to_ascii_lowercase();
        // curl works these out itself, and names starting with ":" aren't real headers.
        if ["host", "content-length", "connection"].contains(&l.as_str()) || l.starts_with(':') || (is_secret(n) && !secrets) {
            continue;
        }
        if l == "accept-encoding" {
            packed = true;
            continue;
        }
        // "Name;" is how curl sends a header with no value.
        parts.push(format!("-H {}", quote(&if v.is_empty() { format!("{n};") } else { format!("{n}: {v}") })));
    }
    if let Some(b) = &e.body {
        parts.push(format!("--data-raw {}", quote(b)));
    }
    if packed {
        parts.push("--compressed".into());
    }
    parts.join(" \\\n  ")
}

impl App {
    fn requests_open(&self) -> bool {
        let s = self.settings();
        s.testing_tools && s.sidebar_open && !s.sidebar_collapsed && s.sidebar_panel == "requests"
    }

    /// Start or stop recording with the panel, and notice new entries.
    pub fn sync_requests(&mut self) {
        let open = self.requests_open();
        let mut log = self.log.borrow_mut();
        if open != log.recording {
            log.recording = open;
            log.changed = false;
            #[cfg(target_os = "linux")]
            for t in &self.tabs {
                if let Some(wv) = &t.webview {
                    crate::lin::watch_page(wv, open);
                }
            }
            #[cfg(windows)]
            {
                drop(log);
                self.sync_blocking();
                log = self.log.borrow_mut();
            }
        }
        if open && std::mem::take(&mut log.due) {
            log.changed = false;
            self.sidebar_dirty = true;
        }
    }

    pub fn requests_json(&self) -> Value {
        let log = self.log.borrow();
        let t = self.active_tab();
        json!({
            "keep": log.keep,
            "web": t.is_some_and(|t| crate::pages::is_web(&t.url)),
            "list": t.map(|t| log.view(t.id)).unwrap_or_default(),
        })
    }

    /// Everything about one request, for the panel. Secret values stay here.
    pub fn request_detail(&self, id: u64) -> Value {
        let log = self.log.borrow();
        let Some(e) = log.get(id) else { return Value::Null };
        let e = &without_secrets(e.clone(), &self.saved_passwords());
        let show = |h: &[(String, String)]| -> Vec<Value> {
            h.iter().map(|(n, v)| json!([n, if is_secret(n) { "(hidden)" } else { v }])).collect()
        };
        json!({"id": id, "request": show(&e.request), "response": show(&e.response), "body": e.body, "mime": e.mime,
               "unseen_body": e.body.is_none() && !["GET", "HEAD", "OPTIONS"].contains(&e.method.as_str())})
    }

    pub fn copy_curl(&self, id: u64, secrets: bool) {
        let Some(mut e) = self.log.borrow().get(id).cloned() else { return };
        if !secrets {
            e = without_secrets(e, &self.saved_passwords());
        }
        #[cfg(target_os = "linux")]
        self.with_active_webview(|wv| crate::lin::complete_request(wv, e, secrets, move |e| crate::copy_text(&curl(&e, secrets))));
        #[cfg(windows)]
        crate::copy_text(&curl(&e, secrets));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(method: &str, url: &str) -> Entry {
        Entry { method: method.into(), url: url.into(), tab: 1, ..Default::default() }
    }

    #[test]
    fn plain_and_posted_requests() {
        let mut e = entry("GET", "https://a.example/?a=1&b=2");
        e.request = vec![("Host".into(), "a.example".into()), ("Accept-Encoding".into(), "br".into()), ("X-A".into(), "".into())];
        assert_eq!(curl(&e, false), "curl 'https://a.example/?a=1&b=2' \\\n  -H 'X-A;' \\\n  --compressed");
        let mut e = entry("POST", "https://a.example/");
        assert!(curl(&e, false).contains("-X 'POST'"), "no body seen");
        e.body = Some("it's=1".into());
        assert_eq!(curl(&e, false), "curl 'https://a.example/' \\\n  --data-raw 'it'\\''s=1'");
        e.method = "PUT".into();
        assert!(curl(&e, false).contains("-X 'PUT'"));
    }

    #[test]
    fn secrets_only_when_asked() {
        let mut e = entry("GET", "https://a.example/");
        e.request = vec![("Cookie".into(), "sid=SECRET".into()), ("authorization".into(), "Bearer SECRET".into())];
        assert!(!curl(&e, false).contains("SECRET"));
        assert_eq!(curl(&e, true).matches("SECRET").count(), 2);
        e.url += "?otp=SECRET&a=1";
        e.body = Some("user=jo&password=SECRET&note=hunter22".into());
        e.request = vec![("Referer".into(), "https://a.example/?pwd=SECRET".into())];
        let c = curl(&without_secrets(e, &["hunter22"]), false);
        assert!(!c.contains("SECRET") && !c.contains("hunter22") && c.contains("user=jo&password=(hidden)&note=(hidden)"), "{c}");
    }

    #[cfg(unix)] // on Windows "bash" may be WSL's, which might not be set up
    #[test]
    fn nothing_a_page_sends_can_run() {
        // Run what comes out through a real shell, with curl replaced by something that prints.
        for nasty in ["';touch /tmp/pwned;'", "$(id)`id`\\", "a\nid\n", "\u{1b}[2J\r'x'\\n", "é\u{85}'"] {
            let mut e = entry("POST", "https://a.example/");
            e.body = Some(nasty.into());
            e.request = vec![("X-A".into(), nasty.into())];
            let script = format!("curl() {{ printf '%s\\0' \"$@\"; }}\n{}", curl(&e, false));
            assert!(!curl(&e, false).chars().any(|c| c.is_control() && c != '\n'));
            let Ok(out) = std::process::Command::new("bash").args(["-c", &script]).output() else { return };
            let args: Vec<String> = String::from_utf8(out.stdout).unwrap().split('\0').map(String::from).collect();
            assert_eq!(args[..5], ["https://a.example/", "-H", &format!("X-A: {nasty}"), "--data-raw", nasty], "{nasty:?}");
        }
    }

    #[test]
    fn bodies_find_their_request() {
        let mut l = Log { recording: true, ..Default::default() };
        let u = "https://a.example/api";
        l.sent(1, "POST", u, "first"); // before the request
        l.add(entry("GET", u));
        l.add(entry("POST", u));
        l.add(entry("POST", u));
        l.sent(2, "POST", u, "another tab's");
        l.sent(1, "POST", u, "second"); // after it
        let got: Vec<_> = l.entries.iter().map(|e| e.body.as_deref()).collect();
        assert_eq!(got, [None, Some("first"), Some("second")]);
        for _ in 0..99 {
            l.sent(1, "PUT", u, "x");
        }
        assert_eq!(l.bodies.len(), 50);
    }

    #[test]
    fn answers_find_their_request() {
        let mut l = Log::default();
        let start = |u: &str| Entry { started: Some(std::time::Instant::now()), ..entry("GET", u) };
        let answer = |u: &str, status| Entry { status, ..entry("GET", u) };
        let (a, b) = (l.add(start("https://a.example/")), l.add(start("https://b.example/")));
        l.answered(answer("https://b.example/", 200));
        l.answered(answer("https://b.example/", 304)); // one we never saw go out
        let got: Vec<_> = l.entries.iter().map(|e| (e.id, e.status, e.ms.is_some())).collect();
        assert_eq!(got, [(a, 0, false), (b, 200, true), (b + 1, 304, false)]);
    }

    #[test]
    fn a_new_page_starts_a_new_list() {
        let mut l = Log::default();
        for u in ["https://a.example/", "https://a.example/a.js", "https://b.example/", "https://b.example/b.js"] {
            l.add(entry("GET", u));
        }
        l.add(Entry { tab: 2, ..entry("GET", "https://c.example/") });
        l.new_page(1, "https://b.example/#top");
        assert_eq!((l.view(1).len(), l.view(2).len()), (2, 1));
        l.keep = true;
        l.new_page(1, "https://elsewhere.example/");
        assert_eq!(l.view(1).len(), 2);
        for _ in 0..MAX + 5 {
            l.add(entry("GET", "https://a.example/"));
        }
        assert_eq!(l.entries.len(), MAX);
    }
}
