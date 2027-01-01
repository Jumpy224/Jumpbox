package io.github.jumpy224.jumpbox

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream

/** Bookmarks in and out of the HTML file that browsers on a computer use. */
class BookmarkFiles(private val app: MainActivity) {
    // Every kind of file: not all phones know that this one is HTML.
    fun import() = launch(Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*"), OPEN)

    fun export() = launch(Intent(Intent.ACTION_CREATE_DOCUMENT).setType("text/html").putExtra(Intent.EXTRA_TITLE, "jumpbox-bookmarks.html"), SAVE)

    private fun launch(i: Intent, request: Int) {
        @Suppress("DEPRECATION")
        if (runCatching { app.startActivityForResult(i.addCategory(Intent.CATEGORY_OPENABLE), request) }.isFailure) say("This phone has no app for choosing files.")
    }

    /** True if this was about us. */
    fun result(request: Int, result: Int, data: Intent?): Boolean {
        if (request != OPEN && request != SAVE) return false
        val uri = data?.data?.takeIf { result == Activity.RESULT_OK } ?: return true
        if (request == OPEN) read(uri) else write(uri)
        return true
    }

    private fun read(uri: Uri) = app.worker.execute {
        val file = runCatching { app.contentResolver.openInputStream(uri)!!.use { it.upTo(60_000_000) } }.getOrNull()
        val marks = file?.let { Core.readBookmarks(it) }.orEmpty()
        app.runOnUiThread {
            if (file == null) return@runOnUiThread say("Couldn't read that file.")
            if (marks.isEmpty()) return@runOnUiThread say("That isn't a bookmark file. Export your bookmarks as an HTML file in the other browser first.")
            val all = JSONArray(marks)
            val found = (0 until all.length()).map { all.getJSONObject(it) }
            // There are no folders here, but what was on the bookmarks bar matters most.
            val (bar, rest) = found.partition { it.optString("folder").isEmpty() }
            val n = app.store.addBookmarks((bar + rest).map { Entry(it.getString("url"), it.getString("title"), it.optLong("added") * 1000) })
            say(when {
                found.isEmpty() -> "There are no websites in that file."
                n == 0 -> "You already have all of those."
                n == 1 -> "Imported 1 bookmark."
                else -> "Imported $n bookmarks."
            })
        }
    }

    private fun write(uri: Uri) {
        val all = JSONArray()
        for (b in app.store.bookmarks) all.put(JSONObject().put("url", b.url).put("title", b.title).put("folder", "").put("added", b.time / 1000))
        app.worker.execute {
            val ok = runCatching { app.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(Core.writeBookmarks(all.toString()).toByteArray()) } }.isSuccess
            app.runOnUiThread { say(if (ok) "Bookmarks exported." else "Couldn't save the file there.") }
        }
    }

    private fun say(text: String) = Toast.makeText(app, text, Toast.LENGTH_LONG).show()

    private fun java.io.InputStream.upTo(max: Int): ByteArray {
        val out = ByteArrayOutputStream()
        val b = ByteArray(65536)
        while (true) {
            val n = read(b)
            if (n < 0) return out.toByteArray()
            check(out.size() + n <= max)
            out.write(b, 0, n)
        }
    }

    private companion object {
        const val OPEN = 20
        const val SAVE = 21
    }
}
