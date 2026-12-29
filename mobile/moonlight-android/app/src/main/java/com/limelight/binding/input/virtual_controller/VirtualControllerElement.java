/**
 * Created by Karim Mreisi.
 */

package com.limelight.binding.input.virtual_controller;

import android.content.Context;

public abstract class VirtualControllerElement extends VirtualControlView {
    public static final int EID_GDB = 16;
    public static final int EID_TOUCHPAD = 65;

    protected final VirtualController virtualController;
    protected final int elementId;

    protected VirtualControllerElement(VirtualController controller, Context context, int elementId) {
        super(context, 0xF07272ED);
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
}
