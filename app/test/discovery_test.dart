import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:adbwire/discovery.g.dart';
import 'package:adbwire/enrollment_qr.dart';
import 'package:adbwire/main.dart';
import 'package:adbwire/updates.dart';
import 'package:flutter/services.dart' show PlatformException;
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'update_fixtures.dart';

class FakeDiscovery extends DiscoveryApi {
  String theme = 'system';
  @override
  Future<String> readTheme() async => theme;
  @override
  Future<void> saveTheme(String mode) async {
    theme = mode;
  }

  @override
  Future<String> buildInfo() async => 'Android test · Rust test';

  String appVersionValue = '0.0.1';
  int appVersionCalls = 0;
  @override
  Future<String> appVersion() async {
    appVersionCalls++;
    return appVersionValue;
  }

  UpdateInstallResult installResult = UpdateInstallResult.started;
  int installCalls = 0;
  String? installTag;
  String? installAsset;
  String? installSha256;
  int? installSize;
  Completer<UpdateInstallResult>? waitingInstall;
  @override
  Future<UpdateInstallResult> installUpdate(
    String tag,
    String assetName,
    String sha256,
    int expectedSize,
  ) async {
    installCalls++;
    installTag = tag;
    installAsset = assetName;
    installSha256 = sha256;
    installSize = expectedSize;
    if (waitingInstall != null) return waitingInstall!.future;
    return installResult;
  }

  int openInstallSettingsCalls = 0;
  bool openInstallSettingsResult = true;
  @override
  Future<bool> openInstallPermissionSettings() async {
    openInstallSettingsCalls++;
    return openInstallSettingsResult;
  }

  NetworkSnapshot link = NetworkSnapshot(
    link: LinkType.wifi,
    ipv4: true,
    ipv6: true,
    validated: true,
    metered: false,
    generation: 1,
  );
  Completer<NetworkSnapshot>? waitingNetwork;
  Completer<DiscoveryReport>? waitingDiscovery;
  int tcpCalls = 0;
  TcpResult outcome = TcpResult.connected;
  @override
  Future<TcpResult> checkLocalDebugging() async {
    tcpCalls++;
    return outcome;
  }

  String? failure;
  int discoveryCalls = 0;

  @override
  Future<NetworkSnapshot> networkSnapshot() async {
    if (waitingNetwork != null) return waitingNetwork!.future;
    return link;
  }

  WirelessDebuggingState wirelessState = WirelessDebuggingState.enabled;
  bool openWirelessSettingsResult = true;
  int openWirelessSettingsCalls = 0;

  @override
  Future<WirelessDebuggingState> wirelessDebuggingState() async =>
      wirelessState;

  @override
  Future<bool> openWirelessDebuggingSettings() async {
    openWirelessSettingsCalls++;
    return openWirelessSettingsResult;
  }

  AdbdStatus adbdStatusValue = AdbdStatus(
    state: AdbdState.running,
    port: 23456,
    localTcp: false,
  );
  int adbdStatusCalls = 0;

  @override
  Future<AdbdStatus> adbdStatus() async {
    adbdStatusCalls++;
    return adbdStatusValue;
  }

  bool switchDuringProbe = false;
  int ticks = -1;
  @override
  Future<TimerSnapshot> timerSnapshot() async => TimerSnapshot(
    phase: ticks < 0 ? TimerPhase.stopped : TimerPhase.running,
    reason: reason,
    ticks: ticks < 0 ? 0 : ticks,
  );
  TimerReason reason = TimerReason.none;
  @override
  Future<void> startTimer() async {
    ticks = 0;
  }

  @override
  Future<void> stopTimer() async {
    ticks = -1;
    reason = TimerReason.appStop;
  }

  DeviceAgentPhase agentPhase = DeviceAgentPhase.stopped;
  List<PairedHost> hosts = [];
  bool hostsUnavailable = false;
  List<(String, HostPolicy)> policyCalls = [];
  bool policyResult = true;
  String pendingApprovalPin = '';
  int approveCalls = 0;
  int denyCalls = 0;
  String pendingEnrollmentLink = '';
  int enrollBootstrapCalls = 0;
  @override
  Future<bool> enrollDevice() async => false;
  @override
  Future<bool> enrollBootstrapText(String text) async {
    enrollBootstrapCalls++;
    return true;
  }

  @override
  Future<String> takePendingEnrollmentLink() async {
    final value = pendingEnrollmentLink;
    pendingEnrollmentLink = '';
    return value;
  }

  @override
  Future<bool> importBootstrap() async => false;
  @override
  Future<bool> startDeviceAgent() async {
    agentPhase = DeviceAgentPhase.connecting;
    return true;
  }

  @override
  Future<String> deviceAgentStartHint() async => '';
  @override
  Future<void> stopDeviceAgent() async {
    agentPhase = DeviceAgentPhase.stopped;
  }

  @override
  Future<bool> deviceAgentRunning() async =>
      agentPhase == DeviceAgentPhase.connecting ||
      agentPhase == DeviceAgentPhase.connected ||
      agentPhase == DeviceAgentPhase.reconnecting;
  @override
  Future<DeviceAgentStatus> deviceAgentState() async =>
      DeviceAgentStatus(phase: agentPhase);
  @override
  Future<String> deviceAgentPendingApproval() async => pendingApprovalPin;
  @override
  Future<bool> approveDeviceAgentHost() async {
    approveCalls++;
    if (pendingApprovalPin.isEmpty) return false;
    pendingApprovalPin = '';
    return true;
  }

  @override
  Future<bool> denyDeviceAgentHost() async {
    denyCalls++;
    if (pendingApprovalPin.isEmpty) return false;
    pendingApprovalPin = '';
    return true;
  }

  @override
  Future<List<PairedHost>> pairedHosts() async {
    if (hostsUnavailable) {
      throw PlatformException(code: 'hosts-unavailable');
    }
    return hosts;
  }

  @override
  Future<bool> setHostPolicy(String pinHex, HostPolicy policy) async {
    policyCalls.add((pinHex, policy));
    if (!policyResult) return false;
    hosts = [
      for (final host in hosts)
        if (host.pinHex == pinHex)
          PairedHost(
            pinHex: host.pinHex,
            fingerprint: host.fingerprint,
            policy: policy,
            lastApprovedAt: host.lastApprovedAt,
          )
        else
          host,
    ];
    return true;
  }

  DiscoveryReport report = DiscoveryReport(
    coreVersion: 'test-core',
    seen: 1,
    resolved: true,
    localPort: 12345,
  );

  @override
  Future<DiscoveryReport> discover(bool pairing) async {
    discoveryCalls++;
    if (failure != null) {
      throw PlatformException(code: failure!, message: 'private native detail');
    }
    if (waitingDiscovery != null) return waitingDiscovery!.future;
    if (pairing) throw StateError('unavailable');
    if (switchDuringProbe) {
      link = NetworkSnapshot(
        link: LinkType.cellular,
        ipv4: false,
        ipv6: true,
        validated: false,
        metered: true,
        generation: 2,
      );
    }
    return report;
  }
}

Future<void> openDiagnostics(WidgetTester tester, FakeDiscovery api) async {
  await tester.pumpWidget(ProbeApp(api: api));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Open diagnostics'));
  await tester.pumpAndSettle();
}

Future<void> openTcpDialog(WidgetTester tester, FakeDiscovery api) async {
  await openDiagnostics(tester, api);
  expect(find.text('Test local TCP'), findsNothing);
  await tester.tap(find.text('Check debugging discovery'));
  await tester.pumpAndSettle();
  await tester.ensureVisible(find.text('Test local TCP'));
  await tester.tap(find.text('Test local TCP'));
  await tester.pumpAndSettle();
  expect(api.tcpCalls, 0);
}

Future<void> openSettings(
  WidgetTester tester,
  FakeDiscovery api, {
  UpdateService? updates,
}) async {
  await tester.pumpWidget(ProbeApp(api: api, updates: updates));
  await tester.pumpAndSettle();
  await tester.tap(find.text('Settings'));
  await tester.pumpAndSettle();
  await tester.scrollUntilVisible(find.text('App updates'), 200);
  await tester.pumpAndSettle();
}

Future<void> checkUpdateInSettings(
  WidgetTester tester,
  FakeDiscovery api,
  FakeReleaseFetcher fetcher,
) async {
  await openSettings(tester, api, updates: UpdateService(fetcher: fetcher));
  expect(api.installCalls, 0);
  await tester.tap(find.text('Check'));
  await tester.pumpAndSettle();
}

Finder hostMenuItem(String label) => find.ancestor(
  of: find.text(label),
  matching: find.byWidgetPredicate(
    (widget) => widget is CheckedPopupMenuItem<HostPolicy>,
  ),
);

void main() {
  testWidgets('TCP confirmation is explicit and consumes the candidate', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await openTcpDialog(tester, api);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(api.tcpCalls, 0);
    await tester.tap(find.text('Test local TCP'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Connect once'));
    await tester.pumpAndSettle();
    expect(api.tcpCalls, 1);
    expect(
      find.textContaining('Connected and closed · port 12345'),
      findsOneWidget,
    );
    expect(find.text('Test local TCP'), findsNothing);
  });

  testWidgets('network loss during confirmation prevents any TCP attempt', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await openTcpDialog(tester, api);
    final events = tester.state(find.byType(DiscoveryPage)) as NetworkEvents;
    events.changed(null);
    await tester.tap(find.text('Connect once'));
    await tester.pumpAndSettle();
    expect(api.tcpCalls, 0);
    expect(find.text('Test local TCP'), findsNothing);
  });

  testWidgets('stale revalidation is never retried automatically', (
    tester,
  ) async {
    final api = FakeDiscovery()..outcome = TcpResult.stale;
    await openTcpDialog(tester, api);
    await tester.tap(find.text('Connect once'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Candidate expired or changed'), findsOneWidget);
    expect(api.tcpCalls, 1);
    expect(find.text('Test local TCP'), findsNothing);
  });

  testWidgets('local match never claims TCP reachability', (tester) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    expect(api.discoveryCalls, 0);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.textContaining('port 12345'), findsOneWidget);
    expect(find.text('TCP reachability · Not tested'), findsOneWidget);
    expect(api.discoveryCalls, 1);
    for (final invalid in [0, -1, 65536]) {
      api.report.localPort = invalid;
      await tester.tap(find.text('Check debugging discovery'));
      await tester.pumpAndSettle();
      expect(find.textContaining('Local address match'), findsNothing);
    }
  });

  testWidgets('native errors are specific and never expose native details', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    for (final item in {
      'discovery-denied': 'Android denied local discovery access.',
      'discovery-timeout': 'Discovery timed out. Try again.',
      'other': 'Discovery failed. Check network access and try again.',
    }.entries) {
      api.failure = item.key;
      await tester.tap(find.text('Check debugging discovery'));
      await tester.pumpAndSettle();
      expect(find.text(item.value), findsOneWidget);
      expect(find.textContaining('private native'), findsNothing);
    }
  });

  testWidgets('timeout releases UI and late reply cannot replace retry', (
    tester,
  ) async {
    final old = Completer<DiscoveryReport>();
    final api = FakeDiscovery()..waitingDiscovery = old;
    await openDiagnostics(tester, api);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pump();
    await tester.tap(find.text('Check pairing discovery'));
    expect(api.discoveryCalls, 1);
    await tester.pump(const Duration(seconds: 7));
    await tester.pumpAndSettle();
    expect(find.textContaining('Discovery timed out'), findsOneWidget);
    api.waitingDiscovery = null;
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    old.complete(
      DiscoveryReport(
        coreVersion: 'late',
        seen: 1,
        resolved: true,
        localPort: 45678,
      ),
    );
    await tester.pumpAndSettle();
    expect(find.textContaining('port 12345'), findsOneWidget);
    expect(find.textContaining('45678'), findsNothing);
  });

  testWidgets(
    'paused activity discards a late result even on the same network',
    (tester) async {
      final api = FakeDiscovery()
        ..waitingDiscovery = Completer<DiscoveryReport>();
      await openDiagnostics(tester, api);
      await tester.tap(find.text('Check debugging discovery'));
      await tester.pump();
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      api.waitingDiscovery!.complete(api.report);
      await tester.pumpAndSettle();
      expect(find.textContaining('12345'), findsNothing);
      expect(find.text('App paused. Check again.'), findsOneWidget);
      expect(api.discoveryCalls, 1);
    },
  );

  testWidgets('monitor restart does not imply a physical network switch', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.textContaining('12345'), findsOneWidget);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    api.link.generation++;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text('App paused. Check again.'), findsOneWidget);
    expect(find.textContaining('12345'), findsNothing);
    expect(api.discoveryCalls, 1);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.textContaining('12345'), findsOneWidget);
  });

  testWidgets('loss of observation invalidates even the same generation', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..waitingDiscovery = Completer<DiscoveryReport>();
    await openDiagnostics(tester, api);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pump();
    final events = tester.state(find.byType(DiscoveryPage)) as NetworkEvents;
    events.changed(null);
    await tester.pumpAndSettle();
    expect(find.text('Network status unavailable'), findsOneWidget);
    events.changed(api.link);
    api.waitingDiscovery!.complete(api.report);
    await tester.pumpAndSettle();
    expect(find.text('Network changed. Check again.'), findsOneWidget);
    expect(find.textContaining('12345'), findsNothing);
  });

  testWidgets('network recheck timeout discards the candidate', (tester) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    api.waitingNetwork = Completer<NetworkSnapshot>();
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pump();
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(find.text('Network status unavailable'), findsOneWidget);
    expect(find.textContaining('12345'), findsNothing);
    api.waitingNetwork!.complete(api.link);
    await tester.pumpAndSettle();
    expect(find.text('Network status unavailable'), findsOneWidget);
  });

  testWidgets('navigation, saved appearance and honest device state', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(find.text('Local diagnostics'), findsOneWidget);
    await tester.tap(find.text('Devices'));
    await tester.pumpAndSettle();
    expect(find.text('No paired hosts'), findsOneWidget);
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Dark'));
    await tester.pumpAndSettle();
    expect(api.theme, 'dark');
    await tester.tap(find.text('Diagnostics'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('Appearance'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(
      tester.widget<MaterialApp>(find.byType(MaterialApp)).themeMode,
      ThemeMode.dark,
    );
  });

  testWidgets('devices lists paired host, shows identity, and changes policy', (
    tester,
  ) async {
    final pin = List.filled(44, 'ab').join();
    final fingerprint = 'sha256:${List.filled(32, '1a').join()}';
    final api = FakeDiscovery()
      ..agentPhase = DeviceAgentPhase.connected
      ..hosts = [
        PairedHost(
          pinHex: pin,
          fingerprint: fingerprint,
          policy: HostPolicy.ask,
          lastApprovedAt: 0,
        ),
      ];
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Devices'));
    await tester.pumpAndSettle();
    expect(find.text('Paired host'), findsOneWidget);
    expect(find.text(fingerprint), findsOneWidget);
    expect(find.text('Ask every time'), findsOneWidget);
    expect(find.text('No session approved yet'), findsOneWidget);
    expect(find.text('No paired hosts'), findsNothing);

    await tester.tap(find.text('Paired host'));
    await tester.pumpAndSettle();
    expect(find.text('Host identity'), findsOneWidget);
    expect(find.text(pin), findsOneWidget);
    expect(find.text(fingerprint), findsNWidgets(2));
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();

    await tester.tap(find.byTooltip('Host actions'));
    await tester.pumpAndSettle();
    await tester.tap(hostMenuItem('Block host'));
    await tester.pumpAndSettle();
    expect(api.policyCalls.last, (pin, HostPolicy.blocked));
    expect(find.text('Blocked · requests denied'), findsOneWidget);

    await tester.tap(find.byTooltip('Host actions'));
    await tester.pumpAndSettle();
    await tester.tap(hostMenuItem('Allow while running'));
    await tester.pumpAndSettle();
    expect(api.policyCalls.last, (pin, HostPolicy.allowWhileRunning));
    expect(find.text('Allowed while device agent runs'), findsOneWidget);

    await tester.tap(find.byTooltip('Host actions'));
    await tester.pumpAndSettle();
    await tester.tap(hostMenuItem('Ask every time'));
    await tester.pumpAndSettle();
    expect(api.policyCalls.last, (pin, HostPolicy.ask));
    expect(find.text('Ask every time'), findsOneWidget);
  });

  testWidgets('allow while running requires the device agent', (tester) async {
    final pin = List.filled(44, 'cd').join();
    final api = FakeDiscovery()
      ..hosts = [
        PairedHost(
          pinHex: pin,
          fingerprint: 'sha256:${List.filled(32, '2b').join()}',
          policy: HostPolicy.ask,
          lastApprovedAt: 0,
        ),
      ];
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Devices'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Host actions'));
    await tester.pumpAndSettle();
    await tester.tap(hostMenuItem('Allow while running'));
    await tester.pumpAndSettle();
    expect(api.policyCalls, isEmpty);
    expect(
      find.text('Start the device agent to allow this host while it runs.'),
      findsOneWidget,
    );
  });

  testWidgets('host trust failure is explicit and retry recovers', (
    tester,
  ) async {
    final api = FakeDiscovery()..hostsUnavailable = true;
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Devices'));
    await tester.pumpAndSettle();
    expect(find.text('Host trust unavailable'), findsOneWidget);
    expect(find.text('No paired hosts'), findsNothing);
    api
      ..hostsUnavailable = false
      ..hosts = [
        PairedHost(
          pinHex: List.filled(44, 'ef').join(),
          fingerprint: 'sha256:${List.filled(32, '3c').join()}',
          policy: HostPolicy.blocked,
          lastApprovedAt: 123,
        ),
      ];
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(find.text('Host trust unavailable'), findsNothing);
    expect(find.text('Paired host'), findsOneWidget);
    expect(find.text('Blocked · requests denied'), findsOneWidget);
    expect(find.textContaining('Last approved'), findsOneWidget);
  });

  testWidgets('home shows only the last debugging check', (tester) async {
    await openDiagnostics(tester, FakeDiscovery());
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(
      find.textContaining('Local address match · port 12345'),
      findsOneWidget,
    );
  });
  testWidgets('a new default network invalidates the displayed port', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    await tester.pumpAndSettle();
    expect(find.text('Wi-Fi · IPv4 + IPv6'), findsOneWidget);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.textContaining('12345'), findsOneWidget);
    api.link = NetworkSnapshot(
      link: LinkType.offline,
      ipv4: false,
      ipv6: false,
      validated: false,
      metered: false,
      generation: 2,
    );
    await tester.tap(find.byTooltip('Refresh network status'));
    await tester.pumpAndSettle();
    expect(find.text('No default network'), findsOneWidget);
    expect(find.textContaining('12345'), findsNothing);
  });

  testWidgets('a network switch during resolution rejects the old result', (
    tester,
  ) async {
    final api = FakeDiscovery()..switchDuringProbe = true;
    await openDiagnostics(tester, api);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.text('Mobile data · IPv6'), findsOneWidget);
    expect(find.text('Not validated · Metered'), findsOneWidget);
    expect(find.text('Network changed. Check again.'), findsOneWidget);
    expect(find.textContaining('12345'), findsNothing);
  });
  testWidgets('a resumed screen reports notification stop without restarting', (
    tester,
  ) async {
    final api = FakeDiscovery()..ticks = 7;
    await openDiagnostics(tester, api);
    await tester.pump();
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    api
      ..ticks = -1
      ..reason = TimerReason.notificationStop;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text('Stopped from notification'), findsOneWidget);
    expect(api.ticks, -1);
  });

  testWidgets('polling observes the native timeout', (tester) async {
    final api = FakeDiscovery()..ticks = 89;
    await openDiagnostics(tester, api);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text('Running · 89 ticks'), findsOneWidget);
    api
      ..ticks = -1
      ..reason = TimerReason.timeout;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('Time limit reached'), findsOneWidget);
  });
  testWidgets('timer restores existing state and stops on request', (
    tester,
  ) async {
    final api = FakeDiscovery()..ticks = 11;
    await openDiagnostics(tester, api);
    await tester.pump();
    expect(find.text('Running · 11 ticks'), findsOneWidget);
    await tester.ensureVisible(find.text('Stop timer'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Stop timer'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 300));
    expect(find.text('Stopped'), findsOneWidget);
    expect(api.ticks, -1);
    expect(find.text('Stopped in app'), findsOneWidget);
  });
  testWidgets('inconclusive reports never display a port', (tester) async {
    final api = FakeDiscovery();
    await openDiagnostics(tester, api);
    final cases = {
      DiscoveryReport(coreVersion: 'test-core', seen: 0, resolved: false):
          'No service seen',
      DiscoveryReport(coreVersion: 'test-core', seen: 1, resolved: false):
          'Could not resolve',
      DiscoveryReport(coreVersion: 'test-core', seen: 1, resolved: true):
          'No local address match',
      DiscoveryReport(
        coreVersion: 'test-core',
        seen: 2,
        resolved: true,
        localPort: 12345,
      ): 'Multiple announcements',
    };
    for (final entry in cases.entries) {
      api.report = entry.key;
      await tester.tap(find.text('Check debugging discovery'));
      await tester.pumpAndSettle();
      expect(find.textContaining(entry.value), findsOneWidget);
      expect(find.textContaining('12345'), findsNothing);
    }
  });

  testWidgets('discovery only runs after a tap and recovers from errors', (
    tester,
  ) async {
    await openDiagnostics(tester, FakeDiscovery());
    expect(find.text('Not tested'), findsOneWidget);
    await tester.tap(find.byType(OutlinedButton));
    await tester.pumpAndSettle();
    expect(find.textContaining('Discovery failed'), findsOneWidget);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Rust core · test-core'), findsOneWidget);
    expect(
      find.textContaining('Local address match · port 12345'),
      findsOneWidget,
    );
  });

  testWidgets('in-app approval shows the host key and approves', (
    tester,
  ) async {
    final pin = List.filled(44, 'ab').join();
    final api = FakeDiscovery()..pendingApprovalPin = pin;
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(find.text('Host approval requested'), findsOneWidget);
    expect(find.text(pin), findsOneWidget);
    await tester.tap(find.text('Approve'));
    await tester.pumpAndSettle();
    expect(api.approveCalls, 1);
    expect(find.text('Host approval requested'), findsNothing);
    expect(find.text('Host request approved.'), findsOneWidget);
  });

  testWidgets('in-app approval can deny a host request', (tester) async {
    final pin = List.filled(44, 'cd').join();
    final api = FakeDiscovery()..pendingApprovalPin = pin;
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Deny'));
    await tester.pumpAndSettle();
    expect(api.denyCalls, 1);
    expect(api.approveCalls, 0);
    expect(find.text('Host approval requested'), findsNothing);
    expect(find.text('Host request denied.'), findsOneWidget);
  });

  testWidgets(
    'wireless debugging guidance opens settings and clears on return',
    (tester) async {
      final api = FakeDiscovery()
        ..wirelessState = WirelessDebuggingState.disabled;
      await tester.pumpWidget(ProbeApp(api: api));
      await tester.pumpAndSettle();
      expect(find.text('Wireless debugging is off'), findsOneWidget);
      await tester.ensureVisible(find.text('Open Wireless debugging'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('Open Wireless debugging'));
      await tester.pumpAndSettle();
      expect(api.openWirelessSettingsCalls, 1);
      api.wirelessState = WirelessDebuggingState.enabled;
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pumpAndSettle();
      expect(find.text('Wireless debugging is off'), findsNothing);
      expect(find.textContaining('Wireless debugging is on'), findsOneWidget);
    },
  );

  testWidgets('wireless settings launch failure shows manual guidance', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..wirelessState = WirelessDebuggingState.disabled
      ..openWirelessSettingsResult = false;
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.text('Open Wireless debugging'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Open Wireless debugging'));
    await tester.pumpAndSettle();
    expect(api.openWirelessSettingsCalls, 1);
    expect(
      find.textContaining('Could not open Wireless debugging settings'),
      findsOneWidget,
    );
  });

  testWidgets('zero debugging announcements prompt for wireless debugging', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..report = DiscoveryReport(
        coreVersion: 'test-core',
        seen: 0,
        resolved: false,
      );
    await openDiagnostics(tester, api);
    expect(find.text('Open Wireless debugging'), findsNothing);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.text('Wireless debugging is not advertising'), findsOneWidget);
    expect(find.text('Open Wireless debugging'), findsOneWidget);
    await tester.ensureVisible(find.text('Open Wireless debugging'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Open Wireless debugging'));
    await tester.pumpAndSettle();
    expect(api.openWirelessSettingsCalls, 1);
    api.report = DiscoveryReport(
      coreVersion: 'test-core',
      seen: 1,
      resolved: true,
      localPort: 12345,
    );
    await tester.drag(find.byType(ListView), const Offset(0, 800));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    expect(find.text('Open Wireless debugging'), findsNothing);
  });

  testWidgets('ADB daemon status shows running and updates on resume', (
    tester,
  ) async {
    final api = FakeDiscovery();
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(find.text('ADB daemon · Running · port 23456'), findsOneWidget);
    expect(api.adbdStatusCalls, greaterThan(0));
    api.adbdStatusValue = AdbdStatus(
      state: AdbdState.stopped,
      port: 5555,
      localTcp: true,
    );
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text('ADB daemon · Not running'), findsOneWidget);
    expect(
      find.text('Saved local TCP endpoint did not respond.'),
      findsOneWidget,
    );
  });

  testWidgets('debugging discovery updates the ADB daemon status', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..adbdStatusValue = AdbdStatus(state: AdbdState.unknown, localTcp: false);
    await openDiagnostics(tester, api);
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(find.text('ADB daemon · Running · port 12345'), findsOneWidget);
    await tester.tap(find.text('Open diagnostics'));
    await tester.pumpAndSettle();
    api.report = DiscoveryReport(
      coreVersion: 'test-core',
      seen: 0,
      resolved: false,
    );
    await tester.tap(find.text('Check debugging discovery'));
    await tester.pumpAndSettle();
    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.drag(find.byType(ListView), const Offset(0, -400));
    await tester.pumpAndSettle();
    expect(find.text('ADB daemon · Not running'), findsOneWidget);
  });

  testWidgets('settings shows the wireless debugging prompt', (tester) async {
    final api = FakeDiscovery()
      ..wirelessState = WirelessDebuggingState.disabled;
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    expect(find.text('Wireless debugging is off'), findsOneWidget);
    expect(find.text('Open Wireless debugging'), findsOneWidget);
  });

  testWidgets('working tcpip suppresses the wireless debugging prompt', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..wirelessState = WirelessDebuggingState.disabled
      ..adbdStatusValue = AdbdStatus(
        state: AdbdState.running,
        port: 5555,
        localTcp: true,
      );
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(find.text('Wireless debugging is off'), findsNothing);
    expect(find.text('Open Wireless debugging'), findsNothing);
    await tester.tap(find.text('Settings'));
    await tester.pumpAndSettle();
    expect(find.text('Open Wireless debugging'), findsNothing);
    await tester.tap(find.text('Diagnostics'));
    await tester.pumpAndSettle();
    expect(find.text('Open Wireless debugging'), findsNothing);

    api.adbdStatusValue = AdbdStatus(
      state: AdbdState.stopped,
      port: 5555,
      localTcp: true,
    );
    await tester.pageBack();
    await tester.pumpAndSettle();
    await tester.tap(find.text('Home'));
    await tester.pumpAndSettle();
    await tester.ensureVisible(find.byTooltip('Refresh ADB daemon status'));
    await tester.pumpAndSettle();
    await tester.tap(find.byTooltip('Refresh ADB daemon status'));
    await tester.pumpAndSettle();
    expect(find.text('Wireless debugging is off'), findsOneWidget);
    expect(find.text('Open Wireless debugging'), findsOneWidget);
  });

  testWidgets(
    'missing wireless advertisements do not prompt while tcpip works',
    (tester) async {
      final api = FakeDiscovery()
        ..adbdStatusValue = AdbdStatus(
          state: AdbdState.running,
          port: 5555,
          localTcp: true,
        )
        ..report = DiscoveryReport(
          coreVersion: 'test-core',
          seen: 0,
          resolved: false,
        );
      await openDiagnostics(tester, api);
      await tester.tap(find.text('Check debugging discovery'));
      await tester.pumpAndSettle();
      expect(find.textContaining('No service seen.'), findsOneWidget);
      expect(find.text('Wireless debugging is not advertising'), findsNothing);
      expect(find.text('Open Wireless debugging'), findsNothing);
    },
  );

  testWidgets('device agent shows connection state and refreshes', (
    tester,
  ) async {
    final api = FakeDiscovery()..agentPhase = DeviceAgentPhase.connected;
    await openSettings(tester, api);
    expect(find.text('Connected'), findsOneWidget);
    expect(find.text('Stop'), findsOneWidget);
    api.agentPhase = DeviceAgentPhase.reconnecting;
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(find.text('Offline · reconnecting…'), findsOneWidget);
    api.agentPhase = DeviceAgentPhase.stopped;
    await tester.pump(const Duration(seconds: 1));
    await tester.pump();
    expect(find.text('Stopped'), findsOneWidget);
    expect(find.text('Start'), findsOneWidget);
  });

  testWidgets('enrollment QR deep link enrolls and opens settings', (
    tester,
  ) async {
    final bootstrap = jsonEncode({
      'enroll': 'relay.example:17444',
      'token': 'ab',
    });
    final encoded = base64Url
        .encode(gzip.encode(utf8.encode(bootstrap)))
        .replaceAll('=', '');
    final api = FakeDiscovery()
      ..pendingEnrollmentLink = 'adbwire://enroll?d=$encoded';
    await tester.pumpWidget(ProbeApp(api: api));
    await tester.pumpAndSettle();
    expect(api.enrollBootstrapCalls, 1);
    expect(find.text('Scan enrollment QR'), findsOneWidget);
    expect(
      find.text('Device enrolled. Start the device agent in Settings.'),
      findsOneWidget,
    );
  });

  test('enrollment QR decoding rejects invalid payloads', () {
    expect(decodeEnrollmentPayload('not-a-link'), isNull);
    expect(decodeEnrollmentPayload('adbwire://enroll?d=@@@'), isNull);
    expect(
      decodeEnrollmentPayload(
        'adbwire://enroll?d=${base64Url.encode(utf8.encode('not gzip'))}',
      ),
      isNull,
    );
  });

  testWidgets('update check shows release and requires confirmation', (
    tester,
  ) async {
    final api = FakeDiscovery();
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([
        releaseFixture(tag: 'v0.0.2-dev', body: 'Release highlights'),
      ]),
    );
    await openSettings(tester, api, updates: UpdateService(fetcher: fetcher));
    expect(find.textContaining('Installed 0.0.1'), findsOneWidget);
    expect(fetcher.calls, 0);
    await tester.tap(find.text('Check'));
    await tester.pumpAndSettle();
    expect(find.textContaining('v0.0.2-dev available'), findsOneWidget);
    expect(find.textContaining('151.7 MB'), findsOneWidget);
    await tester.tap(find.text('Update'));
    await tester.pumpAndSettle();
    expect(find.text('Install v0.0.2-dev?'), findsOneWidget);
    expect(find.text('Release highlights'), findsOneWidget);
    await tester.tap(find.text('Cancel'));
    await tester.pumpAndSettle();
    expect(api.installCalls, 0);
    await tester.tap(find.text('Update'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Download and install'));
    await tester.pumpAndSettle();
    expect(api.installCalls, 1);
    expect(api.installTag, 'v0.0.2-dev');
    expect(api.installAsset, 'adbwire-android-arm64-debug.apk');
    expect(api.installSha256, testSha256);
    expect(api.installSize, 159118333);
    expect(find.textContaining('Android installer opened'), findsOneWidget);
  });

  testWidgets('update check reports up to date and unavailable states', (
    tester,
  ) async {
    final api = FakeDiscovery();
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.1-dev')]),
    );
    await openSettings(tester, api, updates: UpdateService(fetcher: fetcher));
    await tester.tap(find.text('Check'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Up to date'), findsOneWidget);
    expect(find.text('Update'), findsNothing);
    fetcher
      ..body = null
      ..error = const FormatException('offline');
    await tester.tap(find.text('Check'));
    await tester.pumpAndSettle();
    expect(find.textContaining('Update check unavailable'), findsOneWidget);
    expect(find.text('Retry'), findsOneWidget);
  });

  testWidgets('missing install permission offers Android settings', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..installResult = UpdateInstallResult.permissionRequired;
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.2-dev')]),
    );
    await checkUpdateInSettings(tester, api, fetcher);
    await tester.tap(find.text('Update'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Download and install'));
    await tester.pumpAndSettle();
    expect(find.text('Allow app installs'), findsOneWidget);
    await tester.tap(find.text('Open settings'));
    await tester.pumpAndSettle();
    expect(api.openInstallSettingsCalls, 1);
  });

  testWidgets('update download reports native progress and failures', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..waitingInstall = Completer<UpdateInstallResult>();
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.2-dev')]),
    );
    await checkUpdateInSettings(tester, api, fetcher);
    await tester.tap(find.text('Update'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Download and install'));
    await tester.pump();
    final events = tester.state(find.byType(DiscoveryPage)) as UpdateEvents;
    events.progress(80 * 1024 * 1024, 159118333);
    await tester.pump();
    expect(find.textContaining('Downloading'), findsOneWidget);
    expect(find.byType(LinearProgressIndicator), findsOneWidget);
    api.waitingInstall!.complete(UpdateInstallResult.checksumFailed);
    await tester.pumpAndSettle();
    expect(find.text('Update failed SHA-256 verification.'), findsOneWidget);
  });

  testWidgets('versionNotNewer and download failures are honest', (
    tester,
  ) async {
    final api = FakeDiscovery()
      ..installResult = UpdateInstallResult.versionNotNewer;
    final fetcher = FakeReleaseFetcher(
      body: releasesJson([releaseFixture(tag: 'v0.0.2-dev')]),
    );
    await checkUpdateInSettings(tester, api, fetcher);
    await tester.tap(find.text('Update'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('Download and install'));
    await tester.pumpAndSettle();
    expect(
      find.text('This release does not contain a newer adbwire build.'),
      findsOneWidget,
    );
  });
}
