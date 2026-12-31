//! Saved passwords for the Android app: the desktop's vault, asked in JSON. The app keeps the key
//! with Android's keystore and does the talking to the user.

use crate::shared::now_secs;
use crate::vault::{site_for, Fail, Vault};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::sync::Mutex;
use zeroize::Zeroizing;

static VAULT: Mutex<Option<Vault>> = Mutex::new(None);

pub fn answer(ask: &str) -> String {
    let m: Value = serde_json::from_str(ask).unwrap_or_default();
    if m["do"] == "site" {
        // Asked from the main thread, so never made to wait for the vault.
        return json!({ "site": site_for(str(&m, "url")) }).to_string();
    }
    let mut v = VAULT.lock().unwrap_or_else(|e| e.into_inner());
    let r = if m["do"] == "load" {
        let v = v.insert(Vault::load(str(&m, "path").into()));
        Ok(state(v))
    } else if let Some(v) = v.as_mut() {
        act(v, &m)
    } else {
        Err(Fail::Locked)
    };
    r.unwrap_or_else(|e| json!({ "error": e.words() })).to_string()
}

fn str<'a>(m: &'a Value, k: &str) -> &'a str {
    m[k].as_str().unwrap_or("")
}

/// Everything the app needs to draw its screens. No passwords.
fn state(v: &Vault) -> Value {
    let (id, sealed) = v.system_key().unwrap_or_default();
    json!({
        "state": match v.broken {
            Some(Fail::TooNew) => "new",
            Some(_) => "damaged",
            None if v.is_open() => "open",
            None if v.exists() => "closed",
            None => "none",
        },
        "id": id,
        "sealed": sealed,
        "recovered": v.recovered,
        "list": v.entries().iter().map(|e| json!({"id": e.id, "site": e.site, "user": e.user, "updated": e.updated})).collect::<Vec<_>>(),
        "never": v.never(),
    })
}

fn act(v: &mut Vault, m: &Value) -> Result<Value, Fail> {
    let key = || -> Option<crate::vault::Key> {
        let k = Zeroizing::new(B64.decode(str(m, "key")).ok()?);
        Some(Zeroizing::new(k.as_slice().try_into().ok()?))
    };
    match str(m, "do") {
        "state" => {}
        "new_id" => return Ok(json!({ "id": Vault::new_id() })),
        "open" => v.open_with_key(key().ok_or(Fail::Damaged)?)?,
        // For the first login that's saved. Never on top of something that's already there.
        "create" if !v.exists() => v.protect_with_system(str(m, "id").into(), key().ok_or(Fail::Damaged)?, str(m, "sealed").into())?,
        "offer" => {
            let mut user = str(m, "user").to_string();
            let offer = v.offer(str(m, "site"), &mut user, str(m, "pass"));
            return Ok(json!({ "offer": offer.is_some(), "update": offer == Some(true), "user": user }));
        }
        "get" => {
            let e = v.get(m["id"].as_u64().unwrap_or(0)).ok_or(Fail::Locked)?;
            return Ok(json!({ "id": e.id, "site": e.site, "user": e.user, "pass": e.pass }));
        }
        "save" => {
            let id = m["id"].as_u64().filter(|i| *i != 0);
            let site = str(m, "site").trim();
            let site = if site.contains("://") { site.to_string() } else { format!("https://{site}") };
            // An edit can leave the password as it was.
            let kept = id.and_then(|i| v.get(i)).map(|e| Zeroizing::new(e.pass.clone()));
            let pass = Zeroizing::new(str(m, "pass").to_string());
            let pass = if pass.is_empty() { kept.unwrap_or(pass) } else { pass };
            v.save(id, &site, str(m, "user").trim(), &pass, now_secs())?;
        }
        "remove" => v.remove(m["id"].as_u64().unwrap_or(0))?,
        "never" => v.set_never(str(m, "site"), m["on"] == true)?,
        "backup" => return Ok(json!({ "file": B64.encode(v.backup(str(m, "password"))?) })),
        "restore" => {
            let file = Zeroizing::new(B64.decode(str(m, "file")).map_err(|_| Fail::Damaged)?);
            let n = v.restore(&file, str(m, "password"))?;
            let mut s = state(v);
            s["restored"] = n.into();
            return Ok(s);
        }
        "start_over" if !v.is_open() => v.start_over()?,
        _ => return Err(Fail::Locked),
    }
    Ok(state(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, because there's one vault.
    #[test]
    fn a_whole_life() {
        let dir = std::env::temp_dir().join(format!("jb-android-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("passwords.json");
        let ask = |m: Value| -> Value { serde_json::from_str(&answer(&m.to_string())).unwrap() };
        let key = B64.encode([7u8; 32]);

        assert!(ask(json!({"do": "state"}))["error"].is_string());
        assert!(serde_json::from_str::<Value>(&answer("nonsense")).unwrap()["error"].is_string());
        assert_eq!(ask(json!({"do": "load", "path": path}))["state"], "none");
        assert_eq!(ask(json!({"do": "site", "url": "https://Bank.example:443/x"}))["site"], "https://bank.example");
        assert!(ask(json!({"do": "site", "url": "http://bank.example/"}))["site"].is_null());
        assert_eq!(ask(json!({"do": "offer", "site": "https://a.example", "user": "jo", "pass": "p"}))["offer"], true);
        assert!(ask(json!({"do": "save", "site": "a.example", "user": "jo", "pass": "p"}))["error"].is_string());
        assert!(ask(json!({"do": "create", "id": Vault::new_id(), "key": "short", "sealed": "s"}))["error"].is_string());
        assert_eq!(ask(json!({"do": "create", "id": Vault::new_id(), "key": key, "sealed": "s"}))["state"], "open");
        assert!(ask(json!({"do": "create", "id": Vault::new_id(), "key": key, "sealed": "s"}))["error"].is_string());

        let s = ask(json!({"do": "save", "site": "a.example", "user": " jo ", "pass": "pass one"}));
        assert_eq!((s["list"][0]["site"].as_str(), s["list"][0]["user"].as_str()), (Some("https://a.example"), Some("jo")));
        assert!(!s.to_string().contains("pass one"));
        let id = s["list"][0]["id"].clone();
        assert_eq!(ask(json!({"do": "get", "id": id}))["pass"], "pass one");
        assert_eq!(ask(json!({"do": "offer", "site": "https://a.example", "user": "", "pass": "two"})), json!({"offer": true, "update": true, "user": "jo"}));
        // Renamed, with the password left as it was.
        ask(json!({"do": "save", "id": id, "site": "https://a.example", "user": "ann@mail", "pass": ""}));
        assert_eq!(ask(json!({"do": "get", "id": id}))["pass"], "pass one");
        assert_eq!(ask(json!({"do": "never", "site": "https://b.example", "on": true}))["never"], json!(["https://b.example"]));
        assert!(ask(json!({"do": "start_over"}))["error"].is_string());

        assert!(ask(json!({"do": "backup", "password": "short"}))["error"].is_string());
        let file = ask(json!({"do": "backup", "password": "backup words"}))["file"].clone();
        assert_eq!(ask(json!({"do": "remove", "id": id}))["list"], json!([]));
        assert!(ask(json!({"do": "restore", "file": file, "password": "wrong words"}))["error"].is_string());
        assert_eq!(ask(json!({"do": "restore", "file": file, "password": "backup words"}))["restored"], 1);

        // The next start.
        let s = ask(json!({"do": "load", "path": path}));
        assert_eq!((s["state"].as_str(), s["sealed"].as_str(), s["list"].as_array().unwrap().len()), (Some("closed"), Some("s"), 0));
        assert!(ask(json!({"do": "get", "id": id}))["error"].is_string());
        assert_eq!(ask(json!({"do": "open", "key": key}))["list"][0]["user"], "ann@mail");
        assert!(!std::fs::read_to_string(&path).unwrap().contains("ann@mail"));
        std::fs::write(&path, "{").unwrap();
        std::fs::remove_file(path.with_extension("bak")).unwrap();
        assert_eq!(ask(json!({"do": "load", "path": path}))["state"], "damaged");
        assert_eq!(ask(json!({"do": "start_over"}))["state"], "none");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
