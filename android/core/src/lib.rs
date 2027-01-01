//! What the Android app calls into. The code that matters lives in the desktop sources, so
//! both versions block the same things and read addresses the same way.

#![allow(dead_code)] // shared files carry a few desktop-only functions

#[path = "../../../src/bookmark_file.rs"]
pub mod bookmark_file;
#[path = "../../../src/changelog.rs"]
pub mod changelog;
#[path = "../../../src/recon.rs"]
pub mod recon;
#[path = "../../../src/release.rs"]
pub mod release;
#[path = "../../../src/shared.rs"]
pub mod shared;
#[path = "../../../src/shield.rs"]
pub mod shield;

/// The names shield.rs expects from the desktop's storage module.
mod storage {
    pub use crate::shared::{now_secs, FilterList};
}

use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong, jstring};
use jni::JNIEnv;
use shield::Shield;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock, RwLock};
use std::time::Duration;

struct Core {
    dir: PathBuf,
    shield: RwLock<Shield>,
}

static CORE: OnceLock<Core> = OnceLock::new();

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

fn give(env: &JNIEnv, s: &str) -> jstring {
    env.new_string(s).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}

/// Run against the shield. A panic must not cross into Java, so it becomes the default value.
fn read<T: Default>(f: impl FnOnce(&Shield) -> T) -> T {
    let Some(core) = CORE.get() else { return T::default() };
    catch_unwind(AssertUnwindSafe(|| f(&core.shield.read().unwrap_or_else(|e| e.into_inner())))).unwrap_or_default()
}

fn write<T: Default>(f: impl FnOnce(&mut Shield) -> T) -> T {
    let Some(core) = CORE.get() else { return T::default() };
    catch_unwind(AssertUnwindSafe(|| f(&mut core.shield.write().unwrap_or_else(|e| e.into_inner())))).unwrap_or_default()
}

/// What the page asked for isn't labelled on Android, so go by the headers and the file name.
pub fn request_types(url: &str, accept: &str) -> &'static [&'static str] {
    let accept = accept.to_ascii_lowercase();
    if accept.starts_with("text/css") {
        return &["stylesheet"];
    }
    if accept.starts_with("text/html") || accept.starts_with("application/xhtml") {
        return &["sub_frame"];
    }
    if accept.starts_with("image/") {
        return &["image"];
    }
    let path = url::Url::parse(url).map(|u| u.path().to_ascii_lowercase()).unwrap_or_default();
    match path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e).unwrap_or("") {
        "js" | "mjs" => &["script"],
        "css" => &["stylesheet"],
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico" => &["image"],
        "woff" | "woff2" | "ttf" | "otf" => &["font"],
        "mp4" | "webm" | "m3u8" | "ts" | "mp3" | "m4a" | "ogg" => &["media"],
        "json" => &["xmlhttprequest"],
        // Scripts and fetches both ask for "*/*".
        _ => &["script", "xmlhttprequest"],
    }
}

pub fn resolve(input: &str, engine: &str, custom: &str) -> String {
    let s = input.trim();
    let lower = s.to_lowercase();
    if s.is_empty() || lower.starts_with("http://") || lower.starts_with("https://") {
        return s.to_string();
    }
    if shared::looks_like_host(s) {
        let host = s.split(['/', ':']).next().unwrap_or("");
        let local = host == "localhost" || host.parse::<std::net::IpAddr>().is_ok();
        return format!("{}://{s}", if local { "http" } else { "https" });
    }
    shared::search_url(engine, custom, s)
}

macro_rules! export {
    ($name:ident ( $env:ident $(, $arg:ident : $ty:ty)* ) $(-> $ret:ty)? $body:block) => {
        #[no_mangle]
        #[allow(unused_mut, non_snake_case)]
        pub extern "system" fn $name<'l>(mut $env: JNIEnv<'l>, _c: JClass<'l> $(, $arg: $ty)*) $(-> $ret)? $body
    };
}

// Set up with the small built-in rules; `load` brings in the full lists.
export!(Java_io_github_jumpy224_jumpbox_Core_init(env, dir: JString<'l>) {
    let dir = PathBuf::from(text(&mut env, &dir));
    let _ = std::fs::create_dir_all(&dir);
    CORE.get_or_init(|| Core { dir, shield: RwLock::new(Shield::new(true, true, Vec::new())) });
});

export!(Java_io_github_jumpy224_jumpbox_Core_load(env) -> jboolean {
    let _ = &mut env;
    let Some(core) = CORE.get() else { return 0 };
    write(|s| s.load_cached(&core.dir)) as jboolean
});

export!(Java_io_github_jumpy224_jumpbox_Core_configure(env, enabled: jboolean, cosmetic: jboolean, allow: JString<'l>) {
    let allow = text(&mut env, &allow);
    write(|s| {
        s.enabled = enabled != 0;
        s.cosmetic = cosmetic != 0;
        s.set_allowlist(allow.lines().map(|l| l.trim().to_lowercase()).filter(|l| !l.is_empty()).collect());
    });
});

export!(Java_io_github_jumpy224_jumpbox_Core_blocks(env, url: JString<'l>, page: JString<'l>, accept: JString<'l>) -> jboolean {
    let (url, page, accept) = (text(&mut env, &url), text(&mut env, &page), text(&mut env, &accept));
    read(|s| request_types(&url, &accept).iter().any(|t| s.check(&url, &page, t))) as jboolean
});

export!(Java_io_github_jumpy224_jumpbox_Core_allowed(env, page: JString<'l>) -> jboolean {
    let page = text(&mut env, &page);
    read(|s| s.is_allowlisted(&page)) as jboolean
});

export!(Java_io_github_jumpy224_jumpbox_Core_pageCss(env, tab: jlong, page: JString<'l>) -> jstring {
    let page = text(&mut env, &page);
    let css = write(|s| s.page_css(tab as u64, &page).unwrap_or_default());
    give(&env, &css)
});

// `items`: {"classes": [...], "ids": [...]} straight from the page, so nothing in it is trusted.
export!(Java_io_github_jumpy224_jumpbox_Core_genericCss(env, tab: jlong, page: JString<'l>, items: JString<'l>) -> jstring {
    let (page, items) = (text(&mut env, &page), text(&mut env, &items));
    let v: serde_json::Value = serde_json::from_str(&items).unwrap_or_default();
    let list = |k: &str| -> Vec<String> {
        v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).take(5000).collect()).unwrap_or_default()
    };
    let css = read(|s| s.generic_css(tab as u64, &page, &list("classes"), &list("ids")).unwrap_or_default());
    give(&env, &css)
});

export!(Java_io_github_jumpy224_jumpbox_Core_forgetTab(env, tab: jlong) {
    let _ = &mut env;
    write(|s| s.forget_tab(tab as u64));
});

export!(Java_io_github_jumpy224_jumpbox_Core_needsRefresh(env, hours: jint) -> jboolean {
    let _ = &mut env;
    let Some(core) = CORE.get() else { return 0 };
    shield::needs_refresh(&shared::default_filter_lists(), &core.dir, Duration::from_secs(hours.max(1) as u64 * 3600)) as jboolean
});

// Download and compile the lists. Takes a while: call it off the main thread.
export!(Java_io_github_jumpy224_jumpbox_Core_refresh(env, force: jboolean) {
    let _ = &mut env;
    let Some(core) = CORE.get() else { return };
    let (tx, rx) = mpsc::channel();
    let age = Duration::from_secs(12 * 3600);
    shield::spawn_refresh(shared::default_filter_lists(), core.dir.clone(), age, force != 0, move |r| {
        let _ = tx.send(r);
    });
    if let Ok(r) = rx.recv() {
        write(|s| {
            if s.install(&r.engine) {
                s.rule_count = r.rule_count;
            }
            s.status = r.status.clone();
        });
    }
});

export!(Java_io_github_jumpy224_jumpbox_Core_status(env) -> jstring {
    let s = read(|s| format!("{} rules. {}", s.rule_count, s.status));
    give(&env, &s)
});

export!(Java_io_github_jumpy224_jumpbox_Core_resolve(env, input: JString<'l>, engine: JString<'l>, custom: JString<'l>) -> jstring {
    let (i, e, c) = (text(&mut env, &input), text(&mut env, &engine), text(&mut env, &custom));
    let url = resolve(&i, &e, &c);
    give(&env, &url)
});

// The same script the desktop puts in every page, without its keyboard shortcuts.
export!(Java_io_github_jumpy224_jumpbox_Core_pageScript(env) -> jstring {
    let js = include_str!("../../../src/ui/page.js").replace("__JUMPBOX_KEYS__", r#"{"reserved":[],"soft":[],"reportFailed":false}"#);
    give(&env, &js)
});

/// `page` is what the recon script returned, so the website has a say in it. If it makes no sense
/// it's left out rather than losing the rest.
fn recon_data(data: &str, page: &str) -> recon::Data {
    let mut d: recon::Data = serde_json::from_str(data).unwrap_or_default();
    d.page = serde_json::from_str(page).unwrap_or_default();
    d
}

export!(Java_io_github_jumpy224_jumpbox_Core_reconScript(env) -> jstring {
    let _ = &mut env;
    give(&env, recon::SCRIPT)
});

// `data`: recon::Data as JSON, without the page. Returns recon::view as JSON.
export!(Java_io_github_jumpy224_jumpbox_Core_reconView(env, data: JString<'l>, page: JString<'l>) -> jstring {
    let (data, page) = (text(&mut env, &data), text(&mut env, &page));
    let v = catch_unwind(|| recon::view(&recon_data(&data, &page)).to_string()).unwrap_or_default();
    give(&env, &v)
});

export!(Java_io_github_jumpy224_jumpbox_Core_reconReport(env, data: JString<'l>, page: JString<'l>, now: JString<'l>) -> jstring {
    let (data, page, now) = (text(&mut env, &data), text(&mut env, &page), text(&mut env, &now));
    let v = catch_unwind(|| recon::markdown(&recon_data(&data, &page), &now)).unwrap_or_default();
    give(&env, &v)
});

export!(Java_io_github_jumpy224_jumpbox_Core_changelog(env) -> jstring {
    let _ = &mut env;
    give(&env, &serde_json::to_string(&changelog::releases()).unwrap_or_default())
});

export!(Java_io_github_jumpy224_jumpbox_Core_newsSince(env, before: JString<'l>, now: JString<'l>) -> jboolean {
    changelog::news_since(&text(&mut env, &before), &text(&mut env, &now)) as jboolean
});

// A file someone picked: anything at all can be in it.
export!(Java_io_github_jumpy224_jumpbox_Core_readBookmarks(env, file: JByteArray<'l>) -> jstring {
    let _ = &mut env;
    let file = env.convert_byte_array(&file).unwrap_or_default();
    give(&env, &read_bookmarks(&file))
});

export!(Java_io_github_jumpy224_jumpbox_Core_writeBookmarks(env, list: JString<'l>) -> jstring {
    let list = text(&mut env, &list);
    let marks: Vec<bookmark_file::Mark> = serde_json::from_str(&list).unwrap_or_default();
    give(&env, &bookmark_file::write(&marks))
});

/// "" when it isn't a bookmark file.
fn read_bookmarks(file: &[u8]) -> String {
    let marks = catch_unwind(|| bookmark_file::read(&String::from_utf8_lossy(file))).unwrap_or_default();
    marks.and_then(|m| serde_json::to_string(&m).ok()).unwrap_or_default()
}

/// The update that passed its checks. Kept here so the app can only ever download that one.
static UPDATE: Mutex<Option<release::Manifest>> = Mutex::new(None);

// "+1.2.3" when there's an update, "" when there isn't, otherwise what went wrong. Slow.
export!(Java_io_github_jumpy224_jumpbox_Core_checkUpdate(env, current: JString<'l>) -> jstring {
    let current = text(&mut env, &current);
    let found = catch_unwind(|| release::check(&current, release::PLATFORM)).unwrap_or(Err("the check failed".into()));
    let say = match &found {
        Ok(Some(m)) => format!("+{}", m.version),
        Ok(None) => String::new(),
        Err(e) => e.clone(),
    };
    *UPDATE.lock().unwrap_or_else(|e| e.into_inner()) = found.unwrap_or_default();
    give(&env, &say)
});

// Download that update to `path`. Returns "" or what went wrong. Slow.
export!(Java_io_github_jumpy224_jumpbox_Core_downloadUpdate(env, path: JString<'l>) -> jstring {
    let path = text(&mut env, &path);
    let m = UPDATE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let done = m.ok_or("there's no update to download".to_string()).and_then(|m| {
        catch_unwind(|| release::download(&m, release::PLATFORM)).unwrap_or(Err("the download failed".into()))
    });
    let say = done.and_then(|data| std::fs::write(&path, data).map_err(|e| format!("couldn't save the update ({e})"))).err();
    give(&env, &say.unwrap_or_default())
});

// Only true in the copy the automated tests build, which gets updates from a local server.
export!(Java_io_github_jumpy224_jumpbox_Core_testUpdates(env) -> jboolean {
    let _ = &mut env;
    release::TEST_SERVER.is_some() as jboolean
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_searches() {
        let r = |s: &str| resolve(s, "duckduckgo", "");
        assert_eq!(r(" example.com/a "), "https://example.com/a");
        assert_eq!(r("192.168.1.10:8006"), "http://192.168.1.10:8006");
        assert_eq!(r("HTTP://x.example"), "HTTP://x.example");
        assert_eq!(r("rust lang"), "https://duckduckgo.com/?q=rust+lang");
        // Never an address, whatever it looks like.
        assert!(r("javascript:alert(1)").starts_with("https://duckduckgo.com/"));
        assert!(r("file:///data/data").starts_with("https://duckduckgo.com/"));
    }

    #[test]
    fn request_types_are_recognised() {
        assert_eq!(request_types("https://a.example/x", "text/css,*/*;q=0.1"), ["stylesheet"]);
        assert_eq!(request_types("https://a.example/ad.js?v=1.png", "*/*"), ["script"]);
        assert_eq!(request_types("https://a.example/px", "image/avif,image/webp,*/*"), ["image"]);
        assert_eq!(request_types("https://a.example/api", "*/*"), ["script", "xmlhttprequest"]);
        assert_eq!(request_types("not a url", ""), ["script", "xmlhttprequest"]);
    }

    #[test]
    fn recon_reads_what_the_app_sends() {
        let data = r#"{"url":"https://a.example/","status":200,"asked":true,"headers":[["Server","nginx/1.2"]],
            "cookies":[{"name":"sessionid","domain":"a.example","secure":true,"http_only":false,"same_site":"Lax"}],
            "cert":{"subject":"CN=a","days_left":3}}"#;
        let d = recon_data(data, "\"not a page\"");
        assert_eq!((d.status, d.headers.len(), d.cookies.len()), (200, 1, 1));
        let v = recon::view(&d);
        let titles: Vec<&str> = v["findings"].as_array().unwrap().iter().filter_map(|f| f["title"].as_str()).collect();
        for t in ["Session cookie not locked down", "Software revealed", "Certificate expires soon", "No HSTS"] {
            assert!(titles.contains(&t), "{t}: {titles:?}");
        }
        assert_eq!(recon_data(data, r#"{"libraries":["jQuery 1"]}"#).page.libraries.len(), 1);
    }

    #[test]
    fn bookmarks_as_json() {
        assert_eq!(read_bookmarks(b"\xff\xfe nonsense"), "");
        assert_eq!(read_bookmarks(b"<!DOCTYPE NETSCAPE-Bookmark-file-1>"), "[]");
        let out = read_bookmarks("\u{feff}<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><A HREF=\"https://a.example/\">\u{1f600} a</A></DL>".as_bytes());
        assert_eq!(out, "[{\"title\":\"\u{1f600} a\",\"url\":\"https://a.example/\",\"folder\":\"\",\"added\":0}]");
        let marks: Vec<bookmark_file::Mark> = serde_json::from_str(&out).unwrap();
        assert!(bookmark_file::write(&marks).contains("<A HREF=\"https://a.example/\" ADD_DATE=\"0\">\u{1f600} a</A>"));
    }

    #[test]
    fn shield_can_be_shared_between_threads() {
        fn ok<T: Send + Sync>() {}
        ok::<Core>();
    }
}
