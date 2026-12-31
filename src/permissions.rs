//! Asking before a website uses the camera, microphone, location, notifications or clipboard.
//!
//! The engine reports a request from inside one of its callbacks, so it's put in a shared queue
//! (`Asks`) with a way to answer it, and the toolbar shows the oldest one for the tab on screen.
//! Answers are remembered per site, except in private and isolated tabs, where they last until
//! Jumpbox closes. Whatever happens (tab closed, page left), every request gets an answer.

use crate::storage::Part;
use crate::{App, UserEvent};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::rc::Rc;
use tao::event_loop::EventLoopProxy;

/// Height of the question under the toolbar.
pub const ASK_H: f64 = 42.0;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Camera,
    Microphone,
    Location,
    Notifications,
    Clipboard,
    Screen,
}

impl Kind {
    fn words(self) -> &'static str {
        match self {
            Kind::Camera => "use your camera",
            Kind::Microphone => "use your microphone",
            Kind::Location => "know your location",
            Kind::Notifications => "show notifications",
            Kind::Clipboard => "read what you've copied",
            Kind::Screen => "see your screen",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// "https://example.com": scheme and port count, so http can't use what https was given.
    pub site: String,
    pub kind: Kind,
    pub allow: bool,
}

pub struct Ask {
    id: u64,
    pub tab: u64,
    pub site: String,
    pub kinds: Vec<Kind>,
    reply: Option<Box<dyn FnOnce(bool)>>,
}

impl Ask {
    fn answer(mut self, allow: bool) {
        if let Some(f) = self.reply.take() {
            f(allow);
        }
    }
}

/// Forgetting a request refuses it.
impl Drop for Ask {
    fn drop(&mut self) {
        if let Some(f) = self.reply.take() {
            f(false);
        }
    }
}

#[derive(Default)]
pub struct Queue {
    next: u64,
    waiting: Vec<Ask>,
}

/// Handed to every tab's engine callbacks.
#[derive(Clone)]
pub struct Asks(pub Rc<RefCell<Queue>>, pub EventLoopProxy<UserEvent>);

impl Asks {
    pub fn add(&self, tab: u64, page: &str, kinds: Vec<Kind>, reply: impl FnOnce(bool) + 'static) {
        let mut q = self.0.borrow_mut();
        q.next += 1;
        let ask = Ask { id: q.next, tab, site: site_of(page).unwrap_or_default(), kinds, reply: Some(Box::new(reply)) };
        // A page can't bury the user in questions.
        if ask.site.is_empty() || ask.kinds.is_empty() || q.waiting.iter().filter(|a| a.tab == tab).count() >= 5 {
            drop(q);
            return drop(ask);
        }
        q.waiting.push(ask);
        let _ = self.1.send_event(UserEvent::Permission);
    }

    /// The page that asked is gone: refuse whatever it was still waiting for.
    pub fn forget(&self, tab: u64) {
        let gone: Vec<Ask> = {
            let mut q = self.0.borrow_mut();
            let (gone, keep) = std::mem::take(&mut q.waiting).into_iter().partition(|a| a.tab == tab);
            q.waiting = keep;
            gone
        };
        if !gone.is_empty() {
            let _ = self.1.send_event(UserEvent::Permission);
        }
    }
}

pub fn site_of(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    matches!(u.scheme(), "http" | "https").then(|| u.origin().ascii_serialization())
}

/// What the rules say about a request, if they cover all of it. One "no" is enough.
pub fn decide(rules: &[Rule], site: &str, kinds: &[Kind]) -> Option<bool> {
    let known: Vec<Option<bool>> =
        kinds.iter().map(|k| rules.iter().find(|r| r.site == site && r.kind == *k).map(|r| r.allow)).collect();
    if known.contains(&Some(false)) {
        Some(false)
    } else if known.iter().all(|k| *k == Some(true)) {
        Some(true)
    } else {
        None
    }
}

fn remember(rules: &mut Vec<Rule>, site: &str, kinds: &[Kind], allow: bool) {
    rules.retain(|r| r.site != site || !kinds.contains(&r.kind));
    rules.extend(kinds.iter().map(|&kind| Rule { site: site.to_string(), kind, allow }));
}

fn sentence(kinds: &[Kind]) -> String {
    match kinds {
        [Kind::Camera, Kind::Microphone] | [Kind::Microphone, Kind::Camera] => "use your camera and microphone".into(),
        k => k.iter().map(|k| k.words()).collect::<Vec<_>>().join(" and "),
    }
}

impl App {
    /// Private and isolated tabs keep their own answers: (which set, or None for everyday tabs).
    fn permission_scope(&self, tab: u64) -> Option<String> {
        let t = self.tabs.iter().find(|t| t.id == tab)?;
        if t.private {
            Some(format!("tab{tab}"))
        } else {
            t.session.map(|s| s.to_string())
        }
    }

    /// Answer what can be answered from the rules, and show or hide the question.
    pub fn sync_permissions(&mut self) {
        let waiting = std::mem::take(&mut self.asks.0.borrow_mut().waiting);
        let mut keep = Vec::new();
        for ask in waiting {
            if self.tab_idx(ask.tab).is_none() {
                continue; // dropped, so refused
            }
            let known = match self.permission_scope(ask.tab) {
                Some(s) => decide(self.temp_permissions.get(&s).map_or(&[][..], |v| v), &ask.site, &ask.kinds),
                None => decide(&self.settings().site_permissions, &ask.site, &ask.kinds),
            };
            match known {
                Some(allow) => ask.answer(allow),
                None => keep.push(ask),
            }
        }
        {
            // Answering can bring in new requests.
            let mut q = self.asks.0.borrow_mut();
            keep.append(&mut q.waiting);
            q.waiting = keep;
        }
        let show = (self.current_ask().is_some(), self.sync_pw_row());
        if show != self.rows_shown {
            self.rows_shown = show;
            self.layout();
        }
        self.chrome_dirty = true;
    }

    fn current_ask(&self) -> Option<(u64, String, String)> {
        let tab = self.active_tab()?.id;
        let q = self.asks.0.borrow();
        q.waiting.iter().find(|a| a.tab == tab).map(|a| (a.id, a.site.clone(), sentence(&a.kinds)))
    }

    pub fn ask_json(&self) -> Value {
        self.current_ask().map_or(Value::Null, |(id, site, what)| json!({"id": id, "site": site, "what": what}))
    }

    /// `answer`: "allow" | "block" (both remembered) | anything else is just "not now".
    pub fn answer_permission(&mut self, id: u64, answer: &str) {
        let ask = {
            let mut q = self.asks.0.borrow_mut();
            // Only what's on screen can be answered.
            let shown = q.waiting.iter().position(|a| a.id == id);
            shown.map(|i| q.waiting.remove(i))
        };
        let Some(ask) = ask else { return };
        let allow = answer == "allow";
        if allow || answer == "block" {
            match self.permission_scope(ask.tab) {
                Some(s) => remember(self.temp_permissions.entry(s).or_default(), &ask.site, &ask.kinds, allow),
                None => {
                    remember(&mut self.store.settings.site_permissions, &ask.site, &ask.kinds, allow);
                    self.store.touch(Part::Settings);
                    self.refresh_internal_pages();
                }
            }
        }
        ask.answer(allow);
        self.sync_permissions();
    }

    pub fn forget_permission(&mut self, site: &str, kind: &str) {
        self.store.settings.site_permissions.retain(|r| !(r.site == site && json!(r.kind) == json!(kind)));
        self.store.touch(Part::Settings);
        self.refresh_internal_pages();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sites_are_told_apart() {
        assert_eq!(site_of("https://a.example/x?y").as_deref(), Some("https://a.example"));
        assert_eq!(site_of("https://a.example:8443/").as_deref(), Some("https://a.example:8443"));
        assert_ne!(site_of("http://a.example/"), site_of("https://a.example/"));
        for bad in ["file:///etc/passwd", "about:blank", "data:text/html,x", "jumpbox://settings", ""] {
            assert_eq!(site_of(bad), None, "{bad}");
        }
    }

    #[test]
    fn rules_decide() {
        use Kind::*;
        let mut r = Vec::new();
        assert_eq!(decide(&r, "https://a.example", &[Camera]), None);
        remember(&mut r, "https://a.example", &[Camera], true);
        assert_eq!(decide(&r, "https://a.example", &[Camera]), Some(true));
        assert_eq!(decide(&r, "http://a.example", &[Camera]), None);
        // Being allowed the camera isn't being allowed the microphone.
        assert_eq!(decide(&r, "https://a.example", &[Camera, Microphone]), None);
        remember(&mut r, "https://a.example", &[Microphone], false);
        assert_eq!(decide(&r, "https://a.example", &[Camera, Microphone]), Some(false));
        remember(&mut r, "https://a.example", &[Camera, Microphone], true);
        assert_eq!((decide(&r, "https://a.example", &[Microphone, Camera]), r.len()), (Some(true), 2));
    }

    #[test]
    fn a_forgotten_request_is_refused() {
        let said = Rc::new(RefCell::new(Vec::new()));
        let make = || {
            let said = said.clone();
            Ask { id: 1, tab: 1, site: "https://a.example".into(), kinds: vec![Kind::Camera], reply: Some(Box::new(move |a| said.borrow_mut().push(a))) }
        };
        drop(make());
        make().answer(true);
        assert_eq!(*said.borrow(), [false, true]); // and each only once
    }
}
