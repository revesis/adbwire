package dev.adbwire.adbwire

import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Handler
import android.os.Looper
import dev.adbwire.adbwire.Models.*
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress

/** Foreground-only observer. Addresses stay local and are never logged. */
internal class NetworkMonitor(
    private val manager: ConnectivityManager,
    private val publish: (NetworkSnapshot?) -> Unit
) {
    private val handler = Handler(Looper.getMainLooper())
    private var watching = false
    private var generation = 0L
    private var current: Network? = null
    private var addresses = emptySet<InetAddress>()
    private var last: NetworkSnapshot? = null

    // Read a fresh snapshot outside the callback. Late events for a previous
    // network must not overwrite the current default network.
    private val refresh = Runnable {
        if (watching) {
            val value = try {
                snapshot()
            } catch (_: SecurityException) {
                last = null
                generation++
                publish(null)
                return@Runnable
            }
            if (last != value) {
                last = value
                publish(value)
            }
        }
    }

    private val callback = object : ConnectivityManager.NetworkCallback() {
        private fun schedule() {
            handler.removeCallbacks(refresh)
            handler.post(refresh)
        }

        override fun onAvailable(network: Network) = schedule()
        override fun onLost(network: Network) = schedule()
        override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = schedule()
        override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) = schedule()
    }

    fun start() {
        if (watching) return
        try {
            manager.registerDefaultNetworkCallback(callback, handler)
        } catch (_: SecurityException) {
            publish(null)
            return
        }
        watching = true
        handler.post(refresh)
    }

    fun stop() {
        if (!watching) return
        watching = false
        runCatching { manager.unregisterNetworkCallback(callback) }
        handler.removeCallbacks(refresh)
        current = null
        addresses = emptySet()
        last = null
        generation++
    }

    fun snapshot(): NetworkSnapshot {
        if (!watching) throw PlatformException("network-unavailable")
        val network = manager.activeNetwork
        val caps = network?.let { manager.getNetworkCapabilities(it) }
        val link = when {
            network == null -> LinkType.OFFLINE
            caps == null -> LinkType.OTHER
            caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> LinkType.VPN
            caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> LinkType.WIFI
            caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> LinkType.CELLULAR
            caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> LinkType.ETHERNET
            else -> LinkType.OTHER
        }
        val local = network?.let { manager.getLinkProperties(it) }?.linkAddresses.orEmpty()
            .map { it.address }.filterNot {
                it.isLoopbackAddress || it.isLinkLocalAddress || it.isAnyLocalAddress || it.isMulticastAddress
            }.toSet()
        if (network != current || local != addresses) {
            generation++
            current = network
            addresses = local
        }
        return NetworkSnapshot(
            link, local.any { it is Inet4Address }, local.any { it is Inet6Address },
            caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true,
            caps?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) == false,
            generation
        )
    }
}
