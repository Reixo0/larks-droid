/* Copyright 2026 Reixo. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.server.wm;

import android.app.ActivityManager;
import android.content.BroadcastReceiver;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.PackageManager;
import android.content.res.CompatibilityInfo.CompatScale;
import android.database.ContentObserver;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.os.Handler;
import android.provider.Settings;
import android.util.ArrayMap;
import android.util.ArraySet;
import android.util.Slog;
import android.view.Display;
import com.android.server.app.GameManagerService;
import java.lang.reflect.Method;
import java.util.Collections;
import java.util.Map;
import java.util.Set;

/**
 * The resolution and frame rate the host has set for some apps, kept in Android's secure
 * settings. Both are Android's own game mode interventions; its GameManager offers them only to
 * apps that call themselves games, and the host lets its owner decide.
 */
final class LarksDroidGameLimits {
    /** {@code package:percent:fps}, with commas between them; 100 and 0 are no limit. */
    static final String SETTING = "larksdroid_game_limits";
    private static final String TAG = "LarksDroidGameLimits";

    /** Longer than the second of frames that Android judges an app by. */
    private static final long RELEASE_MILLIS = 2000;

    record Limit(int percent, int fps) {}

    private static volatile Map<String, Limit> sLimits = Collections.emptyMap();
    /** Apps whose resolution changed after their process may have started with the old one. */
    private static final Set<String> sStale = new ArraySet<>();
    private static Handler sHandler;
    private static Context sContext;

    private LarksDroidGameLimits() {}

    static Map<String, Limit> parse(String value) {
        final Map<String, Limit> limits = new ArrayMap<>();
        if (value == null) return limits;
        for (String entry : value.split(",")) {
            final String[] parts = entry.split(":");
            if (parts.length != 3) continue;
            try {
                final int percent = Integer.parseInt(parts[1]);
                final int fps = Integer.parseInt(parts[2]);
                if (percent < 30 || percent > 100 || fps < 0 || fps > 1000) continue;
                limits.put(parts[0], new Limit(percent, fps));
            } catch (NumberFormatException e) {
                // One broken entry spoils no other.
            }
        }
        return limits;
    }

    static void follow(ActivityTaskManagerService service) {
        sContext = service.mContext;
        sHandler = new Handler(service.mH.getLooper());
        final ContentResolver resolver = sContext.getContentResolver();
        read(resolver);
        // Before GameManager's own, so that the host's word is the last.
        service.registerCompatScaleProvider(CompatScaleProvider.COMPAT_SCALE_MODE_SYSTEM_FIRST,
                LarksDroidGameLimits::scale);
        resolver.registerContentObserver(Settings.Secure.getUriFor(SETTING), false,
                new ContentObserver(sHandler) {
                    @Override public void onChange(boolean selfChange, Uri uri) { read(resolver); }
                }, 0);
        // An app installed again has another UID.
        final IntentFilter added = new IntentFilter(Intent.ACTION_PACKAGE_ADDED);
        added.addDataScheme("package");
        sContext.registerReceiver(new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) {
                final Uri data = intent.getData();
                if (data != null) limitFrames(data.getSchemeSpecificPart());
            }
        }, added, null, sHandler, Context.RECEIVER_NOT_EXPORTED);
    }

    /** Asked whenever a process of the app starts; null leaves the size to Android. */
    private static CompatScale scale(String packageName, int uid) {
        final Limit limit = sLimits.get(packageName);
        if (limit == null) return null;
        // GameManager clears frame rates as it starts and as apps are updated: once more, now
        // that the app is about to run.
        if (limit.fps > 0) sHandler.post(() -> limitFrames(packageName));
        return limit.percent < 100 ? new CompatScale(100f / limit.percent) : null;
    }

    /**
     * An app that was closed can linger with the size it started with: it starts afresh when its
     * resolution has changed since. One that is still open is left alone.
     */
    static void beforeLaunch(ActivityTaskManagerService service, String packageName)
            throws android.os.RemoteException {
        synchronized (sStale) { if (!sStale.contains(packageName)) return; }
        final boolean[] open = new boolean[1];
        synchronized (service.mGlobalLock) {
            service.mRootWindowContainer.forAllActivities(activity -> {
                if (packageName.equals(activity.packageName) && !activity.finishing) open[0] = true;
            });
        }
        if (open[0]) return;
        synchronized (sStale) { sStale.remove(packageName); }
        ActivityManager.getService().forceStopPackage(packageName, 0);
    }

    private static void read(ContentResolver resolver) {
        final Map<String, Limit> before = sLimits;
        final Map<String, Limit> after =
                parse(Settings.Secure.getStringForUser(resolver, SETTING, 0));
        sLimits = after;
        final Set<String> names = new ArraySet<>(before.keySet());
        names.addAll(after.keySet());
        final Limit none = new Limit(100, 0);
        for (String name : names) {
            final Limit was = before.getOrDefault(name, none);
            final Limit is = after.getOrDefault(name, none);
            if (was.percent != is.percent) synchronized (sStale) { sStale.add(name); }
            if (was.fps != is.fps) {
                if (is.fps == 0) release(name); else limitFrames(name);
            }
        }
    }

    /**
     * An app that was held to 30 looks like one that only ever draws 30, and Android leaves it
     * there. Seen at the display's best rate for a moment, it is judged afresh.
     */
    private static void release(String packageName) {
        float best = 0;
        for (Display.Mode mode : sContext.getSystemService(DisplayManager.class)
                .getDisplay(Display.DEFAULT_DISPLAY).getSupportedModes()) {
            best = Math.max(best, mode.getRefreshRate());
        }
        setFrameRate(packageName, best);
        // What is wanted by then, which may be a limit again.
        sHandler.postDelayed(() -> limitFrames(packageName), RELEASE_MILLIS);
    }

    private static void limitFrames(String packageName) {
        final Limit limit = sLimits.get(packageName);
        setFrameRate(packageName, limit == null ? 0 : limit.fps);
    }

    private static void setFrameRate(String packageName, float fps) {
        try {
            final int uid = sContext.getPackageManager().getPackageUidAsUser(packageName, 0);
            final Method set = GameManagerService.class.getDeclaredMethod(
                    "nativeSetGameModeFrameRateOverride", int.class, float.class);
            set.setAccessible(true);
            set.invoke(null, uid, fps);
        } catch (PackageManager.NameNotFoundException e) {
            // Not installed: when it is, ACTION_PACKAGE_ADDED comes here again.
        } catch (ReflectiveOperationException e) {
            Slog.e(TAG, "No frame rate for " + packageName, e);
        }
    }
}
