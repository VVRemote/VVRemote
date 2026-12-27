package com.limelight.preferences;

import java.util.Objects;
import java.util.concurrent.LinkedBlockingQueue;

import com.limelight.AppView;
import com.limelight.Game;
import com.limelight.PcView;
import com.limelight.ShortcutTrampoline;
import com.limelight.computers.ComputerManagerService;
import com.limelight.R;
import com.limelight.LimeLog;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.Dialog;
import com.limelight.utils.NetHelper;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.VibeDialogs;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.ExternalPairingLink;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import androidx.appcompat.app.AlertDialog;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.res.Configuration;
import android.net.Uri;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.appcompat.app.AppCompatActivity;
import androidx.lifecycle.Lifecycle;
import androidx.lifecycle.ViewModelProvider;

public class AddComputerManually extends AppCompatActivity {
    private static final String STATE_EXTERNAL_PAIRING = "externalPairing";
    private ExternalPairingLink externalLink;
    private AlertDialog confirmation;
    private TextView hostText;
    private volatile ComputerManagerService.ComputerManagerBinder managerBinder;
    private final LinkedBlockingQueue<String> computersToAdd = new LinkedBlockingQueue<>();
    private Thread addThread;
    private final SafeServiceBinder<ComputerManagerService.ComputerManagerBinder> serviceBinder =
            new SafeServiceBinder<>(
                    ComputerManagerService.ComputerManagerBinder.class,
                    "AddComputerManually->ComputerManagerService",
                    new SafeServiceBinder.Listener<ComputerManagerService.ComputerManagerBinder>() {
                        @Override
                        public void onConnected(ComputerManagerService.ComputerManagerBinder binder) {
                            managerBinder = binder;
                            startAddThread();
                        }

                        @Override
                        public void onDisconnected() {
                            joinAddThread();
                            managerBinder = null;
                        }
                    }
            );

    private void doAddPc(String rawUserInput) throws InterruptedException {
        boolean wrongSiteLocal = false;
        boolean invalidInput = false;
        boolean success;
        int portTestResult;

        VibeProgressDialog dialog = VibeProgressDialog.show(this, getResources().getString(R.string.title_add_pc),
                getResources().getString(R.string.msg_add_pc), false);

        if (rawUserInput != null && rawUserInput.trim().toLowerCase().startsWith("vsp://")) {
            try {
                ComputerDetails paired = VibeHostDiscoveryBridge.enrollUriAndBuildComputer(this, rawUserInput.trim());
                ComputerManagerService.ComputerManagerBinder binder = managerBinder;
                if (binder != null) {
                    binder.upsertPairedVspComputer(paired);
                }
                dialog.dismiss();
                runOnUiThread(() -> {
                    Toast.makeText(AddComputerManually.this, R.string.vibe_pair_success, Toast.LENGTH_SHORT).show();
                    if (!isFinishing()) {
                        finish();
                    }
                });
            } catch (Exception e) {
                dialog.dismiss();
                int message = com.limelight.vibe.EnrollmentFailure.messageFor(e);
                if (externalLink != null && message == android.R.string.cancel) {
                    runOnUiThread(this::finish);
                    return;
                }
                Dialog.displayDialog(this, getString(R.string.conn_error_title),
                        getString(message), externalLink != null);
            }
            return;
        }

        final EasyTierInputNormalizer.ParsedHostEndpoint parsed =
                EasyTierInputNormalizer.parseHostEndpoint(rawUserInput, StreamPortProfile.DEFAULT_HTTP_PORT);
        boolean isEasyTierTarget = parsed != null && parsed.explicitEtScheme;
        try {
            ComputerDetails details = new ComputerDetails();
            ComputerManagerService.ComputerManagerBinder binder = managerBinder;
            EasyTierController etController = EasyTierController.getInstance(this);

            if (parsed != null && !parsed.host.isEmpty() && binder != null) {
                String host = parsed.host;
                int port = parsed.port;

                if (NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(host)
                        || etController.isLocalEasyTierVirtualIp(host)) {
                    LimeLog.warn(LogSubsystem.EASYTIER, "ADD_PC_SELF_LOOPBACK_REJECTED",
                            "Rejected manual host targeting local loopback or own EasyTier virtual IP: " + host);
                    success = false;
                    invalidInput = true;
                } else {
                    details.manualAddress = new ComputerDetails.AddressTuple(host, port);
                    etController.prepareManualComputer(
                            details, host, port, parsed.explicitEtScheme);
                    isEasyTierTarget = isEasyTierTarget || details.easyTierAddress != null;

                    success = binder.addComputerBlocking(details);
                    if (!success && details.easyTierAddress == null) {
                        wrongSiteLocal = NetHelper.isWrongSubnetSiteLocalIpv4(host);
                    }
                }
            } else {
                success = false;
                invalidInput = (parsed == null || parsed.host.isEmpty());
            }
        } catch (InterruptedException e) {
            dialog.dismiss();
            throw e;
        } catch (IllegalArgumentException e) {
            LimeLog.warn(LogSubsystem.NET_HTTP, "ADD_PC_INVALID_ARG",
                    "Invalid host input when adding computer manually", e);
            success = false;
            invalidInput = true;
        }

        if (!success && !wrongSiteLocal && !invalidInput) {
            String targetHost = parsed != null ? parsed.host : null;
            portTestResult = ServerHelper.runPortConnectivityTestIfPublicWan(
                    this,
                    targetHost,
                    isEasyTierTarget,
                    MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989);
        } else {
            portTestResult = MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;
        }

        dialog.dismiss();

        if (invalidInput) {
            Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), getResources().getString(R.string.addpc_unknown_host), false);
        } else if (wrongSiteLocal) {
            Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), getResources().getString(R.string.addpc_wrong_sitelocal), false);
        } else if (!success) {
            String dialogText;
            if (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0) {
                dialogText = getResources().getString(R.string.nettest_text_blocked);
            } else {
                dialogText = getResources().getString(R.string.addpc_fail);
            }
            Dialog.displayDialog(this, getResources().getString(R.string.conn_error_title), dialogText, false);
        } else {
            AddComputerManually.this.runOnUiThread(new Runnable() {
                @Override
                public void run() {
                    Toast.makeText(AddComputerManually.this, getResources().getString(R.string.addpc_success), Toast.LENGTH_LONG).show();

                    if (!isFinishing()) {
                        AddComputerManually.this.finish();
                    }

                    String pin = parsed != null ? parsed.getQueryParam("pin") : null;
                    String passphrase = parsed != null ? parsed.getQueryParam("passphrase") : null;
                    if (parsed != null && pin != null && passphrase != null) {
                        Intent intent = new Intent(AddComputerManually.this, PcView.class);
                        intent.setFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK | Intent.FLAG_ACTIVITY_NEW_TASK);
                        intent.putExtra("hostname", parsed.host);
                        intent.putExtra("port", parsed.port);
                        intent.putExtra("pin", pin);
                        intent.putExtra("passphrase", passphrase);

                        startActivity(intent);
                    }
                }
            });
        }
    }

    private void startAddThread() {
        addThread = new Thread() {
            @Override
            public void run() {
                while (!isInterrupted()) {
                    try {
                        String computer = computersToAdd.take();
                        doAddPc(computer);
                    } catch (InterruptedException e) {
                        return;
                    }
                }
            }
        };
        addThread.setName("UI - AddComputerManually");
        addThread.start();
    }

    private void joinAddThread() {
        if (addThread != null) {
            addThread.interrupt();

            try {
                addThread.join();
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }

            addThread = null;
        }
    }

    @Override
    protected void onStop() {
        super.onStop();

        Dialog.closeDialogs(this);
        VibeProgressDialog.dismissFor(this);
    }

    @Override
    protected void onDestroy() {
        dismissConfirmation();
        if (externalLink != null) computersToAdd.clear();
        joinAddThread();
        serviceBinder.unbind(this);
        managerBinder = null;
        super.onDestroy();
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        String action = getIntent().getAction();

        String server;
        String query;
        Uri data = getIntent().getData();
        boolean restoredLink = savedInstanceState != null && savedInstanceState.getBoolean(STATE_EXTERNAL_PAIRING);
        if (restoredLink || (data != null && "vsp".equalsIgnoreCase(data.getScheme()))) {
            UiHelper.setLocale(this);
            getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN);
            showExternalConfirmation(getIntent(), restoredLink);
            return;
        }
        if (Intent.ACTION_VIEW.equals(action) && data != null) {
            if (!"art".equalsIgnoreCase(data.getScheme()) || !data.isHierarchical()) {
                finish();
                return;
            }
            int port = data.getPort();

            if (port == -1) {
                String urlAction = data.getHost();
                if (Objects.equals(urlAction, "launch")) {
                    String hostUUID = data.getQueryParameter("host_uuid");
                    String hostName = data.getQueryParameter("host_name");
                    String appUUID = data.getQueryParameter("app_uuid");
                    String appName = data.getQueryParameter("app_name");
                    String appID = data.getQueryParameter("app_id");

                    Intent intent = new Intent(AddComputerManually.this, ShortcutTrampoline.class);
                    intent.setFlags(Intent.FLAG_ACTIVITY_CLEAR_TASK | Intent.FLAG_ACTIVITY_NEW_TASK);
                    intent.putExtra(AppView.UUID_EXTRA, hostUUID);
                    intent.putExtra(AppView.NAME_EXTRA, hostName);
                    intent.putExtra(Game.EXTRA_APP_UUID, appUUID);
                    intent.putExtra(Game.EXTRA_APP_NAME, appName);
                    intent.putExtra(Game.EXTRA_APP_ID, appID);

                    finish();
                    startActivity(intent);
                    return;
                }
            }

            server = data.getAuthority();
            query = data.getQuery();
        } else {
            query = null;
            server = null;
        }

        UiHelper.setLocale(this);
        setContentView(R.layout.activity_add_computer_manually);
        UiHelper.notifyNewRootView(this);
        UiHelper.wireStandardHeaderActions(this);
        UiHelper.applyResponsiveLandscapeContainerRes(
                this,
                findViewById(R.id.vibeAddHostFormOuter),
                R.dimen.vibe_form_max_width
        );

        this.hostText = findViewById(R.id.hostTextView);
        hostText.setImeOptions(EditorInfo.IME_ACTION_DONE);
        hostText.setOnEditorActionListener(new TextView.OnEditorActionListener() {
            @Override
            public boolean onEditorAction(TextView textView, int actionId, KeyEvent keyEvent) {
                if (actionId == EditorInfo.IME_ACTION_DONE
                        || (keyEvent != null
                        && keyEvent.getAction() == KeyEvent.ACTION_DOWN
                        && keyEvent.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                    return handleDoneEvent();
                } else if (actionId == EditorInfo.IME_ACTION_PREVIOUS) {
                    InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                    if (imm != null) {
                        imm.hideSoftInputFromWindow(hostText.getWindowToken(), 0);
                    }
                    return false;
                }

                return false;
            }
        });

        findViewById(R.id.addPcButton).setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View view) {
                handleDoneEvent();
            }
        });

        bindComputerManager();

        if (data == null || server == null || query == null) {
            return;
        }

        hostText.setText(server);

        if (!query.isEmpty()) {
            String hostName = data.getQueryParameter("name");
            if (hostName != null && !hostName.isEmpty()) {
                hostName = hostName + " (" + server + ")";
            } else {
                hostName = server;
            }

            AlertDialog.Builder builder = VibeDialogs.builder(this);
            builder.setTitle(R.string.pair_pc_confirm_title);
            builder.setMessage(getString(R.string.pair_pc_confirm_message, hostName));

            builder.setPositiveButton(getString(R.string.proceed), (dialog, which) -> {
                dialog.dismiss();
                finish();
                computersToAdd.add(server + '?' + query);
            });

            builder.setNegativeButton(getString(R.string.cancel), (dialog, which) -> dialog.dismiss());

            AlertDialog dialog = builder.create();
            dialog.show();
        }
    }

    private boolean bindComputerManager() {
        return serviceBinder.bind(this, new Intent(this, ComputerManagerService.class), Service.BIND_AUTO_CREATE);
    }

    @Override
    protected void onSaveInstanceState(@NonNull Bundle state) {
        if (externalLink != null) state.putBoolean(STATE_EXTERNAL_PAIRING, true);
        super.onSaveInstanceState(state);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        // A new invitation cannot reuse the previous dialog or its approval.
        if (confirmation != null) showExternalConfirmation(intent, false);
    }

    private void dismissConfirmation() {
        AlertDialog dialog = confirmation;
        confirmation = null;
        if (dialog != null) dialog.dismiss();
    }

    private void showExternalConfirmation(Intent intent, boolean restoring) {
        dismissConfirmation();
        setIntent(new Intent(this, AddComputerManually.class));
        externalLink = new ViewModelProvider(this).get(ExternalPairingLink.class);
        if (!restoring && (!Intent.ACTION_VIEW.equals(intent.getAction()) || intent.getData() == null
                || !externalLink.prepare(intent.getData()))) {
            externalLink.take();
            Toast.makeText(this, R.string.vv_pair_invalid, Toast.LENGTH_LONG).show();
            finish();
            return;
        }
        // After process death or a previous decision, the original launch Intent is stale.
        if (!externalLink.isPending()) {
            finish();
            return;
        }

        AlertDialog dialog = VibeDialogs.builder(this)
                .setTitle(R.string.vv_external_pair_title)
                .setMessage(externalLink.message(this))
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.vv_external_pair_accept, null)
                .setOnDismissListener(closed -> {
                    if (confirmation != closed) return;
                    confirmation = null;
                    externalLink.take();
                    finish();
                }).show();
        confirmation = dialog;
        dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setOnClickListener(view -> dialog.cancel());
        View accept = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
        accept.setFilterTouchesWhenObscured(true);
        accept.setOnClickListener(view -> {
            if (confirmation != dialog || !dialog.isShowing() || isFinishing() || isDestroyed()
                    || !getLifecycle().getCurrentState().isAtLeast(Lifecycle.State.RESUMED)) return;
            String approved = externalLink.take();
            dismissConfirmation();
            if (approved == null || !bindComputerManager()) {
                Toast.makeText(this, R.string.vv_pair_local_error, Toast.LENGTH_LONG).show();
                finish();
                return;
            }
            computersToAdd.add(approved);
        });
    }

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        UiHelper.handleConfigurationChangedRes(
                this,
                newConfig,
                findViewById(R.id.vibeAddHostFormOuter),
                R.dimen.vibe_form_max_width
        );
    }

    private boolean handleDoneEvent() {
        String hostAddress = hostText.getText().toString().trim();

        if (hostAddress.isEmpty()) {
            Toast.makeText(AddComputerManually.this, getResources().getString(R.string.addpc_enter_ip), Toast.LENGTH_LONG).show();
            return true;
        }

        computersToAdd.add(hostAddress);
        return false;
    }
}
