package dev.adbwire.adbwire;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import dev.adbwire.adbwire.Models.*;

/** Bounded lifecycle test only. This service never opens a network connection. */
public final class TimerService extends Service {
    private static final String CHANNEL = "runtime-test";
    private static final String STOP = "dev.adbwire.adbwire.STOP_TIMER";

    // UI calls and Android lifecycle callbacks run on the main thread.
    // Keep only value state here, never the Activity or the Service.
    private static TimerSnapshot state = new TimerSnapshot(TimerPhase.STOPPED, TimerReason.NONE, 0);

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable timeout = () -> finish(TimerReason.TIMEOUT);
    private boolean running;

    static TimerSnapshot snapshot() {
        if (state.phase() != TimerPhase.RUNNING) return state;
        long ticks = NativeCore.timerTicks();
        return ticks >= 0 ? new TimerSnapshot(state.phase(), state.reason(), ticks)
                : new TimerSnapshot(state.phase(), TimerReason.NATIVE_FAILURE, state.ticks());
    }

    private static void failed(TimerReason reason) {
        state = new TimerSnapshot(TimerPhase.FAILED, reason, 0);
    }

    static void permissionMissing() {
        failed(TimerReason.NOTIFICATIONS_DISABLED);
    }

    static void requestStart(Context context) {
        if (state.phase() != TimerPhase.STOPPED && state.phase() != TimerPhase.FAILED) return;
        if (!notificationsEnabled(context)) {
            permissionMissing();
            return;
        }
        state = new TimerSnapshot(TimerPhase.STARTING, TimerReason.NONE, 0);
        try {
            if (context.startForegroundService(new Intent(context, TimerService.class)) == null) {
                failed(TimerReason.START_REJECTED);
            }
        } catch (RuntimeException error) {
            failed(TimerReason.START_REJECTED);
        }
    }

    static void requestStop(Context context) {
        if (state.phase() != TimerPhase.RUNNING) return;
        state = new TimerSnapshot(TimerPhase.STOPPING, TimerReason.APP_STOP, snapshot().ticks());
        if (!context.stopService(new Intent(context, TimerService.class))) {
            state = new TimerSnapshot(TimerPhase.STOPPED, state.reason(), state.ticks());
        }
    }

    private static boolean notificationsEnabled(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
                new NotificationChannel(CHANNEL, "Runtime tests", NotificationManager.IMPORTANCE_LOW));
        return manager.areNotificationsEnabled()
                && manager.getNotificationChannel(CHANNEL).getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    private void finish(TimerReason reason) {
        if (running && state.phase() == TimerPhase.RUNNING) {
            state = new TimerSnapshot(TimerPhase.STOPPING, reason, snapshot().ticks());
        }
        stopSelf();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private Notification notification() {
        PendingIntent open = PendingIntent.getActivity(
                this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent stop = PendingIntent.getService(
                this, 1, new Intent(this, TimerService.class).setAction(STOP), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentTitle("adbwire · Rust timer")
                .setContentText("90-second local test. No ADB connection.")
                .setContentIntent(open)
                .setOngoing(true)
                .setUsesChronometer(true)
                .addAction(new Notification.Action.Builder(null, "Stop", stop).build())
                .build();
    }

    private static boolean startNative() {
        try {
            return NativeCore.startTimer();
        } catch (RuntimeException | LinkageError error) {
            return false;
        }
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent == null || STOP.equals(intent.getAction())) {
            finish(intent == null ? TimerReason.SYSTEM_STOP : TimerReason.NOTIFICATION_STOP);
            return START_NOT_STICKY;
        }
        if (running) return START_NOT_STICKY;
        if (!notificationsEnabled(this)) {
            permissionMissing();
            stopSelf();
            return START_NOT_STICKY;
        }
        try {
            startForeground(101, notification());
        } catch (RuntimeException error) {
            failed(TimerReason.START_REJECTED);
            stopSelf();
            return START_NOT_STICKY;
        }
        running = startNative();
        if (running) {
            state = new TimerSnapshot(TimerPhase.RUNNING, TimerReason.NONE, 0);
            handler.postDelayed(timeout, 90_000);
        } else {
            failed(TimerReason.NATIVE_FAILURE);
            stopSelf();
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTimeout(int startId) {
        finish(TimerReason.TIMEOUT);
    }

    @Override
    public void onDestroy() {
        handler.removeCallbacks(timeout);
        if (running) {
            TimerSnapshot last = snapshot();
            NativeCore.stopTimer();
            state = new TimerSnapshot(TimerPhase.STOPPED,
                    last.reason() == TimerReason.NONE ? TimerReason.SYSTEM_STOP : last.reason(), last.ticks());
        }
        stopForeground(STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }
}
