//! The recon panel in the sidebar. What it finds is worked out in recon.rs.

use crate::recon::{self, Data};
use crate::App;
use serde_json::{json, Value};

#[derive(Default)]
pub struct Recon {
    /// (tab, url) that `data` is for, or that's being collected.
    target: Option<(u64, String)>,
    pub data: Option<Data>,
}

impl App {
    pub fn recon_open(&self) -> bool {
        let s = self.settings();
        s.testing_tools && s.sidebar_open && !s.sidebar_collapsed && s.sidebar_panel == "recon"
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
        if let Some((tab, _)) = now {
            let proxied = self.active_tab().is_some_and(|t| self.proxied(t));
            #[cfg(target_os = "linux")]
            self.with_active_webview(|wv| crate::lin::recon(wv, tab, proxied, self.proxy.clone()));
            #[cfg(windows)]
            self.with_active_webview(|wv| crate::win::recon(wv, tab, proxied, self.log.clone(), self.proxy.clone()));
        }
    }

    pub fn on_recon(&mut self, tab: u64, data: Data) {
        // Too late if the tab moved on in the meantime.
        if self.recon.target.as_ref().is_some_and(|(t, u)| *t == tab && *u == data.url) {
            self.recon.data = Some(data);
            self.sidebar_dirty = true;
        }
    }

    pub fn recon_json(&self) -> Value {
        let Some(d) = &self.recon.data else { return json!({ "waiting": self.recon.target.is_some() }) };
        // On Windows they're also unknown for a page opened before the testing tools were on.
        if cfg!(not(windows)) && d.status == 0 && d.headers.is_empty() {
            return json!({ "failed": true });
        }
        recon::view(d)
    }

    /// Put the report on the clipboard.
    pub fn recon_copy(&self) {
        if let Some(d) = self.recon.data.as_ref().filter(|d| cfg!(windows) || d.status != 0) {
            let when = crate::shield::format_local_time();
            crate::copy_text(&recon::markdown(d, &when));
        }
    }
}
