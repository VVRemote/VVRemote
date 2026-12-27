package com.limelight;

import android.app.Activity;
import android.content.Intent;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;

import com.limelight.binding.PlatformBinding;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.nvstream.wol.WakeOnLanSender;
import com.limelight.utils.ServerHelper;
import com.limelight.vibe.EnrollmentFailure;
import com.limelight.vibe.LanPairTarget;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeManualPinPairingGuard;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQrScannerActivity;

import org.xmlpull.v1.XmlPullParserException;

import java.io.FileNotFoundException;
import java.io.IOException;
import java.net.UnknownHostException;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.Supplier;

/**
 * Unified VSP/1 pairing (6-digit LAN-only PIN + QR/key scanner), unpairing, and Wake-on-LAN
 * actions for {@link PcView}.
 */
public final class PcViewPairingAndActionsHelper {

    public static boolean hasActivePinPairing() {
        return ACTIVE_PIN_SESSION.get() != null;
    }

    interface PairingHostCallbacks {
        void stopUpdatesForPairing();
        void resumeUpdatesAfterFailure();
        void openAppListAfterPair(@NonNull ComputerDetails computer);
    }

    private static final class ActivePinWaitSession {
        final String endpoint;
        final String groupedPin;

        final VibeEd25519IdentityManager identity;
        final PairingHostCallbacks callbacks;
        volatile boolean cancelled;
        AlertDialog dialog;

        ActivePinWaitSession(Activity owner, String endpoint, String groupedPin, PairingHostCallbacks callbacks) {
            this.endpoint = endpoint;
            this.groupedPin = groupedPin;
            this.identity = new VibeEd25519IdentityManager(owner);
            this.callbacks = callbacks;
        }

        void cancel() {
            if (!ACTIVE_PIN_SESSION.compareAndSet(this, null)) return;
            cancelled = true;
            identity.cancelPendingPin();
            callbacks.resumeUpdatesAfterFailure();
        }
    }

    static void onOwnerDestroyed(Activity owner) {
        ActivePinWaitSession pending = ACTIVE_PIN_SESSION.get();
        if (pending != null && pending.dialog != null && pending.dialog.getOwnerActivity() == owner) {
            pending.cancel();
            dismissPinDialog(pending);
        }
    }

    private static final AtomicReference<ActivePinWaitSession> ACTIVE_PIN_SESSION =
            new AtomicReference<>(null);

    private PcViewPairingAndActionsHelper() {
    }

    static void doPair(
            @NonNull final Activity activity,
            @NonNull final ComputerDetails computer,
            @Nullable final String ignoredOtp,
            @Nullable final String ignoredPassphrase,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier,
            @NonNull final PairingHostCallbacks callbacks
    ) {
        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(activity, activity.getResources().getString(R.string.pair_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        if (!VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(computer)) {
            Toast.makeText(activity, R.string.vibe_pair_lan_only_err, Toast.LENGTH_LONG).show();
            return;
        }
        final ComputerManagerService.ComputerManagerBinder pairBinder = binderSupplier.get();
        if (pairBinder == null) {
            Toast.makeText(activity, activity.getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        ComputerDetails.AddressTuple tuple = computer.activeAddress;
        String vspEndpoint = VibeNetworkPolicy.resolveVspQuicEndpoint(tuple.address, tuple.port, null);

        ActivePinWaitSession inflight = ACTIVE_PIN_SESSION.get();
        if (inflight != null) {
            if (inflight.endpoint.equalsIgnoreCase(vspEndpoint)) {
                showSixDigitPinWaitDialog(activity, inflight);
            } else {
                Toast.makeText(activity, R.string.pair_already_in_progress, Toast.LENGTH_SHORT).show();
            }
            return;
        }

        doVspSixDigitLanPinPair(activity, computer, vspEndpoint, tuple.address, pairBinder, binderSupplier, callbacks);
    }

    private static void showSixDigitPinWaitDialog(@NonNull final Activity activity, ActivePinWaitSession session) {
        activity.runOnUiThread(() -> {
            if (ACTIVE_PIN_SESSION.get() != session) return;
            if (activity.isFinishing() || activity.isDestroyed()) {
                session.cancel();
                return;
            }
            dismissPinDialog(session);
            AlertDialog dlg = new AlertDialog.Builder(activity, R.style.VibeAlertDialogTheme)
                    .setTitle(R.string.pair_pairing_title)
                    .setMessage(activity.getString(R.string.vibe_pair_pin6_dialog_msg, session.groupedPin))
                    .setCancelable(true)
                    .setOnCancelListener(d -> session.cancel())
                    .setPositiveButton(R.string.cancel, (d, w) -> session.cancel())
                    .create();
            dlg.setOwnerActivity(activity);
            session.dialog = dlg;
            dlg.show();
        });
    }

    private static void dismissPinDialog(ActivePinWaitSession session) {
        AlertDialog dlg = session.dialog;
        session.dialog = null;
        if (dlg != null) {
            try {
                if (dlg.isShowing()) {
                    dlg.dismiss();
                }
            } catch (Throwable ignored) {
            }
        }
    }

    private static void doVspSixDigitLanPinPair(
            @NonNull final Activity activity,
            @NonNull final ComputerDetails computer,
            @NonNull final String vspEndpoint,
            @NonNull final String hostAddr,
            @NonNull final ComputerManagerService.ComputerManagerBinder pairBinder,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier,
            @NonNull final PairingHostCallbacks callbacks
    ) {
        final String pin6 = VibeHostDiscoveryBridge.generateSixDigitPin();
        final String groupedPin = VibeHostDiscoveryBridge.formatGroupedSixDigitPin(pin6);
        final ActivePinWaitSession session = new ActivePinWaitSession(activity, vspEndpoint, groupedPin, callbacks);
        if (!ACTIVE_PIN_SESSION.compareAndSet(null, session)) {
            Toast.makeText(activity, R.string.pair_already_in_progress, Toast.LENGTH_SHORT).show();
            return;
        }

        callbacks.stopUpdatesForPairing();
        showSixDigitPinWaitDialog(activity, session);

        final String selectedUuid = computer.uuid;
        new Thread(() -> {
            String errMsg = null;
            boolean success = false;
            final long started = android.os.SystemClock.elapsedRealtime();
            try {
                VibeEd25519IdentityManager idMgr = session.identity;
                LanPairTarget target = LanPairTarget.resolve(activity, vspEndpoint, selectedUuid);
                if (session.cancelled) return;
                LimeLog.info("Pairing LAN start beacon=" + target.announced
                        + " network=" + (target.network == 0 ? "system" : "selected")
                        + " portChanged=" + !target.endpoint.equalsIgnoreCase(vspEndpoint));
                VibeManualPinPairingGuard.ShortPinCredential cred =
                        VibeManualPinPairingGuard.ShortPinCredential.fromCharArray(("wait:" + pin6).toCharArray());
                String verifiedFp = idMgr.pairWithManualPinOnce(
                        target.endpoint, target.expected, cred, VibeProtocolConstants.PERM_ALL_DEFAULT, target.network);

                if (session.cancelled) return;
                String canonicalUuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(verifiedFp);
                if (computer.uuid != null && !computer.uuid.equalsIgnoreCase(canonicalUuid)) {
                    idMgr.removePinnedHost(computer.uuid);
                }
                computer.uuid = canonicalUuid;
                target.rememberVerifiedPort(computer, hostAddr);
                computer.httpsPort = 0;
                computer.pairState = PairState.PAIRED;
                VibeHostDiscoveryBridge.applyVspVirtualDisplayCapabilities(computer, null);
                idMgr.pinHostPublicKey(canonicalUuid, verifiedFp, VibeProtocolConstants.PERM_ALL_DEFAULT);
                idMgr.pinHostPublicKey(hostAddr, verifiedFp, VibeProtocolConstants.PERM_ALL_DEFAULT);
                VibeHostDiscoveryBridge.rememberKnownHostPubKey(hostAddr, canonicalUuid, verifiedFp);

                ComputerManagerService.ComputerManagerBinder cur = binderSupplier.get();
                (cur != null ? cur : pairBinder).upsertPairedVspComputer(computer);
                success = true;
            } catch (Exception e) {
                errMsg = activity.getString(EnrollmentFailure.pinMessageFor(e));
                if (!session.cancelled) EnrollmentFailure.logResult("LAN", e, started);
            } finally {
                if (success) EnrollmentFailure.logResult("LAN", null, started);
                session.identity.releaseNativeHandle();
                ACTIVE_PIN_SESSION.compareAndSet(session, null);
                activity.runOnUiThread(() -> dismissPinDialog(session));
            }
            final String toastMsg = success
                    ? activity.getString(R.string.vibe_pair_success)
                    : errMsg;
            final boolean pairedOk = success;
            activity.runOnUiThread(() -> {
                if (session.cancelled || activity.isFinishing() || activity.isDestroyed()) return;
                if (toastMsg != null) {
                    Toast.makeText(activity, toastMsg, pairedOk ? Toast.LENGTH_SHORT : Toast.LENGTH_LONG).show();
                }
                if (pairedOk) {
                    callbacks.openAppListAfterPair(computer);
                } else {
                    callbacks.resumeUpdatesAfterFailure();
                }
            });
        }, "Vsp-LanPin6Pair").start();
    }

    static void showOtpPairDialog(
            @NonNull final Activity activity,
            @NonNull final ComputerDetails ignoredComputer,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> ignoredBinderSupplier,
            @NonNull final PairingHostCallbacks ignoredCallbacks
    ) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        activity.startActivity(new Intent(activity, VibeQrScannerActivity.class));
    }

    static void doWakeOnLan(@NonNull final Activity activity, @NonNull final ComputerDetails computer) {
        if (computer.state == ComputerDetails.State.ONLINE) {
            Toast.makeText(activity, activity.getResources().getString(R.string.wol_pc_online), Toast.LENGTH_SHORT).show();
            return;
        }
        if (computer.macAddress == null) {
            Toast.makeText(activity, activity.getResources().getString(R.string.wol_no_mac), Toast.LENGTH_SHORT).show();
            return;
        }

        new Thread(() -> {
            String message;
            try {
                WakeOnLanSender.sendWolPacket(computer);
                message = activity.getResources().getString(R.string.wol_waking_msg);
            } catch (IOException e) {
                message = activity.getResources().getString(R.string.wol_fail);
            }
            final String toastMessage = message;
            activity.runOnUiThread(() -> Toast.makeText(activity, toastMessage, Toast.LENGTH_LONG).show());
        }).start();
    }

    static void doUnpair(
            @NonNull final Activity activity,
            @NonNull final ComputerDetails computer,
            @Nullable final ComputerManagerService.ComputerManagerBinder unpairBinder
    ) {
        if (unpairBinder == null) {
            Toast.makeText(activity, activity.getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        if (VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)) {
            VibeHostDiscoveryBridge.forgetComputer(activity, computer);
            computer.pairState = PairState.NOT_PAIRED;
            if (computer.uuid != null) {
                com.limelight.profiles.DeviceStreamSettings.forget(activity, computer.uuid);
            }
            unpairBinder.unpairVspComputer(computer);
            Toast.makeText(activity, R.string.unpair_success, Toast.LENGTH_SHORT).show();
            return;
        }

        if (computer.state == ComputerDetails.State.OFFLINE || computer.activeAddress == null) {
            Toast.makeText(activity, activity.getResources().getString(R.string.error_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }

        Toast.makeText(activity, activity.getResources().getString(R.string.unpairing), Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            String message;
            try {
                NvHTTP httpConn = new NvHTTP(
                        ServerHelper.getCurrentAddressFromComputer(computer),
                        computer.httpsPort,
                        unpairBinder.getUniqueId(),
                        computer.serverCert,
                        PlatformBinding.getCryptoProvider(activity));
                if (httpConn.getPairState() == PairState.PAIRED) {
                    httpConn.unpair();
                    boolean removed = httpConn.getPairState() == PairState.NOT_PAIRED;
                    if (removed) {
                        computer.pairState = PairState.NOT_PAIRED;
                        computer.serverCert = null;
                        unpairBinder.removeComputer(computer);
                    }
                    message = removed
                            ? activity.getResources().getString(R.string.unpair_success)
                            : activity.getResources().getString(R.string.unpair_fail);
                } else {
                    message = activity.getResources().getString(R.string.unpair_error);
                }
            } catch (UnknownHostException e) {
                message = activity.getResources().getString(R.string.error_unknown_host);
            } catch (FileNotFoundException e) {
                message = activity.getResources().getString(R.string.error_404);
            } catch (XmlPullParserException | IOException e) {
                message = e.getMessage();
            }

            final String toastMessage = message;
            activity.runOnUiThread(() -> Toast.makeText(activity, toastMessage, Toast.LENGTH_LONG).show());
        }).start();
    }
}
