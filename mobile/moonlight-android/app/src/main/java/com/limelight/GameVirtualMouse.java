package com.limelight;

import android.annotation.SuppressLint;
import android.graphics.RectF;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.StateListDrawable;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.binding.input.evdev.EvdevListener;
import com.limelight.vibe.VibeLocalCursorOverlayView;

/** A pointer and a compact three-button mouse. Only the handle and keys consume touches. */
final class GameVirtualMouse extends FrameLayout {
    private final Game game;
    private final GameStylusAndTouchPacketSender mapper;
    private final LinearLayout controls;
    private VibeLocalCursorOverlayView pointer;
    private boolean sharedPointer;
    private boolean usingHardware;
    private final VirtualMouseWheel wheelView;
    private final float[] norm = new float[2];
    private final RectF bounds = new RectF();
    private final RectF image = new RectF();
    private final int slop;
    private Insets safe = Insets.NONE;
    private float x, y, startX, startY, lastX, lastY, wheel;
    private int activeButton, held;
    private boolean initialized, dragging, above;
    private int keyboardTop;
    private View active;
    private static final int MOVE = 0;
    private static final int LEFT = EvdevListener.BUTTON_LEFT;
    private static final int MIDDLE = EvdevListener.BUTTON_MIDDLE;
    private static final int RIGHT = EvdevListener.BUTTON_RIGHT;

    GameVirtualMouse(Game game, FrameLayout root, GameStylusAndTouchPacketSender mapper) {
        super(root.getContext());
        this.game = game;
        this.mapper = mapper;
        slop = ViewConfiguration.get(getContext()).getScaledTouchSlop();
        setVisibility(GONE);
        setLayoutDirection(LAYOUT_DIRECTION_LTR);
        setMotionEventSplittingEnabled(false);
        bindPointer();
        controls = new LinearLayout(getContext());
        controls.setGravity(Gravity.CENTER);
        controls.setMotionEventSplittingEnabled(false);
        controls.setPadding(dp(3), dp(3), dp(3), dp(3));
        controls.setBackground(shape(0xf21a2532, 15, 0x708caabe));
        controls.setElevation(dp(4));
        addKey(MOVE, R.string.live_mouse_move);
        addKey(LEFT, R.string.live_mouse_left);
        addKey(MIDDLE, R.string.live_mouse_wheel);
        addKey(RIGHT, R.string.live_mouse_right);
        addView(controls, new LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT));
        wheelView = new VirtualMouseWheel(getContext());
        addView(wheelView, new LayoutParams(dp(46), dp(164)));
        setWillNotDraw(false);
        root.addView(this, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        ViewCompat.setOnApplyWindowInsetsListener(this, (v, insets) -> {
            safe = insets.getInsets(WindowInsetsCompat.Type.systemBars()
                    | WindowInsetsCompat.Type.displayCutout() | WindowInsetsCompat.Type.systemGestures()
                    | WindowInsetsCompat.Type.ime());
            position();
            return insets;
        });
    }

    private int dp(int value) { return Math.round(value * getResources().getDisplayMetrics().density); }

    private GradientDrawable shape(int color, int radius, int border) {
        GradientDrawable result = new GradientDrawable();
        result.setColor(color);
        result.setCornerRadius(dp(radius));
        if (border != 0) result.setStroke(Math.max(dp(1), 1), border);
        return result;
    }

    @SuppressLint("ClickableViewAccessibility")
    private void addKey(int id, int label) {
        TextView key = new TextView(getContext());
        key.setText(id == MOVE ? "✥" : getResources().getString(label));
        key.setContentDescription(getResources().getString(id == MIDDLE ? R.string.live_mouse_wheel_tip : label));
        key.setGravity(Gravity.CENTER);
        key.setTextSize(id == MOVE ? 23 : 12);
        key.setSingleLine(true);
        key.setTextColor(id == MOVE ? 0xff70ead3 : 0xfff5f9fc);
        StateListDrawable colors = new StateListDrawable();
        colors.addState(new int[]{android.R.attr.state_pressed}, shape(0xff087666, 11, 0));
        colors.addState(new int[0], shape(id == MOVE ? 0 : 0xff344455, 11, 0));
        key.setBackground(colors);
        key.setOnTouchListener((v, e) -> handle(v, id, e));
        key.setOnClickListener(v -> {
            if (id == MOVE || !canSend()) return;
            resumeVirtualControl();
            sendPosition();
            int b = mapped(id);
            game.mouseButtonEvent(b, true);
            game.mouseButtonEvent(b, false);
        });
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(dp(id == MOVE ? 46 : 52), dp(48));
        lp.leftMargin = dp(1);
        lp.rightMargin = dp(1);
        controls.addView(key, lp);
    }

    private int mapped(int button) {
        if (!game.prefConfig.swapVirtualButtons) return button;
        return button == LEFT ? RIGHT : button == RIGHT ? LEFT : button;
    }

    private boolean canSend() {
        return getVisibility() == VISIBLE && game.connected && game.grabbedInput
                && !game.sessionTornDown && game.hasActiveInputTransport() && !game.isSidebarMenuOpen();
    }

    private boolean handle(View key, int id, MotionEvent e) {
        if (!canSend()) {
            cancel(true);
            return true;
        }
        float rawX = e.getRawX(), rawY = e.getRawY();
        int action = e.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            cancel(true);
            resumeVirtualControl();
            active = key;
            activeButton = mapped(id);
            key.setPressed(true);
            startX = lastX = rawX;
            startY = lastY = rawY;
            wheel = 0;
            if (id == MIDDLE) {
                float maxY = getHeight() - safe.bottom - dp(6);
                if (keyboardTop > 0) maxY = Math.min(maxY, keyboardTop - dp(4));
                wheelView.expand(controls.getX() + key.getX() + key.getWidth()*.5f,
                        controls.getY()+key.getY()+key.getHeight()*.5f, safe.top+dp(6), maxY);
            }
            if (id != MOVE) sendPosition();
            if (id == LEFT || id == RIGHT) {
                held = activeButton;
                game.mouseButtonEvent(held, true);
            }
        } else if (action == MotionEvent.ACTION_CANCEL || action == MotionEvent.ACTION_POINTER_DOWN) {
            cancel(true);
        } else if (active == key) {
            if (action == MotionEvent.ACTION_MOVE) {
                float dx = rawX - startX, dy = rawY - startY;
                if (!dragging && dx * dx + dy * dy <= slop * slop) return true;
                dragging = true;
                if (activeButton == MIDDLE) {
                    wheelView.move(dy);
                    wheel += (lastY - rawY) / Math.max(1, dp(18));
                    int ticks = Math.max(-127, Math.min(127, (int) wheel));
                    if (ticks != 0) {
                        game.mouseVScroll((byte) ticks);
                        wheel -= ticks;
                    }
                } else {
                    x += rawX - lastX;
                    y += rawY - lastY;
                    position();
                    sendPosition();
                }
                lastX = rawX;
                lastY = rawY;
            } else if (action == MotionEvent.ACTION_UP) {
                if (activeButton == MIDDLE && !dragging) {
                    held = MIDDLE;
                    game.mouseButtonEvent(held, true);
                }
                boolean scroll = activeButton == MIDDLE;
                if (scroll) wheelView.collapse(true);
                release(true);
            }
        }
        return true;
    }

    void cancel(boolean emit) {
        wheelView.collapse(false);
        release(emit);
    }

    // Hardware events over the floating keys belong to the stream underneath.
    // Touchscreen taps on the keys continue to drive the virtual mouse.
    @Override public boolean dispatchTouchEvent(MotionEvent event) {
        return !GameTrackpadInput.isExternalPointer(event) && super.dispatchTouchEvent(event);
    }

    @Override public boolean dispatchGenericMotionEvent(MotionEvent event) {
        return !GameTrackpadInput.isExternalPointer(event) && super.dispatchGenericMotionEvent(event);
    }

    // A surface, session or QUIC handle can be replaced without recreating
    // the three-button controls. Keep only one owner of the visible glyph.
    private void bindPointer() {
        VibeLocalCursorOverlayView live = game.conn == null && game.vibeSessionCoordinator != null
                ? game.vibeSessionCoordinator.getLocalCursorOverlay() : null;
        if (live != null && live == pointer) return;
        if (pointer != null && live == null && !sharedPointer) {
            pointer.setUserEnabled(allowFallback());
            return;
        }
        if (pointer != null) {
            pointer.releaseVirtualPointer();
            pointer.setUserEnabled(false);
            if (!sharedPointer) removeView(pointer);
        }
        sharedPointer = live != null;
        if (sharedPointer) {
            pointer = live;
        } else {
            pointer = new VibeLocalCursorOverlayView(getContext());
            pointer.setUserEnabled(allowFallback());
            addView(pointer, 0);
        }
        if (getVisibility() == VISIBLE && initialized && !usingHardware) {
            pointer.placeVirtualPointer(x, y, bounds.right, bounds.bottom);
        }
    }

    // In host-composited mode the video already contains the pointer.
    private boolean allowFallback() {
        return !usingHardware && (game.conn != null || game.vibeSessionCoordinator == null
                || (game.prefConfig != null && game.prefConfig.enableVspLocalHwCursor));
    }

    void useHardwarePointer() {
        if (getVisibility() != VISIBLE) return;
        if (!sharedPointer) bindPointer();
        if (usingHardware) return;
        cancel(true);
        usingHardware = true;
        pointer.releaseVirtualPointer();
        if (!sharedPointer) pointer.setUserEnabled(false);
    }

    private void resumeVirtualControl() {
        if (!sharedPointer) bindPointer();
        if (!usingHardware) return;
        if (pointer.readRemotePosition(norm)) {
            x = norm[0];
            y = norm[1];
            initialized = true;
        }
        usingHardware = false;
        if (!sharedPointer) pointer.setUserEnabled(allowFallback());
        position();
    }

    private void release(boolean emit) {
        if (held != 0 && emit) game.mouseButtonEvent(held, false);
        held = 0;
        if (active != null) active.setPressed(false);
        active = null;
        dragging = false;
    }

    @Override public boolean gatherTransparentRegion(android.graphics.Region region) {
        if (getVisibility() == VISIBLE) {
            if (region != null) region.setEmpty();
            return false;
        }
        return super.gatherTransparentRegion(region);
    }

    void setShown(boolean show) {
        if (show) bindPointer();
        if (show == (getVisibility() == VISIBLE)) return;
        if (show) {
            setVisibility(VISIBLE);
            usingHardware = sharedPointer && pointer.readRemotePosition(norm);
            if (!sharedPointer) pointer.setUserEnabled(allowFallback());
            position();
            ViewCompat.requestApplyInsets(this);
        } else {
            pointer.releaseVirtualPointer();
            cancel(true);
            setVisibility(GONE);
        }
        if (getParent() != null) getParent().requestTransparentRegion(this);
    }

    @Override protected void onDetachedFromWindow() {
        pointer.releaseVirtualPointer();
        cancel(true);
        super.onDetachedFromWindow();
    }

    private void sendPosition() {
        if (!initialized) return;
        mapper.mapViewPointToStreamNormalized(this, x, y, norm);
        if (game.conn != null) {
            game.conn.sendMousePosition((short) Math.round(norm[0] * 32767f),
                    (short) Math.round(norm[1] * 32767f), (short) 32767, (short) 32767);
        } else if (game.vibeSessionCoordinator != null) {
            game.vibeSessionCoordinator.dispatchAbsoluteMouseNormalized(
                    Math.round(norm[0] * 65535f), Math.round(norm[1] * 65535f));
        }
    }

    @Override protected void onLayout(boolean changed, int l, int t, int r, int b) {
        super.onLayout(changed, l, t, r, b);
        if (initialized && changed && bounds.width() > 0 && bounds.height() > 0) {
            x = (x - bounds.left) / bounds.width() * getWidth();
            y = (y - bounds.top) / bounds.height() * getHeight();
        }
        position();
    }

    private static float clamp(float value, float from, float to) {
        return Math.max(from, Math.min(value, to));
    }

    void setKeyboardTop(int top) {
        if (keyboardTop == top) return;
        keyboardTop = top;
        position();
    }

    private void position() {
        if (getVisibility() != VISIBLE || getWidth() <= 0 || getHeight() <= 0 || game.streamContainer == null) return;
        bounds.set(0, 0, getWidth() - 1, getHeight() - 1);
        View surface = game.streamContainer.getSurfaceView();
        if (surface != null && surface.getWidth() > 0 && surface.getHeight() > 0) {
            image.set(0, 0, surface.getWidth(), surface.getHeight());
            surface.getMatrix().mapRect(image);
            image.offset(surface.getLeft(), surface.getTop());
            game.streamContainer.getMatrix().mapRect(image);
            image.offset(game.streamContainer.getLeft(), game.streamContainer.getTop());
            bounds.intersect(image);
        }
        if (!initialized) {
            x = bounds.centerX();
            y = bounds.centerY();
            initialized = true;
        }
        x = clamp(x, bounds.left, bounds.right);
        y = clamp(y, bounds.top, bounds.bottom);
        float usableBottom = getHeight() - safe.bottom;
        if (keyboardTop > 0) usableBottom = Math.min(usableBottom, keyboardTop);
        if (!usingHardware) pointer.placeVirtualPointer(x, y, bounds.right, bounds.bottom);
        float minY = safe.top + dp(6);
        float maxY = usableBottom - dp(6) - controls.getHeight();
        int gap = dp(34);
        if (y + gap > maxY) above = true;
        else if (y - gap - controls.getHeight() < minY) above = false;
        controls.setX(clamp(x - dp(27), safe.left + dp(6),
                getWidth() - safe.right - controls.getWidth() - dp(6)));
        controls.setY(clamp(above ? y - gap - controls.getHeight() : y + gap, minY, maxY));
    }

}
