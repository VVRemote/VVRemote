package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.diagnostics.LogSanitizer;

import java.util.Locale;

/**
 * String-literal escaping and secret / URI user-info redaction facade for EasyTier diagnostics
 * and configuration previews, delegating key-sensitivity and credential scrubbing to the shared
 * {@link LogSanitizer} SSOT.
 */
public final class EasyTierTextSanitizer {

    private EasyTierTextSanitizer() {
    }

    /**
     * Returns {@code true} when {@code key} names a secret or credential field defined in
     * {@link LogSanitizer#isSensitiveKeyName(String)}.
     */
    public static boolean isSensitiveKey(@Nullable String key) {
        return LogSanitizer.isSensitiveKeyName(key);
    }

    /**
     * Redacts {@code scheme://user:pass@host} credentials from peer or RTSP URIs via {@link LogSanitizer}.
     */
    @NonNull
    public static String redactUriUserInfo(@Nullable String val) {
        if (val == null || val.indexOf('@') < 0 || !val.contains("://")) {
            return val == null ? "" : val;
        }
        String sanitized = LogSanitizer.sanitize(val);
        return sanitized != null ? sanitized : "";
    }

    /**
     * Escapes backslashes, double quotes, and ASCII control characters ({@code U+0000..U+001F},
     * {@code U+007F}) into deterministic JSON/TOML-compatible escape sequences.
     */
    @NonNull
    public static String escapeString(@Nullable String raw) {
        if (raw == null || raw.isEmpty()) {
            return "";
        }
        StringBuilder out = new StringBuilder(raw.length() + 8);
        for (int i = 0; i < raw.length(); i++) {
            char c = raw.charAt(i);
            switch (c) {
                case '\\':
                    out.append("\\\\");
                    break;
                case '"':
                    out.append("\\\"");
                    break;
                case '\b':
                    out.append("\\b");
                    break;
                case '\f':
                    out.append("\\f");
                    break;
                case '\n':
                    out.append("\\n");
                    break;
                case '\r':
                    out.append("\\r");
                    break;
                case '\t':
                    out.append("\\t");
                    break;
                default:
                    if (c < 0x20 || c == 0x7F) {
                        out.append(String.format(Locale.US, "\\u%04x", (int) c));
                    } else {
                        out.append(c);
                    }
                    break;
            }
        }
        return out.toString();
    }
}
