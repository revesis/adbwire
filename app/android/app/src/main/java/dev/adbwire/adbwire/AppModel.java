package dev.adbwire.adbwire;

import android.content.Context;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import androidx.annotation.NonNull;
import androidx.annotation.VisibleForTesting;
import androidx.lifecycle.ViewModel;
import androidx.lifecycle.ViewModelProvider;
import dev.adbwire.adbwire.Models.*;
import java.util.List;
import java.util.Objects;
import java.util.function.Function;

/**
 * All UI state and decisions. Survives activity recreation, runs on the main thread and
 * holds no views. Results that arrive after a pause or a network change are discarded.
 */
final class AppModel extends ViewModel {
    enum Screen { HOME, DEVICES, SETTINGS, DIAGNOSTICS, PRACTICE }

    interface Listener {
        void changed();
        void message(String text);
        void installPermissionNeeded();
    }

    /** Snapshot of what the user consented to when the TCP dialog opened. */
    record TcpConsent(int port, int foreground, int networkEpoch) {}

    @VisibleForTesting static Function<Context, Backend> backendFactory = AndroidBackend::new;

    static final class Factory implements ViewModelProvider.Factory {
        private final Context context;

        Factory(Context context) {
            this.context = context.getApplicationContext();
        }

        @NonNull
        @Override
        public <T extends ViewModel> T create(@NonNull Class<T> type) {
            return Objects.requireNonNull(type.cast(new AppModel(backendFactory.apply(context))));
        }
    }

    static final String NOT_TESTED = "Not tested";
    private static final String PAUSED = "App paused. Check again.";
    private static final long TICK_MS = 500;

    private final Backend backend;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable ticker = this::tick;
    private Listener listener;
    private String undelivered;
    private long ticks;

    // Navigation
    Screen screen = Screen.HOME;
    private Screen parent = Screen.HOME;

    // Network, discovery and local TCP
    NetworkSnapshot network;
    boolean networkUnavailable;
    boolean busy;
    String result = NOT_TESTED;
    String lastDebug;
    Integer debugPort;
    String tcp = NOT_TESTED;
    WirelessDebuggingState wireless = WirelessDebuggingState.UNKNOWN;
    AdbdStatus adbd;
    private int foreground;
    private int networkEpoch;
    private int adbdRequest;
    private boolean pausedSinceCheck;
    private boolean discoveryMissed;
    private boolean openedWirelessSettings;

    // Agent and hosts
    DeviceAgentPhase agent = DeviceAgentPhase.STOPPED;
    boolean agentBusy;
    boolean enrolling;
    String pendingApproval;
    List<PairedHost> hosts;
    boolean hostsUnavailable;

    // Test tools
    TimerSnapshot timer;
    DemoSnapshot demo;
    boolean demoFailed;

    // Updates
    final String installedVersion;
    Updates.Check update;
    boolean checkingUpdate;
    boolean installing;
    long downloaded;
    long downloadTotal;

    AppModel(Backend backend) {
        this.backend = backend;
        installedVersion = backend.appVersion();
    }

    void attach(Listener next) {
        listener = next;
        if (next != null && undelivered != null) {
            String text = undelivered;
            undelivered = null;
            next.message(text);
        }
    }

    private void changed() {
        if (listener != null) listener.changed();
    }

    private void message(String text) {
        if (listener != null) listener.message(text);
        else undelivered = text;
    }

    // Lifecycle

    void start() {
        backend.start(this::networkChanged);
        main.removeCallbacks(ticker);
        main.postDelayed(ticker, TICK_MS);
    }

    void resume() {
        backend.resume();
        refreshNetwork();
        pendingApproval = backend.pendingApproval();
        refreshAgent();
        refreshHosts();
        refreshWireless(true);
        refreshAdbd();
        if (screen == Screen.DIAGNOSTICS) timer = backend.timerSnapshot();
        if (screen == Screen.PRACTICE) demo(DemoAction.READ);
        changed();
    }

    void pause() {
        // Advance first: cancelled work reports back synchronously and must be ignored.
        foreground++;
        backend.pause();
        busy = false;
        lastDebug = null;
        resetTcp();
        pausedSinceCheck = true;
        pendingApproval = null;
        demo = null;
        if (!result.equals(NOT_TESTED)) result = PAUSED;
        changed();
    }

    void stop() {
        main.removeCallbacks(ticker);
        backend.stop();
    }

    @Override
    protected void onCleared() {
        main.removeCallbacksAndMessages(null);
        backend.close();
    }

    /** The only poll loop. Listeners hear about real changes only. */
    private void tick() {
        main.postDelayed(ticker, TICK_MS);
        ticks++;
        boolean dirty = false;
        String approval = backend.pendingApproval();
        if (!Objects.equals(approval, pendingApproval)) {
            pendingApproval = approval;
            dirty = true;
        }
        dirty |= refreshAgent();
        if (screen == Screen.DIAGNOSTICS) {
            TimerSnapshot next = backend.timerSnapshot();
            dirty |= !next.equals(timer);
            timer = next;
        }
        if (ticks % 2 == 0) {
            if (screen == Screen.DEVICES) dirty |= refreshHosts();
            if (screen == Screen.PRACTICE && demo != null
                    && (demo.phase() == DemoPhase.PENDING || demo.phase() == DemoPhase.ACTIVE)) {
                demo(DemoAction.READ);
            }
        }
        if (dirty) changed();
    }

    // Navigation

    void show(Screen next) {
        if (next == screen) return;
        if (screen == Screen.PRACTICE) leaveDemo();
        if (next == Screen.DIAGNOSTICS && screen != Screen.PRACTICE) parent = screen;
        screen = next;
        if (next == Screen.DEVICES) refreshHosts();
        if (next == Screen.DIAGNOSTICS) timer = backend.timerSnapshot();
        if (next == Screen.PRACTICE) demo(DemoAction.READ);
        changed();
    }

    boolean canGoBack() {
        return screen != Screen.HOME;
    }

    void back() {
        show(switch (screen) {
            case PRACTICE -> Screen.DIAGNOSTICS;
            case DIAGNOSTICS -> parent;
            default -> Screen.HOME;
        });
    }

    // Network

    void refreshNetwork() {
        NetworkSnapshot next;
        try {
            next = backend.networkSnapshot();
        } catch (PlatformException error) {
            next = null;
        }
        networkChanged(next);
    }

    private void networkChanged(NetworkSnapshot next) {
        if (next != null && network != null && next.generation() < network.generation()) return;
        boolean different = next == null || network == null || network.generation() != next.generation();
        if (different) {
            networkEpoch++;
            resetTcp();
            lastDebug = null;
            discoveryMissed = false;
            if (!result.equals(NOT_TESTED)) {
                result = next == null ? "Network unavailable. Check again."
                        : pausedSinceCheck ? PAUSED : "Network changed. Check again.";
            }
        }
        network = next;
        networkUnavailable = next == null;
        if (different) {
            refreshWireless(false);
            refreshAdbd();
        }
        changed();
    }

    String networkLabel() {
        if (network == null) return networkUnavailable ? "Network status unavailable" : "Checking network…";
        String link = switch (network.link()) {
            case OFFLINE -> null;
            case WIFI -> "Wi-Fi";
            case CELLULAR -> "Mobile data";
            case VPN -> "VPN";
            case ETHERNET -> "Ethernet";
            case OTHER -> "Other network";
        };
        if (link == null) return "No default network";
        String ip = network.ipv4() ? (network.ipv6() ? "IPv4 + IPv6" : "IPv4")
                : network.ipv6() ? "IPv6" : "No usable address";
        return link + " · " + ip;
    }

    String networkDetail() {
        if (network == null || network.link() == LinkType.OFFLINE) return "";
        return (network.validated() ? "Android validated" : "Not validated")
                + " · " + (network.metered() ? "Metered" : "Unmetered");
    }

    // Wireless debugging and adbd

    private void refreshWireless(boolean resumed) {
        boolean returned = resumed && openedWirelessSettings;
        WirelessDebuggingState previous = wireless;
        wireless = backend.wirelessDebuggingState();
        if (wireless == WirelessDebuggingState.ENABLED
                && (returned || previous != WirelessDebuggingState.ENABLED)) {
            discoveryMissed = false;
        }
        if (!returned) return;
        openedWirelessSettings = false;
        message(switch (wireless) {
            case ENABLED -> "Wireless debugging is on. Restart the device agent if it is not reconnecting.";
            case DISABLED -> "Wireless debugging is still off.";
            case UNKNOWN -> "Could not confirm Wireless debugging state.";
        });
    }

    void openWirelessSettings() {
        openedWirelessSettings = backend.openWirelessDebuggingSettings();
        if (!openedWirelessSettings) {
            message("Could not open Wireless debugging settings. Open Developer options manually.");
        }
    }

    private void refreshAdbd() {
        int request = ++adbdRequest;
        backend.adbdStatus((status, error) -> {
            if (request != adbdRequest) return;
            adbd = status;
            changed();
        });
    }

    /** Working TCP debugging or a switched-off service already answers the question without discovery. */
    void checkAdbd() {
        if (busy) return;
        int request = ++adbdRequest;
        int epoch = foreground;
        backend.adbdStatus((status, error) -> {
            if (request != adbdRequest) return;
            adbd = status;
            changed();
            if (epoch == foreground && !status.localTcp() && wireless != WirelessDebuggingState.DISABLED) {
                discover(false);
            }
        });
    }

    /** Null when no guidance is needed. */
    String wirelessGuidance() {
        boolean tcpWorks = adbd != null && adbd.localTcp() && adbd.state() == AdbdState.RUNNING;
        if (tcpWorks) return null;
        if (wireless == WirelessDebuggingState.DISABLED) return "Wireless debugging is off";
        return discoveryMissed ? "Wireless debugging is not advertising" : null;
    }

    // Discovery and the one-shot TCP test

    private void resetTcp() {
        debugPort = null;
        tcp = NOT_TESTED;
    }

    void discover(boolean pairing) {
        if (busy) return;
        if (network == null) {
            refreshNetwork();
            if (network == null) return;
        }
        int epoch = foreground;
        int startingNetwork = networkEpoch;
        busy = true;
        resetTcp();
        pausedSinceCheck = false;
        if (!pairing) lastDebug = null;
        result = "Checking service announcements…";
        changed();
        backend.discover(pairing, (report, error) -> {
            if (epoch != foreground) return;
            refreshNetwork();
            busy = false;
            if (networkEpoch == startingNetwork && network != null) {
                if (report == null) discoveryFailed(pairing, error);
                else discoveryFinished(pairing, report);
            }
            changed();
        });
    }

    private void discoveryFailed(boolean pairing, String error) {
        if (!pairing) lastDebug = "Check failed";
        result = switch (error) {
            case "discovery-denied" -> "Android denied local discovery access.";
            case "discovery-timeout" -> "Discovery timed out. Try again.";
            default -> "Discovery failed. Check network access and try again.";
        };
    }

    private void discoveryFinished(boolean pairing, DiscoveryReport report) {
        Integer port = report.seen() == 1 && report.resolved() ? report.localPort() : null;
        String detail;
        if (report.seen() == 0) detail = "No service seen.";
        else if (report.seen() > 1) detail = "Multiple announcements. No service selected.";
        else if (!report.resolved()) detail = "Could not resolve the service.";
        else if (port == null) detail = "No local address match.";
        else detail = "Local address match · port " + port;
        result = (pairing ? "Pairing" : "Debugging") + " advertisements seen: " + report.seen()
                + "\n" + detail + "\nRust core · " + report.coreVersion();
        if (pairing) return;
        lastDebug = detail;
        debugPort = port;
        discoveryMissed = report.seen() == 0;
        if (discoveryMissed) {
            if (adbd == null || !adbd.localTcp()) setAdbd(new AdbdStatus(AdbdState.STOPPED, null, false));
            refreshWireless(false);
        } else if (port != null) {
            setAdbd(new AdbdStatus(AdbdState.RUNNING, port, false));
        }
    }

    private void setAdbd(AdbdStatus status) {
        adbdRequest++; // An older probe must not overwrite this observation.
        adbd = status;
    }

    TcpConsent tcpConsent() {
        return busy || debugPort == null ? null : new TcpConsent(debugPort, foreground, networkEpoch);
    }

    void testTcp(TcpConsent consent) {
        if (!consent.equals(tcpConsent())) return;
        busy = true;
        debugPort = null;
        tcp = "Rechecking local service…";
        changed();
        backend.checkLocalDebugging((response, error) -> {
            if (consent.foreground() != foreground) return;
            refreshNetwork();
            busy = false;
            if (consent.networkEpoch() == networkEpoch) {
                tcp = response == null ? "Result unavailable. Discover again." : switch (response) {
                    case CONNECTED -> "Connected and closed · port " + consent.port();
                    case STALE -> "Candidate expired or changed. Discover again.";
                    case TIMEOUT -> "Connection timed out";
                    case REFUSED -> "Connection rejected";
                    case DENIED -> "Access denied";
                    case FAILED -> "Connection failed";
                };
            }
            changed();
        });
    }

    // Device agent

    private boolean refreshAgent() {
        DeviceAgentPhase next = backend.deviceAgentPhase();
        boolean dirty = next != agent;
        agent = next;
        return dirty;
    }

    boolean notificationPermissionMissing() {
        return backend.notificationPermissionMissing();
    }

    void toggleAgent() {
        if (agentBusy) return;
        boolean stopping = agent.active();
        if (stopping) {
            backend.stopDeviceAgent();
        } else if (!backend.startDeviceAgent()) {
            message(switch (backend.deviceAgentStartHint()) {
                case "config" -> "This phone is not enrolled yet. Scan the enrollment QR in Settings first.";
                case "permission" -> "Allow notifications for adbwire, then tap Start again.";
                case "notifications" -> "Notifications are disabled. Enable them for adbwire, then tap Start again.";
                default -> "Device agent could not be started. Try again.";
            });
            return;
        }
        agentBusy = true;
        changed();
        settleAgent(stopping, 10);
    }

    /** The service starts and stops asynchronously. Block repeated taps until it does, at most briefly. */
    private void settleAgent(boolean stopping, int attempts) {
        refreshAgent();
        if (agent.active() != stopping || attempts == 0) {
            agentBusy = false;
            changed();
            return;
        }
        main.postDelayed(() -> settleAgent(stopping, attempts - 1), 150);
    }

    void respondApproval(boolean approve) {
        if (pendingApproval == null) return;
        boolean ok = approve ? backend.approveHost() : backend.denyHost();
        pendingApproval = backend.pendingApproval();
        message(!ok ? "Host request expired or already handled."
                : approve ? "Host request approved." : "Host request denied.");
        refreshHosts();
        changed();
    }

    boolean refreshHosts() {
        List<PairedHost> next = null;
        boolean unavailable = false;
        try {
            next = backend.pairedHosts();
        } catch (PlatformException error) {
            unavailable = true;
        }
        boolean dirty = unavailable != hostsUnavailable || !Objects.equals(next, hosts);
        hosts = next;
        hostsUnavailable = unavailable;
        return dirty;
    }

    void retryHosts() {
        if (refreshHosts()) changed();
    }

    void setPolicy(PairedHost host, HostPolicy policy) {
        if (policy == host.policy()) return;
        refreshAgent();
        if (policy == HostPolicy.ALLOW_WHILE_RUNNING && !agent.active()) {
            message("Start the device agent to allow this host while it runs.");
            return;
        }
        if (!backend.setHostPolicy(host.pinHex(), policy)) message("Host policy was not updated.");
        refreshHosts();
        changed();
    }

    // Enrollment

    void enrollPayload(String raw) {
        String bootstrap = EnrollmentPayload.decode(raw);
        if (bootstrap == null) {
            message("Enrollment code is invalid.");
            return;
        }
        if (beginEnrollment()) backend.enrollText(bootstrap, this::enrolled);
    }

    void enrollFile(Uri uri) {
        if (beginEnrollment()) backend.enrollFile(uri, this::enrolled);
    }

    private boolean beginEnrollment() {
        if (enrolling) return false;
        enrolling = true;
        changed();
        return true;
    }

    private void enrolled(Boolean ok, String error) {
        enrolling = false;
        if (Boolean.TRUE.equals(ok)) {
            refreshHosts();
            show(Screen.HOME);
            message("Device enrolled. Start the device agent.");
        } else {
            message("Enrollment failed. The code may be expired or the relay unreachable.");
        }
        changed();
    }

    // Test tools

    void toggleTimer() {
        if (timer != null && timer.phase() == TimerPhase.RUNNING) backend.stopTimer();
        else backend.startTimer();
        timer = backend.timerSnapshot();
        changed();
    }

    void demo(DemoAction action) {
        try {
            demo = backend.demo(action, demo == null ? 0 : demo.revision());
            demoFailed = false;
        } catch (PlatformException error) {
            demo = null;
            demoFailed = true;
        }
        changed();
    }

    private void leaveDemo() {
        demo = null;
        try {
            backend.demo(DemoAction.LEAVE, 0);
        } catch (PlatformException ignored) {
            // No application grant exists.
        }
    }

    // App

    String theme() {
        return backend.readTheme();
    }

    void saveTheme(String mode) {
        backend.saveTheme(mode);
    }

    String buildInfo() {
        return "Android " + installedVersion + " · Rust " + backend.coreVersion();
    }

    void checkUpdate() {
        if (checkingUpdate || installing) return;
        checkingUpdate = true;
        changed();
        backend.checkUpdate(installedVersion, (check, error) -> {
            checkingUpdate = false;
            update = check;
            changed();
        });
    }

    void installUpdate() {
        if (installing || update == null || update.status() != Updates.Status.AVAILABLE) return;
        installing = true;
        downloaded = 0;
        downloadTotal = update.release().size();
        changed();
        backend.installUpdate(update.release(), (done, total) -> {
            if (!installing) return;
            downloaded = done;
            downloadTotal = total;
            changed();
        }, (outcome, error) -> {
            installing = false;
            changed();
            if (outcome == UpdateInstallResult.PERMISSION_REQUIRED) {
                if (listener != null) listener.installPermissionNeeded();
                return;
            }
            message(switch (outcome) {
                case STARTED -> "Android installer opened. Confirm the update in the system prompt.";
                case INSUFFICIENT_STORAGE -> "Not enough free storage for the update.";
                case DOWNLOAD_FAILED -> "Update download failed. Check the network and try again.";
                case CHECKSUM_FAILED -> "Update failed SHA-256 verification.";
                case PACKAGE_INVALID -> "Downloaded file is not a valid adbwire update.";
                case VERSION_NOT_NEWER -> "This release does not contain a newer adbwire build.";
                case SIGNATURE_MISMATCH -> "Update signature does not match this installation.";
                case PERMISSION_REQUIRED, INSTALL_FAILED -> "Android installer could not be started.";
            });
        });
    }

    void openInstallPermissionSettings() {
        if (!backend.openInstallPermissionSettings()) {
            message("Could not open install permission settings. Open Android Settings manually.");
        }
    }
}
