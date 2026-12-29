package com.limelight.ui.sidebar;

import android.view.View;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.Game;
import com.limelight.GameDisplayScale;
import com.limelight.R;
import com.limelight.vibe.HostScaleState;

/** Controls the DPI of the captured Windows monitor without zooming the Android view. */
final class SidebarDisplayScale {
    private final Game game;
    private final GameDisplayScale model;
    private final View card, down, up;
    private final TextView value, follow, hint;
    private final Runnable listener = this::render;

    SidebarDisplayScale(Game game, View root) {
        this.game = game;
        model = game.displayScale;
        card = root.findViewById(R.id.sidebarHostScale);
        down = card.findViewById(R.id.sidebarHostScaleDown);
        up = card.findViewById(R.id.sidebarHostScaleUp);
        value = card.findViewById(R.id.sidebarHostScaleValue);
        follow = card.findViewById(R.id.sidebarHostScaleFollow);
        hint = card.findViewById(R.id.sidebarHostScaleHint);
        down.setOnClickListener(v -> step(-1, v));
        up.setOnClickListener(v -> step(1, v));
        value.setOnClickListener(v -> openChoices());
        follow.setOnClickListener(v -> {
            HostScaleState output = model.current();
            if (output != null) model.select(HostScaleState.FOLLOW, output.output);
        });
        card.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
            @Override public void onViewAttachedToWindow(View v) { model.listen(listener); }
            @Override public void onViewDetachedFromWindow(View v) { model.unlisten(listener); }
        });
        if (card.isAttachedToWindow()) model.listen(listener);
        render();
    }

    private void step(int direction, View button) {
        HostScaleState output = model.current();
        if (output == null || model.isBusy()) return;
        int next = output.adjacent(direction);
        if (next != output.current) {
            QuickSidebarDrawer.tickHaptic(button);
            model.select(next, output.output);
        }
    }

    private static void enabled(View v, boolean active) {
        v.setEnabled(active);
        v.setAlpha(active ? 1f : .42f);
    }

    void render() {
        boolean available = model.available();
        card.setVisibility(available ? View.VISIBLE : View.GONE);
        if (!available) return;
        HostScaleState output = model.current();
        boolean ready = output != null && !model.isBusy();
        enabled(down, ready && output.adjacent(-1) != output.current);
        enabled(up, ready && output.adjacent(1) != output.current);
        enabled(value, !model.isBusy());
        int saved = model.savedPercent();
        enabled(follow, ready && (saved > 0 || output.current != output.original));
        if (output == null) {
            value.setText("—");
            hint.setText(model.isBusy() ? R.string.host_scale_loading : R.string.host_scale_not_supported);
            hint.setOnClickListener(v -> model.refresh());
            return;
        }
        hint.setOnClickListener(null);
        value.setText(output.current + "%");
        if (model.isBusy()) {
            hint.setText(R.string.live_stream_applying);
        } else {
            String detail = output.width > 0
                    ? game.getString(output.virtual ? R.string.host_scale_virtual_size_info
                            : R.string.host_scale_physical_size_info, output.width, output.height, output.original)
                    : game.getString(output.virtual ? R.string.host_scale_virtual_info
                            : R.string.host_scale_physical_info, output.original);
            if (saved != 0 && !output.supports(saved))
                detail += "\n" + game.getString(R.string.host_scale_saved_invalid, saved);
            hint.setText(detail);
        }
    }

    private void openChoices() {
        HostScaleState output = model.current();
        if (output == null) { model.refresh(); return; }
        int[] options = output.options();
        String[] labels = new String[options.length + 1];
        labels[0] = game.getString(R.string.host_scale_follow_format, output.original);
        int selected = 0;
        int saved = model.savedPercent();
        for (int i = 0; i < options.length; i++) {
            labels[i + 1] = options[i] + "%";
            if (saved > 0 && options[i] == output.current) selected = i + 1;
        }
        com.limelight.utils.VibeDialogs.builder(game)
                .setTitle(R.string.host_scale_title)
                .setSingleChoiceItems(labels, selected, (dialog, which) -> {
                    dialog.dismiss();
                    model.select(which == 0 ? HostScaleState.FOLLOW : options[which - 1], output.output);
                })
                .setNegativeButton(android.R.string.cancel, null)
                .show();
    }
}
