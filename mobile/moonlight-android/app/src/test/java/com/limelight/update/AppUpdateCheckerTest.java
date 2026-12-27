package com.limelight.update;

import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Bundle;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.vibe.files.OpenApkActivity;

import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;

import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.concurrent.atomic.AtomicBoolean;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34)
public class AppUpdateCheckerTest {

    @Rule
    public final TemporaryFolder tempFolder = new TemporaryFolder();

    @Test
    @SuppressWarnings("deprecation")
    public void installerRequiresSameApplicationAndSignersAndAnIncreasingCode() {
        PackageInfo installed = new PackageInfo();
        PackageInfo next = new PackageInfo();
        next.packageName = installed.packageName = "com.github.vvremote.app";
        installed.versionCode = 10000;
        next.versionCode = 10001;
        Signature signer = new Signature(new byte[]{4, 5, 6});
        installed.signatures = next.signatures = new Signature[]{signer};
        AppUpdateChecker.ApkCompatibility reject =
                AppUpdateChecker.ApkCompatibility.SIGNATURE_OR_DOWNGRADE_CONFLICT;
        assertEquals(AppUpdateChecker.ApkCompatibility.COMPATIBLE,
                AppUpdateStorageHelper.comparePackages(installed, next));
        next.packageName += ".other";
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
        next.packageName = installed.packageName;
        next.versionCode = 10000;
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
        next.versionCode = 9999;
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
        next.versionCode = 10001;
        next.signatures = null;
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
        next.signatures = new Signature[]{new Signature(new byte[]{9})};
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
        next.signatures = new Signature[]{signer, new Signature(new byte[]{9})};
        assertEquals(reject, AppUpdateStorageHelper.comparePackages(installed, next));
    }

    private static String release(String tag, int build, boolean preview, boolean draft) {
        String file = "VVRemote-android-arm64-v8a.apk";
        com.google.gson.JsonObject asset = new com.google.gson.JsonObject();
        asset.addProperty("name", file);
        asset.addProperty("label", file + " (build " + build + ")");
        asset.addProperty("browser_download_url", "https://github.com/VVRemote/VVRemote/releases/download/" + tag + "/" + file);
        asset.addProperty("digest", "sha256:" + new String(new char[64]).replace((char)0, 'a'));
        com.google.gson.JsonArray assets = new com.google.gson.JsonArray();
        assets.add(asset);
        com.google.gson.JsonObject out = new com.google.gson.JsonObject();
        out.addProperty("tag_name", tag);
        out.addProperty("draft", draft);
        out.addProperty("prerelease", preview);
        out.add("assets", assets);
        return out.toString();
    }

    @Test public void onlyBuildNumbersDecideUpdatesWithinTheSelectedChannel() throws Exception {
        String json = "[" + release("v1.0.4-rc.1",10029,true,false) + ","
                + release("v9.0.0",9900,false,false) + "," + release("v1.0.3",10026,false,false)
                + "," + release("v2.0.0",11000,false,true) + "]";
        String[] abi = {"arm64-v8a"};
        assertEquals(10026,AppUpdateChecker.selectUpdate("1.0.3",10023,json,abi,false,false).latestBuild);
        assertEquals(10029,AppUpdateChecker.selectUpdate("1.0.3",10023,json,abi,false,true).latestBuild);
        assertFalse(AppUpdateChecker.selectUpdate("1.0.3",10026,json,abi,false,false).hasUpdate);
        assertFalse(AppUpdateChecker.selectUpdate("1.0.4-rc.1",10029,json,abi,false,false).hasUpdate);
        assertFalse(AppUpdateChecker.selectUpdate("1.0.4-rc.1",10029,json,abi,false,true).hasUpdate);
        assertFalse(AppUpdateChecker.selectUpdate("1.0",1,"["+release("v9.0",123,false,false).replace("build 123","build ?")+"]",abi,false,false).hasUpdate);
        assertEquals(0,AppUpdateChecker.buildNumber("tablet.apk","unrelated.apk (build 10030)"));
    }

    @Test
    public void releaseJsonSelectsMatchingAbiApkAndRejectsForeignAbiOnlyReleases() throws Exception {
        String releaseJson = "{\n"
                + "  \"tag_name\": \"v1.2.0\",\n"
                + "  \"draft\": false,\n"
                + "  \"prerelease\": false,\n"
                + "  \"html_url\": \"https://github.com/VVRemote/VVRemote/releases/tag/v1.2.0\",\n"
                + "  \"body\": \"Fix P2P stutter and add 3-tier bitrates\",\n"
                + "  \"assets\": [\n"
                + "    {\n"
                + "      \"name\": \"SHA256SUMS.txt\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/SHA256SUMS.txt\"\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"VVRemote-v1.2.0-android-x86_64.apk\",\n"
                + "      \"label\": \"VVRemote-v1.2.0-android-x86_64.apk (build 10020)\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-android-x86_64.apk\",\n"
                + "      \"size\": 21000000\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"VVRemote-v1.2.0-android-arm64-v8a.apk\",\n"
                + "      \"label\": \"VVRemote-v1.2.0-android-arm64-v8a.apk (build 10020)\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.2.0/VVRemote-v1.2.0-android-arm64-v8a.apk\",\n"
                + "      \"size\": 19500000\n"
                + "    }\n"
                + "  ]\n"
                + "}";

        AppUpdateChecker.ReleaseReport armReport = AppUpdateChecker.selectUpdate(
                "1.0.0", 10000, "["+releaseJson+"]", new String[]{"arm64-v8a", "armeabi-v7a"}, false, false);
        assertTrue(armReport.hasUpdate);
        assertTrue(armReport.canInAppInstall);
        assertEquals("1.2.0", armReport.latestVersion);
        assertEquals("VVRemote-v1.2.0-android-arm64-v8a.apk", armReport.assetName);
        assertTrue(armReport.sha256Url.endsWith("/SHA256SUMS.txt"));

        AppUpdateChecker.ReleaseReport x86OnlyDevice = AppUpdateChecker.selectUpdate(
                "1.0.0", 10000, "["+releaseJson+"]", new String[]{"x86"}, false, false);
        assertFalse(x86OnlyDevice.hasUpdate);
        assertFalse(x86OnlyDevice.canInAppInstall);
        assertEquals("", x86OnlyDevice.assetName);
    }

    @Test
    public void sha256VerifierFinalizesAuthenticApkAndDeletesTamperedDownload() throws Exception {
        byte[] authenticBytes = "VVRemote-signed-apk-payload-v1.2.0".getBytes(StandardCharsets.UTF_8);
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        byte[] digest = md.digest(authenticBytes);
        StringBuilder sb = new StringBuilder(64);
        for (byte b : digest) {
            sb.append(String.format("%02x", b & 0xFF));
        }
        String expectedHex = sb.toString();

        String sums = expectedHex + "  VVRemote-v1.2.0-android-arm64-v8a.apk\n";
        assertEquals(expectedHex,
                AppUpdateChecker.parseSha256SumsForAsset(sums, "VVRemote-v1.2.0-android-arm64-v8a.apk"));

        File dir = tempFolder.newFolder("updates");
        File partOk = new File(dir, "VVRemote-v1.2.0-android-arm64-v8a.apk.part");
        File finalOk = new File(dir, "VVRemote-v1.2.0-android-arm64-v8a.apk");
        AppUpdateChecker.verifyAndFinalizeDownload(
                new ByteArrayInputStream(authenticBytes),
                authenticBytes.length,
                expectedHex,
                partOk,
                finalOk,
                null
        );
        assertFalse(partOk.exists());
        assertTrue(finalOk.isFile());
        assertEquals(authenticBytes.length, finalOk.length());

        // Tampered stream must fail closed and delete both .part and target APK!
        byte[] tampered = "VVRemote-TAMPERED-apk-payload-v1.2.0".getBytes(StandardCharsets.UTF_8);
        File partBad = new File(dir, "VVRemote-v1.2.0-android-arm64-v8a.apk.part");
        try {
            AppUpdateChecker.verifyAndFinalizeDownload(
                    new ByteArrayInputStream(tampered),
                    tampered.length,
                    expectedHex,
                    partBad,
                    finalOk,
                    null
            );
            fail("Tampered APK payload must throw SecurityException");
        } catch (SecurityException expected) {
            assertFalse(partBad.exists());
            assertFalse(finalOk.exists());
        }
    }

    @Test
    public void truncatedDownloadThrowsIoExceptionNotTamperAlarmAndCancellationCleansTempFile() throws Exception {
        byte[] fullBytes = "VVRemote-signed-apk-payload-v1.3.0-complete".getBytes(StandardCharsets.UTF_8);
        MessageDigest md = MessageDigest.getInstance("SHA-256");
        String expectedHex = AppUpdateChecker.bytesToLowerHex(md.digest(fullBytes));

        File dir = tempFolder.newFolder("updates-trunc");
        File partTrunc = new File(dir, "trunc.apk.part");
        File finalTrunc = new File(dir, "trunc.apk");
        byte[] halfBytes = "VVRemote-signed-apk".getBytes(StandardCharsets.UTF_8);
        try {
            AppUpdateChecker.verifyAndFinalizeDownload(
                    new ByteArrayInputStream(halfBytes),
                    fullBytes.length,
                    expectedHex,
                    partTrunc,
                    finalTrunc,
                    null
            );
            fail("Truncated download must throw IOException");
        } catch (SecurityException wrongType) {
            fail("Network truncation must report IOException rather than false-positive SHA-256 SecurityException");
        } catch (IOException expected) {
            assertFalse(partTrunc.exists());
            assertFalse(finalTrunc.exists());
        }

        AtomicBoolean cancelled = new AtomicBoolean(true);
        File partCancel = new File(dir, "cancel.apk.part");
        File finalCancel = new File(dir, "cancel.apk");
        try {
            AppUpdateChecker.verifyAndFinalizeDownload(
                    new ByteArrayInputStream(fullBytes),
                    fullBytes.length,
                    expectedHex,
                    partCancel,
                    finalCancel,
                    cancelled,
                    null
            );
            fail("Cancelled download must throw DownloadCancelledException");
        } catch (AppUpdateChecker.DownloadCancelledException expected) {
            assertFalse(partCancel.exists());
            assertFalse(finalCancel.exists());
        }
    }

    @Test
    public void multiChecksumRankingAndFlavorFilteringPreferExactAndMatchingFlavorAssets() throws Exception {
        String releaseJson = "{\n"
                + "  \"tag_name\": \"v1.3.0\",\n"
                + "  \"draft\": false,\n"
                + "  \"prerelease\": false,\n"
                + "  \"assets\": [\n"
                + "    {\n"
                + "      \"name\": \"SHA256SUMS.txt\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.3.0/SHA256SUMS.txt\"\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"SHA256SUMS-android.txt\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.3.0/SHA256SUMS-android.txt\"\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"VVRemote-v1.3.0-android-root-arm64-v8a.apk\",\n"
                + "      \"label\": \"VVRemote-v1.3.0-android-root-arm64-v8a.apk (build 10020)\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.3.0/VVRemote-v1.3.0-android-root-arm64-v8a.apk\"\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"VVRemote-v1.3.0-android-arm64-v8a-unsigned.apk\",\n"
                + "      \"label\": \"VVRemote-v1.3.0-android-arm64-v8a-unsigned.apk (build 10020)\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.3.0/VVRemote-v1.3.0-android-arm64-v8a-unsigned.apk\"\n"
                + "    },\n"
                + "    {\n"
                + "      \"name\": \"VVRemote-v1.3.0-android-arm64-v8a.apk\",\n"
                + "      \"label\": \"VVRemote-v1.3.0-android-arm64-v8a.apk (build 10020)\",\n"
                + "      \"browser_download_url\": \"https://github.com/VVRemote/VVRemote/releases/download/v1.3.0/VVRemote-v1.3.0-android-arm64-v8a.apk\"\n"
                + "    }\n"
                + "  ]\n"
                + "}";

        AppUpdateChecker.ReleaseReport nonRoot = AppUpdateChecker.selectUpdate(
                "1.0.0", 10000, "["+releaseJson+"]", new String[]{"arm64-v8a"}, false, false);
        assertEquals("VVRemote-v1.3.0-android-arm64-v8a.apk", nonRoot.assetName);
        assertTrue(nonRoot.sha256Url.endsWith("/SHA256SUMS-android.txt"));
        assertEquals(2, nonRoot.sha256Urls.size());
    }

    @Test
    public void openApkActivityResumesInstallerAfterProcessRecreationFromUnknownSourcesSettings() {
        android.content.Context ctx = ApplicationProvider.getApplicationContext();
        Shadows.shadowOf(ctx.getPackageManager()).setCanRequestPackageInstalls(true);

        Uri apkUri = Uri.parse("content://" + ctx.getPackageName() + ".fileprovider/files/updates/VVRemote-v1.3.0-android-arm64-v8a.apk");
        Intent launch = new Intent(ctx, OpenApkActivity.class).setData(apkUri);

        // Simulate Android 11-16 recreating OpenApkActivity in a new process with savedInstanceState
        // (waitingForSourceSettings = true) right after the user enabled "Allow from this source".
        Bundle recreatedState = new Bundle();
        recreatedState.putBoolean("waitingForSourceSettings", true);

        ActivityController<OpenApkActivity> controller = Robolectric.buildActivity(OpenApkActivity.class, launch);
        controller.create(recreatedState).start().resume();

        Intent nextStarted = Shadows.shadowOf(controller.get()).getNextStartedActivity();
        assertNotNull("OpenApkActivity must launch system installer onResume after process recreation", nextStarted);
        assertEquals(Intent.ACTION_VIEW, nextStarted.getAction());
        assertEquals(apkUri, nextStarted.getData());
        assertNotNull("ClipData must be populated so OEM installer trampolines receive FileProvider read grant",
                nextStarted.getClipData());
        assertTrue((nextStarted.getFlags() & Intent.FLAG_GRANT_READ_URI_PERMISSION) != 0);
        assertTrue(controller.get().isFinishing());
    }

    @Test
    public void backgroundNotificationPostsProgressReadyAndCancelsCleanly() {
        android.content.Context ctx = ApplicationProvider.getApplicationContext();
        android.app.NotificationManager nm =
                (android.app.NotificationManager) ctx.getSystemService(android.content.Context.NOTIFICATION_SERVICE);
        assertNotNull(nm);

        AppUpdateNotificationHelper.showProgress(ctx, "VVRemote-v1.3.0-android-arm64-v8a.apk", 45);
        assertEquals(1, Shadows.shadowOf(nm).size());

        Uri apkUri = Uri.parse("content://" + ctx.getPackageName() + ".fileprovider/files/updates/VVRemote-v1.3.0-android-arm64-v8a.apk");
        AppUpdateNotificationHelper.showReadyToInstall(ctx, "1.3.0", apkUri);
        assertEquals(1, Shadows.shadowOf(nm).size());

        AppUpdateCancelReceiver receiver = new AppUpdateCancelReceiver();
        receiver.onReceive(ctx, new Intent(AppUpdateCancelReceiver.ACTION_CANCEL_UPDATE));
        assertEquals(0, Shadows.shadowOf(nm).size());
    }

    private static class StubHttpsConnection extends javax.net.ssl.HttpsURLConnection {
        private final int statusCode;
        private final String etag;
        private final byte[] body;
        String receivedIfNoneMatch;

        StubHttpsConnection(java.net.URL u, int statusCode, String etag, String body) {
            super(u);
            this.statusCode = statusCode;
            this.etag = etag;
            this.body = body != null ? body.getBytes(StandardCharsets.UTF_8) : new byte[0];
        }

        @Override
        public void setRequestProperty(String key, String value) {
            if ("If-None-Match".equalsIgnoreCase(key)) {
                receivedIfNoneMatch = value;
            }
        }

        @Override
        public int getResponseCode() {
            return statusCode;
        }

        @Override
        public String getHeaderField(String name) {
            return "ETag".equalsIgnoreCase(name) ? etag : null;
        }

        @Override
        public java.io.InputStream getInputStream() {
            return new ByteArrayInputStream(body);
        }

        @Override public void disconnect() {}
        @Override public boolean usingProxy() { return false; }
        @Override public void connect() {}
        @Override public String getCipherSuite() { return "TLS_AES_128_GCM_SHA256"; }
        @Override public java.security.cert.Certificate[] getLocalCertificates() { return new java.security.cert.Certificate[0]; }
        @Override public java.security.cert.Certificate[] getServerCertificates() { return new java.security.cert.Certificate[0]; }
    }

    @Test
    public void etagConditionalGetReusesBodyOn304AndRefreshesImmediatelyOnNewRelease() throws Exception {
        AppUpdateHttpCache.clearForTest();
        try {
            final String v1Json = "[" + release("v1.2.0", 10020, false, false) + "]";
            final String v2Json = "[" + release("v1.2.1", 10025, false, false) + "]";
            final java.util.concurrent.atomic.AtomicInteger callIdx =
                    new java.util.concurrent.atomic.AtomicInteger(0);
            final java.util.concurrent.atomic.AtomicReference<String> seenIfNoneMatch =
                    new java.util.concurrent.atomic.AtomicReference<>();

            AppUpdateHttpCache.setConnectionFactoryForTest(url -> {
                int step = callIdx.getAndIncrement();
                StubHttpsConnection conn;
                if (step == 0) {
                    conn = new StubHttpsConnection(url, 200, "\"etag-v1\"", v1Json);
                } else if (step == 1) {
                    conn = new StubHttpsConnection(url, 304, "\"etag-v1\"", "") {
                        @Override
                        public void setRequestProperty(String key, String value) {
                            super.setRequestProperty(key, value);
                            if ("If-None-Match".equalsIgnoreCase(key)) {
                                seenIfNoneMatch.set(value);
                            }
                        }
                    };
                } else {
                    conn = new StubHttpsConnection(url, 200, "\"etag-v2\"", v2Json);
                }
                return conn;
            });

            String first = AppUpdateHttpCache.fetchHttpsTextBlocking(
                    AppUpdateChecker.OFFICIAL_RELEASE_LIST_API, true);
            assertEquals(v1Json, first);

            String second = AppUpdateHttpCache.fetchHttpsTextBlocking(
                    AppUpdateChecker.OFFICIAL_RELEASE_LIST_API, true);
            assertEquals("\"etag-v1\"", seenIfNoneMatch.get());
            assertEquals(v1Json, second);

            String third = AppUpdateHttpCache.fetchHttpsTextBlocking(
                    AppUpdateChecker.OFFICIAL_RELEASE_LIST_API, true);
            assertEquals(v2Json, third);
        } finally {
            AppUpdateHttpCache.clearForTest();
        }
    }

    @Test
    public void completedDownloadProactivelyLaunchesInstallerOnAnyResumedUiActivityOrOnNextResume() {
        AppUpdatePromptHelper.resetStateForTest();
        try {
            android.content.Context ctx = ApplicationProvider.getApplicationContext();
            Uri apkUri = Uri.parse("content://" + ctx.getPackageName()
                    + ".fileprovider/files/updates/VVRemote-v1.3.0-android-arm64-v8a.apk");

            // Case 1: App is backgrounded when download finishes -> queues pending install + notification.
            assertFalse(AppUpdatePromptHelper.deliverVerifiedApkOnMainThread(ctx, null, apkUri, "1.3.0"));
            assertEquals(apkUri, AppUpdatePromptHelper.peekPendingInstallUriForTest());

            // User resumes any non-streaming UI Activity -> immediately launches OpenApkActivity.
            ActivityController<android.app.Activity> resumedCtrl =
                    Robolectric.buildActivity(android.app.Activity.class).create().start().resume();
            assertTrue(AppUpdatePromptHelper.consumePendingInstallIfReady(resumedCtrl.get()));
            assertNull(AppUpdatePromptHelper.peekPendingInstallUriForTest());
            Intent autoLaunched = Shadows.shadowOf(resumedCtrl.get()).getNextStartedActivity();
            assertNotNull(autoLaunched);
            assertEquals(OpenApkActivity.class.getName(), autoLaunched.getComponent().getClassName());
            assertEquals(apkUri, autoLaunched.getData());

            // Case 2: User navigated to another resumed UI Activity (even without window focus on origin)
            // when download completes -> proactively launches OpenApkActivity immediately.
            ActivityController<android.app.Activity> settingsCtrl =
                    Robolectric.buildActivity(android.app.Activity.class).create().start().resume();
            AppUpdatePromptHelper.noteResumedActivityForTest(settingsCtrl.get());
            assertTrue(AppUpdatePromptHelper.deliverVerifiedApkOnMainThread(ctx, null, apkUri, "1.3.0"));
            Intent immediate = Shadows.shadowOf(settingsCtrl.get()).getNextStartedActivity();
            assertNotNull(immediate);
            assertEquals(OpenApkActivity.class.getName(), immediate.getComponent().getClassName());
        } finally {
            AppUpdatePromptHelper.resetStateForTest();
        }
    }
}
