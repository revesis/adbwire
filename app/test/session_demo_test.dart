import 'dart:async';

import 'package:adbwire/discovery.g.dart';
import 'package:adbwire/main.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'discovery_test.dart' show FakeDiscovery;

class DemoApi extends FakeDiscovery {
  final actions = <DemoAction>[];
  int revision = 1;
  DemoPhase phase = DemoPhase.idle;
  Completer<DemoSnapshot>? delayed;
  bool fail = false;

  @override
  Future<DemoSnapshot> demo(DemoAction action, int revision) async {
    actions.add(action);
    if (fail) throw StateError('unavailable');
    if (action == DemoAction.read && delayed != null) return delayed!.future;
    if (action != DemoAction.read && action != DemoAction.leave) {
      expect(revision, this.revision);
      this.revision++;
    }
    phase = switch (action) {
      DemoAction.request => DemoPhase.pending,
      DemoAction.approve => DemoPhase.active,
      DemoAction.deny => DemoPhase.denied,
      DemoAction.disconnect => DemoPhase.disconnected,
      DemoAction.revoke => DemoPhase.revoked,
      DemoAction.reset => DemoPhase.idle,
      DemoAction.read || DemoAction.leave => phase,
    };
    return DemoSnapshot(
      phase: phase,
      revision: this.revision,
      remaining: phase == DemoPhase.pending ? 20 : 60,
    );
  }
}

Future<void> tap(WidgetTester tester, String label) async {
  final target = find.text(label);
  await tester.ensureVisible(target);
  await tester.pumpAndSettle();
  await tester.tap(target);
  await tester.pumpAndSettle();
}

Future<void> open(WidgetTester tester, DemoApi api) async {
  await tester.pumpWidget(ProbeApp(api: api));
  await tester.pumpAndSettle();
  await tap(tester, 'Devices');
  await tap(tester, 'Practice session approval');
}

void main() {
  testWidgets('explicit decisions, disconnect and revocation are demo-only', (
    tester,
  ) async {
    final api = DemoApi();
    await open(tester, api);
    expect(api.actions, [DemoAction.read]);
    expect(find.textContaining('Offline simulation only'), findsOneWidget);
    expect(find.text('a5' * 32), findsOneWidget);
    await tap(tester, 'Simulate request');
    expect(find.textContaining('full native ADB'), findsOneWidget);
    await tap(tester, 'Deny');
    expect(find.text('Request denied'), findsOneWidget);
    await tap(tester, 'Simulate request');
    await tap(tester, 'Approve demo for 60 seconds');
    expect(find.text('Simulated session · 60s left'), findsOneWidget);
    await tap(tester, 'Disconnect demo');
    expect(find.text('Session disconnected'), findsOneWidget);
    await tap(tester, 'Revoke demo trust');
    expect(find.text('Simulate request'), findsNothing);
    await tap(tester, 'Reset demo trust');
    expect(find.text('No request'), findsOneWidget);
    await tester.pageBack();
    await tester.pumpAndSettle();
    expect(api.actions.last, DemoAction.leave);
    expect(find.text('No paired hosts'), findsOneWidget);
    expect(api.tcpCalls, 0);
    expect(api.discoveryCalls, 0);
  });

  testWidgets('polling observes native expiry and stops offering approval', (
    tester,
  ) async {
    final api = DemoApi();
    await open(tester, api);
    await tap(tester, 'Simulate request');
    api.phase = DemoPhase.expired;
    await tester.pump(const Duration(seconds: 1));
    await tester.pumpAndSettle();
    expect(find.text('Time limit reached'), findsOneWidget);
    expect(find.text('Deny'), findsNothing);
    expect(api.actions, isNot(contains(DemoAction.approve)));
  });

  testWidgets('old poll cannot restore an active grant after pause', (
    tester,
  ) async {
    final api = DemoApi()..phase = DemoPhase.active;
    await open(tester, api);
    final late = Completer<DemoSnapshot>();
    api.delayed = late;
    await tester.pump(const Duration(seconds: 1));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.paused);
    api
      ..phase = DemoPhase.cancelled
      ..delayed = null;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    late.complete(
      DemoSnapshot(phase: DemoPhase.active, revision: 1, remaining: 30),
    );
    await tester.pumpAndSettle();
    expect(find.text('Practice session cancelled'), findsOneWidget);
    expect(find.text('Disconnect demo'), findsNothing);
  });

  testWidgets('failure clears stale controls and retry reads only', (
    tester,
  ) async {
    final api = DemoApi()..fail = true;
    await open(tester, api);
    expect(find.text('Practice unavailable'), findsOneWidget);
    expect(find.text('Simulate request'), findsNothing);
    api.fail = false;
    await tap(tester, 'Retry status');
    expect(api.actions, [DemoAction.read, DemoAction.read]);
  });
}
