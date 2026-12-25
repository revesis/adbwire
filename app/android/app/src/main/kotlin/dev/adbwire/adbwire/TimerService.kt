package dev.adbwire.adbwire

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import dev.adbwire.adbwire.Models.*

/** Bounded lifecycle test only. This service never opens a network connection. */
class TimerService : Service() {
    companion object {
        private const val CHANNEL = "runtime-test"
        private const val STOP = "dev.adbwire.adbwire.STOP_TIMER"

        // UI calls and Android lifecycle callbacks run on the main thread.
        // Keep only value state here, never the Activity or the Service.
        private var state = TimerSnapshot(TimerPhase.STOPPED, TimerReason.NONE, 0)

        fun snapshot(): TimerSnapshot {
            if (state.phase != TimerPhase.RUNNING) return state
            val ticks = NativeCore.timerTicks()
            return if (ticks >= 0) TimerSnapshot(state.phase, state.reason, ticks)
            else TimerSnapshot(state.phase, TimerReason.NATIVE_FAILURE, state.ticks)
        }

        private fun failed(reason: TimerReason) {
            state = TimerSnapshot(TimerPhase.FAILED, reason, 0)
        }

        fun permissionMissing() = failed(TimerReason.NOTIFICATIONS_DISABLED)

        fun requestStart(context: Context) {
            if (state.phase != TimerPhase.STOPPED && state.phase != TimerPhase.FAILED) return
            if (!notificationsEnabled(context)) return permissionMissing()
            state = TimerSnapshot(TimerPhase.STARTING, TimerReason.NONE, 0)
            try {
                val service = context.startForegroundService(Intent(context, TimerService::class.java))
                if (service == null) failed(TimerReason.START_REJECTED)
            } catch (_: RuntimeException) {
                failed(TimerReason.START_REJECTED)
            }
        }

        fun requestStop(context: Context) {
            if (state.phase != TimerPhase.RUNNING) return
            state = TimerSnapshot(TimerPhase.STOPPING, TimerReason.APP_STOP, snapshot().ticks)
            if (!context.stopService(Intent(context, TimerService::class.java))) {
                state = TimerSnapshot(TimerPhase.STOPPED, state.reason, state.ticks)
            }
        }

        private fun notificationsEnabled(context: Context): Boolean {
            val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            manager.createNotificationChannel(
                NotificationChannel(CHANNEL, "Runtime tests", NotificationManager.IMPORTANCE_LOW)
            )
            return manager.areNotificationsEnabled() &&
                manager.getNotificationChannel(CHANNEL).importance != NotificationManager.IMPORTANCE_NONE
        }
    }

    private val handler = Handler(Looper.getMainLooper())
    private var running = false
    private val timeout = Runnable { finish(TimerReason.TIMEOUT) }

    private fun finish(reason: TimerReason) {
        if (running && state.phase == TimerPhase.RUNNING) {
            state = TimerSnapshot(TimerPhase.STOPPING, reason, snapshot().ticks)
        }
        stopSelf()
    }

    override fun onBind(intent: Intent) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == STOP) {
            finish(if (intent == null) TimerReason.SYSTEM_STOP else TimerReason.NOTIFICATION_STOP)
            return START_NOT_STICKY
        }
        if (running) return START_NOT_STICKY
        if (!notificationsEnabled(this)) {
            permissionMissing()
            stopSelf()
            return START_NOT_STICKY
        }

        val open = PendingIntent.getActivity(this, 0,
            Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(this, 1,
            Intent(this, TimerService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE)
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle("adbwire · Rust timer")
            .setContentText("90-second local test. No ADB connection.")
            .setContentIntent(open)
            .setOngoing(true)
            .setUsesChronometer(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()

        try {
            startForeground(101, notification)
        } catch (_: RuntimeException) {
            failed(TimerReason.START_REJECTED)
            stopSelf()
            return START_NOT_STICKY
        }
        running = runCatching { NativeCore.startTimer() }.getOrDefault(false)
        if (running) {
            state = TimerSnapshot(TimerPhase.RUNNING, TimerReason.NONE, 0)
            handler.postDelayed(timeout, 90_000)
        } else {
            failed(TimerReason.NATIVE_FAILURE)
            stopSelf()
        }
        return START_NOT_STICKY
    }

    override fun onTimeout(startId: Int) = finish(TimerReason.TIMEOUT)

    override fun onDestroy() {
        handler.removeCallbacks(timeout)
        if (running) {
            val last = snapshot()
            NativeCore.stopTimer()
            val reason = if (last.reason == TimerReason.NONE) TimerReason.SYSTEM_STOP else last.reason
            state = TimerSnapshot(TimerPhase.STOPPED, reason, last.ticks)
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        super.onDestroy()
    }
}
