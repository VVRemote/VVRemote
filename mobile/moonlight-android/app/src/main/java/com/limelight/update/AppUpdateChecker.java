package com.limelight.update;

import android.content.Context;
import android.net.Uri;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.FileProvider;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.BuildConfig;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

import javax.net.ssl.HttpsURLConnection;

/**
 * Queries official GitHub Releases ({@code VVRemote/VVRemote}), selects the device-ABI signed APK,
 * verifies its cryptographic SHA-256 digest against {@code SHA256SUMS.txt}, and exposes a
 * {@link FileProvider} URI for {@link com.limelight.vibe.files.OpenApkActivity}.
 */
public final class AppUpdateChecker {

    public static final String OFFICIAL_LATEST_RELEASE_API =
            "https://api.github.com/repos/VVRemote/VVRemote/releases/latest";
    public static final String OFFICIAL_RELEASES_HTML_URL =
            "https://github.com/VVRemote/VVRemote/releases/latest";
    private static final String OFFICIAL_RELEASE_PAGE_PREFIX =
            "https://github.com/VVRemote/VVRemote/releases";
    private static final String OFFICIAL_DOWNLOAD_PREFIX =
            "https://github.com/VVRemote/VVRemote/releases/download/";
    private static final String[] KNOWN_ANDROID_ABIS = {
            "arm64-v8a", "armeabi-v7a", "x86_64", "x86"
    };

    private static final long MAX_APK_BYTES = 512L * 1024 * 1024;

    public interface Progress { void accept(int percent); }

    public enum ApkCompatibility {
        COMPATIBLE,
        CORRUPT_ARCHIVE,
        SIGNATURE_OR_DOWNGRADE_CONFLICT
    }

    public static final class DownloadCancelledException extends IOException {
        public DownloadCancelledException() {
            super("Update download cancelled");
        }
    }

    public static final class ReleaseReport {
        public final String currentVersion;
        public final String latestVersion;
        public final boolean hasUpdate;
        public final String releaseNotes;
        public final String releaseUrl;
        public final String assetName;
        public final String assetUrl;
        public final long assetSizeBytes;
        public final String sha256Url;
        public final List<String> sha256Urls;
        public final String expectedSha256;
        public final boolean canInAppInstall;

        public ReleaseReport(
                @NonNull String currentVersion,
                @NonNull String latestVersion,
                boolean hasUpdate,
                @NonNull String releaseNotes,
                @NonNull String releaseUrl,
                @NonNull String assetName,
                @NonNull String assetUrl,
                long assetSizeBytes,
                @NonNull String sha256Url,
                @NonNull String expectedSha256,
                boolean canInAppInstall
        ) {
            this(currentVersion, latestVersion, hasUpdate, releaseNotes, releaseUrl,
                    assetName, assetUrl, assetSizeBytes, sha256Url,
                    sha256Url.isEmpty() ? Collections.emptyList() : Collections.singletonList(sha256Url),
                    expectedSha256, canInAppInstall);
        }

        public ReleaseReport(
                @NonNull String currentVersion,
                @NonNull String latestVersion,
                boolean hasUpdate,
                @NonNull String releaseNotes,
                @NonNull String releaseUrl,
                @NonNull String assetName,
                @NonNull String assetUrl,
                long assetSizeBytes,
                @NonNull String sha256Url,
                @NonNull List<String> sha256Urls,
                @NonNull String expectedSha256,
                boolean canInAppInstall
        ) {
            this.currentVersion = currentVersion;
            this.latestVersion = latestVersion;
            this.hasUpdate = hasUpdate;
            this.releaseNotes = releaseNotes;
            this.releaseUrl = releaseUrl;
            this.assetName = assetName;
            this.assetUrl = assetUrl;
            this.assetSizeBytes = assetSizeBytes;
            this.sha256Url = sha256Url;
            this.sha256Urls = Collections.unmodifiableList(new ArrayList<>(sha256Urls));
            this.expectedSha256 = expectedSha256;
            this.canInAppInstall = canInAppInstall;
        }
    }

    private AppUpdateChecker() {
    }

    public static boolean isNewerVersion(@Nullable String currentRaw, @Nullable String candidateRaw) {
        int[] cur = parseSemverCore(currentRaw);
        int[] cand = parseSemverCore(candidateRaw);
        if (cur == null || cand == null) {
            return false;
        }
        // Never prompt normal users to upgrade onto a pre-release tag.
        if (cand[3] != 0) {
            return false;
        }
        for (int i = 0; i < 3; i++) {
            if (cand[i] > cur[i]) return true;
            if (cand[i] < cur[i]) return false;
        }
        return cur[3] != 0;
    }

    @Nullable
    private static int[] parseSemverCore(@Nullable String raw) {
        if (raw == null) return null;
        String s = stripLeadingV(raw.trim());
        if (s.isEmpty()) return null;
        int plusIdx = s.indexOf('+');
        if (plusIdx >= 0) s = s.substring(0, plusIdx);
        boolean hasPre = false;
        int dashIdx = s.indexOf('-');
        if (dashIdx >= 0) {
            hasPre = dashIdx + 1 < s.length();
            s = s.substring(0, dashIdx);
        }
        String[] parts = s.split("\\.");
        if (parts.length < 1 || parts.length > 3) return null;
        try {
            int major = Integer.parseInt(parts[0]);
            int minor = parts.length >= 2 ? Integer.parseInt(parts[1]) : 0;
            int patch = parts.length >= 3 ? Integer.parseInt(parts[2]) : 0;
            if (major < 0 || minor < 0 || patch < 0) return null;
            return new int[]{major, minor, patch, hasPre ? 1 : 0};
        } catch (NumberFormatException e) {
            return null;
        }
    }

    @NonNull
    public static String stripLeadingV(@Nullable String raw) {
        if (raw == null) return "";
        String t = raw.trim();
        while (!t.isEmpty() && (t.charAt(0) == 'v' || t.charAt(0) == 'V')) {
            t = t.substring(1);
        }
        return t;
    }

    public static boolean isAllowedReleasePageUrl(@Nullable String url) {
        if (url == null) return false;
        String u = url.trim();
        return u.equals(OFFICIAL_RELEASE_PAGE_PREFIX)
                || u.startsWith("https://github.com/VVRemote/VVRemote/releases/");
    }

    public static boolean isAllowedAssetDownloadUrl(@Nullable String url) {
        if (url == null) return false;
        String u = url.trim();
        if (!u.startsWith(OFFICIAL_DOWNLOAD_PREFIX) || u.contains("..")) return false;
        for (int i = 0; i < u.length(); i++) {
            if (Character.isWhitespace(u.charAt(i))) return false;
        }
        return true;
    }

    public static boolean isSafeApkAssetName(@Nullable String name) {
        if (name == null) return false;
        String n = name.trim();
        if (n.length() < 6 || n.length() > 128 || n.contains("..")) return false;
        for (int i = 0; i < n.length(); i++) {
            char c = n.charAt(i);
            boolean ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z')
                    || (c >= '0' && c <= '9') || c == '.' || c == '_' || c == '-';
            if (!ok) return false;
        }
        return n.toLowerCase(Locale.US).endsWith(".apk");
    }

    @Nullable
    public static String parseSha256SumsForAsset(@Nullable String sumsText, @Nullable String targetAssetName) {
        if (sumsText == null || targetAssetName == null) return null;
        String target = targetAssetName.trim();
        if (target.isEmpty()) return null;
        String[] lines = sumsText.split("\\r?\\n");
        for (String rawLine : lines) {
            String line = rawLine.trim();
            if (line.length() < 66 || line.startsWith("#")) continue;
            int ws = 0;
            while (ws < line.length() && !Character.isWhitespace(line.charAt(ws))) ws++;
            if (ws != 64) continue;
            String hash = line.substring(0, 64);
            if (!isHex64(hash)) continue;
            String rest = line.substring(64).trim();
            if (rest.startsWith("*")) rest = rest.substring(1).trim();
            int slash = Math.max(rest.lastIndexOf('/'), rest.lastIndexOf('\\'));
            String base = (slash >= 0 ? rest.substring(slash + 1) : rest).trim();
            if (base.equalsIgnoreCase(target)) {
                return hash.toLowerCase(Locale.US);
            }
        }
        return null;
    }

    public static boolean isHex64(@Nullable String s) {
        if (s == null || s.length() != 64) return false;
        for (int i = 0; i < 64; i++) {
            char c = s.charAt(i);
            boolean hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
            if (!hex) return false;
        }
        return true;
    }

    @NonNull
    public static ReleaseReport parseReleaseJson(
            @NonNull String currentVersion,
            @NonNull String jsonText,
            @NonNull String[] supportedAbis
    ) throws IOException {
        return parseReleaseJson(currentVersion, jsonText, supportedAbis, BuildConfig.ROOT_BUILD);
    }

    @NonNull
    public static ReleaseReport parseReleaseJson(
            @NonNull String currentVersion,
            @NonNull String jsonText,
            @NonNull String[] supportedAbis,
            boolean isRootFlavor
    ) throws IOException {
        final JsonObject root;
        try {
            root = JsonParser.parseString(jsonText).getAsJsonObject();
        } catch (RuntimeException badJson) {
            throw new IOException("Malformed GitHub release JSON", badJson);
        }
        boolean draft = optBool(root, "draft");
        boolean prerelease = optBool(root, "prerelease");
        String latestClean = stripLeadingV(optStr(root, "tag_name"));
        String curClean = stripLeadingV(currentVersion);
        boolean hasUpdate = !draft && !prerelease && isNewerVersion(curClean, latestClean);

        String rawHtml = optStr(root, "html_url").trim();
        String releaseUrl = isAllowedReleasePageUrl(rawHtml) ? rawHtml : OFFICIAL_RELEASES_HTML_URL;
        String notes = optStr(root, "body").trim();

        JsonArray assets = root.has("assets") && root.get("assets").isJsonArray()
                ? root.getAsJsonArray("assets") : null;
        String bestName = "";
        String bestUrl = "";
        long bestSize = 0L;
        String bestDigest = "";
        int bestScore = -1;
        List<String[]> rawChecksumAssets = new ArrayList<>();

        if (assets != null) {
            for (int i = 0; i < assets.size(); i++) {
                JsonElement el = assets.get(i);
                if (el == null || !el.isJsonObject()) continue;
                JsonObject a = el.getAsJsonObject();
                String name = optStr(a, "name").trim();
                String url = optStr(a, "browser_download_url").trim();
                if (!isAllowedAssetDownloadUrl(url)) continue;
                if (isChecksumAssetName(name)) {
                    rawChecksumAssets.add(new String[]{name, url});
                    continue;
                }
                if (!isSafeApkAssetName(name)) continue;
                int score = scoreAndroidApkForAbis(name, supportedAbis, isRootFlavor);
                if (score > bestScore) {
                    bestScore = score;
                    bestName = name;
                    bestUrl = url;
                    bestSize = Math.max(0L, optLong(a, "size"));
                    bestDigest = extractDigestHex(optStr(a, "digest"));
                }
            }
        }

        List<String> sha256Urls = rankChecksumAssetUrls(rawChecksumAssets, bestName);
        String sha256Url = sha256Urls.isEmpty() ? "" : sha256Urls.get(0);
        boolean canInstall = hasUpdate && !bestName.isEmpty() && !bestUrl.isEmpty()
                && (!sha256Urls.isEmpty() || !bestDigest.isEmpty());
        return new ReleaseReport(
                curClean,
                latestClean.isEmpty() ? curClean : latestClean,
                hasUpdate,
                notes,
                releaseUrl,
                bestName,
                bestUrl,
                bestSize,
                sha256Url,
                sha256Urls,
                bestDigest,
                canInstall
        );
    }

    static boolean isChecksumAssetName(@Nullable String name) {
        if (name == null) return false;
        String lower = name.trim().toLowerCase(Locale.US);
        return lower.equals("sha256sums.txt")
                || lower.equals("sha256sums-android.txt")
                || lower.equals("checksums.txt")
                || lower.endsWith(".apk.sha256")
                || lower.endsWith(".apk.sha256.txt");
    }

    @NonNull
    private static List<String> rankChecksumAssetUrls(
            @NonNull List<String[]> rawChecksumAssets,
            @NonNull String selectedApkName
    ) {
        String lowerApk = selectedApkName.toLowerCase(Locale.US);
        List<String[]> scored = new ArrayList<>();
        for (String[] pair : rawChecksumAssets) {
            String lower = pair[0].toLowerCase(Locale.US);
            int prio;
            if (!lowerApk.isEmpty() && (lower.equals(lowerApk + ".sha256")
                    || lower.equals(lowerApk + ".sha256.txt"))) {
                prio = 0;
            } else if (lower.equals("sha256sums-android.txt")) {
                prio = 1;
            } else if (lower.equals("sha256sums.txt") || lower.equals("checksums.txt")) {
                prio = 2;
            } else {
                continue;
            }
            scored.add(new String[]{String.valueOf(prio), pair[1]});
        }
        Collections.sort(scored, (a, b) -> Integer.compare(Integer.parseInt(a[0]), Integer.parseInt(b[0])));
        List<String> urls = new ArrayList<>(scored.size());
        for (String[] item : scored) {
            if (!urls.contains(item[1])) urls.add(item[1]);
        }
        return urls;
    }

    @NonNull
    private static String optStr(@NonNull JsonObject obj, @NonNull String key) {
        JsonElement el = obj.get(key);
        return (el != null && el.isJsonPrimitive()) ? el.getAsString() : "";
    }

    private static boolean optBool(@NonNull JsonObject obj, @NonNull String key) {
        JsonElement el = obj.get(key);
        return el != null && el.isJsonPrimitive() && el.getAsBoolean();
    }

    private static long optLong(@NonNull JsonObject obj, @NonNull String key) {
        JsonElement el = obj.get(key);
        if (el == null || !el.isJsonPrimitive()) return 0L;
        try {
            return el.getAsLong();
        } catch (RuntimeException e) {
            return 0L;
        }
    }

    static int scoreAndroidApkForAbis(@NonNull String assetName, @NonNull String[] supportedAbis) {
        return scoreAndroidApkForAbis(assetName, supportedAbis, false);
    }

    static int scoreAndroidApkForAbis(
            @NonNull String assetName,
            @NonNull String[] supportedAbis,
            boolean isRootFlavor
    ) {
        String lower = assetName.toLowerCase(Locale.US);
        if (lower.endsWith("-unsigned.apk")) {
            return -1;
        }
        boolean assetIsRoot = containsAbiToken(lower, "root") && !containsAbiToken(lower, "nonroot");
        if (assetIsRoot != isRootFlavor) {
            return -1;
        }
        for (int idx = 0; idx < supportedAbis.length; idx++) {
            String abi = supportedAbis[idx];
            if (abi == null || abi.isEmpty()) continue;
            if (containsAbiToken(lower, abi.toLowerCase(Locale.US))) {
                return 200 - Math.min(idx, 10) * 10;
            }
        }
        for (String known : KNOWN_ANDROID_ABIS) {
            if (containsAbiToken(lower, known)) {
                return -1;
            }
        }
        return 50;
    }

    private static boolean containsAbiToken(@NonNull String lowerName, @NonNull String abi) {
        int pos = lowerName.indexOf(abi);
        while (pos >= 0) {
            if ("x86".equals(abi) && lowerName.startsWith("x86_64", pos)) {
                pos = lowerName.indexOf(abi, pos + 6);
                continue;
            }
            boolean leftOk = pos == 0 || !Character.isLetterOrDigit(lowerName.charAt(pos - 1));
            int end = pos + abi.length();
            boolean rightOk = end == lowerName.length() || !Character.isLetterOrDigit(lowerName.charAt(end));
            if (leftOk && rightOk) return true;
            pos = lowerName.indexOf(abi, pos + 1);
        }
        return false;
    }

    @NonNull
    private static String extractDigestHex(@Nullable String rawDigest) {
        if (rawDigest == null) return "";
        String clean = rawDigest.trim();
        if (clean.toLowerCase(Locale.US).startsWith("sha256:")) {
            clean = clean.substring(7).trim();
        }
        return isHex64(clean) ? clean.toLowerCase(Locale.US) : "";
    }

    @NonNull
    public static ReleaseReport fetchLatestReleaseBlocking() throws IOException {
        String json = fetchHttpsTextBlocking(OFFICIAL_LATEST_RELEASE_API, true);
        String[] abis = Build.SUPPORTED_ABIS != null && Build.SUPPORTED_ABIS.length > 0
                ? Build.SUPPORTED_ABIS
                : new String[]{"arm64-v8a"};
        return parseReleaseJson(BuildConfig.VERSION_NAME, json, abis);
    }

    @NonNull
    public static File downloadAndVerifyApkBlocking(
            @NonNull Context context,
            @NonNull ReleaseReport report,
            @Nullable Progress onPercent
    ) throws IOException {
        return downloadAndVerifyApkBlocking(context, report, null, null, onPercent);
    }

    @NonNull
    public static File downloadAndVerifyApkBlocking(
            @NonNull Context context,
            @NonNull ReleaseReport report,
            @Nullable AtomicBoolean cancelled,
            @Nullable AtomicReference<HttpsURLConnection> activeConnectionRef,
            @Nullable Progress onPercent
    ) throws IOException {
        if (!isSafeApkAssetName(report.assetName) || !isAllowedAssetDownloadUrl(report.assetUrl)) {
            throw new SecurityException("Untrusted update asset URL or name");
        }
        throwIfCancelled(cancelled);
        String sumsSha = "";
        List<String> sumCandidates = !report.sha256Urls.isEmpty()
                ? report.sha256Urls
                : (report.sha256Url.isEmpty()
                ? Collections.emptyList()
                : Collections.singletonList(report.sha256Url));
        for (String sumUrl : sumCandidates) {
            throwIfCancelled(cancelled);
            if (!isAllowedAssetDownloadUrl(sumUrl)) {
                throw new SecurityException("Untrusted SHA256SUMS URL");
            }
            String sumsText = fetchHttpsTextBlocking(sumUrl, false);
            String parsed = parseSha256SumsForAsset(sumsText, report.assetName);
            if (parsed != null && isHex64(parsed)) {
                sumsSha = parsed;
                break;
            }
            String trimmed = sumsText.trim();
            if (sumUrl.toLowerCase(Locale.US).contains(report.assetName.toLowerCase(Locale.US) + ".sha256")
                    && trimmed.length() >= 64) {
                String first64 = trimmed.substring(0, 64);
                if (isHex64(first64)) {
                    sumsSha = first64.toLowerCase(Locale.US);
                    break;
                }
            }
        }
        if (!sumsSha.isEmpty() && !report.expectedSha256.isEmpty()
                && !sumsSha.equalsIgnoreCase(report.expectedSha256)) {
            throw new SecurityException("SHA-256 metadata mismatch");
        }
        String authoritativeSha = !sumsSha.isEmpty() ? sumsSha : report.expectedSha256;
        if (!isHex64(authoritativeSha)) {
            throw new SecurityException("Missing SHA-256 digest for APK");
        }

        File dir = AppUpdateStorageHelper.getUpdatesDir(context);
        if (!dir.exists() && !dir.mkdirs()) {
            throw new IOException("Cannot create update files directory");
        }
        AppUpdateStorageHelper.cleanupStaleUpdateFiles(context, report.assetName);
        File tempFile = new File(dir, report.assetName + ".part");
        File finalFile = new File(dir, report.assetName);

        if (finalFile.isFile() && finalFile.length() > 0L) {
            try {
                if (authoritativeSha.equalsIgnoreCase(AppUpdateStorageHelper.computeFileSha256Hex(finalFile))) {
                    if (onPercent != null) onPercent.accept(100);
                    return finalFile;
                }
            } catch (IOException ignored) {
            }
            //noinspection ResultOfMethodCallIgnored
            finalFile.delete();
        }

        HttpsURLConnection conn = openTrustedHttpsConnection(report.assetUrl, false, 15_000, 30_000);
        if (activeConnectionRef != null) activeConnectionRef.set(conn);
        try {
            throwIfCancelled(cancelled);
            try (InputStream in = conn.getInputStream()) {
                long total = report.assetSizeBytes > 0 ? report.assetSizeBytes : conn.getContentLength();
                verifyAndFinalizeDownload(in, total, authoritativeSha, tempFile, finalFile, cancelled, onPercent);
                return finalFile;
            }
        } finally {
            if (activeConnectionRef != null) activeConnectionRef.compareAndSet(conn, null);
            conn.disconnect();
        }
    }

    private static void throwIfCancelled(@Nullable AtomicBoolean cancelled) throws DownloadCancelledException {
        if (cancelled != null && cancelled.get()) {
            throw new DownloadCancelledException();
        }
    }

    public static void verifyAndFinalizeDownload(
            @NonNull InputStream source,
            long expectedBytes,
            @NonNull String expectedSha256Hex,
            @NonNull File tempFile,
            @NonNull File finalFile,
            @Nullable Progress onPercent
    ) throws IOException {
        verifyAndFinalizeDownload(
                source, expectedBytes, expectedSha256Hex, tempFile, finalFile, null, onPercent);
    }

    public static void verifyAndFinalizeDownload(
            @NonNull InputStream source,
            long expectedBytes,
            @NonNull String expectedSha256Hex,
            @NonNull File tempFile,
            @NonNull File finalFile,
            @Nullable AtomicBoolean cancelled,
            @Nullable Progress onPercent
    ) throws IOException {
        if (expectedBytes > MAX_APK_BYTES) throw new IOException("APK exceeds download limit");
        if (!isHex64(expectedSha256Hex)) {
            throw new SecurityException("Invalid expected SHA-256");
        }
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException e) {
            throw new IOException(e);
        }
        long written = 0L;
        int lastPct = -1;
        byte[] buf = new byte[32 * 1024];
        try (FileOutputStream out = new FileOutputStream(tempFile)) {
            int n;
            while ((n = source.read(buf)) != -1) {
                throwIfCancelled(cancelled);
                if (written + n > MAX_APK_BYTES || (expectedBytes > 0 && written + n > expectedBytes)) {
                    throw new IOException("APK exceeds expected size");
                }
                digest.update(buf, 0, n);
                out.write(buf, 0, n);
                written += n;
                if (onPercent != null && expectedBytes > 0L) {
                    int pct = (int) Math.min(99L, (written * 100L) / expectedBytes);
                    if (pct != lastPct) {
                        lastPct = pct;
                        onPercent.accept(pct);
                    }
                }
            }
            out.getFD().sync();
        } catch (IOException | RuntimeException err) {
            //noinspection ResultOfMethodCallIgnored
            tempFile.delete();
            if (cancelled != null && cancelled.get() && !(err instanceof DownloadCancelledException)) {
                throw new DownloadCancelledException();
            }
            throw err;
        }

        if (cancelled != null && cancelled.get()) {
            tempFile.delete();
            throw new DownloadCancelledException();
        }
        if (written <= 0L || (expectedBytes > 0L && written != expectedBytes)) {
            //noinspection ResultOfMethodCallIgnored
            tempFile.delete();
            throw new IOException("Incomplete APK download: " + written + " of " + expectedBytes + " bytes");
        }

        String actualHex = bytesToLowerHex(digest.digest());
        if (!actualHex.equalsIgnoreCase(expectedSha256Hex)) {
            //noinspection ResultOfMethodCallIgnored
            tempFile.delete();
            //noinspection ResultOfMethodCallIgnored
            finalFile.delete();
            throw new SecurityException("SHA-256 mismatch: expected " + expectedSha256Hex + " got " + actualHex);
        }
        if (finalFile.exists() && !finalFile.delete()) {
            //noinspection ResultOfMethodCallIgnored
            tempFile.delete();
            throw new IOException("Could not replace previous cached APK");
        }
        if (!tempFile.renameTo(finalFile)) {
            AppUpdateStorageHelper.copyFileFallback(tempFile, finalFile);
            //noinspection ResultOfMethodCallIgnored
            tempFile.delete();
        }
        if (onPercent != null) onPercent.accept(100);
    }

    @NonNull
    public static Uri buildInstallerContentUri(@NonNull Context context, @NonNull File verifiedApk) {
        return FileProvider.getUriForFile(
                context, context.getPackageName() + ".fileprovider", verifiedApk);
    }

    @NonNull
    private static String fetchHttpsTextBlocking(@NonNull String url, boolean githubJsonAccept)
            throws IOException {
        HttpsURLConnection conn = openTrustedHttpsConnection(url, githubJsonAccept, 10_000, 15_000);
        try (InputStream in = conn.getInputStream();
             ByteArrayOutputStream bos = new ByteArrayOutputStream()) {
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) != -1) {
                bos.write(buf, 0, n);
                if (bos.size() > 2 * 1024 * 1024) {
                    throw new IOException("Response exceeded 2 MiB metadata ceiling");
                }
            }
            return new String(bos.toByteArray(), StandardCharsets.UTF_8);
        } finally {
            conn.disconnect();
        }
    }

    @NonNull
    private static HttpsURLConnection openTrustedHttpsConnection(
            @NonNull String initialUrl,
            boolean githubJsonAccept,
            int connectTimeoutMs,
            int readTimeoutMs
    ) throws IOException {
        String current = initialUrl;
        for (int hop = 0; hop < 6; hop++) {
            URL parsed = new URL(current);
            if (!"https".equalsIgnoreCase(parsed.getProtocol()) || !isTrustedGithubHost(parsed.getHost())) {
                throw new SecurityException("Blocked untrusted update host: " + parsed.getHost());
            }
            HttpURLConnection raw = (HttpURLConnection) parsed.openConnection();
            if (!(raw instanceof HttpsURLConnection)) {
                raw.disconnect();
                throw new SecurityException("HTTPS connection required");
            }
            HttpsURLConnection conn = (HttpsURLConnection) raw;
            conn.setInstanceFollowRedirects(false);
            conn.setConnectTimeout(connectTimeoutMs);
            conn.setReadTimeout(readTimeoutMs);
            conn.setRequestProperty("User-Agent", "VVRemote-Android-Updater/1.0");
            if (githubJsonAccept) {
                conn.setRequestProperty("Accept", "application/vnd.github+json");
            }
            int code = conn.getResponseCode();
            if (code == HttpURLConnection.HTTP_MOVED_PERM
                    || code == HttpURLConnection.HTTP_MOVED_TEMP
                    || code == HttpURLConnection.HTTP_SEE_OTHER
                    || code == 307 || code == 308) {
                String loc = conn.getHeaderField("Location");
                conn.disconnect();
                if (loc == null || loc.trim().isEmpty()) {
                    throw new IOException("Empty redirect Location");
                }
                current = new URL(parsed, loc.trim()).toString();
                continue;
            }
            if (code < 200 || code >= 300) {
                conn.disconnect();
                throw new IOException("HTTP " + code);
            }
            return conn;
        }
        throw new IOException("Too many redirects");
    }

    static boolean isTrustedGithubHost(@Nullable String host) {
        if (host == null) return false;
        String h = host.toLowerCase(Locale.US);
        return h.equals("api.github.com")
                || h.equals("github.com")
                || h.equals("objects.githubusercontent.com")
                || h.equals("release-assets.githubusercontent.com");
    }

    @NonNull
    static String bytesToLowerHex(@NonNull byte[] bytes) {
        char[] hex = "0123456789abcdef".toCharArray();
        char[] out = new char[bytes.length * 2];
        for (int i = 0; i < bytes.length; i++) {
            int v = bytes[i] & 0xFF;
            out[i * 2] = hex[v >>> 4];
            out[i * 2 + 1] = hex[v & 0x0F];
        }
        return new String(out);
    }
}
