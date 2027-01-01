package io.github.jumpy224.jumpbox

import android.content.Context
import android.content.SharedPreferences
import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

class Entry(val url: String, var title: String, val time: Long, val group: Long = 0)

class SavedTabs(val tabs: List<Entry>, val active: Int, val groups: JSONArray?)

/** Settings, bookmarks, history and the open tabs. Private tabs never reach this class. */
class Store(context: Context) {
    private val prefs: SharedPreferences = context.getSharedPreferences("settings", Context.MODE_PRIVATE)
    private val dir: File = context.filesDir
    private val disk = Executors.newSingleThreadExecutor()

    val bookmarks = read("bookmarks.json")
    /** Newest first, each address once. */
    val history = read("history.json")

    /** "dark" | "light" | "system" */
    var theme by Text("theme", "dark")
    var searchEngine by Text("search_engine", "duckduckgo")
    var customSearch by Text("custom_search", "")
    var adblock by Flag("adblock", true)
    var cosmetic by Flag("cosmetic", true)
    var thirdPartyCookies by Flag("third_party_cookies", true)
    var restoreTabs by Flag("restore_tabs", true)
    /** Sites with ads allowed, one per line. */
    var allow by Text("allow", "")
    /** What websites may use: see Permissions. */
    var sitePermissions by Text("site_permissions", "[]")
    /** The user went to allow installs and wants the update to carry on afterwards. */
    var updateWaiting: Boolean
        get() = prefs.getBoolean("update_waiting", false)
        // Written straight away: Android may close the app the moment the permission changes.
        set(v) { prefs.edit().putBoolean("update_waiting", v).commit() }
    /** Recon and the proxy, in the menu. */
    var testingTools by Flag("testing_tools", true)
    var proxyAddress by Text("proxy_address", "127.0.0.1:8080")
    var proxyOn: Boolean
        get() = prefs.getBoolean("proxy_on", false)
        // Written straight away: forgetting it would mean going direct after a restart.
        set(v) { prefs.edit().putBoolean("proxy_on", v).commit() }
    var updateCheck by Flag("update_check", true)
    var lastUpdateCheck: Long
        get() = prefs.getLong("last_update_check", 0)
        set(v) = prefs.edit().putLong("last_update_check", v).apply()
    private var lastVersion by Text("last_version", "")
    /** Updated, and what changed hasn't been looked at yet. */
    var news by Flag("news", false)
    var blockedTotal: Long
        get() = prefs.getLong("blocked_total", 0)
        set(v) = prefs.edit().putLong("blocked_total", v).apply()

    private inner class Text(val key: String, val default: String) {
        operator fun getValue(o: Any?, p: kotlin.reflect.KProperty<*>): String = prefs.getString(key, default) ?: default
        operator fun setValue(o: Any?, p: kotlin.reflect.KProperty<*>, v: String) = prefs.edit().putString(key, v).apply()
    }

    private inner class Flag(val key: String, val default: Boolean) {
        operator fun getValue(o: Any?, p: kotlin.reflect.KProperty<*>): Boolean = prefs.getBoolean(key, default)
        operator fun setValue(o: Any?, p: kotlin.reflect.KProperty<*>, v: Boolean) = prefs.edit().putBoolean(key, v).apply()
    }

    /** Once at each start. */
    fun noteVersion() {
        val before = lastVersion
        if (before == BuildConfig.VERSION_NAME) return
        // 0.8.0 and older didn't keep their version, but they did leave these.
        val used = before.isNotEmpty() || lastUpdateCheck > 0 || blockedTotal > 0
        news = used && Core.newsSince(before, BuildConfig.VERSION_NAME)
        lastVersion = BuildConfig.VERSION_NAME
    }

    fun visit(url: String, title: String) {
        val old = history.indexOfFirst { it.url == url }
        val known = if (old >= 0) history.removeAt(old).title else ""
        history.add(0, Entry(url, title.ifEmpty { known }, System.currentTimeMillis()))
        while (history.size > 3000) history.removeAt(history.size - 1)
        save("history.json", history)
    }

    fun retitle(url: String, title: String) {
        val e = history.firstOrNull { it.url == url } ?: return
        if (e.title != title) {
            e.title = title
            save("history.json", history)
        }
    }

    fun forget(e: Entry) {
        history.remove(e)
        save("history.json", history)
    }

    fun clearHistory() {
        history.clear()
        save("history.json", history)
    }

    fun isBookmarked(url: String) = bookmarks.any { it.url == url }

    fun toggleBookmark(url: String, title: String): Boolean {
        val had = bookmarks.removeAll { it.url == url }
        if (!had) bookmarks.add(Entry(url, title, System.currentTimeMillis()))
        save("bookmarks.json", bookmarks)
        return !had
    }

    /** Adds what isn't there yet. Returns how many that was. */
    fun addBookmarks(list: List<Entry>): Int {
        val have = bookmarks.mapTo(HashSet()) { it.url }
        val new = list.filter { have.add(it.url) }
        bookmarks.addAll(new)
        if (new.isNotEmpty()) save("bookmarks.json", bookmarks)
        return new.size
    }

    fun saveTabs(tabs: List<Entry>, active: Int, groups: JSONArray) {
        val o = JSONObject().put("active", active).put("tabs", json(tabs)).put("groups", groups).toString()
        disk.execute { write("tabs.json", o) }
    }

    fun loadTabs(): SavedTabs {
        val o = runCatching { JSONObject(String(AtomicFile(File(dir, "tabs.json")).readFully())) }.getOrNull()
            ?: return SavedTabs(emptyList(), 0, null)
        return SavedTabs(entries(o.optJSONArray("tabs")), o.optInt("active"), o.optJSONArray("groups"))
    }

    /** Wait for everything to be on disk. */
    fun flush() {
        runCatching { disk.submit {}.get(2, TimeUnit.SECONDS) }
    }

    private fun json(list: List<Entry>) = JSONArray().also { a ->
        for (e in list) a.put(JSONObject().put("url", e.url).put("title", e.title).put("time", e.time).apply { if (e.group != 0L) put("group", e.group) })
    }

    private fun entries(a: JSONArray?): MutableList<Entry> {
        val out = ArrayList<Entry>()
        for (i in 0 until (a?.length() ?: 0)) {
            val o = a!!.optJSONObject(i) ?: continue
            out.add(Entry(o.optString("url"), o.optString("title"), o.optLong("time"), o.optLong("group")))
        }
        return out
    }

    private fun read(name: String): MutableList<Entry> =
        entries(runCatching { JSONArray(String(AtomicFile(File(dir, name)).readFully())) }.getOrNull())

    private fun save(name: String, list: List<Entry>) {
        val copy = list.map { Entry(it.url, it.title, it.time) }
        disk.execute { write(name, json(copy).toString()) }
    }

    /** All or nothing, so a crash can't leave half a file. */
    private fun write(name: String, text: String) {
        val f = AtomicFile(File(dir, name))
        val out = runCatching { f.startWrite() }.getOrNull() ?: return
        runCatching { out.write(text.toByteArray()) }.onSuccess { f.finishWrite(out) }.onFailure { f.failWrite(out) }
    }
}
