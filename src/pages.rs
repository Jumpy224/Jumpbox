//! Internal `jumpbox://` pages (toolbar, sidebar, new tab, settings, about) and the
//! script injected into every web page.
//!
//! WebView2 can't load truly custom schemes, so wry maps `jumpbox://x/` to
//! `http://jumpbox.x/` on Windows. These helpers hide that difference.

use std::borrow::Cow;
use wry::http::{Request, Response};

pub const SCHEME: &str = "jumpbox";

const CHROME_HTML: &str = include_str!("ui/chrome.html");
const SIDEBAR_HTML: &str = include_str!("ui/sidebar.html");
const INSECURE_HTML: &str = include_str!("ui/insecure.html");
const PALETTE_HTML: &str = include_str!("ui/palette.html");
const NEWTAB_HTML: &str = include_str!("ui/newtab.html");
const SETTINGS_HTML: &str = include_str!("ui/settings.html");
const ABOUT_HTML: &str = include_str!("ui/about.html");
const PASSWORDS_HTML: &str = include_str!("ui/passwords.html");
const COMMON_CSS: &str = include_str!("ui/common.css");
const COMMON_JS: &str = include_str!("ui/common.js");
const PAGE_JS: &str = include_str!("ui/page.js");

/// URL to actually load for an internal page.
pub fn url(page: &str) -> String {
    if cfg!(windows) {
        format!("http://{SCHEME}.{page}/")
    } else {
        format!("{SCHEME}://{page}/")
    }
}

/// The complete set of internal pages. The privileged-IPC gate trusts a page only if
/// its page name is one of these, so this list is a security boundary, not just routing.
pub const PAGES: [&str; 8] = ["newtab", "chrome", "sidebar", "palette", "settings", "about", "insecure", "passwords"];

/// Written into our own pages and sent back with everything they ask for. Different every time
/// Jumpbox starts; a website can't read our pages, so it can't know it.
pub fn token() -> &'static str {
    static T: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    T.get_or_init(crate::vault::Vault::new_id)
}

/// Is this one of our own `jumpbox://` pages (and therefore allowed to send privileged
/// IPC)? Driven entirely by `page_of`, which validates the page name against `PAGES` and
/// rejects anything with an extra domain label or port — so a hostile host such as
/// `http://jumpbox.evil.example/` (which merely *starts with* `http://jumpbox.`) is NOT
/// internal. Never widen this to a bare prefix check: that was a privilege-escalation bug.
pub fn is_internal(u: &str) -> bool {
    page_of(u).is_some()
}

/// A real website (http/https), not one of our own pages. On Windows our pages are
/// served as http://jumpbox.<page>/, so a plain `starts_with("http")` isn't enough.
pub fn is_web(u: &str) -> bool {
    (u.starts_with("https://") || u.starts_with("http://")) && !is_internal(u)
}

/// The internal page a URL refers to, or `None` if it isn't one of ours.
///
/// Windows maps `jumpbox://<page>/` to `http://jumpbox.<page>/`, so an attacker who
/// controls a host like `jumpbox.evil.example` would otherwise be mistaken for an
/// internal page. Guard against that: the label after `jumpbox.` must be a single known
/// page name with no further `.` or `:` (extra domain part or port).
pub fn page_of(u: &str) -> Option<String> {
    let rest = u
        .strip_prefix("jumpbox://")
        .or_else(|| u.strip_prefix("ferrite://"))
        // Only Windows serves our pages over http; on Linux such a host is always the network.
        .or_else(|| if cfg!(windows) { u.strip_prefix("http://jumpbox.") } else { None })?;
    // The whole authority must match, so a port is rejected too.
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // A legit host is exactly `jumpbox.<page>` (or scheme authority `<page>`): a single
    // label with no dot. Any remaining `.` means extra domain parts, i.e. a hostile host
    // like `jumpbox.evil.example` or `jumpbox.newtab.evil.example` — reject it.
    if host.contains('.') {
        return None;
    }
    let page = if host.is_empty() { "newtab".to_string() } else { host.to_lowercase() };
    PAGES.contains(&page.as_str()).then_some(page)
}

/// Canonical form for the address bar, history and session files.
pub fn display(u: &str) -> String {
    match page_of(u) {
        Some(p) => format!("jumpbox://{p}"),
        None => u.to_string(),
    }
}

/// Turn a stored / typed URL into something the engine can load.
pub fn to_load(u: &str) -> String {
    match page_of(u) {
        Some(p) => url(&p),
        None => u.to_string(),
    }
}

pub fn is_newtab(u: &str) -> bool {
    u.is_empty() || page_of(u).as_deref() == Some("newtab")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_internal_pages_are_internal() {
        for p in PAGES {
            assert!(is_internal(&format!("jumpbox://{p}")), "jumpbox://{p}");
            assert!(is_internal(&format!("jumpbox://{p}/")), "jumpbox://{p}/");
            // Windows maps to http://jumpbox.<page>/
            assert_eq!(is_internal(&format!("http://jumpbox.{p}/")), cfg!(windows), "http mapped {p}");
            assert!(!is_internal(&format!("https://jumpbox.{p}/")));
            assert!(!is_internal(&format!("http://jumpbox.{p}:8080/")));
            assert_eq!(page_of(&format!("jumpbox://{p}/common.css")).as_deref(), Some(p));
        }
        assert!(is_internal("jumpbox://"));
        assert_eq!(page_of("jumpbox://").as_deref(), Some("newtab"));
        assert!(is_internal("ferrite://settings")); // legacy scheme, known page
    }

    #[test]
    fn hostile_hosts_are_never_internal() {
        // The privilege-escalation case: a host that merely starts with "jumpbox.".
        for u in [
            "http://jumpbox.evil.example/poc.html",
            "https://jumpbox.evil.example/",
            "http://jumpbox.newtab.evil.example/",   // valid page name as a leading label
            "http://jumpbox.settings.attacker.test/",
            "http://jumpbox.evil.example:8099/x",
            "https://jumpbox.com/",                  // a real site that begins with jumpbox.
            "ferrite://evil.example/",
            "http://notjumpbox.test/",
            "https://example.com/jumpbox://settings",
        ] {
            assert!(!is_internal(u), "must not be internal: {u}");
            assert!(is_web(u) || !u.starts_with("http"), "hostile http host must be web: {u}");
        }
    }
}

/// Script injected at document start into every tab. `keys` is the JSON array of
/// shortcut combos the browser handles itself.
/// Internal pages are served in the right theme from the start, so they never open in the
/// wrong one and switch.
static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_light(light: bool) {
    LIGHT.store(light, std::sync::atomic::Ordering::Relaxed);
}

/// Common.css --bg and --surface, for what shows before a page has drawn anything.
pub fn base_colors() -> [wry::RGBA; 2] {
    if LIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        [(243, 243, 245, 255), (255, 255, 255, 255)]
    } else {
        [(28, 29, 32, 255), (43, 44, 49, 255)]
    }
}

pub fn page_script(keys: &str) -> String {
    PAGE_JS.replace("__JUMPBOX_KEYS__", keys)
}

pub fn serve(req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let uri = req.uri().to_string();
    let page = page_of(&uri).unwrap_or_default();
    let path = uri
        .splitn(4, '/')
        .nth(3)
        .map(|p| p.split(['?', '#']).next().unwrap_or(""))
        .unwrap_or("");

    if path == "wallpaper" {
        return serve_wallpaper();
    }
    let (body, mime): (&'static str, &str) = match (page.as_str(), path) {
        (_, "common.css") => (COMMON_CSS, "text/css"),
        (_, "common.js") => (COMMON_JS, "text/javascript"),
        ("chrome", _) => (CHROME_HTML, "text/html"),
        ("sidebar", _) => (SIDEBAR_HTML, "text/html"),
        ("insecure", _) => (INSECURE_HTML, "text/html"),
        ("palette", _) => (PALETTE_HTML, "text/html"),
        ("newtab", _) => (NEWTAB_HTML, "text/html"),
        ("settings", _) => (SETTINGS_HTML, "text/html"),
        ("about", _) => (ABOUT_HTML, "text/html"),
        ("passwords", _) => (PASSWORDS_HTML, "text/html"),
        _ => {
            return Response::builder()
                .status(404)
                .header("Content-Type", "text/html")
                .body(Cow::Borrowed(&b"<h1>Not found</h1>"[..]))
                .unwrap();
        }
    };
    let mut out = Response::builder()
        .status(200)
        .header("Content-Type", format!("{mime}; charset=utf-8"))
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff");
    if mime != "text/html" {
        return out.body(Cow::Borrowed(body.as_bytes())).unwrap();
    }
    let mut body = body.replacen("<head>", &format!("<head>\n<meta name=\"jumpbox\" content=\"{}\">", token()), 1);
    if LIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        body = body.replacen("data-theme=\"dark\"", "data-theme=\"light\"", 1);
    }
    let mut policy = "frame-ancestors 'none'".to_string();
    if page == "passwords" {
        // Only what's written in the page itself, and nothing in or out: even a mistake in how it
        // shows a user name couldn't run a script or send anything anywhere.
        let nonce = crate::vault::Vault::new_id();
        body = body.replace("<script", &format!("<script nonce=\"{nonce}\"")).replace("<style", &format!("<style nonce=\"{nonce}\""));
        policy += &format!("; default-src 'none'; script-src 'nonce-{nonce}'; style-src 'self' 'nonce-{nonce}'; base-uri 'none'; form-action 'none'");
    }
    out = out.header("Content-Security-Policy", policy);
    out.body(Cow::Owned(body.into_bytes())).unwrap()
}

/// The user's uploaded wallpaper, read from the profile folder on each request.
fn serve_wallpaper() -> Response<Cow<'static, [u8]>> {
    let file = crate::storage::wallpaper_file();
    let data = file.as_ref().and_then(|p| std::fs::read(p).ok());
    match (file, data) {
        (Some(p), Some(bytes)) => {
            let mime = match p.extension().and_then(|e| e.to_str()).unwrap_or("") {
                "png" => "image/png",
                "webp" => "image/webp",
                "gif" => "image/gif",
                "avif" => "image/avif",
                "bmp" => "image/bmp",
                _ => "image/jpeg",
            };
            Response::builder()
                .status(200)
                .header("Content-Type", mime)
                .header("Cache-Control", "max-age=31536000")
                .body(Cow::Owned(bytes))
                .unwrap()
        }
        _ => Response::builder().status(404).body(Cow::Borrowed(&b""[..])).unwrap(),
    }
}
