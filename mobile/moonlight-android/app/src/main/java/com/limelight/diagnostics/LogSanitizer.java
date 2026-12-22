package com.limelight.diagnostics;

import androidx.annotation.Nullable;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.regex.Pattern;

/**
 * Thread-safe diagnostic log secret redactor scrubbing active EasyTier / VSP/1 network secrets,
 * Moonlight {@code rikey} / {@code passphrase} / {@code pin} query parameters, and RFC 3986
 * {@code scheme://user:pass@host} embedded credentials.
 */
public final class LogSanitizer {
    private static final String REDACTED = "[REDACTED]";
    private static final int MIN_LITERAL_SECRET_LEN = 3;

    private static final Set<String> SENSITIVE_KEYS = Collections.unmodifiableSet(new HashSet<>(Arrays.asList(
            "network_secret",
            "local_private_key",
            "group_secret",
            "private_key",
            "passphrase",
            "password",
            "secret",
            "token"
    )));

    // Matches key = """...""", key = '''...''', key = "val\"escaped", key: 'val', or key=val
    private static final Pattern SECRET_KV_PATTERN = Pattern.compile(
            "(?i)\\b(network_secret|local_private_key|group_secret|private_key|passphrase|password|secret|token)"
                    + "(\\s*[:=]\\s*)(\"\"\"[\\s\\S]*?\"\"\"|'''[\\s\\S]*?'''|\"(?:[^\"\\\\]|\\\\.)*\"|'[^']*'|[^\\s,;\\]&}]+)"
    );

    // Matches Moonlight /launch & /resume query parameters carrying AES session keys or pairing PINs
    private static final Pattern QUERY_SECRET_PATTERN = Pattern.compile(
            "(?i)([?&](?:rikey|rikeyid|passphrase|pin)=)([^&\\s\"']+)"
    );

    // Matches embedded credentials in URLs: scheme://user:pass@host or scheme://token@host
    private static final Pattern URI_USERINFO_PATTERN = Pattern.compile(
            "([A-Za-z][A-Za-z0-9+.-]*://)([^/@\\s\"']+)@"
    );

    private static final Object SECRET_LOCK = new Object();
    private static final Set<String> REGISTERED_RAW_SECRETS = new LinkedHashSet<>();
    private static volatile List<String> ORDERED_ACTIVE_SECRETS = Collections.emptyList();

    private LogSanitizer() {
    }

    /**
     * Single Source of Truth predicate classifying sensitive configuration / JSON / diagnostic keys.
     */
    public static boolean isSensitiveKeyName(@Nullable String key) {
        if (key == null) {
            return false;
        }
        return SENSITIVE_KEYS.contains(key.trim().toLowerCase(Locale.US));
    }

    public static void registerActiveSecret(@Nullable String secretLiteral) {
        if (secretLiteral == null) {
            return;
        }
        String trimmed = secretLiteral.trim();
        if (trimmed.length() < MIN_LITERAL_SECRET_LEN || REDACTED.equals(trimmed) || "***".equals(trimmed)) {
            return;
        }
        synchronized (SECRET_LOCK) {
            addVariantsLocked(trimmed);
            rebuildSnapshotLocked();
        }
    }

    public static void replaceActiveSecret(@Nullable String secretLiteral) {
        synchronized (SECRET_LOCK) {
            REGISTERED_RAW_SECRETS.clear();
            if (secretLiteral != null) {
                String trimmed = secretLiteral.trim();
                if (trimmed.length() >= MIN_LITERAL_SECRET_LEN && !REDACTED.equals(trimmed) && !"***".equals(trimmed)) {
                    addVariantsLocked(trimmed);
                }
            }
            rebuildSnapshotLocked();
        }
    }

    public static void clearActiveSecrets() {
        synchronized (SECRET_LOCK) {
            REGISTERED_RAW_SECRETS.clear();
            ORDERED_ACTIVE_SECRETS = Collections.emptyList();
        }
    }

    private static void addVariantsLocked(String trimmed) {
        String unescaped = trimmed.replace("\\\"", "\"").replace("\\\\", "\\");
        String escaped = unescaped.replace("\\", "\\\\").replace("\"", "\\\"");
        for (String candidate : new String[]{trimmed, unescaped, escaped}) {
            if (candidate.length() >= MIN_LITERAL_SECRET_LEN
                    && !REDACTED.equals(candidate)
                    && !"***".equals(candidate)) {
                REGISTERED_RAW_SECRETS.remove(candidate);
                REGISTERED_RAW_SECRETS.add(candidate);
            }
        }
        while (REGISTERED_RAW_SECRETS.size() > 48) {
            String oldest = REGISTERED_RAW_SECRETS.iterator().next();
            REGISTERED_RAW_SECRETS.remove(oldest);
        }
    }

    private static void rebuildSnapshotLocked() {
        if (REGISTERED_RAW_SECRETS.isEmpty()) {
            ORDERED_ACTIVE_SECRETS = Collections.emptyList();
            return;
        }
        List<String> sorted = new ArrayList<>(REGISTERED_RAW_SECRETS);
        // Replace longest superstrings first so substrings never leave partial secret tails
        sorted.sort((a, b) -> Integer.compare(b.length(), a.length()));
        ORDERED_ACTIVE_SECRETS = Collections.unmodifiableList(sorted);
    }

    @Nullable
    public static String sanitize(@Nullable String input) {
        if (input == null || input.isEmpty()) {
            return input;
        }
        String out = input;

        List<String> secrets = ORDERED_ACTIVE_SECRETS;
        for (int i = 0, n = secrets.size(); i < n; i++) {
            String secret = secrets.get(i);
            if (!secret.isEmpty() && out.contains(secret)) {
                out = out.replace(secret, REDACTED);
            }
        }

        if (containsAnyKeywordFast(out)) {
            out = SECRET_KV_PATTERN.matcher(out).replaceAll("$1$2\"" + REDACTED + "\"");
            out = QUERY_SECRET_PATTERN.matcher(out).replaceAll("$1" + REDACTED);
        }
        if (out.indexOf('@') > 0 && out.contains("://")) {
            out = URI_USERINFO_PATTERN.matcher(out).replaceAll("$1" + REDACTED + "@");
        }
        return out;
    }

    private static boolean containsAnyKeywordFast(String s) {
        for (int i = 0, n = s.length(); i < n; i++) {
            char c = s.charAt(i);
            if (c == '=' || c == ':') {
                return true;
            }
        }
        return false;
    }
}
