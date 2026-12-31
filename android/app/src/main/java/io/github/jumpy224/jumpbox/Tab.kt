package io.github.jumpy224.jumpbox

import android.graphics.Bitmap
import android.net.Uri
import android.webkit.WebView
import java.util.concurrent.atomic.AtomicInteger

class Tab(val id: Long, val private: Boolean, @Volatile var url: String = "", var title: String = "") {
    /** Null until the tab is looked at, and again once it's been put to sleep. */
    var web: WebView? = null
    /** The page requests belong to. Read by the engine's own threads. */
    @Volatile var page: String = url
    val blocked = AtomicInteger()
    var progress = 100
    var icon: Bitmap? = null
    var thumb: Bitmap? = null
    var error: PageError? = null
    var desktop = false
    /** Where the tab was when "Desktop site" was turned on, and where the site took it then. */
    var phoneUrl: String? = null
    var desktopUrl: String? = null
    var lastUsed = 0L
    /** Tab this one was opened from: Back returns there. */
    var parent: Long? = null
    var group: Long? = null
    /** There's a sign-in form on the page. */
    var loginForm = false
    /** Site and user name, from the first step of a sign-in that asks for the password on the next page. */
    var loginName: Pair<String, String>? = null

    val isHome get() = url.isEmpty()
    val host get() = Uri.parse(url).host.orEmpty()
    fun label() = if (isHome) (if (private) "Private tab" else "New tab") else title.ifEmpty { host.ifEmpty { url } }
}

/** [retry]: what to do if the user wants to go on anyway; null when that isn't offered. */
class PageError(val title: String, val detail: String, val url: String, val proceed: (() -> Unit)? = null)
