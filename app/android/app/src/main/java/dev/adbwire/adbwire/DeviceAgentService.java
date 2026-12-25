package dev.adbwire.adbwire;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.net.wifi.WifiManager;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;
import dev.adbwire.adbwire.Models.*;
import java.io.File;

/** Foreground owner of DeviceRuntime. Starts only with a private config file. */
public final class DeviceAgentService extends Service {
    private static final String TAG = "AdbwireAgent";
    private static final String CHANNEL = "device-agent";
    private static final String APPROVAL_CHANNEL = "device-agent-approval";
    private static final String STOP = "dev.adbwire.adbwire.STOP_DEVICE_AGENT";
    private static final String CONFIG = "device-agent.json";
    private static final String LOCK_TAG = "adbwire:device-agent";
    private static final int AGENT_NOTIFICATION = 102;
    private static final int APPROVAL_NOTIFICATION = 103;

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable poller = this::poll;
    private boolean polling;
    private String lastApproval;
    private String lastError;
    private DeviceAgentPhase lastPhase;
    private PowerManager.WakeLock wakeLock;
    private WifiManager.WifiLock wifiLock;

    static boolean notificationsEnabled(Context context) {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        manager.createNotificationChannel(
                new NotificationChannel(CHANNEL, "Device agent", NotificationManager.IMPORTANCE_LOW));
        return manager.areNotificationsEnabled()
                && manager.getNotificationChannel(CHANNEL).getImportance() != NotificationManager.IMPORTANCE_NONE;
    }

    static boolean requestStart(Context context) {
        if (!notificationsEnabled(context)) return false;
        if (!new File(context.getFilesDir(), CONFIG).isFile()) return false;
        try {
            return context.startForegroundService(new Intent(context, DeviceAgentService.class)) != null;
        } catch (RuntimeException error) {
            return false;
        }
    }

    static void requestStop(Context context) {
        context.stopService(new Intent(context, DeviceAgentService.class));
    }

    private void poll() {
        if (!polling) return;
        DeviceAgentPhase phase = DeviceAgent.phase();
        if (!phase.active() || !DeviceAgent.isRunning()) {
            polling = false;
            Log.w(TAG, "runtime stopped: " + DeviceAgent.lastError());
            stopSelf();
            return;
        }
        updateNotification(phase);
        String error = DeviceAgent.lastError();
        if (!error.isEmpty() && !error.equals(lastError)) {
            lastError = error;
            Log.w(TAG, "runtime: " + error);
        }
        String pending = DeviceAgent.pendingApproval();
        if (pending != null) {
            if (!pending.equals(lastApproval)) {
                lastApproval = pending;
                showApproval();
            }
        } else if (lastApproval != null) {
            lastApproval = null;
            cancelApproval();
        }
        handler.postDelayed(poller, 500);
    }

    private static String phaseText(DeviceAgentPhase phase) {
        return switch (phase) {
            case CONNECTING -> "Connecting to relay…";
            case CONNECTED -> "Connected to relay · device agent active";
            case RECONNECTING -> "Reconnecting to relay…";
            case STOPPED, FAILED -> "Device agent stopped";
        };
    }

    private PendingIntent openApp() {
        return PendingIntent.getActivity(
                this, 2, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
    }

    private Notification buildNotification(String text) {
        PendingIntent stop = PendingIntent.getService(this, 3,
                new Intent(this, DeviceAgentService.class).setAction(STOP), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentTitle("adbwire · device agent")
                .setContentText(text)
                .setContentIntent(openApp())
                .setOngoing(true)
                .addAction(new Notification.Action.Builder(null, "Stop", stop).build())
                .build();
    }

    private void updateNotification(DeviceAgentPhase phase) {
        if (phase == lastPhase) return;
        lastPhase = phase;
        if (!phase.active()) return;
        try {
            startForeground(AGENT_NOTIFICATION, buildNotification(phaseText(phase)));
        } catch (RuntimeException error) {
            Log.w(TAG, "notification: " + error.getClass().getSimpleName());
        }
    }

    // Held for as long as the agent runs. onDestroy releases both locks.
    @SuppressWarnings("WakelockTimeout")
    private void acquireLocks() {
        if (wakeLock == null) {
            try {
                PowerManager.WakeLock lock = getSystemService(PowerManager.class)
                        .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, LOCK_TAG);
                lock.setReferenceCounted(false);
                lock.acquire();
                wakeLock = lock;
            } catch (RuntimeException error) {
                Log.w(TAG, "wake lock: " + error.getClass().getSimpleName());
            }
        }
        if (wifiLock == null) {
            try {
                WifiManager.WifiLock lock = getApplicationContext().getSystemService(WifiManager.class)
                        .createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, LOCK_TAG);
                lock.setReferenceCounted(false);
                lock.acquire();
                wifiLock = lock;
            } catch (RuntimeException error) {
                Log.w(TAG, "wifi lock: " + error.getClass().getSimpleName());
            }
        }
    }

    private void releaseLocks() {
        try {
            if (wakeLock != null && wakeLock.isHeld()) wakeLock.release();
        } catch (RuntimeException error) {
            Log.w(TAG, "wake lock release: " + error.getClass().getSimpleName());
        }
        wakeLock = null;
        try {
            if (wifiLock != null && wifiLock.isHeld()) wifiLock.release();
        } catch (RuntimeException error) {
            Log.w(TAG, "wifi lock release: " + error.getClass().getSimpleName());
        }
        wifiLock = null;
    }

    private void cancelApproval() {
        getSystemService(NotificationManager.class).cancel(APPROVAL_NOTIFICATION);
    }

    private void showApproval() {
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(
                APPROVAL_CHANNEL, "Host approval", NotificationManager.IMPORTANCE_HIGH));
        manager.notify(APPROVAL_NOTIFICATION, new Notification.Builder(this, APPROVAL_CHANNEL)
                .setSmallIcon(android.R.drawable.ic_dialog_alert)
                .setContentTitle("adbwire · host approval requested")
                .setContentText("Open adbwire to review and approve")
                .setStyle(new Notification.BigTextStyle().bigText("A host is requesting ADB access. "
                        + "Open adbwire to verify the host public key and approve or deny."))
                .setContentIntent(openApp())
                .setOngoing(true)
                .build());
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private int reject() {
        stopSelf();
        return START_NOT_STICKY;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && STOP.equals(intent.getAction())) return reject();
        if (!notificationsEnabled(this)) return reject();
        try {
            startForeground(AGENT_NOTIFICATION, buildNotification("Starting device agent…"));
        } catch (RuntimeException error) {
            return reject();
        }
        File config = new File(getFilesDir(), CONFIG);
        if (!config.isFile()) {
            Log.w(TAG, "missing device-agent configuration");
            return reject();
        }
        if (!DeviceAgent.start(config, new LocalDebuggingConnector(this)) && !DeviceAgent.isRunning()) {
            Log.w(TAG, "start rejected: " + DeviceAgent.lastError());
            return reject();
        }
        acquireLocks();
        lastPhase = null;
        updateNotification(DeviceAgent.phase());
        if (!polling) {
            polling = true;
            handler.post(poller);
        }
        return START_STICKY;
    }

    @Override
    public void onDestroy() {
        polling = false;
        handler.removeCallbacks(poller);
        lastApproval = null;
        cancelApproval();
        DeviceAgent.stop();
        releaseLocks();
        stopForeground(STOP_FOREGROUND_REMOVE);
        super.onDestroy();
    }
}
