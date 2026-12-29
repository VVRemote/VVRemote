package com.limelight.vibe;

import static org.junit.Assert.*;

import android.app.Activity;
import android.content.DialogInterface;
import android.content.Intent;
import android.graphics.Bitmap;
import android.net.Uri;
import android.os.Looper;

import androidx.appcompat.app.AlertDialog;
import androidx.core.content.IntentCompat;

import com.limelight.R;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.io.File;
import java.io.FileOutputStream;
import java.nio.file.Files;
import java.util.concurrent.CancellationException;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class EnrollmentRecoveryTest {
    private static final String KEY = "c4".repeat(32);

    @Test public void knownQuicPortsRoundTripWithoutApplyingTheDeltaTwice() {
        for (int quic : new int[]{1024, 45000, 47989, 47998, 47999, 48000, 48009, 51000, 65534}) {
            int base = StreamPortProfile.baseHttpPortForVspQuic(quic);
            assertEquals(quic, StreamPortProfile.deriveVspQuicUdpPort(base));
            assertEquals("192.0.2.20:" + quic, VibeNetworkPolicy.resolveVspQuicEndpoint("192.0.2.20", base, null));
        }
        assertEquals(47989, StreamPortProfile.baseHttpPortForVspQuic(47999));
        assertThrows(IllegalArgumentException.class, () -> StreamPortProfile.baseHttpPortForVspQuic(0));
        assertThrows(IllegalArgumentException.class, () -> StreamPortProfile.baseHttpPortForVspQuic(65536));
    }

    @Test public void pinFailuresUseNativeStatusInsteadOfTimingOrPeerText() {
        String[] statuses = {null, "!busy", "!expired", "!identity", "!unreachable", "!denied", "!failed", "other"};
        int[] messages = {R.string.vv_pair_local_error, R.string.vv_pin_busy, R.string.vv_pin_expired,
                R.string.vv_pin_identity, R.string.vv_pair_unreachable, R.string.vv_pin_denied,
                R.string.vv_pin_failed, R.string.vv_pin_failed};
        for (int i = 0; i < statuses.length; ++i) {
            assertEquals(messages[i], EnrollmentFailure.pinMessageFor(EnrollmentFailure.fromNativeError(statuses[i])));
        }
        assertEquals(R.string.vv_pin_identity, EnrollmentFailure.pinMessageFor(new SecurityException()));
        assertEquals(R.string.vv_pin_failed, EnrollmentFailure.pinMessageFor(new IllegalStateException("other")));
    }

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

    @Test public void galleryCanBeCancelledThenReopenedToScanAnImage() throws Exception {
        try (var owner = Robolectric.buildActivity(VibeQrScannerActivity.class).setup()) {
            var scanner = owner.get();
            var activity = Shadows.shadowOf(scanner);
            var pick = scanner.findViewById(R.id.vibeQrPickImageBtn);
            pick.performClick();
            Intent chooser = activity.getNextStartedActivityForResult().intent;
            assertEquals(Intent.ACTION_CHOOSER, chooser.getAction());
            Intent request = IntentCompat.getParcelableExtra(chooser, Intent.EXTRA_INTENT, Intent.class);
            assertNotNull(request);
            assertEquals(Intent.ACTION_GET_CONTENT, request.getAction());
            assertEquals("image/*", request.getType());
            assertTrue(request.hasCategory(Intent.CATEGORY_OPENABLE));
            activity.receiveResult(chooser, Activity.RESULT_CANCELED, null);
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            assertFalse(scanner.isFinishing());

            // Invalid enrollment fields exercise the real decoder without contacting a host.
            File image = File.createTempFile("gallery-", ".png", scanner.getCacheDir());
            try {
                Bitmap qr = VibeQrDecoder.encodeQrBitmap("vsp://pair?host=missing-fields", 320);
                try (FileOutputStream out = new FileOutputStream(image)) {
                    assertTrue(qr.compress(Bitmap.CompressFormat.PNG, 100, out));
                }
                pick.performClick();
                Intent second = activity.getNextStartedActivityForResult().intent;
                activity.receiveResult(second, Activity.RESULT_OK, new Intent().setData(Uri.fromFile(image)));
                waitForFailure().getButton(DialogInterface.BUTTON_NEGATIVE).performClick();
                Shadows.shadowOf(Looper.getMainLooper()).idle();
                assertTrue(scanner.isFinishing());
            } finally {
                Files.deleteIfExists(image.toPath());
            }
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
