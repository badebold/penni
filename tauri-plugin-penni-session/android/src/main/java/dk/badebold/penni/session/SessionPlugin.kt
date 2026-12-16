package dk.badebold.penni.session

import android.app.Activity
import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import org.json.JSONArray
import java.util.ArrayDeque
import java.util.concurrent.ConcurrentHashMap

@TauriPlugin
class SessionPlugin(private val activity: Activity) : Plugin(activity) {
    companion object {
        private const val TAG = "PenniSession"
    }

    private val serviceType = "_penni._tcp."
    private val manager = activity.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val retryHandler = Handler(Looper.getMainLooper())
    private val sessions = ConcurrentHashMap<String, JSObject>()
    private val serviceIds = ConcurrentHashMap<String, String>()
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private val pendingResolutions = ArrayDeque<NsdServiceInfo>()
    private var resolving = false
    private var retryAttempt = 0
    private var retryRunnable: Runnable? = null
    private var discoveryWatchdog: Runnable? = null

    @Command
    fun startDiscovery(invoke: Invoke) {
        retryAttempt = 0
        beginDiscovery()
        invoke.resolve()
    }

    private fun beginDiscovery() {
        if (discoveryListener != null) return
        val wifi = activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        multicastLock = wifi.createMulticastLock("penni-session-discovery").apply {
            setReferenceCounted(false)
            acquire()
        }
        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(type: String) {
                retryAttempt = 0
                Log.i(TAG, "Discovery started for $type")
                armDiscoveryWatchdog()
            }
            override fun onDiscoveryStopped(type: String) {
                Log.i(TAG, "Discovery stopped for $type")
            }
            override fun onStartDiscoveryFailed(type: String, code: Int) {
                Log.e(TAG, "Discovery start failed for $type: $code")
                stopDiscovery()
                scheduleRetry()
            }
            override fun onStopDiscoveryFailed(type: String, code: Int) {
                Log.e(TAG, "Discovery stop failed for $type: $code")
                stopDiscovery()
            }
            override fun onServiceFound(service: NsdServiceInfo) {
                Log.i(TAG, "Found ${service.serviceName} (${service.serviceType})")
                armDiscoveryWatchdog()
                pendingResolutions.add(service)
                resolveNext()
            }
            override fun onServiceLost(service: NsdServiceInfo) {
                Log.i(TAG, "Lost ${service.serviceName}")
                serviceIds.remove(service.serviceName)?.let(sessions::remove)
                if (sessions.isEmpty()) armDiscoveryWatchdog()
            }
        }
        discoveryListener = listener
        try {
            manager.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (error: Exception) {
            Log.e(TAG, "Unable to start discovery for $serviceType", error)
            stopDiscovery()
            scheduleRetry()
        }
    }

    private fun scheduleRetry() {
        retryRunnable?.let(retryHandler::removeCallbacks)
        val delayMs = (2_000L shl retryAttempt.coerceAtMost(5)).coerceAtMost(60_000L)
        retryAttempt++
        retryRunnable = Runnable {
            retryRunnable = null
            beginDiscovery()
        }.also { retryHandler.postDelayed(it, delayMs) }
    }

    private fun armDiscoveryWatchdog() {
        discoveryWatchdog?.let { retryHandler.removeCallbacks(it) }
        discoveryWatchdog = Runnable {
            discoveryWatchdog = null
            if (sessions.isEmpty() && discoveryListener != null) {
                Log.w(TAG, "No local sessions discovered; restarting network scan")
                stopDiscovery()
                scheduleRetry()
            }
        }.also { retryHandler.postDelayed(it, 15_000L) }
    }

    @Command
    fun listSessions(invoke: Invoke) {
        val array = JSONArray()
        sessions.values.sortedBy { it.optString("displayName").lowercase() }.forEach(array::put)
        invoke.resolve(JSObject().put("sessions", array))
    }

    private fun store(service: NsdServiceInfo) {
        fun attribute(name: String, fallback: String): String {
            return service.attributes[name]?.toString(Charsets.UTF_8)?.takeIf { it.isNotEmpty() }
                ?: fallback
        }
        val hostname = attribute(
            "hostname",
            service.host?.hostName?.trimEnd('.') ?: service.serviceName,
        )
        val addresses = if (Build.VERSION.SDK_INT >= 34) {
            service.hostAddresses.mapNotNull { it.hostAddress }
        } else {
            listOfNotNull(service.host?.hostAddress)
        }
        val serviceId = attribute("id", hostname)
        val value = JSObject()
            .put("serviceId", serviceId)
            .put("displayName", attribute("name", service.serviceName))
            .put("hostname", hostname)
            .put("port", service.port)
            .put("addresses", JSONArray(addresses))
            .put("wsPath", attribute("ws", "/ws"))
            .put("streamPath", attribute("stream", "/api/stream"))
            .put("coverPath", attribute("cover", "/api/cover"))
            .put("protocolVersion", attribute("protocol", ""))
        sessions[serviceId] = value
        serviceIds[service.serviceName] = serviceId
    }

    private fun resolveNext() {
        if (resolving) return
        val service = pendingResolutions.poll() ?: return
        resolving = true
        manager.resolveService(service, object : NsdManager.ResolveListener {
            override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                Log.w(TAG, "Could not resolve ${serviceInfo.serviceName}: $errorCode")
                resolving = false
                resolveNext()
            }
            override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                store(serviceInfo)
                Log.i(TAG, "Resolved ${serviceInfo.serviceName} at ${serviceInfo.hostAddresses}")
                resolving = false
                resolveNext()
            }
        })
    }

    private fun stopDiscovery() {
        discoveryWatchdog?.let { retryHandler.removeCallbacks(it) }
        discoveryWatchdog = null
        discoveryListener?.let {
            try {
                manager.stopServiceDiscovery(it)
            } catch (_: IllegalArgumentException) {}
        }
        discoveryListener = null
        multicastLock?.let { if (it.isHeld) it.release() }
        multicastLock = null
    }
}
