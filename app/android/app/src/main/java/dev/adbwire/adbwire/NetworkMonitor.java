package dev.adbwire.adbwire;

import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Handler;
import android.os.Looper;
import dev.adbwire.adbwire.Models.*;
import java.net.Inet4Address;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.util.HashSet;
import java.util.Objects;
import java.util.Set;
import java.util.function.Consumer;

/** Foreground-only observer. Addresses stay local and are never logged. */
final class NetworkMonitor {
    private final ConnectivityManager manager;
    private final Consumer<NetworkSnapshot> publish;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private boolean watching;
    private long generation;
    private Network current;
    private Set<InetAddress> addresses = Set.of();
    private NetworkSnapshot last;

    // Read a fresh snapshot outside the callback. Late events for a previous
    // network must not overwrite the current default network.
    private final Runnable refresh = this::refresh;

    private final ConnectivityManager.NetworkCallback callback = new ConnectivityManager.NetworkCallback() {
        private void schedule() {
            handler.removeCallbacks(refresh);
            handler.post(refresh);
        }

        @Override public void onAvailable(Network network) { schedule(); }
        @Override public void onLost(Network network) { schedule(); }
        @Override public void onCapabilitiesChanged(Network network, NetworkCapabilities caps) { schedule(); }
        @Override public void onLinkPropertiesChanged(Network network, LinkProperties properties) { schedule(); }
    };

    /** The consumer receives null when the network cannot be read. */
    NetworkMonitor(ConnectivityManager manager, Consumer<NetworkSnapshot> publish) {
        this.manager = manager;
        this.publish = publish;
    }

    private void refresh() {
        if (!watching) return;
        NetworkSnapshot value;
        try {
            value = snapshot();
        } catch (SecurityException error) {
            last = null;
            generation++;
            publish.accept(null);
            return;
        }
        if (!value.equals(last)) {
            last = value;
            publish.accept(value);
        }
    }

    void start() {
        if (watching) return;
        try {
            manager.registerDefaultNetworkCallback(callback, handler);
        } catch (SecurityException error) {
            publish.accept(null);
            return;
        }
        watching = true;
        handler.post(refresh);
    }

    void stop() {
        if (!watching) return;
        watching = false;
        try {
            manager.unregisterNetworkCallback(callback);
        } catch (RuntimeException ignored) {
            // Already unregistered.
        }
        handler.removeCallbacks(refresh);
        current = null;
        addresses = Set.of();
        last = null;
        generation++;
    }

    private static LinkType linkType(Network network, NetworkCapabilities caps) {
        if (network == null) return LinkType.OFFLINE;
        if (caps == null) return LinkType.OTHER;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) return LinkType.VPN;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) return LinkType.WIFI;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)) return LinkType.CELLULAR;
        if (caps.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET)) return LinkType.ETHERNET;
        return LinkType.OTHER;
    }

    NetworkSnapshot snapshot() {
        if (!watching) throw new PlatformException("network-unavailable");
        Network network = manager.getActiveNetwork();
        NetworkCapabilities caps = network == null ? null : manager.getNetworkCapabilities(network);
        LinkProperties properties = network == null ? null : manager.getLinkProperties(network);
        Set<InetAddress> local = new HashSet<>();
        boolean ipv4 = false;
        boolean ipv6 = false;
        if (properties != null) {
            for (LinkAddress link : properties.getLinkAddresses()) {
                InetAddress address = link.getAddress();
                if (address.isLoopbackAddress() || address.isLinkLocalAddress()
                        || address.isAnyLocalAddress() || address.isMulticastAddress()) continue;
                local.add(address);
                ipv4 |= address instanceof Inet4Address;
                ipv6 |= address instanceof Inet6Address;
            }
        }
        if (!Objects.equals(network, current) || !local.equals(addresses)) {
            generation++;
            current = network;
            addresses = local;
        }
        return new NetworkSnapshot(linkType(network, caps), ipv4, ipv6,
                caps != null && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED),
                caps != null && !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED),
                generation);
    }
}
