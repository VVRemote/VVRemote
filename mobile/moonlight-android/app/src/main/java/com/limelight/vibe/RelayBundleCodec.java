package com.limelight.vibe;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.nio.charset.StandardCharsets;
import java.security.GeneralSecurityException;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;

import javax.crypto.Cipher;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.GCMParameterSpec;
import javax.crypto.spec.PBEKeySpec;
import javax.crypto.spec.SecretKeySpec;

/**
 * Cross-platform encrypted relay & mesh bundle codec (`vsp-relay://enc1/`).
 * Wire format matches Rust `vibe-quic-core::relay_bundle`, TypeScript `relayBundle.ts`,
 * and Apple `VVRelayBundle.swift`:
 *   PBKDF2-HMAC-SHA256 (210,000 iterations) + AES-256-GCM (12-byte nonce, 16-byte tag,
 *   AAD = "vsp-relay-bundle-enc1"), base64url without padding.
 */
public final class RelayBundleCodec {
    public static final String PREFIX = "vsp-relay://enc1/";
    public static final int VERSION = 1;
    private static final byte[] AAD = "vsp-relay-bundle-enc1".getBytes(StandardCharsets.UTF_8);
    private static final int PBKDF2_ITERATIONS = 210_000;
    private static final int SALT_LEN = 16;
    private static final int NONCE_LEN = 12;
    private static final int TAG_LEN = 16;
    private static final int KEY_BITS = 256;
    private static final char[] B64_ALPHABET =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_".toCharArray();

    private RelayBundleCodec() {}

    public static final class ServerPin {
        public final String name;
        public final String uri;
        public final String serverPubkeyHex;

        public ServerPin(String name, String uri, String serverPubkeyHex) {
            this.name = name;
            this.uri = uri;
            this.serverPubkeyHex = serverPubkeyHex;
        }
    }

    public static final class Payload {
        public final int v;
        public final String mesh;
        public final String room;
        public final String secret;
        public final List<String> peers;
        public final List<ServerPin> servers;

        public Payload(int v, String mesh, String room, String secret,
                       List<String> peers, List<ServerPin> servers) {
            this.v = v;
            this.mesh = mesh;
            this.room = room;
            this.secret = secret;
            this.peers = Collections.unmodifiableList(new ArrayList<>(peers));
            this.servers = Collections.unmodifiableList(new ArrayList<>(servers));
        }
    }

    public static boolean isValidServerPubkeyHex(String value) {
        if (value == null || value.length() != 64) return false;
        for (int i = 0; i < 64; i++) {
            char c = value.charAt(i);
            boolean hex = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
            if (!hex) return false;
        }
        return true;
    }

    public static String encode(Payload payload, String passphrase) {
        if (passphrase == null || passphrase.isEmpty()) {
            throw new IllegalArgumentException("empty passphrase");
        }
        if (payload.v != VERSION) {
            throw new IllegalArgumentException("unsupported bundle version");
        }
        byte[] salt = new byte[SALT_LEN];
        byte[] nonce = new byte[NONCE_LEN];
        SecureRandom rng = new SecureRandom();
        rng.nextBytes(salt);
        rng.nextBytes(nonce);
        return encodeWithSaltNonce(payload, passphrase, salt, nonce);
    }

    static String encodeWithSaltNonce(Payload payload, String passphrase, byte[] salt, byte[] nonce) {
        try {
            JSONObject obj = new JSONObject();
            obj.put("v", payload.v);
            if (payload.mesh != null) obj.put("mesh", payload.mesh);
            if (payload.room != null) obj.put("room", payload.room);
            if (payload.secret != null) obj.put("secret", payload.secret);
            JSONArray peersArr = new JSONArray();
            for (String p : payload.peers) peersArr.put(p);
            obj.put("peers", peersArr);
            if (!payload.servers.isEmpty()) {
                JSONArray srvArr = new JSONArray();
                for (ServerPin pin : payload.servers) {
                    if (pin.serverPubkeyHex != null && !isValidServerPubkeyHex(pin.serverPubkeyHex)) {
                        throw new IllegalArgumentException("invalid server_pubkey_hex");
                    }
                    JSONObject s = new JSONObject();
                    if (pin.name != null && !pin.name.isEmpty()) s.put("name", pin.name);
                    s.put("uri", pin.uri);
                    if (pin.serverPubkeyHex != null) s.put("server_pubkey_hex", pin.serverPubkeyHex);
                    srvArr.put(s);
                }
                obj.put("servers", srvArr);
            }
            byte[] plaintext = obj.toString().getBytes(StandardCharsets.UTF_8);
            byte[] key = deriveKey(passphrase, salt);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, new SecretKeySpec(key, "AES"), new GCMParameterSpec(TAG_LEN * 8, nonce));
            cipher.updateAAD(AAD);
            byte[] ciphertext = cipher.doFinal(plaintext);
            byte[] wire = new byte[SALT_LEN + NONCE_LEN + ciphertext.length];
            System.arraycopy(salt, 0, wire, 0, SALT_LEN);
            System.arraycopy(nonce, 0, wire, SALT_LEN, NONCE_LEN);
            System.arraycopy(ciphertext, 0, wire, SALT_LEN + NONCE_LEN, ciphertext.length);
            return PREFIX + base64UrlEncode(wire);
        } catch (GeneralSecurityException | JSONException e) {
            throw new IllegalArgumentException("relay bundle encode failed", e);
        }
    }

    public static Payload decode(String bundle, String passphrase) {
        if (bundle == null || !bundle.startsWith(PREFIX) || passphrase == null || passphrase.isEmpty()) {
            throw new IllegalArgumentException("invalid relay bundle or passphrase");
        }
        byte[] wire = base64UrlDecode(bundle.substring(PREFIX.length()));
        if (wire.length < SALT_LEN + NONCE_LEN + TAG_LEN) {
            throw new IllegalArgumentException("relay bundle too short");
        }
        byte[] salt = Arrays.copyOfRange(wire, 0, SALT_LEN);
        byte[] nonce = Arrays.copyOfRange(wire, SALT_LEN, SALT_LEN + NONCE_LEN);
        byte[] ciphertext = Arrays.copyOfRange(wire, SALT_LEN + NONCE_LEN, wire.length);
        try {
            byte[] key = deriveKey(passphrase, salt);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, new SecretKeySpec(key, "AES"), new GCMParameterSpec(TAG_LEN * 8, nonce));
            cipher.updateAAD(AAD);
            byte[] plaintext = cipher.doFinal(ciphertext);
            JSONObject obj = new JSONObject(new String(plaintext, StandardCharsets.UTF_8));
            int v = obj.optInt("v", -1);
            if (v != VERSION) throw new IllegalArgumentException("unsupported bundle version");
            String mesh = obj.isNull("mesh") ? null : obj.optString("mesh", null);
            String room = obj.isNull("room") ? null : obj.optString("room", null);
            String secret = obj.isNull("secret") ? null : obj.optString("secret", null);
            List<String> peers = new ArrayList<>();
            JSONArray peersArr = obj.optJSONArray("peers");
            if (peersArr != null) {
                for (int i = 0; i < peersArr.length(); i++) {
                    peers.add(peersArr.getString(i));
                }
            }
            List<ServerPin> servers = new ArrayList<>();
            JSONArray srvArr = obj.optJSONArray("servers");
            if (srvArr != null) {
                for (int i = 0; i < srvArr.length(); i++) {
                    JSONObject s = srvArr.getJSONObject(i);
                    String name = s.isNull("name") ? null : s.optString("name", null);
                    String uri = s.getString("uri");
                    String pubkey = s.isNull("server_pubkey_hex") ? null : s.optString("server_pubkey_hex", null);
                    if (pubkey != null && !isValidServerPubkeyHex(pubkey)) {
                        throw new IllegalArgumentException("invalid server_pubkey_hex");
                    }
                    servers.add(new ServerPin(name, uri, pubkey));
                }
            }
            return new Payload(v, mesh, room, secret, peers, servers);
        } catch (GeneralSecurityException | JSONException e) {
            throw new IllegalArgumentException("relay bundle decrypt failed", e);
        }
    }

    private static byte[] deriveKey(String passphrase, byte[] salt) throws GeneralSecurityException {
        PBEKeySpec spec = new PBEKeySpec(passphrase.toCharArray(), salt, PBKDF2_ITERATIONS, KEY_BITS);
        try {
            SecretKeyFactory factory = SecretKeyFactory.getInstance("PBKDF2WithHmacSHA256");
            return factory.generateSecret(spec).getEncoded();
        } finally {
            spec.clearPassword();
        }
    }

    static String base64UrlEncode(byte[] data) {
        StringBuilder out = new StringBuilder(((data.length + 2) / 3) * 4);
        int i = 0;
        while (i + 3 <= data.length) {
            int n = ((data[i] & 0xff) << 16) | ((data[i + 1] & 0xff) << 8) | (data[i + 2] & 0xff);
            out.append(B64_ALPHABET[(n >>> 18) & 0x3f])
               .append(B64_ALPHABET[(n >>> 12) & 0x3f])
               .append(B64_ALPHABET[(n >>> 6) & 0x3f])
               .append(B64_ALPHABET[n & 0x3f]);
            i += 3;
        }
        int rem = data.length - i;
        if (rem == 1) {
            int n = (data[i] & 0xff) << 16;
            out.append(B64_ALPHABET[(n >>> 18) & 0x3f]).append(B64_ALPHABET[(n >>> 12) & 0x3f]);
        } else if (rem == 2) {
            int n = ((data[i] & 0xff) << 16) | ((data[i + 1] & 0xff) << 8);
            out.append(B64_ALPHABET[(n >>> 18) & 0x3f])
               .append(B64_ALPHABET[(n >>> 12) & 0x3f])
               .append(B64_ALPHABET[(n >>> 6) & 0x3f]);
        }
        return out.toString();
    }

    static byte[] base64UrlDecode(String input) {
        int len = input.length();
        if (len % 4 == 1) throw new IllegalArgumentException("invalid base64url length");
        int outLen = (len / 4) * 3 + (len % 4 == 2 ? 1 : len % 4 == 3 ? 2 : 0);
        byte[] out = new byte[outLen];
        int pos = 0;
        int i = 0;
        while (i < len) {
            int c0 = decodeChar(input.charAt(i++));
            int c1 = decodeChar(input.charAt(i++));
            int c2 = i < len ? decodeChar(input.charAt(i++)) : -1;
            int c3 = i < len ? decodeChar(input.charAt(i++)) : -1;
            out[pos++] = (byte) ((c0 << 2) | (c1 >>> 4));
            if (c2 >= 0) out[pos++] = (byte) (((c1 & 0x0f) << 4) | (c2 >>> 2));
            if (c3 >= 0) out[pos++] = (byte) (((c2 & 0x03) << 6) | c3);
        }
        return out;
    }

    private static int decodeChar(char c) {
        if (c >= 'A' && c <= 'Z') return c - 'A';
        if (c >= 'a' && c <= 'z') return c - 'a' + 26;
        if (c >= '0' && c <= '9') return c - '0' + 52;
        if (c == '-') return 62;
        if (c == '_') return 63;
        throw new IllegalArgumentException("invalid base64url character");
    }
}
