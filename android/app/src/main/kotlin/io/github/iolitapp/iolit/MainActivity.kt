package io.github.iolitapp.iolit

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.Button
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import org.json.JSONArray
import org.json.JSONObject
import kotlin.concurrent.thread

class MainActivity : Activity() {
    private val main = Handler(Looper.getMainLooper())
    private lateinit var power: LinearLayout
    private lateinit var toggle: Toggle
    private lateinit var title: TextView
    private lateinit var sub: TextView
    private lateinit var foot: TextView
    private lateinit var hint: TextView
    private lateinit var rows: LinearLayout
    private lateinit var check: Button
    private lateinit var next: Button
    private lateinit var news: LinearLayout
    private lateinit var newsTitle: TextView
    private lateinit var newsHint: TextView
    private lateinit var update: Button
    private var checking = false
    private var checks = JSONArray()
    private val tick = object : Runnable {
        override fun run() {
            show()
            main.postDelayed(this, 1000)
        }
    }

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        build()
        if (Build.VERSION.SDK_INT >= 33 &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 0)
        }
    }

    override fun onStart() {
        super.onStart()
        tick.run()
        thread { Updater.check(this) }
    }

    override fun onResume() {
        super.onResume()
        // Back from the system's question, perhaps through its settings and
        // without an answer: the button must work again.
        if (Updater.step == Updater.Step.CONFIRMING) Updater.cancel()
    }

    override fun onStop() {
        main.removeCallbacks(tick)
        if (TunnelService.state == TunnelService.State.ON) TunnelService.saveStrategies(this)
        super.onStop()
    }

    private fun LinearLayout.add(view: View, top: Int = 0, width: Int = MATCH_PARENT) =
        addView(view, LinearLayout.LayoutParams(width, WRAP_CONTENT).apply { topMargin = dp(top) })

    private fun build() {
        toggle = Toggle(this).apply { setOnClickListener { switch() } }
        title = label(28f, Palette.onBrand, bold = true)
        sub = label(15f, Palette.onBrand2)
        foot = label(13f, Palette.onBrand2).apply { setText(R.string.foot) }
        power = card().apply {
            add(toggle, width = WRAP_CONTENT)
            add(title, 56)
            add(sub, 4)
            add(foot, 20)
        }

        newsTitle = label(18f, Palette.text, bold = true)
        newsHint = label(14f, Palette.text2)
        update = button(R.string.update, Palette.brand) { Updater.install(this); show() }
        news = card().apply {
            visibility = View.GONE
            add(newsTitle)
            add(newsHint, 6)
            add(update, 16)
        }

        hint = label(14f, Palette.text2)
        rows = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        check = button(R.string.check, Palette.brand, ::runCheck)
        val services = card().apply {
            add(label(18f, Palette.text, bold = true).apply { setText(R.string.services) })
            add(hint, 6)
            add(rows, 6)
            add(check, 16)
        }

        next = button(R.string.next) {
            val id = Engine.next("youtube")
            if (id.isNotEmpty()) toast(getString(R.string.next_done, id))
        }
        val wrong = card().apply {
            add(label(18f, Palette.text, bold = true).apply { setText(R.string.wrong) })
            add(label(14f, Palette.text2).apply { setText(R.string.wrong_hint) }, 6)
            add(next, 16)
            add(button(R.string.report, onClick = ::share), 10)
        }

        val page = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(16), dp(16), dp(16))
            add(power)
            add(news, 12)
            add(services, 12)
            add(wrong, 12)
        }
        // On tablets and TVs the column stays readable.
        val wide = resources.displayMetrics.widthPixels > dp(600)
        val frame = LinearLayout(this).apply {
            gravity = Gravity.CENTER_HORIZONTAL
            addView(page, LinearLayout.LayoutParams(if (wide) dp(560) else MATCH_PARENT, WRAP_CONTENT))
        }
        val scroll = ScrollView(this).apply {
            isVerticalScrollBarEnabled = false
            clipToPadding = false
            addView(frame)
            setOnApplyWindowInsetsListener { view, insets ->
                @Suppress("DEPRECATION")
                view.setPadding(0, insets.systemWindowInsetTop, 0, insets.systemWindowInsetBottom)
                insets
            }
        }
        setContentView(scroll)
        toggle.requestFocus()
    }

    private fun switch() {
        if (TunnelService.state == TunnelService.State.ON) {
            startService(Intent(this, TunnelService::class.java).setAction(TunnelService.STOP))
            return
        }
        val permission = VpnService.prepare(this)
        if (permission == null) enable() else @Suppress("DEPRECATION") startActivityForResult(permission, VPN)
    }

    private fun enable() {
        startForegroundService(Intent(this, TunnelService::class.java))
        show()
    }

    @Deprecated("The replacement needs AndroidX")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        if (request != VPN) return
        if (result == RESULT_OK) enable() else toast(getString(R.string.refused))
    }

    private fun show() {
        val state = TunnelService.state
        val on = state == TunnelService.State.ON
        TunnelService.error?.let {
            TunnelService.error = null
            toast(getString(R.string.failed, it))
        }
        toggle.on = state != TunnelService.State.OFF
        power.background = shape(if (on) Palette.brand else Palette.panel, 24)
        title.setText(if (on) R.string.on else if (state == TunnelService.State.STARTING) R.string.starting else R.string.off)
        sub.text = if (on) uptime() else getString(R.string.off_sub)
        check.isEnabled = on && !checking
        check.alpha = if (check.isEnabled) 1f else 0.5f
        check.setText(if (checking) R.string.checking else R.string.check)
        next.isEnabled = on
        next.alpha = if (on) 1f else 0.5f
        if (!on && !checking) checks = JSONArray()
        hint.setText(if (on) R.string.services_ready else R.string.services_hint)
        hint.visibility = if (checks.length() == 0) View.VISIBLE else View.GONE
        if (checks.length() == 0) rows.removeAllViews()
        showUpdate()
    }

    private fun showUpdate() {
        val found = Updater.found
        news.visibility = if (found == null) View.GONE else View.VISIBLE
        if (found == null) return
        newsTitle.text = getString(R.string.update_title, found.version)
        newsHint.setText(if (Updater.failed) R.string.update_failed else R.string.update_hint)
        update.isEnabled = Updater.step == Updater.Step.IDLE
        update.alpha = if (update.isEnabled) 1f else 0.5f
        update.text = when (Updater.step) {
            Updater.Step.IDLE -> getString(R.string.update)
            Updater.Step.LOADING -> getString(R.string.update_loading, Updater.percent)
            Updater.Step.CONFIRMING -> getString(R.string.update_confirming)
        }
    }

    private fun uptime(): String {
        val status = Engine.status()
        val minutes = if (status.isEmpty()) 0 else JSONObject(status).getLong("uptime_secs") / 60
        return if (minutes < 60) getString(R.string.uptime_minutes, minutes)
        else getString(R.string.uptime_hours, minutes / 60, minutes % 60)
    }

    private fun runCheck() {
        checking = true
        show()
        thread {
            val result = Engine.check()
            TunnelService.saveStrategies(this)
            main.post {
                checking = false
                checks = if (result.isEmpty()) JSONArray() else JSONArray(result)
                showChecks()
                show()
            }
        }
    }

    private fun showChecks() {
        rows.removeAllViews()
        for (i in 0 until checks.length()) {
            val item = checks.getJSONObject(i)
            val ok = item.getBoolean("ok")
            val state = label(14f, if (ok) Palette.ok else Palette.red).apply {
                text = if (ok) getString(R.string.available) + "  " + getString(R.string.milliseconds, item.getLong("ms"))
                else item.getString("detail")
                gravity = Gravity.END
            }
            rows.add(
                LinearLayout(this).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    minimumHeight = dp(44)
                    addView(
                        label(16f, Palette.text).apply { text = item.getString("name") },
                        LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f),
                    )
                    addView(state, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
                },
            )
        }
    }

    /** No addresses, no sites the user opened. */
    private fun report() = buildString {
        val info = packageManager.getPackageInfo(packageName, 0)
        appendLine("Iolit ${info.versionName} для Android")
        appendLine("${Build.MANUFACTURER} ${Build.MODEL}, Android ${Build.VERSION.RELEASE}")
        val connectivity = getSystemService(ConnectivityManager::class.java)
        val network = connectivity.getNetworkCapabilities(connectivity.activeNetwork)
        appendLine(
            "Сеть: " + when {
                network == null -> "нет"
                network.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "мобильная"
                network.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "Wi-Fi"
                else -> "другая"
            },
        )
        val status = Engine.status()
        appendLine(if (status.isEmpty()) "Обход выключен" else "Обход включён")
        for (i in 0 until checks.length()) {
            val item = checks.getJSONObject(i)
            val result = if (item.getBoolean("ok")) "доступен" else item.getString("detail")
            appendLine("${item.getString("name")}: $result, ${item.getLong("ms")} мс")
        }
        if (status.isNotEmpty()) {
            val engine = JSONObject(status)
            appendLine("Стратегии: ${engine.getJSONObject("strategies")}")
            val services = engine.getJSONArray("services")
            for (i in 0 until services.length()) {
                val service = services.getJSONObject(i)
                appendLine("${service.getString("id")}: открыто ${service.getLong("opened")}, не открылось ${service.getLong("failed")}")
            }
            appendLine()
            val log = engine.getJSONArray("log")
            for (i in 0 until log.length()) appendLine(log.getString(i))
        }
    }

    private fun share() {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, report())
        startActivity(Intent.createChooser(send, getString(R.string.report_title)))
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()

    private companion object {
        const val VPN = 1
    }
}
