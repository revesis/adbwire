package dev.adbwire.adbwire;

/** JNI entry points of crates/android. Names and signatures are the native contract. */
final class NativeCore {
    static {
        System.loadLibrary("adbwire");
    }

    private NativeCore() {}

    static native String version();
    static native long[] demo(int action, long revision, long elapsedMs);
    static native boolean enrollDevice(String bootstrapPath);
    static native boolean startDeviceAgent(String configPath, LocalAdbConnector connector);
    static native boolean stopDeviceAgent();
    static native boolean deviceAgentRunning();
    static native int deviceAgentState();
    static native String deviceAgentLastError();
    static native String deviceAgentPendingApproval();
    static native boolean deviceAgentApproveHost();
    static native boolean deviceAgentDenyHost();
    static native String pairedHosts(String configPath);
    static native boolean setHostPolicy(String configPath, String pinHex, int policy);
    static native boolean startTimer();
    static native long timerTicks();
    static native void stopTimer();
    static native boolean matchesLocal(
            byte[] candidate, int scope, int port, byte[] assigned, int interfaceIndex);
}
