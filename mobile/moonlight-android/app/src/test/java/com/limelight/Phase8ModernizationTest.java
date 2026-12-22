package com.limelight;

import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.binding.video.VideoPerfHudFormatter;
import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.DiagnosticReportBuilder;
import com.limelight.diagnostics.LogLevel;
import com.limelight.diagnostics.LogSanitizer;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.easytier.EasyTierPeerInspector;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.easytier.HostBindingRecord;
import com.limelight.easytier.JsonNullSafe;
import com.limelight.easytier.EasyTierTextSanitizer;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.w3c.dom.Document;
import org.w3c.dom.Element;
import org.w3c.dom.NodeList;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.EnumSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

import javax.xml.parsers.DocumentBuilderFactory;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

public class Phase8ModernizationTest {

    private final AtomicLong fakeEpochMs = new AtomicLong(1_765_000_000_000L);
    private final AtomicLong fakeMonoNs = new AtomicLong(1_000_000_000L);

    @Before
    public void setUp() {
        LogSanitizer.clearActiveSecrets();
        DiagnosticLogManager mgr = DiagnosticLogManager.getInstance();
        mgr.setClocksForTest(fakeEpochMs::get, fakeMonoNs::get, false);
        mgr.resetForTest();
    }

    @After
    public void tearDown() {
        LogSanitizer.clearActiveSecrets();
        DiagnosticLogManager.getInstance().resetForTest();
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        if (direct.exists()) {
            return direct;
        }
        return new File(moduleRelativePath);
    }

    @Test
    public void testDiagnosticLogFormatSecretRedactionAndTokenBucketRateLimiter() {
        LogSanitizer.registerActiveSecret("MyUltraSecretMeshKey99");
        DiagnosticLogManager mgr = DiagnosticLogManager.getInstance();

        IllegalStateException cause = new IllegalStateException("network_secret = \"MyUltraSecretMeshKey99\" failed");
        mgr.log(
                LogLevel.ERROR,
                LogSubsystem.EASYTIER,
                "et_toml_parse_err",
                "Failed loading rtspenc://alice:MyUltraSecretMeshKey99@10.144.144.1:48010/stream?rikey=ABCDEF0123456789",
                cause,
                false
        );

        List<DiagnosticLogManager.LogEntry> entries = mgr.snapshotRecent(10, LogSubsystem.EASYTIER);
        assertEquals(1, entries.size());
        String formatted = entries.get(0).formattedLine;
        assertTrue(formatted.contains("[ERROR][EASYTIER][ET_TOML_PARSE_ERR]"));
        assertTrue(formatted.contains("| thread="));
        assertTrue(formatted.contains("| err=IllegalStateException:"));
        assertFalse("Active literal secret must never appear in diagnostic output",
                formatted.contains("MyUltraSecretMeshKey99"));
        assertFalse("Moonlight rikey query secret must be redacted",
                formatted.contains("ABCDEF0123456789"));
        assertFalse("RTSP userinfo password must be redacted",
                formatted.contains("alice:"));

        mgr.resetForTest();
        for (int i = 0; i < 7; i++) {
            mgr.log(LogLevel.WARN, LogSubsystem.AUDIO, "AUDIO_WRITE_ERROR", "write err #" + i, null, true);
            fakeMonoNs.addAndGet(TimeUnit.MILLISECONDS.toNanos(100));
        }
        List<DiagnosticLogManager.LogEntry> burst = mgr.snapshotRecent(20, LogSubsystem.AUDIO);
        assertEquals("Rate limiter must emit at most 3 burst events per 10s window", 3, burst.size());

        fakeMonoNs.addAndGet(TimeUnit.SECONDS.toNanos(11));
        mgr.log(LogLevel.WARN, LogSubsystem.AUDIO, "AUDIO_WRITE_ERROR", "write err after window", null, true);
        List<DiagnosticLogManager.LogEntry> afterWindow = mgr.snapshotRecent(20, LogSubsystem.AUDIO);
        assertEquals(4, afterWindow.size());
        assertTrue("Post-window entry must report suppressed count",
                afterWindow.get(3).formattedLine.contains("(+4 suppressed)"));
    }

    @Test
    public void testRateKeyBucketIsolationEscapedQuotesAndSecretRotation() {
        DiagnosticLogManager mgr = DiagnosticLogManager.getInstance();

        for (int i = 0; i < 5; i++) {
            mgr.log(LogLevel.WARN, LogSubsystem.EASYTIER, "ET_PEER_TIMEOUT", "peer_1", "timeout peer 1", null, true);
        }
        mgr.log(LogLevel.WARN, LogSubsystem.EASYTIER, "ET_PEER_TIMEOUT", "peer_2", "timeout peer 2", null, true);
        List<DiagnosticLogManager.LogEntry> entries = mgr.snapshotRecent(20, LogSubsystem.EASYTIER);
        assertEquals("peer_2 must have its own token bucket even when peer_1 is throttled", 4, entries.size());
        assertEquals("ET_PEER_TIMEOUT", entries.get(3).code);
        assertTrue(entries.get(3).formattedLine.contains("[WARN][EASYTIER][ET_PEER_TIMEOUT]"));
        assertFalse(entries.get(3).formattedLine.contains("[PEER_2]"));

        LogSanitizer.registerActiveSecret("sec123");
        LogSanitizer.registerActiveSecret("sec123456");
        assertEquals("key=[REDACTED]", LogSanitizer.sanitize("key=sec123456"));

        String escapedSecretOut = LogSanitizer.sanitize("network_secret = \"alpha\\\"betaSecret\" and password = \"\"\"multi\nline\npwd\"\"\"");
        assertFalse(escapedSecretOut.contains("betaSecret"));
        assertFalse(escapedSecretOut.contains("multi\nline\npwd"));

        LogSanitizer.replaceActiveSecret("NewQuote\"Secret88");
        assertFalse(LogSanitizer.sanitize("raw=NewQuote\"Secret88 toml=NewQuote\\\"Secret88").contains("Secret88"));
    }

    @Test
    public void testDiagnosticLogManagerMultiThreadConcurrencyAndReportBuilder() throws Exception {
        final DiagnosticLogManager mgr = DiagnosticLogManager.getInstance();
        final int threads = 8;
        final int logsPerThread = 120;
        final CountDownLatch startGate = new CountDownLatch(1);
        final CountDownLatch doneGate = new CountDownLatch(threads);

        for (int t = 0; t < threads; t++) {
            final int tid = t;
            new Thread(() -> {
                try {
                    startGate.await();
                    for (int i = 0; i < logsPerThread; i++) {
                        LogSubsystem sub = (tid % 2 == 0) ? LogSubsystem.EASYTIER : LogSubsystem.VIDEO_CODEC;
                        mgr.log(LogLevel.INFO, sub, "CONCURRENT_EVT", "t=" + tid + " i=" + i, null, false);
                    }
                } catch (InterruptedException ignored) {
                    Thread.currentThread().interrupt();
                } finally {
                    doneGate.countDown();
                }
            }).start();
        }
        startGate.countDown();
        assertTrue(doneGate.await(10, TimeUnit.SECONDS));

        List<DiagnosticLogManager.LogEntry> allRecent = mgr.snapshotRecent(DiagnosticLogManager.RING_CAPACITY, (LogSubsystem) null);
        assertEquals(DiagnosticLogManager.RING_CAPACITY, allRecent.size());
        for (int i = 1; i < allRecent.size(); i++) {
            assertEquals("Ring buffer sequence must be strictly contiguous without torn writes",
                    allRecent.get(i - 1).seq + 1L, allRecent.get(i).seq);
        }

        DiagnosticReportBuilder rb = new DiagnosticReportBuilder();
        rb.section("Header")
          .addField("ValidKey", "ok")
          .addField("EmptyKey", "")
          .addField("NullStringKey", "null");
        rb.appendRecentLogs("Filtered", mgr, EnumSet.of(LogSubsystem.EASYTIER), 5);
        String report = rb.build();
        assertTrue(report.contains("ValidKey: ok"));
        assertFalse(report.contains("EmptyKey"));
        assertFalse(report.contains("NullStringKey"));
        assertTrue(report.contains("[Filtered]"));
        assertFalse(report.contains("[VIDEO_CODEC]"));
    }

    @Test
    public void testEasyTierInputNormalizerFullWidthSchemesIpv6NbspAndCidrPort() {
        String messyPeers = "\u200B203。0。113。10：11010，\n"
                + "  public.easytier.cn ； "
                + "wg://wg.example.com，"
                + "quic://quic.example.com，"
                + "ws://relay.example.com，"
                + "wss://secure.example.com/path，"
                + "txt://_easytier.example.com，"
                + "srv://mesh.example.com，"
                + "【2001:db8::88】：11015，"
                + "2001:db8::99，"
                + "udp://203.0.113.10:99999，"
                + "udp://203.0.113.10:11010";

        List<String> normalized = EasyTierInputNormalizer.normalizePeerUriList(messyPeers, "udp");
        assertEquals(Arrays.asList(
                "udp://203.0.113.10:11010",
                "udp://public.easytier.cn:11010",
                "wg://wg.example.com:11011",
                "quic://quic.example.com:11012",
                "ws://relay.example.com",
                "wss://secure.example.com/path",
                "txt://_easytier.example.com",
                "srv://mesh.example.com",
                "udp://[2001:db8::88]:11015",
                "udp://[2001:db8::99]:11010"
        ), normalized);

        EasyTierInputNormalizer.ParsedHostEndpoint cidrPortHost = EasyTierInputNormalizer.parseHostEndpoint(
                "\u00A010｡ 144 . 144 . 1/24：48989\u202F", 47989);
        assertNotNull(cidrPortHost);
        assertEquals("10.144.144.1", cidrPortHost.host);
        assertEquals(48989, cidrPortHost.port);

        EasyTierInputNormalizer.ParsedHostEndpoint etHost = EasyTierInputNormalizer.parseHostEndpoint(
                "Et://10。144。144。8：48989？net＝home＆sec＝123", 47989);
        assertNotNull(etHost);
        assertTrue(etHost.explicitEtScheme);
        assertEquals("10.144.144.8", etHost.host);
        assertEquals(48989, etHost.port);
        assertEquals("home", etHost.getQueryParam("net"));

        EasyTierInputNormalizer.ParsedHostEndpoint v6DefaultPort =
                EasyTierInputNormalizer.parseHostEndpoint("2001:db8::abcd", 47989);
        assertNotNull(v6DefaultPort);
        assertEquals("2001:db8::abcd", v6DefaultPort.host);
        assertEquals(47989, v6DefaultPort.port);

        EasyTierInputNormalizer.ParsedHostEndpoint v6CustomPort =
                EasyTierInputNormalizer.parseHostEndpoint("【2001:db8::abcd】：48000", 47989);
        assertNotNull(v6CustomPort);
        assertEquals("2001:db8::abcd", v6CustomPort.host);
        assertEquals(48000, v6CustomPort.port);

        assertNull("Out-of-range port 70000 must be rejected",
                EasyTierInputNormalizer.parseHostEndpoint("192.168.1.5:70000", 47989));

        assertEquals("10.144.144.5/24",
                EasyTierInputNormalizer.normalizeStaticVirtualIpv4Cidr(" 10。144。144。5 "));
        assertEquals("10.144.144.5/16",
                EasyTierInputNormalizer.normalizeStaticVirtualIpv4Cidr("10.144.144.5／16"));
        assertNull("Loopback 127.x must never be accepted as EasyTier virtual IP",
                EasyTierInputNormalizer.normalizeUnicastIpv4("127.0.0.1"));
    }

    @Test
    public void testPeerPipeConfigGsonEscapesDeduplicationAndSecretRedaction() {
        assertEquals("bell\\u0007end", EasyTierTextSanitizer.escapeString("bell\u0007end"));

        EasyTierConfig cfg = new EasyTierConfig(
                true,
                "vvremote-easytier",
                "11111111-2222-3333-4444-555555555555",
                "mesh-alpha",
                "TopSecretKey42\"\\quote",
                "phone-node",
                false,
                "",
                Arrays.asList(
                        "udp://203.0.113.10:11010",
                        "udp://203.0.113.10:11010",
                        "tcp://198.51.100.8:11010"
                ),
                11010,
                false,
                false,
                true,
                true,
                true,
                true,
                true
        );

        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false);
        JsonObject exactObj = JsonParser.parseString(plan.pipeConfigJson).getAsJsonObject();

        assertEquals("vvremote-easytier", exactObj.get("instance_name").getAsString());
        assertEquals("phone-node", exactObj.get("hostname").getAsString());
        assertEquals("mesh-alpha", exactObj.get("network_name").getAsString());
        assertEquals("TopSecretKey42\"\\quote", exactObj.get("network_secret").getAsString());
        assertEquals(11010, exactObj.get("listen_port").getAsInt());
        assertFalse(exactObj.get("enable_ipv6").getAsBoolean());
        assertTrue(exactObj.get("strict_p2p_only").getAsBoolean());

        JsonArray peers = exactObj.getAsJsonArray("bootstrap_peers");
        assertEquals("Duplicate bootstrap peer URIs must be deduplicated cleanly", 2, peers.size());
        assertEquals("udp://203.0.113.10:11010", peers.get(0).getAsString());
        assertEquals("tcp://198.51.100.8:11010", peers.get(1).getAsString());

        assertFalse("Redacted preview must mask network_secret", plan.redactedPreview.contains("TopSecretKey42"));
        JsonObject previewObj = JsonParser.parseString(plan.redactedPreview).getAsJsonObject();
        assertEquals("***", previewObj.get("network_secret").getAsString());

        assertFalse(plan.pipeConfigJson.contains("use_smoltcp"));
        assertFalse(plan.pipeConfigJson.contains("enable_kcp_proxy"));
        assertFalse(plan.pipeConfigJson.contains("port_forward"));
    }

    @Test
    public void testJsonNullSafePeerInspectorProstUuidAndHostBindingRecord() {
        String rawJson = "{\n"
                + "  \"11111111-2222-3333-4444-555555555555\": {\n"
                + "    \"running\": true,\n"
                + "    \"error_msg\": null,\n"
                + "    \"my_node_info\": {\n"
                + "      \"hostname\": \"artemis-phone\",\n"
                + "      \"virtual_ipv4\": {\n"
                + "        \"address\": { \"addr\": 177246210 },\n"
                + "        \"network_length\": 24\n"
                + "      },\n"
                + "      \"stun_info\": { \"udp_nat_type\": 3 }\n"
                + "    },\n"
                + "    \"routes\": [\n"
                + "      {\n"
                + "        \"peer_id\": 3758096385,\n"
                + "        \"hostname\": \"sunshine-pc\",\n"
                + "        \"ipv4_addr\": \"10.144.144.1/24\",\n"
                + "        \"cost\": 1,\n"
                + "        \"path_latency\": 4\n"
                + "      },\n"
                + "      {\n"
                + "        \"peer_id\": 42,\n"
                + "        \"hostname\": \"unmeasured-peer\",\n"
                + "        \"ipv4_addr\": \"10.144.144.9/24\",\n"
                + "        \"cost\": 2,\n"
                + "        \"path_latency\": 0\n"
                + "      }\n"
                + "    ],\n"
                + "    \"peer_route_pairs\": [\n"
                + "      {\n"
                + "        \"route\": {\n"
                + "          \"peer_id\": 3758096385,\n"
                + "          \"hostname\": \"sunshine-pc\",\n"
                + "          \"ipv4_addr\": \"10.144.144.1/24\",\n"
                + "          \"cost\": 1\n"
                + "        },\n"
                + "        \"peer\": {\n"
                + "          \"peer_id\": 3758096385,\n"
                + "          \"default_conn_id\": { \"part1\": 101, \"part2\": 202, \"part3\": 303, \"part4\": 404 },\n"
                + "          \"conns\": [\n"
                + "            {\n"
                + "              \"conn_id\": { \"part1\": 101, \"part2\": 202, \"part3\": 303, \"part4\": 404 },\n"
                + "              \"tunnel\": { \"tunnel_type\": \"udp\" },\n"
                + "              \"stats\": { \"latency_us\": 3600 },\n"
                + "              \"loss_rate\": 0.015\n"
                + "            }\n"
                + "          ]\n"
                + "        }\n"
                + "      },\n"
                + "      {\n"
                + "        \"route\": {\n"
                + "          \"peer_id\": 42,\n"
                + "          \"hostname\": \"unmeasured-peer\",\n"
                + "          \"ipv4_addr\": \"10.144.144.9/24\",\n"
                + "          \"cost\": 2,\n"
                + "          \"path_latency\": 0\n"
                + "        }\n"
                + "      }\n"
                + "    ]\n"
                + "  }\n"
                + "}";

        EasyTierPeerInspector.NetworkSnapshot snap =
                EasyTierPeerInspector.parse(rawJson, "vvremote-easytier");
        assertTrue(snap.running);
        assertEquals("Explicit JSON null error_msg must NOT become string \"null\"", "", snap.errorMsg);
        assertEquals("10.144.144.2", snap.localVirtualIpv4);
        assertEquals("FullCone", snap.stunNatType);
        assertEquals(2, snap.peers.size());

        EasyTierPeerInspector.PeerSnapshot peer = snap.peers.get(0);
        assertEquals(1, peer.cost);
        assertEquals("sunshine-pc", peer.hostname);
        assertEquals("10.144.144.1", peer.virtualIpv4);
        assertTrue(peer.directP2p);
        assertEquals("udp", peer.tunnelProto);
        assertEquals(3.6, peer.latencyMs, 0.05);
        assertEquals(1.5, peer.lossRatePct, 0.05);

        EasyTierPeerInspector.PeerSnapshot unmeasured = snap.peers.get(1);
        assertEquals("Zero path_latency must report -1 (N/A) rather than fake 0.0 ms",
                -1.0, unmeasured.latencyMs, 0.001);

        HostBindingRecord active = HostBindingRecord.active("10.144.144.1", 47989, 47984);
        HostBindingRecord decoded = HostBindingRecord.decode(active.encodeJson());
        assertNotNull(decoded);
        assertTrue(decoded.isActive());
        assertEquals("10.144.144.1", decoded.virtualIp);
        assertEquals(47989, decoded.baseHttpPort);
        assertEquals(47984, decoded.httpsPort);

        HostBindingRecord cleared = HostBindingRecord.decode(HostBindingRecord.clearedTombstone().encodeJson());
        assertNotNull(cleared);
        assertTrue(cleared.cleared);
        assertFalse(cleared.isActive());

        JsonObject nullObj = JsonParser.parseString("{\"msg\": null, \"ok\": \"yes\"}").getAsJsonObject();
        assertNull(JsonNullSafe.optNullableString(nullObj, "msg"));
        assertEquals("", JsonNullSafe.optCleanString(nullObj, "msg", ""));
        assertEquals("yes", JsonNullSafe.optCleanString(nullObj, "ok", ""));
    }

    @Test
    public void testVideoPerfHudFormatterZeroDivisionRttSentinelAndLocaleDeterminism() {
        assertEquals(0f, VideoPerfHudFormatter.safeDivide(0f, 0f), 0.0001f);
        assertEquals(0f, VideoPerfHudFormatter.safeDivide(100f, 0f), 0.0001f);
        assertEquals(0f, VideoPerfHudFormatter.safeDivide(Float.NaN, 10f), 0.0001f);
        assertEquals(0f, VideoPerfHudFormatter.sanitizeFinite(Float.POSITIVE_INFINITY), 0.0001f);

        assertEquals(0, VideoPerfHudFormatter.unpackRttMs(-1L));
        assertEquals(0, VideoPerfHudFormatter.unpackRttVarMs(-1L));
        long packedRtt = (28L << 32) | 5L;
        assertEquals(28, VideoPerfHudFormatter.unpackRttMs(packedRtt));
        assertEquals(5, VideoPerfHudFormatter.unpackRttVarMs(packedRtt));

        Locale previous = Locale.getDefault();
        try {
            Locale.setDefault(Locale.FRANCE);
            assertEquals("512.00K/s", VideoPerfHudFormatter.formatBandwidthRate(1024L, 1024L + 512L * 1024L));
            assertEquals("1.50M/s", VideoPerfHudFormatter.formatBandwidthRate(1024L, 1024L + Math.round(1.5 * 1024 * 1024)));
            assertNull(VideoPerfHudFormatter.formatBandwidthRate(0L, 2048L));
            assertNull(VideoPerfHudFormatter.formatBandwidthRate(4096L, 2048L));
        } finally {
            Locale.setDefault(previous);
        }
    }

    @Test
    public void testBilingualFormatSpecifiersAndModularClassSizeCeiling() throws Exception {
        assertXmlFormatSpecifiersMatch(
                resolveModuleFile("src/main/res/values/easytier_strings.xml"),
                resolveModuleFile("src/main/res/values-zh-rCN/easytier_strings.xml")
        );
        assertXmlFormatSpecifiersMatch(
                resolveModuleFile("src/main/res/values/sidebar_strings.xml"),
                resolveModuleFile("src/main/res/values-zh-rCN/sidebar_strings.xml")
        );

        List<String> modularFiles = Arrays.asList(
                "src/main/java/com/easytier/jni/EasyTierJNI.java",
                "src/main/java/com/limelight/diagnostics/DiagnosticLogManager.java",
                "src/main/java/com/limelight/diagnostics/LogSanitizer.java",
                "src/main/java/com/limelight/diagnostics/CrashBreadcrumbInstaller.java",
                "src/main/java/com/limelight/diagnostics/StartupCircuitBreaker.java",
                "src/main/java/com/limelight/diagnostics/DiagnosticReportBuilder.java",
                "src/main/java/com/limelight/easytier/EasyTierConfig.java",
                "src/main/java/com/limelight/easytier/EasyTierInputNormalizer.java",
                "src/main/java/com/limelight/easytier/EasyTierTextSanitizer.java",
                "src/main/java/com/limelight/easytier/EasyTierTomlBuilder.java",
                "src/main/java/com/limelight/easytier/EasyTierPeerInspector.java",
                "src/main/java/com/limelight/easytier/EasyTierController.java",
                "src/main/java/com/limelight/easytier/EasyTierSettingsActivity.java",
                "src/main/java/com/limelight/easytier/EasyTierPollHelper.java",
                "src/main/java/com/limelight/easytier/EasyTierDiagnosticContributor.java",
                "src/main/java/com/limelight/computers/ComputerManagerService.java",
                "src/main/java/com/limelight/PcView.java",
                "src/main/java/com/limelight/profiles/DeviceStreamSettings.java",
                "src/main/java/com/limelight/profiles/ProfilesManager.java",
                "src/main/java/com/limelight/DebugInfoActivity.java",
                "src/main/java/com/limelight/nvstream/NvConnection.java",
                "src/main/java/com/limelight/preferences/StreamSettings.java",
                "src/main/java/com/limelight/preferences/StreamSettingsFragment.java",
                "src/main/java/com/limelight/StreamKeepAliveService.java",
                "src/main/java/com/limelight/binding/video/VideoPerfHudFormatter.java",
                "src/main/java/com/limelight/binding/video/SnapdragonPerfHintController.java",
                "src/main/java/com/limelight/binding/audio/AndroidAudioRenderer.java",
                "src/main/java/com/limelight/ui/sidebar/QuickSidebarDrawer.java",
                "src/main/java/com/limelight/ui/sidebar/FloatingBallController.java",
                "src/main/java/com/limelight/ui/sidebar/SidebarShortcutsPanel.java",
                "src/main/java/com/limelight/utils/SafeServiceBinder.java",
                "src/main/res/xml/easytier_preferences.xml",
                "src/main/res/xml/preferences.xml"
        );
        for (String rel : modularFiles) {
            File f = resolveModuleFile(rel);
            assertTrue("Expected file must exist: " + rel, f.exists());
            long lines = Files.lines(f.toPath(), StandardCharsets.UTF_8).count();
            assertTrue("File must stay strictly < 1000 lines (" + rel + " has " + lines + ")", lines < 1000L);
        }
    }

    private static void assertXmlFormatSpecifiersMatch(File enXml, File zhXml) throws Exception {
        Map<String, List<String>> enSpecs = parseXmlFormatSpecifiers(enXml);
        Map<String, List<String>> zhSpecs = parseXmlFormatSpecifiers(zhXml);
        assertEquals("Bilingual XML string keys must match exactly for " + enXml.getName(),
                enSpecs.keySet(), zhSpecs.keySet());
        for (Map.Entry<String, List<String>> entry : enSpecs.entrySet()) {
            assertEquals("Format specifiers mismatch for key '" + entry.getKey() + "' in " + zhXml.getPath(),
                    entry.getValue(), zhSpecs.get(entry.getKey()));
        }
    }

    private static Map<String, List<String>> parseXmlFormatSpecifiers(File xmlFile) throws Exception {
        Pattern specPattern = Pattern.compile("%(\\d+\\$)?[-#+ 0,(]*\\d*(\\.\\d+)?[a-zA-Z%]");
        Document doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(xmlFile);
        NodeList nodes = doc.getElementsByTagName("string");
        Map<String, List<String>> out = new LinkedHashMap<>();
        for (int i = 0; i < nodes.getLength(); i++) {
            Element el = (Element) nodes.item(i);
            if ("false".equals(el.getAttribute("translatable"))) {
                continue;
            }
            String key = el.getAttribute("name");
            List<String> specs = new ArrayList<>();
            if (!"false".equals(el.getAttribute("formatted"))) {
                Matcher m = specPattern.matcher(el.getTextContent());
                while (m.find()) {
                    String tok = m.group();
                    if (!"%%".equals(tok)) {
                        specs.add(tok);
                    }
                }
                Collections.sort(specs);
            }
            out.put(key, specs);
        }
        return out;
    }
}
