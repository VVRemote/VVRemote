package com.limelight.grid;

import android.content.Context;
import android.text.TextUtils;
import android.view.View;
import android.widget.ImageView;
import android.widget.ProgressBar;
import android.widget.RelativeLayout;
import android.widget.TextView;

import androidx.annotation.Nullable;
import androidx.core.content.ContextCompat;

import com.limelight.PcView;
import com.limelight.R;
import com.limelight.StreamResume;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.MeshStage;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import java.util.Collections;
import java.util.Locale;

public class PcGridAdapter extends GenericGridAdapter<PcView.ComputerObject> {

    public interface CardActionCallbacks {
        void onEnterDesktop(PcView.ComputerObject computer);
        void onResumeStream(PcView.ComputerObject computer);
        void onOpenApps(PcView.ComputerObject computer);
        void onOpenFiles(PcView.ComputerObject computer);
        void onPair(PcView.ComputerObject computer);
        void onOtpPair(PcView.ComputerObject computer);
        void onWake(PcView.ComputerObject computer);
        void onMoreOptions(View cardView, PcView.ComputerObject computer);
    }

    @Nullable
    private CardActionCallbacks actionCallbacks;

    public PcGridAdapter(Context context, PreferenceConfiguration prefs) {
        super(context, R.layout.pc_grid_item);
    }

    public void setCardActionCallbacks(@Nullable CardActionCallbacks callbacks) {
        this.actionCallbacks = callbacks;
    }

    public void updateLayoutWithPreferences(Context context, PreferenceConfiguration prefs) {
        setLayoutId(R.layout.pc_grid_item);
    }

    public void addComputer(PcView.ComputerObject computer) {
        itemList.add(computer);
        sortList();
    }

    public void sortList() {
        Collections.sort(itemList, (lhs, rhs) -> {
            String lName = lhs.details.name != null ? lhs.details.name.toLowerCase(Locale.ROOT) : "";
            String rName = rhs.details.name != null ? rhs.details.name.toLowerCase(Locale.ROOT) : "";
            return lName.compareTo(rName);
        });
    }

    public boolean removeComputer(PcView.ComputerObject computer) {
        return itemList.remove(computer);
    }

    @Override
    public long getItemId(int i) {
        if (i < 0 || i >= itemList.size()) {
            return -1L;
        }
        PcView.ComputerObject obj = itemList.get(i);
        if (obj != null && obj.details != null && obj.details.uuid != null) {
            return obj.details.uuid.hashCode() & 0xFFFFFFFFL;
        }
        return super.getItemId(i);
    }

    private static String formatTuple(ComputerDetails.AddressTuple tuple) {
        if (tuple == null || TextUtils.isEmpty(tuple.address)) {
            return "";
        }
        if (tuple.port > 0 && tuple.port != 47989) {
            return tuple.address + ":" + tuple.port;
        }
        return tuple.address;
    }

    public static String resolvePrimaryHostAddress(ComputerDetails details) {
        if (details.activeAddress != null && !TextUtils.isEmpty(details.activeAddress.address)) {
            return formatTuple(details.activeAddress);
        }
        if (details.easyTierAddress != null && !TextUtils.isEmpty(details.easyTierAddress.address)) {
            return formatTuple(details.easyTierAddress);
        }
        if (details.localAddress != null && !TextUtils.isEmpty(details.localAddress.address)) {
            return formatTuple(details.localAddress);
        }
        if (details.manualAddress != null && !TextUtils.isEmpty(details.manualAddress.address)) {
            return details.manualAddress.address;
        }
        if (details.remoteAddress != null && !TextUtils.isEmpty(details.remoteAddress.address)) {
            return details.remoteAddress.address;
        }
        if (details.ipv6Address != null && !TextUtils.isEmpty(details.ipv6Address.address)) {
            return details.ipv6Address.address;
        }
        return "";
    }

    private static boolean isUsingEasyTierRoute(ComputerDetails details) {
        if (details.easyTierAddress == null || TextUtils.isEmpty(details.easyTierAddress.address)) {
            return false;
        }
        if (details.activeAddress == null) {
            return true;
        }
        return TextUtils.equals(details.activeAddress.address, details.easyTierAddress.address);
    }

    /** Returns {routeStringRes, routeColorRes, iconWellDrawableRes} obeying Stitch Route Color Law. */
    public static int[] resolveRouteDisplaySpec(ComputerDetails details) {
        boolean isOnline = (details.state == ComputerDetails.State.ONLINE);
        boolean isUnknown = (details.state == ComputerDetails.State.UNKNOWN);
        if (!isOnline && details.meshStage == MeshStage.SERVER)
            return new int[]{R.string.mesh_server_wait, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
        if (details.meshStage == MeshStage.DIRECT)
            return new int[]{R.string.mesh_direct_wait, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
        if (!isOnline && details.meshStage == MeshStage.ROUTE_TIMEOUT)
            return new int[]{R.string.mesh_route_timeout, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
        if (!isOnline && details.meshStage == MeshStage.ROUTES)
            return new int[]{R.string.mesh_route_wait, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
        boolean checking = isUnknown || details.meshStage == MeshStage.VERIFYING;
        if (!isOnline && !checking) {
            if (details.easyTierAddress != null && details.meshRouteCost > 0)
                return new int[]{R.string.mesh_service_unavailable, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
            return new int[]{R.string.vibe_route_offline, R.color.vibe_on_surface_variant, R.drawable.vibe_bg_icon_well_neutral};
        }
        if (checking && !isUsingEasyTierRoute(details)) {
            return new int[]{R.string.vibe_route_probing, R.color.vibe_primary, R.drawable.vibe_bg_icon_well};
        }
        if (isUsingEasyTierRoute(details)) {
            if (details.meshRouteCost > 1)
                return new int[]{R.string.vibe_route_relay, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
            if (details.meshRouteCost == 0)
                return new int[]{R.string.vibe_route_probing, R.color.vibe_on_surface_variant, R.drawable.vibe_bg_icon_well_neutral};
            return new int[]{R.string.vibe_route_easytier, R.color.vibe_primary, R.drawable.vibe_bg_icon_well};
        }
        if (details.localAddress != null
                && !TextUtils.isEmpty(details.localAddress.address)
                && (details.activeAddress == null
                || TextUtils.equals(details.activeAddress.address, details.localAddress.address))) {
            return new int[]{R.string.vibe_route_lan, R.color.vibe_secondary, R.drawable.vibe_bg_icon_well_secondary};
        }
        if (details.remoteAddress != null && !TextUtils.isEmpty(details.remoteAddress.address)) {
            return new int[]{R.string.vibe_route_wan, R.color.vibe_tertiary, R.drawable.vibe_bg_icon_well_tertiary};
        }
        return new int[]{R.string.vibe_route_lan, R.color.vibe_secondary, R.drawable.vibe_bg_icon_well_secondary};
    }

    @Override
    public void populateView(
            final View parentView,
            ImageView imgView,
            RelativeLayout gridMask,
            ProgressBar prgView,
            TextView txtView,
            ImageView overlayView,
            final PcView.ComputerObject obj
    ) {
        final ComputerDetails details = obj.details;
        final boolean resume = StreamResume.available(context, details);
        final boolean isOnline = (details.state == ComputerDetails.State.ONLINE);
        final boolean stalled = !isOnline && details.meshStage == MeshStage.ROUTE_TIMEOUT;
        final boolean isUnknown = !resume && !stalled && (details.state == ComputerDetails.State.UNKNOWN
                || (!isOnline && details.meshStage != MeshStage.NONE));
        final boolean isPaired = details.pairState == PairingManager.PairState.PAIRED
                && !com.limelight.vibe.VibeEd25519IdentityManager.requiresPairing(context, details.uuid);
        final int[] routeSpec = resolveRouteDisplaySpec(details);
        if (resume && (!isOnline || routeSpec[0] == R.string.vibe_route_probing)) {
            routeSpec[0] = R.string.vibe_pc_active_stream;
            routeSpec[1] = R.color.vibe_secondary;
            routeSpec[2] = R.drawable.vibe_bg_icon_well_secondary;
        }

        parentView.setBackgroundResource(isUnknown ? R.drawable.vibe_bg_card_primary : R.drawable.vibe_bg_card);
        View iconWell = parentView.findViewById(R.id.grid_image_layout);
        imgView.setImageResource(R.drawable.ic_computer);
        imgView.setAlpha(1.0f);
        txtView.setAlpha(1.0f);
        if (iconWell != null) {
            iconWell.setBackgroundResource(routeSpec[2]);
        }
        imgView.setColorFilter(ContextCompat.getColor(context, routeSpec[1]));

        prgView.setVisibility(isUnknown ? View.VISIBLE : View.INVISIBLE);
        if (!TextUtils.equals(txtView.getText(), details.name)) {
            txtView.setText(details.name);
        }

        TextView routeTagView = parentView.findViewById(R.id.vibe_pc_route_tag);
        if (routeTagView != null) {
            routeTagView.setText(routeSpec[0]);
            routeTagView.setTextColor(ContextCompat.getColor(context, routeSpec[1]));
        }

        TextView subtitleView = parentView.findViewById(R.id.vibe_pc_subtitle);
        if (subtitleView != null) {
            int statusStrId = isOnline
                    ? (isPaired ? R.string.vibe_pc_status_online_paired : R.string.vibe_pc_status_needs_pair)
                    : (isUnknown ? R.string.vibe_pc_status_probing : R.string.vibe_pc_status_offline);
            boolean noReply = !isOnline && !isUnknown && details.easyTierAddress != null
                    && details.meshRouteCost > 0;
            if (!isOnline && details.meshStage == MeshStage.SERVER)
                statusStrId = R.string.vibe_mesh_status_connecting;
            else if (!isOnline && details.meshStage == MeshStage.DIRECT)
                statusStrId = R.string.mesh_direct_only;
            else if (stalled)
                statusStrId = R.string.mesh_sync_stalled;
            else if (!isOnline && details.meshStage == MeshStage.ROUTES)
                statusStrId = R.string.mesh_sync_pending;
            else if (noReply)
                statusStrId = details.meshRouteCost == 1 ? R.string.vibe_pc_status_p2p_no_reply
                        : R.string.mesh_relay_no_reply;
            String statusText = context.getString(resume ? R.string.vibe_pc_status_online_paired : statusStrId);
            String hostAddr = resolvePrimaryHostAddress(details);
            String subtitleText = isUnknown || noReply || stalled
                    ? statusText
                    : (TextUtils.isEmpty(hostAddr)
                    ? statusText
                    : context.getString(R.string.vibe_pc_subtitle_format, hostAddr, statusText));
            subtitleView.setText(subtitleText);
            subtitleView.setTextColor(ContextCompat.getColor(context,
                    isUnknown ? R.color.vibe_primary : R.color.vibe_on_surface_variant));
        }

        if (!resume && isOnline && !isPaired) {
            overlayView.setImageResource(R.drawable.ic_lock);
            overlayView.setColorFilter(ContextCompat.getColor(context, R.color.vibe_tertiary));
            overlayView.setVisibility(View.VISIBLE);
        } else {
            overlayView.setVisibility(View.GONE);
        }

        bindActionButtons(parentView, obj, isOnline, isUnknown, isPaired, resume);
    }

    private void bindActionButtons(
            final View parentView,
            final PcView.ComputerObject obj,
            boolean isOnline,
            boolean isUnknown,
            boolean isPaired,
            boolean resume
    ) {
        View primaryBtn = parentView.findViewById(R.id.vibe_pc_primary_btn);
        ImageView primaryIcon = parentView.findViewById(R.id.vibe_pc_primary_icon);
        TextView primaryLabel = parentView.findViewById(R.id.vibe_pc_primary_label);
        View secondaryBtn = parentView.findViewById(R.id.vibe_pc_secondary_btn);
        ImageView secondaryIcon = parentView.findViewById(R.id.vibe_pc_secondary_icon);
        TextView secondaryLabel = parentView.findViewById(R.id.vibe_pc_secondary_label);
        View moreBtn = parentView.findViewById(R.id.vibe_pc_more_btn);
        View files = parentView.findViewById(R.id.vibe_pc_files_btn);
        if (files != null) {
            files.setVisibility(isPaired ? View.VISIBLE : View.GONE);
            files.setOnClickListener(v -> {
                if (actionCallbacks != null && isPaired) actionCallbacks.onOpenFiles(obj);
            });
        }

        if (primaryBtn == null || secondaryBtn == null || moreBtn == null) {
            return;
        }
        moreBtn.setOnClickListener(v -> {
            if (actionCallbacks != null) {
                actionCallbacks.onMoreOptions(parentView, obj);
            }
        });

        if (resume || (isOnline && isPaired)) {
            primaryBtn.setEnabled(true);
            primaryBtn.setBackgroundResource(R.drawable.vibe_bg_primary_btn);
            primaryIcon.setVisibility(View.VISIBLE);
            primaryIcon.setImageResource(R.drawable.ic_vibe_play);
            primaryIcon.setColorFilter(ContextCompat.getColor(context, R.color.vibe_on_primary));
            primaryLabel.setText(resume ? R.string.applist_menu_resume : R.string.vibe_pc_btn_enter_desktop);
            primaryLabel.setTextColor(ContextCompat.getColor(context, R.color.vibe_on_primary));
            primaryBtn.setOnClickListener(v -> {
                if (actionCallbacks == null) return;
                if (resume) actionCallbacks.onResumeStream(obj);
                else actionCallbacks.onEnterDesktop(obj);
            });

            secondaryBtn.setVisibility(isOnline && isPaired ? View.VISIBLE : View.GONE);
            secondaryIcon.setVisibility(View.VISIBLE);
            secondaryIcon.setImageResource(R.drawable.ic_vibe_apps);
            secondaryIcon.setColorFilter(ContextCompat.getColor(context, R.color.vibe_on_surface));
            secondaryLabel.setText(R.string.vibe_pc_btn_apps);
            secondaryBtn.setOnClickListener(v -> {
                if (actionCallbacks != null) actionCallbacks.onOpenApps(obj);
            });
        } else if (isOnline) {
            boolean allowLanPin = VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(obj.details);
            primaryBtn.setEnabled(true);
            primaryBtn.setBackgroundResource(R.drawable.vibe_bg_primary_btn);
            primaryIcon.setVisibility(View.VISIBLE);
            primaryIcon.setColorFilter(ContextCompat.getColor(context, R.color.vibe_on_primary));
            primaryLabel.setTextColor(ContextCompat.getColor(context, R.color.vibe_on_primary));

            if (allowLanPin) {
                primaryIcon.setImageResource(R.drawable.ic_lock);
                primaryLabel.setText(R.string.vibe_pc_btn_pair);
                primaryBtn.setOnClickListener(v -> {
                    if (actionCallbacks != null) actionCallbacks.onPair(obj);
                });

                secondaryBtn.setVisibility(View.VISIBLE);
                secondaryIcon.setVisibility(View.VISIBLE);
                secondaryIcon.setImageResource(R.drawable.ic_vibe_qr_scan);
                secondaryIcon.setColorFilter(ContextCompat.getColor(context, R.color.vibe_on_surface));
                secondaryLabel.setText(R.string.vibe_pc_btn_otp);
                secondaryBtn.setOnClickListener(v -> {
                    if (actionCallbacks != null) actionCallbacks.onOtpPair(obj);
                });
            } else {
                // Non-LAN device (EasyTier virtual mesh / WAN): hide PIN Pair button completely!
                primaryIcon.setImageResource(R.drawable.ic_vibe_qr_scan);
                primaryLabel.setText(R.string.vibe_pc_btn_qr_only);
                primaryBtn.setOnClickListener(v -> {
                    if (actionCallbacks != null) actionCallbacks.onOtpPair(obj);
                });
                secondaryBtn.setVisibility(View.GONE);
            }
        } else if (isUnknown) {
            primaryBtn.setEnabled(false);
            primaryBtn.setBackgroundResource(R.drawable.vibe_bg_primary_soft_btn);
            primaryIcon.setVisibility(View.GONE);
            primaryLabel.setText(R.string.vibe_pc_btn_connecting);
            primaryLabel.setTextColor(ContextCompat.getColor(context, R.color.vibe_primary));
            primaryBtn.setOnClickListener(null);
            secondaryBtn.setVisibility(View.GONE);
        } else {
            primaryBtn.setEnabled(true);
            primaryBtn.setBackgroundResource(R.drawable.vibe_bg_amber_btn);
            primaryIcon.setVisibility(View.VISIBLE);
            primaryIcon.setImageResource(R.drawable.ic_vibe_power);
            primaryIcon.setColorFilter(ContextCompat.getColor(context, R.color.vibe_tertiary));
            primaryLabel.setText(R.string.vibe_pc_btn_wake);
            primaryLabel.setTextColor(ContextCompat.getColor(context, R.color.vibe_tertiary));
            primaryBtn.setOnClickListener(v -> {
                if (actionCallbacks != null) actionCallbacks.onWake(obj);
            });
            secondaryBtn.setVisibility(View.GONE);
        }
    }
}
