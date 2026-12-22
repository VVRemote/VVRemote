package com.limelight.ui.sidebar;

import android.util.Size;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.ArrayAdapter;
import android.widget.SeekBar;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import androidx.appcompat.app.AlertDialog;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.preferences.LocalDisplayOptions;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamBitrate;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeStreamProfile;

import java.math.BigDecimal;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

/** The card shows the live target. Only acknowledged edits update the active profile. */
final class SidebarStreamControls {
    private final Game game;
    private final View card;
    private final TextView edit, resolution, frameRate, bitrate;
    private final TextView resolutionTitle, frameRateTitle;

    SidebarStreamControls(Game game, View root) {
        this.game = game;
        card = root.findViewById(R.id.sidebarStreamDisplayCard);
        edit = card.findViewById(R.id.sidebarEditStream);
        resolution = card.findViewById(R.id.sidebarStreamResValue);
        frameRate = card.findViewById(R.id.sidebarStreamFpsValue);
        bitrate = card.findViewById(R.id.sidebarStreamBitrateValue);
        resolutionTitle = card.findViewById(R.id.sidebarStreamResTitle);
        frameRateTitle = card.findViewById(R.id.sidebarStreamFpsTitle);
        card.setOnClickListener(v -> open());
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
        VibeStreamProfile profile = standalone ? coord.getStreamProfile()
                : new VibeStreamProfile(prefs.width, prefs.height, Math.round(prefs.fps * 100), prefs.bitrate);
        LocalDisplayOptions display = new LocalDisplayOptions(game);
        resolutionTitle.setText(display.label(game, game.getString(R.string.vibe_sidebar_display_res),
                display.matches(profile.width, profile.height)));
        frameRateTitle.setText(display.label(game, game.getString(R.string.vibe_sidebar_display_fps),
                profile.fpsX100 == display.fpsX100));
        resolution.setText(new Size(profile.width, profile.height).toString());
        frameRate.setText(fpsLabel(profile.fpsX100));
        bitrate.setText(bitrateLabel(profile.bitrateKbps));
    }

    static String fpsLabel(int value) {
        return BigDecimal.valueOf(value, 2).stripTrailingZeros().toPlainString() + " FPS";
    }

    static String bitrateLabel(int value) {
        return BigDecimal.valueOf(value, 3).stripTrailingZeros().toPlainString() + " Mbps";
    }

    static List<Size> resolutions(Size current) {
        List<Size> sizes = new ArrayList<>();
        boolean portrait = current.getHeight() > current.getWidth();
        for (int[] s : new int[][]{{854, 480}, {1280, 720}, {1280, 800}, {1600, 900},
                {1920, 1080}, {1920, 1200}, {2560, 1440}, {2560, 1600}, {3840, 2160}}) {
            sizes.add(portrait ? new Size(s[1], s[0]) : new Size(s[0], s[1]));
        }
        if (!sizes.contains(current)) sizes.add(0, current);
        return sizes;
    }

    private static <T> void bind(Spinner spinner, List<T> options, T current) {
        ArrayAdapter<T> adapter = new ArrayAdapter<>(spinner.getContext(),
                R.layout.vibe_spinner_item, options);
        adapter.setDropDownViewResource(R.layout.vibe_spinner_dropdown_item);
        spinner.setAdapter(adapter);
        spinner.setSelection(options.indexOf(current));
    }

    private void open() {
        VibeSessionCoordinator coord = game.getVibeSessionCoordinator();
        if (coord == null || coord.isClosed() || !game.connected || !card.isClickable()) return;
        VibeStreamProfile current = coord.getStreamProfile();
        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(game);
        View body = LayoutInflater.from(builder.getContext()).inflate(R.layout.dialog_live_stream, null);
        Spinner size = body.findViewById(R.id.liveResolution);
        Spinner fps = body.findViewById(R.id.liveFrameRate);
        Size initialSize = new Size(current.width, current.height);
        LocalDisplayOptions display = new LocalDisplayOptions(game);
        Size nativeSize = display.orientedSize(current.height > current.width);
        List<Size> sizes = resolutions(initialSize);
        if (!sizes.contains(nativeSize) && nativeSize.getWidth() <= 4096 && nativeSize.getHeight() <= 4096) {
            sizes.add(0, nativeSize);
        }
        List<String> sizeLabels = new ArrayList<>();
        for (Size s : sizes) sizeLabels.add(display.label(game, s.toString(), s.equals(nativeSize)));
        String follow = game.getString(R.string.live_follow_host);
        long hostMode = VibeQuicNativeBridge.nativeHostDisplayMode(coord.getActiveVspClientHandle());
        if (hostMode != 0) sizeLabels.add(follow);
        bind(size, sizeLabels, hostMode != 0 && game.getPrefConfig().followHostResolution
                ? follow : sizeLabels.get(sizes.indexOf(initialSize)));
        List<Integer> rates = new ArrayList<>(Arrays.asList(
                1500, 2400, 3000, 4500, 6000, 9000, 12000, 14400, 16500, 24000));
        if (display.fpsX100 >= 1500 && display.fpsX100 <= 24000 && !rates.contains(display.fpsX100)) {
            rates.add(display.fpsX100);
        }
        if (!rates.contains(current.fpsX100)) rates.add(current.fpsX100);
        Collections.sort(rates);
        List<String> labels = new ArrayList<>();
        for (int rate : rates) labels.add(display.label(game, fpsLabel(rate), rate == display.fpsX100));
        if (hostMode != 0) labels.add(follow);
        bind(fps, labels, hostMode != 0 && game.getPrefConfig().followHostFrameRate
                ? follow : labels.get(rates.indexOf(current.fpsX100)));

        StreamBitrate bitrate = new StreamBitrate(body, current.bitrateKbps);
        AlertDialog dialog = builder.setTitle(R.string.live_stream_title).setView(body)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.live_stream_apply, null).show();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                    int kbps = bitrate.validated();
                    if (kbps <= 0) return;
                    dialog.dismiss();
                    boolean useSize = size.getSelectedItemPosition() == sizes.size();
                    boolean useRate = fps.getSelectedItemPosition() == rates.size();
                    Size selected = useSize ? initialSize : sizes.get(size.getSelectedItemPosition());
                    VibeStreamProfile next = new VibeStreamProfile(selected.getWidth(), selected.getHeight(),
                            useRate ? current.fpsX100 : rates.get(fps.getSelectedItemPosition()), kbps)
                            .resolveHostMode(hostMode, useSize, useRate);
                    card.setClickable(false);
                    edit.setText(R.string.live_stream_applying);
                    game.applyLiveStreamProfile(next, success -> {
                        edit.setText(R.string.live_stream_edit);
                        refresh();
                        if (!success) Toast.makeText(game, R.string.live_stream_failed, Toast.LENGTH_LONG).show();
                    });
        });
    }
}
