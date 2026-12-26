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
        switch (response) {
            case "!busy": throw new EnrollmentFailure(R.string.vv_pair_busy);
            case "!expired": throw new EnrollmentFailure(R.string.vv_pair_expired);
            case "!unreachable": throw new EnrollmentFailure(R.string.vv_pair_unreachable);
            case "!identity": throw new EnrollmentFailure(R.string.vv_pair_identity);
            case "!denied": throw new EnrollmentFailure(R.string.vv_pair_denied);
            default: throw new EnrollmentFailure(R.string.vv_pair_failed);
        }
    }

    public static int messageFor(Exception error) {
        if (error instanceof EnrollmentFailure) return ((EnrollmentFailure) error).message;
        if (error instanceof IllegalArgumentException) return R.string.vv_pair_invalid;
        return R.string.vv_pair_failed;
    }
}
