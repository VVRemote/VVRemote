package com.limelight.vibe;

import android.app.Activity;
import android.content.Context;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.Toast;

import com.limelight.R;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.utils.VibeDialogs;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;

import static com.limelight.easytier.EasyTierConfig.*;

/** Parsed only by an explicit scan/paste action. Never pass room credentials to the pairing RPC. */
final class MeshInvitation {
    private static final AtomicBoolean JOINING = new AtomicBoolean();
    private static final String[] SETTINGS = { KEY_ENABLED, KEY_NETWORK_NAME, KEY_NETWORK_SECRET,
            KEY_USE_PUBLIC_SERVER, KEY_PEER_URLS, KEY_SERVER_RELAY_RULES };
    final String ip, room, secret, request;
    final List<String> servers;
    final List<RelayBundleCodec.ServerPin> serverPins;

    private MeshInvitation(String ip, String room, String secret, List<String> servers,
                           List<RelayBundleCodec.ServerPin> serverPins, String request) {
        this.ip = ip;
        this.room = room;
        this.secret = secret;
        this.servers = servers;
        this.serverPins = serverPins;
        this.request = request;
    }

    private static String field(Uri uri, String name, int limit) {
        List<String> values = uri.getQueryParameters(name);
        if (values.size() != 1) throw new IllegalArgumentException();
        // Use getQueryParameter for application/x-www-form-urlencoded '+' handling.
        String s = uri.getQueryParameter(name);
        if (s == null || s.length() > limit || s.matches("(?s).*\\p{Cntrl}.*")) throw new IllegalArgumentException();
        return s;
    }

    static MeshInvitation parse(String raw) {
        return parse(raw, null);
    }

    static MeshInvitation parse(String raw, String passphrase) {
        if (raw.length() > 8192) throw new IllegalArgumentException();
        Uri uri = Uri.parse(raw.trim());
        if (!uri.isHierarchical()) throw new IllegalArgumentException();
        java.util.Set<String> names = uri.getQueryParameterNames();
        boolean hasBundle = names.contains("bundle");
        boolean hasLegacy = names.contains("mesh") || names.contains("room")
                || names.contains("secret") || names.contains("peers");
        if (!hasBundle && !hasLegacy) return null;
        if (hasBundle && hasLegacy) throw new IllegalArgumentException();
        if (!"vsp".equals(uri.getScheme()) || !"pair".equals(uri.getAuthority()) || uri.getFragment() != null)
            throw new IllegalArgumentException();
        String host = field(uri, "host", 300);
        int port = VibeNetworkPolicy.parseExplicitPort(host);
        String fp = field(uri, "fp", 64), token = field(uri, "token", 32);
        if (port < 1 || !VibeEd25519IdentityManager.isValidHex64(fp) || !token.matches("[a-fA-F0-9]{32}"))
            throw new IllegalArgumentException();

        final String ip, room, secret;
        final List<String> rawPeers;
        final List<RelayBundleCodec.ServerPin> serverPins;
        if (hasBundle) {
            String bundle = field(uri, "bundle", 4096);
            RelayBundleCodec.Payload decoded = RelayBundleCodec.decode(bundle, passphrase);
            ip = decoded.mesh == null ? "" : decoded.mesh;
            room = decoded.room == null ? "" : decoded.room.trim();
            secret = decoded.secret == null ? "" : decoded.secret;
            rawPeers = decoded.peers;
            serverPins = decoded.servers;
        } else {
            ip = field(uri, "mesh", 15);
            room = field(uri, "room", 128).trim();
            secret = field(uri, "secret", 512);
            rawPeers = java.util.Arrays.asList(field(uri, "peers", 1400).split(",", -1));
            serverPins = java.util.Collections.emptyList();
        }
        if (room.isEmpty() || room.length() > 128 || secret.length() > 512
                || room.matches("(?s).*\\p{Cntrl}.*") || secret.matches("(?s).*\\p{Cntrl}.*")
                || !ip.equals(EasyTierInputNormalizer.normalizeUnicastIpv4(ip))
                || !(ip.startsWith("10.144.") || ip.startsWith("10.126."))) throw new IllegalArgumentException();
        if (rawPeers.isEmpty() || rawPeers.size() > 8) throw new IllegalArgumentException();
        List<String> servers = new ArrayList<>();
        for (String entry : rawPeers) {
            String value = entry.trim();
            if (value.isEmpty() || !value.contains("://") || value.matches(".*[\\s@#?\\\\].*"))
                throw new IllegalArgumentException();
            String server = EasyTierInputNormalizer.normalizeSinglePeerUri(value, DEFAULT_PROTOCOL);
            if (server == null || server.isEmpty()) throw new IllegalArgumentException();
            servers.add(server);
        }
        String request = new Uri.Builder().scheme("vsp").authority("pair")
                .appendQueryParameter("host", ip + ":" + port)
                .appendQueryParameter("fp", fp).appendQueryParameter("token", token).build().toString();
        return new MeshInvitation(ip, room, secret, servers, serverPins, request);
    }

    boolean matches(EasyTierConfig old) {
        return old.enabled && old.networkName.equals(room) && old.networkSecret.equals(secret)
                && old.resolvedPeerUrls().equals(servers);
    }

    private String invitationRules() {
        Map<String, Boolean> rules = new java.util.LinkedHashMap<>();
        for (String server : servers) rules.put(server, false);
        return serializeServerRelayRules(rules);
    }

    void write(SharedPreferences prefs) {
        prefs.edit().putBoolean(KEY_ENABLED, true).putString(KEY_NETWORK_NAME, room)
                .putString(KEY_NETWORK_SECRET, secret).putBoolean(KEY_USE_PUBLIC_SERVER, false)
                .putString(KEY_SERVER_RELAY_RULES, invitationRules())
                .putString(KEY_PEER_URLS, android.text.TextUtils.join("\n", servers)).apply();
        EasyTierConfig.invalidateCache();
    }

    boolean restore(SharedPreferences prefs, Map<String, ?> old) {
        if (!prefs.getBoolean(KEY_ENABLED, false) || !room.equals(prefs.getString(KEY_NETWORK_NAME, ""))
                || !secret.equals(prefs.getString(KEY_NETWORK_SECRET, ""))
                || !invitationRules().equals(prefs.getString(KEY_SERVER_RELAY_RULES, ""))
                || prefs.getBoolean(KEY_USE_PUBLIC_SERVER, false)
                || !android.text.TextUtils.join("\n", servers).equals(prefs.getString(KEY_PEER_URLS, ""))) return false;
        SharedPreferences.Editor editor = prefs.edit();
        for (String key : SETTINGS) {
            Object v = old.get(key);
            if (v instanceof String) editor.putString(key, (String) v);
            else if (v instanceof Boolean) editor.putBoolean(key, (Boolean) v);
            else editor.remove(key);
        }
        editor.apply();
        EasyTierConfig.invalidateCache();
        return true;
    }

    private boolean accept(Activity activity) {
        CountDownLatch done = new CountDownLatch(1);
        AtomicBoolean consent = new AtomicBoolean();
        activity.runOnUiThread(() -> {
            if (activity.isFinishing() || activity.isDestroyed()) { done.countDown(); return; }
            VibeDialogs.builder(activity).setTitle(R.string.vv_join_and_pair)
                    .setMessage(activity.getString(R.string.vv_join_invite, room))
                    .setPositiveButton(R.string.vv_join_and_pair, (dlg, which) -> consent.set(true))
                    .setNegativeButton(android.R.string.cancel, null)
                    .setOnDismissListener(dlg -> done.countDown()).show();
        });
        try { return done.await(60, TimeUnit.SECONDS) && consent.get(); }
        catch (InterruptedException e) { Thread.currentThread().interrupt(); return false; }
    }

    static VibeEd25519IdentityManager.ParsedEnrollmentUri enroll(
            Context context, String raw, VibeEd25519IdentityManager id) {
        long started = android.os.SystemClock.elapsedRealtime();
        try {
            MeshInvitation invite = parse(raw);
            VibeEd25519IdentityManager.ParsedEnrollmentUri result =
                    invite == null ? id.enrollWithUri(raw.trim(), VibeProtocolConstants.PERM_ALL_DEFAULT)
                    : invite.pair(context, id);
            EnrollmentFailure.logResult("invitation", null, started);
            return result;
        } catch (RuntimeException failed) {
            EnrollmentFailure.logResult("invitation", failed, started);
            throw failed;
        } finally {
            id.releaseNativeHandle();
        }
    }

    private VibeEd25519IdentityManager.ParsedEnrollmentUri pair(Context context, VibeEd25519IdentityManager id) {
        if (!(context instanceof Activity) || Looper.myLooper() == Looper.getMainLooper()
                || !JOINING.compareAndSet(false, true)) throw new EnrollmentFailure(R.string.vv_pair_busy);
        Activity activity = (Activity) context;
        try {
            EasyTierController controller = EasyTierController.getInstance(context);
            SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            Map<String, ?> previous = prefs.getAll();
            boolean change = !matches(controller.getConfig());
            if (change && !accept(activity)) throw new EnrollmentFailure(android.R.string.cancel);
            boolean success = false;
            try {
                if (change) {
                    write(prefs);
                    controller.resetDiscoveredPeerCache();
                }
                activity.runOnUiThread(() -> Toast.makeText(activity, R.string.vv_joining_network, Toast.LENGTH_SHORT).show());
                controller.reconcileBlocking(change);
                long end = SystemClock.elapsedRealtime() + 20000;
                while (!Thread.currentThread().isInterrupted() && !activity.isFinishing() && !activity.isDestroyed()
                        && SystemClock.elapsedRealtime() < end) {
                    if (controller.queryNetworkSnapshotForDiagnostics().routeCost(ip) > 0
                            && !controller.isLocalEasyTierVirtualIp(ip)) {
                        VibeEd25519IdentityManager.ParsedEnrollmentUri verified =
                                id.enrollWithUri(request, VibeProtocolConstants.PERM_ALL_DEFAULT);
                        success = true;
                        return verified;
                    }
                    SystemClock.sleep(300);
                }
                throw new EnrollmentFailure(R.string.vv_pair_unreachable);
            } finally {
                if (!success && change && restore(prefs, previous)) {
                    controller.resetDiscoveredPeerCache();
                    controller.syncAsync(true);
                }
            }
        } finally { JOINING.set(false); }
    }
}
