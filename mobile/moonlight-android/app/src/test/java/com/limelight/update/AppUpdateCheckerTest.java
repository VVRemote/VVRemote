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
}
