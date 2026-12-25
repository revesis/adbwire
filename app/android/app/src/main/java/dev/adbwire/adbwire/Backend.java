package dev.adbwire.adbwire;

import android.net.Uri;
import dev.adbwire.adbwire.Models.*;
import java.util.List;

/**
 * Everything the UI needs from Android and Rust. Call on the main thread; callbacks
 * also arrive there. ADB payloads never cross this boundary.
 */
interface Backend {
    /** Exactly one call. The error is null on success, otherwise a PlatformException code. */
    interface Callback<T> { void done(T value, String error); }

    interface Progress { void update(long downloaded, long total); }

    /** Null means observation failed, not that Android reported an offline link. */
    interface NetworkListener { void changed(NetworkSnapshot snapshot); }

    void start(NetworkListener listener);
    void resume();
    void pause();
    void stop();
    void close();

    NetworkSnapshot networkSnapshot();
    WirelessDebuggingState wirelessDebuggingState();
    boolean openWirelessDebuggingSettings();
    void adbdStatus(Callback<AdbdStatus> callback);
    void discover(boolean pairing, Callback<DiscoveryReport> callback);
    void checkLocalDebugging(Callback<TcpResult> callback);

    boolean notificationPermissionMissing();
    boolean startDeviceAgent();
    String deviceAgentStartHint();
    void stopDeviceAgent();
    DeviceAgentPhase deviceAgentPhase();
    String pendingApproval();
    boolean approveHost();
    boolean denyHost();
    List<PairedHost> pairedHosts();
    boolean setHostPolicy(String pinHex, HostPolicy policy);

    void enrollFile(Uri uri, Callback<Boolean> callback);
    void enrollText(String bootstrap, Callback<Boolean> callback);

    DemoSnapshot demo(DemoAction action, long revision);
    void startTimer();
    void stopTimer();
    TimerSnapshot timerSnapshot();

    String readTheme();
    void saveTheme(String mode);
    String appVersion();
    String coreVersion();
    void checkUpdate(String installedVersion, Callback<Updates.Check> callback);
    void installUpdate(Updates.Release release, Progress progress, Callback<UpdateInstallResult> callback);
    boolean openInstallPermissionSettings();
}
