package com.limelight;

import android.content.Context;
import android.view.LayoutInflater;
import android.view.View;

import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;

import androidx.test.core.app.ApplicationProvider;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.lang.reflect.Field;
import java.lang.reflect.Modifier;

@Config(sdk = {33})
@RunWith(RobolectricTestRunner.class)
public class LayoutInflationTest {
    @BeforeClass
    public static void suppressInvalidIdLogs() {
        TestLogSuppressor.install();
    }

    @Test
    public void allLayoutsInflateSuccessfully() throws IllegalAccessException {
        Context base = ApplicationProvider.getApplicationContext();
        int themeResId = base.getResources().getIdentifier("AppTheme", "style", base.getPackageName());
        if (themeResId == 0) {
            themeResId = com.google.android.material.R.style.Theme_MaterialComponents_NoActionBar;
        }
        Context context = new androidx.appcompat.view.ContextThemeWrapper(base, themeResId);
        for (int layoutId : getAllLayoutResourceIds()) {
            try {
                LayoutInflater.from(context).inflate(layoutId, null);
            } catch (android.view.InflateException e) {
                // Retry with a dummy FrameLayout for <merge> root layouts
                android.widget.FrameLayout dummyRoot = new android.widget.FrameLayout(context);
                LayoutInflater.from(context).inflate(layoutId, dummyRoot, true);
            }
        }
    }

    @Test
    @Config(sdk = {33}, qualifiers = "sw720dp-land")
    public void padLandscapeLayoutsInflateWithBottomNavigationBar() throws IllegalAccessException {
        Context base = ApplicationProvider.getApplicationContext();
        int themeResId = base.getResources().getIdentifier("AppTheme", "style", base.getPackageName());
        if (themeResId == 0) {
            themeResId = com.google.android.material.R.style.Theme_MaterialComponents_NoActionBar;
        }
        Context context = new androidx.appcompat.view.ContextThemeWrapper(base, themeResId);
        LayoutInflater inflater = LayoutInflater.from(context);
        for (int layoutId : getAllLayoutResourceIds()) {
            try {
                inflater.inflate(layoutId, null);
            } catch (android.view.InflateException e) {
                android.widget.FrameLayout dummyRoot = new android.widget.FrameLayout(context);
                inflater.inflate(layoutId, dummyRoot, true);
            }
        }

        int[] workspaceLayouts = new int[]{
                com.limelight.R.layout.activity_pc_view,
                com.limelight.R.layout.activity_easytier_mesh,
                com.limelight.R.layout.activity_stream_settings
        };
        for (int wsLayout : workspaceLayouts) {
            View root = inflater.inflate(wsLayout, null);
            assertNotNull("Bottom menu bar must exist in Pad landscape",
                    root.findViewById(com.limelight.R.id.vibeBottomNavBar));
            assertNotNull(root.findViewById(com.limelight.R.id.vibeNavTabDevices));
            assertNotNull(root.findViewById(com.limelight.R.id.vibeNavTabMesh));
            assertNotNull(root.findViewById(com.limelight.R.id.vibeNavTabSettings));
        }
    }

    private static int[] getAllLayoutResourceIds() throws IllegalAccessException {
        Field[] fields = com.limelight.R.layout.class.getFields();
        int[] ids = new int[fields.length];
        int idx = 0;
        for (Field f : fields) {
            if (Modifier.isStatic(f.getModifiers()) && f.getType() == int.class) {
                ids[idx++] = f.getInt(null);
            }
        }
        if (idx != ids.length) {
            int[] trimmed = new int[idx];
            System.arraycopy(ids, 0, trimmed, 0, idx);
            return trimmed;
        }
        return ids;
    }
}