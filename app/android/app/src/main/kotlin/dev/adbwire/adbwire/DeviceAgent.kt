package dev.adbwire.adbwire

import java.io.File

internal object DeviceAgent {
    fun enroll(bootstrapFile: File): Boolean =
        NativeCore.enrollDevice(bootstrapFile.absolutePath)

    fun start(configFile: File, connector: LocalAdbConnector): Boolean =
        NativeCore.startDeviceAgent(configFile.absolutePath, connector)

    fun stop(): Boolean = NativeCore.stopDeviceAgent()

    fun isRunning(): Boolean = NativeCore.deviceAgentRunning()

    fun lastError(): String = NativeCore.deviceAgentLastError()

    fun pendingApproval(): String? = NativeCore.deviceAgentPendingApproval().takeIf { it.isNotEmpty() }

    fun approveHost(): Boolean = NativeCore.deviceAgentApproveHost()

    fun denyHost(): Boolean = NativeCore.deviceAgentDenyHost()
}
