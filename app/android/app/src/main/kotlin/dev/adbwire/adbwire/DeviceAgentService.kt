package dev.adbwire.adbwire

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.PowerManager
import android.util.Log
import dev.adbwire.adbwire.Models.*
import java.io.File

/** Foreground owner of DeviceRuntime. Starts only with a private config file. */
class DeviceAgentService : Service() {
    companion object {
        private const val CHANNEL = "device-agent"
        private const val APPROVAL_CHANNEL = "device-agent-approval"
        private const val STOP = "dev.adbwire.adbwire.STOP_DEVICE_AGENT"
        private const val CONFIG = "device-agent.json"
        private const val LOCK_TAG = "adbwire:device-agent"

        fun notificationsEnabled(context: Context): Boolean {
            val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Device agent", NotificationManager.IMPORTANCE_LOW)
            )
            return manager.areNotificationsEnabled() &&
                manager.getNotificationChannel(CHANNEL).importance != NotificationManager.IMPORTANCE_NONE
        }

        fun requestStart(context: Context): Boolean {
            if (!notificationsEnabled(context)) return false
            if (!File(context.filesDir, CONFIG).isFile) return false
            return try {
                context.startForegroundService(Intent(context, DeviceAgentService::class.java)) != null
            } catch (_: RuntimeException) {
                false
            }
        }

        fun requestStop(context: Context) {
            context.stopService(Intent(context, DeviceAgentService::class.java))
        }
    }

    private val handler = android.os.Handler(android.os.Looper.getMainLooper())
    private var polling = false
    private var lastApproval: String? = null
    private var lastAgentError: String? = null
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var lastPhase: DeviceAgentPhase? = null
    private val approvalPoller = object : Runnable {
        override fun run() {
            if (!polling) return
            val phase = DeviceAgent.status().phase
            if (phase == DeviceAgentPhase.STOPPED || phase == DeviceAgentPhase.FAILED) {
                polling = false
                Log.w("AdbwireAgent", "runtime stopped: " + DeviceAgent.lastError())
                stopSelf()
                return
            }
            if (!DeviceAgent.isRunning()) {
                polling = false
                Log.w("AdbwireAgent", "runtime stopped: " + DeviceAgent.lastError())
                stopSelf()
                return
            }
            updateAgentNotification(phase)
            val error = DeviceAgent.lastError()
            if (error.isNotEmpty() && error != lastAgentError) {
                lastAgentError = error
                Log.w("AdbwireAgent", "runtime: $error")
            }
            val pending = DeviceAgent.pendingApproval().orEmpty()
            if (pending.isNotEmpty()) {
                if (pending != lastApproval) {
                    lastApproval = pending
                    showApproval()
                }
            } else if (lastApproval != null) {
                lastApproval = null
                cancelApproval()
            }
            handler.postDelayed(this, 500)
        }
    }

    private fun phaseText(phase: DeviceAgentPhase): String = when (phase) {
        DeviceAgentPhase.CONNECTING -> "Connecting to relay…"
        DeviceAgentPhase.CONNECTED -> "Connected to relay · device agent active"
        DeviceAgentPhase.RECONNECTING -> "Reconnecting to relay…"
        DeviceAgentPhase.STOPPED, DeviceAgentPhase.FAILED -> "Device agent stopped"
    }

    private fun buildNotification(text: String): Notification {
        val open = PendingIntent.getActivity(
            this, 2, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val stop = PendingIntent.getService(
            this, 3,
            Intent(this, DeviceAgentService::class.java).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE
        )
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle("adbwire · device agent")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()
    }

    private fun updateAgentNotification(phase: DeviceAgentPhase) {
        if (phase == lastPhase) return
        lastPhase = phase
        if (phase == DeviceAgentPhase.STOPPED || phase == DeviceAgentPhase.FAILED) return
        runCatching { startForeground(102, buildNotification(phaseText(phase))) }
    }

    private fun acquireLocks() {
        if (wakeLock == null) {
            val power = getSystemService(Context.POWER_SERVICE) as PowerManager
            wakeLock = try {
                power.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, LOCK_TAG).also {
                    it.setReferenceCounted(false)
                    it.acquire()
                }
            } catch (error: RuntimeException) {
                Log.w("AdbwireAgent", "wake lock: " + error.javaClass.simpleName)
                null
            }
        }
        if (wifiLock == null) {
            val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            wifiLock = try {
                wifi.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, LOCK_TAG).also {
                    it.setReferenceCounted(false)
                    it.acquire()
                }
            } catch (error: RuntimeException) {
                Log.w("AdbwireAgent", "wifi lock: " + error.javaClass.simpleName)
                null
            }
        }
    }

    private fun releaseLocks() {
        wakeLock?.let { lock ->
            runCatching { if (lock.isHeld) lock.release() }
        }
        wakeLock = null
        wifiLock?.let { lock ->
            runCatching { if (lock.isHeld) lock.release() }
        }
        wifiLock = null
    }

    private fun cancelApproval() {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.cancel(103)
    }

    private fun showApproval() {
        val manager = getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(
                APPROVAL_CHANNEL,
                "Host approval",
                NotificationManager.IMPORTANCE_HIGH
            )
        )
        val open = PendingIntent.getActivity(
            this, 2, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val notification = Notification.Builder(this, APPROVAL_CHANNEL)
            .setSmallIcon(android.R.drawable.ic_dialog_alert)
            .setContentTitle("adbwire · host approval requested")
            .setContentText("Open adbwire to review and approve")
            .setStyle(Notification.BigTextStyle().bigText("A host is requesting ADB access. Open adbwire to verify the host public key and approve or deny."))
            .setContentIntent(open)
            .setOngoing(true)
            .build()
        manager.notify(103, notification)
    }

    override fun onBind(intent: Intent) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (!notificationsEnabled(this)) {
            stopSelf()
            return START_NOT_STICKY
        }
        try {
            startForeground(102, buildNotification("Starting device agent…"))
        } catch (_: RuntimeException) {
            stopSelf()
            return START_NOT_STICKY
        }
        val config = File(filesDir, CONFIG)
        if (!config.isFile) {
            Log.w("AdbwireAgent", "missing device-agent configuration")
            stopSelf()
            return START_NOT_STICKY
        }
        if (!DeviceAgent.start(config, LocalDebuggingConnector(this)) &&
            !DeviceAgent.isRunning()
        ) {
            Log.w("AdbwireAgent", "start rejected: ${DeviceAgent.lastError()}")
            stopSelf()
            return START_NOT_STICKY
        }
        acquireLocks()
        lastPhase = null
        updateAgentNotification(DeviceAgent.status().phase)
        if (!polling) {
            polling = true
            handler.post(approvalPoller)
        }
        return START_STICKY
    }

    override fun onDestroy() {
        polling = false
        handler.removeCallbacks(approvalPoller)
        lastApproval = null
        cancelApproval()
        DeviceAgent.stop()
        releaseLocks()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
