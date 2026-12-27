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

    static void syncReconnectedSession(Game game) {
        if (!game.connected || game.sessionTornDown || game.isFinishing() || game.isDestroyed()) return;
        game.clipboardSyncHelper.rebindIfNeeded();
        if (game.vibeSessionCoordinator != null && Game.getActiveSession() == game) {
            com.limelight.vibe.files.VibeFileTransferManager.watchCurrentStream();
        }
        VibeSessionCoordinator coord = game.vibeSessionCoordinator;
        if (coord == null || coord.isClosed() || game.conn != null || game.decoderRenderer == null) return;
        VibeStreamProfile actual = coord.getStreamProfile();
        if (actual == null || actual.width <= 0 || actual.height <= 0) return;
        boolean geomChanged = actual.width != game.displayWidth || actual.height != game.displayHeight;
        boolean rateChanged = game.prefConfig != null && Math.round(game.prefConfig.fps * 100f) != actual.fpsX100;
        if (!geomChanged && !rateChanged) return;
        if (game.prefConfig != null) {
            game.prefConfig.fps = actual.fpsX100 / 100f;
            game.prefConfig.bitrate = actual.bitrateKbps;
        }
        if (geomChanged) {
            game.displayWidth = actual.width;
            game.displayHeight = actual.height;
            if (game.streamContainer != null && !game.streamContainer.is3DMode()) {
                android.view.SurfaceView sv = game.streamContainer.getSurfaceView();
                if (sv != null) {
                    try { sv.getHolder().setFixedSize(actual.width, actual.height); } catch (Throwable ignored) { }
                }
            }
            if (game.prefConfig != null) {
                game.controlFacade.applyVideoScaleMode(game.prefConfig.videoScaleMode);
            }
        }
        game.displayModeHelper.refreshDisplayRequest();
        coord.videoPlan.resize(game.decoderRenderer, actual);
        game.displayScale.onOutputChanging();
    }
}
