package com.limelight.binding.input.virtual_controller.keyboard;

import static com.limelight.binding.input.KeyboardTranslator.getModifier;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.widget.Toast;

import androidx.annotation.Nullable;

import com.limelight.GameMenu;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.KeyConfigHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.InputStream;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

public class KeyBoardControllerConfigurationLoader {
    public static final String OSC_PREFERENCE = StreamPrefContract.KEY_KEYBOARD_SCHEME;
    public static final String OSC_PREFERENCE_VALUE = SpecialKeyLibrary.GAMEPAD;

    private static final Set<Integer> MODIFIER_KEY_CODES = new HashSet<>();

    static {
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_ALT_LEFT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_ALT_RIGHT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_CTRL_LEFT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_CTRL_RIGHT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_SHIFT_LEFT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_SHIFT_RIGHT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_META_LEFT);
        MODIFIER_KEY_CODES.add(KeyEvent.KEYCODE_META_RIGHT);
    }

    public static boolean isModifierKey(int keyCode) {
        return MODIFIER_KEY_CODES.contains(keyCode);
    }

    public static int screenScale(int units, int height) {
        return (int) (((float) height / 72f) * (float) units);
    }

    public static int screenScaleSwitch(int result, int height) {
        return result * 72 / height;
    }

    /** Delegates to {@link StreamInputDrainCoordinator#normalizeWireVk(short)} (SSOT). */
    public static short normalizeWireVk(short rawOrWireVk) {
        return StreamInputDrainCoordinator.normalizeWireVk(rawOrWireVk);
    }

    /** Delegates to {@link StreamInputDrainCoordinator#defaultFlagsForVk(short)} (SSOT). */
    public static byte extendedFlagForRawOrWireVk(short rawOrWireVk) {
        return StreamInputDrainCoordinator.defaultFlagsForVk(rawOrWireVk);
    }

    private static void dispatchCustomComboPress(
            @Nullable KeyBoardController controller,
            @Nullable NvConnection conn,
            @Nullable short[] keys
    ) {
        com.limelight.Game gameHost = controller != null ? controller.getGameHost() : null;
        if (keys == null || (conn == null && (gameHost == null || !gameHost.hasActiveInputTransport()))) {
            return;
        }
        byte mod = 0;
        for (short raw : keys) {
            short wireVk = normalizeWireVk(raw);
            if (wireVk == 0) {
                continue;
            }
            byte flags = extendedFlagForRawOrWireVk(raw);
            if (controller != null) {
                controller.recordDirectCustomVkEvent(wireVk, flags, true);
            }
            if (gameHost != null) {
                gameHost.dispatchKeyboardInputPreferVsp(wireVk, KeyboardPacket.KEY_DOWN, mod, flags);
            } else if (conn != null) {
                conn.sendKeyboardInput(wireVk, KeyboardPacket.KEY_DOWN, mod, flags);
            }
            mod |= getModifier(wireVk);
        }
    }

    private static void dispatchCustomComboRelease(
            @Nullable KeyBoardController controller,
            @Nullable NvConnection conn,
            @Nullable short[] keys
    ) {
        com.limelight.Game gameHost = controller != null ? controller.getGameHost() : null;
        if (keys == null || (conn == null && (gameHost == null || !gameHost.hasActiveInputTransport()))) {
            return;
        }
        byte mod = 0;
        for (short raw : keys) {
            mod |= getModifier(normalizeWireVk(raw));
        }
        for (int i = keys.length - 1; i >= 0; i--) {
            short raw = keys[i];
            short wireVk = normalizeWireVk(raw);
            if (wireVk != 0 && getModifier(wireVk) == 0) {
                byte flags = extendedFlagForRawOrWireVk(raw);
                if (controller != null) {
                    controller.recordDirectCustomVkEvent(wireVk, flags, false);
                }
                if (gameHost != null) {
                    gameHost.dispatchKeyboardInputPreferVsp(wireVk, KeyboardPacket.KEY_UP, mod, flags);
                } else if (conn != null) {
                    conn.sendKeyboardInput(wireVk, KeyboardPacket.KEY_UP, mod, flags);
                }
            }
        }
        for (int i = keys.length - 1; i >= 0; i--) {
            short raw = keys[i];
            short wireVk = normalizeWireVk(raw);
            byte keyMod = getModifier(wireVk);
            if (wireVk != 0 && keyMod != 0) {
                mod &= (byte) ~keyMod;
                byte flags = extendedFlagForRawOrWireVk(raw);
                if (controller != null) {
                    controller.recordDirectCustomVkEvent(wireVk, flags, false);
                }
                if (gameHost != null) {
                    gameHost.dispatchKeyboardInputPreferVsp(wireVk, KeyboardPacket.KEY_UP, mod, flags);
                } else if (conn != null) {
                    conn.sendKeyboardInput(wireVk, KeyboardPacket.KEY_UP, mod, flags);
                }
            }
        }
    }

    public static KeyboardDigitalPadButton createDiaitalPadButton(
            String elementId,
            int keyCodeLeft,
            int keyCodeRight,
            int keyCodeUp,
            int keyCodeDown,
            final KeyBoardController controller,
            final Context context
    ) {
        KeyboardDigitalPadButton button = new KeyboardDigitalPadButton(controller, context, elementId);
        button.addDigitalPadListener(new KeyboardDigitalPadButton.DigitalPadListener() {
            private int lastDirection = 0;

            @Override
            public void onDirectionChange(int direction) {
                emitEdge(direction, KeyboardDigitalPadButton.DIGITAL_PAD_DIRECTION_LEFT, keyCodeLeft);
                emitEdge(direction, KeyboardDigitalPadButton.DIGITAL_PAD_DIRECTION_RIGHT, keyCodeRight);
                emitEdge(direction, KeyboardDigitalPadButton.DIGITAL_PAD_DIRECTION_UP, keyCodeUp);
                emitEdge(direction, KeyboardDigitalPadButton.DIGITAL_PAD_DIRECTION_DOWN, keyCodeDown);
                lastDirection = direction;
            }

            private void emitEdge(int nextDir, int mask, int keyCode) {
                boolean wasDown = (lastDirection & mask) != 0;
                boolean isDown = (nextDir & mask) != 0;
                if (wasDown == isDown) {
                    return;
                }
                KeyEvent event = new KeyEvent(isDown ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, keyCode);
                event.setSource(3);
                controller.sendKeyEvent(event);
            }
        });
        return button;
    }

    public static KeyBoardAnalogStickButton createKeyBoardAnalogStickButton(
            final KeyBoardController controller,
            String elementId,
            final Context context,
            int[] keylist
    ) {
        KeyBoardAnalogStickButton analogStick = new KeyBoardAnalogStickButton(controller, elementId, context, keylist);
        analogStick.setListener((code, isPress) -> {
            KeyEvent keyEvent = new KeyEvent(isPress ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, code);
            keyEvent.setSource(2);
            controller.sendKeyEvent(keyEvent);
        });
        return analogStick;
    }

    private static KeyBoardAnalogStickButtonFree createKeyBoardAnalogStickButton2(
            final KeyBoardController controller,
            String elementId,
            final Context context,
            int[] keylist
    ) {
        KeyBoardAnalogStickButtonFree analogStick = new KeyBoardAnalogStickButtonFree(controller, elementId, context, keylist);
        analogStick.setListener((code, isPress) -> {
            KeyEvent keyEvent = new KeyEvent(isPress ? KeyEvent.ACTION_DOWN : KeyEvent.ACTION_UP, code);
            keyEvent.setSource(2);
            controller.sendKeyEvent(keyEvent);
        });
        return analogStick;
    }

    public static KeyBoardDigitalButton createDigitalButton(
            final String elementId,
            final int keyShort,
            final int type,
            final int layer,
            final String text,
            final int icon,
            final boolean sticky,
            final KeyBoardController controller,
            final Context context
    ) {
        KeyBoardDigitalButton button = new KeyBoardDigitalButton(controller, elementId, layer, context);
        button.setText(text);
        button.setIcon(icon);

        if (elementId.startsWith("m_s_") || elementId.startsWith("key_s_")) {
            button.setEnableSwitchDown(true);
        }

        if (sticky) {
            button.addDigitalButtonListener(new KeyBoardDigitalButton.DigitalButtonListener() {
                @Override
                public void onClick() {
                    if (button.isSticky()) {
                        button.setSticky(false);
                        return;
                    }
                    KeyEvent keyEvent = new KeyEvent(KeyEvent.ACTION_DOWN, keyShort);
                    keyEvent.setSource(type);
                    controller.sendKeyEvent(keyEvent);
                }

                @Override
                public void onLongClick() {
                    button.setSticky(true);
                    controller.vibrate(-1);
                }

                @Override
                public void onRelease() {
                    if (button.isSticky()) {
                        return;
                    }
                    KeyEvent keyEvent = new KeyEvent(KeyEvent.ACTION_UP, keyShort);
                    keyEvent.setSource(type);
                    controller.sendKeyEvent(keyEvent);
                }
            });
        } else {
            button.addDigitalButtonListener(new KeyBoardDigitalButton.DigitalButtonListener() {
                @Override
                public void onClick() {
                    KeyEvent keyEvent = new KeyEvent(KeyEvent.ACTION_DOWN, keyShort);
                    keyEvent.setSource(type);
                    controller.sendKeyEvent(keyEvent);
                }

                @Override
                public void onLongClick() {
                }

                @Override
                public void onRelease() {
                    KeyEvent keyEvent = new KeyEvent(KeyEvent.ACTION_UP, keyShort);
                    keyEvent.setSource(type);
                    controller.sendKeyEvent(keyEvent);
                }
            });
        }

        return button;
    }

    public static KeyBoardDigitalButton createCustomButton(
            String elementId,
            final short[] keys,
            final int layer,
            final String text,
            final int icon,
            final boolean sticky,
            final KeyBoardController controller,
            final NvConnection conn,
            final Context context
    ) {
        KeyBoardDigitalButton button = new KeyBoardDigitalButton(controller, elementId, layer, context);
        button.setText(text);
        button.setIcon(icon);

        if (sticky) {
            button.addDigitalButtonListener(new KeyBoardDigitalButton.DigitalButtonListener() {
                @Override
                public void onClick() {
                    if (button.isSticky()) {
                        button.setSticky(false);
                        return;
                    }
                    dispatchCustomComboPress(controller, conn, keys);
                }

                @Override
                public void onLongClick() {
                    button.setSticky(true);
                    controller.vibrate(-1);
                }

                @Override
                public void onRelease() {
                    if (button.isSticky()) {
                        return;
                    }
                    dispatchCustomComboRelease(controller, conn, keys);
                }
            });
        } else {
            button.addDigitalButtonListener(new KeyBoardDigitalButton.DigitalButtonListener() {
                @Override
                public void onClick() {
                    controller.vibrate(KeyEvent.ACTION_DOWN);
                    dispatchCustomComboPress(controller, conn, keys);
                }

                @Override
                public void onLongClick() {
                }

                @Override
                public void onRelease() {
                    controller.vibrate(KeyEvent.ACTION_UP);
                    dispatchCustomComboRelease(controller, conn, keys);
                }
            });
        }
        return button;
    }

    public static void createDefaultLayout(final KeyBoardController controller, final Context context, final NvConnection conn) {
        DisplayMetrics screen = context.getResources().getDisplayMetrics();
        PreferenceConfiguration config = controller.getPrefConfig();

        int height = screen.heightPixels;
        int rightDisplacement = screen.widthPixels - screen.heightPixels * 16 / 9;
        int buttonSize = 10;
        int w = screenScale(buttonSize, height);
        int maxW = screen.widthPixels / 18;

        if (w > maxW) {
            buttonSize = screenScaleSwitch(maxW, height);
            w = screenScale(buttonSize, height);
        }

        String result = "";
        try {
            InputStream is = context.getAssets().open("config/keyboard.json");
            result = CacheHelper.readInputStreamToString(is);
        } catch (Exception e) {
            LimeLog.warning("Failed reading config/keyboard.json: " + e.getMessage());
        }
        if (TextUtils.isEmpty(result)) {
            return;
        }
        try {
            JSONObject jsonObject = new JSONObject(result);
            JSONObject dataObj = jsonObject.getJSONObject("data");

            JSONArray keystrokeList = dataObj.getJSONArray("keystroke");
            JSONArray dpadList = dataObj.getJSONArray("dpad");
            JSONArray rockerList = dataObj.getJSONArray("rocker");
            JSONArray mouseList = dataObj.getJSONArray("mouse");

            for (int i = 0; i < dpadList.length(); i++) {
                JSONObject obj = dpadList.getJSONObject(i);
                String code = obj.optString("elementId");
                int keyCodeLeft = obj.optInt("leftCode");
                int keyCodeRight = obj.optInt("rightCode");
                int keyCodeUp = obj.optInt("upCode");
                int keyCodeDown = obj.optInt("downCode");
                controller.addElement(
                        createDiaitalPadButton(code, keyCodeLeft, keyCodeRight, keyCodeUp, keyCodeDown, controller, context),
                        screenScale(92, height) + rightDisplacement,
                        screenScale(41, height),
                        (int) (w * 2.5),
                        (int) (w * 2.5));
            }
            for (int i = 0; i < rockerList.length(); i++) {
                JSONObject obj = rockerList.getJSONObject(i);
                String code = obj.optString("elementId");
                int keyCodeLeft = obj.optInt("leftCode");
                int keyCodeRight = obj.optInt("rightCode");
                int keyCodeUp = obj.optInt("upCode");
                int keyCodeDown = obj.optInt("downCode");
                int keyCodeMiddle = obj.optInt("middleCode");
                int[] keys = new int[]{keyCodeUp, keyCodeDown, keyCodeLeft, keyCodeRight, keyCodeMiddle};

                if (config.enableNewAnalogStick) {
                    controller.addElement(
                            createKeyBoardAnalogStickButton2(controller, code, context, keys),
                            screenScale(4, height),
                            screenScale(41, height),
                            (int) (w * 2.5),
                            (int) (w * 2.5));
                } else {
                    controller.addElement(
                            createKeyBoardAnalogStickButton(controller, code, context, keys),
                            screenScale(4, height),
                            screenScale(41, height),
                            (int) (w * 2.5),
                            (int) (w * 2.5));
                }
            }

            for (int i = 0; i < mouseList.length(); i++) {
                JSONObject obj = mouseList.getJSONObject(i);
                obj.put("type", 1);
                keystrokeList.put(obj);
            }

            double buttonSum = 14.0;
            int i;
            for (i = 0; i < keystrokeList.length(); i++) {
                JSONObject obj = keystrokeList.getJSONObject(i);
                String name = obj.optString("name");
                int type = obj.optInt("type");
                int code = obj.optInt("code");
                int switchButton = obj.optInt("switchButton");

                String elementId = type == 0 ? "key_" + code : "m_" + code;
                if (switchButton == 1) {
                    elementId = type == 0 ? "key_s_" + code : "m_s_" + code;
                }

                int lastIndex = (int) (i / buttonSum);
                int x = screenScale(1 + (int) (i % buttonSum) * buttonSize, height);
                int y = screenScale(buttonSize + lastIndex * buttonSize, height);

                controller.addElement(
                        createDigitalButton(elementId, code, type, 1, name, -1,
                                config.stickyModifierKey && isModifierKey(code), controller, context),
                        x, y, w, w);
            }

            String value = new SpecialKeyLibrary(context).commands();

            if (!TextUtils.isEmpty(value)) {
                try {
                    KeyConfigHelper.ShortcutFile shortcutFile = KeyConfigHelper.parseShortcutFile(value);
                    if (shortcutFile != null && shortcutFile.data != null && !shortcutFile.data.isEmpty()) {
                        List<KeyConfigHelper.Shortcut> data = shortcutFile.data;
                        for (int idx = 0; idx < data.size(); idx++) {
                            KeyConfigHelper.Shortcut sc = data.get(idx);
                            if (sc == null || sc.keys == null || sc.keys.isEmpty()) {
                                continue;
                            }
                            String id = (sc.id == null || sc.id.isEmpty()) ? Integer.toString(idx) : sc.id;
                            String name = sc.name;
                            short[] vkKeyCodes = KeyConfigHelper.parseVkKeyCodes(sc.keys);
                            boolean sticky = sc.sticky;

                            int lastIndex = (int) ((idx + i) / buttonSum);
                            int x = screenScale((int) (1 + ((idx + i) % buttonSum) * buttonSize), height);
                            int y = screenScale(buttonSize + lastIndex * buttonSize, height);

                            controller.addElement(
                                    createCustomButton("custom_" + id, vkKeyCodes, 1,
                                            name, -1, sticky, controller, conn, context),
                                    x, y, w, w);
                        }
                    }
                } catch (Exception e) {
                    Toast.makeText(context, context.getString(R.string.wrong_import_format), Toast.LENGTH_SHORT).show();
                }
            }
        } catch (JSONException e) {
            throw new RuntimeException(e);
        }

        controller.setOpacity(config.oscOpacity);
    }

    public static void saveProfile(final KeyBoardController controller, final Context context) {
        SharedPreferences.Editor prefEditor = new SpecialKeyLibrary(context).current().edit();

        for (keyBoardVirtualControllerElement element : controller.getElements()) {
            String prefKey = "" + element.elementId;
            try {
                prefEditor.putString(prefKey, element.getConfiguration().toString());
            } catch (JSONException e) {
                LimeLog.warning("Failed saving element config: " + e.getMessage());
            }
        }
        prefEditor.apply();
    }

    public static void loadFromPreferences(final KeyBoardController controller, final Context context) {
        SpecialKeyLibrary library = new SpecialKeyLibrary(context);
        SharedPreferences pref = library.current();
        boolean sparse = library.isGamepad() || pref.getBoolean(SpecialKeyLibrary.SPARSE, false);

        for (keyBoardVirtualControllerElement element : controller.getElements()) {
            String prefKey = "" + element.elementId;
            String jsonConfig = pref.getString(prefKey, null);
            if (jsonConfig == null && sparse) element.hidden = true;
            if (jsonConfig != null) {
                try {
                    element.loadConfiguration(new JSONObject(jsonConfig));
                } catch (JSONException e) {
                    pref.edit().remove(prefKey).apply();
                }
            }
        }
    }
}
