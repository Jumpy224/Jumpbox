//! Single-instance handling.
//!
//! When Jumpbox is the default browser, every link clicked in another app launches
//! `jumpbox <url>`. The first Jumpbox listens on a localhost socket; later launches send
//! their URLs to it and exit, so links open as tabs in the window you already have.
//!
//! The port and a random token are kept in `instance.json` in the profile folder. Only a
//! message starting with that token is accepted.

use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

const MAX_URLS: usize = 50;

pub enum Launch {
    /// We're the only Jumpbox: keep the listener and run normally.
    Primary(Primary),
    /// Another Jumpbox took the URLs; this process should exit.
    Forwarded,
}

pub struct Primary {
    listener: TcpListener,
    token: String,
    file: PathBuf,
}

/// Turn command-line arguments into things a tab can load. Existing files become
/// file:// URLs (resolved against *this* process's working directory, which the running
/// instance doesn't share). Everything else is passed through for the address-bar logic.
pub fn normalise_args(args: impl Iterator<Item = String>) -> Vec<String> {
    args.filter(|a| !a.starts_with("--"))
        .filter(|a| !a.trim().is_empty())
        .map(|a| {
            let p = Path::new(&a);
            if !a.contains("://") && p.exists() {
                if let Ok(abs) = fs::canonicalize(p) {
                    if let Ok(u) = url::Url::from_file_path(&abs) {
                        return u.to_string();
                    }
                }
            }
            a
        })
        .take(MAX_URLS)
        .collect()
}

fn random_token() -> String {
    // RandomState is seeded from the OS RNG; two hashers give 128 bits.
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(i);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn read_info(file: &Path) -> Option<(u16, String)> {
    let v: serde_json::Value = serde_json::from_str(&fs::read_to_string(file).ok()?).ok()?;
    Some((v.get("port")?.as_u64()? as u16, v.get("token")?.as_str()?.to_string()))
}

/// Hand `urls` to a running Jumpbox if there is one; otherwise become the primary.
pub fn acquire(profile: &Path, urls: &[String]) -> Launch {
    let file = profile.join("instance.json");
    if let Some((port, token)) = read_info(&file) {
        if forward(port, &token, urls) {
            return Launch::Forwarded;
        }
    }
    match TcpListener::bind(("127.0.0.1", 0)) {
        Ok(listener) => {
            let token = random_token();
            let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
            let tmp = file.with_extension("tmp");
            if fs::write(&tmp, serde_json::json!({ "port": port, "token": token }).to_string()).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
                }
                let _ = fs::rename(&tmp, &file);
            }
            Launch::Primary(Primary { listener, token, file })
        }
        // Can't listen: just run as an independent instance.
        Err(_) => Launch::Primary(Primary {
            listener: TcpListener::bind(("127.0.0.1", 0)).expect("loopback socket"),
            token: random_token(),
            file,
        }),
    }
}

fn forward(port: u16, token: &str, urls: &[String]) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    // Let the running instance bring its window to the front (Windows restricts this
    // to processes the user just interacted with — which is us).
    #[cfg(windows)]
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(
            windows::Win32::UI::WindowsAndMessaging::ASFW_ANY,
        );
    }
    let mut msg = format!("{token}\n");
    for u in urls {
        msg.push_str(&u.replace(['\r', '\n'], ""));
        msg.push('\n');
    }
    msg.push('\n');
    if s.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut reply = [0u8; 2];
    s.read_exact(&mut reply).is_ok() && &reply == b"ok"
}

impl Primary {
    /// Accept forwarded launches on a background thread. `on_open` receives the URLs
    /// (possibly empty: "just bring the window forward").
    pub fn serve<F>(self, on_open: F) -> InstanceGuard
    where
        F: Fn(Vec<String>) + Send + 'static,
    {
        let Primary { listener, token, file } = self;
        let guard = InstanceGuard { file, token: token.clone() };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut reader = BufReader::new(stream.take(256 * 1024));
                let mut first = String::new();
                if reader.read_line(&mut first).is_err() || first.trim_end() != token {
                    continue;
                }
                let mut urls = Vec::new();
                for line in reader.by_ref().lines() {
                    let Ok(line) = line else { break };
                    if line.is_empty() {
                        break;
                    }
                    if urls.len() < MAX_URLS {
                        urls.push(line);
                    }
                }
                let mut stream = reader.into_inner().into_inner();
                let _ = stream.write_all(b"ok");
                on_open(urls);
            }
        });
        guard
    }
}

/// Removes `instance.json` on exit (only if it's still ours).
pub struct InstanceGuard {
    file: PathBuf,
    token: String,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if read_info(&self.file).map(|(_, t)| t == self.token).unwrap_or(false) {
            let _ = fs::remove_file(&self.file);
        }
    }
}
