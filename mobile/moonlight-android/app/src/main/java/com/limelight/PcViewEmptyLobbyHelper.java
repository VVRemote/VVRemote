package com.limelight;

import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.widget.RelativeLayout;

import com.limelight.computers.ComputerManagerService;
import com.limelight.easytier.EasyTierSettingsActivity;
import com.limelight.utils.VibeMotionHelper;
import com.limelight.vibe.VibeQrScannerActivity;

import java.util.function.BooleanSupplier;
import java.util.function.IntSupplier;
import java.util.function.Supplier;

/**
 * Manages the two-state empty lobby UI in {@link PcView}: initial discovery spinner
 * and the bounded 8-second timeout state with actionable onboarding shortcuts.
 */
final class PcViewEmptyLobbyHelper {
    static final long DISCOVERY_TIMEOUT_MS = 8_000L;

    private final PcView activity;
    private final IntSupplier hostCountSupplier;
    private final BooleanSupplier foregroundSupplier;
    private final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier;
    private final Runnable restartDiscoveryCallback;
    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable timeoutRunnable = this::onDiscoveryTimeout;

    private RelativeLayout noPcFoundLayout;
    private View searchingGroup;
    private View timedOutGroup;
    private boolean timedOut = false;
    private boolean timerArmed = false;

    PcViewEmptyLobbyHelper(
            PcView activity,
            IntSupplier hostCountSupplier,
            BooleanSupplier foregroundSupplier,
            Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier,
            Runnable restartDiscoveryCallback
    ) {
        this.activity = activity;
        this.hostCountSupplier = hostCountSupplier;
        this.foregroundSupplier = foregroundSupplier;
        this.binderSupplier = binderSupplier;
        this.restartDiscoveryCallback = restartDiscoveryCallback;
    }

    void bindViews() {
        noPcFoundLayout = activity.findViewById(R.id.no_pc_found_layout);
        searchingGroup = activity.findViewById(R.id.emptyLobbySearchingGroup);
        timedOutGroup = activity.findViewById(R.id.emptyLobbyTimedOutGroup);

        View addBtn = activity.findViewById(R.id.emptyLobbyAddComputerBtn);
        if (addBtn != null) {
            addBtn.setOnClickListener(v -> VibePcViewUiHelper.showAddHostModal(activity, binderSupplier));
        }
        View scanQrBtn = activity.findViewById(R.id.emptyLobbyScanQrBtn);
        if (scanQrBtn != null) {
            scanQrBtn.setOnClickListener(v ->
                    activity.startActivity(new Intent(activity, VibeQrScannerActivity.class)));
        }
        View meshBtn = activity.findViewById(R.id.emptyLobbyMeshSetupBtn);
        if (meshBtn != null) {
            meshBtn.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(activity, v, EasyTierSettingsActivity.class));
        }
        View searchAgainBtn = activity.findViewById(R.id.emptyLobbySearchAgainBtn);
        if (searchAgainBtn != null) {
            searchAgainBtn.setOnClickListener(v -> restartDiscovery());
        }
        syncState();
    }

    RelativeLayout getNoPcFoundLayout() {
        return noPcFoundLayout;
    }

    void cancelTimer() {
        handler.removeCallbacks(timeoutRunnable);
        timerArmed = false;
    }

    private void armTimerIfNeeded() {
        if (!foregroundSupplier.getAsBoolean() || activity.isFinishing() || activity.isDestroyed() || timedOut) {
            return;
        }
        if (hostCountSupplier.getAsInt() > 0) {
            return;
        }
        if (!timerArmed) {
            timerArmed = true;
            handler.postDelayed(timeoutRunnable, DISCOVERY_TIMEOUT_MS);
        }
    }

    private void renderState() {
        if (noPcFoundLayout == null) {
            return;
        }
        if (searchingGroup != null) {
            searchingGroup.setVisibility(timedOut ? View.GONE : View.VISIBLE);
        }
        if (timedOutGroup != null) {
            timedOutGroup.setVisibility(timedOut ? View.VISIBLE : View.GONE);
        }
    }

    private void onDiscoveryTimeout() {
        timerArmed = false;
        if (foregroundSupplier.getAsBoolean() && !activity.isFinishing() && !activity.isDestroyed()
                && hostCountSupplier.getAsInt() == 0) {
            timedOut = true;
            renderState();
        }
    }

    void syncState() {
        if (hostCountSupplier.getAsInt() > 0) {
            onHostListNonEmpty();
            return;
        }
        if (noPcFoundLayout != null) {
            noPcFoundLayout.setVisibility(View.VISIBLE);
        }
        renderState();
        armTimerIfNeeded();
    }

    void onHostListNonEmpty() {
        timedOut = false;
        cancelTimer();
        if (noPcFoundLayout != null) {
            noPcFoundLayout.setVisibility(View.INVISIBLE);
        }
    }

    void onHostListBecameEmpty() {
        timedOut = false;
        cancelTimer();
        if (noPcFoundLayout != null) {
            noPcFoundLayout.setVisibility(View.VISIBLE);
        }
        renderState();
        armTimerIfNeeded();
    }

    void restartDiscovery() {
        timedOut = false;
        cancelTimer();
        if (noPcFoundLayout != null) {
            noPcFoundLayout.setVisibility(View.VISIBLE);
        }
        renderState();
        armTimerIfNeeded();
        if (restartDiscoveryCallback != null) {
            restartDiscoveryCallback.run();
        }
    }
}
