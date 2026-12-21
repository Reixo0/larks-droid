/*
 * Copyright 2026 Droidloom
 * SPDX-License-Identifier: GPL-3.0-or-later
 * See LICENSE and LICENSES/GPL-3.0-or-later.txt for the license terms.
 */

package com.android.server.wm;

import android.content.Context;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.LauncherApps;
import android.content.pm.PackageManager;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutServiceInternal;
import android.graphics.drawable.Drawable;
import android.os.Process;
import android.os.UserHandle;
import android.util.Slog;

import com.android.server.LocalServices;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.List;

/** The shortcuts an app publishes for its launcher icon, as a launcher reads and starts them. */
final class LarksDroidShortcuts {
    private static final int USER = 0;
    /** What Android's launcher shows of one app, and how many of those stay dynamic. */
    private static final int MAX_SHORTCUTS = 4;
    private static final int MIN_DYNAMIC = 2;
    private static final int MAX_LABEL = 256;
    /** A launcher's own package: the system itself, which may read every app's shortcuts. */
    private static final String CALLER = "android";

    private LarksDroidShortcuts() {}

    static JSONObject list(Context context, String name, int iconSize) throws Exception {
        if (iconSize < 16 || iconSize > 256) throw new IllegalArgumentException("Invalid icon size");
        ApplicationInfo application = context.getPackageManager().getApplicationInfo(name,
                PackageManager.MATCH_DIRECT_BOOT_AWARE | PackageManager.MATCH_DIRECT_BOOT_UNAWARE);
        LauncherApps launcher = context.getSystemService(LauncherApps.class);
        List<ShortcutInfo> published = launcher.getShortcuts(new LauncherApps.ShortcutQuery()
                .setPackage(name)
                .setQueryFlags(LauncherApps.ShortcutQuery.FLAG_MATCH_DYNAMIC
                        | LauncherApps.ShortcutQuery.FLAG_MATCH_MANIFEST), UserHandle.of(USER));
        JSONArray items = new JSONArray();
        if (published != null) {
            for (ShortcutInfo shortcut : shown(published)) {
                String label = text(shortcut.getShortLabel());
                String longLabel = text(shortcut.getLongLabel());
                if (label.isEmpty()) label = longLabel;
                if (label.isEmpty()) continue;
                JSONObject item = new JSONObject();
                item.put("id", shortcut.getId());
                item.put("label", label);
                item.put("long_label", longLabel);
                item.put("icon", icon(context, launcher, shortcut, iconSize));
                items.put(item);
            }
        }
        JSONObject result = new JSONObject();
        result.put("system", LarksDroidPackageControl.isSystem(application));
        result.put("items", items);
        return result;
    }

    /** Opens the shortcut as its own app would, in a window of its own task. */
    static String start(Context context, LarksDroidTaskBackend backend, String name, String id)
            throws Exception {
        if (id.isEmpty() || id.length() > 1024) throw new IllegalArgumentException("Invalid shortcut");
        Intent[] intents = LocalServices.getService(ShortcutServiceInternal.class)
                .createShortcutIntents(USER, CALLER, name, id, USER, Process.myPid(), Process.myUid());
        if (intents == null || intents.length == 0) {
            throw new IllegalArgumentException("The shortcut is gone or disabled");
        }
        ApplicationInfo application = context.getPackageManager().getApplicationInfo(name, 0);
        // The last intent is the screen the shortcut opens; those before it are its Back stack.
        return backend.launch(intents[intents.length - 1], name, USER, null, name, application.uid);
    }

    /** Manifest shortcuts before dynamic ones, each by rank, at least two of them dynamic. */
    private static List<ShortcutInfo> shown(List<ShortcutInfo> published) {
        List<ShortcutInfo> fixed = new ArrayList<>();
        List<ShortcutInfo> dynamic = new ArrayList<>();
        for (ShortcutInfo shortcut : published) {
            if (shortcut.isEnabled()) (shortcut.isDeclaredInManifest() ? fixed : dynamic).add(shortcut);
        }
        fixed.sort(Comparator.comparingInt(ShortcutInfo::getRank));
        dynamic.sort(Comparator.comparingInt(ShortcutInfo::getRank));
        int fixedCount = Math.min(fixed.size(),
                MAX_SHORTCUTS - Math.min(MIN_DYNAMIC, dynamic.size()));
        List<ShortcutInfo> shown = new ArrayList<>(fixed.subList(0, fixedCount));
        shown.addAll(dynamic.subList(0, Math.min(dynamic.size(), MAX_SHORTCUTS - fixedCount)));
        return shown;
    }

    private static String icon(Context context, LauncherApps launcher, ShortcutInfo shortcut, int size) {
        try {
            Drawable drawable = launcher.getShortcutIconDrawable(shortcut,
                    context.getResources().getDisplayMetrics().densityDpi);
            return drawable == null ? "" : LarksDroidApplicationCatalog.encode(drawable, size);
        } catch (Exception error) {
            // An app's broken icon does not hide its shortcut.
            Slog.w("LarksDroidRPC", "No icon for a shortcut of " + shortcut.getPackage(), error);
            return "";
        }
    }

    private static String text(CharSequence label) {
        if (label == null) return "";
        String text = label.toString().trim();
        return text.length() > MAX_LABEL ? text.substring(0, MAX_LABEL) : text;
    }
}
