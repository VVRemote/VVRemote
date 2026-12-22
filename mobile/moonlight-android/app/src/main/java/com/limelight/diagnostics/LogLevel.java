package com.limelight.diagnostics;

import androidx.annotation.NonNull;

public enum LogLevel {
    INFO("INFO"),
    WARN("WARN"),
    ERROR("ERROR"),
    FATAL("FATAL");

    private final String label;

    LogLevel(@NonNull String label) {
        this.label = label;
    }

    @NonNull
    public String label() {
        return label;
    }

    @NonNull
    public static LogLevel fromString(String raw) {
        if (raw == null) {
            return INFO;
        }
        switch (raw.trim().toUpperCase(java.util.Locale.US)) {
            case "FATAL":
                return FATAL;
            case "ERROR":
            case "ERR":
            case "SEVERE":
                return ERROR;
            case "WARN":
            case "WARNING":
                return WARN;
            default:
                return INFO;
        }
    }
}
