package com.limelight.vibe;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.view.View;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class ResizeCursorTest {
    @Test public void finalSizeVectorsAreCachedAndTheArrowRetainsItsSolidOutline() {
        PointerGlyph glyph = new PointerGlyph();
        for (int side : new int[] {72, 32, 48, 88, 120, 72}) {
            for (int kind : new int[] {1, 3, 9}) {
                assertTrue(glyph.resize(side, kind));
                assertFalse(glyph.resize(side, kind));
            }
            // Alternating shapes and moves at an unchanged scale reuse the same rasters.
            for (int n = 0; n < 100; ++n) {
                assertFalse(glyph.resize(side, 3));
                assertFalse(glyph.resize(side, 1));
            }
            Bitmap pixels = Bitmap.createBitmap(256, 256, Bitmap.Config.ARGB_8888);
            pixels.setDensity(440);
            Canvas canvas = new Canvas(pixels);
            canvas.drawColor(Color.WHITE);
            glyph.draw(canvas, 1, 80, 80);
            int y = 80 + side / 4;
            for (int x = 0; x < side / 32; ++x) {
                assertTrue("thin edge at " + side, Color.red(pixels.getPixel(80+x, y)) < 48);
            }
            assertEquals(Color.WHITE, pixels.getPixel(79, y));
            assertEquals(Color.WHITE, pixels.getPixel(80 + side / 8, y));
            pixels.recycle();
        }
    }

    @Test public void smallDiagonalStemsHaveSolidInkBetweenAntialiasingRamps() {
        ResizeCursor glyph = new ResizeCursor();
        for (int side = 20; side < 60; side++) for (int kind : new int[]{7,8}) {
            int c = side / 2, y = c + (kind == 7 ? -2 : 1);
            glyph.resize(side, kind);
            Bitmap image = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888);
            glyph.draw(new Canvas(image), kind, c, c);
            assertEquals(Color.WHITE, image.getPixel(c, kind == 7 ? c - 1 : c));
            assertEquals(0xff101010, image.getPixel(c + 1, y));
            assertEquals(128, Color.alpha(image.getPixel(c + 2, y)));
            image.recycle();
        }
    }

    @Test public void stockArrowUsesTheDpiSizeAndZoomWithoutResamplingTheView() {
        VibeLocalCursorOverlayView cursor = new VibeLocalCursorOverlayView(ApplicationProvider.getApplicationContext());
        cursor.layout(0,0,256,256);
        cursor.setUserEnabled(true);
        cursor.updatePointerPosition(315.25f, 182.75f);
        cursor.applyWireCursorShapeMessage(0, 1, true, 1, 64, 64, 2, 2, null);
        int small = 0;
        for (float zoom : new float[]{.5f, 1f, 1.5f, 2f}) {
            cursor.setVideoScale(zoom);
            Bitmap buffer = Bitmap.createBitmap(256, 256, Bitmap.Config.ARGB_8888);
            cursor.draw(new Canvas(buffer));
            int[] data = new int[256*256];
            buffer.getPixels(data, 0, 256, 0, 0, 256, 256);
            int count = 0, edge = 0;
            for (int pixel : data) {
                int alpha = Color.alpha(pixel);
                if (alpha > 0) count++;
                if (alpha > 0 && alpha < 255) edge++;
            }
            if (zoom == .5f) small = count;
            else assertTrue("stock arrow ignored scale " + zoom, count > small * zoom * zoom * 2);
            assertTrue(edge > 10);
            assertEquals(1f, cursor.getScaleX(), 0);
            assertEquals(315.25f, cursor.getX()+cursor.getHotspotX(), .51f);
            assertEquals(182.75f, cursor.getY()+cursor.getHotspotY(), .51f);
            buffer.recycle();
        }
    }
    @Test public void allDirectionsRenderOpaqueCoresWithoutBitmapScaling() {
        ResizeCursor cursor = new ResizeCursor();
        for (int side : new int[]{24,32,40,48,56,64,72,80,96,112,128,160,256}) {
            for (int kind = 5; kind <= 8; ++kind) {
                cursor.resize(side, kind);
                assertFalse(cursor.resize(side, kind));
                Bitmap b = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888);
                int c = side / 2;
                cursor.draw(new Canvas(b), kind, c, c);
                assertEquals("alpha at center", 255, Color.alpha(b.getPixel(c,c)));
                assertTrue("white core", Color.red(b.getPixel(c,c)) >= 230);
                int x = kind == 6 ? 0 : side / 6;
                int y = kind == 5 ? 0 : kind == 8 ? -side / 6 : side / 6;
                for (int sign : new int[]{-1,1}) {
                    assertTrue(Color.alpha(b.getPixel(c+sign*x,c+sign*y)) > 0);
                    assertEquals(0, Color.alpha(b.getPixel(c+sign*y,c-sign*x)));
                }
                if (kind <= 6) {
                    // Along the shaft there should be no interpolated pixels.
                    for (int n = 0; n < side; ++n) {
                        int pixel = kind == 5 ? b.getPixel(c,n) : b.getPixel(n,c);
                        assertTrue(pixel == 0 || pixel == Color.WHITE || pixel == 0xff101010);
                    }
                }
                b.recycle();
            }
        }
    }

    @Test public void slopingEdgesRetainSubpixelCoverageAndOppositeTipsAreSymmetric() {
        ResizeCursor cursor = new ResizeCursor();
        for (int side : new int[] {24, 32, 48, 72, 90, 128, 160, 256}) {
            int center = side / 2;
            for (int kind = 5; kind <= 8; kind++) {
                cursor.resize(side, kind);
                Bitmap bitmap = Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888);
                cursor.draw(new Canvas(bitmap), kind, center, center);
                int partial = 0;
                for (int y = 0; y < side; y++) for (int x = 0; x < side; x++) {
                    int color = bitmap.getPixel(x, y);
                    assertEquals(color, bitmap.getPixel(side - x - 1, side - y - 1));
                    int alpha = Color.alpha(color);
                    if (alpha > 0 && alpha < 255) partial++;
                    if (x == 0 || y == 0 || x == side - 1 || y == side - 1) assertEquals(0, alpha);
                }
                assertTrue("missing antialiasing at " + side + "px, kind " + kind, partial >= side / 2);
                assertTrue("blurred diagonal at " + side + "px, kind " + kind, partial <= side * 2);
                bitmap.recycle();
            }
        }
    }

    @Test public void stockGlyphsStayAnchoredAtFractionalZoomAndKeepAHighContrastEdge() {
        Context context = ApplicationProvider.getApplicationContext();
        VibeLocalCursorOverlayView view = new VibeLocalCursorOverlayView(context);
        view.layout(0, 0, 256, 256);
        view.setUserEnabled(true);
        view.updatePointerPosition(215.3f, 189.7f);
        for (int kind : new int[] {2,3,4,9}) {
            view.applyWireCursorShapeMessage(0,kind,true,kind,72,72,36,36,null);
            for (float scale : new float[] {.5f, .75f, 1f, 1.25f, 2f}) {
                view.setVideoScale(scale);
                assertEquals(215.3f, view.getX()+view.getHotspotX(), .51f);
                assertEquals(189.7f, view.getY()+view.getHotspotY(), .51f);
                assertEquals(1f, view.getScaleX(), 0);
                assertEquals(0, view.getCachedCursorBytes());
                Bitmap bitmap = Bitmap.createBitmap(256, 256, Bitmap.Config.ARGB_8888);
                view.draw(new Canvas(bitmap));
                int[] colors = new int[256 * 256];
                bitmap.getPixels(colors, 0, 256, 0, 0, 256, 256);
                int light = 0, dark = 0;
                for (int p : colors) {
                    if (Color.alpha(p) < 240) continue;
                    if (Color.red(p) > 220) light++;
                    if (Color.red(p) < 64) dark++;
                }
                assertTrue("no contrast for " + kind + " at " + scale, light > 3 && dark > 3);
                bitmap.recycle();
            }
        }
    }

    @Test public void wireSizeAndZoomKeepAllFourPointersCentered() {
        Context context = ApplicationProvider.getApplicationContext();
        VibeLocalCursorOverlayView pointer = new VibeLocalCursorOverlayView(context);
        pointer.setUserEnabled(true);
        pointer.updatePointerPosition(110.25f, 230.75f);
        for (int kind=5; kind<=8; ++kind) {
            pointer.applyWireCursorShapeMessage(0,kind,true,kind,72,72,36,36,null);
            for (float zoom : new float[]{.5f,.8f,1f,1.25f,2f}) {
                pointer.setVideoScale(zoom);
                assertEquals(0, pointer.getCachedCursorBytes());
                assertEquals(kind, pointer.getCurrentCursorKind());
                assertEquals(110.25f, pointer.getX()+pointer.getHotspotX()*pointer.getScaleX(),.51f);
                assertEquals(230.75f, pointer.getY()+pointer.getHotspotY()*pointer.getScaleY(),.51f);
                pointer.placeVirtualPointer(300,425,300,425);
                assertTrue(pointer.getScaleX()>0 && pointer.getScaleY()>0);
                assertEquals(300, pointer.getX()+pointer.getHotspotX()*pointer.getScaleX(),.51);
                assertEquals(425, pointer.getY()+pointer.getHotspotY()*pointer.getScaleY(),.51);
                pointer.releaseVirtualPointer();
            }
        }
        for (int kind : new int[]{1,2,3,4,9}) {
            pointer.applyWireCursorShapeMessage(0,kind,true,kind,0,0,0,0,null);
            assertEquals(kind,pointer.getCurrentCursorKind());
            assertEquals(1f,pointer.getScaleX(),0f);
            assertEquals(1f,pointer.getScaleY(),0f);
        }
        pointer.applyWireCursorShapeMessage(0,0,false,10,0,0,0,0,null);
        assertEquals(View.GONE,pointer.getVisibility());
    }
}
