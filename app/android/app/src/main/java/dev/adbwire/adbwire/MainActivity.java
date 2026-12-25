package dev.adbwire.adbwire;

import android.Manifest;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.View;
import androidx.activity.EdgeToEdge;
import androidx.activity.OnBackPressedCallback;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.lifecycle.ViewModelProvider;
import com.google.android.material.dialog.MaterialAlertDialogBuilder;
import com.google.android.material.snackbar.Snackbar;
import com.journeyapps.barcodescanner.ScanContract;
import com.journeyapps.barcodescanner.ScanOptions;
import dev.adbwire.adbwire.AppModel.Screen;
import dev.adbwire.adbwire.Models.*;
import dev.adbwire.adbwire.databinding.*;

/** Wires views, dialogs and Android results to AppModel. */
public final class MainActivity extends AppCompatActivity implements AppModel.Listener {
    private AppModel model;
    private ActivityMainBinding ui;
    private ScreenRenderer renderer;
    private OnBackPressedCallback back;
    private AlertDialog approval;
    private String shownApproval;

    private final ActivityResultLauncher<ScanOptions> scanner =
            registerForActivityResult(new ScanContract(), result -> {
                if (result.getContents() != null) model.enrollPayload(result.getContents());
            });
    private final ActivityResultLauncher<String[]> filePicker =
            registerForActivityResult(new ActivityResultContracts.OpenDocument(), uri -> {
                if (uri != null) model.enrollFile(uri);
            });
    private final ActivityResultLauncher<String> notificationPermission =
            registerForActivityResult(new ActivityResultContracts.RequestPermission(), granted -> {});

    @Override
    protected void onCreate(Bundle saved) {
        // Apply the stored theme before AppCompat attaches, so nothing is recreated on launch.
        String theme = getSharedPreferences("appearance", MODE_PRIVATE).getString("theme", "system");
        AppCompatDelegate.setDefaultNightMode(nightMode(theme));
        super.onCreate(saved);
        EdgeToEdge.enable(this);
        model = new ViewModelProvider(this, new AppModel.Factory(this)).get(AppModel.class);
        ui = ActivityMainBinding.inflate(getLayoutInflater());
        setContentView(ui.getRoot());
        ViewCompat.setOnApplyWindowInsetsListener(ui.getRoot(), (view, insets) -> {
            Insets bars = insets.getInsets(
                    WindowInsetsCompat.Type.systemBars() | WindowInsetsCompat.Type.displayCutout());
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom);
            return WindowInsetsCompat.CONSUMED;
        });
        renderer = new ScreenRenderer(ui, model, this::showIdentity);
        back = new OnBackPressedCallback(false) {
            @Override
            public void handleOnBackPressed() {
                model.back();
            }
        };
        getOnBackPressedDispatcher().addCallback(this, back);
        bind(theme);
        changed();
        boolean fromHistory = (getIntent().getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0;
        if (saved == null && !fromHistory) handleLink(getIntent());
    }

    private void bind(String theme) {
        ui.toolbar.setNavigationOnClickListener(view -> model.back());
        ui.navigation.setOnItemSelectedListener(item -> {
            int id = item.getItemId();
            model.show(id == R.id.nav_devices ? Screen.DEVICES
                    : id == R.id.nav_settings ? Screen.SETTINGS : Screen.HOME);
            return true;
        });
        View.OnClickListener network = view -> model.refreshNetwork();
        View.OnClickListener wireless = view -> model.openWirelessSettings();
        View.OnClickListener diagnostics = view -> model.show(Screen.DIAGNOSTICS);

        ui.home.agentButton.setOnClickListener(view -> {
            if (!model.agent.active()) requestNotifications();
            model.toggleAgent();
        });
        ui.home.prompt.openWireless.setOnClickListener(wireless);
        ui.home.networkRow.refresh.setOnClickListener(network);
        ui.home.adbdRow.refresh.setOnClickListener(view -> model.checkAdbd());
        ui.home.diagnosticsRow.getRoot().setOnClickListener(diagnostics);

        ui.devices.stateAction.setOnClickListener(view -> {
            if (model.hostsUnavailable) model.retryHosts();
            else scan();
        });

        ui.settings.theme.check(theme.equals("light") ? R.id.theme_light
                : theme.equals("dark") ? R.id.theme_dark : R.id.theme_system);
        ui.settings.theme.addOnButtonCheckedListener((group, id, checked) -> {
            if (!checked) return;
            String mode = id == R.id.theme_light ? "light" : id == R.id.theme_dark ? "dark" : "system";
            if (mode.equals(model.theme())) return;
            model.saveTheme(mode);
            AppCompatDelegate.setDefaultNightMode(nightMode(mode));
        });
        ui.settings.scanRow.action.setOnClickListener(view -> scan());
        ui.settings.fileRow.action.setOnClickListener(view -> {
            try {
                filePicker.launch(new String[] {"application/json", "text/plain", "application/octet-stream"});
            } catch (android.content.ActivityNotFoundException error) {
                message("No file picker is available.");
            }
        });
        ui.settings.updateRow.action.setOnClickListener(view -> {
            if (model.update != null && model.update.status() == Updates.Status.AVAILABLE) confirmUpdate();
            else model.checkUpdate();
        });
        ui.settings.diagnosticsRow.getRoot().setOnClickListener(diagnostics);
        ui.settings.aboutRow.getRoot().setOnClickListener(view -> showAbout());

        ui.diagnostics.checkDebugging.setOnClickListener(view -> model.discover(false));
        ui.diagnostics.checkPairing.setOnClickListener(view -> model.discover(true));
        ui.diagnostics.prompt.openWireless.setOnClickListener(wireless);
        ui.diagnostics.networkRow.refresh.setOnClickListener(network);
        ui.diagnostics.tcpRow.action.setOnClickListener(view -> confirmTcp());
        ui.diagnostics.timerRow.action.setOnClickListener(view -> {
            if (model.timer == null || model.timer.phase() != TimerPhase.RUNNING) requestNotifications();
            model.toggleTimer();
        });
        ui.diagnostics.practiceRow.getRoot().setOnClickListener(view -> model.show(Screen.PRACTICE));

        ui.practice.demoPrimary.setOnClickListener(view -> model.demo(renderer.primaryDemoAction()));
        ui.practice.demoDeny.setOnClickListener(view -> model.demo(DemoAction.DENY));
        ui.practice.demoRevoke.setOnClickListener(view -> model.demo(DemoAction.REVOKE));
    }

    private static int nightMode(String theme) {
        return switch (theme) {
            case "light" -> AppCompatDelegate.MODE_NIGHT_NO;
            case "dark" -> AppCompatDelegate.MODE_NIGHT_YES;
            default -> AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM;
        };
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleLink(intent);
    }

    private void handleLink(Intent intent) {
        Uri data = intent.getData();
        if (data != null && "adbwire".equals(data.getScheme()) && "enroll".equals(data.getHost())) {
            model.enrollPayload(data.toString());
        }
    }

    @Override
    protected void onStart() {
        super.onStart();
        model.attach(this);
        model.start();
    }

    @Override
    protected void onResume() {
        super.onResume();
        model.resume();
    }

    @Override
    protected void onPause() {
        model.pause();
        super.onPause();
    }

    @Override
    protected void onStop() {
        model.stop();
        model.attach(null);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        if (approval != null) approval.dismiss();
        super.onDestroy();
    }

    // AppModel.Listener

    @Override
    public void changed() {
        back.setEnabled(model.canGoBack());
        renderer.render();
        renderApproval();
    }

    @Override
    public void message(String text) {
        Snackbar bar = Snackbar.make(ui.getRoot(), text, Snackbar.LENGTH_LONG).setTextMaxLines(5);
        if (ui.navigation.getVisibility() == View.VISIBLE) bar.setAnchorView(ui.navigation);
        bar.show();
    }

    // Dialogs

    /** Only an explicit button decides. Losing the request or pausing closes the dialog without approval. */
    private void renderApproval() {
        String pin = model.pendingApproval;
        if (java.util.Objects.equals(pin, shownApproval)) return;
        if (approval != null) approval.dismiss();
        approval = null;
        shownApproval = pin;
        if (pin == null) return;
        DialogApprovalBinding content = DialogApprovalBinding.inflate(getLayoutInflater());
        content.pin.setText(pin);
        approval = new MaterialAlertDialogBuilder(this)
                .setIcon(R.drawable.ic_verified)
                .setTitle(R.string.approval_title)
                .setView(content.getRoot())
                .setCancelable(false)
                .setNegativeButton(R.string.deny, (dialog, which) -> respond(false))
                .setPositiveButton(R.string.approve, (dialog, which) -> respond(true))
                .show();
    }

    private void respond(boolean approve) {
        // The button already closed this dialog. The same host may ask again right away.
        shownApproval = null;
        approval = null;
        model.respondApproval(approve);
    }

    private void showIdentity(PairedHost host) {
        DialogIdentityBinding content = DialogIdentityBinding.inflate(getLayoutInflater());
        content.fingerprint.setText(host.fingerprint());
        content.pin.setText(host.pinHex());
        content.policy.setText(ScreenRenderer.policyLabel(host.policy()) + "\n"
                + ScreenRenderer.approvedAt(host.lastApprovedAt()));
        new MaterialAlertDialogBuilder(this).setTitle("Host identity").setView(content.getRoot())
                .setPositiveButton("Close", null).show();
    }

    private void confirmTcp() {
        AppModel.TcpConsent consent = model.tcpConsent();
        if (consent == null) return;
        new MaterialAlertDialogBuilder(this).setTitle("Test local TCP once?")
                .setMessage("Verify port " + consent.port() + " in Wireless debugging first. Recheck discovery, "
                        + "then connect once to this phone and close immediately. No ADB commands or pairing.")
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Connect once", (dialog, which) -> model.testTcp(consent))
                .show();
    }

    private void confirmUpdate() {
        Updates.Release release = model.update.release();
        String text = "Download " + ScreenRenderer.size(release.size()) + " from GitHub Releases and open the "
                + "Android installer. Android verifies the package signature before installing.";
        if (!release.notes().isEmpty()) text += "\n\nRelease notes\n" + release.notes();
        new MaterialAlertDialogBuilder(this).setTitle("Install " + release.tag() + "?").setMessage(text)
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Download and install", (dialog, which) -> model.installUpdate())
                .show();
    }

    @Override
    public void installPermissionNeeded() {
        new MaterialAlertDialogBuilder(this).setTitle("Allow app installs")
                .setMessage("Android requires permission for adbwire to install updates. Open settings, enable "
                        + "Install unknown apps, then return and tap Update again.")
                .setNegativeButton("Close", null)
                .setPositiveButton("Open settings", (dialog, which) -> model.openInstallPermissionSettings())
                .show();
    }

    private void showAbout() {
        new MaterialAlertDialogBuilder(this).setIcon(R.drawable.ic_mark).setTitle(R.string.app_name)
                .setMessage(model.buildInfo() + "\n\nMIT OR Apache-2.0\n\nIncludes AndroidX, Material Components, "
                        + "Kotlin and ZXing under the Apache License 2.0.")
                .setPositiveButton("Close", null).show();
    }

    // Android requests

    private void requestNotifications() {
        if (Build.VERSION.SDK_INT >= 33 && model.notificationPermissionMissing()) {
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS);
        }
    }

    private void scan() {
        scanner.launch(new ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setPrompt("Scan the adbwire enrollment QR shown by the host command.")
                .setBeepEnabled(false).setOrientationLocked(false));
    }
}
