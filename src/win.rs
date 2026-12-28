//! Windows / WebView2 specific hooks that wry doesn't expose directly:
//!  * network-level ad blocking via `WebResourceRequested` (covers scripts, images, XHR,
//!    fetch, iframes, websockets... everything the page requests)
//!  * HTML5 fullscreen (videos) via `ContainsFullScreenElementChanged`
//!  * memory trimming for background tabs

use crate::shield::Shield;
use crate::UserEvent;
use std::cell::RefCell;
use std::rc::Rc;
use tao::event_loop::EventLoopProxy;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, ContainsFullScreenElementChangedEventHandler, TrySuspendCompletedHandler, WebResourceRequestedEventHandler,
};
use windows::core::{w, Interface, BOOL, PWSTR};
use wry::{MemoryUsageLevel, Theme, WebView, WebViewExtWindows};

pub fn install_hooks(
    webview: &WebView,
    tab: u64,
    shield: Rc<RefCell<Shield>>,
    proxy: EventLoopProxy<UserEvent>,
    blocking: bool,
) {
    unsafe {
        if let Err(e) = install_blocker(webview, tab, shield, proxy.clone()) {
            eprintln!("jumpbox: could not install request blocker: {e}");
        } else if blocking {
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

            // Top-level page loads are never blocked (the user asked for that page);
            // they reset the per-tab counter instead.
            if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT
                && sh.pending_nav.get(&tab).map(|p| *p == uri).unwrap_or(false)
            {
                sh.pending_nav.remove(&tab);
                sh.reset_tab(tab);
                let _ = proxy.send_event(UserEvent::Blocked(tab));
                return Ok(());
            }

            let mut src = PWSTR::null();
            sender.Source(&mut src)?;
            let source = take_pwstr(src);

            if sh.check(&uri, &source, context_type(ctx)) {
                let response = env.CreateWebResourceResponse(None, 403, w!("Blocked by Jumpbox"), w!(""))?;
                args.SetResponse(&response)?;
                sh.record_block(tab);
                let _ = proxy.send_event(UserEvent::Blocked(tab));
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

/// Route every request through the blocker (or stop doing so). With the filter removed
/// WebView2 doesn't call into the browser process at all, so a disabled blocker costs nothing.
pub fn set_blocking(webview: &WebView, on: bool) {
    let core: ICoreWebView2 = webview.webview();
    unsafe {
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
