package com.limelight.computers;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierLoopbackRegistry;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.utils.NetHelper;

import java.util.Objects;

/**
 * Enforces the zero-loopback / zero-self-VIP / zero-tunnel-{@code <LocalIP>} pollution invariant
 * across mDNS discovery, SQLite persistence, and EasyTier {@code /serverinfo} polling (covering
 * both {@code 127.26.x.y} loopback aliases and Route A+ direct {@code 10.144.144.x} virtual IPs).
 */
public final class ComputerAddressSanitizer {

    private ComputerAddressSanitizer() {
    }

    @Nullable
    public static ComputerDetails.AddressTuple sanitizeRoutableEndpoint(
            @Nullable ComputerDetails.AddressTuple tuple,
            @Nullable EasyTierController etCtrl
    ) {
        if (tuple == null || tuple.address == null || tuple.port <= 0 || tuple.port > 65535) {
            return null;
        }
        String normalizedHost = NvHTTP.normalizeHttpUrlHost(tuple.address);
        if (normalizedHost.isEmpty()
                || NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(normalizedHost)
                || (etCtrl != null && etCtrl.isLocalEasyTierVirtualIp(normalizedHost))) {
            return null;
        }
        if (normalizedHost.equals(tuple.address)) {
            return tuple;
        }
        return new ComputerDetails.AddressTuple(normalizedHost, tuple.port);
    }

    @Nullable
    public static ComputerDetails.AddressTuple sanitizeEasyTierEndpoint(
            @Nullable ComputerDetails.AddressTuple tuple,
            @Nullable EasyTierController etCtrl
    ) {
        if (tuple == null || tuple.address == null || tuple.port <= 0 || tuple.port > 65535) {
            return null;
        }
        String cleanV4 = EasyTierLoopbackRegistry.normalizeIpv4Literal(tuple.address);
        if (cleanV4 == null || (etCtrl != null && etCtrl.isLocalEasyTierVirtualIp(cleanV4))) {
            return null;
        }
        if (cleanV4.equals(tuple.address)) {
            return tuple;
        }
        return new ComputerDetails.AddressTuple(cleanV4, tuple.port);
    }

    /**
     * Sanitizes a persisted {@link ComputerDetails} record loaded from SQLite or prior to persistence.
     *
     * @return true if any field was modified.
     */
    public static boolean sanitizePersistedComputer(
            @NonNull ComputerDetails computer,
            @Nullable EasyTierController etCtrl
    ) {
        boolean changed = false;

        ComputerDetails.AddressTuple cleanLocal = sanitizeRoutableEndpoint(computer.localAddress, etCtrl);
        if (!Objects.equals(cleanLocal, computer.localAddress)) {
            computer.localAddress = cleanLocal;
            changed = true;
        }

        ComputerDetails.AddressTuple cleanRemote = sanitizeRoutableEndpoint(computer.remoteAddress, etCtrl);
        if (!Objects.equals(cleanRemote, computer.remoteAddress)) {
            computer.remoteAddress = cleanRemote;
            changed = true;
        }

        ComputerDetails.AddressTuple cleanManual = sanitizeRoutableEndpoint(computer.manualAddress, etCtrl);
        if (!Objects.equals(cleanManual, computer.manualAddress)) {
            computer.manualAddress = cleanManual;
            changed = true;
        }

        ComputerDetails.AddressTuple cleanIpv6 = sanitizeRoutableEndpoint(computer.ipv6Address, etCtrl);
        if (!Objects.equals(cleanIpv6, computer.ipv6Address)) {
            computer.ipv6Address = cleanIpv6;
            changed = true;
        }

        ComputerDetails.AddressTuple cleanEt = sanitizeEasyTierEndpoint(computer.easyTierAddress, etCtrl);
        if (!Objects.equals(cleanEt, computer.easyTierAddress)) {
            computer.easyTierAddress = cleanEt;
            changed = true;
        }

        if (computer.localAddress != null
                && computer.easyTierAddress != null
                && computer.localAddress.address.equals(computer.easyTierAddress.address)
                && !NetHelper.isIpv4OnActiveLocalSubnet(computer.localAddress.address)) {
            computer.localAddress = null;
            changed = true;
        }

        return changed;
    }

    /**
     * Sanitizes a freshly polled {@code /serverinfo} {@link ComputerDetails} snapshot.
     * When polled over an EasyTier tunnel (either a {@code 127.26.x.y} loopback forward or a
     * Route A+ direct {@code 10.144.144.x} peer virtual IP), prevents the remote host's virtual
     * or foreign-subnet LAN IP (reported inside {@code <LocalIP>}) from polluting physical
     * {@code localAddress}.
     */
    public static void sanitizePolledComputer(
            @NonNull ComputerDetails polled,
            @NonNull ComputerDetails.AddressTuple polledVia,
            @Nullable ComputerDetails existingContext,
            @Nullable EasyTierController etCtrl
    ) {
        polled.localAddress = sanitizeRoutableEndpoint(polled.localAddress, etCtrl);
        polled.remoteAddress = sanitizeRoutableEndpoint(polled.remoteAddress, etCtrl);
        polled.ipv6Address = sanitizeRoutableEndpoint(polled.ipv6Address, etCtrl);

        boolean viaManagedTunnel = NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(polledVia.address)
                || (etCtrl != null && etCtrl.isActiveManagedTunnelHost(polledVia.address));
        if (viaManagedTunnel && polled.localAddress != null) {
            String targetVip = null;
            if (etCtrl != null) {
                EasyTierLoopbackRegistry.HostBinding binding =
                        etCtrl.getLoopbackRegistry().getByHostOrLoopbackIp(polledVia.address);
                if (binding != null) {
                    targetVip = binding.virtualIp;
                }
            }
            if (targetVip == null && existingContext != null && existingContext.easyTierAddress != null) {
                targetVip = existingContext.easyTierAddress.address;
            }
            if (polled.localAddress.address.equals(targetVip)
                    || !NetHelper.isIpv4OnActiveLocalSubnet(polled.localAddress.address)) {
                polled.localAddress = null;
            }
        }
    }
}
