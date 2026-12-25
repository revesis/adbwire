package dev.adbwire.adbwire

import java.io.File

internal object DeviceAgent {
    fun enroll(bootstrapFile: File): Boolean =
        NativeCore.enrollDevice(bootstrapFile.absolutePath)

    fun start(configFile: File, connector: LocalAdbConnector): Boolean =
        NativeCore.startDeviceAgent(configFile.absolutePath, connector)

    fun stop(): Boolean = NativeCore.stopDeviceAgent()

    fun isRunning(): Boolean = NativeCore.deviceAgentRunning()

    fun status(): DeviceAgentStatus = when (NativeCore.deviceAgentState()) {
        1 -> DeviceAgentStatus(DeviceAgentPhase.CONNECTING)
        2 -> DeviceAgentStatus(DeviceAgentPhase.CONNECTED)
        3 -> DeviceAgentStatus(DeviceAgentPhase.RECONNECTING)
        4 -> DeviceAgentStatus(DeviceAgentPhase.FAILED)
        else -> DeviceAgentStatus(DeviceAgentPhase.STOPPED)
    }

    fun lastError(): String = NativeCore.deviceAgentLastError()

    fun pendingApproval(): String? = NativeCore.deviceAgentPendingApproval().takeIf { it.isNotEmpty() }

    fun approveHost(): Boolean = NativeCore.deviceAgentApproveHost()

    fun denyHost(): Boolean = NativeCore.deviceAgentDenyHost()
}
