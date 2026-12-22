/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.appwidget.AppWidgetHostView;
import android.content.Context;
import android.graphics.Outline;
import android.graphics.Rect;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewOutlineProvider;
import android.widget.AdapterView;
import android.widget.RemoteViews;

/** One widget, with the corners and scroll detection of Launcher3's LauncherAppWidgetHostView. */
final class WidgetView extends AppWidgetHostView {
    private final float maxRadius;
    private final Runnable changed;
    private boolean scrollable;

    WidgetView(Context context, RemoteViews.InteractionHandler handler, Runnable changed) {
        super(context, handler);
        this.changed = changed;
        // Launcher3 RoundedCornerEnforcement: Android's own radius, at most 16 dp.
        maxRadius = Math.min(16 * getResources().getDisplayMetrics().density,
                getResources().getDimension(android.R.dimen.system_app_widget_background_radius));
    }

    /** Whether a finger moving up or down belongs to a list in the widget. */
    boolean scrollable() { return scrollable; }

    @Override protected void onLayout(boolean resized, int left, int top, int right, int bottom) {
        super.onLayout(resized, left, top, right, bottom);
        boolean was = scrollable;
        scrollable = hasList(this);
        roundCorners();
        if (was != scrollable) changed.run();
    }

    private static boolean hasList(ViewGroup group) {
        for (int i = 0; i < group.getChildCount(); i++) {
            View child = group.getChildAt(i);
            if (child instanceof AdapterView
                    || (child instanceof ViewGroup inner && hasList(inner))) return true;
        }
        return false;
    }

    private void roundCorners() {
        View background = background();
        if (background == null || (background.getId() == android.R.id.background
                && background.getClipToOutline())) {
            // The widget rounds itself, or cannot be told apart: left alone, as Launcher3 does.
            setOutlineProvider(ViewOutlineProvider.BACKGROUND);
            setClipToOutline(false);
            return;
        }
        Rect bounds = new Rect(0, 0, background.getWidth(), background.getHeight());
        offsetDescendantRectToMyCoords(background, bounds);
        setOutlineProvider(new ViewOutlineProvider() {
            @Override public void getOutline(View view, Outline outline) {
                outline.setRoundRect(bounds, maxRadius);
            }
        });
        setClipToOutline(true);
        invalidateOutline();
    }

    private View background() {
        View named = find(this, 0);
        if (named != null) return named;
        return getChildCount() > 0 ? getChildAt(0) : null;
    }

    private static View find(View view, int depth) {
        if (view.getId() == android.R.id.background) return view;
        if (depth > 32 || !(view instanceof ViewGroup group)) return null;
        for (int i = 0; i < group.getChildCount(); i++) {
            View found = find(group.getChildAt(i), depth + 1);
            if (found != null) return found;
        }
        return null;
    }
}
