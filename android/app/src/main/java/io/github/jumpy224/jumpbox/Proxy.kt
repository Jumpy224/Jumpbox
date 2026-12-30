package io.github.jumpy224.jumpbox

import android.net.Uri
import androidx.webkit.ProxyConfig
import androidx.webkit.ProxyController
import androidx.webkit.WebViewFeature
import java.net.InetSocketAddress

/**
 * Sends pages through Burp, ZAP or mitmproxy. Android only has one switch for every tab, so unlike
 * the desktop it's all or nothing. If the proxy isn't running, pages fail: there's no going direct.
 */
class Proxy(private val app: MainActivity) {
    val supported get() = WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE)

    /** Read by the engine's own threads. */
    @Volatile var on = app.store.testingTools && app.store.proxyOn
        private set

    val address get() = app.store.proxyAddress

    /** Before any page loads. Without this, a restart would quietly go direct. */
    fun start(then: () -> Unit) {
        if (on && !supported) {
            on = false
            app.store.proxyOn = false
        }
        if (on) use(then) else then()
    }

    fun set(value: Boolean, address: String = this.address) {
        if (!supported) return
        app.store.proxyAddress = address
        app.store.proxyOn = value
        on = value
        // Nothing may keep running on the old route while the new one takes over.
        app.tabs.forEach { app.sleep(it) }
        app.holdPages = true
        val done: () -> Unit = {
            app.holdPages = false
            app.active?.let {
                it.error = null
                app.show(it)
            }
        }
        if (value) use(done) else ProxyController.getInstance().clearProxyOverride({ it.run() }) { app.runOnUiThread(done) }
    }

    private fun use(done: () -> Unit) {
        val config = ProxyConfig.Builder()
            .addProxyRule("http://$address")
            .removeImplicitRules() // localhost goes through it too
            .build()
        ProxyController.getInstance().setProxyOverride(config, { it.run() }) { app.runOnUiThread(done) }
    }

    /** For the one request recon makes itself. */
    fun java(): java.net.Proxy {
        if (!on) return java.net.Proxy.NO_PROXY
        val u = Uri.parse("http://$address")
        return java.net.Proxy(java.net.Proxy.Type.HTTP, InetSocketAddress(u.host, u.port))
    }

    companion object {
        /** "192.168.1.5:8080" from whatever was typed, or null. */
        fun clean(s: String): String? {
            val m = Regex("(?:http://)?([A-Za-z0-9.-]+|\\[[0-9A-Fa-f:.]+]):([0-9]{1,5})/?").matchEntire(s.trim()) ?: return null
            val port = m.groupValues[2].toInt()
            return if (port in 1..65535) "${m.groupValues[1].lowercase()}:$port" else null
        }
    }
}
