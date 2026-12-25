package dev.adbwire.adbwire;

import static org.junit.Assert.*;

import android.os.Looper;
import dev.adbwire.adbwire.AppModel.Screen;
import dev.adbwire.adbwire.Models.*;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;

@RunWith(RobolectricTestRunner.class)
public class AppModelTest {
    private final FakeBackend backend = new FakeBackend();
    private final List<String> messages = new ArrayList<>();
    private AppModel model;
    private int permissionPrompts;

    @Before
    public void open() {
        model = new AppModel(backend);
        model.attach(new AppModel.Listener() {
            @Override public void changed() {}
            @Override public void message(String text) { messages.add(text); }
            @Override public void installPermissionNeeded() { permissionPrompts++; }
        });
        model.start();
        model.resume();
    }

    private void idle(long millis) {
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(millis));
    }

    private void switchNetwork(NetworkSnapshot next) {
        backend.network = next;
        backend.listener.changed(next);
    }

    private void discover(DiscoveryReport report) {
        model.discover(false);
        backend.discovery.done(report, null);
    }

    private String lastMessage() {
        return messages.isEmpty() ? "" : messages.get(messages.size() - 1);
    }

    // Discovery and TCP

    @Test
    public void discoveryOnlyRunsOnRequestAndNeverClaimsReachability() {
        idle(5000);
        assertEquals(0, backend.count("discoverDebugging"));
        discover(FakeBackend.match(37123));
        assertTrue(model.result.contains("Local address match · port 37123"));
        assertEquals(AppModel.NOT_TESTED, model.tcp);
        assertEquals(new AdbdStatus(AdbdState.RUNNING, 37123, false), model.adbd);
    }

    @Test
    public void inconclusiveReportsNeverOfferAPort() {
        for (DiscoveryReport report : List.of(
                new DiscoveryReport("test", 0, false, null),
                new DiscoveryReport("test", 1, false, 37123),
                new DiscoveryReport("test", 1, true, null),
                new DiscoveryReport("test", 2, true, 37123))) {
            discover(report);
            assertNull(report.toString(), model.debugPort);
            assertFalse(report.toString(), model.result.contains("37123"));
        }
    }

    @Test
    public void pairingDiscoveryNeverEnablesTcp() {
        model.discover(true);
        backend.discovery.done(FakeBackend.match(37123), null);
        assertNull(model.debugPort);
        assertNull(model.lastDebug);
    }

    @Test
    public void discoveryErrorsAreSpecificAndRecoverable() {
        String[][] cases = {
                {"discovery-denied", "Android denied local discovery access."},
                {"discovery-timeout", "Discovery timed out. Try again."},
                {"secret detail", "Discovery failed. Check network access and try again."}};
        for (String[] item : cases) {
            model.discover(false);
            assertTrue(model.busy);
            backend.discovery.done(null, item[0]);
            assertEquals(item[1], model.result);
            assertFalse(model.busy);
        }
    }

    @Test
    public void tcpConsentIsSingleUseAndConsumesTheCandidate() {
        discover(FakeBackend.match(37123));
        AppModel.TcpConsent consent = model.tcpConsent();
        assertEquals(0, backend.count("tcp"));
        model.testTcp(consent);
        model.testTcp(consent);
        assertEquals(1, backend.count("tcp"));
        backend.tcp.done(TcpResult.CONNECTED, null);
        assertEquals("Connected and closed · port 37123", model.tcp);
        assertNull(model.tcpConsent());
        model.testTcp(consent);
        assertEquals(1, backend.count("tcp"));
    }

    @Test
    public void networkLossDuringConsentPreventsTheAttempt() {
        discover(FakeBackend.match(37123));
        AppModel.TcpConsent consent = model.tcpConsent();
        switchNetwork(null);
        model.testTcp(consent);
        assertEquals(0, backend.count("tcp"));
        assertEquals("Network unavailable. Check again.", model.result);
    }

    @Test
    public void consentDoesNotCarryOverToANewCandidate() {
        discover(FakeBackend.match(37123));
        AppModel.TcpConsent consent = model.tcpConsent();
        switchNetwork(FakeBackend.wifi(2));
        discover(FakeBackend.match(37123));
        model.testTcp(consent);
        assertEquals(0, backend.count("tcp"));
    }

    @Test
    public void staleTcpResultIsNeverRetried() {
        discover(FakeBackend.match(37123));
        model.testTcp(model.tcpConsent());
        backend.tcp.done(TcpResult.STALE, null);
        idle(5000);
        assertEquals("Candidate expired or changed. Discover again.", model.tcp);
        assertEquals(1, backend.count("tcp"));
    }

    @Test
    public void networkSwitchRejectsResultsInFlight() {
        model.discover(false);
        switchNetwork(FakeBackend.wifi(2));
        backend.discovery.done(FakeBackend.match(37123), null);
        assertNull(model.debugPort);
        assertEquals("Network changed. Check again.", model.result);

        discover(FakeBackend.match(37123));
        model.testTcp(model.tcpConsent());
        switchNetwork(FakeBackend.wifi(3));
        backend.tcp.done(TcpResult.CONNECTED, null);
        assertEquals(AppModel.NOT_TESTED, model.tcp);
        assertFalse(model.busy);
    }

    @Test
    public void olderNetworkGenerationIsIgnored() {
        switchNetwork(FakeBackend.wifi(5));
        backend.listener.changed(new NetworkSnapshot(LinkType.CELLULAR, true, false, true, true, 4));
        assertEquals("Wi-Fi · IPv4", model.networkLabel());
    }

    @Test
    public void pauseDiscardsWorkEvenOnTheSameNetwork() {
        model.discover(false);
        Backend.Callback<DiscoveryReport> late = backend.discovery;
        model.pause();
        assertEquals("App paused. Check again.", model.result);
        model.resume();
        late.done(FakeBackend.match(37123), null);
        assertNull(model.debugPort);
        assertEquals("App paused. Check again.", model.result);
        assertFalse(model.busy);
    }

    // Guidance

    @Test
    public void wirelessGuidanceFollowsStateAndDiscovery() {
        assertNull(model.wirelessGuidance());
        discover(new DiscoveryReport("test", 0, false, null));
        assertEquals("Wireless debugging is not advertising", model.wirelessGuidance());
        backend.wireless = WirelessDebuggingState.DISABLED;
        model.pause();
        model.resume();
        assertEquals("Wireless debugging is off", model.wirelessGuidance());
    }

    @Test
    public void workingTcpSuppressesGuidance() {
        backend.wireless = WirelessDebuggingState.DISABLED;
        backend.adbd = new AdbdStatus(AdbdState.RUNNING, 5555, true);
        model.resume();
        assertNull(model.wirelessGuidance());
        discover(new DiscoveryReport("test", 0, false, null));
        assertNull(model.wirelessGuidance());
        assertEquals(AdbdState.RUNNING, model.adbd.state());
        backend.adbd = new AdbdStatus(AdbdState.STOPPED, 5555, true);
        model.resume();
        assertEquals("Wireless debugging is off", model.wirelessGuidance());
    }

    @Test
    public void wirelessSettingsReportTheResultOnReturn() {
        backend.wireless = WirelessDebuggingState.DISABLED;
        model.openWirelessSettings();
        model.pause();
        backend.wireless = WirelessDebuggingState.ENABLED;
        model.resume();
        assertTrue(lastMessage().startsWith("Wireless debugging is on."));
        backend.settingsOpen = false;
        model.openWirelessSettings();
        assertTrue(lastMessage().contains("Open Developer options manually"));
    }

    @Test
    public void adbdCheckOnlyDiscoversWhenTheAnswerIsOpen() {
        backend.adbd = new AdbdStatus(AdbdState.RUNNING, 5555, true);
        model.checkAdbd();
        assertEquals(0, backend.count("discoverDebugging"));
        backend.adbd = new AdbdStatus(AdbdState.UNKNOWN, null, false);
        model.checkAdbd();
        assertEquals(1, backend.count("discoverDebugging"));
    }

    // Agent, approval and hosts

    @Test
    public void agentStateFollowsTheRuntime() {
        model.toggleAgent();
        assertTrue(model.agentBusy);
        model.toggleAgent();
        assertEquals(1, backend.count("startAgent"));
        backend.agent = DeviceAgentPhase.CONNECTED;
        idle(600);
        assertEquals(DeviceAgentPhase.CONNECTED, model.agent);
        assertFalse(model.agentBusy);
        backend.agent = DeviceAgentPhase.RECONNECTING;
        idle(600);
        assertEquals(DeviceAgentPhase.RECONNECTING, model.agent);
        model.toggleAgent();
        assertEquals(1, backend.count("stopAgent"));
        idle(3000); // Never settles. The button must become usable again.
        assertFalse(model.agentBusy);
    }

    @Test
    public void rejectedAgentStartExplainsWhy() {
        backend.startAccepted = false;
        for (String[] item : new String[][] {{"config", "not enrolled"}, {"permission", "Allow notifications"},
                {"notifications", "Notifications are disabled"}, {"", "could not be started"}}) {
            backend.startHint = item[0];
            model.toggleAgent();
            assertTrue(lastMessage(), lastMessage().contains(item[1]));
            assertFalse(model.agentBusy);
        }
    }

    @Test
    public void approvalAppearsAndEachAnswerIsSentOnce() {
        backend.approval = FakeBackend.PIN;
        idle(600);
        assertEquals(FakeBackend.PIN, model.pendingApproval);
        model.respondApproval(true);
        model.respondApproval(true);
        assertEquals(1, backend.count("approve"));
        assertEquals("Host request approved.", lastMessage());

        backend.approval = FakeBackend.PIN; // The same host asks again.
        idle(600);
        model.respondApproval(false);
        assertEquals(1, backend.count("deny"));
        assertNull(model.pendingApproval);
    }

    @Test
    public void expiredApprovalIsReportedAndPauseHidesIt() {
        backend.approval = FakeBackend.PIN;
        idle(600);
        backend.approval = null;
        model.respondApproval(true);
        assertEquals("Host request expired or already handled.", lastMessage());
        backend.approval = FakeBackend.PIN;
        idle(600);
        model.pause();
        assertNull(model.pendingApproval);
        assertEquals(0, backend.count("deny"));
    }

    @Test
    public void allowWhileRunningRequiresTheAgent() {
        backend.hosts = List.of(FakeBackend.HOST);
        model.show(Screen.DEVICES);
        model.setPolicy(FakeBackend.HOST, HostPolicy.ALLOW_WHILE_RUNNING);
        assertEquals(0, backend.count("policy:ALLOW_WHILE_RUNNING"));
        assertTrue(lastMessage().startsWith("Start the device agent"));
        backend.agent = DeviceAgentPhase.CONNECTED;
        model.setPolicy(FakeBackend.HOST, HostPolicy.ALLOW_WHILE_RUNNING);
        assertEquals(HostPolicy.ALLOW_WHILE_RUNNING, model.hosts.get(0).policy());
    }

    @Test
    public void hostTrustFailureIsExplicitAndRecovers() {
        backend.hosts = null;
        model.show(Screen.DEVICES);
        assertTrue(model.hostsUnavailable);
        assertNull(model.hosts);
        backend.hosts = List.of(FakeBackend.HOST);
        model.retryHosts();
        assertFalse(model.hostsUnavailable);
        assertEquals(1, model.hosts.size());
    }

    // Enrollment

    @Test
    public void enrollmentAcceptsOnlyValidPayloadsOneAtATime() {
        model.enrollPayload("https://example.invalid/");
        assertEquals("Enrollment code is invalid.", lastMessage());
        String payload = EnrollmentPayloadTest.payload("{\"token\":\"x\"}");
        model.enrollPayload(payload);
        model.enrollPayload(payload);
        assertEquals(1, backend.count("enrollText:{\"token\":\"x\"}"));
        backend.enrollment.done(false, null);
        assertTrue(lastMessage().startsWith("Enrollment failed."));
        model.show(Screen.SETTINGS);
        model.enrollPayload(payload);
        backend.enrollment.done(true, null);
        assertEquals("Device enrolled. Start the device agent.", lastMessage());
        assertEquals(Screen.HOME, model.screen);
    }

    @Test
    public void messagesWaitForTheScreen() {
        model.enrollPayload(EnrollmentPayloadTest.payload("{}"));
        model.attach(null);
        backend.enrollment.done(true, null);
        List<String> late = new ArrayList<>();
        model.attach(new AppModel.Listener() {
            @Override public void changed() {}
            @Override public void message(String text) { late.add(text); }
            @Override public void installPermissionNeeded() {}
        });
        assertEquals(List.of("Device enrolled. Start the device agent."), late);
    }

    // Test tools

    @Test
    public void practiceIsExplicitAndLeavingCancelsIt() {
        model.show(Screen.DIAGNOSTICS);
        model.show(Screen.PRACTICE);
        assertEquals(DemoPhase.IDLE, model.demo.phase());
        model.demo(DemoAction.REQUEST);
        idle(5000);
        assertEquals(0, backend.count("demo:APPROVE"));
        model.demo(DemoAction.APPROVE);
        backend.demo = new DemoSnapshot(DemoPhase.EXPIRED, 9, 0);
        idle(1100);
        assertEquals(DemoPhase.EXPIRED, model.demo.phase());
        model.back();
        assertEquals(1, backend.count("demo:LEAVE"));
        assertEquals(Screen.DIAGNOSTICS, model.screen);
    }

    @Test
    public void practiceFailureClearsControlsAndRetryOnlyReads() {
        model.show(Screen.PRACTICE);
        model.demo(DemoAction.REQUEST);
        backend.demo = null;
        idle(1100);
        assertNull(model.demo);
        assertTrue(model.demoFailed);
        backend.demo = new DemoSnapshot(DemoPhase.IDLE, 1, 0);
        model.demo(DemoAction.READ);
        assertFalse(model.demoFailed);
    }

    @Test
    public void timerFollowsTheServiceAndIsNotRestarted() {
        model.show(Screen.DIAGNOSTICS);
        model.toggleTimer();
        backend.timer = new TimerSnapshot(TimerPhase.STOPPED, TimerReason.TIMEOUT, 90);
        idle(600);
        assertEquals(TimerReason.TIMEOUT, model.timer.reason());
        model.pause();
        model.resume();
        assertEquals(TimerPhase.STOPPED, model.timer.phase());
    }

    // Navigation

    @Test
    public void backReturnsToWhereDiagnosticsWasOpened() {
        model.show(Screen.SETTINGS);
        model.show(Screen.DIAGNOSTICS);
        model.show(Screen.PRACTICE);
        model.back();
        model.back();
        assertEquals(Screen.SETTINGS, model.screen);
        model.back();
        assertFalse(model.canGoBack());
    }

    // Updates

    @Test
    public void updateInstallsOnlyWhenOfferedAndReportsProgress() {
        model.installUpdate();
        model.checkUpdate();
        model.checkUpdate();
        assertEquals(1, backend.count("check:0.0.1"));
        Updates.Release release = new Updates.Release("v0.0.2-dev", "adbwire-android-arm64.apk", 1000, "a", "");
        backend.check.done(new Updates.Check(Updates.Status.AVAILABLE, release), null);
        assertNull(backend.install);
        model.installUpdate();
        model.installUpdate();
        assertEquals(1, backend.count("install:v0.0.2-dev"));
        backend.progress.update(500, 1000);
        assertEquals(500, model.downloaded);
        backend.install.done(UpdateInstallResult.CHECKSUM_FAILED, null);
        assertFalse(model.installing);
        assertEquals("Update failed SHA-256 verification.", lastMessage());
        model.installUpdate();
        backend.install.done(UpdateInstallResult.PERMISSION_REQUIRED, null);
        assertEquals(1, permissionPrompts);
        model.installUpdate();
        backend.install.done(UpdateInstallResult.VERSION_NOT_NEWER, null);
        assertTrue(lastMessage().contains("does not contain a newer"));
    }
}
