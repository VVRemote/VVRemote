package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.gson.JsonObject;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.MeshProbePolicy;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeStreamProfile;
import com.limelight.vibe.VspStreamRoute;

import java.math.BigDecimal;

import static com.limelight.preferences.StreamPrefContract.*;

/**
 * Three-tier controller stream quality configuration (LAN, Direct P2P, Relay).
 *
 * <p>P2P and Relay tiers default each field (resolution, frame rate, bitrate) to following the
 * LAN tier ({@link StreamPrefContract#FOLLOW_LAN} / {@code 0 kbps}) and persist overrides
 * independently per device or global template without mutating LAN settings.</p>
 */
public final class StreamRouteProfile {
    public static final int TIER_LAN = 0;
    public static final int TIER_P2P = 1;
    public static final int TIER_RELAY = 2;

    @NonNull public final String lanResolution;
    @NonNull public final String lanFps;
    public final int lanBitrateKbps;

    @NonNull public final String p2pResolution;
    @NonNull public final String p2pFps;
    public final int p2pBitrateKbps;

    @NonNull public final String relayResolution;
    @NonNull public final String relayFps;
    public final int relayBitrateKbps;

    public StreamRouteProfile(
            @NonNull String lanResolution,
            @NonNull String lanFps,
            int lanBitrateKbps,
            @NonNull String p2pResolution,
            @NonNull String p2pFps,
            int p2pBitrateKbps,
            @NonNull String relayResolution,
            @NonNull String relayFps,
            int relayBitrateKbps
    ) {
        this.lanResolution = lanResolution;
        this.lanFps = lanFps;
        this.lanBitrateKbps = StreamBitrate.clamp(lanBitrateKbps);
        this.p2pResolution = normalizeTierChoice(p2pResolution);
        this.p2pFps = normalizeTierChoice(p2pFps);
        this.p2pBitrateKbps = p2pBitrateKbps > 0 ? StreamBitrate.clamp(p2pBitrateKbps) : 0;
        this.relayResolution = normalizeTierChoice(relayResolution);
        this.relayFps = normalizeTierChoice(relayFps);
        this.relayBitrateKbps = relayBitrateKbps > 0 ? StreamBitrate.clamp(relayBitrateKbps) : 0;
    }

    @NonNull
    public static String normalizeTierChoice(@Nullable String raw) {
        if (raw == null) return FOLLOW_LAN;
        String trimmed = raw.trim();
        return trimmed.isEmpty() || FOLLOW_LAN.equalsIgnoreCase(trimmed) ? FOLLOW_LAN : trimmed;
    }

    public static boolean isFollowLan(@Nullable String raw) {
        return FOLLOW_LAN.equals(normalizeTierChoice(raw));
    }

    @NonNull
    public static StreamRouteProfile read(@NonNull SharedPreferences prefs, int resolvedLanBitrateKbps) {
        String lanRes = prefs.getString(KEY_RESOLUTION, PreferenceConfiguration.DEFAULT_RESOLUTION);
        if (lanRes == null || (!FOLLOW_HOST.equals(lanRes) && !lanRes.contains("x"))) {
            lanRes = PreferenceConfiguration.convertFromLegacyResolutionString(lanRes);
        }
        String lanFps = prefs.getString(KEY_FPS, PreferenceConfiguration.DEFAULT_FPS);
        if (lanFps == null || lanFps.trim().isEmpty()) {
            lanFps = PreferenceConfiguration.DEFAULT_FPS;
        }
        return new StreamRouteProfile(
                lanRes,
                lanFps,
                resolvedLanBitrateKbps,
                prefs.getString(KEY_P2P_RESOLUTION, FOLLOW_LAN),
                prefs.getString(KEY_P2P_FPS, FOLLOW_LAN),
                prefs.getInt(KEY_P2P_BITRATE_KBPS, 0),
                prefs.getString(KEY_RELAY_RESOLUTION, FOLLOW_LAN),
                prefs.getString(KEY_RELAY_FPS, FOLLOW_LAN),
                prefs.getInt(KEY_RELAY_BITRATE_KBPS, 0));
    }

    @NonNull
    public static String resolutionKeyForTier(int tier) {
        return tier == TIER_RELAY ? KEY_RELAY_RESOLUTION
                : (tier == TIER_P2P ? KEY_P2P_RESOLUTION : KEY_RESOLUTION);
    }

    @NonNull
    public static String fpsKeyForTier(int tier) {
        return tier == TIER_RELAY ? KEY_RELAY_FPS
                : (tier == TIER_P2P ? KEY_P2P_FPS : KEY_FPS);
    }

    @NonNull
    public static String bitrateKeyForTier(int tier) {
        return tier == TIER_RELAY ? KEY_RELAY_BITRATE_KBPS
                : (tier == TIER_P2P ? KEY_P2P_BITRATE_KBPS : KEY_BITRATE_KBPS);
    }

    @NonNull
    public String rawResolutionChoice(int tier) {
        return tier == TIER_RELAY ? relayResolution
                : (tier == TIER_P2P ? p2pResolution : lanResolution);
    }

    @NonNull
    public String rawFpsChoice(int tier) {
        return tier == TIER_RELAY ? relayFps
                : (tier == TIER_P2P ? p2pFps : lanFps);
    }

    public int rawBitrateKbps(int tier) {
        return tier == TIER_RELAY ? relayBitrateKbps
                : (tier == TIER_P2P ? p2pBitrateKbps : lanBitrateKbps);
    }

    public boolean followsLanResolution(int tier) {
        return tier != TIER_LAN && isFollowLan(rawResolutionChoice(tier));
    }

    public boolean followsLanFps(int tier) {
        return tier != TIER_LAN && isFollowLan(rawFpsChoice(tier));
    }

    public boolean followsLanBitrate(int tier) {
        return tier != TIER_LAN && rawBitrateKbps(tier) <= 0;
    }

    public boolean hasIndependentBitrate(int tier) {
        return tier != TIER_LAN && rawBitrateKbps(tier) > 0;
    }

    public boolean hasAnyIndependentOverride(int tier) {
        return tier != TIER_LAN
                && (!followsLanResolution(tier) || !followsLanFps(tier) || !followsLanBitrate(tier));
    }

    @NonNull
    public String effectiveResolutionChoice(int tier) {
        return followsLanResolution(tier) ? lanResolution : rawResolutionChoice(tier);
    }

    @NonNull
    public String effectiveFpsChoice(int tier) {
        return followsLanFps(tier) ? lanFps : rawFpsChoice(tier);
    }

    public int effectiveBitrateKbps(int tier) {
        int raw = rawBitrateKbps(tier);
        return (tier == TIER_LAN || raw <= 0) ? lanBitrateKbps : StreamBitrate.clamp(raw);
    }

    @NonNull
    public VibeStreamProfile resolveProfileForTier(int tier, boolean portraitInvert) {
        String resChoice = effectiveResolutionChoice(tier);
        String fpsChoice = effectiveFpsChoice(tier);
        boolean followRes = FOLLOW_HOST.equals(resChoice);
        boolean followFps = FOLLOW_HOST.equals(fpsChoice);

        String fallbackSizeStr = lanResolution.contains("x")
                ? lanResolution : PreferenceConfiguration.DEFAULT_RESOLUTION;
        String sizeStr = resChoice.contains("x") ? resChoice : fallbackSizeStr;
        int w = PreferenceConfiguration.getWidthFromResolutionString(sizeStr) & ~1;
        int h = PreferenceConfiguration.getHeightFromResolutionString(sizeStr) & ~1;
        if (portraitInvert) {
            int hi = Math.max(w, h), lo = Math.min(w, h);
            w = lo;
            h = hi;
        }

        int fpsX100 = 6000;
        String rateSource = !followFps ? fpsChoice
                : (!FOLLOW_HOST.equals(lanFps) ? lanFps : PreferenceConfiguration.DEFAULT_FPS);
        try {
            fpsX100 = Math.round(Float.parseFloat(rateSource.trim()) * 100f);
        } catch (NumberFormatException ignored) {
        }
        fpsX100 = Math.max(1500, Math.min(24000, fpsX100));
        return new VibeStreamProfile(w, h, fpsX100, effectiveBitrateKbps(tier), followRes, followFps);
    }

    public static int classifyTier(@Nullable Context context, long activeHandle, @Nullable String fallbackHost) {
        return classifyTier(context, VspStreamRoute.read(activeHandle), fallbackHost);
    }

    public static int classifyTier(
            @Nullable Context context,
            @Nullable VspStreamRoute liveRoute,
            @Nullable String fallbackHost
    ) {
        if (liveRoute != null && liveRoute.kind != VspStreamRoute.UNKNOWN) {
            if (liveRoute.kind == VspStreamRoute.RELAY || liveRoute.kind == VspStreamRoute.RELAY_BLOCKED) {
                return TIER_RELAY;
            }
            if (liveRoute.kind == VspStreamRoute.P2P) {
                return TIER_P2P;
            }
            String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(liveRoute.endpoint);
            return VibeHostDiscoveryBridge.isStrictPhysicalLanHost(bare) ? TIER_LAN : TIER_P2P;
        }
        String bare = VibeNetworkPolicy.extractBareHostFromEndpoint(fallbackHost != null ? fallbackHost : "");
        if (bare.isEmpty()) return TIER_LAN;
        if (context != null) {
            try {
                EasyTierController et = EasyTierController.getInstance(context);
                if (et.isActiveManagedTunnelHost(bare) || bare.startsWith("10.144.") || bare.startsWith("10.126.")) {
                    int cost = et.peerRouteCost(bare);
                    EasyTierConfig cfg = et.getConfig();
                    boolean oneShot = et.isRelayOnlyOnce();
                    if (MeshProbePolicy.directOnly(cfg, oneShot)) return TIER_P2P;
                    boolean forceRelay = oneShot || cfg.transportPolicy == EasyTierConfig.POLICY_FORCE_RELAY;
                    return (cost >= 2 || (cost <= 0 && forceRelay)) ? TIER_RELAY : TIER_P2P;
                }
            } catch (Throwable ignored) {
            }
        }
        if (bare.startsWith("10.144.") || bare.startsWith("10.126.")) return TIER_P2P;
        return VibeHostDiscoveryBridge.isStrictPhysicalLanHost(bare) ? TIER_LAN : TIER_P2P;
    }

    // The current dimensions may reflect rotation or an external display. Follow
    // flags are preference state and can change even when the dimensions don't.
    private VibeStreamProfile lanFallback(VibeStreamProfile current) {
        return new VibeStreamProfile(current.width, current.height, current.fpsX100, current.bitrateKbps,
                FOLLOW_HOST.equals(lanResolution), FOLLOW_HOST.equals(lanFps));
    }

    @NonNull
    public VibeStreamProfile forLaunch(
            @Nullable Context context,
            @NonNull String canonicalEndpoint,
            @NonNull VibeStreamProfile current
    ) {
        int tier = classifyTier(context, null, canonicalEndpoint);
        if (tier == TIER_LAN && !hasAnyIndependentOverride(TIER_P2P) && !hasAnyIndependentOverride(TIER_RELAY)) {
            return lanFallback(current);
        }
        return resolveProfileForTier(tier, current.height > current.width);
    }

    @NonNull
    public VibeStreamProfile resolveConnected(
            @Nullable Context context,
            long handle,
            long hostMode,
            @NonNull VibeStreamProfile fallback
    ) {
        int tier = classifyTier(context, handle, null);
        VibeStreamProfile base = (tier == TIER_LAN && !hasAnyIndependentOverride(TIER_P2P)
                && !hasAnyIndependentOverride(TIER_RELAY))
                ? lanFallback(fallback)
                : resolveProfileForTier(tier, fallback.height > fallback.width);
        return base.resolveHostMode(hostMode, base.followResolution, base.followFrameRate);
    }

    public void appendCatalogJson(@NonNull JsonObject json, boolean portraitInvert) {
        if (!hasAnyIndependentOverride(TIER_P2P) && !hasAnyIndependentOverride(TIER_RELAY)) {
            return;
        }
        json.add("lanProfile", buildEffectiveTierJson(TIER_LAN, portraitInvert));
        json.add("p2pProfile", buildEffectiveTierJson(TIER_P2P, portraitInvert));
        json.add("relayProfile", buildEffectiveTierJson(TIER_RELAY, portraitInvert));
    }

    @NonNull
    private JsonObject buildEffectiveTierJson(int tier, boolean portraitInvert) {
        JsonObject obj = new JsonObject();
        VibeStreamProfile resolved = resolveProfileForTier(tier, portraitInvert);
        obj.addProperty("followHostResolution", resolved.followResolution);
        if (!resolved.followResolution) {
            obj.addProperty("width", resolved.width);
            obj.addProperty("height", resolved.height);
        }
        obj.addProperty("followHostFrameRate", resolved.followFrameRate);
        if (!resolved.followFrameRate) {
            obj.addProperty("fpsX100", resolved.fpsX100);
        }
        obj.addProperty("bitrateKbps", effectiveBitrateKbps(tier));
        return obj;
    }

    public static void saveLiveEdit(
            @NonNull Context context,
            @Nullable String pcUuid,
            int tier,
            @NonNull VibeStreamProfile before,
            @NonNull VibeStreamProfile next,
            boolean autoInvert,
            boolean followLanRes,
            boolean followLanFps,
            boolean followLanBitrate
    ) {
        SharedPreferences local = DeviceStreamSettings.storage(context, pcUuid);
        if (local == null || !next.canApply()) return;
        if (tier == TIER_LAN) {
            DeviceStreamSettings.saveVideo(context, pcUuid, before, next, autoInvert);
            return;
        }
        String resKey = resolutionKeyForTier(tier);
        String fpsKey = fpsKeyForTier(tier);
        String brKey = bitrateKeyForTier(tier);
        SharedPreferences current = DeviceStreamSettings.effective(context, pcUuid);
        SharedPreferences.Editor edit = local.edit();

        if (followLanRes) {
            if (!isFollowLan(current.getString(resKey, FOLLOW_LAN))) edit.putString(resKey, FOLLOW_LAN);
        } else if (isFollowLan(current.getString(resKey, FOLLOW_LAN))
                || before.followResolution != next.followResolution
                || (!next.followResolution && !next.sameSize(before))) {
            int w = autoInvert ? Math.max(next.width, next.height) : next.width;
            int h = autoInvert ? Math.min(next.width, next.height) : next.height;
            edit.putString(resKey, next.followResolution ? FOLLOW_HOST : (w + "x" + h));
        }

        if (followLanFps) {
            if (!isFollowLan(current.getString(fpsKey, FOLLOW_LAN))) edit.putString(fpsKey, FOLLOW_LAN);
        } else if (isFollowLan(current.getString(fpsKey, FOLLOW_LAN))
                || before.followFrameRate != next.followFrameRate
                || (!next.followFrameRate && next.fpsX100 != before.fpsX100)) {
            edit.putString(fpsKey, next.followFrameRate ? FOLLOW_HOST
                    : BigDecimal.valueOf(next.fpsX100, 2).stripTrailingZeros().toPlainString());
        }

        if (followLanBitrate) {
            if (current.getInt(brKey, 0) > 0) edit.putInt(brKey, 0);
        } else if (current.getInt(brKey, 0) <= 0 || before.bitrateKbps != next.bitrateKbps) {
            edit.putInt(brKey, next.bitrateKbps);
        }
        edit.apply();
        PreferenceConfiguration.invalidateCache();
    }

    @Nullable
    public static VibeStreamProfile syncConnectedRouteIfNeeded(
            @NonNull Context context,
            @NonNull PreferenceConfiguration prefs,
            long handle,
            int tier,
            boolean portraitInvert
    ) {
        if (prefs.routeProfile == null) return null;
        VibeStreamProfile target = prefs.routeProfile.resolveProfileForTier(tier, portraitInvert);
        if ((target.followResolution || target.followFrameRate)
                && handle > 0L && VibeQuicNativeBridge.isNativeLoaded()) {
            long hostMode = VibeQuicNativeBridge.nativeHostDisplayMode(handle);
            target = target.resolveHostMode(hostMode, target.followResolution, target.followFrameRate);
        }
        return target;
    }

    public static void saveConnectedSessionEdit(
            @NonNull Context context,
            @Nullable String pcUuid,
            int tier,
            @NonNull PreferenceConfiguration prefConfig,
            @NonNull VibeStreamProfile previous,
            @NonNull VibeStreamProfile next
    ) {
        VibeStreamProfile selected = new VibeStreamProfile(previous.width, previous.height,
                previous.fpsX100, previous.bitrateKbps, prefConfig.followHostResolution,
                prefConfig.followHostFrameRate);
        StreamRouteProfile rp = prefConfig.routeProfile;
        boolean keepFollowLanRes = tier != TIER_LAN && rp != null && rp.followsLanResolution(tier)
                && selected.followResolution == next.followResolution
                && (next.followResolution || next.sameSize(selected));
        boolean keepFollowLanFps = tier != TIER_LAN && rp != null && rp.followsLanFps(tier)
                && selected.followFrameRate == next.followFrameRate
                && (next.followFrameRate || next.fpsX100 == selected.fpsX100);
        boolean keepFollowLanBr = tier != TIER_LAN && rp != null && rp.followsLanBitrate(tier)
                && selected.bitrateKbps == next.bitrateKbps;
        saveLiveEdit(context, pcUuid, tier, selected, next,
                prefConfig.autoInvertVideoResolution, keepFollowLanRes, keepFollowLanFps, keepFollowLanBr);
        prefConfig.followHostResolution = next.followResolution;
        prefConfig.followHostFrameRate = next.followFrameRate;
        int lanBr = tier == TIER_LAN ? next.bitrateKbps : (rp != null ? rp.lanBitrateKbps : next.bitrateKbps);
        prefConfig.routeProfile = read(DeviceStreamSettings.effective(context, pcUuid), lanBr);
    }

    public static void saveExplicitLiveEdit(
            @NonNull Context context,
            @Nullable String pcUuid,
            int tier,
            @Nullable PreferenceConfiguration prefConfig,
            @NonNull VibeStreamProfile previous,
            @NonNull VibeStreamProfile next,
            boolean followLanRes,
            boolean followLanFps,
            boolean followLanBitrate
    ) {
        boolean followRes = prefConfig != null ? prefConfig.followHostResolution : previous.followResolution;
        boolean followFps = prefConfig != null ? prefConfig.followHostFrameRate : previous.followFrameRate;
        boolean autoInvert = prefConfig != null && prefConfig.autoInvertVideoResolution;
        VibeStreamProfile selected = new VibeStreamProfile(previous.width, previous.height,
                previous.fpsX100, previous.bitrateKbps, followRes, followFps);
        saveLiveEdit(context, pcUuid, tier, selected, next,
                autoInvert, followLanRes, followLanFps, followLanBitrate);
        if (prefConfig != null) {
            StreamRouteProfile rp = prefConfig.routeProfile;
            prefConfig.followHostResolution = next.followResolution;
            prefConfig.followHostFrameRate = next.followFrameRate;
            int lanBr = tier == TIER_LAN ? next.bitrateKbps : (rp != null ? rp.lanBitrateKbps : next.bitrateKbps);
            prefConfig.routeProfile = read(DeviceStreamSettings.effective(context, pcUuid), lanBr);
        }
    }
}
