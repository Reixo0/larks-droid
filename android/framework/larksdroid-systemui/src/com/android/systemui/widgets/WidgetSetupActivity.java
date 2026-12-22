/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.app.Activity;
import android.app.ActivityOptions;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.util.Log;

/** Holds a widget's own setup screen, whose answer only an activity can take. */
public final class WidgetSetupActivity extends Activity {
    private static final String ID = "id", STARTED = "started";
    private static final int REQUEST = 1;
    private int id;
    private boolean answered;

    static void open(Context context, int id) {
        ActivityOptions options = ActivityOptions.makeBasic()
                .setLaunchDisplayId(android.view.Display.DEFAULT_DISPLAY);
        context.startActivity(new Intent(context, WidgetSetupActivity.class).putExtra(ID, id)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_MULTIPLE_TASK),
                options.toBundle());
    }

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        id = getIntent().getIntExtra(ID, 0);
        if (state != null && state.getBoolean(STARTED)) return;
        WidgetService service = WidgetService.running();
        if (service == null) { finish(); return; }
        try { service.startSetup(this, id, REQUEST); }
        catch (RuntimeException error) {
            Log.w("LarksWidgets", "Cannot set up widget " + id, error);
            answer(false);
        }
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        super.onSaveInstanceState(state);
        state.putBoolean(STARTED, true);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        if (request == REQUEST) answer(result == RESULT_OK);
    }

    @Override protected void onDestroy() {
        // Its window was closed: as good as going back.
        if (isFinishing()) report(false);
        super.onDestroy();
    }

    private void answer(boolean done) {
        report(done);
        finishAndRemoveTask();
    }

    private void report(boolean done) {
        if (answered) return;
        answered = true;
        WidgetService service = WidgetService.running();
        if (service != null) service.setupEnded(id, done);
    }
}
