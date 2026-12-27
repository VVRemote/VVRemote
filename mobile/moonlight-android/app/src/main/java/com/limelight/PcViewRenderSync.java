package com.limelight;

import android.content.Context;
import android.view.View;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import java.util.HashSet;
import java.util.List;
import java.util.Objects;
import java.util.Set;

/**
 * Keeps {@link PcView}'s adapter synchronized with {@link com.limelight.computers.ComputerManagerService}
 * across pause/resume cycles (including deleted/deduplicated hosts and SharedPreferences-backed
 * pairing suspension or per-device profile overrides).
 */
final class PcViewRenderSync {
    private PcViewRenderSync() {}

    static int computeExternalFlags(@Nullable Context context, @NonNull ComputerDetails details) {
        int flags = 0;
        if (VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(details)) {
            flags |= 1;
        }
        if (context != null && details.uuid != null) {
            if (VibeEd25519IdentityManager.requiresPairing(context, details.uuid)) {
                flags |= 2;
            }
            if (DeviceStreamSettings.storage(context, details.uuid) != null) {
                flags |= 4;
            }
        }
        return flags;
    }

    static int computeAddressHash(@NonNull ComputerDetails details) {
        return Objects.hash(
                details.activeAddress,
                details.easyTierAddress,
                details.localAddress,
                details.remoteAddress,
                details.manualAddress,
                details.ipv6Address
        );
    }

    static void reconcileSnapshot(
            @NonNull PcView activity,
            @NonNull PcGridAdapter adapter,
            @Nullable View noPcFoundLayout,
            @NonNull List<ComputerDetails> authoritative
    ) {
        Set<String> liveUuids = new HashSet<>(authoritative.size());
        for (ComputerDetails d : authoritative) {
            if (d != null && d.uuid != null) {
                liveUuids.add(d.uuid);
            }
        }
        boolean removedAny = false;
        for (int i = adapter.getCount() - 1; i >= 0; i--) {
            PcView.ComputerObject obj = (PcView.ComputerObject) adapter.getItem(i);
            if (obj != null && obj.details != null
                    && (obj.details.uuid == null || !liveUuids.contains(obj.details.uuid))) {
                adapter.removeComputer(obj);
                removedAny = true;
            }
        }
        if (removedAny) {
            if (adapter.getCount() == 0) {
                activity.onHostListBecameEmpty();
            } else if (noPcFoundLayout != null) {
                activity.onHostListNonEmpty();
            }
            adapter.notifyDataSetChanged();
            VibePcViewUiHelper.updateOnlineCounter(activity, adapter);
        } else if (adapter.getCount() == 0) {
            activity.syncEmptyLobbyState();
        } else {
            activity.onHostListNonEmpty();
        }
    }

    static void updateComputer(
            @NonNull PcView activity,
            @NonNull PcGridAdapter adapter,
            @Nullable View noPcFoundLayout,
            @Nullable ComputerDetails details
    ) {
        if (details == null || details.uuid == null) {
            return;
        }
        PairingRecovery.enforce(activity, details);
        PcView.ComputerObject existingEntry = null;
        for (int i = adapter.getCount() - 1; i >= 0; i--) {
            PcView.ComputerObject computer = (PcView.ComputerObject) adapter.getItem(i);
            boolean sameRefOrUuid = (computer.details == details)
                    || details.uuid.equals(computer.details.uuid);
            boolean sameIp = !sameRefOrUuid
                    && VibeHostDiscoveryBridge.matchesDiscoveredComputer(computer.details, details);
            if (sameRefOrUuid || sameIp) {
                boolean legacyGhost = !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(details)
                        || !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer.details);
                if (sameIp && legacyGhost && VibeHostDiscoveryBridge.isComputerPaired(activity, computer.details)
                        && !VibeHostDiscoveryBridge.isComputerPaired(activity, details)) {
                    return;
                }
                if (existingEntry == null) {
                    existingEntry = computer;
                } else {
                    adapter.removeComputer(computer);
                }
            }
        }

        if (existingEntry != null) {
            int nextFlags = computeExternalFlags(activity, details);
            int nextAddrHash = computeAddressHash(details);
            boolean nameChanged = !Objects.equals(existingEntry.renderedName, details.name);
            boolean visualChanged = existingEntry.hasRenderDiff(details, nextFlags, nextAddrHash)
                    || !Objects.equals(existingEntry.details.uuid, details.uuid);
            existingEntry.details = details;
            existingEntry.captureRenderSnapshot(details, nextFlags, nextAddrHash);
            if (nameChanged) {
                adapter.sortList();
            }
            if (visualChanged) {
                adapter.notifyDataSetChanged();
                VibePcViewUiHelper.updateOnlineCounter(activity, adapter);
            }
        } else {
            PcView.ComputerObject added = new PcView.ComputerObject(details);
            added.captureRenderSnapshot(
                    details,
                    computeExternalFlags(activity, details),
                    computeAddressHash(details)
            );
            adapter.addComputer(added);
            activity.onHostListNonEmpty();
            adapter.notifyDataSetChanged();
            VibePcViewUiHelper.updateOnlineCounter(activity, adapter);
        }
    }
}
