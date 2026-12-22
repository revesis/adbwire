package dev.adbwire.adbwire

import java.io.File

internal object DeviceAgent {
    fun start(configFile: File, connector: LocalAdbConnector): Boolean =
        NativeCore.startDeviceAgent(configFile.absolutePath, connector)

    fun stop(): Boolean = NativeCore.stopDeviceAgent()

    fun isRunning(): Boolean = NativeCore.deviceAgentRunning()

    fun lastError(): String = NativeCore.deviceAgentLastError()
}
