package io.github.jumpy224.jumpbox

/** The Rust half (android/core): the same ad blocker and address rules as the desktop version. */
object Core {
    init {
        System.loadLibrary("jumpbox")
    }

    @JvmStatic external fun init(dir: String)
    /** Load the compiled lists from last time. */
    @JvmStatic external fun load(): Boolean
    /** [allow]: sites with ads allowed, one per line. */
    @JvmStatic external fun configure(enabled: Boolean, cosmetic: Boolean, allow: String)
    @JvmStatic external fun blocks(url: String, page: String, accept: String): Boolean
    @JvmStatic external fun allowed(page: String): Boolean
    @JvmStatic external fun pageCss(tab: Long, page: String): String
    @JvmStatic external fun genericCss(tab: Long, page: String, items: String): String
    @JvmStatic external fun forgetTab(tab: Long)
    @JvmStatic external fun needsRefresh(hours: Int): Boolean
    /** Download and compile the lists. Slow: never on the main thread. */
    @JvmStatic external fun refresh(force: Boolean)
    @JvmStatic external fun status(): String
    @JvmStatic external fun resolve(input: String, engine: String, custom: String): String
    @JvmStatic external fun pageScript(): String
    /** "+1.2.3" when there's an update, "" when there isn't, otherwise what went wrong. Slow. */
    @JvmStatic external fun checkUpdate(current: String): String
    /** Download the update that was found. "" when it's saved and genuine. Slow. */
    @JvmStatic external fun downloadUpdate(path: String): String
    @JvmStatic external fun testUpdates(): Boolean
    /** The script recon runs in a page. */
    @JvmStatic external fun reconScript(): String
    /** [data] is recon::Data as JSON without the page, [page] what the script returned. */
    @JvmStatic external fun reconView(data: String, page: String): String
    @JvmStatic external fun reconReport(data: String, page: String, now: String): String
    /** What changed in each version, newest first, as JSON: see src/changelog.rs. */
    @JvmStatic external fun changelog(): String
    /** Is any of that new to someone who last used [before]? */
    @JvmStatic external fun newsSince(before: String, now: String): Boolean
    /** The bookmarks in a browser's HTML file, as JSON. "" when it isn't one. */
    @JvmStatic external fun readBookmarks(file: ByteArray): String
    @JvmStatic external fun writeBookmarks(list: String): String
}
