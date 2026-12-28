package com.limelight;

import android.app.Activity;
import android.app.Application;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.content.res.XmlResourceParser;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.VectorDrawable;
import android.os.LocaleList;
import android.os.Looper;
import android.os.Build;

import androidx.appcompat.app.AlertDialog;
import androidx.preference.PreferenceManager;

import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.ServerInfoXmlParser;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.Dialog;
import com.limelight.utils.HelpLauncher;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowDialog;
import org.xmlpull.v1.XmlPullParser;

import java.io.StringReader;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.Locale;
import java.util.regex.Pattern;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class AppBrandTest {
    private Resources localized(Locale locale) {
        Application app = RuntimeEnvironment.getApplication();
        Configuration config = new Configuration(app.getResources().getConfiguration());
        config.setLocales(new LocaleList(locale));
        return app.createConfigurationContext(config).getResources();
    }

    @Test public void launcherLabelFollowsTheSystemLanguageForAllBuildTypes() {
        int label = RuntimeEnvironment.getApplication().getApplicationInfo().labelRes;
        assertEquals(R.string.app_label, label);
        assertEquals("VV远程", localized(Locale.SIMPLIFIED_CHINESE).getString(label));
        assertEquals("VV遠程", localized(Locale.TRADITIONAL_CHINESE).getString(label));
        assertEquals("VV Remote", localized(Locale.ENGLISH).getString(label));
    }

    @Test public void launcherUsesTheVectorOnAllAdaptiveMasks() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(R.mipmap.ic_launcher, app.getApplicationInfo().icon);
        AdaptiveIconDrawable icon = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_launcher);
        assertTrue(icon.getBackground() instanceof ColorDrawable);
        assertEquals(Color.WHITE, ((ColorDrawable) icon.getBackground()).getColor());
        assertTrue(icon.getForeground() instanceof InsetDrawable);
        assertTrue(((InsetDrawable) icon.getForeground()).getDrawable() instanceof VectorDrawable);
        assertNotNull(icon.getMonochrome());
    }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void launcherMarkStaysCenteredInsideRoundAndRoundedSquareMasks() {
        Application app = RuntimeEnvironment.getApplication();
        AdaptiveIconDrawable icon = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_launcher);
        // 108 dp foreground, centered 72 dp viewport, sampled at 3x density.
        Bitmap bitmap = Bitmap.createBitmap(324, 324, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        icon.getBackground().setBounds(0, 0, 324, 324);
        icon.getBackground().draw(canvas);
        icon.getForeground().setBounds(0, 0, 324, 324);
        icon.getForeground().draw(canvas);
        int blue = 0;
        long sumX = 0, sumY = 0;
        for (int y = 54; y < 270; ++y) {
            for (int x = 54; x < 270; ++x) {
                int pixel = bitmap.getPixel(x, y);
                assertEquals(255, Color.alpha(pixel));
                if (Color.red(pixel) > 150) continue;
                // The round viewport is the smaller of the two masks.
                assertTrue(Math.hypot(x - 161.5, y - 161.5) < 108);
                ++blue;
                sumX += x;
                sumY += y;
            }
        }
        assertTrue(blue > 2000);
        assertEquals(161.5, (double) sumX / blue, 1.0);
        assertEquals(161.5, (double) sumY / blue, 3.0);
        assertEquals(Color.WHITE, bitmap.getPixel(162, 84));
        // The rear stroke darkens at the join. The front stroke stays bright.
        int rear = bitmap.getPixel(148, 185);
        int front = bitmap.getPixel(176, 185);
        assertTrue(Color.blue(rear) > 150 && Color.blue(front) > 150);
        assertTrue(Color.green(bitmap.getPixel(116, 125)) > Color.green(rear) + 25);
        assertTrue(Color.green(front) > Color.green(rear) + 25);
        bitmap.recycle();
    }

    @Test public void pinnedComputerUsesTheNewMarkAndTheOriginalBannerIsGone() {
        Application app = RuntimeEnvironment.getApplication();
        AdaptiveIconDrawable shortcut = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_pc_scut);
        assertEquals(Color.WHITE, ((ColorDrawable) shortcut.getBackground()).getColor());
        android.graphics.drawable.LayerDrawable layers =
                (android.graphics.drawable.LayerDrawable) shortcut.getForeground();
        assertEquals(2, layers.getNumberOfLayers());
        assertTrue(((InsetDrawable) layers.getDrawable(1)).getDrawable() instanceof VectorDrawable);
        assertNotNull(shortcut.getMonochrome());
        assertEquals(0, app.getResources().getIdentifier("ouya_icon", "drawable", app.getPackageName()));
        assertEquals(0, app.getResources().getIdentifier("ic_lime_layer", "drawable", app.getPackageName()));
    }

    @Test public void automaticNamesCanBeReplacedWithoutOverwritingPersonalNames() {
        for (String name : new String[]{"VVRemote", "VV远程", "VV遠程", "VV Remote"}) {
            assertTrue(VibeHostDiscoveryBridge.isGenericPlaceholderName(name + " (192.0.2.1)"));
        }
        assertFalse(VibeHostDiscoveryBridge.isGenericPlaceholderName("VV Remote Studio"));
    }

    @Test public void helpLauncherDispatchesOfficialVvRemoteUrlsAndPreservesLeanbackFallback() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        String expectedSetup = activity.getString(R.string.vv_help_setup_url);
        String expectedTroubleshooting = activity.getString(R.string.vv_help_troubleshooting_url);
        assertTrue(expectedSetup.startsWith("https://github.com/VVRemote/VVRemote/"));
        assertTrue(expectedTroubleshooting.startsWith("https://github.com/VVRemote/VVRemote/"));

        Shadows.shadowOf(activity.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, false);
        HelpLauncher.launchSetupGuide(activity);
        Intent setupIntent = Shadows.shadowOf(activity).getNextStartedActivity();
        assertNotNull(setupIntent);
        assertEquals(Intent.ACTION_VIEW, setupIntent.getAction());
        assertEquals(expectedSetup, setupIntent.getDataString());

        HelpLauncher.launchTroubleshooting(activity);
        Intent troubleIntent = Shadows.shadowOf(activity).getNextStartedActivity();
        assertNotNull(troubleIntent);
        assertEquals(Intent.ACTION_VIEW, troubleIntent.getAction());
        assertEquals(expectedTroubleshooting, troubleIntent.getDataString());

        Shadows.shadowOf(activity.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, true);
        HelpLauncher.launchSetupGuide(activity);
        Intent leanbackIntent = Shadows.shadowOf(activity).getNextStartedActivity();
        assertNotNull(leanbackIntent);
        assertNotNull(leanbackIntent.getComponent());
        assertEquals(HelpActivity.class.getName(), leanbackIntent.getComponent().getClassName());
        assertEquals(expectedSetup, leanbackIntent.getDataString());

        for (Method method : HelpLauncher.class.getDeclaredMethods()) {
            assertNotEquals("launchGameStreamEolFaq", method.getName());
        }
    }

    @Test public void gameStreamEolMenuIsRemovedFromPcViewAndResources() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(0, app.getResources().getIdentifier("pcview_menu_eol", "string", app.getPackageName()));
        for (Field field : PcView.class.getDeclaredFields()) {
            assertNotEquals("GAMESTREAM_EOL_ID", field.getName());
        }
    }

    @Test public void customKeysHelpPreferencePointsToVvRemoteDocs() throws Exception {
        Application app = RuntimeEnvironment.getApplication();
        String resolvedUrl = null;
        try (XmlResourceParser parser = app.getResources().getXml(R.xml.preferences)) {
            int event = parser.getEventType();
            while (event != XmlPullParser.END_DOCUMENT) {
                if (event == XmlPullParser.START_TAG) {
                    String key = parser.getAttributeValue("http://schemas.android.com/apk/res/android", "key");
                    if ("option_help_custom_keys".equals(key)) {
                        int resId = parser.getAttributeResourceValue(null, "url", 0);
                        resolvedUrl = resId != 0
                                ? app.getString(resId)
                                : parser.getAttributeValue(null, "url");
                        break;
                    }
                }
                event = parser.next();
            }
        }
        assertNotNull("option_help_custom_keys must exist in preferences.xml", resolvedUrl);
        assertEquals(app.getString(R.string.vv_help_custom_keys_url), resolvedUrl);
        assertTrue(resolvedUrl.startsWith("https://github.com/VVRemote/VVRemote/"));
        assertFalse(resolvedUrl.contains("ClassicOldSong"));
        assertFalse(resolvedUrl.contains("moonlight-docs"));
    }

    @Test public void lobbyAndErrorDialogHelpButtonsDispatchVvRemoteUrls() {
        Application app = RuntimeEnvironment.getApplication();
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, false).commit();
        // Use the real home layout without depending on a GL surface callback.
        GlPreferences prefs = GlPreferences.readPreferences(app);
        prefs.savedFingerprint = Build.FINGERPRINT;
        prefs.glRenderer = "Test renderer";
        assertTrue(prefs.writePreferences());
        var controller = Robolectric.buildActivity(PcView.class).setup();
        PcView activity = controller.get();
        try {
            Shadows.shadowOf(activity.getPackageManager()).setSystemFeature(PackageManager.FEATURE_LEANBACK, false);

            android.view.View helpButton = activity.findViewById(R.id.helpButton);
            assertNotNull(helpButton);
            helpButton.performClick();
            Intent lobbyHelpIntent = Shadows.shadowOf(activity).getNextStartedActivity();
            assertNotNull(lobbyHelpIntent);
            assertEquals(Intent.ACTION_VIEW, lobbyHelpIntent.getAction());
            assertEquals(activity.getString(R.string.vv_help_setup_url), lobbyHelpIntent.getDataString());

            Dialog.displayDialog(activity, "Error", "Connection failed", false);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            AlertDialog shown = (AlertDialog) ShadowDialog.getLatestDialog();
            assertNotNull(shown);
            shown.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
            Shadows.shadowOf(Looper.getMainLooper()).idle();

            Intent errorHelpIntent = Shadows.shadowOf(activity).getNextStartedActivity();
            assertNotNull(errorHelpIntent);
            assertEquals(Intent.ACTION_VIEW, errorHelpIntent.getAction());
            assertEquals(activity.getString(R.string.vv_help_troubleshooting_url), errorHelpIntent.getDataString());
        } finally {
            Dialog.closeDialogs(activity);
            controller.destroy();
        }
    }

    @Test public void localizedCopyHasNoLegacyBrandingOrProtocolJargon() throws Exception {
        Pattern forbidden = Pattern.compile(
                "moonlight-docs|ClassicOldSong|\\bApollo\\b|\\bSunshine\\b|GameStream"
                        + "|GeForce\\s+Experience|NVIDIA\\s+Control\\s+Panel|NVIDIA\\s+SHIELD"
                        + "|Route\\s*A\\+|VSP/1|RFC\\s*8899|birthday[-\\s]*paradox|生日悖论",
                Pattern.CASE_INSENSITIVE);
        int[] checkedResources = new int[]{
                R.string.searching_pc,
                R.string.pair_pairing_help,
                R.string.pair_otp_pairing_help,
                R.string.text_native_res_dialog,
                R.string.summary_resolution_scale_factor,
                R.string.summary_custom_refresh_rate,
                R.string.summary_smart_clipboard_sync,
                R.string.game_dialog_message_server_cmd_empty,
                R.string.clipboard_sync_unsupported,
                R.string.title_export_sunshine_launcher_file,
                R.string.message_export_sunshine_launcher_file,
                R.string.title_vsp_quic_transport,
                R.string.summary_vsp_quic_transport,
                R.string.summary_hdr_firmware_update,
                R.string.vv_host_update_for_4k,
                R.string.error_404,
                R.string.summary_checkbox_force_qwerty,
                R.string.vv_host_audio_capture_unavailable,
                R.string.vv_host_app_missing,
                R.string.vv_host_hdr_unavailable,
                R.string.vibe_mesh_btn_advanced,
                R.string.vibe_settings_quic_title,
                R.string.vibe_settings_quic_sub,
                R.string.vv_probe_off,
                R.string.easytier_enable_summary,
                R.string.easytier_sym_hole_punching_title,
                R.string.easytier_sym_hole_punching_summary,
                R.string.easytier_action_logs_summary,
                R.string.easytier_diag_data_plane_value,
                R.string.easytier_diag_native_ok,
                R.string.vv_help_setup_url,
                R.string.vv_help_troubleshooting_url,
                R.string.vv_help_custom_keys_url,
        };
        for (Locale locale : new Locale[]{Locale.ENGLISH, Locale.SIMPLIFIED_CHINESE, Locale.TRADITIONAL_CHINESE}) {
            Resources res = localized(locale);
            for (int id : checkedResources) {
                String value = res.getString(id);
                assertFalse("Forbidden term in " + locale + " resource " + res.getResourceEntryName(id) + ": " + value,
                        forbidden.matcher(value).find());
            }
        }

        XmlPullParser xpp = ServerInfoXmlParser.newPullParser();
        xpp.setInput(new StringReader("<root status_code=\"-1\" status_message=\"Invalid\"/>"));
        xpp.nextTag();
        try {
            ServerInfoXmlParser.verifyResponseStatus(xpp);
            fail("Expected HostHttpResponseException");
        } catch (HostHttpResponseException e) {
            assertEquals(418, e.getErrorCode());
            assertFalse(forbidden.matcher(e.getErrorMessage()).find());
            assertTrue(e.getErrorMessage().contains("VV Remote Host"));
        }
    }
}
