package com.limelight.vibe.files;

import android.app.Dialog;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.Window;
import android.view.WindowManager;
import android.widget.ListView;

import androidx.core.graphics.Insets;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;

import com.limelight.R;

import java.util.HashMap;

/** One floating file panel per streaming window. No remote paths are written to disk. */
final class StreamFileWindow implements View.OnTouchListener {
    private static final class Folder {
        final String path;
        int position;
        int offset;
        Folder(String path) { this.path = path; }
    }

    static final class State {
        private final HashMap<String, Folder> folders = new HashMap<>();
        float horizontal = 1f, vertical = .5f;

        static State of(View streamDecor) {
            Object previous = streamDecor.getTag(R.id.vibeFtDragHandle);
            if (previous instanceof State) return (State) previous;
            State state = new State();
            streamDecor.setTag(R.id.vibeFtDragHandle, state);
            return state;
        }

        String path(String host) {
            Folder folder = folders.get(host);
            return folder == null ? "" : folder.path;
        }

        void loaded(String host, String path, ListView list) {
            Folder last = folders.get(host);
            if (last != null && last.path.equals(path)) {
                if (list.getCount() > 0) {
                    list.setSelectionFromTop(Math.min(last.position, list.getCount() - 1), last.offset);
                }
            } else {
                folders.put(host, new Folder(path));
                list.setSelectionFromTop(0, 0);
            }
        }

        void rememberScroll(String host, String path, ListView list) {
            Folder last = folders.get(host);
            if (last == null || !last.path.equals(path) || list.getChildCount() == 0) return;
            last.position = Math.max(0, list.getFirstVisiblePosition());
            last.offset = list.getChildAt(0).getTop() - list.getListPaddingTop();
        }

        boolean unavailable(String host, String requested, String error) {
            if (requested.isEmpty() || !requested.equals(path(host))) return false;
            // These are the host filesystem's permission / deleted / modified responses.
            // A transport timeout must not erase the user's location.
            if (!error.startsWith("ERR:2:") && !error.startsWith("ERR:3:")
                    && !error.startsWith("ERR:4:")) return false;
            folders.remove(host);
            return true;
        }
    }

    private final View owner;
    private final Window dialog;
    private final State state;
    private final int slop;
    private int minX, minY, travelX, travelY, startX, startY;
    private float downX, downY;
    private boolean moving, tracking;

    private final View.OnLayoutChangeListener resized = (v, l, t, r, b, ol, ot, or, ob) -> {
        if (r - l != or - ol || b - t != ob - ot) layout();
    };

    StreamFileWindow(View owner, Dialog dialog, State state) {
        this.owner = owner;
        this.dialog = dialog.getWindow();
        this.state = state;
        slop = ViewConfiguration.get(owner.getContext()).getScaledTouchSlop();
        View grip = dialog.findViewById(R.id.vibeFtDragHandle);
        grip.setVisibility(View.VISIBLE);
        grip.setOnTouchListener(this);
        dialog.findViewById(R.id.vibeFtHostSwitcher).setOnTouchListener(this);
        dialog.findViewById(R.id.vibeFtHeader).setOnTouchListener(this);
        owner.addOnLayoutChangeListener(resized);
        layout();
    }

    void detach() {
        tracking = false;
        owner.removeOnLayoutChangeListener(resized);
    }

    private void layout() {
        tracking = false;
        DisplayMetrics dm = owner.getResources().getDisplayMetrics();
        WindowInsetsCompat insets = ViewCompat.getRootWindowInsets(owner);
        Insets cutout = insets == null ? Insets.NONE : insets.getInsets(WindowInsetsCompat.Type.displayCutout());
        int width = Math.max(1, (owner.getWidth() > 0 ? owner.getWidth() : dm.widthPixels) - cutout.left - cutout.right);
        int height = Math.max(1, (owner.getHeight() > 0 ? owner.getHeight() : dm.heightPixels) - cutout.top - cutout.bottom);
        int gap = Math.min(Math.min(width, height) / 4, Math.round(12 * dm.density));
        minX = gap + cutout.left;
        minY = gap + cutout.top;
        WindowManager.LayoutParams p = dialog.getAttributes();
        p.gravity = Gravity.TOP | Gravity.LEFT;
        p.width = Math.min(width - 2 * gap, Math.round(480 * dm.density));
        p.height = Math.min(height - 2 * gap, Math.round(640 * dm.density));
        travelX = width - 2 * gap - p.width;
        travelY = height - 2 * gap - p.height;
        p.x = minX + Math.round(state.horizontal * travelX);
        p.y = minY + Math.round(state.vertical * travelY);
        dialog.setAttributes(p);
    }

    @Override public boolean onTouch(View v, MotionEvent e) {
        int action = e.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN) {
            downX = e.getRawX();
            downY = e.getRawY();
            startX = dialog.getAttributes().x;
            startY = dialog.getAttributes().y;
            moving = false;
            tracking = true;
            return true;
        }
        if (e.getPointerCount() != 1 || action == MotionEvent.ACTION_CANCEL) tracking = false;
        if (!tracking) return true;
        int dx = Math.round(e.getRawX() - downX);
        int dy = Math.round(e.getRawY() - downY);
        if (!moving && (Math.abs(dx) > slop || Math.abs(dy) > slop)) moving = true;
        if (moving && (action == MotionEvent.ACTION_MOVE || action == MotionEvent.ACTION_UP)) {
            WindowManager.LayoutParams p = dialog.getAttributes();
            int x = Math.max(minX, Math.min(minX + travelX, startX + dx));
            int y = Math.max(minY, Math.min(minY + travelY, startY + dy));
            if (x != p.x || y != p.y) {
                if (travelX > 0) state.horizontal = (float) (x - minX) / travelX;
                if (travelY > 0) state.vertical = (float) (y - minY) / travelY;
                p.x = x;
                p.y = y;
                dialog.setAttributes(p);
            }
        }
        if (action == MotionEvent.ACTION_UP) {
            tracking = false;
            if (!moving) v.performClick();
        }
        return true;
    }
}
