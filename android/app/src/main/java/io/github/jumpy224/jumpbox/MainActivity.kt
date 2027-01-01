package io.github.jumpy224.jumpbox

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Color
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputType
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.PixelCopy
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebView
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedDispatcher
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

class MainActivity : Activity() {
    lateinit var store: Store
    lateinit var colors: Palette
    lateinit var ui: Ui
    lateinit var web: Web
    lateinit var downloads: Downloads
    lateinit var updates: Updates
    lateinit var proxy: Proxy
    val permissions = Permissions(this)
    val groups = Groups(this)
    val bookmarkFiles = BookmarkFiles(this)
    private lateinit var screens: Screens

    val tabs = ArrayList<Tab>()
    var active: Tab? = null
        private set
    private var nextId = 1L
    private val main = Handler(Looper.getMainLooper())
    val worker = Executors.newSingleThreadExecutor()!!

    private lateinit var root: FrameLayout
    private lateinit var column: LinearLayout
    private lateinit var content: FrameLayout
    private lateinit var progressBar: ProgressBar
    private lateinit var bar: SwipeRow
    private lateinit var around: PullDown
    private lateinit var pill: LinearLayout
    private lateinit var address: TextView
    /** The tab that's next to this one, while the bar is being dragged. */
    private lateinit var beside: TextView
    private lateinit var edit: EditText
    private lateinit var security: ImageView
    private lateinit var shieldCount: TextView
    private lateinit var tabCount: TextView
    private lateinit var findBar: LinearLayout
    private lateinit var findEdit: EditText
    private lateinit var findCount: TextView
    private lateinit var suggestions: LinearLayout
    private lateinit var suggestionBox: ScrollView
    /** Tab grid, history and so on: covers the page. */
    private lateinit var cover: FrameLayout
    private var editing = false

    private var fullscreen: Pair<View, WebChromeClient.CustomViewCallback>? = null
    private var filePicked: ValueCallback<Array<Uri>>? = null

    override fun onCreate(state: Bundle?) {
        store = Store(this)
        store.noteVersion()
        val light = when (store.theme) {
            "light" -> true
            "system" -> resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK != Configuration.UI_MODE_NIGHT_YES
            else -> false
        }
        // Websites follow this too: it's what prefers-color-scheme tells them.
        setTheme(if (light) R.style.Light else R.style.Dark)
        super.onCreate(state)
        colors = Palette(light)
        ui = Ui(this, colors)

        Core.init(File(filesDir, "adblock").path)
        configureBlocker()
        proxy = Proxy(this)
        web = Web(this)
        downloads = Downloads(this)
        updates = Updates(this)
        current = this
        screens = Screens(this)
        worker.execute {
            Core.load()
            web.listsLoaded.countDown()
            if (Core.needsRefresh(12)) Core.refresh(false)
        }

        build()
        if (Build.VERSION.SDK_INT >= 33) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT) { back() }
        }

        if (store.restoreTabs || state != null) {
            val saved = store.loadTabs()
            groups.restore(saved.groups)
            for (e in saved.tabs) tabs.add(Tab(nextId++, false, e.url, e.title).apply { group = e.group.takeIf { it != 0L } })
            active = tabs.getOrNull(saved.active) ?: tabs.lastOrNull()
            groups.tidy()
        }
        // After a restart by Android the old intent comes back; its page is already a tab.
        if (state != null || !openFrom(intent)) show(active ?: addTab("", private = false, show = false))
        proxy.start {
            holdPages = false
            active?.let { show(it) }
        }
    }

    /** True while the way out to the network is being set up: nothing may load until it's known. */
    var holdPages = true

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        openFrom(intent)
    }

    /** A link from another app. */
    private fun openFrom(i: Intent?): Boolean {
        val url = i?.takeIf { it.action == Intent.ACTION_VIEW }?.dataString ?: return false
        val scheme = Uri.parse(url).scheme?.lowercase()
        if (scheme != "http" && scheme != "https") return false
        if (i.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return false
        closeOverlay()
        addTab(url, private = false)
        return true
    }

    // ---------------------------------------------------------------- layout

    private fun build() {
        content = FrameLayout(this)
        progressBar = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = 100
            progressTintList = android.content.res.ColorStateList.valueOf(colors.accent)
            progressBackgroundTintList = android.content.res.ColorStateList.valueOf(Color.TRANSPARENT)
            visibility = View.INVISIBLE
        }
        suggestions = ui.column()
        suggestionBox = ScrollView(this).apply {
            addView(suggestions)
            setBackgroundColor(colors.bg)
            isFillViewport = false
            visibility = View.GONE
        }

        security = ui.icon(R.drawable.i_search, colors.muted)
        fun hostName() = ui.text("", 15).apply {
            // Keep the end in view: that's the part of a host name that says whose it is.
            ellipsize = TextUtils.TruncateAt.START
            isSingleLine = true
            gravity = Gravity.CENTER_VERTICAL
        }
        address = hostName().apply { contentDescription = "Address bar" }
        beside = hostName().apply { visibility = View.GONE }
        edit = EditText(this).apply {
            background = null
            setTextColor(colors.text)
            setHintTextColor(colors.muted)
            textSize = 15f
            hint = "Search or enter address"
            isSingleLine = true
            setPadding(0, 0, 0, 0)
            setSelectAllOnFocus(true)
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            visibility = View.GONE
            contentDescription = "Edit address"
            setOnEditorActionListener { _, _, _ -> go(text.toString()); true }
            addTextChangedListener(onText { if (editing) suggest(it) })
        }
        pill = ui.row(security).apply {
            background = ui.press(ui.round(colors.surface, 22))
            setPadding(ui.dp(12), 0, ui.dp(12), 0)
            // All in the same place, so each has the whole width when it's the one that shows.
            val place = FrameLayout(context).apply {
                for (v in listOf(address, beside, edit)) addView(v, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            }
            addView(place, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { marginStart = ui.dp(8) })
            setOnClickListener { if (!sliding) startEditing() }
        }
        security.layoutParams = ui.lp(17, 17)

        shieldCount = ui.text("", 9.5, colors.onAccent, true).apply {
            background = ui.round(colors.accent, 7)
            setPadding(ui.dp(4), 0, ui.dp(4), 0)
            visibility = View.GONE
        }
        val shield = FrameLayout(this).apply {
            addView(ui.icon(R.drawable.i_shield), FrameLayout.LayoutParams(ui.dp(23), ui.dp(23), Gravity.CENTER))
            addView(shieldCount, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.TOP or Gravity.END).apply { topMargin = ui.dp(4); marginEnd = ui.dp(1) })
            background = ui.press(radius = 22)
            contentDescription = "Ad blocker"
            setOnClickListener { active?.let { screens.shield(it) } }
        }
        tabCount = ui.text("1", 12, colors.text, true).apply {
            gravity = Gravity.CENTER
            background = ui.round(Color.TRANSPARENT, 6, colors.text)
        }
        val tabButton = FrameLayout(this).apply {
            addView(tabCount, FrameLayout.LayoutParams(ui.dp(24), ui.dp(22), Gravity.CENTER))
            background = ui.press(radius = 22)
            contentDescription = "Tabs"
            setOnClickListener { openTabs() }
            setOnLongClickListener { addTab("", active?.private == true); true }
        }
        bar = SwipeRow(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            canDrag = { !editing && !sliding && cover.visibility != View.VISIBLE }
            onDrag = { dragTab(it) }
            onDrop = { by, speed -> dropTab(by, speed) }
            setPadding(ui.dp(4), ui.dp(5), ui.dp(4), ui.dp(5))
            addView(shield, ui.lp(44, 44))
            addView(pill, LinearLayout.LayoutParams(0, ui.dp(42), 1f).apply { marginStart = ui.dp(2); marginEnd = ui.dp(2) })
            addView(tabButton, ui.lp(44, 44))
            addView(ui.iconButton(R.drawable.i_menu, "Menu") { screens.menu() }, ui.lp(40, 44))
        }

        findCount = ui.text("", 13, colors.muted)
        findEdit = EditText(this).apply {
            background = null
            setTextColor(colors.text)
            setHintTextColor(colors.muted)
            hint = "Find in page"
            textSize = 15f
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setOnEditorActionListener { _, _, _ -> active?.web?.findNext(true); true }
            addTextChangedListener(onText { active?.web?.findAllAsync(it); if (it.isEmpty()) findCount.text = "" })
        }
        findBar = ui.row().apply {
            setPadding(ui.dp(16), ui.dp(5), ui.dp(4), ui.dp(5))
            addView(findEdit, LinearLayout.LayoutParams(0, ui.dp(44), 1f))
            addView(findCount)
            addView(ui.iconButton(R.drawable.i_up, "Previous match") { active?.web?.findNext(false) }, ui.lp(44, 44))
            addView(ui.iconButton(R.drawable.i_down, "Next match") { active?.web?.findNext(true) }, ui.lp(44, 44))
            addView(ui.iconButton(R.drawable.i_close, "Close find") { closeFind() }, ui.lp(44, 44))
            visibility = View.GONE
        }

        around = PullDown(this, ui).apply {
            canPull = { log("ask editing=$editing same=${content.getChildAt(0) === active?.web} up=${active?.web?.canScrollVertically(-1)} y=${active?.web?.scrollY} url=${active?.web?.url} progress=${active?.web?.progress}"); active?.web?.let { content.getChildAt(0) === it && !editing && !it.canScrollVertically(-1) } == true }
            onRefresh = { active?.let { log("reload ${it.url} web=${it.web?.url} progress=${it.web?.progress} scroll=${it.web?.scrollY} error=${it.error}"); reload(it) } }
            mayPull = { x, y, answer ->
                // Sites can say they don't want this. And before about 2020, WebView also called it
                // the top of the page when a list inside it was being scrolled.
                active?.web?.evaluateJavascript("""(()=>{const keep=e=>(e&&getComputedStyle(e).overscrollBehaviorY||'auto')!=='auto';
                    if(keep(document.documentElement)||keep(document.body))return 0;
                    for(let e=document.elementFromPoint($x*innerWidth,$y*innerHeight);e;e=e.parentElement)if(e.scrollTop>0&&e!==document.scrollingElement)return 0;
                    return 1})()""") { answer(it == "1") }
            }
            addView(content, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(suggestionBox, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(progressBar, FrameLayout.LayoutParams(MATCH_PARENT, ui.dp(3), Gravity.BOTTOM))
            addBadge()
        }
        column = ui.column().apply {
            addView(around, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(findBar)
            addView(bar)
        }
        cover = FrameLayout(this).apply {
            setBackgroundColor(colors.bg)
            visibility = View.GONE
            isClickable = true
        }
        root = FrameLayout(this).apply {
            setBackgroundColor(colors.bg)
            addView(column, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(cover, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            setOnApplyWindowInsetsListener { _, i ->
                val b = ui.bars(i, keyboard = true)
                column.setPadding(b.left, b.top, b.right, b.bottom)
                cover.setPadding(b.left, b.top, b.right, b.bottom)
                if (Build.VERSION.SDK_INT >= 30) WindowInsets.CONSUMED else @Suppress("DEPRECATION") i.consumeSystemWindowInsets()
            }
        }
        if (Build.VERSION.SDK_INT >= 30) window.setDecorFitsSystemWindows(false)
        setContentView(root)
    }

    private fun onText(f: (String) -> Unit) = object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun afterTextChanged(s: Editable?) = f(s.toString())
    }

    // ---------------------------------------------------------------- tabs

    fun isActive(tab: Tab) = tab === active

    /** [join]: go in the group of the tab it was opened from. */
    fun addTab(url: String, private: Boolean, after: Tab? = null, show: Boolean = true, join: Boolean = true): Tab {
        val tab = Tab(nextId++, private, url)
        tab.parent = after?.id
        val at = if (after != null) tabs.indexOf(after) + 1 else tabs.size
        tabs.add(at.coerceIn(0, tabs.size), tab)
        if (join) tab.group = after?.group
        groups.tidy()
        if (show) show(tab) else refreshBar()
        return tab
    }

    fun show(tab: Tab) {
        stopEditing()
        closeFind()
        if (active !== tab) active?.lastUsed = System.currentTimeMillis()
        active = tab
        tab.lastUsed = System.currentTimeMillis()
        // Private pages stay out of screenshots and the app switcher.
        if (tab.private) window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else window.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (tab.web == null && !tab.isHome && tab.error == null && !holdPages) wake(tab)
        layoutContent()
        limitMemory()
        refreshBar()
        saveSoon()
    }

    private fun wake(tab: Tab) {
        val w = web.create(tab)
        if (w == null) {
            tab.error = PageError("Private tabs need a newer WebView", "Update Android System WebView from the Play Store, then try again.", tab.url)
        } else {
            w.loadUrl(tab.url)
        }
    }

    /** Put what the active tab is showing on screen: a start page, an error or the website. */
    private fun layoutContent() {
        val tab = active ?: return
        val e = tab.error
        val view = when {
            e != null -> screens.error(tab, e)
            tab.isHome -> screens.home(tab.private)
            else -> tab.web
        }
        if (view != null && content.getChildAt(0) === view) return
        content.replace(view)
        if (e == null && !tab.isHome) tab.web?.requestFocus()
    }

    fun load(tab: Tab, url: String) {
        tab.error = null
        tab.url = url
        tab.page = url
        val w = tab.web
        if (w == null) {
            if (tab === active) show(tab)
            return
        }
        w.loadUrl(url)
        if (tab === active) layoutContent()
        refreshBar()
    }

    fun close(tab: Tab) {
        val at = tabs.indexOf(tab)
        if (at < 0) return
        tabs.removeAt(at)
        tab.web?.let { Web.destroy(it) }
        tab.web = null
        Core.forgetTab(tab.id)
        permissions.cancel(tab)
        if (tab.private && tabs.none { it.private }) {
            web.endPrivate()
            permissions.endPrivate()
        }
        groups.tidy()
        if (tab === active) {
            active = null
            val next = tabs.firstOrNull { it.id == tab.parent }
                ?: tabs.filter { it.private == tab.private }.maxByOrNull { it.lastUsed }
                ?: tabs.maxByOrNull { it.lastUsed }
            if (next != null) show(next) else addTab("", false)
        }
        refreshBar()
        saveSoon()
    }

    fun closeAll(private: Boolean) {
        val gone = tabs.filter { it.private == private }
        // The one on screen last, so the others aren't loaded on the way.
        for (t in gone.sortedBy { it === active }) close(t)
    }

    /** Free a tab's page. It reloads when it's next looked at. */
    fun sleep(tab: Tab) {
        val w = tab.web ?: return
        tab.web = null
        Web.destroy(w)
    }

    private fun limitMemory() {
        tabs.filter { it.web != null && it !== active }.sortedByDescending { it.lastUsed }.drop(7).forEach { sleep(it) }
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        @Suppress("DEPRECATION")
        if (level == TRIM_MEMORY_RUNNING_CRITICAL || level >= TRIM_MEMORY_MODERATE) tabs.filter { it !== active }.forEach { sleep(it) }
    }

    private val save = Runnable {
        val keep = tabs.filter { !it.private && !it.isHome && it.url != "about:blank" }
        store.saveTabs(keep.map { Entry(it.url, it.title, 0, it.group ?: 0) }, keep.indexOf(active), groups.json(keep))
    }

    fun saveSoon() {
        main.removeCallbacks(save)
        main.postDelayed(save, 800)
    }

    // ---------------------------------------------------------------- what pages report

    fun changed(tab: Tab) {
        if (tab === active) {
            layoutContent()
            refreshBar()
            progress(tab)
            main.removeCallbacks(picture)
            if (tab.progress == 100) main.postDelayed(picture, 600)
        }
        saveSoon()
    }

    /** Keep the tab's preview up to date while it's the one on screen. */
    private val picture = Runnable {
        val tab = active ?: return@Runnable
        if (cover.visibility == View.VISIBLE || editing || !hasWindowFocus()) return@Runnable
        snapshot { b -> if (b != null && tab === active) tab.thumb = b }
    }

    fun reload(tab: Tab) {
        if (tab.error != null || tab.web == null) load(tab, tab.url) else tab.web?.reload()
    }

    /** From a page that's being pulled down at its top. */
    fun pulled(page: WebView) {
        if (active?.web === page) around.pageIsAtTop()
    }

    /** Reload without reusing scripts and pictures already in memory: those skip the ad blocker. */
    fun reloadFresh(tab: Tab) {
        val w = tab.web ?: return
        w.clearCache(false)
        w.reload()
    }

    fun progress(tab: Tab) {
        if (tab !== active) return
        progressBar.progress = tab.progress
        progressBar.visibility = if (tab.progress < 100 && !tab.isHome) View.VISIBLE else View.INVISIBLE
    }

    private var unsavedBlocked = 0L

    fun countBlocked(tab: Tab) {
        unsavedBlocked++
        if (tab === active) refreshShield(tab)
    }

    private fun refreshShield(tab: Tab) {
        val n = tab.blocked.get()
        shieldCount.text = if (n > 99) "99+" else "$n"
        shieldCount.visibility = if (n > 0) View.VISIBLE else View.GONE
    }

    fun refreshBar() {
        val tab = active ?: return
        tabCount.text = tabs.count { it.private == tab.private }.let { if (it > 99) "99" else "$it" }
        val tint = if (tab.private) colors.private else colors.text
        tabCount.setTextColor(tint)
        tabCount.background = ui.round(Color.TRANSPARENT, 6, tint)
        address.text = nameOf(tab)
        address.setTextColor(if (tab.isHome) colors.muted else colors.text)
        val secure = tab.url.startsWith("https:") && tab.error == null && !web.isUnverified(tab.host)
        val (icon, color) = when {
            tab.isHome -> Pair(if (tab.private) R.drawable.i_mask else R.drawable.i_search, if (tab.private) colors.private else colors.muted)
            secure -> Pair(R.drawable.i_lock, colors.muted)
            else -> Pair(R.drawable.i_warning, colors.bad)
        }
        security.setImageResource(icon)
        security.imageTintList = android.content.res.ColorStateList.valueOf(color)
        security.contentDescription = if (tab.isHome) null else if (secure) "Secure connection" else "Not secure"
        // Hard to miss, so nobody forgets that everything is going through it, or that it isn't.
        val route = if (proxy.on) "Address bar, proxy on" else "Address bar"
        if (pill.contentDescription != route) {
            pill.contentDescription = route
            pill.background = ui.press(ui.round(colors.surface, 22, if (proxy.on) Groups.COLORS.getValue("orange") else 0))
        }
        refreshShield(tab)
        progress(tab)
    }

    private fun nameOf(tab: Tab) = if (tab.isHome) "Search or enter address" else tab.host.ifEmpty { tab.url }

    // ---------------------------------------------------------------- dragging the bar to change tabs

    /** Going to the next tab, or back to where it was. */
    private var sliding = false

    /** The tab on that side, in the order of the tab list. Private and normal tabs stay apart. */
    private fun neighbour(side: Int): Tab? {
        val tab = active ?: return null
        val row = tabs.filter { it.private == tab.private }
        return row.getOrNull(row.indexOf(tab) + side)
    }

    /** Dragging left brings in the tab on the right. */
    private var side = 1

    private fun dragTab(by: Float) {
        side = if (by < 0) 1 else -1
        val next = neighbour(side)
        val width = address.width.toFloat()
        // Nothing there: it gives a little, so it's clear that the gesture works.
        address.translationX = if (next == null) by / 5 else by.coerceIn(-width, width)
        beside.visibility = if (next == null) View.GONE else View.VISIBLE
        if (next != null) {
            beside.text = nameOf(next)
            beside.setTextColor(if (next.isHome) colors.muted else colors.text)
            beside.translationX = address.translationX + side * width
        }
    }

    private fun dropTab(by: Float, speed: Float) {
        val next = neighbour(side)
        val width = address.width.toFloat()
        val flung = Math.abs(speed) > ui.dp(500) && (speed < 0) == (by < 0)
        val go = next != null && by != 0f && (Math.abs(by) > width / 3 || flung)
        val to = if (go) -side * width else 0f
        sliding = true
        beside.animate().translationX(to + side * width).setDuration(130).start()
        address.animate().translationX(to).setDuration(130).withEndAction {
            sliding = false
            address.translationX = 0f
            beside.visibility = View.GONE
            // It may have been closed in the meantime.
            if (go && next != null && next in tabs) show(next)
        }.start()
    }

    // ---------------------------------------------------------------- address bar

    fun startEditing() {
        val tab = active ?: return
        closeFind()
        editing = true
        address.visibility = View.GONE
        edit.visibility = View.VISIBLE
        edit.imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI or
            (if (tab.private) EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING else 0)
        edit.setText(tab.url)
        suggestionBox.visibility = View.VISIBLE
        suggest("")
        edit.requestFocus()
        edit.selectAll()
        getSystemService(InputMethodManager::class.java).showSoftInput(edit, 0)
    }

    private fun stopEditing() {
        if (!editing) return
        editing = false
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(edit.windowToken, 0)
        edit.clearFocus()
        edit.visibility = View.GONE
        address.visibility = View.VISIBLE
        suggestionBox.visibility = View.GONE
    }

    private fun go(input: String) {
        val tab = active ?: return
        stopEditing()
        val url = Core.resolve(input, store.searchEngine, store.customSearch)
        if (url.isNotEmpty()) load(tab, url)
    }

    /** From what's already on the phone. Nothing typed is sent anywhere until Go is pressed. */
    private fun suggest(typed: String) {
        val q = typed.trim().lowercase()
        suggestions.removeAllViews()
        val tab = active ?: return
        fun match(url: String, title: String) = q.split(' ').all { url.lowercase().contains(it) || title.lowercase().contains(it) }
        fun row(icon: Int, title: String, url: String, click: () -> Unit) =
            suggestions.addView(ui.item(ui.drawable(icon, colors.muted), title.ifEmpty { url }, url.removePrefix("https://"), click = click))

        if (q.isEmpty() || typed == tab.url) {
            if (!tab.isHome) {
                suggestions.addView(ui.item(ui.drawable(R.drawable.i_copy, colors.muted), "Copy this address") { copy(tab.url); stopEditing() })
                suggestions.addView(ui.item(ui.drawable(R.drawable.i_share, colors.muted), "Share") { stopEditing(); share(tab.url) })
            }
            return
        }
        val seen = HashSet<String>()
        tabs.filter { it !== tab && it.private == tab.private && !it.isHome && match(it.url, it.title) }.take(3).forEach { t ->
            seen.add(t.url)
            row(R.drawable.i_copy, "Switch to tab: ${t.label()}", t.url) { show(t) }
        }
        store.bookmarks.filter { match(it.url, it.title) && seen.add(it.url) }.take(4).forEach { b ->
            row(R.drawable.i_star, b.title, b.url) { stopEditing(); load(tab, b.url) }
        }
        store.history.asSequence().filter { match(it.url, it.title) && seen.add(it.url) }.take(8).forEach { h ->
            row(R.drawable.i_history, h.title, h.url) { stopEditing(); load(tab, h.url) }
        }
    }

    // ---------------------------------------------------------------- find in page

    fun openFind() {
        val w = active?.web ?: return
        w.setFindListener { at, n, _ -> findCount.text = if (findEdit.text.isEmpty()) "" else if (n == 0) "None" else "${at + 1}/$n" }
        findBar.visibility = View.VISIBLE
        bar.visibility = View.GONE
        findEdit.requestFocus()
        findEdit.selectAll()
        getSystemService(InputMethodManager::class.java).showSoftInput(findEdit, 0)
    }

    private fun closeFind() {
        if (findBar.visibility != View.VISIBLE) return
        active?.web?.clearMatches()
        findEdit.setText("")
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(findEdit.windowToken, 0)
        findBar.visibility = View.GONE
        bar.visibility = View.VISIBLE
    }

    // ---------------------------------------------------------------- overlays

    fun openOverlay(view: View) {
        stopEditing()
        closeFind()
        cover.replace(view)
        cover.visibility = View.VISIBLE
        // Screen readers shouldn't wander into the page underneath.
        column.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
    }

    fun closeOverlay() {
        cover.visibility = View.GONE
        cover.removeAllViews()
        column.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
        // The page may have changed underneath, or bookmarks on the start page.
        content.removeAllViews()
        layoutContent()
        refreshBar()
    }

    private fun openTabs() {
        stopEditing()
        val tab = active
        snapshot { bitmap ->
            if (bitmap != null) tab?.thumb = bitmap
            openOverlay(screens.tabs(tab?.private == true))
        }
    }

    /** A small picture of the page on screen, for its card in the tab list. */
    private fun snapshot(done: (Bitmap?) -> Unit) {
        val at = IntArray(2).also { content.getLocationInWindow(it) }
        if (content.width == 0 || content.height == 0) return done(null)
        val area = Rect(at[0], at[1], at[0] + content.width, at[1] + content.height)
        val w = ui.dp(180)
        val b = Bitmap.createBitmap(w, (w.toLong() * content.height / content.width).toInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
        runCatching { PixelCopy.request(window, area, b, { r -> done(b.takeIf { r == PixelCopy.SUCCESS }) }, main) }.onFailure { done(null) }
    }

    // ---------------------------------------------------------------- back

    @android.annotation.SuppressLint("GestureBackNavigation") // newer versions use the callback registered in onCreate
    @Deprecated("Used before Android 13")
    override fun onBackPressed() = back()

    private fun back() {
        val tab = active
        when {
            fullscreen != null -> leaveFullscreen()
            editing -> stopEditing()
            findBar.visibility == View.VISIBLE -> closeFind()
            cover.visibility == View.VISIBLE -> closeOverlay()
            tab == null -> moveTaskToBack(true)
            tab.error != null && tab.web?.canGoBack() == true -> { tab.error = null; tab.web?.goBack(); layoutContent() }
            tab.error == null && tab.web?.canGoBack() == true -> tab.web?.goBack()
            tab.parent != null && tabs.any { it.id == tab.parent } -> close(tab)
            else -> moveTaskToBack(true)
        }
    }

    // ---------------------------------------------------------------- things pages ask for

    fun enterFullscreen(view: View, callback: WebChromeClient.CustomViewCallback) {
        if (fullscreen != null) return callback.onCustomViewHidden()
        fullscreen = Pair(view, callback)
        view.setBackgroundColor(Color.BLACK)
        root.addView(view, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        systemBars(false)
    }

    fun leaveFullscreen() {
        val (view, callback) = fullscreen ?: return
        fullscreen = null
        root.removeView(view)
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        systemBars(true)
        callback.onCustomViewHidden()
    }

    private fun systemBars(visible: Boolean) {
        if (Build.VERSION.SDK_INT < 30) {
            @Suppress("DEPRECATION")
            if (visible) window.clearFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN) else window.addFlags(WindowManager.LayoutParams.FLAG_FULLSCREEN)
            return
        }
        val c = window.insetsController ?: return
        if (visible) c.show(WindowInsets.Type.systemBars()) else {
            c.systemBarsBehavior = android.view.WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            c.hide(WindowInsets.Type.systemBars())
        }
    }

    fun pickFile(done: ValueCallback<Array<Uri>>, params: WebChromeClient.FileChooserParams): Boolean {
        filePicked?.onReceiveValue(null)
        filePicked = done
        val i = params.createIntent()
        if (params.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE) i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        if (runCatching { @Suppress("DEPRECATION") startActivityForResult(i, PICK_FILE) }.isFailure) {
            filePicked = null
            return false
        }
        return true
    }

    @Deprecated("Fine without AndroidX")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        if (bookmarkFiles.result(request, result, data)) return
        if (request == PICK_FILE) {
            val many = data?.clipData
            val uris = when {
                result != RESULT_OK -> null
                many != null -> Array(many.itemCount) { many.getItemAt(it).uri }
                else -> WebChromeClient.FileChooserParams.parseResult(result, data)
            }
            // Only files the picker handed over, never a path into Jumpbox's own data.
            filePicked?.onReceiveValue(uris?.filter { it.scheme == "content" && it.authority?.startsWith(packageName) != true }?.toTypedArray())
            filePicked = null
        }
    }

    private var afterPermission: (() -> Unit)? = null

    /** Android 9 has to ask before anything can be saved to the Downloads folder. */
    fun whenAllowedToSave(then: () -> Unit) {
        val need = Manifest.permission.WRITE_EXTERNAL_STORAGE
        if (Build.VERSION.SDK_INT >= 29 || checkSelfPermission(need) == PackageManager.PERMISSION_GRANTED) return then()
        askAndroid(arrayOf(need)) {
            if (checkSelfPermission(need) == PackageManager.PERMISSION_GRANTED) then()
            else Toast.makeText(this, "Downloads need permission to save files", Toast.LENGTH_LONG).show()
        }
    }

    /** Android's own permission dialog. [then] runs whatever the answer was. */
    fun askAndroid(need: Array<String>, then: () -> Unit) {
        // Android only shows one at a time: whoever asked first gets their answer now.
        afterPermission?.invoke()
        afterPermission = then
        requestPermissions(need, 3)
    }

    override fun onRequestPermissionsResult(request: Int, names: Array<out String>, results: IntArray) {
        val then = afterPermission ?: return
        afterPermission = null
        then()
    }

    /** mailto:, tel:, app links. Always asks, and says which app link it is. */
    fun openElsewhere(tab: Tab, uri: Uri) {
        if (tab !== active) return
        val i = Web.safeIntent(uri) ?: return
        android.app.AlertDialog.Builder(this)
            .setTitle("Open another app?")
            .setMessage("${tab.host} wants to open a ${uri.scheme}: link.")
            .setPositiveButton("Open") { _, _ ->
                if (runCatching { startActivity(i) }.isFailure) {
                    val web = i.getStringExtra("browser_fallback_url")
                    if (web != null && web.startsWith("https://")) load(tab, web)
                    else Toast.makeText(this, "No app can open this link", Toast.LENGTH_LONG).show()
                }
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    fun longPress(tab: Tab, w: WebView): Boolean {
        val hit = w.hitTestResult
        val image = hit.extra.takeIf { hit.type == WebView.HitTestResult.IMAGE_TYPE || hit.type == WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE }
        when (hit.type) {
            WebView.HitTestResult.SRC_ANCHOR_TYPE -> screens.link(tab, hit.extra, null)
            WebView.HitTestResult.IMAGE_TYPE -> screens.link(tab, null, image)
            WebView.HitTestResult.SRC_IMAGE_ANCHOR_TYPE -> {
                // For a linked image the hit only has the image; the link has to be asked for.
                val h = Handler(Looper.getMainLooper()) { m -> screens.link(tab, m.data.getString("url"), image); true }
                w.requestFocusNodeHref(h.obtainMessage())
            }
            else -> return false
        }
        return true
    }

    // ---------------------------------------------------------------- shared actions

    fun configureBlocker() = Core.configure(store.adblock, store.cosmetic, store.allow)

    fun copy(text: String) {
        getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Address", text))
        if (Build.VERSION.SDK_INT < 33) Toast.makeText(this, "Copied", Toast.LENGTH_SHORT).show()
    }

    fun share(url: String) = startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, url), null))

    override fun onResume() {
        super.onResume()
        updates.onReturn()
    }

    fun updateChanged() {
        screens.refreshUpdate()
        if (cover.visibility != View.VISIBLE && active?.isHome == true && active?.error == null) {
            content.removeAllViews()
            layoutContent()
        }
    }

    /** Android wants a one-time yes, on its own screen, before an app may install updates. */
    fun askToInstallUpdates() {
        android.app.AlertDialog.Builder(this)
            .setTitle("Let Jumpbox update itself")
            .setMessage("On the next screen, turn on \"Allow from this source\", then come back. Android still asks before each update.")
            .setPositiveButton("Continue") { _, _ ->
                store.updateWaiting = true
                if (runCatching { startActivity(Updates.permissionScreen(this)) }.isFailure) store.updateWaiting = false
            }
            .setNegativeButton("Cancel", null)
            .show()
    }

    override fun onStop() {
        super.onStop()
        saveNow() // a theme change starts the next screen straight away
    }

    private fun saveNow() {
        main.removeCallbacks(save)
        save.run()
        store.flush()
        store.blockedTotal += unsavedBlocked
        unsavedBlocked = 0
    }

    /** For the updater's own thread: returns once the tabs are on disk. */
    fun saveBeforeClosing() {
        val done = CountDownLatch(1)
        runOnUiThread { saveNow(); done.countDown() }
        done.await(3, TimeUnit.SECONDS)
    }

    fun ifPrivateTabsCanClose(then: () -> Unit) {
        val n = tabs.count { it.private && !it.isHome }
        if (n == 0) return then()
        android.app.AlertDialog.Builder(this)
            .setTitle(if (n == 1) "Close your private tab?" else "Close your $n private tabs?")
            .setMessage("Jumpbox closes to install the update. Your other tabs come back, but private ones don't.")
            .setPositiveButton("Update") { _, _ -> then() }
            .setNegativeButton("Not now", null)
            .show()
    }

    fun blockedTotal() = store.blockedTotal + unsavedBlocked

    override fun onDestroy() {
        tabs.forEach { sleep(it) }
        web.endPrivate()
        worker.shutdown()
        if (current === this) current = null
        super.onDestroy()
    }

    companion object {
        private const val PICK_FILE = 1
        /** The one screen there is, for the installer's answers. */
        @android.annotation.SuppressLint("StaticFieldLeak") // cleared in onDestroy
        var current: MainActivity? = null
            private set
    }
}
