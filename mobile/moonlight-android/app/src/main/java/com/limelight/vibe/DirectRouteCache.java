package com.limelight.vibe;

import com.limelight.vibe.VibeDirectRaceCoordinator.CachedDirectRouteHint;
import com.limelight.vibe.VibeDirectRaceCoordinator.CandidateTier;
import com.limelight.vibe.VibeDirectRaceCoordinator.DirectRaceResult;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Locale;
import java.util.Map;

/** Hints require a new probe. Only the latest race for a peer and network
 * may update or evict its hint. Other hosts and networks run independently. */
final class DirectRouteCache {
    private static final int LIMIT = 32;
    static final class Attempt {
        private final String key;
        private Attempt(String key) { this.key = key; }
    }
    private final Map<String, Attempt> writers = new HashMap<>();
    private final Map<String, CachedDirectRouteHint> hints =
            new LinkedHashMap<String, CachedDirectRouteHint>(LIMIT + 4, .75f, true) {
                @Override protected boolean removeEldestEntry(Map.Entry<String, CachedDirectRouteHint> item) {
                    return size() > LIMIT;
                }
            };

    private static String key(String pin, String network) {
        return pin.trim().toLowerCase(Locale.ROOT) + "|" + network.trim().toLowerCase(Locale.ROOT);
    }

    synchronized Attempt begin(String pin, String network) {
        Attempt attempt = new Attempt(key(pin, network));
        writers.put(attempt.key, attempt);
        return attempt;
    }

    synchronized boolean win(Attempt attempt, String pin, DirectRaceResult result) {
        if (writers.get(attempt.key) != attempt) return false;
        writers.remove(attempt.key);
        if (VibeEd25519IdentityManager.isValidHex64(pin.trim()) && !result.winningEndpoint.isEmpty())
            hints.put(attempt.key, new CachedDirectRouteHint(result.winningEndpoint, result.winningTier,
                    result.winningRttUs, System.currentTimeMillis()));
        return true;
    }

    synchronized void finish(Attempt attempt, boolean failed) {
        if (writers.get(attempt.key) != attempt) return;
        writers.remove(attempt.key);
        if (failed) hints.remove(attempt.key);
    }

    synchronized CachedDirectRouteHint get(String pin, String network) {
        return hints.get(key(pin, network));
    }

    synchronized void put(String pin, String network, String endpoint, CandidateTier tier, long rttUs) {
        if (endpoint.isEmpty() || !VibeEd25519IdentityManager.isValidHex64(pin.trim())) return;
        String key = key(pin, network);
        writers.remove(key);
        hints.put(key, new CachedDirectRouteHint(endpoint, tier, rttUs, System.currentTimeMillis()));
    }

    synchronized void invalidate(String pin, String network) {
        String key = key(pin, network);
        writers.remove(key);
        hints.remove(key);
    }
}
