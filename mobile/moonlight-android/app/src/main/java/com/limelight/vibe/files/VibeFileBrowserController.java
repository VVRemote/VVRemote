package com.limelight.vibe.files;

import android.content.Context;
import android.graphics.Typeface;
import android.os.Handler;
import android.os.Looper;
import android.text.Editable;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.ProgressBar;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.core.content.ContextCompat;

import com.limelight.Game;
import com.limelight.R;

import org.json.JSONArray;
import org.json.JSONObject;

import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/**
 * Shared UI controller for both standalone {@link VibeFileTransferActivity} and the in-stream
 * floating file browser / download manager sheet.
 */
public final class VibeFileBrowserController implements VibeFileTransferManager.Listener {

    public interface HostActions {
        void onCloseRequested();
        void onPickUploadFilesRequested(@NonNull VibeFileSessionPool.PairedHostTarget target, @NonNull String remoteDir);
        void onPickUploadFolderRequested(@NonNull VibeFileSessionPool.PairedHostTarget target, @NonNull String remoteDir);
    }

    private static final int ROW_SECTION = 0;
    private static final int ROW_COMMON_DIR = 1;
    private static final int ROW_DRIVE = 2;
    private static final int ROW_ENTRY = 3;

    private static final class BrowserRow {
        final int kind;
        final String title;
        final String fullPath;
        final boolean isDir;
        final long sizeBytes;
        final long freeBytes;
        final long mtimeMs;

        BrowserRow(int kind, String title, String fullPath, boolean isDir, long sizeBytes, long freeBytes, long mtimeMs) {
            this.kind = kind;
            this.title = title;
            this.fullPath = fullPath;
            this.isDir = isDir;
            this.sizeBytes = sizeBytes;
            this.freeBytes = freeBytes;
            this.mtimeMs = mtimeMs;
        }
    }

    private final Context ctx;
    private final HostActions hostActions;
    private final View rootView;
    private final ListView fileList;
    @Nullable private final StreamFileWindow.State positions;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final ExecutorService browseExecutor = Executors.newSingleThreadExecutor(r -> {
        Thread t = new Thread(r, "VibeFileBrowseRpc");
        t.setDaemon(true);
        return t;
    });

    private final List<VibeFileSessionPool.PairedHostTarget> targets = new ArrayList<>();
    @Nullable private VibeFileSessionPool.PairedHostTarget activeTarget;
    @Nullable private VibeFileSessionPool.BoundFileConnection cachedBrowseConn;
    private String currentPath = "";
    private String parentPath = "";
    private String filterQuery = "";
    private boolean showingTransfersTab = false;
    private boolean selectionMode = false;
    private int browseGeneration = 0;

    private final List<BrowserRow> allRows = new ArrayList<>();
    private final List<BrowserRow> filteredRows = new ArrayList<>();
    private final Set<String> selectedPaths = new LinkedHashSet<>();
    private final List<VibeFileTransferTask> taskRows = new ArrayList<>();

    private final TextView hostTitleView;
    private final TextView sendTargetHintView;
    private final TextView tabFilesView;
    private final TextView tabTransfersView;
    private final View pageFilesView;
    private final View pageTransfersView;
    private final View upBtn;
    private final LinearLayout breadcrumbContainer;
    private final View filterWrap;
    private final EditText filterInput;
    private final View statusWrap;
    private final View statusSpinner;
    private final TextView statusText;
    private final View selectionBar;
    private final TextView selectedCountText;
    private final TextView transferEmptyText;

    private final BrowserAdapter browserAdapter = new BrowserAdapter();
    private final TransferAdapter transferAdapter = new TransferAdapter();

    public VibeFileBrowserController(
            @NonNull Context ctx,
            @NonNull ViewGroup parent,
            @Nullable String preferredPcUuid,
            boolean startOnTransfersTab,
            @NonNull HostActions hostActions
    ) {
        this(ctx, parent, preferredPcUuid, startOnTransfersTab, hostActions, null);
    }

    VibeFileBrowserController(Context ctx, ViewGroup parent, @Nullable String preferredPcUuid,
                              boolean startOnTransfersTab, HostActions hostActions,
                              @Nullable StreamFileWindow.State positions) {
        this.positions = positions;
        this.ctx = ctx;
        this.hostActions = hostActions;
        this.rootView = LayoutInflater.from(ctx).inflate(R.layout.vibe_file_transfer_panel, parent, false);

        this.hostTitleView = rootView.findViewById(R.id.vibeFtHostTitle);
        this.sendTargetHintView = rootView.findViewById(R.id.vibeFtSendTargetHint);
        this.tabFilesView = rootView.findViewById(R.id.vibeFtTabFiles);
        this.tabTransfersView = rootView.findViewById(R.id.vibeFtTabTransfers);
        this.pageFilesView = rootView.findViewById(R.id.vibeFtPageFiles);
        this.pageTransfersView = rootView.findViewById(R.id.vibeFtPageTransfers);
        this.upBtn = rootView.findViewById(R.id.vibeFtUpBtn);
        this.breadcrumbContainer = rootView.findViewById(R.id.vibeFtBreadcrumbContainer);
        this.filterWrap = rootView.findViewById(R.id.vibeFtFilterWrap);
        this.filterInput = rootView.findViewById(R.id.vibeFtFilterInput);
        this.statusWrap = rootView.findViewById(R.id.vibeFtBrowserStatusWrap);
        this.statusSpinner = rootView.findViewById(R.id.vibeFtBrowserSpinner);
        this.statusText = rootView.findViewById(R.id.vibeFtBrowserStatusText);
        this.selectionBar = rootView.findViewById(R.id.vibeFtSelectionBar);
        this.selectedCountText = rootView.findViewById(R.id.vibeFtSelectedCountText);
        this.transferEmptyText = rootView.findViewById(R.id.vibeFtTransferEmptyText);

        fileList = rootView.findViewById(R.id.vibeFtFileList);
        fileList.setAdapter(browserAdapter);
        ListView transferList = rootView.findViewById(R.id.vibeFtTransferList);
        transferList.setAdapter(transferAdapter);

        bindControls();
        reloadPairedTargets(preferredPcUuid);
        switchTab(startOnTransfersTab);
        VibeFileTransferManager.getInstance(ctx).addListener(this);
        if (activeTarget != null) {
            loadDirectory(positions == null ? "" : positions.path(activeTarget.pinnedServerHex));
        } else {
            showBrowserStatus(false, ctx.getString(R.string.vsp_ft_no_paired_pc));
        }
    }

    @NonNull
    public View getView() {
        return rootView;
    }

    @Nullable
    public VibeFileSessionPool.PairedHostTarget getActiveTarget() {
        return activeTarget;
    }

    @NonNull
    public String getCurrentRemoteDir() {
        return currentPath;
    }

    public boolean handleBackPressed() {
        if (showingTransfersTab) {
            switchTab(false);
            return true;
        }
        if (selectionMode) {
            clearSelection();
            return true;
        }
        if (!currentPath.isEmpty()) {
            loadDirectory(parentPath);
            return true;
        }
        return false;
    }

    public void destroy() {
        ++browseGeneration;
        if (positions != null && activeTarget != null && filterQuery.isEmpty()) {
            positions.rememberScroll(activeTarget.pinnedServerHex, currentPath, fileList);
        }
        VibeFileTransferManager.getInstance(ctx).removeListener(this);
        browseExecutor.execute(this::releaseCachedConnection);
        browseExecutor.shutdown();
    }

    private void releaseCachedConnection() {
        if (cachedBrowseConn != null) {
            cachedBrowseConn.release(VibeFileSessionPool.backend());
            cachedBrowseConn = null;
        }
    }

    private void reloadPairedTargets(@Nullable String preferredUuid) {
        targets.clear();
        targets.addAll(VibeFileSessionPool.discoverPairedTargets(ctx));
        activeTarget = null;
        if (!TextUtils.isEmpty(preferredUuid)) {
            for (VibeFileSessionPool.PairedHostTarget t : targets) {
                if (preferredUuid.equalsIgnoreCase(t.pcUuid)) {
                    activeTarget = t;
                    break;
                }
            }
        }
        if (ctx instanceof Game) {
            activeTarget = VibeFileSessionPool.liveTarget((Game) ctx);
        } else if (positions == null && activeTarget == null && TextUtils.isEmpty(preferredUuid) && !targets.isEmpty()) {
            activeTarget = targets.get(0);
        }
        refreshHeaderLabels();
    }

    private void refreshHeaderLabels() {
        if (activeTarget == null) {
            hostTitleView.setText(R.string.vsp_ft_title);
        } else if (targets.size() > 1) {
            hostTitleView.setText(activeTarget.displayName + " ▾");
        } else {
            hostTitleView.setText(activeTarget.displayName);
        }
        if (currentPath.isEmpty()) {
            sendTargetHintView.setText(R.string.vsp_ft_send_target_default);
        } else {
            sendTargetHintView.setText(ctx.getString(R.string.vsp_ft_send_target_dir, currentPath));
        }
    }

    private void bindControls() {
        rootView.findViewById(R.id.vibeFtCloseBtn).setOnClickListener(v -> hostActions.onCloseRequested());
        rootView.findViewById(R.id.vibeFtHostSwitcher).setOnClickListener(v -> {
            if (targets.isEmpty() || (targets.size() == 1 && activeTarget != null)) return;
            CharSequence[] names = new CharSequence[targets.size()];
            for (int i = 0; i < targets.size(); i++) names[i] = targets.get(i).displayName;
            new AlertDialog.Builder(ctx, R.style.VibeAlertDialogTheme)
                    .setTitle(R.string.vsp_ft_switch_pc)
                    .setItems(names, (d, which) -> {
                        if (which >= 0 && which < targets.size()) {
                            activeTarget = targets.get(which);
                            currentPath = parentPath = "";
                            allRows.clear();
                            applyRowFilter();
                            refreshHeaderLabels();
                            browseExecutor.execute(this::releaseCachedConnection);
                            clearSelection();
                            loadDirectory(positions == null ? "" : positions.path(activeTarget.pinnedServerHex));
                        }
                    })
                    .show();
        });

        rootView.findViewById(R.id.vibeFtSendFileBtn).setOnClickListener(v -> {
            if (activeTarget == null) {
                Toast.makeText(ctx, R.string.vsp_ft_no_paired_pc, Toast.LENGTH_SHORT).show();
                return;
            }
            hostActions.onPickUploadFilesRequested(activeTarget, currentPath);
        });
        rootView.findViewById(R.id.vibeFtSendFolderBtn).setOnClickListener(v -> {
            if (activeTarget == null) {
                Toast.makeText(ctx, R.string.vsp_ft_no_paired_pc, Toast.LENGTH_SHORT).show();
                return;
            }
            hostActions.onPickUploadFolderRequested(activeTarget, currentPath);
        });

        tabFilesView.setOnClickListener(v -> switchTab(false));
        tabTransfersView.setOnClickListener(v -> switchTab(true));
        upBtn.setOnClickListener(v -> loadDirectory(parentPath));
        rootView.findViewById(R.id.vibeFtRefreshBtn).setOnClickListener(v -> loadDirectory(currentPath));

        filterInput.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
            @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
            @Override
            public void afterTextChanged(Editable s) {
                filterQuery = s != null ? s.toString().trim().toLowerCase(Locale.ROOT) : "";
                applyRowFilter();
            }
        });

        rootView.findViewById(R.id.vibeFtSelectAllBtn).setOnClickListener(v -> {
            for (BrowserRow r : filteredRows) {
                if (r.kind == ROW_ENTRY) selectedPaths.add(r.fullPath);
            }
            syncSelectionBar();
            browserAdapter.notifyDataSetChanged();
        });
        rootView.findViewById(R.id.vibeFtClearSelectBtn).setOnClickListener(v -> clearSelection());
        rootView.findViewById(R.id.vibeFtBatchFetchBtn).setOnClickListener(v -> {
            if (activeTarget == null || selectedPaths.isEmpty()) return;
            int count = 0;
            for (BrowserRow r : allRows) {
                if (r.kind == ROW_ENTRY && selectedPaths.contains(r.fullPath)) {
                    VibeFileTransferManager.getInstance(ctx).enqueueDownload(
                            activeTarget, r.fullPath, r.title, r.isDir, r.sizeBytes);
                    count++;
                }
            }
            clearSelection();
            if (count > 0) switchTab(true);
        });
        rootView.findViewById(R.id.vibeFtClearDoneBtn).setOnClickListener(v ->
                VibeFileTransferManager.getInstance(ctx).clearCompletedAndCancelled());
    }

    public void switchTab(boolean transfersTab) {
        this.showingTransfersTab = transfersTab;
        tabFilesView.setSelected(!transfersTab);
        tabTransfersView.setSelected(transfersTab);
        int activeColor = ContextCompat.getColor(ctx, R.color.vibe_primary);
        int mutedColor = ContextCompat.getColor(ctx, R.color.vibe_on_surface_variant);
        tabFilesView.setTextColor(!transfersTab ? activeColor : mutedColor);
        tabFilesView.setTypeface(!transfersTab ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        tabTransfersView.setTextColor(transfersTab ? activeColor : mutedColor);
        tabTransfersView.setTypeface(transfersTab ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        pageFilesView.setVisibility(!transfersTab ? View.VISIBLE : View.GONE);
        pageTransfersView.setVisibility(transfersTab ? View.VISIBLE : View.GONE);
    }

    public void loadDirectory(@NonNull final String targetPath) {
        final VibeFileSessionPool.PairedHostTarget hostTarget = activeTarget;
        if (hostTarget == null) {
            showBrowserStatus(false, ctx.getString(R.string.vsp_ft_no_paired_pc));
            return;
        }
        final int gen = ++browseGeneration;
        clearSelection();
        showBrowserStatus(true, ctx.getString(R.string.vsp_ft_connecting));

        browseExecutor.execute(() -> {
            VibeFileSessionPool.TransportBackend backend = VibeFileSessionPool.backend();
            if (cachedBrowseConn == null) {
                cachedBrowseConn = VibeFileSessionPool.acquireConnection(
                        ctx, hostTarget.pinnedServerHex, hostTarget.candidateEndpoints);
            }
            String rawJson = null;
            if (cachedBrowseConn != null) {
                rawJson = backend.listDirJson(cachedBrowseConn.handle, cachedBrowseConn.isStreamClient, targetPath);
                if (TextUtils.isEmpty(rawJson)) {
                    releaseCachedConnection();
                    cachedBrowseConn = VibeFileSessionPool.acquireConnection(
                            ctx, hostTarget.pinnedServerHex, hostTarget.candidateEndpoints);
                    if (cachedBrowseConn != null) {
                        rawJson = backend.listDirJson(cachedBrowseConn.handle, cachedBrowseConn.isStreamClient, targetPath);
                    }
                }
            }
            final String finalJson = rawJson;
            mainHandler.post(() -> {
                if (gen != browseGeneration) return;
                if (TextUtils.isEmpty(finalJson)) {
                    allRows.clear();
                    applyRowFilter();
                    showBrowserStatus(false, ctx.getString(R.string.vsp_ft_connect_failed));
                    return;
                }
                parseAndRenderDirectoryJson(targetPath, finalJson);
            });
        });
    }

    private void parseAndRenderDirectoryJson(@NonNull String requestedPath, @NonNull String rawJson) {
        try {
            JSONObject obj = new JSONObject(rawJson);
            if (!obj.optBoolean("ok", true)) {
                String error = obj.optString("error", ctx.getString(R.string.vsp_ft_connect_failed));
                if (positions != null && activeTarget != null
                        && positions.unavailable(activeTarget.pinnedServerHex, requestedPath, error)) {
                    currentPath = parentPath = "";
                    refreshHeaderLabels();
                    loadDirectory("");
                } else showBrowserStatus(false, error);
                return;
            }
            String mode = obj.optString("mode", requestedPath.isEmpty() ? "roots" : "dir");
            allRows.clear();
            if ("roots".equals(mode)) {
                currentPath = "";
                parentPath = "";
                JSONArray folders = obj.optJSONArray("quick_dirs");
                if (folders != null && folders.length() > 0) {
                    allRows.add(new BrowserRow(ROW_SECTION, ctx.getString(R.string.vsp_ft_common_dirs), "", true, 0L, 0L, 0L));
                    for (int i = 0; i < folders.length(); i++) {
                        JSONObject f = folders.optJSONObject(i);
                        if (f == null) continue;
                        String p = f.optString("path", "");
                        if (p.isEmpty()) continue;
                        String title;
                        switch (f.optString("kind")) {
                            case "desktop": title = ctx.getString(R.string.file_shortcut_desktop); break;
                            case "downloads": title = ctx.getString(R.string.file_shortcut_downloads); break;
                            case "documents": title = ctx.getString(R.string.file_shortcut_documents); break;
                            default: continue;
                        }
                        allRows.add(new BrowserRow(ROW_COMMON_DIR, title, p, true, 0L, 0L, 0L));
                    }
                }
                JSONArray drives = obj.optJSONArray("drives");
                if (drives != null && drives.length() > 0) {
                    allRows.add(new BrowserRow(ROW_SECTION, ctx.getString(R.string.vsp_ft_all_drives), "", true, 0L, 0L, 0L));
                    for (int i = 0; i < drives.length(); i++) {
                        JSONObject d = drives.optJSONObject(i);
                        if (d == null) continue;
                        String p = d.optString("path", "");
                        if (p.isEmpty()) continue;
                        allRows.add(new BrowserRow(
                                ROW_DRIVE,
                                d.optString("label", p),
                                p,
                                true,
                                d.optLong("total_bytes", 0L),
                                d.optLong("free_bytes", 0L),
                                0L));
                    }
                }
            } else {
                currentPath = obj.optString("path", requestedPath);
                parentPath = obj.optString("parent", "");
                String sep = currentPath.contains("\\") ? "\\" : "/";
                String baseTrim = (currentPath.endsWith("\\") || currentPath.endsWith("/"))
                        ? currentPath.substring(0, currentPath.length() - 1) : currentPath;
                JSONArray entries = obj.optJSONArray("entries");
                if (entries != null) {
                    for (int i = 0; i < entries.length(); i++) {
                        JSONObject e = entries.optJSONObject(i);
                        if (e == null) continue;
                        String name = e.optString("name", "");
                        if (name.isEmpty()) continue;
                        boolean isDir = e.optBoolean("is_dir", false);
                        String full = baseTrim + sep + name;
                        allRows.add(new BrowserRow(
                                ROW_ENTRY, name, full, isDir,
                                e.optLong("size", 0L), 0L, e.optLong("mtime_ms", 0L)));
                    }
                }
            }

            upBtn.setVisibility(currentPath.isEmpty() ? View.GONE : View.VISIBLE);
            filterWrap.setVisibility(currentPath.isEmpty() ? View.GONE : View.VISIBLE);
            if (currentPath.isEmpty() && !filterQuery.isEmpty()) {
                filterQuery = "";
                filterInput.setText("");
            }
            refreshHeaderLabels();
            rebuildBreadcrumbs();
            applyRowFilter();
            if (positions != null && activeTarget != null)
                positions.loaded(activeTarget.pinnedServerHex, currentPath, fileList);
            if (allRows.isEmpty()) {
                showBrowserStatus(false, ctx.getString(R.string.vsp_ft_empty_dir));
            } else {
                statusWrap.setVisibility(View.GONE);
            }
        } catch (Exception e) {
            showBrowserStatus(false, ctx.getString(R.string.vsp_ft_connect_failed));
        }
    }

    private void rebuildBreadcrumbs() {
        breadcrumbContainer.removeAllViews();
        addBreadcrumbChip(ctx.getString(R.string.vsp_ft_this_pc), "", currentPath.isEmpty());
        if (currentPath.isEmpty()) return;

        String norm = currentPath.replace('/', '\\');
        boolean unixRoot = currentPath.startsWith("/");
        String[] segs = norm.split("\\\\");
        StringBuilder accum = new StringBuilder(unixRoot ? "/" : "");
        for (int i = 0; i < segs.length; i++) {
            String s = segs[i].trim();
            if (s.isEmpty()) continue;
            if (accum.length() > 0 && accum.charAt(accum.length() - 1) != '/' && accum.charAt(accum.length() - 1) != '\\') {
                accum.append(unixRoot ? '/' : '\\');
            }
            accum.append(s);
            String target = accum.toString();
            if (!unixRoot && target.length() == 2 && target.charAt(1) == ':') {
                target = target + "\\";
            }
            boolean isLast = (i == segs.length - 1);
            TextView sepTv = new TextView(ctx);
            sepTv.setText(" › ");
            sepTv.setTextSize(12f);
            sepTv.setTextColor(ContextCompat.getColor(ctx, R.color.vibe_on_surface_variant));
            breadcrumbContainer.addView(sepTv);
            addBreadcrumbChip(s, target, isLast);
        }
    }

    private void addBreadcrumbChip(@NonNull String label, @NonNull final String path, boolean active) {
        TextView chip = new TextView(ctx);
        chip.setText(label);
        chip.setTextSize(12f);
        chip.setPadding(18, 6, 18, 6);
        chip.setBackgroundResource(R.drawable.vibe_bg_icon_btn);
        chip.setTextColor(ContextCompat.getColor(ctx, active ? R.color.vibe_primary : R.color.vibe_on_surface));
        chip.setTypeface(active ? Typeface.DEFAULT_BOLD : Typeface.DEFAULT);
        chip.setOnClickListener(v -> loadDirectory(path));
        breadcrumbContainer.addView(chip);
    }

    private void applyRowFilter() {
        filteredRows.clear();
        for (BrowserRow r : allRows) {
            if (filterQuery.isEmpty() || r.kind == ROW_SECTION
                    || r.title.toLowerCase(Locale.ROOT).contains(filterQuery)) {
                filteredRows.add(r);
            }
        }
        browserAdapter.notifyDataSetChanged();
    }

    private void showBrowserStatus(boolean loading, @NonNull String message) {
        statusWrap.setVisibility(View.VISIBLE);
        statusSpinner.setVisibility(loading ? View.VISIBLE : View.GONE);
        statusText.setText(message);
    }

    private void toggleRowSelected(@NonNull BrowserRow row) {
        if (row.kind != ROW_ENTRY) return;
        selectionMode = true;
        if (!selectedPaths.remove(row.fullPath)) {
            selectedPaths.add(row.fullPath);
        }
        if (selectedPaths.isEmpty()) selectionMode = false;
        syncSelectionBar();
        browserAdapter.notifyDataSetChanged();
    }

    private void clearSelection() {
        selectionMode = false;
        selectedPaths.clear();
        syncSelectionBar();
        browserAdapter.notifyDataSetChanged();
    }

    private void syncSelectionBar() {
        selectionBar.setVisibility(selectionMode && !selectedPaths.isEmpty() ? View.VISIBLE : View.GONE);
        selectedCountText.setText(ctx.getString(R.string.vsp_ft_selected_count, selectedPaths.size()));
    }

    private void queueSingleDownload(@NonNull BrowserRow row) {
        if (activeTarget == null) return;
        VibeFileTransferManager.getInstance(ctx).enqueueDownload(
                activeTarget, row.fullPath, row.title, row.isDir, row.sizeBytes);
        Toast.makeText(ctx, ctx.getString(R.string.vsp_ft_toast_queued_download, row.title), Toast.LENGTH_SHORT).show();
    }

    @Override
    public void onTasksChanged(@NonNull List<VibeFileTransferTask> snapshot) {
        taskRows.clear();
        taskRows.addAll(snapshot);
        int active = 0;
        for (VibeFileTransferTask t : snapshot) {
            if (t.isActiveOrQueued()) active++;
        }
        tabTransfersView.setText(active > 0
                ? ctx.getString(R.string.vsp_ft_tab_transfers_count, active)
                : ctx.getString(R.string.vsp_ft_tab_transfers));
        transferEmptyText.setVisibility(taskRows.isEmpty() ? View.VISIBLE : View.GONE);
        transferAdapter.notifyDataSetChanged();
    }

    private final class BrowserAdapter extends BaseAdapter {
        private final SimpleDateFormat dateFmt = new SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.ROOT);

        @Override public int getCount() { return filteredRows.size(); }
        @Override public Object getItem(int position) { return filteredRows.get(position); }
        @Override public long getItemId(int position) { return position; }

        @Override
        public View getView(int position, View convertView, ViewGroup parent) {
            View v = convertView != null ? convertView
                    : LayoutInflater.from(ctx).inflate(R.layout.vibe_file_entry_row, parent, false);
            final BrowserRow row = filteredRows.get(position);
            TextView secHeader = v.findViewById(R.id.vibeFileSectionHeader);
            View card = v.findViewById(R.id.vibeFileRowCard);
            if (row.kind == ROW_SECTION) {
                secHeader.setVisibility(View.VISIBLE);
                secHeader.setText(row.title);
                card.setVisibility(View.GONE);
                return v;
            }
            secHeader.setVisibility(View.GONE);
            card.setVisibility(View.VISIBLE);

            CheckBox cb = v.findViewById(R.id.vibeFileCheck);
            ImageView icon = v.findViewById(R.id.vibeFileIcon);
            TextView name = v.findViewById(R.id.vibeFileName);
            TextView meta = v.findViewById(R.id.vibeFileMeta);
            ProgressBar capBar = v.findViewById(R.id.vibeDriveCapacityBar);
            TextView fetchBtn = v.findViewById(R.id.vibeFileFetchBtn);

            name.setText(row.title);
            icon.setImageResource(row.isDir ? R.drawable.ic_vibe_folder : R.drawable.ic_vibe_file);
            icon.setColorFilter(ContextCompat.getColor(ctx,
                    row.isDir ? R.color.vibe_primary : R.color.vibe_on_surface_variant));

            if (row.kind == ROW_DRIVE) {
                cb.setVisibility(View.GONE);
                fetchBtn.setVisibility(View.GONE);
                capBar.setVisibility(row.sizeBytes > 0L ? View.VISIBLE : View.GONE);
                if (row.sizeBytes > 0L) {
                    long used = Math.max(0L, row.sizeBytes - row.freeBytes);
                    capBar.setProgress((int) Math.min(100L, (used * 100L) / row.sizeBytes));
                    meta.setText(ctx.getString(R.string.vsp_ft_drive_capacity,
                            VibeFileTransferTask.formatBytes(row.freeBytes),
                            VibeFileTransferTask.formatBytes(row.sizeBytes)));
                } else {
                    meta.setText(row.fullPath);
                }
            } else if (row.kind == ROW_COMMON_DIR) {
                cb.setVisibility(View.GONE);
                capBar.setVisibility(View.GONE);
                fetchBtn.setVisibility(View.GONE);
                meta.setText(row.fullPath);
            } else {
                capBar.setVisibility(View.GONE);
                cb.setVisibility(selectionMode ? View.VISIBLE : View.GONE);
                cb.setChecked(selectedPaths.contains(row.fullPath));
                cb.setOnClickListener(view -> toggleRowSelected(row));
                fetchBtn.setVisibility(selectionMode ? View.GONE : View.VISIBLE);
                fetchBtn.setOnClickListener(view -> queueSingleDownload(row));
                String timePart = row.mtimeMs > 0L ? (" · " + dateFmt.format(new Date(row.mtimeMs))) : "";
                meta.setText((row.isDir
                        ? ctx.getString(R.string.vsp_ft_folder_tag)
                        : VibeFileTransferTask.formatBytes(row.sizeBytes)) + timePart);
            }

            card.setOnClickListener(view -> {
                if (selectionMode && row.kind == ROW_ENTRY) {
                    toggleRowSelected(row);
                } else if (row.isDir) {
                    loadDirectory(row.fullPath);
                } else {
                    queueSingleDownload(row);
                }
            });
            card.setOnLongClickListener(view -> {
                if (row.kind == ROW_ENTRY) {
                    toggleRowSelected(row);
                    return true;
                }
                return false;
            });
            return v;
        }
    }

    private final class TransferAdapter extends BaseAdapter {
        @Override public int getCount() { return taskRows.size(); }
        @Override public Object getItem(int position) { return taskRows.get(position); }
        @Override public long getItemId(int position) { return taskRows.get(position).taskId; }

        @Override
        public View getView(int position, View convertView, ViewGroup parent) {
            View v = convertView != null ? convertView
                    : LayoutInflater.from(ctx).inflate(R.layout.vibe_transfer_task_row, parent, false);
            final VibeFileTransferTask task = taskRows.get(position);
            TextView badge = v.findViewById(R.id.vibeTaskBadge);
            TextView title = v.findViewById(R.id.vibeTaskTitle);
            TextView status = v.findViewById(R.id.vibeTaskStatus);
            ProgressBar progress = v.findViewById(R.id.vibeTaskProgress);
            TextView primary = v.findViewById(R.id.vibeTaskPrimaryBtn);
            TextView secondary = v.findViewById(R.id.vibeTaskSecondaryBtn);

            int dirRes = task.direction == VibeFileTransferTask.Direction.UPLOAD
                    ? R.string.vsp_ft_dir_upload
                    : (task.direction == VibeFileTransferTask.Direction.HOST_PUSH
                    ? R.string.vsp_ft_dir_host_push : R.string.vsp_ft_dir_download);
            badge.setText(ctx.getString(dirRes) + (task.isFolder ? (" · " + ctx.getString(R.string.vsp_ft_folder_tag)) : ""));
            title.setText(task.isFolder && task.totalFiles > 1
                    ? (task.title + " (" + task.doneFiles + "/" + task.totalFiles + ")")
                    : task.title);

            progress.setProgress(task.progressPermille());
            VibeFileTransferManager mgr = VibeFileTransferManager.getInstance(ctx);

            if (task.status == VibeFileTransferTask.Status.RUNNING || task.status == VibeFileTransferTask.Status.QUEUED) {
                String spd = VibeFileTransferTask.formatSpeed(task.speedBytesPerSec);
                String prog = VibeFileTransferTask.formatBytes(task.doneBytes) + " / "
                        + VibeFileTransferTask.formatBytes(task.totalBytes);
                status.setText(!spd.isEmpty() ? (prog + " · " + spd) : prog);
                primary.setVisibility(View.VISIBLE);
                primary.setText(R.string.vsp_ft_action_pause);
                primary.setOnClickListener(btn -> mgr.pauseTask(task.taskId));
                secondary.setVisibility(View.VISIBLE);
                secondary.setText(R.string.vsp_ft_action_cancel);
                secondary.setOnClickListener(btn -> mgr.cancelOrRemoveTask(task.taskId));
            } else if (task.status == VibeFileTransferTask.Status.PAUSED
                    || (task.status == VibeFileTransferTask.Status.FAILED && task.resumable)) {
                status.setText(!TextUtils.isEmpty(task.statusDetail)
                        ? task.statusDetail : ctx.getString(R.string.vsp_ft_status_paused));
                primary.setVisibility(View.VISIBLE);
                primary.setText(R.string.vsp_ft_action_resume);
                primary.setOnClickListener(btn -> mgr.resumeTask(task.taskId));
                secondary.setVisibility(View.VISIBLE);
                secondary.setText(R.string.vsp_ft_action_cancel);
                secondary.setOnClickListener(btn -> mgr.cancelOrRemoveTask(task.taskId));
            } else if (task.status == VibeFileTransferTask.Status.COMPLETED) {
                status.setText(!TextUtils.isEmpty(task.statusDetail) ? task.statusDetail : "");
                if (task.direction != VibeFileTransferTask.Direction.UPLOAD) {
                    primary.setVisibility(View.VISIBLE);
                    primary.setText(R.string.vsp_ft_action_open);
                    primary.setOnClickListener(btn -> VibeFileStorageHelper.openCompletedTask(ctx, task));
                    secondary.setVisibility(task.isFolder ? View.GONE : View.VISIBLE);
                    secondary.setText(R.string.vsp_ft_action_share);
                    secondary.setOnClickListener(btn -> VibeFileStorageHelper.shareCompletedTask(ctx, task));
                } else {
                    primary.setVisibility(View.GONE);
                    secondary.setVisibility(View.VISIBLE);
                    secondary.setText(R.string.vsp_ft_action_remove);
                    secondary.setOnClickListener(btn -> mgr.cancelOrRemoveTask(task.taskId));
                }
            } else {
                status.setText(!TextUtils.isEmpty(task.statusDetail)
                        ? task.statusDetail : ctx.getString(R.string.vsp_ft_status_src_deleted));
                primary.setVisibility(View.GONE);
                secondary.setVisibility(View.VISIBLE);
                secondary.setText(R.string.vsp_ft_action_remove);
                secondary.setOnClickListener(btn -> mgr.cancelOrRemoveTask(task.taskId));
            }
            return v;
        }
    }
}
