package com.limelight.ui.sidebar;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.text.TextUtils;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.Game;
import com.limelight.GameMenu;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.GameInputDevice;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.KeyConfigHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

final class SidebarShortcutsPanel {

    private static final String PREF_SHORTCUTS_UI = "vvremote_sidebar_shortcuts";
    private static final String KEY_KEEP_OPEN = "keep_open_multi_press";

    interface ActionHost {
        void onActionTriggered(boolean closeDrawerAfter, @NonNull Runnable action);
    }

    private static final class ShortcutSpec {
        final int titleRes;
        final String customLabel;
        final short[] keys;

        ShortcutSpec(int titleRes, int... keyCodes) {
            this.titleRes = titleRes;
            this.customLabel = null;
            this.keys = new short[keyCodes.length];
            for (int i = 0; i < keyCodes.length; i++) {
                this.keys[i] = (short) keyCodes[i];
            }
        }

        ShortcutSpec(@NonNull String customLabel, short[] keys) {
            this.titleRes = 0;
            this.customLabel = customLabel;
            this.keys = keys;
        }

        String resolveLabel(@NonNull Context ctx) {
            return customLabel != null ? customLabel : ctx.getString(titleRes);
        }
    }

    private static final ShortcutSpec[] DEFAULT_SHORTCUTS = new ShortcutSpec[]{
            new ShortcutSpec(R.string.game_menu_task_manager,
                    KeyboardTranslator.VK_LCONTROL, KeyboardTranslator.VK_LSHIFT, KeyboardTranslator.VK_ESCAPE),
            new ShortcutSpec(R.string.game_menu_send_keys_esc,
                    KeyboardTranslator.VK_ESCAPE),
            new ShortcutSpec(R.string.game_menu_send_keys_win_d,
                    KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_D),
            new ShortcutSpec(R.string.sidebar_shortcut_win_tab,
                    KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_TAB),
            new ShortcutSpec(R.string.game_menu_send_keys_alt_f4,
                    KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_F4),
            new ShortcutSpec(R.string.game_menu_send_keys_alt_enter,
                    KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_RETURN),
            new ShortcutSpec(R.string.game_menu_send_keys_f11,
                    KeyboardTranslator.VK_F11),
            new ShortcutSpec(R.string.game_menu_send_keys_ctrl_v,
                    KeyboardTranslator.VK_LCONTROL, KeyboardTranslator.VK_V),
            new ShortcutSpec(R.string.game_menu_send_keys_win,
                    KeyboardTranslator.VK_LWIN),
            new ShortcutSpec(R.string.game_menu_send_keys_win_g,
                    KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_G),
            new ShortcutSpec(R.string.game_menu_send_keys_ctrl_alt_tab,
                    KeyboardTranslator.VK_LCONTROL, KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_TAB),
            new ShortcutSpec(R.string.game_menu_send_keys_shift_tab,
                    KeyboardTranslator.VK_LSHIFT, KeyboardTranslator.VK_TAB),
            new ShortcutSpec(R.string.game_menu_send_keys_alt_b,
                    KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_B),
            new ShortcutSpec(R.string.game_menu_send_keys_win_shift_left,
                    KeyboardTranslator.VK_LWIN, KeyboardTranslator.VK_LSHIFT, KeyboardTranslator.VK_LEFT),
            new ShortcutSpec(R.string.game_menu_send_keys_ctrl_alt_shift_f1,
                    KeyboardTranslator.VK_LCONTROL, KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_LSHIFT, KeyboardTranslator.VK_F1),
            new ShortcutSpec(R.string.game_menu_send_keys_ctrl_alt_shift_f12,
                    KeyboardTranslator.VK_LCONTROL, KeyboardTranslator.VK_LMENU, KeyboardTranslator.VK_LSHIFT, KeyboardTranslator.VK_F12)
    };

    private static volatile String cachedRawCustomJson = "";
    private static volatile List<ShortcutSpec> cachedCustomSpecs = Collections.emptyList();

    private final Context ctx;
    private final Game game;
    private final PreferenceConfiguration prefConfig;
    private final ActionHost host;
    private final View rootView;
    private final LayoutInflater inflater;
    private final SharedPreferences uiPrefs;
    private final PillSwitchView swPinShortcuts;

    private final View headerControllerOpts;
    private final LinearLayout containerControllerOpts;
    private boolean keepPanelOpen;

    SidebarShortcutsPanel(
            @NonNull Context ctx,
            @NonNull Game game,
            @NonNull ViewGroup parent,
            @Nullable GameInputDevice device,
            @NonNull ActionHost host
    ) {
        this(ctx, game, game.getPrefConfig(), parent, device, host);
    }

    SidebarShortcutsPanel(
            @NonNull Context ctx,
            @NonNull Game game,
            @Nullable PreferenceConfiguration prefConfig,
            @NonNull ViewGroup parent,
            @Nullable GameInputDevice device,
            @NonNull ActionHost host
    ) {
        this.ctx = ctx;
        this.game = game;
        this.prefConfig = prefConfig != null
                ? prefConfig
                : (game.getPrefConfig() != null
                ? game.getPrefConfig()
                : PreferenceConfiguration.readPreferences(ctx));
        this.host = host;
        this.inflater = LayoutInflater.from(ctx);
        this.uiPrefs = ctx.getSharedPreferences(PREF_SHORTCUTS_UI, Context.MODE_PRIVATE);
        this.keepPanelOpen = uiPrefs.getBoolean(KEY_KEEP_OPEN, false);
        this.rootView = inflater.inflate(R.layout.sidebar_page_shortcuts, parent, false);
        this.swPinShortcuts = rootView.findViewById(R.id.swPinShortcuts);
        this.headerControllerOpts = rootView.findViewById(R.id.headerControllerOpts);
        this.containerControllerOpts = rootView.findViewById(R.id.containerControllerOpts);

        swPinShortcuts.setChecked(keepPanelOpen, false);
        rootView.findViewById(R.id.rowPinShortcuts).setOnClickListener(v -> {
            QuickSidebarDrawer.tickHaptic(v);
            keepPanelOpen = !keepPanelOpen;
            swPinShortcuts.setChecked(keepPanelOpen, true);
            uiPrefs.edit().putBoolean(KEY_KEEP_OPEN, keepPanelOpen).apply();
        });

        bindStaticSections();
        refreshDynamicDeviceOptions(device);
    }

    @NonNull
    View getView() {
        return rootView;
    }

    @NonNull
    PreferenceConfiguration getPrefConfig() {
        return prefConfig;
    }

    void refreshDynamicDeviceOptions(@Nullable GameInputDevice device) {
        containerControllerOpts.removeAllViews();
        List<ShortcutSpec> customItems = loadCustomShortcutsCached(game);
        View customHeader = rootView.findViewById(R.id.headerCustomShortcuts);
        LinearLayout customRows = rootView.findViewById(R.id.containerCustomShortcuts);
        if (customRows.getTag() != customItems) {
            customRows.removeAllViews();
            customHeader.setVisibility(customItems.isEmpty() ? View.GONE : View.VISIBLE);
            customRows.setVisibility(customHeader.getVisibility());
            if (!customItems.isEmpty()) inflateShortcutRows(customRows, customItems);
            customRows.setTag(customItems);
        }
        List<GameMenu.MenuOption> devOpts = device != null ? device.getGameMenuOptions() : null;
        if (devOpts != null && !devOpts.isEmpty()) {
            headerControllerOpts.setVisibility(View.VISIBLE);
            containerControllerOpts.setVisibility(View.VISIBLE);
            for (final GameMenu.MenuOption opt : devOpts) {
                if (opt != null && opt.getRunnable() != null) {
                    TextView btn = (TextView) inflater.inflate(
                            R.layout.sidebar_item_full_action, containerControllerOpts, false);
                    btn.setText(opt.getLabel());
                    btn.setOnClickListener(v -> {
                        QuickSidebarDrawer.tickHaptic(v);
                        host.onActionTriggered(!keepPanelOpen, opt.getRunnable());
                    });
                    containerControllerOpts.addView(btn);
                }
            }
        } else {
            headerControllerOpts.setVisibility(View.GONE);
            containerControllerOpts.setVisibility(View.GONE);
        }
    }

    private void bindStaticSections() {
        if (!prefConfig.disableDefaultExtraKeys) {
            View header = rootView.findViewById(R.id.headerCommonShortcuts);
            LinearLayout container = rootView.findViewById(R.id.containerCommonShortcuts);
            header.setVisibility(View.VISIBLE);
            container.setVisibility(View.VISIBLE);
            List<ShortcutSpec> defaults = new ArrayList<>(DEFAULT_SHORTCUTS.length);
            Collections.addAll(defaults, DEFAULT_SHORTCUTS);
            inflateShortcutRows(container, defaults);
        }

        ArrayList<String> serverCmds = game.getServerCmds();
        if (serverCmds != null && !serverCmds.isEmpty()) {
            View header = rootView.findViewById(R.id.headerServerCmds);
            LinearLayout container = rootView.findViewById(R.id.containerServerCmds);
            header.setVisibility(View.VISIBLE);
            container.setVisibility(View.VISIBLE);
            for (int i = 0; i < serverCmds.size(); i++) {
                final int cmdIndex = i;
                TextView btn = (TextView) inflater.inflate(R.layout.sidebar_item_full_action, container, false);
                btn.setText(game.getString(R.string.sidebar_server_cmd_item, serverCmds.get(i)));
                btn.setOnClickListener(v -> {
                    QuickSidebarDrawer.tickHaptic(v);
                    host.onActionTriggered(!keepPanelOpen, () -> game.sendExecServerCmd(cmdIndex));
                });
                container.addView(btn);
            }
        }
    }

    private void inflateShortcutRows(@NonNull LinearLayout container, @NonNull List<ShortcutSpec> items) {
        for (int i = 0; i < items.size(); i += 2) {
            View row = inflater.inflate(R.layout.sidebar_item_shortcut_row, container, false);
            TextView leftChip = row.findViewById(R.id.shortcutChipLeft);
            TextView rightChip = row.findViewById(R.id.shortcutChipRight);

            final ShortcutSpec leftItem = items.get(i);
            leftChip.setText(leftItem.resolveLabel(game));
            leftChip.setOnClickListener(v -> {
                QuickSidebarDrawer.tickHaptic(v);
                host.onActionTriggered(!keepPanelOpen, () -> game.sendKeys(leftItem.keys));
            });

            if (i + 1 < items.size()) {
                final ShortcutSpec rightItem = items.get(i + 1);
                rightChip.setText(rightItem.resolveLabel(game));
                rightChip.setOnClickListener(v -> {
                    QuickSidebarDrawer.tickHaptic(v);
                    host.onActionTriggered(!keepPanelOpen, () -> game.sendKeys(rightItem.keys));
                });
            } else {
                rightChip.setVisibility(View.INVISIBLE);
                rightChip.setClickable(false);
                rightChip.setFocusable(false);
            }
            container.addView(row);
        }
    }

    @NonNull
    private static List<ShortcutSpec> loadCustomShortcutsCached(@NonNull Game game) {
        String raw = new com.limelight.binding.input.virtual_controller.keyboard.SpecialKeyLibrary(game).commands();
        if (TextUtils.isEmpty(raw)) {
            return Collections.emptyList();
        }
        if (raw.equals(cachedRawCustomJson)) {
            return cachedCustomSpecs;
        }
        List<ShortcutSpec> parsed = new ArrayList<>();
        try {
            KeyConfigHelper.ShortcutFile shortcutFile = KeyConfigHelper.parseShortcutFile(raw);
            if (shortcutFile != null && shortcutFile.data != null) {
                for (KeyConfigHelper.Shortcut sc : shortcutFile.data) {
                    if (sc == null || sc.keys == null || sc.keys.isEmpty()) continue;
                    String label = (sc.name != null && !sc.name.trim().isEmpty()) ? sc.name.trim() : "Shortcut";
                    short[] codes = KeyConfigHelper.parseVkKeyCodes(sc.keys);
                    parsed.add(new ShortcutSpec(label, codes));
                }
            }
            List<ShortcutSpec> immutable = Collections.unmodifiableList(parsed);
            cachedRawCustomJson = raw;
            cachedCustomSpecs = immutable;
            return immutable;
        } catch (Exception e) {
            cachedRawCustomJson = raw;
            cachedCustomSpecs = Collections.emptyList();
            LimeLog.warn(LogSubsystem.SIDEBAR, "SIDEBAR_SHORTCUT_JSON_INVALID",
                    "Failed parsing custom shortcuts JSON", e);
            Toast.makeText(game, game.getString(R.string.wrong_import_format), Toast.LENGTH_SHORT).show();
            return Collections.emptyList();
        }
    }
}
