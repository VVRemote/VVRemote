package com.limelight.update;

import android.content.Context;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.BuildConfig;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;

/**
 * Manages persistent update APK storage under {@code files/updates} (immune to mid-install
 * {@code StorageManager} cache eviction), post-upgrade stale APK cleanup, and pre-install
 * {@link PackageManager#getPackageArchiveInfo} archive & signing-key compatibility checks.
 */
public final class AppUpdateStorageHelper {

    private AppUpdateStorageHelper() {
    }

    @NonNull
    public static File getUpdatesDir(@NonNull Context context) {
        return new File(context.getFilesDir(), "updates");
    }

    public static void cleanupStaleUpdateFiles(@NonNull Context context, @Nullable String keepAssetName) {
        deleteDirectoryChildren(new File(context.getCacheDir(), "updates"), null);
        deleteDirectoryChildren(getUpdatesDir(context), keepAssetName);
    }

    public static void cleanupInstalledUpdatesOnStartup(@NonNull Context context) {
        deleteDirectoryChildren(new File(context.getCacheDir(), "updates"), null);
        File dir = getUpdatesDir(context);
        File[] children = dir.listFiles();
        if (children == null) return;
        for (File f : children) {
            String name = f.getName();
            if (name.endsWith(".part")) {
                //noinspection ResultOfMethodCallIgnored
                f.delete();
                continue;
            }
            if (name.toLowerCase(Locale.US).endsWith(".apk")) {
                try {
                    PackageInfo info = context.getPackageManager()
                            .getPackageArchiveInfo(f.getAbsolutePath(), 0);
                    if (info == null || versionCode(info) <= BuildConfig.VERSION_CODE) {
                        //noinspection ResultOfMethodCallIgnored
                        f.delete();
                    }
                } catch (RuntimeException ignored) {
                    //noinspection ResultOfMethodCallIgnored
                    f.delete();
                }
            }
        }
    }

    private static void deleteDirectoryChildren(@NonNull File dir, @Nullable String keepExactName) {
        File[] files = dir.listFiles();
        if (files == null) return;
        for (File f : files) {
            if (keepExactName != null && keepExactName.equals(f.getName())) continue;
            //noinspection ResultOfMethodCallIgnored
            f.delete();
        }
        if (keepExactName == null) {
            //noinspection ResultOfMethodCallIgnored
            dir.delete();
        }
    }

    @NonNull
    public static String computeFileSha256Hex(@NonNull File file) throws IOException {
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
        byte[] buf = new byte[32 * 1024];
        try (InputStream in = new FileInputStream(file)) {
            int n;
            while ((n = in.read(buf)) != -1) {
                digest.update(buf, 0, n);
            }
        }
        return AppUpdateChecker.bytesToLowerHex(digest.digest());
    }

    static void copyFileFallback(@NonNull File src, @NonNull File dst) throws IOException {
        byte[] buf = new byte[32 * 1024];
        try (InputStream in = new FileInputStream(src);
             FileOutputStream out = new FileOutputStream(dst)) {
            int n;
            while ((n = in.read(buf)) != -1) {
                out.write(buf, 0, n);
            }
            out.getFD().sync();
        }
    }

    @NonNull
    @SuppressWarnings("deprecation")
    public static AppUpdateChecker.ApkCompatibility inspectVerifiedApk(
            @NonNull Context context,
            @NonNull File verifiedApk, int expectedBuild
    ) {
        PackageManager pm = context.getPackageManager();
        int archiveFlags = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                ? PackageManager.GET_SIGNING_CERTIFICATES
                : PackageManager.GET_SIGNATURES;
        try {
            PackageInfo archive = pm.getPackageArchiveInfo(verifiedApk.getAbsolutePath(), archiveFlags);
            if (archive == null || archive.packageName == null || archive.packageName.isEmpty()) {
                return AppUpdateChecker.ApkCompatibility.CORRUPT_ARCHIVE;
            }
            if (versionCode(archive) != expectedBuild) return AppUpdateChecker.ApkCompatibility.CORRUPT_ARCHIVE;
            return comparePackages(pm.getPackageInfo(context.getPackageName(), archiveFlags), archive);
        } catch (PackageManager.NameNotFoundException | RuntimeException unavailable) {
            return AppUpdateChecker.ApkCompatibility.CORRUPT_ARCHIVE;
        }
    }

    @SuppressWarnings("deprecation")
    private static long versionCode(PackageInfo info) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.P ? info.getLongVersionCode() : info.versionCode;
    }

    static AppUpdateChecker.ApkCompatibility comparePackages(PackageInfo installed, PackageInfo archive) {
        long installedCode = versionCode(installed);
        long archiveCode = versionCode(archive);
        if (installed.packageName == null || !installed.packageName.equals(archive.packageName)
                || archiveCode <= installedCode) {
            return AppUpdateChecker.ApkCompatibility.SIGNATURE_OR_DOWNGRADE_CONFLICT;
        }
        Set<String> expected = extractCertDigests(installed);
        Set<String> actual = extractCertDigests(archive);
        if (expected.isEmpty() || actual.isEmpty() || !expected.equals(actual)) {
            return AppUpdateChecker.ApkCompatibility.SIGNATURE_OR_DOWNGRADE_CONFLICT;
        }
        return AppUpdateChecker.ApkCompatibility.COMPATIBLE;
    }

    @NonNull
    @SuppressWarnings("deprecation")
    private static Set<String> extractCertDigests(@NonNull PackageInfo info) {
        Set<String> out = new HashSet<>();
        Signature[] sigs = null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P && info.signingInfo != null) {
            sigs = info.signingInfo.getApkContentsSigners();
        }
        if ((sigs == null || sigs.length == 0) && info.signatures != null) {
            sigs = info.signatures;
        }
        if (sigs == null) return out;
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            for (Signature s : sigs) {
                if (s != null) out.add(AppUpdateChecker.bytesToLowerHex(md.digest(s.toByteArray())));
            }
        } catch (NoSuchAlgorithmException ignored) {
        }
        return out;
    }
}
