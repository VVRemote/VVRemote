package com.limelight;

import android.Manifest;
import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.os.Build;
import android.text.TextUtils;
import android.view.KeyEvent;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.EditText;
import android.widget.ImageButton;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.preference.PreferenceManager;

import com.limelight.computers.ComputerManagerService;
import com.limelight.diagnostics.LogSubsystem;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.easytier.EasyTierUiHelper;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.AddComputerManually;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.preferences.StreamSettings;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.Dialog;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.NetHelper;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;
import com.limelight.update.AppUpdatePromptHelper;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeQrScannerActivity;
import com.limelight.vibe.files.VibeFileTransferActivity;

import java.io.StringReader;
import java.util.List;
import java.util.Locale;
import java.util.function.Supplier;

/**
 * Stitch {@code pcview/code.html} UI helper providing navigation/toolbar wiring, the inline
 * "手动添加主机" modal dialog, one-tap "进入桌面" launcher, and live online device counter.
 */
public final class VibePcViewUiHelper {

    private VibePcViewUiHelper() {
    }

    public static void requestDevicePermissionsIfNeeded(@NonNull Activity activity) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || activity.isFinishing()
                || activity.isDestroyed()) return;
        SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        boolean nearby = !prefs.getBoolean(StreamPrefContract.KEY_ASKED_NEARBY_WIFI, false)
                && activity.checkSelfPermission(Manifest.permission.NEARBY_WIFI_DEVICES) != PackageManager.PERMISSION_GRANTED;
        boolean notifications = !prefs.getBoolean(StreamPrefContract.KEY_ASKED_KEEPALIVE_NOTIF_PERM, false)
                && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
                && (PreferenceConfiguration.readPreferences(activity).keepStreamInBackground
                    || com.limelight.easytier.EasyTierConfig.read(activity).isReadyToStart());
        if (!nearby && !notifications) return;
        // Android accepts only one permission request at a time per Activity.
        String wifi = Manifest.permission.NEARBY_WIFI_DEVICES, notice = Manifest.permission.POST_NOTIFICATIONS;
        activity.requestPermissions(nearby && notifications
                ? new String[]{wifi, notice} : new String[]{nearby ? wifi : notice}, 4799);
        SharedPreferences.Editor asked = prefs.edit();
        if (nearby) asked.putBoolean(StreamPrefContract.KEY_ASKED_NEARBY_WIFI, true);
        if (notifications) asked.putBoolean(StreamPrefContract.KEY_ASKED_KEEPALIVE_NOTIF_PERM, true);
        asked.apply();
    }

    public static void bindNavigationButtons(
            @NonNull final Activity activity,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier
    ) {
        View settingsButton = activity.findViewById(R.id.settingsButton);
        View fileTransferButton = activity.findViewById(R.id.vibeFileTransferBtn);
        View scanQrButton = activity.findViewById(R.id.vibeScanQrBtn);
        View addComputerButton = activity.findViewById(R.id.manuallyAddPc);
        ImageButton helpButton = activity.findViewById(R.id.helpButton);
        View devicesNavTab = activity.findViewById(R.id.vibeNavTabDevices);
        View settingsNavTab = activity.findViewById(R.id.vibeNavTabSettings);

        if (devicesNavTab != null) {
            devicesNavTab.setOnClickListener(VibeMotionHelper::bounceMenuIcon);
        }
        if (settingsButton != null) {
            settingsButton.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(activity, v, StreamSettings.class));
        }
        if (settingsNavTab != null) {
            settingsNavTab.setOnClickListener(v ->
                    VibeMotionHelper.switchTopLevelTab(activity, v, StreamSettings.class));
        }
        if (fileTransferButton != null) {
            fileTransferButton.setOnClickListener(v -> VibeFileTransferActivity.open(activity, null));
        }
        if (scanQrButton != null) {
            scanQrButton.setOnClickListener(v ->
                    activity.startActivity(new Intent(activity, VibeQrScannerActivity.class)));
        }
        AppUpdatePromptHelper.maybeAutoCheckOnHome(activity);
        if (activity.getWindow() != null) {
            activity.getWindow().getDecorView().getViewTreeObserver().addOnWindowFocusChangeListener(hasFocus -> {
                if (hasFocus) {
                    AppUpdatePromptHelper.maybeAutoCheckOnHome(activity);
                }
            });
        }
        if (addComputerButton != null) {
            addComputerButton.setOnClickListener(v -> showAddHostModal(activity, binderSupplier));
            addComputerButton.setOnLongClickListener(v -> {
                activity.startActivity(new Intent(activity, AddComputerManually.class));
                return true;
            });
        }
        if (helpButton != null) {
            helpButton.setOnClickListener(v -> HelpLauncher.launchSetupGuide(activity));
            if (activity.getPackageManager().hasSystemFeature("amazon.hardware.fire_tv")) {
                helpButton.setVisibility(View.GONE);
            }
        }
        EasyTierUiHelper.setupPcViewControls(activity);
    }

    public static void updateOnlineCounter(
            @NonNull Activity activity,
            @Nullable PcGridAdapter adapter
    ) {
        TextView onlineTv = activity.findViewById(R.id.vibeOnlineCountText);
        if (onlineTv == null) {
            return;
        }
        int onlineCount = 0;
        if (adapter != null) {
            for (int i = 0; i < adapter.getCount(); i++) {
                PcView.ComputerObject obj = (PcView.ComputerObject) adapter.getItem(i);
                if (obj != null && obj.details != null
                        && obj.details.state == ComputerDetails.State.ONLINE) {
                    onlineCount++;
                }
            }
        }
        onlineTv.setText(activity.getString(R.string.vibe_online_count_format, onlineCount));
    }

    public static void launchDesktopOrAppList(
            @NonNull Activity activity,
            @NonNull ComputerDetails computer,
            @Nullable ComputerManagerService.ComputerManagerBinder binder,
            @NonNull Runnable openAppListFallback
    ) {
        if (computer.state == ComputerDetails.State.OFFLINE) {
            Toast.makeText(activity, R.string.error_pc_offline, Toast.LENGTH_SHORT).show();
            return;
        }
        if (binder == null) {
            Toast.makeText(activity, R.string.error_manager_not_running, Toast.LENGTH_LONG).show();
            return;
        }
        boolean withVDisplay = PreferenceConfiguration.readPreferences(activity).useVirtualDisplay
                && VibeHostDiscoveryBridge.isVirtualDisplayReady(computer);
        if (computer.runningGameId != 0) {
            ServerHelper.doStart(
                    activity,
                    new NvApp("Desktop", null, computer.runningGameId, false),
                    computer,
                    binder,
                    withVDisplay
            );
            return;
        }

        NvApp desktopApp = resolveDesktopApp(activity, computer);
        if (desktopApp != null) {
            ServerHelper.doStart(activity, desktopApp, computer, binder, withVDisplay);
        } else {
            openAppListFallback.run();
        }
    }

    @Nullable
    private static NvApp resolveDesktopApp(
            @NonNull Activity activity,
            @NonNull ComputerDetails computer
    ) {
        if (VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)) {
            return new NvApp("Desktop", "desktop-main", 1, true);
        }
        String rawXml = computer.rawAppList;
        if (TextUtils.isEmpty(rawXml) && computer.uuid != null) {
            try {
                rawXml = CacheHelper.readInputStreamToString(
                        CacheHelper.openCacheFileForInput(activity.getCacheDir(), "applist", computer.uuid));
            } catch (Exception ignored) {
            }
        }
        if (TextUtils.isEmpty(rawXml)) {
            return null;
        }
        try {
            List<NvApp> apps = NvHTTP.getAppListByReader(new StringReader(rawXml));
            if (apps == null || apps.isEmpty()) {
                return null;
            }
            for (NvApp app : apps) {
                String name = app.getAppName() != null
                        ? app.getAppName().toLowerCase(Locale.ROOT)
                        : "";
                if (name.contains("desktop") || name.contains("桌面")) {
                    return app;
                }
            }
            return apps.get(0);
        } catch (Exception ignored) {
            return null;
        }
    }

    public static void showAddHostModal(
            @NonNull final Activity activity,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier
    ) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        final View root = LayoutInflater.from(activity)
                .inflate(R.layout.dialog_vibe_add_host, null, false);
        final EditText ipInput = root.findViewById(R.id.vibeAddHostIpInput);

        final AlertDialog dialog = new AlertDialog.Builder(activity, R.style.VibeAlertDialogTheme)
                .setView(root)
                .setCancelable(true)
                .create();

        final Runnable submitAction = () -> {
            String hostRaw = ipInput.getText() != null ? ipInput.getText().toString().trim() : "";
            if (hostRaw.isEmpty()) {
                Toast.makeText(activity, R.string.addpc_enter_ip, Toast.LENGTH_SHORT).show();
                ipInput.requestFocus();
                return;
            }
            dialog.dismiss();
            addComputerAsync(activity, hostRaw, binderSupplier);
        };

        root.findViewById(R.id.vibeAddHostCloseBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.vibeAddHostCancelBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.vibeAddHostConfirmBtn).setOnClickListener(v -> submitAction.run());
        ipInput.setOnEditorActionListener((tv, actionId, event) -> {
            if (actionId == EditorInfo.IME_ACTION_DONE
                    || (event != null && event.getAction() == KeyEvent.ACTION_DOWN
                    && event.getKeyCode() == KeyEvent.KEYCODE_ENTER)) {
                submitAction.run();
                return true;
            }
            return false;
        });

        dialog.show();
        Window window = dialog.getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.clearFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                    | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM);
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
            int screenW = activity.getResources().getDisplayMetrics().widthPixels;
            int targetW = Math.min(screenW - Math.round(UiHelper.dpToPx(activity, 28f)),
                    Math.round(UiHelper.dpToPx(activity, 400f)));
            window.setLayout(Math.max(280, targetW), ViewGroup.LayoutParams.WRAP_CONTENT);
        }
        ipInput.requestFocus();
    }

    @NonNull
    public static String composeHostAndOptionalPort(@NonNull String rawHost, @Nullable String rawPort) {
        String host = rawHost.trim();
        String port = rawPort != null ? rawPort.trim() : "";
        if (port.isEmpty()) {
            return host;
        }
        int portNum;
        try {
            portNum = Integer.parseInt(port);
        } catch (NumberFormatException ignored) {
            return host;
        }
        if (portNum <= 0 || portNum > 65535) {
            return host;
        }
        if (host.startsWith("[")) {
            return host.contains("]:") ? host : (host + ":" + portNum);
        }
        int firstColon = host.indexOf(':');
        int lastColon = host.lastIndexOf(':');
        if (firstColon > 0 && firstColon == lastColon) {
            return host;
        }
        if (firstColon >= 0 && firstColon != lastColon) {
            return "[" + host + "]:" + portNum;
        }
        return host + ":" + portNum;
    }

    private static void addComputerAsync(
            @NonNull final Activity activity,
            @NonNull final String rawEndpoint,
            @NonNull final Supplier<ComputerManagerService.ComputerManagerBinder> binderSupplier
    ) {
        new Thread(() -> {
            VibeProgressDialog spinner = VibeProgressDialog.show(
                    activity,
                    activity.getString(R.string.title_add_pc),
                    activity.getString(R.string.msg_add_pc),
                    false
            );
            boolean wrongSiteLocal = false;
            boolean invalidInput = false;
            boolean success = false;
            int portTestResult = MoonBridge.ML_TEST_RESULT_INCONCLUSIVE;

            String trimmedRaw = rawEndpoint.trim();
            if (trimmedRaw.toLowerCase(Locale.ROOT).startsWith("vsp://")) {
                String enrollErr = null;
                try {
                    ComputerDetails paired = VibeHostDiscoveryBridge.enrollUriAndBuildComputer(activity, trimmedRaw);
                    ComputerManagerService.ComputerManagerBinder binder = binderSupplier.get();
                    if (binder != null) {
                        binder.upsertPairedVspComputer(paired);
                    }
                } catch (Exception e) {
                    enrollErr = e.getMessage() != null ? e.getMessage() : activity.getString(R.string.pair_fail);
                } finally {
                    spinner.dismiss();
                }
                final String finalErr = enrollErr;
                activity.runOnUiThread(() -> Toast.makeText(
                        activity,
                        finalErr == null ? activity.getString(R.string.vibe_pair_success) : finalErr,
                        finalErr == null ? Toast.LENGTH_SHORT : Toast.LENGTH_LONG).show());
                return;
            }

            EasyTierInputNormalizer.ParsedHostEndpoint parsed =
                    EasyTierInputNormalizer.parseHostEndpoint(trimmedRaw, StreamPortProfile.DEFAULT_HTTP_PORT);
            boolean isEasyTierTarget = parsed != null && parsed.explicitEtScheme;

            try {
                ComputerManagerService.ComputerManagerBinder binder = binderSupplier.get();
                EasyTierController etController = EasyTierController.getInstance(activity);
                if (parsed != null && !parsed.host.isEmpty() && binder != null) {
                    String host = parsed.host;
                    int port = parsed.port;
                    if (NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(host)
                            || etController.isLocalEasyTierVirtualIp(host)) {
                        LimeLog.warn(LogSubsystem.EASYTIER, "ADD_PC_MODAL_LOOPBACK_REJECTED",
                                "Rejected manual host targeting loopback or own EasyTier VIP: " + host);
                        invalidInput = true;
                    } else {
                        ComputerDetails details = new ComputerDetails();
                        details.manualAddress = new ComputerDetails.AddressTuple(host, port);
                        etController.prepareManualComputer(details, host, port, parsed.explicitEtScheme);
                        isEasyTierTarget = isEasyTierTarget || details.easyTierAddress != null;
                        success = binder.addComputerBlocking(details);
                        if (!success && details.easyTierAddress == null) {
                            wrongSiteLocal = NetHelper.isWrongSubnetSiteLocalIpv4(host);
                        }
                    }
                } else {
                    invalidInput = (parsed == null || parsed.host.isEmpty());
                }
            } catch (InterruptedException e) {
                spinner.dismiss();
                Thread.currentThread().interrupt();
                return;
            } catch (IllegalArgumentException e) {
                invalidInput = true;
            }

            if (!success && !wrongSiteLocal && !invalidInput) {
                String targetHost = parsed != null ? parsed.host : null;
                portTestResult = ServerHelper.runPortConnectivityTestIfPublicWan(
                        activity,
                        targetHost,
                        isEasyTierTarget,
                        MoonBridge.ML_PORT_FLAG_TCP_47984 | MoonBridge.ML_PORT_FLAG_TCP_47989
                );
            }
            spinner.dismiss();

            if (invalidInput) {
                Dialog.displayDialog(activity, activity.getString(R.string.conn_error_title),
                        activity.getString(R.string.addpc_unknown_host), false);
            } else if (wrongSiteLocal) {
                Dialog.displayDialog(activity, activity.getString(R.string.conn_error_title),
                        activity.getString(R.string.addpc_wrong_sitelocal), false);
            } else if (!success) {
                String msg = (portTestResult != MoonBridge.ML_TEST_RESULT_INCONCLUSIVE && portTestResult != 0)
                        ? activity.getString(R.string.nettest_text_blocked)
                        : activity.getString(R.string.addpc_fail);
                Dialog.displayDialog(activity, activity.getString(R.string.conn_error_title), msg, false);
            } else {
                activity.runOnUiThread(() -> Toast.makeText(
                        activity, R.string.addpc_success, Toast.LENGTH_SHORT).show());
            }
        }, "Vibe-AddHostModal").start();
    }
}
