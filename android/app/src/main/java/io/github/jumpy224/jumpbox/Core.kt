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
}
