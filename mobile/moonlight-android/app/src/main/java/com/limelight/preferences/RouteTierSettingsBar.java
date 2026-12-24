package com.limelight.preferences;

import android.app.Activity;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.core.content.ContextCompat;

import com.limelight.R;

/**
 * Three-tier route profile selector ({@code LAN}, {@code P2P Direct}, {@code Relay})
 * mounted at the top of the video display settings card.
 */
final class RouteTierSettingsBar {
    private final Activity activity;
    private final LinearLayout[] tabs = new LinearLayout[3];
    private final TextView[] labels = new TextView[3];
    private final View[] indicators = new View[3];
    private int selectedTier = StreamRouteProfile.TIER_LAN;

    RouteTierSettingsBar(@NonNull Activity activity, @NonNull Runnable onTierChanged) {
        this.activity = activity;
        LinearLayout videoBody = activity.findViewById(R.id.vibeSecVideoBody);
        if (videoBody == null) return;

        float density = activity.getResources().getDisplayMetrics().density;
        int pad2 = Math.round(2f * density);
        int padV = Math.round(7f * density);
        int bot12 = Math.round(12f * density);
        int indW = Math.round(18f * density);
        int indH = Math.max(2, Math.round(2f * density));
        int indTop = Math.round(3f * density);

        LinearLayout track = new LinearLayout(activity);
        track.setId(R.id.vibeRouteSegTrack);
        track.setOrientation(LinearLayout.HORIZONTAL);
        track.setBackgroundResource(R.drawable.sidebar_bg_segment_track);
        track.setPadding(pad2, pad2, pad2, pad2);
        LinearLayout.LayoutParams trackLp = new LinearLayout.LayoutParams(
                LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        trackLp.bottomMargin = bot12;

        int[] tabIds = {R.id.vibeRouteSegLan, R.id.vibeRouteSegP2p, R.id.vibeRouteSegRelay};
        for (int i = 0; i < 3; i++) {
            final int tier = i;
            LinearLayout tab = new LinearLayout(activity);
            tab.setId(tabIds[i]);
            tab.setOrientation(LinearLayout.VERTICAL);
            tab.setGravity(Gravity.CENTER);
            tab.setBackgroundResource(R.drawable.sidebar_bg_segment_tab);
            tab.setPadding(pad2, padV, pad2, Math.max(pad2, padV - pad2));
            tab.setClickable(true);
            tab.setFocusable(true);

            TextView tv = new TextView(activity);
            tv.setTextSize(12.5f);
            tv.setGravity(Gravity.CENTER);
            tv.setSingleLine(true);
            tab.addView(tv, new LinearLayout.LayoutParams(
                    LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT));

            View ind = new View(activity);
            ind.setBackgroundResource(R.drawable.sidebar_bg_indicator);
            LinearLayout.LayoutParams indLp = new LinearLayout.LayoutParams(indW, indH);
            indLp.topMargin = indTop;
            tab.addView(ind, indLp);

            tab.setOnClickListener(v -> {
                if (selectedTier != tier) {
                    selectedTier = tier;
                    onTierChanged.run();
                }
            });

            tabs[i] = tab;
            labels[i] = tv;
            indicators[i] = ind;
            track.addView(tab, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        }
        videoBody.addView(track, 0, trackLp);
    }

    int getSelectedTier() {
        return selectedTier;
    }

    void refresh(@NonNull StreamRouteProfile rp) {
        if (tabs[0] == null) return;
        int[] baseRes = {R.string.route_tier_lan, R.string.route_tier_p2p, R.string.route_tier_relay};
        int[] activeColors = {
                ContextCompat.getColor(activity, R.color.sidebar_badge_lan_fg),
                ContextCompat.getColor(activity, R.color.sidebar_badge_p2p_fg),
                ContextCompat.getColor(activity, R.color.sidebar_badge_relay_fg)
        };
        int inactiveColor = ContextCompat.getColor(activity, R.color.vibe_on_surface_variant);
        for (int i = 0; i < 3; i++) {
            boolean active = (i == selectedTier);
            boolean hasCustom = rp.hasAnyIndependentOverride(i);
            String title = activity.getString(baseRes[i]);
            labels[i].setText(hasCustom ? (title + " •") : title);
            tabs[i].setSelected(active);
            labels[i].setTextColor(active ? activeColors[i] : inactiveColor);
            labels[i].setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
            indicators[i].setVisibility(active ? View.VISIBLE : View.INVISIBLE);
        }
    }
}
