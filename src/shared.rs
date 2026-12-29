//! What the desktop and Android versions share besides the ad blocker (shield.rs).

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct FilterList {
    pub name: String,
    pub url: String,
    pub enabled: bool,
}

pub fn default_filter_lists() -> Vec<FilterList> {
    let l = |name: &str, url: &str, enabled: bool| FilterList {
        name: name.into(),
        url: url.into(),
        enabled,
    };
    vec![
        l("EasyList", "https://easylist.to/easylist/easylist.txt", true),
        l("EasyPrivacy", "https://easylist.to/easylist/easyprivacy.txt", true),
        l(
            "Peter Lowe's Ad and tracking server list",
            "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
            true,
        ),
        l("uBlock filters", "https://ublockorigin.github.io/uAssets/filters/filters.txt", true),
        l("uBlock filters - Privacy", "https://ublockorigin.github.io/uAssets/filters/privacy.txt", true),
        l("Fanboy's Annoyance (popups, social widgets)", "https://easylist.to/easylist/fanboy-annoyance.txt", false),
        l("EasyList Cookie (cookie banners)", "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt", false),
    ]
}

pub fn search_url(engine: &str, custom: &str, query: &str) -> String {
    let template = match engine {
        "google" => "https://www.google.com/search?q=%s",
        "bing" => "https://www.bing.com/search?q=%s",
        "brave" => "https://search.brave.com/search?q=%s",
        "startpage" => "https://www.startpage.com/do/search?q=%s",
        "ecosia" => "https://www.ecosia.org/search?q=%s",
        "custom" if custom.contains("%s") => custom,
        _ => "https://duckduckgo.com/?q=%s",
    };
    template.replace("%s", &encode_query(query))
}

pub fn encode_query(q: &str) -> String {
    let mut out = String::with_capacity(q.len() * 3);
    for b in q.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn looks_like_host(s: &str) -> bool {
    if s.is_empty() || s.contains(char::is_whitespace) {
        return false;
    }
    let host = s.split(['/', '?', '#']).next().unwrap_or("");
    let host = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        _ => host,
    };
    if host == "localhost" || host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    match host.rsplit_once('.') {
        Some((name, tld)) => !name.is_empty() && tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()),
        None => false,
    }
}
