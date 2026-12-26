/* Copyright 2026 Droidloom. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.larksdroid.home;

import android.app.Activity;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;

/**
 * Idle HOME destination for the Android cell. The theme supplies the only pixels.
 *
 * Android owns this activity's lifecycle; there are no services, callbacks, views,
 * or wake locks to keep running. In particular, do not finish on creation: Android
 * must retain a home task when the last ordinary app closes. The native desktop
 * handles app selection, and this task is never registered for native export.
 */
public final class HomeActivity extends Activity {
    // Android reads game controllers itself, also while the host has something
    // else in front and this is what has the focus. Left alone, their B would be
    // Back, which ends this activity and starts it again.
    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        return isController(event.getSource()) || super.dispatchKeyEvent(event);
    }

    @Override
    public boolean dispatchGenericMotionEvent(MotionEvent event) {
        return isController(event.getSource()) || super.dispatchGenericMotionEvent(event);
    }

    private static boolean isController(int source) {
        return (source & InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD
                || (source & InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK;
    }
}
