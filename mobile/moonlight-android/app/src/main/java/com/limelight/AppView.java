package com.limelight;

import java.io.IOException;
import java.io.StringReader;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Objects;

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
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import android.app.Activity;
import android.app.Service;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.drawable.BitmapDrawable;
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
    private VibeProgressDialog blockingLoadSpinner;
    private String lastRawApplist;
    private int lastRunningAppId;
    private boolean suspendGridUpdates;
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

    private volatile ComputerManagerService.ComputerManagerBinder managerBinder;
    private ComputerManagerListener activeComputerListener;
    private final SafeServiceBinder<ComputerManagerService.ComputerManagerBinder> serviceBinder =
            new SafeServiceBinder<>(
                    ComputerManagerService.ComputerManagerBinder.class,
                    "AppView->ComputerManagerService",
                    new SafeServiceBinder.Listener<ComputerManagerService.ComputerManagerBinder>() {
                        @Override
                        public void onConnected(final ComputerManagerService.ComputerManagerBinder localBinder) {
                            new Thread() {
                                @Override
                                public void run() {
                                    localBinder.waitForReady();
                                    if (!serviceBinder.isBindRequested()) {
                                        return;
                                    }

                                    computer = localBinder.getComputer(uuidString);
                                    if (computer == null) {
                                        finish();
                                        return;
                                    }

                                    shortcutHelper.createAppViewShortcut(computer, true, getIntent().getBooleanExtra(NEW_PAIR_EXTRA, false));
                                    shortcutHelper.reportComputerShortcutUsed(computer);

                                    try {
                                        prefConfig = com.limelight.profiles.DeviceStreamSettings.read(AppView.this, uuidString);
                                        appGridAdapter = new AppGridAdapter(AppView.this,
                                                prefConfig,
                                                computer, localBinder.getUniqueId(),
                                                showHiddenApps);
                                    } catch (Exception e) {
                                        e.printStackTrace();
                                        finish();
                                        return;
                                    }

                                    appGridAdapter.updateHiddenApps(hiddenAppIds, true);
                                    managerBinder = localBinder;

                                    populateAppGridWithCache();
                                    startComputerUpdates();
                                    runOnUiThread(() -> bindHostRouteSubtitle(computer));

                                    runOnUiThread(new Runnable() {
                                        @Override
                                        public void run() {
                                            if (isFinishing() || isChangingConfigurations()) {
                                                return;
                                            }
                                            try {
                                                getFragmentManager().beginTransaction()
                                                        .replace(R.id.appFragmentContainer, new AdapterFragment())
                                                        .commitAllowingStateLoss();
                                            } catch (IllegalStateException e) {
                                                e.printStackTrace();
                                            }
                                        }
                                    });
                                }
                            }.start();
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
        if (managerBinder == null || !inForeground) {
            return;
        }

        activeComputerListener = new ComputerManagerListener() {
            @Override
            public void notifyComputerUpdated(final ComputerDetails details) {
                if (suspendGridUpdates) {
                    return;
                }

                if (details.uuid == null || !details.uuid.equalsIgnoreCase(uuidString)) {
                    return;
                }

                if (details.state == ComputerDetails.State.OFFLINE) {
                    AppView.this.runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            Toast.makeText(AppView.this, R.string.lost_connection, Toast.LENGTH_SHORT).show();
                            finish();
                        }
                    });
                    return;
                }

                if (details.state == ComputerDetails.State.ONLINE && details.pairState != PairingManager.PairState.PAIRED) {
                    AppView.this.runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            shortcutHelper.disableComputerShortcut(details,
                                    getResources().getString(R.string.scut_not_paired));
                            Toast.makeText(AppView.this, R.string.scut_not_paired, Toast.LENGTH_SHORT).show();
                            finish();
                        }
                    });
                    return;
                }

                AppView.this.runOnUiThread(() -> bindHostRouteSubtitle(details));

                if (details.rawAppList == null || details.rawAppList.equals(lastRawApplist)) {
                    if (details.runningGameId != lastRunningAppId) {
                        lastRunningAppId = details.runningGameId;
                        updateUiWithServerinfo(details);
                    }
                    return;
                }

                lastRunningAppId = details.runningGameId;
                lastRawApplist = details.rawAppList;

                try {
                    updateUiWithAppList(NvHTTP.getAppListByReader(new StringReader(details.rawAppList)));
                    updateUiWithServerinfo(details);

                    if (blockingLoadSpinner != null) {
                        blockingLoadSpinner.dismiss();
                        blockingLoadSpinner = null;
                    }
                } catch (XmlPullParserException | IOException e) {
                    e.printStackTrace();
                }
            }
        };
        managerBinder.startPolling(activeComputerListener);

        if (poller == null) {
            poller = managerBinder.createAppListPoller(computer);
        }
        poller.start();
    }

    private void stopComputerUpdates() {
        if (poller != null) {
            poller.stop();
        }

        if (managerBinder != null) {
            ComputerManagerListener old = activeComputerListener;
            activeComputerListener = null;
            managerBinder.stopPolling(old);
        }

        if (appGridAdapter != null) {
            appGridAdapter.cancelQueuedOperations();
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        inForeground = true;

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

        SharedPreferences hiddenAppsPrefs = getSharedPreferences(HIDDEN_APPS_PREF_FILENAME, MODE_PRIVATE);
        for (String hiddenAppIdStr : hiddenAppsPrefs.getStringSet(uuidString, new HashSet<String>())) {
            hiddenAppIds.add(Integer.parseInt(hiddenAppIdStr));
        }

        String computerName = getIntent().getStringExtra(NAME_EXTRA);

        TextView label = findViewById(R.id.appListText);
        setTitle(computerName);
        label.setText(computerName);
        TextView hostSubtitle = findViewById(R.id.vibeAppHostSubtitle);
        if (hostSubtitle != null) {
            hostSubtitle.setText(R.string.vibe_pc_status_online_paired);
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
                    }
                }

                @Override
                public void afterTextChanged(android.text.Editable s) {}
            });
        }

        this.prefConfig = com.limelight.profiles.DeviceStreamSettings.read(this, getIntent().getStringExtra(UUID_EXTRA));

        serviceBinder.bind(this, new Intent(this, ComputerManagerService.class),
                Service.BIND_AUTO_CREATE);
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

    private void populateAppGridWithCache() {
        try {
            lastRawApplist = CacheHelper.readInputStreamToString(CacheHelper.openCacheFileForInput(getCacheDir(), "applist", uuidString));
            List<NvApp> applist = NvHTTP.getAppListByReader(new StringReader(lastRawApplist));
            updateUiWithAppList(applist);
            LimeLog.info("Loaded applist from cache");
        } catch (IOException | XmlPullParserException e) {
            if (lastRawApplist != null) {
                LimeLog.warning("Saved applist corrupted: " + lastRawApplist);
                e.printStackTrace();
            }
            LimeLog.info("Loading applist from the network");
            loadAppsBlocking();
        }
    }

    private void loadAppsBlocking() {
        blockingLoadSpinner = VibeProgressDialog.show(this, getResources().getString(R.string.applist_refresh_title),
                getResources().getString(R.string.applist_refresh_msg), true);
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();

        VibeProgressDialog.dismissFor(this);
        Dialog.closeDialogs(this);

        serviceBinder.unbind(this);
        managerBinder = null;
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
        inForeground = true;
        startComputerUpdates();

    }

    @Override
    protected void onPause() {
        super.onPause();

        inForeground = false;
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

    @Override
    public void onContextMenuClosed(Menu menu) {
    }

    @Override
    public boolean onContextItemSelected(MenuItem item) {
        AdapterContextMenuInfo info = (AdapterContextMenuInfo) item.getMenuInfo();
        final AppObject app = (AppObject) appGridAdapter.getItem(info.position);
        int itemId = item.getItemId();
        switch (itemId) {
            case START_WITH_QUIT:
            case START_WITH_QUIT_VDISPLAY: {
                boolean withVDiaplay = itemId == START_WITH_QUIT_VDISPLAY;
                if (withVDiaplay && !VibeHostDiscoveryBridge.isVirtualDisplayReady(computer)) {
                    UiHelper.displayVdisplayConfirmationDialog(
                        AppView.this,
                        computer,
                        () -> UiHelper.displayQuitConfirmationDialog(this, new Runnable() {
                            @Override
                            public void run() {
                                ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, true);
                            }
                        }, null),
                        null
                    );
                } else {
                    UiHelper.displayQuitConfirmationDialog(this, new Runnable() {
                        @Override
                        public void run() {
                            ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, withVDiaplay);
                        }
                    }, null);
                }
                return true;
            }

            case START_OR_RESUME_ID:
            case START_WITH_VDISPLAY: {
                boolean withVDiaplay = itemId == START_WITH_VDISPLAY;
                if (withVDiaplay && !VibeHostDiscoveryBridge.isVirtualDisplayReady(computer)) {
                    UiHelper.displayVdisplayConfirmationDialog(
                            AppView.this,
                            computer,
                            () -> ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, true),
                            null
                    );
                } else {
                    ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, withVDiaplay);
                }
                return true;
            }

            case QUIT_ID: {
                UiHelper.displayQuitConfirmationDialog(this, new Runnable() {
                    @Override
                    public void run() {
                        suspendGridUpdates = true;
                        ServerHelper.doQuit(AppView.this, computer,
                                app.app, managerBinder, new Runnable() {
                                    @Override
                                    public void run() {
                                        suspendGridUpdates = false;
                                        if (poller != null) {
                                            poller.pollNow();
                                        }
                                    }
                                });
                    }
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

    private void updateUiWithServerinfo(final ComputerDetails details) {
        AppView.this.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (appGridAdapter == null) {
                    return;
                }
                boolean updated = false;
                for (int i = 0; i < appGridAdapter.getCount(); i++) {
                    AppObject existingApp = (AppObject) appGridAdapter.getItem(i);
                    if (existingApp.isRunning && existingApp.app.getAppId() == details.runningGameId) {
                        return;
                    }
                    else if (existingApp.app.getAppId() == details.runningGameId) {
                        existingApp.isRunning = true;
                        updated = true;
                    }
                    else if (existingApp.isRunning) {
                        existingApp.isRunning = false;
                        updated = true;
                    }
                }

                if (updated) {
                    appGridAdapter.notifyDataSetChanged();
                }
            }
        });
    }

    private void updateUiWithAppList(final List<NvApp> appList) {
        AppView.this.runOnUiThread(new Runnable() {
            @Override
            public void run() {
                if (appGridAdapter == null) {
                    return;
                }
                List<AppObject> currentAll = appGridAdapter.getAllAppsSnapshot();
                Map<Integer, AppObject> existingById = new HashMap<>(currentAll.size() * 2 + 1);
                for (AppObject existing : currentAll) {
                    existingById.put(existing.app.getAppId(), existing);
                }

                List<AppObject> reconciled = new ArrayList<>(appList.size());
                List<AppObject> newlyAdded = new ArrayList<>();
                boolean updated = false;

                for (NvApp incoming : appList) {
                    AppObject existing = existingById.remove(incoming.getAppId());
                    if (existing != null) {
                        if (!Objects.equals(existing.app.getAppName(), incoming.getAppName())) {
                            existing.app.setAppName(incoming.getAppName());
                            updated = true;
                        }
                        if (existing.app.getAppIndex() != incoming.getAppIndex()) {
                            existing.app.setAppIndex(incoming.getAppIndex());
                            updated = true;
                        }
                        reconciled.add(existing);
                    } else {
                        AppObject added = new AppObject(incoming);
                        reconciled.add(added);
                        newlyAdded.add(added);
                        shortcutHelper.enableAppShortcut(computer, incoming);
                        updated = true;
                    }
                }

                for (AppObject removed : existingById.values()) {
                    shortcutHelper.disableAppShortcut(computer, removed.app, getString(R.string.app_removed_from_pc));
                    updated = true;
                }

                if (updated) {
                    appGridAdapter.syncApps(reconciled, newlyAdded);
                    appGridAdapter.notifyDataSetChanged();
                }
            }
        });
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
                                () -> ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, true),
                                null
                        );
                    } else {
                        ServerHelper.doStart(AppView.this, app.app, computer, managerBinder, prefConfig.useVirtualDisplay);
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
