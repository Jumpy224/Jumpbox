//! Windows / WebView2 specific hooks that wry doesn't expose directly:
//!  * network-level ad blocking via `WebResourceRequested` (covers scripts, images, XHR,
//!    fetch, iframes, websockets... everything the page requests)
//!  * HTML5 fullscreen (videos) via `ContainsFullScreenElementChanged`
//!  * memory trimming for background tabs
//!  * permission requests, the request log, the recon panel and the testing proxy

use crate::shield::Shield;
use crate::UserEvent;
use std::cell::RefCell;
use std::rc::Rc;
use tao::event_loop::EventLoopProxy;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, CallDevToolsProtocolMethodCompletedHandler, ContainsFullScreenElementChangedEventHandler,
    DevToolsProtocolEventReceivedEventHandler, ExecuteScriptCompletedHandler, GetCookiesCompletedHandler, GetNonDefaultPermissionSettingsCompletedHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, PermissionRequestedEventHandler, ServerCertificateErrorDetectedEventHandler, SetPermissionStateCompletedHandler,
    TrySuspendCompletedHandler, WebResourceRequestedEventHandler, WebResourceResponseReceivedEventHandler,
};
use windows::core::{w, Interface, BOOL, HSTRING, PWSTR};
use wry::{MemoryUsageLevel, Theme, WebView, WebViewExtWindows};

pub fn install_hooks(
    webview: &WebView,
    tab: u64,
    shield: Rc<RefCell<Shield>>,
    log: crate::requests::Shared,
    proxy: EventLoopProxy<UserEvent>,
) {
    unsafe {
        let on = shield.borrow().wants_requests(tab) || log.borrow().recording;
        if let Err(e) = install_blocker(webview, tab, shield, log, proxy.clone()) {
            eprintln!("jumpbox: could not install request blocker: {e}");
        } else if on {
            set_blocking(webview, true);
        }
        if let Err(e) = install_fullscreen(webview, tab, proxy) {
            eprintln!("jumpbox: could not install fullscreen hook: {e}");
        }
    }
}

fn context_type(ctx: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
    match ctx {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => "xmlhttprequest",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => "xmlhttprequest",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_CSP_VIOLATION_REPORT => "csp_report",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "sub_frame",
        _ => "other",
    }
}

unsafe fn install_blocker(
    webview: &WebView,
    tab: u64,
    shield: Rc<RefCell<Shield>>,
    log: crate::requests::Shared,
    proxy: EventLoopProxy<UserEvent>,
) -> windows::core::Result<()> {
    let core: ICoreWebView2 = webview.webview();
    let env: ICoreWebView2Environment = webview.environment();

    let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(sender), Some(args)) = (sender, args) else {
            return Ok(());
        };
        unsafe {
            let request = args.Request()?;
            let mut uri = PWSTR::null();
            request.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            if !(uri.starts_with("http") || uri.starts_with("ws")) || uri.starts_with("http://jumpbox.") {
                return Ok(());
            }

            let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
            args.ResourceContext(&mut ctx)?;

            let Ok(mut sh) = shield.try_borrow_mut() else {
                return Ok(());
            };
            if send_secure(&env, &args, &sh, &uri)? {
                return Ok(());
            }
            // WebView2 only reports answers. Noting requests here gives the log its timing, and
            // the ones that never get an answer.
            let note = |error: &str| -> windows::core::Result<()> {
                if log.borrow().recording {
                    let e = crate::requests::Entry {
                        tab,
                        method: text(|p| request.Method(p)),
                        url: uri.clone(),
                        request: header_list(request.Headers()?.GetIterator()),
                        error: error.into(),
                        started: Some(std::time::Instant::now()),
                        ..Default::default()
                    };
                    log.borrow_mut().add(e);
                }
                Ok(())
            };
            if sh.bypassed(tab) {
                return note("");
            }

            // Top-level page loads are never blocked (the user asked for that page);
            // they reset the per-tab counter instead.
            if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                && sh.pending_nav.get(&tab).map(|p| *p == uri).unwrap_or(false)
            {
                sh.pending_nav.remove(&tab);
                sh.reset_tab(tab);
                let _ = proxy.send_event(UserEvent::Blocked(tab));
                return note("");
            }

            let mut src = PWSTR::null();
            sender.Source(&mut src)?;
            let source = take_pwstr(src);

            if sh.check(&uri, &source, context_type(ctx)) {
                let response = env.CreateWebResourceResponse(None, 403, w!("Blocked by Jumpbox"), w!(""))?;
                args.SetResponse(&response)?;
                sh.record_block(tab);
                let _ = proxy.send_event(UserEvent::Blocked(tab));
                note("Blocked by the ad blocker")?;
            } else {
                note("")?;
            }
        }
        Ok(())
    }));

    let mut token = 0i64;
    core.add_WebResourceRequested(&handler, &mut token)?;
    Ok(())
}

unsafe fn install_fullscreen(webview: &WebView, tab: u64, proxy: EventLoopProxy<UserEvent>) -> windows::core::Result<()> {
    let core: ICoreWebView2 = webview.webview();
    let handler = ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
        if let Some(sender) = sender {
            let mut on = BOOL::default();
            unsafe { sender.ContainsFullScreenElement(&mut on)? };
            let _ = proxy.send_event(UserEvent::HtmlFullscreen { tab, on: on.as_bool() });
        }
        Ok(())
    }));
    let mut token = 0i64;
    core.add_ContainsFullScreenElementChanged(&handler, &mut token)?;
    Ok(())
}

/// Route every request through `install_blocker` (or stop doing so). With the filter removed
/// WebView2 doesn't call into the browser process at all, so a disabled blocker costs nothing.
pub fn set_blocking(webview: &WebView, on: bool) {
    let core: ICoreWebView2 = webview.webview();
    unsafe {
        // Filters add up, so start from none.
        if on {
            set_blocking(webview, false);
        }
        // Newer runtimes only report iframe / worker requests when asked explicitly.
        if let Ok(core22) = core.cast::<ICoreWebView2_22>() {
            let kinds = COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL;
            let _ = if on {
                core22.AddWebResourceRequestedFilterWithRequestSourceKinds(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, kinds)
            } else {
                core22.RemoveWebResourceRequestedFilterWithRequestSourceKinds(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, kinds)
            };
        } else {
            let _ = if on {
                core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
            } else {
                core.RemoveWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)
            };
        }
    }
}

/// Freeze a hidden tab: its scripts, timers and rendering stop until it's resumed.
pub fn suspend(webview: &WebView) {
    unsafe {
        if let Ok(c3) = webview.webview().cast::<ICoreWebView2_3>() {
            let _ = c3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
        }
    }
}

pub fn resume(webview: &WebView) {
    unsafe {
        if let Ok(c3) = webview.webview().cast::<ICoreWebView2_3>() {
            let _ = c3.Resume();
        }
    }
}

/// Hidden tabs drop to "Low" memory usage; WebView2 then trims its working set.
pub fn set_background(webview: &WebView, background: bool) {
    let level = if background { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal };
    let _ = webview.set_memory_usage_level(level);
}

/// (playing audio, muted)
pub fn audio_state(webview: &WebView) -> (bool, bool) {
    unsafe {
        if let Ok(c8) = webview.webview().cast::<ICoreWebView2_8>() {
            let mut playing = BOOL::default();
            let mut muted = BOOL::default();
            let _ = c8.IsDocumentPlayingAudio(&mut playing);
            let _ = c8.IsMuted(&mut muted);
            return (playing.as_bool(), muted.as_bool());
        }
    }
    (false, false)
}

pub fn set_muted(webview: &WebView, muted: bool) {
    unsafe {
        if let Ok(c8) = webview.webview().cast::<ICoreWebView2_8>() {
            let _ = c8.SetIsMuted(muted);
        }
    }
}

/// Makes websites see `prefers-color-scheme` matching the browser theme.
pub fn set_theme(webview: &WebView, theme: &str) {
    let t = match theme {
        "dark" => Theme::Dark,
        "light" => Theme::Light,
        _ => Theme::Auto,
    };
    let _ = webview.set_theme(t);
}

// ---------------------------------------------------------------- permissions

/// Queue the page's requests to use the camera and so on, instead of WebView2's own dialog.
pub fn watch_permissions(webview: &WebView, tab: u64, asks: crate::permissions::Asks) {
    use crate::permissions::Kind;
    let handler = PermissionRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
        unsafe {
            let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
            args.PermissionKind(&mut kind)?;
            let kind = match kind {
                COREWEBVIEW2_PERMISSION_KIND_CAMERA => Kind::Camera,
                COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => Kind::Microphone,
                COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => Kind::Location,
                COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => Kind::Notifications,
                COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => Kind::Clipboard,
                _ => return Ok(()), // WebView2 asks about the rest itself
            };
            // Jumpbox remembers the answers. If WebView2 did too, they couldn't be taken back.
            if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                a.SetSavesInProfile(false)?;
            }
            if let Ok(a) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() {
                a.SetHandled(true)?;
            }
            let page = text(|p| sender.Source(p));
            let deferral = args.GetDeferral()?;
            asks.add(tab, &page, vec![kind], move |allow| {
                let state = if allow { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY };
                let _ = args.SetState(state);
                let _ = deferral.Complete();
            });
        }
        Ok(())
    }));
    let mut token = 0i64;
    if let Err(e) = unsafe { webview.webview().add_PermissionRequested(&handler, &mut token) } {
        eprintln!("jumpbox: could not watch permission requests: {e}");
    }
}

/// Earlier versions left the answers to WebView2, which keeps them where they can't be seen or
/// changed. Forget those, so sites ask again.
pub fn forget_old_permissions(webview: &WebView) {
    let profile = || unsafe { webview.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast::<ICoreWebView2Profile4>() };
    let Ok(profile) = profile() else { return };
    let p = profile.clone();
    let handler = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |result, list| {
        result?;
        let Some(list) = list else { return Ok(()) };
        unsafe {
            let mut n = 0;
            list.Count(&mut n)?;
            for i in 0..n {
                let one = list.GetValueAtIndex(i)?;
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                one.PermissionKind(&mut kind)?;
                let origin = HSTRING::from(text(|p| one.PermissionOrigin(p)));
                let done = SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(())));
                p.SetPermissionState(kind, &origin, COREWEBVIEW2_PERMISSION_STATE_DEFAULT, &done)?;
            }
        }
        Ok(())
    }));
    let _ = unsafe { profile.GetNonDefaultPermissionSettings(&handler) };
}

// ---------------------------------------------------------------- request log, recon, proxy

/// Read a string that WebView2 allocates for us ("" if it can't be read).
fn text(get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    match get(&mut p) {
        Ok(()) if !p.is_null() => take_pwstr(p),
        _ => String::new(),
    }
}

fn flag(get: impl FnOnce(*mut BOOL) -> windows::core::Result<()>) -> bool {
    let mut b = BOOL::default();
    get(&mut b).is_ok() && b.as_bool()
}

fn header_list(it: windows::core::Result<ICoreWebView2HttpHeadersCollectionIterator>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(it) = it else { return out };
    unsafe {
        let mut more = flag(|b| it.HasCurrentHeader(b));
        while more && out.len() < 100 {
            let (mut n, mut v) = (PWSTR::null(), PWSTR::null());
            if it.GetCurrentHeader(&mut n, &mut v).is_err() {
                break;
            }
            out.push((take_pwstr(n), take_pwstr(v)));
            more = flag(|b| it.MoveNext(b));
        }
    }
    out
}

/// The start of what was sent, if it's text.
fn body_text(request: &ICoreWebView2WebResourceRequest) -> Option<String> {
    unsafe {
        let stream = request.Content().ok()?;
        let mut buf = vec![0u8; crate::requests::MAX_BODY];
        let mut len = 0usize;
        while len < buf.len() {
            let mut got = 0u32;
            let r = stream.Read(buf[len..].as_mut_ptr().cast(), (buf.len() - len) as u32, Some(&mut got));
            if r.is_err() || got == 0 {
                break;
            }
            len += got as usize;
        }
        buf.truncate(len);
        String::from_utf8(buf).ok().filter(|s| !s.is_empty())
    }
}

/// Responses come with the request that got them. The recon panel needs the page's own headers
/// even if it's opened later, so those are always kept; the rest only while the log is open.
pub fn watch_requests(webview: &WebView, tab: u64, log: crate::requests::Shared) {
    let handler = WebResourceResponseReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        unsafe {
            let request = args.Request()?;
            let url = text(|p| request.Uri(p));
            if !url.starts_with("http") || crate::pages::is_internal(&url) {
                return Ok(());
            }
            let headers = request.Headers()?;
            let page = text(|p| headers.GetHeader(w!("Accept"), p)).starts_with("text/html");
            if !page && !log.borrow().recording {
                return Ok(());
            }
            let response = args.Response()?;
            let mut status = 0;
            response.StatusCode(&mut status)?;
            let got = response.Headers()?;
            let e = crate::requests::Entry {
                tab,
                method: text(|p| request.Method(p)),
                url,
                request: header_list(headers.GetIterator()),
                body: body_text(&request),
                status: status.max(0) as u32,
                mime: text(|p| got.GetHeader(w!("Content-Type"), p)),
                response: header_list(got.GetIterator()),
                ..Default::default()
            };
            let mut l = log.borrow_mut();
            if page {
                l.pages.push_back(e.clone());
                if l.pages.len() > 40 {
                    l.pages.pop_front();
                }
            }
            if l.recording {
                l.answered(e);
            }
        }
        Ok(())
    }));
    let mut token = 0i64;
    unsafe {
        if let Ok(c2) = webview.webview().cast::<ICoreWebView2_2>() {
            let _ = c2.add_WebResourceResponseReceived(&handler, &mut token);
        }
    }
}

/// The Windows side of the recon panel (see lin::recon). Sends nothing to the site.
pub fn recon(webview: &WebView, tab: u64, proxied: bool, log: crate::requests::Shared, proxy: EventLoopProxy<UserEvent>) {
    use crate::recon::{Cookie, Data};
    let core: ICoreWebView2 = webview.webview();
    let url = text(|p| unsafe { core.Source(p) });
    let mut data = Data { url: url.clone(), proxied, ..Default::default() };
    let bare = |u: &str| u.split('#').next().unwrap_or("").to_string();
    if let Some(e) = log.borrow().pages.iter().rev().find(|e| e.tab == tab && bare(&e.url) == bare(&url)) {
        data.status = e.status;
        data.headers = e.response.clone();
    }

    // Last: the page itself.
    let page_core = core.clone();
    let finish = move |mut data: Data| {
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |_, json| {
            data.page = serde_json::from_str(&json).unwrap_or_default();
            let _ = proxy.send_event(UserEvent::Recon { tab, data: Box::new(data) });
            Ok(())
        }));
        let _ = unsafe { page_core.ExecuteScript(&HSTRING::from(crate::recon::SCRIPT), &handler) };
    };
    // Before that: the cookies.
    let (jar_core, page) = (core.clone(), url.clone());
    let cookies = move |mut data: Data| {
        let jar = unsafe { jar_core.cast::<ICoreWebView2_2>().and_then(|c| c.CookieManager()) };
        let Ok(jar) = jar else { return finish(data) };
        let handler = GetCookiesCompletedHandler::create(Box::new(move |_, list| {
            if let Some(list) = list {
                let mut n = 0;
                unsafe { list.Count(&mut n)? };
                for i in 0..n.min(100) {
                    let c = unsafe { list.GetValueAtIndex(i)? };
                    let mut same = COREWEBVIEW2_COOKIE_SAME_SITE_KIND::default();
                    unsafe { c.SameSite(&mut same)? };
                    data.cookies.push(Cookie {
                        name: text(|p| unsafe { c.Name(p) }),
                        domain: text(|p| unsafe { c.Domain(p) }),
                        secure: flag(|b| unsafe { c.IsSecure(b) }),
                        http_only: flag(|b| unsafe { c.IsHttpOnly(b) }),
                        same_site: match same {
                            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => "Strict",
                            COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX => "Lax",
                            _ => "None",
                        }
                        .into(),
                        persistent: !flag(|b| unsafe { c.IsSession(b) }),
                    });
                }
            }
            finish(data);
            Ok(())
        }));
        let _ = unsafe { jar.GetCookies(&HSTRING::from(page), &handler) };
    };
    // First: the certificate, which only the developer tools interface gives out.
    // It arrives as an event when "Security" is turned on, before the answer to turning it on.
    if !url.starts_with("https:") {
        return cookies(data);
    }
    let Ok(events) = (unsafe { core.GetDevToolsProtocolEventReceiver(w!("Security.visibleSecurityStateChanged")) }) else {
        return cookies(data);
    };
    let found = Rc::new(RefCell::new(None));
    let seen = found.clone();
    let on_event = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let Some(args) = args else { return Ok(()) };
        let v: serde_json::Value = serde_json::from_str(&text(|p| unsafe { args.ParameterObjectAsJson(p) })).unwrap_or_default();
        let der = v["visibleSecurityState"]["certificateSecurityState"]["certificate"][0].as_str().and_then(|s| STANDARD.decode(s).ok());
        if let Some(c) = der.and_then(|d| crate::der::describe(&d, crate::storage::now_secs() as i64)) {
            *seen.borrow_mut() = Some(c);
        }
        Ok(())
    }));
    let mut token = 0i64;
    let _ = unsafe { events.add_DevToolsProtocolEventReceived(&on_event, &mut token) };
    let off = core.clone();
    let on = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
        data.cert = found.borrow_mut().take();
        let ignore = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        unsafe {
            let _ = events.remove_DevToolsProtocolEventReceived(token);
            let _ = off.CallDevToolsProtocolMethod(w!("Security.disable"), w!("{}"), &ignore);
        }
        cookies(data);
        Ok(())
    }));
    let _ = unsafe { core.CallDevToolsProtocolMethod(w!("Security.enable"), w!("{}"), &on) };
}

/// Accept whatever certificate the testing proxy presents. Only for tabs that go through a proxy
/// on this computer (Settings::proxy_trusted), in a browser process that has no other tabs.
pub fn trust_proxy(webview: &WebView) {
    let handler = ServerCertificateErrorDetectedEventHandler::create(Box::new(|_, args| {
        if let Some(a) = args {
            unsafe { a.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW)? };
        }
        Ok(())
    }));
    let mut token = 0i64;
    unsafe {
        if let Ok(c14) = webview.webview().cast::<ICoreWebView2_14>() {
            let _ = c14.add_ServerCertificateErrorDetected(&handler, &mut token);
        }
    }
}

// ---------------------------------------------------------------- clipboard and passwords

const CF_UNICODETEXT: u32 = 13;

/// Another program can be holding the clipboard for a moment.
fn open_clipboard() -> bool {
    (0..5).any(|i| {
        std::thread::sleep(std::time::Duration::from_millis(i * 10));
        unsafe { windows::Win32::System::DataExchange::OpenClipboard(None).is_ok() }
    })
}

pub fn copy_text(s: &str) {
    copy(s, false);
}

/// `secret`: kept out of clipboard history, other devices and clipboard managers.
pub fn copy(s: &str, secret: bool) {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    unsafe fn put(format: u32, data: &[u16]) {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) else { return };
        let to = GlobalLock(mem) as *mut u16;
        let ok = !to.is_null() && {
            std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
            let _ = GlobalUnlock(mem);
            SetClipboardData(format, Some(HANDLE(mem.0))).is_ok()
        };
        // Once it's on the clipboard, Windows owns the memory.
        if !ok {
            let _ = GlobalFree(Some(mem));
        }
    }
    let wide = zeroize::Zeroizing::new(s.replace('\0', "").encode_utf16().chain([0]).collect::<Vec<u16>>());
    if !open_clipboard() {
        return;
    }
    unsafe {
        let _ = EmptyClipboard();
        if secret {
            // A number, zero, for "no".
            for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("CanUploadToCloudClipboard")] {
                put(RegisterClipboardFormatW(name), &[0, 0]);
            }
        }
        put(CF_UNICODETEXT, &wide);
        let _ = CloseClipboard();
    }
}

pub fn clear_if_copied(s: &str) {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData};
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    if !open_clipboard() {
        return;
    }
    unsafe {
        let same = GetClipboardData(CF_UNICODETEXT).is_ok_and(|h| {
            let mem = HGLOBAL(h.0);
            let from = GlobalLock(mem) as *const u16;
            if from.is_null() {
                return false;
            }
            let all = std::slice::from_raw_parts(from, GlobalSize(mem) / 2);
            let same = all.iter().copied().take_while(|c| *c != 0).eq(s.encode_utf16());
            let _ = GlobalUnlock(mem);
            same
        });
        if same {
            let _ = EmptyClipboard();
        }
        let _ = CloseClipboard();
    }
}

/// One DevTools call; `done` gets the answer, or null if it failed.
fn devtools(core: &ICoreWebView2, method: &str, params: serde_json::Value, done: impl FnOnce(serde_json::Value) + 'static) {
    let h = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |r, json| {
        done(r.ok().and_then(|_| serde_json::from_str(&json).ok()).unwrap_or_default());
        Ok(())
    }));
    let _ = unsafe { core.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params.to_string()), &h) };
}

/// Fill in a login, from a script world of our own so the page can't interfere.
pub fn fill(webview: &WebView, args: [&str; 3], done: impl FnOnce(String) + 'static) {
    use serde_json::json;
    let core = webview.webview();
    let args: Vec<_> = args.iter().map(|a| json!({ "value": a })).collect();
    let (c1, c2) = (core.clone(), core.clone());
    devtools(&core, "Page.getFrameTree", json!({}), move |v| {
        let frame = v["frameTree"]["frame"]["id"].clone();
        devtools(&c1, "Page.createIsolatedWorld", json!({ "frameId": frame, "worldName": "jumpbox" }), move |v| {
            // If the page is gone by now, so is this world, and nothing happens.
            let call = json!({ "functionDeclaration": crate::passwords::FILL_JS, "executionContextId": v["executionContextId"], "arguments": args, "returnByValue": true });
            devtools(&c2, "Runtime.callFunctionOn", call, move |v| done(v["result"]["value"].as_str().unwrap_or_default().to_string()));
        });
    });
}

// ---------------------------------------------------------------- HTTPS-only

/// Anything else on a page (pictures, scripts, frames): answered with a redirect to https before
/// it's sent. If the engine won't follow it, the request fails, which is the safe way round.
unsafe fn send_secure(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    sh: &Shield,
    uri: &str,
) -> windows::core::Result<bool> {
    let Some(to) = Some(uri).filter(|_| sh.https_only).and_then(|u| crate::isolate::upgraded(u, &sh.http_allowed)) else {
        return Ok(false);
    };
    let headers = HSTRING::from(format!("Location: {to}\r\nAccess-Control-Allow-Origin: *"));
    let response = env.CreateWebResourceResponse(None, 307, w!("HTTPS-only"), &headers)?;
    args.SetResponse(&response)?;
    Ok(true)
}

/// The toolbar, sidebar and palette fetch site icons, so HTTPS-only covers them too.
pub fn https_only_ui(webview: &WebView, shield: Rc<RefCell<Shield>>) {
    let env: ICoreWebView2Environment = webview.environment();
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
        if let (Some(args), Ok(sh)) = (args, shield.try_borrow()) {
            unsafe {
                let request = args.Request()?;
                let uri = text(|p| request.Uri(p));
                send_secure(&env, &args, &sh, &uri)?;
            }
        }
        Ok(())
    }));
    let mut token = 0i64;
    unsafe {
        let core = webview.webview();
        let _ = core.add_WebResourceRequested(&handler, &mut token);
        let _ = core.AddWebResourceRequestedFilter(w!("http://*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE);
    }
}

/// When a page that was upgraded from http can't be reached securely, show the warning page
/// instead of the engine's error.
pub fn watch_https_failures(webview: &WebView, tab: u64, shield: Rc<RefCell<Shield>>, proxy: EventLoopProxy<UserEvent>) {
    // After wry's own handler, so an address we're about to change has already been stopped.
    let starting = shield.clone();
    let started = NavigationStartingEventHandler::create(Box::new(move |_, args| {
        if let (Some(args), Ok(mut sh)) = (args, starting.try_borrow_mut()) {
            let mut nav = 0;
            unsafe { args.NavigationId(&mut nav)? };
            sh.upgrade_started(tab, &text(|p| unsafe { args.Uri(p) }), nav);
        }
        Ok(())
    }));
    let handler = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let (Some(args), Ok(mut sh)) = (args, shield.try_borrow_mut()) else { return Ok(()) };
        let mut why = COREWEBVIEW2_WEB_ERROR_STATUS::default();
        let mut nav = 0;
        unsafe { args.WebErrorStatus(&mut why)? };
        unsafe { args.NavigationId(&mut nav)? };
        // Stopping it isn't a failure either.
        let ok = flag(|b| unsafe { args.IsSuccess(b) }) || why == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED;
        if let Some(url) = sh.upgrade_ended(tab, nav, ok) {
            let _ = proxy.send_event(UserEvent::HttpsFailed { tab, url });
        }
        Ok(())
    }));
    let mut token = 0i64;
    if let Err(e) = unsafe { webview.webview().add_NavigationStarting(&started, &mut token) } {
        eprintln!("jumpbox: could not watch page loads: {e}");
    }
    if let Err(e) = unsafe { webview.webview().add_NavigationCompleted(&handler, &mut token) } {
        eprintln!("jumpbox: could not watch page loads: {e}");
    }
}
