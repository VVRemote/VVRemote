package com.limelight.easytier;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.AdapterView;
import android.widget.ArrayAdapter;
import android.widget.ImageView;
import android.widget.Spinner;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.content.ContextCompat;
import androidx.fragment.app.DialogFragment;
import androidx.preference.Preference;
import androidx.preference.PreferenceFragmentCompat;

import com.limelight.PcView;
import com.limelight.R;
import com.limelight.diagnostics.DiagnosticDialogHelper;
import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.DiagnosticReportBuilder;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.diagnostics.StartupCircuitBreaker;
import com.limelight.preferences.StreamSettings;
import com.limelight.ui.sidebar.PillSwitchView;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;

import java.util.EnumSet;
import java.util.List;
import java.util.Locale;

/**
 * Stitch {@code easytier/code.html} ("组网中心") dashboard & live Route A+ zero-TUN mesh manager.
 */
public class EasyTierSettingsActivity extends AppCompatActivity
        implements EasyTierController.StateListener {

    private final Handler refreshHandler = new Handler(Looper.getMainLooper());
    private boolean suppressPolicySpinnerCallback = false;
    @Nullable
    private AlertDialog activeDialog;

    private final Runnable periodicRefresh = new Runnable() {
        @Override
        public void run() {
            if (!DiagnosticDialogHelper.isActivityDead(EasyTierSettingsActivity.this)) {
                refreshDashboardAsync(false);
                if (EasyTierController.getInstance(EasyTierSettingsActivity.this)
                        .getConfig().isReadyToStart()) {
                    refreshHandler.postDelayed(this, 2500L);
                }
            }
        }
    };

    @Override
    protected void onCreate(@Nullable Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);
        setContentView(R.layout.activity_easytier_mesh);
        UiHelper.notifyNewRootView(this);
        UiHelper.wireStandardHeaderActions(this);
        UiHelper.applyResponsiveLandscapeContainerRes(
                this,
                findViewById(R.id.etResponsiveContainer),
                R.dimen.vibe_settings_max_width
        );

        if (StartupCircuitBreaker.consumeTripToastOnce(this)) {
            Toast.makeText(
                    this,
                    getString(R.string.easytier_circuit_tripped_toast,
                            StartupCircuitBreaker.getLastTripReason(this)),
                    Toast.LENGTH_LONG
            ).show();
        }

        wireDashboardInteractions();
        VibeMotionHelper.animateTabArrival(this, R.id.vibeNavTabMesh, findViewById(R.id.etResponsiveContainer));
    }

    @Override
    public void onBackPressed() {
        super.onBackPressed();
        VibeMotionHelper.applyTabFinishTransition(this);
    }

    private void wireDashboardInteractions() {
        PillSwitchView masterSwitch = findViewById(R.id.etMasterSwitch);
        if (masterSwitch != null) {
            masterSwitch.setOnCheckedChangeListener((view, isChecked) -> {
                EasyTierConfig current = EasyTierConfig.read(this);
                if (isChecked && (current.networkName.isEmpty() || current.resolvedPeerUrls().isEmpty())) {
                    view.setChecked(false, true);
                    openAddOrJoinMeshModal();
                    return;
                }
                getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE)
                        .edit()
                        .putBoolean(EasyTierConfig.KEY_ENABLED, isChecked)
                        .apply();
                EasyTierConfig.invalidateCache();
                if (isChecked) {
                    StartupCircuitBreaker.clearTrippedFlag(this);
                    com.limelight.VibePcViewUiHelper.requestDevicePermissionsIfNeeded(this);
                }
                EasyTierController.getInstance(this).syncAsync(false);
                refreshDashboardAsync(false);
                refreshHandler.removeCallbacks(periodicRefresh);
                if (isChecked) {
                    refreshHandler.postDelayed(periodicRefresh, 2500L);
                }
            });
        }

        View addMeshBtn = findViewById(R.id.etAddMeshBtn);
        if (addMeshBtn != null) {
            addMeshBtn.setOnClickListener(v -> openAddOrJoinMeshModal());
        }

        Spinner policySpinner = findViewById(R.id.etPolicySpinner);
        if (policySpinner != null) {
            String[] labels = new String[]{
                    getString(R.string.vibe_mesh_policy_auto),
                    getString(R.string.vibe_mesh_policy_strict_p2p),
                    getString(R.string.vibe_mesh_policy_force_relay),
                    getString(R.string.vibe_mesh_policy_relay_once)
            };
            ArrayAdapter<String> adapter = new ArrayAdapter<>(
                    this, R.layout.vibe_spinner_item, labels);
            adapter.setDropDownViewResource(R.layout.vibe_spinner_dropdown_item);
            policySpinner.setAdapter(adapter);
            policySpinner.setEnabled(EasyTierController.getInstance(this).getConfig().hasRelayServer());
            policySpinner.setSelection(policyIndex(EasyTierController.getInstance(this)), false);
            policySpinner.setOnItemSelectedListener(new AdapterView.OnItemSelectedListener() {
                @Override
                public void onItemSelected(AdapterView<?> parent, View view, int position, long id) {
                    if (suppressPolicySpinnerCallback || position != parent.getSelectedItemPosition()
                            || position == policyIndex(EasyTierController.getInstance(EasyTierSettingsActivity.this))) {
                        return;
                    }
                    applyRoutingPolicySelection(position);
                }

                @Override
                public void onNothingSelected(AdapterView<?> parent) {
                }
            });
        }

        View reconnectBtn = findViewById(R.id.etReconnectBtn);
        if (reconnectBtn != null) {
            reconnectBtn.setOnClickListener(v -> triggerEngineRestart());
        }
        View speedTestBtn = findViewById(R.id.etSpeedTestBtn);
        if (speedTestBtn != null) {
            speedTestBtn.setOnClickListener(v -> refreshDashboardAsync(true));
        }

        View advBtn = findViewById(R.id.etAdvancedPrefsBtn);
        if (advBtn != null) {
            advBtn.setOnClickListener(v -> showAdvancedPreferencesSheet());
        }
        View logsBtn = findViewById(R.id.etLogsBtn);
        if (logsBtn != null) {
            logsBtn.setOnClickListener(v -> showDiagnosticLogsDialog());
        }

        View navDevices = findViewById(R.id.vibeNavTabDevices);
        if (navDevices != null) {
            navDevices.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(this, v, PcView.class));
        }
        View navMesh = findViewById(R.id.vibeNavTabMesh);
        if (navMesh != null) {
            navMesh.setOnClickListener(VibeMotionHelper::bounceMenuIcon);
        }
        View navSettings = findViewById(R.id.vibeNavTabSettings);
        if (navSettings != null) {
            navSettings.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(this, v, StreamSettings.class));
        }
    }

    private void openAddOrJoinMeshModal() {
        dismissActiveDialog();
        activeDialog = EasyTierMeshModalHelper.showAddOrJoinMeshModal(this, () -> {
            if (EasyTierConfig.read(this).isReadyToStart())
                com.limelight.VibePcViewUiHelper.requestDevicePermissionsIfNeeded(this);
            refreshDashboardAsync(false);
            refreshHandler.removeCallbacks(periodicRefresh);
            if (EasyTierConfig.read(this).enabled) refreshHandler.postDelayed(periodicRefresh, 2000L);
        });
    }

    private static int policyIndex(EasyTierController controller) {
        EasyTierConfig config = controller.getConfig();
        if (!config.hasRelayServer()) return EasyTierConfig.POLICY_STRICT_P2P;
        if (controller.isRelayOnlyOnce()) return 3;
        return config.transportPolicy;
    }

    private void applyRoutingPolicySelection(int index) {
        EasyTierController controller = EasyTierController.getInstance(this);
        EasyTierConfig config = controller.getConfig();
        if (!config.hasRelayServer() && index != EasyTierConfig.POLICY_STRICT_P2P) {
            Toast.makeText(this, R.string.vibe_mesh_relay_disabled, Toast.LENGTH_SHORT).show();
        } else if (index == 3) {
            controller.setRelayOnlyOnce(true);
        } else {
            getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE).edit()
                    .putInt(EasyTierConfig.KEY_TRANSPORT_POLICY, index)
                    .putBoolean(EasyTierConfig.KEY_STRICT_P2P_ONLY, index == EasyTierConfig.POLICY_STRICT_P2P)
                    .apply();
            EasyTierConfig.invalidateCache();
            if (controller.isRelayOnlyOnce()) controller.setRelayOnlyOnce(false);
            else controller.syncAsync(true);
        }
        refreshDashboardAsync(false);
    }

    private void showAdvancedPreferencesSheet() {
        if (getSupportFragmentManager().findFragmentByTag("et_adv_sheet") == null) {
            new AdvancedEasyTierPrefsDialogFragment()
                    .show(getSupportFragmentManager(), "et_adv_sheet");
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        if (UiHelper.recreateIfNightModeStale(this)) {
            return;
        }
        EasyTierController controller = EasyTierController.getInstance(this);
        controller.addStateListener(this);
        refreshDashboardAsync(false);
        refreshHandler.removeCallbacks(periodicRefresh);
        if (controller.getConfig().isReadyToStart()) {
            refreshHandler.postDelayed(periodicRefresh, 2500L);
        }
    }

    @Override
    protected void onPause() {
        refreshHandler.removeCallbacksAndMessages(null);
        EasyTierController.getInstance(this).removeStateListener(this);
        super.onPause();
    }

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (UiHelper.handleConfigurationChangedRes(
                this,
                newConfig,
                findViewById(R.id.etResponsiveContainer),
                R.dimen.vibe_settings_max_width
        )) {
            return;
        }
        recreate();
    }

    @Override
    protected void onDestroy() {
        dismissActiveDialog();
        super.onDestroy();
    }

    private void dismissActiveDialog() {
        if (activeDialog != null) {
            if (activeDialog.isShowing()) {
                activeDialog.dismiss();
            }
            activeDialog = null;
        }
    }

    @Override
    public void onEasyTierStateChanged() {
        runOnUiThread(() -> refreshDashboardAsync(false));
    }

    void refreshDashboardAsync(final boolean showProbeToast) {
        if (DiagnosticDialogHelper.isActivityDead(this)) {
            return;
        }
        final EasyTierController controller = EasyTierController.getInstance(this);
        final EasyTierConfig config = controller.getConfig();

        PillSwitchView masterSwitch = findViewById(R.id.etMasterSwitch);
        if (masterSwitch != null && masterSwitch.isChecked() != config.enabled) {
            masterSwitch.setChecked(config.enabled, false);
        }

        boolean editing = !config.networkName.isEmpty();
        ((TextView) findViewById(R.id.etMeshActionLabel)).setText(
                editing ? R.string.vibe_mesh_edit : R.string.vibe_mesh_btn_add_mesh);
        ((ImageView) findViewById(R.id.etMeshActionIcon)).setImageResource(
                editing ? R.drawable.ic_edit : R.drawable.ic_vibe_plus);
        findViewById(R.id.etReconnectBtn).setEnabled(config.enabled);
        findViewById(R.id.etReconnectBtn).setAlpha(config.enabled ? 1f : .45f);
        TextView netNameView = findViewById(R.id.etNetworkNameValue);
        if (netNameView != null) {
            netNameView.setText(config.networkName.isEmpty()
                    ? getString(R.string.vibe_mesh_field_not_configured)
                    : config.networkName);
        }

        Spinner policySpinner = findViewById(R.id.etPolicySpinner);
        if (policySpinner != null) {
            policySpinner.setEnabled(config.hasRelayServer());
            int desiredPos = policyIndex(controller);
            if (policySpinner.getSelectedItemPosition() != desiredPos) {
                suppressPolicySpinnerCallback = true;
                policySpinner.setSelection(desiredPos, false);
                suppressPolicySpinnerCallback = false;
            }
        }

        if (!config.enabled || !config.isReadyToStart()) {
            bindSnapshotToViews(config, controller, null, false);
            return;
        }

        controller.queryNetworkSnapshotAsync(snap -> {
            if (DiagnosticDialogHelper.isActivityDead(this)) {
                return;
            }
            bindSnapshotToViews(config, controller, snap, showProbeToast);
        });
    }

    private void bindSnapshotToViews(
            @NonNull EasyTierConfig config,
            @NonNull EasyTierController controller,
            @Nullable EasyTierPeerInspector.NetworkSnapshot snap,
            boolean showProbeToast
    ) {
        MeshServerRows.updateDialog(activeDialog, config.enabled ? snap : null);
        View masterCard = findViewById(R.id.etMasterCard);
        View iconWell = findViewById(R.id.etMasterIconWell);
        ImageView iconView = findViewById(R.id.etMasterIcon);
        TextView statusSubtitle = findViewById(R.id.etLiveStatusSubtitle);
        TextView natValue = findViewById(R.id.etNatTraversalValue);

        boolean hasPeer = snap != null && snap.running && !snap.peers.isEmpty();
        boolean connected = config.enabled && hasPeer;
        if (masterCard != null) {
            masterCard.setBackgroundResource(connected
                    ? R.drawable.vibe_bg_card_mesh_active
                    : R.drawable.vibe_bg_card_static);
        }
        if (iconWell != null && iconView != null) {
            iconWell.setBackgroundResource(connected
                    ? R.drawable.vibe_bg_icon_well_secondary
                    : (config.enabled ? R.drawable.vibe_bg_icon_well : R.drawable.vibe_bg_icon_well_neutral));
            iconView.setColorFilter(ContextCompat.getColor(this, connected
                    ? R.color.vibe_secondary
                    : (config.enabled ? R.color.vibe_primary : R.color.vibe_on_surface_variant)));
        }

        if (statusSubtitle != null) {
            if (!config.enabled) {
                if (StartupCircuitBreaker.wasRecentlyTripped(this)) {
                    statusSubtitle.setText(getString(R.string.easytier_circuit_tripped_toast,
                            StartupCircuitBreaker.getLastTripReason(this)));
                    statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_error));
                } else {
                    statusSubtitle.setText(R.string.vibe_mesh_status_disabled);
                    statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_on_surface_variant));
                }
            } else if (config.networkName.isEmpty()) {
                statusSubtitle.setText(R.string.vibe_mesh_status_need_room);
                statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_tertiary));
            } else if (connected) {
                String vip = !snap.localVirtualIpv4.isEmpty() ? snap.localVirtualIpv4 : config.hostname;
                statusSubtitle.setText(getString(R.string.vibe_mesh_status_connected_format, vip));
                statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_secondary));
            } else if (snap != null && snap.running && snap.bootstrapConnected) {
                statusSubtitle.setText(snap.routeSyncStalled ? R.string.mesh_sync_stalled
                        : snap.routeSyncPending ? R.string.mesh_sync_pending
                        : R.string.mesh_no_remote_device);
                statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_tertiary));
            } else if (snap != null && !snap.errorMsg.isEmpty()) {
                statusSubtitle.setText(snap.errorMsg);
                statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_error));
            } else {
                statusSubtitle.setText(R.string.vibe_mesh_status_connecting);
                statusSubtitle.setTextColor(ContextCompat.getColor(this, R.color.vibe_primary));
            }
        }

        if (natValue != null) {
            if (!config.enabled) {
                natValue.setText(R.string.vibe_mesh_nat_standby);
                natValue.setTextColor(ContextCompat.getColor(this, R.color.vibe_on_surface_variant));
            } else if (config.hasRelayServer() && (config.transportPolicy == EasyTierConfig.POLICY_FORCE_RELAY && !controller.isRelayOnlyOnce())) {
                natValue.setText(R.string.vibe_mesh_nat_relay_only);
                natValue.setTextColor(ContextCompat.getColor(this, R.color.vibe_tertiary));
            } else if (snap != null && !snap.stunNatType.isEmpty()) {
                natValue.setText(snap.stunNatType);
                natValue.setTextColor(ContextCompat.getColor(this, R.color.vibe_secondary));
            } else {
                natValue.setText(R.string.vibe_route_probing);
                natValue.setTextColor(ContextCompat.getColor(this, R.color.vibe_on_surface_variant));
            }
        }

        populateMeshNodesList(config, snap);
        if (showProbeToast && snap != null) {
            Toast.makeText(
                    this,
                    snap.routeSyncStalled ? getString(R.string.mesh_sync_stalled)
                            : snap.routeSyncPending ? getString(R.string.mesh_sync_pending)
                            : getString(R.string.vibe_mesh_probe_done_format, snap.peers.size()),
                    Toast.LENGTH_SHORT
            ).show();
        }
    }

    private void populateMeshNodesList(
            @NonNull EasyTierConfig config,
            @Nullable EasyTierPeerInspector.NetworkSnapshot snap
    ) {
        EasyTierMeshModalHelper.populateMeshNodesList(
                this,
                findViewById(R.id.etNodesListContainer),
                findViewById(R.id.etNodesCountLabel),
                config,
                snap,
                this::showPeersDiagnosticsDialogAsync,
                this::openAddOrJoinMeshModal
        );
    }

    void triggerEngineRestart() {
        if (!EasyTierConfig.read(this).enabled) {
            Toast.makeText(this, R.string.easytier_toast_enable_first, Toast.LENGTH_SHORT).show();
            return;
        }
        EasyTierController controller = EasyTierController.getInstance(this);
        StartupCircuitBreaker.clearTrippedFlag(this);
        controller.resetDiscoveredPeerCache();
        controller.syncAsync(true);
        Toast.makeText(this, R.string.easytier_toast_restarting, Toast.LENGTH_SHORT).show();
        refreshDashboardAsync(false);
    }

    void showPeersDiagnosticsDialogAsync() {
        final EasyTierController controller = EasyTierController.getInstance(this);
        controller.queryNetworkSnapshotAsync(snap -> {
            if (DiagnosticDialogHelper.isActivityDead(this)) {
                return;
            }
            String report = EasyTierDiagnosticContributor.buildPeersDialogReport(this, controller, snap);
            showScrollableTextDialog(getString(R.string.easytier_menu_view_peers), report, false);
        });
    }

    void showDiagnosticLogsDialog() {
        EasyTierLogBridge.drainNativeEvents();
        DiagnosticReportBuilder rb = new DiagnosticReportBuilder();
        rb.appendRecentLogs(
                getString(R.string.easytier_diag_logs_header),
                DiagnosticLogManager.getInstance(),
                EnumSet.of(LogSubsystem.EASYTIER, LogSubsystem.NET_HTTP, LogSubsystem.NVSTREAM),
                80
        );
        showScrollableTextDialog(getString(R.string.easytier_menu_view_logs), rb.build(), true);
    }

    private void showScrollableTextDialog(String title, final String content, boolean includeShare) {
        if (DiagnosticDialogHelper.isActivityDead(this)) {
            return;
        }
        dismissActiveDialog();
        activeDialog = DiagnosticDialogHelper.showScrollableReportDialog(this, title, content, includeShare);
    }

    /** Stitch modal wrapper hosting {@link EasyTierPreferenceFragment} for full Route A+ parameters. */
    public static class AdvancedEasyTierPrefsDialogFragment extends DialogFragment {
        @Nullable
        @Override
        public View onCreateView(
                @NonNull LayoutInflater inflater,
                @Nullable android.view.ViewGroup container,
                @Nullable Bundle savedInstanceState
        ) {
            View v = inflater.inflate(R.layout.dialog_easytier_advanced_prefs, container, false);
            v.findViewById(R.id.etAdvCloseBtn).setOnClickListener(btn -> dismissAllowingStateLoss());
            if (getChildFragmentManager().findFragmentById(R.id.etAdvancedPrefsContainer) == null) {
                getChildFragmentManager()
                        .beginTransaction()
                        .replace(R.id.etAdvancedPrefsContainer, new EasyTierPreferenceFragment())
                        .commit();
            }
            return v;
        }

        @Override
        public void onStart() {
            super.onStart();
            if (getDialog() != null && getDialog().getWindow() != null && getContext() != null) {
                getDialog().getWindow().setBackgroundDrawable(
                        new android.graphics.drawable.ColorDrawable(android.graphics.Color.TRANSPARENT));
                int w = Math.min(
                        getContext().getResources().getDisplayMetrics().widthPixels
                                - Math.round(UiHelper.dpToPx(getContext(), 24f)),
                        Math.round(UiHelper.dpToPx(getContext(), 520f))
                );
                getDialog().getWindow().setLayout(
                        Math.max(300, w),
                        android.view.ViewGroup.LayoutParams.WRAP_CONTENT
                );
            }
        }
    }

    /** Room membership and routing are edited only by the mesh dashboard. */
    public static class EasyTierPreferenceFragment extends PreferenceFragmentCompat
            implements SharedPreferences.OnSharedPreferenceChangeListener {
        private final Handler handler = new Handler(Looper.getMainLooper());
        private boolean pending;
        private final Runnable sync = () -> {
            pending = false;
            Context context = getContext();
            if (context != null) EasyTierController.getInstance(context).syncAsync(false);
        };

        @Override public void onCreatePreferences(@Nullable Bundle state, @Nullable String rootKey) {
            getPreferenceManager().setSharedPreferencesName(EasyTierConfig.PREFS_NAME);
            setPreferencesFromResource(R.xml.easytier_preferences, rootKey);
            Preference peers = findPreference("et_action_view_peers");
            if (peers != null) peers.setOnPreferenceClickListener(ignored -> {
                if (!(getActivity() instanceof EasyTierSettingsActivity)) return false;
                ((EasyTierSettingsActivity) getActivity()).showPeersDiagnosticsDialogAsync();
                return true;
            });
        }

        @Override public void onStart() {
            super.onStart();
            SharedPreferences prefs = getPreferenceManager().getSharedPreferences();
            if (prefs != null) prefs.registerOnSharedPreferenceChangeListener(this);
        }

        @Override public void onStop() {
            SharedPreferences prefs = getPreferenceManager().getSharedPreferences();
            if (prefs != null) prefs.unregisterOnSharedPreferenceChangeListener(this);
            handler.removeCallbacks(sync);
            if (pending) sync.run();
            super.onStop();
        }

        @Override public void onSharedPreferenceChanged(SharedPreferences prefs, @Nullable String key) {
            if (key == null || findPreference(key) == null) return;
            EasyTierConfig.invalidateCache();
            handler.removeCallbacks(sync);
            pending = true;
            handler.postDelayed(sync, 400L);
        }
    }
}
