package com.limelight;

import android.app.Activity;
import android.app.Dialog;
import android.content.Context;
import android.content.Intent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.TextView;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.preferences.StreamPrefContract;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.sidebar.PillSwitchView;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.util.ArrayList;
import java.util.List;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, qualifiers = "zh-rCN", shadows = ShadowMoonBridge.class)
public class ControllerAvailabilityTest {
    private static final class Rows {
        final List<PillSwitchView> switches = new ArrayList<>();
        int unavailable, unknown;

        void visit(View view) {
            if (view.getVisibility() != View.VISIBLE) return;
            if (view instanceof PillSwitchView) switches.add((PillSwitchView) view);
            if (view instanceof TextView) {
                CharSequence text = ((TextView) view).getText();
                if ("不支持".contentEquals(text)) ++unavailable;
                if ("待检测".contentEquals(text)) ++unknown;
            }
            if (view instanceof ViewGroup) {
                ViewGroup group = (ViewGroup) view;
                for (int i = 0; i < group.getChildCount(); ++i) visit(group.getChildAt(i));
            }
        }
    }

    private static Rows inspect(Activity activity) {
        StreamExperimentDialog.open(activity);
        Dialog dialog = ShadowDialog.getLatestDialog();
        assertTrue(dialog.isShowing());
        Rows rows = new Rows();
        rows.visit(dialog.getWindow().getDecorView());
        dialog.dismiss();
        return rows;
    }

    @Test public void knownZeroDisablesTheDeviceEditorWithoutClearingItsSelection() {
        Context app = ApplicationProvider.getApplicationContext();
        String key = "probe-fixture";
        DeviceStreamSettings.onPaired(app, key);
        DeviceStreamSettings.storage(app, key).edit()
                .putInt(StreamPrefContract.KEY_EXPERIMENT_REQUESTS, 127).apply();
        Intent intent = new Intent(app, Activity.class).putExtra("com.limelight.device.settings", key);
        try (var owner = Robolectric.buildActivity(Activity.class, intent)) {
            Activity activity = owner.get();
            activity.setTheme(R.style.AppTheme);
            owner.setup();
            Rows unknown = inspect(activity);
            assertEquals(8, unknown.switches.size());
            assertEquals(7, unknown.unknown);
            assertEquals(0, unknown.unavailable);
            DeviceStreamSettings.capabilities(app, key, 1L << 56);
            Rows none = inspect(activity);
            assertEquals(7, none.unavailable);
            assertEquals(0, none.unknown);
            for (int i = 1; i <= 7; i++) {
                PillSwitchView toggle = none.switches.get(i);
                assertFalse(toggle.isEnabled());
                assertFalse(toggle.isChecked());
                View row = (View) toggle.getParent();
                assertFalse(row.isEnabled());
                assertFalse(row.isClickable());
                assertTrue(row.getAlpha() < 1f);
            }
            DeviceStreamSettings.capabilities(app, key, (1L << 56) | (127L << 48));
            Rows supported = inspect(activity);
            assertEquals(1, supported.unavailable);
            for (int i = 1; i <= 6; ++i) {
                assertTrue(supported.switches.get(i).isEnabled());
                assertTrue(supported.switches.get(i).isChecked());
            }
            assertFalse(supported.switches.get(7).isEnabled());
            assertEquals(111, DeviceStreamSettings.read(app, key).experimentRequests);
            assertEquals(127, DeviceStreamSettings.storage(app, key).getInt(StreamPrefContract.KEY_EXPERIMENT_REQUESTS, 0));
            assertEquals("5, 6, 7", StreamExperimentDialog.numbers(activity, 16 | 32 | 64 | 128));
            assertEquals(activity.getString(R.string.experiment_none), StreamExperimentDialog.numbers(activity, 16));
            activity.setIntent(new Intent(app, Activity.class));
            Rows global = inspect(activity);
            assertEquals(7, global.switches.size());
            assertEquals(0, global.unavailable);
            assertEquals(0, global.unknown);
            for (PillSwitchView toggle : global.switches) assertTrue(toggle.isEnabled());
        } finally {
            DeviceStreamSettings.forget(app, key);
        }
    }
}
