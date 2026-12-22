package com.limelight.vibe.files;

import android.net.Uri;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.util.HashMap;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Resumable file or folder transfer task model for {@link VibeFileTransferManager}.
 */
public final class VibeFileTransferTask {

    public enum Direction {
        UPLOAD,
        DOWNLOAD,
        HOST_PUSH
    }

    public enum Status {
        QUEUED,
        RUNNING,
        PAUSED,
        COMPLETED,
        FAILED,
        CANCELLED
    }

    public final long taskId;
    @NonNull public final Direction direction;
    public final boolean isFolder;
    @NonNull public final String title;
    @NonNull public final String hostName;
    @NonNull public final String pcUuid;
    @NonNull public final String pinnedServerHex;
    @NonNull public final String fallbackEndpoint;

    @NonNull public final String remoteTargetBaseDir;
    @NonNull public final String remotePath;
    public final long offerId;
    @Nullable public final Uri localSourceUri;

    private final AtomicBoolean pauseRequested = new AtomicBoolean(false);
    private final AtomicBoolean cancelRequested = new AtomicBoolean(false);
    private final Map<String,String> completedVersions = new HashMap<>();
    private int submission;

    public volatile Status status = Status.QUEUED;
    public volatile long doneBytes = 0L;
    public volatile long totalBytes = 0L;
    public volatile int doneFiles = 0;
    public volatile int totalFiles = 1;
    public volatile long speedBytesPerSec = 0L;
    public volatile boolean resumable = true;
    @Nullable public volatile String statusDetail = null;
    @Nullable public volatile String savedDisplayPath = null;
    @Nullable public volatile Uri completedLocalUri = null;
    @Nullable public volatile String completedMimeType = null;

    public VibeFileTransferTask(
            long taskId,
            @NonNull Direction direction,
            boolean isFolder,
            @NonNull String title,
            @NonNull String hostName,
            @NonNull String pcUuid,
            @NonNull String pinnedServerHex,
            @NonNull String fallbackEndpoint,
            @NonNull String remoteTargetBaseDir,
            @NonNull String remotePath,
            long offerId,
            @Nullable Uri localSourceUri,
            long initialTotalBytes
    ) {
        this.taskId = taskId;
        this.direction = direction;
        this.isFolder = isFolder;
        this.title = title;
        this.hostName = hostName;
        this.pcUuid = pcUuid;
        this.pinnedServerHex = pinnedServerHex;
        this.fallbackEndpoint = fallbackEndpoint;
        this.remoteTargetBaseDir = remoteTargetBaseDir;
        this.remotePath = remotePath;
        this.offerId = offerId;
        this.localSourceUri = localSourceUri;
        this.totalBytes = Math.max(0L, initialTotalBytes);
    }

    public void requestPause() {
        pauseRequested.set(true);
    }

    public void requestCancel() {
        cancelRequested.set(true);
        pauseRequested.set(false);
    }

    public void clearControlRequestsForResume() {
        pauseRequested.set(false);
        cancelRequested.set(false);
    }

    public boolean isPauseRequested() {
        return pauseRequested.get();
    }

    public boolean isCancelRequested() {
        return cancelRequested.get();
    }

    synchronized int newSubmission() { return ++submission; }

    synchronized boolean claim(int ticket) {
        if (ticket != submission || status != Status.QUEUED || isPauseRequested() || isCancelRequested()) return false;
        status = Status.RUNNING;
        statusDetail = null;
        return true;
    }

    synchronized boolean completed(String relPath, String version) {
        return version.equals(completedVersions.get(relPath));
    }

    synchronized void markCompleted(String relPath, String version) {
        completedVersions.put(relPath, version);
    }

    public int progressPermille() {
        long tot = totalBytes;
        long done = doneBytes;
        if (status == Status.COMPLETED) return 1000;
        if (tot <= 0L) {
            int tf = Math.max(1, totalFiles);
            return Math.min(999, (doneFiles * 1000) / tf);
        }
        return (int) Math.max(0L, Math.min(1000L, (done * 1000L) / tot));
    }

    public boolean isActiveOrQueued() {
        return status == Status.QUEUED || status == Status.RUNNING;
    }

    @NonNull
    public static String formatBytes(long bytes) {
        if (bytes < 0L) bytes = 0L;
        if (bytes >= 1024L * 1024L * 1024L) {
            return String.format(Locale.ROOT, "%.2f GB", bytes / (1024.0 * 1024.0 * 1024.0));
        }
        if (bytes >= 1024L * 1024L) {
            return String.format(Locale.ROOT, "%.1f MB", bytes / (1024.0 * 1024.0));
        }
        if (bytes >= 1024L) {
            return String.format(Locale.ROOT, "%.1f KB", bytes / 1024.0);
        }
        return bytes + " B";
    }

    @NonNull
    public static String formatSpeed(long bytesPerSec) {
        if (bytesPerSec <= 0L) return "";
        return formatBytes(bytesPerSec) + "/s";
    }
}
