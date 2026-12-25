package dev.adbwire.adbwire;

/** Value types shared by the UI and the platform code. */
public final class Models {
    private Models() {}

    public enum TcpResult { CONNECTED, STALE, REFUSED, TIMEOUT, DENIED, FAILED }

    // Ordinals of DemoAction, DemoPhase and HostPolicy are the JNI values. Do not reorder.
    public enum DemoAction { READ, REQUEST, APPROVE, DENY, DISCONNECT, REVOKE, RESET, LEAVE }

    public enum DemoPhase { IDLE, PENDING, ACTIVE, DENIED, DISCONNECTED, REVOKED, EXPIRED, CANCELLED }

    public enum HostPolicy { ASK, ALLOW_WHILE_RUNNING, BLOCKED }

    public enum TimerPhase { STOPPED, STARTING, RUNNING, STOPPING, FAILED }

    public enum TimerReason {
        NONE, APP_STOP, NOTIFICATION_STOP, TIMEOUT, SYSTEM_STOP,
        NOTIFICATIONS_DISABLED, START_REJECTED, NATIVE_FAILURE
    }

    public enum LinkType { OFFLINE, WIFI, CELLULAR, ETHERNET, VPN, OTHER }

    public enum WirelessDebuggingState { ENABLED, DISABLED, UNKNOWN }

    public enum AdbdState { RUNNING, STOPPED, UNKNOWN }

    public enum DeviceAgentPhase {
        STOPPED, CONNECTING, CONNECTED, RECONNECTING, FAILED;

        public boolean active() {
            return this == CONNECTING || this == CONNECTED || this == RECONNECTING;
        }
    }

    public enum UpdateInstallResult {
        STARTED, PERMISSION_REQUIRED, INSUFFICIENT_STORAGE, DOWNLOAD_FAILED, CHECKSUM_FAILED,
        PACKAGE_INVALID, VERSION_NOT_NEWER, SIGNATURE_MISMATCH, INSTALL_FAILED
    }

    public record DiscoveryReport(String coreVersion, long seen, boolean resolved, Integer localPort) {}

    public record DemoSnapshot(DemoPhase phase, long revision, long remaining) {}

    public record TimerSnapshot(TimerPhase phase, TimerReason reason, long ticks) {}

    public record AdbdStatus(AdbdState state, Integer port, boolean localTcp) {}

    public record DeviceAgentStatus(DeviceAgentPhase phase) {}

    public record PairedHost(String pinHex, String fingerprint, HostPolicy policy, long lastApprovedAt) {}

    public record NetworkSnapshot(
            LinkType link, boolean ipv4, boolean ipv6, boolean validated, boolean metered, long generation) {}

    /** A platform failure with a stable code that is safe to show or map to text. */
    public static final class PlatformException extends RuntimeException {
        public final String code;

        public PlatformException(String code) {
            super(code);
            this.code = code;
        }
    }
}
