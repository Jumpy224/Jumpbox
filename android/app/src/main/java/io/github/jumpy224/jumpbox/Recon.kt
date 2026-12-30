package io.github.jumpy224.jumpbox

import android.annotation.SuppressLint
import android.net.Uri
import android.webkit.WebView
import androidx.webkit.CookieManagerCompat
import androidx.webkit.WebViewFeature
import org.json.JSONArray
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import java.security.SecureRandom
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.X509TrustManager

/** What one page shows about how it's set up. src/recon.rs does the thinking, as on the desktop. */
class Recon(private val app: MainActivity, val tab: Tab, private val web: WebView) {
    val url: String = tab.url
    private val data = JSONObject().put("url", url).put("proxied", app.proxy.on)
    private var page = "{}"

    val hasHeaders get() = data.has("status")
    /** Older WebViews only give cookie names, not how they're protected. */
    val hasCookies = WebViewFeature.isFeatureSupported(WebViewFeature.GET_COOKIE_INFO)

    /** Everything that can be read without asking the site for anything. */
    fun collect(done: () -> Unit) {
        web.certificate?.let { c ->
            val x = Web.x509(c)
            val day = SimpleDateFormat("yyyy-MM-dd", Locale.US)
            val until = x?.notAfter ?: c.validNotAfterDate
            data.put("cert", JSONObject()
                .put("subject", x?.subjectX500Principal?.name ?: c.issuedTo.dName)
                .put("issuer", x?.issuerX500Principal?.name ?: c.issuedBy.dName)
                .put("names", JSONArray(names(x)))
                .put("from", day.format(x?.notBefore ?: c.validNotBeforeDate))
                .put("until", day.format(until))
                .put("days_left", Math.floorDiv(until.time - System.currentTimeMillis(), 86_400_000L)))
        }
        data.put("cookies", cookies())
        web.evaluateJavascript(Core.reconScript()) { r ->
            page = r ?: "{}"
            done()
        }
    }

    private fun names(x: X509Certificate?): List<String> =
        runCatching { x?.subjectAlternativeNames.orEmpty().filter { it[0] == 2 || it[0] == 7 }.map { it[1].toString() }.take(50) }.getOrDefault(emptyList())

    /** Names and protections only. The values stop here. */
    private fun cookies() = JSONArray().also { out ->
        if (!hasCookies) return@also
        for (c in CookieManagerCompat.getCookieInfo(app.web.cookies(tab.private), url).take(100)) {
            val parts = c.split(';').map { it.trim() }
            val flags = parts.drop(1).associate { it.substringBefore('=').lowercase() to it.substringAfter('=', "") }
            out.put(JSONObject()
                .put("name", parts[0].substringBefore('=').take(200))
                .put("domain", flags["domain"].orEmpty().ifEmpty { Uri.parse(url).host.orEmpty() })
                .put("secure", "secure" in flags)
                .put("http_only", "httponly" in flags)
                // Browsers treat a cookie that doesn't say as Lax.
                .put("same_site", flags["samesite"].orEmpty().ifEmpty { "Lax" }.lowercase().replaceFirstChar { it.uppercase() })
                .put("persistent", "expires" in flags || "max-age" in flags))
        }
    }

    /**
     * Android won't show an app the headers of a page it loaded, so this asks for the page again,
     * as the same visitor. Only when the user presses the button. [done] gets what went wrong.
     */
    fun getHeaders(done: (String?) -> Unit) {
        val cookie = app.web.cookies(tab.private).getCookie(url)
        val agent = web.settings.userAgentString
        val route = app.proxy.java()
        val accepted = app.web.acceptedCert(Uri.parse(url).host.orEmpty())
        Thread {
            val result = runCatching {
                val c = URL(url).openConnection(route) as HttpURLConnection
                try {
                    if (c is HttpsURLConnection && accepted != null) pin(c, accepted)
                    c.instanceFollowRedirects = false
                    c.connectTimeout = 15_000
                    c.readTimeout = 15_000
                    c.useCaches = false
                    c.setRequestProperty("User-Agent", agent)
                    c.setRequestProperty("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
                    c.setRequestProperty("Accept-Language", Locale.getDefault().toLanguageTag())
                    if (!cookie.isNullOrEmpty()) c.setRequestProperty("Cookie", cookie)
                    val status = c.responseCode
                    val headers = JSONArray()
                    for ((name, values) in c.headerFields) {
                        // The null one is the status line. X-Android-* are added by the phone.
                        if (name == null || name.startsWith("X-Android-", true)) continue
                        for (v in values) if (headers.length() < 100) headers.put(JSONArray().put(name.take(100)).put(v.take(4000)))
                    }
                    Pair(status, headers)
                } finally {
                    c.disconnect()
                }
            }
            app.runOnUiThread {
                result.onSuccess { (status, headers) -> data.put("status", status).put("headers", headers).put("asked", true) }
                done(result.exceptionOrNull()?.let { it.message ?: "No answer" })
            }
        }.start()
    }

    /** The user already accepted this device's own certificate. Trust that one and nothing else. */
    @SuppressLint("CustomX509TrustManager", "BadHostnameVerifier")
    private fun pin(c: HttpsURLConnection, cert: X509Certificate) {
        val only = object : X509TrustManager {
            override fun checkClientTrusted(chain: Array<out X509Certificate>?, type: String?) = throw CertificateException()
            override fun checkServerTrusted(chain: Array<out X509Certificate>?, type: String?) {
                if (chain.isNullOrEmpty() || chain[0] != cert) throw CertificateException("It's using a different certificate now")
            }
            override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
        }
        c.sslSocketFactory = SSLContext.getInstance("TLS").apply { init(null, arrayOf(only), SecureRandom()) }.socketFactory
        // The certificate was accepted for this host, whatever name is written in it.
        val host = c.url.host
        c.setHostnameVerifier { name, _ -> name == host }
    }

    fun view(): JSONObject = runCatching { JSONObject(Core.reconView(data.toString(), page)) }.getOrDefault(JSONObject())
    fun report(): String = Core.reconReport(data.toString(), page, SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.US).format(Date()))
}
