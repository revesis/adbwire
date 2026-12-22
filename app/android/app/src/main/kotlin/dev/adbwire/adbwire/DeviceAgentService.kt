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
        private const val STOP = "dev.adbwire.adbwire.STOP_DEVICE_AGENT"
        private const val CONFIG = "device-agent.json"

        private fun notificationsEnabled(context: Context): Boolean {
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
        } else if (!DeviceAgent.start(config, LocalDebuggingConnector(this))) {
            android.util.Log.w("AdbwireAgent", "start rejected: ${DeviceAgent.lastError()}")
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        DeviceAgent.stop()
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
