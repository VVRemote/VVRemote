package com.limelight.binding.input.virtual_controller.keyboard;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.CheckBox;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.limelight.R;
import com.limelight.preferences.PreferenceConfiguration;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

import static android.view.ViewGroup.LayoutParams.MATCH_PARENT;
import static android.view.ViewGroup.LayoutParams.WRAP_CONTENT;

/** The PC key layout and its input state. The IME never sees these key edges. */
final class PcKeyboardDeck extends LinearLayout {
    interface Listener {
        void switchMode(boolean useFull);
        void switchSpecial();
        void hide();
        void sendKey(int code, boolean down);
    }

    private final Listener listener;
    private final PreferenceConfiguration prefs;
    private final TextView system, full, special, extra, hint;
    private final LinearLayout specialBar;
    private final TextView layout, edit;
    private boolean specialMode;
    private final CheckBox combo;
    private final LinearLayout bar, numKeys;
    private LinearLayout mainKeys;
    private final TextView close;
    private boolean compact, fullMode;
    private final Map<Integer, TextView> buttons = new HashMap<>();
    private final Set<Integer> pending = new LinkedHashSet<>();
    private final Set<Integer> pressed = new LinkedHashSet<>();
    private final Set<Integer> latched = new LinkedHashSet<>();
    private final Set<Integer> ignoredUps = new LinkedHashSet<>();
    private final Map<Integer, Runnable> longClicks = new HashMap<>();
    private boolean extended;
    private static final int INK = 0xffecf1f6, SUBTLE = 0xffb8c5d2, ACCENT = 0xff6de3cd;

    PcKeyboardDeck(Context context, PreferenceConfiguration prefs, Listener listener) {
        super(context);
        this.prefs = prefs;
        this.listener = listener;
        setOrientation(VERTICAL);
        setLayoutDirection(LAYOUT_DIRECTION_LTR);
        setClickable(true);
        setBackgroundColor(0xff151c25);
        setPadding(dp(4), dp(2), dp(4), dp(3));
        bar = new LinearLayout(context);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        addView(bar, new LayoutParams(MATCH_PARENT, dp(42)));
        system = button(bar, R.string.keyboard_system, 84, v -> listener.switchMode(false));
        full = button(bar, R.string.keyboard_full, 98, v -> listener.switchMode(true));
        special = button(bar, R.string.keyboard_special, 88, v -> listener.switchSpecial());
        specialBar = new LinearLayout(context);
        specialBar.setGravity(Gravity.CENTER);
        addView(specialBar, new LayoutParams(MATCH_PARENT, dp(42)));
        layout = button(specialBar, R.string.keyboard_layout_select, 152, null);
        layout.setLayoutParams(new LayoutParams(0, dp(40), 1f));
        layout.setTextColor(ACCENT);
        layout.setContentDescription(context.getString(R.string.keyboard_layout_select));
        button(specialBar, R.string.keyboard_layout_import, 64, v -> actions.pick());
        button(specialBar, R.string.keyboard_layout_add, 76, v -> actions.add());
        edit = button(specialBar, R.string.keyboard_layout_edit, 64, v -> actions.edit());
        specialBar.setVisibility(GONE);
        combo = new CheckBox(context);
        combo.setText(R.string.keyboard_combo);
        combo.setTextSize(13);
        combo.setTextColor(INK);
        combo.setButtonTintList(ColorStateList.valueOf(ACCENT));
        combo.setMinWidth(0);
        combo.setSingleLine();
        combo.setFocusable(false);
        combo.setOnCheckedChangeListener((v, checked) -> releaseAll(true));
        bar.addView(combo, new LayoutParams(WRAP_CONTENT, MATCH_PARENT));
        hint = new TextView(context);
        hint.setGravity(Gravity.CENTER);
        hint.setTextColor(SUBTLE);
        hint.setTextSize(12);
        hint.setSingleLine();
        hint.setEllipsize(TextUtils.TruncateAt.END);
        hint.setOnClickListener(v -> releaseAll(true));
        bar.addView(hint, new LayoutParams(0, MATCH_PARENT, 1));
        extra = button(bar, R.string.keyboard_numpad, 74, v -> {
            if (!pressed.isEmpty()) releaseAll(true);
            extended = !extended;
            updateKeys(true);
        });
        close = button(bar, R.string.virtual_keyboard_hide, 48, v -> listener.hide());
        close.setContentDescription(close.getText());
        close.setText("×");
        if (Build.VERSION.SDK_INT >= 26) close.setAutoSizeTextTypeWithDefaults(TextView.AUTO_SIZE_TEXT_TYPE_NONE);
        close.setTextSize(21);
        numKeys = PcKeyboardPages.keypad(context);
        addView(numKeys, new LayoutParams(MATCH_PARENT, 0, 1));
        bindPage(numKeys);
        configureWidth(getResources().getConfiguration().screenWidthDp);
        updateKeys(true);
    }

    private SpecialKeyActions actions;

    void showSpecial(SpecialKeyActions actions) {
        this.actions = actions;
        updateKeys(false);
        specialMode = true;
        tab(system, false);
        tab(special, true);
        layout.setOnClickListener(v -> actions.choose());
        layout.setText(actions.title() + "  ▾");
        edit.setText(actions.editing() ? R.string.keyboard_layout_done : R.string.keyboard_layout_edit);
        specialBar.setVisibility(VISIBLE);
    }

    private void bindPage(View view) {
        if (view instanceof TextView) {
            bind((TextView) view, Integer.parseInt(view.getTag().toString()));
            return;
        }
        ViewGroup group = (ViewGroup) view;
        for (int i = 0; i < group.getChildCount(); ++i) bindPage(group.getChildAt(i));
    }

    void configureWidth(int widthDp) {
        boolean narrow = widthDp < 560;
        if (mainKeys != null && compact == narrow) return;
        compact = narrow;
        if (mainKeys != null) removeView(mainKeys);
        mainKeys = PcKeyboardPages.main(getContext(), this, compact);
        addView(mainKeys, new LayoutParams(MATCH_PARENT, 0, 1));
        bindPage(mainKeys);
        ((ViewGroup) hint.getParent()).removeView(hint);
        if (compact) {
            addView(hint, 1, new LayoutParams(MATCH_PARENT, dp(23)));
        } else {
            bar.addView(hint, 4, new LayoutParams(0, MATCH_PARENT, 1));
        }
        bar.setGravity(Gravity.CENTER);
        setButtonWidth(system, 84, widthDp);
        setButtonWidth(full, 98, widthDp);
        setButtonWidth(special, 88, widthDp);
        setButtonWidth(extra, 74, widthDp);
        setButtonWidth(close, 48, widthDp);
        if (specialMode && actions != null) showSpecial(actions);
        else updateKeys(fullMode);
    }

    private void setButtonWidth(TextView button, int maximum, int total) {
        int width = Math.min(maximum, Math.max(32, Math.round(maximum * (total - 104) / 392f)));
        if (total < 480 && button == close) width = 34;
        button.setLayoutParams(new LayoutParams(dp(width), dp(36)));
    }

    private int dp(int v) { return Math.round(v * getResources().getDisplayMetrics().density); }

    private TextView button(LinearLayout bar, int text, int maxDp, OnClickListener click) {
        TextView v = new TextView(getContext());
        v.setText(text);
        v.setGravity(Gravity.CENTER);
        v.setTextColor(SUBTLE);
        v.setTextSize(13);
        v.setMaxLines(1);
        v.setHorizontallyScrolling(false);
        v.setOnClickListener(click);
        v.setFocusable(false);
        fitLabel(v, 13);
        bar.addView(v, new LayoutParams(dp(maxDp), dp(36)));
        return v;
    }

    private void fitLabel(TextView v, int maxSp) {
        if (Build.VERSION.SDK_INT >= 26) {
            v.setAutoSizeTextTypeUniformWithConfiguration(8, maxSp, 1, android.util.TypedValue.COMPLEX_UNIT_SP);
        }
    }

    private void tab(TextView v, boolean selected) {
        GradientDrawable bg = new GradientDrawable();
        bg.setCornerRadius(dp(9));
        bg.setColor(selected ? 0xff224a48 : 0x00000000);
        v.setBackground(bg);
        v.setTextColor(selected ? ACCENT : SUBTLE);
        v.setSelected(selected);
    }

    void updateKeys(boolean showKeys) {
        fullMode = showKeys;
        specialMode = false;
        tab(special, false);
        specialBar.setVisibility(GONE);
        tab(full, showKeys);
        tab(system, !showKeys);
        mainKeys.setVisibility(showKeys && !extended ? VISIBLE : GONE);
        numKeys.setVisibility(showKeys && extended ? VISIBLE : GONE);
        combo.setVisibility(showKeys ? VISIBLE : GONE);
        extra.setVisibility(showKeys ? VISIBLE : GONE);
        extra.setText(extended ? R.string.keyboard_main : R.string.keyboard_numpad);
        updateHint();
    }

    private void updateHint() {
        hint.setVisibility(fullMode && combo.isChecked() ? VISIBLE : compact ? GONE : INVISIBLE);
        StringBuilder picks = new StringBuilder();
        for (int code : pending) {
            if (picks.length() > 0) picks.append(" + ");
            picks.append(buttons.get(code).getText());
        }
        if (picks.length() > 0) {
            hint.setText(getResources().getString(R.string.keyboard_pending, picks));
            hint.setContentDescription(getResources().getString(R.string.keyboard_cancel_combo));
        } else {
            hint.setText(combo.isChecked() ? getResources().getString(R.string.keyboard_hint) : "");
            hint.setContentDescription(null);
        }
        hint.setClickable(!pending.isEmpty());
    }

    @SuppressLint("ClickableViewAccessibility")
    private void bind(TextView button, int code) {
        buttons.put(code, button);
        button.setMaxLines(1);
        button.setHorizontallyScrolling(false);
        button.setPadding(dp(3), 0, dp(3), 0);
        button.setFocusable(false);
        fitLabel(button, 14);
        paintKey(code);
        button.setOnClickListener(v -> {
            down(code);
            up(code);
        });
        button.setOnTouchListener((v, event) -> {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    if (prefs.enableKeyboardVibrate) v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                    down(code);
                    break;
                case MotionEvent.ACTION_CANCEL:
                    releaseAll(true);
                    break;
                case MotionEvent.ACTION_UP:
                    up(code);
                    break;
                default:
                    break;
            }
            return true;
        });
    }

    private boolean modifier(int code) {
        return code == KeyEvent.KEYCODE_ALT_LEFT || code == KeyEvent.KEYCODE_ALT_RIGHT
                || code == KeyEvent.KEYCODE_CTRL_LEFT || code == KeyEvent.KEYCODE_CTRL_RIGHT
                || code == KeyEvent.KEYCODE_SHIFT_LEFT || code == KeyEvent.KEYCODE_SHIFT_RIGHT
                || code == KeyEvent.KEYCODE_META_LEFT || code == KeyEvent.KEYCODE_META_RIGHT;
    }

    boolean isLatched(int code) { return latched.contains(code) || pending.contains(code); }

    private void paintKey(int code) {
        TextView v = buttons.get(code);
        boolean active = isLatched(code) || pressed.contains(code);
        v.setSelected(active);
        v.setTextColor(active ? 0xff062b26 : INK);
        v.setBackgroundResource(active ? R.drawable.bg_ax_keyboard_button_confirm : R.drawable.bg_ax_keyboard_button);
    }

    private void press(int code) {
        if (pressed.add(code)) {
            listener.sendKey(code, true);
            paintKey(code);
        }
    }

    private void release(int code, boolean emit) {
        boolean held = pressed.remove(code);
        latched.remove(code);
        if (held && emit) listener.sendKey(code, false);
        paintKey(code);
    }

    private void down(int code) {
        if (combo.isChecked()) {
            if (modifier(code)) {
                if (!pressed.isEmpty()) return;
                if (!pending.remove(code)) pending.add(code);
                paintKey(code);
                updateHint();
                return;
            }
            // Selecting a modifier alone must not open Start or trigger an Alt menu.
            for (int mod : pending) press(mod);
        } else if (modifier(code) && prefs.stickyModifierKey) {
            if (latched.contains(code)) {
                release(code, true);
                ignoredUps.add(code);
                return;
            }
            Runnable latch = () -> {
                if (pressed.contains(code)) latched.add(code);
            };
            longClicks.put(code, latch);
            postDelayed(latch, 300);
        }
        press(code);
    }

    private void up(int code) {
        Runnable r = longClicks.remove(code);
        if (r != null) removeCallbacks(r);
        if (ignoredUps.remove(code) || latched.contains(code)) return;
        if (combo.isChecked() && modifier(code)) return;
        release(code, true);
        if (combo.isChecked() && pending.containsAll(pressed)) releaseAll(true);
    }

    void releaseAll(boolean emit) {
        for (Runnable r : longClicks.values()) removeCallbacks(r);
        longClicks.clear();
        ignoredUps.clear();
        latched.clear();
        List<Integer> ordered = new ArrayList<>(pressed);
        for (int code : pending) {
            if (!pressed.contains(code)) ordered.add(code);
        }
        pending.clear();
        for (int i = ordered.size() - 1; i >= 0; --i) release(ordered.get(i), emit);
        updateHint();
    }
}
