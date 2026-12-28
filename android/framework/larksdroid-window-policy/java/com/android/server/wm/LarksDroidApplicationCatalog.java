/*
 * Copyright 2026 Droidloom
 * SPDX-License-Identifier: GPL-3.0-or-later
 * See LICENSE and LICENSES/GPL-3.0-or-later.txt for the license terms.
 */

package com.android.server.wm;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PorterDuff;
import android.graphics.Shader;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.Drawable;
import android.util.Base64;
import android.util.PathParser;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * In-process package manager/resource adapter for LarksDroid's host catalog.
 *
 * <p>Android remains authoritative for intent resolution, localized labels,
 * adaptive icons, and per-user package state. The host receives only a bounded
 * JSON snapshot or one rendered PNG and never parses APK resources itself.</p>
 */
final class LarksDroidApplicationCatalog {
    private static final int MIN_ICON_SIZE = 16;
    private static final int MAX_ICON_SIZE = 512;
    private static final Set<String> HIDDEN_PACKAGES = new HashSet<>(Arrays.asList(
            "android.larksdroid.bootstrap",
            "com.android.launcher3",
            "com.android.systemui"
    ));
    // Until the user is unlocked, Android matches only direct-boot-aware
    // activities. The catalog lists every installed launcher, so a query made
    // during boot must not read as the other applications' removal.
    private static final int INSTALLED = PackageManager.MATCH_DIRECT_BOOT_AWARE
            | PackageManager.MATCH_DIRECT_BOOT_UNAWARE;

    private LarksDroidApplicationCatalog() {}

    static JSONArray listApplications(Context context, int userId) throws Exception {
        PackageManager packageManager = context.getPackageManager();
        List<ResolveInfo> activities = new ArrayList<>(
                queryLauncherActivities(packageManager, userId, null));
        activities.removeIf(activity -> HIDDEN_PACKAGES.contains(
                activity.activityInfo.packageName));
        activities.sort(Comparator.comparing(
                activity -> component(activity).flattenToString()));

        JSONArray result = new JSONArray();
        for (ResolveInfo activity : activities) {
            ComponentName component = component(activity);
            CharSequence loadedLabel = activity.loadLabel(packageManager);
            String label = loadedLabel == null ? component.getPackageName()
                    : loadedLabel.toString();
            if (label.isEmpty()) {
                label = component.getPackageName();
            }
            JSONObject entry = new JSONObject();
            entry.put("name", label);
            entry.put("package", component.getPackageName());
            entry.put("component", component.flattenToString());
            entry.put("icon_key", iconKey(packageManager, component) + ":"
                    + Integer.toHexString(context.getResources().getConfiguration().getLocales().toLanguageTags().hashCode())
                    // Last: the host's uncut icons do not change with the shape.
                    + ":" + Integer.toHexString(mask(context).hashCode()));
            result.put(entry);
        }
        return result;
    }

    /**
     * The system's icon shape, which the host sets (ThemeBridge). This process keeps the
     * resources it started with, so its own, and AdaptiveIconDrawable's shape, are out of date.
     */
    private static String mask(Context context) {
        String mask;
        try {
            mask = context.getPackageManager().getResourcesForApplication("android")
                    .getString(com.android.internal.R.string.config_icon_mask);
        } catch (PackageManager.NameNotFoundException | RuntimeException error) {
            mask = context.getResources().getString(com.android.internal.R.string.config_icon_mask);
        }
        return mask == null ? "" : mask;
    }

    static String renderIcon(Context context, int userId, ComponentName requested, int size)
            throws Exception {
        PackageManager packageManager = context.getPackageManager();
        Drawable drawable = select(packageManager, userId, requested, size).loadIcon(packageManager);
        if (drawable == null) {
            drawable = packageManager.getDefaultActivityIcon();
        }
        if (drawable instanceof AdaptiveIconDrawable) {
            Path shape = PathParser.createPathFromPathData(mask(context));
            Matrix scale = new Matrix();
            scale.setScale(size / AdaptiveIconDrawable.MASK_SIZE, size / AdaptiveIconDrawable.MASK_SIZE);
            shape.transform(scale);
            Bitmap cut = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
            Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
            paint.setShader(new BitmapShader(whole((AdaptiveIconDrawable) drawable, size),
                    Shader.TileMode.CLAMP, Shader.TileMode.CLAMP));
            new Canvas(cut).drawPath(shape, paint);
            return png(cut);
        }
        return encode(drawable, size);
    }

    /**
     * An icon for the host to shape itself, from the app or from icon pack `pack`: "w" and a PNG
     * of an adaptive icon's uncut square, "i" and a PNG of any other icon as it is, or nothing
     * where there is none to draw (no adaptive icon of the app's own, none in the pack).
     */
    static String renderArt(Context context, int userId, ComponentName requested, int size,
            String pack) throws Exception {
        PackageManager packageManager = context.getPackageManager();
        ResolveInfo selected = select(packageManager, userId, requested, size);
        Drawable drawable = pack == null ? selected.loadIcon(packageManager)
                : LarksDroidIconPacks.icon(packageManager, pack, requested);
        if (drawable instanceof AdaptiveIconDrawable) {
            return "w" + png(whole((AdaptiveIconDrawable) drawable, size));
        }
        return pack == null || drawable == null ? "" : "i" + encode(drawable, size);
    }

    private static ResolveInfo select(PackageManager packageManager, int userId,
            ComponentName requested, int size) throws Exception {
        if (size < MIN_ICON_SIZE || size > MAX_ICON_SIZE || requested == null)
            throw new IllegalArgumentException("Invalid launcher icon request");
        if (HIDDEN_PACKAGES.contains(requested.getPackageName())) {
            throw new IllegalArgumentException("component is hidden from the host launcher");
        }
        ResolveInfo selected = null;
        for (ResolveInfo activity
                : queryLauncherActivities(packageManager, userId, requested.getPackageName())) {
            if (requested.equals(component(activity))) {
                selected = activity;
                break;
            }
        }
        if (selected == null) {
            throw new IllegalArgumentException("component is not an enabled launcher activity");
        }
        return selected;
    }

    /** What AdaptiveIconDrawable draws before it cuts its shape out of it. */
    private static Bitmap whole(AdaptiveIconDrawable icon, int size) {
        Bitmap bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        canvas.drawColor(Color.BLACK);
        int extra = Math.round(size * AdaptiveIconDrawable.getExtraInsetFraction());
        for (Drawable layer : new Drawable[] {icon.getBackground(), icon.getForeground()}) {
            if (layer == null) continue;
            layer.setBounds(-extra, -extra, size + extra, size + extra);
            layer.draw(canvas);
        }
        return bitmap;
    }

    /** `drawable`, centred in a square of `size` pixels, as a base64 PNG. */
    static String encode(Drawable drawable, int size) {
        Bitmap bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        canvas.drawColor(Color.TRANSPARENT, PorterDuff.Mode.CLEAR);
        setCenteredBounds(drawable, size);
        drawable.draw(canvas);
        return png(bitmap);
    }

    private static String png(Bitmap bitmap) {
        ByteArrayOutputStream encoded = new ByteArrayOutputStream();
        if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, encoded)) {
            bitmap.recycle();
            throw new IllegalStateException("failed to encode launcher icon");
        }
        bitmap.recycle();
        return Base64.encodeToString(encoded.toByteArray(), Base64.NO_WRAP);
    }

    @SuppressWarnings("deprecation")
    private static String iconKey(PackageManager packageManager, ComponentName component)
            throws PackageManager.NameNotFoundException {
        PackageInfo packageInfo = packageManager.getPackageInfo(component.getPackageName(), 0);
        ActivityInfo activityInfo = packageManager.getActivityInfo(component, INSTALLED);
        return Long.toUnsignedString(packageInfo.getLongVersionCode()) + ":"
                + Long.toUnsignedString(packageInfo.lastUpdateTime) + ":"
                + Integer.toUnsignedString(activityInfo.getIconResource());
    }

    private static void setCenteredBounds(Drawable drawable, int size) {
        int width = drawable.getIntrinsicWidth();
        int height = drawable.getIntrinsicHeight();
        if (width <= 0 || height <= 0) {
            drawable.setBounds(0, 0, size, size);
            return;
        }
        float scale = Math.min((float) size / width, (float) size / height);
        int renderedWidth = Math.max(1, Math.round(width * scale));
        int renderedHeight = Math.max(1, Math.round(height * scale));
        int left = (size - renderedWidth) / 2;
        int top = (size - renderedHeight) / 2;
        drawable.setBounds(left, top, left + renderedWidth, top + renderedHeight);
    }

    private static ComponentName component(ResolveInfo activity) {
        ActivityInfo info = activity.activityInfo;
        if (info == null || info.packageName == null || info.name == null) {
            throw new IllegalArgumentException("package manager returned an incomplete activity");
        }
        return new ComponentName(info.packageName, info.name);
    }

    @SuppressWarnings("unchecked")
    private static List<ResolveInfo> queryLauncherActivities(
            PackageManager packageManager, int userId, String packageName) throws Exception {
        Intent launcher = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
        if (packageName != null) {
            launcher.setPackage(packageName);
        }
        // LarksDroid's current cell runs its framework tools in Android user 0.
        // Keep that hot path entirely on the public SDK; the reflected system
        // API is reserved for future explicitly requested secondary users.
        if (userId == 0) {
            return packageManager.queryIntentActivities(launcher, INSTALLED);
        }
        Method query = packageManager.getClass().getMethod(
                "queryIntentActivitiesAsUser", Intent.class, int.class, int.class);
        query.setAccessible(true);
        return (List<ResolveInfo>) query.invoke(packageManager, launcher, INSTALLED, userId);
    }

}
