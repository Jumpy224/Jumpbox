package io.github.jumpy224.jumpbox

import android.app.Activity
import android.app.AlertDialog
import android.app.KeyguardManager
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Typeface
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PersistableBundle
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.util.Base64
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import java.util.concurrent.Executors
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Saved logins. The file, its encryption and which site gets what are the desktop's (Core, in
 * Rust). This keeps the key with Android's keystore, and talks to the user.
 *
 * Filling only ever starts from a tap on the key in the address bar. A login goes to the exact
 * site it was saved for or nowhere: the script that fills it in checks where it is first.
 */
class Passwords(private val app: MainActivity) {
    class Login(val id: Long, val site: String, val user: String)

    private class Offer(val site: String, val user: String, val pass: String, val update: Boolean) {
        val at = SystemClock.elapsedRealtime()
    }

    private val ui get() = app.ui
    private val p get() = app.colors
    private val store get() = app.store
    private val main = Handler(Looper.getMainLooper())
    /** The keystore and the vault are slow enough to notice. One thread, so things stay in order. */
    private val disk = Executors.newSingleThreadExecutor()

    /** "": not looked at yet, otherwise what Core says: none, open, closed, damaged or new. */
    private var state = ""
    private var problem: String? = null
    private var recovered = false
    private var logins = emptyList<Login>()
    private var never = emptyList<String>()
    /** By tab: they belong to the page they came from. */
    private val offers = HashMap<Long, Offer>()

    // ---------------------------------------------------------------- the vault

    private fun ask(what: String, vararg with: Pair<String, Any>): JSONObject {
        val o = JSONObject().put("do", what)
        for ((k, v) in with) o.put(k, v)
        return JSONObject(Core.passwords(o.toString()))
    }

    private fun <T> offMain(work: () -> T, then: (T) -> Unit) {
        if (disk.isShutdown) return
        disk.execute {
            val r = work()
            main.post { if (!app.isDestroyed) then(r) }
        }
    }

    private fun take(s: JSONObject) {
        fun <T> all(a: JSONArray?, f: (JSONArray, Int) -> T) = (0 until (a?.length() ?: 0)).map { f(a!!, it) }
        state = s.optString("state")
        problem = s.optString("problem").ifEmpty { null }
        recovered = s.optBoolean("recovered")
        never = all(s.optJSONArray("never")) { a, i -> a.getString(i) }
        logins = all(s.optJSONArray("list")) { a, i -> a.getJSONObject(i).let { Login(it.getLong("id"), it.getString("site"), it.getString("user")) } }
            .sortedWith(compareBy<Login>({ host(it.site) }, { it.user }))
        app.refreshBar()
    }

    /** Open the vault if it isn't, then do this. Opened the first time a page has a sign-in form. */
    private fun ready(then: () -> Unit) {
        if (state == "open" || state == "none") return then()
        offMain({
            var s = ask("load", "path" to File(app.filesDir, "passwords.json").path)
            if (s.optString("state") == "closed") {
                val key = runCatching { Keys.open(s.getString("id"), s.getString("sealed")) }.getOrNull()
                if (key == null) s.put("problem", "Android's keystore didn't give Jumpbox the key to your passwords. Try again, or start again and restore a backup.")
                else s = ask("open", "key" to key).takeIf { !it.has("error") } ?: ask("state")
            }
            s
        }) { take(it); then() }
    }

    /** Change something. [done] gets null, or what went wrong. */
    private fun change(done: (String?) -> Unit, work: () -> JSONObject) = ready {
        offMain({
            // The first login that's saved makes the vault.
            val wrong = if (ask("state").optString("state") == "none") create() else null
            if (wrong != null) JSONObject().put("error", wrong) else work()
        }) { r ->
            if (r.has("error")) done(r.getString("error"))
            else { take(r); done(null) }
        }
    }

    private fun create(): String? {
        val id = ask("new_id").getString("id")
        val (key, sealed) = runCatching { Keys.create(id) }.getOrNull()
            ?: return "Android's keystore isn't working, so there's nowhere safe to keep the key. Nothing was saved."
        val r = ask("create", "id" to id, "key" to key, "sealed" to sealed)
        if (!r.has("error")) return null
        Keys.forget(id)
        return r.getString("error")
    }

    private fun secret(id: Long, then: (Login, String) -> Unit) = offMain({ ask("get", "id" to id) }) { r ->
        if (r.has("error")) say(r.getString("error")) else then(Login(id, r.getString("site"), r.getString("user")), r.getString("pass"))
    }

    /** The site a login at this address belongs to. Null where none can be kept: no encryption. */
    private fun siteOf(url: String): String? = ask("site", "url" to url).let { if (it.isNull("site")) null else it.getString("site") }

    // ---------------------------------------------------------------- noticing logins

    /** From ui/login.js. [origin] is where the engine says it came from, so a page can only make things up about itself. */
    fun heard(tab: Tab, origin: String, m: JSONObject) {
        when (m.optString("cmd")) {
            "login_form" -> {
                tab.loginForm = m.optBoolean("has")
                if (tab.loginForm) ready { app.refreshBar() } else app.refreshBar()
            }
            "login_name" -> tab.loginName = Pair(origin, m.optString("user").take(500))
            "login" -> {
                val pass = m.optString("pass")
                val user = m.optString("user").ifEmpty { tab.loginName?.takeIf { it.first == origin }?.second.orEmpty() }
                // Private tabs leave nothing behind. Through the testing proxy, nobody has checked
                // who the site really is.
                if (!store.savePasswords || tab.private || app.proxy.on || pass.isEmpty() || pass.length > 2000 || user.length > 500) return
                val site = siteOf(origin) ?: return
                ready {
                    if (state != "open" && state != "none") return@ready
                    offMain({ ask("offer", "site" to site, "user" to user, "pass" to pass) }) { r ->
                        if (r.optBoolean("offer") && app.tabs.contains(tab)) offers[tab.id] = Offer(site, r.getString("user"), pass, r.getBoolean("update"))
                        else offers.remove(tab.id)
                        refresh()
                    }
                }
            }
        }
    }

    fun forget(tab: Tab) {
        offers.remove(tab.id)
        refresh()
    }

    // ---------------------------------------------------------------- the offer, above the address bar

    private var shown: Offer? = null
    private var since = 0L
    val bar: LinearLayout by lazy {
        ui.row().apply {
            setPadding(ui.dp(16), ui.dp(7), ui.dp(4), ui.dp(5))
            visibility = View.GONE
        }
    }

    fun refresh() {
        val tab = app.active ?: return
        val o = offers[tab.id]?.takeIf { SystemClock.elapsedRealtime() - it.at < 10 * 60_000 }
        if (o === shown) return
        shown = o
        since = SystemClock.elapsedRealtime()
        bar.removeAllViews()
        bar.visibility = if (o == null) View.GONE else View.VISIBLE
        if (o == null) return
        // A tap that was meant for the page doesn't count.
        fun act(f: () -> Unit) = { if (SystemClock.elapsedRealtime() - since > 600) { forget(tab); f() } }
        val what = if (o.update) "Update this password?" else "Save this login?"
        val whose = host(o.site) + if (o.user.isEmpty()) "" else " · ${tame(o.user)}"
        bar.addView(ui.column(ui.text(what, 14.5, p.text, true), ui.text(whose, 12.5, p.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        if (!o.update) bar.addView(ui.text("Never", 14, p.muted, true).apply {
            gravity = Gravity.CENTER
            setPadding(ui.dp(12), 0, ui.dp(12), 0)
            background = ui.press(radius = 12)
            contentDescription = "Never for this site"
            setOnClickListener { act { change({ wrong -> if (wrong != null) say(wrong) }) { ask("never", "site" to o.site, "on" to true) } }() }
        }, ui.lp(WRAP_CONTENT, 40))
        bar.addView(ui.button(if (o.update) "Update" else "Save", true, act {
            change({ wrong -> if (wrong != null) say(wrong) else Toast.makeText(app, "Saved", Toast.LENGTH_SHORT).show() }) {
                ask("save", "site" to o.site, "user" to o.user, "pass" to o.pass)
            }
        }).apply { setPadding(ui.dp(16), 0, ui.dp(16), 0) }, ui.lp(WRAP_CONTENT, 40))
        bar.addView(ui.iconButton(R.drawable.i_close, "Not now", p.muted, act {}), ui.lp(42, 42))
    }

    // ---------------------------------------------------------------- filling

    /** For the key in the address bar: null hides it, true means there's something to fill in. */
    fun key(tab: Tab): Boolean? {
        if (!tab.loginForm || tab.error != null || tab.isHome) return null
        val site = siteOf(tab.url)
        return logins.any { it.site == site }
    }

    fun tapped(tab: Tab) {
        if (app.proxy.on) return say("Passwords aren't filled in while the proxy is on, because nobody has checked who the site really is.")
        val site = siteOf(tab.url) ?: return say("This page isn't encrypted, so Jumpbox won't fill in a password here.")
        ready {
            if (state != "open" && state != "none") return@ready open()
            val here = logins.filter { it.site == site }
            if (here.size == 1) return@ready fill(tab, here[0])
            ui.sheet { d, body ->
                if (here.isEmpty()) body.addView(ui.note("Nothing saved for ${host(site)}"))
                for (l in here) body.addView(ui.item(ui.drawable(R.drawable.i_key), tame(l.user).ifEmpty { "No user name" }) { d.dismiss(); fill(tab, l) })
                body.addView(ui.item(ui.drawable(R.drawable.i_settings), "Passwords") { d.dismiss(); open() })
            }
        }
    }

    private fun fill(tab: Tab, l: Login) {
        val go = {
            secret(l.id) { login, pass ->
                val web = tab.web
                if (web != null && app.isActive(tab) && !app.proxy.on) {
                    // The login's own site goes with it, and the script checks that before anything
                    // else. Where we think the tab is doesn't come into it.
                    val with = listOf(login.site, login.user, pass).joinToString(",") { JSONObject.quote(it) }
                    web.evaluateJavascript("${Core.fillScript()}($with)") { r ->
                        when (r?.trim('"')) {
                            "ok", "name" -> {}
                            "none" -> say("There's no sign-in form here that Jumpbox can see.")
                            "new" -> say("This form asks for a new password, so nothing was filled in.")
                            "insecure" -> say("Not filled in: this form would send your password without encryption.")
                            "moved" -> say("Not filled in: the page isn't the site this login is for.")
                            else -> say("Couldn't fill in this form.")
                        }
                    }
                }
            }
        }
        if (store.confirmFill) confirm(go) else go()
    }

    // ---------------------------------------------------------------- is it you

    private var afterConfirm: (() -> Unit)? = null
    private var confirmed = -1_000_000L

    /** The phone's own screen lock, if it has one. Good for a minute. */
    private fun confirm(then: () -> Unit) {
        @Suppress("DEPRECATION") // its replacement can't do this before Android 11
        val ask = if (SystemClock.elapsedRealtime() - confirmed < 60_000) null
        else app.getSystemService(KeyguardManager::class.java).createConfirmDeviceCredentialIntent("Jumpbox passwords", "Confirm it's you")
        if (ask == null) return then()
        afterConfirm = then
        @Suppress("DEPRECATION")
        app.startActivityForResult(ask, CONFIRM)
    }

    /** True if it was an answer to something asked here. */
    fun result(request: Int, result: Int, data: Intent?): Boolean {
        val uri = data?.data?.takeIf { result == Activity.RESULT_OK }
        when (request) {
            CONFIRM -> {
                val then = afterConfirm
                afterConfirm = null
                if (result == Activity.RESULT_OK) {
                    confirmed = SystemClock.elapsedRealtime()
                    then?.invoke()
                }
            }
            SAVE -> {
                val file = backupFile
                backupFile = null
                if (uri != null && file != null) offMain({
                    runCatching { app.contentResolver.openOutputStream(uri, "wt")!!.use { it.write(file) } }.isSuccess
                }) { ok -> say(if (ok) "Backup saved. Without its password nobody can open it, and that includes you." else "Couldn't save the backup there.") }
            }
            OPEN -> if (uri != null) restore(uri)
            else -> return false
        }
        return true
    }

    // ---------------------------------------------------------------- copying

    private val clipboard get() = app.getSystemService(ClipboardManager::class.java)
    private var overdue = false
    private val clear = Runnable {
        // Only the app on screen gets to look at the clipboard. If that isn't us, wait until it is,
        // rather than wipe something that was copied since.
        overdue = !app.hasWindowFocus()
        if (!overdue && clipboard.primaryClipDescription?.label?.toString() == CLIP) clipboard.clearPrimaryClip()
    }

    fun onFocus() {
        if (overdue) clear.run()
    }

    private fun copy(pass: String) {
        val clip = ClipData.newPlainText(CLIP, pass)
        // Keeps it out of the preview Android shows, and out of keyboards' clipboard histories.
        clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        clipboard.setPrimaryClip(clip)
        main.removeCallbacks(clear)
        main.postDelayed(clear, 45_000)
        if (Build.VERSION.SDK_INT < 33) Toast.makeText(app, "Copied", Toast.LENGTH_SHORT).show()
    }

    // ---------------------------------------------------------------- the Passwords screen

    fun open() = ready { draw() }

    private fun draw() {
        val body = ui.column().apply { setPadding(0, 0, 0, ui.dp(24)) }
        val usable = state == "open" || state == "none"
        if (!usable) {
            body.addView(ui.note(problem ?: if (state == "new") "Your passwords were saved by a newer Jumpbox. Update to open them. Nothing has been changed."
                else "The password file is damaged. Nothing has been changed or deleted. Starting again keeps the old file, and then you can restore a backup."))
            body.addView(ui.item(ui.drawable(R.drawable.i_reload), "Try again") { open() })
            body.addView(ui.item(ui.drawable(R.drawable.i_trash), "Start again…") {
                AlertDialog.Builder(app).setTitle("Start with no passwords?").setMessage("The old file is put aside, not deleted.")
                    .setPositiveButton("Start again") { _, _ -> offMain({ ask("start_over") }) { r -> if (r.has("error")) say(r.getString("error")) else { take(r); draw() } } }
                    .setNegativeButton("Cancel", null).show()
            })
            return show(body)
        }
        if (!app.web.canFill) body.addView(ui.note("Saving and filling need a newer WebView. Update Android System WebView from the Play Store."))
        if (recovered) body.addView(ui.note("The password file was damaged, so this is the copy from before the last change."))

        val list = ui.column()
        fun fillList(q: String) {
            list.removeAllViews()
            val found = logins.filter { q.isEmpty() || it.site.contains(q, true) || it.user.contains(q, true) }
            for (l in found) list.addView(ui.item(null, host(l.site), tame(l.user).ifEmpty { "No user name" }) { one(l) })
            if (found.isEmpty()) list.addView(ui.note(if (logins.isEmpty()) "Nothing saved yet. Jumpbox offers to save a login when you sign in somewhere." else "Nothing matches."))
        }
        if (logins.size > 7) body.addView(box("Search passwords", false).apply {
            background = ui.round(p.surface, 12)
            setPadding(ui.dp(14), ui.dp(10), ui.dp(14), ui.dp(10))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(s: Editable?) = fillList(s.toString().trim())
            })
        }, ui.lp(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(ui.dp(14), ui.dp(4), ui.dp(14), ui.dp(8)) })
        fillList("")
        body.addView(list)

        body.addView(ui.heading("OPTIONS"))
        body.addView(ui.toggle("Offer to save passwords", "When you sign in somewhere. Never in private tabs, or while the proxy is on.", store.savePasswords) { store.savePasswords = it })
        body.addView(ui.toggle("Confirm it's you before filling", "With your fingerprint or screen lock. Always asked before showing or copying a password.", store.confirmFill) { store.confirmFill = it })
        body.addView(ui.toggle("Let other password apps fill too", "Such as Bitwarden, Google or Samsung Pass. Turn off to stop them offering to save here.", store.otherManagers) { on ->
            store.otherManagers = on
            app.tabs.forEach { t -> t.web?.let(app.web::setAutofill) }
        })
        if (state == "open") body.addView(ui.item(null, "Back up…", "One encrypted file. Opens in Jumpbox on a computer too.") { confirm { backup() } })
        body.addView(ui.item(null, "Restore a backup…", "Adds to what's here. The newer login stays.") {
            launch(Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*"), OPEN)
        })
        if (never.isNotEmpty()) {
            body.addView(ui.heading("NEVER SAVED"))
            for (s in never) body.addView(ui.item(null, host(s), "Tap to offer here again") { change({ wrong -> if (wrong != null) say(wrong) else draw() }) { ask("never", "site" to s, "on" to false) } })
        }
        body.addView(ui.note("Kept on this phone, encrypted, with the key in Android's keystore. If you uninstall Jumpbox or reset the phone they're gone, unless you have a backup."))
        show(body, ui.iconButton(R.drawable.i_plus, "Add a login") { editor(null, "") })
    }

    private fun show(body: View, vararg tools: View) =
        app.openOverlay(app.screens.screen("Passwords", ScrollView(app).apply { addView(body) }, *tools), secret = true)

    private fun one(l: Login) {
        ui.sheet { d, body ->
            fun add(icon: Int, label: String, f: () -> Unit) = body.addView(ui.item(ui.drawable(icon), label) { d.dismiss(); f() })
            body.addView(ui.note(host(l.site) + "\n" + tame(l.user).ifEmpty { "No user name" }))
            add(R.drawable.i_eye, "Show password") { confirm { secret(l.id) { _, pass -> reveal(l, pass) } } }
            add(R.drawable.i_copy, "Copy password") { confirm { secret(l.id) { _, pass -> copy(pass) } } }
            if (l.user.isNotEmpty()) add(R.drawable.i_copy, "Copy user name") { app.copy(l.user) }
            add(R.drawable.i_edit, "Edit") { confirm { secret(l.id) { now, pass -> editor(now, pass) } } }
            add(R.drawable.i_trash, "Delete") {
                AlertDialog.Builder(app).setTitle("Delete this login?").setMessage(host(l.site) + "\n" + tame(l.user))
                    .setPositiveButton("Delete") { _, _ -> change({ wrong -> if (wrong != null) say(wrong) else draw() }) { ask("remove", "id" to l.id) } }
                    .setNegativeButton("Cancel", null).show()
            }
        }
    }

    private fun reveal(l: Login, pass: String) {
        val t = ui.text(pass, 18, p.text, lines = 0).apply {
            typeface = Typeface.MONOSPACE
            setTextIsSelectable(true)
            setPadding(ui.dp(24), ui.dp(12), ui.dp(24), 0)
        }
        hidden(AlertDialog.Builder(app).setTitle(host(l.site)).setView(ScrollView(app).apply { addView(t) })
            .setPositiveButton("Copy") { _, _ -> copy(pass) }
            .setNegativeButton("Close", null).create()).show()
    }

    private fun editor(l: Login?, pass: String) {
        val fields = listOf(
            box("Site, such as example.com", false).apply { setText(l?.site?.removePrefix("https://").orEmpty()); inputType = inputType or InputType.TYPE_TEXT_VARIATION_URI },
            box("User name or email", false).apply { setText(l?.user.orEmpty()) },
            box("Password", true).apply { setText(pass) },
        )
        val show = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
        val tools = ui.row(
            ui.button("Show", false) { fields[2].apply { inputType = show; setSelection(length()) } },
            ui.button("Make one", false) { fields[2].apply { inputType = show; setText(made()) } }.apply { layoutParams = ui.lp(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = ui.dp(8) } },
        )
        form(if (l == null) "Add a login" else "Edit login", null, "Save", fields, tools) { (site, user, new), done ->
            if (site.isBlank() || new.isEmpty()) return@form done("It needs a site and a password.")
            change({ wrong -> done(wrong); if (wrong == null) draw() }) { ask("save", "id" to (l?.id ?: 0L), "site" to site, "user" to user, "pass" to new) }
        }
    }

    private var backupFile: ByteArray? = null

    private fun backup() = form("Back up passwords", "Choose a password for the backup. There's no way to reset it.", "Next",
        listOf(box("Password for the backup", true), box("Once more", true))) { (one, two), done ->
        if (one.codePointCount(0, one.length) < 10) return@form done("Use at least 10 characters. A few random words work well.")
        if (one != two) return@form done("The two passwords are different.")
        offMain({ ask("backup", "password" to one) }) { r ->
            if (r.has("error")) return@offMain done(r.getString("error"))
            done(null)
            backupFile = Base64.decode(r.getString("file"), Base64.DEFAULT)
            launch(Intent(Intent.ACTION_CREATE_DOCUMENT).setType("application/octet-stream").putExtra(Intent.EXTRA_TITLE, "jumpbox-passwords.backup"), SAVE)
        }
    }

    private fun restore(uri: Uri) = offMain({
        runCatching {
            app.contentResolver.openInputStream(uri)!!.use { s ->
                val b = s.readNBytesUpTo(40_000_000)
                Base64.encodeToString(b, Base64.NO_WRAP)
            }
        }.getOrNull()
    }) { file ->
        if (file == null) return@offMain say("Couldn't read that file.")
        form("Restore a backup", null, "Restore", listOf(box("Password of the backup", true))) { (pass), done ->
            var n = 0
            change({ wrong ->
                done(wrong)
                if (wrong == null) {
                    draw()
                    say(when (n) { 0 -> "Nothing in that backup was newer than what you have."; 1 -> "Restored 1 login."; else -> "Restored $n logins." })
                }
            }) { ask("restore", "file" to file, "password" to pass).also { n = it.optInt("restored") } }
        }
    }

    private fun launch(i: Intent, request: Int) {
        @Suppress("DEPRECATION")
        if (runCatching { app.startActivityForResult(i.addCategory(Intent.CATEGORY_OPENABLE), request) }.isFailure) say("This phone has no app for choosing files.")
    }

    // ---------------------------------------------------------------- small things

    private fun say(text: String) {
        AlertDialog.Builder(app).setMessage(text).setPositiveButton("OK", null).show()
    }

    /** Out of screenshots and the app switcher. */
    private fun hidden(d: AlertDialog) = d.apply { window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE) }

    private fun box(hint: String, secret: Boolean) = EditText(app).apply {
        this.hint = hint
        contentDescription = hint
        isSingleLine = true
        textSize = 16f
        setTextColor(p.text)
        setHintTextColor(p.muted)
        inputType = InputType.TYPE_CLASS_TEXT or if (secret) InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        // Other password apps have no business in here.
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
    }

    /** A dialog that stays open, with everything that was typed, until [go] says it worked. */
    private fun form(title: String, note: String?, button: String, fields: List<EditText>, extra: View? = null, go: (List<String>, (String?) -> Unit) -> Unit) {
        val wrong = ui.text("", 13.5, p.bad, lines = 0).apply { visibility = View.GONE; setPadding(0, ui.dp(8), 0, 0) }
        val body = ui.column(*fields.toTypedArray()).apply {
            setPadding(ui.dp(22), ui.dp(6), ui.dp(22), 0)
            if (extra != null) addView(extra)
            addView(wrong)
        }
        val d = hidden(AlertDialog.Builder(app).setTitle(title).setMessage(note).setView(ScrollView(app).apply { addView(body) })
            .setPositiveButton(button, null).setNegativeButton("Cancel", null).create())
        d.show()
        val b = d.getButton(AlertDialog.BUTTON_POSITIVE)
        b.setOnClickListener {
            b.isEnabled = false
            wrong.visibility = View.GONE
            go(fields.map { it.text.toString() }) { said ->
                b.isEnabled = true
                if (said == null) d.dismiss() else {
                    wrong.text = said
                    wrong.visibility = View.VISIBLE
                }
            }
        }
    }

    private fun host(site: String) = site.removePrefix("https://")

    /** Nothing that turns text around to make one name look like another. */
    private fun tame(s: String) = s.filter { !it.isISOControl() && Character.getType(it) != Character.FORMAT.toInt() }.take(120)

    private fun made(): String {
        val sets = listOf("abcdefghijkmnopqrstuvwxyz", "ABCDEFGHJKLMNPQRSTUVWXYZ", "23456789", "-_.!*+=@#%")
        val all = sets.joinToString("")
        val random = SecureRandom()
        while (true) {
            val s = CharArray(20) { all[random.nextInt(all.length)] }.concatToString()
            if (sets.all { set -> s.any { it in set } }) return s
        }
    }

    fun end() {
        main.removeCallbacksAndMessages(null)
        disk.shutdown()
    }

    /** The key that encrypts the vault, wrapped by one that never leaves Android's keystore. */
    private object Keys {
        private const val STORE = "AndroidKeyStore"
        private const val MODE = "AES/GCM/NoPadding"
        private fun alias(id: String) = "jumpbox-passwords-$id"
        private fun keystore() = KeyStore.getInstance(STORE).apply { load(null) }

        /** The new key, and what to keep to get it back. */
        fun create(id: String): Pair<String, String> {
            val g = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE)
            g.init(KeyGenParameterSpec.Builder(alias(id), KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).setKeySize(256).build())
            val outer = g.generateKey()
            val key = ByteArray(32).also { SecureRandom().nextBytes(it) }
            val c = Cipher.getInstance(MODE).apply { init(Cipher.ENCRYPT_MODE, outer); updateAAD(id.toByteArray()) }
            val sealed = text(c.iv + c.doFinal(key))
            // Nothing is saved with it until it's come back out once.
            check(open(id, sealed) == text(key))
            return Pair(text(key), sealed)
        }

        fun open(id: String, sealed: String): String {
            val outer = keystore().getKey(alias(id), null) as SecretKey
            val all = Base64.decode(sealed, Base64.DEFAULT)
            val c = Cipher.getInstance(MODE).apply { init(Cipher.DECRYPT_MODE, outer, GCMParameterSpec(128, all, 0, 12)); updateAAD(id.toByteArray()) }
            return text(c.doFinal(all, 12, all.size - 12))
        }

        fun forget(id: String) {
            runCatching { keystore().deleteEntry(alias(id)) }
        }

        private fun text(b: ByteArray) = Base64.encodeToString(b, Base64.NO_WRAP)
    }

    companion object {
        private const val CLIP = "Jumpbox password"
        private const val CONFIRM = 10
        private const val SAVE = 11
        private const val OPEN = 12

        /** InputStream.readNBytes needs Android 13. Fails rather than cut a file short. */
        private fun java.io.InputStream.readNBytesUpTo(max: Int): ByteArray {
            val out = java.io.ByteArrayOutputStream()
            val b = ByteArray(16384)
            while (true) {
                val n = read(b)
                if (n < 0) return out.toByteArray()
                check(out.size() + n <= max)
                out.write(b, 0, n)
            }
        }
    }
}
