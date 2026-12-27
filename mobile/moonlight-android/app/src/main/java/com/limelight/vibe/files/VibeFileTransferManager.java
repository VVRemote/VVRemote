package com.limelight.vibe.files;

import android.content.Context;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.TextUtils;
import android.widget.Toast;

import androidx.annotation.NonNull;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.vibe.VibeSessionCoordinator;

import org.json.JSONObject;

import java.io.FileNotFoundException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Singleton bidirectional resumable file &amp; folder transfer queue and active-stream offer watcher.
 */
public final class VibeFileTransferManager {

    public interface Listener {
        void onTasksChanged(@NonNull List<VibeFileTransferTask> snapshot);
    }

    private static volatile VibeFileTransferManager sInstance;

    private final Context appContext;
    private final Handler mainHandler = new Handler(Looper.getMainLooper());
    private final ExecutorService transferWorkers = Executors.newFixedThreadPool(2, r -> {
        Thread t = new Thread(r, "VibeFileTransferWorker");
        t.setDaemon(true);
        return t;
    });
    private ScheduledExecutorService offerPoller;
    private final AtomicLong nextTaskId = new AtomicLong(1L);
    private final CopyOnWriteArrayList<VibeFileTransferTask> tasks = new CopyOnWriteArrayList<>();
    private final CopyOnWriteArrayList<Listener> listeners = new CopyOnWriteArrayList<>();
    private volatile long lastUiNotifyUptimeMs = 0L;

    private VibeFileTransferManager(@NonNull Context context) {
        this.appContext = context.getApplicationContext();
    }

    /** Mesh-only background operation must not wake a file-offer poller.
     * Independent uploads and downloads continue when the stream closes. */
    public static synchronized void watchCurrentStream() {
        Game live = Game.getActiveSession();
        if (live == null) {
            if (sInstance != null && sInstance.offerPoller != null) {
                sInstance.offerPoller.shutdown();
                sInstance.offerPoller = null;
            }
            return;
        }
        if (live.getBaseContext() == null || live.getVibeSessionCoordinator() == null) return;
        VibeFileTransferManager manager = getInstance(live);
        if (manager.offerPoller != null) return;
        manager.offerPoller = Executors.newSingleThreadScheduledExecutor(r -> {
            Thread t = new Thread(r, "VibeHostOfferPoller");
            t.setDaemon(true);
            return t;
        });
        manager.offerPoller.scheduleWithFixedDelay(manager::pollActiveStreamHostOffers, 600L, 450L, TimeUnit.MILLISECONDS);
    }

    @NonNull
    public static VibeFileTransferManager getInstance(@NonNull Context context) {
        if (sInstance == null) {
            synchronized (VibeFileTransferManager.class) {
                if (sInstance == null) {
                    sInstance = new VibeFileTransferManager(context);
                }
            }
        }
        return sInstance;
    }

    public void addListener(@NonNull Listener listener) {
        listeners.addIfAbsent(listener);
        listener.onTasksChanged(snapshotTasks());
    }

    public void removeListener(@NonNull Listener listener) {
        listeners.remove(listener);
    }

    @NonNull
    public List<VibeFileTransferTask> snapshotTasks() {
        return new ArrayList<>(tasks);
    }

    public int countActiveTasks() {
        int n = 0;
        for (VibeFileTransferTask t : tasks) {
            if (t.isActiveOrQueued()) n++;
        }
        return n;
    }

    public static boolean hasWork() {
        VibeFileTransferManager current = sInstance;
        return current != null && current.countActiveTasks() != 0;
    }

    public void resetTasksForTest() {
        for (VibeFileTransferTask t : tasks) {
            t.requestCancel();
        }
        tasks.clear();
    }

    @NonNull
    public VibeFileTransferTask enqueueUploadUri(
            @NonNull VibeFileSessionPool.PairedHostTarget target,
            @NonNull Uri uri,
            boolean isFolderTree,
            @NonNull String remoteTargetBaseDir
    ) {
        String title = resolveQuickUriLabel(uri, isFolderTree);
        VibeFileTransferTask task = new VibeFileTransferTask(
                nextTaskId.getAndIncrement(),
                VibeFileTransferTask.Direction.UPLOAD,
                isFolderTree,
                title,
                target.displayName,
                target.pcUuid,
                target.pinnedServerHex,
                target.primaryEndpoint(),
                remoteTargetBaseDir,
                "",
                0L,
                uri,
                0L
        );
        tasks.add(0, task);
        notifyTasksChanged(true);
        submitTaskExecution(task, target.candidateEndpoints);
        return task;
    }

    @NonNull
    public VibeFileTransferTask enqueueDownload(
            @NonNull VibeFileSessionPool.PairedHostTarget target,
            @NonNull String remotePath,
            @NonNull String displayTitle,
            boolean isFolder,
            long knownSizeBytes
    ) {
        VibeFileTransferTask task = new VibeFileTransferTask(
                nextTaskId.getAndIncrement(),
                VibeFileTransferTask.Direction.DOWNLOAD,
                isFolder,
                displayTitle,
                target.displayName,
                target.pcUuid,
                target.pinnedServerHex,
                target.primaryEndpoint(),
                "",
                remotePath,
                0L,
                null,
                knownSizeBytes
        );
        tasks.add(0, task);
        notifyTasksChanged(true);
        submitTaskExecution(task, target.candidateEndpoints);
        return task;
    }

    @NonNull
    public VibeFileTransferTask enqueueHostOffer(
            @NonNull String hostName,
            @NonNull String pcUuid,
            @NonNull String pinnedServerHex,
            @NonNull String endpoint,
            long offerId,
            @NonNull String title,
            boolean isFolder,
            long totalBytes
    ) {
        VibeFileTransferTask task = new VibeFileTransferTask(
                nextTaskId.getAndIncrement(),
                VibeFileTransferTask.Direction.HOST_PUSH,
                isFolder,
                title,
                hostName,
                pcUuid,
                pinnedServerHex,
                endpoint,
                "",
                "",
                offerId,
                null,
                totalBytes
        );
        tasks.add(0, task);
        notifyTasksChanged(true);
        submitTaskExecution(task, Collections.singletonList(endpoint));
        return task;
    }

    public void pauseTask(long taskId) {
        for (VibeFileTransferTask t : tasks) {
            if (t.taskId == taskId) {
                synchronized (t) {
                    if (t.status == VibeFileTransferTask.Status.QUEUED) {
                        t.requestPause();
                        t.status = VibeFileTransferTask.Status.PAUSED;
                        t.speedBytesPerSec = 0L;
                        t.statusDetail = appContext.getString(R.string.vsp_ft_status_paused);
                        notifyTasksChanged(true);
                    } else if (t.status == VibeFileTransferTask.Status.RUNNING) {
                        t.requestPause();
                    }
                }
                return;
            }
        }
    }

    public void resumeTask(long taskId) {
        for (VibeFileTransferTask t : tasks) {
            if (t.taskId == taskId && t.resumable
                    && (t.status == VibeFileTransferTask.Status.PAUSED
                    || t.status == VibeFileTransferTask.Status.FAILED)) {
                t.clearControlRequestsForResume();
                t.status = VibeFileTransferTask.Status.QUEUED;
                t.statusDetail = appContext.getString(R.string.vsp_ft_status_queued);
                notifyTasksChanged(true);
                submitTaskExecution(t, resolveEndpointsForTask(t));
                return;
            }
        }
    }

    public void cancelOrRemoveTask(long taskId) {
        for (VibeFileTransferTask t : tasks) {
            if (t.taskId == taskId) {
                if (t.status == VibeFileTransferTask.Status.RUNNING) {
                    t.requestCancel();
                } else {
                    t.requestCancel();
                    tasks.remove(t);
                    notifyTasksChanged(true);
                }
                return;
            }
        }
    }

    public void clearCompletedAndCancelled() {
        boolean removed = tasks.removeIf(t ->
                t.status == VibeFileTransferTask.Status.COMPLETED
                        || t.status == VibeFileTransferTask.Status.CANCELLED
                        || (t.status == VibeFileTransferTask.Status.FAILED && !t.resumable));
        if (removed) notifyTasksChanged(true);
    }

    public void pollActiveStreamHostOffers() {
        try {
            Game live = Game.getActiveSession();
            if (live == null || live.isFinishing() || live.streamBackgrounded) return;
            VibeSessionCoordinator coord = live.getVibeSessionCoordinator();
            if (coord == null || coord.isClosed()) return;
            long clientHandle = coord.getActiveClientHandle();
            if (clientHandle <= 0L) return;

            Context localized = com.limelight.utils.UiHelper.localizedContext(appContext);
            VibeFileSessionPool.TransportBackend backend = VibeFileSessionPool.backend();
            String offerJson;
            while ((offerJson = backend.popHostOfferJson(clientHandle)) != null) {
                if (offerJson.trim().isEmpty()) break;
                JSONObject obj = new JSONObject(offerJson);
                long offerId = obj.optLong("offer_id", 0L);
                if (offerId <= 0L) continue;
                final String title = obj.optString("title", localized.getString(R.string.vv_file));
                boolean isFolder = obj.optBoolean("is_folder", false);
                long totalBytes = obj.optLong("total_bytes", 0L);

                VibeFileSessionPool.PairedHostTarget source = VibeFileSessionPool.liveTarget(live);
                if (source == null || !VibeFileSessionPool.matchesStream(coord, clientHandle, source.pinnedServerHex)) return;
                enqueueHostOffer(source.displayName, source.pcUuid, source.pinnedServerHex,
                        source.primaryEndpoint(), offerId, title, isFolder, totalBytes);
                final String toastMsg = localized.getString(R.string.vsp_ft_toast_host_incoming, title);
                mainHandler.post(() -> Toast.makeText(
                        localized,
                        toastMsg,
                        Toast.LENGTH_SHORT).show());
            }
        } catch (Throwable ignored) {
        }
    }

    @NonNull
    private List<String> resolveEndpointsForTask(@NonNull VibeFileTransferTask task) {
        for (VibeFileSessionPool.PairedHostTarget target : VibeFileSessionPool.discoverPairedTargets(appContext)) {
            if (target.pinnedServerHex.equalsIgnoreCase(task.pinnedServerHex)) {
                return target.candidateEndpoints;
            }
        }
        return task.fallbackEndpoint.isEmpty()
                ? Collections.emptyList() : Collections.singletonList(task.fallbackEndpoint);
    }

    private void submitTaskExecution(@NonNull VibeFileTransferTask task, @NonNull List<String> endpoints) {
        final int ticket = task.newSubmission();
        transferWorkers.execute(() -> {
            if (!task.claim(ticket)) return;
            task.speedBytesPerSec = 0L;
            notifyTasksChanged(true);

            VibeFileSessionPool.TransportBackend backend = VibeFileSessionPool.backend();
            VibeFileSessionPool.BoundFileConnection conn = null;
            VibeFileTransferIoRunner.ProgressCallback cb = new VibeFileTransferIoRunner.ProgressCallback() {
                @Override
                public void onProgress(boolean immediate) {
                    notifyTasksChanged(immediate);
                }

                @Override
                public void onTaskCancelled(@NonNull VibeFileTransferTask cancelled) {
                    tasks.remove(cancelled);
                }
            };
            try {
                conn = VibeFileSessionPool.acquireConnection(appContext, task.pinnedServerHex, endpoints);
                if (task.isCancelRequested() || task.isPauseRequested()) throw new InterruptedException();
                if (conn == null) {
                    task.statusDetail = appContext.getString(R.string.vsp_ft_connect_failed);
                    task.status = VibeFileTransferTask.Status.FAILED;
                    return;
                }
                if (task.direction == VibeFileTransferTask.Direction.UPLOAD) {
                    VibeFileTransferIoRunner.runUploadTask(appContext, backend, conn, task, cb);
                } else {
                    VibeFileTransferIoRunner.runDownloadTask(appContext, backend, conn, task, cb);
                }
            } catch (FileNotFoundException deleted) {
                task.resumable = false;
                task.status = VibeFileTransferTask.Status.FAILED;
                task.speedBytesPerSec = 0L;
                task.statusDetail = appContext.getString(R.string.vsp_ft_status_src_deleted);
            } catch (Exception e) {
                if (task.isCancelRequested()) {
                    tasks.remove(task);
                } else if (task.isPauseRequested()) {
                    task.status = VibeFileTransferTask.Status.PAUSED;
                    task.speedBytesPerSec = 0L;
                    task.statusDetail = appContext.getString(R.string.vsp_ft_status_paused);
                } else {
                    task.status = VibeFileTransferTask.Status.FAILED;
                    task.speedBytesPerSec = 0L;
                    task.statusDetail = appContext.getString(conn == null
                            ? R.string.vsp_ft_connect_failed : R.string.vsp_ft_status_failed);
                }
            } finally {
                task.speedBytesPerSec = 0L;
                if (conn != null) conn.release(backend);
                notifyTasksChanged(true);
                if (task.status == VibeFileTransferTask.Status.COMPLETED
                        && task.direction != VibeFileTransferTask.Direction.UPLOAD) {
                    mainHandler.post(() -> VibeDownloadNotice.show(appContext, task));
                }
            }
        });
    }

    @NonNull
    private String resolveQuickUriLabel(@NonNull Uri uri, boolean isFolder) {
        if (!isFolder) {
            try {
                String[] out = new String[1];
                VibeFileStorageHelper.querySafSizeAndMtime(appContext, uri, out);
                if (!TextUtils.isEmpty(out[0])) return out[0];
            } catch (Exception ignored) {
            }
        }
        String last = uri.getLastPathSegment();
        if (!TextUtils.isEmpty(last)) {
            int colon = last.lastIndexOf(':');
            String tail = (colon >= 0 && colon + 1 < last.length()) ? last.substring(colon + 1) : last;
            int slash = Math.max(tail.lastIndexOf('/'), tail.lastIndexOf('\\'));
            String leaf = slash >= 0 ? tail.substring(slash + 1) : tail;
            if (!leaf.isEmpty()) return leaf;
        }
        return isFolder
                ? appContext.getString(R.string.vsp_ft_folder_tag)
                : appContext.getString(R.string.vsp_ft_send_file);
    }

    private void notifyTasksChanged(boolean immediate) {
        long now = SystemClock.uptimeMillis();
        if (!immediate && now - lastUiNotifyUptimeMs < 110L) return;
        lastUiNotifyUptimeMs = now;
        final List<VibeFileTransferTask> snap = snapshotTasks();
        mainHandler.post(() -> {
            for (Listener l : listeners) {
                l.onTasksChanged(snap);
            }
        });
    }
}
