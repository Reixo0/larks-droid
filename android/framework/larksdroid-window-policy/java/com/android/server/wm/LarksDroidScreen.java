/* Copyright 2026 Reixo. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.server.wm;

import android.content.ContentResolver;
import android.database.ContentObserver;
import android.graphics.Rect;
import android.net.Uri;
import android.os.Handler;
import android.provider.Settings;
import android.util.ArraySet;
import android.util.Slog;
import java.util.Collections;
import java.util.Set;

/**
 * What the host sets about the screen, kept in Android's secure settings: how tall its status
 * bar is (its display cutout decides) and which apps fill the screen whatever their maximum
 * aspect ratio.
 */
final class LarksDroidScreen {
    /** The bar's height in the host's dp, portrait and landscape: "48.0,28.0". */
    static final String STATUS_BAR = "larksdroid_status_bar";
    /** Packages, with commas between them. */
    static final String FULL_SCREEN_APPS = "larksdroid_full_screen_apps";
    /** No bar is taller; the host's tallest is 48 dp. */
    private static final float MAX_STATUS_DP = 96f;

    private static volatile float[] sStatusBar = defaults();
    private static volatile Set<String> sFullScreen = Collections.emptySet();

    private LarksDroidScreen() {}

    private static float[] defaults() {
        return new float[] {LarksDroidSystemBarInsets.STATUS_HEIGHT_DP,
                LarksDroidSystemBarInsets.STATUS_HEIGHT_DP};
    }

    /** The status bar's height in the host's dp on a display of {@code frame}'s shape. */
    static float statusHeightDp(Rect frame) {
        return sStatusBar[frame.width() > frame.height() ? 1 : 0];
    }

    /** Whether {@code packageName} fills the screen whatever aspect ratio it allows. */
    static boolean fillsScreen(String packageName) {
        return sFullScreen.contains(packageName);
    }

    static float[] parseStatusBar(String value) {
        if (value == null) return defaults();
        final String[] parts = value.split(",");
        if (parts.length != 2) return defaults();
        try {
            final float portrait = Float.parseFloat(parts[0]);
            final float landscape = Float.parseFloat(parts[1]);
            final boolean valid = portrait > 0 && portrait <= MAX_STATUS_DP
                    && landscape > 0 && landscape <= MAX_STATUS_DP;
            return valid ? new float[] {portrait, landscape} : defaults();
        } catch (NumberFormatException e) {
            return defaults();
        }
    }

    static Set<String> parseApps(String value) {
        final ArraySet<String> apps = new ArraySet<>();
        if (value != null) {
            for (String app : value.split(",")) if (!app.isEmpty()) apps.add(app);
        }
        return apps;
    }

    /** Reads both settings now and whenever they change. */
    static void follow(ActivityTaskManagerService service) {
        final ContentResolver resolver = service.mContext.getContentResolver();
        final Uri statusBar = Settings.Secure.getUriFor(STATUS_BAR);
        final Uri apps = Settings.Secure.getUriFor(FULL_SCREEN_APPS);
        final ContentObserver observer = new ContentObserver(new Handler(service.mH.getLooper())) {
            @Override public void onChange(boolean selfChange, Uri uri) {
                if (statusBar.equals(uri)) readStatusBar(service, resolver);
                if (apps.equals(uri)) readApps(service, resolver);
            }
        };
        resolver.registerContentObserver(statusBar, false, observer, 0);
        resolver.registerContentObserver(apps, false, observer, 0);
        readStatusBar(service, resolver);
        readApps(service, resolver);
    }

    private static void readStatusBar(ActivityTaskManagerService service,
            ContentResolver resolver) {
        final float[] heights = parseStatusBar(
                Settings.Secure.getStringForUser(resolver, STATUS_BAR, 0));
        synchronized (service.mGlobalLock) {
            if (java.util.Arrays.equals(heights, sStatusBar)) return;
            sStatusBar = heights;
            // Every window is told of its new insets.
            service.mRootWindowContainer.forAllDisplays(
                    display -> display.getInsetsStateController().notifyInsetsChanged());
        }
        Slog.i("LarksDroidScreen", "status bar " + heights[0] + " dp, " + heights[1]
                + " dp in landscape");
    }

    private static void readApps(ActivityTaskManagerService service, ContentResolver resolver) {
        final Set<String> apps = parseApps(
                Settings.Secure.getStringForUser(resolver, FULL_SCREEN_APPS, 0));
        synchronized (service.mGlobalLock) {
            final Set<String> before = sFullScreen;
            sFullScreen = apps;
            // Running activities take their new size at once.
            service.mRootWindowContainer.forAllActivities(activity -> {
                if (before.contains(activity.packageName) != apps.contains(activity.packageName)) {
                    activity.recomputeConfiguration();
                }
            });
        }
    }
}
