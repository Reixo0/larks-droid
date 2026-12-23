/* Copyright 2026 Droidloom. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.toast;

import android.app.INotificationManager;
import android.app.ITransientNotificationCallback;
import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.graphics.drawable.Drawable;
import android.os.Build;
import android.os.IBinder;
import android.os.RemoteException;
import android.os.ServiceManager;
import android.os.UserHandle;
import android.util.IconDrawableFactory;
import android.util.Log;
import com.android.systemui.StatusBarCallbacks;
import com.android.systemui.notifications.NotificationBridge;

/**
 * Text toasts without a window: the host draws them. NotificationManagerService queues them, one
 * at a time, and says when each ends; as ToastUI and ToastPresenter do, SystemUI answers the app
 * and gives the window token back.
 */
public final class HostToast implements StatusBarCallbacks.Toasts {
    private static final String TAG = "LarksDroidSystemUI";
    private final Context context;
    private final NotificationBridge host;
    private Shown current;

    private static final class Shown {
        final String packageName;
        final IBinder token;
        final ITransientNotificationCallback callback;
        Shown(String packageName, IBinder token, ITransientNotificationCallback callback) {
            this.packageName = packageName; this.token = token; this.callback = callback;
        }
    }

    public HostToast(Context context, NotificationBridge host) {
        this.context = context; this.host = host;
    }

    @Override public synchronized void show(int uid, String packageName, IBinder token,
            CharSequence text, ITransientNotificationCallback callback) {
        if (current != null) finish();
        current = new Shown(packageName, token, callback);
        ApplicationInfo app = null;
        int user = UserHandle.getUserId(uid);
        try {
            app = context.getPackageManager().getApplicationInfoAsUser(packageName, 0, user);
        } catch (PackageManager.NameNotFoundException ignored) { }
        // As SystemUIToast: two lines and the app's icon, except for apps older than Android 12.
        boolean plain = app != null && app.targetSdkVersion < Build.VERSION_CODES.S;
        host.toast(text, plain ? null : icon(app, user), plain ? 0 : 2);
        if (callback == null) return;
        try {
            callback.onToastShown();
        } catch (RemoteException error) {
            Log.w(TAG, "Toast not reported as shown", error);
        }
    }

    @Override public synchronized void hide(String packageName, IBinder token) {
        if (current == null || !current.token.equals(token)
                || !current.packageName.equals(packageName)) {
            return;
        }
        host.hideToast();
        finish();
    }

    private void finish() {
        Shown shown = current;
        current = null;
        try {
            INotificationManager.Stub.asInterface(ServiceManager.getService("notification"))
                    .finishToken(shown.packageName, shown.token);
            if (shown.callback != null) shown.callback.onToastHidden();
        } catch (RemoteException error) {
            Log.w(TAG, "Toast not finished", error);
        }
    }

    /** The app's badged icon; none for a part of the system without a launcher icon. */
    private Drawable icon(ApplicationInfo app, int user) {
        if (app == null) return null;
        int system = ApplicationInfo.FLAG_SYSTEM | ApplicationInfo.FLAG_UPDATED_SYSTEM_APP;
        if ((app.flags & system) != 0
                && context.getPackageManager().getLaunchIntentForPackage(app.packageName) == null) {
            return null;
        }
        return IconDrawableFactory.newInstance(context).getBadgedIcon(app, user);
    }
}
