//! Find in page. Linux only: WebView2 has its own Ctrl+F bar, WebKitGTK only has the engine
//! side, so the bar is a row in the toolbar page that drives WebKit's find controller.

use crate::App;
#[cfg(target_os = "linux")]
use crate::{lin, UserEvent};

/// Height of the find row under the toolbar.
pub const FIND_H: f64 = 42.0;

impl App {
    pub fn open_find(&mut self) {
        if cfg!(windows) || self.fullscreen || self.html_fullscreen {
            return;
        }
        if !self.find_open {
            self.find_open = true;
            self.layout();
            self.chrome_dirty = true;
            self.push_ui();
        }
        if let Some(c) = &self.chrome {
            let _ = c.focus();
            let _ = c.evaluate_script("window.jumpbox&&jumpbox.focusFind()");
        }
    }

    /// `focus_page`: put the keyboard back in the page (not when something else took it).
    pub fn close_find(&mut self, focus_page: bool) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_text.clear();
        #[cfg(target_os = "linux")]
        self.with_active_webview(lin::find_finish);
        if focus_page {
            self.with_active_webview(|w| {
                let _ = w.focus();
            });
        }
        self.layout();
        self.chrome_dirty = true;
    }

    /// New search text from the find bar.
    pub fn find(&mut self, text: &str) {
        self.find_text = text.to_string();
        #[cfg(target_os = "linux")]
        if text.is_empty() {
            self.with_active_webview(lin::find_finish);
            self.on_find_result(0);
        } else {
            self.find_count_due = true;
            self.with_active_webview(|w| {
                // Search from the start of the current match, so typing more letters stays on
                // it instead of skipping ahead.
                let _ = w.evaluate_script("{const s=getSelection();if(s&&s.rangeCount)s.collapseToStart()}");
                lin::find(w, text)
            });
        }
    }

    /// Step to the next / previous match; opens the bar if there's nothing to repeat.
    pub fn find_step(&mut self, forward: bool) {
        if !self.find_open || self.find_text.is_empty() {
            self.open_find();
            return;
        }
        #[cfg(target_os = "linux")]
        self.with_active_webview(|w| lin::find_step(w, forward));
        #[cfg(not(target_os = "linux"))]
        let _ = forward;
    }

    #[cfg(target_os = "linux")]
    pub fn on_find_result(&self, count: u32) {
        if let Some(c) = &self.chrome {
            let _ = c.evaluate_script(&format!("window.jumpbox&&jumpbox.findResult({count})"));
        }
    }
}

#[cfg(target_os = "linux")]
pub fn result_event(tab: u64, count: u32) -> UserEvent {
    UserEvent::FindResult { tab, count }
}
