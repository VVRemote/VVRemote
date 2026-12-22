package com.limelight.binding.input.virtual_controller.keyboard;

import android.content.Context;
import android.widget.FrameLayout;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import org.json.JSONObject;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import java.util.Arrays;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class SpecialKeyLibraryTest {
    @Test public void twoValidFormatsCreateNamesWithoutOverwritingPreviousLayout() throws Exception {
        Context ctx = ApplicationProvider.getApplicationContext();
        SpecialKeyLibrary lib = new SpecialKeyLibrary(ctx);
        String original = lib.active();
        assertEquals(5, new java.util.HashSet<>(lib.layouts().values()).size());
        assertTrue(lib.isGamepad());
        DeviceStreamSettings.onPaired(ctx,"dev-A");
        DeviceStreamSettings.onPaired(ctx,"dev-B");
        lib.create("Shortcuts","{\"data\":[{\"id\":\"save\",\"name\":\"Save\",\"keys\":[\"VK_LCONTROL\",\"VK_S\"]}]}");
        String first = lib.active();
        assertNotEquals(original, first);
        assertEquals(1, lib.shortcuts().data.size());
        assertEquals("Save", lib.shortcuts().data.get(0).name);
        lib.saveShortcut(0, "Task manager", "Ctrl+Shift+Esc");
        assertEquals(Arrays.asList("VK_LCONTROL","VK_LSHIFT","VK_ESCAPE"),lib.shortcuts().data.get(0).keys);
        lib.saveShortcut(-1, "Show desktop", "Win+D");
        assertEquals(2, lib.shortcuts().data.size());
        lib.create("Positions", "{\"key_29\":{\"LEFT\":100,\"TOP\":200,\"WIDTH\":90,\"HEIGHT\":80,\"ENABLED\":true}}");
        String second = lib.active();
        assertNotEquals(first, second);
        assertTrue(lib.current().contains("key_29"));
        assertEquals(100, new JSONObject(lib.current().getString("key_29","")).getInt("LEFT"));
        assertEquals(second,DeviceStreamSettings.effective(ctx,"dev-B").getString(StreamPrefContract.KEY_KEYBOARD_SCHEME,""));
        lib.select(first);
        assertEquals(2,lib.shortcuts().data.size());
        assertEquals("Task manager",lib.shortcuts().data.get(0).name);
        lib.rename("Edited");
        assertEquals("Edited", lib.title());
        lib.remove();
        assertEquals(original, lib.active());
        assertTrue(lib.layouts().containsKey(second));
        assertFalse(lib.layouts().containsKey(first));
    }

    @Test public void invalidFileOrCommandNeverReplacesTheCurrentLayout() {
        SpecialKeyLibrary lib = new SpecialKeyLibrary(ApplicationProvider.getApplicationContext());
        String id = lib.active();
        int count = lib.layouts().size();
        for (String json : new String[] {"", "{}", "[]", "{\"data\":[]}", "{\"x\":{\"TOP\":0}}",
                "{\"data\":[{\"name\":\"oops\",\"keys\":[\"VK_UNKNOWN\"]}]}",
                "{\"_only_listed\":false,\"x\":\"no\"}"}) {
            try { lib.create("bad",json); fail("Expected invalid JSON to be rejected"); }
            catch (Exception expected) { }
            assertEquals(id, lib.active());
            assertEquals(count, lib.layouts().size());
        }
        for (String keys : new String[] {"", "Ctrl+", "Esc+Esc", "Ctrl+A+B+C+D+E+F+G+H", "VK_FAKE"}) {
            try { SpecialKeyLibrary.parseCombo(keys); fail("Expected invalid combo to be rejected"); }
            catch (IllegalArgumentException expected) { }
        }
    }
}
