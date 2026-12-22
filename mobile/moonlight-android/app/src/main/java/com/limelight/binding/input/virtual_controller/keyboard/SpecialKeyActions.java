package com.limelight.binding.input.virtual_controller.keyboard;

import android.app.Activity;
import android.content.Context;
import android.net.Uri;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextUtils;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Toast;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;
import com.limelight.binding.input.virtual_controller.VirtualController;
import java.util.function.Supplier;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardController.ControllerMode;
import com.limelight.utils.KeyConfigHelper.Shortcut;
import com.limelight.utils.KeyConfigHelper.ShortcutFile;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;

/** Controls for the active special-button layout. Imports are local and always create a copy. */
final class SpecialKeyActions {
    private final Context context;
    private final SpecialKeyLibrary library;
    private final KeyBoardController keys;
    private final PcKeyboardDeck deck;
    private ActivityResultLauncher<String[]> picker;
    private boolean visible;
    private final Supplier<VirtualController> createGamepad;
    private VirtualController gamepad;
    private boolean padVisible;

    SpecialKeyActions(Context context, KeyBoardController keys, PcKeyboardDeck deck, Supplier<VirtualController> createGamepad) {
        this.createGamepad = createGamepad;
        this.context = context;
        this.keys = keys;
        this.deck = deck;
        this.library = new SpecialKeyLibrary(context);
    }

    boolean editing() { return keys.getControllerMode() != ControllerMode.Active; }
    boolean picking() { return picker != null; }
    String title() { return library.title(); }
    private AlertDialog.Builder dialog() { return com.limelight.utils.VibeDialogs.builder(context); }

    void show() {
        visible = true;
        if (gamepad != null) gamepad.hide();
        padVisible = library.isGamepad();
        if (padVisible && gamepad == null) gamepad = createGamepad.get();
        padVisible &= gamepad != null;
        keys.getPrefConfig().onscreenController = padVisible;
        if (padVisible) {
            float density = context.getResources().getDisplayMetrics().density;
            int navSpace = Math.max(0, deck.getRootView().getHeight() - deck.getBottom());
            if (navSpace > density*96) navSpace = 0;
            gamepad.showInLayout(Math.round(96*density) + navSpace);
        }
        keys.show();
        keys.setDeckMode(ControllerMode.Active);
        deck.showSpecial(this);
        deck.bringToFront();
    }

    void hide() {
        finishEditing();
        keys.hide();
        if (gamepad != null) gamepad.hide();
        padVisible = false;
        keys.getPrefConfig().onscreenController = false;
        visible = false;
    }

    void refresh() {
        if (!visible) return;
        keys.refreshLayout();
        show();
    }

    private void finishEditing() {
        if (editing()) {
            keys.setDeckMode(ControllerMode.Active);
            if (padVisible) gamepad.setDeckMode(VirtualController.ControllerMode.Active);
        }
        else keys.drainAndReleaseAllElements(true);
        if (visible) deck.showSpecial(this);
    }

    void add() {
        finishEditing();
        dialog().setTitle(R.string.keyboard_layout_add).setItems(new String[]{
                context.getString(R.string.keyboard_layout_add), context.getString(R.string.keyboard_layout_combo)
        }, (d, which) -> {
            if (which == 0) keys.addKeys();
            else shortcut(-1);
        }).show();
    }

    void choose() {
        finishEditing();
        LinkedHashMap<String, String> layouts = library.layouts();
        List<String> ids = new ArrayList<>(layouts.keySet());
        dialog().setTitle(R.string.keyboard_layout_select)
                .setSingleChoiceItems(layouts.values().toArray(new String[0]), ids.indexOf(library.active()), (d, which) -> {
                    d.dismiss();
                    keys.drainAndReleaseAllElements(true);
                    library.select(ids.get(which));
                    refresh();
                })
                .setNeutralButton(R.string.keyboard_layout_new, (d, w) -> layoutName(null, false))
                .setNegativeButton(android.R.string.cancel, null).show();
    }

    void edit() {
        if (editing()) { finishEditing(); return; }
        keys.drainAndReleaseAllElements(true);
        List<Integer> titles = new ArrayList<>();
        titles.add(R.string.keyboard_layout_add);
        titles.add(R.string.keyboard_layout_combo);
        if (!library.shortcuts().data.isEmpty()) titles.add(R.string.keyboard_layout_commands);
        titles.add(R.string.keyboard_layout_visible);
        titles.add(R.string.keyboard_layout_move);
        titles.add(R.string.keyboard_layout_resize);
        titles.add(R.string.keyboard_layout_rename);
        if (library.canRemove()) titles.add(R.string.keyboard_layout_remove);
        String[] items = new String[titles.size()];
        for (int i = 0; i < items.length; i++) items[i] = context.getString(titles.get(i));
        dialog().setTitle(title()).setItems(items, (d, which) -> {
            int id = titles.get(which);
            if (id == R.string.keyboard_layout_add) keys.addKeys();
            else if (id == R.string.keyboard_layout_combo) shortcut(-1);
            else if (id == R.string.keyboard_layout_commands) editShortcut();
            else if (id == R.string.keyboard_layout_rename) layoutName(null, true);
            else if (id == R.string.keyboard_layout_remove) {
                dialog().setMessage(context.getString(R.string.keyboard_layout_remove_confirm, title()))
                        .setNegativeButton(android.R.string.cancel, null)
                        .setPositiveButton(R.string.keyboard_layout_remove, (a, b) -> {
                            library.remove();
                            refresh();
                        }).show();
            } else {
                keys.setDeckMode(id == R.string.keyboard_layout_move ? ControllerMode.MoveButtons
                        : id == R.string.keyboard_layout_resize ? ControllerMode.ResizeButtons
                        : ControllerMode.DisableEnableButtons);
                if (padVisible) gamepad.setDeckMode(id == R.string.keyboard_layout_move
                        ? VirtualController.ControllerMode.MoveButtons
                        : id == R.string.keyboard_layout_resize ? VirtualController.ControllerMode.ResizeButtons
                        : VirtualController.ControllerMode.DisableEnableButtons);
                deck.showSpecial(this);
            }
        }).setNegativeButton(android.R.string.cancel, null).show();
    }

    private void editShortcut() {
        ShortcutFile file = library.shortcuts();
        String[] names = new String[file.data.size()];
        for (int i = 0; i < names.length; ++i) names[i] = file.data.get(i).name;
        dialog().setTitle(R.string.keyboard_layout_commands)
                .setItems(names, (d, which) -> shortcut(which)).show();
    }

    private EditText field(LinearLayout host, int hint, int max) {
        EditText view = new EditText(host.getContext());
        view.setHint(hint);
        view.setSingleLine();
        view.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        view.setFilters(new InputFilter[]{new InputFilter.LengthFilter(max)});
        host.addView(view, new LinearLayout.LayoutParams(-1, -2));
        return view;
    }

    private LinearLayout form(AlertDialog.Builder builder) {
        LinearLayout view = new LinearLayout(builder.getContext());
        int px = Math.round(context.getResources().getDisplayMetrics().density * 18);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setPadding(px, px / 2, px, 0);
        builder.setView(view).setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(android.R.string.ok, null);
        return view;
    }

    private void shortcut(int index) {
        AlertDialog.Builder builder = dialog().setTitle(index < 0
                ? R.string.keyboard_layout_combo : R.string.keyboard_layout_commands);
        LinearLayout host = form(builder);
        EditText name = field(host, R.string.keyboard_combo_name, 48);
        EditText code = field(host, R.string.keyboard_combo_input, 160);
        if (index >= 0) {
            Shortcut before = library.shortcuts().data.get(index);
            name.setText(before.name);
            code.setText(TextUtils.join("+", before.keys));
        }
        AlertDialog editor = builder.show();
        editor.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            if (name.getText().toString().trim().isEmpty()) {
                name.setError(context.getString(R.string.keyboard_combo_name));
                return;
            }
            try {
                library.saveShortcut(index, name.getText().toString(), code.getText().toString());
                editor.dismiss();
                refresh();
            } catch (IllegalArgumentException bad) {
                code.setError(context.getString(R.string.keyboard_combo_error));
            }
        });
    }

    private void layoutName(String json, boolean rename) {
        AlertDialog.Builder builder = dialog().setTitle(rename ? R.string.keyboard_layout_rename :
                json == null ? R.string.keyboard_layout_new : R.string.keyboard_layout_import);
        EditText name = field(form(builder), R.string.keyboard_layout_name, 48);
        name.setText(rename ? title() : context.getString(R.string.keyboard_layout_new) + " " + (library.layouts().size() + 1));
        name.selectAll();
        AlertDialog editor = builder.show();
        editor.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            String label = name.getText().toString().trim();
            if (label.isEmpty()) { name.setError(context.getString(R.string.keyboard_layout_name)); return; }
            try {
                if (rename) library.rename(label);
                else library.create(label, json);
                editor.dismiss();
                refresh();
                if (json != null) Toast.makeText(context, context.getString(R.string.keyboard_layout_added, label),
                        Toast.LENGTH_SHORT).show();
                else if (!rename) add();
            } catch (Exception e) {
                editor.dismiss();
                error();
            }
        });
    }

    void pick() {
        if (picking() || !(context instanceof AppCompatActivity)) return;
        finishEditing();
        AppCompatActivity activity = (AppCompatActivity) context;
        picker = activity.getActivityResultRegistry().register("special-key-layout", new ActivityResultContracts.OpenDocument(),
                this::onPicked);
        try {
            picker.launch(new String[]{"application/json", "text/plain", "application/octet-stream"});
        } catch (RuntimeException unavailable) {
            picker.unregister();
            picker = null;
            error();
        }
    }

    private void error() { Toast.makeText(context, R.string.keyboard_layout_bad, Toast.LENGTH_LONG).show(); }

    private void onPicked(Uri uri) {
        if (picker != null) picker.unregister();
        picker = null;
        if (uri == null || !visible) return;
        Activity activity = (Activity) context;
        new Thread(() -> {
            String result;
            try { result = library.read(uri); }
            catch (Exception e) { result = null; }
            String json = result;
            activity.runOnUiThread(() -> {
                if (!visible || activity.isFinishing() || activity.isDestroyed()) return;
                if (json == null) error();
                else layoutName(json, false);
            });
        }, "Vibe-KeyLayout-Import").start();
    }
}
