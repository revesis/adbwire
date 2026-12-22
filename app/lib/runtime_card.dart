import 'dart:async';

import 'package:material_ui/material_ui.dart';

import 'discovery.g.dart';

class RuntimeCard extends StatefulWidget {
  const RuntimeCard({required this.api, super.key});
  final DiscoveryApi api;

  @override
  State<RuntimeCard> createState() => _RuntimeCardState();
}

class _RuntimeCardState extends State<RuntimeCard> with WidgetsBindingObserver {
  Timer? poll;
  TimerSnapshot? snapshot;
  bool pending = false;
  bool unavailable = false;
  int revision = 0;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    refresh();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    poll?.cancel();
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    poll?.cancel();
    revision++;
    if (state == AppLifecycleState.resumed) refresh();
  }

  Future<void> refresh() async {
    final request = ++revision;
    poll?.cancel();
    try {
      final value = await widget.api.timerSnapshot();
      if (!mounted || request != revision) return;
      setState(() {
        snapshot = value;
        unavailable = false;
      });
      final delay = switch (value.phase) {
        TimerPhase.starting ||
        TimerPhase.stopping => const Duration(milliseconds: 200),
        TimerPhase.running => const Duration(seconds: 1),
        _ => null,
      };
      if (delay != null &&
          WidgetsBinding.instance.lifecycleState == AppLifecycleState.resumed) {
        poll = Timer(delay, refresh);
      }
    } catch (_) {
      if (mounted && request == revision) setState(() => unavailable = true);
    }
  }

  Future<void> toggle() async {
    poll?.cancel();
    revision++;
    setState(() => pending = true);
    try {
      if (!unavailable) {
        if (snapshot?.phase == TimerPhase.running) {
          await widget.api.stopTimer();
        } else {
          await widget.api.startTimer();
        }
      }
      if (mounted) await refresh();
    } catch (_) {
      if (mounted) setState(() => unavailable = true);
    } finally {
      if (mounted) setState(() => pending = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final phase = snapshot?.phase;
    final label = switch (phase) {
      TimerPhase.starting => 'Starting…',
      TimerPhase.stopping => 'Stopping…',
      TimerPhase.running => 'Running · ${snapshot!.ticks} ticks',
      TimerPhase.stopped => 'Stopped',
      TimerPhase.failed => 'Test failed',
      null => 'Checking…',
    };
    final reason = switch (snapshot?.reason) {
      TimerReason.appStop => 'Stopped in app',
      TimerReason.notificationStop => 'Stopped from notification',
      TimerReason.timeout => 'Time limit reached',
      TimerReason.systemStop => 'Stopped by Android',
      TimerReason.notificationsDisabled => 'Enable notifications and retry.',
      TimerReason.startRejected => 'Android rejected service startup.',
      TimerReason.nativeFailure => 'Rust runtime unavailable.',
      _ => null,
    };
    final busy =
        phase == null ||
        phase == TimerPhase.starting ||
        phase == TimerPhase.stopping;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text('Rust runtime', style: Theme.of(context).textTheme.titleLarge),
        const SizedBox(height: 8),
        const Text(
          'Local timer only. Leave the app and return to check progress. Stops after 90 seconds.',
        ),
        const SizedBox(height: 12),
        Text(unavailable ? 'Runtime status unavailable' : label),
        if (!unavailable && reason != null) Text(reason),
        FilledButton.tonal(
          onPressed: pending || (busy && !unavailable) ? null : toggle,
          child: Text(
            unavailable
                ? 'Retry status'
                : phase == TimerPhase.running
                ? 'Stop timer'
                : 'Start timer test',
          ),
        ),
      ],
    );
  }
}
