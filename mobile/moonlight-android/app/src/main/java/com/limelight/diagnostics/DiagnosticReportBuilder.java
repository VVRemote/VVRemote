package com.limelight.diagnostics;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.util.ArrayList;
import java.util.EnumSet;
import java.util.List;
import java.util.Set;

public final class DiagnosticReportBuilder {

    public static final class Section {
        private final String title;
        private final List<String> rows = new ArrayList<>();

        Section(@NonNull String title) {
            this.title = title;
        }

        @NonNull
        public Section addField(@NonNull String label, @Nullable String value) {
            if (value == null || value.isEmpty() || "null".equalsIgnoreCase(value.trim())) {
                return this;
            }
            String sanitized = LogSanitizer.sanitize(value);
            StringBuilder row = new StringBuilder(label.length() + (sanitized != null ? sanitized.length() : 0) + 2);
            row.append(label).append(": ").append(sanitized);
            rows.add(row.toString());
            return this;
        }

        @NonNull
        public Section addBullet(@Nullable String text) {
            if (text == null || text.isEmpty()) {
                return this;
            }
            StringBuilder row = new StringBuilder(text.length() + 3);
            row.append(" - ").append(LogSanitizer.sanitize(text));
            rows.add(row.toString());
            return this;
        }

        @NonNull
        public Section addRawLine(@Nullable String line) {
            if (line != null && !line.isEmpty()) {
                rows.add(LogSanitizer.sanitize(line));
            }
            return this;
        }

        @NonNull
        public Section addRawBlock(@Nullable String block) {
            if (block != null && !block.trim().isEmpty()) {
                rows.add(LogSanitizer.sanitize(block.trim()));
            }
            return this;
        }

        boolean isEmpty() {
            return rows.isEmpty();
        }

        void appendTo(@NonNull StringBuilder out, boolean includeHeader) {
            if (includeHeader && !title.isEmpty()) {
                out.append('[').append(title).append("]\n");
            }
            for (int i = 0; i < rows.size(); i++) {
                out.append(rows.get(i)).append('\n');
            }
        }
    }

    private final List<Section> sections = new ArrayList<>();

    @NonNull
    public Section section(@NonNull String title) {
        Section s = new Section(title);
        sections.add(s);
        return s;
    }

    public void appendRecentLogs(int maxCount, @Nullable LogSubsystem filterSubsystem, @NonNull String sectionTitle) {
        Set<LogSubsystem> filter = filterSubsystem != null ? EnumSet.of(filterSubsystem) : null;
        appendRecentLogs(sectionTitle, DiagnosticLogManager.getInstance(), filter, maxCount);
    }

    public void appendRecentLogs(
            @NonNull String sectionTitle,
            @NonNull DiagnosticLogManager logManager,
            @Nullable Set<LogSubsystem> filterSubsystems,
            int maxCount
    ) {
        List<DiagnosticLogManager.LogEntry> entries =
                logManager.snapshotRecent(maxCount, filterSubsystems);
        Section sec = section(sectionTitle);
        if (entries.isEmpty()) {
            sec.addBullet("No recent diagnostic events recorded");
            return;
        }
        for (DiagnosticLogManager.LogEntry entry : entries) {
            sec.addRawLine(entry.formattedLine);
        }
    }

    @NonNull
    public String build() {
        return buildInternal(true);
    }

    @NonNull
    public String buildCompactWithoutSingleHeader() {
        return buildInternal(sections.size() > 1);
    }

    @NonNull
    private String buildInternal(boolean includeHeaders) {
        StringBuilder out = new StringBuilder(512);
        int writtenSections = 0;
        for (Section s : sections) {
            if (s.isEmpty()) {
                continue;
            }
            if (writtenSections > 0) {
                out.append('\n');
            }
            s.appendTo(out, includeHeaders);
            writtenSections++;
        }
        if (out.length() > 0 && out.charAt(out.length() - 1) == '\n') {
            out.setLength(out.length() - 1);
        }
        return out.toString();
    }
}
