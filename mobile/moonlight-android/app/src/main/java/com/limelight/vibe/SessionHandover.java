package com.limelight.vibe;

import java.util.List;

/** A single sequence for OS changes, recovery probes and explicit races.
 * Capture the handle and issue the ticket before any blocking lookup. */
final class SessionHandover {
    private final VibeSessionCoordinator session;
    private final Object lifecycleLock;
    private volatile int newest;
    private volatile long committedHintedNetwork;

    SessionHandover(VibeSessionCoordinator session, Object lifecycleLock) {
        this.session = session;
        this.lifecycleLock = lifecycleLock;
    }

    void noteNetwork(long hinted) { committedHintedNetwork = hinted; }

    void clearNetworkIfCanonical(long canonical) {
        if (canonical != 0L && VibeNetworkPolicy.canonicalizeRawNetworkHandle(committedHintedNetwork) == canonical) {
            committedHintedNetwork = 0L;
        }
    }

    long resolveHintedNetwork() {
        VibeDirectRaceCoordinator.PhysicalNicSnapshot nic =
                session.getDirectRaceCoordinator().discoverActivePhysicalNonVpnNetwork();
        if (nic != null && nic.hintedNetworkHandle != 0L) return nic.hintedNetworkHandle;
        return committedHintedNetwork;
    }

    int begin() {
        synchronized (lifecycleLock) {
            newest = newest == -1 ? 1 : newest + 1;
            return newest;
        }
    }

    boolean current(long handle, int ticket) {
        return !session.isClosed() && handle == session.getActiveVspClientHandle()
                && ticket != 0 && ticket == newest;
    }

    boolean accepted(long handle, int ticket, String endpoint) {
        synchronized (lifecycleLock) {
            if (!current(handle, ticket)) return false;
            if (endpoint != null && !endpoint.isEmpty()) session.setActiveServerEndpoint(endpoint);
            return true;
        }
    }

    void apply(long handle, int ticket, long network, String endpoint) {
        if (!current(handle, ticket) || endpoint.isEmpty()) return;
        if (handle > 0 && VibeQuicNativeBridge.notifyPathHandover(handle, network, ticket, endpoint) != 0) return;
        accepted(handle, ticket, endpoint);
    }

    VibeDirectRaceCoordinator.DirectRaceResult race(String pin, List<String> lan, List<String> wan, int port) {
        if (session.isClosed()) return VibeDirectRaceCoordinator.DirectRaceResult.allDirectFailed(0L);
        long handle = session.getActiveVspClientHandle();
        int ticket = begin();
        VibeDirectRaceCoordinator racer = session.getDirectRaceCoordinator();
        VibeDirectRaceCoordinator.DirectRaceResult result = racer.raceDirectCandidates(pin, racer.discoverActivePhysicalNonVpnNetwork(),
                lan, wan, port, VibeProtocolConstants.DIRECT_RACE_DEFAULT_PROBE_TIMEOUT_MS);
        if (result.directWon) apply(handle, ticket, result.hintedPhysicalNetworkHandle, result.winningEndpoint);
        return result;
    }
}
