package dev.adbwire.adbwire

import dev.adbwire.adbwire.Models.*
import java.io.File
import org.json.JSONArray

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

    fun pairedHosts(configFile: File): List<PairedHost>? {
        val raw = NativeCore.pairedHosts(configFile.absolutePath) ?: return null
        return try {
            val array = JSONArray(raw)
            val hosts = ArrayList<PairedHost>(array.length())
            for (index in 0 until array.length()) {
                val item = array.getJSONObject(index)
                val policy = when (item.getString("policy")) {
                    "ask" -> HostPolicy.ASK
                    "allowWhileRunning" -> HostPolicy.ALLOW_WHILE_RUNNING
                    "blocked" -> HostPolicy.BLOCKED
                    else -> return null
                }
                val pinHex = item.getString("pinHex")
                val fingerprint = item.getString("fingerprint")
                if (pinHex.isEmpty() || fingerprint.isEmpty()) return null
                hosts.add(
                    PairedHost(
                        pinHex,
                        fingerprint,
                        policy,
                        item.getLong("lastApprovedAt")
                    )
                )
            }
            hosts
        } catch (_: Exception) {
            null
        }
    }

    fun setHostPolicy(configFile: File, pinHex: String, policy: HostPolicy): Boolean =
        NativeCore.setHostPolicy(configFile.absolutePath, pinHex, policy.ordinal)
}
