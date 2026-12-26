package com.limelight;

import android.content.Context;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ImageButton;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.HostHttpResponseException;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.nvstream.http.ServerInfoXmlParser;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.ui.sidebar.FloatingBallController;
import com.limelight.utils.KeyConfigHelper;
import com.limelight.utils.KeyMapper;
import com.limelight.utils.NetHelper;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.w3c.dom.Document;
import org.w3c.dom.Element;
import org.w3c.dom.Node;
import org.w3c.dom.NodeList;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import javax.xml.parsers.DocumentBuilderFactory;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

@Config(sdk = {33})
@RunWith(RobolectricTestRunner.class)
public class Phase9ModernizationTest {

    @BeforeClass
    public static void suppressInvalidIdLogs() {
        TestLogSuppressor.install();
    }

    private static int dp(Context ctx, float value) {
        return Math.round(value * ctx.getResources().getDisplayMetrics().density);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        if (direct.exists()) {
            return direct;
        }
        return new File(moduleRelativePath);
    }

    @Test
    public void testPreferencesXmlMatchesStreamPrefContractAndRouteAPlusEasyTierPrefs() throws Exception {
        File xmlFile = resolveModuleFile("src/main/res/xml/preferences.xml");
        assertTrue("preferences.xml must exist", xmlFile.exists());

        Document doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(xmlFile);
        Set<String> xmlKeys = new LinkedHashSet<>();
        collectPreferenceKeys(doc.getDocumentElement(), xmlKeys);

        assertFalse("preferences.xml keys must not be empty", xmlKeys.isEmpty());
        for (String xmlKey : xmlKeys) {
            if (xmlKey.startsWith("category_")) {
                continue;
            }
            StreamPrefContract.PrefSpec spec = StreamPrefContract.findSpec(xmlKey);
            assertNotNull("Every key in preferences.xml must exist in StreamPrefContract.registry(): " + xmlKey, spec);
        }
        assertFalse("Typo legacy key checkbox_joycon_fix must be migrated to checkbox_enable_joyconfix",
                xmlKeys.contains("checkbox_joycon_fix"));
        assertTrue(xmlKeys.contains(StreamPrefContract.KEY_ENABLE_JOYCON_FIX));

        File etXmlFile = resolveModuleFile("src/main/res/xml/easytier_preferences.xml");
        assertTrue("easytier_preferences.xml must exist", etXmlFile.exists());
        Document etDoc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(etXmlFile);
        Set<String> etKeys = new LinkedHashSet<>();
        collectPreferenceKeys(etDoc.getDocumentElement(), etKeys);

        assertTrue(etKeys.containsAll(Arrays.asList(
                "et_hostname",
                "et_auto_discover_peers",
                "et_action_view_peers",
                "et_enable_ipv6",
                "et_need_p2p",
                "et_sym_hole_punching",
                "et_latency_first"
        )));
        for (String duplicate : Arrays.asList("et_enabled", "et_status_overview", "et_quick_relay_once_action",
                "et_network_name", "et_network_secret", "et_peer_urls", "et_use_public_server",
                "et_public_server_url", "et_strict_p2p_only", "et_action_view_logs", "et_action_restart_engine")) {
            assertFalse("Duplicate in advanced mesh settings: " + duplicate, etKeys.contains(duplicate));
        }
        for (String deprecatedKey : Arrays.asList(
                "et_dhcp",
                "et_virtual_ipv4",
                "et_enable_kcp_proxy",
                "et_enable_quic_proxy",
                "et_disable_encryption",
                "et_encryption_algorithm",
                "et_compression",
                "et_mtu",
                "et_socks5_port",
                "et_custom_toml",
                "et_action_preview_toml"
        )) {
            assertFalse("Deprecated pre-v1.2 EasyTier preference must be removed: " + deprecatedKey,
                    etKeys.contains(deprecatedKey));
        }
    }

    private static void collectPreferenceKeys(Element element, Set<String> sink) {
        String key = element.getAttribute("android:key");
        if (key != null && !key.isEmpty()) {
            sink.add(key);
        }
        NodeList children = element.getChildNodes();
        for (int i = 0; i < children.getLength(); i++) {
            Node n = children.item(i);
            if (n instanceof Element) {
                collectPreferenceKeys((Element) n, sink);
            }
        }
    }

    @Test
    public void testModularRefactoredClassesStrictlyUnderOneThousandLines() throws Exception {
        assertFalse("Dead zero-reference TomlDocument.java must be deleted",
                resolveModuleFile("src/main/java/com/limelight/easytier/TomlDocument.java").exists());
        assertTrue("EasyTierTextSanitizer.java must exist",
                resolveModuleFile("src/main/java/com/limelight/easytier/EasyTierTextSanitizer.java").exists());

        File javaRoot = resolveModuleFile("src/main/java");
        assertTrue("src/main/java root must exist", javaRoot.exists() && javaRoot.isDirectory());

        List<Path> allJavaFiles;
        try (Stream<Path> walk = Files.walk(javaRoot.toPath())) {
            allJavaFiles = walk
                    .filter(Files::isRegularFile)
                    .filter(p -> p.toString().endsWith(".java"))
                    .sorted()
                    .collect(Collectors.toList());
        }
        assertTrue("Recursive scan must discover production .java sources", allJavaFiles.size() >= 150);

        List<String> violations = new ArrayList<>();
        for (Path javaFile : allJavaFiles) {
            long lines;
            try (Stream<String> lineStream = Files.lines(javaFile, StandardCharsets.UTF_8)) {
                lines = lineStream.count();
            }
            if (lines >= 1000L) {
                violations.add(javaRoot.toPath().relativize(javaFile) + " (" + lines + " lines)");
            }
        }
        assertTrue("100% of .java files under src/main/java must be strictly < 1,000 lines, violations: " + violations,
                violations.isEmpty());
    }

    @Test
    public void testNetHelperIpv4ParsingAndStreamPortProfileGeometry() {
        assertEquals(0x0A909001L, NetHelper.parseIpv4ToLong("10.144.144.1"));
        assertEquals("10.144.144.1", NetHelper.normalizeUnicastIpv4(" 10.144.144.1/24 "));
        assertNull("Loopback IPv4 must be rejected as unicast peer target",
                NetHelper.normalizeUnicastIpv4("127.0.0.2"));
        assertNull("Unspecified IPv4 must be rejected",
                NetHelper.normalizeUnicastIpv4("0.0.0.0"));
        assertNull("Multicast IPv4 must be rejected",
                NetHelper.normalizeUnicastIpv4("224.0.0.251"));
        assertEquals("a1b200ff", NetHelper.bytesToHex(new byte[]{(byte) 0xA1, (byte) 0xB2, 0x00, (byte) 0xFF}, false));
        assertEquals("A1B200FF", NetHelper.bytesToHex(new byte[]{(byte) 0xA1, (byte) 0xB2, 0x00, (byte) 0xFF}, true));

        assertEquals(47990, StreamPortProfile.deriveWebUiPort(47989));
        assertEquals(48990, StreamPortProfile.deriveWebUiPort(48989));
        assertEquals(48010, StreamPortProfile.deriveRtspPort(47989));
        assertTrue(StreamPortProfile.tcpForwardPorts(47989, 47984).containsAll(
                Arrays.asList(47984, 47989, 47990, 48010)));
        assertTrue(StreamPortProfile.udpStreamPorts(47989).containsAll(
                Arrays.asList(47998, 47999, 48000, 48002, 48010)));
    }

    @Test
    public void testPeerPipeCompiledPlanStripsLoopbackUnspecifiedAndSelfListenBootstrapPeers() {
        EasyTierConfig base = EasyTierConfig.defaults();
        EasyTierConfig cfg = new EasyTierConfig(
                true,
                base.instanceName,
                base.instanceId,
                "artemis-mesh",
                "TopSecretKey777",
                "phone-node",
                true,
                base.publicServerUrl,
                Arrays.asList(
                        "tcp://127.0.0.1:11010",
                        "udp://127.26.144.1:11010",
                        "tcp://0.0.0.0:11010",
                        "udp://[::1]:11010",
                        "udp://[::ffff:127.0.0.1]:11010",
                        "udp://[64:ff9b::7f00:1]:11010",
                        "tcp://localhost:11010",
                        "tcp://phone-node:11010",
                        "udp://192.168.50.88:11010",
                        "udp://192.168.50.88:22020",
                        "udp://203.0.113.10:11010"
                ),
                11010,
                true,
                false,
                true,
                true,
                true,
                false,
                true
        );

        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(
                cfg,
                false,
                Collections.singleton("192.168.50.88")
        );

        assertEquals("All 9 loopback/unspecified/NAT64/self-listen peer URIs must be stripped",
                9, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                        "udp://192.168.50.88:22020",
                        "udp://203.0.113.10:11010"
                ),
                plan.payload.bootstrapPeers
        );
        assertFalse("PeerPipeConfig JSON must never contain [[port_forward]] or smoltcp",
                plan.pipeConfigJson.contains("port_forward") || plan.pipeConfigJson.contains("use_smoltcp"));
        assertFalse("redactedPreview must never expose raw network_secret",
                plan.redactedPreview.contains("TopSecretKey777"));
    }

    @Test
    public void testServerInfoXmlParserSinglePassAndRawAppListPreservation() throws Exception {
        String xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>" +
                "<root status_code=\"200\" status_message=\"OK\">" +
                "<hostname>Studio-PC</hostname>" +
                "<appversion>7.1.431.0</appversion>" +
                "<GfeVersion>3.27.0.120</GfeVersion>" +
                "<uniqueid>01234567-89AB-CDEF-0123-456789ABCDEF</uniqueid>" +
                "<HttpsPort>47984</HttpsPort>" +
                "<ExternalPort>47989</ExternalPort>" +
                "<MaxLumaPixelsHEVC>1869449984</MaxLumaPixelsHEVC>" +
                "<MAC>AA:BB:CC:DD:EE:FF</MAC>" +
                "<LocalIP>192.168.1.50</LocalIP>" +
                "<ExternalIP>203.0.113.8</ExternalIP>" +
                "<PairStatus>1</PairStatus>" +
                "<currentgame>1042</currentgame>" +
                "<currentgameuuid>app-uuid-42</currentgameuuid>" +
                "<state>SUNSHINE_SERVER_BUSY</state>" +
                "<ServerCodecModeSupport>197379</ServerCodecModeSupport>" +
                "<Permission>131072</Permission>" +
                "<VirtualDisplayCapable>true</VirtualDisplayCapable>" +
                "<VirtualDisplayDriverReady>true</VirtualDisplayDriverReady>" +
                "<ServerCommand>Shutdown PC</ServerCommand>" +
                "<ServerCommand>Restart Graphics</ServerCommand>" +
                "</root>";

        ServerInfoXmlParser.Snapshot snap = ServerInfoXmlParser.parse(xml);
        ComputerDetails details = snap.toComputerDetails(47989);

        assertEquals("Studio-PC", details.name);
        assertEquals("01234567-89AB-CDEF-0123-456789ABCDEF", details.uuid);
        assertEquals(PairingManager.PairState.PAIRED, details.pairState);
        assertEquals(1042, details.runningGameId);
        assertEquals("app-uuid-42", details.runningGameUUID);
        assertTrue(details.vDisplaySupported);
        assertTrue(details.vDisplayDriverReady);
        assertTrue(snap.supports4K());
        assertEquals(Arrays.asList("Shutdown PC", "Restart Graphics"), details.serverCommands);

        ComputerDetails existing = new ComputerDetails();
        existing.rawAppList = "<root><App><ID>1042</ID><AppTitle>Desktop</AppTitle></App></root>";
        assertNull(details.rawAppList);
        existing.update(details);
        assertEquals("<root><App><ID>1042</ID><AppTitle>Desktop</AppTitle></App></root>", existing.rawAppList);

        String errXml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>" +
                "<root status_code=\"4294967295\" status_message=\"Invalid\"/>";
        try {
            ServerInfoXmlParser.parse(errXml);
            fail("Expected HostHttpResponseException for 4294967295 Invalid");
        } catch (HostHttpResponseException ex) {
            assertEquals(418, ex.getErrorCode());
        }
    }

    @Test
    public void testKeyConfigHelperStaticLookupParity() {
        assertEquals((short) KeyMapper.VK_ESCAPE, KeyConfigHelper.parseVkKeyCode("VK_ESCAPE"));
        assertEquals((short) KeyMapper.VK_LWIN, KeyConfigHelper.parseVkKeyCode("VK_LWIN"));
        assertEquals((short) KeyMapper.VK_F12, KeyConfigHelper.parseVkKeyCode("VK_F12"));
        assertEquals((short) 0x5B, KeyConfigHelper.parseVkKeyCode("0x5B"));

        short[] combo = KeyConfigHelper.parseVkKeyCodes(Arrays.asList("VK_LCONTROL", "VK_LSHIFT", "VK_ESCAPE"));
        assertEquals(3, combo.length);
        assertEquals((short) KeyMapper.VK_LCONTROL, combo[0]);
        assertEquals((short) KeyMapper.VK_LSHIFT, combo[1]);
        assertEquals((short) KeyMapper.VK_ESCAPE, combo[2]);
    }

    @Test
    public void testUiXmlContractsForFloatingBallAndSidebarFocus() throws Exception {
        File gameLayout = resolveModuleFile("src/main/res/layout/activity_game.xml");
        String gameXml = new String(Files.readAllBytes(gameLayout.toPath()), StandardCharsets.UTF_8);
        assertTrue("Floating ball must declare real 56dp touch width", gameXml.contains("android:layout_width=\"56dp\""));
        assertTrue("Floating ball must declare real 64dp touch height", gameXml.contains("android:layout_height=\"64dp\""));
        assertTrue("Floating ball must use inset hit-target drawable", gameXml.contains("@drawable/sidebar_bg_ball_hit_target"));
        assertTrue("HUD must enable tabular numeric fontFeatureSettings", gameXml.contains("android:fontFeatureSettings=\"tnum\""));

        File drawerLayout = resolveModuleFile("src/main/res/layout/sidebar_drawer_overlay.xml");
        Document drawerDoc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(drawerLayout);
        NodeList linearLayouts = drawerDoc.getElementsByTagName("LinearLayout");
        boolean foundSheet = false;
        for (int i = 0; i < linearLayouts.getLength(); i++) {
            Element el = (Element) linearLayouts.item(i);
            if ("@+id/sidebarSheet".equals(el.getAttribute("android:id"))) {
                foundSheet = true;
                assertNotEqualsFocusTrue(el);
            }
        }
        assertTrue("sidebarSheet container must exist", foundSheet);
    }

    @Test
    public void testFloatingBallRealHitBoxZeroRelayoutDragAndStealthHandleAntiLockout() {
        Context base = ApplicationProvider.getApplicationContext();
        Context ctx = new androidx.appcompat.view.ContextThemeWrapper(base,
                androidx.appcompat.R.style.Theme_AppCompat);

        AtomicInteger parentRequestLayoutCount = new AtomicInteger(0);
        FrameLayout root = new FrameLayout(ctx) {
            @Override
            public void requestLayout() {
                parentRequestLayoutCount.incrementAndGet();
                super.requestLayout();
            }
        };
        ImageButton ball = new ImageButton(ctx);
        root.addView(ball, new FrameLayout.LayoutParams(
                dp(ctx, 56),
                dp(ctx, 64)
        ));

        AtomicBoolean hasBackMenuTrigger = new AtomicBoolean(true);
        AtomicInteger tapCount = new AtomicInteger(0);
        FloatingBallController controller = new FloatingBallController(
                ball,
                true,
                tapCount::incrementAndGet,
                () -> false,
                hasBackMenuTrigger::get
        );

        root.measure(
                View.MeasureSpec.makeMeasureSpec(1920, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY)
        );
        root.layout(0, 0, 1920, 1080);

        assertNull("Parent must never rely on fragile single-TouchDelegate hack", root.getTouchDelegate());
        assertEquals(dp(ctx, 56), ball.getLayoutParams().width);
        assertEquals(dp(ctx, 64), ball.getLayoutParams().height);
        assertEquals(View.VISIBLE, ball.getVisibility());

        long downTime = SystemClock.uptimeMillis();
        MotionEvent down = MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, 1880f, 360f, 0);
        assertTrue(ball.dispatchTouchEvent(down));
        down.recycle();

        int layoutsBeforeDrag = parentRequestLayoutCount.get();
        MotionEvent move = MotionEvent.obtain(downTime, downTime + 16L, MotionEvent.ACTION_MOVE, 1200f, 520f, 0);
        assertTrue(ball.dispatchTouchEvent(move));
        move.recycle();
        assertEquals("120Hz drag ACTION_MOVE must drive GPU translationX/Y with zero requestLayout() calls",
                layoutsBeforeDrag, parentRequestLayoutCount.get());
        assertTrue("Floating ball must translate horizontally during drag", ball.getTranslationX() != 0f);

        MotionEvent cancel = MotionEvent.obtain(downTime, downTime + 32L, MotionEvent.ACTION_CANCEL, 1200f, 520f, 0);
        ball.dispatchTouchEvent(cancel);
        cancel.recycle();

        hasBackMenuTrigger.set(true);
        controller.setUserEnabled(false);
        assertFalse(controller.isUserEnabled());
        assertFalse("Stealth handle must stay inactive when Back-key menu trigger is available",
                controller.isStealthHandleActive());

        hasBackMenuTrigger.set(false);
        controller.refreshPolicyState();
        assertTrue("Anti-lockout Stealth Edge Handle must activate when no alternative menu trigger exists",
                controller.isStealthHandleActive());
        assertEquals("Stealth Edge Handle must remain visible so user can never be locked out of sidebar",
                View.VISIBLE, ball.getVisibility());

        controller.destroy();
    }

    private static void assertNotEqualsFocusTrue(Element el) {
        assertFalse("sidebarSheet container must not trap D-pad focus with android:focusable=\"true\"",
                "true".equalsIgnoreCase(el.getAttribute("android:focusable")));
    }
}
