package com.limelight.easytier;

import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/** Discovery cooldowns follow the current peer table, not a stale VIP or the wall clock. */
final class EasyTierProbeSchedule {
    private static final class Attempt {
        boolean direct;
        int failures;
        long next;
    }

    private final HashMap<String, Attempt> peers = new HashMap<>();

    synchronized void observe(List<String> visible, List<EasyTierPeerInspector.PeerSnapshot> routes) {
        Set<String> current = new HashSet<>(visible);
        peers.keySet().retainAll(current);
        for (EasyTierPeerInspector.PeerSnapshot route : routes) {
            if (!current.contains(route.virtualIpv4)) continue;
            Attempt attempt = peers.computeIfAbsent(route.virtualIpv4, ignored -> new Attempt());
            if (route.directP2p && !attempt.direct) {
                attempt.next = 0;
                attempt.failures = 0;
            }
            attempt.direct = route.directP2p;
        }
    }

    synchronized boolean claim(String ip, long nowMs) {
        Attempt attempt = peers.get(ip);
        if (attempt == null) {
            attempt = new Attempt();
            peers.put(ip, attempt);
        }
        if (nowMs < attempt.next) return false;
        long delay = Math.min(EasyTierConfig.PEER_PROBE_RETRY_COOLDOWN_MS, 1500L << attempt.failures);
        attempt.failures = Math.min(4, attempt.failures + 1);
        attempt.next = nowMs + delay;
        return true;
    }

    synchronized void accepted(String ip, long nowMs) {
        Attempt attempt = peers.get(ip);
        if (attempt == null) return;
        attempt.failures = 0;
        attempt.next = nowMs + EasyTierConfig.PEER_PROBE_SUCCESS_COOLDOWN_MS;
    }

    synchronized void remove(String ip) { peers.remove(ip); }
    synchronized void clear() { peers.clear(); }
}
