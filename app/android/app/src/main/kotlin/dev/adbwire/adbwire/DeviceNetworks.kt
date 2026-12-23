package dev.adbwire.adbwire

import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import java.net.InetAddress

/** Chooses per-role Android networks without changing the process default. */
internal object DeviceNetworks {
    fun relayNetwork(manager: ConnectivityManager): Network? {
        val networks = try {
            manager.allNetworks.toList()
        } catch (_: SecurityException) {
            emptyList()
        }
        fun caps(network: Network): NetworkCapabilities? =
            runCatching { manager.getNetworkCapabilities(network) }.getOrNull()
        fun hasInternet(network: Network): Boolean =
            caps(network)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true
        fun validated(network: Network): Boolean =
            caps(network)?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true
        fun cellular(network: Network): Boolean =
            caps(network)?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) == true

        val default = try {
            manager.activeNetwork
        } catch (_: SecurityException) {
            null
        }
        // Keep validated Wi-Fi/VPN/other internet. If the active network is a
        // local-only Wi-Fi hotspot (or otherwise unvalidated), send relay
        // traffic over validated cellular data while local NSD stays on Wi-Fi.
        if (default != null && hasInternet(default) && validated(default)) return default
        return networks.firstOrNull { cellular(it) && hasInternet(it) && validated(it) }
            ?: networks.firstOrNull { cellular(it) && hasInternet(it) }
            ?: default
    }

    fun networkForAddress(manager: ConnectivityManager, address: InetAddress): Network? {
        return try {
            manager.allNetworks.firstOrNull { network ->
                val properties = manager.getLinkProperties(network) ?: return@firstOrNull false
                properties.linkAddresses.any { it.address.address.contentEquals(address.address) }
            }
        } catch (_: SecurityException) {
            null
        }
    }
}
