package com.limelight.computers;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;

import org.junit.Test;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

public class MeshPollRaceTest {
    private static final AddressTuple LAN = new AddressTuple("192.168.2.9", 47989);
    private static final AddressTuple MANUAL = new AddressTuple("192.168.2.15", 47989);
    private static final AddressTuple MESH = new AddressTuple("10.144.5.8", 47989);

    @Test(timeout = 2500)
    public void disconnectedLanAndManualDoNotBlockSuccessfulMesh() throws Exception {
        CountDownLatch blocked = new CountDownLatch(2);
        CountDownLatch cancel = new CountDownLatch(2);
        ComputerDetails chosen = ParallelComputerPoller.race(new AddressTuple[]{LAN, MANUAL, MESH}, MESH,
                35, 1500, address -> {
                    if (address.equals(MESH)) {
                        if (!blocked.await(1, TimeUnit.SECONDS)) return null;
                        return new ComputerDetails();
                    }
                    blocked.countDown();
                    try {
                        Thread.sleep(8000);
                    } finally {
                        cancel.countDown();
                    }
                    return null;
                });
        assertEquals(MESH, chosen.activeAddress);
        assertTrue(cancel.await(1, TimeUnit.SECONDS));
    }

    @Test(timeout = 2500)
    public void responsiveLanWinsDuringBoundedGrace() throws Exception {
        CountDownLatch meshReplied = new CountDownLatch(1);
        ComputerDetails chosen = ParallelComputerPoller.race(new AddressTuple[]{LAN, MESH}, MESH,
                500, 1500, address -> {
                    if (address.equals(LAN)) {
                        if (!meshReplied.await(1, TimeUnit.SECONDS)) return null;
                        Thread.sleep(25);
                    } else meshReplied.countDown();
                    return new ComputerDetails();
                });
        assertEquals(LAN, chosen.activeAddress);
    }

    @Test(timeout = 2000)
    public void deadlineReturnsAndDoesNotReuseLateResult() throws Exception {
        CountDownLatch release = new CountDownLatch(1);
        try {
            assertNull(ParallelComputerPoller.race(new AddressTuple[]{MESH}, MESH, 0, 50, address -> {
                try {
                    release.await();
                } catch (InterruptedException lateNativeCall) {
                    release.await();
                }
                return new ComputerDetails();
            }));
            ComputerDetails second = ParallelComputerPoller.race(new AddressTuple[]{MESH}, MESH, 0, 500,
                    address -> { ComputerDetails fresh = new ComputerDetails(); fresh.name = "live"; return fresh; });
            assertEquals("live", second.name);
        } finally {
            release.countDown();
        }
    }

    @Test(timeout = 3000)
    public void repeatedProbeCyclesDeduplicateAndKeepCanonicalPort() throws Exception {
        AtomicInteger attempts = new AtomicInteger();
        for (int i = 0; i < 500; i++) {
            ComputerDetails chosen = ParallelComputerPoller.race(new AddressTuple[]{null, MESH, MESH, null},
                    MESH, 0, 600, address -> {
                        attempts.incrementAndGet();
                        ComputerDetails result = new ComputerDetails();
                        result.activeAddress = new AddressTuple(address.address, 48000);
                        return result;
                    });
            assertEquals(48000, chosen.activeAddress.port);
        }
        assertEquals(500, attempts.get());
    }

    @Test(timeout = 1500)
    public void failuresWithNoSuccessFinishBeforeLongDeadline() throws Exception {
        assertNull(ParallelComputerPoller.race(new AddressTuple[]{LAN, MESH}, MESH, 10, 8000, address -> null));
    }
}
