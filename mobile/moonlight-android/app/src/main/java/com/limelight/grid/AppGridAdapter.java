package com.limelight.grid;

import android.content.Context;
import android.graphics.BitmapFactory;
import android.text.TextUtils;
import android.view.View;
import android.widget.ImageView;
import android.widget.ProgressBar;
import android.widget.RelativeLayout;
import android.widget.TextView;

import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.AppView;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.grid.assets.CachedAppAssetLoader;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.grid.assets.MemoryAssetLoader;
import com.limelight.grid.assets.NetworkAssetLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.UiHelper;

import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;

@SuppressWarnings("unchecked")
public class AppGridAdapter extends GenericGridAdapter<AppView.AppObject> {
    private static final int ART_WIDTH_PX = 300;
    private static final int SMALL_WIDTH_DP = 110;
    private static final int LARGE_WIDTH_DP = 170;

    private final ComputerDetails computer;
    private final String uniqueId;
    private final boolean showHiddenApps;

    private CachedAppAssetLoader loader;
    private final Set<Integer> hiddenAppIds = new HashSet<>();
    private final ArrayList<AppView.AppObject> allApps = new ArrayList<>();
    private String searchQuery = "";

    public AppGridAdapter(
            Context context,
            PreferenceConfiguration prefs,
            ComputerDetails computer,
            String uniqueId,
            boolean showHiddenApps
    ) {
        super(context, getLayoutIdForPreferences(prefs));
        this.computer = computer;
        this.uniqueId = uniqueId;
        this.showHiddenApps = showHiddenApps;
        updateLayoutWithPreferences(context, prefs);
    }

    public List<AppView.AppObject> getAllAppsSnapshot() {
        return new ArrayList<>(allApps);
    }

    public void setSearchQuery(@Nullable String rawQuery) {
        String clean = rawQuery != null ? rawQuery.trim().toLowerCase(Locale.ROOT) : "";
        if (clean.equals(this.searchQuery)) {
            return;
        }
        this.searchQuery = clean;
        rebuildVisibleItems();
        notifyDataSetChanged();
    }

    private boolean matchesFilter(AppView.AppObject app) {
        if (!showHiddenApps && app.isHidden) {
            return false;
        }
        if (searchQuery.isEmpty()) {
            return true;
        }
        String name = (app.app != null && app.app.getAppName() != null)
                ? app.app.getAppName().toLowerCase(Locale.ROOT)
                : "";
        return name.contains(searchQuery) || (isVvDesktop(app) &&
                context.getString(R.string.vv_full_desktop).toLowerCase(Locale.ROOT).contains(searchQuery));
    }

    private void rebuildVisibleItems() {
        itemList.clear();
        for (AppView.AppObject app : allApps) {
            app.isHidden = hiddenAppIds.contains(app.app.getAppId());
            if (matchesFilter(app)) {
                itemList.add(app);
            }
        }
    }

    @Override
    public long getItemId(int i) {
        if (i < 0 || i >= itemList.size()) {
            return -1L;
        }
        AppView.AppObject obj = itemList.get(i);
        if (obj != null && obj.app != null) {
            return obj.app.getAppId();
        }
        return super.getItemId(i);
    }

    public void updateHiddenApps(Set<Integer> newHiddenAppIds, boolean hideImmediately) {
        this.hiddenAppIds.clear();
        this.hiddenAppIds.addAll(newHiddenAppIds);

        if (hideImmediately) {
            rebuildVisibleItems();
        } else {
            for (AppView.AppObject app : allApps) {
                app.isHidden = hiddenAppIds.contains(app.app.getAppId());
            }
        }
        notifyDataSetChanged();
    }

    private static int getLayoutIdForPreferences(PreferenceConfiguration prefs) {
        return prefs.smallIconMode ? R.layout.app_grid_item_small : R.layout.app_grid_item;
    }

    public void updateLayoutWithPreferences(Context context, PreferenceConfiguration prefs) {
        int dpi = context.getResources().getDisplayMetrics().densityDpi;
        int dp = prefs.smallIconMode ? SMALL_WIDTH_DP : LARGE_WIDTH_DP;

        double scalingDivisor = ART_WIDTH_PX / (dp * (dpi / 160.0));
        if (scalingDivisor < 1.0) {
            scalingDivisor = 1.0;
        }
        LimeLog.info("Art scaling divisor: " + scalingDivisor);

        if (loader != null) {
            cancelQueuedOperations();
        }

        this.loader = new CachedAppAssetLoader(
                computer,
                scalingDivisor,
                new NetworkAssetLoader(context, uniqueId),
                new MemoryAssetLoader(),
                new DiskAssetLoader(context),
                UiHelper.drawableToBitmap(ContextCompat.getDrawable(context, R.drawable.ic_vibe_apps))
        );

        setLayoutId(getLayoutIdForPreferences(prefs));
    }

    public void cancelQueuedOperations() {
        if (loader != null) {
            loader.cancelForegroundLoads();
            loader.cancelBackgroundLoads();
            loader.freeCacheMemory();
        }
    }

    private static void sortList(List<AppView.AppObject> list) {
        Collections.sort(list, (lhs, rhs) -> {
            int lIndex = lhs.app.getAppIndex();
            int rIndex = rhs.app.getAppIndex();
            if (lIndex == rIndex) {
                String lName = lhs.app.getAppName() != null ? lhs.app.getAppName().toLowerCase(Locale.ROOT) : "";
                String rName = rhs.app.getAppName() != null ? rhs.app.getAppName().toLowerCase(Locale.ROOT) : "";
                return lName.compareTo(rName);
            } else {
                return Integer.compare(lIndex, rIndex);
            }
        });
    }

    public void syncApps(List<AppView.AppObject> reconciledAllApps, List<AppView.AppObject> newlyAddedApps) {
        allApps.clear();
        allApps.addAll(reconciledAllApps);
        sortList(allApps);

        Set<Integer> newlyAddedIds = new HashSet<>(newlyAddedApps.size());
        for (AppView.AppObject added : newlyAddedApps) {
            newlyAddedIds.add(added.app.getAppId());
        }

        itemList.clear();
        for (AppView.AppObject app : allApps) {
            app.isHidden = hiddenAppIds.contains(app.app.getAppId());
            if (showHiddenApps || !app.isHidden) {
                if (newlyAddedIds.contains(app.app.getAppId()) && loader != null) {
                    loader.queueCacheLoad(app.app);
                }
                if (matchesFilter(app)) {
                    itemList.add(app);
                }
            }
        }
    }

    public void addApp(AppView.AppObject app) {
        app.isHidden = hiddenAppIds.contains(app.app.getAppId());
        allApps.add(app);
        sortList(allApps);

        if (showHiddenApps || !app.isHidden) {
            loader.queueCacheLoad(app.app);
            if (matchesFilter(app)) {
                itemList.add(app);
                sortList(itemList);
            }
        }
    }

    public void removeApp(AppView.AppObject app) {
        itemList.remove(app);
        allApps.remove(app);
    }

    @Override
    public void clear() {
        super.clear();
        allApps.clear();
    }

    // VSP reserves app 1 for the desktop, independent of the host UI language.
    private boolean isVvDesktop(AppView.AppObject obj) {
        return VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)
                && obj != null && obj.app != null && obj.app.getAppId() == 1;
    }

    private boolean isDesktopEntry(AppView.AppObject obj) {
        if (VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)) return isVvDesktop(obj);
        // Third-party AppList XML can have arbitrary IDs and no category.
        if (obj == null || obj.app == null || obj.app.getAppName() == null) {
            return false;
        }
        String lower = obj.app.getAppName().toLowerCase(Locale.ROOT);
        return lower.contains("desktop") || lower.contains("桌面");
    }

    @Override
    public void populateView(
            View parentView,
            ImageView imgView,
            RelativeLayout gridMask,
            ProgressBar prgView,
            TextView txtView,
            ImageView overlayView,
            AppView.AppObject obj
    ) {
        final boolean desktopCard = isDesktopEntry(obj);
        View iconBox = parentView.findViewById(R.id.vibe_app_icon_box);
        TextView subtitleTv = parentView.findViewById(R.id.vibe_app_subtitle);

        parentView.setBackgroundResource(desktopCard
                ? R.drawable.vibe_bg_card_primary
                : R.drawable.vibe_bg_card);

        if (iconBox != null) {
            iconBox.setBackgroundResource(android.R.color.transparent);
        }
        if (desktopCard) {
            txtView.setText(isVvDesktop(obj) ? context.getString(R.string.vv_full_desktop) : obj.app.getAppName());
            imgView.setImageResource(R.drawable.ic_computer);
            imgView.setColorFilter(ContextCompat.getColor(context, R.color.vibe_primary));
        } else {
            imgView.clearColorFilter();
            loader.populateImageView(obj.app, imgView, txtView);
            if (TextUtils.isEmpty(txtView.getText()) && obj.app != null) {
                txtView.setText(obj.app.getAppName());
            }
        }

        if (subtitleTv != null) {
            if (obj.isRunning) {
                subtitleTv.setText(R.string.vibe_app_running_sub);
                subtitleTv.setTextColor(ContextCompat.getColor(context, R.color.vibe_secondary));
            } else if (desktopCard) {
                subtitleTv.setText(R.string.vibe_app_full_desktop_sub);
                subtitleTv.setTextColor(ContextCompat.getColor(context, R.color.vibe_primary));
            } else {
                subtitleTv.setText(R.string.vibe_app_ready_sub);
                subtitleTv.setTextColor(ContextCompat.getColor(context, R.color.vibe_on_surface_variant));
            }
        }

        if (obj.isRunning) {
            overlayView.setImageResource(R.drawable.ic_vibe_play);
            overlayView.setColorFilter(ContextCompat.getColor(context, R.color.vibe_secondary));
            overlayView.setVisibility(View.VISIBLE);
        } else {
            overlayView.setVisibility(View.GONE);
        }

        float targetAlpha = obj.isHidden ? 0.45f : 1.0f;
        if (parentView.getAlpha() != targetAlpha) {
            parentView.setAlpha(targetAlpha);
        }
    }
}
