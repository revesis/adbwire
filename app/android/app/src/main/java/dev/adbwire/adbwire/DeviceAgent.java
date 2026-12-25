package dev.adbwire.adbwire;

import dev.adbwire.adbwire.Models.*;
import java.io.File;
import java.util.ArrayList;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Typed access to the process-wide native device agent. */
final class DeviceAgent {
    private DeviceAgent() {}

    static boolean enroll(File bootstrap) {
        return NativeCore.enrollDevice(bootstrap.getAbsolutePath());
    }

    static boolean start(File config, LocalAdbConnector connector) {
        return NativeCore.startDeviceAgent(config.getAbsolutePath(), connector);
    }

    static void stop() {
        NativeCore.stopDeviceAgent();
    }

    static boolean isRunning() {
        return NativeCore.deviceAgentRunning();
    }

    static DeviceAgentPhase phase() {
        return switch (NativeCore.deviceAgentState()) {
            case 1 -> DeviceAgentPhase.CONNECTING;
            case 2 -> DeviceAgentPhase.CONNECTED;
            case 3 -> DeviceAgentPhase.RECONNECTING;
            case 4 -> DeviceAgentPhase.FAILED;
            default -> DeviceAgentPhase.STOPPED;
        };
    }

    static String lastError() {
        return NativeCore.deviceAgentLastError();
    }

    /** The full key of the host waiting for approval, or null. */
    static String pendingApproval() {
        String pin = NativeCore.deviceAgentPendingApproval();
        return pin.isEmpty() ? null : pin;
    }

    static boolean approveHost() {
        return NativeCore.deviceAgentApproveHost();
    }

    static boolean denyHost() {
        return NativeCore.deviceAgentDenyHost();
    }

    /** Null means that host trust is unavailable, which is not the same as no hosts. */
    static List<PairedHost> pairedHosts(File config) {
        return parseHosts(NativeCore.pairedHosts(config.getAbsolutePath()));
    }

    static List<PairedHost> parseHosts(String json) {
        if (json == null) return null;
        try {
            JSONArray array = new JSONArray(json);
            List<PairedHost> hosts = new ArrayList<>(array.length());
            for (int index = 0; index < array.length(); index++) {
                JSONObject item = array.getJSONObject(index);
                HostPolicy policy = switch (item.getString("policy")) {
                    case "ask" -> HostPolicy.ASK;
                    case "allowWhileRunning" -> HostPolicy.ALLOW_WHILE_RUNNING;
                    case "blocked" -> HostPolicy.BLOCKED;
                    default -> throw new JSONException("unknown policy");
                };
                String pin = item.getString("pinHex");
                String fingerprint = item.getString("fingerprint");
                if (pin.isEmpty() || fingerprint.isEmpty()) return null;
                hosts.add(new PairedHost(pin, fingerprint, policy, item.getLong("lastApprovedAt")));
            }
            return hosts;
        } catch (JSONException error) {
            return null;
        }
    }

    static boolean setHostPolicy(File config, String pinHex, HostPolicy policy) {
        return NativeCore.setHostPolicy(config.getAbsolutePath(), pinHex, policy.ordinal());
    }
}
