package com.limelight.computers;

import android.content.Context;
import android.database.DatabaseUtils;
import android.database.sqlite.SQLiteDatabase;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.security.cert.X509Certificate;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executors;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.when;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class ComputerDatabaseManagerTest {
    // Count actual row changes, including writes made through another manager.
    static final class Writes {
        private final SQLiteDatabase db;

        Writes(ComputerDatabaseManager manager) {
            db = ReflectionHelpers.getField(manager, "computerDb");
            db.execSQL("CREATE TABLE ComputerWrites (op TEXT)");
            for (String op : new String[]{"INSERT", "UPDATE", "DELETE"}) {
                db.execSQL("CREATE TRIGGER count_" + op + " AFTER " + op + " ON Computers "
                        + "BEGIN INSERT INTO ComputerWrites VALUES ('" + op + "'); END");
            }
        }

        long saves() {
            return DatabaseUtils.longForQuery(db, "SELECT COUNT(*) FROM ComputerWrites WHERE op != 'DELETE'", null);
        }

        long deletes() {
            return DatabaseUtils.longForQuery(db, "SELECT COUNT(*) FROM ComputerWrites WHERE op = 'DELETE'", null);
        }
    }

    private Context app;
    private ComputerDatabaseManager db;
    private Writes writes;
    private ComputerDetails pc;

    @Before public void setup() {
        app = ApplicationProvider.getApplicationContext();
        db = new ComputerDatabaseManager(app);
        writes = new Writes(db);
        pc = new ComputerDetails();
        pc.uuid = "computer";
        pc.name = "Desktop";
    }

    @After public void teardown() {
        db.close();
    }

    private void saveOnce() {
        long before = writes.saves();
        assertTrue(db.updateComputer(pc));
        assertTrue(db.updateComputer(pc));
        assertEquals(before + 1, writes.saves());
    }

    @Test public void persistentColumnsIncludeEveryAddressPortAndCertificateBytes() throws Exception {
        saveOnce();
        pc.name = "Updated";
        saveOnce();
        pc.macAddress = "02:00:00:00:00:01";
        saveOnce();
        pc.localAddress = new AddressTuple("192.0.2.1", 47989);
        saveOnce();
        pc.manualAddress = new AddressTuple("192.0.2.2", 47989);
        saveOnce();
        pc.remoteAddress = new AddressTuple("192.0.2.3", 47989);
        saveOnce();
        pc.ipv6Address = new AddressTuple("2001:db8::1", 47989);
        saveOnce();
        pc.easyTierAddress = new AddressTuple("192.0.2.4", 47989);
        saveOnce();
        pc.easyTierAddress.port++;
        saveOnce();
        pc.easyTierAddress = null;
        saveOnce();
        pc.serverCert = mock(X509Certificate.class);
        when(pc.serverCert.getEncoded()).thenReturn(new byte[]{1, 2});
        saveOnce();
        long beforeEquivalentCert = writes.saves();
        pc.serverCert = mock(X509Certificate.class);
        when(pc.serverCert.getEncoded()).thenReturn(new byte[]{1, 2});
        assertTrue(db.updateComputer(pc));
        assertEquals(beforeEquivalentCert, writes.saves());
        when(pc.serverCert.getEncoded()).thenReturn(new byte[]{1, 3});
        saveOnce();
        pc.serverCert = null;
        saveOnce();
        pc.macAddress = null;
        saveOnce();
    }

    @Test public void pairingTransitionAndDeleteReinsertAreNotSuppressed() {
        pc.pairState = PairState.NOT_PAIRED;
        saveOnce();
        assertNull(DeviceStreamSettings.storage(app, pc.uuid));
        pc.pairState = PairState.PAIRED;
        assertTrue(db.updateComputer(pc));
        assertEquals(1, writes.saves());
        assertNotNull(DeviceStreamSettings.storage(app, pc.uuid));
        db.deleteComputer(pc);
        assertEquals(1, writes.deletes());
        assertNull(DeviceStreamSettings.storage(app, pc.uuid));
        assertFalse(db.saveComputer(pc.uuid, null, row -> fail("deleted row")));
        assertNull(db.getComputerByUUID(pc.uuid));
        saveOnce();
        assertEquals(2, writes.saves());
        assertNotNull(DeviceStreamSettings.storage(app, pc.uuid));
    }

    @Test public void independentManagersMergeConcurrentEditsAndObserveEachOthersWrites() throws Exception {
        saveOnce();
        ComputerDatabaseManager second = new ComputerDatabaseManager(app);
        var pool = Executors.newFixedThreadPool(2);
        CountDownLatch start = new CountDownLatch(1);
        try {
            var name = pool.submit(() -> {
                start.await();
                return db.saveComputer(pc.uuid, null, row -> row.name = "Changed");
            });
            var route = pool.submit(() -> {
                start.await();
                return second.saveComputer(pc.uuid, null, row ->
                        row.remoteAddress = new AddressTuple("192.0.2.3", 47989));
            });
            start.countDown();
            assertTrue(name.get(5, TimeUnit.SECONDS));
            assertTrue(route.get(5, TimeUnit.SECONDS));
            ComputerDetails stored = db.getComputerByUUID(pc.uuid);
            assertEquals("Changed", stored.name);
            assertEquals(47989, stored.remoteAddress.port);
            assertEquals(3, writes.saves());
            assertTrue(second.updateComputer(stored));
            assertEquals(3, writes.saves());
            saveOnce();
            assertEquals("Desktop", second.getComputerByUUID(pc.uuid).name);
            second.deleteComputer(pc);
            saveOnce();
        } finally {
            pool.shutdownNow();
            second.close();
        }
    }
}
