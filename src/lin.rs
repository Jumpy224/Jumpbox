//! Linux / WebKitGTK specific helpers.

use webkit2gtk::{CacheModel, CookieAcceptPolicy, CookieManagerExt, WebContextExt, WebViewExt, WebsiteDataManagerExt};
use wry::{WebView, WebViewExtUnix};

/// WebKitGTK defaults to rejecting third-party cookies, which breaks embedded apps such
/// as SharePoint inside Teams. Applies to the webview's context (shared, or the private
/// tab's own ephemeral one).
pub fn apply_cookie_policy(wv: &WebView, allow_third_party: bool) {
    if let Some(dm) = wv.webview().website_data_manager() {
        if let Some(cm) = dm.cookie_manager() {
            cm.set_accept_policy(if allow_third_party {
                CookieAcceptPolicy::Always
            } else {
                CookieAcceptPolicy::NoThirdParty
            });
        }
    }
}

/// "Document browser" keeps much smaller in-memory caches than WebKit's default
/// "web browser" model (fewer decoded images / back-forward pages held per process).
pub fn use_lean_caches(wv: &WebView) {
    if let Some(ctx) = wv.webview().context() {
        ctx.set_cache_model(CacheModel::DocumentBrowser);
    }
}

/// (playing audio, muted)
pub fn audio_state(wv: &WebView) -> (bool, bool) {
    let v = wv.webview();
    (v.is_playing_audio(), v.is_muted())
}

pub fn set_muted(wv: &WebView, muted: bool) {
    wv.webview().set_is_muted(muted);
}

// ---------------------------------------------------------------- downloads

use crate::UserEvent;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use tao::event_loop::EventLoopProxy;
use webkit2gtk::glib::{self, prelude::*};
use webkit2gtk::{
    DownloadExt, PolicyDecisionExt, PolicyDecisionType, ResponsePolicyDecision, ResponsePolicyDecisionExt,
    URIRequestExt, URIResponseExt,
};

const DL_MARK: &str = "jumpbox-downloads";

/// Handle downloads for the webview's context. Registered once per context (the shared
/// one, plus each private tab's own), so a download fires exactly one handler.
///
/// For downloads that come from a page response, WebKitGTK picks the destination itself
/// (the XDG Downloads folder) before `decide-destination` reaches us. So downloads are
/// tracked from `created-destination`, and a finished file is moved if the user chose a
/// different download folder.
pub fn watch_downloads(wv: &WebView, dir: Rc<RefCell<PathBuf>>, proxy: EventLoopProxy<UserEvent>) {
    let Some(ctx) = wv.webview().context() else { return };
    // SAFETY: the mark is only ever stored and read as a `bool` under this key.
    unsafe {
        if ctx.data::<bool>(DL_MARK).is_some() {
            return;
        }
        ctx.set_data(DL_MARK, true);
    }
    ctx.connect_download_started(move |_, download| {
        let url = download
            .request()
            .and_then(|r| r.uri())
            .map(|u| u.to_string())
            .unwrap_or_default();
        let failed = Rc::new(Cell::new(false));
        let announced = Rc::new(Cell::new(false));

        // Where the engine does ask us (downloads without a response yet), choose directly.
        {
            let (dir, proxy, url, announced) = (dir.clone(), proxy.clone(), url.clone(), announced.clone());
            download.connect_decide_destination(move |d, suggested| {
                let name = if suggested.trim().is_empty() {
                    crate::file_name_for(Path::new(""), &url)
                } else {
                    suggested.to_string()
                };
                let folder = dir.borrow().clone();
                let _ = std::fs::create_dir_all(&folder);
                let dest = crate::unique_path(&folder, &name);
                // The GTK3 (4.1) API takes a file:// URI here, not a path.
                if let Ok(uri) = glib::filename_to_uri(&dest, None) {
                    d.set_destination(&uri);
                    announced.set(true);
                    let _ = proxy.send_event(UserEvent::DownloadStarted { url: url.clone(), path: dest });
                }
                true
            });
        }

        // Otherwise announce it once the engine has created the file.
        {
            let (proxy, url, announced) = (proxy.clone(), url.clone(), announced.clone());
            download.connect_created_destination(move |_, dest| {
                if !announced.replace(true) {
                    let path = uri_to_path(dest);
                    let _ = proxy.send_event(UserEvent::DownloadStarted { url: url.clone(), path });
                }
            });
        }

        download.connect_failed({
            let failed = failed.clone();
            move |_, err| {
                eprintln!("jumpbox: download failed: {err}");
                failed.set(true);
            }
        });

        let proxy_done = proxy.clone();
        let dir_done = dir.clone();
        download.connect_finished(move |d| {
            let ok = !failed.get();
            let mut path = d.destination().map(|dest| uri_to_path(&dest));
            if ok {
                if let Some(p) = path.clone() {
                    let folder = dir_done.borrow().clone();
                    if !folder.as_os_str().is_empty() && p.parent() != Some(folder.as_path()) {
                        path = Some(move_into(&p, &folder).unwrap_or(p));
                    }
                }
            }
            let _ = proxy_done.send_event(UserEvent::DownloadDone { url: url.clone(), path, ok });
        });
    });
}

/// 4.1 reports destinations as file:// URIs; tolerate a plain path too.
fn uri_to_path(dest: &str) -> PathBuf {
    glib::filename_from_uri(dest).map(|(p, _)| p).unwrap_or_else(|_| PathBuf::from(dest))
}

/// Move a finished download into the chosen folder (copy + delete across filesystems).
fn move_into(file: &Path, folder: &Path) -> Option<PathBuf> {
    std::fs::create_dir_all(folder).ok()?;
    let name = file.file_name()?.to_string_lossy().to_string();
    let dest = crate::unique_path(folder, &name);
    if std::fs::rename(file, &dest).is_err() {
        std::fs::copy(file, &dest).ok()?;
        let _ = std::fs::remove_file(file);
    }
    Some(dest)
}

/// WebKitGTK only downloads responses it can't display. Also download anything the
/// server marks as a file (Content-Disposition with a filename), except web pages.
pub fn download_unviewable(wv: &WebView) {
    wv.webview().connect_decide_policy(|_, decision, kind| {
        if kind != PolicyDecisionType::Response {
            return false;
        }
        let Some(r) = decision.downcast_ref::<ResponsePolicyDecision>() else { return false };
        let response = r.response();
        let mime = response.as_ref().and_then(|x| x.mime_type()).map(|m| m.to_string()).unwrap_or_default();
        let named_file = response.as_ref().and_then(|x| x.suggested_filename()).is_some();
        if !r.is_mime_type_supported() || (named_file && mime != "text/html") {
            decision.download();
            return true;
        }
        false
    });
}

// ---------------------------------------------------------------- ad blocking

/// Keep the tab's network filter in step with the page it's showing: attached normally,
/// detached on allowlisted sites or while the blocker is off.
///
/// The switch happens while WebKit is waiting for our decision on the page's response, so
/// the new page can't request anything before it applies. (Doing it from `load-changed`
/// alone lets the first few requests through when a tab leaves an allowlisted site.)
pub fn filter_requests(
    wv: &WebView,
    tab: u64,
    shield: Rc<RefCell<crate::shield::Shield>>,
    net: Rc<RefCell<crate::netfilter::NetFilter>>,
) {
    let view = wv.webview();
    let sync = move |v: &webkit2gtk::WebView, url: &str| {
        if let (Ok(sh), Ok(mut n)) = (shield.try_borrow(), net.try_borrow_mut()) {
            n.sync(tab, v, sh.wants_filter(tab, url));
        }
    };
    sync(&view, &view.uri().map(|u| u.to_string()).unwrap_or_default());
    let sync = Rc::new(sync);
    view.connect_decide_policy({
        let sync = sync.clone();
        move |v, decision, kind| {
            if kind == PolicyDecisionType::Response {
                if let Some(r) = decision.downcast_ref::<ResponsePolicyDecision>() {
                    if r.is_main_frame_main_resource() {
                        if let Some(url) = r.response().and_then(|x| x.uri()) {
                            sync(v, &url);
                        }
                    }
                }
            }
            false // never decides anything itself
        }
    });
    // Back/forward can restore a page from memory without a new response.
    view.connect_load_changed(move |v, ev| {
        if ev == webkit2gtk::LoadEvent::Committed {
            sync(v, &v.uri().map(|u| u.to_string()).unwrap_or_default());
        }
    });
}

// ---------------------------------------------------------------- find in page

/// Report how many matches each search has.
pub fn watch_find(wv: &WebView, tab: u64, proxy: EventLoopProxy<UserEvent>) {
    use webkit2gtk::FindControllerExt;
    let Some(fc) = wv.webview().find_controller() else { return };
    let p = proxy.clone();
    fc.connect_found_text(move |_, n| {
        let _ = p.send_event(crate::find::result_event(tab, n));
    });
    fc.connect_failed_to_find_text(move |_| {
        let _ = proxy.send_event(crate::find::result_event(tab, 0));
    });
}

pub fn find(wv: &WebView, text: &str) {
    use webkit2gtk::{FindControllerExt, FindOptions};
    if let Some(fc) = wv.webview().find_controller() {
        let opts = FindOptions::CASE_INSENSITIVE | FindOptions::WRAP_AROUND;
        fc.search(text, opts.bits(), u32::MAX);
    }
}

pub fn find_step(wv: &WebView, forward: bool) {
    use webkit2gtk::FindControllerExt;
    if let Some(fc) = wv.webview().find_controller() {
        if forward {
            fc.search_next();
        } else {
            fc.search_previous();
        }
    }
}

pub fn find_finish(wv: &WebView) {
    use webkit2gtk::FindControllerExt;
    if let Some(fc) = wv.webview().find_controller() {
        fc.search_finish();
    }
}

// ---------------------------------------------------------------- proxy, HTTPS-only

/// Route the webview's network session through the configured proxy, or back to the system
/// settings. Certificate errors are only ever ignored for a trusted proxy on this machine.
pub fn apply_proxy(wv: &WebView, on: bool, s: &crate::storage::Settings) {
    use webkit2gtk::{NetworkProxyMode, NetworkProxySettings, SettingsExt, TLSErrorsPolicy};
    let view = wv.webview();
    if let Some(dm) = view.website_data_manager() {
        if on {
            let mut p = NetworkProxySettings::new(Some(&s.proxy_url), &[]);
            dm.set_network_proxy_settings(NetworkProxyMode::Custom, Some(&mut p));
        } else {
            dm.set_network_proxy_settings(NetworkProxyMode::Default, None);
        }
        let ignore = on && s.proxy_trusted();
        dm.set_tls_errors_policy(if ignore { TLSErrorsPolicy::Ignore } else { TLSErrorsPolicy::Fail });
    }
    if let Some(set) = WebViewExt::settings(&view) {
        // Its traffic wouldn't go through the proxy.
        if on {
            set.set_enable_webrtc(false);
        }
    }
}

/// HTTPS-only: when a page that was upgraded from http can't be reached securely, hand over
/// to the warning page instead of showing the engine's error.
pub fn watch_https_failures(
    wv: &WebView,
    tab: u64,
    shield: Rc<RefCell<crate::shield::Shield>>,
    proxy: EventLoopProxy<UserEvent>,
) {
    let check = Rc::new(move |failed: &str| -> bool {
        let Ok(sh) = shield.try_borrow() else { return false };
        if !sh.https_only {
            return false;
        }
        let Some(asked) = sh.pending_nav.get(&tab) else { return false };
        // The same address, apart from the scheme: we upgraded it.
        match (asked.strip_prefix("http://"), failed.strip_prefix("https://")) {
            (Some(a), Some(f)) if a == f => {
                let _ = proxy.send_event(UserEvent::HttpsFailed { tab, url: asked.clone() });
                true
            }
            _ => false,
        }
    });
    let view = wv.webview();
    view.connect_load_failed_with_tls_errors({
        let check = check.clone();
        move |_, uri, _, _| check(uri)
    });
    view.connect_load_failed(move |_, _, uri, err| {
        // Cancelled by the user or by another navigation isn't a failure.
        !err.matches(webkit2gtk::NetworkError::Cancelled) && check(uri)
    });
}

// ---------------------------------------------------------------- recon panel

/// Gather what the engine already knows about the page: response headers, certificate,
/// cookies and markup. Sends nothing to the site.
pub fn recon(wv: &WebView, tab: u64, proxied: bool, proxy: EventLoopProxy<UserEvent>) {
    use crate::recon::{Cert, Cookie, Data};
    use gio::prelude::*;
    use javascriptcore::ValueExt;
    use webkit2gtk::{gio, glib, CookieManagerExt, WebResourceExt};

    let view = wv.webview();
    let url = view.uri().map(|u| u.to_string()).unwrap_or_default();
    let mut data = Data { url: url.clone(), proxied, ..Default::default() };
    if let Some(r) = view.main_resource().and_then(|r| r.response()) {
        data.status = r.status_code();
        if let Some(h) = r.http_headers() {
            h.foreach(|n, v| {
                if data.headers.len() < 100 {
                    data.headers.push((n.chars().take(100).collect(), v.chars().take(4000).collect()));
                }
            });
        }
    }
    data.cert = view.tls_info().map(|(c, _)| {
        let day = |d: &Option<glib::DateTime>| {
            d.as_ref().and_then(|d| d.format("%Y-%m-%d").ok()).map(|s| s.to_string()).unwrap_or_default()
        };
        let until = c.not_valid_after();
        Cert {
            subject: c.subject_name().map(|s| s.to_string()).unwrap_or_default(),
            issuer: c.issuer_name().map(|s| s.to_string()).unwrap_or_default(),
            names: c.dns_names().iter().take(50).map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_string()).collect(),
            from: day(&c.not_valid_before()),
            days_left: until.as_ref().map_or(0, |u| (u.to_unix() - crate::storage::now_secs() as i64).div_euclid(86_400)),
            until: day(&until),
        }
    });

    // Then the cookies, then the page itself.
    let page_view = view.clone();
    let finish = move |mut data: Data| {
        page_view.evaluate_javascript(crate::recon::SCRIPT, None, None, None::<&gio::Cancellable>, move |res| {
            let json = res.ok().and_then(|v| v.to_json(0)).map(|s| s.to_string()).unwrap_or_default();
            data.page = serde_json::from_str(&json).unwrap_or_default();
            let _ = proxy.send_event(UserEvent::Recon { tab, data: Box::new(data) });
        });
    };
    let Some(jar) = view.website_data_manager().and_then(|m| m.cookie_manager()) else {
        finish(data);
        return;
    };
    jar.cookies(&url, None::<&gio::Cancellable>, move |res| {
        for mut c in res.unwrap_or_default().into_iter().take(100) {
            data.cookies.push(Cookie {
                name: c.name().map(|s| s.to_string()).unwrap_or_default(),
                domain: c.domain().map(|s| s.to_string()).unwrap_or_default(),
                secure: c.is_secure(),
                http_only: c.is_http_only(),
                same_site: match c.same_site_policy() {
                    soup::SameSitePolicy::Strict => "Strict",
                    soup::SameSitePolicy::Lax => "Lax",
                    _ => "None",
                }
                .into(),
                persistent: c.expires().is_some(),
            });
        }
        finish(data);
    });
}

// ---------------------------------------------------------------- window backdrop

/// GTK's own colour (often white) shows for a moment while a webview starts or comes back
/// into view, so colour the window and everything in it. Menus and dialogs keep their look.
pub fn backdrop(window: &tao::window::Window) -> gtk::CssProvider {
    use gtk::prelude::*;
    use tao::platform::unix::WindowExtUnix;
    let css = gtk::CssProvider::new();
    window.gtk_window().style_context().add_class("jumpbox");
    if let Some(screen) = gtk::gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(&screen, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    css
}

pub fn set_backdrop(css: &gtk::CssProvider, (r, g, b, _): wry::RGBA) {
    use gtk::prelude::*;
    let rule = format!("window.jumpbox, window.jumpbox box, window.jumpbox layout, window.jumpbox layout > * {{ background: rgb({r},{g},{b}); }}");
    let _ = css.load_from_data(rule.as_bytes());
}

// ---------------------------------------------------------------- permissions

/// Queue the page's requests to use the camera and so on. Kinds we don't ask about keep
/// WebKit's own answer.
pub fn watch_permissions(wv: &WebView, tab: u64, asks: crate::permissions::Asks) {
    use crate::permissions::Kind;
    use webkit2gtk::{
        GeolocationPermissionRequest, NotificationPermissionRequest, PermissionRequestExt, UserMediaPermissionRequest,
        UserMediaPermissionRequestExt,
    };
    wv.webview().connect_permission_request(move |v, request| {
        let kinds = if let Some(m) = request.downcast_ref::<UserMediaPermissionRequest>() {
            match (m.is_for_video_device(), m.is_for_audio_device()) {
                (true, true) => vec![Kind::Camera, Kind::Microphone],
                (true, false) => vec![Kind::Camera],
                (false, true) => vec![Kind::Microphone],
                (false, false) => vec![Kind::Screen],
            }
        } else if request.is::<GeolocationPermissionRequest>() {
            vec![Kind::Location]
        } else if request.is::<NotificationPermissionRequest>() {
            vec![Kind::Notifications]
        } else if request.type_().name() == "WebKitClipboardPermissionRequest" {
            vec![Kind::Clipboard]
        } else {
            return false;
        };
        let request = request.clone();
        // Iframes only get this far if the page handed them the permission, so name the page.
        asks.add(tab, &v.uri().unwrap_or_default(), kinds, move |allow| if allow { request.allow() } else { request.deny() });
        true
    });
}

// ---------------------------------------------------------------- request log

fn header_list(h: Option<soup::MessageHeaders>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(h) = h {
        h.foreach(|n, v| {
            if out.len() < 100 {
                out.push((n.chars().take(100).collect(), v.chars().take(8000).collect()));
            }
        });
    }
    out
}

pub fn watch_requests(wv: &WebView, tab: u64, log: crate::requests::Shared) {
    use crate::requests::Entry;
    use webkit2gtk::WebResourceExt;
    let entry = move |r: &webkit2gtk::URIRequest| Entry {
        tab,
        method: r.http_method().map(|m| m.to_string()).unwrap_or_else(|| "GET".into()),
        url: r.uri().map(|u| u.to_string()).unwrap_or_default(),
        request: header_list(r.http_headers()),
        ..Default::default()
    };
    wv.webview().connect_resource_load_started(move |_, resource, request| {
        if !log.borrow().recording {
            return;
        }
        let first = entry(request);
        if !first.url.starts_with("http") {
            return;
        }
        let id = Rc::new(Cell::new(log.borrow_mut().add(first)));
        let since = Rc::new(Cell::new(std::time::Instant::now()));
        let took = |since: &Cell<std::time::Instant>| Some(since.get().elapsed().as_millis() as u64);
        // Not connect_sent_request(): the response is NULL unless it's a redirect, which the
        // binding doesn't allow for.
        resource.connect_local("sent-request", false, {
            let (log, id, since) = (log.clone(), id.clone(), since.clone());
            move |args| {
                let request = args.get(1).and_then(|v| v.get::<webkit2gtk::URIRequest>().ok())?;
                let redirect = args.get(2).and_then(|v| v.get::<Option<webkit2gtk::URIResponse>>().ok()).flatten();
                let Some(redirect) = redirect else {
                    // By now the headers are complete.
                    let now = entry(&request);
                    log.borrow_mut().edit(id.get(), |e| {
                        if !now.request.is_empty() {
                            e.request = now.request;
                        }
                    });
                    return None;
                };
                let (status, headers) = (redirect.status_code(), header_list(redirect.http_headers()));
                let mut l = log.borrow_mut();
                l.edit(id.get(), |e| {
                    e.status = status;
                    e.response = headers;
                    e.ms = took(&since);
                });
                since.set(std::time::Instant::now());
                id.set(l.add(entry(&request)));
                None
            }
        });
        resource.connect_finished({
            let (log, id, since) = (log.clone(), id.clone(), since.clone());
            move |r| {
                let Some(resp) = r.response() else { return };
                log.borrow_mut().edit(id.get(), |e| {
                    e.status = resp.status_code();
                    e.response = header_list(resp.http_headers());
                    e.mime = resp.mime_type().map(|m| m.to_string()).unwrap_or_default();
                    e.ms = took(&since);
                });
            }
        });
        resource.connect_failed({
            let (log, id, since) = (log.clone(), id, since);
            move |_, err| {
                log.borrow_mut().edit(id.get(), |e| {
                    e.error = err.message().chars().take(200).collect();
                    e.ms = took(&since);
                });
            }
        });
    });
}

thread_local! {
    static WATCHER: webkit2gtk::UserScript = webkit2gtk::UserScript::new(
        include_str!("ui/watch.js"),
        webkit2gtk::UserContentInjectedFrames::AllFrames,
        webkit2gtk::UserScriptInjectionTime::Start,
        &[],
        &["jumpbox://*"],
    );
}

/// WebKit doesn't show what was sent with a request, so while the log is open, pages pass it on.
pub fn watch_page(wv: &WebView, on: bool) {
    use webkit2gtk::UserContentManagerExt;
    let view = wv.webview();
    let Some(ucm) = view.user_content_manager() else { return };
    WATCHER.with(|w| {
        ucm.remove_script(w);
        if on {
            ucm.add_script(w);
            if view.uri().is_some_and(|u| u.starts_with("http")) {
                let _ = wv.evaluate_script(include_str!("ui/watch.js"));
            }
        }
    });
}

/// WebKit reports a request before adding the user agent and cookies: put them back, so the
/// copied command gets the same answer.
pub fn complete_request(wv: &WebView, mut e: crate::requests::Entry, secrets: bool, done: impl FnOnce(crate::requests::Entry) + 'static) {
    use webkit2gtk::{gio, SettingsExt};
    let view = wv.webview();
    let has = |e: &crate::requests::Entry, n: &str| e.request.iter().any(|(h, _)| h.eq_ignore_ascii_case(n));
    if !has(&e, "user-agent") {
        if let Some(ua) = WebViewExt::settings(&view).and_then(|s| s.user_agent()) {
            e.request.push(("User-Agent".into(), ua.to_string()));
        }
    }
    let jar = view.website_data_manager().and_then(|m| m.cookie_manager()).filter(|_| secrets && !has(&e, "cookie"));
    let Some(jar) = jar else { return done(e) };
    let url = e.url.clone();
    jar.cookies(&url, None::<&gio::Cancellable>, move |res| {
        let pairs: Vec<String> = res
            .unwrap_or_default()
            .into_iter()
            .map(|mut c| format!("{}={}", c.name().unwrap_or_default(), c.value().unwrap_or_default()))
            .collect();
        if !pairs.is_empty() {
            e.request.push(("Cookie".into(), pairs.join("; ")));
        }
        done(e);
    });
}

// ---------------------------------------------------------------- passwords

/// Our own scripts' world: same page, but none of its JavaScript can see or change ours.
const WORLD: &str = "jumpbox";

thread_local! {
    static LOGIN: webkit2gtk::UserScript = webkit2gtk::UserScript::for_world(
        &crate::passwords::login_script(),
        webkit2gtk::UserContentInjectedFrames::TopFrame,
        webkit2gtk::UserScriptInjectionTime::Start,
        WORLD,
        &[],
        &["jumpbox://*"],
    );
}

pub fn watch_logins(wv: &WebView, tab: u64, proxy: EventLoopProxy<UserEvent>) {
    use webkit2gtk::UserContentManagerExt;
    let Some(ucm) = wv.webview().user_content_manager() else { return };
    ucm.connect_script_message_received(Some("jumpboxLogin"), move |_, m| {
        if let Some(body) = m.js_value().map(|v| v.to_string()) {
            let _ = proxy.send_event(UserEvent::Login { tab, body });
        }
    });
    if ucm.register_script_message_handler_in_world("jumpboxLogin", WORLD) {
        LOGIN.with(|s| ucm.add_script(s));
    }
}

pub fn fill(wv: &WebView, args: [&str; 3], done: impl FnOnce(String) + 'static) {
    let [a, b, c] = args.map(|s| serde_json::Value::from(s).to_string());
    let script = zeroize::Zeroizing::new(format!("{}({a},{b},{c})", crate::passwords::FILL_JS.trim_end()));
    wv.webview().evaluate_javascript(&script, Some(WORLD), None, None::<&webkit2gtk::gio::Cancellable>, move |r| {
        done(r.map(|v| v.to_string()).unwrap_or_default());
    });
}

fn clipboard() -> gtk::Clipboard {
    gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD)
}

/// With the mark that asks clipboard managers (Klipper and others) not to keep it.
pub fn copy_secret(text: &str) {
    use gtk::{TargetEntry, TargetFlags};
    let text = zeroize::Zeroizing::new(text.to_string());
    let kind = |t: &str, id| TargetEntry::new(t, TargetFlags::empty(), id);
    let kinds = [kind("UTF8_STRING", 0), kind("text/plain;charset=utf-8", 0), kind("STRING", 0), kind("text/plain", 0), kind("TEXT", 0), kind("x-kde-passwordManagerHint", 1)];
    clipboard().set_with_data(&kinds, move |_, to, id| {
        if id == 1 {
            to.set(&to.target(), 8, b"secret");
        } else {
            to.set_text(&text);
        }
    });
}

pub fn clear_if_copied(text: &str) {
    let text = zeroize::Zeroizing::new(text.to_string());
    clipboard().request_text(move |c, now| {
        if now == Some(text.as_str()) {
            c.set_text("");
            c.clear();
        }
    });
}
