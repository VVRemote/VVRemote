package com.limelight;

import java.io.IOException;
import java.io.StringReader;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;

import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerManagerService;
import com.limelight.grid.AppGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.ui.AdapterFragment;
import com.limelight.ui.AdapterFragmentCallbacks;
import com.limelight.utils.CacheHelper;
import com.limelight.utils.Dialog;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.ShortcutHelper;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import android.app.Activity;
import android.app.Service;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.net.Uri;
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
import android.widget.ImageView;
import android.widget.TextView;
import android.widget.Toast;
import android.widget.AdapterView.AdapterContextMenuInfo;

import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;

import org.xmlpull.v1.XmlPullParserException;

public class AppView extends AppCompatActivity implements AdapterFragmentCallbacks {
    private AppGridAdapter appGridAdapter;
    private String uuidString;
    private ShortcutHelper shortcutHelper;

    private ComputerDetails computer;
    private ComputerManagerService.ApplistPoller poller;
    static final long LOAD_TIMEOUT_MS = 8_000L;
    private final android.os.Handler ui = new android.os.Handler(android.os.Looper.getMainLooper());
    private final Runnable deadline = this::endLoading;
    private boolean loading;
    private int binding;
    private volatile String lastRawApplist;
    private int lastRunningAppId;
    private boolean inForeground;
    private boolean showHiddenApps;
    private HashSet<Integer> hiddenAppIds = new HashSet<>();

    private PreferenceConfiguration prefConfig;

    private final static int START_OR_RESUME_ID = 1;
    private final static int QUIT_ID = 2;
    private final static int START_WITH_QUIT = 4;
    private final static int VIEW_DETAILS_ID = 5;
    private final static int CREATE_SHORTCUT_ID = 6;
    private final static int EXPORT_LAUNCHER_FILE_ID = 7;
    private final static int HIDE_APP_ID = 8;
    private final static int START_WITH_VDISPLAY = 20;
    private final static int START_WITH_QUIT_VDISPLAY = 21;

    public final static String HIDDEN_APPS_PREF_FILENAME = "HiddenApps";

    public final static String NAME_EXTRA = "Name";
    public final static String UUID_EXTRA = "UUID";
    public final static String NEW_PAIR_EXTRA = "NewPair";
    public final static String SHOW_HIDDEN_APPS_EXTRA = "ShowHiddenApps";

    private ComputerManagerService.ComputerManagerBinder managerBinder;
    private ComputerManagerListener activeComputerListener;
    private final SafeServiceBinder<ComputerManagerService.ComputerManagerBinder> serviceBinder =
            new SafeServiceBinder<>(ComputerManagerService.ComputerManagerBinder.class, "AppView",
                    new SafeServiceBinder.Listener<ComputerManagerService.ComputerManagerBinder>() {
                        @Override public void onConnected(ComputerManagerService.ComputerManagerBinder binder) {
                            int generation = ++binding;
                            stopComputerUpdates();
                            managerBinder = null;
                            new Thread(() -> {
                                binder.waitForReady();
                                if (serviceBinder.getBinder() != binder) return;
                                ComputerDetails host = binder.getComputer(uuidString);
                                String cached = readCache();
                                List<NvApp> apps = parseApps(cached);
                                ui.post(() -> {
                                    if (generation != binding || serviceBinder.getBinder() != binder
                                            || isFinishing() || isDestroyed()) return;
                                    attachComputer(binder, host, cached, apps);
                                });
                            }, "AppView-Ready").start();
                        }

                        @Override public void onDisconnected() {
                            binding++;
                            stopComputerUpdates();
                            managerBinder = null;
                            endLoading();
                        }
                    });

    private void attachComputer(ComputerManagerService.ComputerManagerBinder binder,
                                ComputerDetails host, String cached, List<NvApp> apps) {
        if (host == null || !uuidString.equals(host.uuid)) {
            endLoading();
            return;
        }
        computer = host;
        if (rejectUnpaired(host)) return;
        managerBinder = binder;
        lastRawApplist = null;
        lastRunningAppId = host.runningGameId;
        appGridAdapter = new AppGridAdapter(this, prefConfig, host, binder.getUniqueId(), showHiddenApps);
        appGridAdapter.updateHiddenApps(hiddenAppIds, true);
        TextView search = findViewById(R.id.vibeAppSearchInput);
        appGridAdapter.setSearchQuery(search.getText().toString());
        if (VibeHostDiscoveryBridge.isComputerPaired(this, host)) {
            if (host.name != null && !host.name.isEmpty()) {
                shortcutHelper.createAppViewShortcut(host, true, getIntent().getBooleanExtra(NEW_PAIR_EXTRA, false));
                shortcutHelper.reportComputerShortcutUsed(host);
            }
            if (apps != null) applyCatalog(cached, apps, host);
        }
        bindHostRouteSubtitle(host);
        getFragmentManager().beginTransaction().replace(R.id.appFragmentContainer, new AdapterFragment())
                .commitAllowingStateLoss();
        startComputerUpdates();
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);

        if (UiHelper.handleConfigurationChanged(this, newConfig, null, 0)) {
            return;
        }

        this.prefConfig = com.limelight.profiles.DeviceStreamSettings.read(this, getIntent().getStringExtra(UUID_EXTRA));

        if (appGridAdapter != null) {
            appGridAdapter.updateLayoutWithPreferences(this, this.prefConfig);

            try {
                getFragmentManager().beginTransaction()
                        .replace(R.id.appFragmentContainer, new AdapterFragment())
                        .commitAllowingStateLoss();
            } catch (IllegalStateException e) {
                e.printStackTrace();
            }
        }
    }

    private void startComputerUpdates() {
        if (!inForeground || managerBinder == null || activeComputerListener != null || isFinishing()) return;
        activeComputerListener = new ComputerManagerListener() {
            @Override public void notifyComputerUpdated(ComputerDetails details) {
                if (!uuidString.equals(details.uuid)) return;
                String xml = details.rawAppList;
                List<NvApp> apps = xml == null || xml.equals(lastRawApplist) ? null : parseApps(xml);
                runOnUiThread(() -> {
                    if (this != activeComputerListener || isFinishing() || rejectUnpaired(details)) return;
                    bindHostRouteSubtitle(details);
                    if (details.state == ComputerDetails.State.OFFLINE) {
                        endLoading();
                        return;
                    }
                    if (details.state != ComputerDetails.State.ONLINE
                            || details.pairState != PairingManager.PairState.PAIRED) {
                        showStatus();
                        return;
                    }
                    if (xml != null && !xml.equals(lastRawApplist)) {
                        if (apps != null) applyCatalog(xml, apps, details);
                        else endLoading();
                        return;
                    } else if (details.runningGameId != lastRunningAppId) {
                        lastRunningAppId = details.runningGameId;
                        updateUiWithServerinfo(details);
                    }
                    if (xml != null) endLoading();
                    else showStatus();
                });
            }
        };
        ComputerManagerService.ApplistPoller current = managerBinder.createAppListPoller(computer);
        poller = current;
        current.setOnFailure(() -> ui.post(() -> {
            if (poller == current && !isFinishing() && !rejectUnpaired(computer)) endLoading();
        }));
        managerBinder.startPolling(activeComputerListener);
        if (!isFinishing() && poller == current) current.start();
    }

    private void stopComputerUpdates() {
        if (poller != null) {
            poller.setOnFailure(null);
            poller.stop();
            poller = null;
        }
        ComputerManagerListener previous = activeComputerListener;
        activeComputerListener = null;
        // A null listener would unsubscribe other screens sharing the service.
        if (managerBinder != null && previous != null) managerBinder.stopPolling(previous);
        if (appGridAdapter != null) appGridAdapter.cancelQueuedOperations();
    }

    private boolean rejectUnpaired(ComputerDetails host) {
        if (!VibeEd25519IdentityManager.requiresPairing(this, uuidString)
                && !(host.state == ComputerDetails.State.ONLINE
                && host.pairState == PairingManager.PairState.NOT_PAIRED)) return false;
        PairingRecovery.enforce(this, host);
        shortcutHelper.disableComputerShortcut(host, getString(R.string.scut_not_paired));
        Toast.makeText(this, R.string.vv_pair_again, Toast.LENGTH_LONG).show();
        finish();
        return true;
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        shortcutHelper = new ShortcutHelper(this);

        UiHelper.setLocale(this);

        setContentView(R.layout.activity_app_view);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            setShouldDockBigOverlays(false);
        }

        UiHelper.notifyNewRootView(this);
        UiHelper.wireStandardHeaderActions(this);

        showHiddenApps = getIntent().getBooleanExtra(SHOW_HIDDEN_APPS_EXTRA, false);
        uuidString = getIntent().getStringExtra(UUID_EXTRA);
        if (uuidString == null || uuidString.isEmpty()) {
            finish();
            return;
        }

        SharedPreferences hiddenAppsPrefs = getSharedPreferences(HIDDEN_APPS_PREF_FILENAME, MODE_PRIVATE);
        for (String hiddenAppIdStr : hiddenAppsPrefs.getStringSet(uuidString, new HashSet<String>())) {
            try {
                hiddenAppIds.add(Integer.parseInt(hiddenAppIdStr));
            } catch (NumberFormatException invalid) {
                LimeLog.warning("Ignoring invalid hidden application ID");
            }
        }

        String computerName = getIntent().getStringExtra(NAME_EXTRA);

        TextView label = findViewById(R.id.appListText);
        setTitle(computerName);
        label.setText(computerName);
        TextView hostSubtitle = findViewById(R.id.vibeAppHostSubtitle);
        if (hostSubtitle != null) {
            hostSubtitle.setText(R.string.vibe_pc_status_probing);
        }
        android.widget.EditText searchInput = findViewById(R.id.vibeAppSearchInput);
        if (searchInput != null) {
            searchInput.addTextChangedListener(new android.text.TextWatcher() {
                @Override
                public void beforeTextChanged(CharSequence s, int start, int count, int after) {}

                @Override
                public void onTextChanged(CharSequence s, int start, int before, int count) {
                    if (appGridAdapter != null) {
                        appGridAdapter.setSearchQuery(s != null ? s.toString() : "");
                        showStatus();
                    }
                }

                @Override
                public void afterTextChanged(android.text.Editable s) {}
            });
        }

        this.prefConfig = com.limelight.profiles.DeviceStreamSettings.read(this, getIntent().getStringExtra(UUID_EXTRA));

        findViewById(R.id.vvAppListRetry).setOnClickListener(v -> retry());
        findViewById(R.id.vvAppListDesktop).setOnClickListener(v -> {
            if (computer != null && rejectUnpaired(computer)) return;
            if (desktopAvailable()) startApp(new NvApp("Desktop", "desktop-main", 1, true), prefConfig.useVirtualDisplay);
            else endLoading();
        });
    }

    private void updateHiddenApps(boolean hideImmediately) {
        HashSet<String> hiddenAppIdStringSet = new HashSet<>();

        for (Integer hiddenAppId : hiddenAppIds) {
            hiddenAppIdStringSet.add(hiddenAppId.toString());
        }

        getSharedPreferences(HIDDEN_APPS_PREF_FILENAME, MODE_PRIVATE)
                .edit()
                .putStringSet(uuidString, hiddenAppIdStringSet)
                .apply();

        appGridAdapter.updateHiddenApps(hiddenAppIds, hideImmediately);
    }

    private String readCache() {
        try {
            return CacheHelper.readInputStreamToString(
                    CacheHelper.openCacheFileForInput(getCacheDir(), "applist", uuidString));
        } catch (IOException unavailable) {
            return null;
        }
    }

    private static List<NvApp> parseApps(String xml) {
        if (xml == null) return null;
        try {
            return NvHTTP.getAppListByReader(new StringReader(xml));
        } catch (IOException | XmlPullParserException | NumberFormatException invalid) {
            return null;
        }
    }

    private void applyCatalog(String xml, List<NvApp> apps, ComputerDetails details) {
        lastRawApplist = xml;
        lastRunningAppId = details.runningGameId;
        updateUiWithAppList(apps);
        updateUiWithServerinfo(details);
        endLoading();
    }

    private void retry() {
        beginLoading();
        if (managerBinder == null) {
            serviceBinder.unbind(this);
            bindServiceForApps();
        } else if (poller != null) {
            poller.start();
        }
    }

    private void bindServiceForApps() {
        if (!serviceBinder.bind(this, new Intent(this, ComputerManagerService.class),
                Service.BIND_AUTO_CREATE)) endLoading();
    }

    private void beginLoading() {
        loading = true;
        ui.removeCallbacks(deadline);
        ui.postDelayed(deadline, LOAD_TIMEOUT_MS);
        showStatus();
    }

    private void endLoading() {
        loading = false;
        ui.removeCallbacks(deadline);
        showStatus();
    }

    private boolean hostReady() {
        return managerBinder != null && computer != null && uuidString.equals(computer.uuid)
                && computer.state == ComputerDetails.State.ONLINE && computer.activeAddress != null
                && computer.pairState == PairingManager.PairState.PAIRED
                && !VibeEd25519IdentityManager.requiresPairing(this, uuidString);
    }

    private boolean desktopAvailable() {
        if (!hostReady() || lastRawApplist != null || !VibeHostDiscoveryBridge.isVspNativeOnlyComputer(computer)
                || (!showHiddenApps && hiddenAppIds.contains(1))) return false;
        var address = computer.activeAddress;
        var pin = new VibeEd25519IdentityManager(this)
                .findPinnedHostForSession(address.address, address.port, uuidString);
        return pin != null && uuidString.equals(VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(pin.serverPubKeyHex));
    }

    private void showStatus() {
        if (!inForeground || isFinishing()) return;
        int message = 0;
        boolean retry = false;
        if (!hostReady() || lastRawApplist == null) {
            message = loading ? R.string.vv_apps_loading : R.string.vv_apps_unavailable;
            retry = !loading;
        } else if (appGridAdapter.getCount() == 0) {
            if (appGridAdapter.getAllAppsSnapshot().isEmpty()) {
                message = loading ? R.string.vv_apps_loading : R.string.vv_apps_empty;
                retry = !loading;
            } else {
                TextView search = findViewById(R.id.vibeAppSearchInput);
                message = search.getText().toString().trim().isEmpty()
                        ? R.string.vv_apps_hidden : R.string.vv_apps_filtered;
            }
        }
        findViewById(R.id.vvAppListStatus).setVisibility(message == 0 ? View.GONE : View.VISIBLE);
        if (message != 0) this.<TextView>findViewById(R.id.vvAppListMessage).setText(message);
        findViewById(R.id.vvAppListRetry).setVisibility(retry ? View.VISIBLE : View.GONE);
        findViewById(R.id.vvAppListDesktop).setVisibility(retry && desktopAvailable() ? View.VISIBLE : View.GONE);
    }

    private void startApp(NvApp app, boolean withVirtualDisplay) {
        if (!inForeground || isFinishing() || (computer != null && rejectUnpaired(computer))) return;
        if (!hostReady()) {
            endLoading();
            return;
        }
        ServerHelper.doStart(this, app, computer, managerBinder, withVirtualDisplay);
    }

    @Override
    protected void onDestroy() {
        binding++;
        stopComputerUpdates();
        serviceBinder.unbind(this);
        managerBinder = null;
        ui.removeCallbacksAndMessages(null);
        Dialog.closeDialogs(this);
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();

        if (UiHelper.recreateIfNightModeStale(this)) {
            return;
        }

        UiHelper.showDecoderCrashDialog(this);

        if (uuidString != null) {
            prefConfig = com.limelight.profiles.DeviceStreamSettings.read(this, uuidString);
            if (appGridAdapter != null) {
                appGridAdapter.updateLayoutWithPreferences(this, prefConfig);
            }
        }
        if (isFinishing()) return;
        inForeground = true;
        beginLoading();
        if (managerBinder == null) bindServiceForApps();
        else startComputerUpdates();
    }

    @Override
    protected void onPause() {
        super.onPause();

        inForeground = false;
        ui.removeCallbacks(deadline);
        stopComputerUpdates();
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, @Nullable Intent data) {
        super.onActivityResult(requestCode, resultCode, data);

        if (requestCode == ShortcutHelper.REQUEST_CODE_EXPORT_ART_FILE) {
            if (resultCode == Activity.RESULT_OK && data != null && data.getData() != null) {
                Uri uri = data.getData();
                ShortcutHelper.writeArtFileToUri(this, uri);
            } else {
                ShortcutHelper.artFileContentToExport = null;
                if (resultCode == Activity.RESULT_CANCELED) {
                    Toast.makeText(this, R.string.file_export_cancelled, Toast.LENGTH_SHORT).show();
                }
            }
        }
    }

    @Override
    public void onCreateContextMenu(ContextMenu menu, View v, ContextMenuInfo menuInfo) {
        super.onCreateContextMenu(menu, v, menuInfo);

        AdapterContextMenuInfo info = (AdapterContextMenuInfo) menuInfo;
        if (!currentItem(info)) return;
        AppObject selectedApp = (AppObject) appGridAdapter.getItem(info.position);

        menu.setHeaderTitle(selectedApp.app.getAppName());

        if (lastRunningAppId == 0) {
            if (prefConfig.useVirtualDisplay) {
                menu.add(Menu.NONE, START_OR_RESUME_ID, 1, getResources().getString(R.string.applist_menu_start_primarydisplay));
            } else {
                menu.add(Menu.NONE, START_WITH_VDISPLAY, 1, getResources().getString(R.string.applist_menu_start_vdisplay));
            }
        } else {
            if (lastRunningAppId == selectedApp.app.getAppId()) {
                menu.add(Menu.NONE, START_OR_RESUME_ID, 1, getResources().getString(R.string.applist_menu_resume));
                menu.add(Menu.NONE, QUIT_ID, 2, getResources().getString(R.string.applist_menu_quit));
            }
            else {
                if (prefConfig.useVirtualDisplay) {
                    menu.add(Menu.NONE, START_WITH_QUIT_VDISPLAY, 1, getResources().getString(R.string.applist_menu_quit_and_start));
                    menu.add(Menu.NONE, START_WITH_QUIT, 2, getResources().getString(R.string.applist_menu_quit_and_start_primarydisplay));
                } else {
                    menu.add(Menu.NONE, START_WITH_QUIT, 1, getResources().getString(R.string.applist_menu_quit_and_start));
                    menu.add(Menu.NONE, START_WITH_QUIT_VDISPLAY, 2, getResources().getString(R.string.applist_menu_quit_and_start_vdisplay));
                }
            }
        }

        if (lastRunningAppId != selectedApp.app.getAppId() || selectedApp.isHidden) {
            MenuItem hideAppItem = menu.add(Menu.NONE, HIDE_APP_ID, 3, getResources().getString(R.string.applist_menu_hide_app));
            hideAppItem.setCheckable(true);
            hideAppItem.setChecked(selectedApp.isHidden);
        }

        menu.add(Menu.NONE, VIEW_DETAILS_ID, 4, getResources().getString(R.string.applist_menu_details));

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            ImageView appImageView = info.targetView.findViewById(R.id.grid_image);
            if (appImageView != null && UiHelper.drawableToBitmap(appImageView.getDrawable()) != null) {
                menu.add(Menu.NONE, CREATE_SHORTCUT_ID, 5, getResources().getString(R.string.applist_menu_scut));
            }
        }

        menu.add(Menu.NONE, EXPORT_LAUNCHER_FILE_ID, 6, getResources().getString(R.string.applist_menu_export_launcher));
    }

    private boolean currentItem(AdapterContextMenuInfo info) {
        return info != null && appGridAdapter != null && info.position >= 0
                && info.position < appGridAdapter.getCount() && appGridAdapter.getItemId(info.position) == info.id;
    }

    @Override
    public boolean onContextItemSelected(MenuItem item) {
        AdapterContextMenuInfo info = (AdapterContextMenuInfo) item.getMenuInfo();
        if (!currentItem(info)) return super.onContextItemSelected(item);
        final AppObject app = (AppObject) appGridAdapter.getItem(info.position);
        int itemId = item.getItemId();
        switch (itemId) {
            case START_WITH_QUIT:
            case START_WITH_QUIT_VDISPLAY:
            case START_OR_RESUME_ID:
            case START_WITH_VDISPLAY: {
                boolean withVirtual = itemId == START_WITH_VDISPLAY || itemId == START_WITH_QUIT_VDISPLAY;
                boolean confirmQuit = itemId == START_WITH_QUIT || itemId == START_WITH_QUIT_VDISPLAY;
                Runnable start = () -> startApp(app.app, withVirtual);
                Runnable proceed = confirmQuit ? () -> UiHelper.displayQuitConfirmationDialog(this, start, null) : start;
                if (withVirtual && !VibeHostDiscoveryBridge.isVirtualDisplayReady(computer)) {
                    UiHelper.displayVdisplayConfirmationDialog(this, computer, proceed, null);
                } else {
                    proceed.run();
                }
                return true;
            }

            case QUIT_ID: {
                UiHelper.displayQuitConfirmationDialog(this, () -> {
                    if (!inForeground || isFinishing() || rejectUnpaired(computer)
                            || lastRunningAppId != app.app.getAppId()) return;
                    ComputerManagerService.ApplistPoller current = poller;
                    ServerHelper.doQuit(this, computer, app.app, managerBinder, () -> {
                        if (current != null && current == poller) current.pollNow();
                    });
                }, null);
                return true;
            }
            case VIEW_DETAILS_ID: {
                Dialog.displayDialog(AppView.this, getResources().getString(R.string.title_details), app.app.toString(), false);
                return true;
            }

            case HIDE_APP_ID: {
                if (item.isChecked()) {
                    hiddenAppIds.remove(app.app.getAppId());
                } else {
                    hiddenAppIds.add(app.app.getAppId());
                }
                updateHiddenApps(false);
                return true;
            }

            case CREATE_SHORTCUT_ID: {
                ImageView appImageView = info.targetView.findViewById(R.id.grid_image);
                Bitmap appBits = UiHelper.drawableToBitmap(appImageView != null ? appImageView.getDrawable() : null);
                if (appBits == null || !shortcutHelper.createPinnedGameShortcut(computer, app.app, appBits)) {
                    Toast.makeText(AppView.this, getResources().getString(R.string.unable_to_pin_shortcut), Toast.LENGTH_LONG).show();
                }
                return true;
            }

            case EXPORT_LAUNCHER_FILE_ID: {
                if (app.app.getAppUUID() == null || app.app.getAppUUID().isEmpty()) {
                    UiHelper.displayConfirmationDialog(
                            AppView.this,
                            getResources().getString(R.string.title_export_sunshine_launcher_file),
                            getResources().getString(R.string.message_export_sunshine_launcher_file),
                            getResources().getString(R.string.proceed),
                            getResources().getString(R.string.cancel),
                            () -> shortcutHelper.exportLauncherFile(computer, app.app),
                            null
                    );
                } else {
                    shortcutHelper.exportLauncherFile(computer, app.app);
                }
                return true;
            }

            default: {
                return super.onContextItemSelected(item);
            }
        }
    }

    private void updateUiWithServerinfo(ComputerDetails details) {
        boolean updated = false;
        for (AppObject app : appGridAdapter.getAllAppsSnapshot()) {
            boolean running = app.app.getAppId() == details.runningGameId;
            if (app.isRunning != running) {
                app.isRunning = running;
                updated = true;
            }
        }
        if (updated) appGridAdapter.notifyDataSetChanged();
    }

    private void updateUiWithAppList(List<NvApp> appList) {
        Map<Integer, AppObject> previous = new HashMap<>();
        for (AppObject app : appGridAdapter.getAllAppsSnapshot()) {
            previous.put(app.app.getAppId(), app);
        }
        List<AppObject> apps = new ArrayList<>(appList.size());
        List<AppObject> added = new ArrayList<>();
        for (NvApp incoming : appList) {
            AppObject existing = previous.remove(incoming.getAppId());
            AppObject app = new AppObject(incoming);
            apps.add(app);
            if (existing == null) {
                added.add(app);
                shortcutHelper.enableAppShortcut(computer, incoming);
            }
        }
        for (AppObject removed : previous.values()) {
            shortcutHelper.disableAppShortcut(computer, removed.app, getString(R.string.app_removed_from_pc));
        }
        appGridAdapter.syncApps(apps, added);
        appGridAdapter.notifyDataSetChanged();
    }
    @Override
    public int getAdapterFragmentLayoutId() {
        PreferenceConfiguration effective = uuidString != null
                ? com.limelight.profiles.DeviceStreamSettings.read(AppView.this, uuidString)
                : PreferenceConfiguration.readPreferences(AppView.this);
        return effective.smallIconMode ? R.layout.app_grid_view_small : R.layout.app_grid_view;
    }

    @Override
    public void receiveAbsListView(AbsListView listView) {
        listView.setAdapter(appGridAdapter);
        listView.setOnItemClickListener(new OnItemClickListener() {
            @Override
            public void onItemClick(AdapterView<?> arg0, View arg1, int pos,
                                    long id) {
                AppObject app = (AppObject) appGridAdapter.getItem(pos);

                if (lastRunningAppId != 0) {
                    openContextMenu(arg1);
                } else {
                    if (prefConfig.useVirtualDisplay && !VibeHostDiscoveryBridge.isVirtualDisplayReady(computer)) {
                        UiHelper.displayVdisplayConfirmationDialog(
                                AppView.this,
                                computer,
                                () -> startApp(app.app, true),
                                null
                        );
                    } else {
                        startApp(app.app, prefConfig.useVirtualDisplay);
                    }
                }
            }
        });
        UiHelper.applyStatusBarPadding(listView);
        registerForContextMenu(listView);
        listView.requestFocus();
    }

    public static class AppObject {
        public final NvApp app;
        public boolean isRunning;
        public boolean isHidden;

        public AppObject(NvApp app) {
            if (app == null) {
                throw new IllegalArgumentException("app must not be null");
            }
            this.app = app;
        }

        @Override
        public String toString() {
            return app.getAppName();
        }
    }

    private void bindHostRouteSubtitle(@Nullable ComputerDetails details) {
        TextView hostSubtitle = findViewById(R.id.vibeAppHostSubtitle);
        if (hostSubtitle == null || details == null) {
            return;
        }
        int[] routeSpec = com.limelight.grid.PcGridAdapter.resolveRouteDisplaySpec(details);
        String addr = com.limelight.grid.PcGridAdapter.resolvePrimaryHostAddress(details);
        String route = getString(routeSpec[0]);
        hostSubtitle.setText(addr.isEmpty() ? route : (route + " · " + addr));
        hostSubtitle.setTextColor(androidx.core.content.ContextCompat.getColor(this, routeSpec[1]));
    }
}
