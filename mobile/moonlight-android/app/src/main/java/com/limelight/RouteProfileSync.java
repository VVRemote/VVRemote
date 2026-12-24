package com.limelight;

import android.content.res.Configuration;
import android.os.SystemClock;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeStreamProfile;
import com.limelight.vibe.VspStreamRoute;

/** Main-thread state. A route observation is not an acknowledgment of the video settings. */
final class RouteProfileSync {
    private int applied = -1, pending = -1, attempts;
    private long retryAt;

    void onDecoderReady() { applied(-1); }

    void applied(int tier) {
        applied = tier;
        pending = -1;
        attempts = 0;
        retryAt = 0;
    }

    boolean begin(int tier, long now) {
        if (tier == applied) {
            applied(tier);
            return false;
        }
        if (tier != pending) {
            pending = tier;
            attempts = 0;
        } else if (attempts >= 3 || now < retryAt) {
            return false;
        }
        retryAt = now + (1000L << attempts++);
        return true;
    }

    void refresh(Game game) {
        VibeSessionCoordinator coord = game.vibeSessionCoordinator;
        if (coord == null || coord.isClosed() || coord.isReconnecting() || !game.connected
                || game.streamBackgrounded || game.sessionTornDown || game.prefConfig == null) return;
        StreamRouteProfile profiles = game.prefConfig.routeProfile;
        if (profiles == null || (!profiles.hasAnyIndependentOverride(StreamRouteProfile.TIER_P2P)
                && !profiles.hasAnyIndependentOverride(StreamRouteProfile.TIER_RELAY))) return;
        long handle = coord.getActiveVspClientHandle();
        VspStreamRoute route = VspStreamRoute.read(handle);
        if (route == null || route.kind == VspStreamRoute.UNKNOWN || route.kind == VspStreamRoute.RELAY_BLOCKED) return;
        int tier = StreamRouteProfile.classifyTier(game, route, null);
        if (!begin(tier, SystemClock.uptimeMillis())) return;
        boolean portrait = game.currentOrientation == Configuration.ORIENTATION_PORTRAIT
                && game.prefConfig.autoInvertVideoResolution;
        VibeStreamProfile target = StreamRouteProfile.syncConnectedRouteIfNeeded(
                game, game.prefConfig, handle, tier, portrait);
        if (target == null) return;
        game.bootstrapHelper.applyLiveStreamProfile(target, false, null, ok -> {
            if (!ok || game.vibeSessionCoordinator != coord || handle != coord.getActiveVspClientHandle()) return;
            applied(tier);
            game.prefConfig.followHostResolution = target.followResolution;
            game.prefConfig.followHostFrameRate = target.followFrameRate;
        });
    }
}
