package com.limelight.vibe.files;

import android.content.Context;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.os.SystemClock;
import android.text.TextUtils;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.R;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.InputStream;
import java.io.RandomAccessFile;
import java.nio.charset.StandardCharsets;
import java.io.IOException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.HashSet;
import java.util.Set;

/**
 * Resumable chunked I/O runner for {@link VibeFileTransferManager}, handling {@code O(1)}
 * source-fingerprint breakpoint resume, mid-stream source-modified clean restarts, and
 * source-deleted {@code .part} scrubbing.
 */
final class VibeFileTransferIoRunner {

    interface ProgressCallback {
        void onProgress(boolean immediate);
        void onTaskCancelled(@NonNull VibeFileTransferTask task);
    }

    private static final Set<String> activePaths = new HashSet<>();

    // Serialize access to each .part and its metadata, including across two queued tasks.
    private static final class PathClaim implements AutoCloseable {
        private final String key;
        PathClaim(String key) throws IOException {
            this.key = key;
            synchronized (activePaths) {
                if (!activePaths.add(key)) throw new IOException("Transfer already in progress");
            }
        }
        @Override public void close() { synchronized (activePaths) { activePaths.remove(key); } }
    }

    private static final int IO_CHUNK_BYTES = 64 * 1024;
    private static final long FFI_ERR_SOURCE_DELETED = -3L;
    private static final long FFI_ERR_SOURCE_MODIFIED = -4L;

    private VibeFileTransferIoRunner() {
    }

    static void runUploadTask(
            @NonNull Context appContext,
            @NonNull VibeFileSessionPool.TransportBackend backend,
            @NonNull VibeFileSessionPool.BoundFileConnection conn,
            @NonNull VibeFileTransferTask task,
            @NonNull ProgressCallback cb
    ) throws Exception {
        Uri rootUri = task.localSourceUri;
        if (rootUri == null) throw new FileNotFoundException("Missing source URI");

        List<VibeFileStorageHelper.SafTreeItem> items;
        List<String> emptyDirs;
        String batchTitle = "";
        if (task.isFolder) {
            VibeFileStorageHelper.SafTreeWalkResult walk =
                    VibeFileStorageHelper.walkSafFolderTree(appContext, rootUri);
            items = walk.files;
            emptyDirs = walk.emptyDirs;
            batchTitle = walk.rootFolderName;
            task.totalBytes = walk.totalBytes;
            task.totalFiles = Math.max(1, items.size());
        } else {
            VibeFileStorageHelper.SafSourceProbe probe = VibeFileStorageHelper.probeSafSource(appContext, rootUri);
            items = Collections.singletonList(
                    new VibeFileStorageHelper.SafTreeItem(rootUri, probe.displayName, probe.sizeBytes));
            emptyDirs = Collections.emptyList();
            task.totalBytes = probe.sizeBytes;
            task.totalFiles = 1;
        }
        cb.onProgress(true);

        for (String relDir : emptyDirs) {
            if (task.isCancelRequested() || task.isPauseRequested()) throw new InterruptedException();
            if (backend.mkdir(conn.handle, conn.isStreamClient, task.remoteTargetBaseDir, relDir) != 0)
                throw new IOException("Cannot create remote directory");
        }

        long batchDone = 0L;
        int doneFilesCount = 0;
        String lastSavedRemotePath = "";
        byte[] chunkBuf = new byte[IO_CHUNK_BYTES];
        long speedWindowStartMs = SystemClock.uptimeMillis();
        long speedWindowBytes = 0L;

        for (int idx = 0; idx < items.size(); idx++) {
            VibeFileStorageHelper.SafTreeItem item = items.get(idx);
            VibeFileStorageHelper.SafSourceProbe firstProbe =
                    VibeFileStorageHelper.probeSafSource(appContext, item.uri);
            task.totalBytes += firstProbe.sizeBytes - item.sizeBytes;
            if (task.completed(item.relPath, firstProbe.fingerprintHex)) {
                batchDone += firstProbe.sizeBytes;
                doneFilesCount++;
                task.doneBytes = batchDone;
                task.doneFiles = doneFilesCount;
                continue;
            }

            try (PathClaim claim = new PathClaim("u|" + task.pinnedServerHex + "|" + task.remoteTargetBaseDir + "|" + item.relPath)) {
                int attempt = 0;
                while (true) {
                    attempt++;
                    if (task.isCancelRequested() || task.isPauseRequested()) {
                        throw new InterruptedException("paused/cancelled");
                    }
                    VibeFileStorageHelper.SafSourceProbe probe = attempt == 1 ? firstProbe
                            : VibeFileStorageHelper.probeSafSource(appContext, item.uri);
                    if (attempt > 1) task.totalBytes += probe.sizeBytes - firstProbe.sizeBytes;

                    JSONObject spec = new JSONObject();
                    spec.put("base_dir", task.remoteTargetBaseDir);
                    spec.put("rel_path", item.relPath);
                    spec.put("fp_hex", probe.fingerprintHex);
                    spec.put("batch_title", batchTitle);
                    spec.put("batch_id", task.isFolder ? task.taskId : 0L);
                    spec.put("batch_idx", idx + 1);
                    spec.put("batch_total", items.size());
                    spec.put("batch_done_bytes", batchDone);
                    spec.put("batch_total_bytes", task.totalBytes);

                    String openedRaw = backend.openTransfer(
                            conn.handle, conn.isStreamClient, true,
                            spec.toString(), probe.sizeBytes, probe.fingerprintHex);
                    long sid = parseOpenStreamHandle(openedRaw);
                    if (sid <= 0L) throw new IllegalStateException("Upload open failed: " + sid);
                    try {
                        JSONObject meta = parseOpenMetaJson(openedRaw);
                        long acceptedOffset = meta.getLong("accepted_offset");
                        if (acceptedOffset < 0 || acceptedOffset > probe.sizeBytes) throw new IOException("Invalid upload offset");

                        boolean modifiedMidStream = false;
                        long sentInFile = acceptedOffset;
                        long bytesSinceCheck = 0L;

                        try (InputStream in = openSeekableSafStream(appContext, item.uri, acceptedOffset)) {
                            while (sentInFile < probe.sizeBytes) {
                                if (task.isCancelRequested()) {
                                    backend.endTransfer(sid, false, true);
                                    sid = 0L;
                                    cb.onTaskCancelled(task);
                                    return;
                                }
                                if (task.isPauseRequested()) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0L;
                                    task.status = VibeFileTransferTask.Status.PAUSED;
                                    task.statusDetail = appContext.getString(R.string.vsp_ft_status_paused);
                                    return;
                                }
                                int want = (int) Math.min(IO_CHUNK_BYTES, probe.sizeBytes - sentInFile);
                                int r = in.read(chunkBuf, 0, want);
                                if (r <= 0) {
                                    modifiedMidStream = true;
                                    break;
                                }
                                bytesSinceCheck += r;
                                if (bytesSinceCheck >= 1024 * 1024 || sentInFile + r >= probe.sizeBytes) {
                                    bytesSinceCheck = 0L;
                                    long[] liveSm;
                                    try {
                                        liveSm = VibeFileStorageHelper.querySafSizeAndMtime(appContext, item.uri, null);
                                    } catch (FileNotFoundException fnf) {
                                        backend.endTransfer(sid, false, true);
                                        sid = 0L;
                                        throw fnf;
                                    }
                                    if ((liveSm[0] >= 0 && liveSm[0] != probe.sizeBytes)
                                            || (probe.lastModifiedMs > 0L && liveSm[1] != probe.lastModifiedMs)) {
                                        modifiedMidStream = true;
                                        break;
                                    }
                                }

                                long wr = backend.transferIo(sid, true, chunkBuf, r);
                                if (wr != r) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0L;
                                    throw new IllegalStateException("Upload IO interrupted");
                                }
                                sentInFile += r;
                                speedWindowBytes += r;
                                long nowMs = SystemClock.uptimeMillis();
                                long dt = nowMs - speedWindowStartMs;
                                if (dt >= 250L) {
                                    task.speedBytesPerSec = (speedWindowBytes * 1000L) / dt;
                                    speedWindowStartMs = nowMs;
                                    speedWindowBytes = 0L;
                                }
                                task.doneBytes = batchDone + sentInFile;
                                cb.onProgress(false);
                            }
                        }

                        if (!modifiedMidStream && (acceptedOffset == probe.sizeBytes || probe.lastModifiedMs == 0)) {
                            modifiedMidStream = !probe.fingerprintHex.equals(
                                    VibeFileStorageHelper.probeSafSource(appContext, item.uri).fingerprintHex);
                        }
                        if (modifiedMidStream) {
                            if (sid > 0L) backend.endTransfer(sid, false, true);
                            sid = 0;
                            if (attempt >= 2) throw new IllegalStateException("Source kept changing");
                            task.statusDetail = appContext.getString(R.string.vsp_ft_status_src_modified_restart);
                            cb.onProgress(true);
                            continue;
                        }

                        if (task.isPauseRequested() || task.isCancelRequested()) throw new InterruptedException();
                        String saved = backend.endTransfer(sid, true, false);
                        sid = 0;
                        if (saved == null) throw new IllegalStateException("Upload commit rejected");
                        lastSavedRemotePath = saved;
                    } catch (FileNotFoundException deleted) {
                        if (sid > 0L) backend.endTransfer(sid, false, true);
                        sid = 0;
                        throw deleted;
                    } finally {
                        if (sid > 0L) backend.endTransfer(sid, false, task.isCancelRequested());
                    }
                    batchDone += probe.sizeBytes;
                    doneFilesCount++;
                    task.markCompleted(item.relPath, probe.fingerprintHex);
                    task.doneBytes = batchDone;
                    task.doneFiles = doneFilesCount;
                    cb.onProgress(false);
                    break;
                }
            }
        }

        if (task.isPauseRequested() || task.isCancelRequested()) throw new InterruptedException();
        task.doneBytes = task.totalBytes;
        task.doneFiles = task.totalFiles;
        task.savedDisplayPath = lastSavedRemotePath;
        task.status = VibeFileTransferTask.Status.COMPLETED;
        task.statusDetail = appContext.getString(R.string.vsp_ft_status_done_upload,
                !lastSavedRemotePath.isEmpty() ? lastSavedRemotePath : task.title);
    }

    static void runDownloadTask(
            @NonNull Context appContext,
            @NonNull VibeFileSessionPool.TransportBackend backend,
            @NonNull VibeFileSessionPool.BoundFileConnection conn,
            @NonNull VibeFileTransferTask task,
            @NonNull ProgressCallback cb
    ) throws Exception {
        List<RemoteDownloadEntry> files = new ArrayList<>();
        List<String> emptyDirs = new ArrayList<>();

        if (task.direction == VibeFileTransferTask.Direction.HOST_PUSH || task.isFolder) {
            String walkSpec = task.direction == VibeFileTransferTask.Direction.HOST_PUSH
                    ? ("offer:" + task.offerId) : task.remotePath;
            String walkRaw = backend.walkDirJson(conn.handle, conn.isStreamClient, walkSpec);
            if (TextUtils.isEmpty(walkRaw)) throw new IllegalStateException("Walk failed");
            JSONObject walk = new JSONObject(walkRaw);
            if (!walk.optBoolean("ok", false)) {
                String err = walk.optString("error", "");
                if (err.startsWith("ERR:3:")) throw new FileNotFoundException(err);
                throw new IllegalStateException(err);
            }
            task.totalBytes = walk.optLong("total_bytes", task.totalBytes);
            JSONArray dirsArr = walk.optJSONArray("dirs");
            if (dirsArr != null) {
                for (int i = 0; i < dirsArr.length(); i++) {
                    String d = dirsArr.optString(i, "");
                    if (!d.isEmpty()) emptyDirs.add(d);
                }
            }
            JSONArray filesArr = walk.optJSONArray("files");
            if (filesArr != null) {
                for (int i = 0; i < filesArr.length(); i++) {
                    JSONObject fo = filesArr.optJSONObject(i);
                    if (fo == null || fo.optString("path").isEmpty() || fo.optString("rel").isEmpty())
                        throw new IOException("Invalid file entry");
                    files.add(new RemoteDownloadEntry(
                            fo.optString("rel", "file.bin"),
                            fo.optString("path", ""),
                            fo.optLong("size", 0L), fo.optLong("mtime_ms", 0L)));
                }
            }
            task.totalFiles = Math.max(1, files.size());
        } else {
            files.add(new RemoteDownloadEntry(task.title, task.remotePath, task.totalBytes, 0L));
            task.totalFiles = 1;
        }
        cb.onProgress(true);

        for (String relDir : emptyDirs) {
            if (task.isPauseRequested() || task.isCancelRequested()) throw new InterruptedException();
            VibeFileStorageHelper.ensurePublicDownloadSubfolder(relDir);
        }

        File stagingDir = VibeFileStorageHelper.getStagingDir(appContext);
        byte[] chunkBuf = new byte[IO_CHUNK_BYTES];
        long aggDone = 0L;
        int doneFilesCount = 0;
        long speedWindowStartMs = SystemClock.uptimeMillis();
        long speedWindowBytes = 0L;
        VibeFileStorageHelper.CommittedLocalFile firstCommitted = null;

        for (RemoteDownloadEntry entry : files) {
            if (task.completed(entry.relPath, entry.version)) {
                aggDone += entry.sizeBytes;
                doneFilesCount++;
                task.doneBytes = aggDone;
                task.doneFiles = doneFilesCount;
                continue;
            }

            String stageKey = VibeFileStorageHelper.computeStagingKey(
                    task.pinnedServerHex, entry.remotePath + "|" + entry.relPath);
            File partFile = new File(stagingDir, stageKey + ".part");
            File metaFile = new File(stagingDir, stageKey + ".meta");

            try (PathClaim claim = new PathClaim("d|" + stageKey)) {
                int attempt = 0;
                while (true) {
                    attempt++;
                    if (task.isCancelRequested()) {
                        deletePairQuietly(partFile, metaFile);
                        cb.onTaskCancelled(task);
                        return;
                    }
                    if (task.isPauseRequested()) {
                        task.status = VibeFileTransferTask.Status.PAUSED;
                        task.statusDetail = appContext.getString(R.string.vsp_ft_status_paused);
                        return;
                    }

                    long resumeOff = 0L;
                    long expSize = 0L;
                    String expFpHex = "";
                    if (partFile.exists() && partFile.length() > 0L && metaFile.exists()) {
                        try (RandomAccessFile metadata = new RandomAccessFile(metaFile, "r")) {
                            if (metadata.length() > 256) throw new IOException("Invalid resume metadata");
                            String rawMeta = metadata.readLine();
                            int bar = rawMeta.indexOf('|');
                            if (bar > 0) {
                                expSize = Long.parseLong(rawMeta.substring(0, bar));
                                expFpHex = rawMeta.substring(bar + 1);
                                if (expFpHex.length() == 64 && partFile.length() <= expSize) resumeOff = partFile.length();
                            }
                        } catch (Exception ignored) {
                        }
                    }

                    JSONObject req = new JSONObject();
                    req.put("path", entry.remotePath);
                    req.put("offer_id", task.offerId);
                    req.put("resume_offset", resumeOff);

                    String openedRaw = backend.openTransfer(
                            conn.handle, conn.isStreamClient, false, req.toString(), expSize, expFpHex);
                    long sid = parseOpenStreamHandle(openedRaw);
                    if (sid == FFI_ERR_SOURCE_DELETED) {
                        deletePairQuietly(partFile, metaFile);
                        throw new FileNotFoundException("Remote source deleted");
                    }
                    if (sid <= 0L) throw new IllegalStateException("Download open failed: " + sid);

                    try {
                        JSONObject meta = parseOpenMetaJson(openedRaw);
                        long fileTotal = meta.optLong("total_bytes", entry.sizeBytes);
                        long effectiveOffset = meta.optLong("effective_offset", 0L);
                        boolean restarted = meta.optBoolean("restarted", false);
                        String fpHex = meta.optString("fp_hex", "");
                        if (!task.isFolder && files.size() == 1) task.totalBytes = fileTotal;
                        if (restarted) {
                            task.statusDetail = appContext.getString(R.string.vsp_ft_status_src_modified_restart);
                            cb.onProgress(true);
                        }
                        if (effectiveOffset < 0 || effectiveOffset > resumeOff || effectiveOffset > fileTotal
                                || (restarted && effectiveOffset != 0) || (effectiveOffset > 0
                                && (!expFpHex.equals(fpHex) || expSize != fileTotal))) {
                            throw new IOException("Inconsistent resume response");
                        }

                        boolean retryModified = false;
                        long curWritten = effectiveOffset;
                        try (RandomAccessFile raf = new RandomAccessFile(partFile, "rw")) {
                            if (restarted || effectiveOffset == 0L) {
                                raf.setLength(0L);
                                curWritten = 0L;
                            } else {
                                raf.setLength(effectiveOffset);
                                raf.seek(effectiveOffset);
                            }

                            // Never associate bytes from the old file with the replacement's fingerprint.
                            try (RandomAccessFile metadata = new RandomAccessFile(metaFile, "rw")) {
                                metadata.setLength(0);
                                metadata.write((fileTotal + "|" + fpHex).getBytes(StandardCharsets.UTF_8));
                            }
                            while (true) {
                                if (task.isCancelRequested()) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0;
                                    raf.close();
                                    deletePairQuietly(partFile, metaFile);
                                    cb.onTaskCancelled(task);
                                    return;
                                }
                                if (task.isPauseRequested()) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0;
                                    raf.getFD().sync();
                                    task.status = VibeFileTransferTask.Status.PAUSED;
                                    task.statusDetail = appContext.getString(R.string.vsp_ft_status_paused);
                                    return;
                                }

                                long n = backend.transferIo(sid, false, chunkBuf, IO_CHUNK_BYTES);
                                if (n == 0L) break;
                                if (n == FFI_ERR_SOURCE_DELETED) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0;
                                    raf.close();
                                    deletePairQuietly(partFile, metaFile);
                                    throw new FileNotFoundException("Remote source deleted mid-transfer");
                                }
                                if (n == FFI_ERR_SOURCE_MODIFIED) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0;
                                    raf.close();
                                    deletePairQuietly(partFile, metaFile);
                                    if (attempt < 2) {
                                        retryModified = true;
                                        break;
                                    }
                                    throw new IllegalStateException("Remote source continuously modified");
                                }
                                if (n < 0L) {
                                    backend.endTransfer(sid, false, false);
                                    sid = 0;
                                    throw new IllegalStateException("Download stream interrupted");
                                }

                                if (n > chunkBuf.length || n > fileTotal - curWritten) throw new IOException("Unexpected download length");
                                raf.write(chunkBuf, 0, (int) n);
                                curWritten += n;
                                speedWindowBytes += n;
                                long nowMs = SystemClock.uptimeMillis();
                                long dt = nowMs - speedWindowStartMs;
                                if (dt >= 250L) {
                                    task.speedBytesPerSec = (speedWindowBytes * 1000L) / dt;
                                    speedWindowStartMs = nowMs;
                                    speedWindowBytes = 0L;
                                }
                                task.doneBytes = aggDone + curWritten;
                                cb.onProgress(false);
                            }
                        }

                        if (retryModified) {
                            task.statusDetail = appContext.getString(R.string.vsp_ft_status_src_modified_restart);
                            cb.onProgress(true);
                            continue;
                        }

                        if (curWritten != fileTotal) throw new IOException("Incomplete file before EOF");
                        String confirmed = backend.endTransfer(sid, true, false);
                        sid = 0L;
                        if (confirmed == null) throw new IOException("Download was not confirmed");

                        VibeFileStorageHelper.CommittedLocalFile committed =
                                VibeFileStorageHelper.commitPartToPublicDownloads(appContext, partFile, entry.relPath);
                        //noinspection ResultOfMethodCallIgnored
                        metaFile.delete();
                        if (firstCommitted == null) firstCommitted = committed;

                        if (files.size() > 1 || task.isFolder) task.totalBytes += fileTotal - entry.sizeBytes;
                        aggDone += fileTotal;
                    } finally {
                        if (sid > 0L) backend.endTransfer(sid, false, false);
                    }
                    doneFilesCount++;
                    task.markCompleted(entry.relPath, entry.version);
                    task.doneBytes = aggDone;
                    task.doneFiles = doneFilesCount;
                    cb.onProgress(false);
                    break;
                }
            }
        }

        if (task.isPauseRequested() || task.isCancelRequested()) throw new InterruptedException();
        task.doneBytes = task.totalBytes;
        task.doneFiles = task.totalFiles;
        if (firstCommitted != null) {
            task.completedLocalUri = firstCommitted.uri;
            task.completedMimeType = firstCommitted.mimeType;
            task.savedDisplayPath = firstCommitted.displayPath;
        }
        task.status = VibeFileTransferTask.Status.COMPLETED;
        task.statusDetail = appContext.getString(R.string.vsp_ft_status_done_download);
    }

    private static void deletePairQuietly(@NonNull File a, @NonNull File b) {
        //noinspection ResultOfMethodCallIgnored
        a.delete();
        //noinspection ResultOfMethodCallIgnored
        b.delete();
    }

    @NonNull
    private static InputStream openSeekableSafStream(
            @NonNull Context appContext, @NonNull Uri uri, long skipOffset
    ) throws Exception {
        if ("file".equalsIgnoreCase(uri.getScheme()) && uri.getPath() != null) {
            FileInputStream fis = new FileInputStream(new File(uri.getPath()));
            if (skipOffset > 0L) fis.getChannel().position(skipOffset);
            return fis;
        }
        ParcelFileDescriptor pfd = null;
        try {
            pfd = appContext.getContentResolver().openFileDescriptor(uri, "r");
        } catch (Exception ignored) {
        }
        if (pfd != null) {
            final ParcelFileDescriptor ownedPfd = pfd;
            FileInputStream fis = new FileInputStream(ownedPfd.getFileDescriptor()) {
                @Override
                public void close() throws java.io.IOException {
                    try { super.close(); } finally { ownedPfd.close(); }
                }
            };
            if (skipOffset > 0L) fis.getChannel().position(skipOffset);
            return fis;
        }
        InputStream is = appContext.getContentResolver().openInputStream(uri);
        if (is == null) throw new FileNotFoundException(uri.toString());
        long remaining = skipOffset;
        byte[] skipBuf = new byte[32 * 1024];
        while (remaining > 0L) {
            long sk = is.skip(remaining);
            if (sk > 0L) {
                remaining -= sk;
            } else {
                int r = is.read(skipBuf, 0, (int) Math.min(skipBuf.length, remaining));
                if (r <= 0) throw new FileNotFoundException("Truncated while seeking");
                remaining -= r;
            }
        }
        return is;
    }

    private static long parseOpenStreamHandle(@Nullable String combined) {
        if (combined == null) return -1L;
        int bar = combined.indexOf('|');
        String num = bar >= 0 ? combined.substring(0, bar) : combined;
        try {
            return Long.parseLong(num.trim());
        } catch (NumberFormatException e) {
            return -1L;
        }
    }

    @NonNull
    private static JSONObject parseOpenMetaJson(@Nullable String combined) {
        if (combined == null) return new JSONObject();
        int bar = combined.indexOf('|');
        if (bar < 0 || bar + 1 >= combined.length()) return new JSONObject();
        try {
            return new JSONObject(combined.substring(bar + 1));
        } catch (Exception e) {
            return new JSONObject();
        }
    }

    private static final class RemoteDownloadEntry {
        final String relPath;
        final String remotePath;
        final long sizeBytes;

        final String version;
        RemoteDownloadEntry(String relPath, String remotePath, long sizeBytes, long modifiedMs) {
            this.version = remotePath + "|" + sizeBytes + "|" + modifiedMs;
            this.relPath = relPath.isEmpty() ? "file.bin" : relPath;
            this.remotePath = remotePath;
            this.sizeBytes = Math.max(0L, sizeBytes);
        }
    }
}
