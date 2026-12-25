import 'package:pigeon/pigeon.dart';

@ConfigurePigeon(
  PigeonOptions(
    dartOut: 'lib/discovery.g.dart',
    kotlinOut: 'android/app/src/main/kotlin/dev/adbwire/adbwire/Discovery.g.kt',
    kotlinOptions: KotlinOptions(package: 'dev.adbwire.adbwire'),
  ),
)
class DiscoveryReport {
  DiscoveryReport({
    required this.seen,
    required this.resolved,
    this.localPort,
    required this.coreVersion,
  });
  String coreVersion;
  int seen;
  bool resolved;
  int? localPort;
}

enum TcpResult { connected, stale, refused, timeout, denied, failed }

enum DemoAction {
  read,
  request,
  approve,
  deny,
  disconnect,
  revoke,
  reset,
  leave,
}

enum DemoPhase {
  idle,
  pending,
  active,
  denied,
  disconnected,
  revoked,
  expired,
  cancelled,
}

class DemoSnapshot {
  DemoSnapshot({
    required this.phase,
    required this.revision,
    required this.remaining,
  });
  DemoPhase phase;
  int revision;
  int remaining;
}

enum TimerPhase { stopped, starting, running, stopping, failed }

enum TimerReason {
  none,
  appStop,
  notificationStop,
  timeout,
  systemStop,
  notificationsDisabled,
  startRejected,
  nativeFailure,
}

class TimerSnapshot {
  TimerSnapshot({
    required this.phase,
    required this.reason,
    required this.ticks,
  });
  TimerPhase phase;
  TimerReason reason;
  int ticks;
}

enum LinkType { offline, wifi, cellular, ethernet, vpn, other }

enum WirelessDebuggingState { enabled, disabled, unknown }

enum AdbdState { running, stopped, unknown }

enum DeviceAgentPhase { stopped, connecting, connected, reconnecting, failed }

enum HostPolicy { ask, allowWhileRunning, blocked }

enum UpdateInstallResult {
  started,
  permissionRequired,
  insufficientStorage,
  downloadFailed,
  checksumFailed,
  packageInvalid,
  versionNotNewer,
  signatureMismatch,
  installFailed,
}

class AdbdStatus {
  AdbdStatus({required this.state, this.port, required this.localTcp});
  AdbdState state;
  int? port;
  bool localTcp;
}

class DeviceAgentStatus {
  DeviceAgentStatus({required this.phase});
  DeviceAgentPhase phase;
}

class PairedHost {
  PairedHost({
    required this.pinHex,
    required this.fingerprint,
    required this.policy,
    required this.lastApprovedAt,
  });
  String pinHex;
  String fingerprint;
  HostPolicy policy;
  int lastApprovedAt;
}

class NetworkSnapshot {
  NetworkSnapshot({
    required this.link,
    required this.ipv4,
    required this.ipv6,
    required this.validated,
    required this.metered,
    required this.generation,
  });
  LinkType link;
  bool ipv4;
  bool ipv6;
  bool validated;
  bool metered;
  int generation;
}

@FlutterApi()
abstract class NetworkEvents {
  // Null means observation failed, not that Android reported an offline link.
  void changed(NetworkSnapshot? snapshot);
}

@FlutterApi()
abstract class ApprovalEvents {
  // Null means no host approval request is currently pending.
  void approvalChanged(String? pin);
}

@FlutterApi()
abstract class EnrollmentEvents {
  // Signals that a deep-link enrollment request is waiting to be consumed.
  void linkChanged(String? link);
}

@FlutterApi()
abstract class UpdateEvents {
  void progress(int downloaded, int total);
}

@HostApi()
abstract class DiscoveryApi {
  @async
  DiscoveryReport discover(bool pairing);

  @async
  TcpResult checkLocalDebugging();

  DemoSnapshot demo(DemoAction action, int revision);

  void startTimer();
  void stopTimer();
  TimerSnapshot timerSnapshot();
  @async
  bool importBootstrap();
  @async
  bool enrollDevice();
  @async
  bool enrollBootstrapText(String text);
  String takePendingEnrollmentLink();
  bool startDeviceAgent();
  String deviceAgentStartHint();
  void stopDeviceAgent();
  bool deviceAgentRunning();
  DeviceAgentStatus deviceAgentState();
  String deviceAgentPendingApproval();
  bool approveDeviceAgentHost();
  bool denyDeviceAgentHost();
  List<PairedHost> pairedHosts();
  bool setHostPolicy(String pinHex, HostPolicy policy);
  NetworkSnapshot networkSnapshot();
  WirelessDebuggingState wirelessDebuggingState();
  bool openWirelessDebuggingSettings();
  @async
  AdbdStatus adbdStatus();
  String readTheme();
  void saveTheme(String mode);
  String buildInfo();
  String appVersion();
  @async
  UpdateInstallResult installUpdate(
    String tag,
    String assetName,
    String sha256,
    int expectedSize,
  );
  bool openInstallPermissionSettings();
}
