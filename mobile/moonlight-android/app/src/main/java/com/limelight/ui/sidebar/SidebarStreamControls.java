package com.limelight.ui.sidebar;

import android.graphics.Typeface;
import android.util.Size;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.preferences.LocalDisplayOptions;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamBitrate;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeStreamProfile;

import java.math.BigDecimal;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** The card shows the live target and route profile. Only acknowledged edits update the active tier. */
final class SidebarStreamControls {
    private final Game game;
    private final View card;
    private final TextView edit, routeBadge, resolution, frameRate, bitrate;
    private final TextView resolutionTitle, frameRateTitle, bitrateTitle;

    SidebarStreamControls(Game game, View root) {
        this.game = game;
        card = root.findViewById(R.id.sidebarStreamDisplayCard);
        edit = card.findViewById(R.id.sidebarEditStream);
        routeBadge = card.findViewById(R.id.sidebarStreamRouteBadge);
        resolution = card.findViewById(R.id.sidebarStreamResValue);
        frameRate = card.findViewById(R.id.sidebarStreamFpsValue);
        bitrate = card.findViewById(R.id.sidebarStreamBitrateValue);
        resolutionTitle = card.findViewById(R.id.sidebarStreamResTitle);
        frameRateTitle = card.findViewById(R.id.sidebarStreamFpsTitle);
        bitrateTitle = card.findViewById(R.id.sidebarStreamBitrateTitle);
        card.setOnClickListener(v -> open());
    }

    private int currentRouteTier() {
        VibeSessionCoordinator coord = game.getVibeSessionCoordinator();
        long handle = coord != null && !coord.isClosed() ? coord.getActiveVspClientHandle() : 0L;
        String ep = coord != null && !coord.getActiveServerEndpoint().isEmpty()
                ? coord.getActiveServerEndpoint() : game.getStreamHost();
        return StreamRouteProfile.classifyTier(game, handle, ep);
    }

    static int tierBadgeBg(int tier) {
        return tier == StreamRouteProfile.TIER_RELAY ? R.drawable.sidebar_bg_badge_relay
                : (tier == StreamRouteProfile.TIER_P2P ? R.drawable.sidebar_bg_badge_p2p
                : R.drawable.sidebar_bg_badge_lan);
    }

    static int tierBadgeFg(int tier) {
        return tier == StreamRouteProfile.TIER_RELAY ? R.color.sidebar_badge_relay_fg
                : (tier == StreamRouteProfile.TIER_P2P ? R.color.sidebar_badge_p2p_fg
                : R.color.sidebar_badge_lan_fg);
    }

    static int tierNameRes(int tier) {
        return tier == StreamRouteProfile.TIER_RELAY ? R.string.route_tier_relay
                : (tier == StreamRouteProfile.TIER_P2P ? R.string.route_tier_p2p
                : R.string.route_tier_lan);
    }

    void refresh() {
        VibeSessionCoordinator coord = game.getVibeSessionCoordinator();
        boolean standalone = coord != null && coord.getLastSessionAttachMode()
                == VibeSessionCoordinator.SessionAttachMode.VSP_PRIMARY_STANDALONE;
        boolean editable = standalone && game.connected && !coord.isClosed()
                && coord.getActiveVspClientHandle() > 0;
        edit.setVisibility(editable ? View.VISIBLE : View.GONE);
        card.setClickable(editable);
        card.setFocusable(editable);
        PreferenceConfiguration prefs = game.getPrefConfig();
        if (prefs == null) return;

        android.content.Context themeCtx = card.getContext();
        int tier = currentRouteTier();
        if (routeBadge != null) {
            routeBadge.setText(tierNameRes(tier));
            routeBadge.setBackgroundResource(tierBadgeBg(tier));
            routeBadge.setTextColor(ContextCompat.getColor(themeCtx, tierBadgeFg(tier)));
        }

        VibeStreamProfile profile = standalone ? coord.getStreamProfile()
                : new VibeStreamProfile(prefs.width, prefs.height, Math.round(prefs.fps * 100), prefs.bitrate);
        LocalDisplayOptions display = new LocalDisplayOptions(game);
        resolutionTitle.setText(display.label(themeCtx, themeCtx.getString(R.string.vibe_sidebar_display_res),
                display.matches(profile.width, profile.height)));
        frameRateTitle.setText(display.label(themeCtx, themeCtx.getString(R.string.vibe_sidebar_display_fps),
                profile.fpsX100 == display.fpsX100));
        resolution.setText(new Size(profile.width, profile.height).toString());
        frameRate.setText(fpsLabel(profile.fpsX100));
        bitrate.setText(bitrateLabel(profile.bitrateKbps));

        StreamRouteProfile rp = prefs.routeProfile;
        int secColor = ContextCompat.getColor(themeCtx, R.color.sidebar_text_secondary);
        int priColor = ContextCompat.getColor(themeCtx, R.color.sidebar_text_primary);
        if (tier == StreamRouteProfile.TIER_LAN) {
            if (bitrateTitle != null) {
                bitrateTitle.setText(R.string.bitrate_short);
                bitrateTitle.setTextColor(secColor);
            }
            bitrate.setTextColor(priColor);
        } else {
            boolean customBr = rp != null && (rp.hasIndependentBitrate(tier)
                    || profile.bitrateKbps != rp.lanBitrateKbps);
            int accent = ContextCompat.getColor(themeCtx, tierBadgeFg(tier));
            if (bitrateTitle != null) {
                bitrateTitle.setText(customBr
                        ? (tier == StreamRouteProfile.TIER_RELAY
                                ? R.string.sidebar_bitrate_relay : R.string.sidebar_bitrate_p2p)
                        : R.string.sidebar_bitrate_follow_lan);
                bitrateTitle.setTextColor(customBr ? accent : secColor);
            }
            bitrate.setTextColor(customBr ? accent : secColor);
        }
    }

    static String fpsLabel(int value) {
        return BigDecimal.valueOf(value, 2).stripTrailingZeros().toPlainString() + " FPS";
    }

    static String bitrateLabel(int value) {
        return BigDecimal.valueOf(value, 3).stripTrailingZeros().toPlainString() + " Mbps";
    }

    static List<Size> resolutions(Size current) {
        return LocalDisplayOptions.resolutions(current);
    }

    private static <T> void bind(Spinner spinner, List<T> options, T current) {
        ArrayAdapter<T> adapter = new ArrayAdapter<>(spinner.getContext(),
                R.layout.vibe_spinner_item, options);
        adapter.setDropDownViewResource(R.layout.vibe_spinner_dropdown_item);
        spinner.setAdapter(adapter);
        int idx = options.indexOf(current);
        spinner.setSelection(Math.max(0, idx));
    }

    private void bindRouteChips(View body, int activeTier) {
        android.content.Context ctx = body.getContext();
        int[] chipIds = {R.id.liveRouteChipLan, R.id.liveRouteChipP2p, R.id.liveRouteChipRelay};
        int mutedFg = ContextCompat.getColor(ctx, R.color.sidebar_text_secondary);
        for (int i = 0; i < 3; i++) {
            TextView chip = body.findViewById(chipIds[i]);
            if (chip == null) continue;
            boolean active = (i == activeTier);
            chip.setBackgroundResource(active ? tierBadgeBg(i) : R.drawable.sidebar_bg_segment_track);
            chip.setTextColor(active ? ContextCompat.getColor(ctx, tierBadgeFg(i)) : mutedFg);
            chip.setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            chip.setAlpha(active ? 1.0f : 0.48f);
        }
        TextView hint = body.findViewById(R.id.liveRouteHint);
        if (hint != null) {
            hint.setText(activeTier == StreamRouteProfile.TIER_LAN
                    ? ctx.getString(R.string.device_stream_hint)
                    : ctx.getString(R.string.sidebar_route_save_tier_hint,
                            ctx.getString(tierNameRes(activeTier))));
        }
    }

    private void open() {
        VibeSessionCoordinator coord = game.getVibeSessionCoordinator();
        if (coord == null || coord.isClosed() || !game.connected || !card.isClickable()) return;
        VibeStreamProfile current = coord.getStreamProfile();
        PreferenceConfiguration prefs = game.getPrefConfig();
        int activeTier = currentRouteTier();
        StreamRouteProfile rp = (prefs != null && prefs.routeProfile != null)
                ? prefs.routeProfile
                : StreamRouteProfile.read(
                        DeviceStreamSettings.effective(game, game.getStreamPcUuid()),
                        current.bitrateKbps);
        boolean portrait = current.height > current.width;
        long hostMode = VibeQuicNativeBridge.nativeHostDisplayMode(coord.getActiveVspClientHandle());
        VibeStreamProfile lanResolved = rp.resolveProfileForTier(StreamRouteProfile.TIER_LAN, portrait)
                .resolveHostMode(hostMode,
                        StreamPrefContract.FOLLOW_HOST.equals(rp.lanResolution),
                        StreamPrefContract.FOLLOW_HOST.equals(rp.lanFps));

        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(card.getContext());
        View body = LayoutInflater.from(builder.getContext()).inflate(R.layout.dialog_live_stream, null);
        bindRouteChips(body, activeTier);

        Spinner size = body.findViewById(R.id.liveResolution);
        Spinner fps = body.findViewById(R.id.liveFrameRate);
        Size initialSize = new Size(current.width, current.height);
        LocalDisplayOptions display = new LocalDisplayOptions(game);
        Size nativeSize = display.orientedSize(portrait);
        List<Size> sizes = new ArrayList<>(resolutions(initialSize));
        if (!sizes.contains(nativeSize) && nativeSize.getWidth() <= 4096 && nativeSize.getHeight() <= 4096) {
            sizes.add(0, nativeSize);
        }
        for (int i = sizes.size() - 1; i >= 0; --i) {
            Size s = sizes.get(i);
            if (!initialSize.equals(s) && coord.videoPlan.rateLimit(s.getWidth(), s.getHeight()) < 1500) sizes.remove(i);
        }
        String followHost = game.getString(R.string.live_follow_host);
        String followLanResLabel = activeTier == StreamRouteProfile.TIER_LAN ? null
                : game.getString(R.string.route_follow_lan_fmt,
                        StreamPrefContract.FOLLOW_HOST.equals(rp.lanResolution)
                                ? followHost : (lanResolved.width + "x" + lanResolved.height));
        List<String> sizeLabels = new ArrayList<>();
        if (followLanResLabel != null) sizeLabels.add(followLanResLabel);
        for (Size s : sizes) sizeLabels.add(display.label(game, s.toString(), s.equals(nativeSize)));
        if (hostMode != 0) sizeLabels.add(followHost);
        int sizeOffset = followLanResLabel != null ? 1 : 0;
        String initialSizeChoice = (followLanResLabel != null && rp.followsLanResolution(activeTier))
                ? followLanResLabel
                : (hostMode != 0 && prefs != null && prefs.followHostResolution
                        ? followHost : sizeLabels.get(sizeOffset + sizes.indexOf(initialSize)));
        bind(size, sizeLabels, initialSizeChoice);

        List<Integer> rates = new ArrayList<>(Arrays.asList(
                1500, 2400, 3000, 4500, 6000, 9000, 12000, 14400, 16500, 24000));
        if (display.fpsX100 >= 1500 && display.fpsX100 <= 24000 && !rates.contains(display.fpsX100)) {
            rates.add(display.fpsX100);
        }
        if (!rates.contains(current.fpsX100)) rates.add(current.fpsX100);
        Collections.sort(rates);
        String followLanFpsLabel = activeTier == StreamRouteProfile.TIER_LAN ? null
                : game.getString(R.string.route_follow_lan_fmt,
                        StreamPrefContract.FOLLOW_HOST.equals(rp.lanFps)
                                ? followHost : fpsLabel(lanResolved.fpsX100));
        List<LiveRateChoices.Rate> entries = new ArrayList<>();
        VibeStreamProfile host = current.resolveHostMode(hostMode, true, true);
        LiveRateChoices.Rate preferred = null;
        if (followLanFpsLabel != null) {
            entries.add(new LiveRateChoices.Rate(lanResolved.fpsX100, LiveRateChoices.Kind.LAN, followLanFpsLabel));
            if (rp.followsLanFps(activeTier)) preferred = entries.get(0);
        }
        for (int rate : rates) {
            LiveRateChoices.Rate entry = new LiveRateChoices.Rate(rate, LiveRateChoices.Kind.EXPLICIT,
                    display.label(game, fpsLabel(rate), rate == display.fpsX100));
            entries.add(entry);
            if (rate == current.fpsX100 && preferred == null) preferred = entry;
        }
        if (hostMode != 0) {
            LiveRateChoices.Rate sameAsHost = new LiveRateChoices.Rate(host.fpsX100, LiveRateChoices.Kind.HOST, followHost);
            entries.add(sameAsHost);
            if (prefs != null && prefs.followHostFrameRate && (preferred == null || preferred.kind != LiveRateChoices.Kind.LAN))
                preferred = sameAsHost;
        }
        LiveRateChoices.Rate initialRate = preferred;
        int initialLimit = Math.max(current.fpsX100, coord.videoPlan.rateLimit(current.width, current.height));
        LiveRateChoices initial = new LiveRateChoices(entries, initialRate, initialLimit);
        bind(fps, initial.available, initial.selected);
        size.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
            private int last = sizeLabels.indexOf(initialSizeChoice);
            private LiveRateChoices.Rate wanted = initialRate, automatic = initial.selected;

            @Override public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                if (position == last) return;
                last = position;
                int index = position - sizeOffset;
                Size target = index < 0 ? new Size(lanResolved.width, lanResolved.height)
                        : index == sizes.size() ? new Size(host.width, host.height) : sizes.get(index);
                LiveRateChoices.Rate selected = (LiveRateChoices.Rate) fps.getSelectedItem();
                if (selected != null && selected != automatic) wanted = selected;
                int limit = target.equals(initialSize) ? initialLimit
                        : coord.videoPlan.rateLimit(target.getWidth(), target.getHeight());
                LiveRateChoices next = new LiveRateChoices(entries, wanted, limit);
                automatic = next.selected;
                bind(fps, next.available, next.selected);
                fps.setEnabled(next.selected != null);
            }
            @Override public void onNothingSelected(AdapterView<?> parent) {}
        });

        StreamBitrate bitrateEditor = new StreamBitrate(body, current.bitrateKbps);
        boolean[] followLanBr = {activeTier != StreamRouteProfile.TIER_LAN && rp.followsLanBitrate(activeTier)};
        TextView followChip = body.findViewById(R.id.liveFollowLanBitrate);
        if (followChip != null && activeTier != StreamRouteProfile.TIER_LAN) {
            followChip.setVisibility(View.VISIBLE);
            followChip.setText(game.getString(
                    R.string.sidebar_follow_lan_bitrate_chip, StreamBitrate.mbps(rp.lanBitrateKbps)));
            Runnable syncChip = () -> {
                followChip.setBackgroundResource(followLanBr[0]
                        ? tierBadgeBg(activeTier) : R.drawable.sidebar_bg_segment_track);
                followChip.setTextColor(ContextCompat.getColor(body.getContext(), followLanBr[0]
                        ? tierBadgeFg(activeTier) : R.color.sidebar_text_secondary));
                followChip.setTypeface(followLanBr[0] ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            };
            syncChip.run();
            followChip.setOnClickListener(v -> {
                followLanBr[0] = !followLanBr[0];
                if (followLanBr[0]) bitrateEditor.setValue(rp.lanBitrateKbps);
                syncChip.run();
            });
            bitrateEditor.setOnUserChangedListener(() -> {
                if (followLanBr[0]) {
                    followLanBr[0] = false;
                    syncChip.run();
                }
            });
        }

        AlertDialog dialog = builder.setTitle(R.string.live_stream_title).setView(body)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.live_stream_apply, null).show();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
            int enteredKbps = bitrateEditor.validated();
            if (enteredKbps <= 0) return;
            LiveRateChoices.Rate selectedRate = (LiveRateChoices.Rate) fps.getSelectedItem();
            if (selectedRate == null) return;
            dialog.dismiss();

            int sizePos = size.getSelectedItemPosition();
            boolean useLanRes = activeTier != StreamRouteProfile.TIER_LAN && sizePos == 0;
            boolean useLanFps = selectedRate.kind == LiveRateChoices.Kind.LAN;
            boolean useLanBr = activeTier != StreamRouteProfile.TIER_LAN && followLanBr[0];

            boolean useHostRes = useLanRes
                    ? StreamPrefContract.FOLLOW_HOST.equals(rp.lanResolution)
                    : (hostMode != 0 && (sizePos - sizeOffset) == sizes.size());
            boolean useHostFps = useLanFps
                    ? StreamPrefContract.FOLLOW_HOST.equals(rp.lanFps)
                    : selectedRate.kind == LiveRateChoices.Kind.HOST;

            int targetW, targetH;
            if (useLanRes) {
                targetW = lanResolved.width;
                targetH = lanResolved.height;
            } else if (useHostRes) {
                targetW = initialSize.getWidth();
                targetH = initialSize.getHeight();
            } else {
                Size sel = sizes.get(Math.max(0, Math.min(sizes.size() - 1, sizePos - sizeOffset)));
                targetW = sel.getWidth();
                targetH = sel.getHeight();
            }
            int targetFpsX100 = selectedRate.value;
            int targetKbps = useLanBr ? rp.lanBitrateKbps : enteredKbps;

            VibeStreamProfile next = new VibeStreamProfile(targetW, targetH, targetFpsX100, targetKbps)
                    .resolveHostMode(hostMode, useHostRes, useHostFps);
            card.setClickable(false);
            edit.setText(R.string.live_stream_applying);
            game.applyLiveStreamProfile(next, () -> StreamRouteProfile.saveExplicitLiveEdit(
                    game, game.getStreamPcUuid(), activeTier, game.getPrefConfig(),
                    current, next, useLanRes, useLanFps, useLanBr), success -> {
                edit.setText(R.string.live_stream_edit);
                refresh();
                if (!success) Toast.makeText(game, R.string.live_stream_failed, Toast.LENGTH_LONG).show();
            });
        });
    }
}
