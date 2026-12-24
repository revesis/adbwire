import 'dart:async';

import 'package:flutter/services.dart' show PlatformException;
import 'package:material_ui/material_ui.dart';

import 'discovery.g.dart';
import 'enrollment_qr.dart';
import 'runtime_card.dart';
import 'shell.dart';
import 'updates.dart';

void main() => runApp(ProbeApp(api: DiscoveryApi()));

class ProbeApp extends StatefulWidget {
  const ProbeApp({super.key, required this.api, this.updates});
  final DiscoveryApi api;
  final UpdateService? updates;

  @override
  State<ProbeApp> createState() => _ProbeAppState();
}

class _ProbeAppState extends State<ProbeApp> {
  ThemeMode mode = ThemeMode.system;
  bool changed = false;
  final messenger = GlobalKey<ScaffoldMessengerState>();

  @override
  void initState() {
    super.initState();
    loadTheme();
  }

  Future<void> loadTheme() async {
    try {
      final stored = await widget.api.readTheme();
      if (mounted && !changed) {
        setState(
          () => mode = ThemeMode.values.firstWhere(
            (m) => m.name == stored,
            orElse: () => ThemeMode.system,
          ),
        );
      }
    } catch (_) {
      // Fall back to the platform theme if the preference store is unavailable.
    }
  }

  Future<void> saveTheme(ThemeMode value) async {
    changed = true;
    setState(() => mode = value);
    try {
      await widget.api.saveTheme(value.name);
    } catch (_) {
      messenger.currentState?.showSnackBar(
        const SnackBar(content: Text('Could not save appearance.')),
      );
    }
  }

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'adbwire',
    scaffoldMessengerKey: messenger,
    debugShowCheckedModeBanner: false,
    themeMode: mode,
    theme: ThemeData(colorSchemeSeed: const Color(0xff00796b)),
    darkTheme: ThemeData(
      colorSchemeSeed: const Color(0xff43c9ab),
      brightness: Brightness.dark,
    ),
    home: DiscoveryPage(
      api: widget.api,
      mode: mode,
      onMode: saveTheme,
      updates: widget.updates,
    ),
  );
}

class DiscoveryPage extends StatefulWidget {
  const DiscoveryPage({
    super.key,
    required this.api,
    required this.mode,
    required this.onMode,
    this.updates,
  });
  final DiscoveryApi api;
  final ThemeMode mode;
  final ValueChanged<ThemeMode> onMode;
  final UpdateService? updates;
  @override
  State<DiscoveryPage> createState() => _DiscoveryPageState();
}

class _DiscoveryPageState extends State<DiscoveryPage>
    with WidgetsBindingObserver
    implements NetworkEvents, ApprovalEvents, EnrollmentEvents, UpdateEvents {
  NetworkSnapshot? network;
  String? pendingApproval;
  bool approvalBusy = false;
  bool enrollmentLinkBusy = false;
  bool unavailable = false;
  int revision = 0;
  int foreground = 0;
  bool pausedSinceCheck = false;
  int networkEpoch = 0;
  WirelessDebuggingState wirelessState = WirelessDebuggingState.unknown;
  AdbdStatus? adbdStatus;
  bool wirelessDiscoveryMissed = false;
  bool openedWirelessSettings = false;
  late final UpdateService updater = widget.updates ?? UpdateService();
  UpdateCheckResult? updateCheck;
  String installedVersion = '';
  bool checkingUpdate = false;
  bool installingUpdate = false;
  int updateDownloaded = 0;
  int updateTotal = 0;
  static const networkBudget = Duration(seconds: 2);
  static const discoveryBudget = Duration(seconds: 7);

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    NetworkEvents.setUp(this);
    ApprovalEvents.setUp(this);
    EnrollmentEvents.setUp(this);
    UpdateEvents.setUp(this);
    loadAppVersion();
    refreshNetwork();
    refreshApproval();
    refreshPendingEnrollmentLink();
    refreshWirelessDebuggingState();
    refreshAdbdStatus();
  }

  @override
  void dispose() {
    EnrollmentEvents.setUp(null);
    ApprovalEvents.setUp(null);
    NetworkEvents.setUp(null);
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) {
      refreshNetwork();
      refreshApproval();
      refreshPendingEnrollmentLink();
      refreshWirelessDebuggingState(fromResume: true);
      refreshAdbdStatus();
    } else if (state == AppLifecycleState.paused) {
      foreground++;
      revision++;
      setState(() {
        busy = false;
        lastDebug = null;
        resetTcp();
        pausedSinceCheck = true;
        pendingApproval = null;
        approvalBusy = false;
        if (result != 'Not tested') result = 'App paused. Check again.';
      });
    }
  }

  @override
  void linkChanged(String? _) {
    refreshPendingEnrollmentLink();
  }

  Future<void> refreshPendingEnrollmentLink() async {
    if (enrollmentLinkBusy) return;
    String link;
    try {
      link = await widget.api.takePendingEnrollmentLink();
    } catch (_) {
      return;
    }
    if (!mounted || link.isEmpty) return;
    enrollmentLinkBusy = true;
    final ok = await enrollQrPayload(widget.api, link);
    enrollmentLinkBusy = false;
    if (!mounted) return;
    if (ok) {
      setState(() {
        tab = 2;
        diagnostics = false;
      });
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Device enrolled. Start the device agent in Settings.'),
        ),
      );
    } else {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Enrollment link expired or invalid.')),
      );
    }
  }

  @override
  void approvalChanged(String? pin) {
    if (!mounted) return;
    final value = (pin == null || pin.isEmpty) ? null : pin;
    if (value == pendingApproval) return;
    setState(() {
      pendingApproval = value;
      if (value == null) approvalBusy = false;
    });
  }

  Future<void> refreshApproval() async {
    try {
      final pin = await widget.api.deviceAgentPendingApproval();
      approvalChanged(pin.isEmpty ? null : pin);
    } catch (_) {
      approvalChanged(null);
    }
  }

  Future<void> respondApproval(bool approve) async {
    if (approvalBusy || pendingApproval == null) return;
    setState(() => approvalBusy = true);
    bool ok = false;
    try {
      ok = approve
          ? await widget.api.approveDeviceAgentHost()
          : await widget.api.denyDeviceAgentHost();
    } catch (_) {
      ok = false;
    }
    if (!mounted) return;
    setState(() {
      approvalBusy = false;
      pendingApproval = null;
    });
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(
        content: Text(
          ok
              ? (approve ? 'Host request approved.' : 'Host request denied.')
              : 'Host request expired or already handled.',
        ),
      ),
    );
    await refreshApproval();
  }

  Future<void> refreshWirelessDebuggingState({bool fromResume = false}) async {
    final previous = wirelessState;
    final returnedFromSettings = fromResume && openedWirelessSettings;
    WirelessDebuggingState next;
    try {
      next = await widget.api.wirelessDebuggingState();
    } catch (_) {
      next = WirelessDebuggingState.unknown;
    }
    if (!mounted) return;
    setState(() {
      wirelessState = next;
      if (next == WirelessDebuggingState.enabled &&
          (returnedFromSettings ||
              previous != WirelessDebuggingState.enabled)) {
        wirelessDiscoveryMissed = false;
      }
    });
    if (returnedFromSettings) {
      openedWirelessSettings = false;
      final message = switch (next) {
        WirelessDebuggingState.enabled => 'Wireless debugging is on. Restart the device agent if it is not reconnecting.',
        WirelessDebuggingState.disabled => 'Wireless debugging is still off.',
        WirelessDebuggingState.unknown =>
          'Could not confirm Wireless debugging state.',
      };
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));
    }
  }

  Future<void> refreshAdbdStatus() async {
    AdbdStatus next;
    try {
      next = await widget.api.adbdStatus();
    } catch (_) {
      next = AdbdStatus(state: AdbdState.unknown, localTcp: false);
    }
    if (!mounted) return;
    setState(() => adbdStatus = next);
  }

  Future<void> checkAdbdStatus() async {
    if (busy) return;
    await refreshAdbdStatus();
    if (!mounted || busy) return;
    if (adbdStatus?.localTcp == true ||
        wirelessState == WirelessDebuggingState.disabled) {
      return;
    }
    await run(false);
  }

  Widget adbdStatusTile() => AdbdStatusTile(
    status: adbdStatus,
    busy: busy,
    onRefresh: () {
      checkAdbdStatus();
    },
  );

  Future<void> openWirelessDebuggingSettings() async {
    bool opened = false;
    try {
      opened = await widget.api.openWirelessDebuggingSettings();
    } catch (_) {
      opened = false;
    }
    if (!mounted) return;
    if (opened) {
      openedWirelessSettings = true;
    } else {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text(
            'Could not open Wireless debugging settings. Open Developer options manually.',
          ),
        ),
      );
    }
  }

  bool get tcpipWorking =>
      adbdStatus?.state == AdbdState.running && adbdStatus?.localTcp == true;

  bool get showWirelessGuidance =>
      !tcpipWorking &&
      (wirelessState == WirelessDebuggingState.disabled ||
          wirelessDiscoveryMissed);

  Widget? wirelessPrompt() {
    if (!showWirelessGuidance) return null;
    return WirelessDebuggingPrompt(
      disabled: wirelessState == WirelessDebuggingState.disabled,
      discoveryMissed: wirelessDiscoveryMissed,
      onOpenSettings: () {
        openWirelessDebuggingSettings();
      },
    );
  }

  Future<void> refreshNetwork() async {
    final request = ++revision;
    try {
      final value = await widget.api.networkSnapshot().timeout(networkBudget);
      if (mounted && request == revision) changed(value);
    } catch (_) {
      if (mounted && request == revision) changed(null);
    }
  }

  @override
  void changed(NetworkSnapshot? snapshot) {
    if (!mounted) return;
    if (snapshot != null && snapshot.generation < (network?.generation ?? -1)) {
      return;
    }
    revision++;
    final networkChanged =
        snapshot == null || network?.generation != snapshot.generation;
    setState(() {
      if (networkChanged) {
        networkEpoch++;
        resetTcp();
        lastDebug = null;
        wirelessDiscoveryMissed = false;
        if (result != 'Not tested') {
          result = snapshot == null
              ? 'Network unavailable. Check again.'
              : pausedSinceCheck
              ? 'App paused. Check again.'
              : 'Network changed. Check again.';
        }
      }
      network = snapshot;
      unavailable = snapshot == null;
    });
    if (networkChanged) {
      refreshWirelessDebuggingState();
      refreshAdbdStatus();
    }
  }

  String get networkLabel {
    final n = network;
    if (n == null) {
      return unavailable ? 'Network status unavailable' : 'Checking network…';
    }
    if (n.link == LinkType.offline) return 'No default network';
    final link = switch (n.link) {
      LinkType.wifi => 'Wi-Fi',
      LinkType.cellular => 'Mobile data',
      LinkType.vpn => 'VPN',
      LinkType.ethernet => 'Ethernet',
      _ => 'Other network',
    };
    final families = [if (n.ipv4) 'IPv4', if (n.ipv6) 'IPv6'];
    final ip = families.isEmpty ? 'No usable address' : families.join(' + ');
    return '$link · $ip';
  }

  int tab = 0;
  bool diagnostics = false;
  String? lastDebug;
  int? debugPort;
  String tcp = 'Not tested';

  void resetTcp() {
    debugPort = null;
    tcp = 'Not tested';
  }

  Future<void> checkTcp() async {
    final port = debugPort;
    if (busy || port == null) return;
    final epoch = foreground;
    final generation = networkEpoch;
    final approved = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Test local TCP once?'),
        content: Text(
          'Verify port $port in Wireless debugging first. Recheck discovery, then connect once to this phone and close immediately. No ADB commands or pairing.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Connect once'),
          ),
        ],
      ),
    );
    if (!mounted ||
        approved != true ||
        busy ||
        epoch != foreground ||
        generation != networkEpoch ||
        debugPort != port) {
      return;
    }
    setState(() {
      busy = true;
      debugPort = null;
      tcp = 'Rechecking local service…';
    });
    String status;
    try {
      final response = await widget.api.checkLocalDebugging().timeout(
        const Duration(seconds: 10),
      );
      status = switch (response) {
        TcpResult.connected => 'Connected and closed · port $port',
        TcpResult.stale => 'Candidate expired or changed. Discover again.',
        TcpResult.timeout => 'Connection timed out',
        TcpResult.refused => 'Connection rejected',
        TcpResult.denied => 'Access denied',
        TcpResult.failed => 'Connection failed',
      };
    } catch (_) {
      status = 'Result unavailable. Discover again.';
    }
    if (!mounted || epoch != foreground) return;
    await refreshNetwork();
    if (!mounted || epoch != foreground) return;
    setState(() {
      busy = false;
      if (generation == networkEpoch) tcp = status;
    });
  }

  Future<void> loadAppVersion() async {
    try {
      final version = await widget.api.appVersion();
      if (mounted) setState(() => installedVersion = version);
    } catch (_) {
      // The update tile stays honest when the installed version is unavailable.
    }
  }

  @override
  void progress(int downloaded, int total) {
    if (!mounted || !installingUpdate) return;
    setState(() {
      updateDownloaded = downloaded;
      updateTotal = total;
    });
  }

  Future<void> checkUpdate() async {
    if (checkingUpdate || installingUpdate) return;
    setState(() => checkingUpdate = true);
    var version = installedVersion;
    if (version.isEmpty) {
      try {
        version = await widget.api.appVersion();
      } catch (_) {
        version = '';
      }
      if (mounted && version.isNotEmpty) {
        setState(() => installedVersion = version);
      }
    }
    final result = await updater.check(version);
    if (!mounted) return;
    setState(() {
      checkingUpdate = false;
      updateCheck = result;
    });
  }

  Future<void> confirmUpdate() async {
    final update = updateCheck?.update;
    if (update == null || installingUpdate) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) {
        final notes = update.notes;
        return AlertDialog(
          title: Text('Install ${update.tag}?'),
          content: SizedBox(
            width: double.maxFinite,
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    'Download ${formatDownloadSize(update.size)} from GitHub Releases and open the Android installer. Android verifies the package signature before installing.',
                  ),
                  if (notes != null) ...[
                    const SizedBox(height: 16),
                    Text(
                      'Release notes',
                      style: Theme.of(context).textTheme.titleSmall,
                    ),
                    const SizedBox(height: 6),
                    Text(notes),
                  ],
                ],
              ),
            ),
          ),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context, false),
              child: const Text('Cancel'),
            ),
            FilledButton(
              onPressed: () => Navigator.pop(context, true),
              child: const Text('Download and install'),
            ),
          ],
        );
      },
    );
    if (!mounted || confirmed != true) return;
    await installUpdate(update);
  }

  Future<void> installUpdate(ReleaseUpdate update) async {
    if (installingUpdate) return;
    setState(() {
      installingUpdate = true;
      updateDownloaded = 0;
      updateTotal = update.size;
    });
    UpdateInstallResult result;
    try {
      result = await widget.api.installUpdate(
        update.tag,
        update.assetName,
        update.sha256,
        update.size,
      );
    } catch (_) {
      result = UpdateInstallResult.installFailed;
    }
    if (!mounted) return;
    setState(() => installingUpdate = false);
    if (result == UpdateInstallResult.permissionRequired) {
      await askInstallPermission();
      return;
    }
    final message = switch (result) {
      UpdateInstallResult.started =>
        'Android installer opened. Confirm the update in the system prompt.',
      UpdateInstallResult.permissionRequired => '',
      UpdateInstallResult.insufficientStorage =>
        'Not enough free storage for the update.',
      UpdateInstallResult.downloadFailed =>
        'Update download failed. Check the network and try again.',
      UpdateInstallResult.checksumFailed =>
        'Update failed SHA-256 verification.',
      UpdateInstallResult.packageInvalid =>
        'Downloaded file is not a valid adbwire update.',
      UpdateInstallResult.versionNotNewer =>
        'This release does not contain a newer adbwire build.',
      UpdateInstallResult.signatureMismatch =>
        'Update signature does not match this installation.',
      UpdateInstallResult.installFailed =>
        'Android installer could not be started.',
    };
    if (message.isNotEmpty) {
      ScaffoldMessenger.of(context)
          .showSnackBar(SnackBar(content: Text(message)));
    }
  }

  Future<void> askInstallPermission() async {
    final open = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Allow app installs'),
        content: const Text(
          'Android requires permission for adbwire to install updates. Open settings, enable Install unknown apps, then return and tap Update again.',
        ),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(context, false),
            child: const Text('Close'),
          ),
          FilledButton(
            onPressed: () => Navigator.pop(context, true),
            child: const Text('Open settings'),
          ),
        ],
      ),
    );
    if (!mounted || open != true) return;
    bool opened = false;
    try {
      opened = await widget.api.openInstallPermissionSettings();
    } catch (_) {
      opened = false;
    }
    if (!mounted || opened) return;
    ScaffoldMessenger.of(context).showSnackBar(
      const SnackBar(
        content: Text(
          'Could not open install permission settings. Open Android Settings manually.',
        ),
      ),
    );
  }

  void openDiagnostics() => setState(() => diagnostics = true);
  bool busy = false;
  String result = 'Not tested';

  Future<void> run(bool pairing) async {
    if (busy) return;
    final epoch = foreground;
    if (network == null) {
      await refreshNetwork();
      if (!mounted || epoch != foreground || busy || network == null) return;
    }
    final startingNetwork = networkEpoch;
    final kind = pairing ? 'Pairing' : 'Debugging';
    setState(() {
      busy = true;
      resetTcp();
      pausedSinceCheck = false;
      if (!pairing) lastDebug = null;
      result = 'Checking service announcements…';
    });
    String message;
    String summary = 'Check failed';
    int? matched;
    int? reportSeen;
    try {
      final report = await widget.api
          .discover(pairing)
          .timeout(discoveryBudget);
      reportSeen = report.seen;
      final port = report.localPort;
      if (!pairing &&
          report.seen == 1 &&
          report.resolved &&
          port != null &&
          port >= 1 &&
          port <= 65535) {
        matched = port;
      }
      final detail = switch (report.seen) {
        0 => 'No service seen.',
        1 when !report.resolved => 'Could not resolve the service.',
        1 when port != null && port >= 1 && port <= 65535 =>
          'Local address match · port $port',
        1 => 'No local address match.',
        _ => 'Multiple announcements. No service selected.',
      };
      summary = detail;
      message =
          '$kind advertisements seen: ${report.seen}\n$detail\nRust core · ${report.coreVersion}';
    } on TimeoutException {
      message = 'Discovery timed out. Try again.';
    } on PlatformException catch (error) {
      message = switch (error.code) {
        'discovery-denied' => 'Android denied local discovery access.',
        'discovery-timeout' => 'Discovery timed out. Try again.',
        _ => 'Discovery failed. Check network access and try again.',
      };
    } catch (_) {
      message = 'Discovery failed. Check network access and try again.';
    }
    if (!mounted || epoch != foreground) return;
    await refreshNetwork();
    if (!mounted || epoch != foreground) return;
    setState(() {
      busy = false;
      if (networkEpoch == startingNetwork && network != null) {
        debugPort = matched;
        result = message;
        if (!pairing) {
          lastDebug = summary;
          if (reportSeen != null) wirelessDiscoveryMissed = reportSeen == 0;
          if (reportSeen == 0 && adbdStatus?.localTcp != true) {
            adbdStatus = AdbdStatus(state: AdbdState.stopped, localTcp: false);
          } else if (matched != null) {
            adbdStatus = AdbdStatus(
              state: AdbdState.running,
              port: matched,
              localTcp: false,
            );
          }
        }
      }
    });
    if (!pairing && reportSeen == 0) refreshWirelessDebuggingState();
  }

  Widget networkTile() => Card(
    margin: const EdgeInsets.only(bottom: 20),
    child: ListTile(
      title: Text(networkLabel),
      subtitle: network == null || network!.link == LinkType.offline
          ? null
          : Text(
              '${network!.validated ? "Android validated" : "Not validated"} · ${network!.metered ? "Metered" : "Unmetered"}',
            ),
      trailing: IconButton(
        tooltip: 'Refresh network status',
        icon: const Icon(Icons.refresh),
        onPressed: busy ? null : refreshNetwork,
      ),
    ),
  );

  Widget details() => ListView(
    key: const PageStorageKey('diagnostics'),
    padding: const EdgeInsets.all(24),
    children: [
      networkTile(),
      Text(
        'Wireless debugging',
        style: Theme.of(context).textTheme.headlineSmall,
      ),
      const SizedBox(height: 12),
      const Text(
        'Discovery checks announcements for 5 seconds. It does not connect or start pairing.',
      ),
      const SizedBox(height: 24),
      Semantics(liveRegion: true, child: Text(result)),
      const SizedBox(height: 16),
      FilledButton(
        onPressed: busy ? null : () => run(false),
        child: const Text('Check debugging discovery'),
      ),
      OutlinedButton(
        onPressed: busy ? null : () => run(true),
        child: const Text('Check pairing discovery'),
      ),
      if (wirelessPrompt() case final prompt?) ...[
        const SizedBox(height: 12),
        prompt,
      ],
      const SizedBox(height: 12),
      Card(
        child: Column(
          children: [
            ListTile(
              leading: const Icon(Icons.info_outline),
              title: Semantics(
                liveRegion: true,
                child: Text('TCP reachability · $tcp'),
              ),
              subtitle: const Text(
                'Neither discovery nor TCP verifies ADB identity or authorization.',
              ),
            ),
            if (debugPort != null)
              TextButton(
                onPressed: busy ? null : checkTcp,
                child: const Text('Test local TCP'),
              ),
          ],
        ),
      ),
      const Divider(height: 40),
      RuntimeCard(api: widget.api),
    ],
  );

  Widget approvalOverlay(BuildContext context, String pin) {
    final theme = Theme.of(context);
    return Positioned.fill(
      child: ColoredBox(
        color: const Color(0x99000000),
        child: SafeArea(
          child: Center(
            child: Padding(
              padding: const EdgeInsets.all(24),
              child: Material(
                borderRadius: BorderRadius.circular(28),
                clipBehavior: Clip.antiAlias,
                child: SingleChildScrollView(
                  padding: const EdgeInsets.all(24),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Icon(
                        Icons.verified_user_outlined,
                        size: 40,
                        color: theme.colorScheme.primary,
                      ),
                      const SizedBox(height: 16),
                      Text(
                        'Host approval requested',
                        textAlign: TextAlign.center,
                        style: theme.textTheme.headlineSmall,
                      ),
                      const SizedBox(height: 12),
                      const Text(
                        'A host is requesting ADB access to this phone. Verify the host public key before approving.',
                      ),
                      const SizedBox(height: 10),
                      const Text(
                        'ADB access is not read-only; the host can control this phone.',
                      ),
                      const SizedBox(height: 16),
                      Container(
                        padding: const EdgeInsets.all(12),
                        decoration: BoxDecoration(
                          color: theme.colorScheme.surfaceContainerHighest,
                          borderRadius: BorderRadius.circular(12),
                        ),
                        child: SelectableText(
                          pin,
                          style: const TextStyle(
                            fontFamily: 'monospace',
                            fontSize: 12,
                            height: 1.4,
                          ),
                        ),
                      ),
                      const SizedBox(height: 12),
                      const Text('This request expires after 30 seconds.'),
                      const SizedBox(height: 20),
                      Row(
                        children: [
                          Expanded(
                            child: OutlinedButton(
                              onPressed: approvalBusy
                                  ? null
                                  : () => respondApproval(false),
                              child: const Text('Deny'),
                            ),
                          ),
                          const SizedBox(width: 12),
                          Expanded(
                            child: FilledButton(
                              onPressed: approvalBusy
                                  ? null
                                  : () => respondApproval(true),
                              child: const Text('Approve'),
                            ),
                          ),
                        ],
                      ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final title = diagnostics
        ? 'Diagnostics'
        : ['adbwire', 'Devices', 'Settings'][tab];
    void back() => setState(() {
      if (diagnostics) {
        diagnostics = false;
      } else {
        tab = 0;
      }
    });
    return Stack(
      fit: StackFit.expand,
      children: [
        PopScope(
          canPop: !diagnostics && tab == 0,
          onPopInvokedWithResult: (didPop, _) {
            if (!didPop) back();
          },
          child: Scaffold(
            appBar: AppBar(
              leading: diagnostics ? BackButton(onPressed: back) : null,
              title: !diagnostics && tab == 0
                  ? const Row(
                      children: [
                        WireMark(),
                        SizedBox(width: 12),
                        Text('adbwire'),
                      ],
                    )
                  : Text(title),
            ),
            body: diagnostics
                ? details()
                : switch (tab) {
                    0 => HomePanel(
                      network: networkTile(),
                      summary: lastDebug ?? 'Not checked on this network',
                      open: openDiagnostics,
                      wirelessPrompt: wirelessPrompt(),
                      adbdStatus: adbdStatusTile(),
                    ),
                    1 => DevicesPanel(api: widget.api),
                    _ => SettingsPanel(
                      mode: widget.mode,
                      onMode: widget.onMode,
                      open: openDiagnostics,
                      api: widget.api,
                      updateTile: UpdateTile(
                        installedVersion: installedVersion,
                        check: updateCheck,
                        checking: checkingUpdate,
                        installing: installingUpdate,
                        downloaded: updateDownloaded,
                        total: updateTotal,
                        onCheck: checkUpdate,
                        onInstall: confirmUpdate,
                      ),
                      wirelessPrompt: wirelessPrompt(),
                    ),
                  },
            bottomNavigationBar: diagnostics
                ? null
                : NavigationBar(
                    selectedIndex: tab,
                    onDestinationSelected: (value) =>
                        setState(() => tab = value),
                    destinations: const [
                      NavigationDestination(
                        icon: Icon(Icons.home_outlined),
                        selectedIcon: Icon(Icons.home),
                        label: 'Home',
                      ),
                      NavigationDestination(
                        icon: Icon(Icons.devices_outlined),
                        label: 'Devices',
                      ),
                      NavigationDestination(
                        icon: Icon(Icons.settings_outlined),
                        selectedIcon: Icon(Icons.settings),
                        label: 'Settings',
                      ),
                    ],
                  ),
          ),
        ),
        if (pendingApproval != null) approvalOverlay(context, pendingApproval!),
      ],
    );
  }
}
