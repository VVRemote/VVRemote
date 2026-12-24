package com.limelight.preferences;

import android.app.Activity;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.EditText;
import android.widget.SeekBar;
import androidx.appcompat.app.AlertDialog;

import com.limelight.R;

import java.math.BigDecimal;
import java.util.Arrays;
import java.util.function.IntConsumer;

/** Shared Mbps editor. Values stored and sent on the wire are integer kbps. */
public final class StreamBitrate {
    public static final int MIN = 1500, MAX = 250000;
    private static final int STEP = 500;
    private static final int[] PRESETS = {5000, 10000, 20000, 30000, 40000, 50000, 60000, 80000,
            100000, 120000, 150000, 180000, 200000, 250000};

    private final EditText input;
    private final SeekBar slider;
    private boolean moving;
    private Runnable onUserChanged;

    public static int clamp(int value) { return Math.min(MAX, Math.max(MIN, value)); }

    public static String mbps(int value) {
        return BigDecimal.valueOf(value, 3).stripTrailingZeros().toPlainString();
    }

    public static int parse(String raw) {
        String text = raw.trim().replace(',', '.').replace('٫', '.');
        if (!text.matches("[0-9]{1,3}(?:\\.[0-9]{1,3})?")) return -1;
        int result = new BigDecimal(text).movePointRight(3).intValue();
        return result == clamp(result) ? result : -1;
    }

    public static int[] choices(int current) {
        current = clamp(current);
        int index = Arrays.binarySearch(PRESETS, current);
        if (index >= 0) return PRESETS.clone();
        int insertion = -1 - index;
        int[] out = Arrays.copyOf(PRESETS, PRESETS.length + 1);
        System.arraycopy(PRESETS, insertion, out, insertion + 1, PRESETS.length - insertion);
        out[insertion] = current;
        return out;
    }

    public StreamBitrate(View root, int value) {
        input = root.findViewById(R.id.liveBitrateLabel);
        slider = root.findViewById(R.id.liveBitrate);
        slider.setMax((MAX - MIN) / STEP);
        input.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int st, int c, int a) {}
            @Override public void onTextChanged(CharSequence s, int st, int before, int count) {}
            @Override public void afterTextChanged(Editable text) {
                input.setError(null);
                int kbps = parse(text.toString());
                if (kbps > 0 && !moving) {
                    moving = true;
                    slider.setProgress(Math.round((kbps - MIN) / (float)STEP));
                    moving = false;
                    if (onUserChanged != null) onUserChanged.run();
                }
            }
        });
        slider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar v, int progress, boolean fromUser) {
                if (!moving) {
                    set(MIN + progress * STEP);
                    if (fromUser && onUserChanged != null) onUserChanged.run();
                }
            }
            @Override public void onStartTrackingTouch(SeekBar v) {}
            @Override public void onStopTrackingTouch(SeekBar v) {}
        });
        root.findViewById(R.id.liveBitrateDown).setOnClickListener(v -> offset(-1000));
        root.findViewById(R.id.liveBitrateUp).setOnClickListener(v -> offset(1000));
        set(value);
    }

    private void offset(int delta) {
        int kbps = parse(input.getText().toString());
        set((kbps > 0 ? kbps : MIN + slider.getProgress() * STEP) + delta);
        if (onUserChanged != null) onUserChanged.run();
    }

    public void setOnUserChangedListener(Runnable listener) {
        this.onUserChanged = listener;
    }

    public void setValue(int value) {
        set(value);
    }

    private void set(int value) {
        moving = true;
        int kbps = clamp(value);
        slider.setProgress(Math.round((kbps - MIN) / (float)STEP));
        input.setText(mbps(kbps));
        input.setSelection(input.length());
        moving = false;
    }

    public int validated() {
        int kbps = parse(input.getText().toString());
        if (kbps < 0) {
            input.setError(input.getResources().getString(R.string.bitrate_limits));
            input.requestFocus();
        }
        return kbps;
    }

    public static void show(Activity activity, int current, IntConsumer save) {
        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(activity);
        View view = LayoutInflater.from(builder.getContext()).inflate(R.layout.stream_bitrate_input, null);
        int space = Math.round(20 * view.getResources().getDisplayMetrics().density);
        view.setPadding(space, space / 2, space, 0);
        StreamBitrate editor = new StreamBitrate(view, current);
        AlertDialog dialog = builder.setTitle(R.string.title_seekbar_bitrate).setView(view)
                .setNegativeButton(android.R.string.cancel, null).setPositiveButton(android.R.string.ok, null).show();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            int selected = editor.validated();
            if (selected <= 0) return;
            save.accept(selected);
            dialog.dismiss();
        });
        editor.input.requestFocus();
        editor.input.selectAll();
    }
}
