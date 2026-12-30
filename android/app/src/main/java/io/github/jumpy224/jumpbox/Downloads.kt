package io.github.jumpy224.jumpbox

import android.app.AlertDialog
import android.app.DownloadManager
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.text.format.Formatter
import android.webkit.URLUtil
import android.widget.Toast

/** Android's own download service does the work, so downloads carry on if Jumpbox closes. */
class Downloads(private val app: MainActivity) {
    private val service = app.getSystemService(DownloadManager::class.java)

    class Item(val id: Long, val name: String, val detail: String, val done: Boolean)

    fun ask(tab: Tab, url: String, agent: String, disposition: String?, mime: String?, size: Long) {
        if (!url.startsWith("http")) {
            Toast.makeText(app, "This kind of download isn't supported yet", Toast.LENGTH_LONG).show()
            return
        }
        val name = URLUtil.guessFileName(url, disposition, mime)
        val from = Uri.parse(url).host.orEmpty()
        val about = if (size > 0) "${Formatter.formatShortFileSize(app, size)} from $from" else "From $from"
        val direct = if (app.proxy.on) "\n\nAndroid downloads it directly, not through the proxy." else ""
        AlertDialog.Builder(app)
            .setTitle("Download $name?")
            .setMessage((if (name.endsWith(".apk", true)) "$about\n\nThis is an app. Only install it if you trust where it came from." else about) + direct)
            .setPositiveButton("Download") { _, _ -> app.whenAllowedToSave { start(tab, url, agent, mime, name) } }
            .setNegativeButton("Cancel", null)
            .show()
    }

    private fun start(tab: Tab, url: String, agent: String, mime: String?, name: String) {
        runCatching {
            val r = DownloadManager.Request(Uri.parse(url))
                .setTitle(name)
                .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                .setDestinationInExternalPublicDir(Environment.DIRECTORY_DOWNLOADS, name)
                .addRequestHeader("User-Agent", agent)
            if (!mime.isNullOrEmpty()) r.setMimeType(mime)
            app.web.cookies(tab.private).getCookie(url)?.let { r.addRequestHeader("Cookie", it) }
            service.enqueue(r)
        }.onSuccess { Toast.makeText(app, "Downloading $name", Toast.LENGTH_SHORT).show() }
            .onFailure { Toast.makeText(app, "Couldn't start the download", Toast.LENGTH_LONG).show() }
    }

    /** Newest first. */
    fun list(): List<Item> {
        val out = ArrayList<Item>()
        service.query(DownloadManager.Query())?.use { c ->
            fun text(k: String) = c.getString(c.getColumnIndexOrThrow(k)).orEmpty()
            fun number(k: String) = c.getLong(c.getColumnIndexOrThrow(k))
            while (c.moveToNext()) {
                val state = number(DownloadManager.COLUMN_STATUS).toInt()
                val total = number(DownloadManager.COLUMN_TOTAL_SIZE_BYTES)
                val got = number(DownloadManager.COLUMN_BYTES_DOWNLOADED_SO_FAR)
                val detail = when (state) {
                    DownloadManager.STATUS_SUCCESSFUL -> Formatter.formatShortFileSize(app, total)
                    DownloadManager.STATUS_FAILED -> "Failed"
                    DownloadManager.STATUS_PAUSED -> "Waiting for a connection"
                    else -> if (total > 0) "${got * 100 / total}%" else "Downloading"
                }
                out.add(Item(number(DownloadManager.COLUMN_ID), text(DownloadManager.COLUMN_TITLE), detail, state == DownloadManager.STATUS_SUCCESSFUL))
            }
        }
        return out.sortedByDescending { it.id }
    }

    fun open(item: Item) {
        val uri = service.getUriForDownloadedFile(item.id)
        val i = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, service.getMimeTypeForDownloadedFile(item.id))
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (uri == null || runCatching { app.startActivity(i) }.isFailure) {
            Toast.makeText(app, "No app can open this file", Toast.LENGTH_LONG).show()
        }
    }

    /** Also stops it if it's still going, and deletes the file. */
    fun remove(item: Item) = service.remove(item.id)
}
