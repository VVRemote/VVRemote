package com.limelight.ui.sidebar;

import android.app.Activity;
import android.graphics.Region;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import com.limelight.R;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import java.time.Duration;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class FloatingMenuButtonTest {
    @Test public void dragAndSnapStayCompositedAboveTheSurface() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        activity.setTheme(R.style.AppTheme);
        FrameLayout content = new FrameLayout(activity);
        FloatingMenuButton button = new FloatingMenuButton(activity, null);
        content.addView(button, 44, 44);
        activity.setContentView(content);
        button.setOnTouchListener((v, event) -> true);
        button.layout(0, 0, 44, 44);
        for (int action : new int[]{MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP}) {
            MotionEvent e = MotionEvent.obtain(0, 100, action, 12, 12, 0);
            try { assertTrue(button.dispatchTouchEvent(e)); } finally { e.recycle(); }
            button.setTranslationX(350);
            Region mask = new Region(0, 0, 800, 600);
            assertFalse(button.gatherTransparentRegion(mask));
            assertTrue(mask.isEmpty());
            assertEquals(View.VISIBLE, button.getVisibility());
        }
        Shadows.shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(340));
        Region idle = new Region(0, 0, 800, 600);
        button.gatherTransparentRegion(idle);
        assertFalse(idle.isEmpty());
    }
}
