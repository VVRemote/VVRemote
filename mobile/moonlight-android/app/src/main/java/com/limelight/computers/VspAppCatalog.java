package com.limelight.computers;

import android.content.Context;
import android.util.Xml;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeQuicNativeBridge;
import org.json.JSONArray;
import org.json.JSONObject;
import org.xmlpull.v1.XmlSerializer;
import java.io.StringWriter;
import java.util.HashSet;
import java.util.LinkedHashSet;

/** Read the published catalog without acquiring or replacing a media session. */
final class VspAppCatalog {
    final String xml;
    final int running;

    private VspAppCatalog(String xml, int running) {
        this.xml = xml;
        this.running = running;
    }

    static VspAppCatalog parse(String raw) throws Exception {
        JSONObject snapshot = new JSONObject(raw);
        JSONArray apps = snapshot.getJSONArray("apps");
        StringWriter out = new StringWriter();
        XmlSerializer writer = Xml.newSerializer();
        writer.setOutput(out);
        writer.startTag(null, "root").attribute(null, "status_code", "200");
        HashSet<Integer> seen = new HashSet<>();
        for (int i = 0; i < apps.length(); i++) {
            JSONObject app = apps.getJSONObject(i);
            int id = app.getInt("id");
            if (id <= 0 || !seen.add(id)) continue;
            writer.startTag(null, "App");
            writer.startTag(null, "AppTitle").text(app.getString("title")).endTag(null, "AppTitle");
            writer.startTag(null, "ID").text(Integer.toString(id)).endTag(null, "ID");
            writer.startTag(null, "UUID").text(app.optString("uuid")).endTag(null, "UUID");
            writer.startTag(null, "IsHdrSupported").text(app.optBoolean("hdr") ? "1" : "0")
                    .endTag(null, "IsHdrSupported");
            writer.endTag(null, "App");
        }
        writer.endTag(null, "root");
        writer.flush();
        return new VspAppCatalog(out.toString(), snapshot.optInt("running"));
    }

    static VspAppCatalog fetch(Context context, ComputerDetails computer) {
        if (!VibeQuicNativeBridge.isNativeLoaded()) return null;
        VibeEd25519IdentityManager identities = new VibeEd25519IdentityManager(context);
        try {
            LinkedHashSet<String> endpoints = new LinkedHashSet<>();
            String key = null;
            for (ComputerDetails.AddressTuple address : new ComputerDetails.AddressTuple[]{
                    computer.localAddress, computer.activeAddress, computer.easyTierAddress,
                    computer.manualAddress, computer.ipv6Address, computer.remoteAddress}) {
                if (address == null) continue;
                VibeEd25519IdentityManager.PinnedHostRecord pin =
                        identities.findPinnedHostForSession(address.address, address.port, computer.uuid);
                if (pin == null || !VibeEd25519IdentityManager.isValidHex64(pin.serverPubKeyHex)) continue;
                if (key == null) key = pin.serverPubKeyHex;
                if (!key.equalsIgnoreCase(pin.serverPubKeyHex)) continue;
                String ep = VibeNetworkPolicy.resolveVspQuicEndpoint(address.address, address.port, null);
                if (!ep.isEmpty()) endpoints.add(ep);
            }
            if (key == null || endpoints.isEmpty()) return null;
            long id = identities.getActiveNativeIdentityHandle();
            if (id <= 0) return null;
            for (String ep : endpoints) {
                if (Thread.currentThread().isInterrupted()) break;
                String raw = VibeQuicNativeBridge.nativeQueryApps(ep, id, key);
                if (raw != null) return parse(raw);
            }
        } catch (Exception ignored) {
            // Retain the last complete catalog during route changes.
        } finally {
            identities.releaseNativeHandle();
        }
        return null;
    }
}
