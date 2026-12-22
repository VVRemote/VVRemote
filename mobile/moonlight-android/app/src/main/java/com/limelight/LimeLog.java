package com.limelight;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.LogLevel;
import com.limelight.diagnostics.LogSubsystem;

import java.io.IOException;

public class LimeLog {

    public static void info(String msg) {
        DiagnosticLogManager.getInstance().log(
                LogLevel.INFO, inferLegacySubsystem(msg), "INFO", msg, null, false);
    }

    public static void warning(String msg) {
        DiagnosticLogManager.getInstance().log(
                LogLevel.WARN, inferLegacySubsystem(msg), "WARN", msg, null, false);
    }

    public static void severe(String msg) {
        DiagnosticLogManager.getInstance().log(
                LogLevel.ERROR, inferLegacySubsystem(msg), "ERROR", msg, null, false);
    }

    public static void info(@NonNull LogSubsystem subsystem, @NonNull String code, @Nullable String msg) {
        DiagnosticLogManager.getInstance().log(LogLevel.INFO, subsystem, code, msg, null, false);
    }

    public static void warn(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.WARN, subsystem, code, msg, null, false);
    }

    public static void warn(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.WARN, subsystem, code, msg, t, false);
    }

    public static void warnRateLimited(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.WARN, subsystem, code, msg, null, true);
    }

    public static void warnRateLimited(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.WARN, subsystem, code, msg, t, true);
    }

    public static void warnRateLimited(
            @NonNull String rateKey,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        String effectiveCode = !code.isEmpty() ? code : rateKey;
        DiagnosticLogManager.getInstance().log(
                LogLevel.WARN, subsystem, effectiveCode, rateKey, msg, t, true);
    }

    public static void error(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.ERROR, subsystem, code, msg, null, false);
    }

    public static void error(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.ERROR, subsystem, code, msg, t, false);
    }

    public static void errorRateLimited(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.ERROR, subsystem, code, msg, null, true);
    }

    public static void errorRateLimited(
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        DiagnosticLogManager.getInstance().log(LogLevel.ERROR, subsystem, code, msg, t, true);
    }

    public static void errorRateLimited(
            @NonNull String rateKey,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String msg,
            @Nullable Throwable t
    ) {
        String effectiveCode = !code.isEmpty() ? code : rateKey;
        DiagnosticLogManager.getInstance().log(
                LogLevel.ERROR, subsystem, effectiveCode, rateKey, msg, t, true);
    }

    @Deprecated
    public static void setFileHandler(String fileName) throws IOException {
        // Superseded by DiagnosticLogManager rolling session log writer
    }

    @NonNull
    private static LogSubsystem inferLegacySubsystem(@Nullable String msg) {
        if (msg == null || msg.isEmpty()) {
            return LogSubsystem.APP;
        }
        if (msg.startsWith("EasyTier")) {
            return LogSubsystem.EASYTIER;
        }
        if (msg.contains("Decoder") || msg.contains("MediaCodec") || msg.contains("HDR") || msg.contains("Surface")) {
            return LogSubsystem.VIDEO;
        }
        if (msg.contains("Audio")) {
            return LogSubsystem.AUDIO;
        }
        if (msg.contains("KeepAlive") || msg.contains("WakeLock")) {
            return LogSubsystem.KEEPALIVE;
        }
        if (msg.contains("http") || msg.contains("HTTP") || msg.contains("HTTPS")) {
            return LogSubsystem.NET_HTTP;
        }
        return LogSubsystem.APP;
    }
}
