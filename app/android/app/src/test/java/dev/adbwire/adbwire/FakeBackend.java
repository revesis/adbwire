package dev.adbwire.adbwire;

import android.net.Uri;
import dev.adbwire.adbwire.Models.*;
import java.util.ArrayList;
import java.util.List;

/** Records calls. Asynchronous results wait until the test delivers them. */
final class FakeBackend implements Backend {
    static final String PIN = "ab".repeat(44);
    static final PairedHost HOST = new PairedHost(PIN, "sha256:" + "cd".repeat(32), HostPolicy.ASK, 0);

    final List<String> calls = new ArrayList<>();
    NetworkListener listener;
    NetworkSnapshot network = wifi(1);
    WirelessDebuggingState wireless = WirelessDebuggingState.ENABLED;
    AdbdStatus adbd = new AdbdStatus(AdbdState.UNKNOWN, null, false);
    Callback<DiscoveryReport> discovery;
    Callback<TcpResult> tcp;
    Callback<Boolean> enrollment;
    Callback<Updates.Check> check;
    Callback<UpdateInstallResult> install;
    Progress progress;
    DeviceAgentPhase agent = DeviceAgentPhase.STOPPED;
    boolean startAccepted = true;
    String startHint = "";
    String approval;
    List<PairedHost> hosts = List.of();
    boolean settingsOpen = true;
    DemoSnapshot demo = new DemoSnapshot(DemoPhase.IDLE, 1, 0);
    TimerSnapshot timer = new TimerSnapshot(TimerPhase.STOPPED, TimerReason.NONE, 0);
    String theme = "system";

    static NetworkSnapshot wifi(long generation) {
        return new NetworkSnapshot(LinkType.WIFI, true, false, true, false, generation);
    }

    static DiscoveryReport match(int port) {
        return new DiscoveryReport("test", 1, true, port);
    }

    long count(String call) {
        return calls.stream().filter(call::equals).count();
    }

    @Override public void start(NetworkListener next) { listener = next; }
    @Override public void resume() { calls.add("resume"); }

    @Override
    public void pause() {
        calls.add("pause");
        if (discovery != null) {
            Callback<DiscoveryReport> pending = discovery;
            discovery = null;
            pending.done(null, "discovery-unavailable"); // The real probe is cancelled synchronously.
        }
    }

    @Override public void stop() { listener = null; }
    @Override public void close() { calls.add("close"); }

    @Override
    public NetworkSnapshot networkSnapshot() {
        if (network == null) throw new PlatformException("network-unavailable");
        return network;
    }

    @Override public WirelessDebuggingState wirelessDebuggingState() { return wireless; }

    @Override
    public boolean openWirelessDebuggingSettings() {
        calls.add("wirelessSettings");
        return settingsOpen;
    }

    @Override public void adbdStatus(Callback<AdbdStatus> callback) { callback.done(adbd, null); }

    @Override
    public void discover(boolean pairing, Callback<DiscoveryReport> callback) {
        calls.add(pairing ? "discoverPairing" : "discoverDebugging");
        discovery = callback;
    }

    @Override
    public void checkLocalDebugging(Callback<TcpResult> callback) {
        calls.add("tcp");
        tcp = callback;
    }

    @Override public boolean notificationPermissionMissing() { return false; }

    @Override
    public boolean startDeviceAgent() {
        calls.add("startAgent");
        return startAccepted;
    }

    @Override public String deviceAgentStartHint() { return startHint; }
    @Override public void stopDeviceAgent() { calls.add("stopAgent"); }
    @Override public DeviceAgentPhase deviceAgentPhase() { return agent; }
    @Override public String pendingApproval() { return approval; }

    @Override
    public boolean approveHost() {
        calls.add("approve");
        boolean ok = approval != null;
        approval = null;
        return ok;
    }

    @Override
    public boolean denyHost() {
        calls.add("deny");
        boolean ok = approval != null;
        approval = null;
        return ok;
    }

    @Override
    public List<PairedHost> pairedHosts() {
        if (hosts == null) throw new PlatformException("hosts-unavailable");
        return hosts;
    }

    @Override
    public boolean setHostPolicy(String pinHex, HostPolicy policy) {
        calls.add("policy:" + policy);
        PairedHost old = hosts.get(0);
        hosts = List.of(new PairedHost(old.pinHex(), old.fingerprint(), policy, old.lastApprovedAt()));
        return true;
    }

    @Override
    public void enrollFile(Uri uri, Callback<Boolean> callback) {
        calls.add("enrollFile");
        enrollment = callback;
    }

    @Override
    public void enrollText(String bootstrap, Callback<Boolean> callback) {
        calls.add("enrollText:" + bootstrap);
        enrollment = callback;
    }

    @Override
    public DemoSnapshot demo(DemoAction action, long revision) {
        calls.add("demo:" + action);
        if (demo == null) throw new PlatformException("demo-unavailable");
        demo = switch (action) {
            case REQUEST -> new DemoSnapshot(DemoPhase.PENDING, 2, 30);
            case APPROVE -> new DemoSnapshot(DemoPhase.ACTIVE, 3, 60);
            case DENY -> new DemoSnapshot(DemoPhase.DENIED, 3, 0);
            case DISCONNECT -> new DemoSnapshot(DemoPhase.DISCONNECTED, 4, 0);
            case REVOKE -> new DemoSnapshot(DemoPhase.REVOKED, 5, 0);
            case RESET -> new DemoSnapshot(DemoPhase.IDLE, 6, 0);
            case LEAVE -> new DemoSnapshot(DemoPhase.CANCELLED, 7, 0);
            case READ -> demo;
        };
        return demo;
    }

    @Override public void startTimer() { timer = new TimerSnapshot(TimerPhase.RUNNING, TimerReason.NONE, 0); }
    @Override public void stopTimer() { timer = new TimerSnapshot(TimerPhase.STOPPED, TimerReason.APP_STOP, 0); }
    @Override public TimerSnapshot timerSnapshot() { return timer; }
    @Override public String readTheme() { return theme; }
    @Override public void saveTheme(String mode) { theme = mode; }
    @Override public String appVersion() { return "0.0.1"; }
    @Override public String coreVersion() { return "test"; }

    @Override
    public void checkUpdate(String installedVersion, Callback<Updates.Check> callback) {
        calls.add("check:" + installedVersion);
        check = callback;
    }

    @Override
    public void installUpdate(Updates.Release release, Progress next, Callback<UpdateInstallResult> callback) {
        calls.add("install:" + release.tag());
        progress = next;
        install = callback;
    }

    @Override
    public boolean openInstallPermissionSettings() {
        calls.add("installSettings");
        return settingsOpen;
    }
}
