package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.os.SystemClock;
import android.text.TextUtils;

import com.limelight.computers.ComputerManagerService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.utils.VibeDialogs;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import java.util.concurrent.atomic.AtomicReference;
import java.util.function.Consumer;

/** One-shot handoff from the player to the device list. PcView is exported,
 * so intent extras cannot request a pairing or invalidate a saved device. */
final class PairingRecovery {
    private static final AtomicReference<PairingRecovery> pending = new AtomicReference<>();
    private final String uuid;
    private final String name;
    private final String host;
    private final int port;
    private final boolean viaMesh;
    private final long createdAt = SystemClock.elapsedRealtime();

    PairingRecovery(String uuid, String name, String host, int port, boolean viaMesh) {
        this.uuid = uuid;
        this.name = name;
        this.host = host;
        this.port = port;
        this.viaMesh = viaMesh;
    }

    static boolean returnToDevices(Game game) {
        if (!VibeEd25519IdentityManager.requiresPairing(game, game.pcUuid)) return false;
        pending.set(new PairingRecovery(game.pcUuid, game.pcName, game.host, game.port,
                !TextUtils.isEmpty(game.getIntent().getStringExtra(Game.EXTRA_MESH_ENDPOINT))));
        game.startActivity(new Intent(game, PcView.class)
                .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP));
        return true;
    }

    static void enforce(Context context, ComputerDetails device) {
        if (device != null && VibeEd25519IdentityManager.requiresPairing(context, device.uuid)) {
            device.pairState = PairState.NOT_PAIRED;
            device.runningGameId = 0;
            device.rawAppList = null;
        }
    }

    static void present(PcView activity, ComputerManagerService.ComputerManagerBinder binder,
                        Consumer<ComputerDetails> refresh, Consumer<ComputerDetails> pin,
                        Consumer<ComputerDetails> scan) {
        if (binder == null || activity.isFinishing() || activity.isDestroyed()) return;
        PairingRecovery request = pending.getAndSet(null);
        if (request == null || SystemClock.elapsedRealtime() - request.createdAt > 60_000L
                || !VibeEd25519IdentityManager.requiresPairing(activity, request.uuid)) return;
        ComputerDetails device = binder.getComputer(request.uuid);
        if (device == null) {
            device = new ComputerDetails();
            device.uuid = request.uuid;
            device.name = request.name;
        }
        enforce(activity, device);
        if (device.activeAddress == null && !TextUtils.isEmpty(request.host) && request.port > 0) {
            device.activeAddress = new ComputerDetails.AddressTuple(request.host, request.port);
            if (request.viaMesh) device.easyTierAddress = device.activeAddress;
        }
        if (device.activeAddress != null && device.state == ComputerDetails.State.UNKNOWN) {
            device.state = ComputerDetails.State.ONLINE;
        }
        if (TextUtils.isEmpty(device.name)) device.name = request.host;
        refresh.accept(device);
        show(activity, device, pin, scan);
    }

    static void show(Activity owner, ComputerDetails device, Consumer<ComputerDetails> pin,
                     Consumer<ComputerDetails> scan) {
        String name = TextUtils.isEmpty(device.name) ? owner.getString(R.string.app_label) : device.name;
        var dialog = VibeDialogs.builder(owner).setTitle(R.string.vv_pair_again)
                .setMessage(owner.getString(R.string.vv_pair_again_explain, name))
                .setNegativeButton(R.string.cancel, null);
        if (device.state != ComputerDetails.State.OFFLINE && device.activeAddress != null
                && VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(device)) {
            dialog.setPositiveButton(R.string.vibe_pc_btn_pair, (d, w) -> pin.accept(device));
            dialog.setNeutralButton(R.string.vv_pair_scan_or_key, (d, w) -> scan.accept(device));
        } else {
            dialog.setPositiveButton(R.string.vv_pair_scan_or_key, (d, w) -> scan.accept(device));
        }
        dialog.show();
    }
}
