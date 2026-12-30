package io.github.jumpy224.jumpbox

import android.app.AlertDialog
import android.app.role.RoleManager
import android.content.Intent
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.Drawable
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.text.Editable
import android.text.TextWatcher
import android.text.format.DateUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.webkit.WebStorage
import android.webkit.WebView
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.GridLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.Toast

/** Everything that isn't a web page: start page, menu, tab list, bookmarks, history, settings. */
class Screens(private val app: MainActivity) {
    private val ui get() = app.ui
    private val p get() = app.colors
    private val store get() = app.store

    // ---------------------------------------------------------------- start page and errors

    fun home(private: Boolean): View {
        val body = ui.column().apply { setPadding(ui.dp(20), ui.dp(48), ui.dp(20), ui.dp(24)) }
        if (private) {
            body.addView(ui.icon(R.drawable.i_mask, p.private), ui.lp(56, 56).apply { gravity = Gravity.CENTER_HORIZONTAL; bottomMargin = ui.dp(12) })
            body.addView(ui.text("Private tab", 22, p.text, true).apply { gravity = Gravity.CENTER }, ui.lp(MATCH_PARENT, WRAP_CONTENT))
            body.addView(ui.text("Pages here aren't added to history, and you're signed out of everything. Cookies and site data are erased when you close your last private tab.\n\nDownloads and bookmarks are kept. Your network and the sites you visit can still see you.", 14, p.muted, lines = 0).apply { setPadding(0, ui.dp(12), 0, 0); setLineSpacing(0f, 1.2f) })
            return scroll(body)
        }
        body.addView(ui.icon(R.drawable.icon_front, 0).apply { imageTintList = null }, ui.lp(110, 110).apply { gravity = Gravity.CENTER_HORIZONTAL })
        // Pages are drawn by a part of Android that updates through the Play Store. If that has
        // stopped, private tabs don't work and known security holes stay open.
        val engine = WebView.getCurrentWebViewPackage()
        if ((engine?.versionName?.substringBefore('.')?.toIntOrNull() ?: 999) < 120) {
            body.addView(ui.item(ui.drawable(R.drawable.i_warning, p.bad), "Android System WebView is out of date", "Tap to update it. Until then browsing is less safe.") {
                runCatching { app.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=${engine?.packageName}"))) }
                    .onFailure { Toast.makeText(app, "Update Android System WebView from your app store", Toast.LENGTH_LONG).show() }
            }.apply { background = ui.press(ui.round(p.surface, 14)) }, ui.lp(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = ui.dp(8); bottomMargin = ui.dp(8) })
        }
        app.updates.describe()?.takeIf { app.updates.state != Updates.State.CHECKING }?.let { (title, sub) ->
            body.addView(ui.item(ui.drawable(R.drawable.i_download, p.accent), title) { app.updates.tap() }.apply {
                if (sub.isNotEmpty()) (getChildAt(1) as LinearLayout).addView(ui.text(sub, 12.5, p.muted, lines = 0))
                background = ui.press(ui.round(p.surface, 14))
            }, ui.lp(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = ui.dp(8); bottomMargin = ui.dp(8) })
        }
        val n = app.blockedTotal()
        if (n > 0) body.addView(ui.text("%,d ads and trackers blocked".format(n), 13.5, p.muted).apply { gravity = Gravity.CENTER }, ui.lp(MATCH_PARENT, WRAP_CONTENT))
        val shown = store.bookmarks.take(12)
        if (shown.isNotEmpty()) {
            val grid = GridLayout(app).apply { columnCount = 4; setPadding(0, ui.dp(28), 0, 0) }
            for (b in shown) grid.addView(tile(b), GridLayout.LayoutParams().apply {
                width = 0
                columnSpec = GridLayout.spec(GridLayout.UNDEFINED, 1f)
            })
            // Keep tiles at a quarter of the width when there are fewer than four.
            for (i in shown.size until 4) grid.addView(View(app), GridLayout.LayoutParams().apply { width = 0; height = 1; columnSpec = GridLayout.spec(GridLayout.UNDEFINED, 1f) })
            body.addView(grid, ui.lp(MATCH_PARENT, WRAP_CONTENT))
        }
        return scroll(body)
    }

    private fun tile(b: Entry): View {
        val host = Uri.parse(b.url).host.orEmpty().removePrefix("www.")
        val letter = ui.text(host.take(1).uppercase(), 20, p.accent, true).apply { gravity = Gravity.CENTER; background = ui.round(p.surface, 14) }
        return ui.column().apply {
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(ui.dp(4), ui.dp(8), ui.dp(4), ui.dp(8))
            background = ui.press(radius = 14)
            addView(letter, ui.lp(50, 50))
            addView(ui.text(b.title.ifEmpty { host }, 12, p.muted).apply { gravity = Gravity.CENTER; setPadding(0, ui.dp(6), 0, 0) }, ui.lp(MATCH_PARENT, WRAP_CONTENT))
            setOnClickListener { app.active?.let { t -> app.load(t, b.url) } }
        }
    }

    fun error(tab: Tab, e: PageError): View {
        val body = ui.column().apply {
            setPadding(ui.dp(28), ui.dp(64), ui.dp(28), ui.dp(24))
            addView(ui.icon(R.drawable.i_warning, if (e.proceed != null || e.title.startsWith("Connection")) p.bad else p.muted), ui.lp(48, 48))
            addView(ui.text(e.title, 22, p.text, true, 0).apply { setPadding(0, ui.dp(14), 0, ui.dp(8)) })
            addView(ui.text(e.detail, 15, p.muted, lines = 0).apply { setLineSpacing(0f, 1.2f) })
            addView(ui.button("Try again", true) { app.load(tab, e.url) }, ui.lp(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = ui.dp(24) })
        }
        e.proceed?.let { go ->
            body.addView(ui.text("If this is your own device, a certificate it made itself is normal.", 13.5, p.muted, lines = 0).apply { setPadding(0, ui.dp(24), 0, ui.dp(10)) })
            body.addView(ui.button("Continue until Jumpbox closes", false) { go() }, ui.lp(WRAP_CONTENT, WRAP_CONTENT))
        }
        return scroll(body)
    }

    private fun scroll(v: View) = ScrollView(app).apply { setBackgroundColor(p.bg); isFillViewport = true; addView(v) }

    // ---------------------------------------------------------------- menu

    fun menu() {
        val tab = app.active ?: return
        val page = !tab.isHome
        ui.sheet { d, body ->
            fun act(f: () -> Unit) = { d.dismiss(); f() }
            val marked = store.isBookmarked(tab.url)
            val tools = ui.row().apply { setPadding(ui.dp(10), 0, ui.dp(10), ui.dp(6)) }
            fun tool(icon: Int, label: String, on: Boolean, color: Int = p.text, f: () -> Unit) {
                val b = ui.iconButton(icon, label, color, act(f))
                b.isEnabled = on
                b.alpha = if (on) 1f else .35f
                tools.addView(b, LinearLayout.LayoutParams(0, ui.dp(48), 1f))
            }
            tool(R.drawable.i_back, "Back", tab.web?.canGoBack() == true) { tab.web?.goBack() }
            tool(R.drawable.i_forward, "Forward", tab.web?.canGoForward() == true) { tab.web?.goForward() }
            if (tab.progress < 100) tool(R.drawable.i_close, "Stop", true) { tab.web?.stopLoading() }
            else tool(R.drawable.i_reload, "Reload", page) { if (tab.error != null || tab.web == null) app.load(tab, tab.url) else tab.web?.reload() }
            tool(if (marked) R.drawable.i_star_on else R.drawable.i_star, if (marked) "Remove bookmark" else "Add bookmark", page, if (marked) p.accent else p.text) {
                val on = store.toggleBookmark(tab.url, tab.label())
                Toast.makeText(app, if (on) "Bookmarked" else "Bookmark removed", Toast.LENGTH_SHORT).show()
            }
            tool(R.drawable.i_share, "Share", page) { app.share(tab.url) }
            body.addView(tools)

            fun add(icon: Int, label: String, f: () -> Unit) = body.addView(ui.item(ui.drawable(icon), label, click = act(f)))
            add(R.drawable.i_plus, "New tab") { app.addTab("", false) }
            add(R.drawable.i_mask, "New private tab") { app.addTab("", true) }
            add(R.drawable.i_bookmark, "Bookmarks") { bookmarks() }
            add(R.drawable.i_history, "History") { history() }
            add(R.drawable.i_download, "Downloads") { downloads() }
            if (page && tab.error == null) {
                add(R.drawable.i_search, "Find in page") { app.openFind() }
                body.addView(ui.item(ui.drawable(R.drawable.i_desktop), "Desktop site", end = ui.text(if (tab.desktop) "On" else "Off", 14, p.muted).apply { setPadding(0, 0, ui.dp(8), 0) }, click = act { app.web.switchDesktop(tab) }))
            }
            add(R.drawable.i_settings, "Settings") { settings() }
        }
    }

    fun shield(tab: Tab) {
        val host = tab.host.removePrefix("www.")
        ui.sheet { d, body ->
            val n = tab.blocked.get()
            body.addView(ui.heading("AD BLOCKER"))
            body.addView(ui.text(if (n == 1) "1 request blocked on this page" else "$n requests blocked on this page", 17, p.text, true).apply { setPadding(ui.dp(18), 0, ui.dp(18), ui.dp(2)) })
            body.addView(ui.note("%,d in total".format(app.blockedTotal())))
            if (store.adblock && !tab.isHome && host.isNotEmpty()) {
                body.addView(ui.toggle("Block ads on $host", null, !Core.allowed(tab.url)) { on ->
                    val sites = store.allow.lines().filter { it.isNotBlank() }
                    // Also lift the parent domain if that's what allows this site.
                    store.allow = (if (on) sites.filter { host != it && !host.endsWith(".$it") } else sites + host).joinToString("\n")
                    app.configureBlocker()
                    d.dismiss()
                    app.reloadFresh(tab)
                })
            }
            body.addView(ui.toggle("Block ads everywhere", null, store.adblock) { on ->
                store.adblock = on
                app.configureBlocker()
                d.dismiss()
                app.reloadFresh(tab)
            })
        }
    }

    fun link(tab: Tab, url: String?, image: String?) {
        if (url == null && image == null) return
        ui.sheet { d, body ->
            fun add(icon: Int, label: String, f: () -> Unit) = body.addView(ui.item(ui.drawable(icon), label) { d.dismiss(); f() })
            val web = url != null && url.startsWith("http")
            body.addView(ui.note(url ?: image!!.take(300)).apply { maxLines = 3; ellipsize = android.text.TextUtils.TruncateAt.END })
            if (web) {
                add(R.drawable.i_plus, "Open in new tab") { app.addTab(url!!, tab.private, after = tab) }
                if (!tab.private) add(R.drawable.i_mask, "Open in private tab") { app.addTab(url!!, true) }
            }
            if (url != null) {
                add(R.drawable.i_copy, "Copy link") { app.copy(url) }
                add(R.drawable.i_share, "Share link") { app.share(url) }
            }
            if (image != null && image.startsWith("http")) {
                add(R.drawable.i_image, "Open image") { app.addTab(image, tab.private, after = tab) }
                add(R.drawable.i_download, "Download image") { app.downloads.ask(tab, image, tab.web?.settings?.userAgentString.orEmpty(), null, null, 0) }
            }
        }
    }

    // ---------------------------------------------------------------- tab list

    fun tabs(private: Boolean): View {
        val list = app.tabs.filter { it.private == private }
        val grid = GridLayout(app).apply {
            columnCount = (resources.displayMetrics.widthPixels / ui.dp(170)).coerceIn(2, 6)
            setPadding(ui.dp(6), ui.dp(6), ui.dp(6), ui.dp(6))
        }
        val cols = grid.columnCount
        for (t in list) grid.addView(card(t), cell())
        for (i in list.size until cols) grid.addView(View(app), cell().apply { height = 1 })
        val body = if (list.isEmpty()) ui.note(if (private) "No private tabs open." else "No tabs open.").apply { gravity = Gravity.CENTER } else grid

        fun side(label: String, on: Boolean, to: Boolean) = ui.text(label, 14, if (on) (if (to) p.private else p.accent) else p.muted, true).apply {
            gravity = Gravity.CENTER
            background = ui.press(if (on) ui.round(p.surface2, 18) else null, 18)
            setPadding(ui.dp(16), 0, ui.dp(16), 0)
            setOnClickListener { app.openOverlay(tabs(to)) }
        }
        val bottom = ui.row().apply {
            setPadding(ui.dp(8), ui.dp(5), ui.dp(4), ui.dp(5))
            addView(side("Tabs", !private, false), ui.lp(WRAP_CONTENT, 40))
            addView(side("Private", private, true), ui.lp(WRAP_CONTENT, 40))
            addView(View(app), LinearLayout.LayoutParams(0, 1, 1f))
            if (list.isNotEmpty()) addView(ui.iconButton(R.drawable.i_trash, "Close all") {
                AlertDialog.Builder(app).setTitle(if (list.size == 1) "Close this tab?" else "Close ${list.size} tabs?")
                    .setPositiveButton("Close") { _, _ -> app.closeOverlay(); app.closeAll(private) }
                    .setNegativeButton("Cancel", null).show()
            }, ui.lp(44, 44))
            addView(ui.iconButton(R.drawable.i_plus, if (private) "New private tab" else "New tab") { app.closeOverlay(); app.addTab("", private) }, ui.lp(44, 44))
            addView(ui.iconButton(R.drawable.i_close, "Close tab list") { app.closeOverlay() }, ui.lp(44, 44))
        }
        return ui.column().apply {
            addView(ScrollView(app).apply { addView(body) }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(bottom)
        }
    }

    private fun cell() = GridLayout.LayoutParams().apply {
        width = 0
        columnSpec = GridLayout.spec(GridLayout.UNDEFINED, 1f)
        setMargins(ui.dp(6), ui.dp(6), ui.dp(6), ui.dp(6))
    }

    private fun card(t: Tab): View {
        val top = ui.row().apply {
            setPadding(ui.dp(10), 0, 0, 0)
            addView(ImageView(app).apply { setImageDrawable(icon(t)) }, ui.lp(16, 16).apply { marginEnd = ui.dp(8) })
            addView(ui.text(t.label(), 13), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(ui.iconButton(R.drawable.i_close, "Close ${t.label()}", p.muted) {
                app.close(t)
                app.openOverlay(tabs(t.private))
            }, ui.lp(38, 38))
        }
        val picture = ImageView(app).apply {
            scaleType = ImageView.ScaleType.MATRIX // from the top left corner, not the middle
            setBackgroundColor(p.surface2)
            t.thumb?.let { b ->
                setImageBitmap(b)
                addOnLayoutChangeListener { v, l, _, r, _, _, _, _, _ ->
                    val s = (r - l).toFloat() / b.width
                    (v as ImageView).imageMatrix = android.graphics.Matrix().apply { setScale(s, s) }
                }
            }
        }
        return ui.column().apply {
            background = ui.round(p.surface, 14, if (app.isActive(t)) (if (t.private) p.private else p.accent) else 0)
            foreground = ui.press(radius = 14)
            clipToOutline = true
            val edge = ui.dp(1.5)
            setPadding(edge, edge, edge, edge)
            addView(top)
            addView(picture, ui.lp(MATCH_PARENT, 170))
            contentDescription = t.label()
            setOnClickListener { app.show(t); app.closeOverlay() }
        }
    }

    private fun icon(t: Tab): Drawable =
        t.icon?.let { BitmapDrawable(app.resources, it) } ?: ui.drawable(if (t.private) R.drawable.i_mask else R.drawable.i_globe, p.muted)

    // ---------------------------------------------------------------- lists

    private fun screen(title: String, body: View, vararg tools: View): View = ui.column().apply {
        addView(ui.row().apply {
            setPadding(ui.dp(6), ui.dp(4), ui.dp(6), ui.dp(4))
            addView(ui.iconButton(R.drawable.i_back, "Go back") { app.closeOverlay() }, ui.lp(44, 44))
            addView(ui.text(title, 18, p.text, true).apply { setPadding(ui.dp(8), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            tools.forEach { addView(it, ui.lp(44, 44)) }
        })
        addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }

    private fun entries(title: String, all: () -> List<Entry>, sub: (Entry) -> String, none: String, remove: (Entry) -> Unit, vararg tools: View) {
        var shown = all()
        val adapter = object : BaseAdapter() {
            override fun getCount() = shown.size
            override fun getItem(i: Int) = shown[i]
            override fun getItemId(i: Int) = i.toLong()
            override fun getView(i: Int, old: View?, parent: ViewGroup): View {
                val e = shown[i]
                val del = ui.iconButton(R.drawable.i_close, "Remove ${e.title}", p.muted) { remove(e); shown = all(); notifyDataSetChanged() }
                return ui.item(null, e.title.ifEmpty { e.url }, sub(e), ui.row().apply { addView(del, ui.lp(40, 40)) }) { open(e.url) }
            }
        }
        val list = ListView(app).apply { divider = null; this.adapter = adapter; selector = ui.round(0, 0) }
        val search = EditText(app).apply {
            background = ui.round(p.surface, 12)
            hint = "Search ${title.lowercase()}"
            setTextColor(p.text)
            setHintTextColor(p.muted)
            textSize = 15f
            isSingleLine = true
            setPadding(ui.dp(14), ui.dp(10), ui.dp(14), ui.dp(10))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(s: Editable?) {
                    val q = s.toString().trim().lowercase()
                    shown = all().filter { it.title.lowercase().contains(q) || it.url.lowercase().contains(q) }
                    adapter.notifyDataSetChanged()
                }
            })
        }
        val body = ui.column().apply {
            if (shown.isEmpty()) addView(ui.note(none)) else {
                addView(search, ui.lp(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(ui.dp(14), ui.dp(4), ui.dp(14), ui.dp(8)) })
                addView(list, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            }
        }
        app.openOverlay(screen(title, body, *tools))
    }

    private fun open(url: String) {
        app.closeOverlay()
        val t = app.active
        if (t != null && t.isHome) app.load(t, url) else app.addTab(url, t?.private == true, after = t)
    }

    private fun bookmarks() = entries("Bookmarks", { store.bookmarks.toList() }, { it.url.removePrefix("https://") },
        "No bookmarks yet. Add one with the star in the menu.", { store.toggleBookmark(it.url, "") })

    private fun history() = entries("History", { store.history.toList() }, { "${ago(it.time)} · ${it.url.removePrefix("https://")}" },
        "Pages you visit show up here.", { store.forget(it) },
        ui.iconButton(R.drawable.i_trash, "Clear history") { clearData() })

    private fun ago(t: Long): CharSequence =
        if (System.currentTimeMillis() - t < DateUtils.MINUTE_IN_MILLIS) "Just now" else DateUtils.getRelativeTimeSpanString(t)

    private fun downloads() {
        val body = ui.column()
        fun fill() {
            body.removeAllViews()
            val all = app.downloads.list()
            if (all.isEmpty()) body.addView(ui.note("Nothing downloaded yet. Files go to your phone's Downloads folder."))
            for (i in all) {
                val del = ui.iconButton(R.drawable.i_trash, "Delete ${i.name}", p.muted) {
                    AlertDialog.Builder(app).setTitle("Delete ${i.name}?").setMessage("The file is deleted from your phone.")
                        .setPositiveButton("Delete") { _, _ -> app.downloads.remove(i); fill() }
                        .setNegativeButton("Cancel", null).show()
                }
                body.addView(ui.item(null, i.name, i.detail, ui.row().apply { addView(del, ui.lp(40, 40)) }) { if (i.done) app.downloads.open(i) else fill() })
            }
        }
        fill()
        app.openOverlay(screen("Downloads", ScrollView(app).apply { addView(body) }, ui.iconButton(R.drawable.i_reload, "Refresh") { fill() }))
    }

    // ---------------------------------------------------------------- settings

    private fun choose(title: String, options: List<Pair<String, String>>, now: String, done: (String) -> Unit) {
        AlertDialog.Builder(app).setTitle(title)
            .setSingleChoiceItems(options.map { it.second }.toTypedArray(), options.indexOfFirst { it.first == now }) { d, i ->
                d.dismiss()
                done(options[i].first)
            }.show()
    }

    private fun settings() {
        val body = ui.column().apply { setPadding(0, 0, 0, ui.dp(24)) }
        fun choice(title: String, options: List<Pair<String, String>>, now: () -> String, set: (String) -> Unit) =
            body.addView(ui.item(null, title, options.firstOrNull { it.first == now() }?.second) { choose(title, options, now()) { set(it) } })

        body.addView(ui.heading("GENERAL"))
        body.addView(ui.item(null, "Make Jumpbox your default browser", "Links from other apps open here") { defaultBrowser() })
        choice("Search engine", ENGINES, { store.searchEngine }) { if (it == "custom") customSearch() else { store.searchEngine = it; settings() } }
        choice("Theme", listOf("dark" to "Dark", "light" to "Light", "system" to "Same as phone"), { store.theme }) {
            store.theme = it
            app.recreate()
        }
        body.addView(ui.toggle("Reopen tabs at start", null, store.restoreTabs) { store.restoreTabs = it })

        body.addView(ui.heading("AD BLOCKER"))
        body.addView(ui.toggle("Block ads and trackers", null, store.adblock) { store.adblock = it; app.configureBlocker() })
        body.addView(ui.toggle("Hide what's left behind", "Empty boxes and ads that are part of the page", store.cosmetic) { store.cosmetic = it; app.configureBlocker() })
        val status = ui.note(Core.status())
        body.addView(ui.item(null, "Update filter lists", "They also update themselves every 12 hours") {
            status.text = "Updating…"
            app.worker.execute {
                Core.refresh(true)
                val s = Core.status()
                app.runOnUiThread { status.text = s }
            }
        })
        body.addView(status)
        val sites = store.allow.lines().filter { it.isNotBlank() }
        if (sites.isNotEmpty()) {
            body.addView(ui.heading("SITES WITH ADS ALLOWED"))
            for (s in sites) body.addView(ui.item(null, s, "Tap to block ads here again") {
                store.allow = store.allow.lines().filter { it != s }.joinToString("\n")
                app.configureBlocker()
                settings()
            })
        }

        body.addView(ui.heading("PRIVACY"))
        body.addView(ui.toggle("Third-party cookies", "Some embedded sign-ins and comments need them. Always off in private tabs.", store.thirdPartyCookies) { on ->
            store.thirdPartyCookies = on
            app.tabs.filter { !it.private }.forEach { t -> t.web?.let { app.web.cookies(false).setAcceptThirdPartyCookies(it, on) } }
        })
        body.addView(ui.item(null, "Clear browsing data") { clearData() })

        body.addView(ui.heading("ABOUT"))
        body.addView(ui.note("Jumpbox ${BuildConfig.VERSION_NAME} for Android\nPages are drawn by Android System WebView ${WebView.getCurrentWebViewPackage()?.versionName.orEmpty()}."))
        if (app.updates.supported) {
            body.addView(ui.toggle("Check for updates", "Every 12 hours. Nothing is installed until you tap it.", store.updateCheck) { store.updateCheck = it })
            updateRow = ui.column().also { body.addView(it) }
            refreshUpdate()
        }
        body.addView(ui.item(null, "Source code", "github.com/Jumpy224/Jumpbox") { open("https://github.com/Jumpy224/Jumpbox") })
        app.openOverlay(screen("Settings", ScrollView(app).apply { addView(body) }))
    }

    private var updateRow: LinearLayout? = null

    /** Keep the line in Settings up to date while a check or download runs. */
    fun refreshUpdate() {
        val row = updateRow ?: return
        val (title, sub) = app.updates.describe() ?: Pair("Check now", if (app.updates.state == Updates.State.CURRENT) "You have the newest version" else "")
        row.removeAllViews()
        row.addView(ui.item(null, title) { app.updates.tap() }.apply {
            if (sub.isNotEmpty()) (getChildAt(0) as LinearLayout).addView(ui.text(sub, 12.5, p.muted, lines = 0))
        })
    }

    private fun customSearch() {
        val e = EditText(app).apply { setText(store.customSearch); hint = "https://example.com/search?q=%s"; isSingleLine = true }
        AlertDialog.Builder(app).setTitle("Your search engine").setMessage("Put %s where the search words go.")
            .setView(ui.column(e).apply { setPadding(ui.dp(22), 0, ui.dp(22), 0) })
            .setPositiveButton("Save") { _, _ ->
                val s = e.text.toString().trim()
                if (s.startsWith("http") && s.contains("%s")) {
                    store.customSearch = s
                    store.searchEngine = "custom"
                    settings()
                } else Toast.makeText(app, "That needs to be an address with %s in it", Toast.LENGTH_LONG).show()
            }.setNegativeButton("Cancel", null).show()
    }

    private fun defaultBrowser() {
        if (Build.VERSION.SDK_INT < 29) {
            runCatching { app.startActivity(Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)) }
                .onFailure { Toast.makeText(app, "Set it in Settings, Apps, Default apps", Toast.LENGTH_LONG).show() }
            return
        }
        val roles = app.getSystemService(RoleManager::class.java)
        if (roles.isRoleHeld(RoleManager.ROLE_BROWSER)) {
            Toast.makeText(app, "Jumpbox is already your default browser", Toast.LENGTH_SHORT).show()
            return
        }
        val ask = if (roles.isRoleAvailable(RoleManager.ROLE_BROWSER)) roles.createRequestRoleIntent(RoleManager.ROLE_BROWSER) else null
        @Suppress("DEPRECATION")
        if (ask == null || runCatching { app.startActivityForResult(ask, 2) }.isFailure) {
            runCatching { app.startActivity(Intent(Settings.ACTION_MANAGE_DEFAULT_APPS_SETTINGS)) }
        }
    }

    private fun clearData() {
        val what = arrayOf("History", "Cookies and site data (signs you out)", "Saved copies of pages")
        val on = booleanArrayOf(true, false, true)
        AlertDialog.Builder(app).setTitle("Clear browsing data")
            .setMultiChoiceItems(what, on) { _, i, v -> on[i] = v }
            .setPositiveButton("Clear") { _, _ ->
                if (on[0]) store.clearHistory()
                if (on[1]) {
                    app.web.cookies(false).removeAllCookies(null)
                    WebStorage.getInstance().deleteAllData()
                }
                if (on[2]) WebView(app).apply { clearCache(true); destroy() }
                app.closeOverlay()
                Toast.makeText(app, "Cleared", Toast.LENGTH_SHORT).show()
            }.setNegativeButton("Cancel", null).show()
    }

    private companion object {
        val ENGINES = listOf("duckduckgo" to "DuckDuckGo", "google" to "Google", "bing" to "Bing", "brave" to "Brave", "startpage" to "Startpage", "ecosia" to "Ecosia", "custom" to "Custom")
    }
}
