package org.freedomsmp.client;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.util.Log;

/**
 * Receives commit results from Android's native PackageInstaller session API
 * and launches the system install/update confirmation dialog directly.
 */
public final class FreedomApkInstallReceiver extends BroadcastReceiver {
    private static final String TAG = "FreedomApkInstaller";

    @Override
    @SuppressWarnings("deprecation")
    public void onReceive(Context context, Intent intent) {
        if (context == null || intent == null) return;
        int status = intent.getIntExtra(
                PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        String message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);

        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirmIntent = intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirmIntent != null) {
                confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                try {
                    context.startActivity(confirmIntent);
                } catch (Throwable err) {
                    Log.e(TAG, "Failed to start PackageInstaller confirmation UI", err);
                }
            } else {
                Log.e(TAG, "STATUS_PENDING_USER_ACTION missing EXTRA_INTENT");
            }
        } else if (status == PackageInstaller.STATUS_SUCCESS) {
            Log.i(TAG, "Freedom SMP APK update installed successfully.");
        } else {
            Log.e(TAG, "PackageInstaller commit failed (status=" + status + "): "
                    + (message != null ? message : "unknown error"));
        }
    }
}
