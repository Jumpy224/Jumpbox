//! What's new, for people: CHANGELOG.md with only the changes that matter on this system.
//! Shared with Android. tools/changelog.py checks the file and knows the same headings.

use crate::release::parse_version;
use serde::Serialize;

const TEXT: &str = include_str!("../CHANGELOG.md");

const OURS: &[&str] = if cfg!(windows) {
    &["Everyone", "Linux and Windows", "Windows"]
} else if cfg!(target_os = "android") {
    &["Everyone", "Android"]
} else {
    &["Everyone", "Linux and Windows", "Linux"]
};

#[derive(Serialize, Debug, PartialEq)]
pub struct Release {
    pub version: &'static str,
    pub date: &'static str,
    pub changes: Vec<&'static str>,
}

fn read(text: &'static str, ours: &[&str]) -> Vec<Release> {
    let mut out: Vec<Release> = Vec::new();
    let (mut released, mut wanted) = (false, false);
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("## ") {
            wanted = false;
            // "Next" has no number yet, and isn't out.
            let parts = title.trim_end_matches(')').split_once(" (").filter(|(v, _)| parse_version(v).is_some());
            released = parts.is_some();
            if let Some((version, date)) = parts {
                out.push(Release { version, date, changes: Vec::new() });
            }
        } else if let Some(heading) = line.strip_prefix("### ") {
            wanted = released && ours.contains(&heading);
        } else if let (Some(change), true, Some(r)) = (line.strip_prefix("- "), wanted, out.last_mut()) {
            r.changes.push(change);
        }
    }
    out.retain(|r| !r.changes.is_empty());
    out
}

/// Newest first. Versions with nothing for this system are left out.
pub fn releases() -> Vec<Release> {
    read(TEXT, OURS)
}

/// Is there anything to tell someone who last used `before`? ("" = from before we kept count.)
pub fn news_since(before: &str, now: &str) -> bool {
    let (old, new) = (parse_version(before), parse_version(now));
    releases().iter().any(|r| {
        let v = parse_version(r.version);
        v <= new && if old.is_some() { v > old } else { v == new }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# Title\n\n- not a change\n\n## Next\n\n### Everyone\n- not out yet\n\n## 0.10.0 (4 January 2027)\n\n### Everyone\n- both\n\n### Android\n- phone\n\n## 0.9.0 (3 January 2027)\n\n### Android\n- only phone\n";

    #[test]
    fn only_what_matters_here() {
        let desktop = read(SAMPLE, &["Everyone", "Linux"]);
        assert_eq!(desktop, [Release { version: "0.10.0", date: "4 January 2027", changes: vec!["both"] }]);
        let phone = read(SAMPLE, &["Everyone", "Android"]);
        assert_eq!(phone.iter().map(|r| (r.version, r.changes.len())).collect::<Vec<_>>(), [("0.10.0", 2), ("0.9.0", 1)]);
    }

    #[test]
    fn the_real_one_reads_well() {
        let all = releases();
        assert!(!all.is_empty());
        for r in &all {
            assert!(!r.date.is_empty());
            // Shown as plain text.
            assert!(r.changes.iter().all(|c| !c.contains(['`', '*', '[', '<'])), "{r:?}");
        }
        assert!(all.windows(2).all(|w| parse_version(w[0].version) > parse_version(w[1].version)));
    }

    #[test]
    fn news_is_what_came_out_since() {
        let newest = releases()[0].version;
        assert!(news_since("0.1.0", newest));
        assert!(news_since("", newest));
        assert!(!news_since(newest, newest));
        assert!(!news_since("99.0.0", "99.0.1"));
        assert!(!news_since("", "99.0.0"));
    }
}
