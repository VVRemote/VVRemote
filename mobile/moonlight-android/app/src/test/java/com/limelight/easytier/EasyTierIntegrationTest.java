package com.limelight.easytier;

import com.easytier.jni.EasyTierJNI;
import com.google.gson.JsonArray;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.Test;
import org.w3c.dom.Document;
import org.w3c.dom.Element;
import org.w3c.dom.NodeList;

import java.io.File;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

import javax.xml.parsers.DocumentBuilderFactory;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

public class EasyTierIntegrationTest {

    @Test
    public void testUnifiedDefaultsMatchSpecification() {
        EasyTierConfig defaults = EasyTierConfig.defaults();
        assertTrue(defaults.enableIpv6);
        assertFalse(defaults.enableUpnp);
        assertTrue(defaults.needP2p);
        assertTrue(defaults.symHolePunching);
        assertTrue(defaults.latencyFirst);
        assertFalse(defaults.strictP2pOnly);
        assertTrue(defaults.autoDiscoverPeers);
        assertEquals(0, defaults.listenPort);
        assertEquals(1312, defaults.optimalStreamPacketSize());
        assertTrue(EasyTierConfig.isOfficialServer(EasyTierConfig.DEFAULT_PUBLIC_SERVER));
        String seedHost = EasyTierConfig.DEFAULT_PUBLIC_SERVER.replaceFirst("^\\w+://", "");
        assertTrue(EasyTierConfig.isOfficialServer("wss://" + seedHost));
        assertTrue(EasyTierConfig.isOfficialServer("udp://user@" + seedHost + "/"));
        assertFalse(defaults.isRelayAllowedForServer("wss://" + seedHost));
    }

    @Test
    public void testTomlDocumentAstEscapingAndTypedPipeJsonCompilation() {
        assertFalse("Unused TomlDocument must be removed",
                resolveModuleFile("src/main/java/com/limelight/easytier/TomlDocument.java").exists());
        assertEquals("artemis\\\"test", EasyTierTextSanitizer.escapeString("artemis\"test"));
        assertEquals("sec\\\\1", EasyTierTextSanitizer.escapeString("sec\\1"));
        assertTrue(EasyTierTextSanitizer.isSensitiveKey("network_secret"));
        assertFalse(EasyTierTextSanitizer.isSensitiveKey("network_name"));
        assertFalse(EasyTierTextSanitizer.redactUriUserInfo("tcp://user:TopSecret99@203.0.113.10:11010")
                .contains("TopSecret99"));

        EasyTierConfig cfg = EasyTierConfig.defaults();
        String pipeJson = EasyTierTomlBuilder.compilePipeJson(cfg, false);
        JsonObject parsed = JsonParser.parseString(pipeJson).getAsJsonObject();
        assertEquals(EasyTierConfig.INSTANCE_NAME, parsed.get("instance_name").getAsString());
        assertEquals(0, parsed.get("listen_port").getAsInt());
    }

    @Test
    public void testRouteAPlusPeerPipeConfigJsonP2pVsOneShotRelayZeroSmoltcp() {
        EasyTierConfig base = new EasyTierConfig(
                true,
                "vvremote-easytier",
                "11111111-2222-3333-4444-555555555555",
                "my-home-mesh",
                "my-secret\"key\\2",
                "artemis-phone",
                true,
                EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                Arrays.asList("udp://203.0.113.10:11010", "tcp://127.0.0.1:11010"),
                0,
                true,
                false,
                true,
                true,
                true,
                true,
                true
        );

        EasyTierTomlBuilder.CompiledPlan p2pPlan = EasyTierTomlBuilder.compile(base, false);
        assertEquals("Loopback peer tcp://127.0.0.1:11010 must be stripped automatically",
                1, p2pPlan.strippedLoopbackPeerCount);
        assertFalse(p2pPlan.pipeConfigJson.contains("use_smoltcp"));
        assertFalse(p2pPlan.pipeConfigJson.contains("enable_kcp_proxy"));
        assertFalse(p2pPlan.pipeConfigJson.contains("port_forward"));

        JsonObject p2pJson = JsonParser.parseString(p2pPlan.pipeConfigJson).getAsJsonObject();
        assertEquals("vvremote-easytier", p2pJson.get("instance_name").getAsString());
        assertEquals("artemis-phone", p2pJson.get("hostname").getAsString());
        assertEquals("my-home-mesh", p2pJson.get("network_name").getAsString());
        assertEquals("my-secret\"key\\2", p2pJson.get("network_secret").getAsString());
        assertEquals(0, p2pJson.get("listen_port").getAsInt());
        assertTrue(p2pJson.get("enable_ipv6").getAsBoolean());
        assertFalse(p2pJson.get("enable_upnp").getAsBoolean());
        assertTrue(p2pJson.get("need_p2p").getAsBoolean());
        assertTrue(p2pJson.get("sym_hole_punching").getAsBoolean());
        assertTrue(p2pJson.get("latency_first").getAsBoolean());
        assertTrue(p2pJson.get("strict_p2p_only").getAsBoolean());

        JsonArray peers = p2pJson.getAsJsonArray("bootstrap_peers");
        assertEquals(2, peers.size());
        assertEquals(EasyTierConfig.DEFAULT_PUBLIC_SERVER, peers.get(0).getAsString());
        assertEquals("udp://203.0.113.10:11010", peers.get(1).getAsString());

        EasyTierTomlBuilder.CompiledPlan relayPlan = EasyTierTomlBuilder.compile(base, true);
        JsonObject relayJson = JsonParser.parseString(relayPlan.pipeConfigJson).getAsJsonObject();
        assertTrue("One-shot relay permission must keep P2P discovery", relayJson.get("need_p2p").getAsBoolean());
        assertTrue("One-shot relay permission must keep direct recovery",
                relayJson.get("sym_hole_punching").getAsBoolean());
        assertFalse("One-shot relay mode must disable strict_p2p_only",
                relayJson.get("strict_p2p_only").getAsBoolean());
    }

    @Test
    public void testMultiHostLoopbackRevisionAndFallbackIsolation() {
        EasyTierLoopbackRegistry registry = new EasyTierLoopbackRegistry();
        assertFalse(registry.isManagedLoopback("127.0.0.1", false));

        EasyTierLoopbackRegistry.HostBinding hostA = registry.registerHost("10.144.144.1", 47989, 48443);
        long rev1 = registry.getRulesRevision();
        EasyTierLoopbackRegistry.HostBinding hostAUpdated = registry.registerHost("10.144.144.1", 47989, 48444);
        long rev2 = registry.getRulesRevision();

        assertNotNull(hostA);
        assertNotNull(hostAUpdated);
        assertTrue(rev2 > rev1);

        EasyTierLoopbackRegistry.HostBinding hostB = registry.registerHost("10.144.144.2", 48989, 47984);
        assertNotNull(hostB);
        assertTrue(registry.isManagedLoopback(hostA.loopbackIp, true));

        List<EasyTierLoopbackRegistry.PortForwardRule> rules = registry.buildPortForwardRules();
        assertFalse(rules.isEmpty());

        Set<String> uniqueProtoBind = new HashSet<>();
        boolean sawCustomHttps = false;
        boolean sawHostAVideoUdp = false;
        for (EasyTierLoopbackRegistry.PortForwardRule r : rules) {
            String key = r.proto + "|" + r.bindAddr;
            assertTrue(uniqueProtoBind.add(key));
            if ("tcp".equals(r.proto) && r.dstAddr.equals("10.144.144.1:48444")) {
                sawCustomHttps = true;
            }
            if ("udp".equals(r.proto) && r.dstAddr.equals("10.144.144.1:47998")) {
                sawHostAVideoUdp = true;
            }
        }
        assertTrue(sawCustomHttps);
        assertTrue(sawHostAVideoUdp);
    }

    @Test
    public void testRfc3986RtspSessionUrlHostRewrite() {
        assertEquals(
                "rtsp://127.26.144.1:48010",
                EasyTierLoopbackRegistry.rewriteRtspUrlHost("rtsp://10.144.144.1:48010", "127.26.144.1", 47989)
        );
        assertEquals(
                "rtsp://127.26.144.1?token=a:b",
                EasyTierLoopbackRegistry.rewriteRtspUrlHost("rtsp://10.144.144.1?token=a:b", "127.26.144.1", 47989)
        );
        assertEquals(
                "rtspenc://user:pass@127.26.144.1:48010/session?id=1",
                EasyTierLoopbackRegistry.rewriteRtspUrlHost("rtspenc://user:pass@192.168.1.50:48010/session?id=1", "127.26.144.1", 47989)
        );
        assertEquals(
                "rtsp://127.26.144.1:49010",
                EasyTierLoopbackRegistry.rewriteRtspUrlHost("rtsp://10.144.144.1", "127.26.144.1", 48989)
        );
        assertEquals(
                "rtsp://127.26.144.1:49010",
                EasyTierLoopbackRegistry.rewriteRtspUrlHost("rtsp://[fe80::1]:49010", "127.26.144.1", 47989)
        );
        assertNull(EasyTierLoopbackRegistry.rewriteRtspUrlHost(null, "127.26.144.1", 47989));
    }

    @Test
    public void testIpv4AndCidrNormalization() {
        assertEquals("10.144.144.1", EasyTierLoopbackRegistry.normalizeIpv4Literal(" 10.144.144.1/24 "));
        assertEquals("10.144.144.2/16", EasyTierLoopbackRegistry.normalizeIpv4Cidr("10.144.144.2/16"));
        assertEquals("10.144.144.2/24", EasyTierLoopbackRegistry.normalizeIpv4Cidr(" 10.144.144.2 "));
        assertNull(EasyTierLoopbackRegistry.normalizeIpv4Literal("127.0.0.1"));
        assertNull(EasyTierLoopbackRegistry.normalizeIpv4Literal("999.1.1.1"));
        assertNotEquals("127.0.0.1", EasyTierLoopbackRegistry.normalizeIpv4Literal("10.0.0.2"));
    }

    @Test
    public void testBackgroundKeepAliveManifestAndDeclarativeXmlContract() throws Exception {
        File manifestFile = new File("app/src/main/AndroidManifest.xml");
        if (!manifestFile.exists()) {
            manifestFile = new File("src/main/AndroidManifest.xml");
        }
        assertTrue("AndroidManifest.xml must exist", manifestFile.exists());

        DocumentBuilderFactory dbf = DocumentBuilderFactory.newInstance();
        dbf.setNamespaceAware(true);
        Document doc = dbf.newDocumentBuilder().parse(manifestFile);
        final String androidNs = "http://schemas.android.com/apk/res/android";

        Set<String> permissions = new HashSet<>();
        NodeList permNodes = doc.getElementsByTagName("uses-permission");
        for (int i = 0; i < permNodes.getLength(); i++) {
            Element el = (Element) permNodes.item(i);
            permissions.add(el.getAttributeNS(androidNs, "name"));
        }
        assertTrue(permissions.contains("android.permission.FOREGROUND_SERVICE"));
        assertTrue(permissions.contains("android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK"));

        boolean foundGame = false;
        NodeList activities = doc.getElementsByTagName("activity");
        for (int i = 0; i < activities.getLength(); i++) {
            Element act = (Element) activities.item(i);
            if (".Game".equals(act.getAttributeNS(androidNs, "name"))) {
                foundGame = true;
                assertNotEquals("true", act.getAttributeNS(androidNs, "noHistory"));
                assertNotEquals("true", act.getAttributeNS(androidNs, "excludeFromRecents"));
                assertEquals("singleTask", act.getAttributeNS(androidNs, "launchMode"));
            }
        }
        assertTrue(foundGame);

        boolean foundKeepAliveService = false;
        NodeList services = doc.getElementsByTagName("service");
        for (int i = 0; i < services.getLength(); i++) {
            Element svc = (Element) services.item(i);
            if (".StreamKeepAliveService".equals(svc.getAttributeNS(androidNs, "name"))) {
                foundKeepAliveService = true;
                assertEquals("false", svc.getAttributeNS(androidNs, "exported"));
                assertEquals("mediaPlayback", svc.getAttributeNS(androidNs, "foregroundServiceType"));
            }
        }
        assertTrue(foundKeepAliveService);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        if (direct.exists()) {
            return direct;
        }
        return new File(moduleRelativePath);
    }

    @Test
    public void testKeepAlivePreferencesAndBilingualResourceParity() throws Exception {
        File prefXml = resolveModuleFile("src/main/res/xml/preferences.xml");
        assertTrue("preferences.xml must exist", prefXml.exists());
        Document prefDoc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(prefXml);
        NodeList checkBoxes = prefDoc.getElementsByTagName("CheckBoxPreference");
        boolean foundKeepBgPref = false;
        for (int i = 0; i < checkBoxes.getLength(); i++) {
            Element cb = (Element) checkBoxes.item(i);
            if ("checkbox_keep_stream_in_background".equals(cb.getAttribute("android:key"))) {
                foundKeepBgPref = true;
                assertEquals("true", cb.getAttribute("android:defaultValue"));
            }
        }
        assertTrue(foundKeepBgPref);

        Set<String> enKeys = extractTagNameAttributes(resolveModuleFile("src/main/res/values/sidebar_strings.xml"), "string");
        Set<String> zhKeys = extractTagNameAttributes(resolveModuleFile("src/main/res/values-zh-rCN/sidebar_strings.xml"), "string");
        assertEquals(enKeys, zhKeys);
        assertTrue(zhKeys.contains("sidebar_keep_background"));
        assertTrue(zhKeys.contains("sidebar_shortcuts_keep_open"));
        assertTrue(zhKeys.contains("stream_keepalive_action_disconnect"));
        assertTrue(zhKeys.contains("stream_keepalive_action_mute"));
    }

    @Test
    public void testPhase5PaletteErgonomicsAndSnapdragonContracts() throws Exception {
        Set<String> colorKeys = extractTagNameAttributes(resolveModuleFile("src/main/res/values/sidebar_colors.xml"), "color");
        assertTrue(colorKeys.contains("sidebar_panel_grad_top"));
        assertTrue(colorKeys.contains("sidebar_panel_grad_bottom"));
        assertTrue(colorKeys.contains("sidebar_card_bg"));
        assertTrue(colorKeys.contains("sidebar_ball_outer_ring"));
        assertTrue(colorKeys.contains("sidebar_ball_inner_ring"));
        assertTrue(colorKeys.contains("sidebar_accent_blue"));
        assertTrue(colorKeys.contains("sidebar_danger"));

        assertTrue(resolveModuleFile("src/main/res/drawable/sidebar_bg_panel.xml").exists());
        assertTrue(resolveModuleFile("src/main/res/layout/sidebar_page_shortcuts.xml").exists());
        assertTrue(resolveModuleFile("src/main/java/com/limelight/binding/video/SnapdragonPerfHintController.java").exists());
    }

    @Test
    public void testPhase6AudioNetworkDecodeRenderAndResumeContracts() throws Exception {
        String bootstrap = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/GameSessionBootstrapHelper.java").toPath()), StandardCharsets.UTF_8);
        assertTrue("Game must pass prefConfig.enableAudioFx to AndroidAudioRenderer",
                bootstrap.contains("new AndroidAudioRenderer(game, game.prefConfig.enableAudioFx)"));
        assertFalse("Game must not pass playHostAudio to AndroidAudioRenderer",
                bootstrap.contains("new AndroidAudioRenderer(game, game.prefConfig.playHostAudio)"));

        String bridgeSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/nvstream/jni/MoonBridge.java").toPath()), StandardCharsets.UTF_8);
        assertTrue(bridgeSrc.contains("VIDEO_FORMAT_MASK_10BIT = 0xAA00"));
        assertTrue(bridgeSrc.contains("requestIdrFrame()"));
        assertTrue(bridgeSrc.contains("setAudioMutedNative(boolean muted)"));
        assertTrue(bridgeSrc.contains("flushPendingAudioNative()"));

        String audioSrc = new String(Files.readAllBytes(
                resolveModuleFile("src/main/java/com/limelight/binding/audio/AndroidAudioRenderer.java").toPath()), StandardCharsets.UTF_8);
        assertTrue(audioSrc.contains("SPATIALIZATION_BEHAVIOR_NEVER"));
        assertTrue(audioSrc.contains("WRITE_NON_BLOCKING"));
        assertTrue(audioSrc.contains("notifyAudioForeground"));
    }

    private static final class ElfSymbolInspection {
        final Set<String> definedSymbols = new HashSet<>();
        final Set<String> undefinedSymbols = new HashSet<>();
        int ptLoadCount = 0;
        long minPtLoadAlign = Long.MAX_VALUE;
        long ehFrameSize = 0L;
    }

    private static ElfSymbolInspection inspectElf64SharedObject(File soFile) throws Exception {
        byte[] elf = Files.readAllBytes(soFile.toPath());
        ByteBuffer buf = ByteBuffer.wrap(elf).order(ByteOrder.LITTLE_ENDIAN);
        assertEquals(0x7F, elf[0] & 0xFF);
        assertEquals('E', (char) elf[1]);
        assertEquals('L', (char) elf[2]);
        assertEquals('F', (char) elf[3]);
        assertEquals(2, elf[4] & 0xFF); // ELFCLASS64

        ElfSymbolInspection out = new ElfSymbolInspection();
        long phoff = buf.getLong(32);
        int phentsize = buf.getShort(54) & 0xFFFF;
        int phnum = buf.getShort(56) & 0xFFFF;
        for (int i = 0; i < phnum; i++) {
            int phPos = (int) (phoff + (long) i * phentsize);
            int pType = buf.getInt(phPos);
            if (pType == 1) { // PT_LOAD
                out.ptLoadCount++;
                long pAlign = buf.getLong(phPos + 48);
                out.minPtLoadAlign = Math.min(out.minPtLoadAlign, pAlign);
            }
        }

        long shoff = buf.getLong(40);
        int shentsize = buf.getShort(58) & 0xFFFF;
        int shnum = buf.getShort(60) & 0xFFFF;

        int dynsymIdx = -1;
        for (int i = 0; i < shnum; i++) {
            int shPos = (int) (shoff + (long) i * shentsize);
            int shType = buf.getInt(shPos + 4);
            if (shType == 11) { // SHT_DYNSYM
                dynsymIdx = i;
                break;
            }
        }
        assertTrue("ELF64 must contain SHT_DYNSYM: " + soFile, dynsymIdx >= 0);

        int dynsymPos = (int) (shoff + (long) dynsymIdx * shentsize);
        int dynstrIdx = buf.getInt(dynsymPos + 40);
        long dynsymOffset = buf.getLong(dynsymPos + 24);
        long dynsymSize = buf.getLong(dynsymPos + 32);
        long symentSize = buf.getLong(dynsymPos + 56);

        int dynstrPos = (int) (shoff + (long) dynstrIdx * shentsize);
        int dynstrOffset = (int) buf.getLong(dynstrPos + 24);
        int dynstrSize = (int) buf.getLong(dynstrPos + 32);

        long numSyms = dynsymSize / symentSize;
        for (long s = 0; s < numSyms; s++) {
            int entryPos = (int) (dynsymOffset + s * symentSize);
            int nameOff = buf.getInt(entryPos);
            int shndx = buf.getShort(entryPos + 6) & 0xFFFF;
            if (nameOff <= 0 || nameOff >= dynstrSize) {
                continue;
            }
            int end = dynstrOffset + nameOff;
            while (end < dynstrOffset + dynstrSize && elf[end] != 0) {
                end++;
            }
            String symName = new String(elf, dynstrOffset + nameOff, end - (dynstrOffset + nameOff),
                    StandardCharsets.UTF_8);
            if (shndx == 0) {
                out.undefinedSymbols.add(symName);
            } else {
                out.definedSymbols.add(symName);
            }
        }

        int shstrndx = buf.getShort(62) & 0xFFFF;
        int shstrPos = (int) (shoff + (long) shstrndx * shentsize);
        int shstrOffset = (int) buf.getLong(shstrPos + 24);
        int shstrSize = (int) buf.getLong(shstrPos + 32);
        for (int i = 0; i < shnum; i++) {
            int shPos = (int) (shoff + (long) i * shentsize);
            int nameOff = buf.getInt(shPos);
            if (nameOff >= 0 && nameOff < shstrSize) {
                int end = shstrOffset + nameOff;
                while (end < shstrOffset + shstrSize && elf[end] != 0) {
                    end++;
                }
                String secName = new String(elf, shstrOffset + nameOff, end - (shstrOffset + nameOff),
                        StandardCharsets.UTF_8);
                if (".eh_frame".equals(secName)) {
                    out.ehFrameSize = buf.getLong(shPos + 32);
                }
            }
        }
        return out;
    }

    private static String mangleJniIdentifier(String ident) {
        return ident.replace("_", "_1").replace('.', '_').replace('$', '_');
    }

    private static Set<String> collectReflectedJniSymbols(Class<?>... bridgeClasses) {
        Set<String> symbols = new LinkedHashSet<>();
        for (Class<?> clazz : bridgeClasses) {
            String classPart = mangleJniIdentifier(clazz.getName());
            for (Method m : clazz.getDeclaredMethods()) {
                if (Modifier.isNative(m.getModifiers())) {
                    symbols.add("Java_" + classPart + "_" + mangleJniIdentifier(m.getName()));
                }
            }
        }
        return symbols;
    }

    @Test
    public void testEmbeddedEasyTierNativeCoreSymbolsComplete() throws Exception {
        Set<String> allReflectedJniSymbols = collectReflectedJniSymbols(
                EasyTierJNI.class,
                VibeQuicNativeBridge.class);
        assertTrue("Reflected JNI bridges must expose >= 36 native methods (actual="
                + allReflectedJniSymbols.size() + ")", allReflectedJniSymbols.size() >= 36);

        List<String> coreFfiAndJniSymbols = Arrays.asList(
                "JNI_OnLoad",
                "easytier_pipe_start_json",
                "collect_network_infos",
                "retain_network_instance",
                "free_string",
                "get_error_msg",
                "init_native_diagnostics",
                "get_last_error_json",
                "collect_diagnostic_events",
                "clear_diagnostic_events",
                "Java_com_easytier_jni_EasyTierJNI_startPeerPipeJson",
                "Java_com_easytier_jni_EasyTierJNI_collectNetworkInfos",
                "Java_com_easytier_jni_EasyTierJNI_retainNetworkInstance",
                "Java_com_easytier_jni_EasyTierJNI_refreshNetworkRoutes",
                "Java_com_easytier_jni_EasyTierJNI_getLastError",
                "Java_com_easytier_jni_EasyTierJNI_initNativeDiagnostics",
                "Java_com_easytier_jni_EasyTierJNI_getLastErrorJson",
                "Java_com_easytier_jni_EasyTierJNI_collectDiagnosticEvents",
                "Java_com_easytier_jni_EasyTierJNI_setSystemDnsServers",
                "Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog"
        );

        // 1. Reflectively verify native methods in EasyTierJNI + VibeQuicNativeBridge against host x86_64 .so
        File hostSoFile = resolveModuleFile("build/host-jni/libeasytier_android_jni.so");
        assertTrue("Host x86_64 libeasytier_android_jni.so must exist at " + hostSoFile.getPath(),
                hostSoFile.exists() && hostSoFile.length() > 5L * 1024L * 1024L);
        ElfSymbolInspection hostElf = inspectElf64SharedObject(hostSoFile);
        for (String sym : coreFfiAndJniSymbols) {
            assertFalse("Host .so symbol must NOT be SHN_UNDEF: " + sym, hostElf.undefinedSymbols.contains(sym));
            assertTrue("Host .so MUST define core symbol: " + sym, hostElf.definedSymbols.contains(sym));
        }
        List<String> missingInHost = new ArrayList<>();
        for (String jniSym : allReflectedJniSymbols) {
            assertFalse("Reflected JNI symbol must NOT be SHN_UNDEF in host .so: " + jniSym,
                    hostElf.undefinedSymbols.contains(jniSym));
            if (!hostElf.definedSymbols.contains(jniSym)) {
                missingInHost.add(jniSym);
            }
        }
        assertTrue("Host x86_64 .so MUST define 100% of synced EasyTierJNI + VibeQuicNativeBridge native methods; missing="
                + missingInHost, missingInHost.isEmpty());

        // 2. Inspect arm64-v8a APK-packaged .so (16KB PT_LOAD alignment, panic=unwind .eh_frame, and full/core symbol set)
        File arm64SoFile = resolveModuleFile("src/main/jniLibs/arm64-v8a/libeasytier_android_jni.so");
        assertTrue("arm64-v8a libeasytier_android_jni.so must exist", arm64SoFile.exists());
        assertTrue("Route A+ stripped EasyTier + VSP/1 native core must exceed 5MB (actual=" + arm64SoFile.length() + ")",
                arm64SoFile.length() > 5L * 1024L * 1024L);

        ElfSymbolInspection arm64Elf = inspectElf64SharedObject(arm64SoFile);
        for (ElfSymbolInspection elf : Arrays.asList(hostElf, arm64Elf)) {
            for (String name : elf.definedSymbols) {
                if (name.startsWith("Java_com_easytier_jni_EasyTierJNI_")
                        || name.startsWith("Java_com_limelight_vibe_VibeQuicNativeBridge_")) {
                    assertTrue("Unexpected app JNI export: " + name, allReflectedJniSymbols.contains(name));
                }
            }
        }
        assertTrue("ELF64 must contain PT_LOAD segments", arm64Elf.ptLoadCount >= 2);
        assertTrue("PT_LOAD segment must satisfy >=16KB alignment (minAlign=" + arm64Elf.minPtLoadAlign + ")",
                arm64Elf.minPtLoadAlign >= 16384L && (arm64Elf.minPtLoadAlign % 16384L) == 0L);

        for (String req : coreFfiAndJniSymbols) {
            assertFalse("arm64 Symbol must NOT be undefined (SHN_UNDEF): " + req,
                    arm64Elf.undefinedSymbols.contains(req));
            assertTrue("arm64 Symbol MUST be defined inside libeasytier_android_jni.so: " + req,
                    arm64Elf.definedSymbols.contains(req));
        }

        List<String> missingInArm64 = new ArrayList<>();
        for (String jniSym : allReflectedJniSymbols) {
            assertFalse("Reflected JNI symbol must NOT be SHN_UNDEF in arm64 .so: " + jniSym,
                    arm64Elf.undefinedSymbols.contains(jniSym));
            if (!arm64Elf.definedSymbols.contains(jniSym)) {
                missingInArm64.add(jniSym);
            }
        }
        assertTrue("arm64-v8a .so MUST define 100% (" + allReflectedJniSymbols.size()
                + ") of EasyTierJNI + VibeQuicNativeBridge native methods; missing=" + missingInArm64,
                missingInArm64.isEmpty());

        assertTrue("Native core must be compiled with panic=unwind (.eh_frame > 200KB, actual=" + arm64Elf.ehFrameSize + ")",
                arm64Elf.ehFrameSize > 200_000L);
    }

    private static Set<String> extractTagNameAttributes(File xmlFile, String tagName) throws Exception {
        assertTrue("XML file must exist: " + xmlFile.getPath(), xmlFile.exists());
        Document doc = DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(xmlFile);
        NodeList nodes = doc.getElementsByTagName(tagName);
        Set<String> keys = new HashSet<>();
        for (int i = 0; i < nodes.getLength(); i++) {
            keys.add(((Element) nodes.item(i)).getAttribute("name"));
        }
        return keys;
    }
}
