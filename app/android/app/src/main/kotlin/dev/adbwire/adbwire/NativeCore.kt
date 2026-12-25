package dev.adbwire.adbwire

internal object NativeCore {
    init {
        System.loadLibrary("adbwire")
    }

    external fun version(): String
    external fun demo(action: Int, revision: Long, elapsedMs: Long): LongArray?
    external fun enrollDevice(bootstrapPath: String): Boolean
    external fun startDeviceAgent(configPath: String, connector: LocalAdbConnector): Boolean
    external fun stopDeviceAgent(): Boolean
    external fun deviceAgentRunning(): Boolean
    external fun deviceAgentState(): Int
    external fun deviceAgentLastError(): String
    external fun deviceAgentPendingApproval(): String
    external fun deviceAgentApproveHost(): Boolean
    external fun deviceAgentDenyHost(): Boolean
    external fun pairedHosts(configPath: String): String?
    external fun setHostPolicy(configPath: String, pinHex: String, policy: Int): Boolean
    external fun startTimer(): Boolean
    external fun timerTicks(): Long
    external fun stopTimer()

    external fun matchesLocal(
        candidate: ByteArray,
        scope: Int,
        port: Int,
        assigned: ByteArray,
        interfaceIndex: Int
    ): Boolean
}
