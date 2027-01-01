//! Updates for a Jumpbox that was installed from the .deb.
//!
//! The program belongs to the system then, so installing takes an administrator. The Update
//! button downloads the new .deb and starts `pkexec jumpbox --install-update`, which asks for the
//! password and comes back here as root. That part trusts nothing it's given: it checks the
//! signature, version and hash itself, on a copy that only root can touch. Whoever calls it, and
//! whatever they swap in while the password is typed, it can only install a genuine newer Jumpbox.

use crate::release::{self, Manifest};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

const PROGRAM: &str = "/usr/bin/jumpbox";
pub const PLATFORM: &str = "linux-deb-x86_64";
pub const FLAG: &str = "--install-update";
/// The user closed the password question. Not worth calling a failure.
pub const CANCELLED: &str = "cancelled";

const BY_HAND: &str = "Install the .deb from the releases page instead.";

/// Did this copy come from the .deb? Asked first at startup: once there's an update in its place
/// a running program can't tell where it was.
pub fn installed() -> bool {
    static I: OnceLock<bool> = OnceLock::new();
    *I.get_or_init(|| {
        std::env::current_exe().is_ok_and(|p| p == Path::new(PROGRAM)) && Path::new("/var/lib/dpkg/info/jumpbox.list").exists()
    })
}

/// A new folder that nobody else can look into, gone when this is.
struct Private(PathBuf);

impl Private {
    fn new(parent: &Path) -> std::io::Result<Self> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = parent.join(format!("jumpbox-update-{}-{now}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir)?; // fails if it's there already
        Ok(Private(dir))
    }

    fn put(&self, name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
        let path = self.0.join(name);
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
        f.write_all(data)?;
        f.sync_all()?;
        Ok(path)
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// From the Update button, off the main thread.
pub fn install(m: &Manifest) -> Result<(), String> {
    let data = release::download(m, PLATFORM)?;
    let save = || -> std::io::Result<_> {
        let dir = Private::new(&std::env::temp_dir())?;
        let files = [dir.put("update.json", m.json())?, dir.put("update.json.minisig", m.sig().as_bytes())?, dir.put("jumpbox.deb", &data)?];
        Ok((dir, files))
    };
    let (_dir, files) = save().map_err(|e| format!("couldn't save the update ({e})"))?;
    let run = Command::new("pkexec").arg("--disable-internal-agent").arg(PROGRAM).arg(FLAG).args(&files).stdin(Stdio::null()).output();
    let out = run.map_err(|_| format!("This system has no way to ask for an administrator's password (pkexec). {BY_HAND}"))?;
    match out.status.code() {
        Some(0) => Ok(()),
        Some(126) => Err(CANCELLED.into()),
        Some(127) => Err(format!("Your system didn't allow the update. {BY_HAND}")),
        _ => {
            let said = String::from_utf8_lossy(&out.stderr);
            let last = said.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("it stopped unexpectedly");
            Err(format!("{} {BY_HAND}", last.trim()))
        }
    }
}

/// `jumpbox --install-update <update.json> <update.json.minisig> <jumpbox.deb>`, as root.
/// Returns the exit code.
pub fn install_as_root(files: &[String]) -> i32 {
    // SAFETY: takes nothing and can't fail.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("This is for Jumpbox's own updates. Use the Update button in the toolbar.");
        return 2;
    }
    match as_root(files, Path::new("/run")) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

fn as_root(files: &[String], safe: &Path) -> Result<(), String> {
    let Some(deb) = genuine(files)? else { return Ok(()) };
    let save = || -> std::io::Result<_> {
        let dir = Private::new(safe)?;
        let path = dir.put("jumpbox.deb", &deb)?;
        Ok((dir, path))
    };
    let (_dir, path) = save().map_err(|e| format!("couldn't save the update ({e})"))?;
    let out = Command::new("/usr/bin/apt-get")
        .args(["install", "-y", "-q", "--no-remove", "-o", "DPkg::Lock::Timeout=120"])
        .arg(&path)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("couldn't start apt-get ({e})"))?;
    if out.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&out.stderr);
    let why = said.lines().find_map(|l| l.strip_prefix("E: ")).unwrap_or("it didn't say why");
    Err(format!("apt couldn't install the update ({why})."))
}

/// The package, if it's what the release key signed and newer than what's installed. None: what's
/// installed is already as new.
fn genuine(files: &[String]) -> Result<Option<Vec<u8>>, String> {
    let [json, sig, deb] = files else { return Err("the update is incomplete".into()) };
    let (json, sig) = (read(json, release::MAX_MANIFEST)?, read(sig, release::MAX_MANIFEST)?);
    let key = release::public_key().ok_or("updates aren't set up in this build")?;
    let Some(m) = release::read_manifest(&json, &String::from_utf8_lossy(&sig), &key, crate::VERSION, PLATFORM)? else { return Ok(None) };
    // In memory from here on, so it can't change after it's been checked.
    let data = read(deb, release::MAX_PROGRAM)?;
    if !m.matches(&data, PLATFORM) {
        return Err("the download doesn't match the signed release, so it wasn't installed".into());
    }
    Ok(Some(data))
}

/// An ordinary file, and not a huge one. Someone else chose the path.
fn read(path: &str, limit: u64) -> Result<Vec<u8>, String> {
    let odd = || "the update is unreadable".to_string();
    let f: File = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|_| odd())?;
    let mut out = Vec::new();
    if !f.metadata().is_ok_and(|m| m.is_file() && m.len() <= limit) || f.take(limit + 1).read_to_end(&mut out).is_err() || out.len() as u64 > limit {
        return Err(odd());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_ordinary_files() {
        let dir = Private::new(&std::env::temp_dir()).unwrap();
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        let file = text(dir.put("a", b"12345").unwrap());
        assert!(dir.put("a", b"x").is_err());
        assert_eq!(read(&file, 5).unwrap(), b"12345");
        assert!(read(&file, 4).is_err());
        let link = dir.0.join("link");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        for odd in [text(link), text(dir.0.clone()), "/dev/zero".into(), "/nowhere".into()] {
            assert!(read(&odd, 100).is_err(), "{odd}");
        }
        let gone = dir.0.clone();
        drop(dir);
        assert!(!gone.exists());
    }

    #[test]
    fn refuses_what_isnt_signed() {
        let dir = Private::new(&std::env::temp_dir()).unwrap();
        let put = |n: &str, d: &[u8]| dir.put(n, d).unwrap().to_string_lossy().into_owned();
        let files = [put("j", br#"{"version":"99.0.0","files":{}}"#), put("s", b"untrusted comment: x\nnope\n"), put("d", b"deb")];
        assert!(genuine(&files).is_err());
        assert!(genuine(&files[..2]).is_err());
        assert!(genuine(&[]).is_err());
    }
}
