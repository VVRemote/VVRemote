package com.limelight.binding.video;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.text.Layout;
import android.text.Spanned;
import android.view.ContextThemeWrapper;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, qualifiers = "zh-rCN-land-440dpi", shadows = ShadowMoonBridge.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class CompactHudTextTest {
    Context context;
    FrameLayout screen;
    View panel;
    TextView lite;

    @Before public void inflate() {
        context = new ContextThemeWrapper(ApplicationProvider.getApplicationContext(), R.style.StreamTheme);
        screen = new FrameLayout(context);
        LayoutInflater.from(context).inflate(R.layout.activity_game, screen, true);
        panel = screen.findViewById(R.id.performanceOverlay);
        lite = screen.findViewById(R.id.performanceOverlayLite);
        lite.setVisibility(View.VISIBLE);
    }

    static VideoPerfHudFormatter.PerfHudSnapshot sample(int ms, boolean patches, boolean swipe) {
        VideoStats stats = new VideoStats();
        VideoStatsFps fps = new VideoStatsFps();
        if (ms > 0) {
            stats.recordDecode(750000);
            stats.totalFrames = 100;
            stats.framesLost = ms >= 10 ? 10 : 0;
            fps.renderedFps = ms >= 10 ? 120 : 99;
        }
        if (patches) {
            fps.submittedPerSecond = 9;
            fps.updatesPerSecond = 100;
        }
        if (swipe) {
            stats.swipeInputUs = 9000;
            stats.swipeReceiveUs = 10000;
            stats.swipeSubmitUs = 12000;
        }
        return new VideoPerfHudFormatter.PerfHudSnapshot(true, 3200, 2136, "av1", stats, fps,
                ms > 0 ? ((long) ms * 1000 << 32) | 120L : -1, true,
                ms == 0 ? 0 : 1, ms >= 10 ? 12000000 : 320000, ms > 0 ? 1000 : -1);
    }

    void show(int width, boolean bottom, int ms, boolean patches, boolean swipe, String debug) {
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) panel.getLayoutParams();
        params.gravity = (bottom ? Gravity.BOTTOM : Gravity.TOP) | Gravity.CENTER_HORIZONTAL;
        panel.setLayoutParams(params);
        lite.setText(CompactHudText.format(lite, sample(ms, patches, swipe), bottom, debug));
        screen.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(2136, View.MeasureSpec.EXACTLY));
        screen.layout(0, 0, width, 2136);
    }

    private float[] anchors() {
        Layout layout = lite.getLayout();
        Spanned text = (Spanned) lite.getText();
        int start = text.toString().indexOf(context.getString(R.string.perf_overlay_lite_bandwidth));
        int line = layout.getLineForOffset(start);
        CompactHudText.Cell[] cells = text.getSpans(start, layout.getLineEnd(line), CompactHudText.Cell.class);
        assertEquals(text.toString(), 7, cells.length);
        float[] xy = new float[8];
        xy[0] = panel.getTop() + lite.getTop() + lite.getTotalPaddingTop() + layout.getLineBaseline(line);
        for (int i = 0; i < cells.length; ++i) {
            xy[i + 1] = lite.getLeft() + lite.getTotalPaddingLeft() +
                    layout.getPrimaryHorizontal(text.getSpanStart(cells[i]));
            if (i > 0) assertTrue(xy[i + 1] > xy[i]);
        }
        return xy;
    }

    @Test public void edgeRowStaysPutAcrossDigitUnitAndSampleChanges() {
        for (boolean bottom : new boolean[]{false, true}) {
            show(3200, bottom, 9, false, false, null);
            assertEquals(1, lite.getLineCount());
            assertTrue(lite.getText().toString().contains("9.00 ms"));
            float[] origin = anchors();
            show(3200, bottom, 10, false, false, null);
            assertArrayEquals(origin, anchors(), 1f);
            for (int delay : new int[]{0, 10, 99, 100, 999}) {
                show(3200, bottom, delay, true, true, null);
                assertEquals(2, lite.getLineCount());
                String[] lines = lite.getText().toString().split("\n");
                assertTrue(lines[bottom ? 0 : 1].contains("滑动最大间隔"));
                assertTrue(lines[bottom ? 1 : 0].contains("数据报丢包"));
                assertArrayEquals(origin, anchors(), 1f);
            }
            show(3200, bottom, 10, false, true, "P95 20.0 ms");
            assertEquals(3, lite.getLineCount());
            String[] lines = lite.getText().toString().split("\n");
            assertEquals("P95 20.0 ms", lines[bottom ? 0 : 2]);
            assertTrue(lines[1].contains("局部提交 —") && lines[1].contains("触摸 9.00 ms"));
            assertArrayEquals(origin, anchors(), 1f);
        }
    }

    @Test @Config(qualifiers = "en-rUS-land-440dpi")
    public void narrowWindowsBreakOnlyBetweenMetrics() {
        for (int width : new int[]{880, 1080, 1920, 3200}) {
            show(width, true, 10, true, true, null);
            Layout layout = lite.getLayout();
            Spanned text = (Spanned) lite.getText();
            assertTrue(text.toString().contains("RTT 10.00 ms"));
            assertTrue(text.toString().contains("Video 120.00 FPS"));
            assertEquals("expected all columns", 12,
                    text.getSpans(0, text.length(), CompactHudText.Cell.class).length);
            for (CompactHudText.Cell cell : text.getSpans(0, text.length(), CompactHudText.Cell.class)) {
                assertEquals(layout.getLineForOffset(text.getSpanStart(cell)),
                        layout.getLineForOffset(text.getSpanEnd(cell) - 1));
            }
            for (int i = 0; i < layout.getLineCount(); ++i) {
                assertTrue(layout.getLineWidth(i) <= layout.getWidth() + 1);
                assertEquals(0, layout.getEllipsisCount(i));
            }
            Bitmap surface = Bitmap.createBitmap(lite.getWidth(), lite.getHeight(), Bitmap.Config.ARGB_8888);
            lite.draw(new Canvas(surface));
            surface.recycle();
        }
    }
}
