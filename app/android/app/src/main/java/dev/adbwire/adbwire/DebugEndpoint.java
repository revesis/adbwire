package dev.adbwire.adbwire;

import android.net.ConnectivityManager;
import android.net.Network;
import android.os.SystemClock;
import android.util.Log;
import dev.adbwire.adbwire.Models.*;
import java.io.IOException;
import java.net.ConnectException;
import java.net.Inet6Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.NetworkInterface;
import java.net.Proxy;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.util.Collections;
import java.util.Objects;

/** Foreground-only candidate, never serialized, persisted or logged. */
final class DebugEndpoint {
    private static final String TAG = "AdbwireAgent";

    private final InetAddress address;
    private final int port;
    private final String service;
    private final int scope;
    final long generation;
    final long seenAt = SystemClock.elapsedRealtime();

    DebugEndpoint(InetAddress address, int port, String service, long generation) {
        this.address = address;
        this.port = port;
        this.service = service;
        this.generation = generation;
        scope = address instanceof Inet6Address inet6 ? inet6.getScopeId() : 0;
    }

    boolean sameEndpoint(DebugEndpoint other) {
        return address.equals(other.address) && scope == other.scope && port == other.port
                && Objects.equals(service, other.service) && generation == other.generation;
    }

    boolean isLocal() {
        try {
            NetworkInterface iface = NetworkInterface.getByInetAddress(address);
            if (iface == null || !iface.isUp()) return false;
            for (InetAddress local : Collections.list(iface.getInetAddresses())) {
                if (NativeCore.matchesLocal(
                        address.getAddress(), scope, port, local.getAddress(), iface.getIndex())) {
                    return true;
                }
            }
            return false;
        } catch (Exception error) {
            return false;
        }
    }

    /** Prefer the network that owns this local address, not the default internet network. */
    Socket newSocket(ConnectivityManager manager) {
        Socket socket = new Socket(Proxy.NO_PROXY);
        Network network = DeviceNetworks.networkForAddress(manager, address);
        if (network != null) {
            try {
                network.bindSocket(socket);
            } catch (Exception error) {
                // Android can reject binding to the underlying Wi-Fi network with
                // EPERM while a VPN owns the app's default network. The local
                // endpoint is still pinned by the source-address bind below.
                Log.w(TAG, "local network bind: " + error.getClass().getSimpleName());
            }
        }
        return socket;
    }

    /** Connect a fresh owned socket, revalidating the local interface at every stage. */
    Socket connectFreshSocket(ConnectivityManager manager) {
        Socket socket = newSocket(manager);
        String stage = "initial";
        try {
            if (isLocal()) {
                stage = "bind";
                socket.bind(new InetSocketAddress(address, 0));
                socket.setTcpNoDelay(true);
                if (isLocal()) {
                    stage = "connect";
                    socket.connect(new InetSocketAddress(address, port), 1500);
                    if (isLocal()) return socket;
                }
            }
        } catch (IOException | SecurityException error) {
            Log.w(TAG, "local socket " + stage + ": " + error.getClass().getSimpleName());
        }
        closeQuietly(socket);
        return null;
    }

    // No DNS, proxy, retry, reads, writes, TLS or ADB protocol operations.
    TcpResult connectOnce(Socket socket, long startedAt) {
        try (socket) {
            if (!isLocal()) return TcpResult.STALE;
            socket.bind(new InetSocketAddress(address, 0));
            long elapsed = SystemClock.elapsedRealtime() - startedAt;
            if (!isLocal() || elapsed < 0 || elapsed > 7000) return TcpResult.STALE;
            socket.connect(new InetSocketAddress(address, port), 1500);
            return TcpResult.CONNECTED;
        } catch (SocketTimeoutException error) {
            return TcpResult.TIMEOUT;
        } catch (ConnectException error) {
            return TcpResult.REFUSED;
        } catch (SecurityException error) {
            return TcpResult.DENIED;
        } catch (IOException error) {
            return TcpResult.FAILED;
        }
    }

    static void closeQuietly(Socket socket) {
        if (socket == null) return;
        try {
            socket.close();
        } catch (IOException ignored) {
            // The socket is unused or already broken.
        }
    }
}
