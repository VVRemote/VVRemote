/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.view.KeyEvent;
import android.view.View;
import android.widget.FrameLayout;

import com.limelight.binding.input.virtual_controller.VirtualControlView;

import org.json.JSONException;
import org.json.JSONObject;

public abstract class keyBoardVirtualControllerElement extends VirtualControlView {
    protected final KeyBoardController virtualController;
    protected final String elementId;
    public boolean hidden;
    private int lastMoveX, lastMoveY;

    protected keyBoardVirtualControllerElement(KeyBoardController controller, Context context, String elementId) {
        super(context, 0xA3DCDCDE);
        this.virtualController = controller;
        this.elementId = elementId;
    }

    @Override protected Mode controlMode() {
        switch (virtualController.getControllerMode()) {
            case MoveButtons: return Mode.MOVE;
            case ResizeButtons: return Mode.RESIZE;
            case DisableEnableButtons: return Mode.TOGGLE;
            default: return Mode.ACTIVE;
        }
    }

    private LayoutSnappingHelper.SnapResult snap() {
        // The layout helper skips this element and invisible neighbors.
        return LayoutSnappingHelper.calculateSnappedPosition(this,
                virtualController.getElements().toArray(new View[0]), lastMoveX, lastMoveY);
    }

    @Override protected void moveTo(int left, int top) {
        lastMoveX = left;
        lastMoveY = top;
        if (controlMode() == Mode.MOVE) {
            LayoutSnappingHelper.SnapResult result = snap();
            left = result.newX;
            top = result.newY;
            if (result.didSnap || result.didAdjustSpacing) {
                virtualController.vibrate(KeyEvent.ACTION_DOWN);
            }
        }
        super.moveTo(left, top);
    }

    @Override protected void onMoveFinished() {
        if (controlMode() != Mode.MOVE) return;
        LayoutSnappingHelper.SnapResult result = snap();
        if (result.didResize) {
            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) getLayoutParams();
            params.width = result.newWidth;
            params.height = result.newHeight;
            virtualController.vibrate(KeyEvent.ACTION_DOWN);
            requestLayout();
        }
    }

    @Override public JSONObject getConfiguration() throws JSONException {
        return super.getConfiguration().put("HIDDEN", hidden);
    }

    @Override protected void restoreVisibility(JSONObject configuration) {
        hidden = configuration.optBoolean("HIDDEN", false);
        setVisibility(!hidden && (enabled || controlMode() == Mode.TOGGLE) ? VISIBLE : GONE);
    }

    @Override protected void toggleEnabled() {
        super.toggleEnabled();
        if (!hidden && controlMode() != Mode.TOGGLE) setVisibility(enabled ? VISIBLE : GONE);
        invalidate();
    }
}
