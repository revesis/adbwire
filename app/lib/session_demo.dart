import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'discovery.g.dart';

/// Only the isolated Rust rehearsal supplies state. No network or real trust.
class SessionDemo extends StatefulWidget {
  const SessionDemo({super.key, required this.api});
  final DiscoveryApi api;

  @override
  State<SessionDemo> createState() => _SessionDemoState();
}

class _SessionDemoState extends State<SessionDemo> with WidgetsBindingObserver {
  DemoSnapshot? snapshot;
  Timer? timer;
  int epoch = 0;
  bool failed = false;
  bool sending = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    update();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    timer?.cancel();
    epoch++;
    setState(() {
      snapshot = null;
      sending = false;
    });
    if (state == AppLifecycleState.resumed) update();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    timer?.cancel();
    unawaited(leave(widget.api));
    super.dispose();
  }

  static Future<void> leave(DiscoveryApi api) async {
    try {
      await api.demo(DemoAction.leave, 0);
    } catch (_) {
      // The engine may have already detached. No application grant exists.
    }
  }

  Future<void> update([DemoAction action = DemoAction.read]) async {
    if (sending) return;
    timer?.cancel();
    final current = ++epoch;
    if (action != DemoAction.read) setState(() => sending = true);
    try {
      final next = await widget.api
          .demo(action, snapshot?.revision ?? 0)
          .timeout(const Duration(seconds: 2));
      if (!mounted || epoch != current) return;
      setState(() {
        snapshot = next;
        sending = false;
        failed = false;
      });
      if (next.phase == DemoPhase.pending || next.phase == DemoPhase.active) {
        timer = Timer(const Duration(seconds: 1), update);
      }
    } catch (_) {
      if (!mounted || epoch != current) return;
      setState(() {
        snapshot = null;
        failed = true;
        sending = false;
      });
    }
  }

  Widget button(DemoAction action, String text, {bool primary = false}) {
    final callback = sending ? null : () => update(action);
    return primary
        ? FilledButton(onPressed: callback, child: Text(text))
        : OutlinedButton(onPressed: callback, child: Text(text));
  }

  @override
  Widget build(BuildContext context) {
    final phase = snapshot?.phase;
    final remaining = snapshot?.remaining;
    final title = switch (phase) {
      DemoPhase.idle => 'No request',
      DemoPhase.pending => 'Approval requested · ${remaining}s left',
      DemoPhase.active => 'Simulated session · ${remaining}s left',
      DemoPhase.denied => 'Request denied',
      DemoPhase.disconnected => 'Session disconnected',
      DemoPhase.revoked => 'Demo trust revoked',
      DemoPhase.expired => 'Time limit reached',
      DemoPhase.cancelled => 'Practice session cancelled',
      null => failed ? 'Practice unavailable' : 'Checking…',
    };
    return Scaffold(
      appBar: AppBar(title: const Text('Practice approval')),
      body: ListView(
        padding: const EdgeInsets.all(20),
        children: [
          const Text(
            'Offline simulation only. No host is connected and no ADB access is granted.',
          ),
          const SizedBox(height: 16),
          Card(
            child: Padding(
              padding: const EdgeInsets.all(16),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    'Example workstation',
                    style: Theme.of(context).textTheme.titleMedium,
                  ),
                  const Text('Wireless debugging · Ask every time'),
                  const SizedBox(height: 12),
                  const Text('Example fingerprint · SHA-256'),
                  Text(
                    'a5' * 32,
                    style: const TextStyle(fontFamily: 'monospace'),
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 20),
          Text(title, style: Theme.of(context).textTheme.titleLarge),
          const SizedBox(height: 12),
          if (phase == DemoPhase.pending) ...[
            const Text(
              'A real approval would allow full native ADB capabilities, not read-only access. Verify the host fingerprint first.',
            ),
            const SizedBox(height: 12),
            button(DemoAction.deny, 'Deny'),
            button(
              DemoAction.approve,
              'Approve demo for 60 seconds',
              primary: true,
            ),
          ] else if (phase == DemoPhase.active)
            button(DemoAction.disconnect, 'Disconnect demo', primary: true)
          else if (phase == DemoPhase.revoked)
            button(DemoAction.reset, 'Reset demo trust')
          else if (phase != null)
            button(DemoAction.request, 'Simulate request', primary: true)
          else if (failed)
            button(DemoAction.read, 'Retry status'),
          if (phase != null && phase != DemoPhase.revoked)
            button(DemoAction.revoke, 'Revoke demo trust'),
          const SizedBox(height: 12),
          const Text(
            'Leaving this screen or pausing the app cancels pending and active demos. Demo trust is not saved to disk.',
          ),
        ],
      ),
    );
  }
}
