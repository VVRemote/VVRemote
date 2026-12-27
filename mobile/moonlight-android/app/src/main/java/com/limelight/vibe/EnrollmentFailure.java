package com.limelight.vibe;

import androidx.annotation.StringRes;

import com.limelight.R;

/** Native enrollment returns a verified fingerprint or one fixed status.
 * Never display peer-supplied text, host addresses or invitation tokens. */
public final class EnrollmentFailure extends IllegalStateException {
    @StringRes final int message;

    EnrollmentFailure(@StringRes int message) {
        super("Pairing failed");
        this.message = message;
    }

    static void requireVerified(String response, String expected) {
        if (response == null) throw new EnrollmentFailure(R.string.vv_pair_local_error);
        if (VibeEd25519IdentityManager.isValidHex64(response)) {
            if (response.equalsIgnoreCase(expected)) return;
            throw new EnrollmentFailure(R.string.vv_pair_identity);
        }
        throw fromNativeError(response);
    }

    static EnrollmentFailure fromNativeError(String response) {
        if (response == null) return new EnrollmentFailure(R.string.vv_pair_local_error);
        switch (response) {
            case "!busy": return new EnrollmentFailure(R.string.vv_pair_busy);
            case "!expired": return new EnrollmentFailure(R.string.vv_pair_expired);
            case "!unreachable": return new EnrollmentFailure(R.string.vv_pair_unreachable);
            case "!identity": return new EnrollmentFailure(R.string.vv_pair_identity);
            case "!denied": return new EnrollmentFailure(R.string.vv_pair_denied);
            default: return new EnrollmentFailure(R.string.vv_pair_failed);
        }
    }

    @StringRes
    public static int pinMessageFor(Exception error) {
        int id = messageFor(error);
        if (id == R.string.vv_pair_unreachable || id == R.string.vv_pair_local_error) return id;
        if (id == R.string.vv_pair_busy) return R.string.vv_pin_busy;
        if (id == R.string.vv_pair_expired) return R.string.vv_pin_expired;
        if (id == R.string.vv_pair_identity || error instanceof SecurityException) return R.string.vv_pin_identity;
        if (id == R.string.vv_pair_denied) return R.string.vv_pin_denied;
        return R.string.vv_pin_failed;
    }

    public static int messageFor(Exception error) {
        if (error instanceof EnrollmentFailure) return ((EnrollmentFailure) error).message;
        if (error instanceof IllegalArgumentException) return R.string.vv_pair_invalid;
        return R.string.vv_pair_failed;
    }
}
