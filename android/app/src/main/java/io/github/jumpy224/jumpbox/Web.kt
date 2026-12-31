package io.github.jumpy224.jumpbox

import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Color
import android.net.Uri
import android.net.http.SslCertificate
import android.net.http.SslError
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.Message
import android.text.InputType
import android.view.View
import android.view.ViewGroup
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.HttpAuthHandler
import android.webkit.PermissionRequest
import android.webkit.RenderProcessGoneDetail
import android.webkit.ServiceWorkerClient
import android.webkit.ServiceWorkerController
import android.webkit.SslErrorHandler
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.EditText
import androidx.webkit.ProfileStore
import androidx.webkit.UserAgentMetadata
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.net.InetAddress
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/** Builds the web views and answers their questions. Shared by all tabs. */
@SuppressLint("SetJavaScriptEnabled")
class Web(private val app: MainActivity) {
    /** Certificates the user accepted, for devices on their own network, until Jumpbox closes. */
    private val accepted = HashSet<Pair<String, X509Certificate>>()
    private var privateProfile: String? = null
    private val main = Handler(Looper.getMainLooper())

    /** Secure only because the user said so: not something to show a padlock for. */
    fun isUnverified(host: String) = accepted.any { it.first == host }

    fun acceptedCert(host: String) = accepted.firstOrNull { it.first == host }?.second

    val canBePrivate get() = WebViewFeature.isFeatureSupported(WebViewFeature.MULTI_PROFILE)

    init {
        // Private data is erased when the last private tab closes; this is for after a crash.
        if (canBePrivate) {
            val store = ProfileStore.getInstance()
            for (n in store.allProfileNames) if (n.startsWith("private-")) runCatching { store.deleteProfile(n) }
        }
        ServiceWorkerController.getInstance().setServiceWorkerClient(object : ServiceWorkerClient() {
            override fun shouldInterceptRequest(r: WebResourceRequest): WebResourceResponse? {
                val from = r.requestHeaders["Referer"] ?: r.requestHeaders["Origin"] ?: r.url.toString()
                return if (blocks(r, from)) empty() else null
            }
        })
    }

    fun cookies(private: Boolean): CookieManager {
        val name = privateProfile
        if (private && name != null) ProfileStore.getInstance().getProfile(name)?.let { return it.cookieManager }
        return CookieManager.getInstance()
    }

    /** Called when the last private tab has closed. */
    fun endPrivate() {
        val name = privateProfile ?: return
        privateProfile = null
        val p = ProfileStore.getInstance().getProfile(name) ?: return
        p.cookieManager.removeAllCookies(null)
        p.webStorage.deleteAllData()
        // The rest goes with the profile, which can only be deleted once nothing has it open.
    }

    fun create(tab: Tab): WebView? {
        val web = WebView(app)
        if (tab.private) {
            // Without its own profile a "private" tab would share the normal tabs' logins.
            if (!canBePrivate) { web.destroy(); return null }
            val name = privateProfile ?: "private-${UUID.randomUUID()}".also { privateProfile = it }
            ProfileStore.getInstance().getOrCreateProfile(name)
            WebViewCompat.setProfile(web, name)
        }
        // Until the page draws, show the theme's colour rather than white.
        web.setBackgroundColor(app.colors.bg)
        web.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            allowFileAccess = false
            allowContentAccess = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            loadWithOverviewMode = true
            useWideViewPort = true
            builtInZoomControls = true
            displayZoomControls = false
            setSupportMultipleWindows(true)
            if (tab.private) cacheMode = WebSettings.LOAD_NO_CACHE
        }
        setAgent(web, tab.desktop)
        cookies(tab.private).setAcceptThirdPartyCookies(web, app.store.thirdPartyCookies && !tab.private)
        web.webViewClient = Client(tab)
        web.webChromeClient = Chrome(tab)
        web.setDownloadListener { url, agent, disposition, mime, size -> app.downloads.ask(tab, url, agent, disposition, mime, size) }
        web.setOnLongClickListener { app.longPress(tab, web) }
        setAutofill(web)
        addScripts(tab, web)
        tab.web = web
        return web
    }

    fun setAgent(web: WebView, desktop: Boolean) {
        // Say what a browser says. Some sites refuse to sign in when they see an embedded view.
        val real = WebSettings.getDefaultUserAgent(app).replace("; wv", "").replace(Regex("Version/\\S+ "), "")
        web.settings.userAgentString =
            if (desktop) real.replace(Regex("\\(Linux; Android[^)]*\\)"), "(X11; Linux x86_64)").replace(" Mobile ", " ") else real
        // The same facts again, in the headers newer sites read instead.
        if (WebViewFeature.isFeatureSupported(WebViewFeature.USER_AGENT_METADATA)) {
            val old = WebSettingsCompat.getUserAgentMetadata(web.settings)
            WebSettingsCompat.setUserAgentMetadata(web.settings, UserAgentMetadata.Builder(old)
                .setBrandVersionList(old.brandVersionList.filter { it.brand != "Android WebView" })
                .setMobile(!desktop)
                .setPlatform(if (desktop) "Linux" else "Android")
                .build())
        }
    }

    /** Whether other password apps get to see the page's forms. */
    fun setAutofill(web: WebView) {
        web.importantForAutofill = if (app.store.otherManagers) View.IMPORTANT_FOR_AUTOFILL_AUTO else View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
    }

    fun switchDesktop(tab: Tab) {
        val w = tab.web ?: return
        val to = if (tab.desktop) phoneAddress(tab) else tab.url
        tab.desktop = !tab.desktop
        tab.phoneUrl = if (tab.desktop) tab.url else null
        tab.desktopUrl = null
        setAgent(w, tab.desktop)
        // The other version of the page may be cached under the same address.
        w.settings.cacheMode = WebSettings.LOAD_NO_CACHE
        app.load(tab, to)
    }

    /**
     * Sites often keep phones and computers at different addresses (m. and www.) and only send
     * people one way, so turning the setting off has to undo the move.
     */
    private fun phoneAddress(tab: Tab): String {
        val phone = tab.phoneUrl ?: return tab.url
        val landed = tab.desktopUrl ?: return tab.url
        if (tab.url == landed) return phone
        val now = Uri.parse(tab.url)
        val moved = Uri.parse(landed).authority != Uri.parse(phone).authority && now.authority == Uri.parse(landed).authority
        return if (moved) now.buildUpon().encodedAuthority(Uri.parse(phone).encodedAuthority).scheme(Uri.parse(phone).scheme).build().toString() else tab.url
    }

    // ---------------------------------------------------------------- ad blocking

    /** Opened once the compiled lists are loaded, so the first page is blocked properly too. */
    val listsLoaded = CountDownLatch(1)

    private fun blocks(r: WebResourceRequest, page: String): Boolean {
        if (app.proxy.on) return false // testing wants to see everything, as on the desktop
        listsLoaded.await(3, TimeUnit.SECONDS)
        return Core.blocks(r.url.toString(), page, r.requestHeaders["Accept"].orEmpty())
    }

    private fun empty() = WebResourceResponse("text/plain", "utf-8", 403, "Blocked", emptyMap(), ByteArrayInputStream(ByteArray(0)))

    /** Jumpbox's own scripts need this, and with it saving and filling passwords. */
    val canFill get() = WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT) &&
        WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)

    /** Element hiding and noticing sign-in forms, using the desktop's page scripts. */
    private fun addScripts(tab: Tab, web: WebView) {
        if (!canFill) return
        WebViewCompat.addWebMessageListener(web, "ipc", setOf("*")) { view, message, origin, mainFrame, _ ->
            if (!mainFrame || origin.host.isNullOrEmpty()) return@addWebMessageListener
            val m = runCatching { JSONObject(message.data.orEmpty()) }.getOrNull() ?: return@addWebMessageListener
            // Pages can send anything here. All it can get them is their own ads hidden, or an
            // offer to save a login for their own site: [origin] comes from the engine.
            if (m.optString("cmd").startsWith("login")) return@addWebMessageListener app.passwords.heard(tab, origin.toString(), m)
            val css = if (app.proxy.on) "" else when (m.optString("cmd")) {
                "cosmetic_init" -> Core.pageCss(tab.id, "$origin/")
                "cosmetic_ids" -> Core.genericCss(tab.id, "$origin/", message.data.orEmpty())
                else -> ""
            }
            if (css.isNotEmpty()) view.evaluateJavascript("window.__jumpboxCss&&__jumpboxCss(${JSONObject.quote(css)})", null)
        }
        WebViewCompat.addDocumentStartJavaScript(web, Core.pageScript(), setOf("*"))
        WebViewCompat.addDocumentStartJavaScript(web, Core.loginScript(), setOf("*"))
    }

    // ---------------------------------------------------------------- pages

    private inner class Client(val tab: Tab) : WebViewClient() {
        override fun shouldInterceptRequest(view: WebView, r: WebResourceRequest): WebResourceResponse? {
            if (r.isForMainFrame) {
                tab.page = r.url.toString()
                tab.blocked.set(0)
                return null
            }
            if (!blocks(r, tab.page)) return null
            tab.blocked.incrementAndGet()
            main.post { app.countBlocked(tab) }
            return empty()
        }

        override fun shouldOverrideUrlLoading(view: WebView, r: WebResourceRequest): Boolean {
            val scheme = r.url.scheme.orEmpty().lowercase()
            if (scheme == "http" || scheme == "https" || scheme == "about" || scheme == "blob") return false
            if (r.isForMainFrame && r.hasGesture() && scheme !in setOf("file", "content", "javascript", "data")) app.openElsewhere(tab, r.url)
            return true
        }

        override fun onPageStarted(view: WebView, url: String, icon: Bitmap?) {
            app.permissions.cancel(tab)
            tab.loginForm = false
            tab.error = null
            tab.page = url
            if (Uri.parse(url).host != tab.host) tab.icon = null
            tab.url = url
            tab.title = ""
            app.changed(tab)
        }

        override fun onPageCommitVisible(view: WebView, url: String) {
            // Websites that don't set a background expect white under them.
            if (tab.error == null) view.setBackgroundColor(Color.WHITE)
        }

        override fun doUpdateVisitedHistory(view: WebView, url: String, reload: Boolean) {
            tab.url = url
            if (!tab.private && !app.proxy.on && !reload && tab.error == null && url.startsWith("http")) app.store.visit(url, view.title.orEmpty().takeIf { it != url }.orEmpty())
            app.changed(tab)
        }

        override fun onPageFinished(view: WebView, url: String) {
            tab.progress = 100
            if (tab.desktop && tab.desktopUrl == null && tab.error == null) tab.desktopUrl = url
            if (!tab.private) view.settings.cacheMode = WebSettings.LOAD_DEFAULT
            app.changed(tab)
        }

        override fun onReceivedError(view: WebView, r: WebResourceRequest, e: WebResourceError) {
            if (!r.isForMainFrame) return
            val url = r.url.toString()
            val detail = when (e.errorCode) {
                ERROR_PROXY_AUTHENTICATION -> "The proxy wants a user name and password, which isn't supported yet."
                ERROR_HOST_LOOKUP -> "${r.url.host} couldn't be found. Check the address and your connection."
                ERROR_CONNECT -> "${r.url.host} refused the connection."
                ERROR_TIMEOUT -> "${r.url.host} took too long to answer."
                ERROR_FAILED_SSL_HANDSHAKE -> "${r.url.host} couldn't make a secure connection."
                else -> e.description.toString()
            }
            val proxy = if (app.proxy.on) "\n\nThe proxy is on (${app.proxy.address}). If it isn't running or can't be reached, nothing loads." else ""
            fail(PageError("Page didn't load", detail + proxy, url))
        }

        override fun onReceivedSslError(view: WebView, handler: SslErrorHandler, e: SslError) {
            val uri = Uri.parse(e.url)
            val host = uri.host.orEmpty()
            val cert = x509(e.certificate)
            if (cert != null && Pair(host, cert) in accepted) return handler.proceed()
            handler.cancel()
            // Something inside the page: leave it out, the page itself is fine.
            if (e.url != tab.page && uri.host != Uri.parse(tab.page).host) return
            val why = when (e.primaryError) {
                SslError.SSL_EXPIRED -> "its certificate has expired"
                SslError.SSL_NOTYETVALID -> "its certificate isn't valid yet"
                SslError.SSL_IDMISMATCH -> "its certificate is for a different site"
                else -> "its certificate isn't from an authority this phone trusts"
            } + if (app.proxy.on) ".\n\nThe proxy is on. Burp and similar tools make their own certificates, so this is expected until you install theirs: Android Settings, search for \"CA certificate\"" else ""
            // Home servers sign their own certificates. On the internet this is a warning to heed.
            val proceed = if (cert != null && isLocal(host)) ({ accepted.add(Pair(host, cert)); app.load(tab, tab.error?.url ?: e.url) }) else null
            fail(PageError("Connection isn't private", "$host may be someone pretending to be it: $why.", e.url, proceed))
        }

        private fun fail(e: PageError) {
            tab.error = e
            tab.progress = 100
            tab.url = e.url
            tab.web?.setBackgroundColor(app.colors.bg)
            app.changed(tab)
        }

        override fun onReceivedHttpAuthRequest(view: WebView, handler: HttpAuthHandler, host: String, realm: String) {
            if (!app.isActive(tab)) return handler.cancel()
            val ui = app.ui
            val name = EditText(app).apply { hint = "User name"; inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS }
            val pass = EditText(app).apply { hint = "Password"; inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD }
            val secure = tab.page.startsWith("https:")
            AlertDialog.Builder(app)
                .setTitle("Sign in to $host")
                .setMessage(if (secure) null else "This connection isn't encrypted, so others on the network could read the password.")
                .setView(ui.column(name, pass).apply { setPadding(ui.dp(22), 0, ui.dp(22), 0) })
                .setPositiveButton("Sign in") { _, _ -> handler.proceed(name.text.toString(), pass.text.toString()) }
                .setNegativeButton("Cancel") { _, _ -> handler.cancel() }
                .setOnCancelListener { handler.cancel() }
                .show()
        }

        override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
            // The page's process died (often low memory). Drop the view; it reloads when needed.
            app.sleep(tab)
            if (app.isActive(tab)) {
                tab.error = PageError("This page stopped", if (detail.didCrash()) "It crashed." else "Android needed the memory.", tab.url)
                app.show(tab)
            }
            return true
        }
    }

    private inner class Chrome(val tab: Tab) : WebChromeClient() {
        override fun onProgressChanged(view: WebView, p: Int) {
            tab.progress = if (tab.error != null) 100 else p
            app.progress(tab)
        }

        override fun onReceivedTitle(view: WebView, title: String?) {
            if (tab.error != null) return
            tab.title = title.orEmpty()
            if (!tab.private && !app.proxy.on && view.url != null) app.store.retitle(view.url!!, tab.title)
            app.changed(tab)
        }

        override fun onReceivedIcon(view: WebView, icon: Bitmap?) {
            tab.icon = icon
        }

        override fun onCreateWindow(view: WebView, dialog: Boolean, gesture: Boolean, result: Message): Boolean {
            if (!gesture) return false // a popup nobody asked for
            val child = app.addTab("", tab.private, after = tab, show = false)
            child.url = "about:blank"
            val web = create(child) ?: return false
            (result.obj as WebView.WebViewTransport).webView = web
            result.sendToTarget()
            app.show(child)
            return true
        }

        override fun onCloseWindow(window: WebView) = app.close(tab)

        override fun onShowCustomView(view: View, callback: CustomViewCallback) = app.enterFullscreen(view, callback)
        override fun onHideCustomView() = app.leaveFullscreen()

        override fun onShowFileChooser(w: WebView, done: ValueCallback<Array<Uri>>, params: FileChooserParams) = app.pickFile(done, params)

        override fun onPermissionRequest(request: PermissionRequest) {
            val kinds = request.resources.mapNotNull {
                when (it) {
                    PermissionRequest.RESOURCE_VIDEO_CAPTURE -> Permissions.Kind.CAMERA
                    PermissionRequest.RESOURCE_AUDIO_CAPTURE -> Permissions.Kind.MICROPHONE
                    else -> null
                }
            }
            // Grant only what was asked about, and nothing if there was more to it.
            if (kinds.size != request.resources.size) return request.deny()
            app.permissions.ask(tab, kinds) { ok -> if (ok) request.grant(request.resources) else request.deny() }
        }

        override fun onPermissionRequestCanceled(request: PermissionRequest) = app.permissions.cancel(tab)

        override fun onGeolocationPermissionsShowPrompt(origin: String, callback: GeolocationPermissions.Callback) =
            // Never kept by the engine: answers live in Permissions, where they can be changed.
            app.permissions.ask(tab, listOf(Permissions.Kind.LOCATION)) { ok -> callback.invoke(origin, ok, false) }

        override fun onGeolocationPermissionsHidePrompt() = app.permissions.cancel(tab)
    }

    companion object {
        /** Take a view out of the screen and free it. */
        fun destroy(web: WebView) {
            (web.parent as? ViewGroup)?.removeView(web)
            web.stopLoading()
            web.destroy()
        }

        fun x509(c: SslCertificate): X509Certificate? {
            if (Build.VERSION.SDK_INT >= 29) return c.x509Certificate
            val der = SslCertificate.saveState(c)?.getByteArray("x509-certificate") ?: return null
            return runCatching { CertificateFactory.getInstance("X.509").generateCertificate(der.inputStream()) as X509Certificate }.getOrNull()
        }

        /** Addresses that can only be on the user's own network. */
        fun isLocal(host: String): Boolean {
            if (Regex("[0-9.]+").matches(host) || host.contains(':')) {
                val a = runCatching { InetAddress.getByName(host.trim('[', ']')) }.getOrNull() ?: return false
                val ula = a.address.size == 16 && (a.address[0].toInt() and 0xfe) == 0xfc
                return a.isSiteLocalAddress || a.isLoopbackAddress || a.isLinkLocalAddress || ula
            }
            return !host.contains('.') || listOf(".local", ".lan", ".home.arpa", ".internal").any { host.endsWith(it) }
        }

        /** An app link from a page, stripped of anything that could aim it at a specific component. */
        fun safeIntent(uri: Uri): Intent? = runCatching {
            Intent.parseUri(uri.toString(), Intent.URI_INTENT_SCHEME).apply {
                addCategory(Intent.CATEGORY_BROWSABLE)
                component = null
                selector = null
                flags = Intent.FLAG_ACTIVITY_NEW_TASK
                val s = data?.scheme?.lowercase()
                if (s == "file" || s == "content" || s == "javascript") return null
            }
        }.getOrNull()
    }
}
