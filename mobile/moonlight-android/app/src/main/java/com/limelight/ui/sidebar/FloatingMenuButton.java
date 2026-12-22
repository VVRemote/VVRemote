package com.limelight.ui.sidebar;

import android.content.Context;
import android.graphics.Region;
import android.util.AttributeSet;
import android.view.MotionEvent;
import android.view.View;
import androidx.appcompat.widget.AppCompatImageButton;

/** A translated overlay above a SurfaceView must not be clipped to its old transparent region. */
public final class FloatingMenuButton extends AppCompatImageButton {
    private boolean moving;
    private final Runnable settled = () -> setMoving(false);

    public FloatingMenuButton(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    private void setMoving(boolean value) {
        if (moving == value) return;
        moving = value;
        if (getParent() != null) getParent().requestTransparentRegion(this);
    }

    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            removeCallbacks(settled);
            setMoving(true);
        }
        boolean handled = super.dispatchTouchEvent(event);
        if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL
                || (action == MotionEvent.ACTION_DOWN && !handled)) {
            // Keep composition enabled while the button snaps to its new edge.
            removeCallbacks(settled);
            postDelayed(settled, 320L);
        }
        return handled;
    }

    @Override public boolean gatherTransparentRegion(Region region) {
        if (moving && getVisibility() == VISIBLE) {
            if (region != null) region.setEmpty();
            return false;
        }
        return super.gatherTransparentRegion(region);
    }

    @Override protected void onVisibilityChanged(View changedView, int visibility) {
        super.onVisibilityChanged(changedView, visibility);
        if (visibility != VISIBLE && moving) {
            removeCallbacks(settled);
            setMoving(false);
        }
    }

    @Override protected void onDetachedFromWindow() {
        removeCallbacks(settled);
        moving = false;
        super.onDetachedFromWindow();
    }
}
