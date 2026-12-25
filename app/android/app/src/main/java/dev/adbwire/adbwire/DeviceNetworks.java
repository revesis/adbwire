package dev.adbwire.adbwire;

import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import java.net.InetAddress;
import java.util.Arrays;

/** Chooses per-role Android networks without changing the process default. */
@SuppressWarnings("deprecation") // getAllNetworks has no synchronous replacement.
final class DeviceNetworks {
    private DeviceNetworks() {}

    private static NetworkCapabilities capabilities(ConnectivityManager manager, Network network) {
        try {
            return manager.getNetworkCapabilities(network);
        } catch (RuntimeException error) {
            return null;
        }
    }

    private static boolean internet(NetworkCapabilities caps) {
        return caps != null && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET);
    }

    private static boolean validated(NetworkCapabilities caps) {
        return caps != null && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
    }

    static Network relayNetwork(ConnectivityManager manager) {
        Network active;
        try {
            active = manager.getActiveNetwork();
        } catch (SecurityException error) {
            active = null;
        }
        // Keep validated Wi-Fi/VPN/other internet. If the active network is a
        // local-only Wi-Fi hotspot (or otherwise unvalidated), send relay
        // traffic over validated cellular data while local NSD stays on Wi-Fi.
        if (active != null) {
            NetworkCapabilities caps = capabilities(manager, active);
            if (internet(caps) && validated(caps)) return active;
        }
        Network[] networks;
        try {
            networks = manager.getAllNetworks();
        } catch (SecurityException error) {
            return active;
        }
        Network unvalidated = null;
        for (Network network : networks) {
            NetworkCapabilities caps = capabilities(manager, network);
            if (!internet(caps) || !caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) continue;
            if (validated(caps)) return network;
            if (unvalidated == null) unvalidated = network;
        }
        return unvalidated != null ? unvalidated : active;
    }

    static Network networkForAddress(ConnectivityManager manager, InetAddress address) {
        try {
            for (Network network : manager.getAllNetworks()) {
                LinkProperties properties = manager.getLinkProperties(network);
                if (properties == null) continue;
                for (LinkAddress link : properties.getLinkAddresses()) {
                    if (Arrays.equals(link.getAddress().getAddress(), address.getAddress())) return network;
                }
            }
        } catch (SecurityException error) {
            // Treated as no matching network.
        }
        return null;
    }
}
