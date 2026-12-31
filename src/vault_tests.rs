use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

const MASTER: &str = "correct horse battery";
const SITE: &str = "https://bank.example";
const PASS: &str = "hunter2-\"'\\<&>\u{1F511}é\u{0}\n";

/// A folder of its own for each test, removed afterwards.
struct Dir(PathBuf);
impl Dir {
    fn new() -> Dir {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("jb-vault-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
    fn file(&self) -> PathBuf {
        self.0.join("passwords.json")
    }
    fn load(&self) -> Vault {
        Vault::load(self.file())
    }
    fn names(&self) -> Vec<String> {
        let mut n: Vec<_> = fs::read_dir(&self.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One with a system key, which is quick to open.
fn system(d: &Dir) -> (Vault, Key) {
    let (mut v, key) = (d.load(), new_key());
    v.protect_with_system(Vault::new_id(), key.clone(), String::new()).ok().unwrap();
    v.save(None, SITE, "jo", PASS, 100).ok().unwrap();
    (v, key)
}

fn dump(v: &Vault) -> Vec<(String, String, String)> {
    v.entries().iter().map(|e| (e.site.clone(), e.user.clone(), e.pass.clone())).collect()
}

fn jo(pass: &str) -> Vec<(String, String, String)> {
    vec![(SITE.into(), "jo".into(), pass.into())]
}

fn fails(r: Result<(), Fail>) -> Option<Fail> {
    r.err()
}

#[test]
fn opens_again_with_the_right_key_only() {
    let d = Dir::new();
    let (_, key) = system(&d);
    let mut v = d.load();
    assert!(v.exists() && !v.is_open() && !v.has_master() && v.entries().is_empty());
    assert_eq!(fails(v.save(None, SITE, "x", "y", 1)), Some(Fail::Locked));
    assert_eq!(fails(v.open_with_key(new_key())), Some(Fail::Damaged));
    assert_eq!(fails(v.save(None, SITE, "x", "y", 1)), Some(Fail::Damaged), "and it isn't written over");
    assert_eq!(fails(v.open_with_key(key)), None);
    assert_eq!(dump(&v), jo(PASS));
    v.lock();
    assert!(!v.is_open() && v.entries().is_empty());
}

#[test]
fn master_password() {
    let d = Dir::new();
    let mut v = d.load();
    assert_eq!(fails(v.protect_with_password("too short")), Some(Fail::TooShort));
    assert!(d.names().is_empty(), "nothing written");
    v.protect_with_password(MASTER).ok().unwrap();
    v.save(None, SITE, "jo", PASS, 1).ok().unwrap();
    let mut v = d.load();
    assert!(v.has_master() && v.system_key().is_none());
    for wrong in ["", "Correct horse battery", "correct horse battery ", "correct horse batter"] {
        assert_eq!(fails(v.open_with_password(wrong)), Some(Fail::WrongPassword), "{wrong:?}");
        assert!(!v.is_open() && v.broken.is_none(), "can be tried again");
    }
    v.open_with_password(MASTER).ok().unwrap();
    assert_eq!(dump(&v), jo(PASS));
}

#[test]
fn nothing_readable_on_disk() {
    let d = Dir::new();
    let mut v = d.load();
    v.protect_with_password(MASTER).ok().unwrap();
    for i in 0..5 {
        v.save(None, "https://very-private-site.example", &format!("someuser{i}"), "PLAINTEXTPASS", 1).ok().unwrap();
    }
    v.set_never("https://never-site.example", true).ok().unwrap();
    fs::write(d.0.join("backup"), v.backup("another long password").ok().unwrap()).unwrap();
    assert_eq!(d.names(), ["backup", "passwords.bak", "passwords.json"]);
    for n in d.names() {
        let raw = fs::read(d.0.join(&n)).unwrap();
        let mut looks = vec![raw.clone()];
        // And inside the base64.
        let j: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        for k in ["key", "data"] {
            looks.push(B64.decode(j[k].as_str().unwrap()).unwrap());
        }
        for secret in ["PLAINTEXT", "someuser", "private-site", "never-site", MASTER, "horse", "another long"] {
            for l in &looks {
                assert!(!l.windows(secret.len()).any(|w| w == secret.as_bytes()), "{secret} in {n}");
            }
        }
    }
}

#[test]
fn the_size_gives_little_away() {
    let d = Dir::new();
    let (mut v, _) = system(&d);
    let size = |d: &Dir| fs::metadata(d.file()).unwrap().len();
    let before = size(&d);
    v.save(None, SITE, "someone-else", &"x".repeat(200), 1).ok().unwrap();
    assert_eq!(before, size(&d));
}

#[test]
fn never_the_same_twice() {
    let d = Dir::new();
    let (mut v, _) = system(&d);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..200 {
        v.save(None, SITE, "jo", PASS, 1).ok().unwrap();
        let f: File = serde_json::from_slice(&fs::read(d.file()).unwrap()).unwrap();
        assert!(seen.insert(B64.decode(&f.data).unwrap()[..24].to_vec()), "a nonce was used again");
    }
}

#[test]
fn every_changed_byte_is_noticed() {
    let d = Dir::new();
    let (v, key) = system(&d);
    let backup = v.backup(MASTER).ok().unwrap();
    // The system-key file, all the way through: flip each byte in turn.
    let good = fs::read(d.file()).unwrap();
    let _ = fs::remove_file(d.file().with_extension("bak"));
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 1;
        fs::write(d.file(), &bad).unwrap();
        let mut v = d.load();
        if v.broken.is_none() && v.open_with_key(key.clone()).is_ok() {
            // Only layout can change without changing the meaning.
            assert_eq!(dump(&v), jo(PASS), "byte {i}");
            assert!(good[i].is_ascii_whitespace(), "byte {i} ({:?}) changed and nobody noticed", good[i] as char);
        }
    }
    // A backup is slow to open on purpose, so change each field instead.
    let f: File = serde_json::from_slice(&backup).unwrap();
    let k = f.kdf.clone().unwrap();
    let with = |g: &dyn Fn(&mut File)| {
        let mut f = f.clone();
        g(&mut f);
        serde_json::to_vec(&f).unwrap()
    };
    let flip = |s: &str| {
        let mut b = B64.decode(s).unwrap();
        *b.last_mut().unwrap() ^= 1;
        B64.encode(b)
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("id", with(&|f| f.id = Vault::new_id())),
        ("lock", with(&|f| f.lock = "system".into())),
        ("weaker m", with(&|f| f.kdf = Some(Kdf { m: 8192, ..k.clone() }))),
        ("weaker t", with(&|f| f.kdf = Some(Kdf { t: 1, ..k.clone() }))),
        ("salt", with(&|f| f.kdf = Some(Kdf { salt: flip(&k.salt), ..k.clone() }))),
        ("key", with(&|f| f.key = flip(&f.key))),
        ("data", with(&|f| f.data = flip(&f.data))),
        ("swapped", with(&|f| std::mem::swap(&mut f.key, &mut f.data))),
    ];
    let mut v = v;
    for (what, bytes) in cases {
        assert!(v.restore(&bytes, MASTER).is_err(), "{what}");
        assert_eq!(dump(&v), jo(PASS));
    }
    assert_eq!(v.restore(&backup, MASTER).ok(), Some(0));
}

#[test]
fn a_file_cannot_ask_for_the_moon() {
    // Memory and time limits, checked before any work is done.
    let d = Dir::new();
    let (mut v, _) = system(&d);
    let f: File = serde_json::from_slice(&v.backup(MASTER).ok().unwrap()).unwrap();
    let start = std::time::Instant::now();
    for (m, t, p) in [(u32::MAX, 3, 1), (2 << 20, 3, 1), (65536, u32::MAX, 1), (65536, 3, 200), (0, 3, 1), (65536, 0, 1), (65536, 3, 0), (1, 1, 1)] {
        let mut f = f.clone();
        f.kdf = Some(Kdf { m, t, p, salt: f.kdf.clone().unwrap().salt });
        assert_eq!(v.restore(&serde_json::to_vec(&f).unwrap(), MASTER).err(), Some(Fail::Damaged));
    }
    assert!(start.elapsed().as_millis() < 500);
}

#[test]
fn rubbish_is_refused_and_kept() {
    let d = Dir::new();
    let long = "[".repeat(100_000);
    for junk in ["", "{}", "null", "[]", "\u{0}", "{\"jumpbox_passwords\":1}", "{\"jumpbox_passwords\":1,\"id\":\"../../x\",\"lock\":\"system\",\"key\":\"\",\"data\":\"\"}", &long] {
        fs::write(d.file(), junk).unwrap();
        let mut v = d.load();
        assert_eq!(v.broken, Some(Fail::Damaged), "{junk:.40}");
        assert!(v.exists());
        assert!(v.protect_with_system(Vault::new_id(), new_key(), String::new()).is_err());
        assert!(v.protect_with_password(MASTER).is_err());
        assert!(v.save(None, SITE, "a", "b", 1).is_err());
        assert_eq!(fs::read_to_string(d.file()).unwrap(), junk, "left exactly as it was");
    }
    fs::write(d.file(), "{\"jumpbox_passwords\":2,\"future\":true}").unwrap();
    let mut v = d.load();
    assert_eq!(v.broken, Some(Fail::TooNew));
    assert!(v.protect_with_password(MASTER).is_err());
    // Starting over is allowed, but still destroys nothing.
    v.start_over().ok().unwrap();
    assert!(!v.exists());
    v.protect_with_system(Vault::new_id(), new_key(), String::new()).ok().unwrap();
    assert_eq!(d.names(), ["passwords.json", "passwords.old1.json"]);
}

#[test]
fn survives_being_cut_off_at_any_point() {
    let d = Dir::new();
    let (mut v, key) = system(&d);
    v.save(None, SITE, "jo", "second", 2).ok().unwrap();
    let (now, before) = (fs::read(d.file()).unwrap(), fs::read(d.file().with_extension("bak")).unwrap());
    // A disk that lost the end of the file (or all of it): the copy from before is used.
    for cut in [0, 1, now.len() / 2, now.len() - 2] {
        fs::write(d.file(), &now[..cut]).unwrap();
        fs::write(d.file().with_extension("bak"), &before).unwrap();
        let mut v = d.load();
        v.open_with_key(key.clone()).ok().unwrap();
        assert!(v.recovered);
        assert_eq!(dump(&v), jo(PASS));
        // Carrying on from there keeps both the good copy and the damaged one.
        v.save(None, SITE, "jo", "third", 3).ok().unwrap();
        assert!(!v.recovered);
        assert_eq!(fs::read(d.file().with_extension("damaged")).unwrap(), &now[..cut]);
        assert_eq!(fs::read(d.file().with_extension("bak")).unwrap(), before);
        let mut v = d.load();
        v.open_with_key(key.clone()).ok().unwrap();
        assert_eq!(dump(&v), jo("third"));
        let _ = fs::remove_file(d.file().with_extension("damaged"));
    }
    // Damage inside the encrypted part only shows once it's opened.
    let mut f: File = serde_json::from_slice(&now).unwrap();
    f.data.replace_range(100..104, "AAAA");
    fs::write(d.file(), serde_json::to_vec(&f).unwrap()).unwrap();
    fs::write(d.file().with_extension("bak"), &before).unwrap();
    let mut v = d.load();
    v.open_with_key(key.clone()).ok().unwrap();
    assert!(v.recovered && dump(&v) == jo(PASS));
    // Killed half way through writing: a leftover ".tmp" is ignored and doesn't get in the way.
    fs::write(d.file(), &now).unwrap();
    fs::write(d.file().with_extension("tmp"), "half a fi").unwrap();
    let mut v = d.load();
    v.open_with_key(key.clone()).ok().unwrap();
    assert_eq!(dump(&v), jo("second"));
    v.save(None, SITE, "jo", "fourth", 4).ok().unwrap();
    // Killed between the two renames: only ".bak" is there.
    fs::rename(d.file(), d.file().with_extension("bak")).unwrap();
    let mut v = d.load();
    v.open_with_key(key).ok().unwrap();
    assert_eq!(dump(&v), jo("fourth"));
}

#[cfg(unix)]
#[test]
fn a_full_or_read_only_disk_changes_nothing() {
    let d = Dir::new();
    let (mut v, key) = system(&d);
    let before = fs::read(d.file()).unwrap();
    // A folder in the way of the temporary file fails for root too, unlike permissions.
    fs::create_dir(d.file().with_extension("tmp")).unwrap();
    assert_eq!(fails(v.save(None, SITE, "jo", "new", 2)), Some(Fail::Disk));
    assert_eq!(fails(v.protect_with_password(MASTER)), Some(Fail::Disk));
    assert_eq!(dump(&v), jo(PASS), "memory still agrees with the disk");
    assert!(!v.has_master());
    assert_eq!(fs::read(d.file()).unwrap(), before);
    fs::remove_dir(d.file().with_extension("tmp")).unwrap();
    v.save(None, SITE, "jo", "new", 2).ok().unwrap();
    let mut v = d.load();
    v.open_with_key(key).ok().unwrap();
    assert_eq!(dump(&v), jo("new"));
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt;
    let d = Dir::new();
    let (mut v, _) = system(&d);
    v.save(None, SITE, "b", "c", 1).ok().unwrap();
    for n in d.names() {
        assert_eq!(fs::metadata(d.0.join(&n)).unwrap().permissions().mode() & 0o777, 0o600, "{n}");
    }
}

#[test]
fn changing_the_lock_ends_the_old_one() {
    let d = Dir::new();
    let (mut v, old_key) = system(&d);
    v.save(None, SITE, "jo", "second", 2).ok().unwrap();
    v.protect_with_password(MASTER).ok().unwrap();
    // No copy is left that the old key opens.
    assert_eq!(d.names(), ["passwords.json"]);
    assert!(d.load().open_with_key(old_key.clone()).is_err());
    let one = fs::read(d.file()).unwrap();
    v.protect_with_password("a different password").ok().unwrap();
    v.save(None, SITE, "jo", "after the change", 3).ok().unwrap();
    let mut w = d.load();
    assert_eq!(fails(w.open_with_password(MASTER)), Some(Fail::WrongPassword));
    w.open_with_password("a different password").ok().unwrap();
    assert_eq!(dump(&w), jo("after the change"));
    // Someone who kept the old file and knew the old password has the old key. It's no use now.
    let f = File::parse(&one).ok().unwrap();
    let leaked = f.unlock(MASTER).ok().unwrap();
    assert!(d.load().open_with_key(leaked).is_err());
    // It can't be changed while locked.
    w.lock();
    assert_eq!(fails(w.protect_with_password("yet another one!")), Some(Fail::Locked));
    assert_eq!(fails(w.protect_with_system(Vault::new_id(), new_key(), String::new())), Some(Fail::Locked));
}

#[test]
fn sites_match_exactly() {
    let d = Dir::new();
    let (mut v, _) = system(&d);
    v.save(None, "https://Bank.example:443/login?next=/#x", "jo", "p", 200).ok().unwrap();
    assert_eq!(dump(&v), jo("p"), "same site, same user: updated, not added");
    for other in [
        "http://bank.example", "https://bank.example:8443", "https://www.bank.example", "https://login.bank.example",
        "https://bank.example.evil.example", "https://evil-bank.example", "https://bank.example@evil.example",
        "https://bank.example.", "https://bаnk.example" /* Cyrillic а */, "https://bank。example.evil.example",
        "", "null", "about:blank", "data:text/html,x", "file:///bank.example", "blob:https://bank.example/x", "jumpbox://passwords",
    ] {
        let s = site_for(other).unwrap_or_default();
        assert!(v.for_site(&s).is_empty(), "{other} became {s}");
    }
    // Browsers read a backslash as a slash, so this really is the bank.
    assert_eq!(site_for("https://bank.example\\@evil.example").as_deref(), Some(SITE));
    assert_eq!(v.for_site(SITE).len(), 1);
}

#[test]
fn only_encrypted_sites_or_this_computer() {
    for ok in ["https://a.example", "http://localhost:3000", "http://127.0.0.1:8080", "http://[::1]", "https://192.168.1.4:8006"] {
        assert_eq!(site_for(ok).as_deref(), Some(ok));
    }
    for no in ["http://a.example", "http://192.168.1.4", "http://nas.local", "http://localhost.evil.example", "http://127.0.0.1.evil.example", "http://jumpbox.settings/", "ftp://a.example"] {
        assert_eq!(site_for(no), None, "{no}");
    }
    let d = Dir::new();
    let (mut v, _) = system(&d);
    assert_eq!(fails(v.save(None, "http://a.example", "a", "b", 1)), Some(Fail::BadSite));
}

#[test]
fn editing_and_removing() {
    let d = Dir::new();
    let (mut v, key) = system(&d);
    v.save(None, SITE, "al", "2", 1).ok().unwrap();
    v.save(None, "https://b.example", "jo", "3", 1).ok().unwrap();
    let id = |v: &Vault, u: &str| v.entries().iter().find(|e| e.user == u && e.site == SITE).unwrap().id;
    let (jo_id, al) = (id(&v, "jo"), id(&v, "al"));
    // Rename "al" to "jo": there can only be one of those.
    v.save(Some(al), SITE, "jo", "merged", 9).ok().unwrap();
    assert_eq!(v.for_site(SITE).iter().map(|e| (e.id, &*e.pass)).collect::<Vec<_>>(), [(al, "merged")]);
    assert!(v.get(jo_id).is_none());
    // An id that's gone is a new entry, not someone else's.
    v.save(Some(999), SITE, "zoe", "z", 1).ok().unwrap();
    assert_eq!(v.entries().len(), 3);
    v.remove(al).ok().unwrap();
    v.remove(al).ok().unwrap();
    assert_eq!(v.entries().len(), 2);
    assert_eq!(fails(v.save(None, SITE, "a", "", 1)), Some(Fail::TooLong));
    assert_eq!(fails(v.save(None, SITE, &"a".repeat(501), "b", 1)), Some(Fail::TooLong));
    assert_eq!(fails(v.save(None, SITE, "a", &"b".repeat(2001), 1)), Some(Fail::TooLong));
    v.set_never(SITE, true).ok().unwrap();
    v.set_never(SITE, true).ok().unwrap();
    assert_eq!(v.never(), [SITE]);
    v.set_never(SITE, false).ok().unwrap();
    let mut again = d.load();
    again.open_with_key(key).ok().unwrap();
    assert_eq!(dump(&again), dump(&v));
    assert!(again.never().is_empty());
}

#[test]
fn backups_move_between_computers() {
    let (a, b) = (Dir::new(), Dir::new());
    let (v, _) = system(&a);
    assert_eq!(v.backup("short").err(), Some(Fail::TooShort));
    let file = v.backup(MASTER).ok().unwrap();
    let mut w = b.load();
    w.protect_with_password("the other computer").ok().unwrap();
    w.save(None, SITE, "jo", "older", 50).ok().unwrap();
    w.save(None, SITE, "al", "kept", 50).ok().unwrap();
    assert_eq!(w.restore(&file, "wrong password").err(), Some(Fail::WrongPassword));
    assert_eq!(w.restore(&file, MASTER).ok(), Some(1));
    assert_eq!(w.for_site(SITE).iter().map(|e| &*e.pass).collect::<Vec<_>>(), [PASS, "kept"]);
    // An older backup doesn't bring an old password back.
    w.save(None, SITE, "jo", "newest", 999).ok().unwrap();
    assert_eq!(w.restore(&file, MASTER).ok(), Some(0));
    assert_eq!(w.for_site(SITE)[0].pass, "newest");
    let ids: std::collections::HashSet<_> = w.entries().iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), w.entries().len());
    // Locked, there's nothing to back up, and a system-locked file isn't a backup.
    assert!(w.restore(&fs::read(a.file()).unwrap(), MASTER).is_err());
    w.lock();
    assert_eq!(w.backup(MASTER).err(), Some(Fail::Locked));
    assert_eq!(w.restore(&file, MASTER).err(), Some(Fail::Locked));
}

#[test]
fn a_hostile_backup_adds_nothing_odd() {
    let (d, mut evil) = (Dir::new(), Data::default());
    let (mut v, _) = system(&d);
    for (i, site) in ["http://a.example", "https://A.example", "https://a.example/", "javascript:alert(1)", "<img src=x>", ""].iter().enumerate() {
        evil.entries.push(Entry { id: i as u64, site: site.to_string(), user: "u".into(), pass: "p".into(), updated: u64::MAX });
    }
    evil.entries.push(Entry { id: 1, site: "https://a.example".into(), user: "u".repeat(9999), pass: "p".into(), updated: 1 });
    evil.never.push("<script>".into());
    let (mut f, key) = File::with_password(Vault::new_id(), MASTER).ok().unwrap();
    f.put(&key, &evil);
    assert_eq!(v.restore(&serde_json::to_vec(&f).unwrap(), MASTER).ok(), Some(0));
    assert_eq!(dump(&v), jo(PASS));
    assert!(v.never().is_empty());
}

/// A made-up mix of every operation, checked against a plain list, reopening as it goes.
#[test]
fn a_long_random_session() {
    let d = Dir::new();
    let (mut v, mut key) = system(&d);
    let mut plain: Vec<(String, String, String)> = jo(PASS);
    let mut seed = 0x9e3779b97f4a7c15u64;
    let mut r = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for step in 0..1500 {
        let (site, user) = (format!("https://s{}.example", r(6)), format!("u{}", r(4)));
        match r(10) {
            0..=4 => {
                let pass = format!("p{step}");
                v.save(None, &site, &user, &pass, step).ok().unwrap();
                match plain.iter_mut().find(|e| e.0 == site && e.1 == user) {
                    Some(e) => e.2 = pass,
                    None => plain.push((site, user, pass)),
                }
            }
            5 | 6 if !v.entries().is_empty() => {
                let i = r(v.entries().len() as u64) as usize;
                v.remove(v.entries()[i].id).ok().unwrap();
                plain.remove(i);
            }
            7 => {
                key = new_key();
                v.protect_with_system(Vault::new_id(), key.clone(), String::new()).ok().unwrap();
            }
            _ => {
                v = d.load();
                assert!(!v.recovered && v.broken.is_none());
                v.open_with_key(key.clone()).ok().unwrap();
            }
        }
        assert_eq!(dump(&v), plain, "step {step}");
    }
}

/// Written for tests/vault_check.py, which opens it with other people's code.
#[test]
fn write_a_sample() {
    let Ok(to) = std::env::var("JB_VAULT_SAMPLE") else { return };
    let d = Dir::new();
    let (v, _) = system(&d);
    fs::write(to, v.backup(MASTER).ok().unwrap()).unwrap();
}

#[test]
fn what_to_offer() {
    let d = Dir::new();
    let mut v = Vault::load(d.file());
    v.protect_with_system(Vault::new_id(), new_key(), String::new()).unwrap();
    let offer = |v: &Vault, user: &str, pass: &str| {
        let mut u = user.to_string();
        (v.offer(SITE, &mut u, pass), u)
    };
    assert_eq!(offer(&v, "jo", "one"), (Some(false), "jo".into()));
    v.save(None, SITE, "jo", "one", 1).unwrap();
    assert_eq!(offer(&v, "jo", "one").0, None);
    assert_eq!(offer(&v, "jo", "two").0, Some(true));
    assert_eq!(offer(&v, "", "two"), (Some(true), "jo".into()));
    assert_eq!(offer(&v, "ann", "one").0, Some(false));
    v.save(None, SITE, "ann", "one", 1).unwrap();
    assert_eq!(offer(&v, "", "two"), (Some(false), "".into()));
    v.set_never(SITE, true).unwrap();
    assert_eq!(offer(&v, "ann", "two").0, None);
}
