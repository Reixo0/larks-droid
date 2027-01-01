/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.content.Context;
import android.graphics.PixelFormat;
import android.hardware.HardwareBuffer;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.hardware.display.VirtualDisplayConfig;
import android.media.Image;
import android.media.ImageReader;
import android.os.Bundle;
import android.os.Handler;
import android.os.SystemClock;
import android.util.Log;
import android.util.SizeF;
import android.view.InputDevice;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.widget.FrameLayout;
import java.util.List;

/**
 * A widget in a window of its own on a private display the size of the widget.
 *
 * A window, because clocks, lists and animations only run in one; a private display, because
 * nothing of it may show on Android's screen. It draws only when the widget changes.
 */
final class WidgetSurface {
    /** Pixels of one picture; the receiver closes the image. */
    interface Frames { void frame(WidgetSurface from, Image image); }

    final int id, width, height, dpi;
    final WidgetView view;
    private final ImageReader reader;
    private final VirtualDisplay display;
    private final WindowManager windows;
    private final FrameLayout root;
    private long down;
    private boolean touching;

    /** Makes the widget's view for the context of the window that will show it. */
    /** Told how much of its height a preview's content takes. */
    java.util.function.IntConsumer measured;
    private int contentHeight = -1;

    interface Views { WidgetView create(Context context); }

    WidgetSurface(Context context, int id, int width, int height, int dpi, boolean visible,
            Handler frameHandler, Frames frames, Views views) {
        this.id = id; this.width = width; this.height = height; this.dpi = dpi;
        int effectiveDpi = dpi >= 72 && dpi <= 1280
                ? dpi : context.getResources().getConfiguration().densityDpi;
        reader = ImageReader.newInstance(width, height, PixelFormat.RGBA_8888, 3,
                HardwareBuffer.USAGE_CPU_READ_OFTEN | HardwareBuffer.USAGE_GPU_COLOR_OUTPUT
                        | HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE);
        reader.setOnImageAvailableListener(from -> {
            try {
                Image image = from.acquireLatestImage();
                if (image != null) frames.frame(this, image);
            } catch (IllegalStateException closed) { /* Released while a picture was on its way. */ }
        }, frameHandler);
        VirtualDisplay made = null;
        try {
            DisplayManager displays = context.getSystemService(DisplayManager.class);
            // As fast as the screen: a virtual display runs at 60 Hz unless asked.
            VirtualDisplayConfig.Builder config = new VirtualDisplayConfig.Builder(
                    "larks-widget-" + id, width, height, effectiveDpi)
                    .setFlags(DisplayManager.VIRTUAL_DISPLAY_FLAG_OWN_CONTENT_ONLY)
                    .setRequestedRefreshRate(displays.getDisplay(android.view.Display.DEFAULT_DISPLAY)
                            .getMode().getRefreshRate());
            if (visible) config.setSurface(reader.getSurface());
            made = displays.createVirtualDisplay(config.build());
            if (made == null) throw new IllegalStateException("No virtual display");
            Context window = context.createWindowContext(made.getDisplay(),
                    WindowManager.LayoutParams.TYPE_PRIVATE_PRESENTATION, null);
            windows = window.getSystemService(WindowManager.class);
            view = views.create(window);
            float density = window.getResources().getDisplayMetrics().density;
            // A preview in the picker is of no widget Android knows.
            if (id > 0) view.updateAppWidgetSize(new Bundle(),
                    List.of(new SizeF(width / density, height / density)));
            root = new FrameLayout(window);
            if (id < 0) {
                // Drawn past its edges until it is shrunk to fit.
                root.setClipChildren(false);
                view.setClipChildren(false);
                view.setClipToPadding(false);
                view.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> fit());
            }
            root.addView(view, new FrameLayout.LayoutParams(-1, -1));
            WindowManager.LayoutParams layout = new WindowManager.LayoutParams(-1, -1,
                    WindowManager.LayoutParams.TYPE_PRIVATE_PRESENTATION,
                    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                            | WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN
                            | WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
                    PixelFormat.TRANSLUCENT);
            layout.setTitle("Larks widget " + id);
            layout.setFitInsetsTypes(0);
            windows.addView(root, layout);
        } catch (RuntimeException error) {
            if (made != null) made.release();
            reader.close();
            throw error;
        }
        display = made;
    }

    /**
     * WidgetCell.updateAppWidgetHostScale: a preview laid out larger than the widget is shrunk
     * until all of it shows.
     */
    private void fit() {
        if (view.getChildCount() != 1 || width == 0 || height == 0) return;
        View content = view.getChildAt(0);
        float across = 2 * Math.max(width / 2f - content.getLeft(), content.getRight() - width / 2f);
        float down = 2 * Math.max(height / 2f - content.getTop(), content.getBottom() - height / 2f);
        float scale = across <= 0 || down <= 0 ? 1
                : Math.min(1, Math.min(width / across, height / down));
        view.setScaleX(scale);
        view.setScaleY(scale);
        int tall = Math.min(height, Math.round(content.getHeight() * scale));
        if (measured != null && tall != contentHeight) measured.accept(contentHeight = tall);
    }

    /** Without a surface the display is off: the widget stops drawing and its clocks stop. */
    void setVisible(boolean visible) { display.setSurface(visible ? reader.getSurface() : null); }

    void touch(int action, float x, float y) {
        long now = SystemClock.uptimeMillis();
        if (action == MotionEvent.ACTION_DOWN) { down = now; touching = true; }
        else if (!touching) return;
        MotionEvent event = MotionEvent.obtain(down, now, action, x, y, 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        try { root.dispatchTouchEvent(event); } finally { event.recycle(); }
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) touching = false;
    }

    void release() {
        try { windows.removeViewImmediate(root); }
        catch (RuntimeException error) { Log.w("LarksWidgets", "Window was already gone", error); }
        display.release();
    }

    /** On the frame handler's thread, which may still be reading a picture. */
    void closePictures() { reader.close(); }
}
