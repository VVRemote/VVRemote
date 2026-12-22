package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;

import com.google.gson.Gson;
import com.limelight.GameMenu;
import com.limelight.R;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.KeyConfigHelper;
import com.limelight.utils.KeyConfigHelper.Shortcut;
import com.limelight.utils.KeyConfigHelper.ShortcutFile;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.Iterator;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.UUID;

/** Shared keyboard library. A file name or JSON key can never name a preference store. */
public final class SpecialKeyLibrary {
    static final String COMMANDS = "_commands", SPARSE = "_only_listed";
    private static final String INDEX = "vibe_key_layouts", CUSTOM = "vibe_keys_";
    private static final String ACTIVE = StreamPrefContract.KEY_KEYBOARD_SCHEME;
    public static final String GAMEPAD = "vibe_gamepad";
    private static final String PREVIOUS_FIRST = "OSC_Keyboard";
    private static final int LIMIT = 512 * 1024;
    private final Context app;
    private final SharedPreferences library;

    public SpecialKeyLibrary(Context context) {
        app = context.getApplicationContext();
        library = app.getSharedPreferences(INDEX, Context.MODE_PRIVATE);
    }

    public LinkedHashMap<String, String> layouts() {
        LinkedHashMap<String, String> values = new LinkedHashMap<>();
        String[] ids = app.getResources().getStringArray(R.array.keyboard_axi_values);
        String[] names = app.getResources().getStringArray(R.array.keyboard_axi_names);
        values.put(GAMEPAD, app.getString(R.string.gamepad_layout_name));
        for (int i = 1; i < ids.length; i++) values.put(ids[i], names[i]);
        if (library.contains(PREVIOUS_FIRST) || !app.getSharedPreferences(PREVIOUS_FIRST, Context.MODE_PRIVATE).getAll().isEmpty())
            values.put(PREVIOUS_FIRST, app.getString(R.string.gamepad_layout_extra));
        try {
            JSONArray list = new JSONArray(library.getString("order", "[]"));
            for (int i = 0; i < list.length(); i++) {
                String id = list.getString(i);
                if (id.matches("vibe_keys_[0-9a-f-]{36}") && library.contains(id))
                    values.put(id, library.getString(id, ""));
            }
        } catch (JSONException ignored) { }
        for (String id : values.keySet()) {
            if (library.contains(id)) values.put(id, library.getString(id, values.get(id)));
        }
        return values;
    }

    public String active() {
        String id = androidx.preference.PreferenceManager.getDefaultSharedPreferences(app)
                .getString(ACTIVE, KeyBoardControllerConfigurationLoader.OSC_PREFERENCE_VALUE);
        return layouts().containsKey(id) ? id : GAMEPAD;
    }

    public boolean isGamepad() { return GAMEPAD.equals(active()); }
    SharedPreferences current() { return app.getSharedPreferences(active(), Context.MODE_PRIVATE); }
    boolean canRemove() { return active().startsWith(CUSTOM); }
    String title() { return layouts().get(active()); }

    void select(String id) {
        if (!layouts().containsKey(id)) throw new IllegalArgumentException();
        ProfilesManager.getInstance().writeScopedString(app, ACTIVE, id);
    }

    void rename(String name) {
        library.edit().putString(active(), validName(name)).apply();
    }

    private static String validName(String name) {
        String result = name == null ? "" : name.trim();
        if (result.isEmpty() || result.length() > 48) throw new IllegalArgumentException();
        return result;
    }

    private void saveIndex(String id, String name) {
        JSONArray order = new JSONArray();
        for (String old : layouts().keySet()) {
            if (old.startsWith(CUSTOM) && !old.equals(id)) order.put(old);
        }
        SharedPreferences.Editor change = library.edit();
        if (name == null) change.remove(id);
        else {
            change.putString(id, name);
            order.put(id);
        }
        change.putString("order", order.toString()).apply();
    }

    void remove() {
        String id = active();
        if (!id.startsWith(CUSTOM)) return;
        select(GAMEPAD);
        saveIndex(id, null);
        app.getSharedPreferences(id, Context.MODE_PRIVATE).edit().clear().apply();
    }

    public String commands() {
        String shared = app.getSharedPreferences(GameMenu.PREF_NAME, Context.MODE_PRIVATE)
                .getString(GameMenu.KEY_NAME, "");
        return current().getString(COMMANDS, isGamepad() ? "" : shared);
    }

    ShortcutFile shortcuts() {
        try {
            ShortcutFile file = KeyConfigHelper.parseShortcutFile(commands());
            if (file != null && file.data != null) return file;
        } catch (RuntimeException ignored) { }
        return new ShortcutFile();
    }

    void saveShortcut(int index, String name, String combo) {
        List<String> keys = parseCombo(combo);
        ShortcutFile file = shortcuts();
        if (index >= file.data.size() || file.data.size() >= 128 && index < 0) throw new IllegalArgumentException();
        Shortcut old = index < 0 ? null : file.data.get(index);
        String id = old == null ? UUID.randomUUID().toString()
                : old.id == null || old.id.isEmpty() ? String.valueOf(index) : old.id;
        Shortcut next = new Shortcut(id, validName(name), old != null && old.sticky, keys);
        if (index < 0) file.data.add(next);
        else file.data.set(index, next);
        SharedPreferences.Editor edit = current().edit().putString(COMMANDS, new Gson().toJson(file));
        if (index < 0) edit.putString("custom_" + id, defaultButton(file.data.size() - 1));
        edit.apply();
    }

    static List<String> parseCombo(String value) {
        List<String> keys = new ArrayList<>();
        for (String raw : value.split("\\+", -1)) {
            String key = raw.trim().toUpperCase(Locale.ROOT);
            if (key.isEmpty() || keys.size() >= 8) throw new IllegalArgumentException();
            switch (key) {
                case "WIN": key = "LWIN"; break;
                case "CTRL": key = "LCONTROL"; break;
                case "SHIFT": key = "LSHIFT"; break;
                case "ALT": key = "LMENU"; break;
                case "ENTER": key = "RETURN"; break;
                case "ESC": key = "ESCAPE"; break;
                case "PGUP": key = "PRIOR"; break;
                case "PGDN": key = "NEXT"; break;
                case "DEL": key = "DELETE"; break;
                case "BACKSPACE": key = "BACK"; break;
                case "PRTSC": key = "SNAPSHOT"; break;
                default: break;
            }
            if (!key.startsWith("VK_") && !key.startsWith("0X") && !key.matches("[0-9]{2,5}")) key = "VK_" + key;
            int vk = KeyConfigHelper.parseVkKeyCode(key) & 0xffff;
            if (vk == 0 || vk > 0x2ff && (vk & 0xff00) != 0x8000 || keys.contains(key)) throw new IllegalArgumentException();
            keys.add(key);
        }
        return keys;
    }

    private String defaultButton(int index) {
        android.util.DisplayMetrics screen = app.getResources().getDisplayMetrics();
        int size = Math.max(40, Math.round(54 * screen.density));
        int columns = Math.max(1, (screen.widthPixels - size) / (size * 2));
        int rows = Math.max(1, (screen.heightPixels - size * 4) / (size + 8));
        try {
            return new JSONObject().put("LEFT", size / 2 + index % columns * size * 2)
                    .put("TOP", size + index / columns % rows * (size + 8))
                    .put("WIDTH", size * 2 - 6).put("HEIGHT", size).put("ENABLED", true).toString();
        } catch (JSONException bad) { throw new IllegalArgumentException(bad); }
    }

    public String read(Uri uri) throws IOException {
        try (InputStream stream = app.getContentResolver().openInputStream(uri);
             ByteArrayOutputStream buffer = new ByteArrayOutputStream()) {
            if (stream == null) throw new IOException();
            byte[] bytes = new byte[8192];
            int count;
            while ((count = stream.read(bytes)) != -1) {
                if (buffer.size() + count > LIMIT) throw new IOException();
                buffer.write(bytes, 0, count);
            }
            return buffer.toString("UTF-8");
        }
    }

    /** A new copy is selected only after the complete file has been validated. */
    public void create(String label, String json) throws JSONException {
        String name = validName(label);
        if (json != null && json.length() > LIMIT) throw new JSONException("size");
        JSONObject input = json == null ? new JSONObject() : new JSONObject(json);
        if (input.length() > 512 || (json != null && input.length() == 0)) throw new JSONException("size");
        String commands = input.has("data") ? json : input.optString(COMMANDS, null);
        LinkedHashMap<String,String> buttons = new LinkedHashMap<>();
        if (commands != null) {
            ShortcutFile file = KeyConfigHelper.parseShortcutFile(commands);
            if (file == null || file.data == null || file.data.size() > 128
                    || (input.has("data") && file.data.isEmpty())) throw new JSONException("data");
            Set<String> seen = new HashSet<>();
            for (int i = 0; i < file.data.size(); ++i) {
                Shortcut s = file.data.get(i);
                if (s == null || s.keys == null || s.keys.isEmpty() || s.keys.size() > 8) throw new JSONException("keys");
                s.name = validName(s.name);
                if (s.id == null || s.id.isEmpty()) s.id = String.valueOf(i);
                if (s.id.length() > 64 || !seen.add(s.id)) throw new JSONException("id");
                for (short vk : KeyConfigHelper.parseVkKeyCodes(s.keys)) if (vk == 0) throw new JSONException("vk");
                buttons.put("custom_" + s.id, defaultButton(i));
            }
            commands = new Gson().toJson(file);
        }
        if (!input.has("data")) {
            for (Iterator<String> it = input.keys(); it.hasNext(); ) {
                String key = it.next();
                if (key.equals(COMMANDS) || key.equals(SPARSE)) continue;
                if (key.length() > 96 || key.startsWith("_")) throw new JSONException("id");
                JSONObject pos = new JSONObject(input.getString(key));
                pos.getBoolean("ENABLED");
                int w = pos.getInt("WIDTH"), h = pos.getInt("HEIGHT");
                if (w < 1 || h < 1 || w > 16384 || h > 16384 || Math.abs(pos.getLong("TOP")) > 32768
                        || Math.abs(pos.getLong("LEFT")) > 32768) throw new JSONException("size");
                buttons.put(key, pos.toString());
            }
        }
        String id = CUSTOM + UUID.randomUUID();
        SharedPreferences.Editor edit = app.getSharedPreferences(id, Context.MODE_PRIVATE).edit().putBoolean(SPARSE, true);
        if (commands != null) edit.putString(COMMANDS, commands);
        for (String key : buttons.keySet()) edit.putString(key, buttons.get(key));
        edit.apply();
        saveIndex(id, name);
        select(id);
    }
}
