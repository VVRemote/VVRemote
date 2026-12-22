package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.view.Gravity;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;

import static android.view.KeyEvent.*;
import static android.view.ViewGroup.LayoutParams.MATCH_PARENT;

/** Both layouts share the same key views and codes. Only the row breaks differ. */
final class PcKeyboardPages {
    private PcKeyboardPages() {}

    private static final int[][] NARROW = {
        {KEYCODE_ESCAPE, KEYCODE_F1, KEYCODE_F2, KEYCODE_F3, KEYCODE_F4, KEYCODE_F5, KEYCODE_F6,
                KEYCODE_INSERT, KEYCODE_FORWARD_DEL},
        {KEYCODE_F7, KEYCODE_F8, KEYCODE_F9, KEYCODE_F10, KEYCODE_F11, KEYCODE_F12,
                KEYCODE_MOVE_HOME, KEYCODE_MOVE_END, KEYCODE_PAGE_UP, KEYCODE_PAGE_DOWN},
        {KEYCODE_GRAVE, KEYCODE_1, KEYCODE_2, KEYCODE_3, KEYCODE_4, KEYCODE_5, KEYCODE_6, KEYCODE_7,
                KEYCODE_8, KEYCODE_9, KEYCODE_0},
        {KEYCODE_MINUS, KEYCODE_EQUALS, KEYCODE_LEFT_BRACKET, KEYCODE_RIGHT_BRACKET, KEYCODE_BACKSLASH,
                KEYCODE_SEMICOLON, KEYCODE_APOSTROPHE, KEYCODE_COMMA, KEYCODE_PERIOD, KEYCODE_SLASH},
        {KEYCODE_Q, KEYCODE_W, KEYCODE_E, KEYCODE_R, KEYCODE_T, KEYCODE_Y, KEYCODE_U, KEYCODE_I, KEYCODE_O, KEYCODE_P},
        {KEYCODE_TAB, KEYCODE_A, KEYCODE_S, KEYCODE_D, KEYCODE_F, KEYCODE_G, KEYCODE_H, KEYCODE_J, KEYCODE_K, KEYCODE_L},
        {KEYCODE_SHIFT_LEFT, KEYCODE_Z, KEYCODE_X, KEYCODE_C, KEYCODE_V, KEYCODE_B, KEYCODE_N, KEYCODE_M,
                KEYCODE_SHIFT_RIGHT},
        {KEYCODE_CAPS_LOCK, KEYCODE_DEL, KEYCODE_ENTER, KEYCODE_DPAD_LEFT, KEYCODE_DPAD_UP,
                KEYCODE_DPAD_DOWN, KEYCODE_DPAD_RIGHT},
        {KEYCODE_CTRL_LEFT, KEYCODE_META_LEFT, KEYCODE_ALT_LEFT, KEYCODE_SPACE, KEYCODE_ALT_RIGHT, KEYCODE_CTRL_RIGHT}
    };

    static LinearLayout main(Context context, ViewGroup parent, boolean compact) {
        LinearLayout wide = (LinearLayout) LayoutInflater.from(context)
                .inflate(R.layout.layout_axixi_keyboard, parent, false);
        if (!compact) return wide;
        LinearLayout page = vertical(context);
        for (int[] row : NARROW) {
            LinearLayout line = new LinearLayout(context);
            page.addView(line, height(1));
            for (int code : row) {
                View key = wide.findViewWithTag(String.valueOf(code));
                ((ViewGroup) key.getParent()).removeView(key);
                float weight = code == KEYCODE_SPACE ? 2f :
                        code == KEYCODE_SHIFT_LEFT || code == KEYCODE_SHIFT_RIGHT ? 1.45f : 1f;
                line.addView(key, width(weight));
            }
        }
        return page;
    }

    static LinearLayout keypad(Context context) {
        LinearLayout page = new LinearLayout(context);
        LinearLayout system = vertical(context);
        LinearLayout numbers = vertical(context);
        LinearLayout operators = vertical(context);
        LinearLayout.LayoutParams side = width(1.25f);
        side.rightMargin = Math.round(6 * context.getResources().getDisplayMetrics().density);
        page.addView(system, side);
        page.addView(numbers, width(3));
        page.addView(operators, width(1));

        add(system, KEYCODE_SYSRQ, "PrtSc", height(1));
        add(system, KEYCODE_SCROLL_LOCK, "Scroll Lock", height(1));
        add(system, KEYCODE_BREAK, "Pause", height(1));
        add(system, KEYCODE_MENU, "Menu", height(1));
        add(system, KEYCODE_META_RIGHT, "Win R", height(1));

        LinearLayout top = new LinearLayout(context);
        numbers.addView(top, height(1));
        add(top, KEYCODE_NUM_LOCK, "Num Lock", width(1));
        add(top, KEYCODE_NUMPAD_DIVIDE, "/", width(1));
        add(top, KEYCODE_NUMPAD_MULTIPLY, "*", width(1));
        for (int first = 7; first >= 1; first -= 3) {
            LinearLayout line = new LinearLayout(context);
            numbers.addView(line, height(1));
            for (int digit = first; digit < first + 3; ++digit) {
                add(line, KEYCODE_NUMPAD_0 + digit, String.valueOf(digit), width(1));
            }
        }
        LinearLayout bottom = new LinearLayout(context);
        numbers.addView(bottom, height(1));
        add(bottom, KEYCODE_NUMPAD_0, "0", width(2));
        add(bottom, KEYCODE_NUMPAD_DOT, ".", width(1));

        add(operators, KEYCODE_NUMPAD_SUBTRACT, "−", height(1));
        add(operators, KEYCODE_NUMPAD_ADD, "+", height(2));
        add(operators, KEYCODE_NUMPAD_ENTER, "Enter", height(2));
        return page;
    }

    private static void add(LinearLayout line, int code, String label, LinearLayout.LayoutParams lp) {
        TextView key = new TextView(line.getContext());
        key.setTag(String.valueOf(code));
        key.setGravity(Gravity.CENTER);
        key.setText(label);
        key.setTextSize(14);
        line.addView(key, lp);
    }

    private static LinearLayout vertical(Context ctx) {
        LinearLayout column = new LinearLayout(ctx);
        column.setOrientation(LinearLayout.VERTICAL);
        return column;
    }

    private static LinearLayout.LayoutParams width(float weight) {
        return new LinearLayout.LayoutParams(0, MATCH_PARENT, weight);
    }

    private static LinearLayout.LayoutParams height(float weight) {
        return new LinearLayout.LayoutParams(MATCH_PARENT, 0, weight);
    }
}
