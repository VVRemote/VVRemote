package com.limelight.vibe;

import static org.junit.Assert.*;

import android.content.DialogInterface;
import android.os.Looper;

import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.util.concurrent.CancellationException;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class EnrollmentRecoveryTest {
    private static final String KEY = "c4".repeat(32);

    @Test public void cancelledWaitCannotSaveLateSuccessOrAffectASeparateAttempt() {
        var app = RuntimeEnvironment.getApplication();
        String host = "192.0.2.121:47999";
        var prior = new VibeEd25519IdentityManager(app);
        prior.cancelPendingPin();
        assertEquals(0, prior.getActiveNativeIdentityHandle());
        assertThrows(CancellationException.class, () -> prior.acceptManualPin(host, KEY, 0));
        var current = new VibeEd25519IdentityManager(app);
        assertNull(current.getPinnedHost(host));
        current.acceptManualPin(host, KEY, 0);
        assertEquals(KEY, current.getPinnedHost(host).serverPubKeyHex);
        current.removePinnedHost(host);
    }

    @Test public void onlyTheExpectedFingerprintSucceedsAndErrorsUseResourceIds() {
        EnrollmentFailure.requireVerified(KEY.toUpperCase(java.util.Locale.ROOT), KEY);
        String[] statuses = {null, "!busy", "!expired", "!identity", "!unreachable", "!denied", "!failed", "71".repeat(32)};
        int[] messages = {R.string.vv_pair_local_error, R.string.vv_pair_busy,
                R.string.vv_pair_expired, R.string.vv_pair_identity, R.string.vv_pair_unreachable,
                R.string.vv_pair_denied, R.string.vv_pair_failed, R.string.vv_pair_identity};
        for (int i = 0; i < statuses.length; ++i) {
            String status = statuses[i];
            EnrollmentFailure failure = assertThrows(EnrollmentFailure.class,
                    () -> EnrollmentFailure.requireVerified(status, KEY));
            assertEquals(messages[i], EnrollmentFailure.messageFor(failure));
        }
    }

    @Test public void continuousScansCannotResubmitAfterFailureUntilExplicitRetry() throws Exception {
        try (var owner = Robolectric.buildActivity(VibeQrScannerActivity.class).setup()) {
            var scanner = owner.get();
            var ui = Shadows.shadowOf(Looper.getMainLooper());
            String bad = "vsp://pair?host=missing-fields";
            scanner.handleRecognizedEnrollmentKey(bad);
            AlertDialog first = waitForFailure();
            for (int i = 0; i < 200; ++i) scanner.handleRecognizedEnrollmentKey(bad);
            ui.idle();
            assertSame(first, ShadowDialog.getLatestDialog());
            assertTrue(first.isShowing());
            first.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            ui.idle();
            scanner.handleRecognizedEnrollmentKey(bad);
            AlertDialog second = waitForFailure();
            assertNotSame(first, second);
            second.getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
            ui.idle();
            assertTrue(scanner.isFinishing());
        }
    }

    private AlertDialog waitForFailure() throws Exception {
        var ui = Shadows.shadowOf(Looper.getMainLooper());
        long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(3);
        do {
            ui.idle();
            var dialog = ShadowDialog.getLatestDialog();
            if (dialog instanceof AlertDialog && dialog.isShowing()) {
                var alert = (AlertDialog) dialog;
                var retry = alert.getButton(DialogInterface.BUTTON_POSITIVE);
                if (retry != null && retry.getText().toString().equals(
                        alert.getContext().getString(R.string.vv_pair_scan_again))) return alert;
            }
            Thread.sleep(5);
        } while (System.nanoTime() < end);
        throw new AssertionError("Missing retry prompt");
    }
}
