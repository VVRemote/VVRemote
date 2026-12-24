package com.limelight.nvstream.http;

import androidx.annotation.NonNull;

import com.limelight.nvstream.StreamPortProfile;
import com.limelight.utils.NetHelper;

import java.security.cert.X509Certificate;
import java.util.List;
import java.util.Objects;


public class ComputerDetails {
    public enum State {
        ONLINE, OFFLINE, UNKNOWN
    }

    public static class AddressTuple {
        public String address;
        public int port;

        public AddressTuple(String address, int port) {
            if (address == null) {
                throw new IllegalArgumentException("Address cannot be null");
            }
            if (port <= 0) {
                throw new IllegalArgumentException("Invalid port");
            }

            if (address.startsWith("[") && address.endsWith("]")) {
                address = address.substring(1, address.length() - 1);
            }

            this.address = address;
            this.port = port;
        }

        @Override
        public int hashCode() {
            return Objects.hash(address, port);
        }

        @Override
        public boolean equals(Object obj) {
            if (!(obj instanceof AddressTuple)) {
                return false;
            }

            AddressTuple that = (AddressTuple) obj;
            return address.equals(that.address) && port == that.port;
        }

        public String toString() {
            if (address.contains(":")) {
                return "[" + address + "]:" + port;
            } else {
                return address + ":" + port;
            }
        }
    }

    // Persistent attributes
    public String uuid;
    public String name;
    public AddressTuple localAddress;
    public AddressTuple remoteAddress;
    public AddressTuple manualAddress;
    public AddressTuple ipv6Address;
    public AddressTuple easyTierAddress;
    public String macAddress;
    public X509Certificate serverCert;

    // Transient attributes
    public enum MeshStage { NONE, SERVER, ROUTES, DIRECT, VERIFYING, ROUTE_TIMEOUT }
    public MeshStage meshStage = MeshStage.NONE;
    public int meshRouteCost;
    public State state;
    public int permission = -1;
    public AddressTuple activeAddress;
    public int httpsPort;
    public int externalPort;
    public PairingManager.PairState pairState;
    public int runningGameId;
    public String runningGameUUID;
    public String rawAppList;
    public boolean nvidiaServer;

    // VDisplay info
    public boolean vDisplaySupported = false;
    public boolean vDisplayDriverReady = false;

    // Server commands
    public List<String> serverCommands;

    public ComputerDetails() {
        state = State.UNKNOWN;
    }

    public ComputerDetails(ComputerDetails details) {
        update(details);
    }

    public int guessExternalPort() {
        if (externalPort != 0) {
            return externalPort;
        } else if (remoteAddress != null) {
            return remoteAddress.port;
        } else if (activeAddress != null) {
            return activeAddress.port;
        } else if (ipv6Address != null) {
            return ipv6Address.port;
        } else if (localAddress != null) {
            return localAddress.port;
        } else {
            return StreamPortProfile.DEFAULT_HTTP_PORT;
        }
    }

    public void update(ComputerDetails details) {
        this.state = details.state;
        this.meshRouteCost = details.meshRouteCost;
        this.meshStage = details.meshStage;
        this.name = details.name;
        this.uuid = details.uuid;
        this.permission = details.permission;
        if (details.activeAddress != null) {
            this.activeAddress = details.activeAddress;
        }
        if (details.localAddress != null
                && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.localAddress.address)) {
            this.localAddress = details.localAddress;
        }
        if (details.remoteAddress != null
                && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.remoteAddress.address)) {
            this.remoteAddress = details.remoteAddress;
        } else if (this.remoteAddress != null && details.externalPort != 0) {
            this.remoteAddress.port = details.externalPort;
        }
        if (details.manualAddress != null
                && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.manualAddress.address)) {
            this.manualAddress = details.manualAddress;
        }
        if (details.ipv6Address != null
                && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.ipv6Address.address)) {
            this.ipv6Address = details.ipv6Address;
        }
        if (details.easyTierAddress != null
                && !NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(details.easyTierAddress.address)) {
            this.easyTierAddress = details.easyTierAddress;
        }
        if (details.macAddress != null && !details.macAddress.equals("00:00:00:00:00:00")) {
            this.macAddress = details.macAddress;
        }
        if (details.serverCert != null) {
            this.serverCert = details.serverCert;
        }
        this.externalPort = details.externalPort;
        this.httpsPort = details.httpsPort;
        this.pairState = details.pairState;
        this.runningGameId = details.runningGameId;
        this.runningGameUUID = details.runningGameUUID;
        this.nvidiaServer = details.nvidiaServer;
        if (details.rawAppList != null) {
            this.rawAppList = details.rawAppList;
        }

        this.vDisplayDriverReady = details.vDisplayDriverReady;
        this.vDisplaySupported = details.vDisplaySupported;

        this.serverCommands = details.serverCommands;
    }

    @NonNull
    @Override
    public String toString() {
        String permissionsStr = permission < 0 ? "N/A\n" : "0x" + Integer.toHexString(permission) + "\n" +
                " - Controller Input: " + ((permission & 0x00000100) != 0) + "\n" +
                " - Touch Input: " + ((permission & 0x00000200) != 0) + "\n" +
                " - Pen Input: " + ((permission & 0x00000400) != 0) + "\n" +
                " - Mouse Input: " + ((permission & 0x00000800) != 0) + "\n" +
                " - Keyboard Input: " + ((permission & 0x00001000) != 0) + "\n" +
                "\n" +
                " - Server Command: " + ((permission & 0x00100000) != 0) + "\n" +
                "\n" +
                " - List Apps: " + ((permission & 0x01000000) != 0) + "\n" +
                " - View Streams: " + ((permission & (0x02000000 | 0x01000000)) != 0) + "\n" +
                " - Launch Apps: " + ((permission & (0x04000000 | 0x02000000 | 0x01000000)) != 0) + "\n";

        return "Name: " + name + "\n" +
                "State: " + state + "\n" +
                "Active Address: " + activeAddress + "\n" +
                "UUID: " + uuid + "\n" +
                "\nPermissions: " + permissionsStr + "\n" +
                "Local Address: " + localAddress + "\n" +
                "EasyTier Virtual IP: " + easyTierAddress + "\n" +
                "Remote Address: " + remoteAddress + "\n" +
                "IPv6 Address: " + ipv6Address + "\n" +
                "Manual Address: " + manualAddress + "\n" +
                "MAC Address: " + macAddress + "\n" +
                "Pair State: " + pairState + "\n" +
                "Running Game ID: " + runningGameId + "\n" +
                "Running Game UUID: " + runningGameUUID + "\n" +
                "HTTPS Port: " + httpsPort + "\n";
    }
}
