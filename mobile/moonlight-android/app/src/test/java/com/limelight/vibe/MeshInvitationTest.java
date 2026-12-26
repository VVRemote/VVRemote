package com.limelight.vibe;

import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;
import com.limelight.TestLogSuppressor;
import com.limelight.easytier.EasyTierConfig;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@Config(sdk = 33)
@RunWith(RobolectricTestRunner.class)
public class MeshInvitationTest {
    private static String ordinary() {
        return "vsp://pair?host=192.168.1.2%3A48019&fp=" + "a2".repeat(32) + "&token=" + "3c".repeat(16);
    }
    private static String full() {
        return ordinary() + "&room=%E5%AE%B6+office&secret=A%2BB%20%26%23%3D&mesh=10.144.8.5&peers="
                + Uri.encode("wss://test.invalid:4443, udp://mesh.invalid:11010");
    }

    @BeforeClass public static void quiet() { TestLogSuppressor.install(); }

    @Test public void preservesSymbolsAndExportsOnlyThePinnedPairingFields() {
        assertNull(MeshInvitation.parse(ordinary()));
        MeshInvitation invite = MeshInvitation.parse(full());
        assertEquals("家 office", invite.room);
        assertEquals("A+B &#=", invite.secret);
        assertEquals(2, invite.servers.size());
        assertEquals(3, Uri.parse(invite.request).getQueryParameterNames().size());
        assertFalse(invite.request.contains("secret"));
        assertFalse(invite.request.contains("test.invalid"));
        VibeEd25519IdentityManager.ParsedEnrollmentUri key =
                VibeEd25519IdentityManager.parseEnrollmentUri(invite.request);
        assertEquals("10.144.8.5:48019", key.hostAddress);
        assertEquals("a2".repeat(32), key.pinnedServerPubKeyHex);
    }

    @Test public void officialInviteKeepsThePinnedEndpointAndCannotEnableAnOldRelayGrant() {
        String official = EasyTierConfig.DEFAULT_PUBLIC_SERVER;
        MeshInvitation invitation = MeshInvitation.parse(ordinary()
                + "&room=fixture&secret=sample&mesh=10.144.8.5&peers=" + Uri.encode(official));
        assertEquals(java.util.Collections.singletonList(official), invitation.servers);
        assertFalse(invitation.request.contains("peers"));
        var app = RuntimeEnvironment.getApplication();
        var prefs = app.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().clear().putInt(EasyTierConfig.KEY_TRANSPORT_POLICY,EasyTierConfig.POLICY_FORCE_RELAY).apply();
        try {
            invitation.write(prefs);
            var cfg = EasyTierConfig.read(app);
            assertEquals(invitation.servers, cfg.resolvedPeerUrls());
            assertFalse(cfg.hasRelayServer());
            assertTrue(com.limelight.easytier.EasyTierTomlBuilder.compile(cfg,true).payload.strictP2pOnly);
        } finally {
            prefs.edit().clear().apply();
            EasyTierConfig.invalidateCache();
        }
    }

    @Test public void rejectsPartialOrAmbiguousInvitationsBeforeChangingSettings() {
        for (String invalid : new String[] {ordinary() + "&mesh=10.144.8.5", full() + "&room=wrong",
                full() + "&fp=" + "b".repeat(64), full().replace("10.144.8.5", "127.0.0.1"),
                full().replace("test.invalid", "user%40host"), full().replace("48019", "99999")}) {
            assertThrows(IllegalArgumentException.class, () -> MeshInvitation.parse(invalid));
        }
    }

    @Test public void failureRestoresOnlyTheImportedKeysAndNeverOverwritesConcurrentEdits() {
        SharedPreferences prefs = RuntimeEnvironment.getApplication()
                .getSharedPreferences("invite-test", Context.MODE_PRIVATE);
        prefs.edit().clear().putString(EasyTierConfig.KEY_NETWORK_NAME, "before").apply();
        java.util.Map<String, ?> before = prefs.getAll();
        MeshInvitation invite = MeshInvitation.parse(full());
        invite.write(prefs);
        prefs.edit().putBoolean(EasyTierConfig.KEY_ENABLE_IPV6, true).apply();
        assertTrue(invite.restore(prefs, before));
        assertEquals("before", prefs.getString(EasyTierConfig.KEY_NETWORK_NAME, ""));
        assertFalse(prefs.contains(EasyTierConfig.KEY_NETWORK_SECRET));
        assertTrue(prefs.getBoolean(EasyTierConfig.KEY_ENABLE_IPV6, false));
        invite.write(prefs);
        prefs.edit().putString(EasyTierConfig.KEY_NETWORK_NAME, "new").apply();
        assertFalse(invite.restore(prefs, before));
        assertEquals("new", prefs.getString(EasyTierConfig.KEY_NETWORK_NAME, ""));
    }
}
