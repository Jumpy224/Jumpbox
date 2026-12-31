//! Ad / tracker blocking built on Brave's `adblock` engine (the same engine Brave ships).
//!
//! * Network blocking: every sub-request is checked against EasyList-style filter lists
//!   (wired up per platform: WebView2's WebResourceRequested event on Windows, WebKit's
//!   compiled content blocker on Linux, see netfilter.rs).
//! * Cosmetic filtering: per-site element hiding plus generic class/id hiding rules,
//!   injected as CSS.
//! * Lists are downloaded in a background thread, cached on disk, compiled once and the
//!   compiled engine is cached too, so startup only costs a deserialize.

use crate::storage::FilterList;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use adblock::Engine;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Small baseline so blocking works before any list has ever been downloaded.
const BUILTIN_RULES: &str = r#"
||doubleclick.net^
||googlesyndication.com^
||googleadservices.com^
||adservice.google.com^
||google-analytics.com^
||pagead2.googlesyndication.com^
||adnxs.com^
||taboola.com^
||outbrain.com^
||criteo.com^
||criteo.net^
||amazon-adsystem.com^
||scorecardresearch.com^
||pubmatic.com^
||rubiconproject.com^
||openx.net^
||adsrvr.org^
||moatads.com^
||quantserve.com^
||advertising.com^
||popads.net^
||propellerads.com^
||adform.net^
||casalemedia.com^
||smartadserver.com^
||yieldmo.com^
||hotjar.com^
||mgid.com^
||revcontent.com^
||zedo.com^
||exoclick.com^
||facebook.com/tr^
"#;

pub struct Shield {
    engine: Engine,
    pub enabled: bool,
    pub cosmetic: bool,
    allowlist: Vec<String>,
    /// Blocked requests per tab since its last top-level navigation.
    pub per_tab: HashMap<u64, u32>,
    /// Requests blocked since startup (added to the persisted total by the app).
    pub unsaved_blocked: u64,
    /// Cosmetic exceptions for the page currently shown in each tab.
    exceptions: HashMap<u64, HashSet<String>>,
    /// Pending top-level navigation per tab (lets the request hook tell a page load
    /// apart from an iframe load).
    pub pending_nav: HashMap<u64, String>,
    /// Tabs going through the testing proxy: nothing is blocked or hidden there.
    bypass: HashSet<u64>,
    /// HTTPS-only is on (read by the load-failure handler).
    pub https_only: bool,
    /// Windows, HTTPS-only: hosts the user opened without encryption anyway.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub http_allowed: Vec<String>,
    /// Windows, HTTPS-only: the http address each tab is trying over https.
    pub upgrading: HashMap<u64, Upgrading>,
    pub status: String,
    pub rule_count: usize,
    pub updating: bool,
}

/// See isolate.rs.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Upgrading {
    pub http: String,
    pub https: String,
    pub tries: u32,
    /// The engine's number for the attempt over https, once it has started.
    pub nav: Option<u64>,
}

impl Shield {
    pub fn new(enabled: bool, cosmetic: bool, allowlist: Vec<String>) -> Self {
        let mut set = FilterSet::new(false);
        set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        Self {
            engine: Engine::new_with_filter_set(set),
            enabled,
            cosmetic,
            allowlist,
            per_tab: HashMap::new(),
            unsaved_blocked: 0,
            exceptions: HashMap::new(),
            pending_nav: HashMap::new(),
            bypass: HashSet::new(),
            https_only: false,
            http_allowed: Vec::new(),
            upgrading: HashMap::new(),
            status: "Using built-in rules (filter lists not loaded yet)".into(),
            rule_count: BUILTIN_RULES.lines().filter(|l| !l.trim().is_empty()).count(),
            updating: false,
        }
    }

    /// Load the previously compiled engine from disk. Fast (no list parsing).
    pub fn load_cached(&mut self, dir: &Path) -> bool {
        let Ok(bytes) = fs::read(dir.join("engine.dat")) else {
            return false;
        };
        let meta = fs::read_to_string(dir.join("engine.meta")).unwrap_or_default();
        if self.install(&bytes) {
            let mut parts = meta.splitn(2, '\n');
            self.rule_count = parts.next().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
            self.status = parts.next().unwrap_or("Loaded cached filter lists").trim().to_string();
            true
        } else {
            false
        }
    }

    pub fn install(&mut self, bytes: &[u8]) -> bool {
        let mut engine = Engine::default();
        if engine.deserialize(bytes).is_ok() {
            self.engine = engine;
            true
        } else {
            false
        }
    }

    pub fn set_allowlist(&mut self, list: Vec<String>) {
        self.allowlist = list;
    }

    pub fn is_allowlisted(&self, page_url: &str) -> bool {
        let Some(host) = host_of(page_url) else {
            return false;
        };
        self.allowlist
            .iter()
            .any(|a| host == *a || host.ends_with(&format!(".{a}")))
    }

    pub fn set_bypass(&mut self, tab: u64, on: bool) {
        if on {
            self.bypass.insert(tab);
        } else {
            self.bypass.remove(&tab);
        }
    }

    #[cfg(windows)]
    pub fn bypassed(&self, tab: u64) -> bool {
        self.bypass.contains(&tab)
    }

    /// Windows: does this tab need every request shown to us?
    #[cfg(windows)]
    pub fn wants_requests(&self, tab: u64) -> bool {
        self.https_only || (self.enabled && !self.bypass.contains(&tab))
    }

    /// Linux: should this page have the network filter attached?
    #[cfg(target_os = "linux")]
    pub fn wants_filter(&self, tab: u64, page_url: &str) -> bool {
        self.enabled && !self.bypass.contains(&tab) && !self.is_allowlisted(page_url)
    }

    /// Should this network request be blocked?
    pub fn check(&self, url: &str, source_url: &str, request_type: &str) -> bool {
        if !self.enabled || !(url.starts_with("http") || url.starts_with("ws")) {
            return false;
        }
        if self.is_allowlisted(source_url) {
            return false;
        }
        let source = if source_url.starts_with("http") { source_url } else { url };
        match Request::new(url, source, request_type, "GET") {
            Ok(req) => self.engine.check_network_request(&req).should_block(),
            Err(_) => false,
        }
    }

    pub fn record_block(&mut self, tab: u64) {
        *self.per_tab.entry(tab).or_insert(0) += 1;
        self.unsaved_blocked += 1;
    }

    pub fn reset_tab(&mut self, tab: u64) {
        self.per_tab.insert(tab, 0);
    }

    pub fn forget_tab(&mut self, tab: u64) {
        self.per_tab.remove(&tab);
        self.exceptions.remove(&tab);
        self.pending_nav.remove(&tab);
        self.bypass.remove(&tab);
        self.upgrading.remove(&tab);
    }

    pub fn blocked_in(&self, tab: u64) -> u32 {
        self.per_tab.get(&tab).copied().unwrap_or(0)
    }

    fn cosmetic_active(&self, page_url: &str) -> bool {
        self.enabled && self.cosmetic && page_url.starts_with("http") && !self.is_allowlisted(page_url)
    }

    /// Site-specific hiding CSS for a page that just started loading.
    pub fn page_css(&mut self, tab: u64, page_url: &str) -> Option<String> {
        if !self.cosmetic_active(page_url) || self.bypass.contains(&tab) {
            self.exceptions.remove(&tab);
            return None;
        }
        let res = self.engine.url_cosmetic_resources(page_url);
        if res.generichide {
            // Site opted out of generic rules: mark with an impossible exception set marker.
            self.exceptions.insert(tab, HashSet::from(["\u{0}generichide".to_string()]));
        } else {
            self.exceptions.insert(tab, res.exceptions);
        }
        Some(selectors_to_css(res.hide_selectors.iter()))
    }

    /// Generic hiding CSS for classes / ids seen on the page.
    pub fn generic_css(&self, tab: u64, page_url: &str, classes: &[String], ids: &[String]) -> Option<String> {
        if !self.cosmetic_active(page_url) || self.bypass.contains(&tab) {
            return None;
        }
        let empty = HashSet::new();
        let exceptions = self.exceptions.get(&tab).unwrap_or(&empty);
        if exceptions.contains("\u{0}generichide") {
            return None;
        }
        let sels = self.engine.hidden_class_id_selectors(classes, ids, exceptions);
        if sels.is_empty() {
            None
        } else {
            Some(selectors_to_css(sels.iter()))
        }
    }
}

/// One rule per selector, so a single selector the engine can't parse doesn't
/// invalidate the rest.
fn selectors_to_css<'a>(sels: impl Iterator<Item = &'a String>) -> String {
    let mut css = String::new();
    for s in sels {
        if s.contains('{') || s.contains('}') {
            continue;
        }
        css.push_str(s);
        css.push_str("{display:none!important}\n");
    }
    css
}

pub fn host_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_lowercase()))
}

// ---------------------------------------------------------------- list updates

pub struct RefreshResult {
    pub engine: Vec<u8>,
    /// The same network rules in WebKit's content-blocker format, split to fit its size limit.
    #[cfg(target_os = "linux")]
    pub net_rules: Vec<String>,
    /// Which lists the rules came from (recorded once WebKit has compiled them).
    #[cfg(target_os = "linux")]
    pub signature: String,
    pub rule_count: usize,
    pub status: String,
}

fn cache_name(url: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    format!("list-{:016x}.txt", h.finish())
}

fn signature(lists: &[FilterList]) -> String {
    lists
        .iter()
        .filter(|l| l.enabled)
        .map(|l| l.url.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_fresh(path: &Path, max_age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age < max_age)
        .unwrap_or(false)
}

/// WebKit refuses a rule list with more than 150,000 entries.
#[cfg(target_os = "linux")]
const WEBKIT_MAX_RULES: usize = 150_000;

/// Convert filter-list text into WebKit content-blocker JSON (network rules only; element
/// hiding stays with `page_css` / `generic_css`). Exceptions only affect rules in the same
/// list, so every chunk carries all of them.
#[cfg(target_os = "linux")]
fn webkit_rules(texts: &[String], max: usize) -> Vec<String> {
    use adblock::content_blocking::CbType;
    use adblock::lists::RuleTypes;
    let mut set = FilterSet::new(true); // conversion needs the original rule text
    for t in texts {
        set.add_filter_list(t.clone(), ParseOptions { rule_types: RuleTypes::NetworkOnly, ..Default::default() });
    }
    let Ok((rules, _)) = set.into_content_blocking() else { return Vec::new() };
    let (allow, block): (Vec<_>, Vec<_>) =
        rules.into_iter().partition(|r| r.action.typ == CbType::IgnorePreviousRules);
    let room = max.saturating_sub(allow.len()).max(1);
    block
        .chunks(room)
        .filter_map(|c| serde_json::to_string(&c.iter().chain(&allow).collect::<Vec<_>>()).ok())
        .collect()
}

/// Remember which lists the compiled WebKit filter was built from.
#[cfg(target_os = "linux")]
pub fn mark_net_compiled(dir: &Path, signature: &str) {
    let _ = fs::write(dir.join("net.sig"), signature);
}

/// True when the compiled engine is missing, built from a different set of lists,
/// or any enabled list is older than `max_age`.
pub fn needs_refresh(lists: &[FilterList], dir: &Path, max_age: Duration) -> bool {
    if !dir.join("engine.dat").exists() {
        return true;
    }
    if fs::read_to_string(dir.join("engine.sig")).unwrap_or_default() != signature(lists) {
        return true;
    }
    // Upgrading from a version without network blocking, or an interrupted compile.
    #[cfg(target_os = "linux")]
    if fs::read_to_string(dir.join("net.sig")).ok().as_deref() != Some(signature(lists).as_str()) {
        return true;
    }
    lists
        .iter()
        .filter(|l| l.enabled)
        .any(|l| !is_fresh(&dir.join(cache_name(&l.url)), max_age))
}

fn download(url: &str) -> Result<String, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut resp = agent
        .get(url)
        .header("User-Agent", concat!("Jumpbox/", env!("CARGO_PKG_VERSION"), " (filter list updater)"))
        .call()
        .map_err(|e| e.to_string())?;
    resp.body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| e.to_string())
}

/// Download (if stale or `force`) and compile all enabled lists on a background thread.
pub fn spawn_refresh<F>(lists: Vec<FilterList>, dir: PathBuf, max_age: Duration, force: bool, done: F)
where
    F: FnOnce(RefreshResult) + Send + 'static,
{
    std::thread::spawn(move || {
        let _ = fs::create_dir_all(&dir);
        let mut set = FilterSet::new(false);
        set.add_filter_list(BUILTIN_RULES.to_string(), ParseOptions::default());
        #[cfg(target_os = "linux")]
        let mut texts = vec![BUILTIN_RULES.to_string()];
        let mut rules = 0usize;
        let mut loaded = 0usize;
        let mut failed: Vec<String> = Vec::new();

        for list in lists.iter().filter(|l| l.enabled) {
            let file = dir.join(cache_name(&list.url));
            let text = if !force && is_fresh(&file, max_age) {
                fs::read_to_string(&file).ok()
            } else {
                match download(&list.url) {
                    Ok(t) if t.len() > 64 => {
                        let _ = fs::write(&file, &t);
                        Some(t)
                    }
                    other => {
                        let reason = match other {
                            Err(e) => e,
                            Ok(_) => "empty response".into(),
                        };
                        failed.push(format!("{} ({reason})", list.name));
                        fs::read_to_string(&file).ok()
                    }
                }
            };
            if let Some(text) = text {
                rules += text
                    .lines()
                    .filter(|l| {
                        let l = l.trim();
                        !l.is_empty() && !l.starts_with('!') && !l.starts_with('[')
                    })
                    .count();
                #[cfg(target_os = "linux")]
                texts.push(text.clone());
                set.add_filter_list(text, ParseOptions::default());
                loaded += 1;
            }
        }

        let engine = Engine::new_with_filter_set(set);
        let bytes = engine.serialize();
        let when = format_local_time();
        let mut status = format!("{loaded} list(s) active, updated {when}");
        if !failed.is_empty() {
            for f in &failed {
                eprintln!("jumpbox: filter list download failed: {f}");
            }
            let names: Vec<&str> = failed.iter().map(|f| f.split(" (").next().unwrap_or(f)).collect();
            status.push_str(&format!(" — couldn't download {} (offline?): {}", failed.len(), names.join(", ")));
        }
        let _ = fs::write(dir.join("engine.dat"), &bytes);
        let _ = fs::write(dir.join("engine.meta"), format!("{rules}\n{status}"));
        let _ = fs::write(dir.join("engine.sig"), signature(&lists));
        done(RefreshResult {
            engine: bytes,
            #[cfg(target_os = "linux")]
            net_rules: webkit_rules(&texts, WEBKIT_MAX_RULES),
            #[cfg(target_os = "linux")]
            signature: signature(&lists),
            rule_count: rules,
            status,
        });
    });
}

/// "2026-11-20 21:04 UTC" — std has no local-timezone support, so be explicit.
pub fn format_local_time() -> String {
    let secs = crate::storage::now_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil-from-days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rem / 3600, (rem % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_known_ad_hosts_and_respects_allowlist() {
        let mut s = Shield::new(true, true, vec![]);
        let page = "https://news.example.com/article";
        assert!(s.check("https://securepubads.g.doubleclick.net/tag/js/gpt.js", page, "script"));
        assert!(s.check("https://www.google-analytics.com/analytics.js", page, "script"));
        assert!(!s.check("https://cdn.example.com/app.js", page, "script"));

        s.set_allowlist(vec!["example.com".into()]);
        assert!(s.is_allowlisted(page));
        assert!(!s.check("https://securepubads.g.doubleclick.net/tag/js/gpt.js", page, "script"));

        s.set_allowlist(vec![]);
        s.enabled = false;
        assert!(!s.check("https://securepubads.g.doubleclick.net/tag/js/gpt.js", page, "script"));
    }

    #[test]
    fn engine_roundtrips_through_cache() {
        let mut set = FilterSet::new(false);
        set.add_filter_list("||ads.example.net^\nexample.org##.banner-ad".to_string(), ParseOptions::default());
        let bytes = Engine::new_with_filter_set(set).serialize();
        let mut s = Shield::new(true, true, vec![]);
        assert!(s.install(&bytes));
        assert!(s.check("https://ads.example.net/x.js", "https://example.org/", "script"));
        let css = s.page_css(1, "https://example.org/").unwrap();
        assert!(css.contains(".banner-ad{display:none!important}"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn webkit_rules_split_and_keep_exceptions() {
        let text = "||a.example^\n||b.example^\n||c.example^\n@@||a.example/ok.js\nsite.example##.ad".to_string();
        let one = webkit_rules(&[text.clone()], 1000);
        assert_eq!(one.len(), 1);
        assert!(!one[0].contains("css-display-none"), "element hiding is handled elsewhere");
        let many = webkit_rules(&[text], 4);
        assert!(many.len() > 1);
        for chunk in &many {
            assert!(chunk.contains("ok") && chunk.contains("ignore-previous-rules"));
            assert!(serde_json::from_str::<Vec<serde_json::Value>>(chunk).unwrap().len() <= 4);
        }
    }

    #[test]
    fn counts_per_tab() {
        let mut s = Shield::new(true, true, vec![]);
        s.record_block(7);
        s.record_block(7);
        assert_eq!(s.blocked_in(7), 2);
        s.reset_tab(7);
        assert_eq!(s.blocked_in(7), 0);
        assert_eq!(s.unsaved_blocked, 2);
    }
}
