package com.limelight.ui.sidebar;

import java.util.ArrayList;
import java.util.List;

/** Rate entries retain their meaning even when a device lacks a particular mode. */
final class LiveRateChoices {
    enum Kind { EXPLICIT, LAN, HOST }

    static final class Rate {
        final int value;
        final Kind kind;
        final String label;

        Rate(int value, Kind kind, String label) {
            this.value = value;
            this.kind = kind;
            this.label = label;
        }

        @Override public String toString() { return label; }
    }

    final List<Rate> available = new ArrayList<>();
    final Rate selected;

    LiveRateChoices(List<Rate> rates, Rate preferred, int maximum) {
        Rate fallback = null;
        for (Rate entry : rates) {
            if (entry.value < 1500 || entry.value > maximum) continue;
            available.add(entry);
            if (entry.kind != Kind.EXPLICIT) continue;
            if (fallback == null || (entry.value <= preferred.value && entry.value > fallback.value))
                fallback = entry;
        }
        selected = available.contains(preferred) ? preferred
                : fallback != null ? fallback : available.isEmpty() ? null : available.get(0);
    }
}
