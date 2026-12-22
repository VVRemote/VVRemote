package com.limelight.vibe;

import static org.junit.Assert.*;

import android.app.Activity;
import android.graphics.Rect;
import android.graphics.drawable.BitmapDrawable;
import android.os.Looper;
import android.view.SurfaceView;
import android.widget.FrameLayout;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VibeDesktopPatchCompositionTest {
    private static byte[] patch(int color) {
        ByteBuffer b = ByteBuffer.allocate(12 + 4 * 2 * 2).order(ByteOrder.LITTLE_ENDIAN);
        for (int value : new int[]{2, 2, 16384, 16384, 49151, 49151}) b.putShort((short)value);
        for (int i = 0; i < 4; ++i) b.putInt(color);
        return b.array();
    }

    private static BitmapDrawable afterVsync(VibeDesktopPatchOverlay renderer) {
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(50, TimeUnit.MILLISECONDS);
        return ReflectionHelpers.getField(renderer, "drawable");
    }

    @Test
    public void reportsOnlyBatchesSubmittedForTheVisibleBase() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            SurfaceView view = new SurfaceView(activity);
            activity.setContentView(view);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(50, TimeUnit.MILLISECONDS);
            view.layout(0, 0, 320, 180);
            VibeDesktopPatchOverlay target = new VibeDesktopPatchOverlay(view);
            final int[] submissions = {0};
            VibeVideoReceiveLoop.FrameSink sink = new VibeVideoReceiveLoop.FrameSink() {
                public int onVideoAccessUnit(int t, int i, int f, int l, byte[] data, int length) { return 0; }
                public void onDesktopSubmitted() { ++submissions[0]; }
            };
            target.video(1);
            for (int i = 0; i < 100; ++i) target.update(0, 1, 0, patch(0xff445500 + i), 28, sink);
            assertEquals(0, submissions[0]);
            assertNotNull(afterVsync(target));
            assertEquals(1, submissions[0]);
            target.update(0, 1, 0, patch(0xff110022), 28, sink);
            target.video(2);
            assertNull(afterVsync(target));
            assertEquals(1, submissions[0]);
            target.update(0, 2, 0, patch(0xff112233), 28, sink);
            target.clear();
            assertNull(afterVsync(target));
            assertEquals(1, submissions[0]);
        }
    }

    @Test
    public void distantEditsRenderTogetherAndInvalidBatchCannotReplacePending() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            SurfaceView view = new SurfaceView(activity);
            activity.setContentView(view);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(50, TimeUnit.MILLISECONDS);
            VibeDesktopPatchOverlay target = new VibeDesktopPatchOverlay(view);
            ByteBuffer b = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN);
            for (int value : new int[]{0,2,0,0,32,0, 1,1,0,0,100,100, 1,1,52000,51000,65535,65535}) {
                b.putShort((short)value);
            }
            b.putInt(0xff112233).putInt(0xff445566);
            target.video(12);
            target.update(12,b.array(),44);
            b.putShort(24,(short)0);
            b.putInt(36,0xff775544);
            target.update(12,b.array(),44);
            assertEquals(0xff112233,afterVsync(target).getBitmap().getPixel(0,0));
            BitmapDrawable[] layers = ReflectionHelpers.getField(target, "layers");
            assertEquals(0xff445566,layers[1].getBitmap().getPixel(0,0));
            target.video(13);
            assertNull(afterVsync(target));
            assertNull(layers[1]);
        }
    }

    @Test
    public void newestPatchUsesSurfaceCoordinatesAndNewVideoClearsIt() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity activity = controller.get();
            SurfaceView view = new SurfaceView(activity);
            FrameLayout parent = new FrameLayout(activity);
            parent.addView(view, new FrameLayout.LayoutParams(400, 240));
            activity.setContentView(parent);
            Shadows.shadowOf(Looper.getMainLooper()).idleFor(50, TimeUnit.MILLISECONDS);
            VibeDesktopPatchOverlay target = new VibeDesktopPatchOverlay(view);
            target.video(8);
            byte[] update = patch(0xff00b597);
            target.update(7, update, update.length);
            assertNull(afterVsync(target));
            target.update(8, patch(0xff556677), update.length);
            target.update(8, update, update.length);
            update[12] = 0; // JNI can reuse the source immediately
            BitmapDrawable image = afterVsync(target);
            assertNotNull(image);
            assertEquals(new Rect(100, 60, 300, 180), image.getBounds());
            assertEquals(0xff00b597, image.getBitmap().getPixel(0, 0));
            target.video(9);
            assertNull(afterVsync(target));
            target.update(8, update, update.length);
            assertNull(afterVsync(target));
            target.update(9, update, update.length);
            target.clear();
            assertNull(afterVsync(target));
        }
    }
}
