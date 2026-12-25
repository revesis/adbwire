package dev.adbwire.adbwire;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Build;
import android.util.Log;

/** Opens Android's own confirmation for a verified update. */
public final class InstallResultReceiver extends BroadcastReceiver {
    private static final String TAG = "AdbwireUpdate";

    @SuppressWarnings("deprecation") // The typed getter needs API 33.
    private static Intent confirmation(Intent intent) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                ? intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class)
                : intent.getParcelableExtra(Intent.EXTRA_INTENT);
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        switch (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            case PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                Intent confirm = confirmation(intent);
                if (confirm == null) {
                    Log.w(TAG, "installer confirmation intent missing");
                    return;
                }
                try {
                    context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                } catch (RuntimeException error) {
                    Log.w(TAG, "could not open installer confirmation");
                }
            }
            case PackageInstaller.STATUS_SUCCESS -> Log.i(TAG, "install session completed");
            default -> Log.w(TAG, "install session failed");
        }
    }
}
