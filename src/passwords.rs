//! Saving and filling passwords: everything between the encrypted file (vault.rs) and the user.
//!
//! What keeps this safe, in one place:
//! * Filling only ever starts from a click in the toolbar or a native menu. There's no keyboard
//!   shortcut, because pages can send those.
//! * A login is filled for its own site or not at all. The script that does it checks where it is
//!   before it touches anything, so the page changing at the last moment gains nothing.
//! * Only the Passwords page can ask for a password back, one at a time.
//! * Nothing here writes a password to a log, the session, history or the settings.

use crate::keystore::{self, Trouble};
use crate::vault::{self, Fail, Key, Secret, Vault};
use crate::{bool_of, pages, storage, str_of, u64_of, App, UserEvent};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

/// A master password locks again after this long without use.
fn auto_lock_after() -> Duration {
    // The tests can't wait a quarter of an hour.
    let test = cfg!(debug_assertions).then(|| std::env::var("JUMPBOX_LOCK_AFTER").ok()?.parse().ok()).flatten();
    Duration::from_secs(test.unwrap_or(15 * 60))
}
const CLEAR_COPIED: Duration = Duration::from_secs(45);
const OFFER_FOR: Duration = Duration::from_secs(10 * 60);

pub const FILL_JS: &str = include_str!("ui/fill.js");
const LOGIN_JS: &str = include_str!("ui/login.js");

pub fn login_script() -> String {
    // Linux: a message channel only our own script world has. Windows: the ordinary one.
    let post = if cfg!(windows) {
        "m => window.ipc.postMessage(m)"
    } else {
        "window.webkit?.messageHandlers?.jumpboxLogin && (m => window.webkit.messageHandlers.jumpboxLogin.postMessage(m))"
    };
    LOGIN_JS.replace("__POST__", post)
}

struct Offer {
    site: String,
    user: String,
    pass: Secret,
    at: Instant,
    /// Compared with what's saved, so it's worth showing.
    ready: bool,
    update: bool,
}

/// What to carry on with once the passwords are open.
#[derive(Default)]
enum After {
    #[default]
    Nothing,
    Fill,
    Save(u64),
    Never(u64),
    Restore(Zeroizing<Vec<u8>>, Secret),
    /// Back from a master password to the system's keystore.
    Unmaster,
    Page(Value),
}

/// For the Passwords page: good news or bad.
type Message<'a> = Option<Result<&'a str, &'a str>>;

/// An answer from the system's keystore, which can take as long as the user does.
pub enum FromSystem {
    Opened(String, Result<Key, Trouble>),
    Made(String, Result<(Key, String), Trouble>),
}

pub struct Passwords {
    vault: Vault,
    after: After,
    /// An answer from the keystore is on its way.
    waiting: bool,
    /// Counts what we've asked the keystore, and which of those has kept the user waiting.
    asked: u64,
    slow: u64,
    /// The keystore said no when nobody had asked for anything: don't keep prompting.
    gave_up: bool,
    unmastering: bool,
    /// The master password row is up.
    asking: bool,
    error: &'static str,
    offers: HashMap<u64, Offer>,
    /// The user name from the first step of a two-step sign-in.
    names: HashMap<u64, (String, String)>,
    forms: HashSet<u64>,
    note: Option<(u64, String)>,
    /// Changes with whatever the row under the toolbar shows, so an answer can't land on
    /// something that has just taken its place.
    row: u64,
    shown: Value,
    /// Where to put the menu.
    at: (f64, f64),
    /// Sites turned down, for when we can't look up what's saved: just until Jumpbox closes.
    quiet: HashSet<String>,
    used: Instant,
    copied: Option<Secret>,
}

impl Passwords {
    pub fn new() -> Self {
        Passwords {
            vault: Vault::load(storage::data_dir().join("passwords.json")),
            after: After::Nothing,
            waiting: false,
            asked: 0,
            slow: 0,
            gave_up: false,
            unmastering: false,
            asking: false,
            error: "",
            offers: HashMap::new(),
            names: HashMap::new(),
            forms: HashSet::new(),
            note: None,
            row: 1,
            shown: Value::Null,
            at: (0.0, 0.0),
            quiet: HashSet::new(),
            used: Instant::now(),
            copied: None,
        }
    }
}

/// Fit for a line of our own interface: no control characters, and nothing that turns the
/// direction of the text around to make one address look like another.
fn tame(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'))
        .take(120)
        .collect()
}

impl App {
    fn pw_send(&self, f: impl FnOnce() -> UserEvent + Send + 'static) {
        let proxy = Mutex::new(self.proxy.clone());
        std::thread::spawn(move || {
            let ev = f();
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(ev);
            }
        });
    }

    fn pw_later(&self, wait: Duration, ev: UserEvent) {
        self.pw_send(move || {
            std::thread::sleep(wait);
            ev
        });
    }

    // ------------------------------------------------------------ opening and locking

    /// Open the passwords if they aren't, then do this.
    fn with_vault(&mut self, after: After) {
        self.pw.error = "";
        // Opening them just in case doesn't replace something the user asked for.
        if !(self.pw.waiting || self.pw.asking) || !matches!(after, After::Nothing) {
            self.pw.after = after;
        }
        if self.pw.vault.is_open() {
            return self.vault_ready();
        }
        if self.pw.waiting {
            return self.row_changed(); // the user may have to be told what we're waiting for
        }
        if let Some((id, sealed)) = self.pw.vault.system_key() {
            self.wait_for_system();
            self.pw_send(move || {
                let r = keystore::open(&id, &sealed);
                UserEvent::Keystore(FromSystem::Opened(id, r))
            });
        } else if self.pw.vault.has_master() {
            self.pw.asking = true;
            self.row_changed();
            if let Some(c) = &self.chrome {
                let _ = c.focus();
            }
        } else if self.pw.vault.exists() {
            self.pw.after = After::Nothing;
            self.open_internal("passwords"); // damaged: it says so there
        } else if matches!(self.pw.after, After::Save(_) | After::Restore(..) | After::Page(_)) {
            self.make_system_key();
        } else {
            self.vault_ready(); // nothing saved yet
        }
    }

    fn wait_for_system(&mut self) {
        self.pw.waiting = true;
        self.pw.asked += 1;
        self.pw_later(Duration::from_secs(2), UserEvent::KeystoreSlow(self.pw.asked));
    }

    pub fn on_keystore_slow(&mut self, asked: u64) {
        if self.pw.waiting && self.pw.asked == asked {
            self.pw.slow = asked;
            self.row_changed();
        }
    }

    /// When it takes nothing from the user, and there might be something to fill or compare.
    fn open_quietly(&mut self) {
        if self.pw.vault.system_key().is_some() && !self.pw.vault.is_open() && !self.pw.waiting && !self.pw.gave_up {
            self.with_vault(After::Nothing);
        }
    }

    fn make_system_key(&mut self) {
        self.wait_for_system();
        let id = Vault::new_id();
        self.pw_send(move || {
            let r = keystore::create(&id);
            UserEvent::Keystore(FromSystem::Made(id, r))
        });
    }

    pub fn on_keystore(&mut self, from: FromSystem) {
        self.pw.waiting = false;
        let trouble = match from {
            FromSystem::Opened(id, r) => {
                if self.pw.vault.is_open() || self.pw.vault.system_key().map(|k| k.0) != Some(id) {
                    // Changed in the meantime.
                    let after = std::mem::take(&mut self.pw.after);
                    return self.with_vault(after);
                }
                match r {
                    Ok(key) => match self.pw.vault.open_with_key(key) {
                        Ok(()) => {
                            self.pw.gave_up = false;
                            return self.vault_ready();
                        }
                        Err(e) => e.words(),
                    },
                    Err(Trouble::NoKey) if cfg!(windows) => "This Windows account can't open your saved passwords. If they came from another one, restore a backup instead.",
                    Err(Trouble::NoKey) => "Your system's wallet didn't give Jumpbox the key to your passwords. If you closed its question, try again.",
                    Err(Trouble::Unavailable) => "Your system's wallet is closed or isn't answering, so your passwords can't be opened.",
                }
            }
            FromSystem::Made(id, r) => {
                let wanted = std::mem::take(&mut self.pw.unmastering);
                if self.pw.vault.exists() && !wanted {
                    // A master password was set while we waited.
                    if r.is_ok() {
                        self.forget_system_key(Some((id, String::new())));
                    }
                    let after = std::mem::take(&mut self.pw.after);
                    return self.with_vault(after);
                }
                match r {
                    Ok((key, sealed)) => match self.pw.vault.protect_with_system(id.clone(), key, sealed) {
                        Ok(()) => return self.vault_ready(),
                        Err(e) => {
                            self.forget_system_key(Some((id, String::new())));
                            e.words()
                        }
                    },
                    Err(_) if wanted => "There's no wallet on this system to keep the key in, so the master password stays.",
                    Err(_) => "There's no wallet on this system to keep the key in. Set a master password on the Passwords page, then save again.",
                }
            }
        };
        let asked = !matches!(std::mem::take(&mut self.pw.after), After::Nothing);
        self.pw.gave_up = true;
        self.push_passwords(Some(Err(trouble)));
        if asked {
            self.pw_note(trouble);
        }
    }

    fn forget_system_key(&self, key: Option<(String, String)>) {
        if let Some((id, _)) = key {
            std::thread::spawn(move || keystore::forget(&id));
        }
    }

    fn vault_ready(&mut self) {
        self.pw.asking = false;
        self.vault_used();
        match std::mem::take(&mut self.pw.after) {
            After::Nothing => self.push_passwords(None),
            After::Fill => self.fill_menu(),
            After::Save(tab) => self.save_offer(tab),
            After::Never(tab) => {
                if let Some(o) = self.pw.offers.remove(&tab) {
                    self.pw.quiet.insert(o.site.clone());
                    let r = self.pw.vault.set_never(&o.site, true);
                    self.pw_result(r);
                }
            }
            After::Restore(file, password) => {
                let r = self.pw.vault.restore(&file, &password);
                let text = r.map(|n| match n {
                    0 => "Nothing in that backup was newer than what you have.".to_string(),
                    1 => "Restored 1 login.".to_string(),
                    n => format!("Restored {n} logins."),
                });
                self.push_passwords(Some(text.as_deref().map_err(|e| e.words())));
            }
            After::Unmaster => {
                self.pw.unmastering = true;
                self.make_system_key();
            }
            After::Page(m) => self.page_change(&m),
        }
        let unready: Vec<u64> = self.pw.offers.iter().filter(|(_, o)| !o.ready).map(|(t, _)| *t).collect();
        for t in unready {
            self.compare_offer(t);
        }
        self.chrome_dirty = true;
        self.row_changed();
    }

    fn vault_used(&mut self) {
        self.pw.used = Instant::now();
    }

    pub fn lock_passwords(&mut self) {
        self.pw.vault.lock();
        self.chrome_dirty = true;
        self.pw.asking = false;
        self.pw.after = After::Nothing;
        self.push_passwords(None);
        self.row_changed();
    }

    pub fn auto_lock(&mut self) {
        if !self.pw.vault.is_open() || !self.pw.vault.has_master() {
            return;
        }
        let idle = self.pw.used.elapsed();
        let after = auto_lock_after();
        if idle >= after {
            self.lock_passwords();
        } else {
            self.pw_later(after - idle + Duration::from_secs(1), UserEvent::AutoLock);
        }
    }

    fn unlock_with(&mut self, password: &str) {
        match self.pw.vault.open_with_password(password) {
            Ok(()) => {
                self.pw_later(auto_lock_after(), UserEvent::AutoLock);
                self.vault_ready();
            }
            Err(e) => {
                self.pw.error = e.words();
                self.row_changed();
                self.push_passwords(Some(Err(e.words())));
            }
        }
    }

    // ------------------------------------------------------------ noticing logins

    /// From login.js. `site` is where the engine says it came from (Windows); on Linux nobody but
    /// our own script can send these, so it says so itself.
    pub fn on_login(&mut self, tab: u64, site: Option<&str>, body: &str) {
        let Some(i) = self.tab_idx(tab) else { return };
        let Ok(m) = serde_json::from_str::<Value>(body) else { return };
        let site = vault::site_for(site.unwrap_or(str_of(&m, "site")));
        match str_of(&m, "cmd") {
            "login_form" => {
                let has = bool_of(&m, "has");
                if has != self.pw.forms.contains(&tab) {
                    if has { self.pw.forms.insert(tab) } else { self.pw.forms.remove(&tab) };
                    self.chrome_dirty = true;
                }
                if has && site.is_some() && !self.proxied(&self.tabs[i]) {
                    self.open_quietly();
                }
            }
            "login_name" => {
                let user = str_of(&m, "user");
                if let (Some(site), true) = (site, user.len() <= vault::MAX_USER) {
                    self.pw.names.insert(tab, (site, user.to_string()));
                }
            }
            "login" => {
                let t = &self.tabs[i];
                let (user, pass) = (str_of(&m, "user"), str_of(&m, "pass"));
                let fits = !pass.is_empty() && pass.len() <= vault::MAX_PASS && user.len() <= vault::MAX_USER;
                let Some(site) = site.filter(|_| fits && self.settings().save_passwords) else { return };
                // Private and isolated tabs leave nothing behind. Through the testing proxy
                // nobody has checked who the site really is.
                if t.private || t.session.is_some() || self.proxied(t) {
                    return;
                }
                let user = match (user, self.pw.names.get(&tab)) {
                    ("", Some((s, u))) if *s == site => u.clone(),
                    _ => user.to_string(),
                };
                self.pw.offers.insert(tab, Offer { site, user, pass: Zeroizing::new(pass.to_string()), at: Instant::now(), ready: false, update: false });
                let v = &self.pw.vault;
                if v.broken.is_some() || (v.has_master() && !v.is_open() || !v.exists()) && self.pw.offers.get(&tab).is_some_and(|o| self.pw.quiet.contains(&o.site)) {
                    self.pw.offers.remove(&tab);
                } else if v.system_key().is_some() && !v.is_open() && !self.pw.gave_up {
                    self.open_quietly(); // compared when it's open
                } else {
                    self.compare_offer(tab);
                }
            }
            _ => {}
        }
    }

    /// Is there anything to offer?
    fn compare_offer(&mut self, tab: u64) {
        let Some(o) = self.pw.offers.get_mut(&tab) else { return };
        let v = &self.pw.vault;
        let here = v.for_site(&o.site);
        if o.user.is_empty() && here.len() == 1 {
            o.user = here[0].user.clone();
        }
        let same = here.iter().find(|e| e.user == o.user);
        if same.is_some_and(|e| e.pass == *o.pass) || v.never().contains(&o.site) {
            self.pw.offers.remove(&tab);
        } else {
            o.update = same.is_some();
            o.ready = true;
        }
        self.row_changed();
    }

    fn save_offer(&mut self, tab: u64) {
        // It may have been offered before we could see what's saved.
        self.compare_offer(tab);
        let Some(o) = self.pw.offers.get(&tab) else { return self.pw_note("That one is already saved.") };
        let r = self.pw.vault.save(None, &o.site, &o.user, &o.pass, storage::now_secs());
        if r.is_ok() {
            self.pw.offers.remove(&tab);
        }
        self.pw_result(r);
    }

    fn pw_result(&mut self, r: Result<(), Fail>) {
        if let Err(e) = r {
            self.pw_note(e.words());
        }
        self.push_passwords(r.err().map(|e| Err(e.words())));
        self.row_changed();
    }

    pub fn page_changed(&mut self, tab: u64) {
        self.pw.forms.remove(&tab);
        if self.pw.note.as_ref().is_some_and(|n| n.0 == tab) {
            self.pw.note = None;
            self.row_changed();
        }
    }

    pub fn forget_tab_logins(&mut self, tab: u64) {
        self.pw.forms.remove(&tab);
        self.pw.names.remove(&tab);
        self.pw.offers.remove(&tab);
    }

    // ------------------------------------------------------------ the row under the toolbar

    fn row_changed(&mut self) {
        self.sync_permissions();
    }

    /// Is there anything to show? Called whenever the rows under the toolbar are worked out.
    pub fn sync_pw_row(&mut self) -> bool {
        let new = self.pw_row_now();
        if new != self.pw.shown {
            self.pw.row += 1;
            self.pw.shown = new;
        }
        !self.pw.shown.is_null()
    }

    pub fn pw_row(&self) -> Value {
        match &self.pw.shown {
            Value::Null => Value::Null,
            v => json!({"id": self.pw.row, "row": v}),
        }
    }

    fn pw_note(&mut self, text: &str) {
        if let Some(t) = self.active_tab() {
            self.pw.note = Some((t.id, text.to_string()));
            self.row_changed();
        }
    }

    fn pw_row_now(&self) -> Value {
        let Some(t) = self.active_tab() else { return Value::Null };
        if self.pw.waiting && self.pw.slow == self.pw.asked && !matches!(self.pw.after, After::Nothing) {
            return json!({"kind": "note", "text": "Waiting for your system's wallet. It may be asking for its password in another window."});
        }
        if self.pw.asking {
            return json!({"kind": "unlock", "error": self.pw.error});
        }
        if let Some((_, text)) = self.pw.note.as_ref().filter(|n| n.0 == t.id) {
            return json!({"kind": "note", "text": text});
        }
        match self.pw.offers.get(&t.id).filter(|o| o.ready && o.at.elapsed() < OFFER_FOR) {
            Some(o) => json!({"kind": if o.update { "update" } else { "save" }, "tab": t.id, "site": tame(&o.site), "user": tame(&o.user)}),
            None => Value::Null,
        }
    }

    pub fn on_pw_row(&mut self, m: &Value) {
        if u64_of(m, "id") != self.pw.row {
            return;
        }
        let Some(tab) = self.active_tab().map(|t| t.id) else { return };
        match str_of(m, "answer") {
            "unlock" if self.pw.asking => {
                let p = Zeroizing::new(str_of(m, "text").to_string());
                self.unlock_with(&p);
            }
            "save" if self.pw.offers.get(&tab).is_some_and(|o| o.ready) => self.with_vault(After::Save(tab)),
            "never" if self.pw.offers.contains_key(&tab) => {
                if self.pw.vault.exists() {
                    self.with_vault(After::Never(tab));
                } else if let Some(o) = self.pw.offers.remove(&tab) {
                    self.pw.quiet.insert(o.site); // nowhere to keep it yet, so just until we close
                }
            }
            "manage" => {
                self.pw.note = None;
                self.open_internal("passwords");
            }
            "" => {
                // One thing at a time: closing the question about the lock keeps the offer.
                if self.pw.asking {
                    self.pw.asking = false;
                    self.pw.after = After::Nothing;
                } else if self.pw.note.is_some() {
                    self.pw.note = None;
                } else if let Some(o) = self.pw.offers.remove(&tab) {
                    if self.pw.vault.exists() {
                        self.pw.quiet.insert(o.site);
                    }
                }
            }
            _ => {}
        }
        self.row_changed();
    }

    /// To keep them out of the request log: what's saved (nothing while locked), and what was just
    /// typed somewhere.
    pub fn saved_passwords(&self) -> Vec<&str> {
        self.pw.vault.entries().iter().map(|e| e.pass.as_str()).chain(self.pw.offers.values().map(|o| o.pass.as_str())).collect()
    }

    // ------------------------------------------------------------ filling

    /// The key in the toolbar: null, or whether something is saved for this site.
    pub fn pw_button(&self) -> Value {
        match self.active_tab() {
            Some(t) if self.pw.forms.contains(&t.id) && pages::is_web(&t.url) => {
                let n = vault::site_for(&t.url).map_or(0, |s| self.pw.vault.for_site(&s).len());
                json!({"saved": n})
            }
            _ => Value::Null,
        }
    }

    /// The user clicked the key.
    pub fn fill_clicked(&mut self, x: f64, y: f64) {
        self.pw.at = (x, y);
        let Some(t) = self.active_tab() else { return };
        if self.proxied(t) {
            return self.pw_note("Passwords aren't filled in tabs that use the proxy, because nobody has checked who the site really is.");
        }
        if vault::site_for(&t.url).is_none() {
            return self.pw_note("This page isn't encrypted, so Jumpbox won't fill a password here.");
        }
        self.with_vault(After::Fill);
    }

    fn fill_menu(&mut self) {
        use muda::{Menu, MenuItem, PredefinedMenuItem};
        let Some(site) = self.active_tab().and_then(|t| vault::site_for(&t.url)) else { return };
        let here: Vec<(u64, String)> = self.pw.vault.for_site(&site).iter().map(|e| (e.id, tame(&e.user))).collect();
        if let [(id, _)] = here[..] {
            return self.fill(id);
        }
        let menu = Menu::new();
        let host = tame(site.trim_start_matches("https://"));
        if here.is_empty() {
            let _ = menu.append(&MenuItem::new(format!("Nothing saved for {host}"), false, None));
        }
        for (id, user) in &here {
            let name = if user.is_empty() { "(no user name)" } else { user };
            let _ = menu.append(&MenuItem::with_id(format!("pw:fill:{id}"), name.replace('&', "&&"), true, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id("pw:manage", "Passwords…", true, None));
        if self.pw.vault.has_master() && self.pw.vault.is_open() {
            let _ = menu.append(&MenuItem::with_id("pw:lock", "Lock passwords", true, None));
        }
        self.popup(menu, self.pw.at.0, self.pw.at.1);
    }

    pub fn on_pw_menu(&mut self, what: &str) {
        match what.strip_prefix("fill:").and_then(|n| n.parse().ok()) {
            Some(id) => self.fill(id),
            None if what == "manage" => self.open_internal("passwords"),
            None if what == "lock" => self.lock_passwords(),
            None => {}
        }
    }

    fn fill(&mut self, id: u64) {
        self.vault_used();
        let Some(t) = self.active_tab() else { return };
        let (tab, proxied) = (t.id, self.proxied(t));
        let Some(e) = self.pw.vault.get(id).filter(|_| !proxied) else { return };
        // The login's own site goes with it, and the script on the other end checks that first.
        // Where we think the tab is doesn't come into it.
        let args = [e.site.as_str(), e.user.as_str(), e.pass.as_str()];
        let proxy = self.proxy.clone();
        let done = move |r: String| {
            let _ = proxy.send_event(UserEvent::Filled { tab, result: r });
        };
        self.with_active_webview(|wv| {
            #[cfg(target_os = "linux")]
            crate::lin::fill(wv, args, done);
            #[cfg(windows)]
            crate::win::fill(wv, args, done);
        });
    }

    pub fn on_filled(&mut self, tab: u64, result: &str) {
        if self.active_tab().map(|t| t.id) != Some(tab) {
            return;
        }
        self.pw_note(match result {
            "ok" | "name" => {
                self.with_active_webview(|w| {
                    let _ = w.focus();
                });
                return;
            }
            "none" => "There's no sign-in form here that Jumpbox can see.",
            "new" => "This form asks for a new password, so nothing was filled.",
            "insecure" => "Not filled: this form would send your password without encryption.",
            "moved" => "Not filled: the page isn't the site this login is for.",
            _ => "Couldn't fill this form.",
        });
    }

    // ------------------------------------------------------------ the Passwords page

    fn passwords_state(&self, message: Message) -> Value {
        let v = &self.pw.vault;
        let state = match v.broken {
            Some(Fail::TooNew) => "new",
            Some(_) => "damaged",
            None if v.is_open() => "open",
            None if !v.exists() => "none",
            None if v.has_master() => "locked",
            None => "closed",
        };
        let list: Vec<Value> = v.entries().iter().map(|e| json!({"id": e.id, "site": e.site, "user": e.user, "updated": e.updated})).collect();
        json!({
            "state": state,
            "message": message.map(|m| m.unwrap_or_else(|e| e)),
            "failed": matches!(message, Some(Err(_))),
            "master": v.has_master(),
            "recovered": v.recovered,
            "list": list,
            "never": v.never(),
            "offer": self.settings().save_passwords,
            "windows": cfg!(windows),
            "theme": self.effective_theme(),
            "accent": self.settings().accent,
        })
    }

    fn push_passwords(&self, message: Message) {
        for t in &self.tabs {
            if pages::page_of(&t.url).as_deref() == Some("passwords") {
                self.tell_passwords(t.id, "onData", &self.passwords_state(message));
            }
        }
    }

    /// Like `reply_to_tab`, but the script looks where it is first, in a way no page can fake: the
    /// tab may have moved on to a website since the question was asked.
    fn tell_passwords(&self, tab: u64, func: &str, data: &Value) {
        if let Some(wv) = self.tab_idx(tab).and_then(|i| self.tabs[i].webview.as_ref()) {
            let _ = wv.evaluate_script(&format!("location.protocol+'//'+location.host==={}&&window.jumpbox&&jumpbox.{func}({data})", json!(pages::url("passwords").trim_end_matches('/'))));
        }
    }

    /// Only called for messages from the Passwords page itself.
    pub fn on_passwords_page(&mut self, tab: u64, m: &Value) {
        self.vault_used();
        match str_of(m, "cmd") {
            "pw_state" => {
                self.tell_passwords(tab, "onData", &self.passwords_state(None));
                self.open_quietly();
            }
            "pw_open" => self.with_vault(After::Nothing),
            "pw_unlock" => {
                let p = Zeroizing::new(str_of(m, "password").to_string());
                self.unlock_with(&p);
            }
            "pw_lock" => self.lock_passwords(),
            "pw_show" => {
                if let Some(e) = self.pw.vault.get(u64_of(m, "id")) {
                    self.tell_passwords(tab, "onPassword", &json!({"id": e.id, "pass": e.pass}));
                }
            }
            "pw_copy" => {
                if let Some(e) = self.pw.vault.get(u64_of(m, "id")) {
                    let p = Zeroizing::new(e.pass.clone());
                    crate::copy_secret(&p);
                    self.pw.copied = Some(p);
                    self.pw_later(CLEAR_COPIED, UserEvent::ClearCopied);
                }
            }
            "pw_backup" => {
                let r = self.pw.vault.backup(str_of(m, "password")).and_then(|b| self.write_backup(&b));
                let text = r.map(|name| format!("Saved as {name} in your downloads folder. Without its password nobody can open it, and that includes you."));
                self.push_passwords(Some(text.as_deref().map_err(|e| e.words())));
            }
            "pw_restore" => {
                use base64::Engine as _;
                let file = base64::engine::general_purpose::STANDARD.decode(str_of(m, "file")).unwrap_or_default();
                self.with_vault(After::Restore(Zeroizing::new(file), Zeroizing::new(str_of(m, "password").to_string())));
            }
            "pw_start_over" if self.pw.vault.exists() && !self.pw.vault.is_open() => {
                let r = self.pw.vault.start_over();
                self.pw_result(r);
            }
            "pw_offer" => {
                self.store.settings.save_passwords = bool_of(m, "on");
                self.store.touch(storage::Part::Settings);
            }
            "pw_master" => {
                let old = self.pw.vault.system_key();
                let r = if self.pw.vault.has_master() && !self.pw.vault.is_password(str_of(m, "current")) {
                    Err(Fail::WrongPassword)
                } else {
                    self.pw.vault.protect_with_password(str_of(m, "password"))
                };
                if r.is_ok() {
                    self.forget_system_key(old);
                    self.pw_later(auto_lock_after(), UserEvent::AutoLock);
                }
                self.push_passwords(Some(r.map(|_| "Master password set.").map_err(|e| e.words())));
            }
            "pw_unmaster" => {
                if self.pw.vault.is_password(str_of(m, "current")) {
                    self.with_vault(After::Unmaster);
                } else {
                    self.push_passwords(Some(Err(Fail::WrongPassword.words())));
                }
            }
            "pw_save" | "pw_remove" | "pw_never_remove" => self.with_vault(After::Page(m.clone())),
            _ => {}
        }
    }

    fn page_change(&mut self, m: &Value) {
        let r = match str_of(m, "cmd") {
            "pw_save" => {
                let id = Some(u64_of(m, "id")).filter(|i| *i != 0);
                let site = str_of(m, "site").trim();
                let site = if site.contains("://") { site.to_string() } else { format!("https://{site}") };
                // An edit can leave the password as it was.
                let kept = id.and_then(|i| self.pw.vault.get(i)).map(|e| Zeroizing::new(e.pass.clone()));
                let pass = Zeroizing::new(str_of(m, "pass").to_string());
                let pass = if pass.is_empty() { kept.unwrap_or(pass) } else { pass };
                self.pw.vault.save(id, &site, str_of(m, "user").trim(), &pass, storage::now_secs())
            }
            "pw_remove" => self.pw.vault.remove(u64_of(m, "id")),
            _ => self.pw.vault.set_never(str_of(m, "site"), false),
        };
        self.pw_result(r);
    }

    fn write_backup(&self, b: &[u8]) -> Result<String, Fail> {
        use std::io::Write;
        let dir = self.store.download_dir();
        let _ = std::fs::create_dir_all(&dir);
        for n in 1..1000 {
            let name = if n == 1 { "jumpbox-passwords.backup".to_string() } else { format!("jumpbox-passwords-{n}.backup") };
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            match o.open(dir.join(&name)) {
                Ok(mut f) => return f.write_all(b).and_then(|_| f.sync_all()).map(|_| name).map_err(|_| Fail::Disk),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err(Fail::Disk),
            }
        }
        Err(Fail::Disk)
    }

    pub fn clear_copied(&mut self) {
        if let Some(p) = self.pw.copied.take() {
            crate::clear_if_copied(&p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_dress_up_as_something_else() {
        assert_eq!(tame("jo\u{202e}moc.knab\u{202c}\n\0\u{200b}@x"), "jomoc.knab@x");
        assert_eq!(tame(&"é".repeat(500)).chars().count(), 120);
    }

    #[test]
    fn the_login_script_is_ready_to_run() {
        assert!(!login_script().contains("__POST__"));
    }
}
