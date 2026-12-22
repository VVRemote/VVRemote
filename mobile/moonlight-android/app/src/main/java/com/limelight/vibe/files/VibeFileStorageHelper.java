package com.limelight.vibe.files;

import android.app.DownloadManager;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Environment;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.text.TextUtils;
import android.webkit.MimeTypeMap;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.core.content.FileProvider;

import com.limelight.R;
import com.limelight.utils.NetHelper;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileNotFoundException;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * Android SAF source fingerprinting, recursive tree walking, staging {@code .part/.meta}
 * management, and public {@code Download/VVRemote/...} directory-preserving commit helper.
 */
public final class VibeFileStorageHelper {

    private static final int FP_SAMPLE_BYTES = 64 * 1024;
    private static final int MAX_SAF_WALK_ITEMS = 10_000;

    public static final class SafSourceProbe {
        @NonNull public final String displayName;
        public final long sizeBytes;
        public final long lastModifiedMs;
        @NonNull public final String fingerprintHex;

        public SafSourceProbe(
                @NonNull String displayName,
                long sizeBytes,
                long lastModifiedMs,
                @NonNull String fingerprintHex
        ) {
            this.displayName = displayName;
            this.sizeBytes = sizeBytes;
            this.lastModifiedMs = lastModifiedMs;
            this.fingerprintHex = fingerprintHex;
        }
    }

    public static final class SafTreeItem {
        @NonNull public final Uri uri;
        @NonNull public final String relPath;
        public final long sizeBytes;

        public SafTreeItem(@NonNull Uri uri, @NonNull String relPath, long sizeBytes) {
            this.uri = uri;
            this.relPath = relPath;
            this.sizeBytes = Math.max(0L, sizeBytes);
        }
    }

    public static final class SafTreeWalkResult {
        @NonNull public final String rootFolderName;
        @NonNull public final List<String> emptyDirs;
        @NonNull public final List<SafTreeItem> files;
        public final long totalBytes;

        public SafTreeWalkResult(
                @NonNull String rootFolderName,
                @NonNull List<String> emptyDirs,
                @NonNull List<SafTreeItem> files,
                long totalBytes
        ) {
            this.rootFolderName = rootFolderName;
            this.emptyDirs = emptyDirs;
            this.files = files;
            this.totalBytes = totalBytes;
        }
    }

    public static final class CommittedLocalFile {
        @NonNull public final Uri uri;
        @NonNull public final String mimeType;
        @NonNull public final String displayPath;

        public CommittedLocalFile(@NonNull Uri uri, @NonNull String mimeType, @NonNull String displayPath) {
            this.uri = uri;
            this.mimeType = mimeType;
            this.displayPath = displayPath;
        }
    }

    private VibeFileStorageHelper() {
    }

    @NonNull
    public static String sanitizeRelativePath(@Nullable String rawRel) {
        if (rawRel == null) return "";
        String norm = rawRel.replace('\\', '/').trim();
        String[] parts = norm.split("/");
        StringBuilder sb = new StringBuilder();
        for (String p : parts) {
            String clean = p.trim();
            if (clean.isEmpty() || ".".equals(clean) || "..".equals(clean)) continue;
            clean = clean.replace(':', '_').replace('*', '_').replace('?', '_')
                    .replace('"', '_').replace('<', '_').replace('>', '_').replace('|', '_');
            if (sb.length() > 0) sb.append('/');
            sb.append(clean);
        }
        return sb.toString();
    }

    @NonNull
    public static File getStagingDir(@NonNull Context ctx) {
        File dir = new File(ctx.getCacheDir(), "vsp_transfers");
        if (!dir.exists()) {
            //noinspection ResultOfMethodCallIgnored
            dir.mkdirs();
        }
        return dir;
    }

    @NonNull
    public static String computeStagingKey(@NonNull String pinnedHex, @NonNull String relOrRemotePath) {
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            md.update(pinnedHex.getBytes(StandardCharsets.UTF_8));
            md.update((byte) '|');
            md.update(relOrRemotePath.getBytes(StandardCharsets.UTF_8));
            String hex = NetHelper.bytesToHex(md.digest(), false);
            return hex.substring(0, 28);
        } catch (Exception e) {
            return Integer.toHexString((pinnedHex + "|" + relOrRemotePath).hashCode());
        }
    }

    @NonNull
    public static long[] querySafSizeAndMtime(@NonNull Context ctx, @NonNull Uri uri, @Nullable String[] outName)
            throws FileNotFoundException {
        if ("file".equalsIgnoreCase(uri.getScheme()) && uri.getPath() != null) {
            File f = new File(uri.getPath());
            if (!f.exists() || !f.isFile()) throw new FileNotFoundException(uri.toString());
            if (outName != null && outName.length > 0) outName[0] = f.getName();
            return new long[]{f.length(), f.lastModified()};
        }
        ContentResolver cr = ctx.getContentResolver();
        long size = -1L;
        long mtime = 0L;
        String name = null;
        try (Cursor c = cr.query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int nIdx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (nIdx >= 0 && !c.isNull(nIdx)) name = c.getString(nIdx);
                int sIdx = c.getColumnIndex(OpenableColumns.SIZE);
                if (sIdx >= 0 && !c.isNull(sIdx)) size = c.getLong(sIdx);
                int mIdx = c.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED);
                if (mIdx >= 0 && !c.isNull(mIdx)) mtime = c.getLong(mIdx);
            }
        } catch (SecurityException se) {
            throw new FileNotFoundException("Permission revoked: " + se.getMessage());
        } catch (RuntimeException ignored) {
        }
        if (size < 0L) {
            try (ParcelFileDescriptor pfd = cr.openFileDescriptor(uri, "r")) {
                if (pfd == null) throw new FileNotFoundException(uri.toString());
                size = pfd.getStatSize();
            } catch (FileNotFoundException fnf) {
                throw fnf;
            } catch (Exception e) {
                throw new FileNotFoundException(e.getMessage());
            }
        }
        if (outName != null && outName.length > 0) {
            if (TextUtils.isEmpty(name)) {
                String last = uri.getLastPathSegment();
                name = !TextUtils.isEmpty(last) ? last.replace(':', '_') : "upload.bin";
            }
            outName[0] = name;
        }
        return new long[]{size, Math.max(0L, mtime)};
    }

    @NonNull
    public static SafSourceProbe probeSafSource(@NonNull Context ctx, @NonNull Uri uri) throws IOException {
        String[] nameHolder = new String[1];
        long[] sm = querySafSizeAndMtime(ctx, uri, nameHolder);
        long size = sm[0];
        // A document provider may only expose a pipe. Unknown length is not an empty file.
        if (size < 0) {
            try (InputStream in = ctx.getContentResolver().openInputStream(uri)) {
                if (in == null) throw new FileNotFoundException(uri.toString());
                byte[] bytes = new byte[64 * 1024];
                size = 0;
                int count;
                while ((count = in.read(bytes)) != -1) size += count;
            }
        }
        long mtime = sm[1];
        String displayName = nameHolder[0] != null ? nameHolder[0] : "upload.bin";

        try {
            MessageDigest sha = MessageDigest.getInstance("SHA-256");
            ByteBuffer hdr = ByteBuffer.allocate(16).order(ByteOrder.LITTLE_ENDIAN);
            hdr.putLong(size);
            hdr.putLong(mtime);
            sha.update(hdr.array());

            if ("file".equalsIgnoreCase(uri.getScheme()) && uri.getPath() != null) {
                try (FileInputStream fis = new FileInputStream(new File(uri.getPath()))) {
                    updateHeadTailDigestFromChannel(fis.getChannel(), size, sha);
                }
            } else {
                ContentResolver cr = ctx.getContentResolver();
                boolean sampled = false;
                try (ParcelFileDescriptor pfd = cr.openFileDescriptor(uri, "r")) {
                    if (pfd != null && pfd.getStatSize() >= 0) {
                        try (FileInputStream fis = new FileInputStream(pfd.getFileDescriptor())) {
                            updateHeadTailDigestFromChannel(fis.getChannel(), size, sha);
                            sampled = true;
                        }
                    }
                } catch (FileNotFoundException fnf) {
                    throw fnf;
                } catch (Exception ignored) {
                }
                if (!sampled) {
                    try (InputStream is = cr.openInputStream(uri)) {
                        if (is == null) throw new FileNotFoundException(uri.toString());
                        byte[] head = new byte[(int) Math.min(size, FP_SAMPLE_BYTES)];
                        int off = 0;
                        while (off < head.length) {
                            int r = is.read(head, off, head.length - off);
                            if (r <= 0) break;
                            off += r;
                        }
                        sha.update(head, 0, off);
                    }
                }
            }
            return new SafSourceProbe(displayName, size, mtime, NetHelper.bytesToHex(sha.digest(), false));
        } catch (FileNotFoundException fnf) {
            throw fnf;
        } catch (Exception e) {
            throw new IOException(e);
        }
    }

    private static void updateHeadTailDigestFromChannel(
            @NonNull FileChannel ch, long size, @NonNull MessageDigest sha
    ) throws IOException {
        int headLen = (int) Math.min(size, FP_SAMPLE_BYTES);
        if (headLen > 0) {
            ByteBuffer hb = ByteBuffer.allocate(headLen);
            ch.position(0L);
            while (hb.hasRemaining()) {
                if (ch.read(hb) <= 0) break;
            }
            sha.update(hb.array(), 0, hb.position());
        }
        if (size > FP_SAMPLE_BYTES) {
            long tailStart = Math.max((long) FP_SAMPLE_BYTES, size - FP_SAMPLE_BYTES);
            int tailLen = (int) Math.min(size - tailStart, FP_SAMPLE_BYTES);
            if (tailLen > 0) {
                ByteBuffer tb = ByteBuffer.allocate(tailLen);
                ch.position(tailStart);
                while (tb.hasRemaining()) {
                    if (ch.read(tb) <= 0) break;
                }
                sha.update(tb.array(), 0, tb.position());
            }
        }
    }

    @NonNull
    public static SafTreeWalkResult walkSafFolderTree(@NonNull Context ctx, @NonNull Uri treeUri)
            throws IOException {
        if ("file".equalsIgnoreCase(treeUri.getScheme()) && treeUri.getPath() != null) {
            File root = new File(treeUri.getPath());
            if (!root.exists() || !root.isDirectory()) {
                throw new FileNotFoundException(treeUri.toString());
            }
            String rootName = sanitizeRelativePath(root.getName());
            if (rootName.isEmpty()) rootName = "Folder";
            List<String> emptyDirs = new ArrayList<>();
            List<SafTreeItem> files = new ArrayList<>();
            long[] total = new long[]{0L};
            walkJavaFileTree(root, rootName, emptyDirs, files, total);
            return new SafTreeWalkResult(rootName, emptyDirs, files, total[0]);
        }

        String treeDocId = DocumentsContract.getTreeDocumentId(treeUri);
        Uri rootDocUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, treeDocId);
        String rootName = queryDocumentName(ctx.getContentResolver(), rootDocUri);
        if (TextUtils.isEmpty(rootName)) {
            int colon = treeDocId != null ? treeDocId.lastIndexOf(':') : -1;
            String tail = (colon >= 0 && colon + 1 < treeDocId.length()) ? treeDocId.substring(colon + 1) : treeDocId;
            if (tail != null) {
                int slash = Math.max(tail.lastIndexOf('/'), tail.lastIndexOf('\\'));
                rootName = slash >= 0 ? tail.substring(slash + 1) : tail;
            }
        }
        rootName = sanitizeRelativePath(rootName);
        if (rootName.isEmpty()) rootName = "Folder";

        List<String> emptyDirs = new ArrayList<>();
        List<SafTreeItem> files = new ArrayList<>();
        long[] total = new long[]{0L};
        walkSafChildrenRecursive(ctx.getContentResolver(), treeUri, treeDocId, rootName, emptyDirs, files, total);
        return new SafTreeWalkResult(rootName, emptyDirs, files, total[0]);
    }

    private static void checkTreeSize(List<String> dirs, List<SafTreeItem> files) throws IOException {
        if (files.size() + dirs.size() >= MAX_SAF_WALK_ITEMS) throw new IOException("Folder entry limit exceeded");
    }

    private static void walkJavaFileTree(
            @NonNull File dir,
            @NonNull String relPrefix,
            @NonNull List<String> emptyDirs,
            @NonNull List<SafTreeItem> files,
            @NonNull long[] totalBytes
    ) throws IOException {
        checkTreeSize(emptyDirs, files);
        File[] children = dir.listFiles();
        if (children == null) throw new IOException("Cannot list source folder");
        if (children.length == 0) {
            emptyDirs.add(relPrefix);
            return;
        }
        for (File child : children) {
            checkTreeSize(emptyDirs, files);
            String cleanName = sanitizeRelativePath(child.getName());
            if (cleanName.isEmpty()) throw new IOException("Missing source name");
            String childRel = relPrefix + "/" + cleanName;
            if (child.isDirectory()) {
                walkJavaFileTree(child, childRel, emptyDirs, files, totalBytes);
            } else if (child.isFile()) {
                long sz = Math.max(0L, child.length());
                totalBytes[0] += sz;
                files.add(new SafTreeItem(Uri.fromFile(child), childRel, sz));
            }
        }
    }

    private static void walkSafChildrenRecursive(
            @NonNull ContentResolver cr,
            @NonNull Uri treeUri,
            @NonNull String parentDocId,
            @NonNull String relPrefix,
            @NonNull List<String> emptyDirs,
            @NonNull List<SafTreeItem> files,
            @NonNull long[] totalBytes
    ) throws IOException {
        checkTreeSize(emptyDirs, files);
        Uri childrenUri = DocumentsContract.buildChildDocumentsUriUsingTree(treeUri, parentDocId);
        String[] proj = new String[]{
                DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                DocumentsContract.Document.COLUMN_MIME_TYPE,
                DocumentsContract.Document.COLUMN_SIZE
        };
        boolean hasChild = false;
        try (Cursor c = cr.query(childrenUri, proj, null, null, null)) {
            if (c == null) throw new IOException("Cannot list selected folder");
            {
                while (c.moveToNext()) {
                    checkTreeSize(emptyDirs, files);
                    String docId = c.getString(0);
                    String name = sanitizeRelativePath(c.getString(1));
                    String mime = c.getString(2);
                    long sz = c.isNull(3) ? 0L : Math.max(0L, c.getLong(3));
                    if (TextUtils.isEmpty(docId) || name.isEmpty()) throw new IOException("Incomplete document provider entry");
                    hasChild = true;
                    String childRel = relPrefix + "/" + name;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                        walkSafChildrenRecursive(cr, treeUri, docId, childRel, emptyDirs, files, totalBytes);
                    } else {
                        Uri docUri = DocumentsContract.buildDocumentUriUsingTree(treeUri, docId);
                        totalBytes[0] += sz;
                        files.add(new SafTreeItem(docUri, childRel, sz));
                    }
                }
            }
        } catch (RuntimeException error) {
            throw new IOException("Cannot read folder contents", error);
        }
        if (!hasChild) {
            emptyDirs.add(relPrefix);
        }
    }

    @Nullable
    private static String queryDocumentName(@NonNull ContentResolver cr, @NonNull Uri docUri) {
        try (Cursor c = cr.query(docUri, new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME},
                null, null, null)) {
            if (c != null && c.moveToFirst() && !c.isNull(0)) {
                return c.getString(0);
            }
        } catch (RuntimeException ignored) {
        }
        return null;
    }

    public static void ensurePublicDownloadSubfolder(@NonNull String relDir) throws IOException {
        String clean = sanitizeRelativePath(relDir);
        if (clean.isEmpty()) return;
        File dl = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
        File target = new File(new File(dl, "VVRemote"), clean);
        if (!target.isDirectory() && !target.mkdirs() && !target.isDirectory())
            throw new IOException("Cannot create download folder");
    }

    @NonNull
    public static CommittedLocalFile commitPartToPublicDownloads(
            @NonNull Context ctx,
            @NonNull File partFile,
            @NonNull String rawRelativePath
    ) throws IOException {
        String cleanRel = sanitizeRelativePath(rawRelativePath);
        if (cleanRel.isEmpty()) cleanRel = "download.bin";
        int lastSlash = cleanRel.lastIndexOf('/');
        String relSubDir = lastSlash > 0 ? cleanRel.substring(0, lastSlash) : "";
        String leafName = lastSlash >= 0 ? cleanRel.substring(lastSlash + 1) : cleanRel;
        String mime = guessMimeType(leafName);
        String displayPath = "Download/VVRemote/" + cleanRel;

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            ContentResolver cr = ctx.getContentResolver();
            String mediaRelPath = Environment.DIRECTORY_DOWNLOADS + "/VVRemote"
                    + (relSubDir.isEmpty() ? "" : ("/" + relSubDir));
            ContentValues cv = new ContentValues();
            cv.put(MediaStore.MediaColumns.DISPLAY_NAME, leafName);
            cv.put(MediaStore.MediaColumns.MIME_TYPE, mime);
            cv.put(MediaStore.MediaColumns.RELATIVE_PATH, mediaRelPath);
            cv.put(MediaStore.MediaColumns.IS_PENDING, 1);

            Uri itemUri = cr.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, cv);
            if (itemUri != null) {
                try (InputStream in = new FileInputStream(partFile);
                     OutputStream out = cr.openOutputStream(itemUri)) {
                    if (out == null) throw new IOException("MediaStore output stream null");
                    byte[] buf = new byte[64 * 1024];
                    int n;
                    while ((n = in.read(buf)) > 0) {
                        out.write(buf, 0, n);
                    }
                    out.flush();
                } catch (Exception e) {
                    try { cr.delete(itemUri, null, null); } catch (Throwable ignored) { }
                    throw e;
                }
                ContentValues done = new ContentValues();
                done.put(MediaStore.MediaColumns.IS_PENDING, 0);
                cr.update(itemUri, done, null, null);
                //noinspection ResultOfMethodCallIgnored
                partFile.delete();
                return new CommittedLocalFile(itemUri, mime, displayPath);
            }
        }

        File dlRoot = Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS);
        File baseDir = new File(dlRoot, "VVRemote");
        if (!baseDir.exists() && !baseDir.mkdirs()) {
            baseDir = new File(ctx.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), "VVRemote");
            //noinspection ResultOfMethodCallIgnored
            baseDir.mkdirs();
        }
        File targetDir = relSubDir.isEmpty() ? baseDir : new File(baseDir, relSubDir);
        //noinspection ResultOfMethodCallIgnored
        targetDir.mkdirs();
        File dest = resolveNonCollidingFile(targetDir, leafName);
        if (!partFile.renameTo(dest)) {
            try (InputStream in = new FileInputStream(partFile);
                 OutputStream out = new FileOutputStream(dest)) {
                byte[] buf = new byte[64 * 1024];
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                }
            }
            //noinspection ResultOfMethodCallIgnored
            partFile.delete();
        }
        Uri shareUri;
        try {
            shareUri = FileProvider.getUriForFile(ctx, ctx.getPackageName() + ".fileprovider", dest);
        } catch (IllegalArgumentException e) {
            shareUri = Uri.fromFile(dest);
        }
        return new CommittedLocalFile(shareUri, mime, displayPath);
    }

    @NonNull
    private static File resolveNonCollidingFile(@NonNull File dir, @NonNull String name) {
        File candidate = new File(dir, name);
        if (!candidate.exists()) return candidate;
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        for (int i = 1; i <= 999; i++) {
            File alt = new File(dir, stem + " (" + i + ")" + ext);
            if (!alt.exists()) return alt;
        }
        return candidate;
    }

    @NonNull
    public static String guessMimeType(@NonNull String fileName) {
        int dot = fileName.lastIndexOf('.');
        if (dot > 0 && dot + 1 < fileName.length()) {
            String ext = fileName.substring(dot + 1).toLowerCase(Locale.ROOT);
            if ("apk".equals(ext)) return OpenApkActivity.MIME;
            String mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext);
            if (!TextUtils.isEmpty(mime)) return mime;
        }
        return "application/octet-stream";
    }

    @Nullable
    static Intent completedFileIntent(@NonNull Context ctx, @NonNull VibeFileTransferTask task) {
        Uri file = task.completedLocalUri;
        if (task.isFolder || task.direction == VibeFileTransferTask.Direction.UPLOAD
                || task.status != VibeFileTransferTask.Status.COMPLETED || file == null
                || !"content".equals(file.getScheme())) return null;
        String name = TextUtils.isEmpty(task.savedDisplayPath) ? task.title : task.savedDisplayPath;
        String mime = task.completedMimeType;
        if (OpenApkActivity.MIME.equalsIgnoreCase(mime) || name.toLowerCase(Locale.ROOT).endsWith(".apk")) {
            return new Intent(ctx, OpenApkActivity.class).setData(file);
        }
        if (TextUtils.isEmpty(mime)) mime = "*/*";
        return new Intent(Intent.ACTION_VIEW).setDataAndType(file, mime)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
    }

    public static void openCompletedTask(@NonNull Context ctx, @NonNull VibeFileTransferTask task) {
        try {
            Intent view = completedFileIntent(ctx, task);
            if (view != null) {
                if (!(ctx instanceof android.app.Activity)) view.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                ctx.startActivity(view);
                return;
            }
        } catch (Exception ignored) {
        }
        try {
            Intent dlIntent = new Intent(DownloadManager.ACTION_VIEW_DOWNLOADS);
            dlIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            ctx.startActivity(dlIntent);
        } catch (Exception e) {
            Toast.makeText(ctx, R.string.vsp_ft_open_failed, Toast.LENGTH_LONG).show();
        }
    }

    public static void shareCompletedTask(@NonNull Context ctx, @NonNull VibeFileTransferTask task) {
        if (task.completedLocalUri == null) {
            openCompletedTask(ctx, task);
            return;
        }
        try {
            Intent share = new Intent(Intent.ACTION_SEND);
            share.setType(!TextUtils.isEmpty(task.completedMimeType) ? task.completedMimeType : "*/*");
            share.putExtra(Intent.EXTRA_STREAM, task.completedLocalUri);
            share.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            Intent chooser = Intent.createChooser(share, task.title);
            chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            ctx.startActivity(chooser);
        } catch (Exception e) {
            Toast.makeText(ctx, R.string.vsp_ft_open_failed, Toast.LENGTH_SHORT).show();
        }
    }
}
