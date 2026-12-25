package dev.adbwire.adbwire;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.util.Log;
import java.io.File;
import java.io.IOException;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Proxy;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Optional;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

/** Revalidates a fresh local adbd endpoint through NSD for every stream. */
final class LocalDebuggingConnector implements LocalAdbConnector {
    private static final String TAG = "AdbwireAgent";
    private static final int RELAY_TIMEOUT_MS = 4000;

    private final Context context;
    private final NsdManager nsd;
    private final ConnectivityManager connectivity;
    private final Handler main = new Handler(Looper.getMainLooper());

    LocalDebuggingConnector(Context context) {
        this.context = context;
        nsd = context.getSystemService(NsdManager.class);
        connectivity = context.getSystemService(ConnectivityManager.class);
    }

    /** The saved local TCP port, or null when there is no valid one. */
    static Integer localAdbdPort(Context context) {
        File file = new File(context.getFilesDir(), "local-adbd-port");
        if (!file.isFile()) return null;
        try {
            int port = Integer.parseInt(
                    new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8).trim());
            return port >= 1 && port <= 65535 ? port : null;
        } catch (IOException | RuntimeException error) {
            return null;
        }
    }

    /** Detach a duplicate fd for Rust. The Java socket is always closed. */
    private static int transferFd(Socket socket) {
        try (ParcelFileDescriptor descriptor = ParcelFileDescriptor.fromSocket(socket)) {
            socket.close();
            return descriptor.detachFd();
        } catch (Exception error) {
            DebugEndpoint.closeQuietly(socket);
            return -1;
        }
    }

    @Override
    public int openRelaySocket(String host, int port) {
        if (host.isEmpty() || host.length() > 253 || port < 1 || port > 65535) return -1;
        Network network = DeviceNetworks.relayNetwork(connectivity);
        Socket socket = new Socket(Proxy.NO_PROXY);
        try {
            socket.setTcpNoDelay(true);
            if (network == null) {
                socket.connect(new InetSocketAddress(host, port), RELAY_TIMEOUT_MS);
            } else {
                network.bindSocket(socket);
                InetAddress[] addresses = network.getAllByName(host);
                if (addresses.length == 0) {
                    DebugEndpoint.closeQuietly(socket);
                    return -1;
                }
                socket.connect(new InetSocketAddress(addresses[0], port), RELAY_TIMEOUT_MS);
            }
            return transferFd(socket);
        } catch (Exception error) {
            Log.w(TAG, "relay socket: " + error.getClass().getSimpleName());
            DebugEndpoint.closeQuietly(socket);
            return -1;
        }
    }

    private static int connectLoopback(int port) {
        Socket socket = new Socket(Proxy.NO_PROXY);
        try {
            socket.setTcpNoDelay(true);
            socket.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), port), 600);
            return transferFd(socket);
        } catch (Exception error) {
            DebugEndpoint.closeQuietly(socket);
            return -1;
        }
    }

    @Override
    public int openLocalAdb() {
        Integer port = localAdbdPort(context);
        if (port != null) {
            int local = connectLoopback(port);
            if (local >= 0) return local;
        }
        Probe probe = new Probe();
        probe.start();
        Optional<DebugEndpoint> result;
        try {
            result = probe.queue.poll(4500, TimeUnit.MILLISECONDS);
        } catch (InterruptedException error) {
            result = null;
        }
        if (result == null || result.isEmpty()) {
            probe.finish(null);
            return -1;
        }
        Socket socket = result.get().connectFreshSocket(connectivity);
        return socket == null ? -1 : transferFd(socket);
    }

    @SuppressWarnings("deprecation") // The replacements need API 34.
    private final class Probe implements NsdManager.DiscoveryListener {
        final LinkedBlockingQueue<Optional<DebugEndpoint>> queue = new LinkedBlockingQueue<>();
        private final AtomicBoolean finished = new AtomicBoolean();
        private final Runnable timeout = () -> finish(null);

        void start() {
            main.post(() -> {
                try {
                    nsd.discoverServices("_adb-tls-connect._tcp.", NsdManager.PROTOCOL_DNS_SD, this);
                } catch (RuntimeException error) {
                    Log.w(TAG, "nsd discovery: " + error.getClass().getSimpleName());
                    finish(null);
                }
            });
            main.postDelayed(timeout, 4000);
        }

        void finish(DebugEndpoint endpoint) {
            if (!finished.compareAndSet(false, true)) return;
            queue.offer(Optional.ofNullable(endpoint));
            main.post(() -> {
                main.removeCallbacks(timeout);
                try {
                    nsd.stopServiceDiscovery(this);
                } catch (RuntimeException ignored) {
                    // Discovery did not start or has already stopped.
                }
            });
        }

        @Override
        public void onServiceFound(NsdServiceInfo info) {
            try {
                nsd.resolveService(info, new NsdManager.ResolveListener() {
                    @Override
                    public void onServiceResolved(NsdServiceInfo resolved) {
                        try {
                            InetAddress address = resolved.getHost();
                            if (address == null) return;
                            DebugEndpoint endpoint = new DebugEndpoint(
                                    address, resolved.getPort(), resolved.getServiceName(), 0);
                            if (endpoint.isLocal()) finish(endpoint);
                        } catch (Exception error) {
                            Log.w(TAG, "nsd resolve callback: " + error.getClass().getSimpleName());
                        }
                    }

                    @Override public void onResolveFailed(NsdServiceInfo service, int code) {}
                });
            } catch (Exception error) {
                Log.w(TAG, "nsd resolve: " + error.getClass().getSimpleName());
            }
        }

        @Override public void onStartDiscoveryFailed(String type, int code) { finish(null); }
        @Override public void onStopDiscoveryFailed(String type, int code) {}
        @Override public void onDiscoveryStarted(String type) {}
        @Override public void onDiscoveryStopped(String type) {}
        @Override public void onServiceLost(NsdServiceInfo info) {}
    }
}
