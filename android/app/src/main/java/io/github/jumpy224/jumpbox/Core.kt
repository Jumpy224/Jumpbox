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
    /** One question and one answer about saved passwords, both JSON: see core/src/passwords.rs. */
    @JvmStatic external fun passwords(ask: String): String
    /** An address as it's kept in history and the saved tabs. */
    @JvmStatic external fun withoutPasswords(url: String): String
    @JvmStatic external fun loginScript(): String
    @JvmStatic external fun fillScript(): String
    /** The script recon runs in a page. */
    @JvmStatic external fun reconScript(): String
    /** [data] is recon::Data as JSON without the page, [page] what the script returned. */
    @JvmStatic external fun reconView(data: String, page: String): String
    @JvmStatic external fun reconReport(data: String, page: String, now: String): String
}
