package dev.adbwire.adbwire;

import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Handler;
import android.util.Log;
import java.util.HashSet;
import java.util.Set;

/** One passive five-second NSD observation. It never connects. All state stays on the main thread. */
@SuppressWarnings("deprecation") // API 30 only has the single-address resolver.
final class DiscoveryProbe implements NsdManager.DiscoveryListener {
    interface Listener {
        /** The service is non-null only for a single, resolved and non-lost announcement. */
        void finished(int seen, NsdServiceInfo service, String error);
    }

    private static final String TAG = "AdbwireNsd";
    private final NsdManager nsd;
    private final Handler main;
    private final Listener listener;
    private final Set<String> seen = new HashSet<>();
    private final Runnable timeout = this::timedOut;
    private boolean active = true;
    private boolean started;
    private boolean invalidated;
    private NsdServiceInfo resolved;

    // NsdManager keys outstanding operations by listener identity. Discovery
    // and resolution overlap, so they must not share a listener instance.
    private final NsdManager.ResolveListener resolver = new NsdManager.ResolveListener() {
        @Override
        public void onServiceResolved(NsdServiceInfo info) {
            main.post(() -> {
                if (active && seen.contains(info.getServiceName())) resolved = info;
            });
        }

        @Override
        public void onResolveFailed(NsdServiceInfo info, int code) {
            main.post(() -> {
                if (!active) return;
                invalidated = true;
                Log.w(TAG, "Resolution failed: " + code);
            });
        }
    };

    DiscoveryProbe(NsdManager nsd, Handler main, Listener listener) {
        this.nsd = nsd;
        this.main = main;
        this.listener = listener;
    }

    void start(boolean pairing) {
        main.postDelayed(timeout, 5000);
        try {
            nsd.discoverServices(pairing ? "_adb-tls-pairing._tcp." : "_adb-tls-connect._tcp.",
                    NsdManager.PROTOCOL_DNS_SD, this);
        } catch (SecurityException error) {
            finish("discovery-denied");
        } catch (RuntimeException error) {
            finish("discovery-unavailable");
        }
    }

    void cancel() {
        finish("discovery-unavailable");
    }

    private void timedOut() {
        finish(started ? null : "discovery-timeout");
    }

    private void finish(String error) {
        if (!active) return;
        active = false;
        main.removeCallbacks(timeout);
        try {
            nsd.stopServiceDiscovery(this);
        } catch (RuntimeException ignored) {
            // Discovery never started or already stopped.
        }
        boolean usable = error == null && seen.size() == 1 && !invalidated;
        listener.finished(seen.size(), usable ? resolved : null, error);
    }

    @Override
    public void onDiscoveryStarted(String type) {
        main.post(() -> started = true);
    }

    @Override
    public void onServiceFound(NsdServiceInfo info) {
        main.post(() -> {
            if (!active || !seen.add(info.getServiceName()) || seen.size() != 1) return;
            try {
                nsd.resolveService(info, resolver);
            } catch (SecurityException error) {
                finish("discovery-denied");
            } catch (RuntimeException error) {
                invalidated = true;
                Log.w(TAG, "Resolution request rejected");
            }
        });
    }

    @Override
    public void onServiceLost(NsdServiceInfo info) {
        main.post(() -> {
            if (active && seen.contains(info.getServiceName())) invalidated = true;
        });
    }

    @Override
    public void onStartDiscoveryFailed(String type, int code) {
        main.post(this::cancel);
    }

    @Override
    public void onDiscoveryStopped(String type) {
        main.post(this::cancel);
    }

    @Override
    public void onStopDiscoveryFailed(String type, int code) {}
}
