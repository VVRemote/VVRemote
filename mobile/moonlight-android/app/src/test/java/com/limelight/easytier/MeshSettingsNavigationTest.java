package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Looper;
import android.widget.EditText;
import android.widget.Spinner;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.shadows.ShadowGameManager;
import org.junit.After;
import org.junit.Before;
import org.robolectric.util.ReflectionHelpers;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

import java.util.Collections;

import static com.limelight.easytier.EasyTierConfig.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, qualifiers="zh-rCN-w1164dp-h776dp-land-night", shadows={ShadowMoonBridge.class, ShadowGameManager.class})
public class MeshSettingsNavigationTest {
    private static final String PEER = "udp://192.0.2.21:11010";
    private Context app;
    private SharedPreferences prefs;
    private EasyTierController previous;

    @Before public void setup() {
        // Robolectric reuses JVM statics while creating a new application and preferences per test.
        previous = ReflectionHelpers.getStaticField(EasyTierController.class, "instance");
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", null);
        app = ApplicationProvider.getApplicationContext();
        prefs = app.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().clear().putBoolean(KEY_ENABLED, false).apply();
        EasyTierConfig.invalidateCache();
    }

    @After public void restoreController() {
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", previous);
    }

    private void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    @Test public void networkSecretRevealsOnlyOnDemandAndNeverSavesDraftOnCancel() {
        prefs.edit().putString(KEY_NETWORK_NAME, "example").putString(KEY_NETWORK_SECRET, "sample+phrase").apply();
        EasyTierConfig.invalidateCache();
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            AlertDialog dialog = EasyTierMeshModalHelper.showAddOrJoinMeshModal(host.get(), null);
            assertNotNull(dialog);
            EditText field = dialog.findViewById(R.id.etModalSecretInput);
            android.view.View toggle = dialog.findViewById(R.id.etModalToggleSecret);
            assertNotNull(field.getTransformationMethod());
            assertFalse(field.isSaveEnabled());
            assertEquals("sample+phrase", field.getText().toString());
            field.setSelection(2, 6);
            toggle.performClick();
            assertNull(field.getTransformationMethod());
            assertEquals(host.get().getString(R.string.mesh_secret_hide), toggle.getContentDescription());
            assertEquals(2, field.getSelectionStart());
            assertEquals(6, field.getSelectionEnd());
            field.setText("changed");
            toggle.performClick();
            assertNotNull(field.getTransformationMethod());
            assertEquals("changed", field.getText().toString());
            assertEquals(host.get().getString(R.string.mesh_secret_show), toggle.getContentDescription());
            toggle.performClick();
            field.dispatchWindowFocusChanged(false);
            field.dispatchWindowFocusChanged(true);
            assertNull(field.getTransformationMethod());
            dialog.findViewById(R.id.etModalCancelBtn).performClick();
            idle();
            assertEquals("sample+phrase", EasyTierConfig.read(app).networkSecret);
            AlertDialog reopened = EasyTierMeshModalHelper.showAddOrJoinMeshModal(host.get(), null);
            assertNotNull(((EditText) reopened.findViewById(R.id.etModalSecretInput)).getTransformationMethod());
            reopened.dismiss();
        }
    }

    @Test public void roomFormOnlyEditsRoomAndKeepsDisabledAndPrivateState() {
        prefs.edit().putString(KEY_NETWORK_NAME, "old").putBoolean(KEY_USE_PUBLIC_SERVER, false)
            .putString(KEY_PEER_URLS, PEER).putBoolean(KEY_STRICT_P2P_ONLY,true)
            .putInt(KEY_TRANSPORT_POLICY,POLICY_STRICT_P2P).apply();
        EasyTierConfig.invalidateCache();
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            EasyTierSettingsActivity screen = host.get();
            idle();
            assertEquals("old", EasyTierConfig.read(app).networkName);
            assertEquals("Activity must use this application", app, screen.getApplicationContext());
            assertEquals("Controller must use this application", "old", EasyTierController.getInstance(app).getConfig().networkName);
            assertFalse(screen.isDestroyed());
            assertEquals("编辑组网", ((TextView)screen.findViewById(R.id.etMeshActionLabel)).getText().toString());
            assertFalse(screen.findViewById(R.id.etRoomInfoBox).isClickable());
            assertFalse(screen.findViewById(R.id.etReconnectBtn).isEnabled());
            Spinner policy = screen.findViewById(R.id.etPolicySpinner);
            assertEquals(POLICY_STRICT_P2P,policy.getSelectedItemPosition());
            AlertDialog dialog = EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen,null);
            assertNotNull(dialog);
            assertEquals("保存", ((TextView)dialog.findViewById(R.id.etModalJoinBtn)).getText().toString());
            ((EditText)dialog.findViewById(R.id.etModalNetworkNameInput)).setText("new");
            dialog.findViewById(R.id.etModalJoinBtn).performClick();
            idle();
            assertFalse(dialog.isShowing());
            EasyTierConfig after = EasyTierConfig.read(app);
            assertEquals("new",after.networkName);
            assertFalse(after.enabled);
            assertFalse(after.usePublicServer);
            assertTrue(after.strictP2pOnly);
            assertEquals(POLICY_STRICT_P2P,after.transportPolicy);
            assertEquals(Collections.singletonList(PEER),after.resolvedPeerUrls());
            assertFalse(EasyTierController.getInstance(app).isRelayOnlyOnce());
        }
    }

    @Test @Config(qualifiers="zh-rCN-w400dp-h820dp-port-night")
    public void newRoomAndAdvancedSheetHaveDistinctFields() {
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            EasyTierSettingsActivity screen = host.get();
            idle();
            assertEquals("添加组网", ((TextView)screen.findViewById(R.id.etMeshActionLabel)).getText().toString());
            screen.findViewById(R.id.etAdvancedPrefsBtn).performClick();
            idle();
            var sheet = screen.getSupportFragmentManager().findFragmentByTag("et_adv_sheet");
            assertNotNull(sheet);
            var advanced = (EasyTierSettingsActivity.EasyTierPreferenceFragment)
                    sheet.getChildFragmentManager().findFragmentById(R.id.etAdvancedPrefsContainer);
            assertNotNull(advanced);
            assertNotNull(advanced.findPreference(KEY_HOSTNAME));
            assertNotNull(advanced.findPreference(KEY_ENABLE_IPV6));
            assertNotNull(advanced.findPreference(KEY_AUTO_DISCOVER_PEERS));
            for (String key : new String[] {KEY_NETWORK_NAME,KEY_NETWORK_SECRET,KEY_USE_PUBLIC_SERVER,
                    KEY_PUBLIC_SERVER_URL,KEY_PEER_URLS,KEY_ENABLED,KEY_STRICT_P2P_ONLY,
                    "et_action_restart_engine","et_action_view_logs","et_quick_relay_once_action"}) {
                assertNull(key,advanced.findPreference(key));
            }
            assertFalse(prefs.contains(KEY_TRANSPORT_POLICY));
            assertFalse(prefs.getBoolean(KEY_ENABLED,false));
        }
    }

    @Test public void disabledRelayServersDoNotRewriteStoredTransportPolicy() {
        prefs.edit().putInt(KEY_TRANSPORT_POLICY,POLICY_FORCE_RELAY)
                .putString(KEY_PUBLIC_SERVER_URL, PEER).putBoolean(KEY_USE_PUBLIC_SERVER,true)
                .putString(KEY_SERVER_RELAY_RULES,serializeServerRelayRules(Collections.singletonMap(PEER,false))).apply();
        EasyTierConfig.invalidateCache();
        assertFalse(EasyTierConfig.read(app).hasRelayServer());
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            EasyTierSettingsActivity screen = host.get();
            idle();
            Spinner policy = screen.findViewById(R.id.etPolicySpinner);
            assertFalse(EasyTierController.getInstance(screen).getConfig().hasRelayServer());
            assertFalse(screen.isDestroyed());
            assertEquals(POLICY_STRICT_P2P,policy.getSelectedItemPosition());
            assertEquals(POLICY_FORCE_RELAY,prefs.getInt(KEY_TRANSPORT_POLICY,-1));
            assertFalse(EasyTierController.getInstance(app).isRelayOnlyOnce());
        }
    }
}
