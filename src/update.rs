//! Updates from GitHub releases.
//!
//! release.rs decides what can be trusted; this installs it.
//!
//! Nothing is installed without a click. The new program replaces the old one on disk, the
//! old one is kept next to it, and the change takes effect at the next start.

use crate::release::{self, Manifest};
use crate::storage::{now_secs, Part};
use crate::{App, UserEvent};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Seconds between automatic checks.
const EVERY: u64 = 12 * 3600;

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

/// Is there a release key in this build?
pub fn supported() -> bool {
    release::public_key().is_some() && cfg!(target_arch = "x86_64")
}

#[cfg(target_os = "linux")]
fn packaged() -> bool {
    crate::package::installed()
}

/// Which of a release's files is ours.
fn platform() -> &'static str {
    #[cfg(target_os = "linux")]
    if packaged() {
        return crate::package::PLATFORM;
    }
    release::PLATFORM
}

fn install(m: &Manifest, program: &Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    if packaged() {
        return crate::package::install(m);
    }
    let data = release::download(m, platform())?;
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

    /// Is this the first start of a new version? Called before the first check for updates.
    pub fn note_version(&mut self) {
        let s = &mut self.store.stats;
        if s.last_version == crate::VERSION {
            return;
        }
        // 0.8.0 and older didn't keep their version, but they did leave these.
        let used = !s.last_version.is_empty() || s.last_update_check > 0 || s.total_blocked > 0;
        self.news = used && crate::changelog::news_since(&s.last_version, crate::VERSION);
        s.last_version = crate::VERSION.into();
        self.store.touch(Part::Stats);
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
        self.update_event(move || Event::Checked { result: release::check(crate::VERSION, platform()), asked });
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
            #[cfg(target_os = "linux")]
            Event::Installed { result: Err(e), manifest } if e == crate::package::CANCELLED => State::Available(manifest),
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
                "last": self.store.stats.last_update_check, "page": format!("{}/releases", release::REPO) })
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
