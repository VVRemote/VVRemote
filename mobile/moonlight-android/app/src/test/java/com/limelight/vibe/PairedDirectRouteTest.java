package com.limelight.vibe;

import android.content.Context;
import androidx.test.core.app.ApplicationProvider;
import com.limelight.TestLogSuppressor;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class PairedDirectRouteTest {
    private static final String KEY = String.join("", Collections.nCopies(32, "ab"));
    private static final String MESH = "10.144.144.2:47999";
    private static final String LOCAL = "192.168.1.50:48019";

    @BeforeClass public static void setUp() { TestLogSuppressor.install(); }

    @After public void reset() { VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null); }

    @Test public void pairedLanWinsOverMeshAtLaunchAndAfterHandover() {
        VibeDirectPathBootstrapper paths = new VibeDirectPathBootstrapper();
        paths.setMeshEndpoint(MESH);
        paths.setDirectCandidateHints(Collections.singletonList(LOCAL), null);
        VibeDirectRaceCoordinator racer = new VibeDirectRaceCoordinator(null);
        AtomicReference<String> probe = new AtomicReference<>();
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest((endpoint, index, timeout) -> {
            probe.set(endpoint);
            return endpoint.equals(LOCAL + "#ed25519=" + KEY) ? 740 : -1;
        });
        String selected = paths.resolveBootstrapEndpoint(null, racer, MESH, KEY, 47999);
        assertEquals(LOCAL + "#ed25519=" + KEY, probe.get());
        assertEquals(LOCAL, selected);
        assertEquals(LOCAL, paths.resolveHandoverEndpoint(null, racer, MESH));
    }

    @Test public void directOnlyReconnectRevokesPreviousSessionGrant() {
        Context app = ApplicationProvider.getApplicationContext();
        // Each Robolectric application has its own preferences but can inherit the previous singleton.
        EasyTierController previous = ReflectionHelpers.getStaticField(EasyTierController.class, "instance");
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", null);
        var prefs = app.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().clear().putBoolean(EasyTierConfig.KEY_ENABLED, true)
                .putString(EasyTierConfig.KEY_NETWORK_NAME, "local-fixture")
                .putBoolean(EasyTierConfig.KEY_STRICT_P2P_ONLY, true).apply();
        EasyTierConfig.invalidateCache();
        var paths = new VibeDirectPathBootstrapper();
        try {
            assertTrue(EasyTierController.getInstance(app).getConfig().strictP2pOnly);
            paths.rememberGrant(true);
            assertFalse(VibeDirectPathBootstrapper.relayEligible(app));
            assertEquals("{}", paths.prepareLaunch(app, MESH, "{}"));
            assertEquals("{}", paths.prepareLaunch(app, MESH, "{\"allowSingleSessionRelay\":true}"));
            assertFalse(paths.relayGranted());
        } finally {
            paths.close();
            ReflectionHelpers.setStaticField(EasyTierController.class, "instance", previous);
            prefs.edit().clear().apply();
            EasyTierConfig.invalidateCache();
        }
    }

    @Test public void pairedProbePreservesExplicitIpv6Port() {
        String target = "[2001:4860:4860::8888]:48019";
        AtomicReference<String> probe = new AtomicReference<>();
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest((ep, index, timeout) -> {
            probe.set(ep);
            return 810;
        });
        assertEquals(810, VibePhysicalNicStunProber.DEFAULT_PROBER.probeRttUs(target, null, 90, KEY));
        assertEquals(target + "#ed25519=" + KEY, probe.get());
    }

    @Test public void routeLogUsesLiveDestinationWithoutRevealingAddresses() {
        assertEquals("lan", VspStreamRoute.describe(VspStreamRoute.parse("0|" + LOCAL + "|693")));
        assertEquals("p2p", VspStreamRoute.describe(VspStreamRoute.parse("1|" + MESH)));
        assertEquals("relay", VspStreamRoute.describe(VspStreamRoute.parse("2|" + MESH)));
        assertEquals("unknown", VspStreamRoute.describe(null));
    }

    @Test public void invalidEndpointsCannotSmuggleHintsThroughPortValidation() {
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest((ep, index, timeout) -> {
            fail("Invalid probe reached native code");
            return 1;
        });
        assertEquals(-1, VibeQuicNativeBridge.probeDirectStunEndpoint(LOCAL, 0, 90, KEY + "#second"));
        assertEquals(-1, VibeQuicNativeBridge.probeDirectStunEndpoint(LOCAL + "#ed25519=" + KEY, 0, 90));
        for (String endpoint : new String[] {LOCAL + "#ed25519=" + KEY, "198.18.1.2:47999",
                "192.168.1.50:65536", "[::1]:notaport", "192.168.1.50:0"}) {
            assertEquals(-1, VibePhysicalNicStunProber.DEFAULT_PROBER.probeRttUs(endpoint, null, 90, KEY));
        }
    }
}
