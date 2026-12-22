/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.appwidget.AppWidgetHost;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProviderInfo;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.os.Handler;
import android.os.Looper;
import android.util.Log;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Map;

/**
 * Has the apps make their widgets again when the theme changes: the rows of a list, and all that
 * an app coloured itself, keep the colours of the theme they were made in.
 *
 * In SystemUI's own process: Android takes APPWIDGET_UPDATE for another app only from a
 * persistent one.
 */
public final class WidgetRefresh {
    /** By then the apps know of the new theme too. */
    private static final int SETTLE = 300;
    private final Context context;
    private final Configuration configuration = new Configuration();
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable refresh = this::refresh;

    public WidgetRefresh(Context context) {
        this.context = context;
        configuration.setTo(context.getResources().getConfiguration());
    }

    public void changed(Configuration next) {
        int changes = configuration.updateFrom(next);
        if ((changes & (ActivityInfo.CONFIG_UI_MODE | ActivityInfo.CONFIG_ASSETS_PATHS)) == 0) return;
        main.removeCallbacks(refresh);
        main.postDelayed(refresh, SETTLE);
    }

    private void refresh() {
        try {
            AppWidgetManager manager = AppWidgetManager.getInstance(context);
            Map<ComponentName, ArrayList<Integer>> widgets = new HashMap<>();
            for (int id : new AppWidgetHost(context, WidgetService.HOST).getAppWidgetIds()) {
                AppWidgetProviderInfo info = manager.getAppWidgetInfo(id);
                if (info != null) widgets.computeIfAbsent(info.provider, key -> new ArrayList<>()).add(id);
            }
            widgets.forEach((provider, ids) -> context.sendBroadcast(
                    new Intent(AppWidgetManager.ACTION_APPWIDGET_UPDATE).setComponent(provider)
                            .putExtra(AppWidgetManager.EXTRA_APPWIDGET_IDS,
                                    ids.stream().mapToInt(Integer::intValue).toArray())));
        } catch (RuntimeException error) { Log.w("LarksWidgets", "Cannot refresh the widgets", error); }
    }
}
