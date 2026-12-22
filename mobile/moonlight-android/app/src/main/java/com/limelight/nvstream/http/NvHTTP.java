package com.limelight.nvstream.http;

import java.io.FileNotFoundException;
import java.io.FilterInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.Reader;
import java.io.StringReader;
import java.net.Proxy;
import java.net.Socket;
import java.security.KeyManagementException;
import java.security.KeyStore;
import java.security.KeyStoreException;
import java.security.NoSuchAlgorithmException;
import java.security.Principal;
import java.security.PrivateKey;
import java.security.SecureRandom;
import java.security.cert.Certificate;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.ArrayDeque;
import java.util.ArrayList;
import java.util.LinkedList;
import java.util.List;
import java.util.ListIterator;
import java.util.UUID;
import java.util.concurrent.TimeUnit;

import javax.net.ssl.HostnameVerifier;
import javax.net.ssl.HttpsURLConnection;
import javax.net.ssl.KeyManager;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLHandshakeException;
import javax.net.ssl.SSLPeerUnverifiedException;
import javax.net.ssl.SSLSession;
import javax.net.ssl.TrustManager;
import javax.net.ssl.TrustManagerFactory;
import javax.net.ssl.X509KeyManager;
import javax.net.ssl.X509TrustManager;

import org.xmlpull.v1.XmlPullParser;
import org.xmlpull.v1.XmlPullParserException;
import org.xmlpull.v1.XmlPullParserFactory;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.nvstream.ConnectionContext;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.DeviceUtils;
import com.limelight.utils.NetHelper;

import okhttp3.ConnectionPool;
import okhttp3.HttpUrl;
import okhttp3.MediaType;
import okhttp3.OkHttpClient;
import okhttp3.Request;
import okhttp3.RequestBody;
import okhttp3.Response;
import okhttp3.ResponseBody;

public class NvHTTP {
    private String uniqueId;
    private String deviceName;
    private PairingManager pm;

    private static final int DEFAULT_HTTPS_PORT = StreamPortProfile.DEFAULT_HTTPS_PORT;
    public static final int DEFAULT_HTTP_PORT = StreamPortProfile.DEFAULT_HTTP_PORT;
    public static final int SHORT_CONNECTION_TIMEOUT = 3000;
    public static final int LONG_CONNECTION_TIMEOUT = 5000;
    public static final int READ_TIMEOUT = 7000;

    // Print URL and content to logcat on debug builds
    private static boolean verbose = BuildConfig.DEBUG;

    private HttpUrl baseUrlHttp;

    private int httpsPort;

    private OkHttpClient httpClientLongConnectTimeout;
    private OkHttpClient httpClientLongConnectNoReadTimeout;
    private OkHttpClient httpClientShortConnectTimeout;

    private X509TrustManager defaultTrustManager;
    private X509TrustManager trustManager;
    private X509KeyManager keyManager;
    private volatile okhttp3.Call activeCall;
    private volatile boolean cancelled = false;
    private X509Certificate serverCert;

    void setServerCert(X509Certificate serverCert) { this.serverCert = serverCert; }

    private static X509TrustManager getDefaultTrustManager() {
        try {
            TrustManagerFactory tmf = TrustManagerFactory.getInstance(TrustManagerFactory.getDefaultAlgorithm());
            tmf.init((KeyStore) null);

            for (TrustManager tm : tmf.getTrustManagers()) {
                if (tm instanceof X509TrustManager) {
                    return (X509TrustManager) tm;
                }
            }
        } catch (NoSuchAlgorithmException | KeyStoreException e) {
            throw new RuntimeException(e);
        }

        throw new IllegalStateException("No X509 trust manager found");
    }

    private void initializeHttpState(final LimelightCryptoProvider cryptoProvider) {
        keyManager = new X509KeyManager() {
            public String chooseClientAlias(String[] keyTypes,
                    Principal[] issuers, Socket socket) { return "Limelight-RSA"; }
            public String chooseServerAlias(String keyType, Principal[] issuers,
                    Socket socket) { return null; }
            public X509Certificate[] getCertificateChain(String alias) {
                return new X509Certificate[] {cryptoProvider.getClientCertificate()};
            }
            public String[] getClientAliases(String keyType, Principal[] issuers) { return null; }
            public PrivateKey getPrivateKey(String alias) {
                return cryptoProvider.getClientPrivateKey();
            }
            public String[] getServerAliases(String keyType, Principal[] issuers) { return null; }
        };

        defaultTrustManager = getDefaultTrustManager();
        trustManager = new X509TrustManager() {
            public X509Certificate[] getAcceptedIssuers() {
                return new X509Certificate[0];
            }
            public void checkClientTrusted(X509Certificate[] certs, String authType) {
                throw new IllegalStateException("Should never be called");
            }
            public void checkServerTrusted(X509Certificate[] certs, String authType) throws CertificateException {
                try {
                    defaultTrustManager.checkServerTrusted(certs, authType);
                } catch (CertificateException e) {
                    if (certs.length == 1 && NvHTTP.this.serverCert != null) {
                        if (!certs[0].equals(NvHTTP.this.serverCert)) {
                            throw new CertificateException("Certificate mismatch");
                        }
                    } else {
                        throw e;
                    }
                }
            }
        };

        HostnameVerifier hv = new HostnameVerifier() {
            public boolean verify(String hostname, SSLSession session) {
                try {
                    Certificate[] certificates = session.getPeerCertificates();
                    if (certificates.length == 1 && certificates[0].equals(NvHTTP.this.serverCert)) {
                        return true;
                    }
                } catch (SSLPeerUnverifiedException e) {
                    e.printStackTrace();
                }

                return HttpsURLConnection.getDefaultHostnameVerifier().verify(hostname, session);
            }
        };

        javax.net.ssl.SSLSocketFactory mTlsSocketFactory;
        try {
            SSLContext sc = SSLContext.getInstance("TLS");
            sc.init(new KeyManager[] { keyManager }, new TrustManager[] { trustManager }, new SecureRandom());
            mTlsSocketFactory = sc.getSocketFactory();
        } catch (NoSuchAlgorithmException | KeyManagementException e) {
            throw new RuntimeException(e);
        }

        httpClientLongConnectTimeout = new OkHttpClient.Builder()
                .connectionPool(new ConnectionPool(2, 15, TimeUnit.SECONDS))
                .sslSocketFactory(mTlsSocketFactory, trustManager)
                .hostnameVerifier(hv)
                .readTimeout(READ_TIMEOUT, TimeUnit.MILLISECONDS)
                .connectTimeout(LONG_CONNECTION_TIMEOUT, TimeUnit.MILLISECONDS)
                .proxy(Proxy.NO_PROXY)
                .build();

        httpClientShortConnectTimeout = httpClientLongConnectTimeout.newBuilder()
                .connectTimeout(SHORT_CONNECTION_TIMEOUT, TimeUnit.MILLISECONDS)
                .build();

        httpClientLongConnectNoReadTimeout = httpClientLongConnectTimeout.newBuilder()
                .readTimeout(0, TimeUnit.MILLISECONDS)
                .build();
    }

    public HttpUrl getHttpsUrl(boolean likelyOnline) throws IOException {
        if (httpsPort == 0) {
            httpsPort = getHttpsPort(openHttpConnectionToString(
                    likelyOnline ? httpClientLongConnectTimeout : httpClientShortConnectTimeout,
                    baseUrlHttp,
                    "serverinfo"
            ));
        }

        return new HttpUrl.Builder().scheme("https").host(baseUrlHttp.host()).port(httpsPort).build();
    }

    public NvHTTP(ComputerDetails.AddressTuple address, int httpsPort, String uniqueId, X509Certificate serverCert, LimelightCryptoProvider cryptoProvider) throws IOException {
        this.uniqueId = uniqueId;
        this.deviceName = DeviceUtils.getModel();
        this.serverCert = serverCert;

        initializeHttpState(cryptoProvider);

        this.httpsPort = httpsPort;

        try {
            String addressString = normalizeHttpUrlHost(address.address);
            this.baseUrlHttp = new HttpUrl.Builder()
                    .scheme("http")
                    .host(addressString)
                    .port(address.port)
                    .build();
        } catch (IllegalArgumentException e) {
            throw new IOException(e);
        }

        this.pm = new PairingManager(this, cryptoProvider);
    }

    static String getXmlString(Reader r, String tagname, boolean throwIfMissing) throws XmlPullParserException, IOException {
        XmlPullParserFactory factory = XmlPullParserFactory.newInstance();
        factory.setNamespaceAware(true);
        XmlPullParser xpp = factory.newPullParser();

        xpp.setInput(r);
        int eventType = xpp.getEventType();
        ArrayDeque<String> currentTag = new ArrayDeque<>(8);

        while (eventType != XmlPullParser.END_DOCUMENT) {
            switch (eventType) {
                case XmlPullParser.START_TAG:
                    if ("root".equals(xpp.getName())) {
                        ServerInfoXmlParser.verifyResponseStatus(xpp);
                    }
                    currentTag.push(xpp.getName());
                    break;
                case XmlPullParser.END_TAG:
                    if (!currentTag.isEmpty()) {
                        currentTag.pop();
                    }
                    break;
                case XmlPullParser.TEXT:
                    if (tagname.equals(currentTag.peek())) {
                        return xpp.getText();
                    }
                    break;
                default:
                    break;
            }
            eventType = xpp.next();
        }

        if (throwIfMissing) {
            throw new XmlPullParserException("Missing mandatory field in host response: " + tagname);
        }

        return null;
    }

    static String getXmlString(String str, String tagname, boolean throwIfMissing) throws XmlPullParserException, IOException {
        return getXmlString(new StringReader(str), tagname, throwIfMissing);
    }

    static List<String> getXmlArray(Reader r, String tagname, boolean throwIfMissing) throws XmlPullParserException, IOException {
        XmlPullParserFactory factory = XmlPullParserFactory.newInstance();
        factory.setNamespaceAware(true);
        XmlPullParser xpp = factory.newPullParser();

        xpp.setInput(r);
        int eventType = xpp.getEventType();
        ArrayDeque<String> currentTag = new ArrayDeque<>(8);
        List<String> array = new ArrayList<>();

        while (eventType != XmlPullParser.END_DOCUMENT) {
            switch (eventType) {
                case XmlPullParser.START_TAG:
                    currentTag.push(xpp.getName());
                    break;
                case XmlPullParser.END_TAG:
                    if (!currentTag.isEmpty()) {
                        currentTag.pop();
                    }
                    break;
                case XmlPullParser.TEXT:
                    if (tagname.equals(currentTag.peek())) {
                        array.add(xpp.getText());
                    }
                    break;
                default:
                    break;
            }
            eventType = xpp.next();
        }

        if (throwIfMissing && array.isEmpty()) {
            throw new XmlPullParserException("Missing mandatory field in host response: " + tagname);
        }

        return array;
    }

    static List<String> getXmlArray(String str, String tagname, boolean throwIfMissing) throws XmlPullParserException, IOException {
        return getXmlArray(new StringReader(str), tagname, throwIfMissing);
    }

    public ServerInfoXmlParser.Snapshot parseServerInfo(String serverInfo) throws XmlPullParserException, IOException {
        return ServerInfoXmlParser.parse(serverInfo);
    }

    public int getBaseHttpPort() { return baseUrlHttp.port(); }

    public String getServerInfo(boolean likelyOnline) throws IOException, XmlPullParserException {
        String resp;
        OkHttpClient client = likelyOnline ? httpClientLongConnectTimeout : httpClientShortConnectTimeout;

        if (serverCert != null) {
            try {
                try {
                    resp = openHttpConnectionToString(client, getHttpsUrl(likelyOnline), "serverinfo");
                } catch (SSLHandshakeException e) {
                    if (e.getCause() instanceof CertificateException) {
                        throw new HostHttpResponseException(401, "Server certificate mismatch");
                    } else {
                        throw e;
                    }
                }

                getServerVersion(resp);
            } catch (HostHttpResponseException e) {
                if (e.getErrorCode() == 401) {
                    return openHttpConnectionToString(client, baseUrlHttp, "serverinfo");
                }
                throw e;
            }

            return resp;
        }
        return openHttpConnectionToString(client, baseUrlHttp, "serverinfo");
    }

    public ComputerDetails getComputerDetails(String serverInfo) throws IOException, XmlPullParserException {
        return ServerInfoXmlParser.parse(serverInfo).toComputerDetails(baseUrlHttp.port());
    }

    public String getCurrentGameUUID(String serverInfo) throws IOException, XmlPullParserException {
        return getXmlString(serverInfo, "currentgameuuid", false);
    }

    public ComputerDetails getComputerDetails(boolean likelyOnline) throws IOException, XmlPullParserException {
        return getComputerDetails(getServerInfo(likelyOnline));
    }

    public static String normalizeHttpUrlHost(String rawAddress) {
        if (rawAddress == null) return "";
        String stripped = NetHelper.stripBracketsAndZone(rawAddress);
        if (stripped == null) return rawAddress.trim();
        if (stripped.startsWith("::ffff:") || stripped.startsWith("::FFFF:")) {
            String mappedV4 = NetHelper.extractCanonicalIpv4FromHost(stripped);
            if (mappedV4 != null) return mappedV4;
        }
        return stripped;
    }

    public void cancelPendingRequests() {
        cancelled = true;
        okhttp3.Call call = activeCall;
        if (call != null) {
            call.cancel();
        }
    }

    private void releaseActiveCall(okhttp3.Call call) {
        if (call != null && activeCall == call) {
            activeCall = null;
        }
    }

    private HttpUrl getCompleteUrl(HttpUrl baseUrl, String path, String query) {
        return baseUrl.newBuilder()
                .addPathSegments(path)
                .query(query)
                .addQueryParameter("devicename", deviceName)
                .addQueryParameter("uniqueid", uniqueId)
                .addQueryParameter("uuid", UUID.randomUUID().toString())
                .build();
    }

    private ResponseBody openHttpConnection(OkHttpClient client, HttpUrl baseUrl, String path, String query, RequestBody requestBody) throws IOException {
        HttpUrl completeUrl = getCompleteUrl(baseUrl, path, query);
        Request.Builder _builder = new Request.Builder().url(completeUrl);
        Request request;
        if (requestBody == null) request = _builder.get().build();
        else request = _builder.post(requestBody).build();

        okhttp3.Call call = client.newCall(request);
        activeCall = call;
        if (cancelled) {
            call.cancel();
        }
        Response response;
        try {
            response = call.execute();
        } catch (IOException | RuntimeException | Error e) {
            releaseActiveCall(call);
            throw e;
        }

        ResponseBody body = response.body();
        if (response.isSuccessful() && body != null) {
            return body;
        }

        releaseActiveCall(call);
        if (body != null) {
            body.close();
        }

        if (response.code() == 404) {
            throw new FileNotFoundException(completeUrl.toString());
        }
        throw new HostHttpResponseException(response.code(), response.message());
    }

    private String openHttpConnectionToString(OkHttpClient client, HttpUrl baseUrl, String path) throws IOException {
        return openHttpConnectionToString(client, baseUrl, path, null, null);
    }

    private String openHttpConnectionToString(OkHttpClient client, HttpUrl baseUrl, String path, String query) throws IOException {
        return openHttpConnectionToString(client, baseUrl, path, query, null);
    }

    private String openHttpConnectionToString(OkHttpClient client, HttpUrl baseUrl, String path, String query, RequestBody requestBody) throws IOException {
        okhttp3.Call trackedCall = null;
        try {
            ResponseBody resp = openHttpConnection(client, baseUrl, path, query, requestBody);
            trackedCall = activeCall;
            try {
                String respString = resp.string();
                if (verbose && !path.equals("serverinfo")) {
                    LimeLog.info(getCompleteUrl(baseUrl, path, query) + " -> " + respString);
                }
                return respString;
            } finally {
                resp.close();
            }
        } catch (IOException e) {
            if (verbose && !path.equals("serverinfo")) {
                LimeLog.warning(getCompleteUrl(baseUrl, path, query) + " -> " + e.getMessage());
                e.printStackTrace();
            }
            throw e;
        } finally {
            releaseActiveCall(trackedCall);
        }
    }

    public String getServerVersion(String serverInfo) throws XmlPullParserException, IOException {
        return getXmlString(serverInfo, "appversion", true);
    }

    public boolean getServerSupportsVDisplay(String serverInfo) throws XmlPullParserException, IOException {
        String supportVdisplay = getXmlString(serverInfo, "VirtualDisplayCapable", false);
        return "true".equals(supportVdisplay);
    }

    public boolean getServerVDisplayDriverReady(String serverInfo) throws XmlPullParserException, IOException {
        String driverReady = getXmlString(serverInfo, "VirtualDisplayDriverReady", false);
        return "true".equals(driverReady);
    }

    public List<String> getServerCmds(String serverInfo) throws XmlPullParserException, IOException {
        return getXmlArray(serverInfo, "ServerCommand", false);
    }

    public PairingManager.PairState getPairState() throws IOException, XmlPullParserException {
        return getPairState(getServerInfo(true));
    }

    public PairingManager.PairState getPairState(String serverInfo) throws IOException, XmlPullParserException {
        return NvHTTP.getXmlString(serverInfo, "PairStatus", true).equals("1") ?
                PairState.PAIRED : PairState.NOT_PAIRED;
    }

    public long getMaxLumaPixelsH264(String serverInfo) throws XmlPullParserException, IOException {
        String str = getXmlString(serverInfo, "MaxLumaPixelsH264", false);
        return str != null ? Long.parseLong(str) : 0;
    }

    public long getMaxLumaPixelsHEVC(String serverInfo) throws XmlPullParserException, IOException {
        String str = getXmlString(serverInfo, "MaxLumaPixelsHEVC", false);
        return str != null ? Long.parseLong(str) : 0;
    }

    public long getServerCodecModeSupport(String serverInfo) throws XmlPullParserException, IOException {
        String str = getXmlString(serverInfo, "ServerCodecModeSupport", false);
        return str != null ? Long.parseLong(str) : 0;
    }

    public String getGpuType(String serverInfo) throws XmlPullParserException, IOException {
        return getXmlString(serverInfo, "gputype", false);
    }

    public String getGfeVersion(String serverInfo) throws XmlPullParserException, IOException {
        return getXmlString(serverInfo, "GfeVersion", false);
    }

    public boolean supports4K(String serverInfo) throws XmlPullParserException, IOException {
        String gfeVersionStr = getXmlString(serverInfo, "GfeVersion", false);
        return gfeVersionStr != null && !gfeVersionStr.startsWith("2.");
    }

    public int getCurrentGame(String serverInfo) throws IOException, XmlPullParserException {
        return ServerInfoXmlParser.parse(serverInfo).resolveCurrentGameId();
    }

    public int getHttpsPort(String serverInfo) {
        try {
            return Integer.parseInt(getXmlString(serverInfo, "HttpsPort", true));
        } catch (XmlPullParserException | IOException | NumberFormatException e) {
            return DEFAULT_HTTPS_PORT;
        }
    }

    public int getExternalPort(String serverInfo) {
        try {
            return Integer.parseInt(getXmlString(serverInfo, "ExternalPort", true));
        } catch (XmlPullParserException | IOException | NumberFormatException e) {
            return baseUrlHttp.port();
        }
    }

    public NvApp getAppById(int appId) throws IOException, XmlPullParserException {
        LinkedList<NvApp> appList = getAppList();
        for (NvApp appFromList : appList) {
            if (appFromList.getAppId() == appId) {
                return appFromList;
            }
        }
        return null;
    }

    public NvApp getAppByName(String appName) throws IOException, XmlPullParserException {
        LinkedList<NvApp> appList = getAppList();
        for (NvApp appFromList : appList) {
            if (appFromList.getAppName().equalsIgnoreCase(appName)) {
                return appFromList;
            }
        }
        return null;
    }

    public PairingManager getPairingManager() { return pm; }

    public static LinkedList<NvApp> getAppListByReader(Reader r) throws XmlPullParserException, IOException {
        XmlPullParserFactory factory = XmlPullParserFactory.newInstance();
        factory.setNamespaceAware(true);
        XmlPullParser xpp = factory.newPullParser();

        xpp.setInput(r);
        int eventType = xpp.getEventType();
        LinkedList<NvApp> appList = new LinkedList<>();
        ArrayDeque<String> currentTag = new ArrayDeque<>(8);
        boolean rootTerminated = false;

        while (eventType != XmlPullParser.END_DOCUMENT) {
            switch (eventType) {
                case XmlPullParser.START_TAG:
                    if ("root".equals(xpp.getName())) {
                        ServerInfoXmlParser.verifyResponseStatus(xpp);
                    }
                    currentTag.push(xpp.getName());
                    if ("App".equals(xpp.getName())) {
                        appList.addLast(new NvApp());
                    }
                    break;
                case XmlPullParser.END_TAG:
                    if (!currentTag.isEmpty()) {
                        currentTag.pop();
                    }
                    if ("root".equals(xpp.getName())) {
                        rootTerminated = true;
                    }
                    break;
                case XmlPullParser.TEXT:
                    if (!appList.isEmpty() && !currentTag.isEmpty()) {
                        NvApp app = appList.getLast();
                        String tag = currentTag.peek();
                        if ("AppTitle".equals(tag)) {
                            app.setAppName(xpp.getText());
                        } else if ("UUID".equals(tag)) {
                            app.setAppUUID(xpp.getText());
                        } else if ("IDX".equals(tag)) {
                            app.setAppIndex(Integer.parseInt(xpp.getText()));
                        } else if ("ID".equals(tag)) {
                            app.setAppId(xpp.getText());
                        } else if ("IsHdrSupported".equals(tag)) {
                            app.setHdrSupported("1".equals(xpp.getText()));
                        }
                    }
                    break;
                default:
                    break;
            }
            eventType = xpp.next();
        }

        if (!rootTerminated) {
            throw new XmlPullParserException("Malformed XML: Root tag was not terminated");
        }

        ListIterator<NvApp> i = appList.listIterator();
        while (i.hasNext()) {
            NvApp app = i.next();
            if (!app.isInitialized()) {
                LimeLog.warning("GFE returned incomplete app: " + app.getAppId() + " " + app.getAppName());
                i.remove();
            }
        }

        return appList;
    }

    public String getAppListRaw() throws IOException { return openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "applist"); }

    public LinkedList<NvApp> getAppList() throws HostHttpResponseException, IOException, XmlPullParserException {
        if (verbose) {
            return getAppListByReader(new StringReader(getAppListRaw()));
        } else {
            final ResponseBody resp = openHttpConnection(httpClientLongConnectTimeout, getHttpsUrl(true), "applist", null, null);
            final okhttp3.Call trackedCall = activeCall;
            try {
                return getAppListByReader(new InputStreamReader(resp.byteStream()));
            } finally {
                resp.close();
                releaseActiveCall(trackedCall);
            }
        }
    }

    String executePairingCommand(String additionalArguments, boolean enableReadTimeout) throws HostHttpResponseException, IOException {
        return openHttpConnectionToString(enableReadTimeout ? httpClientLongConnectTimeout : httpClientLongConnectNoReadTimeout,
                baseUrlHttp, "pair", "updateState=1&" + additionalArguments);
    }

    String executePairingChallenge() throws HostHttpResponseException, IOException {
        return openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true),
                "pair", "updateState=1&phrase=pairchallenge");
    }

    public void unpair() throws IOException { openHttpConnectionToString(httpClientLongConnectTimeout, baseUrlHttp, "unpair"); }

    public InputStream getBoxArt(NvApp app) throws IOException {
        final ResponseBody resp = openHttpConnection(httpClientLongConnectTimeout, getHttpsUrl(true), "appasset", "appid=" + app.getAppId() + "&AssetType=2&AssetIdx=0", null);
        final okhttp3.Call trackedCall = activeCall;
        return new FilterInputStream(resp.byteStream()) {
            @Override
            public void close() throws IOException {
                try {
                    super.close();
                } finally {
                    resp.close();
                    releaseActiveCall(trackedCall);
                }
            }
        };
    }

    public int getServerMajorVersion(String serverInfo) throws XmlPullParserException, IOException { return getServerAppVersionQuad(serverInfo)[0]; }

    public int[] getServerAppVersionQuad(String serverInfo) throws XmlPullParserException, IOException {
        String serverVersion = getServerVersion(serverInfo);
        if (serverVersion == null) {
            throw new IllegalArgumentException("Missing server version field");
        }
        String[] serverVersionSplit = serverVersion.split("\\.");
        if (serverVersionSplit.length != 4) {
            throw new IllegalArgumentException("Malformed server version field: " + serverVersion);
        }
        int[] ret = new int[serverVersionSplit.length];
        for (int i = 0; i < ret.length; i++) {
            ret[i] = Integer.parseInt(serverVersionSplit[i]);
        }
        return ret;
    }

    public boolean launchApp(ConnectionContext context, String verb, String appUUID, int appId, boolean enableHdr) throws IOException, XmlPullParserException {
        float fps = context.isNvidiaServerSoftware && context.streamConfig.getLaunchRefreshRate() > 60 ?
                0 : context.streamConfig.getLaunchRefreshRate();

        int fpsInt = (int) fps;

        if (fpsInt != fps) {
            fpsInt = (int) (fps * 1000);
        }

        boolean enableSops = context.streamConfig.getSops();
        if (context.isNvidiaServerSoftware) {
            if (context.negotiatedWidth * context.negotiatedHeight > 1280 * 720 &&
                    context.negotiatedWidth * context.negotiatedHeight != 1920 * 1080 &&
                    context.negotiatedWidth * context.negotiatedHeight != 3840 * 2160) {
                LimeLog.info("Disabling SOPS due to non-standard resolution: " + context.negotiatedWidth + "x" + context.negotiatedHeight);
                enableSops = false;
            }
        }

        String xmlStr = openHttpConnectionToString(httpClientLongConnectNoReadTimeout, getHttpsUrl(true), verb,
            "appid=" + appId +
            (appUUID == null ? "" : ("&appuuid=" + appUUID)) +
            "&mode=" + context.negotiatedWidth + "x" + context.negotiatedHeight + "x" + fpsInt +
            "&scaleFactor=" + context.streamConfig.getResolutionScaleFactor() +
            "&additionalStates=1&sops=" + (enableSops ? 1 : 0) +
            "&rikey=" + NetHelper.bytesToHex(context.riKey.getEncoded(), true) +
            "&rikeyid=" + context.riKeyId +
            (!enableHdr ? "" : "&hdrMode=1&clientHdrCapVersion=0&clientHdrCapSupportedFlagsInUint32=0&clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1&clientHdrCapDisplayData=0x0x0x0x0x0x0x0x0x0x0") +
            "&virtualDisplay=" + (context.streamConfig.getVirtualDisplay() ? 1 : 0) +
            "&localAudioPlayMode=" + (context.streamConfig.getPlayLocalAudio() ? 1 : 0) +
            "&surroundAudioInfo=" + context.streamConfig.getAudioConfiguration().getSurroundAudioInfo() +
            "&remoteControllersBitmap=" + context.streamConfig.getAttachedGamepadMask() +
            "&gcmap=" + context.streamConfig.getAttachedGamepadMask() +
            "&gcpersist=" + (context.streamConfig.getPersistGamepadsAfterDisconnect() ? 1 : 0) +
            MoonBridge.getLaunchUrlQueryParameters());
        if ((verb.equals("launch") && !getXmlString(xmlStr, "gamesession", true).equals("0") ||
                (verb.equals("resume") && !getXmlString(xmlStr, "resume", true).equals("0")))) {
            context.rtspSessionUrl = getXmlString(xmlStr, "sessionUrl0", false);
            return true;
        }
        return false;
    }

    public boolean quitApp() throws IOException, XmlPullParserException {
        String xmlStr = openHttpConnectionToString(httpClientLongConnectNoReadTimeout, getHttpsUrl(true), "cancel");
        if (getXmlString(xmlStr, "cancel", true).equals("0")) {
            return false;
        }

        if (getCurrentGame(getServerInfo(true)) != 0) {
            throw new HostHttpResponseException(599, "");
        }

        return true;
    }

    public Boolean sendClipboard(String content) throws IOException {
        String resp = openHttpConnectionToString(httpClientLongConnectTimeout, getHttpsUrl(true), "actions/clipboard", "type=text", RequestBody.create(content, MediaType.parse("text/plain")));
        return resp.isEmpty();
    }
}
