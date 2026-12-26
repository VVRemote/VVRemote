package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;
import android.text.Editable;
import android.text.TextWatcher;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.R;
import com.limelight.ui.sidebar.PillSwitchView;
import com.limelight.utils.VibeDialogs;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;

import static com.limelight.easytier.EasyTierConfig.*;

/** The catalog is local. Only active addresses and their grants enter the native pipe. */
final class MeshServerRows {
    static final String KEY = "et_saved_servers";
    static final class Row {
        String id = UUID.randomUUID().toString();
        String uri = "", name = "";
        boolean enabled = true, allowRelay;
        String display() { return name.isEmpty() ? EasyTierTextSanitizer.redactUriUserInfo(uri) : name; }
    }

    static List<Row> load(Context context, EasyTierConfig config) {
        Map<String, Row> rows = new LinkedHashMap<>();
        String raw = context.getSharedPreferences(PREFS_NAME,Context.MODE_PRIVATE).getString(KEY, "[]");
        try {
            for (JsonElement item : JsonParser.parseString(raw).getAsJsonArray()) {
                JsonObject entry = item.getAsJsonObject();
                String uri = entry.get("uri").getAsString();
                if (uri.isEmpty() || isOfficialServer(uri)) continue;
                Row row = new Row();
                row.uri = uri;
                row.id = entry.get("id").getAsString();
                row.name = entry.get("name").getAsString();
                row.allowRelay = entry.get("allowRelay").getAsBoolean();
                row.enabled = false;
                rows.put(row.uri, row);
            }
        } catch (RuntimeException invalid) {
            // Always recover the active configuration independently of display metadata.
            rows.clear();
        }
        for (String uri : config.resolvedPeerUrls()) {
            if (isOfficialServer(uri)) continue;
            Row row = rows.get(uri);
            if (row == null) row = new Row();
            row.uri = uri;
            row.enabled = true;
            row.allowRelay = config.isRelayAllowedForServer(uri);
            rows.put(uri,row);
        }
        return new ArrayList<>(rows.values());
    }

    private static String key(String uri) {
        String value = uri.endsWith("/") ? uri.substring(0, uri.length()-1) : uri;
        return isOfficialServer(value) ? DEFAULT_PUBLIC_SERVER : value;
    }

    static String status(Context context, EasyTierPeerInspector.NetworkSnapshot snap, String uri, boolean enabled) {
        return describe(context, snap, uri, enabled, false, false);
    }

    static String describe(Context context, EasyTierPeerInspector.NetworkSnapshot snap, String uri,
                           boolean enabled, boolean single, boolean compact) {
        if (!enabled) return context.getString(R.string.mesh_server_off);
        if (snap == null || !snap.running)
            return compact ? "—" : context.getString(R.string.vibe_mesh_status_disabled);
        Long us = snap.serverRttUs.get(key(uri));
        double ms = us != null ? us / 1000.0 :
                single && snap.bootstrapConnected && snap.serverRttUs.isEmpty() ? snap.bootstrapRttMs : -1;
        if (ms > 0 && ms < 0.05) return context.getString(R.string.mesh_server_rtt_submillisecond);
        if (ms > 0) return context.getString(compact ? R.string.mesh_server_rtt_short :
                R.string.mesh_server_latency, ms);
        if (compact) return "—";
        return context.getString(us == null ? R.string.mesh_server_disconnected : R.string.mesh_server_active);
    }

    static void updateDialog(AlertDialog dialog, EasyTierPeerInspector.NetworkSnapshot snap) {
        if (dialog == null || !dialog.isShowing()) return;
        View list = dialog.findViewById(R.id.etModalServerRowsContainer);
        if (list != null && list.getTag() instanceof MeshServerRows) {
            ((MeshServerRows) list.getTag()).refresh(snap);
        }
    }

    final List<Row> rows;
    private final Context context;
    private final LinearLayout parent;
    private final java.util.function.Consumer<MeshServerRows> onChange;
    private AlertDialog editor;
    private final PillSwitchView official;
    private final TextView officialState;
    private final String singleActive;
    private EasyTierPeerInspector.NetworkSnapshot current;

    private String compactStatus(String uri, boolean enabled) {
        return describe(context, current, uri, enabled, key(uri).equals(singleActive), true);
    }

    void refresh(EasyTierPeerInspector.NetworkSnapshot snapshot) {
        current = snapshot;
        officialState.setText(compactStatus(DEFAULT_PUBLIC_SERVER, official.isChecked()));
        for (int i=0; i<rows.size(); i++) {
            Row row = rows.get(i);
            TextView state = parent.getChildAt(i).findViewById(R.id.meshServerState);
            state.setText(compactStatus(row.uri, row.enabled));
        }
    }


    MeshServerRows(View root, EasyTierConfig config, java.util.function.Consumer<MeshServerRows> onChange) {
        parent=root.findViewById(R.id.etModalServerRowsContainer);
        parent.setTag(this);
        context=parent.getContext();
        this.onChange=onChange;
        official=root.findViewById(R.id.etOfficialServerToggle);
        officialState=root.findViewById(R.id.etOfficialServerState);
        List<String> active=config.resolvedPeerUrls();
        singleActive=active.size()==1 ? key(active.get(0)) : null;
        rows=load(context,config);
        current=config.enabled ? EasyTierController.getInstance(context).currentRoutes() : null;
        render();
        official.setOnCheckedChangeListener((view,on) -> {
            officialState.setText(compactStatus(DEFAULT_PUBLIC_SERVER, on));
            onChange.accept(this);
        });
    }

    boolean anyEnabled() {
        for (Row r : rows) if (r.enabled) return true;
        return false;
    }

    void save(SharedPreferences.Editor changes) {
        JsonArray all = new JsonArray();
        for (Row r : rows) {
            JsonObject item = new JsonObject();
            item.addProperty("id",r.id);
            item.addProperty("name",r.name);
            item.addProperty("uri",r.uri);
            item.addProperty("enabled",r.enabled);
            item.addProperty("allowRelay",r.allowRelay);
            all.add(item);
        }
        changes.putString(KEY,all.toString());
    }

    private void render() {
        parent.removeAllViews();
        for (Row r:rows) {
            View v=LayoutInflater.from(context).inflate(R.layout.item_mesh_server,parent,false);
            ((TextView)v.findViewById(R.id.meshServerTitle)).setText(r.display());
            TextView url=v.findViewById(R.id.meshServerAddress);
            url.setText(EasyTierTextSanitizer.redactUriUserInfo(r.uri));
            url.setVisibility(r.name.isEmpty()? View.GONE:View.VISIBLE);
            PillSwitchView toggle=v.findViewById(R.id.meshServerEnabled);
            toggle.setContentDescription(context.getString(R.string.mesh_server_toggle,r.display()));
            toggle.setChecked(r.enabled,false);
            toggle.setOnCheckedChangeListener((view,on)->{ r.enabled=on; refresh(current); onChange.accept(this); });
            v.findViewById(R.id.meshServerEdit).setOnClickListener(btn->edit(r));
            parent.addView(v);
        }
        refresh(current);
    }

    void dismiss() {
        if (editor!=null) editor.dismiss();
    }

    void edit(Row old) {
        dismiss();
        View content=LayoutInflater.from(context).inflate(R.layout.item_easytier_server_row,null,false);
        EditText name=content.findViewById(R.id.etServerNameInput);
        EditText input=content.findViewById(R.id.etServerUriInput);
        View relayRow=content.findViewById(R.id.etServerRelayRow);
        PillSwitchView toggle=content.findViewById(R.id.etServerAllowRelaySwitch);
        Row row = old==null ? new Row() : old;
        name.setText(row.name);
        toggle.setChecked(row.allowRelay,false);
        toggle.setEnabled(row.enabled);
        relayRow.setEnabled(row.enabled);
        relayRow.setOnClickListener(v->{if(row.enabled) toggle.setChecked(!toggle.isChecked(),true);});
        input.addTextChangedListener(new TextWatcher() {
            public void beforeTextChanged(CharSequence s,int start,int count,int after) {}
            public void onTextChanged(CharSequence s,int start,int before,int count) {}
            public void afterTextChanged(Editable text) {
                String uri=single(text.toString());
                int error=error(uri,old);
                relayRow.setVisibility(error==0 ? View.VISIBLE:View.GONE);
                if (!row.uri.equals(uri)) toggle.setChecked(false,false);
                input.setError(error!=0&&!text.toString().trim().isEmpty()?context.getString(error):null);
            }
        });
        input.setText(row.uri);
        var builder=VibeDialogs.builder(context)
                .setTitle(old==null?R.string.vibe_mesh_modal_add_server:R.string.mesh_server_edit_title)
                .setView(content).setNegativeButton(android.R.string.cancel,null)
                .setPositiveButton(R.string.vibe_mesh_save,null);
        if(old!=null) builder.setNeutralButton(R.string.vibe_mesh_remove_server,(d,w)->{
            rows.remove(old);render();onChange.accept(this);
        });
        editor=builder.create();
        editor.show();
        editor.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v->{
            String uri=single(input.getText().toString());
            int error=error(uri,old);
            if(error!=0){input.setError(context.getString(error));input.requestFocus();return;}
            row.name=name.getText().toString().trim();
            row.uri=uri;
            row.allowRelay=toggle.isChecked();
            if(old==null) rows.add(row);
            editor.dismiss();render();onChange.accept(this);
        });
    }

    private static String single(String raw) {
        List<String> uris = EasyTierInputNormalizer.normalizePeerUriList(raw,DEFAULT_PROTOCOL);
        return uris.size()==1 && !raw.trim().matches(".*[\\s,;].*") ? uris.get(0) : "";
    }

    private int error(String uri,Row current) {
        if (uri.isEmpty()) return R.string.mesh_server_new_address;
        if (isOfficialServer(uri)) return R.string.mesh_official_duplicate;
        for(Row other:rows) if(other!=current && other.uri.equals(uri)) return R.string.mesh_server_duplicate;
        return 0;
    }
}
