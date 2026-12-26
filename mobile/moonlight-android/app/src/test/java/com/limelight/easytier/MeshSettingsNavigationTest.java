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
import com.limelight.ui.sidebar.PillSwitchView;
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

    @Test public void officialNodeIsDirectOnlyEvenWithStaleRelayPermissions() {
        prefs.edit().putInt(KEY_TRANSPORT_POLICY,POLICY_FORCE_RELAY)
                .putBoolean(KEY_NEED_P2P,false)
                .putString(KEY_SERVER_RELAY_RULES,serializeServerRelayRules(Collections.singletonMap(DEFAULT_PUBLIC_SERVER,true))).apply();
        EasyTierConfig.invalidateCache();
        EasyTierConfig cfg = EasyTierConfig.read(app);
        assertFalse(cfg.enabled);
        assertTrue(cfg.networkName.isEmpty());
        assertEquals(Collections.singletonList(DEFAULT_PUBLIC_SERVER), cfg.resolvedPeerUrls());
        assertFalse(cfg.hasRelayServer());
        assertFalse(cfg.isRelayAllowedForServer(DEFAULT_PUBLIC_SERVER.replace("udp://","tcp://")));
        var plan = EasyTierTomlBuilder.compile(cfg,true);
        assertTrue(plan.payload.needP2p);
        assertTrue(plan.payload.strictP2pOnly);
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            var screen = host.get();
            assertFalse(screen.findViewById(R.id.etPolicySpinner).isEnabled());
            AlertDialog dialog = EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen,null);
            TextView address = dialog.findViewById(R.id.etOfficialServerAddress);
            assertEquals(DEFAULT_PUBLIC_SERVER, address.getText().toString());
            assertFalse(address instanceof EditText);
            assertTrue(((PillSwitchView) dialog.findViewById(R.id.etOfficialServerToggle)).isChecked());
            assertNull(dialog.findViewById(R.id.etServerUriInput));
            assertNull(dialog.findViewById(R.id.etServerAllowRelaySwitch));
            assertNull(dialog.findViewById(R.id.meshServerEdit));
            EasyTierController controller = EasyTierController.getInstance(app);
            controller.setRelayOnlyOnce(true);
            assertFalse(controller.isRelayOnlyOnce());
            assertFalse(controller.toggleRelayOnlyOnce());
            dialog.findViewById(R.id.etModalAddServerBtn).performClick();
            AlertDialog editor = (AlertDialog)org.robolectric.shadows.ShadowDialog.getLatestDialog();
            EditText input = editor.findViewById(R.id.etServerUriInput);
            input.setText(DEFAULT_PUBLIC_SERVER.replace("udp://", "tcp://"));
            assertEquals(android.view.View.GONE, editor.findViewById(R.id.etServerRelayRow).getVisibility());
            input.setText(PEER);
            assertEquals(android.view.View.VISIBLE, editor.findViewById(R.id.etServerRelayRow).getVisibility());
            assertFalse(((PillSwitchView)editor.findViewById(R.id.etServerAllowRelaySwitch)).isChecked());
            editor.dismiss();
            assertNull(dialog.findViewById(R.id.etServerAllowRelaySwitch));
            dialog.dismiss();
        }
    }

    @Test @Config(qualifiers="en-rUS-w400dp-h820dp-port")
    public void disablingOfficialServerPersistsWithoutErasingRoomOrAddingACustomNode() {
        prefs.edit().putString(KEY_NETWORK_NAME, "existing-room").putString(KEY_NETWORK_SECRET,"test-value").apply();
        EasyTierConfig.invalidateCache();
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            var screen = host.get();
            AlertDialog dialog = EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen, null);
            dialog.findViewById(R.id.etOfficialServerToggle).performClick();
            dialog.findViewById(R.id.etModalJoinBtn).performClick();
            idle();
            assertFalse(dialog.isShowing());
            var cfg = EasyTierConfig.read(app);
            assertFalse(cfg.enabled);
            assertFalse(cfg.hasRelayServer());
            assertTrue(cfg.resolvedPeerUrls().isEmpty());
            assertEquals("existing-room", cfg.networkName);
            assertEquals("test-value", cfg.networkSecret);
            AlertDialog reopened = EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen, null);
            assertFalse(((PillSwitchView)reopened.findViewById(R.id.etOfficialServerToggle)).isChecked());
            assertNull(reopened.findViewById(R.id.etServerAllowRelaySwitch));
            reopened.findViewById(R.id.etOfficialServerRow).performClick();
            reopened.findViewById(R.id.etModalJoinBtn).performClick();
            idle();
            assertEquals(Collections.singletonList(DEFAULT_PUBLIC_SERVER),EasyTierConfig.read(app).resolvedPeerUrls());
            assertFalse(EasyTierConfig.read(app).enabled);
        }
    }

    @Test public void upgradeAddsDefaultOnceAndPreservesCustomServersAndExplicitOff() {
        String old = "tcp://public.easytier.cn:11010";
        // Simulate an existing install before its first config read, including on app startup.
        prefs.edit().clear().putString(KEY_PUBLIC_SERVER_URL,old).putBoolean(KEY_USE_PUBLIC_SERVER,true)
                .putString(KEY_NETWORK_NAME,"my network").apply();
        EasyTierConfig.invalidateCache();
        var migrated = EasyTierConfig.read(app);
        assertEquals(DEFAULT_PUBLIC_SERVER,migrated.publicServerUrl);
        assertEquals("my network",migrated.networkName);
        prefs.edit().putString(KEY_PUBLIC_SERVER_URL,old).apply();
        EasyTierConfig.invalidateCache();
        assertEquals(old,EasyTierConfig.read(app).publicServerUrl);
        for (int previous : new int[] {0, 1}) {
            prefs.edit().clear().putInt(KEY_SEED_VERSION,previous)
                    .putString(KEY_NETWORK_NAME,"fixture")
                    .putString(KEY_PUBLIC_SERVER_URL,PEER)
                    .putString(KEY_SERVER_RELAY_RULES,serializeServerRelayRules(Collections.singletonMap(PEER,true))).apply();
            EasyTierConfig.invalidateCache();
            var restored = EasyTierConfig.read(app);
            assertEquals(java.util.Arrays.asList(DEFAULT_PUBLIC_SERVER,PEER),restored.resolvedPeerUrls());
            assertEquals("fixture",restored.networkName);
            assertFalse(restored.enabled);
            assertTrue(restored.isRelayAllowedForServer(PEER));
            assertFalse(restored.isRelayAllowedForServer(DEFAULT_PUBLIC_SERVER));
            prefs.edit().putBoolean(KEY_USE_PUBLIC_SERVER,false).apply();
            EasyTierConfig.invalidateCache();
            assertEquals(Collections.singletonList(PEER),EasyTierConfig.read(app).resolvedPeerUrls());
        }
        prefs.edit().clear().putBoolean(KEY_USE_PUBLIC_SERVER,false).putString(KEY_PEER_URLS,DEFAULT_PUBLIC_SERVER).apply();
        EasyTierConfig.invalidateCache();
        assertFalse(EasyTierConfig.read(app).hasRelayServer());
        prefs.edit().putString(KEY_PEER_URLS,PEER).apply();
        EasyTierConfig.invalidateCache();
        assertTrue(EasyTierConfig.read(app).hasRelayServer());
        assertEquals(Collections.singletonList(PEER),EasyTierConfig.read(app).resolvedPeerUrls());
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

    @Test public void savedCustomNodeDoesNotRunOrGrantRelayWhenDisabled() {
        prefs.edit().putString(KEY_NETWORK_NAME,"fixture").apply();
        EasyTierConfig.invalidateCache();
        try (var host=Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            var screen=host.get();
            AlertDialog d=EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen,null);
            d.findViewById(R.id.etModalAddServerBtn).performClick();
            AlertDialog edit=(AlertDialog)org.robolectric.shadows.ShadowDialog.getLatestDialog();
            ((EditText) edit.findViewById(R.id.etServerNameInput)).setText("backup");
            ((EditText) edit.findViewById(R.id.etServerUriInput)).setText(PEER);
            edit.findViewById(R.id.etServerRelayRow).performClick();
            edit.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            d.findViewById(R.id.meshServerEnabled).performClick();
            d.findViewById(R.id.etModalJoinBtn).performClick();
            idle();
            var saved=EasyTierConfig.read(app);
            assertEquals(Collections.singletonList(DEFAULT_PUBLIC_SERVER),saved.resolvedPeerUrls());
            assertFalse(saved.hasRelayServer());
            assertFalse(saved.serverRelayRules.containsKey(PEER));
            var plan=EasyTierTomlBuilder.compile(saved,true).payload;
            assertTrue(plan.strictP2pOnly && plan.relayPeers.isEmpty());
            assertFalse(plan.bootstrapPeers.contains(PEER));
            var list = new android.widget.LinearLayout(screen);
            EasyTierMeshModalHelper.populateMeshNodesList(screen,list,null,saved,null,()->{},()->{});
            assertEquals(1,list.getChildCount());
            assertEquals(screen.getString(R.string.mesh_official_direct),
                    ((TextView)list.getChildAt(0).findViewById(R.id.etPeerHostname)).getText().toString());
            d=EasyTierMeshModalHelper.showAddOrJoinMeshModal(screen,null);
            assertEquals("backup",((TextView)d.findViewById(R.id.meshServerTitle)).getText().toString());
            assertFalse(((PillSwitchView)d.findViewById(R.id.meshServerEnabled)).isChecked());
            d.findViewById(R.id.meshServerEnabled).performClick();
            d.findViewById(R.id.etModalJoinBtn).performClick();
            idle();
            var enabled=EasyTierConfig.read(app);
            assertTrue(enabled.hasRelayServer());
            assertEquals(Collections.singletonList(PEER),EasyTierTomlBuilder.compile(enabled,false).payload.relayPeers);
            assertFalse(enabled.isRelayAllowedForServer(DEFAULT_PUBLIC_SERVER));
        }
    }

    @Test public void twoConnectedServersUseSeparateLatencySamples() {
        var snapshot = EasyTierPeerInspector.parse("{\"running\":true,\"bootstrap_connected\":true,"
                + "\"reachable_peers\":[],\"server_rtt_us\":{\"udp://a.example:11010\":12500,"
                + "\"tcp://b.example:11010\":47200}}", "fixture");
        assertEquals("服务器往返 12.5 ms",MeshServerRows.status(app,snapshot,"udp://a.example:11010",true));
        assertEquals("服务器往返 47.2 ms",MeshServerRows.status(app,snapshot,"tcp://b.example:11010",true));
        assertEquals("已停用",MeshServerRows.status(app,snapshot,"tcp://b.example:11010",false));
    }

    @Test public void editorUpdatesEachServerInPlaceAndNeverBorrowsAnotherRtt() {
        prefs.edit().putString(KEY_NETWORK_NAME,"fixture").putString(KEY_PEER_URLS,PEER)
                .putString(KEY_PUBLIC_SERVER_URL,DEFAULT_PUBLIC_SERVER).apply();
        EasyTierConfig.invalidateCache();
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            AlertDialog d = EasyTierMeshModalHelper.showAddOrJoinMeshModal(host.get(),null);
            TextView title = d.findViewById(R.id.etOfficialServerTitle);
            TextView official = d.findViewById(R.id.etOfficialServerState);
            TextView other = d.findViewById(R.id.meshServerState);
            assertEquals("默认（不支持中转）",title.getText().toString());
            assertEquals("—",official.getText().toString());
            var snap = EasyTierPeerInspector.parse("{\"running\":true,\"bootstrap_connected\":true,"
                    + "\"reachable_peers\":[],\"server_rtt_us\":{\""+DEFAULT_PUBLIC_SERVER+"\":18200,\""+PEER+"\":46300}}","fixture");
            MeshServerRows.updateDialog(d,snap);
            assertEquals("18.2 ms",official.getText().toString());
            assertEquals("46.3 ms",other.getText().toString());
            d.findViewById(R.id.etOfficialServerToggle).performClick();
            MeshServerRows.updateDialog(d,EasyTierPeerInspector.parse("{\"running\":true,\"bootstrap_connected\":true,"
                    + "\"bootstrap_rtt_us\":22100,\"reachable_peers\":[],\"server_rtt_us\":{\""+DEFAULT_PUBLIC_SERVER+"\":15000}}","fixture"));
            assertEquals("已停用",official.getText().toString());
            assertEquals("—",other.getText().toString());
            d.findViewById(R.id.etOfficialServerToggle).performClick();
            assertEquals("15.0 ms",official.getText().toString());
            d.dismiss();
        }
    }

    @Test public void editRelayPreferenceWhileDisabledOnlyChangesTheSavedServer() {
        prefs.edit().putString(KEY_NETWORK_NAME, "fixture")
                .putString(MeshServerRows.KEY, "[{\"id\":\"spare\",\"name\":\"backup\",\"uri\":\"" + PEER
                        + "\",\"enabled\":false,\"allowRelay\":false}]").apply();
        EasyTierConfig.invalidateCache();
        try (var host = Robolectric.buildActivity(EasyTierSettingsActivity.class).setup()) {
            for (boolean desired : new boolean[] {true, false}) {
                AlertDialog form = EasyTierMeshModalHelper.showAddOrJoinMeshModal(host.get(), null);
                form.findViewById(R.id.meshServerEdit).performClick();
                AlertDialog edit = (AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
                PillSwitchView relay = edit.findViewById(R.id.etServerAllowRelaySwitch);
                assertTrue(relay.isEnabled());
                assertEquals(!desired, relay.isChecked());
                edit.findViewById(R.id.etServerRelayRow).performClick();
                assertEquals(desired, relay.isChecked());
                edit.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
                idle();
                assertFalse(((PillSwitchView) form.findViewById(R.id.meshServerEnabled)).isChecked());
                form.findViewById(R.id.etModalJoinBtn).performClick();
                idle();
                var saved = EasyTierConfig.read(app);
                assertFalse(saved.enabled);
                assertFalse(saved.hasRelayServer());
                assertFalse(saved.serverRelayRules.containsKey(PEER));
                assertEquals(desired, MeshServerRows.load(app, saved).get(0).allowRelay);
                var plan = EasyTierTomlBuilder.compile(saved, true).payload;
                assertTrue(plan.strictP2pOnly && plan.relayPeers.isEmpty());
                assertFalse(plan.bootstrapPeers.contains(PEER));
            }
        }
    }
}
