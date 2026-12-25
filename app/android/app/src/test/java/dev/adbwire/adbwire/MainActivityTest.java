package dev.adbwire.adbwire;

import static org.junit.Assert.*;

import android.content.Intent;
import android.content.DialogInterface;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.net.Uri;
import android.os.Looper;
import android.view.View;
import android.widget.TextView;
import androidx.appcompat.app.AlertDialog;
import com.google.android.material.bottomnavigation.BottomNavigationView;
import dev.adbwire.adbwire.Models.*;
import java.io.File;
import java.io.FileOutputStream;
import java.time.Duration;
import java.util.List;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;

/** Inflates the real layouts. Set ADBWIRE_SCREENSHOTS to a directory to save each screen as PNG. */
@RunWith(RobolectricTestRunner.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(qualifiers = "w411dp-h891dp-xhdpi")
public class MainActivityTest {
    private final FakeBackend backend = new FakeBackend();
    private ActivityController<MainActivity> controller;
    private MainActivity activity;

    @Before
    public void setUp() {
        AppModel.backendFactory = context -> backend;
    }

    @After
    public void tearDown() {
        AppModel.backendFactory = AndroidBackend::new;
        if (controller != null) controller.pause().stop().destroy();
    }

    private void launch(Intent intent) {
        controller = Robolectric.buildActivity(MainActivity.class, intent).setup();
        activity = controller.get();
        idle(0);
    }

    private void launch() {
        launch(new Intent(Intent.ACTION_MAIN));
    }

    private void idle(long millis) {
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(millis));
    }

    private void tab(int id) {
        activity.<BottomNavigationView>findViewById(R.id.navigation).setSelectedItemId(id);
        idle(0);
    }

    private View screen(int id) {
        View view = activity.findViewById(id);
        assertTrue(view.isShown());
        return view;
    }

    private String text(View parent, int id) {
        TextView view = parent.findViewById(id);
        assertTrue("text is hidden", view.isShown());
        return view.getText().toString();
    }

    private AlertDialog dialog() {
        return (AlertDialog) ShadowDialog.getLatestDialog();
    }

    private void screenshot(String name) throws Exception {
        String directory = System.getenv("ADBWIRE_SCREENSHOTS");
        if (directory == null) return;
        idle(1000);
        View view = activity.getWindow().getDecorView();
        if (dialog() != null && dialog().isShowing()) view = dialog().getWindow().getDecorView();
        Bitmap bitmap = Bitmap.createBitmap(view.getWidth(), view.getHeight(), Bitmap.Config.ARGB_8888);
        view.draw(new Canvas(bitmap));
        try (FileOutputStream output = new FileOutputStream(new File(directory, name + ".png"))) {
            bitmap.compress(Bitmap.CompressFormat.PNG, 100, output);
        }
    }

    @Test
    @Config(sdk = {30, 35})
    public void everyScreenOpensAndBackReturnsHome() throws Exception {
        launch();
        screen(R.id.home);
        screenshot("home-stopped");
        tab(R.id.nav_devices);
        screen(R.id.devices);
        screenshot("devices-empty");
        tab(R.id.nav_settings);
        screenshot("settings");
        screen(R.id.settings).findViewById(R.id.diagnosticsRow).performClick();
        View diagnostics = screen(R.id.diagnostics);
        assertFalse(activity.findViewById(R.id.navigation).isShown());
        screenshot("diagnostics");
        diagnostics.findViewById(R.id.practiceRow).performClick();
        View practice = screen(R.id.practice);
        practice.findViewById(R.id.demoPrimary).performClick();
        assertTrue(practice.findViewById(R.id.demoDeny).isShown());
        screenshot("practice");
        activity.getOnBackPressedDispatcher().onBackPressed();
        activity.getOnBackPressedDispatcher().onBackPressed();
        activity.getOnBackPressedDispatcher().onBackPressed();
        screen(R.id.home);
        assertFalse(activity.getOnBackPressedDispatcher().hasEnabledCallbacks());
    }

    @Test
    public void homeShowsAndControlsTheAgent() throws Exception {
        backend.adbd = new AdbdStatus(AdbdState.RUNNING, 5555, true);
        launch();
        View home = screen(R.id.home);
        assertEquals("Relay disconnected", text(home, R.id.agentTitle));
        home.findViewById(R.id.agentButton).performClick();
        assertEquals(1, backend.count("startAgent"));
        backend.agent = DeviceAgentPhase.CONNECTED;
        idle(1000);
        assertEquals("Connected to relay", text(home, R.id.agentTitle));
        assertEquals("Stop agent", text(home, R.id.agentButton));
        assertEquals("ADB daemon · Running", text(home.findViewById(R.id.adbdRow), R.id.title));
        assertTrue(text(home.findViewById(R.id.adbdRow), R.id.subtitle).endsWith("port 5555"));
        screenshot("home-connected");
    }

    @Test
    @Config(qualifiers = "+night")
    public void wirelessPromptOpensSettings() throws Exception {
        backend.wireless = WirelessDebuggingState.DISABLED;
        backend.adbd = new AdbdStatus(AdbdState.STOPPED, null, false);
        launch();
        View prompt = screen(R.id.home).findViewById(R.id.prompt);
        assertTrue(prompt.isShown());
        screenshot("home-prompt-dark");
        prompt.findViewById(R.id.openWireless).performClick();
        assertEquals(1, backend.count("wirelessSettings"));
    }

    @Test
    public void approvalShowsTheWholeKeyAndNeedsAButton() throws Exception {
        backend.approval = FakeBackend.PIN;
        launch();
        AlertDialog dialog = dialog();
        assertTrue(dialog.isShowing());
        assertEquals(FakeBackend.PIN, ((TextView) dialog.findViewById(R.id.pin)).getText().toString());
        assertFalse(Shadows.shadowOf(dialog).isCancelable());
        screenshot("approval");
        assertEquals(0, backend.count("approve"));
        dialog.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        idle(0);
        assertEquals(1, backend.count("approve"));
        assertFalse(dialog.isShowing());

        backend.approval = FakeBackend.PIN; // A repeated request from the same host needs its own answer.
        idle(1000);
        assertNotSame(dialog, dialog());
        assertTrue(dialog().isShowing());
        dialog().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
        idle(0);
        assertEquals(1, backend.count("deny"));
    }

    @Test
    public void approvalClosesWhenTheRequestExpires() {
        backend.approval = FakeBackend.PIN;
        launch();
        AlertDialog dialog = dialog();
        backend.approval = null;
        idle(1000);
        assertFalse(dialog.isShowing());
        assertEquals(0, backend.count("approve") + backend.count("deny"));
    }

    @Test
    public void devicesShowTheHostAndItsFullIdentity() throws Exception {
        backend.hosts = List.of(FakeBackend.HOST);
        launch();
        tab(R.id.nav_devices);
        View devices = screen(R.id.devices);
        View row = ((android.view.ViewGroup) devices.findViewById(R.id.hosts)).getChildAt(0);
        assertTrue(text(row, R.id.subtitle).startsWith("Ask every time\nNo session approved yet"));
        assertFalse(devices.findViewById(R.id.stateAction).isShown());
        screenshot("devices-host");
        ((android.view.ViewGroup) row).getChildAt(0).performClick();
        assertEquals(FakeBackend.PIN, ((TextView) dialog().findViewById(R.id.pin)).getText().toString());
        assertEquals(FakeBackend.HOST.fingerprint(),
                ((TextView) dialog().findViewById(R.id.fingerprint)).getText().toString());
        screenshot("identity");
    }

    @Test
    public void tcpTestAsksFirst() {
        launch();
        screen(R.id.home).findViewById(R.id.diagnosticsRow).performClick();
        View diagnostics = screen(R.id.diagnostics);
        View test = diagnostics.findViewById(R.id.tcpRow).findViewById(R.id.action);
        assertFalse(test.isShown());
        diagnostics.findViewById(R.id.checkDebugging).performClick();
        backend.discovery.done(FakeBackend.match(37123), null);
        assertTrue(test.isShown());
        test.performClick();
        assertEquals(0, backend.count("tcp"));
        dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        idle(0);
        assertEquals(1, backend.count("tcp"));
    }

    @Test
    public void updateNeedsConfirmation() throws Exception {
        launch();
        tab(R.id.nav_settings);
        View row = screen(R.id.settings).findViewById(R.id.updateRow);
        row.findViewById(R.id.action).performClick();
        backend.check.done(new Updates.Check(Updates.Status.AVAILABLE, new Updates.Release(
                "v0.0.2-dev", "adbwire-android-arm64.apk", 20 * 1024 * 1024, "a", "Highlights")), null);
        assertEquals("Installed 0.0.1\nv0.0.2-dev available · 20.0 MB", text(row, R.id.subtitle));
        row.findViewById(R.id.action).performClick();
        assertNull(backend.install);
        dialog().getButton(DialogInterface.BUTTON_POSITIVE).performClick();
        idle(0);
        backend.progress.update(5 * 1024 * 1024, 20 * 1024 * 1024);
        assertTrue(text(row, R.id.subtitle).contains("Downloading 25%"));
        screenshot("settings-download");
    }

    @Test
    public void enrollmentLinkIsHandledOnce() {
        launch(new Intent(Intent.ACTION_VIEW, Uri.parse(EnrollmentPayloadTest.payload("{\"token\":\"x\"}"))));
        assertEquals(1, backend.count("enrollText:{\"token\":\"x\"}"));
        backend.enrollment.done(true, null);
        controller.recreate();
        idle(0);
        assertEquals(1, backend.count("enrollText:{\"token\":\"x\"}"));
    }

    @Test
    public void themeIsSavedAndStateSurvivesRecreation() {
        launch();
        tab(R.id.nav_settings);
        screen(R.id.settings).findViewById(R.id.theme_dark).performClick();
        assertEquals("dark", backend.theme);
        controller.recreate();
        activity = controller.get();
        idle(0);
        screen(R.id.settings);
    }
}
