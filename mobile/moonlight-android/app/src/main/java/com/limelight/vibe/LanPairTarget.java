package com.limelight.vibe;

import android.content.Context;
import androidx.annotation.Nullable;
import com.limelight.R;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;

/** A single live announcement supplies both the port and the advertised identity. */
public final class LanPairTarget {
    public final String endpoint;
    @Nullable public final String expected;
    public final long network;
    public final boolean announced;
    private final int basePort;

    public static LanPairTarget resolve(Context context, String endpoint, @Nullable String uuid) {
        LanPairingRoute route = LanPairingRoute.forHost(context, endpoint);
        String expected = VibeHostDiscoveryBridge.lookupKnownHostPubKey(uuid);
        VibeHostDiscoveryBridge.LanHostAnnouncement live =
                VibeHostDiscoveryBridge.probeForPairing(endpoint, 180, route);
        return new LanPairTarget(endpoint, expected, live, route.handle());
    }

    LanPairTarget(String endpoint, @Nullable String expected,
                  @Nullable VibeHostDiscoveryBridge.LanHostAnnouncement live, long network) {
        this.network = network;
        announced = live != null;
        if (live == null) {
            this.endpoint = endpoint;
            this.expected = expected;
            basePort = 0;
            return;
        }
        if (expected != null && !expected.equalsIgnoreCase(live.ed25519PubkeyHex))
            throw new EnrollmentFailure(R.string.vv_pair_identity);
        this.expected = live.ed25519PubkeyHex;
        this.endpoint = VibeNetworkPolicy.formatSocketEndpoint(
                VibeNetworkPolicy.extractBareHostFromEndpoint(endpoint), live.quicPort);
        basePort = StreamPortProfile.baseHttpPortForVspQuic(live.quicPort);
    }

    public void rememberVerifiedPort(ComputerDetails computer, String host) {
        if (basePort == 0) return;
        computer.activeAddress = new ComputerDetails.AddressTuple(host, basePort);
        computer.localAddress = computer.activeAddress;
    }
}
