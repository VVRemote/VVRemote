package com.limelight.update;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.ConcurrentHashMap;

import javax.net.ssl.HttpsURLConnection;

/**
 * Trusted GitHub HTTPS transport with in-memory {@code ETag} / {@code If-None-Match} conditional
 * validation so startup and foreground update checks detect urgent releases immediately while
 * {@code 304 Not Modified} responses consume zero GitHub API rate-limit quota.
 */
final class AppUpdateHttpCache {

    private static final int MAX_METADATA_BYTES = 2 * 1024 * 1024;
    private static final int MAX_CACHE_ENTRIES = 8;

    static final class CachedText {
        @NonNull final String etag;
        @NonNull final String body;

        CachedText(@NonNull String etag, @NonNull String body) {
            this.etag = etag;
            this.body = body;
        }
    }

    interface ConnectionFactory {
        @NonNull HttpURLConnection open(@NonNull URL url) throws IOException;
    }

    private static final ConcurrentHashMap<String, CachedText> ETAG_CACHE =
            new ConcurrentHashMap<>();
    private static volatile ConnectionFactory connectionFactory =
            url -> (HttpURLConnection) url.openConnection();

    private AppUpdateHttpCache() {
    }

    static void clearForTest() {
        ETAG_CACHE.clear();
        connectionFactory = url -> (HttpURLConnection) url.openConnection();
    }

    static void setConnectionFactoryForTest(@Nullable ConnectionFactory factory) {
        connectionFactory = factory != null
                ? factory
                : (url -> (HttpURLConnection) url.openConnection());
    }

    @NonNull
    static String fetchHttpsTextBlocking(@NonNull String url, boolean githubJsonAccept)
            throws IOException {
        CachedText cached = githubJsonAccept ? ETAG_CACHE.get(url) : null;
        String ifNoneMatch = (cached != null && !cached.etag.isEmpty()) ? cached.etag : null;
        HttpsURLConnection conn = openTrustedHttpsConnection(
                url, githubJsonAccept, 10_000, 15_000, ifNoneMatch);
        try {
            int code = conn.getResponseCode();
            if (code == HttpURLConnection.HTTP_NOT_MODIFIED && cached != null) {
                return cached.body;
            }
            String body;
            try (InputStream in = conn.getInputStream();
                 ByteArrayOutputStream bos = new ByteArrayOutputStream()) {
                byte[] buf = new byte[8192];
                int n;
                while ((n = in.read(buf)) != -1) {
                    bos.write(buf, 0, n);
                    if (bos.size() > MAX_METADATA_BYTES) {
                        throw new IOException("Response exceeded 2 MiB metadata ceiling");
                    }
                }
                body = new String(bos.toByteArray(), StandardCharsets.UTF_8);
            }
            if (githubJsonAccept) {
                String etag = conn.getHeaderField("ETag");
                if (etag != null && !etag.trim().isEmpty()) {
                    if (ETAG_CACHE.size() >= MAX_CACHE_ENTRIES && !ETAG_CACHE.containsKey(url)) {
                        ETAG_CACHE.clear();
                    }
                    ETAG_CACHE.put(url, new CachedText(etag.trim(), body));
                }
            }
            return body;
        } finally {
            conn.disconnect();
        }
    }

    @NonNull
    static HttpsURLConnection openTrustedHttpsConnection(
            @NonNull String initialUrl,
            boolean githubJsonAccept,
            int connectTimeoutMs,
            int readTimeoutMs,
            @Nullable String ifNoneMatch
    ) throws IOException {
        String current = initialUrl;
        for (int hop = 0; hop < 6; hop++) {
            URL parsed = new URL(current);
            if (!"https".equalsIgnoreCase(parsed.getProtocol())
                    || !AppUpdateChecker.isTrustedGithubHost(parsed.getHost())) {
                throw new SecurityException("Blocked untrusted update host: " + parsed.getHost());
            }
            HttpURLConnection raw = connectionFactory.open(parsed);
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
                if (hop == 0 && ifNoneMatch != null && !ifNoneMatch.isEmpty()) {
                    conn.setRequestProperty("If-None-Match", ifNoneMatch);
                }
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
            if (hop == 0 && ifNoneMatch != null && code == HttpURLConnection.HTTP_NOT_MODIFIED) {
                return conn;
            }
            if (code < 200 || code >= 300) {
                conn.disconnect();
                throw new IOException("HTTP " + code);
            }
            return conn;
        }
        throw new IOException("Too many redirects");
    }
}
