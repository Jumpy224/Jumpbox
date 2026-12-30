package io.github.jumpy224.jumpbox

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.net.Uri
import android.os.Build
import android.provider.Settings
import java.io.File

/**
 * Updates from GitHub releases. The Rust half decides whether one is genuine (release.rs, the same
 * code as the desktop). Android refuses it unless it's signed with the same
 * key as the copy that's installed.
 */
class Updates(private val app: MainActivity) {
    enum class State { IDLE, CHECKING, CURRENT, AVAILABLE, DOWNLOADING, CONFIRMING, FAILED }

    var state = State.IDLE
        private set
    var version = ""
        private set
    var error = ""
        private set

    /** The copy the automated tests use can't be updated to the real app, which is a separate one. */
    val supported = !BuildConfig.APPLICATION_ID.endsWith(".test") || Core.testUpdates()

    /** Every 12 hours, if it's switched on. */
    fun checkIfDue() {
        val now = System.currentTimeMillis()
        // A clock that was once set to the future mustn't stop checks for good.
        val since = now - app.store.lastUpdateCheck
        if (supported && app.store.updateCheck && (since < 0 || since > 12 * 3600_000L)) check(asked = false)
    }

    /** Jumpbox is on screen again: carry on with an update that was waiting for permission. */
    fun onReturn() {
        if (!app.store.updateWaiting) return checkIfDue()
        app.store.updateWaiting = false
        if (!supported || !app.packageManager.canRequestPackageInstalls()) return
        // Newer Android closes the app when that permission changes, so this may be a fresh start.
        if (state == State.AVAILABLE) install() else check(asked = true, thenInstall = true)
    }

    fun check(asked: Boolean, thenInstall: Boolean = false) {
        if (state == State.CHECKING || state == State.DOWNLOADING || state == State.CONFIRMING) return
        app.store.lastUpdateCheck = System.currentTimeMillis()
        set(State.CHECKING)
        work({ Core.checkUpdate(BuildConfig.VERSION_NAME) }) { r ->
            when {
                r.startsWith("+") -> { version = r.drop(1); set(State.AVAILABLE); if (thenInstall) install() }
                r.isEmpty() -> set(State.CURRENT)
                asked -> fail(r)
                else -> set(State.IDLE) // probably offline; it tries again later
            }
        }
    }

    fun install() {
        if (state == State.DOWNLOADING) return
        if (!app.packageManager.canRequestPackageInstalls()) {
            app.askToInstallUpdates()
            return
        }
        // Installing closes Jumpbox, and private tabs can't come back from that.
        app.ifPrivateTabsCanClose { start() }
    }

    private fun start() {
        if (state == State.DOWNLOADING) return
        set(State.DOWNLOADING)
        val file = File(app.cacheDir, "update.apk")
        work({
            val wrong = Core.downloadUpdate(file.path)
            if (wrong.isNotEmpty()) wrong else runCatching { hand(file) }.exceptionOrNull()?.let { "couldn't start the install (${it.message})" }.orEmpty()
        }) { wrong ->
            file.delete()
            if (wrong.isEmpty()) set(State.CONFIRMING) else fail(wrong)
        }
    }

    /**
     * Give the file to Android's installer. The user has already tapped the update, so ask Android
     * not to check with them again. It decides, and before Android 12 it always asks.
     */
    private fun hand(file: File) {
        val installer = app.packageManager.packageInstaller
        for (old in installer.mySessions) runCatching { installer.abandonSession(old.sessionId) }
        val p = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
        p.setAppPackageName(app.packageName) // an update to this app and nothing else
        p.setSize(file.length())
        if (Build.VERSION.SDK_INT >= 31) p.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
        val id = installer.createSession(p)
        installer.openSession(id).use { s ->
            s.openWrite("jumpbox", 0, file.length()).use { out ->
                file.inputStream().use { it.copyTo(out) }
                s.fsync(out)
            }
            app.saveBeforeClosing() // Android may close Jumpbox the moment this is handed over
            // Android fills in the result, so this has to be changeable. It's aimed at our own
            // receiver, which other apps can't call.
            val flags = PendingIntent.FLAG_UPDATE_CURRENT or (if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0)
            s.commit(PendingIntent.getBroadcast(app, id, Intent(app, UpdateReceiver::class.java), flags).intentSender)
        }
    }

    fun result(status: Int, message: String?) {
        when (status) {
            PackageInstaller.STATUS_SUCCESS -> set(State.CURRENT)
            PackageInstaller.STATUS_FAILURE_ABORTED -> set(State.AVAILABLE) // the user said no
            PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE ->
                fail("Android refused it (${message.orEmpty()})")
            PackageInstaller.STATUS_FAILURE_STORAGE -> fail("there isn't enough free space")
            else -> fail("Android couldn't install it (${message.orEmpty()})")
        }
    }

    fun confirm(ask: Intent) {
        runCatching { app.startActivity(ask) }.onFailure { fail("Android couldn't open its installer") }
    }

    private fun work(slow: () -> String, then: (String) -> Unit) {
        Thread {
            val r = runCatching(slow).getOrElse { it.message ?: "something went wrong" }
            app.runOnUiThread { if (!app.isDestroyed) then(r) }
        }.start()
    }

    private fun fail(why: String) {
        error = why
        set(State.FAILED)
    }

    private fun set(s: State) {
        state = s
        app.updateChanged()
    }

    /** One line for the start page and settings, or null when there's nothing to say. */
    fun describe(): Pair<String, String>? = when (state) {
        State.IDLE, State.CURRENT -> null
        State.CHECKING -> Pair("Checking for updates…", "")
        State.AVAILABLE -> Pair("Jumpbox $version is available", "Tap to update. Jumpbox closes to install it, and your tabs and bookmarks are kept.")
        State.DOWNLOADING -> Pair("Downloading Jumpbox $version…", "")
        State.CONFIRMING -> Pair("Installing Jumpbox $version", "Jumpbox closes when it's done. Open it again to use the new version.")
        State.FAILED -> Pair("The update didn't work", error.replaceFirstChar { it.uppercase() } + ". Tap to try again.")
    }

    fun tap() = when (state) {
        State.AVAILABLE, State.CONFIRMING -> install()
        State.FAILED -> if (version.isEmpty()) check(asked = true) else install()
        State.CHECKING, State.DOWNLOADING -> Unit
        else -> check(asked = true)
    }

    companion object {
        fun permissionScreen(c: Context) = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${c.packageName}"))
    }
}

/** Android's answers about an install. Not exported, so only the system can send them. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, i: Intent) {
        val updates = MainActivity.current?.updates ?: return
        val status = i.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            @Suppress("DEPRECATION")
            i.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)?.let { updates.confirm(it) }
        } else {
            updates.result(status, i.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE))
        }
    }
}
