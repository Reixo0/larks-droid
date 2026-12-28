/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.server.wm;

import android.content.ComponentName;
import android.content.Intent;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.res.Resources;
import android.graphics.drawable.Drawable;
import android.util.Xml;
import java.io.InputStream;
import java.util.HashMap;
import java.util.Map;
import java.util.TreeSet;
import org.json.JSONArray;
import org.json.JSONObject;
import org.xmlpull.v1.XmlPullParser;

/**
 * The installed icon packs, as launchers find and read them: an app that answers one of the
 * launchers' theme intents, with an `appfilter` that names a drawable for each activity.
 */
final class LarksDroidIconPacks {
    private static final String[] ACTIONS = {
            "com.novalauncher.THEME", "org.adw.launcher.icons.ACTION_PICK_ICON",
            "org.adw.launcher.THEMES", "com.gau.go.launcherex.theme", "com.dlto.atom.launcher.THEME"};
    private static final int MAX_PACKS = 32;
    private static final int MAX_ITEMS = 100_000;

    /** The last pack read: a pack's icons are asked for in several batches. */
    private static String readKey;
    private static Map<ComponentName, String> readItems;

    private LarksDroidIconPacks() {}

    static JSONArray list(PackageManager packages) throws Exception {
        TreeSet<String> names = new TreeSet<>();
        for (String action : ACTIONS) collect(packages, new Intent(action), names);
        collect(packages, new Intent(Intent.ACTION_MAIN)
                .addCategory("com.anddoes.launcher.THEME"), names);
        JSONArray result = new JSONArray();
        for (String name : names) {
            if (result.length() == MAX_PACKS) break;
            ApplicationInfo info = packages.getApplicationInfo(name, 0);
            CharSequence label = info.loadLabel(packages);
            result.put(new JSONObject().put("package", name)
                    .put("name", label == null || label.length() == 0 ? name : label.toString())
                    .put("key", key(packages, name)));
        }
        return result;
    }

    private static void collect(PackageManager packages, Intent intent, TreeSet<String> names) {
        // Also before the user is unlocked, when Android leaves most apps out.
        for (ResolveInfo found : packages.queryIntentActivities(intent,
                PackageManager.MATCH_DIRECT_BOOT_AWARE | PackageManager.MATCH_DIRECT_BOOT_UNAWARE)) {
            if (found.activityInfo != null) names.add(found.activityInfo.packageName);
        }
    }

    private static String key(PackageManager packages, String pack) throws Exception {
        PackageInfo info = packages.getPackageInfo(pack, 0);
        return Long.toUnsignedString(info.getLongVersionCode()) + "."
                + Long.toUnsignedString(info.lastUpdateTime);
    }

    /** The pack's icon for `component`, or null. */
    static synchronized Drawable icon(PackageManager packages, String pack, ComponentName component)
            throws Exception {
        Resources resources = packages.getResourcesForApplication(pack);
        String key = pack + "@" + key(packages, pack);
        if (!key.equals(readKey)) {
            readItems = read(resources, pack);
            readKey = key;
        }
        String name = readItems.get(component);
        int id = name == null ? 0 : resources.getIdentifier(name, "drawable", pack);
        if (id == 0) return null;
        try {
            return resources.getDrawableForDensity(id, 640, null);
        } catch (Resources.NotFoundException missing) {
            return null;
        }
    }

    private static Map<ComponentName, String> read(Resources resources, String pack)
            throws Exception {
        int id = resources.getIdentifier("appfilter", "xml", pack);
        if (id != 0) {
            try (android.content.res.XmlResourceParser parser = resources.getXml(id)) {
                return read(parser);
            }
        }
        try (InputStream file = resources.getAssets().open("appfilter.xml")) {
            XmlPullParser parser = Xml.newPullParser();
            parser.setInput(file, "UTF-8");
            return read(parser);
        } catch (java.io.FileNotFoundException missing) {
            return new HashMap<>();
        }
    }

    private static Map<ComponentName, String> read(XmlPullParser parser) throws Exception {
        Map<ComponentName, String> items = new HashMap<>();
        for (int type = parser.next(); type != XmlPullParser.END_DOCUMENT; type = parser.next()) {
            if (type != XmlPullParser.START_TAG || !"item".equals(parser.getName())) continue;
            String component = parser.getAttributeValue(null, "component");
            String drawable = parser.getAttributeValue(null, "drawable");
            if (component == null || drawable == null) continue;
            if (component.startsWith("ComponentInfo{") && component.endsWith("}")) {
                component = component.substring(14, component.length() - 1);
            }
            ComponentName parsed = ComponentName.unflattenFromString(component);
            if (parsed != null) items.put(parsed, drawable);
            if (items.size() == MAX_ITEMS) break;
        }
        return items;
    }
}
