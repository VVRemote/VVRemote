package com.limelight.easytier;

import com.limelight.vibe.VibeNetworkPolicy;

/** One underlay rebuild per actual network change, shared by discovery and streaming. */
final class EasyTierNetworkRecovery {
    private long network, generation, recovered;

    synchronized long observe(long handle) {
        long next = VibeNetworkPolicy.canonicalizeRawNetworkHandle(handle);
        if (next == 0 || next == network) return 0;
        boolean initial = network == 0;
        network = next;
        return initial ? 0 : ++generation;
    }

    synchronized boolean pending() { return generation != recovered; }

    synchronized boolean claim(long expected) {
        if (generation == recovered || (expected != 0 && expected != generation)) return false;
        recovered = generation;
        return true;
    }
}
