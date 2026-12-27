package com.limelight.nvstream.http;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.StreamPortProfile;

import org.xmlpull.v1.XmlPullParser;
import org.xmlpull.v1.XmlPullParserException;
import org.xmlpull.v1.XmlPullParserFactory;

import java.io.IOException;
import java.io.Reader;
import java.io.StringReader;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * Single-pass streaming {@link XmlPullParser} scanner for {@code /serverinfo} responses.
 * Replaces 17–29 redundant full-document XML scans per poll / stream launch with a single traversal.
 */
public final class ServerInfoXmlParser {

    public static final class Snapshot {
        @Nullable public final String hostname;
        @Nullable public final String uniqueId;
        @Nullable public final String appVersion;
        @Nullable public final String gfeVersion;
        @Nullable public final String gpuType;
        @Nullable public final String serverState;
        @Nullable public final String pairStatusRaw;
        @Nullable public final String macAddress;
        @Nullable public final String localIp;
        @Nullable public final String externalIp;
        @Nullable public final String currentGameRaw;
        @Nullable public final String currentGameUuid;
        public final int permission;
        public final int httpsPort;
        public final int externalPort;
        public final boolean hasHttpsPort;
        public final boolean hasExternalPort;
        public final boolean virtualDisplayCapable;
        public final boolean virtualDisplayDriverReady;
        public final long maxLumaPixelsH264;
        public final long maxLumaPixelsHevc;
        public final long serverCodecModeSupport;
        @NonNull public final List<String> serverCommands;

        Snapshot(
                @Nullable String hostname,
                @Nullable String uniqueId,
                @Nullable String appVersion,
                @Nullable String gfeVersion,
                @Nullable String gpuType,
                @Nullable String serverState,
                @Nullable String pairStatusRaw,
                @Nullable String macAddress,
                @Nullable String localIp,
                @Nullable String externalIp,
                @Nullable String currentGameRaw,
                @Nullable String currentGameUuid,
                int permission,
                int httpsPort,
                int externalPort,
                boolean hasHttpsPort,
                boolean hasExternalPort,
                boolean virtualDisplayCapable,
                boolean virtualDisplayDriverReady,
                long maxLumaPixelsH264,
                long maxLumaPixelsHevc,
                long serverCodecModeSupport,
                @NonNull List<String> serverCommands
        ) {
            this.hostname = hostname;
            this.uniqueId = uniqueId;
            this.appVersion = appVersion;
            this.gfeVersion = gfeVersion;
            this.gpuType = gpuType;
            this.serverState = serverState;
            this.pairStatusRaw = pairStatusRaw;
            this.macAddress = macAddress;
            this.localIp = localIp;
            this.externalIp = externalIp;
            this.currentGameRaw = currentGameRaw;
            this.currentGameUuid = currentGameUuid;
            this.permission = permission;
            this.httpsPort = httpsPort;
            this.externalPort = externalPort;
            this.hasHttpsPort = hasHttpsPort;
            this.hasExternalPort = hasExternalPort;
            this.virtualDisplayCapable = virtualDisplayCapable;
            this.virtualDisplayDriverReady = virtualDisplayDriverReady;
            this.maxLumaPixelsH264 = maxLumaPixelsH264;
            this.maxLumaPixelsHevc = maxLumaPixelsHevc;
            this.serverCodecModeSupport = serverCodecModeSupport;
            this.serverCommands = serverCommands.isEmpty()
                    ? new ArrayList<>()
                    : Collections.unmodifiableList(new ArrayList<>(serverCommands));
        }

        public boolean isNvidiaServer() {
            return appVersion == null || !appVersion.contains("-");
        }

        public boolean isServerBusy() {
            return serverState != null && serverState.endsWith("_SERVER_BUSY");
        }

        public boolean supports4K() {
            return serverState == null || !gfeVersion.startsWith("2.") || maxLumaPixelsHevc > 0 || !isNvidiaServer();
        }

        @NonNull
        public PairingManager.PairState resolvePairStateOrDefault(@NonNull PairingManager.PairState fallback) {
            if (pairStatusRaw == null) {
                return fallback;
            }
            return "1".equals(pairStatusRaw)
                    ? PairingManager.PairState.PAIRED
                    : PairingManager.PairState.NOT_PAIRED;
        }

        @NonNull
        public PairingManager.PairState requirePairState() throws XmlPullParserException {
            if (pairStatusRaw == null) {
                throw new XmlPullParserException("Missing mandatory PairStatus field in serverinfo");
            }
            return "1".equals(pairStatusRaw)
                    ? PairingManager.PairState.PAIRED
                    : PairingManager.PairState.NOT_PAIRED;
        }

        public int resolveCurrentGameId() {
            if (currentGameRaw == null) {
                return 0;
            }
            if (!isServerBusy() && isNvidiaServer()) {
                return 0;
            }
            try {
                return Integer.parseInt(currentGameRaw);
            } catch (NumberFormatException ignored) {
                return 0;
            }
        }

        public int resolveHttpsPort() {
            return (hasHttpsPort && httpsPort > 0) ? httpsPort : StreamPortProfile.DEFAULT_HTTPS_PORT;
        }

        public int resolveExternalPort(int fallbackBaseHttpPort) {
            return (hasExternalPort && externalPort > 0) ? externalPort : fallbackBaseHttpPort;
        }

        @NonNull
        public int[] requireAppVersionQuad() throws XmlPullParserException {
            if (appVersion == null) {
                throw new XmlPullParserException("Missing mandatory appversion field in serverinfo");
            }
            String clean = appVersion;
            int dashIdx = clean.indexOf('-');
            if (dashIdx >= 0) {
                clean = clean.substring(0, dashIdx);
            }
            String[] parts = clean.split("\\.");
            if (parts.length < 2) {
                throw new XmlPullParserException("Malformed appversion in serverinfo: " + appVersion);
            }
            int[] quad = new int[4];
            for (int i = 0; i < Math.min(4, parts.length); i++) {
                try {
                    quad[i] = Integer.parseInt(parts[i]);
                } catch (NumberFormatException ex) {
                    throw new XmlPullParserException("Invalid numeric segment in appversion: " + appVersion);
                }
            }
            return quad;
        }

        @NonNull
        public ComputerDetails toComputerDetails(int baseHttpPort) throws XmlPullParserException {
            if (hostname == null || uniqueId == null) {
                throw new XmlPullParserException("Missing mandatory hostname or uniqueid in serverinfo");
            }
            ComputerDetails details = new ComputerDetails();
            details.name = hostname;
            details.uuid = uniqueId;
            details.permission = permission;
            details.httpsPort = resolveHttpsPort();
            details.macAddress = macAddress;
            if (localIp != null) {
                details.localAddress = new ComputerDetails.AddressTuple(localIp, baseHttpPort);
            }
            details.externalPort = resolveExternalPort(baseHttpPort);
            if (externalIp != null) {
                details.remoteAddress = new ComputerDetails.AddressTuple(externalIp, details.externalPort);
            }
            details.vDisplaySupported = virtualDisplayCapable;
            if (details.vDisplaySupported) {
                details.vDisplayDriverReady = virtualDisplayDriverReady;
            }
            details.serverCommands = new ArrayList<>(serverCommands);
            details.pairState = requirePairState();
            details.runningGameId = resolveCurrentGameId();
            details.runningGameUUID = currentGameUuid;
            details.nvidiaServer = isNvidiaServer();
            details.state = ComputerDetails.State.ONLINE;
            return details;
        }
    }

    private ServerInfoXmlParser() {
    }

    @NonNull
    public static XmlPullParser newPullParser() throws XmlPullParserException {
        XmlPullParserFactory factory = XmlPullParserFactory.newInstance();
        factory.setNamespaceAware(true);
        return factory.newPullParser();
    }

    public static void verifyResponseStatus(@NonNull XmlPullParser xpp) throws HostHttpResponseException {
        String rawCode = xpp.getAttributeValue(XmlPullParser.NO_NAMESPACE, "status_code");
        int statusCode = (int) Long.parseLong(rawCode);
        if (statusCode != 200) {
            String statusMsg = xpp.getAttributeValue(XmlPullParser.NO_NAMESPACE, "status_message");
            if (statusCode == -1 && "Invalid".equals(statusMsg)) {
                statusCode = 418;
                statusMsg = "Missing audio capture device. Check host audio settings or reinstall VV Remote Host.";
            }
            throw new HostHttpResponseException(statusCode, statusMsg);
        }
    }

    @NonNull
    public static Snapshot parse(@NonNull String serverInfoXml) throws XmlPullParserException, IOException {
        return parse(new StringReader(serverInfoXml));
    }

    @NonNull
    public static Snapshot parse(@NonNull Reader reader) throws XmlPullParserException, IOException {
        XmlPullParser xpp = newPullParser();
        xpp.setInput(reader);

        ArrayDeque<String> tagStack = new ArrayDeque<>(8);
        StringBuilder textBuf = new StringBuilder(64);
        boolean sawText = false;

        String hostname = null;
        String uniqueId = null;
        String appVersion = null;
        String gfeVersion = null;
        String gpuType = null;
        String serverState = null;
        String pairStatusRaw = null;
        String macAddress = null;
        String localIp = null;
        String externalIp = null;
        String currentGameRaw = null;
        String currentGameUuid = null;
        int permission = -1;
        int httpsPort = StreamPortProfile.DEFAULT_HTTPS_PORT;
        int externalPort = 0;
        boolean hasHttpsPort = false;
        boolean hasExternalPort = false;
        boolean virtualDisplayCapable = false;
        boolean virtualDisplayDriverReady = false;
        long maxLumaPixelsH264 = 0L;
        long maxLumaPixelsHevc = 0L;
        long serverCodecModeSupport = 0L;
        List<String> serverCommands = new ArrayList<>();

        int eventType = xpp.getEventType();
        while (eventType != XmlPullParser.END_DOCUMENT) {
            switch (eventType) {
                case XmlPullParser.START_TAG: {
                    String tagName = xpp.getName();
                    if ("root".equals(tagName)) {
                        verifyResponseStatus(xpp);
                    }
                    tagStack.push(tagName);
                    textBuf.setLength(0);
                    sawText = false;
                    break;
                }
                case XmlPullParser.TEXT: {
                    if (!tagStack.isEmpty()) {
                        sawText = true;
                        textBuf.append(xpp.getText());
                    }
                    break;
                }
                case XmlPullParser.END_TAG: {
                    String closedTag = tagStack.isEmpty() ? xpp.getName() : tagStack.pop();
                    if (sawText) {
                        String val = textBuf.toString();
                        switch (closedTag) {
                            case "hostname":
                                if (hostname == null) hostname = val;
                                break;
                            case "uniqueid":
                                if (uniqueId == null) uniqueId = val;
                                break;
                            case "appversion":
                                if (appVersion == null) appVersion = val;
                                break;
                            case "GfeVersion":
                                if (gfeVersion == null) gfeVersion = val;
                                break;
                            case "gputype":
                                if (gpuType == null) gpuType = val;
                                break;
                            case "state":
                                if (serverState == null) serverState = val;
                                break;
                            case "PairStatus":
                                if (pairStatusRaw == null) pairStatusRaw = val;
                                break;
                            case "Permission":
                                try {
                                    permission = Integer.parseInt(val);
                                } catch (NumberFormatException ignored) {
                                    permission = -1;
                                }
                                break;
                            case "HttpsPort":
                                try {
                                    httpsPort = Integer.parseInt(val);
                                    hasHttpsPort = true;
                                } catch (NumberFormatException ignored) {
                                    httpsPort = StreamPortProfile.DEFAULT_HTTPS_PORT;
                                }
                                break;
                            case "ExternalPort":
                                try {
                                    externalPort = Integer.parseInt(val);
                                    hasExternalPort = true;
                                } catch (NumberFormatException ignored) {
                                    hasExternalPort = false;
                                }
                                break;
                            case "mac":
                            case "MAC":
                                if (macAddress == null) macAddress = val;
                                break;
                            case "LocalIP":
                                if (localIp == null) localIp = val;
                                break;
                            case "ExternalIP":
                                if (externalIp == null) externalIp = val;
                                break;
                            case "VirtualDisplayCapable":
                                virtualDisplayCapable = "true".equals(val);
                                break;
                            case "VirtualDisplayDriverReady":
                                virtualDisplayDriverReady = "true".equals(val);
                                break;
                            case "currentgame":
                                if (currentGameRaw == null) currentGameRaw = val;
                                break;
                            case "currentgameuuid":
                                if (currentGameUuid == null) currentGameUuid = val;
                                break;
                            case "MaxLumaPixelsH264":
                                maxLumaPixelsH264 = Long.parseLong(val);
                                break;
                            case "MaxLumaPixelsHEVC":
                                maxLumaPixelsHevc = Long.parseLong(val);
                                break;
                            case "ServerCodecModeSupport":
                                serverCodecModeSupport = Long.parseLong(val);
                                break;
                            case "ServerCommand":
                                serverCommands.add(val);
                                break;
                            default:
                                break;
                        }
                    }
                    textBuf.setLength(0);
                    sawText = false;
                    break;
                }
                default:
                    break;
            }
            eventType = xpp.next();
        }

        return new Snapshot(
                hostname,
                uniqueId,
                appVersion,
                gfeVersion,
                gpuType,
                serverState,
                pairStatusRaw,
                macAddress,
                localIp,
                externalIp,
                currentGameRaw,
                currentGameUuid,
                permission,
                httpsPort,
                externalPort,
                hasHttpsPort,
                hasExternalPort,
                virtualDisplayCapable,
                virtualDisplayDriverReady,
                maxLumaPixelsH264,
                maxLumaPixelsHevc,
                serverCodecModeSupport,
                serverCommands
        );
    }
}
