package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.MeshStage;

class PollingTuple {
    public volatile Thread thread;
    public volatile long revision;
    public final ComputerDetails computer;
    public final Object networkLock;
    public volatile long lastSuccessfulPollMs;
    public volatile boolean vspPresencePushSubscribed;
    private long discoveryUntil;

    void recheck(long now, boolean sameNetwork, boolean meshEnabled) {
        boolean bound = meshEnabled && computer.easyTierAddress != null;
        boolean keepRoute = sameNetwork && bound && computer.state == ComputerDetails.State.ONLINE
                && computer.easyTierAddress.equals(computer.activeAddress);
        if (!keepRoute) computer.meshRouteCost = 0;
        computer.state = ComputerDetails.State.UNKNOWN;
        computer.meshStage = bound ? MeshStage.VERIFYING : MeshStage.NONE;
        discoveryUntil = bound ? now + 5_000 : 0;
    }

    boolean awaitingDiscovery(long now) {
        return now < discoveryUntil && computer.state != ComputerDetails.State.ONLINE;
    }

    public PollingTuple(ComputerDetails computer, Thread thread) {
        this.computer = computer;
        this.thread = thread;
        this.networkLock = new Object();
    }
}
