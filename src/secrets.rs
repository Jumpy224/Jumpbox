//! Keeping passwords out of the places where they'd be shown or kept without anyone meaning to:
//! the request log, history and the saved session.

use std::borrow::Cow;

const HIDDEN: &str = "(hidden)";

/// The name of a form field that holds a password, going by how sites name them.
fn is_password(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["passw", "passphrase", "passcode", "pwd"].iter().any(|w| n.contains(w))
        || n.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.ends_with("pass") && !["bypass", "compass", "trespass"].contains(&w))
}

/// Also other things that let someone in or pay for something. Tokens that only guard a form
/// (csrf and the like) stay visible: they're worth seeing and worthless afterwards.
fn is_secret(name: &str) -> bool {
    let n = name.to_ascii_lowercase().replace(['-', '_'], "");
    is_password(name)
        || ["secret", "accesstoken", "refreshtoken", "idtoken", "apikey", "privatekey", "cardnumber", "cvv", "cvc"].iter().any(|w| n.contains(w))
        || name.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| ["otp", "totp", "pin"].contains(&w))
}

/// `a=1&password=x` with the values of some fields replaced.
fn pairs(s: &str, with: &str, hide: impl Fn(&str) -> bool) -> String {
    let one = |p: &str| match p.split_once('=') {
        Some((n, v)) if !v.is_empty() && hide(n) => format!("{n}={with}"),
        _ => p.to_string(),
    };
    s.split('&').map(one).collect::<Vec<_>>().join("&")
}

fn in_url(url: &str, with: &str, hide: impl Fn(&str) -> bool + Copy) -> String {
    let (rest, hash) = url.split_once('#').map_or((url, None), |(r, h)| (r, Some(h)));
    let mut out = match rest.split_once('?') {
        Some((path, q)) => format!("{path}?{}", pairs(q, with, hide)),
        None => rest.to_string(),
    };
    if let Some(h) = hash {
        out = out + "#" + &pairs(h, with, hide);
    }
    // user:password@host
    if let Some((scheme, after)) = out.split_once("://") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        if let Some(at) = after[..end].rfind('@') {
            if let Some(colon) = after[..at].find(':') {
                out = format!("{scheme}://{}:{with}{}", &after[..colon], &after[at..]);
            }
        }
    }
    out
}

/// An address as it's kept in history and the saved session.
pub fn without_passwords(url: &str) -> Cow<'_, str> {
    // Nearly every address goes straight through.
    let worth_a_look = url.contains('=') || url.contains('@');
    if worth_a_look && url.starts_with("http") {
        Cow::Owned(in_url(url, "", is_password))
    } else {
        Cow::Borrowed(url)
    }
}

pub fn hide_in_url(url: &str, known: &[&str]) -> String {
    hide_known(in_url(url, HIDDEN, is_secret), known)
}

/// What was sent with a request, whatever it's written in. `known`: saved passwords, hidden
/// wherever they turn up.
pub fn hide_in_body(body: &str, known: &[&str]) -> String {
    let start = body.trim_start();
    let out = if start.starts_with(['{', '[']) {
        json(body)
    } else if start.starts_with("--") && body.contains("name=\"") {
        multipart(body)
    } else if body.contains('=') {
        pairs(body, HIDDEN, is_secret)
    } else {
        body.to_string()
    };
    hide_known(out, known)
}

/// Works on the text itself, so what's shown is otherwise exactly what was sent, even when it's
/// been cut short.
fn json(s: &str) -> String {
    let b = s.as_bytes();
    let text = |mut i: usize| {
        // From an opening quote to just past the closing one.
        i += 1;
        while i < b.len() && b[i] != b'"' {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        (i + 1).min(b.len())
    };
    let space = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        i
    };
    let (mut out, mut kept, mut i) = (String::with_capacity(s.len()), 0, 0);
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        let end = text(i);
        let colon = space(end);
        if b.get(colon) != Some(&b':') {
            i = end;
            continue;
        }
        let name = s.get(i + 1..end.saturating_sub(1)).unwrap_or("");
        let from = space(colon + 1);
        i = from;
        if !is_secret(name) {
            continue;
        }
        let to = match b.get(from) {
            Some(b'"') => text(from),
            Some(b'{' | b'[' | b'n' | b't' | b'f') | None => continue,
            Some(_) => (from..b.len()).find(|&j| b",}] \r\n\t".contains(&b[j])).unwrap_or(b.len()),
        };
        // An escape at the very end can run past a character's start.
        let to = (to..=b.len()).find(|&j| s.is_char_boundary(j)).unwrap_or(b.len());
        out += &s[kept..from];
        out += &format!("\"{HIDDEN}\"");
        (kept, i) = (to, to);
    }
    out + &s[kept..]
}

fn multipart(s: &str) -> String {
    let mark = s.trim_start().lines().next().unwrap_or("--").trim_end();
    let part = |p: &str| {
        let gap = p.find("\r\n\r\n").map(|i| i + 4).or_else(|| p.find("\n\n").map(|i| i + 2));
        let name = p.split_once("name=\"").and_then(|(_, r)| r.split_once('"')).map_or("", |(n, _)| n);
        match gap {
            Some(g) if is_secret(name) && !p[g..].trim().is_empty() => format!("{}{HIDDEN}\r\n", &p[..g]),
            _ => p.to_string(),
        }
    };
    s.split(mark).map(part).collect::<Vec<_>>().join(mark)
}

fn hide_known(mut s: String, known: &[&str]) -> String {
    // Shorter ones would match by accident all over the place.
    for k in known.iter().filter(|k| k.chars().count() >= 6) {
        let form: String = url::form_urlencoded::byte_serialize(k.as_bytes()).collect();
        let text = serde_json::Value::from(*k).to_string();
        for way in [*k, &form, &form.replace('+', "%20"), &encode(k), text.trim_matches('"')] {
            if s.contains(way) {
                s = s.replace(way, HIDDEN);
            }
        }
    }
    s
}

/// JavaScript's encodeURIComponent.
fn encode(s: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b);
    s.bytes().map(|b| if plain(b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_names() {
        for n in ["password", "user_password", "login%5Bpassword%5D", "passwd", "pwd", "pass", "userPass", "new-pass", "Passwd", "passphrase"] {
            assert!(is_password(n), "{n}");
        }
        for n in ["passenger", "passport", "compass", "bypass", "user", "q", "spin", "opinion", "csrf_token"] {
            assert!(!is_secret(n), "{n}");
        }
        for n in ["otp", "client_secret", "clientSecret", "access_token", "cvv", "card-cvc", "x-api-key", "pin"] {
            assert!(is_secret(n) && !is_password(n), "{n}");
        }
    }

    #[test]
    fn addresses() {
        assert_eq!(without_passwords("https://a.example/?user=jo&password=hunter2&x=1#pass=y"), "https://a.example/?user=jo&password=&x=1#pass=");
        assert_eq!(without_passwords("https://jo:hunter2@a.example/x?y=@:"), "https://jo:@a.example/x?y=@:");
        for same in ["https://a.example/", "https://a.example/?q=password", "https://a.example/a@b:c?d=1", "https://jo@a.example/", "jumpbox://settings", "https://a.example/#/a=b?c"] {
            assert_eq!(without_passwords(same), same);
        }
        assert_eq!(hide_in_url("https://a.example/?otp=123456&q=1", &[]), "https://a.example/?otp=(hidden)&q=1");
    }

    #[test]
    fn bodies() {
        let b = |s: &str| hide_in_body(s, &[]);
        assert_eq!(b("user=jo&pass=a%26b&go=1"), "user=jo&pass=(hidden)&go=1");
        assert_eq!(b(r#"{"user":"jo","password" : "a\"b\\","n":[{"pin":1234,"otp":null}],"q":"password"}"#), r#"{"user":"jo","password" : "(hidden)","n":[{"pin":"(hidden)","otp":null}],"q":"password"}"#);
        assert_eq!(b(r#"{"password":"cut sho"#), r#"{"password":"(hidden)""#);
        assert_eq!(b(r#"{"password":"é\"#), r#"{"password":"(hidden)""#);
        assert_eq!(b(r#"{"credentials":{"password":"x"}}"#), r#"{"credentials":{"password":"(hidden)"}}"#);
        assert_eq!(b("--B\r\nContent-Disposition: form-data; name=\"pass\"\r\n\r\nx\r\ny\r\n--B\r\nContent-Disposition: form-data; name=\"user\"\r\n\r\njo\r\n--B--\r\n"),
            "--B\r\nContent-Disposition: form-data; name=\"pass\"\r\n\r\n(hidden)\r\n--B\r\nContent-Disposition: form-data; name=\"user\"\r\n\r\njo\r\n--B--\r\n");
        for same in ["", "plain", "{", "[1,2]", "a=1", "\"", "{\"", "{\"a\\", "--", "--B name=\"", "{\"password\":"] {
            assert_eq!(b(same), same);
        }
    }

    #[test]
    fn saved_passwords_are_hidden_however_they_are_written() {
        let p = "a b&\"é+/!";
        let form: String = url::form_urlencoded::byte_serialize(p.as_bytes()).collect();
        for s in [format!("x={form}"), format!("x={}", encode(p)), format!("{{\"x\":{}}}", serde_json::Value::from(p)), format!("raw {p} text"), format!("x={}", form.replace('+', "%20"))] {
            let h = hide_in_body(&s, &[p]);
            assert!(h.contains(HIDDEN) && !h.contains("b%26") && !h.contains("b&"), "{s} -> {h}");
        }
        assert_eq!(hide_in_body("x=abc", &["abc"]), "x=abc");
    }

    #[test]
    fn nonsense_does_not_crash() {
        let bits = ["{", "}", "\"", "\\", "password", ":", "é", "=", "&", "--", "name=\"", "\r\n\r\n", "[", ",", "1", "@", "://", "http", "#", "?"];
        let mut n = 7u64;
        for _ in 0..20_000 {
            let s: String = (0..12).map(|_| { n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); bits[(n >> 33) as usize % bits.len()] }).collect();
            hide_in_body(&s, &["passwo"]);
            hide_in_url(&s, &[]);
            without_passwords(&s);
        }
    }
}
