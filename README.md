# Jumpbox

A lightweight web browser written in Rust, with a built-in, toggleable ad blocker.
Named after the hardened host you pivot through — `>_`

Jumpbox doesn't ship its own copy of Chromium. It drives the web engine that is already on
the OS (Microsoft Edge **WebView2** on Windows, **WebKitGTK** on Linux) through
[`wry`](https://github.com/tauri-apps/wry) / [`tao`](https://github.com/tauri-apps/tao).
Everything around the page is Rust: tabs, toolbar, sidebar, ad blocking, session, bookmarks,
history, downloads and settings. The Windows build is a ~5.5 MB `.exe`.

## Run it (Windows)

Download the Windows build and run `Jumpbox.exe`.
Windows 10/11 already include the WebView2 runtime.

## Android (early)

`android/` is a version for phones and tablets with Android 9 or newer. It has its own touch
interface, draws pages with Android System WebView, and shares the ad blocker, the page script and
the address rules with the desktop version (`android/core` compiles them from `src/`).

It has tabs, tab groups, private tabs with separate cookies, ad blocking, bookmarks, history,
downloads, find in page, desktop sites, dark/light themes and signed self-updates, and can be your
default browser. Websites ask before using the camera, microphone or location; Android gives apps no
way to offer them notifications. Ads sent over websockets aren't blocked.

The testing tools differ from the desktop's in two ways, because of what Android allows. The proxy
is for every tab or none. And recon can't see a page's response headers, so it offers to request
the page once more to check them.

Passwords work as on the desktop, with the same encrypted file and backups that open on both. The key
is kept by Android's keystore instead of a wallet, and your screen lock takes the place of a master
password. Bitwarden and other password apps keep working alongside, unless you turn them off in
Menu → Passwords.

Install it from `jumpbox-android.apk` on the releases page.

Building it needs the Android SDK and NDK:

    android/build-core.sh
    cd android && ./gradlew assemblePreview

GitHub builds it on every change and uses it in emulators (`android/test/drive.py`).

## Features

**Tabs**
- New / close / reopen closed (Ctrl+Shift+T, last 25 remembered), duplicate, drag to reorder
- Pin tabs, mute tabs (Windows), speaker icon on tabs playing audio
- Private tabs (Ctrl+Shift+N): not saved to history or session, separate in-memory cookies
- Middle-click to close, double-click the empty strip for a new tab, right-click for a native menu
- **Tab freezing** (Windows): a tab that's been in the background for a minute has its scripts
  and timers paused; it resumes instantly when you click it.
- **Tab sleeping**: background tabs are unloaded after N minutes (default 30) to free memory;
  tabs playing audio stay awake. Hidden tabs also drop to WebView2's low-memory mode.

**Tab groups and names**
- Right-click a tab → Add to group / Rename tab. Groups are coloured and can be named.
- Click a group's chip to collapse it; right-click it to rename, recolour, sleep, ungroup or close.
- Drag a tab onto a group's label or any of its tabs to add it. Drop it anywhere else to take it out.
- Links opened from a grouped tab join its group. Names and groups survive restarts.

**Command palette** (Ctrl+K or Ctrl+Shift+P)
- Search open tabs, commands, bookmarks and history in one box; Alt+Enter opens in a new tab
- Tabs are listed most recent first, so Ctrl+K then Enter flips to the previous tab
- Created when opened and dropped when closed, so it uses no memory in between

**Security levels** (Settings → Security, the menu or the palette)
- Basic: ads and trackers blocked, sites work normally, testing tools hidden
- Standard (default): the same protection plus the testing tools
- Strict: HTTPS-only with a warning page, and no third-party cookies
- On Windows, blocking third-party cookies uses Chromium's own switch, which makes some exceptions
  (such as after a sign-in redirect). A form sent to an http address is opened over HTTPS without
  what was typed in it.

**Testing tools**
- Isolated sessions: tabs with their own cookies and storage. Links stay in the session, logins
  survive a restart, and the data is deleted when the session's last tab closes.
- Request log (sidebar): what the page asks for while the panel is open, with headers, what was sent
  and "Copy as curl". Cookies, sign-in headers and passwords are hidden, and left out of the command
  unless you choose to include them. Kept in memory only. On Linux, pages report what they sent themselves, because
  WebKit doesn't say, so uploads and other files aren't shown.
- Recon panel (sidebar): security headers, cookie flags, certificate, forms, scripts, other
  hosts, libraries and HTML comments of the current page, with a report to copy as Markdown.
  Passive: it only reads what was already loaded, and never records cookie values.
- Proxy switch for Burp, ZAP or mitmproxy: isolated tabs only by default. If the proxy isn't
  running, those tabs fail rather than connect directly. Certificates are only accepted from a
  proxy on this computer. Ad blocking is off in proxied tabs. On Windows,
  switching it reloads the tabs it applies to.
- Isolated and proxied tabs aren't added to history.

**Site permissions**
- Websites have to ask before using your camera, microphone, location, notifications, clipboard or
  (Linux) screen. Answers are remembered per site, and can be undone in Settings → Security.
  In private and isolated tabs they're forgotten with the tab or session.

**Passwords**
- When you sign in somewhere, Jumpbox offers to save the login. When a page has a sign-in form, a key
  shows in the toolbar: click it to fill the form in. Nothing is ever filled by itself.
- A login only goes to the exact site it was saved for: not another subdomain or port, not a
  lookalike, not a frame, and not a page or form without encryption.
- Never saved from private, isolated or proxied tabs. Proxied tabs aren't filled either.
- Menu → Passwords: search, show, copy (kept out of clipboard history, gone after 45 seconds), edit,
  add, make a new password, back up and restore.
- Kept in one file encrypted with XChaCha20-Poly1305, user names and sites included. The key is held
  by your system (KWallet or GNOME Keyring; Windows' own data protection), so there's nothing to
  type. That protects a lost disk and other accounts, but not against a program running as you.
- For that, set a **master password** (Argon2id): asked for when it's needed, and locked again after
  15 minutes without use. There's no way to reset it, so make a backup.
- If you clear or replace your system's wallet, or reinstall, the key is gone. A backup, which has
  its own password, opens anywhere.
- On your own computer only: nothing is synced or sent anywhere.

**Session**
- Restores your tabs, pinned state, per-tab zoom and window size/position on startup
- Restored tabs load lazily: only the one you're looking at loads immediately
- Saved every few seconds, so a crash doesn't lose your tabs

**Ad blocker** (Brave's open-source `adblock` engine)
- Lists: EasyList, EasyPrivacy, Peter Lowe's, uBlock filters, uBlock Privacy
  (+ optional Fanboy Annoyance and cookie-banner lists, + your own list URLs)
- Network blocking of scripts, images, XHR/fetch, iframes, websockets… (WebView2's request hook on Windows,
  WebKit's compiled content blocker on Linux)
- Cosmetic filtering: site-specific and generic element hiding
- Global on/off, per-site allowlist (shield button → sidebar), blocked counters per page and total
- Lists refresh in the background every 12 h (configurable); the compiled engine is cached
  on disk, so startup is a quick deserialize rather than re-parsing ~100k rules

**Sidebar** (Ctrl+B / Ctrl+H / Ctrl+J or the sidebar button)
- Three states: hidden, collapsed to an icon rail, or expanded. The « / » button at the top of
  the rail collapses/expands; clicking the open panel's icon collapses it too.
- Drag the sidebar's right edge to resize (double-click the edge to reset)
- Tabs (vertical list), Bookmarks (search, folders, edit, delete), History (search, grouped by day),
  Downloads (open, show in folder), Ad blocker panel, Notes (autosaved scratchpad)

**Everything else**
- Address bar with search-or-URL detection and history/bookmark suggestions
- Bookmarks bar (Ctrl+Shift+B), Ctrl+D to bookmark
- New tab page with clock, search and your top sites / bookmarks. **Customise** (bottom-right) to:
  - hide the shortcuts, clock or blocked counter, or remove single shortcuts (hover → ×)
  - set a wallpaper: built-in presets (Aurora, Dusk, Grid, Ocean), your own image (stored in the
    profile folder), or an image URL — with dim and blur sliders
  - the same options are under Settings → New tab page
- Settings page: startup behaviour, homepage, theme (dark / light / system — also passed to
  websites), accent colour (green / cyan / purple / orange / red), search engine (DuckDuckGo, Google, Bing, Brave, Startpage, Ecosia, custom),
  filter lists, allowlist, tab sleeping, download folder, user agent, clear data
- Per-tab zoom, full screen (F11), HTML5 video full screen, print, developer tools (F12)
- Downloads go straight to your Downloads folder with de-duplicated names
- `mailto:` / `magnet:` etc. are handed to the OS

## Updates

Jumpbox asks GitHub for a newer release every 12 hours (Settings → About to turn it off or
check now). When there is one, a button appears in the toolbar. Nothing is installed until you
click it, and it takes effect after a restart. The replaced version is kept next to the new one:
run `rollback.sh` on Linux, or swap in `Jumpbox-previous.exe` on Windows.

Each release has `update-desktop.json` and `update-android.json`, with the version, size and
SHA-256 of the programs, signed with [minisign](https://jedisct1.github.io/minisign/). Jumpbox
refuses anything that isn't signed by the key built into it, isn't newer than itself, or doesn't
match the signed hash. (`update.json` is for 0.7.0 and older.)

To publish, go to Actions on GitHub, pick one and choose Run workflow:

- **Release**: Linux, Windows and Android
- **Release desktop**: Linux and Windows
- **Release Android**: Android

They share one version number and raise it themselves, so a platform can skip numbers. Tick
"Rehearsal" to build, test and sign everything without publishing it.

## Performance notes

Page rendering speed comes from the engine (WebView2 is Chromium-based). What Jumpbox does
to stay quick around it:

- Blocking ads/trackers means far fewer requests and scripts per page.
- When the ad blocker is switched off, its request hook is removed entirely, so pages pay nothing for it.
- The compiled filter engine is cached on disk; startup deserializes it instead of parsing ~100k rules.
- Toolbar updates are de-duplicated and the blocked-counter repaint is capped at 4×/second;
  the tab strip updates only the tabs that changed (no favicon reloads).
- Background tabs are frozen after 1 minute, set to low-memory mode, and unloaded after 30.
- Restored sessions load only the visible tab; the sidebar's webview isn't created until first opened.
- Release builds use LTO, a single codegen unit and `panic = "abort"`.

## Default browser

Settings → General → **Make default**.

- **Windows:** Jumpbox registers itself as a browser for your user account (no admin
  rights) and opens Settings → Default apps. Windows doesn't let programs make themselves
  the default, so click **Set default** next to Jumpbox there. **Unregister** removes the
  registration again. If you move `Jumpbox.exe`, the registration follows it next launch.
- **Linux:** Jumpbox writes `~/.local/share/applications/jumpbox.desktop` and sets itself
  as default through `xdg-settings` / `xdg-mime`, which KDE and GNOME both use. You can
  also pick it in System Settings → Default Applications → Web browser.

Only one Jumpbox runs at a time: links clicked in other apps (or a second launch) open as
tabs in the window you already have, and `jumpbox page.html` opens local files.

## Keyboard shortcuts

| Action | Keys |
|---|---|
| New tab / private tab | Ctrl+T / Ctrl+Shift+N |
| Close / reopen closed tab | Ctrl+W / Ctrl+Shift+T |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab (or Ctrl+PgDn / PgUp) |
| Go to tab 1–8 / last | Ctrl+1…8 / Ctrl+9 |
| Address bar | Ctrl+L / Alt+D |
| Open typed address in new tab | Alt+Enter |
| Command palette | Ctrl+K / Ctrl+Shift+P |
| Bookmark page | Ctrl+D |
| Bookmarks / History / Downloads | Ctrl+B / Ctrl+H / Ctrl+J |
| Bookmarks bar | Ctrl+Shift+B |
| Zoom in / out / reset | Ctrl+= / Ctrl+- / Ctrl+0 |
| Reload, Back, Forward | F5, Alt+←, Alt+→ |
| Find in page / Print | Ctrl+F / Ctrl+P |
| Next / previous match | Enter, F3, Ctrl+G / with Shift (Linux) |
| Full screen / DevTools | F11 / F12 |
| Settings | Ctrl+, |

Web apps keep shortcuts they handle themselves (e.g. Ctrl+B for bold, Ctrl+K in Slack/GitHub, where
Ctrl+Shift+P still opens the palette); Ctrl+T/W/Tab/L and Ctrl+Shift+P always go to the browser.

## Build from source

### Windows (native)

```powershell
winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install Rustlang.Rustup
# new terminal, then in this folder:
cargo build --release
.\target\release\jumpbox.exe
```

The MSVC build links the WebView2 loader statically, so no DLL is needed next to it.

### Kubuntu / Ubuntu

```bash
sudo apt install build-essential libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libxdo-dev
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
cargo build --release
./target/release/jumpbox
```

Run the tests with `cargo test`.

## Where data lives

- Windows: `%APPDATA%\Jumpbox\` (an older `Ferrite` profile is moved here automatically)
- Linux: `~/.local/share/Jumpbox/`

`settings.json`, `session.json`, `bookmarks.json`, `history.json`, `downloads.json`,
`notes.md`, `stats.json`, `wallpaper.*` (if you uploaded one), `adblock/` (list cache + compiled engine) and `webdata/` (cookies, cache).
All plain JSON, written atomically. Saved passwords are in `passwords.json`, encrypted, with the
version before the last change in `passwords.bak`.

## Project layout

```
src/
  main.rs      window, tabs, layout, IPC, menus, shortcuts, session
  shield.rs    ad blocker: engine, list download/cache, cosmetic filtering (+ tests)
  netfilter.rs Linux network blocking (compiles the lists with WebKit, attaches per tab)
  win.rs       WebView2 hooks: request blocking, video full screen, audio/mute, memory level
  groups.rs    tab groups and names (+ tests)
  palette.rs   command palette and naming prompt
  find.rs      find in page (Linux)
  isolate.rs   security levels, isolated sessions, proxy switch (+ tests)
  passwords.rs saving and filling passwords: offers, the toolbar key, the Passwords page
  vault.rs     the encrypted password file (+ tests in vault_tests.rs)
  keystore.rs  keeps the key with KWallet / GNOME Keyring / Windows (+ tests)
  secrets.rs   hides passwords in the request log, history and session (+ tests)
  requests.rs  request log and "Copy as curl" (+ tests)
  permissions.rs  asking before a site uses the camera, location and so on (+ tests)
  der.rs       reads the certificate for recon on Windows (+ tests)
  update.rs    signed updates from GitHub releases (+ tests)
  shared.rs    what the Android version shares (with shield.rs)
  release.rs   what counts as a genuine release (+ tests), shared with Android
  recon.rs     recon panel: analysis and report (+ tests)
  storage.rs   settings / session / bookmarks / history / downloads persistence
  pages.rs     jumpbox:// internal pages and URL helpers
  ui/          chrome.html (tabs + toolbar), sidebar.html, newtab.html, settings.html,
               about.html, passwords.html, common.css/js, page.js (injected into every page),
               login.js (notices sign-in forms), fill.js (fills one in, once, when you click),
               watch.js (Linux, only while the request log is open)
```

The toolbar, sidebar and internal pages are small HTML files compiled into the binary and
served from the `jumpbox://` scheme. They talk to Rust through `window.ipc.postMessage`;
only `jumpbox://` pages may send privileged commands (settings, clearing data), and only the
Passwords page may ask for passwords.

## Known limitations

- **Linux blocked counter** covers scripts, images and frames. Background requests (fetch,
  beacons) are blocked too, but WebKit doesn't report them, so they aren't counted.
- Linux: rules WebKit's content blocker can't express (e.g. `$redirect`, `$removeparam`) are skipped.
- The Linux find bar shows the number of matches, not which one you're on (WebKit doesn't say).
- HTTPS-only leaves local addresses and addresses with a port number alone.
- No browser extensions, no sync, single window.
- Rendering speed is the engine's (WebView2 is Chromium-based); Jumpbox's job is to keep
  the shell around it small and to stop unneeded tabs from using memory.

## Licence

MIT, see [LICENSE](LICENSE). The libraries it uses keep their own licences, listed in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt).
