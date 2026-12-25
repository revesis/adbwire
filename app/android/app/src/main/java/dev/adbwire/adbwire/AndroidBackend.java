package dev.adbwire.adbwire;

import android.Manifest;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.net.ConnectivityManager;
import android.net.Uri;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.system.ErrnoException;
import android.system.Os;
import android.util.Log;
import dev.adbwire.adbwire.Models.*;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Proxy;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import kotlin.Unit;

/** Production backend. Discovery stays passive; only an explicit, separate action tests TCP. */
final class AndroidBackend implements Backend {
    private static final String TAG = "AdbwireUi";

    private interface Task<T> { T run() throws Exception; }

    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService io = Executors.newCachedThreadPool();
    private final ConnectivityManager connectivity;
    private final NetworkMonitor monitor;
    private final ReleaseUpdater updater;
    private final SharedPreferences preferences;
    private NetworkListener networkListener;
    private boolean resumed;
    private boolean demoOpened;
    private DiscoveryProbe probe;
    private DebugEndpoint candidate;
    private Socket socket;
    private long socketGeneration;

    AndroidBackend(Context context) {
        this.context = context.getApplicationContext();
        connectivity = this.context.getSystemService(ConnectivityManager.class);
        updater = new ReleaseUpdater(this.context);
        preferences = this.context.getSharedPreferences("appearance", Context.MODE_PRIVATE);
        monitor = new NetworkMonitor(connectivity, value -> {
            if (value == null
                    || (candidate != null && candidate.getGeneration() != value.generation())
                    || (socket != null && socketGeneration != value.generation())) {
                invalidateEndpoint();
            }
            if (networkListener != null) networkListener.changed(value);
            return Unit.INSTANCE;
        });
    }

    private <T> void background(Task<T> task, T fallback, Callback<T> callback) {
        io.execute(() -> {
            T value;
            try {
                value = task.run();
            } catch (Exception error) {
                Log.w(TAG, "background task: " + error.getClass().getSimpleName());
                value = fallback;
            }
            T result = value;
            main.post(() -> callback.done(result, null));
        });
    }

    // Lifecycle

    @Override
    public void start(NetworkListener listener) {
        networkListener = listener;
        monitor.start();
    }

    @Override
    public void resume() {
        resumed = true;
    }

    @Override
    public void pause() {
        resumed = false;
        if (demoOpened) {
            demoOpened = false;
            NativeCore.INSTANCE.demo(DemoAction.LEAVE.ordinal(), 0, SystemClock.elapsedRealtime());
        }
        invalidateEndpoint();
        if (probe != null) probe.cancel();
    }

    @Override
    public void stop() {
        monitor.stop();
        networkListener = null;
    }

    @Override
    public void close() {
        io.shutdown();
    }

    // Network and local debugging

    @Override
    public NetworkSnapshot networkSnapshot() {
        try {
            return monitor.snapshot();
        } catch (SecurityException error) {
            throw new PlatformException("network-denied");
        }
    }

    private boolean sameNetwork(long generation) {
        try {
            return networkSnapshot().generation() == generation;
        } catch (PlatformException error) {
            return false;
        }
    }

    @Override
    public WirelessDebuggingState wirelessDebuggingState() {
        try {
            return switch (Settings.Global.getInt(context.getContentResolver(), "adb_wifi_enabled", -1)) {
                case 1 -> WirelessDebuggingState.ENABLED;
                case 0 -> WirelessDebuggingState.DISABLED;
                default -> WirelessDebuggingState.UNKNOWN;
            };
        } catch (SecurityException error) {
            return WirelessDebuggingState.UNKNOWN;
        }
    }

    private boolean open(Intent intent) {
        try {
            context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return true;
        } catch (ActivityNotFoundException | SecurityException error) {
            return false;
        }
    }

    @Override
    public boolean openWirelessDebuggingSettings() {
        return open(new Intent("android.settings.WIRELESS_DEBUGGING"))
                || open(new Intent(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS));
    }

    @Override
    public void adbdStatus(Callback<AdbdStatus> callback) {
        background(() -> {
            Integer port = LocalDebuggingConnectorKt.localAdbdPort(context);
            if (port == null) {
                boolean off = wirelessDebuggingState() == WirelessDebuggingState.DISABLED;
                return new AdbdStatus(off ? AdbdState.STOPPED : AdbdState.UNKNOWN, null, false);
            }
            try (Socket local = new Socket(Proxy.NO_PROXY)) {
                local.setTcpNoDelay(true);
                local.connect(new InetSocketAddress(InetAddress.getLoopbackAddress(), port), 400);
                return new AdbdStatus(AdbdState.RUNNING, port, true);
            } catch (IOException error) {
                return new AdbdStatus(AdbdState.STOPPED, port, true);
            }
        }, new AdbdStatus(AdbdState.UNKNOWN, null, false), callback);
    }

    private void invalidateEndpoint() {
        candidate = null;
        closeQuietly(socket);
    }

    private static void closeQuietly(Socket socket) {
        if (socket == null) return;
        try {
            socket.close();
        } catch (IOException ignored) {
            // The socket carries no data.
        }
    }

    @Override
    public void discover(boolean pairing, Callback<DiscoveryReport> callback) {
        if (probe != null || socket != null) {
            callback.done(null, "discovery-busy");
            return;
        }
        candidate = null;
        long generation;
        try {
            generation = networkSnapshot().generation();
        } catch (PlatformException error) {
            callback.done(null, error.code);
            return;
        }
        if (!resumed) {
            callback.done(null, "discovery-background");
            return;
        }
        NsdManager nsd = context.getSystemService(NsdManager.class);
        probe = new DiscoveryProbe(nsd, main, (seen, service, error) -> {
            probe = null;
            if (error != null) callback.done(null, error);
            else callback.done(report(seen, service, pairing, generation), null);
        });
        probe.start(pairing);
    }

    @SuppressWarnings("deprecation")
    private DiscoveryReport report(int seen, NsdServiceInfo service, boolean pairing, long generation) {
        DiscoveryReport unresolved = new DiscoveryReport(coreVersion(), seen, false, null);
        if (service == null || service.getHost() == null) return unresolved;
        int port = service.getPort();
        if (port < 1 || port > 65535) return unresolved;
        DebugEndpoint endpoint = new DebugEndpoint(service.getHost(), port, service.getServiceName(), generation);
        boolean local = endpoint.isLocal();
        if (!sameNetwork(generation)) return unresolved;
        if (local && !pairing) candidate = endpoint;
        return new DiscoveryReport(unresolved.coreVersion(), seen, true, local ? port : null);
    }

    @Override
    public void checkLocalDebugging(Callback<TcpResult> callback) {
        DebugEndpoint expected = candidate;
        candidate = null;
        long start = SystemClock.elapsedRealtime();
        if (expected == null || start - expected.getSeenAt() > 60_000 || !sameNetwork(expected.getGeneration())) {
            callback.done(TcpResult.STALE, null);
            return;
        }
        // Repeat passive discovery after consent. The UI never supplies a target.
        discover(false, (report, error) -> {
            if (error != null) {
                callback.done(null, error);
                return;
            }
            DebugEndpoint fresh = candidate;
            candidate = null;
            if (fresh == null || !resumed || !fresh.sameEndpoint(expected) || !sameNetwork(fresh.getGeneration())) {
                callback.done(TcpResult.STALE, null);
                return;
            }
            Socket connection = fresh.newSocket(connectivity);
            if (connection == null) {
                callback.done(TcpResult.FAILED, null);
                return;
            }
            socketGeneration = fresh.getGeneration();
            socket = connection;
            background(() -> fresh.connectOnce(connection, start), TcpResult.FAILED, (result, ignored) -> {
                socket = null;
                closeQuietly(connection);
                callback.done(sameNetwork(fresh.getGeneration()) ? result : TcpResult.STALE, null);
            });
        });
    }

    // Device agent and host trust

    @Override
    public boolean notificationPermissionMissing() {
        return Build.VERSION.SDK_INT >= 33
                && context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED;
    }

    private File agentConfig() {
        return new File(context.getFilesDir(), "device-agent.json");
    }

    @Override
    public boolean startDeviceAgent() {
        return !notificationPermissionMissing() && DeviceAgentService.Companion.requestStart(context);
    }

    @Override
    public String deviceAgentStartHint() {
        if (!agentConfig().isFile()) return "config";
        if (notificationPermissionMissing()) return "permission";
        return DeviceAgentService.Companion.notificationsEnabled(context) ? "" : "notifications";
    }

    @Override
    public void stopDeviceAgent() {
        DeviceAgentService.Companion.requestStop(context);
    }

    @Override
    public DeviceAgentPhase deviceAgentPhase() {
        return DeviceAgent.INSTANCE.status().phase();
    }

    @Override
    public String pendingApproval() {
        return DeviceAgent.INSTANCE.pendingApproval();
    }

    @Override
    public boolean approveHost() {
        return DeviceAgent.INSTANCE.approveHost();
    }

    @Override
    public boolean denyHost() {
        return DeviceAgent.INSTANCE.denyHost();
    }

    @Override
    public List<PairedHost> pairedHosts() {
        List<PairedHost> hosts = DeviceAgent.INSTANCE.pairedHosts(agentConfig());
        if (hosts == null) throw new PlatformException("hosts-unavailable");
        return hosts;
    }

    @Override
    public boolean setHostPolicy(String pinHex, HostPolicy policy) {
        return DeviceAgent.INSTANCE.setHostPolicy(agentConfig(), pinHex, policy);
    }

    // Enrollment

    @Override
    public void enrollFile(Uri uri, Callback<Boolean> callback) {
        background(() -> {
            try (InputStream input = context.getContentResolver().openInputStream(uri)) {
                if (input == null) return false;
                ByteArrayOutputStream output = new ByteArrayOutputStream();
                byte[] buffer = new byte[4096];
                int read;
                while ((read = input.read(buffer)) >= 0) {
                    output.write(buffer, 0, read);
                    if (output.size() > EnrollmentPayload.MAX_BOOTSTRAP_BYTES) return false;
                }
                return enroll(output.toByteArray());
            }
        }, false, callback);
    }

    @Override
    public void enrollText(String bootstrap, Callback<Boolean> callback) {
        background(() -> enroll(bootstrap.getBytes(StandardCharsets.UTF_8)), false, callback);
    }

    private synchronized boolean enroll(byte[] bootstrap) throws IOException, ErrnoException {
        if (bootstrap.length == 0 || bootstrap.length > EnrollmentPayload.MAX_BOOTSTRAP_BYTES) return false;
        File file = new File(context.getFilesDir(), "device-enroll.json");
        boolean enrolled = false;
        try {
            try (FileOutputStream output = new FileOutputStream(file)) {
                Os.fchmod(output.getFD(), 0600);
                output.write(bootstrap);
            }
            enrolled = DeviceAgent.INSTANCE.enroll(file);
            return enrolled;
        } finally {
            // The file holds a one-time credential. Do not leave it after a failure.
            if (!enrolled && file.exists() && !file.delete()) Log.w(TAG, "enrollment file was not removed");
        }
    }

    // Test tools

    @Override
    public DemoSnapshot demo(DemoAction action, long revision) {
        if (action != DemoAction.LEAVE && !resumed) throw new PlatformException("demo-background");
        demoOpened = action != DemoAction.LEAVE;
        long[] data = NativeCore.INSTANCE.demo(action.ordinal(), revision, SystemClock.elapsedRealtime());
        DemoPhase[] phases = DemoPhase.values();
        if (data == null || data[0] < 0 || data[0] >= phases.length) {
            throw new PlatformException("demo-unavailable");
        }
        return new DemoSnapshot(phases[(int) data[0]], data[1], data[2]);
    }

    @Override
    public void startTimer() {
        if (notificationPermissionMissing()) TimerService.Companion.permissionMissing();
        else TimerService.Companion.requestStart(context);
    }

    @Override
    public void stopTimer() {
        TimerService.Companion.requestStop(context);
    }

    @Override
    public TimerSnapshot timerSnapshot() {
        return TimerService.Companion.snapshot();
    }

    // App

    @Override
    public String readTheme() {
        return preferences.getString("theme", "system");
    }

    @Override
    public void saveTheme(String mode) {
        preferences.edit().putString("theme", mode).apply();
    }

    @Override
    public String appVersion() {
        try {
            String version = context.getPackageManager().getPackageInfo(context.getPackageName(), 0).versionName;
            return version == null ? "" : version;
        } catch (PackageManager.NameNotFoundException error) {
            return "";
        }
    }

    @Override
    public String coreVersion() {
        return NativeCore.INSTANCE.version();
    }

    @Override
    public void checkUpdate(String installedVersion, Callback<Updates.Check> callback) {
        background(() -> Updates.check(installedVersion, Updates::fetchFromGitHub),
                Updates.Check.UNAVAILABLE, callback);
    }

    @Override
    public void installUpdate(Updates.Release release, Progress progress, Callback<UpdateInstallResult> callback) {
        background(() -> updater.install(release.tag(), release.assetName(), release.sha256(), release.size(),
                (downloaded, total) -> {
                    main.post(() -> progress.update(downloaded, total));
                    return Unit.INSTANCE;
                }), UpdateInstallResult.INSTALL_FAILED, callback);
    }

    @Override
    public boolean openInstallPermissionSettings() {
        return open(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:" + context.getPackageName())));
    }
}
