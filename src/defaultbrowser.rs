//! Making Jumpbox the system's default browser.
//!
//! * Windows: registers Jumpbox as a browser for the current user (no admin rights
//!   needed), then opens Settings → Default apps. Since Windows 8, programs can't make
//!   themselves the default — the user confirms it there.
//! * Linux: writes a `jumpbox.desktop` entry that handles http/https/HTML and sets it as
//!   default through `xdg-settings` / `xdg-mime` (KDE, GNOME and others read these).

use serde_json::{json, Value};

/// `{ platform, isDefault, registered, autoSet }`
pub fn status() -> Value {
    json!({
        "platform": if cfg!(windows) { "windows" } else { "linux" },
        "isDefault": imp::is_default(),
        "registered": imp::is_registered(),
        // Whether "make default" completes on its own (Linux) or needs the user to confirm (Windows).
        "autoSet": !cfg!(windows),
    })
}

/// Register / set as default. Returns the new status plus a message for the user.
pub fn make_default() -> Value {
    let (ok, message) = match imp::make_default() {
        Ok(m) => (true, m),
        Err(e) => (false, e),
    };
    let mut v = status();
    v["ok"] = json!(ok);
    v["message"] = json!(message);
    v
}

/// Remove Jumpbox from the system's list of browsers (Windows) / its handler entry (Linux).
pub fn unregister() -> Value {
    let message = match imp::unregister() {
        Ok(()) => "Removed.".to_string(),
        Err(e) => e,
    };
    let mut v = status();
    v["message"] = json!(message);
    v
}

/// Windows: keep an existing registration pointing at this .exe (the user may have moved
/// it). Linux isn't touched automatically, so a stray copy can't take over the launcher.
pub fn refresh_if_registered() {
    #[cfg(windows)]
    if imp::is_registered_elsewhere() {
        let _ = imp::register();
    }
}

// ============================================================== Windows

#[cfg(windows)]
mod imp {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;

    const NAME: &str = "Jumpbox";
    const CLIENT: &str = r"Software\Clients\StartMenuInternet\Jumpbox";
    const URL_PROGID: &str = "JumpboxURL";
    const HTML_PROGID: &str = "JumpboxHTML";
    const FILE_TYPES: [&str; 6] = [".htm", ".html", ".xhtml", ".shtml", ".svg", ".pdf"];

    fn exe() -> String {
        std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()
    }

    fn hkcu() -> RegKey {
        RegKey::predef(HKEY_CURRENT_USER)
    }

    pub fn register() -> std::io::Result<()> {
        let exe = exe();
        let icon = format!("\"{exe}\",0");
        let open_with_arg = format!("\"{exe}\" \"%1\"");
        let hkcu = hkcu();

        // ProgIDs: what Windows runs for a link / an .html file.
        for (progid, desc) in [(URL_PROGID, "Jumpbox URL"), (HTML_PROGID, "Jumpbox HTML Document")] {
            let (k, _) = hkcu.create_subkey(format!(r"Software\Classes\{progid}"))?;
            k.set_value("", &desc)?;
            if progid == URL_PROGID {
                k.set_value("URL Protocol", &"")?;
            }
            k.create_subkey("DefaultIcon")?.0.set_value("", &icon)?;
            k.create_subkey(r"shell\open\command")?.0.set_value("", &open_with_arg)?;
            let (app, _) = k.create_subkey("Application")?;
            app.set_value("ApplicationName", &NAME)?;
            app.set_value("ApplicationIcon", &icon)?;
        }

        // The browser entry Settings → Default apps lists.
        let (client, _) = hkcu.create_subkey(CLIENT)?;
        client.set_value("", &NAME)?;
        client.create_subkey("DefaultIcon")?.0.set_value("", &icon)?;
        client.create_subkey(r"shell\open\command")?.0.set_value("", &format!("\"{exe}\""))?;
        let (cap, _) = client.create_subkey("Capabilities")?;
        cap.set_value("ApplicationName", &NAME)?;
        cap.set_value("ApplicationDescription", &"Lightweight Rust browser with a built-in ad blocker")?;
        cap.set_value("ApplicationIcon", &icon)?;
        cap.create_subkey("StartMenu")?.0.set_value("StartMenuInternet", &NAME)?;
        let (urls, _) = cap.create_subkey("URLAssociations")?;
        urls.set_value("http", &URL_PROGID)?;
        urls.set_value("https", &URL_PROGID)?;
        let (files, _) = cap.create_subkey("FileAssociations")?;
        for ext in FILE_TYPES {
            files.set_value(ext, &HTML_PROGID)?;
        }
        hkcu.create_subkey(r"Software\RegisteredApplications")?
            .0
            .set_value(NAME, &format!(r"{CLIENT}\Capabilities"))?;

        notify_shell();
        Ok(())
    }

    fn notify_shell() {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }

    pub fn make_default() -> Result<String, String> {
        register().map_err(|e| format!("Couldn't register Jumpbox: {e}"))?;
        // Jumps straight to Jumpbox's page on Windows 11; the Default apps list on Windows 10.
        let _ = std::process::Command::new("explorer")
            .arg(format!("ms-settings:defaultapps?registeredAppUser={NAME}"))
            .spawn();
        Ok("Windows opened Default apps. Click \u{201c}Set default\u{201d} next to Jumpbox to finish.".into())
    }

    fn user_choice(scheme: &str) -> Option<String> {
        let base = format!(r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{scheme}");
        // Newer Windows 11 builds use UserChoiceLatest; older ones UserChoice.
        for sub in ["UserChoiceLatest", "UserChoice"] {
            if let Ok(k) = hkcu().open_subkey_with_flags(format!(r"{base}\{sub}"), KEY_READ) {
                if let Ok(p) = k.get_value::<String, _>("ProgId") {
                    return Some(p);
                }
            }
        }
        None
    }

    pub fn is_default() -> bool {
        user_choice("https").as_deref() == Some(URL_PROGID)
    }

    pub fn is_registered() -> bool {
        hkcu().open_subkey_with_flags(CLIENT, KEY_READ).is_ok()
    }

    /// Registered, but pointing at a different copy of the .exe.
    pub fn is_registered_elsewhere() -> bool {
        hkcu()
            .open_subkey_with_flags(format!(r"Software\Classes\{URL_PROGID}\shell\open\command"), KEY_READ)
            .and_then(|k| k.get_value::<String, _>(""))
            .map(|cmd| !cmd.contains(&exe()))
            .unwrap_or(false)
    }

    pub fn unregister() -> Result<(), String> {
        let hkcu = hkcu();
        let _ = hkcu.delete_subkey_all(CLIENT);
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{URL_PROGID}"));
        let _ = hkcu.delete_subkey_all(format!(r"Software\Classes\{HTML_PROGID}"));
        if let Ok(k) = hkcu.open_subkey_with_flags(r"Software\RegisteredApplications", winreg::enums::KEY_WRITE) {
            let _ = k.delete_value(NAME);
        }
        notify_shell();
        Ok(())
    }
}

// ============================================================== Linux

#[cfg(not(windows))]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;

    const DESKTOP: &str = "jumpbox.desktop";
    const MIME: [&str; 4] = ["x-scheme-handler/http", "x-scheme-handler/https", "text/html", "application/xhtml+xml"];
    const ICON_PNG: &[u8] = include_bytes!("../assets/jumpbox.png");

    fn data_home() -> PathBuf {
        dirs::data_dir().unwrap_or_else(|| PathBuf::from(".local/share"))
    }

    fn desktop_path() -> PathBuf {
        data_home().join("applications").join(DESKTOP)
    }

    /// Quote an argument for a .desktop Exec line.
    fn exec_quote(s: &str) -> String {
        if s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c)) {
            return s.to_string();
        }
        let mut out = String::from("\"");
        for c in s.chars() {
            if matches!(c, '"' | '`' | '$' | '\\') {
                out.push('\\');
            }
            out.push(c);
        }
        out.push('"');
        out
    }

    fn run(cmd: &str, args: &[&str]) -> Result<String, String> {
        let out = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(format!("{cmd}: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    pub fn register() -> std::io::Result<()> {
        let exe = std::env::current_exe()?;
        let apps = data_home().join("applications");
        std::fs::create_dir_all(&apps)?;
        let icon_dir = data_home().join("icons/hicolor/256x256/apps");
        if !icon_dir.join("jumpbox.png").exists() {
            std::fs::create_dir_all(&icon_dir)?;
            std::fs::write(icon_dir.join("jumpbox.png"), ICON_PNG)?;
        }
        let entry = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=Jumpbox\n\
             GenericName=Web Browser\n\
             Comment=Lightweight Rust browser with a built-in ad blocker\n\
             Exec={} %U\n\
             Icon=jumpbox\n\
             Terminal=false\n\
             Categories=Network;WebBrowser;\n\
             MimeType={};\n\
             StartupWMClass=jumpbox\n",
            // What Linux adds to the name of a running program that has been updated.
            exec_quote(exe.to_string_lossy().trim_end_matches(" (deleted)")),
            MIME.join(";")
        );
        std::fs::write(desktop_path(), entry)?;
        let _ = run("update-desktop-database", &[&apps.to_string_lossy()]);
        for tool in ["kbuildsycoca6", "kbuildsycoca5"] {
            if run(tool, &[]).is_ok() {
                break;
            }
        }
        Ok(())
    }

    pub fn make_default() -> Result<String, String> {
        // The .deb brought its own, which also goes when the package does. One left by an earlier
        // install in the home folder comes before it, though, so that has to point here.
        let ours = crate::package::installed() && !desktop_path().exists();
        if ours { Ok(()) } else { register() }.map_err(|e| format!("Couldn't write {DESKTOP}: {e}"))?;
        let mut errors = Vec::new();
        if let Err(e) = run("xdg-settings", &["set", "default-web-browser", DESKTOP]) {
            errors.push(e);
        }
        let mut args = vec!["default", DESKTOP];
        args.extend(MIME);
        if let Err(e) = run("xdg-mime", &args) {
            errors.push(e);
        }
        if is_default() {
            Ok("Jumpbox is now your default browser.".into())
        } else if errors.is_empty() {
            Err("Your desktop didn't accept the change. Set it in System Settings → Default Applications → Web browser.".into())
        } else {
            Err(format!("Couldn't set the default ({}). Try System Settings → Default Applications.", errors.join("; ")))
        }
    }

    pub fn is_default() -> bool {
        if let Ok(v) = run("xdg-settings", &["get", "default-web-browser"]) {
            return v == DESKTOP;
        }
        run("xdg-mime", &["query", "default", "x-scheme-handler/https"]).map(|v| v == DESKTOP).unwrap_or(false)
    }

    pub fn is_registered() -> bool {
        std::fs::read_to_string(desktop_path()).map(|s| s.contains("x-scheme-handler/https")).unwrap_or(false)
    }

    /// Our .desktop entry exists but launches a different copy of the binary.
    #[allow(dead_code)]
    pub fn is_registered_elsewhere() -> bool {
        let Ok(exe) = std::env::current_exe() else { return false };
        std::fs::read_to_string(desktop_path())
            .map(|s| s.contains("x-scheme-handler/https") && !s.contains(&exec_quote(&exe.to_string_lossy())))
            .unwrap_or(false)
    }

    pub fn unregister() -> Result<(), String> {
        // Keep the launcher entry, but stop claiming web links.
        let p = desktop_path();
        if let Ok(s) = std::fs::read_to_string(&p) {
            let kept: Vec<&str> = s.lines().filter(|l| !l.starts_with("MimeType=")).collect();
            std::fs::write(&p, kept.join("\n") + "\n").map_err(|e| e.to_string())?;
            let _ = run("update-desktop-database", &[&data_home().join("applications").to_string_lossy()]);
        }
        Ok(())
    }
}
