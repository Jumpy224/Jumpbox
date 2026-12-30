package io.github.jumpy224.jumpbox

import android.Manifest
import android.app.AlertDialog
import android.content.pm.PackageManager
import android.net.Uri
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject

/**
 * Asks before a website uses the camera, microphone or location. Two questions, because there are
 * two gates: whether this site may (asked and remembered here), and whether Jumpbox may (Android's
 * own dialog, the first time only). Android gives apps no way to offer websites notifications.
 */
class Permissions(private val app: MainActivity) {
    enum class Kind(val words: String, val title: String, vararg val needs: String) {
        CAMERA("use your camera", "Camera", Manifest.permission.CAMERA),
        MICROPHONE("use your microphone", "Microphone", Manifest.permission.RECORD_AUDIO),
        LOCATION("know your location", "Location", Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION),
    }

    class Rule(val site: String, val kind: Kind, val allow: Boolean)

    /** One question at a time; [end] closes it with a "no". */
    private class Ask(val tab: Tab, val end: () -> Unit)
    private var current: Ask? = null

    /** Answers in private tabs, until the last of them closes. */
    private val temporary = ArrayList<Rule>()

    val rules: List<Rule> get() = parse(app.store.sitePermissions)

    fun forget(r: Rule) = save(rules.filter { it.site != r.site || it.kind != r.kind })

    fun endPrivate() = temporary.clear()

    fun ask(tab: Tab, kinds: List<Kind>, answer: (Boolean) -> Unit) {
        val site = site(tab.web?.url)
        // Only for the page being looked at: otherwise it isn't clear who's asking.
        if (site == null || kinds.isEmpty() || !app.isActive(tab) || current != null) return answer(false)
        val known = kinds.map { k -> (if (tab.private) temporary else rules).firstOrNull { it.site == site && it.kind == k }?.allow }
        if (false in known) return answer(false)
        if (null !in known) return androidToo(kinds, answer)

        var answered = false
        fun done(allow: Boolean, remember: Boolean) {
            if (answered) return
            answered = true
            current = null
            if (remember) {
                val new = kinds.map { Rule(site, it, allow) }
                if (tab.private) { temporary.removeAll { it.site == site && it.kind in kinds }; temporary.addAll(new) }
                else save(rules.filter { it.site != site || it.kind !in kinds } + new)
            }
            if (allow) androidToo(kinds, answer) else answer(false)
        }
        val d = AlertDialog.Builder(app)
            .setTitle(site.removePrefix("https://"))
            .setMessage("This site wants to ${kinds.joinToString(" and ") { it.words }}.")
            .setPositiveButton("Allow") { _, _ -> done(true, true) }
            .setNegativeButton("Block") { _, _ -> done(false, true) }
            .setOnDismissListener { done(false, false) } // just "not now"
            .create()
        current = Ask(tab) { d.dismiss() }
        d.show()
    }

    /** The page that asked has gone, or took it back. */
    fun cancel(tab: Tab) {
        current?.takeIf { it.tab === tab }?.end?.invoke()
    }

    private fun androidToo(kinds: List<Kind>, answer: (Boolean) -> Unit) {
        fun held(k: Kind) = k.needs.any { app.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED }
        val missing = kinds.filterNot(::held)
        if (missing.isEmpty()) return answer(true)
        app.askAndroid(missing.flatMap { it.needs.toList() }.toTypedArray()) {
            val ok = kinds.all(::held)
            // After two refusals Android stops asking, and nothing would seem to happen.
            if (!ok) Toast.makeText(app, "Android isn't letting Jumpbox do that. You can change it in Settings, Apps, Jumpbox, Permissions.", Toast.LENGTH_LONG).show()
            answer(ok)
        }
    }

    private fun save(all: List<Rule>) {
        val a = JSONArray()
        for (r in all) a.put(JSONObject().put("site", r.site).put("kind", r.kind.name).put("allow", r.allow))
        app.store.sitePermissions = a.toString()
    }

    private fun parse(s: String): List<Rule> {
        val a = runCatching { JSONArray(s) }.getOrNull() ?: return emptyList()
        return (0 until a.length()).mapNotNull { i ->
            val o = a.optJSONObject(i) ?: return@mapNotNull null
            val kind = Kind.entries.firstOrNull { it.name == o.optString("kind") } ?: return@mapNotNull null
            Rule(o.optString("site"), kind, o.optBoolean("allow"))
        }
    }

    companion object {
        /** "https://example.com": scheme and port count, so http can't use what https was given. */
        fun site(url: String?): String? {
            val u = Uri.parse(url ?: return null)
            val scheme = u.scheme?.lowercase()
            if ((scheme != "https" && scheme != "http") || u.host.isNullOrEmpty()) return null
            val port = if (u.port == -1 || u.port == (if (scheme == "https") 443 else 80)) "" else ":${u.port}"
            return "$scheme://${u.host!!.lowercase()}$port"
        }
    }
}
