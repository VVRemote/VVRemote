package com.limelight.computers;

import java.io.ByteArrayInputStream;
import java.security.cert.CertificateEncodingException;
import java.security.cert.CertificateException;
import java.security.cert.CertificateFactory;
import java.security.cert.X509Certificate;
import java.util.Arrays;
import java.util.LinkedList;
import java.util.List;
import java.util.Locale;
import java.util.Objects;

import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvHTTP;

import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;
import android.database.sqlite.SQLiteException;

import org.json.JSONException;
import org.json.JSONObject;

public class ComputerDatabaseManager {
    private static final String COMPUTER_DB_NAME = "computers4.db";
    private static final String COMPUTER_TABLE_NAME = "Computers";
    private static final String COMPUTER_UUID_COLUMN_NAME = "UUID";
    private static final String COMPUTER_NAME_COLUMN_NAME = "ComputerName";
    private static final String ADDRESSES_COLUMN_NAME = "Addresses";
    private interface AddressFields {
        String LOCAL = "local";
        String REMOTE = "remote";
        String MANUAL = "manual";
        String IPv6 = "ipv6";
        String EASYTIER = "easytier";

        String ADDRESS = "address";
        String PORT = "port";
    }

    private static final String MAC_ADDRESS_COLUMN_NAME = "MacAddress";
    private static final String SERVER_CERT_COLUMN_NAME = "ServerCert";

    // The pairing scanner can open a second manager while the service is polling.
    // Serialize the read/merge/write and the profile transition across both handles.
    static final Object WRITE_LOCK = new Object();
    private SQLiteDatabase computerDb;
    private final Context app;

    public ComputerDatabaseManager(Context c) {
        app = c.getApplicationContext();
        try {
            computerDb = c.openOrCreateDatabase(COMPUTER_DB_NAME, 0, null);
        } catch (SQLiteException e) {
            // A transient open failure during process replacement is not proof
            // of corruption. Never erase every saved computer on this path.
            computerDb = c.openOrCreateDatabase(COMPUTER_DB_NAME, 0, null);
        }
        initializeDb(c);
    }

    public void close() {
        computerDb.close();
    }

    private void initializeDb(Context c) {
        computerDb.execSQL(String.format((Locale)null,
                "CREATE TABLE IF NOT EXISTS %s(%s TEXT PRIMARY KEY, %s TEXT NOT NULL, %s TEXT NOT NULL, %s TEXT, %s TEXT)",
                COMPUTER_TABLE_NAME, COMPUTER_UUID_COLUMN_NAME, COMPUTER_NAME_COLUMN_NAME,
                ADDRESSES_COLUMN_NAME, MAC_ADDRESS_COLUMN_NAME, SERVER_CERT_COLUMN_NAME));

        List<ComputerDetails> oldComputers = LegacyDatabaseReader.migrateAllComputers(c);
        for (ComputerDetails computer : oldComputers) {
            updateComputer(computer);
        }
        oldComputers = LegacyDatabaseReader2.migrateAllComputers(c);
        for (ComputerDetails computer : oldComputers) {
            updateComputer(computer);
        }
        oldComputers = LegacyDatabaseReader3.migrateAllComputers(c);
        for (ComputerDetails computer : oldComputers) {
            updateComputer(computer);
        }
    }

    // Only an explicit Remove/Unpair action owns the user's per-device preferences.
    void removeDiscoveryRow(String uuid) {
        synchronized (WRITE_LOCK) {
            computerDb.delete(COMPUTER_TABLE_NAME, COMPUTER_UUID_COLUMN_NAME+"=?", new String[]{uuid});
        }
    }

    public void deleteComputer(ComputerDetails details) {
        synchronized (WRITE_LOCK) {
            removeDiscoveryRow(details.uuid);
            com.limelight.profiles.DeviceStreamSettings.forget(app, details.uuid);
        }
    }

    public static JSONObject tupleToJson(ComputerDetails.AddressTuple tuple) throws JSONException {
        if (tuple == null) {
            return null;
        }

        JSONObject json = new JSONObject();
        json.put(AddressFields.ADDRESS, tuple.address);
        json.put(AddressFields.PORT, tuple.port);

        return json;
    }

    public static ComputerDetails.AddressTuple tupleFromJson(JSONObject json, String name) throws JSONException {
        if (json == null || json.isNull(name)) {
            return null;
        }

        JSONObject address = json.optJSONObject(name);
        if (address == null) {
            return null;
        }
        String addrStr = address.optString(AddressFields.ADDRESS, "").trim();
        if (addrStr.isEmpty()) {
            return null;
        }
        int port = address.optInt(AddressFields.PORT, NvHTTP.DEFAULT_HTTP_PORT);
        return new ComputerDetails.AddressTuple(addrStr, port > 0 ? port : NvHTTP.DEFAULT_HTTP_PORT);
    }

    public boolean updateComputer(ComputerDetails details) {
        return saveComputer(details.uuid, details, null);
    }

    interface Edit {
        void apply(ComputerDetails stored);
    }

    // A null initial record means the edit must not recreate a deleted computer.
    boolean saveComputer(String uuid, ComputerDetails initial, Edit edit) {
        synchronized (WRITE_LOCK) {
            try (Cursor current = queryByUuid(uuid)) {
                boolean exists = current.moveToFirst();
                ComputerDetails target = initial;
                if (exists && edit != null) {
                    target = getComputerFromCursor(current);
                    edit.apply(target);
                }
                return target != null && saveIfChanged(target, exists ? current : null);
            }
        }
    }

    private boolean saveIfChanged(ComputerDetails details, Cursor current) {
        ContentValues values = new ContentValues();
        values.put(COMPUTER_UUID_COLUMN_NAME, details.uuid);
        values.put(COMPUTER_NAME_COLUMN_NAME, details.name);

        try {
            JSONObject addresses = new JSONObject();
            addresses.put(AddressFields.LOCAL, tupleToJson(details.localAddress));
            addresses.put(AddressFields.REMOTE, tupleToJson(details.remoteAddress));
            addresses.put(AddressFields.MANUAL, tupleToJson(details.manualAddress));
            addresses.put(AddressFields.IPv6, tupleToJson(details.ipv6Address));
            addresses.put(AddressFields.EASYTIER, tupleToJson(details.easyTierAddress));
            values.put(ADDRESSES_COLUMN_NAME, addresses.toString());
        } catch (JSONException e) {
            throw new RuntimeException(e);
        }

        values.put(MAC_ADDRESS_COLUMN_NAME, details.macAddress);
        try {
            if (details.serverCert != null) {
                values.put(SERVER_CERT_COLUMN_NAME, details.serverCert.getEncoded());
            }
            else {
                values.put(SERVER_CERT_COLUMN_NAME, (byte[])null);
            }
        } catch (CertificateEncodingException e) {
            values.put(SERVER_CERT_COLUMN_NAME, (byte[])null);
            e.printStackTrace();
        }
        // Compare the exact SQLite values after merging and sanitizing. AddressTuple
        // is mutable and a shallow copy of ComputerDetails can share its port.
        boolean unchanged = current != null
                && Objects.equals(current.getString(0), values.getAsString(COMPUTER_UUID_COLUMN_NAME))
                && Objects.equals(current.getString(1), values.getAsString(COMPUTER_NAME_COLUMN_NAME))
                && Objects.equals(current.getString(2), values.getAsString(ADDRESSES_COLUMN_NAME))
                && Objects.equals(current.getString(3), values.getAsString(MAC_ADDRESS_COLUMN_NAME))
                && Arrays.equals(current.getBlob(4), values.getAsByteArray(SERVER_CERT_COLUMN_NAME));
        boolean saved = unchanged || -1 != computerDb.insertWithOnConflict(
                COMPUTER_TABLE_NAME, null, values, SQLiteDatabase.CONFLICT_REPLACE);
        // Pair state isn't a database column. A new pairing may reuse the same row.
        if (saved && (details.pairState == com.limelight.nvstream.http.PairingManager.PairState.PAIRED
                || details.serverCert != null)) {
            com.limelight.profiles.DeviceStreamSettings.onPaired(app, details.uuid);
        }
        return saved;
    }

    private ComputerDetails getComputerFromCursor(Cursor c) {
        ComputerDetails details = new ComputerDetails();

        details.uuid = c.getString(0);
        details.name = c.getString(1);
        try {
            JSONObject addresses = new JSONObject(c.getString(2));
            details.localAddress = tupleFromJson(addresses, AddressFields.LOCAL);
            details.remoteAddress = tupleFromJson(addresses, AddressFields.REMOTE);
            details.manualAddress = tupleFromJson(addresses, AddressFields.MANUAL);
            details.ipv6Address = tupleFromJson(addresses, AddressFields.IPv6);
            details.easyTierAddress = tupleFromJson(addresses, AddressFields.EASYTIER);
        } catch (JSONException e) {
            throw new RuntimeException(e);
         }

        if (details.remoteAddress != null) {
            details.externalPort = details.remoteAddress.port;
        }
        else {
            details.externalPort = NvHTTP.DEFAULT_HTTP_PORT;
        }

        details.macAddress = c.getString(3);

        try {
            byte[] derCertData = c.getBlob(4);

            if (derCertData != null) {
                details.serverCert = (X509Certificate) CertificateFactory.getInstance("X.509")
                        .generateCertificate(new ByteArrayInputStream(derCertData));
            }
        } catch (CertificateException e) {
            e.printStackTrace();
        }

        details.state = ComputerDetails.State.UNKNOWN;

        return details;
    }

    public List<ComputerDetails> getAllComputers() {
        try (final Cursor c = computerDb.rawQuery("SELECT * FROM "+COMPUTER_TABLE_NAME, null)) {
            LinkedList<ComputerDetails> computerList = new LinkedList<>();
            while (c.moveToNext()) {
                computerList.add(getComputerFromCursor(c));
            }
            return computerList;
        }
    }

    public ComputerDetails getComputerByName(String name) {
        try (final Cursor c = computerDb.query(
                COMPUTER_TABLE_NAME, null, COMPUTER_NAME_COLUMN_NAME+"=?",
                new String[]{ name }, null, null, null)
        ) {
            if (!c.moveToFirst()) {
                return null;
            }

            return getComputerFromCursor(c);
        }
    }

    private Cursor queryByUuid(String uuid) {
        return computerDb.query(COMPUTER_TABLE_NAME, null, COMPUTER_UUID_COLUMN_NAME+"=?",
                new String[]{ uuid }, null, null, null);
    }

    public ComputerDetails getComputerByUUID(String uuid) {
        try (final Cursor c = queryByUuid(uuid)) {
            if (!c.moveToFirst()) {
                return null;
            }

            return getComputerFromCursor(c);
        }
    }
}
