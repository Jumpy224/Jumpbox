//! The saved passwords file: format, encryption and the rules for what matches a site. No UI,
//! no engine, no network, so all of it can be tested on its own.
//!
//! One random 256-bit key encrypts the passwords (XChaCha20-Poly1305). That key is protected
//! either by the system (`keystore.rs`) or by a master password (Argon2id). A backup is the same
//! format, always with a password. Site names and user names are encrypted too; what the file
//! gives away is roughly how many there are, to the nearest 4 KB.
//!
//! Two rules matter more than the rest: a file that can't be read is never overwritten, and
//! nothing here can print a password (none of these types implement Debug).

use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use zeroize::{Zeroize, Zeroizing};

pub type Key = Zeroizing<[u8; 32]>;
pub type Secret = Zeroizing<String>;

const VERSION: u32 = 1;
const PAD: usize = 4096;
pub const MIN_MASTER: usize = 10;
pub const MAX_USER: usize = 500;
pub const MAX_PASS: usize = 2000;
const MAX_ENTRIES: usize = 10_000;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Fail {
    /// The master (or backup) password is wrong, or the file was altered: these can't be told apart.
    WrongPassword,
    /// Not a password file, or one that's been damaged.
    Damaged,
    /// Made by a later version of Jumpbox.
    TooNew,
    Locked,
    TooShort,
    TooLong,
    BadSite,
    Disk,
}

impl Fail {
    pub fn words(self) -> &'static str {
        match self {
            Fail::WrongPassword => "That password isn't right.",
            Fail::Damaged => "The file is damaged or isn't a Jumpbox password file.",
            Fail::TooNew => "This file is from a newer version of Jumpbox. Update to open it.",
            Fail::Locked => "Passwords are locked.",
            Fail::TooShort => "Use at least 10 characters.",
            Fail::TooLong => "That's too long to save.",
            Fail::BadSite => "Passwords can only be saved for https:// addresses.",
            Fail::Disk => "Couldn't write the file: the disk may be full or read-only. Nothing was changed.",
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub id: u64,
    pub site: String,
    pub user: String,
    pub pass: String,
    /// Seconds since 1970.
    pub updated: u64,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.pass.zeroize();
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Data {
    entries: Vec<Entry>,
    /// Sites never to offer for.
    never: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Kdf {
    m: u32,
    t: u32,
    p: u32,
    salt: String,
}

/// What's on disk.
#[derive(Serialize, Deserialize, Clone)]
struct File {
    jumpbox_passwords: u32,
    /// Random. Names this vault in the system's keystore.
    id: String,
    /// "system" | "password"
    lock: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kdf: Option<Kdf>,
    /// The key, protected. Empty where the system keeps it for us (Linux).
    key: String,
    data: String,
}

struct Open {
    key: Key,
    data: Data,
}

pub struct Vault {
    path: PathBuf,
    file: Option<File>,
    open: Option<Open>,
    /// The file is there but can't be used. Nothing is written while this is set.
    pub broken: Option<Fail>,
    /// The last file was damaged, so the copy from before the last change is in use.
    pub recovered: bool,
}

// ---------------------------------------------------------------- encryption

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    // No randomness means no safe way to go on.
    getrandom::getrandom(&mut b).expect("the system has no randomness");
    b
}

pub fn new_key() -> Key {
    Zeroizing::new(random())
}

/// base64(nonce, ciphertext, tag). `about` isn't secret, but has to be the same to decrypt.
fn seal(key: &Key, plain: &[u8], about: &str) -> String {
    let nonce: [u8; 24] = random();
    let c = XChaCha20Poly1305::new(key.as_ref().into());
    let sealed = c.encrypt(XNonce::from_slice(&nonce), Payload { msg: plain, aad: about.as_bytes() }).expect("too much to encrypt");
    B64.encode([&nonce[..], &sealed].concat())
}

fn unseal(key: &Key, sealed: &str, about: &str) -> Option<Zeroizing<Vec<u8>>> {
    let all = B64.decode(sealed).ok()?;
    let (nonce, body) = (all.get(..24)?, all.get(24..)?);
    let c = XChaCha20Poly1305::new(key.as_ref().into());
    c.decrypt(XNonce::from_slice(nonce), Payload { msg: body, aad: about.as_bytes() }).ok().map(Zeroizing::new)
}

fn key_from(password: &str, k: &Kdf) -> Result<Key, Fail> {
    // A file can come from anywhere (a backup someone was sent), so it doesn't get to pick how
    // much memory and time opening it takes.
    if !(8 * 1024..=1024 * 1024).contains(&k.m) || !(1..=16).contains(&k.t) || !(1..=8).contains(&k.p) {
        return Err(Fail::Damaged);
    }
    let salt = B64.decode(&k.salt).ok().filter(|s| (16..=64).contains(&s.len())).ok_or(Fail::Damaged)?;
    let params = Params::new(k.m, k.t, k.p, Some(32)).map_err(|_| Fail::Damaged)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), &salt, key.as_mut())
        .map_err(|_| Fail::Damaged)?;
    Ok(key)
}

fn new_kdf() -> Kdf {
    // More than OWASP's minimum (19 MB, 2 passes). About a fifth of a second on a laptop.
    Kdf { m: 64 * 1024, t: 3, p: 1, salt: B64.encode(random::<16>()) }
}

impl File {
    fn about_key(&self) -> String {
        let k = self.kdf.clone().unwrap_or_default();
        format!("jumpbox key {VERSION} {} {} {} {} {} {}", self.id, self.lock, k.m, k.t, k.p, k.salt)
    }

    fn about_data(&self) -> String {
        format!("jumpbox data {VERSION} {} {}", self.id, self.lock)
    }

    fn put(&mut self, key: &Key, data: &Data) {
        // Sized first, so it doesn't leave copies behind as it grows.
        let size = data.entries.iter().map(|e| (e.site.len() + e.user.len() + e.pass.len()) * 6 + 200).sum::<usize>();
        let mut plain = Zeroizing::new(Vec::with_capacity(size + data.never.iter().map(|n| n.len() * 6 + 8).sum::<usize>() + 2 * PAD));
        serde_json::to_writer(&mut *plain, data).expect("plain data");
        let full = plain.len().div_ceil(PAD) * PAD;
        plain.resize(full, b' '); // JSON doesn't mind spaces at the end
        self.data = seal(key, &plain, &self.about_data());
    }

    fn get(&self, key: &Key) -> Result<Data, Fail> {
        let plain = unseal(key, &self.data, &self.about_data()).ok_or(Fail::Damaged)?;
        serde_json::from_slice(&plain).map_err(|_| Fail::Damaged)
    }

    fn with_password(id: String, password: &str) -> Result<(File, Key), Fail> {
        if password.chars().count() < MIN_MASTER {
            return Err(Fail::TooShort);
        }
        let mut f = File { jumpbox_passwords: VERSION, id, lock: "password".into(), kdf: Some(new_kdf()), key: String::new(), data: String::new() };
        let (outer, key) = (key_from(password, f.kdf.as_ref().unwrap())?, new_key());
        f.key = seal(&outer, key.as_ref(), &f.about_key());
        Ok((f, key))
    }

    fn unlock(&self, password: &str) -> Result<Key, Fail> {
        let outer = key_from(password, self.kdf.as_ref().ok_or(Fail::Damaged)?)?;
        let key = unseal(&outer, &self.key, &self.about_key()).ok_or(Fail::WrongPassword)?;
        Ok(Zeroizing::new(key.as_slice().try_into().map_err(|_| Fail::Damaged)?))
    }

    fn parse(text: &[u8]) -> Result<File, Fail> {
        let v: serde_json::Value = serde_json::from_slice(text).map_err(|_| Fail::Damaged)?;
        match v.get("jumpbox_passwords").and_then(|v| v.as_u64()) {
            Some(n) if n > VERSION as u64 => return Err(Fail::TooNew),
            Some(1) => {}
            _ => return Err(Fail::Damaged),
        }
        let f: File = serde_json::from_value(v).map_err(|_| Fail::Damaged)?;
        let ok = f.id.len() == 32 && f.id.bytes().all(|b| b.is_ascii_hexdigit()) && (f.lock == "system" || f.lock == "password" && f.kdf.is_some());
        ok.then_some(f).ok_or(Fail::Damaged)
    }
}

// ---------------------------------------------------------------- the file

/// Replace the file in one step, keeping the one before it as `.bak`. At every moment there's a
/// complete file under one of the two names.
fn write(path: &Path, text: &[u8], keep: bool) -> std::io::Result<()> {
    let (tmp, bak) = (path.with_extension("tmp"), path.with_extension("bak"));
    let _ = fs::remove_file(&tmp);
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(&tmp)?;
    f.write_all(text)?;
    f.sync_all()?;
    drop(f);
    if keep && path.exists() {
        let _ = fs::remove_file(&bak);
        if fs::hard_link(path, &bak).is_err() {
            fs::copy(path, &bak)?;
        }
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    if let Some(d) = path.parent().and_then(|d| fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
    if !keep {
        // It was protected in a way that's meant to be over.
        let _ = fs::remove_file(&bak);
    }
    Ok(())
}

impl Vault {
    pub fn load(path: PathBuf) -> Vault {
        let mut v = Vault { path, file: None, open: None, broken: None, recovered: false };
        let read = |p: &Path| match fs::read(p) {
            Ok(t) => Some(File::parse(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => Some(Err(Fail::Damaged)),
        };
        match read(&v.path) {
            Some(Ok(f)) => v.file = Some(f),
            Some(Err(Fail::TooNew)) => v.broken = Some(Fail::TooNew),
            other => match (other, read(&v.path.with_extension("bak"))) {
                (_, Some(Ok(f))) => {
                    v.file = Some(f);
                    v.recovered = true;
                }
                (None, None) => {}
                _ => v.broken = Some(Fail::Damaged),
            },
        }
        v
    }

    pub fn exists(&self) -> bool {
        self.file.is_some() || self.broken.is_some()
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn has_master(&self) -> bool {
        self.file.as_ref().is_some_and(|f| f.lock == "password")
    }

    /// (id, protected key) for the system's keystore.
    pub fn system_key(&self) -> Option<(String, String)> {
        self.file.as_ref().filter(|f| f.lock == "system").map(|f| (f.id.clone(), f.key.clone()))
    }

    pub fn new_id() -> String {
        random::<16>().iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn lock(&mut self) {
        self.open = None; // Key and Entry wipe themselves
    }

    pub fn open_with_key(&mut self, key: Key) -> Result<(), Fail> {
        let f = self.file.as_ref().ok_or(Fail::Damaged)?;
        let data = match f.get(&key) {
            Ok(d) => d,
            Err(e) => {
                // The outside of the file was fine but the inside isn't: the copy from before
                // the last change may be.
                let bak = fs::read(self.path.with_extension("bak")).ok().and_then(|t| File::parse(&t).ok());
                let old = bak.filter(|b| b.id == f.id && b.lock == f.lock).and_then(|b| b.get(&key).ok().map(|d| (b, d)));
                let Some((b, d)) = old else {
                    self.broken = Some(e);
                    return Err(e);
                };
                self.file = Some(b);
                self.recovered = true;
                d
            }
        };
        self.open = Some(Open { key, data });
        self.broken = None;
        Ok(())
    }

    /// Checked against the file, for confirming a change while it's already open.
    pub fn is_password(&self, password: &str) -> bool {
        self.file.as_ref().is_some_and(|f| f.unlock(password).is_ok())
    }

    pub fn open_with_password(&mut self, password: &str) -> Result<(), Fail> {
        let key = self.file.as_ref().ok_or(Fail::Damaged)?.unlock(password)?;
        self.open_with_key(key)
    }

    /// Protect it differently: a new vault, a new master password, or going back to the system.
    /// Everything is encrypted again with a new key, so an old copy of the file plus the old
    /// password doesn't open what's saved from now on.
    fn relock(&mut self, file: File, key: Key) -> Result<(), Fail> {
        if self.broken.is_some() {
            return Err(Fail::Damaged);
        }
        if self.file.is_some() && self.open.is_none() {
            return Err(Fail::Locked);
        }
        let data = self.open.as_ref().map(|o| o.data.clone()).unwrap_or_default();
        self.store(file, key, data, false)
    }

    pub fn protect_with_password(&mut self, password: &str) -> Result<(), Fail> {
        let (f, key) = File::with_password(Self::new_id(), password)?;
        self.relock(f, key)
    }

    /// `id`, `key` and `sealed` come from the keystore.
    pub fn protect_with_system(&mut self, id: String, key: Key, sealed: String) -> Result<(), Fail> {
        self.relock(File { jumpbox_passwords: VERSION, id, lock: "system".into(), kdf: None, key: sealed, data: String::new() }, key)
    }

    /// Disk first, memory after: if writing fails, nothing has changed.
    fn store(&mut self, mut file: File, key: Key, data: Data, keep: bool) -> Result<(), Fail> {
        file.put(&key, &data);
        let text = serde_json::to_vec_pretty(&file).expect("plain data");
        if self.recovered {
            // Keep the damaged one, and don't let it replace the good copy we're working from.
            let _ = fs::rename(&self.path, self.path.with_extension("damaged"));
        }
        write(&self.path, &text, keep).map_err(|_| Fail::Disk)?;
        self.file = Some(file);
        self.open = Some(Open { key, data });
        self.recovered = false;
        Ok(())
    }

    fn change(&mut self, f: impl FnOnce(&mut Data) -> Result<(), Fail>) -> Result<(), Fail> {
        if self.broken.is_some() {
            return Err(Fail::Damaged);
        }
        let (Some(file), Some(open)) = (&self.file, &self.open) else { return Err(Fail::Locked) };
        let mut data = open.data.clone();
        f(&mut data)?;
        let (file, key) = (file.clone(), open.key.clone());
        self.store(file, key, data, true)
    }

    /// Put an unusable file aside and start again. It's renamed, never deleted.
    pub fn start_over(&mut self) -> Result<(), Fail> {
        for ext in ["json", "bak"] {
            let p = self.path.with_extension(ext);
            if p.exists() {
                let to = (1..).map(|n| self.path.with_extension(format!("old{n}.{ext}"))).find(|t| !t.exists()).unwrap();
                fs::rename(&p, to).map_err(|_| Fail::Disk)?;
            }
        }
        *self = Vault { path: self.path.clone(), file: None, open: None, broken: None, recovered: false };
        Ok(())
    }

    // ------------------------------------------------------------ what's in it

    pub fn entries(&self) -> &[Entry] {
        self.open.as_ref().map_or(&[], |o| &o.data.entries)
    }

    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries().iter().find(|e| e.id == id)
    }

    /// Exactly this site: not its subdomains, not another port, not http.
    pub fn for_site(&self, site: &str) -> Vec<&Entry> {
        self.entries().iter().filter(|e| e.site == site).collect()
    }

    pub fn never(&self) -> &[String] {
        self.open.as_ref().map_or(&[], |o| &o.data.never)
    }

    pub fn set_never(&mut self, site: &str, never: bool) -> Result<(), Fail> {
        self.change(|d| {
            d.never.retain(|s| s != site);
            if never {
                d.never.push(site.to_string());
            }
            Ok(())
        })
    }

    /// What to do about a login that was just used: nothing, or offer to add it (`false`) or to
    /// update what's there (`true`). Without a user name, it's the one saved here if there's only one.
    pub fn offer(&self, site: &str, user: &mut String, pass: &str) -> Option<bool> {
        let here = self.for_site(site);
        if user.is_empty() && here.len() == 1 {
            user.clone_from(&here[0].user);
        }
        let same = here.iter().find(|e| e.user == *user);
        if same.is_some_and(|e| e.pass == pass) || self.never().iter().any(|n| n == site) {
            return None;
        }
        Some(same.is_some())
    }

    /// Add, or change the entry with this `id`. Without an id, the same user on the same site is
    /// the same entry.
    pub fn save(&mut self, id: Option<u64>, site: &str, user: &str, pass: &str, now: u64) -> Result<(), Fail> {
        let site = site_for(site).ok_or(Fail::BadSite)?;
        if user.len() > MAX_USER || pass.len() > MAX_PASS || pass.is_empty() || site.len() > 300 {
            return Err(Fail::TooLong);
        }
        self.change(|d| {
            let same = |e: &Entry| e.site == site && e.user == user;
            let target = match id {
                Some(i) => d.entries.iter().any(|e| e.id == i).then_some(i),
                None => d.entries.iter().find(|e| same(e)).map(|e| e.id),
            };
            let new = |id| Entry { id, site: site.clone(), user: user.into(), pass: pass.into(), updated: now };
            if let Some(t) = target {
                // Editing one into another would leave two for the same user.
                d.entries.retain(|e| e.id == t || !same(e));
                if let Some(e) = d.entries.iter_mut().find(|e| e.id == t) {
                    *e = new(t);
                }
            } else if d.entries.len() >= MAX_ENTRIES {
                return Err(Fail::TooLong);
            } else {
                d.entries.push(new(d.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1));
            }
            Ok(())
        })
    }

    pub fn remove(&mut self, id: u64) -> Result<(), Fail> {
        self.change(|d| {
            d.entries.retain(|e| e.id != id);
            Ok(())
        })
    }

    // ------------------------------------------------------------ backups

    /// Everything, protected by `password` alone, so it opens on any computer.
    pub fn backup(&self, password: &str) -> Result<Vec<u8>, Fail> {
        let open = self.open.as_ref().ok_or(Fail::Locked)?;
        let (mut f, key) = File::with_password(Self::new_id(), password)?;
        f.put(&key, &open.data);
        Ok(serde_json::to_vec_pretty(&f).expect("plain data"))
    }

    /// Add what's in a backup. Where both have a login, the newer one wins. How many changed.
    pub fn restore(&mut self, backup: &[u8], password: &str) -> Result<usize, Fail> {
        let f = File::parse(backup)?;
        if f.lock != "password" {
            // Copied out of someone's profile: only their system can open it.
            return Err(Fail::Damaged);
        }
        let from = f.get(&f.unlock(password)?)?;
        let mut changed = 0;
        self.change(|d| {
            let mut next = d.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
            for e in &from.entries {
                // Checked like anything else that comes from outside.
                if site_for(&e.site).as_deref() != Some(&e.site) || e.user.len() > MAX_USER || e.pass.len() > MAX_PASS || e.pass.is_empty() {
                    continue;
                }
                let at = d.entries.iter().position(|o| o.site == e.site && o.user == e.user);
                if at.is_some_and(|i| d.entries[i].updated >= e.updated || d.entries[i].pass == e.pass) {
                    continue;
                }
                let mut new = e.clone();
                match at {
                    Some(i) => {
                        new.id = d.entries[i].id;
                        d.entries[i] = new;
                    }
                    None if d.entries.len() >= MAX_ENTRIES => return Err(Fail::TooLong),
                    None => {
                        new.id = next;
                        next += 1;
                        d.entries.push(new);
                    }
                }
                changed += 1;
            }
            for n in &from.never {
                if site_for(n).as_ref() == Some(n) && !d.never.contains(n) {
                    d.never.push(n.clone());
                }
            }
            Ok(())
        })?;
        Ok(changed)
    }
}

/// The site a login belongs to: scheme, host and port. Only encrypted sites, and this computer
/// itself, where nothing leaves for anyone to read.
pub fn site_for(address: &str) -> Option<String> {
    let u = url::Url::parse(address).ok()?;
    let here = match u.host()? {
        url::Host::Domain(d) => d == "localhost",
        url::Host::Ipv4(a) => a.is_loopback(),
        url::Host::Ipv6(a) => a.is_loopback(),
    };
    let ok = u.scheme() == "https" || u.scheme() == "http" && here && !crate::pages::is_internal(address);
    ok.then(|| u.origin().ascii_serialization())
}

#[cfg(test)]
#[path = "vault_tests.rs"]
mod tests;
