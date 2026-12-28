//! Linux: network-level ad blocking through WebKit's own content blocker.
//!
//! WebKitGTK has no per-request hook, but it can enforce a compiled rule list inside its
//! network path. `shield` converts the filter lists to WebKit's JSON format on a worker
//! thread; this module compiles them (a few seconds, off the main thread, once per list
//! update), keeps the result on disk so later starts load it instantly, and attaches it to
//! each tab. Sites on the allowlist get the filter detached for as long as they're open.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;
use webkit2gtk::ffi;
use webkit2gtk::gio;
use webkit2gtk::glib::{self, translate::*};
use webkit2gtk::WebViewExt;

type Done = Box<dyn FnOnce(Result<usize, String>)>;

pub struct NetFilter {
    dir: PathBuf,
    store: *mut ffi::WebKitUserContentFilterStore,
    filters: Vec<*mut ffi::WebKitUserContentFilter>,
    /// The HTTPS-only rules, attached to every tab while that setting is on.
    https: Option<*mut ffi::WebKitUserContentFilter>,
    /// Bumped whenever the filters change, so tabs know theirs are out of date.
    generation: u64,
    /// Per tab: (ad filters attached, generation they came from).
    applied: HashMap<u64, (bool, u64)>,
}

struct Job {
    owner: Rc<RefCell<NetFilter>>,
    /// (identifier, rules). Without rules the stored copy is loaded instead of compiled.
    todo: VecDeque<(CString, Option<String>)>,
    got: Vec<*mut ffi::WebKitUserContentFilter>,
    install: fn(&mut NetFilter, Vec<*mut ffi::WebKitUserContentFilter>),
    done: Done,
}

fn ident(i: usize) -> CString {
    CString::new(format!("net-{i}")).expect("no NUL in identifier")
}

impl NetFilter {
    pub fn new(adblock_dir: &Path) -> Rc<RefCell<Self>> {
        let dir = adblock_dir.join("webkit");
        let _ = std::fs::create_dir_all(&dir);
        let path = CString::new(dir.to_string_lossy().as_bytes()).unwrap_or_default();
        // SAFETY: `path` is a valid C string for the duration of the call.
        let store = unsafe { ffi::webkit_user_content_filter_store_new(path.as_ptr()) };
        Rc::new(RefCell::new(Self { dir, store, filters: Vec::new(), https: None, generation: 0, applied: HashMap::new() }))
    }

    /// Load the filters compiled by an earlier run. Reports 0 if there are none.
    pub fn load(this: &Rc<RefCell<Self>>, done: impl FnOnce(Result<usize, String>) + 'static) {
        let count = std::fs::read_to_string(this.borrow().dir.join("count"))
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(0);
        Self::run(this, (0..count.min(16)).map(|i| (ident(i), None)).collect(), Box::new(done));
    }

    /// Compile new rule lists, store them, and swap them in. The old ones stay active until
    /// the new ones are ready, and are kept if compiling fails.
    pub fn compile(this: &Rc<RefCell<Self>>, rules: Vec<String>, done: impl FnOnce(Result<usize, String>) + 'static) {
        let dir = this.borrow().dir.clone();
        let done = move |r: Result<usize, String>| {
            if let Ok(n) = &r {
                let _ = std::fs::write(dir.join("count"), n.to_string());
            }
            done(r);
        };
        Self::run(
            this,
            rules.into_iter().enumerate().map(|(i, json)| (ident(i), Some(json))).collect(),
            Box::new(done),
        );
    }

    fn run(this: &Rc<RefCell<Self>>, todo: VecDeque<(CString, Option<String>)>, done: Done) {
        step(Box::new(Job { owner: this.clone(), todo, got: Vec::new(), install: NetFilter::install, done }));
    }

    /// Turn the HTTPS-only rules on (compiling `rules`) or off.
    pub fn set_https(
        this: &Rc<RefCell<Self>>,
        rules: Option<String>,
        done: impl FnOnce(Result<usize, String>) + 'static,
    ) {
        let Some(json) = rules else {
            this.borrow_mut().install_https(Vec::new());
            done(Ok(0));
            return;
        };
        let todo = VecDeque::from([(CString::new("https").expect("no NUL"), Some(json))]);
        step(Box::new(Job {
            owner: this.clone(),
            todo,
            got: Vec::new(),
            install: NetFilter::install_https,
            done: Box::new(done),
        }));
    }

    fn install_https(&mut self, filters: Vec<*mut ffi::WebKitUserContentFilter>) {
        if let Some(old) = std::mem::replace(&mut self.https, filters.into_iter().next()) {
            // SAFETY: we own one reference; content managers hold their own.
            unsafe { ffi::webkit_user_content_filter_unref(old) };
        }
        self.generation += 1;
    }

    fn install(&mut self, filters: Vec<*mut ffi::WebKitUserContentFilter>) {
        for f in std::mem::replace(&mut self.filters, filters) {
            // SAFETY: we own one reference to each stored filter; content managers hold their own.
            unsafe { ffi::webkit_user_content_filter_unref(f) };
        }
        self.generation += 1;
    }

    /// Attach or detach the filters on one tab. Does nothing if it's already right.
    pub fn sync(&mut self, tab: u64, view: &webkit2gtk::WebView, want: bool) {
        let target = (want && !self.filters.is_empty(), self.generation);
        if self.applied.get(&tab) == Some(&target) {
            return;
        }
        let Some(manager) = view.user_content_manager() else { return };
        // SAFETY: `manager` outlives the calls and every filter pointer is a live reference we own.
        unsafe {
            let m = manager.to_glib_none().0;
            ffi::webkit_user_content_manager_remove_all_filters(m);
            if let Some(f) = self.https {
                ffi::webkit_user_content_manager_add_filter(m, f);
            }
            if target.0 {
                for f in &self.filters {
                    ffi::webkit_user_content_manager_add_filter(m, *f);
                }
            }
        }
        self.applied.insert(tab, target);
    }

    /// Is the tab's traffic being filtered right now?
    pub fn active(&self, tab: u64) -> bool {
        self.applied.get(&tab).is_some_and(|a| a.0)
    }

    /// The tab's webview is gone (closed or asleep); its next one starts with no filters.
    pub fn forget(&mut self, tab: u64) {
        self.applied.remove(&tab);
    }
}

/// Start the next store operation, or finish. The job is owned by the pending callback.
fn step(mut job: Box<Job>) {
    let Some((id, rules)) = job.todo.pop_front() else {
        let Job { owner, got, install, done, .. } = *job;
        let n = got.len();
        if n > 0 {
            install(&mut owner.borrow_mut(), got);
        }
        done(Ok(n));
        return;
    };
    let store = job.owner.borrow().store;
    let data = Box::into_raw(job) as glib::ffi::gpointer;
    // SAFETY: `store` lives as long as the app; WebKit copies the identifier and takes its own
    // reference to the bytes; `data` is reclaimed exactly once by the matching callback.
    unsafe {
        match rules {
            Some(json) => {
                let bytes = glib::Bytes::from_owned(json);
                ffi::webkit_user_content_filter_store_save(
                    store, id.as_ptr(), bytes.to_glib_none().0, ptr::null_mut(), Some(saved), data,
                );
            }
            None => ffi::webkit_user_content_filter_store_load(store, id.as_ptr(), ptr::null_mut(), Some(loaded), data),
        }
    }
}

unsafe extern "C" fn saved(
    src: *mut glib::gobject_ffi::GObject,
    res: *mut gio::ffi::GAsyncResult,
    data: glib::ffi::gpointer,
) {
    let mut err = ptr::null_mut();
    let f = ffi::webkit_user_content_filter_store_save_finish(src as *mut _, res, &mut err);
    finish(f, err, data);
}

unsafe extern "C" fn loaded(
    src: *mut glib::gobject_ffi::GObject,
    res: *mut gio::ffi::GAsyncResult,
    data: glib::ffi::gpointer,
) {
    let mut err = ptr::null_mut();
    let f = ffi::webkit_user_content_filter_store_load_finish(src as *mut _, res, &mut err);
    finish(f, err, data);
}

unsafe fn finish(f: *mut ffi::WebKitUserContentFilter, err: *mut glib::ffi::GError, data: glib::ffi::gpointer) {
    let mut job = Box::from_raw(data as *mut Job);
    if f.is_null() {
        let msg = if err.is_null() {
            "unknown error".to_string()
        } else {
            let e: glib::Error = from_glib_full(err);
            e.message().to_string()
        };
        for g in job.got.drain(..) {
            ffi::webkit_user_content_filter_unref(g);
        }
        let Job { done, .. } = *job;
        done(Err(msg));
    } else {
        job.got.push(f);
        step(job);
    }
}
