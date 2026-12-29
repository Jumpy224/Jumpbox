//! Updates from GitHub releases.
//!
//! Every release carries `update.json`, which names the version and the size and SHA-256 of
//! each platform's program, and `update.json.minisig`, a signature over it. Jumpbox trusts
//! only what that signature covers:
//!
//! 1. The signature must match the public key built into this copy (`assets/update.pub`).
//! 2. The version must be newer than this one, so an old signed release can't be replayed.
//! 3. The download must match the signed size and hash.
//!
//! Nothing is installed without a click. The new program replaces the old one on disk, the
//! old one is kept next to it, and the change takes effect at the next start.

use crate::storage::{now_secs, Part};
use crate::{App, UserEvent};
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Seconds between automatic checks.
const EVERY: u64 = 12 * 3600;
const MAX_MANIFEST: u64 = 64 * 1024;
const MAX_PROGRAM: u64 = 200 * 1024 * 1024;

const REPO: &str = "https://github.com/Jumpy224/Jumpbox";
const PLATFORM: &str = if cfg!(windows) { "windows-x86_64" } else { "linux-x86_64" };

// Compile-time only, for testing the updater against a local server. There is deliberately no
// way to change where updates come from, or who signs them, in a program that's already built.
const TEST_SERVER: Option<&str> = option_env!("JUMPBOX_TEST_UPDATE_SERVER");
const TEST_KEY: Option<&str> = option_env!("JUMPBOX_TEST_UPDATE_KEY");

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Manifest {
    pub version: String,
    files: HashMap<String, File>,
}

#[derive(Deserialize, Clone, Debug, PartialEq)]
struct File {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, Default)]
pub enum State {
    #[default]
    Idle,
    Checking,
    Current,
    Available(Manifest),
    Installing(Manifest),
    /// Installed; running from the next start.
    Ready(String),
    /// (what went wrong, the update to offer again)
    Failed(String, Option<Manifest>),
}

pub enum Event {
    /// `asked`: the user pressed the button, so tell them about failures too.
    Checked { result: Result<Option<Manifest>, String>, asked: bool },
    Installed { result: Result<(), String>, manifest: Manifest },
}

fn public_key() -> Option<PublicKey> {
    let text = TEST_KEY.unwrap_or(include_str!("../assets/update.pub"));
    PublicKey::from_base64(text.lines().rev().find(|l| !l.trim().is_empty())?.trim()).ok()
}

/// Is there a release key in this build?
pub fn supported() -> bool {
    public_key().is_some() && cfg!(target_arch = "x86_64")
}

/// "1.2.3" as numbers. Anything else is not a version we publish.
fn parse_version(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = v.split('.').collect();
    let ok = parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !ok {
        return None;
    }
    Some([parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?])
}

/// Check the signature first, then read. Returns None if the release isn't newer than `current`.
fn read_manifest(json: &[u8], sig: &str, key: &PublicKey, current: &str) -> Result<Option<Manifest>, String> {
    let sig = Signature::decode(sig).map_err(|_| "the update's signature is unreadable")?;
    key.verify(json, &sig, false).map_err(|_| "the update isn't signed by the Jumpbox release key")?;
    let m: Manifest = serde_json::from_slice(json).map_err(|_| "the update information is unreadable")?;
    let new = parse_version(&m.version).ok_or("the update has an invalid version number")?;
    if parse_version(current).is_none_or(|cur| new <= cur) {
        return Ok(None);
    }
    let f = m.files.get(PLATFORM).ok_or("the update has no build for this system")?;
    let plain = !f.name.is_empty() && f.name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    if !plain || f.name.starts_with('.') || f.size == 0 || f.size > MAX_PROGRAM || f.sha256.len() != 64 {
        return Err("the update information is invalid".into());
    }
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

fn check() -> Result<Option<Manifest>, String> {
    let key = public_key().ok_or("updates aren't set up in this build")?;
    let base = TEST_SERVER.map_or(format!("{REPO}/releases/latest/download"), str::to_string);
    let t = Duration::from_secs(60);
    let json = fetch(&format!("{base}/update.json"), MAX_MANIFEST, t)?;
    let sig = fetch(&format!("{base}/update.json.minisig"), MAX_MANIFEST, t)?;
    read_manifest(&json, &String::from_utf8_lossy(&sig), &key, crate::VERSION)
}

fn matches(data: &[u8], f: &File) -> bool {
    let hash: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    data.len() as u64 == f.size && hash.eq_ignore_ascii_case(&f.sha256)
}

fn install(m: &Manifest, program: &Path) -> Result<(), String> {
    let f = m.files.get(PLATFORM).ok_or("the update has no build for this system")?;
    let base = TEST_SERVER.map_or(format!("{REPO}/releases/download/v{}", m.version), str::to_string);
    let data = fetch(&format!("{base}/{}", f.name), f.size, Duration::from_secs(1800))?;
    if !matches(&data, f) {
        return Err("the download doesn't match the signed release, so it wasn't installed".into());
    }
    replace(program, &data).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => {
            "Jumpbox can't write to the folder it's installed in. Install the update by hand from the releases page.".into()
        }
        _ => format!("couldn't replace the program ({e})"),
    })
}

/// Where the replaced program is kept. On Linux `rollback.sh` looks for this name.
fn previous_path(program: &Path) -> PathBuf {
    if cfg!(windows) {
        let stem = program.file_stem().unwrap_or_default().to_string_lossy();
        program.with_file_name(format!("{stem}-previous.exe"))
    } else {
        let mut name = program.file_name().unwrap_or_default().to_os_string();
        name.push(".previous");
        program.with_file_name(name)
    }
}

/// Swap in the new program, keeping the old one. Either finishes or leaves the old one in place.
fn replace(program: &Path, data: &[u8]) -> std::io::Result<()> {
    let previous = previous_path(program);
    let mut name = program.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let new = program.with_file_name(name);
    let write = || -> std::io::Result<()> {
        let mut f = fs::File::create(&new)?;
        f.write_all(data)?;
        f.sync_all()?;
        fs::set_permissions(&new, fs::metadata(program)?.permissions())
    };
    let swap = || -> std::io::Result<()> {
        if cfg!(windows) {
            // A running program can't be overwritten, but it can be renamed.
            if previous.exists() {
                fs::remove_file(&previous)?;
            }
            fs::rename(program, &previous)?;
            fs::rename(&new, program).inspect_err(|_| {
                let _ = fs::rename(&previous, program);
            })
        } else {
            fs::copy(program, &previous)?;
            fs::rename(&new, program)
        }
    };
    let result = write().and_then(|_| swap());
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

impl App {
    fn update_event(&self, work: impl FnOnce() -> Event + Send + 'static) {
        let proxy = std::sync::Mutex::new(self.proxy.clone());
        std::thread::spawn(move || {
            let ev = work();
            if let Ok(p) = proxy.lock() {
                let _ = p.send_event(UserEvent::Update(ev));
            }
        });
    }

    /// Automatic check, if it's due.
    pub fn maybe_check_updates(&mut self) {
        let due = now_secs().saturating_sub(self.store.stats.last_update_check) >= EVERY;
        if due && self.settings().update_check && supported() {
            self.check_updates(false);
        }
    }

    pub fn check_updates(&mut self, asked: bool) {
        if matches!(self.update, State::Checking | State::Installing(_) | State::Ready(_)) {
            return;
        }
        self.store.stats.last_update_check = now_secs();
        self.store.touch(Part::Stats);
        self.set_update(State::Checking);
        self.update_event(move || Event::Checked { result: check(), asked });
    }

    /// The toolbar / settings button: install, or restart into what was installed.
    /// Returns true when the app should quit (it starts again by itself).
    pub fn update_action(&mut self) -> bool {
        match self.update.clone() {
            State::Available(m) | State::Failed(_, Some(m)) => {
                let program = self.program.clone();
                self.set_update(State::Installing(m.clone()));
                self.update_event(move || {
                    let result = program.ok_or("can't tell where Jumpbox is installed".to_string());
                    Event::Installed { result: result.and_then(|p| install(&m, &p)), manifest: m }
                });
            }
            State::Ready(_) => {
                self.restart = true;
                return true;
            }
            State::Idle | State::Current | State::Failed(_, None) => self.check_updates(true),
            State::Checking | State::Installing(_) => {}
        }
        false
    }

    pub fn on_update(&mut self, ev: Event) {
        self.set_update(match ev {
            Event::Checked { result: Ok(Some(m)), .. } => State::Available(m),
            Event::Checked { result: Ok(None), .. } => State::Current,
            Event::Checked { result: Err(e), asked } => {
                eprintln!("jumpbox: update check: {e}");
                if asked { State::Failed(e, None) } else { State::Idle }
            }
            Event::Installed { result: Ok(()), manifest } => State::Ready(manifest.version),
            Event::Installed { result: Err(e), manifest } => {
                eprintln!("jumpbox: update: {e}");
                State::Failed(e, Some(manifest))
            }
        });
    }

    fn set_update(&mut self, s: State) {
        self.update = s;
        self.chrome_dirty = true;
        let v = self.update_json();
        for t in &self.tabs {
            if crate::pages::page_of(&t.url).as_deref() == Some("settings") {
                if let Some(wv) = &t.webview {
                    let _ = wv.evaluate_script(&format!("window.jumpbox&&jumpbox.onUpdate&&jumpbox.onUpdate({v})"));
                }
            }
        }
    }

    pub fn update_json(&self) -> Value {
        let (state, version, error) = match &self.update {
            State::Idle => ("idle", "", ""),
            State::Checking => ("checking", "", ""),
            State::Current => ("current", "", ""),
            State::Available(m) => ("available", m.version.as_str(), ""),
            State::Installing(m) => ("installing", m.version.as_str(), ""),
            State::Ready(v) => ("ready", v.as_str(), ""),
            State::Failed(e, m) => ("failed", m.as_ref().map_or("", |m| m.version.as_str()), e.as_str()),
        };
        json!({ "supported": supported(), "state": state, "version": version, "error": error,
                "last": self.store.stats.last_update_check, "page": format!("{REPO}/releases") })
    }
}

/// Start the program again after a restart request. Called once our windows and the
/// single-instance marker are gone, so the new copy doesn't hand over to this one.
pub fn relaunch(program: &Path) {
    if let Err(e) = std::process::Command::new(program).spawn() {
        eprintln!("jumpbox: couldn't restart: {e}");
    }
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
        read_manifest(json.as_bytes(), sig, &PublicKey::from_base64(KEY).unwrap(), current)
    }

    #[test]
    fn accepts_a_signed_newer_release() {
        let m = read(JSON, SIG, "0.5.0").unwrap().unwrap();
        assert_eq!(m.version, "1.2.0");
        assert!(matches(b"new program", &m.files[PLATFORM]));
        assert!(!matches(b"new_program", &m.files[PLATFORM]));
        assert!(!matches(b"new program ", &m.files[PLATFORM]));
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
        assert!(parse_version(crate::VERSION).is_some());
    }

    #[test]
    fn replacing_keeps_the_old_program() {
        let dir = std::env::temp_dir().join(format!("jumpbox-update-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join(if cfg!(windows) { "Jumpbox.exe" } else { "jumpbox" });
        fs::write(&program, "one").unwrap();
        replace(&program, b"two").unwrap();
        replace(&program, b"three").unwrap();
        assert_eq!(fs::read(&program).unwrap(), b"three");
        assert_eq!(fs::read(previous_path(&program)).unwrap(), b"two");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2, "no leftovers");
        // Nothing to replace: fails without leaving a half-written file behind.
        let missing = dir.join("missing");
        assert!(replace(&missing, b"x").is_err() && !missing.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }
}
