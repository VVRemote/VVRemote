package com.limelight.binding.input.virtual_controller.keyboard;

import androidx.appcompat.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.Point;
import android.graphics.Rect;
import android.text.TextUtils;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.Toast;

import com.limelight.GameMenu;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.nvstream.NvConnection;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.KeyConfigHelper;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.InputStream;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Extracted helper managing the virtual keyboard "Add Keys" selection dialog and
 * non-overlapping grid placement calculation for {@link KeyBoardController}.
 */
final class KeyBoardAddKeysDialogHelper {

    private KeyBoardAddKeysDialogHelper() {
    }

    static void showKeySelectionDialog(
            final KeyBoardController controller,
            final Context context,
            final NvConnection conn,
            final boolean stickyModifierKey
    ) {
        try {
            InputStream is = context.getAssets().open("config/keyboard.json");
            String jsonConfig = CacheHelper.readInputStreamToString(is);

            JSONObject json = new JSONObject(jsonConfig);
            JSONObject data = json.getJSONObject("data");
            JSONArray keystrokeList = data.getJSONArray("keystroke");
            JSONArray mouseList = data.getJSONArray("mouse");
            JSONArray rockerList = data.getJSONArray("rocker");
            JSONArray dpadList = data.getJSONArray("dpad");

            List<JSONObject> allItemsList = new ArrayList<>();
            List<String> keyNamesList = new ArrayList<>();

            for (int i = 0; i < keystrokeList.length(); i++) {
                JSONObject key = keystrokeList.getJSONObject(i);
                key.put("type", 0);
                allItemsList.add(key);
                keyNamesList.add(key.getString("name"));
            }

            for (int i = 0; i < mouseList.length(); i++) {
                JSONObject obj = mouseList.getJSONObject(i);
                obj.put("type", 1);
                allItemsList.add(obj);
                keyNamesList.add(obj.getString("name"));
            }

            for (int i = 0; i < rockerList.length(); i++) {
                JSONObject obj = rockerList.getJSONObject(i);
                obj.put("type", 2);
                allItemsList.add(obj);
                keyNamesList.add(obj.getString("name") + " (Joystick)");
            }

            for (int i = 0; i < dpadList.length(); i++) {
                JSONObject obj = dpadList.getJSONObject(i);
                obj.put("type", 3);
                allItemsList.add(obj);
                keyNamesList.add(obj.getString("name") + " (D-Pad)");
            }

            String value = new SpecialKeyLibrary(context).commands();

            if (!TextUtils.isEmpty(value)) {
                try {
                    KeyConfigHelper.ShortcutFile shortcutFile = KeyConfigHelper.parseShortcutFile(value);
                    if (shortcutFile != null && shortcutFile.data != null && !shortcutFile.data.isEmpty()) {
                        List<KeyConfigHelper.Shortcut> shortcutData = shortcutFile.data;
                        for (int idx = 0; idx < shortcutData.size(); idx++) {
                            KeyConfigHelper.Shortcut sc = shortcutData.get(idx);
                            if (sc == null || sc.keys == null) {
                                continue;
                            }
                            String id = (sc.id == null || sc.id.isEmpty()) ? Integer.toString(idx) : sc.id;
                            String name = sc.name;

                            JSONObject customKey = new JSONObject();
                            customKey.put("type", 4);
                            customKey.put("name", name);
                            customKey.put("elementId", "custom_" + id);
                            customKey.put("sticky", sc.sticky);

                            JSONArray keyCodesJson = new JSONArray();
                            for (String code : sc.keys) {
                                keyCodesJson.put(code);
                            }
                            customKey.put("keys", keyCodesJson);

                            allItemsList.add(customKey);
                            keyNamesList.add(context.getString(R.string.keyboard_key_custom, name));
                        }
                    }
                } catch (Exception e) {
                    Toast.makeText(context, context.getString(R.string.vv_custom_keys_error, e.getMessage()), Toast.LENGTH_SHORT).show();
                }
            }

            String[] keyNames = keyNamesList.toArray(new String[0]);
            boolean[] checkedItems = new boolean[keyNames.length];

            AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(context);
            builder.setTitle(context.getString(R.string.keyboard_select_keys));
            builder.setMultiChoiceItems(keyNames, checkedItems, (dialog, which, isChecked) -> checkedItems[which] = isChecked);

            builder.setPositiveButton(context.getString(R.string.keyboard_add), (dialog, which) -> {
                DisplayMetrics screen = context.getResources().getDisplayMetrics();
                int height = screen.heightPixels;

                int buttonSize = 10;
                int w = KeyBoardControllerConfigurationLoader.screenScale(buttonSize, height);
                int maxW = screen.widthPixels / 18;
                if (w > maxW) {
                    buttonSize = KeyBoardControllerConfigurationLoader.screenScaleSwitch(maxW, height);
                    w = KeyBoardControllerConfigurationLoader.screenScale(buttonSize, height);
                }

                Set<String> existingElementIds = new HashSet<>();
                List<Rect> existingPositions = new ArrayList<>();
                for (keyBoardVirtualControllerElement element : controller.getElements()) {
                    if (element.getVisibility() != View.GONE) {
                        existingElementIds.add(element.elementId);
                        try {
                            FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) element.getLayoutParams();
                            if (params != null) {
                                existingPositions.add(new Rect(
                                        params.leftMargin,
                                        params.topMargin,
                                        params.leftMargin + params.width,
                                        params.topMargin + params.height));
                            }
                        } catch (ClassCastException e) {
                            existingPositions.add(new Rect(
                                    (int) element.getX(),
                                    (int) element.getY(),
                                    (int) element.getX() + element.getWidth(),
                                    (int) element.getY() + element.getHeight()));
                        }
                    }
                }

                int elementsAdded = 0;
                int duplicatesFound = 0;
                for (int i = 0; i < checkedItems.length; i++) {
                    if (!checkedItems[i]) {
                        continue;
                    }
                    try {
                        JSONObject obj = allItemsList.get(i);
                        int type = obj.optInt("type", 0);

                        String elementId;
                        if (type == 2 || type == 3 || type == 4) {
                            elementId = obj.getString("elementId");
                        } else {
                            int code = obj.getInt("code");
                            int switchButton = obj.optInt("switchButton", 0);
                            elementId = type == 0 ? "key_" + code : "m_" + code;
                            if (switchButton == 1) {
                                elementId = type == 0 ? "key_s_" + code : "m_s_" + code;
                            }
                        }

                        if (existingElementIds.contains(elementId)) {
                            duplicatesFound++;
                            continue;
                        }

                        int elementSize = (type >= 2) ? (int) (w * 2.5) : w;
                        Point position = findNonOverlappingPosition(context, existingPositions, elementSize);
                        keyBoardVirtualControllerElement existing = null;
                        for (keyBoardVirtualControllerElement e : controller.getElements()) {
                            if (e.elementId.equals(elementId)) { existing = e; break; }
                        }
                        if (existing != null) {
                            FrameLayout.LayoutParams lp = (FrameLayout.LayoutParams) existing.getLayoutParams();
                            lp.leftMargin = position.x;
                            lp.topMargin = position.y;
                            existing.setLayoutParams(lp);
                            existing.enabled = true;
                            existing.hidden = false;
                            existing.setVisibility(View.VISIBLE);
                            existingPositions.add(new Rect(position.x, position.y, position.x + lp.width, position.y + lp.height));
                            existingElementIds.add(elementId);
                            elementsAdded++;
                            continue;
                        }
                        keyBoardVirtualControllerElement newElement;

                        if (type == 4) {
                            String name = obj.getString("name");
                            boolean sticky = obj.getBoolean("sticky");
                            JSONArray keysJson = obj.getJSONArray("keys");

                            short[] vkKeyCodes = new short[keysJson.length()];
                            for (int j = 0; j < keysJson.length(); j++) {
                                vkKeyCodes[j] = KeyConfigHelper.parseVkKeyCode(keysJson.getString(j));
                            }

                            newElement = KeyBoardControllerConfigurationLoader.createCustomButton(
                                    elementId, vkKeyCodes, 1, name, -1, sticky, controller, conn, context);
                            controller.addElement(newElement, position.x, position.y, w, w);
                        } else if (type == 2) {
                            int[] keys = new int[]{
                                    obj.getInt("upCode"),
                                    obj.getInt("downCode"),
                                    obj.getInt("leftCode"),
                                    obj.getInt("rightCode"),
                                    obj.getInt("middleCode")
                            };
                            newElement = KeyBoardControllerConfigurationLoader.createKeyBoardAnalogStickButton(
                                    controller, elementId, context, keys);
                            controller.addElement(newElement, position.x, position.y, elementSize, elementSize);
                        } else if (type == 3) {
                            newElement = KeyBoardControllerConfigurationLoader.createDiaitalPadButton(
                                    elementId,
                                    obj.getInt("leftCode"),
                                    obj.getInt("rightCode"),
                                    obj.getInt("upCode"),
                                    obj.getInt("downCode"),
                                    controller,
                                    context);
                            controller.addElement(newElement, position.x, position.y, elementSize, elementSize);
                        } else {
                            String name = obj.getString("name");
                            int code = obj.getInt("code");
                            newElement = KeyBoardControllerConfigurationLoader.createDigitalButton(
                                    elementId,
                                    code,
                                    type,
                                    1,
                                    name,
                                    -1,
                                    stickyModifierKey && KeyBoardControllerConfigurationLoader.isModifierKey(code),
                                    controller,
                                    context);
                            controller.addElement(newElement, position.x, position.y, w, w);
                        }

                        existingPositions.add(new Rect(
                                position.x, position.y, position.x + elementSize, position.y + elementSize));
                        existingElementIds.add(elementId);
                        elementsAdded++;
                        controller.vibrate(KeyEvent.ACTION_DOWN);
                    } catch (JSONException e) {
                        LimeLog.warning("Error adding key: " + e.getMessage());
                    } catch (Exception e) {
                        LimeLog.warning("Unexpected error adding key: " + e.getMessage());
                    }
                }

                StringBuilder feedback = new StringBuilder();
                if (elementsAdded > 0) {
                    KeyBoardControllerConfigurationLoader.saveProfile(controller, context);
                    feedback.append(context.getString(R.string.keyboard_keys_added, elementsAdded));
                }
                if (duplicatesFound > 0) {
                    if (feedback.length() > 0) {
                        feedback.append('\n');
                    }
                    feedback.append(context.getString(R.string.keyboard_duplicates_skipped, duplicatesFound));
                }
                if (feedback.length() > 0) {
                    Toast.makeText(context, feedback.toString(), Toast.LENGTH_LONG).show();
                }
            });

            builder.setNegativeButton(context.getString(R.string.cancel), null);
            builder.show();
        } catch (Exception e) {
            LimeLog.warning("Error loading keyboard configuration: " + e.getMessage());
            Toast.makeText(context, context.getString(R.string.keyboard_load_error, e.getMessage()), Toast.LENGTH_SHORT).show();
        }
    }

    private static Point findNonOverlappingPosition(Context context, List<Rect> existingPositions, int elementSize) {
        Point position = findPositionNextToExisting(context, existingPositions, elementSize);
        if (position != null) {
            return position;
        }
        return findNonOverlappingPositionFromTopLeft(context, existingPositions, elementSize);
    }

    private static Point findPositionNextToExisting(Context context, List<Rect> existingPositions, int elementSize) {
        int spacing = 10;
        for (Rect existingRect : existingPositions) {
            Point[] candidates = {
                    new Point(existingRect.right + spacing, existingRect.top),
                    new Point(existingRect.left - elementSize - spacing, existingRect.top),
                    new Point(existingRect.left, existingRect.bottom + spacing),
                    new Point(existingRect.left, existingRect.top - elementSize - spacing)
            };
            for (Point p : candidates) {
                if (isPositionFree(context, p, elementSize, existingPositions)) {
                    return p;
                }
            }
        }
        return null;
    }

    private static boolean isPositionFree(Context context, Point pos, int elementSize, List<Rect> existingPositions) {
        DisplayMetrics screen = context.getResources().getDisplayMetrics();
        int screenWidth = screen.widthPixels;
        int screenHeight = screen.heightPixels;
        int spacing = 10;

        Rect newRect = new Rect(pos.x, pos.y, pos.x + elementSize, pos.y + elementSize);
        if (newRect.left < spacing
                || newRect.right > screenWidth - spacing
                || newRect.top < 100
                || newRect.bottom > screenHeight - 50) {
            return false;
        }
        for (Rect existing : existingPositions) {
            if (Rect.intersects(existing, newRect)) {
                return false;
            }
        }
        Rect configButtonArea = new Rect(0, 0, 150, 100);
        return !Rect.intersects(configButtonArea, newRect);
    }

    private static Point findNonOverlappingPositionFromTopLeft(
            Context context,
            List<Rect> existingPositions,
            int elementSize
    ) {
        DisplayMetrics screen = context.getResources().getDisplayMetrics();
        int spacing = 10;
        int startY = 100;
        for (int y = startY; y + elementSize <= screen.heightPixels - 50; y += elementSize + spacing) {
            for (int x = spacing; x + elementSize <= screen.widthPixels - spacing; x += elementSize + spacing) {
                Point p = new Point(x, y);
                if (isPositionFree(context, p, elementSize, existingPositions)) {
                    return p;
                }
            }
        }
        return new Point(spacing, startY);
    }
}
