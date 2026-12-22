/* Copyright 2026 Larks. SPDX-License-Identifier: GPL-3.0-or-later */
package com.android.systemui.widgets;

import android.media.Image;
import android.net.LocalSocket;
import android.os.ParcelFileDescriptor;
import android.system.ErrnoException;
import android.system.Os;
import com.android.larksdroid.runtime.HostChannel;
import java.io.FileDescriptor;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;
import java.util.HashMap;
import java.util.Map;
import java.util.TreeMap;

/**
 * The memory the shell reads the widgets' pictures from, given out in two places for each
 * widget: one is read while the next picture is written. All of the sender thread's.
 */
final class SharedPixels {
    /** Two pictures of one widget, one behind the other. */
    static final class Places {
        final WidgetSurface widget;
        private final int at, size;
        private final boolean[] taken = new boolean[2];
        private boolean gone;
        private Places(WidgetSurface widget, int at, int size) {
            this.widget = widget; this.at = at; this.size = size;
        }
    }

    private static final int PAGE = 4096;
    private final ByteBuffer memory;
    /** By where they begin. */
    private final TreeMap<Integer, Places> given = new TreeMap<>();
    private final Map<WidgetSurface, Places> byWidget = new HashMap<>();

    SharedPixels(ParcelFileDescriptor file) throws IOException {
        try (file; RandomAccessFile opened = new RandomAccessFile("/proc/self/fd/" + file.getFd(), "rw")) {
            memory = opened.getChannel().map(FileChannel.MapMode.READ_WRITE, 0, opened.length());
        }
    }

    /** The channel opens with it: one byte with the file attached. */
    static ParcelFileDescriptor receive(HostChannel channel) throws IOException {
        // Closing a socket made of a descriptor leaves the descriptor open.
        try (LocalSocket socket = new LocalSocket(channel.getFileDescriptor())) {
            if (socket.getInputStream().read() != 1) throw new IOException("No greeting");
            FileDescriptor[] found = socket.getAncillaryFileDescriptors();
            if (found == null || found.length == 0) throw new IOException("No shared file");
            try { return ParcelFileDescriptor.dup(found[0]); }
            finally {
                for (FileDescriptor one : found)
                    try { Os.close(one); } catch (ErrnoException ignored) { }
            }
        }
    }

    /** Where the picture went, -1 while both places are taken, -2 when there is no room. */
    int write(WidgetSurface widget, Image image) {
        Places places = byWidget.get(widget);
        if (places == null && (places = give(widget)) == null) return -2;
        int free = !places.taken[0] ? 0 : !places.taken[1] ? 1 : -1;
        if (free < 0) return -1;
        int at = places.at + free * places.size, row = image.getWidth() * 4;
        Image.Plane plane = image.getPlanes()[0];
        ByteBuffer from = plane.getBuffer(), to = memory.duplicate();
        int stride = plane.getRowStride();
        for (int y = 0; y < image.getHeight(); y++) {
            // The rows lie together where they can: then all of them at once.
            int bytes = stride == row ? row * image.getHeight() : row;
            from.limit(y * stride + bytes).position(y * stride);
            to.limit(at + y * row + bytes).position(at + y * row);
            to.put(from);
            if (stride == row) break;
        }
        places.taken[free] = true;
        return at;
    }

    /** The shell has read the picture at a place; the widget that may send another. */
    WidgetSurface taken(int at) {
        Map.Entry<Integer, Places> entry = given.floorEntry(at);
        if (entry == null) return null;
        Places places = entry.getValue();
        int which = (at - places.at) / places.size;
        if (which > 1) return null;
        places.taken[which] = false;
        if (!places.gone) return places.widget;
        settle(places);
        return null;
    }

    /** Its places are given away again once the shell has read them. */
    void leave(WidgetSurface widget) {
        Places places = byWidget.remove(widget);
        if (places == null) return;
        places.gone = true;
        settle(places);
    }

    /** The shell went: nobody reads any more. */
    void clear() { given.clear(); byWidget.clear(); }

    private void settle(Places places) {
        if (!places.taken[0] && !places.taken[1]) given.remove(places.at, places);
    }

    private Places give(WidgetSurface widget) {
        long size = ((long) widget.width * widget.height * 4 + PAGE - 1) / PAGE * PAGE;
        long at = 0;
        for (Places places : given.values()) {
            if (places.at - at >= 2 * size) break;
            at = places.at + 2L * places.size;
        }
        if (at + 2 * size > memory.capacity()) return null;
        Places places = new Places(widget, (int) at, (int) size);
        given.put(places.at, places);
        byWidget.put(widget, places);
        return places;
    }
}
