package com.limelight.computers;

import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.os.Build;

import com.limelight.LimeLog;
import com.limelight.easytier.EasyTierController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.mdns.MdnsComputer;
import com.limelight.nvstream.mdns.MdnsDiscoveryListener;
import com.limelight.utils.NetHelper;

import java.net.Inet4Address;
import java.util.concurrent.locks.Lock;

final class ComputerManagerDiscoveryHelper {

    private ComputerManagerDiscoveryHelper() {
    }

    static void populateExternalAddress(Context context, Lock defaultNetworkLock, ComputerDetails details) {
        boolean boundToNetwork = false;
        boolean activeNetworkIsVpn = NetHelper.isActiveNetworkVpn(context);
        ConnectivityManager connMgr = (ConnectivityManager) context.getSystemService(Context.CONNECTIVITY_SERVICE);

        if (activeNetworkIsVpn && connMgr != null) {
            defaultNetworkLock.lock();
            try {
                Network[] networks = connMgr.getAllNetworks();
                for (Network net : networks) {
                    NetworkCapabilities netCaps = connMgr.getNetworkCapabilities(net);
                    if (netCaps != null
                            && !netCaps.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR)
                            && !netCaps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                            if (connMgr.bindProcessToNetwork(net)) {
                                boundToNetwork = true;
                                break;
                            }
                        } else if (ConnectivityManager.setProcessDefaultNetwork(net)) {
                            boundToNetwork = true;
                            break;
                        }
                    }
                }

                if (boundToNetwork) {
                    String stunResolvedAddress = NvConnection.findExternalAddressForMdns("stun.moonlight-stream.org", 3478);
                    if (stunResolvedAddress != null) {
                        EasyTierController etCtrl = EasyTierController.getInstance(context);
                        details.remoteAddress = ComputerAddressSanitizer.sanitizeRoutableEndpoint(
                                new ComputerDetails.AddressTuple(stunResolvedAddress, details.guessExternalPort()),
                                etCtrl
                        );
                    }

                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
                        connMgr.bindProcessToNetwork(null);
                    } else {
                        ConnectivityManager.setProcessDefaultNetwork(null);
                    }
                }
            } finally {
                defaultNetworkLock.unlock();
            }
        }
    }

    static MdnsDiscoveryListener createDiscoveryListener(ComputerManagerService service, Lock defaultNetworkLock) {
        return new MdnsDiscoveryListener() {
            @Override
            public void notifyComputerAdded(MdnsComputer computer) {
                EasyTierController etCtrl = EasyTierController.getInstance(service);
                ComputerDetails details = new ComputerDetails();

                if (computer.getLocalAddress() != null && computer.getPort() > 0) {
                    details.localAddress = ComputerAddressSanitizer.sanitizeRoutableEndpoint(
                            new ComputerDetails.AddressTuple(computer.getLocalAddress().getHostAddress(), computer.getPort()),
                            etCtrl
                    );
                    if (details.localAddress != null && computer.getLocalAddress() instanceof Inet4Address) {
                        populateExternalAddress(service, defaultNetworkLock, details);
                    }
                }
                if (computer.getIpv6Address() != null && computer.getPort() > 0) {
                    details.ipv6Address = ComputerAddressSanitizer.sanitizeRoutableEndpoint(
                            new ComputerDetails.AddressTuple(computer.getIpv6Address().getHostAddress(), computer.getPort()),
                            etCtrl
                    );
                }

                if (details.localAddress == null && details.ipv6Address == null) {
                    return;
                }

                try {
                    if (!service.addComputerBlocking(details, true)) {
                        LimeLog.warning("Auto-discovered PC failed to respond: " + details);
                    }
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }

            @Override
            public void notifyDiscoveryFailure(Exception e) {
                LimeLog.severe("mDNS discovery failed");
            }
        };
    }
}
