package dev.adbwire.adbwire;

import android.content.res.ColorStateList;
import android.view.LayoutInflater;
import android.view.Menu;
import android.view.View;
import android.widget.ImageView;
import android.widget.PopupMenu;
import android.widget.TextView;
import androidx.annotation.AttrRes;
import androidx.annotation.DrawableRes;
import androidx.annotation.StringRes;
import com.google.android.material.button.MaterialButton;
import com.google.android.material.color.MaterialColors;
import dev.adbwire.adbwire.AppModel.Screen;
import dev.adbwire.adbwire.Models.*;
import dev.adbwire.adbwire.databinding.*;
import java.text.DateFormat;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.function.Consumer;

/** Projects AppModel onto the views. It makes no decisions and keeps no state of its own. */
final class ScreenRenderer {
    private final ActivityMainBinding ui;
    private final AppModel model;
    private final Consumer<PairedHost> showIdentity;
    private List<PairedHost> renderedHosts;

    ScreenRenderer(ActivityMainBinding ui, AppModel model, Consumer<PairedHost> showIdentity) {
        this.ui = ui;
        this.model = model;
        this.showIdentity = showIdentity;
        row(ui.home.networkRow, R.drawable.ic_wifi, R.string.app_name, 0);
        row(ui.home.adbdRow, R.drawable.ic_help, R.string.app_name, 0);
        link(ui.home.diagnosticsRow, R.drawable.ic_tune, R.string.diagnostics, R.string.diagnostics_detail);
        row(ui.devices.state, R.drawable.ic_devices, R.string.paired_hosts, 0);
        row(ui.settings.scanRow, R.drawable.ic_qr, R.string.scan_qr, R.string.scan_qr_detail);
        row(ui.settings.fileRow, R.drawable.ic_file, R.string.enrollment_file, R.string.enrollment_file_detail);
        row(ui.settings.updateRow, R.drawable.ic_update, R.string.updates, 0);
        link(ui.settings.diagnosticsRow, R.drawable.ic_tune, R.string.diagnostics, R.string.diagnostics_detail);
        link(ui.settings.aboutRow, R.drawable.ic_info, R.string.about, 0);
        row(ui.diagnostics.networkRow, R.drawable.ic_wifi, R.string.app_name, 0);
        row(ui.diagnostics.tcpRow, R.drawable.ic_computer, R.string.test_tcp, R.string.tcp_help);
        row(ui.diagnostics.timerRow, R.drawable.ic_refresh, R.string.runtime, 0);
        link(ui.diagnostics.practiceRow, R.drawable.ic_verified, R.string.practice, R.string.practice_detail);
        action(ui.settings.scanRow, R.string.scan);
        action(ui.settings.fileRow, R.string.choose);
        action(ui.diagnostics.tcpRow, R.string.test_tcp);
        for (RowBinding row : new RowBinding[] {ui.home.networkRow, ui.home.adbdRow, ui.diagnostics.networkRow}) {
            row.refresh.setVisibility(View.VISIBLE);
        }
    }

    private static void row(RowBinding row, @DrawableRes int icon, @StringRes int title, @StringRes int subtitle) {
        row.icon.setImageResource(icon);
        row.title.setText(title);
        text(row.subtitle, subtitle == 0 ? "" : row.getRoot().getContext().getString(subtitle));
    }

    private static void link(RowBinding row, @DrawableRes int icon, @StringRes int title, @StringRes int subtitle) {
        row(row, icon, title, subtitle);
        row.chevron.setVisibility(View.VISIBLE);
        row.getRoot().setBackgroundResource(selectable(row.getRoot()));
    }

    private static int selectable(View view) {
        android.util.TypedValue value = new android.util.TypedValue();
        view.getContext().getTheme().resolveAttribute(android.R.attr.selectableItemBackground, value, true);
        return value.resourceId;
    }

    private static void action(RowBinding row, @StringRes int label) {
        row.action.setText(label);
        row.action.setVisibility(View.VISIBLE);
    }

    /** Avoids repeated accessibility announcements for unchanged text. Empty text hides the view. */
    private static void text(TextView view, CharSequence value) {
        if (!value.toString().contentEquals(view.getText())) view.setText(value);
        view.setVisibility(value.length() == 0 ? View.GONE : View.VISIBLE);
    }

    private static void show(View view, boolean visible) {
        view.setVisibility(visible ? View.VISIBLE : View.GONE);
    }

    private static void tint(ImageView view, @AttrRes int color) {
        view.setImageTintList(ColorStateList.valueOf(MaterialColors.getColor(view, color)));
    }

    void render() {
        show(ui.home.getRoot(), model.screen == Screen.HOME);
        show(ui.devices.getRoot(), model.screen == Screen.DEVICES);
        show(ui.settings.getRoot(), model.screen == Screen.SETTINGS);
        show(ui.diagnostics.getRoot(), model.screen == Screen.DIAGNOSTICS);
        show(ui.practice.getRoot(), model.screen == Screen.PRACTICE);
        toolbar();
        switch (model.screen) {
            case HOME -> home();
            case DEVICES -> devices();
            case SETTINGS -> settings();
            case DIAGNOSTICS -> diagnostics();
            case PRACTICE -> practice();
        }
    }

    private void toolbar() {
        boolean nested = model.screen == Screen.DIAGNOSTICS || model.screen == Screen.PRACTICE;
        ui.toolbar.setTitle(switch (model.screen) {
            case HOME -> R.string.app_name;
            case DEVICES -> R.string.devices;
            case SETTINGS -> R.string.settings;
            case DIAGNOSTICS -> R.string.diagnostics;
            case PRACTICE -> R.string.practice;
        });
        if (nested) ui.toolbar.setNavigationIcon(R.drawable.ic_back);
        else ui.toolbar.setNavigationIcon(null);
        if (model.screen == Screen.HOME) ui.toolbar.setLogo(R.drawable.ic_mark);
        else ui.toolbar.setLogo(null);
        show(ui.navigation, !nested);
        int item = switch (model.screen) {
            case HOME -> R.id.nav_home;
            case DEVICES -> R.id.nav_devices;
            case SETTINGS -> R.id.nav_settings;
            default -> 0;
        };
        if (item != 0 && ui.navigation.getSelectedItemId() != item) ui.navigation.setSelectedItemId(item);
    }

    private void prompt(WirelessPromptBinding prompt) {
        String title = model.wirelessGuidance();
        show(prompt.getRoot(), title != null);
        if (title != null) text(prompt.promptTitle, title);
    }

    private void network(RowBinding row) {
        text(row.title, model.networkLabel());
        text(row.subtitle, model.networkDetail());
        row.refresh.setEnabled(!model.busy);
    }

    private void home() {
        ScreenHomeBinding home = ui.home;
        text(home.agentTitle, switch (model.agent) {
            case STOPPED -> "Relay disconnected";
            case CONNECTING -> "Connecting to relay…";
            case CONNECTED -> "Connected to relay";
            case RECONNECTING -> "Offline · reconnecting…";
            case FAILED -> "Device agent failed";
        });
        text(home.agentDetail, switch (model.agent) {
            case STOPPED -> "Start the device agent so your paired host can reach this phone.";
            case CONNECTING, RECONNECTING -> "The device agent keeps trying until you stop it.";
            case CONNECTED -> "Your paired host can request access. Being online does not grant it.";
            case FAILED -> "It stopped because of an error that retrying cannot fix. Check enrollment, then start again.";
        });
        home.agentButton.setText(model.agent.active() ? "Stop agent" : "Start agent");
        home.agentButton.setEnabled(!model.agentBusy);
        prompt(home.prompt);
        network(home.networkRow);
        AdbdState state = model.adbd == null ? null : model.adbd.state();
        boolean localTcp = model.adbd != null && model.adbd.localTcp();
        Integer port = model.adbd == null ? null : model.adbd.port();
        if (state == null) {
            text(home.adbdRow.title, "ADB daemon · Checking…");
            text(home.adbdRow.subtitle, "Reading local ADB status.");
        } else {
            text(home.adbdRow.title, "ADB daemon · " + switch (state) {
                case RUNNING -> "Running";
                case STOPPED -> "Not running";
                case UNKNOWN -> "Not verified";
            });
            text(home.adbdRow.subtitle, model.busy ? "Checking service announcements…" : switch (state) {
                case RUNNING -> (localTcp ? "Saved local TCP endpoint responds" : "Wireless debugging service was discovered")
                        + (port == null ? "." : " · port " + port);
                case STOPPED -> localTcp ? "Saved local TCP endpoint did not respond."
                        : "Wireless debugging is off or adbd is not advertising.";
                case UNKNOWN -> model.lastDebug != null ? model.lastDebug : "Refresh to look for the local ADB service.";
            });
        }
        home.adbdRow.icon.setImageResource(state == AdbdState.RUNNING ? R.drawable.ic_check
                : state == AdbdState.STOPPED ? R.drawable.ic_error : R.drawable.ic_help);
        tint(home.adbdRow.icon, state == AdbdState.RUNNING ? androidx.appcompat.R.attr.colorPrimary
                : state == AdbdState.STOPPED ? androidx.appcompat.R.attr.colorError
                : com.google.android.material.R.attr.colorOnSurfaceVariant);
        home.adbdRow.refresh.setEnabled(!model.busy);
    }

    static String policyLabel(HostPolicy policy) {
        return switch (policy) {
            case ASK -> "Ask every time";
            case ALLOW_WHILE_RUNNING -> "Allowed while device agent runs";
            case BLOCKED -> "Blocked · requests denied";
        };
    }

    static String approvedAt(long seconds) {
        if (seconds <= 0) return "No session approved yet";
        return "Last approved " + DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT)
                .format(new Date(seconds * 1000));
    }

    private void devices() {
        ScreenDevicesBinding devices = ui.devices;
        List<PairedHost> hosts = model.hosts == null ? List.of() : model.hosts;
        if (!hosts.equals(renderedHosts)) {
            renderedHosts = hosts;
            devices.hosts.removeAllViews();
            for (PairedHost host : hosts) devices.hosts.addView(hostCard(host));
        }
        boolean empty = hosts.isEmpty();
        show((View) devices.state.getRoot().getParent().getParent(), empty);
        show(devices.stateAction, empty);
        if (!empty) return;
        text(devices.state.title, model.hostsUnavailable ? "Host trust unavailable" : "No paired hosts");
        text(devices.state.subtitle, model.hostsUnavailable
                ? "Paired host records could not be read. No host request is auto-approved."
                : "Enroll this phone with a host first. The host and its access policy appear here.");
        devices.state.icon.setImageResource(model.hostsUnavailable ? R.drawable.ic_error : R.drawable.ic_devices);
        devices.stateAction.setText(model.hostsUnavailable ? R.string.retry : R.string.scan_qr);
        devices.stateAction.setEnabled(!model.enrolling);
    }

    private View hostCard(PairedHost host) {
        HostCardBinding card = HostCardBinding.inflate(
                LayoutInflater.from(ui.getRoot().getContext()), ui.devices.hosts, false);
        RowBinding row = card.row;
        link(row, R.drawable.ic_computer, R.string.paired_host, 0);
        row.chevron.setVisibility(View.GONE);
        text(row.subtitle, policyLabel(host.policy()) + "\n" + approvedAt(host.lastApprovedAt())
                + "\n" + shorten(host.fingerprint()));
        row.getRoot().setOnClickListener(view -> showIdentity.accept(host));
        MaterialButton more = row.action;
        more.setText("Policy");
        more.setVisibility(View.VISIBLE);
        more.setOnClickListener(view -> policyMenu(view, host));
        return card.getRoot();
    }

    private static String shorten(String fingerprint) {
        return fingerprint.length() <= 28 ? fingerprint : fingerprint.substring(0, 27) + "… · tap for full key";
    }

    private void policyMenu(View anchor, PairedHost host) {
        PopupMenu menu = new PopupMenu(anchor.getContext(), anchor);
        String[] labels = {"Ask every time", "Allow while running", "Block host"};
        for (HostPolicy policy : HostPolicy.values()) {
            menu.getMenu().add(1, policy.ordinal(), Menu.NONE, labels[policy.ordinal()])
                    .setChecked(policy == host.policy());
        }
        menu.getMenu().setGroupCheckable(1, true, true);
        menu.setOnMenuItemClickListener(item -> {
            model.setPolicy(host, HostPolicy.values()[item.getItemId()]);
            return true;
        });
        menu.show();
    }

    static String size(long bytes) {
        if (bytes >= 1024 * 1024) return String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024));
        if (bytes >= 1024) return String.format(Locale.US, "%.1f KB", bytes / 1024.0);
        return bytes + " B";
    }

    private void settings() {
        ScreenSettingsBinding settings = ui.settings;
        settings.scanRow.action.setEnabled(!model.enrolling);
        settings.fileRow.action.setEnabled(!model.enrolling);
        text(settings.scanRow.subtitle, model.enrolling ? "Enrolling…"
                : ui.getRoot().getContext().getString(R.string.scan_qr_detail));
        Updates.Status status = model.update == null ? null : model.update.status();
        boolean available = status == Updates.Status.AVAILABLE;
        int percent = model.downloadTotal <= 0 ? 0
                : (int) Math.min(100, model.downloaded * 100 / model.downloadTotal);
        String detail = "";
        if (model.installing) {
            detail = "Downloading " + percent + "% · " + size(model.downloaded) + " / " + size(model.downloadTotal);
        } else if (model.checkingUpdate) {
            detail = "Checking GitHub Releases…";
        } else if (status != null) {
            detail = switch (status) {
                case AVAILABLE -> model.update.release().tag() + " available · " + size(model.update.release().size());
                case UP_TO_DATE -> "Up to date";
                case UNAVAILABLE -> "Update check unavailable";
            };
        }
        String installed = "Installed " + model.installedVersion;
        text(settings.updateRow.subtitle, detail.isEmpty() ? installed : installed + "\n" + detail);
        MaterialButton button = settings.updateRow.action;
        button.setVisibility(View.VISIBLE);
        button.setText(available ? "Update" : status == Updates.Status.UNAVAILABLE ? "Retry" : "Check");
        button.setEnabled(!model.installing && !model.checkingUpdate);
        show(settings.updateProgress, model.installing);
        settings.updateProgress.setProgressCompat(percent, false);
    }

    private void diagnostics() {
        ScreenDiagnosticsBinding screen = ui.diagnostics;
        text(screen.result, model.result);
        screen.checkDebugging.setEnabled(!model.busy);
        screen.checkPairing.setEnabled(!model.busy);
        prompt(screen.prompt);
        network(screen.networkRow);
        text(screen.tcpRow.title, "TCP reachability · " + model.tcp);
        show(screen.tcpRow.action, model.debugPort != null);
        screen.tcpRow.action.setEnabled(!model.busy);
        TimerPhase phase = model.timer == null ? TimerPhase.STOPPED : model.timer.phase();
        String reason = model.timer == null ? "" : switch (model.timer.reason()) {
            case NONE -> "";
            case APP_STOP -> "\nStopped in app";
            case NOTIFICATION_STOP -> "\nStopped from notification";
            case TIMEOUT -> "\nTime limit reached";
            case SYSTEM_STOP -> "\nStopped by Android";
            case NOTIFICATIONS_DISABLED -> "\nEnable notifications and retry.";
            case START_REJECTED -> "\nAndroid rejected service startup.";
            case NATIVE_FAILURE -> "\nRust runtime unavailable.";
        };
        text(screen.timerRow.subtitle, switch (phase) {
            case STOPPED -> reason.isEmpty() ? "Local test. Stops after 90 seconds." : "Stopped";
            case STARTING -> "Starting…";
            case RUNNING -> "Running · " + model.timer.ticks() + " ticks";
            case STOPPING -> "Stopping…";
            case FAILED -> "Test failed";
        } + reason);
        screen.timerRow.action.setVisibility(View.VISIBLE);
        screen.timerRow.action.setText(phase == TimerPhase.RUNNING ? "Stop" : "Start");
        screen.timerRow.action.setEnabled(phase != TimerPhase.STARTING && phase != TimerPhase.STOPPING);
    }

    private void practice() {
        ScreenPracticeBinding screen = ui.practice;
        DemoPhase phase = model.demo == null ? null : model.demo.phase();
        long left = model.demo == null ? 0 : model.demo.remaining();
        text(screen.demoTitle, phase == null ? (model.demoFailed ? "Practice unavailable" : "Checking…")
                : switch (phase) {
                    case IDLE -> "No request";
                    case PENDING -> "Approval requested · " + left + "s left";
                    case ACTIVE -> "Simulated session · " + left + "s left";
                    case DENIED -> "Request denied";
                    case DISCONNECTED -> "Session disconnected";
                    case REVOKED -> "Demo trust revoked";
                    case EXPIRED -> "Time limit reached";
                    case CANCELLED -> "Practice session cancelled";
                });
        show(screen.demoWarning, phase == DemoPhase.PENDING);
        show(screen.demoDeny, phase == DemoPhase.PENDING);
        show(screen.demoRevoke, phase != null && phase != DemoPhase.REVOKED);
        show(screen.demoPrimary, phase != null || model.demoFailed);
        screen.demoPrimary.setText(phase == null ? "Retry status" : switch (phase) {
            case PENDING -> ui.getRoot().getContext().getString(R.string.demo_approve);
            case ACTIVE -> "Disconnect demo";
            case REVOKED -> "Reset demo trust";
            default -> "Simulate request";
        });
    }

    DemoAction primaryDemoAction() {
        if (model.demo == null) return DemoAction.READ;
        return switch (model.demo.phase()) {
            case PENDING -> DemoAction.APPROVE;
            case ACTIVE -> DemoAction.DISCONNECT;
            case REVOKED -> DemoAction.RESET;
            default -> DemoAction.REQUEST;
        };
    }
}
