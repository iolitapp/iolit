package io.github.iolitapp.iolit

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import android.os.SystemClock
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import kotlin.concurrent.thread

/**
 * New versions from the project's releases. The files need no trust of their
 * own: Android installs an update only when it is signed with the same key.
 */
object Updater {
    class Update(val code: Long, val version: String, val file: String, val size: Long, val sha256: String)

    enum class Step { IDLE, LOADING, CONFIRMING }

    @Volatile var found: Update? = null
        private set

    @Volatile var step = Step.IDLE
        private set

    @Volatile var percent = 0
        private set

    /** The last attempt did not work. */
    @Volatile var failed = false
        private set

    private const val MANIFEST = "android-test.json"
    private const val LIMIT = 100L shl 20
    private const val PAUSE = 60 * 60 * 1000L
    private const val CHANNEL = "updates"
    private const val NOTE = 2
    private var asked = 0L

    private val bases = BuildConfig.UPDATE_BASES.split(' ')

    /** Asks at most once an hour. Never on the main thread. */
    @Synchronized
    fun check(context: Context) {
        val now = SystemClock.elapsedRealtime()
        if (step == Step.IDLE && (asked == 0L || now - asked >= PAUSE)) refresh(context)
    }

    private fun refresh(context: Context) {
        for (base in bases) {
            val answer = runCatching {
                open(base + MANIFEST).use { connection ->
                    val text = connection.link.inputStream.use { it.readNBytesCompat(64 * 1024) }
                    parse(JSONObject(String(text)))
                }
            }.getOrNull() ?: continue
            asked = SystemClock.elapsedRealtime()
            found = answer.takeIf { it.code > installed(context) }
            return
        }
    }

    private fun parse(json: JSONObject): Update {
        val update = Update(
            json.getLong("version_code"),
            json.getString("version"),
            json.getString("file"),
            json.getLong("size"),
            json.getString("sha256"),
        )
        require(update.size in 1..LIMIT && Regex("[A-Za-z0-9._-]+\\.apk").matches(update.file))
        return update
    }

    private fun installed(context: Context): Long {
        val info = context.packageManager.getPackageInfo(context.packageName, 0)
        @Suppress("DEPRECATION")
        return if (Build.VERSION.SDK_INT >= 28) info.longVersionCode else info.versionCode.toLong()
    }

    fun install(context: Context) {
        if (found == null || step != Step.IDLE) return
        step = Step.LOADING
        percent = 0
        failed = false
        val app = context.applicationContext
        thread {
            // The version seen an hour ago may be replaced by now.
            refresh(app)
            val update = found
            if (update == null) {
                step = Step.IDLE
                return@thread
            }
            val done = bases.any { base -> runCatching { load(app, update, base + update.file) }.isSuccess }
            if (!done) fail()
        }
    }

    private fun load(context: Context, update: Update, address: String) {
        val installer = context.packageManager.packageInstaller
        // What an interrupted attempt left behind.
        installer.mySessions.forEach { runCatching { installer.abandonSession(it.sessionId) } }
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(context.packageName)
            setSize(update.size)
            // Works from the second update on: the first one makes the app its own installer.
            if (Build.VERSION.SDK_INT >= 31) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
        }
        val id = installer.createSession(params)
        try {
            installer.openSession(id).use { session ->
                val digest = MessageDigest.getInstance("SHA-256")
                var got = 0L
                open(address).use { connection ->
                    connection.link.inputStream.use { from ->
                        session.openWrite("app", 0, update.size).use { to ->
                            val part = ByteArray(64 * 1024)
                            while (true) {
                                val n = from.read(part)
                                if (n < 0) break
                                got += n
                                if (got > update.size) throw IOException("too long")
                                digest.update(part, 0, n)
                                to.write(part, 0, n)
                                percent = (got * 100 / update.size).toInt()
                            }
                            session.fsync(to)
                        }
                    }
                }
                val sum = digest.digest().joinToString("") { "%02x".format(it) }
                if (got != update.size || !sum.equals(update.sha256, ignoreCase = true)) throw IOException("damaged")
                step = Step.CONFIRMING
                val result = Intent(context, UpdateReceiver::class.java).setAction(UpdateReceiver.RESULT)
                // The system adds the result to the intent.
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or
                    if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                session.commit(PendingIntent.getBroadcast(context, id, result, flags).intentSender)
            }
        } catch (e: Exception) {
            runCatching { installer.abandonSession(id) }
            step = Step.LOADING
            throw e
        }
    }

    fun fail() {
        failed = true
        step = Step.IDLE
    }

    /** The user said no to the system's question. */
    fun cancel() {
        step = Step.IDLE
    }

    private class Link(val link: HttpURLConnection) : AutoCloseable {
        override fun close() = link.disconnect()
    }

    private fun open(address: String): Link {
        val link = URL(address).openConnection() as HttpURLConnection
        link.connectTimeout = 10_000
        link.readTimeout = 20_000
        link.useCaches = false
        if (link.responseCode != 200) {
            link.disconnect()
            throw IOException("HTTP ${link.responseCode}")
        }
        return Link(link)
    }

    private fun java.io.InputStream.readNBytesCompat(limit: Int): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        val part = ByteArray(4096)
        while (out.size() < limit) {
            val n = read(part)
            if (n < 0) break
            out.write(part, 0, n)
        }
        return out.toByteArray()
    }

    /** For people who keep the bypass on and never open the app. */
    fun announce(context: Context) {
        val update = found ?: return
        val seen = context.getSharedPreferences(CHANNEL, Context.MODE_PRIVATE)
        if (seen.getLong("announced", 0) >= update.code) return
        seen.edit().putLong("announced", update.code).apply()
        notify(context, context.getString(R.string.update_title, update.version), context.getString(R.string.update_open))
    }

    fun notify(context: Context, title: String, text: String?) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.update_channel), NotificationManager.IMPORTANCE_LOW),
        )
        val open = PendingIntent.getActivity(
            context, 2, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        manager.notify(
            NOTE,
            Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.status)
                .setContentTitle(title)
                .setContentText(text)
                .setContentIntent(open)
                .setAutoCancel(true)
                .build(),
        )
    }
}

class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            // The update closed the app and the tunnel with it.
            Intent.ACTION_MY_PACKAGE_REPLACED -> {
                val version = context.packageManager.getPackageInfo(context.packageName, 0).versionName
                Updater.notify(context, context.getString(R.string.updated, version), null)
                TunnelService.resume(context)
            }
            RESULT -> when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                    @Suppress("DEPRECATION")
                    val question = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
                    if (question == null) Updater.fail()
                    else context.startActivity(question.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                }
                PackageInstaller.STATUS_SUCCESS -> Unit
                PackageInstaller.STATUS_FAILURE_ABORTED -> Updater.cancel()
                else -> Updater.fail()
            }
        }
    }

    companion object {
        const val RESULT = "io.github.iolitapp.iolit.UPDATE_RESULT"
    }
}
