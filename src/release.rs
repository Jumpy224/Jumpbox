//! What counts as a genuine Jumpbox release. Shared by every platform's updater.
//!
//! Desktop and Android can be released separately, so each has its own file: `update-desktop.json`
//! and `update-android.json`. It names the version and the size and SHA-256 of each program, and a
//! `.minisig` next to it is a signature over it. Every release carries both, the one that didn't
//! change copied from the release before. (`update.json` is the same thing for 0.7.0 and older,
//! which expect one version for everything.) Jumpbox trusts only what the signature covers:
//!
//! 1. The signature must match the public key built into this copy (`assets/update.pub`).
//! 2. The version must be newer than this one, so an old signed release can't be replayed.
//! 3. The download must match the signed size and hash.

use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

pub const MAX_MANIFEST: u64 = 64 * 1024;
pub const MAX_PROGRAM: u64 = 200 * 1024 * 1024;

pub const REPO: &str = "https://github.com/Jumpy224/Jumpbox";
/// What this is called in the update files. (package.rs has another one, for the .deb.)
pub const PLATFORM: &str = if cfg!(windows) {
    "windows-x86_64"
} else if cfg!(target_os = "android") {
    "android"
} else {
    "linux-x86_64"
};

const MANIFEST: &str = if cfg!(target_os = "android") { "update-android.json" } else { "update-desktop.json" };

// Compile-time only, for testing the updater against a local server. There is deliberately no
// way to change where updates come from, or who signs them, in a program that's already built.
pub const TEST_SERVER: Option<&str> = option_env!("JUMPBOX_TEST_UPDATE_SERVER");
const TEST_KEY: Option<&str> = option_env!("JUMPBOX_TEST_UPDATE_KEY");

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    files: HashMap<String, File>,
    /// As they were downloaded, for package.rs to check again.
    #[serde(skip)]
    signed: (Vec<u8>, String),
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
struct File {
    name: String,
    size: u64,
    sha256: String,
}

pub fn public_key() -> Option<PublicKey> {
    let text = TEST_KEY.unwrap_or(include_str!("../assets/update.pub"));
    PublicKey::from_base64(text.lines().rev().find(|l| !l.trim().is_empty())?.trim()).ok()
}

/// "1.2.3" as numbers. Anything else is not a version we publish.
pub fn parse_version(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return None;
    }
    Some([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?])
}

/// Check the signature first, then read. Returns None if the release isn't newer than `current`.
pub fn read_manifest(json: &[u8], sig: &str, key: &PublicKey, current: &str, platform: &str) -> Result<Option<Manifest>, String> {
    let signature = Signature::decode(sig).map_err(|_| "the update's signature is unreadable")?;
    key.verify(json, &signature, false).map_err(|_| "the update isn't signed by the Jumpbox release key")?;
    let mut m: Manifest = serde_json::from_slice(json).map_err(|_| "the update information is unreadable")?;
    let new = parse_version(&m.version).ok_or("the update has an invalid version number")?;
    if parse_version(current).is_none_or(|cur| new <= cur) {
        return Ok(None);
    }
    let f = m.files.get(platform).ok_or("the update has no build for this system")?;
    let plain = !f.name.is_empty() && f.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if !plain || f.name.starts_with('.') || f.size == 0 || f.size > MAX_PROGRAM || f.sha256.len() != 64 {
        return Err("the update information is invalid".into());
    }
    m.signed = (json.to_vec(), sig.to_string());
    Ok(Some(m))
}

fn fetch(url: &str, limit: u64, timeout: Duration) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(TEST_SERVER.is_none())
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(timeout))
        .build()
        .into();
    let mut resp = agent.get(url).header("User-Agent", "Jumpbox updater").call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => "no release found".to_string(),
        e => format!("couldn't reach the update server ({e})"),
    })?;
    let mut out = Vec::new();
    // One byte over the limit is enough to know it's too big.
    resp.body_mut()
        .as_reader()
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("the download was interrupted ({e})"))?;
    if out.len() as u64 > limit {
        return Err("the download is larger than expected".into());
    }
    Ok(out)
}

/// Is there something newer than `current`?
pub fn check(current: &str, platform: &str) -> Result<Option<Manifest>, String> {
    let key = public_key().ok_or("updates aren't set up in this build")?;
    let base = TEST_SERVER.map_or(format!("{REPO}/releases/latest/download"), str::to_string);
    let t = Duration::from_secs(60);
    let json = fetch(&format!("{base}/{MANIFEST}"), MAX_MANIFEST, t)?;
    let sig = fetch(&format!("{base}/{MANIFEST}.minisig"), MAX_MANIFEST, t)?;
    read_manifest(&json, &String::from_utf8_lossy(&sig), &key, current, platform)
}

fn matches(data: &[u8], f: &File) -> bool {
    let hash: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    data.len() as u64 == f.size && hash.eq_ignore_ascii_case(&f.sha256)
}

impl Manifest {
    pub fn json(&self) -> &[u8] {
        &self.signed.0
    }
    pub fn sig(&self) -> &str {
        &self.signed.1
    }
    /// Is this the file that was signed for?
    pub fn matches(&self, data: &[u8], platform: &str) -> bool {
        self.files.get(platform).is_some_and(|f| matches(data, f))
    }
}

/// Fetch this platform's program. Nothing is returned unless it's the one that was signed for.
pub fn download(m: &Manifest, platform: &str) -> Result<Vec<u8>, String> {
    let f = m.files.get(platform).ok_or("the update has no build for this system")?;
    let base = TEST_SERVER.map_or(format!("{REPO}/releases/download/v{}", m.version), str::to_string);
    let data = fetch(&format!("{base}/{}", f.name), f.size, Duration::from_secs(1800))?;
    if !matches(&data, f) {
        return Err("the download doesn't match the signed release, so it wasn't installed".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made for these tests with `minisign`; the secret keys were thrown away.
    const KEY: &str = "RWTCzBf6aY+xXlnZTONSJaMZu0f/0IpH5SoPT63KxBiKVxjJOeqPwlFm";
    const JSON: &str = r#"{"version": "1.2.0", "files": {"linux-x86_64": {"name": "jumpbox-linux-x86_64", "size": 11, "sha256": "bed48b44066883c10714d14715a668ac482884f8aaf10d84bce58c6b88ffa8a9"}, "windows-x86_64": {"name": "jumpbox-windows-x86_64", "size": 11, "sha256": "bed48b44066883c10714d14715a668ac482884f8aaf10d84bce58c6b88ffa8a9"}}}"#;
    const SIG: &str = "untrusted comment: signature from minisign secret key\nRUTCzBf6aY+xXivHvwtkym01KysGj3OXYoX0AYfO4P3phSkCuedTsYYk1CuQgbilZErLvNsskItaTN0HPbf6PQFW86U/xF12Kw0=\ntrusted comment: test\n7YA49fXk7phyKsD86c8tR0/8vPw3IwxDWo+Ny/akPemaHvxXMJ+Q1dbntIKgRavfJXh1cK8L5TDD44RxcQOKDw==";
    const OTHER_SIG: &str = "untrusted comment: signature from minisign secret key\nRURZTDXNz1IaaM2cgwGCuTvto0NuKTxjAatB1seYn+WqoYIQzUJyrZB1lgATdP61eKW4+EFbOfk+rvpsXR22pvpJHsTRwAHiGQU=\ntrusted comment: test\naz+zOu9P2VHWt0q5ep+uu3f0CK823G2z8ALK2AnG9THr6jX6bChRedbkVXk1yysGAQq1L5qVxpJs8qu1YIsiAQ==";

    fn read(json: &str, sig: &str, current: &str) -> Result<Option<Manifest>, String> {
        read_manifest(json.as_bytes(), sig, &PublicKey::from_base64(KEY).unwrap(), current, PLATFORM)
    }

    #[test]
    fn accepts_a_signed_newer_release() {
        let m = read(JSON, SIG, "0.5.0").unwrap().unwrap();
        assert_eq!(m.version, "1.2.0");
        assert!(matches(b"new program", &m.files[PLATFORM]));
        assert!(!matches(b"new_program", &m.files[PLATFORM]));
        assert!(!matches(b"new program ", &m.files[PLATFORM]));
        assert!(m.matches(b"new program", PLATFORM) && !m.matches(b"new program", "toaster"));
        assert_eq!((m.json(), m.sig()), (JSON.as_bytes(), SIG));
    }

    #[test]
    fn refuses_tampering_and_other_keys() {
        assert!(read(&JSON.replace("1.2.0", "9.2.0"), SIG, "0.5.0").is_err());
        assert!(read(JSON, OTHER_SIG, "0.5.0").is_err());
        assert!(read(JSON, "", "0.5.0").is_err());
    }

    #[test]
    fn ignores_the_same_or_an_older_release() {
        assert_eq!(read(JSON, SIG, "1.2.0"), Ok(None));
        assert_eq!(read(JSON, SIG, "1.10.0"), Ok(None)); // numbers, not text
    }

    #[test]
    fn built_in_key_is_valid() {
        let text = include_str!("../assets/update.pub");
        assert!(PublicKey::from_base64(text.lines().nth(1).unwrap().trim()).is_ok());
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("0.10.3"), Some([0, 10, 3]));
        for bad in ["1.2", "1.2.3.4", "v1.2.3", "1.2.x", "1..3", "+1.2.3", "", "1.2.99999999999"] {
            assert_eq!(parse_version(bad), None, "{bad}");
        }
        assert!(parse_version(env!("CARGO_PKG_VERSION")).is_some());
    }
}
