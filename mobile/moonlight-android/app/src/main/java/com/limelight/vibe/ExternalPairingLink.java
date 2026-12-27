package com.limelight.vibe;

import android.content.Context;
import android.net.Uri;

import androidx.lifecycle.ViewModel;

import com.limelight.R;

import java.net.URI;

/** Holds one unapproved link in memory across configuration changes. Never save it in a Bundle. */
public final class ExternalPairingLink extends ViewModel {
    private String pending;
    private String address;
    private String fingerprint;
    private boolean mesh;

    /** Parse locally. Do not create an identity, bind a service, resolve DNS or import a room here. */
    public boolean prepare(Uri data) {
        pending = null;
        try {
            String raw = data.toString();
            if (raw.length() > 8192 || !"vsp".equals(data.getScheme()) || !data.isHierarchical()
                    || !"pair".equals(data.getEncodedAuthority()) || !"".equals(data.getEncodedPath())
                    || data.getFragment() != null || data.getEncodedQuery() == null) return false;

            // Require an unambiguous set of fields for both Android and the native parser.
            int fields = data.getEncodedQuery().split("&", -1).length;
            if (fields != data.getQueryParameterNames().size()) return false;
            MeshInvitation invitation = MeshInvitation.parse(raw);
            mesh = invitation != null;
            if (fields != (mesh ? 7 : 3)) return false;
            VibeEd25519IdentityManager.ParsedEnrollmentUri target =
                    VibeEd25519IdentityManager.parseEnrollmentUri(mesh ? invitation.request : raw);
            String endpoint = target.hostAddress;
            if (endpoint.length() > 300 || !endpoint.matches("[A-Za-z0-9.\\[\\]:-]+")) return false;
            URI socket = URI.create("vsp://" + endpoint);
            if (socket.getHost() == null || socket.getPort() < 1 || socket.getPort() > 65535) return false;

            address = endpoint;
            // Match the abbreviated public fingerprint shown by the desktop host.
            String key = target.pinnedServerPubKeyHex;
            fingerprint = key.substring(0, 8) + " · " + key.substring(8, 16) + " … " + key.substring(56);
            pending = raw;
            return true;
        } catch (IllegalArgumentException invalid) {
            // Parser exception text may contain parts of the invitation.
            return false;
        }
    }

    public boolean isPending() {
        return pending != null;
    }

    public String message(Context context) {
        return context.getString(mesh ? R.string.vv_external_mesh_pair : R.string.vv_external_pair,
                address, fingerprint);
    }

    public String take() {
        String request = pending;
        pending = null;
        return request;
    }
}
