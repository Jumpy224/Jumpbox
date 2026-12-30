//! Just enough of X.509 to describe a certificate: who it's for, who issued it and when it's
//! valid. It checks nothing; the engine has already decided whether to trust it.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::recon::Cert;

/// Next (tag, contents, rest). None for anything malformed.
fn read(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, d) = d.split_first()?;
    let (&first, mut d) = d.split_first()?;
    let len = if first < 0x80 {
        first as usize
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || d.len() < n {
            return None;
        }
        let len = d[..n].iter().fold(0usize, |a, b| a << 8 | *b as usize);
        d = &d[n..];
        len
    };
    (d.len() >= len).then(|| (tag, &d[..len], &d[len..]))
}

fn items(mut d: &[u8]) -> Vec<(u8, &[u8])> {
    let mut out = Vec::new();
    while let Some((t, v, rest)) = read(d) {
        out.push((t, v));
        d = rest;
    }
    out
}

fn text(tag: u8, v: &[u8]) -> String {
    let s = if tag == 0x1e {
        String::from_utf16_lossy(&v.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(v).into_owned()
    };
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

fn name(d: &[u8]) -> String {
    let mut out = Vec::new();
    for (_, set) in items(d) {
        for (_, pair) in items(set) {
            let p = items(pair);
            let [(6, oid), (t, v), ..] = p[..] else { continue };
            let key = match oid {
                [0x55, 4, 3] => "CN",
                [0x55, 4, 6] => "C",
                [0x55, 4, 7] => "L",
                [0x55, 4, 8] => "ST",
                [0x55, 4, 10] => "O",
                [0x55, 4, 11] => "OU",
                _ => continue,
            };
            out.push(format!("{key}={}", text(t, v)));
        }
    }
    out.join(", ")
}

/// Days since 1970 (Howard Hinnant's algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// ("2026-12-30", seconds since 1970)
fn time(tag: u8, v: &[u8]) -> Option<(String, i64)> {
    let s = std::str::from_utf8(v).ok()?.strip_suffix('Z')?;
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, o) = match tag {
        0x17 => (n(0, 2).map(|y| if y < 50 { 2000 + y } else { 1900 + y })?, 2),
        0x18 => (n(0, 4)?, 4),
        _ => return None,
    };
    let (m, d) = (n(o, o + 2)?, n(o + 2, o + 4)?);
    let secs = n(o + 4, o + 6)? * 3600 + n(o + 6, o + 8)? * 60 + n(o + 8, o + 10)?;
    Some((format!("{y:04}-{m:02}-{d:02}"), days(y, m, d) * 86_400 + secs))
}

pub fn describe(der: &[u8], now: i64) -> Option<Cert> {
    let (_, cert, _) = read(der)?;
    let (_, tbs, _) = read(cert)?;
    let mut f = items(tbs);
    if f.first()?.0 == 0xa0 {
        f.remove(0); // version
    }
    // serial, algorithm, issuer, validity, subject, key, [extensions]
    let (issuer, validity, subject) = (f.get(2)?.1, items(f.get(3)?.1), f.get(4)?.1);
    let (from, _) = time(validity.first()?.0, validity.first()?.1)?;
    let (until, end) = time(validity.get(1)?.0, validity.get(1)?.1)?;
    let mut names = Vec::new();
    for (_, list) in f.iter().filter(|(t, _)| *t == 0xa3) {
        for (_, ext) in items(list).iter().flat_map(|(_, v)| items(v)) {
            let e = items(ext);
            if e.first() != Some(&(6, &[0x55, 0x1d, 0x11][..])) {
                continue;
            }
            for (t, v) in e.last().and_then(|(_, v)| read(v)).map(|(_, v, _)| items(v)).unwrap_or_default() {
                match (t, v) {
                    (0x82, v) => names.push(text(t, v)),
                    (0x87, &[a, b, c, d]) => names.push(format!("{a}.{b}.{c}.{d}")),
                    _ => {}
                }
            }
        }
    }
    names.truncate(50);
    Some(Cert { subject: name(subject), issuer: name(issuer), names, from, until, days_left: (end - now).div_euclid(86_400) })
}


#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine};

    // A throwaway self-signed certificate; its key was never kept.
    const CERT: &str = "MIIBjjCCATSgAwIBAgIBBzAKBggqhkjOPQQDAjA3MQswCQYDVQQGEwJHQjERMA8GA1UECgwIVGVzdCBPcmcxFTATBgNVBAMMDHNob3AuZXhhbXBsZTAeFw0yNjEyMDEwMDAwMDBaFw0yNzAxMDkxMjAwMDBaMDcxCzAJBgNVBAYTAkdCMREwDwYDVQQKDAhUZXN0IE9yZzEVMBMGA1UEAwwMc2hvcC5leGFtcGxlMFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEQJkiFLsXGOUux7xFfRzbVMNCYr09Vu+sHAOw6u5dtISdv9CebFRKh27j+DyIZ1ntc5MAA/ypTOJjg7/SLvEUCqMxMC8wLQYDVR0RBCYwJIIMc2hvcC5leGFtcGxlgg4qLnNob3AuZXhhbXBsZYcEwKgBBTAKBggqhkjOPQQDAgNIADBFAiArf07cUTC/Nb2EYXGluN7QFIwvz9R0u1OV07KSlrHNYAIhAJB9N8MLVeBPvM8LZV1MTCXmfrQ7QcBIZv3X4nsIplf7";

    #[test]
    fn reads_a_certificate() {
        let der = STANDARD.decode(CERT).unwrap();
        let c = describe(&der, days(2026, 12, 30) * 86_400).unwrap();
        assert_eq!(c.subject, "C=GB, O=Test Org, CN=shop.example");
        assert_eq!(c.issuer, c.subject);
        assert_eq!(c.names, ["shop.example", "*.shop.example", "192.168.1.5"]);
        assert_eq!((c.from.as_str(), c.until.as_str(), c.days_left), ("2026-12-01", "2027-01-09", 10));
    }

    #[test]
    fn survives_rubbish() {
        let der = STANDARD.decode(CERT).unwrap();
        for i in 0..der.len() {
            let _ = describe(&der[..i], 0);
            let mut d = der.clone();
            d[i] ^= 0xff;
            let _ = describe(&d, 0);
        }
        assert!(describe(b"", 0).is_none());
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2000, 3, 1), 11_017);
    }
}
