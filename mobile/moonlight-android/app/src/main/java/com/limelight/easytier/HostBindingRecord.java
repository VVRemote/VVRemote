package com.limelight.easytier;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.nvstream.http.ComputerDetails;

/**
 * Immutable JSON-serializable persistence record representing a host UUID's EasyTier virtual IPv4
 * binding (or an explicit user-cleared tombstone preventing unwanted auto-discovery re-binding).
 */
public final class HostBindingRecord {
    public final String virtualIp;
    public final int baseHttpPort;
    public final int httpsPort;
    public final boolean cleared;
    public final long updatedAtMs;

    public HostBindingRecord(
            @Nullable String virtualIp,
            int baseHttpPort,
            int httpsPort,
            boolean cleared,
            long updatedAtMs
    ) {
        this.virtualIp = virtualIp == null ? "" : virtualIp;
        this.baseHttpPort = baseHttpPort > 0 ? baseHttpPort : EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT;
        this.httpsPort = Math.max(0, httpsPort);
        this.cleared = cleared;
        this.updatedAtMs = updatedAtMs;
    }

    @NonNull
    public static HostBindingRecord active(@NonNull String cleanVirtualIp, int baseHttpPort, int httpsPort) {
        return new HostBindingRecord(
                cleanVirtualIp,
                baseHttpPort > 0 ? baseHttpPort : EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT,
                Math.max(0, httpsPort),
                false,
                System.currentTimeMillis()
        );
    }

    @NonNull
    public static HostBindingRecord clearedTombstone() {
        return new HostBindingRecord("", EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT, 0, true, System.currentTimeMillis());
    }

    public boolean isActive() {
        return !cleared && !virtualIp.isEmpty();
    }

    @Nullable
    public ComputerDetails.AddressTuple toAddressTuple() {
        if (!isActive()) {
            return null;
        }
        return new ComputerDetails.AddressTuple(virtualIp, baseHttpPort);
    }

    @NonNull
    public String encodeJson() {
        JsonObject obj = new JsonObject();
        obj.addProperty("vip", virtualIp);
        obj.addProperty("http", baseHttpPort);
        obj.addProperty("https", httpsPort);
        obj.addProperty("cleared", cleared);
        obj.addProperty("ts", updatedAtMs);
        return obj.toString();
    }

    /** Decodes either current JSON records or legacy {@code "10.144.144.1:47989"} preference strings. */
    @Nullable
    public static HostBindingRecord decode(@Nullable String raw) {
        if (raw == null || raw.trim().isEmpty()) {
            return null;
        }
        String trimmed = raw.trim();
        if (trimmed.startsWith("{")) {
            try {
                JsonElement el = JsonParser.parseString(trimmed);
                if (el == null || !el.isJsonObject()) {
                    return null;
                }
                JsonObject obj = el.getAsJsonObject();
                boolean cleared = JsonNullSafe.optBoolean(obj, "cleared", false);
                long ts = JsonNullSafe.optLong(obj, "ts", 0L);
                if (cleared) {
                    return new HostBindingRecord("", EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT, 0, true, ts);
                }
                String vip = EasyTierInputNormalizer.normalizeUnicastIpv4(
                        JsonNullSafe.optNullableString(obj, "vip"));
                if (vip == null) {
                    return null;
                }
                int httpPort = JsonNullSafe.optInt(obj, "http", EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT);
                if (httpPort <= 0 || httpPort > 65535) {
                    httpPort = EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT;
                }
                int httpsPort = JsonNullSafe.optInt(obj, "https", 0);
                if (httpsPort < 0 || httpsPort > 65535) {
                    httpsPort = 0;
                }
                return new HostBindingRecord(vip, httpPort, httpsPort, false, ts);
            } catch (Exception e) {
                return null;
            }
        }

        EasyTierInputNormalizer.ParsedHostEndpoint parsed =
                EasyTierInputNormalizer.parseHostEndpoint(trimmed, EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT);
        if (parsed == null) {
            return null;
        }
        String cleanIp = EasyTierInputNormalizer.normalizeUnicastIpv4(parsed.host);
        if (cleanIp == null) {
            return null;
        }
        return new HostBindingRecord(cleanIp, parsed.port, 0, false, 0L);
    }
}
