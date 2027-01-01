/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.app.ActivityOptions;
import android.app.PendingIntent;
import android.app.Service;
import android.appwidget.AppWidgetHost;
import android.appwidget.AppWidgetHostView;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProviderInfo;
import android.content.BroadcastReceiver;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.graphics.drawable.Drawable;
import android.media.Image;
import android.os.Binder;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.Looper;
import android.os.Process;
import android.os.UserManager;
import android.util.Log;
import android.util.Pair;
import android.util.SparseArray;
import android.view.MotionEvent;
import android.view.View;
import android.widget.ImageView;
import android.widget.RemoteViews;
import com.android.larksdroid.runtime.HostChannel;
import java.io.BufferedOutputStream;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Hosts Android's widgets for the home screen of Larks, in a process of its own: a widget that
 * breaks its host takes no notifications with it.
 *
 * The shell says which widgets it shows and how large; it gets their pictures and returns
 * touches. One picture of a widget is under way at a time, the next leaves when the shell took it.
 */
public final class WidgetService extends Service {
    private static final String TAG = "LarksWidgets";
    static final int HOST = 0x4c41;
    private static final int MAX_REQUEST = 1 << 16, MAX_SIDE = 4096;
    private static final int JSON = 1, PICTURE = 2, SHARED = 3;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final SparseArray<WidgetSurface> shown = new SparseArray<>();
    /** Asked for while their app is being updated: shown once it is back. */
    private final SparseArray<int[]> pending = new SparseArray<>();
    /** The picker's previews among the shown, by their ids below zero. */
    private final SparseArray<ComponentName> previews = new SparseArray<>();
    private final Configuration configuration = new Configuration();
    private static volatile WidgetService running;
    private Handler sender;
    private Host host;
    private AppWidgetManager manager;
    private volatile boolean stopped;
    private boolean visible;
    private BroadcastReceiver unlocked;

    // The sender thread's own.
    private DataOutputStream out;
    /** Null until the shell reads it too. */
    private SharedPixels shared, offered;
    private final SparseArray<Image> waiting = new SparseArray<>();
    private final SparseArray<WidgetSurface> underWay = new SparseArray<>();

    @Override public IBinder onBind(Intent intent) { return new Binder(); }

    @Override public void onCreate() {
        super.onCreate();
        configuration.setTo(getResources().getConfiguration());
        HandlerThread thread = new HandlerThread("larks-widgets");
        thread.start();
        sender = new Handler(thread.getLooper());
        manager = AppWidgetManager.getInstance(this);
        if (getSystemService(UserManager.class).isUserUnlocked()) { begin(); return; }
        // Widgets belong to the user's unlocked storage.
        unlocked = new BroadcastReceiver() {
            @Override public void onReceive(Context context, Intent intent) { begin(); }
        };
        registerReceiver(unlocked, new IntentFilter(Intent.ACTION_USER_UNLOCKED));
        if (getSystemService(UserManager.class).isUserUnlocked()) begin();
    }

    private void begin() {
        if (host != null || stopped) return;
        running = this;
        host = new Host(this);
        host.startListening();
        new Thread(this::connect, "larks-widgets-reader").start();
    }

    @Override public void onDestroy() {
        stopped = true;
        running = null;
        if (unlocked != null) unregisterReceiver(unlocked);
        releaseAll();
        if (host != null) host.stopListening();
        sender.getLooper().quitSafely();
        super.onDestroy();
    }

    /**
     * Dark theme, colours and size reach a widget through its context: it is made anew. What its
     * app coloured itself is made anew by {@link WidgetRefresh}.
     */
    @Override public void onConfigurationChanged(Configuration next) {
        super.onConfigurationChanged(next);
        int changes = configuration.updateFrom(next);
        if ((changes & (ActivityInfo.CONFIG_UI_MODE | ActivityInfo.CONFIG_DENSITY
                | ActivityInfo.CONFIG_LOCALE | ActivityInfo.CONFIG_FONT_SCALE
                | ActivityInfo.CONFIG_ASSETS_PATHS)) == 0) return;
        for (int i = 0; i < shown.size(); i++) {
            WidgetSurface old = shown.valueAt(i);
            ComponentName preview = previews.get(old.id);
            if (preview != null) preview(old.id, preview, old.width, old.height, old.dpi);
            else show(old.id, old.width, old.height, old.dpi, true);
        }
    }

    // Main thread -----------------------------------------------------------

    private void handle(JSONObject request) throws Exception {
        switch (request.getString("op")) {
            case "hello": case "bye":
                releaseAll();
                // Until the shell that came says that it shares it.
                sender.post(() -> { if (offered != null) offered.clear(); });
                visible = false;
                break;
            case "visible":
                visible = request.getBoolean("on");
                for (int i = 0; i < shown.size(); i++) shown.valueAt(i).setVisible(visible);
                break;
            case "show": show(request.getInt("id"), side(request, "w"), side(request, "h"),
                    request.optInt("dpi", 0), false); break;
            case "hide":
                pending.remove(request.getInt("id"));
                release(request.getInt("id"));
                break;
            case "touch": {
                WidgetSurface widget = shown.get(request.getInt("id"));
                int action = request.getInt("a");
                if (widget != null && action >= MotionEvent.ACTION_DOWN && action <= MotionEvent.ACTION_CANCEL)
                    widget.touch(action, (float) request.getDouble("x"), (float) request.getDouble("y"));
                break;
            }
            case "add": add(request); break;
            case "remove": {
                int id = request.getInt("id");
                pending.remove(id);
                release(id);
                host.deleteAppWidgetId(id);
                break;
            }
            case "list": list(); break;
            case "preview": {
                int id = request.getInt("id");
                ComponentName provider = ComponentName.unflattenFromString(request.getString("provider"));
                if (id >= 0 || provider == null) throw new IllegalArgumentException("Invalid preview");
                preview(id, provider, side(request, "w"), side(request, "h"), request.optInt("dpi", 0));
                break;
            }
            case "setup": WidgetSetupActivity.open(this, request.getInt("id")); break;
            case "ack": case "shared": break;
            default: Log.w(TAG, "Unknown request " + request.getString("op"));
        }
    }

    private static int side(JSONObject request, String key) throws Exception {
        int side = request.getInt(key);
        if (side < 1 || side > MAX_SIDE) throw new IllegalArgumentException("Invalid widget size");
        return side;
    }

    private void show(int id, int width, int height, int dpi, boolean anew) {
        WidgetSurface old = shown.get(id);
        if (old != null && !anew && old.width == width && old.height == height && old.dpi == dpi) return;
        AppWidgetProviderInfo info = manager.getAppWidgetInfo(id);
        if (info == null) {
            release(id);
            for (int own : host.getAppWidgetIds()) {
                if (own != id) continue;
                pending.put(id, new int[] {width, height, dpi});
                return;
            }
            // Its app was uninstalled, or Android's storage was replaced.
            send(message("removed").with("id", id));
            return;
        }
        pending.remove(id);
        release(id);
        try {
            WidgetSurface widget = new WidgetSurface(this, id, width, height, dpi, visible, sender, this::frame,
                    context -> (WidgetView) host.createView(context, id, info));
            shown.put(id, widget);
            describe(widget);
        } catch (RuntimeException error) {
            Log.e(TAG, "Cannot show widget " + id, error);
            send(message("failed").with("id", id).with("reason", String.valueOf(error.getMessage())));
        }
    }

    /**
     * What a widget will look like, as Launcher3's DatabaseWidgetPreviewLoader finds it: the
     * preview its app made, its preview layout, then its picture. The shell draws the app's icon
     * for a widget with none of them.
     */
    private void preview(int id, ComponentName provider, int width, int height, int dpi) {
        release(id);
        AppWidgetProviderInfo info = null;
        for (AppWidgetProviderInfo one : manager.getInstalledProviders())
            if (one.provider.equals(provider)) info = one;
        try {
            RemoteViews layout = info == null ? null : previewLayout(info);
            Drawable picture = info == null || layout != null ? null : info.loadPreviewImage(this, dpi);
            if (layout == null && picture == null) {
                send(message("plain").with("id", id));
                return;
            }
            AppWidgetProviderInfo found = info;
            WidgetSurface surface = new WidgetSurface(this, id, width, height, dpi, visible, sender, this::frame,
                    context -> {
                WidgetView view = new WidgetView(context, WidgetService.this::interact, () -> { });
                view.setAppWidget(-1, found);
                if (layout != null) { view.updateAppWidget(layout); return view; }
                ImageView image = new ImageView(context);
                // Never larger than it is.
                image.setScaleType(ImageView.ScaleType.CENTER_INSIDE);
                image.setImageDrawable(picture);
                view.removeAllViews();
                view.addView(image, new android.widget.FrameLayout.LayoutParams(-1, -1));
                return view;
            });
            shown.put(id, surface);
            previews.put(id, provider);
            if (layout != null) {
                surface.measured = tall -> send(message("preview").with("id", id).with("height", tall));
            } else {
                float scale = Math.min(1, Math.min(width / (float) Math.max(1, picture.getIntrinsicWidth()),
                        height / (float) Math.max(1, picture.getIntrinsicHeight())));
                send(message("preview").with("id", id)
                        .with("height", Math.round(picture.getIntrinsicHeight() * scale)));
            }
        } catch (RuntimeException error) {
            Log.w(TAG, "Cannot preview " + provider, error);
            send(message("plain").with("id", id));
        }
    }

    private RemoteViews previewLayout(AppWidgetProviderInfo info) {
        int home = AppWidgetProviderInfo.WIDGET_CATEGORY_HOME_SCREEN;
        if ((info.generatedPreviewCategories & home) != 0) {
            RemoteViews made = manager.getWidgetPreview(info.provider, Process.myUserHandle(), home);
            if (made != null) return made;
        }
        return info.previewLayout == 0 ? null
                : new RemoteViews(info.provider.getPackageName(), info.previewLayout);
    }

    static WidgetService running() { return running; }

    /** Main thread, as all of an activity. */
    void startSetup(WidgetSetupActivity activity, int id, int request) {
        AppWidgetProviderInfo info = manager.getAppWidgetInfo(id);
        if (info == null || info.configure == null) throw new IllegalArgumentException("Nothing to set up");
        ActivityOptions options = ActivityOptions.makeBasic();
        options.setPendingIntentBackgroundActivityStartMode(
                ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOW_ALWAYS);
        host.startAppWidgetConfigureActivityForResult(activity, id, 0, request, options.toBundle());
    }

    void setupEnded(int id, boolean done) {
        send(message(done ? "configured" : "cancelled").with("id", id));
    }

    private void describe(WidgetSurface widget) {
        send(message("widget").with("id", widget.id).with("scrollable", widget.view.scrollable()));
    }

    private void release(int id) {
        WidgetSurface old = shown.get(id);
        if (old == null) return;
        shown.remove(id);
        previews.remove(id);
        old.release();
        sender.post(() -> {
            forget(id);
            if (shared != null) shared.leave(old);
            old.closePictures();
        });
    }

    private void releaseAll() {
        pending.clear();
        while (shown.size() > 0) release(shown.keyAt(0));
    }

    /** Takes an id for a provider; the shell places it and then asks for it with show. */
    private void add(JSONObject request) throws Exception {
        String tag = request.getString("tag");
        ComponentName provider = ComponentName.unflattenFromString(request.getString("provider"));
        int id = host.allocateAppWidgetId();
        boolean bound = false;
        try { bound = provider != null && manager.bindAppWidgetIdIfAllowed(id, provider); }
        catch (RuntimeException error) { Log.w(TAG, "Cannot bind " + provider, error); }
        AppWidgetProviderInfo info = bound ? manager.getAppWidgetInfo(id) : null;
        if (info == null) {
            host.deleteAppWidgetId(id);
            send(message("refused").with("tag", tag));
            return;
        }
        send(message("added").with("tag", tag).with("id", id).with("info", describe(info)));
    }

    private void list() throws Exception {
        JSONArray items = new JSONArray();
        for (AppWidgetProviderInfo info : manager.getInstalledProviders()) items.put(describe(info));
        send(message("providers")
                .with("dpi", getResources().getConfiguration().densityDpi)
                .with("items", items));
    }

    /** Sizes in pixels of the screen, as Android gives them. */
    private JSONObject describe(AppWidgetProviderInfo info) throws Exception {
        CharSequence label = info.loadLabel(getPackageManager());
        CharSequence description = info.loadDescription(this);
        boolean again = info.configure != null
                && (info.widgetFeatures & AppWidgetProviderInfo.WIDGET_FEATURE_RECONFIGURABLE) != 0;
        boolean optional = again
                && (info.widgetFeatures & AppWidgetProviderInfo.WIDGET_FEATURE_CONFIGURATION_OPTIONAL) != 0;
        boolean hidden = (info.widgetFeatures & AppWidgetProviderInfo.WIDGET_FEATURE_HIDE_FROM_PICKER) != 0;
        return new JSONObject().put("provider", info.provider.flattenToString())
                .put("package", info.provider.getPackageName())
                .put("app", getPackageManager().getApplicationLabel(info.providerInfo.applicationInfo).toString())
                .put("label", label == null ? "" : label.toString())
                .put("description", description == null ? "" : description.toString())
                .put("hidden", hidden).put("again", again)
                .put("min_width", info.minWidth).put("min_height", info.minHeight)
                .put("min_resize_width", info.minResizeWidth).put("min_resize_height", info.minResizeHeight)
                .put("max_resize_width", info.maxResizeWidth).put("max_resize_height", info.maxResizeHeight)
                .put("columns", info.targetCellWidth).put("rows", info.targetCellHeight)
                .put("resize", info.resizeMode).put("category", info.widgetCategory)
                .put("configure", info.configure != null && !optional);
    }

    /** A tap in a widget opens its activity on Android's own screen, not on the widget's. */
    private boolean interact(View view, PendingIntent intent, RemoteViews.RemoteResponse response) {
        Pair<Intent, ActivityOptions> options = response.getLaunchOptions(view);
        options.second.setLaunchDisplayId(android.view.Display.DEFAULT_DISPLAY);
        options.second.setPendingIntentBackgroundActivityStartMode(
                ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOW_ALWAYS);
        return RemoteViews.startPendingIntent(view, intent, options);
    }

    private final class Host extends AppWidgetHost {
        Host(Context context) { super(context, HOST, WidgetService.this::interact, Looper.getMainLooper()); }
        @Override protected AppWidgetHostView onCreateView(Context context, int id, AppWidgetProviderInfo info) {
            return new WidgetView(context, WidgetService.this::interact, () -> {
                WidgetSurface widget = shown.get(id);
                if (widget != null) describe(widget);
            });
        }
        @Override protected void onProvidersChanged() {
            SparseArray<int[]> again = pending.clone();
            for (int i = 0; i < again.size(); i++) {
                int[] size = again.valueAt(i);
                show(again.keyAt(i), size[0], size[1], size.length > 2 ? size[2] : 0, false);
            }
        }
        @Override public void onAppWidgetRemoved(int id) {
            pending.remove(id);
            release(id);
            send(message("removed").with("id", id));
        }
    }

    // Transport -------------------------------------------------------------

    private void connect() {
        while (!stopped) {
            try (HostChannel client = HostChannel.open(HostChannel.WIDGETS)) {
                DataInputStream in = new DataInputStream(client.getInputStream());
                DataOutputStream stream = new DataOutputStream(
                        new BufferedOutputStream(client.getOutputStream(), 1 << 16));
                SharedPixels memory = memory(client);
                sender.post(() -> { reset(); out = stream; shared = null; offered = memory; });
                try { read(in); }
                finally {
                    sender.post(() -> { if (out == stream) { out = null; reset(); } });
                    main.post(this::releaseAll);
                }
            } catch (Exception error) {
                Log.w(TAG, "Shell channel closed: " + error.getClass().getSimpleName());
            }
            if (!stopped) try { Thread.sleep(2000); } catch (InterruptedException error) { return; }
        }
    }

    /** The channel opens with it; without it pictures go through the channel. */
    private static SharedPixels memory(HostChannel client) throws IOException {
        android.os.ParcelFileDescriptor file = SharedPixels.receive(client);
        try { return new SharedPixels(file); }
        catch (IOException error) { Log.w(TAG, "No shared memory", error); return null; }
    }

    private void read(DataInputStream in) throws Exception {
        while (!stopped) {
            int length = in.readInt();
            if (length < 2 || length > MAX_REQUEST) throw new IOException("Invalid request size");
            byte[] bytes = new byte[length];
            in.readFully(bytes);
            if (bytes[0] != JSON) throw new IOException("Invalid request type");
            JSONObject request = new JSONObject(new String(bytes, 1, length - 1, StandardCharsets.UTF_8));
            if (request.optString("op").equals("ack")) {
                int id = request.getInt("id"), at = request.optInt("at", -1);
                sender.post(() -> { if (at < 0) taken(id); else takenAt(at); });
                continue;
            }
            if (request.optString("op").equals("shared")) {
                sender.post(() -> shared = offered);
                continue;
            }
            main.post(() -> {
                try { handle(request); }
                catch (Exception error) { Log.w(TAG, "Request failed: " + request.optString("op"), error); }
            });
        }
    }

    private static final class Message {
        final JSONObject json = new JSONObject();
        Message with(String key, Object value) {
            try { json.put(key, value); } catch (org.json.JSONException error) { throw new IllegalArgumentException(error); }
            return this;
        }
    }
    private static Message message(String type) { return new Message().with("type", type); }

    private void send(Message message) {
        byte[] bytes = message.json.toString().getBytes(StandardCharsets.UTF_8);
        sender.post(() -> {
            if (out == null) return;
            try { out.writeInt(bytes.length + 1); out.writeByte(JSON); out.write(bytes); out.flush(); }
            catch (IOException error) { broken(); }
        });
    }

    // Sender thread ---------------------------------------------------------

    private void frame(WidgetSurface from, Image image) {
        int id = from.id;
        Image old = waiting.get(id);
        waiting.remove(id);
        if (old != null) old.close();
        if (out == null) { image.close(); return; }
        // A preview hardly changes: it takes no memory for good.
        if (shared != null && id > 0 && share(from, image)) return;
        if (underWay.get(id) != null) { waiting.put(id, image); return; }
        write(from, image);
    }

    /** False when the picture has to go through the channel. */
    private boolean share(WidgetSurface from, Image image) {
        try {
            int at = shared.write(from, image);
            if (at == -2) return false;
            if (at == -1) { waiting.put(from.id, image); return true; }
            image.close();
            out.writeInt(1 + 16);
            out.writeByte(SHARED);
            out.writeInt(from.id); out.writeInt(from.width); out.writeInt(from.height); out.writeInt(at);
            out.flush();
        } catch (IOException error) { broken(); }
        catch (IllegalStateException closed) { /* The widget went; nothing was sent. */ }
        return true;
    }

    private void takenAt(int at) {
        WidgetSurface from = shared == null ? null : shared.taken(at);
        if (from == null || out == null) return;
        Image next = waiting.get(from.id);
        waiting.remove(from.id);
        if (next != null) frame(from, next);
    }

    private void write(WidgetSurface from, Image image) {
        try (image) {
            Image.Plane plane = image.getPlanes()[0];
            ByteBuffer pixels = plane.getBuffer();
            int row = image.getWidth() * 4, stride = plane.getRowStride();
            out.writeInt(1 + 12 + row * image.getHeight());
            out.writeByte(PICTURE);
            out.writeInt(from.id); out.writeInt(image.getWidth()); out.writeInt(image.getHeight());
            byte[] line = new byte[row];
            for (int y = 0; y < image.getHeight(); y++) {
                pixels.position(y * stride);
                pixels.get(line);
                out.write(line);
            }
            out.flush();
            underWay.put(from.id, from);
        } catch (IOException error) { broken(); }
        catch (IllegalStateException closed) {
            // The widget went while its picture was written: the length no longer holds.
            broken();
        }
    }

    private void taken(int id) {
        WidgetSurface from = underWay.get(id);
        underWay.remove(id);
        Image next = waiting.get(id);
        waiting.remove(id);
        if (next == null) return;
        if (from == null || out == null) next.close(); else write(from, next);
    }

    private void forget(int id) {
        Image old = waiting.get(id);
        waiting.remove(id);
        if (old != null) old.close();
        underWay.remove(id);
    }

    private void reset() {
        for (int i = 0; i < waiting.size(); i++) waiting.valueAt(i).close();
        waiting.clear();
        underWay.clear();
    }

    /** The reader sees the closed channel and connects again. */
    private void broken() {
        DataOutputStream old = out;
        out = null;
        reset();
        if (old != null) try { old.close(); } catch (IOException ignored) { }
    }
}
