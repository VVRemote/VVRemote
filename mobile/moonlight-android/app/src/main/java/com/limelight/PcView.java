package com.limelight;

import java.util.Objects;
import java.util.concurrent.ConcurrentHashMap;

import com.limelight.binding.crypto.AndroidCryptoProvider;
import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierUiHelper;
import com.limelight.grid.PcGridAdapter;
import com.limelight.grid.assets.DiskAssetLoader;
import com.limelight.nvstream.StreamPortProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AdapterFragment;
import com.limelight.ui.AdapterFragmentCallbacks;
import com.limelight.utils.Dialog;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.NetHelper;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.files.VibeFileTransferActivity;

import android.app.ActivityManager;
import android.app.Service;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.drawable.Drawable;
import androidx.core.content.ContextCompat;
import android.opengl.GLSurfaceView;
import android.os.Build;
import android.os.Bundle;
import android.view.ContextMenu;
import android.view.Menu;
import android.view.MenuItem;
import android.view.View;
import android.view.ContextMenu.ContextMenuInfo;
import android.widget.AbsListView;
import android.widget.AdapterView;
import android.widget.AdapterView.OnItemClickListener;
import android.widget.RelativeLayout;
import android.widget.Toast;
import android.widget.AdapterView.AdapterContextMenuInfo;

import androidx.appcompat.app.AppCompatActivity;
import androidx.preference.PreferenceManager;

import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;

public class PcView extends AppCompatActivity implements AdapterFragmentCallbacks {
    private RelativeLayout noPcFoundLayout;
    private PcGridAdapter pcGridAdapter;
    private ShortcutHelper shortcutHelper;
    private ComputerManagerService.ComputerManagerBinder managerBinder;
    private boolean freezeUpdates, runningPolling, inForeground, completeOnCreateCalled;
    private ComputerDetails.AddressTuple pendingPairingAddress;
    private String pendingPairingPin, pendingPairingPassphrase;
    private final ConcurrentHashMap<String, String> syncedShortcutNamesByUuid = new ConcurrentHashMap<>();
    private final SafeServiceBinder<ComputerManagerService.ComputerManagerBinder> serviceBinder =
            new SafeServiceBinder<>(
                    ComputerManagerService.ComputerManagerBinder.class,
                    "PcView->ComputerManagerService",
                    new SafeServiceBinder.Listener<ComputerManagerService.ComputerManagerBinder>() {
                        @Override
                        public void onConnected(final ComputerManagerService.ComputerManagerBinder localBinder) {
                            new Thread(() -> {
                                localBinder.waitForReady();
                                if (!serviceBinder.isBindRequested()) {
                                    return;
                                }
                                managerBinder = localBinder;
                                runOnUiThread(PcView.this::startComputerUpdates);
                                new AndroidCryptoProvider(PcView.this).getClientCertificate();
                            }, "PcView-BinderReady").start();
                        }

                        @Override
                        public void onDisconnected() {
                            managerBinder = null;
                        }
                    }
            );

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (UiHelper.handleConfigurationChanged(this, newConfig, null, 0)) return;
        if (completeOnCreateCalled) initializeViews();
    }
    private final static int PAIR_ID = 2, UNPAIR_ID = 3, WOL_ID = 4, DELETE_ID = 5, RESUME_ID = 6;
    private final static int QUIT_ID = 7, VIEW_DETAILS_ID = 8, FULL_APP_LIST_ID = 9, TEST_NETWORK_ID = 10;
    private final static int GAMESTREAM_EOL_ID = 11, OPEN_MANAGEMENT_PAGE_ID = 20, PAIR_ID_OTP = 21;
    private static final int DEVICE_SETTINGS_ID = 22;

    private void initializeViews() {
        setContentView(R.layout.activity_pc_view);

        UiHelper.notifyNewRootView(this);
        UiHelper.wireStandardHeaderActions(this);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setShouldDockBigOverlays(false);
        }

        PreferenceManager.setDefaultValues(this, R.xml.preferences, false);
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(this);

        pcGridAdapter.updateLayoutWithPreferences(this, PreferenceConfiguration.readPreferences(this));
        VibePcViewUiHelper.bindNavigationButtons(this, () -> managerBinder);

        pcGridAdapter.setCardActionCallbacks(new PcGridAdapter.CardActionCallbacks() {
            @Override
            public void onEnterDesktop(ComputerObject computer) {
                VibePcViewUiHelper.launchDesktopOrAppList(
                        PcView.this,
                        computer.details,
                        managerBinder,
                        () -> doAppList(computer.details, false, false)
                );
            }

            @Override
            public void onOpenApps(ComputerObject computer) {
                doAppList(computer.details, false, false);
            }

            @Override public void onOpenFiles(ComputerObject computer) {
                VibeFileTransferActivity.open(PcView.this, computer.details);
            }

            @Override
            public void onPair(ComputerObject computer) {
                doPair(computer.details, null, null);
            }

            @Override
            public void onOtpPair(ComputerObject computer) {
                doOTPPair(computer.details);
            }

            @Override
            public void onWake(ComputerObject computer) {
                doWakeOnLan(computer.details);
            }

            @Override
            public void onMoreOptions(View cardView, ComputerObject computer) {
                View anchor = cardView.findViewById(R.id.vibe_pc_more_btn);
                Menu actions = new android.widget.PopupMenu(PcView.this, anchor).getMenu();
                populateDeviceActions(actions, computer);
                VibeDeviceMenu.show(anchor, computer.details.name, actions, DELETE_ID,
                        item -> handleDeviceAction(computer, item));
            }
        });

        getFragmentManager().beginTransaction()
            .replace(R.id.pcFragmentContainer, new AdapterFragment())
            .commitAllowingStateLoss();

        noPcFoundLayout = findViewById(R.id.no_pc_found_layout);
        if (pcGridAdapter.getCount() == 0) {
            noPcFoundLayout.setVisibility(View.VISIBLE);
        } else {
            noPcFoundLayout.setVisibility(View.INVISIBLE);
        }
        pcGridAdapter.notifyDataSetChanged();
        VibePcViewUiHelper.updateOnlineCounter(this, pcGridAdapter);
        VibeMotionHelper.animateTabArrival(this, R.id.vibeNavTabDevices, findViewById(R.id.pcFragmentContainer));
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        inForeground = true;

        final GlPreferences glPrefs = GlPreferences.readPreferences(this);
        if (!glPrefs.savedFingerprint.equals(Build.FINGERPRINT) || glPrefs.glRenderer.isEmpty()) {
            GLSurfaceView surfaceView = new GLSurfaceView(this);
            surfaceView.setRenderer(new GLSurfaceView.Renderer() {
                @Override
                public void onSurfaceCreated(GL10 gl10, EGLConfig eglConfig) {
                    glPrefs.glRenderer = gl10.glGetString(GL10.GL_RENDERER);
                    glPrefs.savedFingerprint = Build.FINGERPRINT;
                    glPrefs.writePreferences();

                    LimeLog.info("Fetched GL Renderer: " + glPrefs.glRenderer);
                    runOnUiThread(PcView.this::completeOnCreate);
                }

                @Override
                public void onSurfaceChanged(GL10 gl10, int i, int i1) {
                }

                @Override
                public void onDrawFrame(GL10 gl10) {
                }
            });
            setContentView(surfaceView);
        } else {
            LimeLog.info("Cached GL Renderer: " + glPrefs.glRenderer);
            completeOnCreate();
        }

        Intent intent = getIntent();
        String hostname = intent.getStringExtra("hostname");
        int port = intent.getIntExtra("port", StreamPortProfile.DEFAULT_HTTP_PORT);
        if (port <= 0 || port > 65535) {
            port = StreamPortProfile.DEFAULT_HTTP_PORT;
        }
        pendingPairingPin = intent.getStringExtra("pin");
        pendingPairingPassphrase = intent.getStringExtra("passphrase");

        if (hostname != null && !hostname.trim().isEmpty()
                && pendingPairingPin != null && pendingPairingPassphrase != null) {
            pendingPairingAddress = new ComputerDetails.AddressTuple(hostname.trim(), port);
        } else {
            pendingPairingPin = null;
            pendingPairingPassphrase = null;
        }
    }

    private void completeOnCreate() {
        completeOnCreateCalled = true;
        shortcutHelper = new ShortcutHelper(this);
        UiHelper.setLocale(this);
        serviceBinder.bind(this, new Intent(PcView.this, ComputerManagerService.class),
                Service.BIND_AUTO_CREATE);
        pcGridAdapter = new PcGridAdapter(this, PreferenceConfiguration.readPreferences(this));
        initializeViews();
    }

    private void startComputerUpdates() {
        if (managerBinder != null && !runningPolling && inForeground) {
            freezeUpdates = false;
            managerBinder.startPolling(new ComputerManagerListener() {
                @Override
                public void notifyComputerUpdated(final ComputerDetails details) {
                    if (!freezeUpdates) {
                        PcView.this.runOnUiThread(() -> updateComputer(details));

                        if (details.pairState == PairState.PAIRED && details.uuid != null) {
                            String hostName = details.name != null ? details.name : "";
                            if (!hostName.equals(syncedShortcutNamesByUuid.put(details.uuid, hostName))) {
                                shortcutHelper.createAppViewShortcutForOnlineHost(details);
                            }
                        }
                        ComputerDetails.AddressTuple targetPairAddr = pendingPairingAddress;
                        if (targetPairAddr != null && details.state == ComputerDetails.State.ONLINE) {
                            boolean matchesHost = targetPairAddr.equals(details.activeAddress)
                                    || targetPairAddr.equals(details.easyTierAddress)
                                    || targetPairAddr.equals(details.manualAddress)
                                    || targetPairAddr.equals(details.localAddress);
                            if (matchesHost) {
                                PcView.this.runOnUiThread(() -> {
                                    if (pendingPairingAddress != null) {
                                        String pin = pendingPairingPin;
                                        String phrase = pendingPairingPassphrase;
                                        pendingPairingAddress = null;
                                        pendingPairingPin = null;
                                        pendingPairingPassphrase = null;
                                        doPair(details, pin, phrase);
                                    }
                                });
                            }
                        }
                    }
                }
            });
            runningPolling = true;
        }
        if (inForeground && pcGridAdapter != null) {
            PairingRecovery.present(this, managerBinder, this::updateComputer,
                    device -> doPair(device, null, null), this::doOTPPair);
        }
    }

    private void stopComputerUpdates(boolean wait) {
        if (managerBinder != null) {
            if (!runningPolling) {
                return;
            }
            freezeUpdates = true;
            managerBinder.stopPolling();
            if (wait) {
                managerBinder.waitForPollingStopped();
            }
            runningPolling = false;
        }
    }

    @Override
    public void onDestroy() {
        PcViewPairingAndActionsHelper.onOwnerDestroyed(this);
        serviceBinder.unbind(this);
        managerBinder = null;
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();

        if (UiHelper.recreateIfNightModeStale(this)) {
            return;
        }

        UiHelper.showDecoderCrashDialog(this);

        inForeground = true;
        startComputerUpdates();
    }

    @Override
    protected void onPause() {
        super.onPause();

        inForeground = false;
        stopComputerUpdates(false);
    }

    @Override
    protected void onStop() {
        super.onStop();
        Dialog.closeDialogs(this);
    }

    @Override
    public void onCreateContextMenu(ContextMenu menu, View v, ContextMenuInfo menuInfo) {
        stopComputerUpdates(false);
        super.onCreateContextMenu(menu, v, menuInfo);

        AdapterContextMenuInfo info = (AdapterContextMenuInfo) menuInfo;
        ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(info.position);

        menu.clearHeader();
        String headerTitle = computer.details.name + " - ";
        switch (computer.details.state) {
            case ONLINE:
                headerTitle += getResources().getString(R.string.pcview_menu_header_online);
                break;
            case OFFLINE:
                Drawable offIcon = ContextCompat.getDrawable(this, R.drawable.ic_pc_offline);
                if (offIcon != null) {
                    offIcon = offIcon.mutate();
                    offIcon.setTint(ContextCompat.getColor(this, R.color.vibe_on_surface));
                    menu.setHeaderIcon(offIcon);
                }
                headerTitle += getResources().getString(R.string.pcview_menu_header_offline);
                break;
            case UNKNOWN:
                headerTitle += getResources().getString(R.string.pcview_menu_header_unknown);
                break;
        }
        menu.setHeaderTitle(headerTitle);
        populateDeviceActions(menu, computer);
    }

    private void populateDeviceActions(Menu menu, ComputerObject computer) {
        PairingRecovery.enforce(this, computer.details);
        if (computer.details.state == ComputerDetails.State.OFFLINE ||
            computer.details.state == ComputerDetails.State.UNKNOWN) {
            menu.add(Menu.NONE, WOL_ID, 1, getResources().getString(R.string.pcview_menu_send_wol));
            menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 2, getResources().getString(R.string.pcview_menu_eol));
        } else if (computer.details.pairState != PairState.PAIRED) {
            if (computer.details.nvidiaServer) {
                menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 1, getResources().getString(R.string.pcview_menu_eol));
            } else {
                menu.add(Menu.NONE, OPEN_MANAGEMENT_PAGE_ID, 1, getResources().getString(R.string.pcview_menu_open_management_page));
            }
        } else {
            if (computer.details.runningGameId != 0) {
                menu.add(Menu.NONE, RESUME_ID, 1, getResources().getString(R.string.applist_menu_resume));
                menu.add(Menu.NONE, QUIT_ID, 2, getResources().getString(R.string.applist_menu_quit));
            }
            if (computer.details.nvidiaServer) {
                menu.add(Menu.NONE, GAMESTREAM_EOL_ID, 3, getResources().getString(R.string.pcview_menu_eol));
            } else {
                menu.add(Menu.NONE, OPEN_MANAGEMENT_PAGE_ID, 3, getResources().getString(R.string.pcview_menu_open_management_page));
            }
            menu.add(Menu.NONE, FULL_APP_LIST_ID, 4, getResources().getString(R.string.pcview_menu_app_list));
        }

        if (com.limelight.profiles.DeviceStreamSettings.storage(this, computer.details.uuid) != null) {
            menu.add(Menu.NONE, DEVICE_SETTINGS_ID, 0, R.string.device_stream_settings);
        }
        menu.add(Menu.NONE, EasyTierUiHelper.CONTEXT_MENU_BIND_EASYTIER_ID, 5,
                getResources().getString(R.string.easytier_pc_menu_bind_vip));
        menu.add(Menu.NONE, TEST_NETWORK_ID, 6, getResources().getString(R.string.pcview_menu_test_network));
        menu.add(Menu.NONE, VIEW_DETAILS_ID, 7, getResources().getString(R.string.pcview_menu_details));
        if (VibeHostDiscoveryBridge.isComputerPaired(this, computer.details)) {
            menu.add(Menu.NONE, UNPAIR_ID, 8, getResources().getString(R.string.pcview_menu_unpair_pc));
        }
        menu.add(Menu.NONE, DELETE_ID, 9, getResources().getString(R.string.pcview_menu_delete_pc));
        for (int i = 0; i < menu.size(); i++) {
            MenuItem item = menu.getItem(i);
            switch (item.getItemId()) {
                case RESUME_ID: item.setIcon(R.drawable.ic_vibe_play); break;
                case WOL_ID:
                case QUIT_ID: item.setIcon(R.drawable.ic_vibe_power); break;
                case FULL_APP_LIST_ID: item.setIcon(R.drawable.ic_vibe_apps); break;
                case DEVICE_SETTINGS_ID:
                case OPEN_MANAGEMENT_PAGE_ID: item.setIcon(R.drawable.ic_vibe_tune); break;
                case TEST_NETWORK_ID: item.setIcon(R.drawable.ic_vibe_speed); break;
                case DELETE_ID: item.setIcon(R.drawable.ic_delete); break;
                case VIEW_DETAILS_ID: item.setIcon(R.drawable.ic_vibe_devices); break;
                case GAMESTREAM_EOL_ID: item.setIcon(R.drawable.ic_help); break;
                default: item.setIcon(R.drawable.ic_vibe_mesh);
            }
        }
    }

    @Override
    public void onContextMenuClosed(Menu menu) {
        startComputerUpdates();
    }

    private final PcViewPairingAndActionsHelper.PairingHostCallbacks pairingCallbacks =
            new PcViewPairingAndActionsHelper.PairingHostCallbacks() {
                @Override
                public void stopUpdatesForPairing() {
                    stopComputerUpdates(true);
                }

                @Override
                public void resumeUpdatesAfterFailure() {
                    startComputerUpdates();
                }

                @Override
                public void openAppListAfterPair(ComputerDetails computer) {
                    doAppList(computer, true, false);
                }
            };

    private void doPair(final ComputerDetails computer, String otp, String passphrase) {
        PcViewPairingAndActionsHelper.doPair(this, computer, otp, passphrase, () -> managerBinder, pairingCallbacks);
    }

    private void doOTPPair(final ComputerDetails computer) {
        PcViewPairingAndActionsHelper.showOtpPairDialog(this, computer, () -> managerBinder, pairingCallbacks);
    }

    private void doWakeOnLan(final ComputerDetails computer) {
        PcViewPairingAndActionsHelper.doWakeOnLan(this, computer);
    }

    private void doUnpair(final ComputerDetails computer) {
        PcViewPairingAndActionsHelper.doUnpair(this, computer, managerBinder);
    }

    private void doAppList(ComputerDetails computer, boolean newlyPaired, boolean showHiddenGames) {
        if (computer.state == ComputerDetails.State.OFFLINE) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_pc_offline), Toast.LENGTH_SHORT).show();
            return;
        }
        if (managerBinder == null) {
            Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
            return;
        }

        Intent i = new Intent(this, AppView.class);
        i.putExtra(AppView.NAME_EXTRA, computer.name);
        i.putExtra(AppView.UUID_EXTRA, computer.uuid);
        i.putExtra(AppView.NEW_PAIR_EXTRA, newlyPaired);
        i.putExtra(AppView.SHOW_HIDDEN_APPS_EXTRA, showHiddenGames);
        startActivity(i);
    }

    @Override
    public boolean onContextItemSelected(MenuItem item) {
        AdapterContextMenuInfo info = (AdapterContextMenuInfo) item.getMenuInfo();
        if (info == null) return super.onContextItemSelected(item);
        final ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(info.position);
        return handleDeviceAction(computer, item);
    }

    private boolean handleDeviceAction(ComputerObject computer, MenuItem item) {
        switch (item.getItemId()) {
            case PAIR_ID:
                doPair(computer.details, null, null);
                return true;
            case PAIR_ID_OTP:
                doOTPPair(computer.details);
                return true;
            case DEVICE_SETTINGS_ID:
                com.limelight.profiles.DeviceStreamSettings.open(this, computer.details.uuid, computer.details.name);
                return true;
            case UNPAIR_ID:
                doUnpair(computer.details);
                return true;
            case WOL_ID:
                doWakeOnLan(computer.details);
                return true;
            case DELETE_ID:
                if (ActivityManager.isUserAMonkey()) {
                    LimeLog.info("Ignoring delete PC request from monkey");
                    return true;
                }
                UiHelper.displayDeletePcConfirmationDialog(this, computer.details, () -> {
                    if (managerBinder == null) {
                        Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                        return;
                    }
                    removeComputer(computer.details);
                }, null);
                return true;
            case FULL_APP_LIST_ID:
                doAppList(computer.details, false, true);
                return true;
            case RESUME_ID:
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                    return true;
                }
                ServerHelper.doStart(this, new NvApp("app", null, computer.details.runningGameId, false), computer.details, managerBinder, false);
                return true;
            case QUIT_ID:
                if (managerBinder == null) {
                    Toast.makeText(PcView.this, getResources().getString(R.string.error_manager_not_running), Toast.LENGTH_LONG).show();
                    return true;
                }
                UiHelper.displayQuitConfirmationDialog(this, () ->
                        ServerHelper.doQuit(PcView.this, computer.details,
                                new NvApp("app", null, 0, false), managerBinder, null), null);
                return true;

            case EasyTierUiHelper.CONTEXT_MENU_BIND_EASYTIER_ID:
                EasyTierUiHelper.showBindVirtualIpDialog(this, computer.details, () -> {
                    if (computer.details.uuid != null) {
                        final String targetUuid = computer.details.uuid;
                        final ComputerDetails.AddressTuple targetEt = computer.details.easyTierAddress;
                        serviceBinder.runWhenConnected(b -> {
                            b.updateComputerEasyTierAddress(targetUuid, targetEt);
                            b.invalidateStateForComputer(targetUuid);
                        });
                    }
                    computer.captureRenderSnapshot(computer.details);
                    pcGridAdapter.notifyDataSetChanged();
                });
                return true;
            case VIEW_DETAILS_ID:
                Dialog.displayDialog(PcView.this, getResources().getString(R.string.title_details), computer.details.toString(), false);
                return true;
            case TEST_NETWORK_ID:
                ServerHelper.doNetworkTest(PcView.this);
                return true;
            case GAMESTREAM_EOL_ID:
                HelpLauncher.launchGameStreamEolFaq(PcView.this);
                return true;
            case OPEN_MANAGEMENT_PAGE_ID:
                String managementUrl = computer.guessManagementUrl();
                if (managementUrl == null) {
                    Toast.makeText(PcView.this, getResources().getString(R.string.pcview_error_no_management_url), Toast.LENGTH_LONG).show();
                } else {
                    HelpLauncher.launchUrl(PcView.this, managementUrl);
                }
                return true;

            default:
                return super.onContextItemSelected(item);
        }
    }

    private void removeComputer(ComputerDetails details) {
        VibeHostDiscoveryBridge.forgetComputer(this, details);
        EasyTierController et = EasyTierController.getInstance(this);
        if (details.uuid != null) {
            syncedShortcutNamesByUuid.remove(details.uuid);
            et.bindComputerVirtualIp(details.uuid, null, 0, 0, true);
        }
        et.resetDiscoveredPeerCache();
        managerBinder.removeComputer(details);
        new DiskAssetLoader(this).deleteAssetsForComputer(details.uuid);

        getSharedPreferences(AppView.HIDDEN_APPS_PREF_FILENAME, MODE_PRIVATE)
                .edit()
                .remove(details.uuid)
                .apply();

        for (int i = 0; i < pcGridAdapter.getCount(); i++) {
            ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(i);
            if (details.equals(computer.details) || Objects.equals(details.uuid, computer.details.uuid)) {
                shortcutHelper.disableComputerShortcut(details,
                        getResources().getString(R.string.scut_deleted_pc));
                pcGridAdapter.removeComputer(computer);
                pcGridAdapter.notifyDataSetChanged();
                VibePcViewUiHelper.updateOnlineCounter(this, pcGridAdapter);
                if (pcGridAdapter.getCount() == 0) {
                    noPcFoundLayout.setVisibility(View.VISIBLE);
                }
                break;
            }
        }
    }

    private void updateComputer(ComputerDetails details) {
        if (details == null || details.uuid == null) {
            return;
        }
        PairingRecovery.enforce(this, details);
        ComputerObject existingEntry = null;
        for (int i = pcGridAdapter.getCount() - 1; i >= 0; i--) {
            ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(i);
            boolean sameRefOrUuid = (computer.details == details)
                    || details.uuid.equals(computer.details.uuid);
            boolean sameIp = !sameRefOrUuid
                    && VibeHostDiscoveryBridge.matchesDiscoveredComputer(computer.details, details);
            if (sameRefOrUuid || sameIp) {
                boolean legacyGhost = !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(details)
                        || !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer.details);
                if (sameIp && legacyGhost && VibeHostDiscoveryBridge.isComputerPaired(this, computer.details)
                        && !VibeHostDiscoveryBridge.isComputerPaired(this, details)) {
                    return;
                }
                if (existingEntry == null) {
                    existingEntry = computer;
                } else {
                    pcGridAdapter.removeComputer(computer);
                }
            }
        }

        if (existingEntry != null) {
            boolean nameChanged = !Objects.equals(existingEntry.renderedName, details.name);
            boolean visualChanged = existingEntry.hasRenderDiff(details)
                    || !Objects.equals(existingEntry.details.uuid, details.uuid);
            existingEntry.details = details;
            existingEntry.captureRenderSnapshot(details);
            if (nameChanged) {
                pcGridAdapter.sortList();
            }
            if (visualChanged) {
                pcGridAdapter.notifyDataSetChanged();
                VibePcViewUiHelper.updateOnlineCounter(this, pcGridAdapter);
            }
        } else {
            pcGridAdapter.addComputer(new ComputerObject(details));
            if (noPcFoundLayout != null) {
                noPcFoundLayout.setVisibility(View.INVISIBLE);
            }
            pcGridAdapter.notifyDataSetChanged();
            VibePcViewUiHelper.updateOnlineCounter(this, pcGridAdapter);
        }
    }

    @Override
    public int getAdapterFragmentLayoutId() {
        return R.layout.pc_grid_view;
    }

    @Override
    public void receiveAbsListView(AbsListView listView) {
        listView.setAdapter(pcGridAdapter);
        listView.setOnItemClickListener(new OnItemClickListener() {
            @Override
            public void onItemClick(AdapterView<?> arg0, View arg1, int pos, long id) {
                ComputerObject computer = (ComputerObject) pcGridAdapter.getItem(pos);
                if (computer.details.state == ComputerDetails.State.UNKNOWN ||
                    computer.details.state == ComputerDetails.State.OFFLINE) {
                    openContextMenu(arg1);
                } else if (computer.details.pairState != PairState.PAIRED) {
                    if (VibeHostDiscoveryBridge.isStrictPhysicalLanComputer(computer.details)) {
                        doPair(computer.details, null, null);
                    } else {
                        doOTPPair(computer.details);
                    }
                } else {
                    doAppList(computer.details, false, false);
                }
            }
        });
        UiHelper.applyStatusBarPadding(listView);
        registerForContextMenu(listView);
    }

    public static class ComputerObject {
        public ComputerDetails details;
        String renderedName;
        ComputerDetails.State renderedState;
        PairState renderedPairState;
        ComputerDetails.AddressTuple renderedActiveAddress;
        ComputerDetails.AddressTuple renderedEasyTierAddress;
        ComputerDetails.AddressTuple renderedLocalAddress;
        int renderedRunningGameId;
        int renderedMeshCost;
        ComputerDetails.MeshStage renderedMeshStage;

        public ComputerObject(ComputerDetails details) {
            if (details == null) {
                throw new IllegalArgumentException("details must not be null");
            }
            this.details = details;
            captureRenderSnapshot(details);
        }

        boolean hasRenderDiff(ComputerDetails next) {
            return renderedState != next.state
                    || renderedPairState != next.pairState
                    || renderedRunningGameId != next.runningGameId
                    || renderedMeshCost != next.meshRouteCost
                    || renderedMeshStage != next.meshStage
                    || !Objects.equals(renderedName, next.name)
                    || !Objects.equals(renderedActiveAddress, next.activeAddress)
                    || !Objects.equals(renderedEasyTierAddress, next.easyTierAddress)
                    || !Objects.equals(renderedLocalAddress, next.localAddress);
        }

        void captureRenderSnapshot(ComputerDetails snap) {
            this.renderedName = snap.name;
            this.renderedState = snap.state;
            this.renderedMeshCost = snap.meshRouteCost;
            this.renderedMeshStage = snap.meshStage;
            this.renderedPairState = snap.pairState;
            this.renderedActiveAddress = snap.activeAddress;
            this.renderedEasyTierAddress = snap.easyTierAddress;
            this.renderedLocalAddress = snap.localAddress;
            this.renderedRunningGameId = snap.runningGameId;
        }

        @Override
        public String toString() {
            return details.name;
        }

        public String guessManagementUrl() {
            if (details.activeAddress == null || details.activeAddress.address == null) {
                return null;
            }
            String hostPart = NetHelper.formatUriHost(details.activeAddress.address);
            if (hostPart.isEmpty()) {
                return null;
            }
            int basePort = details.activeAddress.port > 0
                    ? details.activeAddress.port
                    : details.guessExternalPort();
            int webPort = StreamPortProfile.deriveWebUiPort(basePort);
            return webPort > 0 ? ("https://" + hostPart + ":" + webPort) : null;
        }
    }
}
