import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'discovery.g.dart';
import 'enrollment_qr.dart';
import 'session_demo.dart';
import 'updates.dart';

class WireMark extends StatelessWidget {
  const WireMark({super.key});
  @override
  Widget build(BuildContext context) => Container(
    width: 36,
    height: 36,
    decoration: BoxDecoration(
      color: const Color(0xff075b56),
      borderRadius: BorderRadius.circular(12),
    ),
    child: CustomPaint(painter: _WirePainter()),
  );
}

class _WirePainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final line = Paint()
      ..color = Colors.white
      ..strokeWidth = 2.6
      ..strokeJoin = StrokeJoin.round
      ..style = PaintingStyle.stroke;
    canvas.drawPath(
      Path()
        ..moveTo(6, 12)
        ..lineTo(12, 25)
        ..lineTo(18, 14)
        ..lineTo(24, 25)
        ..lineTo(30, 12),
      line,
    );
    final node = Paint()..color = const Color(0xff7ef5c9);
    canvas.drawCircle(const Offset(6, 12), 3, node);
    canvas.drawCircle(const Offset(30, 12), 3, node);
  }

  @override
  bool shouldRepaint(_WirePainter oldDelegate) => false;
}

class AdbdStatusTile extends StatelessWidget {
  const AdbdStatusTile({
    super.key,
    required this.status,
    required this.busy,
    required this.onRefresh,
  });
  final AdbdStatus? status;
  final bool busy;
  final VoidCallback onRefresh;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final current = status;
    final (label, detail, icon, color) = switch (current?.state) {
      AdbdState.running => (
        current!.port != null ? 'Running · port ${current.port}' : 'Running',
        current.localTcp
            ? 'Saved local TCP endpoint responds.'
            : 'Wireless debugging service was discovered.',
        Icons.check_circle_outline,
        theme.colorScheme.primary,
      ),
      AdbdState.stopped => (
        'Not running',
        current!.localTcp
            ? 'Saved local TCP endpoint did not respond.'
            : 'Wireless debugging is off or adbd is not advertising.',
        Icons.error_outline,
        theme.colorScheme.error,
      ),
      AdbdState.unknown => (
        'Not verified',
        'Run a debugging discovery check to verify the local ADB service.',
        Icons.help_outline,
        theme.colorScheme.outline,
      ),
      null => (
        'Checking…',
        'Reading local ADB status.',
        Icons.help_outline,
        theme.colorScheme.outline,
      ),
    };
    return ListTile(
      leading: Icon(icon, color: color),
      title: Text('ADB daemon · $label'),
      subtitle: Text(detail),
      trailing: IconButton(
        tooltip: 'Refresh ADB daemon status',
        icon: const Icon(Icons.refresh),
        onPressed: busy ? null : onRefresh,
      ),
    );
  }
}

class WirelessDebuggingPrompt extends StatelessWidget {
  const WirelessDebuggingPrompt({
    super.key,
    required this.disabled,
    required this.discoveryMissed,
    required this.onOpenSettings,
  });
  final bool disabled;
  final bool discoveryMissed;
  final VoidCallback onOpenSettings;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final title = disabled
        ? 'Wireless debugging is off'
        : discoveryMissed
        ? 'Wireless debugging is not advertising'
        : 'Wireless debugging is off';
    return Card(
      color: theme.colorScheme.errorContainer,
      margin: EdgeInsets.zero,
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(
                  Icons.wifi_tethering_error_rounded,
                  color: theme.colorScheme.onErrorContainer,
                ),
                const SizedBox(width: 10),
                Expanded(
                  child: Text(
                    title,
                    style: theme.textTheme.titleMedium?.copyWith(
                      color: theme.colorScheme.onErrorContainer,
                    ),
                  ),
                ),
              ],
            ),
            const SizedBox(height: 10),
            Text(
              'Android may turn it off after changing Wi-Fi. Open Developer options, turn Wireless debugging on, then restart the device agent if it is not reconnecting.',
              style: TextStyle(color: theme.colorScheme.onErrorContainer),
            ),
            const SizedBox(height: 14),
            FilledButton.icon(
              onPressed: onOpenSettings,
              icon: const Icon(Icons.open_in_new),
              label: const Text('Open Wireless debugging'),
            ),
          ],
        ),
      ),
    );
  }
}

class HomePanel extends StatelessWidget {
  const HomePanel({
    super.key,
    required this.network,
    required this.summary,
    required this.open,
    this.wirelessPrompt,
    this.adbdStatus,
  });
  final Widget network;
  final String summary;
  final VoidCallback open;
  final Widget? wirelessPrompt;
  final Widget? adbdStatus;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return ListView(
      padding: const EdgeInsets.all(20),
      children: [
        Container(
          padding: const EdgeInsets.all(24),
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(28),
            gradient: const LinearGradient(
              colors: [Color(0xff064e4b), Color(0xff116a5f)],
            ),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              const Icon(
                Icons.phone_android,
                color: Color(0xff7ef5c9),
                size: 36,
              ),
              const SizedBox(height: 22),
              Text(
                'Local diagnostics',
                style: theme.textTheme.headlineSmall?.copyWith(
                  color: Colors.white,
                  fontWeight: FontWeight.w600,
                ),
              ),
              const SizedBox(height: 6),
              const Text(
                'This build runs on your phone only. No relay is connected.',
                style: TextStyle(color: Color(0xffdbf6ed), height: 1.4),
              ),
              const SizedBox(height: 18),
              FilledButton.icon(
                style: FilledButton.styleFrom(
                  backgroundColor: const Color(0xffa0f8d5),
                  foregroundColor: const Color(0xff063c36),
                ),
                onPressed: open,
                icon: const Icon(Icons.tune),
                label: const Text('Open diagnostics'),
              ),
            ],
          ),
        ),
        const SizedBox(height: 24),
        Text('This phone', style: theme.textTheme.titleMedium),
        const SizedBox(height: 8),
        network,
        if (wirelessPrompt != null) ...[
          wirelessPrompt!,
          const SizedBox(height: 16),
        ],
        Card(
          margin: EdgeInsets.zero,
          child: Column(
            children: [
              ListTile(
                title: const Text('Wireless debugging'),
                subtitle: Text(summary),
                trailing: const Icon(Icons.chevron_right),
                onTap: open,
              ),
              if (adbdStatus != null) ...[
                const Divider(height: 1),
                adbdStatus!,
              ],
            ],
          ),
        ),
      ],
    );
  }
}

String hostPolicyLabel(HostPolicy policy) => switch (policy) {
  HostPolicy.ask => 'Ask every time',
  HostPolicy.allowWhileRunning => 'Allowed while device agent runs',
  HostPolicy.blocked => 'Blocked · requests denied',
};

String formatApprovedAt(int seconds) {
  if (seconds <= 0) return 'No session approved yet';
  final time = DateTime.fromMillisecondsSinceEpoch(
    seconds * 1000,
    isUtc: false,
  );
  String two(int value) => value.toString().padLeft(2, '0');
  return 'Last approved ${time.year}-${two(time.month)}-${two(time.day)} ${two(time.hour)}:${two(time.minute)}';
}

class DevicesPanel extends StatefulWidget {
  const DevicesPanel({super.key, required this.api});
  final DiscoveryApi api;

  @override
  State<DevicesPanel> createState() => _DevicesPanelState();
}

class _DevicesPanelState extends State<DevicesPanel>
    with WidgetsBindingObserver {
  List<PairedHost>? hosts;
  DeviceAgentPhase? agentPhase;
  bool unavailable = false;
  bool refreshing = false;
  bool changing = false;
  Timer? poll;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    refresh();
    poll = Timer.periodic(const Duration(seconds: 1), (_) => refresh());
  }

  @override
  void dispose() {
    poll?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) refresh();
  }

  bool get agentActive => switch (agentPhase) {
    DeviceAgentPhase.connecting ||
    DeviceAgentPhase.connected ||
    DeviceAgentPhase.reconnecting => true,
    _ => false,
  };

  Future<void> refresh() async {
    if (refreshing) return;
    refreshing = true;
    try {
      final next = await widget.api.pairedHosts();
      DeviceAgentStatus? status;
      try {
        status = await widget.api.deviceAgentState();
      } catch (_) {
        status = null;
      }
      if (!mounted) return;
      setState(() {
        hosts = next;
        agentPhase = status?.phase;
        unavailable = false;
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        unavailable = true;
        hosts = null;
      });
    } finally {
      refreshing = false;
    }
  }

  Future<void> changePolicy(PairedHost host, HostPolicy policy) async {
    if (changing || policy == host.policy) return;
    if (policy == HostPolicy.allowWhileRunning && !agentActive) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text(
            'Start the device agent to allow this host while it runs.',
          ),
        ),
      );
      return;
    }
    setState(() => changing = true);
    bool ok = false;
    try {
      ok = await widget.api.setHostPolicy(host.pinHex, policy);
    } catch (_) {
      ok = false;
    }
    if (!mounted) return;
    setState(() => changing = false);
    if (!ok) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(content: Text('Host policy was not updated.')),
      );
    }
    await refresh();
  }

  void showHostIdentity(PairedHost host) {
    showDialog<void>(
      context: context,
      builder: (context) => AlertDialog(
        title: const Text('Host identity'),
        content: SingleChildScrollView(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: [
              const Text('SPKI SHA-256 fingerprint'),
              const SizedBox(height: 6),
              SelectableText(
                host.fingerprint,
                style: const TextStyle(fontFamily: 'monospace'),
              ),
              const SizedBox(height: 16),
              const Text('Bridge SPKI public key (hex)'),
              const SizedBox(height: 6),
              SelectableText(
                host.pinHex,
                style: const TextStyle(fontFamily: 'monospace', fontSize: 12),
              ),
              const SizedBox(height: 16),
              Text(hostPolicyLabel(host.policy)),
              const SizedBox(height: 4),
              Text(formatApprovedAt(host.lastApprovedAt)),
            ],
          ),
        ),
        actions: [
          FilledButton(
            onPressed: () => Navigator.pop(context),
            child: const Text('Close'),
          ),
        ],
      ),
    );
  }

  Widget practiceButton() => OutlinedButton.icon(
    onPressed: () => Navigator.of(context).push(
      MaterialPageRoute<void>(builder: (_) => SessionDemo(api: widget.api)),
    ),
    icon: const Icon(Icons.shield_outlined),
    label: const Text('Practice session approval'),
  );

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final current = hosts;
    if (unavailable) {
      return Center(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                Icons.gpp_maybe_outlined,
                size: 60,
                color: theme.colorScheme.error,
              ),
              const SizedBox(height: 20),
              Text('Host trust unavailable', style: theme.textTheme.titleLarge),
              const SizedBox(height: 10),
              const Text(
                'Paired host records could not be read. No host request is auto-approved.',
                textAlign: TextAlign.center,
              ),
              const SizedBox(height: 24),
              OutlinedButton.icon(
                onPressed: refresh,
                icon: const Icon(Icons.refresh),
                label: const Text('Retry'),
              ),
            ],
          ),
        ),
      );
    }
    if (current == null) {
      return const Center(child: CircularProgressIndicator());
    }
    if (current.isEmpty) {
      return Center(
        child: SingleChildScrollView(
          padding: const EdgeInsets.all(32),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              Icon(
                Icons.devices_outlined,
                size: 60,
                color: theme.colorScheme.primary,
              ),
              const SizedBox(height: 20),
              Text('No paired hosts', style: theme.textTheme.titleLarge),
              const SizedBox(height: 10),
              const Text(
                'Enroll this device from a host first. The enrolled bridge host and its session policy appear here.',
                textAlign: TextAlign.center,
              ),
              const SizedBox(height: 24),
              practiceButton(),
            ],
          ),
        ),
      );
    }
    return ListView(
      padding: const EdgeInsets.all(20),
      children: [
        Row(
          children: [
            Expanded(
              child: Text('Paired hosts', style: theme.textTheme.titleMedium),
            ),
            IconButton(
              tooltip: 'Refresh paired hosts',
              icon: const Icon(Icons.refresh),
              onPressed: refresh,
            ),
          ],
        ),
        const SizedBox(height: 8),
        for (final host in current) ...[
          Card(
            margin: EdgeInsets.zero,
            child: Column(
              children: [
                ListTile(
                  leading: const Icon(Icons.computer_outlined),
                  title: const Text('Paired host'),
                  subtitle: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      const SizedBox(height: 4),
                      Text(
                        host.fingerprint,
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                        style: const TextStyle(fontFamily: 'monospace'),
                      ),
                      const SizedBox(height: 4),
                      Text(hostPolicyLabel(host.policy)),
                      Text(formatApprovedAt(host.lastApprovedAt)),
                      const SizedBox(height: 4),
                      const Text('Tap to view full fingerprint and host key.'),
                    ],
                  ),
                  onTap: () => showHostIdentity(host),
                  trailing: PopupMenuButton<HostPolicy>(
                    tooltip: 'Host actions',
                    enabled: !changing,
                    onSelected: (policy) => changePolicy(host, policy),
                    itemBuilder: (context) => [
                      CheckedPopupMenuItem(
                        value: HostPolicy.ask,
                        checked: host.policy == HostPolicy.ask,
                        child: const Text('Ask every time'),
                      ),
                      CheckedPopupMenuItem(
                        value: HostPolicy.allowWhileRunning,
                        checked: host.policy == HostPolicy.allowWhileRunning,
                        child: const Text('Allow while running'),
                      ),
                      CheckedPopupMenuItem(
                        value: HostPolicy.blocked,
                        checked: host.policy == HostPolicy.blocked,
                        child: const Text('Block host'),
                      ),
                    ],
                  ),
                ),
              ],
            ),
          ),
          const SizedBox(height: 12),
        ],
        const SizedBox(height: 12),
        Center(child: practiceButton()),
      ],
    );
  }
}

String formatDownloadSize(int bytes) {
  if (bytes >= 1024 * 1024) {
    return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
  }
  if (bytes >= 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
  return '$bytes B';
}

class UpdateTile extends StatelessWidget {
  const UpdateTile({
    super.key,
    required this.installedVersion,
    required this.check,
    required this.checking,
    required this.installing,
    required this.downloaded,
    required this.total,
    required this.onCheck,
    required this.onInstall,
  });

  final String installedVersion;
  final UpdateCheckResult? check;
  final bool checking;
  final bool installing;
  final int downloaded;
  final int total;
  final VoidCallback onCheck;
  final VoidCallback onInstall;

  @override
  Widget build(BuildContext context) {
    final status = check?.status;
    final update = check?.update;
    final fraction = total > 0
        ? (downloaded / total).clamp(0.0, 1.0).toDouble()
        : null;
    String subtitle;
    if (installing) {
      final percent = fraction == null ? null : (fraction * 100).round();
      subtitle = percent == null
          ? 'Downloading update…'
          : 'Downloading $percent% · ${formatDownloadSize(downloaded)} / ${formatDownloadSize(total)}';
    } else if (checking) {
      subtitle = installedVersion.isEmpty
          ? 'Checking GitHub Releases…'
          : 'Installed $installedVersion · Checking GitHub Releases…';
    } else if (status == UpdateCheckStatus.available && update != null) {
      subtitle =
          'Installed $installedVersion · ${update.tag} available · ${formatDownloadSize(update.size)}';
    } else if (status == UpdateCheckStatus.upToDate) {
      subtitle = 'Installed $installedVersion · Up to date';
    } else if (status == UpdateCheckStatus.unavailable) {
      subtitle = 'Installed $installedVersion · Update check unavailable';
    } else {
      subtitle = installedVersion.isEmpty
          ? 'Reading installed version…'
          : 'Installed $installedVersion';
    }
    return Card(
      margin: EdgeInsets.zero,
      child: Column(
        children: [
          ListTile(
            leading: const Icon(Icons.system_update_outlined),
            title: const Text('App updates'),
            subtitle: Text(subtitle),
            trailing: installing || checking
                ? const SizedBox(
                    width: 24,
                    height: 24,
                    child: CircularProgressIndicator(strokeWidth: 2),
                  )
                : status == UpdateCheckStatus.available
                ? FilledButton(
                    onPressed: onInstall,
                    child: const Text('Update'),
                  )
                : OutlinedButton(
                    onPressed: onCheck,
                    child: Text(
                      status == UpdateCheckStatus.unavailable
                          ? 'Retry'
                          : 'Check',
                    ),
                  ),
          ),
          if (installing)
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 0, 16, 14),
              child: LinearProgressIndicator(value: fraction),
            ),
        ],
      ),
    );
  }
}

class SettingsPanel extends StatefulWidget {
  const SettingsPanel({
    super.key,
    required this.mode,
    required this.onMode,
    required this.open,
    required this.api,
    required this.updateTile,
    this.wirelessPrompt,
  });
  final ThemeMode mode;
  final ValueChanged<ThemeMode> onMode;
  final VoidCallback open;
  final DiscoveryApi api;
  final Widget updateTile;
  final Widget? wirelessPrompt;

  @override
  State<SettingsPanel> createState() => _SettingsPanelState();
}

class _SettingsPanelState extends State<SettingsPanel> {
  DeviceAgentStatus? _agentStatus;
  bool _agentRefreshing = false;
  bool _agentBusy = false;
  Timer? _agentPoll;

  @override
  void initState() {
    super.initState();
    refreshAgent();
    _agentPoll = Timer.periodic(
      const Duration(seconds: 1),
      (_) => refreshAgent(),
    );
  }

  @override
  void dispose() {
    _agentPoll?.cancel();
    super.dispose();
  }

  Future<void> refreshAgent({bool force = false}) async {
    if (_agentRefreshing && !force) return;
    _agentRefreshing = true;
    try {
      final status = await widget.api.deviceAgentState();
      if (mounted && _agentStatus?.phase != status.phase) {
        setState(() => _agentStatus = status);
      }
    } catch (_) {
      if (mounted && _agentStatus?.phase != DeviceAgentPhase.stopped) {
        setState(
          () =>
              _agentStatus = DeviceAgentStatus(phase: DeviceAgentPhase.stopped),
        );
      }
    } finally {
      _agentRefreshing = false;
    }
  }

  DeviceAgentPhase? get agentPhase => _agentStatus?.phase;

  bool get agentActive => switch (agentPhase) {
    DeviceAgentPhase.connecting ||
    DeviceAgentPhase.connected ||
    DeviceAgentPhase.reconnecting => true,
    _ => false,
  };

  String get agentLabel => switch (agentPhase) {
    null => 'Checking…',
    DeviceAgentPhase.stopped => 'Stopped',
    DeviceAgentPhase.connecting => 'Connecting…',
    DeviceAgentPhase.connected => 'Connected',
    DeviceAgentPhase.reconnecting => 'Offline · reconnecting…',
    DeviceAgentPhase.failed => 'Failed · stopped',
  };

  Future<void> importAgent() async {
    try {
      final ok = await widget.api.importBootstrap();
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(
              ok
                  ? 'Enrollment file imported.'
                  : 'Enrollment file was not imported.',
            ),
          ),
        );
      }
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Enrollment file was not imported.')),
        );
      }
    }
  }

  Future<void> enrollAgent() async {
    try {
      final ok = await widget.api.enrollDevice();
      if (!ok && mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(
            content: Text('Device enrollment was rejected or unavailable.'),
          ),
        );
      }
      await refreshAgent();
    } catch (_) {
      if (mounted) {
        ScaffoldMessenger.of(context).showSnackBar(
          const SnackBar(content: Text('Device enrollment failed.')),
        );
      }
    }
  }

  Future<void> scanEnrollment() async {
    final enrolled = await Navigator.of(context).push<bool>(
      MaterialPageRoute<bool>(
        builder: (_) => EnrollmentScannerPage(api: widget.api),
      ),
    );
    if (!mounted) return;
    if (enrolled == true) {
      ScaffoldMessenger.of(context).showSnackBar(
        const SnackBar(
          content: Text('Device enrolled. Start the device agent.'),
        ),
      );
    }
    await refreshAgent();
  }

  Future<void> toggleAgent() async {
    if (_agentBusy) return;
    final active = agentActive;
    setState(() => _agentBusy = true);
    try {
      if (active) {
        await widget.api.stopDeviceAgent();
      } else if (!await widget.api.startDeviceAgent()) {
        String hint = '';
        try {
          hint = await widget.api.deviceAgentStartHint();
        } catch (_) {
          hint = '';
        }
        if (mounted) {
          final message = switch (hint) {
            'config' => 'Device agent configuration is unavailable. Scan the enrollment QR first.',
            'permission' =>
              'Allow notifications for adbwire, then tap Start again.',
            'notifications' => 'Notifications are disabled. Enable them for adbwire, then tap Start again.',
            _ => 'Device agent could not be started. Try again.',
          };
          ScaffoldMessenger.of(context)
              .showSnackBar(SnackBar(content: Text(message)));
        }
        return;
      }
      await refreshAgent(force: true);
      for (var i = 0; i < 8; i++) {
        final phase = _agentStatus?.phase;
        final settled = active
            ? phase == DeviceAgentPhase.stopped ||
                  phase == DeviceAgentPhase.failed
            : phase == DeviceAgentPhase.connecting ||
                  phase == DeviceAgentPhase.connected ||
                  phase == DeviceAgentPhase.reconnecting;
        if (settled) break;
        await Future<void>.delayed(const Duration(milliseconds: 150));
        if (!mounted) return;
        await refreshAgent(force: true);
      }
    } catch (_) {
      if (mounted) {
        setState(
          () =>
              _agentStatus = DeviceAgentStatus(phase: DeviceAgentPhase.stopped),
        );
      }
    } finally {
      if (mounted) setState(() => _agentBusy = false);
    }
  }

  ThemeMode get mode => widget.mode;
  ValueChanged<ThemeMode> get onMode => widget.onMode;
  VoidCallback get open => widget.open;
  DiscoveryApi get api => widget.api;

  @override
  Widget build(BuildContext context) => ListView(
    padding: const EdgeInsets.all(20),
    children: [
      Text('Appearance', style: Theme.of(context).textTheme.titleMedium),
      const SizedBox(height: 12),
      SegmentedButton<ThemeMode>(
        segments: const [
          ButtonSegment(value: ThemeMode.system, label: Text('System')),
          ButtonSegment(value: ThemeMode.light, label: Text('Light')),
          ButtonSegment(value: ThemeMode.dark, label: Text('Dark')),
        ],
        showSelectedIcon: false,
        selected: {mode},
        onSelectionChanged: (values) => onMode(values.single),
      ),
      const SizedBox(height: 24),
      ListTile(
        leading: const Icon(Icons.qr_code_scanner),
        title: const Text('Scan enrollment QR'),
        subtitle: const Text('One-scan device enrollment'),
        trailing: OutlinedButton(
          onPressed: scanEnrollment,
          child: const Text('Scan'),
        ),
      ),
      ListTile(
        leading: const Icon(Icons.file_open_outlined),
        title: const Text('Enrollment file'),
        subtitle: const Text('Select device-enroll.json'),
        trailing: OutlinedButton(
          onPressed: importAgent,
          child: const Text('Choose'),
        ),
      ),
      ListTile(
        leading: const Icon(Icons.verified_user_outlined),
        title: const Text('Device enrollment'),
        subtitle: const Text('Uses the imported device-enroll.json'),
        trailing: OutlinedButton(
          onPressed: enrollAgent,
          child: const Text('Enroll'),
        ),
      ),
      if (widget.wirelessPrompt != null) ...[
        const SizedBox(height: 12),
        widget.wirelessPrompt!,
        const SizedBox(height: 12),
      ],
      ListTile(
        leading: const Icon(Icons.person_search),
        title: const Text('Device agent'),
        subtitle: Text(agentLabel),
        trailing: OutlinedButton(
          onPressed: _agentBusy ? null : toggleAgent,
          child: Text(agentActive ? 'Stop' : 'Start'),
        ),
      ),
      ListTile(
        leading: const Icon(Icons.tune),
        title: const Text('Diagnostics'),
        trailing: const Icon(Icons.chevron_right),
        onTap: open,
      ),
      widget.updateTile,
      const SizedBox(height: 8),
      ListTile(
        leading: const Icon(Icons.info_outline),
        title: const Text('About adbwire'),
        onTap: () async {
          String version;
          try {
            version = await api.buildInfo();
          } catch (_) {
            version = 'Version unavailable';
          }
          if (context.mounted) {
            showAboutDialog(
              context: context,
              applicationName: 'adbwire',
              applicationVersion: version,
              applicationIcon: const WireMark(),
              applicationLegalese: 'MIT OR Apache-2.0',
            );
          }
        },
      ),
    ],
  );
}
