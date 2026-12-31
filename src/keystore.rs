//! Keeps the key for the saved passwords with the system, so there's nothing to type.
//!
//! * Linux: the Secret Service (KWallet, GNOME Keyring), through libsecret, which WebKitGTK
//!   already needs. The key lives there; our file only has its name.
//! * Windows: DPAPI. The key is in our file, encrypted so that only this Windows user can open it.
//!
//! Either keeps the passwords from someone with the disk or another account. Neither keeps them
//! from a program running as you: that's what a master password is for, while it's locked.
//!
//! These can wait for the user (KWallet may ask for its own password), so never call them on the
//! main thread.

use crate::vault::{new_key, Key};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trouble {
    /// There's no keystore, or it was closed or refused.
    Unavailable,
    /// The keystore works but didn't give us our key: a new wallet, another Windows user, or
    /// (KWallet doesn't tell these apart) the user closed its question.
    NoKey,
}

/// Make a key and hand it to the system. Read back before it's trusted with anything.
pub fn create(id: &str) -> Result<(Key, String), Trouble> {
    let key = new_key();
    let sealed = imp::put(id, &key)?;
    match open(id, &sealed) {
        Ok(k) if *k == *key => Ok((key, sealed)),
        _ => Err(Trouble::Unavailable),
    }
}

pub fn open(id: &str, sealed: &str) -> Result<Key, Trouble> {
    let start = std::time::Instant::now();
    let r = imp::get(id, sealed);
    // A keystore that's only just started may not have everything ready. But if it took a while,
    // it was asking the user, and this is their answer.
    if cfg!(target_os = "linux") && r == Err(Trouble::NoKey) && start.elapsed().as_millis() < 400 {
        std::thread::sleep(std::time::Duration::from_millis(600));
        return imp::get(id, sealed);
    }
    r
}

/// Called when a master password takes over.
pub fn forget(id: &str) {
    imp::forget(id);
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use gtk::glib::ffi as g;
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::ptr::{null, null_mut};

    #[repr(C)]
    struct Attribute {
        name: *const c_char,
        kind: c_int, // 0: string
    }

    #[repr(C)]
    struct Schema {
        name: *const c_char,
        flags: c_int,
        attributes: [Attribute; 32],
        reserved: c_int,
        reserved_more: [*mut c_void; 7],
    }

    type Store = unsafe extern "C" fn(*const Schema, *mut g::GHashTable, *const c_char, *const c_char, *const c_char, *mut c_void, *mut *mut g::GError) -> g::gboolean;
    type Lookup = unsafe extern "C" fn(*const Schema, *mut g::GHashTable, *mut c_void, *mut *mut g::GError) -> *mut c_char;
    type Clear = unsafe extern "C" fn(*const Schema, *mut g::GHashTable, *mut c_void, *mut *mut g::GError) -> g::gboolean;
    type Free = unsafe extern "C" fn(*mut c_char);

    fn function(name: &CStr) -> Option<*mut c_void> {
        // Loaded by name so that Jumpbox still starts if it's missing. Never unloaded.
        let lib = unsafe { libc::dlopen(c"libsecret-1.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        let f = if lib.is_null() { null_mut() } else { unsafe { libc::dlsym(lib, name.as_ptr()) } };
        (!f.is_null()).then_some(f)
    }

    /// Calls `f` with the description of our entry. Everything it points to outlives the call.
    fn with_entry<T>(id: &str, f: impl FnOnce(*const Schema, *mut g::GHashTable) -> T) -> T {
        let mut s = Schema {
            name: c"io.github.jumpy224.Jumpbox".as_ptr(),
            flags: 0,
            attributes: std::array::from_fn(|_| Attribute { name: null(), kind: 0 }),
            reserved: 0,
            reserved_more: [null_mut(); 7],
        };
        s.attributes[0].name = c"vault".as_ptr();
        let id = CString::new(id).unwrap_or_default();
        unsafe {
            let t = g::g_hash_table_new(Some(g::g_str_hash), Some(g::g_str_equal));
            g::g_hash_table_insert(t, c"vault".as_ptr() as *mut c_void, id.as_ptr() as *mut c_void);
            let r = f(&s, t);
            g::g_hash_table_unref(t);
            r
        }
    }

    /// True if there was an error, which is freed.
    fn failed(e: *mut g::GError) -> bool {
        if e.is_null() {
            return false;
        }
        unsafe {
            eprintln!("jumpbox: keyring: {}", CStr::from_ptr((*e).message).to_string_lossy());
            g::g_error_free(e);
        }
        true
    }

    pub fn put(id: &str, key: &Key) -> Result<String, Trouble> {
        let f: Store = unsafe { std::mem::transmute(function(c"secret_password_storev_sync").ok_or(Trouble::Unavailable)?) };
        let mut text = Zeroizing::new(B64.encode(key.as_ref()).into_bytes());
        text.push(0);
        with_entry(id, |s, t| {
            let mut e = null_mut();
            let ok = unsafe { f(s, t, null(), c"Jumpbox passwords".as_ptr(), text.as_ptr().cast(), null_mut(), &mut e) };
            if failed(e) || ok == 0 { Err(Trouble::Unavailable) } else { Ok(String::new()) }
        })
    }

    pub fn get(id: &str, _: &str) -> Result<Key, Trouble> {
        let (Some(f), Some(free)) = (function(c"secret_password_lookupv_sync"), function(c"secret_password_free")) else {
            return Err(Trouble::Unavailable);
        };
        let (f, free): (Lookup, Free) = unsafe { (std::mem::transmute(f), std::mem::transmute(free)) };
        with_entry(id, |s, t| {
            let mut e = null_mut();
            let p = unsafe { f(s, t, null_mut(), &mut e) };
            if failed(e) {
                return Err(Trouble::Unavailable);
            }
            if p.is_null() {
                return Err(Trouble::NoKey);
            }
            let raw = unsafe { B64.decode(CStr::from_ptr(p).to_bytes()) }.map(Zeroizing::new);
            unsafe { free(p) }; // wipes it
            let raw = raw.map_err(|_| Trouble::NoKey)?;
            Ok(Zeroizing::new(raw.as_slice().try_into().map_err(|_| Trouble::NoKey)?))
        })
    }

    pub fn forget(id: &str) {
        if let Some(f) = function(c"secret_password_clearv_sync") {
            let f: Clear = unsafe { std::mem::transmute(f) };
            with_entry(id, |s, t| {
                let mut e = null_mut();
                unsafe { f(s, t, null_mut(), &mut e) };
                failed(e);
            });
        }
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    use zeroize::Zeroize;

    fn blob(b: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 }
    }

    /// Copy what Windows allocated for us, then wipe and free it.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        let s = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let v = Zeroizing::new(s.to_vec());
        s.zeroize();
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        v
    }

    pub fn put(id: &str, key: &Key) -> Result<String, Trouble> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptProtectData(&blob(key.as_ref()), None, Some(&blob(id.as_bytes())), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
                .map_err(|_| Trouble::Unavailable)?;
            Ok(B64.encode(&*take(out)))
        }
    }

    pub fn get(id: &str, sealed: &str) -> Result<Key, Trouble> {
        let sealed = B64.decode(sealed).map_err(|_| Trouble::NoKey)?;
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(&blob(&sealed), None, Some(&blob(id.as_bytes())), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
                .map_err(|_| Trouble::NoKey)?;
            Ok(Zeroizing::new(take(out).as_slice().try_into().map_err(|_| Trouble::NoKey)?))
        }
    }

    pub fn forget(_: &str) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a real keystore: always there on Windows, and on Linux only when asked for
    /// (JB_KEYRING=1, inside dbus-run-session with a keyring unlocked).
    #[test]
    fn the_system_keeps_the_key() {
        if cfg!(not(windows)) && std::env::var_os("JB_KEYRING").is_none() {
            return;
        }
        let (a, b) = (crate::vault::Vault::new_id(), crate::vault::Vault::new_id());
        let (key, sealed) = create(&a).unwrap();
        assert!(*open(&a, &sealed).unwrap() == *key);
        assert!(!sealed.contains(&key.iter().map(|b| format!("{b:02x}")).collect::<String>()));
        assert_eq!(open(&b, &sealed).err(), Some(Trouble::NoKey), "another vault's name doesn't open it");
        let (key_b, sealed_b) = create(&b).unwrap();
        assert!(*key != *key_b && *open(&a, &sealed).unwrap() == *key, "two don't get mixed up");
        forget(&a);
        if cfg!(not(windows)) {
            assert_eq!(open(&a, &sealed).err(), Some(Trouble::NoKey));
        }
        assert!(*open(&b, &sealed_b).unwrap() == *key_b);
        forget(&b);
        if cfg!(windows) {
            assert_eq!(open(&b, "AAAA").err(), Some(Trouble::NoKey));
            assert_eq!(open(&b, "not base64!").err(), Some(Trouble::NoKey));
        }
    }

    #[test]
    fn no_keystore_is_not_a_crash() {
        if cfg!(windows) || std::env::var_os("JB_KEYRING").is_some() {
            return;
        }
        assert_eq!(create("x").err(), Some(Trouble::Unavailable));
        assert_eq!(open("x", "").err(), Some(Trouble::Unavailable));
        forget("x");
    }
}
