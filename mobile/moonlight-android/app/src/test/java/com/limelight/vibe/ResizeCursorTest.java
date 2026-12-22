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
