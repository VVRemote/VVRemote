package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import android.content.Context;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CyclicBarrier;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class PairingIdentityConcurrencyTest {
    @Test public void firstDiscoveryAndPairingShareOnePersistentIdentity() throws Exception {
        Context app = RuntimeEnvironment.getApplication();
        assertTrue(VibeQuicNativeBridge.isNativeLoaded());
        int count = 8;
        ExecutorService pool = Executors.newFixedThreadPool(count);
        try {
            CyclicBarrier start = new CyclicBarrier(count);
            List<Future<String[]>> results = new ArrayList<>();
            for (int i = 0; i < count; i++) {
                boolean discovery = i % 2 == 0;
                results.add(pool.submit(() -> {
                    VibeEd25519IdentityManager identity = new VibeEd25519IdentityManager(app);
                    try {
                        start.await(10, TimeUnit.SECONDS);
                        String key = discovery ? identity.publicKeyForDiscovery()
                                : identity.ensureIdentityPublicKeyHex();
                        start.await(10, TimeUnit.SECONDS);
                        return new String[]{key, identity.getOrCreateDeviceUuid()};
                    } finally {
                        identity.releaseNativeHandle();
                    }
                }));
            }
            Set<String> keys = new HashSet<>(), uuids = new HashSet<>();
            for (Future<String[]> result : results) {
                String[] pair = result.get(25, TimeUnit.SECONDS);
                keys.add(pair[0]);
                uuids.add(pair[1]);
            }
            VibeEd25519IdentityManager reopened = new VibeEd25519IdentityManager(app);
            try {
                keys.add(reopened.ensureIdentityPublicKeyHex());
                uuids.add(reopened.getOrCreateDeviceUuid());
            } finally {
                reopened.releaseNativeHandle();
            }
            assertEquals("distinct identities", 1, keys.size());
            assertEquals("distinct UUIDs", 1, uuids.size());
        } finally {
            pool.shutdownNow();
        }
    }
}
