package dk.badebold.penni.session

import android.app.Activity
import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.net.wifi.WifiManager
import android.os.Build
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
    private val serviceType = "_penni._tcp."
    private val manager = activity.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val sessions = ConcurrentHashMap<String, JSObject>()
    private val serviceIds = ConcurrentHashMap<String, String>()
    private var discoveryListener: NsdManager.DiscoveryListener? = null
    private var multicastLock: WifiManager.MulticastLock? = null
    private val pendingResolutions = ArrayDeque<NsdServiceInfo>()
    private var resolving = false

    @Command
    fun startDiscovery(invoke: Invoke) {
        if (discoveryListener != null) {
            invoke.resolve()
            return
        }
        val wifi = activity.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
        multicastLock = wifi.createMulticastLock("penni-session-discovery").apply {
            setReferenceCounted(false)
            acquire()
        }
        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(type: String) {}
            override fun onDiscoveryStopped(type: String) {}
            override fun onStartDiscoveryFailed(type: String, code: Int) {
                stopDiscovery()
            }
            override fun onStopDiscoveryFailed(type: String, code: Int) {
                stopDiscovery()
            }
            override fun onServiceFound(service: NsdServiceInfo) {
                pendingResolutions.add(service)
                resolveNext()
            }
            override fun onServiceLost(service: NsdServiceInfo) {
                serviceIds.remove(service.serviceName)?.let(sessions::remove)
            }
        }
        discoveryListener = listener
        manager.discoverServices(serviceType, NsdManager.PROTOCOL_DNS_SD, listener)
        invoke.resolve()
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
                resolving = false
                resolveNext()
            }
            override fun onServiceResolved(serviceInfo: NsdServiceInfo) {
                store(serviceInfo)
                resolving = false
                resolveNext()
            }
        })
    }

    private fun stopDiscovery() {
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
