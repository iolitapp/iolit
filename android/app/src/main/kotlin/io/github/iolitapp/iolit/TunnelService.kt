package io.github.iolitapp.iolit

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.VpnService
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.util.concurrent.Executors

/** Keeps the tunnel open while the bypass is on. */
class TunnelService : VpnService() {
    private val work = Executors.newSingleThreadExecutor()
    private var watcher: ConnectivityManager.NetworkCallback? = null
    private var network: Network? = null
    private var dns = ""

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            close()
            return START_NOT_STICKY
        }
        // No action: the system starts the always-on VPN or brings it back.
        showNotification()
        if (state == State.OFF) {
            state = State.STARTING
            error = null
            work.execute(::open)
        }
        return START_STICKY
    }

    private fun open() {
        val connectivity = getSystemService(ConnectivityManager::class.java)
        network = connectivity.activeNetwork
        dns = connectivity.getLinkProperties(network).ipv4Dns()
        val tunnel = runCatching {
            Builder()
                .setSession(getString(R.string.app_name))
                .setMtu(MTU)
                .addAddress("10.111.222.1", 30)
                .addDnsServer("10.111.222.2")
                .addRoute("0.0.0.0", 0)
                // The engine's own connections go straight to the network.
                .addDisallowedApplication(packageName)
                .apply { if (Build.VERSION.SDK_INT >= 29) setMetered(false) }
                .setConfigureIntent(openApp())
                .establish()
        }.getOrNull()
        val problem = if (tunnel == null) {
            getString(R.string.failed_tunnel)
        } else {
            val saved = getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE).getString(STRATEGIES, null)
            val config = JSONObject()
                .put("strategies", JSONObject(saved ?: "{}"))
                .put("dns", JSONArray(dns.split(',').filter(String::isNotEmpty)))
            Engine.start(tunnel.detachFd(), config.toString())
        }
        if (problem.isEmpty()) {
            state = State.ON
            watchNetwork(connectivity)
        } else {
            error = problem
            close()
        }
    }

    private fun watchNetwork(connectivity: ConnectivityManager) {
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onLinkPropertiesChanged(changed: Network, link: LinkProperties) = update(changed, link)
            override fun onLost(lost: Network) {
                val now = connectivity.activeNetwork ?: return
                if (lost == network) connectivity.getLinkProperties(now)?.let { update(now, it) }
            }

            private fun update(changed: Network, link: LinkProperties) {
                // Mobile data stays up beside Wi-Fi: only the one in use counts.
                // Our own traffic is outside the tunnel, so this is never the VPN.
                if (connectivity.activeNetwork != changed) return
                val servers = link.ipv4Dns()
                if (changed == network && servers == dns) return
                network = changed
                dns = servers
                work.execute { if (state == State.ON) Engine.network(servers) }
            }
        }
        val request = NetworkRequest.Builder()
            .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
            .build()
        connectivity.registerNetworkCallback(request, callback)
        watcher = callback
    }

    private fun close() {
        work.execute {
            watcher?.let { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) }
            watcher = null
            saveStrategies(this)
            Engine.stop()
            state = State.OFF
            stopForeground(STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    /** Another VPN took over or the user switched ours off in the settings. */
    override fun onRevoke() = close()

    override fun onDestroy() {
        close()
        work.shutdown()
        super.onDestroy()
    }

    private fun openApp() = PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
    )

    private fun showNotification() {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.channel), NotificationManager.IMPORTANCE_LOW),
        )
        val stop = PendingIntent.getService(
            this, 1, Intent(this, TunnelService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.status)
            .setContentTitle(getString(R.string.on))
            .setContentIntent(openApp())
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, getString(R.string.stop), stop).build())
            .build()
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(1, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SYSTEM_EXEMPTED)
        } else {
            startForeground(1, notification)
        }
    }

    enum class State { OFF, STARTING, ON }

    companion object {
        const val STOP = "io.github.iolitapp.iolit.STOP"
        private const val CHANNEL = "tunnel"
        private const val PREFERENCES = "engine"
        private const val STRATEGIES = "strategies"

        /** The same as `MTU` in `crates/iolit-mobile/src/tun.rs`. */
        private const val MTU = 8500

        @Volatile var state = State.OFF
            private set

        @Volatile var error: String? = null

        /** What works in this phone's network, for the next start. */
        fun saveStrategies(context: Context) {
            val status = Engine.status()
            if (status.isEmpty()) return
            context.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE).edit()
                .putString(STRATEGIES, JSONObject(status).getJSONObject("strategies").toString())
                .apply()
        }

        private fun LinkProperties?.ipv4Dns() =
            this?.dnsServers.orEmpty().filterIsInstance<Inet4Address>().joinToString(",") { it.hostAddress.orEmpty() }
    }
}
