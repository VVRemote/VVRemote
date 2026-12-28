package com.limelight;

import android.content.Context;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.annotation.StringRes;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.vibe.VibeProtocolConstants;

import java.util.Locale;

/**
 * Formats stream stage failures and connection terminations into plain-language
 * user copy while isolating raw stage names, error codes, and port flags in a
 * separate technical diagnostics payload.
 */
public final class StreamErrorFormatter {

    public static final class FormattedError {
        @NonNull public final String title;
        @NonNull public final String summary;
        @NonNull public final String diagnostics;
        public final boolean recoverable;

        public FormattedError(
                @NonNull String title,
                @NonNull String summary,
                @NonNull String diagnostics,
                boolean recoverable
        ) {
            this.title = title;
            this.summary = summary;
            this.diagnostics = diagnostics;
            this.recoverable = recoverable;
        }
    }

    private StreamErrorFormatter() {}

    @NonNull
    public static FormattedError formatStageFailure(
            @NonNull Context context,
            @Nullable String stage,
            int portFlags,
            int errorCode,
            int portTestResult
    ) {
        String portFlagsText = resolvePortFlagsText(portFlags);
        return formatStageFailure(context, stage, portFlags, errorCode, portTestResult, portFlagsText);
    }

    @NonNull
    static FormattedError formatStageFailure(
            @NonNull Context context,
            @Nullable String stage,
            int portFlags,
            int errorCode,
            int portTestResult,
            @Nullable String portFlagsText
    ) {
        String title = context.getString(R.string.conn_error_title);
        int terminal = terminalReason(errorCode);
        String summary;
        if (terminal != 0) {
            summary = context.getString(terminal);
        } else if (errorCode == -408) {
            summary = context.getString(R.string.stream_recovery_stage_timeout_summary);
        } else if (isPortBlocked(portTestResult)) {
            summary = context.getString(R.string.nettest_text_blocked);
        } else if (portFlags != 0) {
            summary = context.getString(R.string.stream_recovery_stage_ports_summary);
        } else if (stage != null && stage.toLowerCase(Locale.ROOT).contains("video")) {
            summary = context.getString(R.string.stream_recovery_stage_video_summary);
        } else {
            summary = context.getString(R.string.stream_recovery_stage_generic_summary);
        }

        String diagnostics = buildDiagnostics(context, stage, errorCode, portFlags, portFlagsText);
        return new FormattedError(title, summary, diagnostics, terminal == 0);
    }

    @NonNull
    public static FormattedError formatConnectionTermination(
            @NonNull Context context,
            int errorCode,
            @StringRes int startupMessage,
            int portFlags,
            int portTestResult
    ) {
        String portFlagsText = resolvePortFlagsText(portFlags);
        return formatConnectionTermination(context, errorCode, startupMessage, portFlags, portTestResult, portFlagsText);
    }

    @NonNull
    static FormattedError formatConnectionTermination(
            @NonNull Context context,
            int errorCode,
            @StringRes int startupMessage,
            int portFlags,
            int portTestResult,
            @Nullable String portFlagsText
    ) {
        int titleRes = startupMessage != 0
                ? R.string.conn_error_title
                : R.string.conn_terminated_title;
        String title = context.getString(titleRes);

        int terminal = terminalReason(errorCode);
        boolean nonRecoverable = terminal != 0 || startupMessage == R.string.vv_no_h264;
        String summary;
        if (terminal != 0) {
            summary = context.getString(terminal);
        } else if (startupMessage != 0) {
            summary = context.getString(startupMessage);
        } else if (errorCode == -408) {
            summary = context.getString(R.string.stream_recovery_stage_timeout_summary);
        } else if (isPortBlocked(portTestResult)) {
            summary = context.getString(R.string.nettest_text_blocked);
        } else {
            switch (errorCode) {
                case MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC:
                    summary = context.getString(R.string.no_video_received_error);
                    break;
                case MoonBridge.ML_ERROR_NO_VIDEO_FRAME:
                    summary = context.getString(R.string.no_frame_received_error);
                    break;
                case MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION:
                case MoonBridge.ML_ERROR_PROTECTED_CONTENT:
                    summary = context.getString(R.string.early_termination_error);
                    break;
                case MoonBridge.ML_ERROR_FRAME_CONVERSION:
                    summary = context.getString(R.string.frame_conversion_error);
                    break;
                default:
                    summary = portFlags != 0
                            ? context.getString(R.string.stream_recovery_stage_ports_summary)
                            : context.getString(R.string.conn_terminated_msg);
                    break;
            }
        }

        String diagnostics = buildDiagnostics(context, null, errorCode, portFlags, portFlagsText);
        return new FormattedError(title, summary, diagnostics, !nonRecoverable);
    }

    @NonNull
    public static FormattedError formatNonRecoverableError(
            @NonNull Context context,
            @StringRes int titleRes,
            @StringRes int summaryRes,
            @Nullable String diagnostics
    ) {
        return new FormattedError(
                context.getString(titleRes),
                context.getString(summaryRes),
                diagnostics != null ? diagnostics : "",
                false
        );
    }

    @NonNull
    public static String formatErrorCode(int errorCode) {
        if (errorCode < -1000 || errorCode > 1000) {
            return "0x" + Integer.toHexString(errorCode);
        }
        return Integer.toString(errorCode);
    }

    // Legacy HTTP failures and VSP failures have different signs and meanings.
    // A generic launch message must never turn an explicit refusal into a retry.
    @StringRes
    private static int terminalReason(int errorCode) {
        if (errorCode == 403 || errorCode == 401 || errorCode == -401)
            return R.string.stream_recovery_stage_permission_summary;
        if (errorCode == VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED)
            return R.string.vsp_security_pin_rejected_abort;
        if (errorCode == VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK)
            return R.string.vsp_self_loopback_rejected_abort;
        if (errorCode == VibeProtocolConstants.ERR_HOST_DISCONNECTED)
            return R.string.vibe_host_ended_session;
        if (errorCode == VibeProtocolConstants.ERR_APP_UNAVAILABLE)
            return R.string.vibe_app_unavailable;
        if (errorCode == VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE)
            return R.string.vibe_display_unavailable;
        if (errorCode == VibeProtocolConstants.ERR_PRIVACY_UNAVAILABLE)
            return R.string.vibe_privacy_unavailable;
        return 0;
    }

    private static boolean isPortBlocked(int portTestResult) {
        return portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0;
    }

    @Nullable
    private static String resolvePortFlagsText(int portFlags) {
        if (portFlags == 0) {
            return null;
        }
        try {
            return MoonBridge.stringifyPortFlags(portFlags, "\n");
        } catch (UnsatisfiedLinkError ignored) {
            return "0x" + Integer.toHexString(portFlags);
        }
    }

    @NonNull
    private static String buildDiagnostics(
            @NonNull Context context,
            @Nullable String stage,
            int errorCode,
            int portFlags,
            @Nullable String portFlagsText
    ) {
        StringBuilder sb = new StringBuilder();
        if (stage != null && !stage.trim().isEmpty()) {
            sb.append(context.getString(R.string.stream_recovery_diag_stage_format, stage.trim()));
        }
        if (sb.length() > 0) {
            sb.append('\n');
        }
        sb.append(context.getString(R.string.stream_recovery_diag_error_code_format, formatErrorCode(errorCode)));
        if (portFlags != 0) {
            String ports = (portFlagsText != null && !portFlagsText.trim().isEmpty())
                    ? portFlagsText.trim()
                    : ("0x" + Integer.toHexString(portFlags));
            sb.append('\n')
                    .append(context.getString(R.string.stream_recovery_diag_ports_format, ports));
        }
        return sb.toString();
    }
}
