package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonPrimitive;

import java.util.Locale;

/**
 * Null-safe Gson field accessor and 128-bit prost-protobuf UUID decoder preventing {@code JsonNull}
 * {@code UnsupportedOperationException}s and literal {@code "null"} string leaks across native FFI
 * JSON payloads.
 */
public final class JsonNullSafe {
    private JsonNullSafe() {
    }

    @Nullable
    public static JsonElement optElement(@Nullable JsonObject obj, @NonNull String key) {
        if (obj == null || !obj.has(key)) {
            return null;
        }
        JsonElement el = obj.get(key);
        return (el == null || el.isJsonNull()) ? null : el;
    }

    @Nullable
    public static JsonObject optObject(@Nullable JsonObject obj, @NonNull String key) {
        JsonElement el = optElement(obj, key);
        return (el != null && el.isJsonObject()) ? el.getAsJsonObject() : null;
    }

    @Nullable
    public static JsonArray optArray(@Nullable JsonObject obj, @NonNull String key) {
        JsonElement el = optElement(obj, key);
        return (el != null && el.isJsonArray()) ? el.getAsJsonArray() : null;
    }

    public static boolean optBoolean(@Nullable JsonObject obj, @NonNull String key, boolean fallback) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return fallback;
        }
        JsonPrimitive prim = el.getAsJsonPrimitive();
        if (prim.isBoolean()) {
            return prim.getAsBoolean();
        }
        if (prim.isString()) {
            String s = prim.getAsString().trim();
            if ("true".equalsIgnoreCase(s)) return true;
            if ("false".equalsIgnoreCase(s)) return false;
        }
        return fallback;
    }

    public static int optInt(@Nullable JsonObject obj, @NonNull String key, int fallback) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return fallback;
        }
        try {
            return el.getAsInt();
        } catch (Exception ignored) {
            return fallback;
        }
    }

    public static long optLong(@Nullable JsonObject obj, @NonNull String key, long fallback) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return fallback;
        }
        try {
            return el.getAsLong();
        } catch (Exception ignored) {
            return fallback;
        }
    }

    @Nullable
    public static String optNullableString(@Nullable JsonObject obj, @NonNull String key) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return null;
        }
        String str = el.getAsString();
        if (str == null) {
            return null;
        }
        String trimmed = str.trim();
        return trimmed.isEmpty() ? null : trimmed;
    }

    @NonNull
    public static String optCleanString(
            @Nullable JsonObject obj,
            @NonNull String key,
            @NonNull String fallback
    ) {
        String val = optNullableString(obj, key);
        return val != null ? val : fallback;
    }

    public static long optUnsigned32(@Nullable JsonObject obj, @NonNull String key, long fallback) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return fallback;
        }
        JsonPrimitive prim = el.getAsJsonPrimitive();
        if (prim.isNumber()) {
            return prim.getAsLong() & 0xFFFFFFFFL;
        }
        if (prim.isString()) {
            try {
                return Long.parseLong(prim.getAsString().trim()) & 0xFFFFFFFFL;
            } catch (NumberFormatException ignored) {
            }
        }
        return fallback;
    }

    public static double optNonNegativeDouble(@Nullable JsonObject obj, @NonNull String key, double fallback) {
        JsonElement el = optElement(obj, key);
        if (el == null || !el.isJsonPrimitive()) {
            return fallback;
        }
        try {
            double val = el.getAsDouble();
            if (Double.isNaN(val) || Double.isInfinite(val) || val < 0.0) {
                return fallback;
            }
            return val;
        } catch (Exception ignored) {
            return fallback;
        }
    }

    /** Decodes either a plain UUID string or EasyTier's 4-part {@code u32} protobuf UUID object. */
    @Nullable
    public static String decodeProtoUuid(@Nullable JsonElement rawField) {
        if (rawField == null || rawField.isJsonNull()) {
            return null;
        }
        if (rawField.isJsonPrimitive() && rawField.getAsJsonPrimitive().isString()) {
            String trimmed = rawField.getAsString().trim().toLowerCase(Locale.US);
            return trimmed.isEmpty() ? null : trimmed;
        }
        if (rawField.isJsonObject()) {
            JsonObject obj = rawField.getAsJsonObject();
            if (!obj.has("part1") && !obj.has("part2") && !obj.has("part3") && !obj.has("part4")) {
                return null;
            }
            long p1 = optUnsigned32(obj, "part1", 0L);
            long p2 = optUnsigned32(obj, "part2", 0L);
            long p3 = optUnsigned32(obj, "part3", 0L);
            long p4 = optUnsigned32(obj, "part4", 0L);
            if (p1 == 0L && p2 == 0L && p3 == 0L && p4 == 0L) {
                return null;
            }
            return String.format(
                    Locale.US,
                    "%08x-%04x-%04x-%04x-%04x%08x",
                    p1,
                    (p2 >>> 16) & 0xFFFFL,
                    p2 & 0xFFFFL,
                    (p3 >>> 16) & 0xFFFFL,
                    p3 & 0xFFFFL,
                    p4
            );
        }
        return null;
    }
}
