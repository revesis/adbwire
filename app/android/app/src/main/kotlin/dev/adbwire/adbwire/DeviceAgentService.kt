package dev.adbwire.adbwire

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import java.io.File

/** Foreground owner of DeviceRuntime. Starts only with a private config file. */
class DeviceAgentService : Service() {
    companion object {
        private const val CHANNEL = "device-agent"
        private const val APPROVAL_CHANNEL = "device-agent-approval"
        private const val STOP = "dev.adbwire.adbwire.STOP_DEVICE_AGENT"
        private const val CONFIG = "device-agent.json"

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
    private val approvalPoller = object : Runnable {
        override fun run() {
            if (!polling) return
            val error = DeviceAgent.lastError()
            if (error.isNotEmpty() && error != lastAgentError) {
                lastAgentError = error
                android.util.Log.w("AdbwireAgent", "runtime: $error")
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
        if (intent == null || intent.action == STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (!notificationsEnabled(this)) {
            stopSelf()
            return START_NOT_STICKY
        }
        val open = PendingIntent.getActivity(
            this, 2, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE
        )
        val stop = PendingIntent.getService(
            this, 3,
            Intent(this, DeviceAgentService::class.java).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE
        )
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle("adbwire · device agent")
            .setContentText("Relay device session active")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()
        try {
            startForeground(102, notification)
        } catch (_: RuntimeException) {
            stopSelf()
            return START_NOT_STICKY
        }
        val config = File(filesDir, CONFIG)
        if (!config.isFile) {
            android.util.Log.w("AdbwireAgent", "missing device-agent configuration")
            stopSelf()
        } else if (!DeviceAgent.start(config, LocalDebuggingConnector(this)) &&
            !DeviceAgent.isRunning()
        ) {
            android.util.Log.w("AdbwireAgent", "start rejected: ${DeviceAgent.lastError()}")
            stopSelf()
        } else {
            polling = true
            handler.post(approvalPoller)
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        polling = false
        handler.removeCallbacks(approvalPoller)
        lastApproval = null
        cancelApproval()
        DeviceAgent.stop()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
