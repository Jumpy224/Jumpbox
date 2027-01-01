//! The bookmark file every browser can export and import: an old HTML format from Netscape.
//! Shared with Android.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt::Write;

const MAX: usize = 20_000;
/// Where bookmarks go that weren't in any folder. On the bookmarks bar they'd flood it.
const LOOSE: &str = "Other bookmarks";

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mark {
    pub title: String,
    pub url: String,
    /// "" = on the bookmarks bar.
    pub folder: String,
    /// Unix time, 0 if the file doesn't say.
    pub added: u64,
}

enum Piece<'a> {
    Text(&'a str),
    Tag(&'a str),
}

/// Tags and the text between them. A ">" inside quotes doesn't end a tag.
fn pieces(html: &str) -> impl Iterator<Item = Piece<'_>> {
    let mut rest = html;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(tag) = rest.strip_prefix('<') else {
            let (text, after) = rest.split_at(rest.find('<').unwrap_or(rest.len()));
            rest = after;
            return Some(Piece::Text(text));
        };
        let mut quote = None;
        if let Some(comment) = tag.strip_prefix("!--") {
            rest = comment.split_once("-->").map_or("", |(_, after)| after);
            return Some(Piece::Text(""));
        }
        let end = tag.bytes().position(|b| match (quote, b) {
            (Some(q), _) if q == b => {
                quote = None;
                false
            }
            (None, b'"' | b'\'') => {
                quote = Some(b);
                false
            }
            (None, b'>') => true,
            _ => false,
        });
        let end = end.unwrap_or(tag.len());
        rest = tag.get(end + 1..).unwrap_or("");
        Some(Piece::Tag(&tag[..end]))
    })
}

/// An attribute's value, whatever the case of its name.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let found = rest[..eq].trim_end().rsplit(|c: char| c.is_whitespace()).next().unwrap_or("");
        let value = rest[eq + 1..].trim_start();
        let (value, after) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q).unwrap_or((&value[1..], "")),
            _ => value.split_once(char::is_whitespace).unwrap_or((value, "")),
        };
        if found.eq_ignore_ascii_case(name) {
            return Some(plain(value));
        }
        rest = after;
    }
    None
}

/// Undo HTML's escapes.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let c = end.and_then(|e| match &rest[1..e] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            n => {
                let n = n.strip_prefix('#')?;
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16),
                    None => n.parse(),
                };
                char::from_u32(code.ok()?)
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// One line, no control characters, not endless.
fn tidy(s: &str, max: usize) -> String {
    let words = s.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().filter(|c| !c.is_control()).take(max).collect()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

/// Scripts, browser pages and the like aren't for us.
fn website(s: &str) -> Option<String> {
    let u = url::Url::parse(s).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host())?;
    let as_it_is = s.starts_with("http") && !s.contains(|c: char| c.is_whitespace() || c.is_control());
    Some(if as_it_is { s.to_string() } else { u.to_string() }).filter(|u| u.len() <= 4096)
}

/// The websites in a bookmark file, each address once, in order. None: it isn't a bookmark file.
pub fn read(html: &str) -> Option<Vec<Mark>> {
    let start: String = html.chars().take(1000).collect::<String>().to_ascii_lowercase();
    if !start.contains("netscape-bookmark-file") {
        return None;
    }
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    // Where we are. None: a level that isn't a folder of its own (the bookmarks bar and the top).
    let mut path: Vec<Option<String>> = Vec::new();
    let (mut bar, mut loose) = (None, true);
    let mut next: Option<(String, bool)> = None;
    let mut heading: Option<(String, bool)> = None;
    let mut link: Option<Mark> = None;
    for piece in pieces(html) {
        let tag = match piece {
            Piece::Text(t) => {
                if let Some(l) = &mut link {
                    l.title += t;
                } else if let Some(h) = &mut heading {
                    h.0 += t;
                }
                continue;
            }
            Piece::Tag(t) => t,
        };
        let name = tag.split(|c: char| c.is_whitespace()).next().unwrap_or("").to_ascii_lowercase();
        match name.as_str() {
            "h3" => heading = Some((String::new(), attribute(tag, "personal_toolbar_folder").is_some_and(|v| v.eq_ignore_ascii_case("true")))),
            "/h3" => next = heading.take().map(|(n, b)| (tidy(&plain(&n), 80), b)),
            "dl" => match next.take() {
                Some((_, true)) => {
                    path.push(None);
                    bar = Some(path.len());
                }
                Some((n, false)) => path.push(Some(n)),
                None => path.push(None),
            },
            "/dl" => {
                if bar == Some(path.len()) {
                    bar = None;
                }
                path.pop();
            }
            "a" => {
                let url = attribute(tag, "href").and_then(|h| website(h.trim())).unwrap_or_default();
                let added = attribute(tag, "add_date").and_then(|d| d.parse().ok()).unwrap_or(0);
                link = Some(Mark { title: String::new(), url, folder: String::new(), added });
            }
            "/a" => {
                let Some(mut l) = link.take() else { continue };
                if l.url.is_empty() || out.len() >= MAX || !seen.insert(l.url.clone()) {
                    continue;
                }
                l.title = tidy(&plain(&l.title), 300);
                if l.title.is_empty() {
                    l.title = l.url.clone();
                }
                let folders: Vec<&str> = path.iter().flatten().map(String::as_str).filter(|f| !f.is_empty()).collect();
                l.folder = if folders.is_empty() && bar.is_none() { LOOSE.into() } else { folders.join(" / ") };
                loose &= folders.is_empty() && bar.is_none();
                out.push(l);
            }
            _ => {}
        }
    }
    // A list without any folders is probably from somewhere that has none.
    if loose && out.len() <= 30 {
        out.iter_mut().for_each(|m| m.folder.clear());
    }
    Some(out)
}

/// A file that Jumpbox and other browsers can read.
pub fn write(marks: &[Mark]) -> String {
    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    let mut folders: Vec<&str> = vec![""];
    for m in marks {
        if !folders.contains(&m.folder.as_str()) {
            folders.push(&m.folder);
        }
    }
    for f in folders {
        let (flag, name) = if f.is_empty() { (" PERSONAL_TOOLBAR_FOLDER=\"true\"", "Bookmarks bar") } else { ("", f) };
        let _ = writeln!(out, "    <DT><H3{flag}>{}</H3>\n    <DL><p>", escape(name));
        for m in marks.iter().filter(|m| m.folder == f) {
            let _ = writeln!(out, "        <DT><A HREF=\"{}\" ADD_DATE=\"{}\">{}</A>", escape(&m.url), m.added, escape(&m.title));
        }
        out += "    </DL><p>\n";
    }
    out + "</DL><p>\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHROME: &str = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
<!-- This is an automatically generated file.
     It will be read and overwritten.
     DO NOT EDIT! -->
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 ADD_DATE="1700000000" LAST_MODIFIED="1700000001" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="https://a.example/?x=1&amp;y=2" ADD_DATE="1700000002" ICON="data:image/png;base64,iVBORw0KGgo=">Tom &amp; Jerry &lt;b&gt; &#39;q&#39;</A>
        <DT><H3 ADD_DATE="1700000000">Work</H3>
        <DL><p>
            <DT><A HREF="https://work.example/">Work</A>
            <DT><H3>Ops / on call</H3>
            <DL><p>
                <DT><A HREF="http://192.168.1.10:8006/">Proxmox</A>
            </DL><p>
        </DL><p>
        <DT><A HREF="javascript:alert('x > y')">Bookmarklet</A>
        <DT><A HREF="https://after.example/">After</A>
    </DL><p>
    <DT><A HREF="https://other.example/">Other</A>
    <DT><A HREF="https://a.example/?x=1&amp;y=2">Again</A>
</DL><p>
"#;
    // Firefox: a folder's description, separators, no closing tags for <DT>, a menu at the top.
    const FIREFOX: &str = "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Bookmarks</TITLE>\n<H1>Bookmarks Menu</H1>\n\n<DL><p>\n    <DT><H3 ADD_DATE=\"1\">Mozilla Firefox</H3>\n    <DL><p>\n        <DT><A HREF=\"https://support.mozilla.org/\" ICON_URI=\"fake-favicon-uri:x\">Get Help</A>\n    </DL><p>\n    <HR>    <DT><A HREF=\"place:sort=8&maxResults=10\">Most Visited</A>\n    <DT><H3 ADD_DATE=\"1\" PERSONAL_TOOLBAR_FOLDER=\"true\">Bookmarks Toolbar</H3>\n    <DD>Add bookmarks to this folder\n    <DL><p>\n        <DT><A HREF=\"https://bar.example/\" TAGS=\"one,two\">Bår 日本</A>\n    </DL><p>\n    <DT><H3 UNFILED_BOOKMARKS_FOLDER=\"true\">Other Bookmarks</H3>\n    <DL><p>\n        <DT><A HREF=\"https://loose.example/\"></A>\n    </DL><p>\n</DL>\n";

    fn short(html: &str) -> Vec<(String, String, String)> {
        read(html).unwrap().into_iter().map(|m| (m.folder, m.title, m.url)).collect()
    }

    fn of(x: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        x.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect()
    }

    #[test]
    fn chrome() {
        assert_eq!(
            short(CHROME),
            of(&[
                ("", "Tom & Jerry <b> 'q'", "https://a.example/?x=1&y=2"),
                ("Work", "Work", "https://work.example/"),
                ("Work / Ops / on call", "Proxmox", "http://192.168.1.10:8006/"),
                ("", "After", "https://after.example/"),
                ("Other bookmarks", "Other", "https://other.example/"),
            ])
        );
        assert_eq!(read(CHROME).unwrap()[0].added, 1700000002);
    }

    #[test]
    fn firefox() {
        assert_eq!(
            short(FIREFOX),
            of(&[
                ("Mozilla Firefox", "Get Help", "https://support.mozilla.org/"),
                ("", "Bår 日本", "https://bar.example/"),
                ("Other Bookmarks", "https://loose.example/", "https://loose.example/"),
            ])
        );
    }

    #[test]
    fn what_goes_out_comes_back() {
        let marks = read(CHROME).unwrap();
        let mut again = read(&write(&marks)).unwrap();
        // Folders come out one after the other, so only the order can differ.
        again.sort_by_key(|m| marks.iter().position(|o| o.url == m.url));
        assert_eq!(again, marks);
        assert_eq!(read(&write(&[])), Some(Vec::new()));
        // Nothing in a name can turn into part of the file.
        let odd = [Mark { title: "</A><A HREF=\"https://evil.example/\">x & &amp; \"'".into(), url: "https://a.example/\"><b>'&lt;".into(), folder: "</H3><DL>".into(), added: 5 }];
        assert_eq!(read(&write(&odd)).unwrap(), odd);
    }

    #[test]
    fn only_websites() {
        assert_eq!(website("HTTPS://A.example/x"), Some("https://a.example/x".into()));
        assert_eq!(website("https://a.example/caf\u{e9}"), Some("https://a.example/caf\u{e9}".into()));
        assert_eq!(website("https://a.example/\nx"), Some("https://a.example/x".into()));
        for bad in ["", "chrome://settings", "file:///etc/passwd", "javascript:alert(1)", "https://", "about:blank", "a.example", "jumpbox://settings"] {
            assert_eq!(website(bad), None, "{bad}");
        }
        assert_eq!(website(&format!("https://a.example/{}", "x".repeat(5000))), None);
    }

    #[test]
    fn a_short_list_without_folders_goes_on_the_bar() {
        let list = "<!doctype netscape-bookmark-file-1><!-- don't > stop --><dl><dt><a href='https://a.example/'>A</a><dt><a href=https://b.example/ add_date=7>B</a></dl>";
        assert_eq!(short(list), of(&[("", "A", "https://a.example/"), ("", "B", "https://b.example/")]));
        assert_eq!(read(list).unwrap()[1].added, 7);
    }

    #[test]
    fn nonsense_does_no_harm() {
        assert_eq!(read(""), None);
        assert_eq!(read("<html><body><a href=\"https://a.example/\">a page</a>"), None);
        assert_eq!(read("{\"encrypted\": false}"), None);
        let doctype = "<!DOCTYPE NETSCAPE-Bookmark-file-1>";
        for tail in ["", "<", "<a", "<a href", "<a href=", "<a href=\"", "</dl></dl></a></h3>", "<a href='https://é", "&", "<A HREF=\"https://a.example/\">&#x110000;&#xD800;&;&#;&amp", "<h3>a<dl><a href=x>"] {
            assert!(read(&format!("{doctype}{tail}")).unwrap().is_empty(), "{tail}");
        }
        // Every way of cutting a real file short.
        for (i, _) in FIREFOX.char_indices() {
            let _ = read(&FIREFOX[..i]);
        }
        let many: String = (0..MAX + 50).map(|i| format!("<dt><a href=\"https://a.example/{i}\">{i}</a>")).collect();
        assert_eq!(read(&format!("{doctype}<dl>{many}")).unwrap().len(), MAX);
        let deep = "<h3>x</h3><dl>".repeat(5000) + "<a href=\"https://a.example/\">a</a>";
        assert_eq!(read(&format!("{doctype}{deep}")).unwrap().len(), 1);
    }
}
