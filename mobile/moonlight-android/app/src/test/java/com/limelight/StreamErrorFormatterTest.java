package com.limelight;

import android.content.Context;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeProtocolConstants;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = {33}, shadows = ShadowMoonBridge.class)
public class StreamErrorFormatterTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @Test
    public void stageFailureIsolatesRawStageAndErrorCodeInDiagnostics() {
        Context context = ApplicationProvider.getApplicationContext();

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatStageFailure(
                context,
                "RTSP handshake",
                0,
                -5,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.conn_error_title), formatted.title);
        assertEquals(context.getString(R.string.stream_recovery_stage_generic_summary), formatted.summary);
        assertFalse("Summary must not leak raw stage name", formatted.summary.contains("RTSP handshake"));
        assertFalse("Summary must not leak raw error code", formatted.summary.contains("-5"));
        assertTrue("Diagnostics must contain stage", formatted.diagnostics.contains("RTSP handshake"));
        assertTrue("Diagnostics must contain error code", formatted.diagnostics.contains("-5"));
        assertTrue("Generic stage failure should be recoverable", formatted.recoverable);
    }

    @Test
    public void timeoutErrorCodeProducesPlainLanguageTimeoutSummary() {
        Context context = ApplicationProvider.getApplicationContext();

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatStageFailure(
                context,
                "control stream",
                0,
                -408,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.stream_recovery_stage_timeout_summary), formatted.summary);
        assertFalse(formatted.summary.contains("-408"));
        assertTrue(formatted.diagnostics.contains("control stream"));
        assertTrue(formatted.diagnostics.contains("-408"));
        assertTrue(formatted.recoverable);
    }

    @Test
    public void permissionError403DisablesReconnectAndExplainsInPlainLanguage() {
        Context context = ApplicationProvider.getApplicationContext();

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatStageFailure(
                context,
                "launch app",
                0,
                403,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.stream_recovery_stage_permission_summary), formatted.summary);
        assertFalse(formatted.summary.contains("403"));
        assertTrue(formatted.diagnostics.contains("launch app"));
        assertTrue(formatted.diagnostics.contains("403"));
        assertFalse("Security rejection 403 must disable Reconnect", formatted.recoverable);
    }

    @Test
    public void portFlagsAreIsolatedInDiagnosticsWhileSummaryStaysPlainLanguage() {
        Context context = ApplicationProvider.getApplicationContext();
        int portFlags = MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_UDP_47999;

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatStageFailure(
                context,
                "video stream",
                portFlags,
                -1,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.stream_recovery_stage_ports_summary), formatted.summary);
        assertFalse("Summary must not dump raw port numbers", formatted.summary.contains("47984"));
        assertFalse("Summary must not dump raw port numbers", formatted.summary.contains("47999"));
        assertTrue("Diagnostics must include stringified ports", formatted.diagnostics.contains("TCP 47984"));
        assertTrue("Diagnostics must include stringified ports", formatted.diagnostics.contains("UDP 47999"));
        assertTrue(formatted.recoverable);
    }

    @Test
    public void unknownHexTerminationCodeIsIsolatedInDiagnostics() {
        Context context = ApplicationProvider.getApplicationContext();
        int hexError = 0x8003000b;

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatConnectionTermination(
                context,
                hexError,
                0,
                0,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.conn_terminated_title), formatted.title);
        assertEquals(context.getString(R.string.conn_terminated_msg), formatted.summary);
        assertFalse("Summary must not contain raw hex code", formatted.summary.contains("8003000b"));
        assertTrue("Diagnostics must contain hex error code", formatted.diagnostics.contains("0x8003000b"));
        assertTrue(formatted.recoverable);
    }

    @Test
    public void missingH264DecoderDisablesReconnect() {
        Context context = ApplicationProvider.getApplicationContext();

        StreamErrorFormatter.FormattedError formatted = StreamErrorFormatter.formatConnectionTermination(
                context,
                MoonBridge.ML_ERROR_UNEXPECTED_EARLY_TERMINATION,
                R.string.vv_no_h264,
                0,
                MoonBridge.ML_TEST_RESULT_INCONCLUSIVE
        );

        assertEquals(context.getString(R.string.conn_error_title), formatted.title);
        assertEquals(context.getString(R.string.vv_no_h264), formatted.summary);
        assertFalse("Missing H.264 decoder must disable Reconnect", formatted.recoverable);
    }

    @Test
    public void terminalReasonsTakePriorityOverGenericLaunchFailureAndPortHints() {
        Context context = ApplicationProvider.getApplicationContext();
        int[][] reasons = {
                {401, R.string.stream_recovery_stage_permission_summary},
                {403, R.string.stream_recovery_stage_permission_summary},
                {(int) VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED, R.string.vsp_security_pin_rejected_abort},
                {(int) VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK, R.string.vsp_self_loopback_rejected_abort},
                {VibeProtocolConstants.ERR_HOST_DISCONNECTED, R.string.vibe_host_ended_session},
                {VibeProtocolConstants.ERR_PRIVACY_UNAVAILABLE, R.string.vibe_privacy_unavailable},
                {VibeProtocolConstants.ERR_APP_UNAVAILABLE, R.string.vibe_app_unavailable},
                {VibeProtocolConstants.ERR_DISPLAY_UNAVAILABLE, R.string.vibe_display_unavailable}
        };
        for (int[] reason : reasons) {
            var start = StreamErrorFormatter.formatStageFailure(context, "video", 1, reason[0], 1, "TCP");
            var end = StreamErrorFormatter.formatConnectionTermination(
                    context, reason[0], R.string.vibe_launch_failed, 1, 1, "TCP");
            assertEquals(context.getString(reason[1]), start.summary);
            assertEquals(start.summary, end.summary);
            assertFalse(start.recoverable);
            assertFalse(end.recoverable);
        }
        assertEquals("0x80000000", StreamErrorFormatter.formatErrorCode(Integer.MIN_VALUE));
    }
}
