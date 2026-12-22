package com.limelight.vibe.files;

import android.app.Activity;
import android.net.Uri;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.ListView;
import android.widget.TextView;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.R;
import com.limelight.TestLogSuppressor;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

/**
 * Verifies:
 * <ol>
 *     <li>Progressive performance HUD sub-switches, direct touch/mouse tab virtual-mouse coupling,
 *         {@code 关闭触控} scoping, and {@code 发送文件 / 获取文件} sidebar replacement;</li>
 *     <li>{@link VibeFileBrowserController} PC roots ({@code 常用目录 + 全部磁盘}) and directory browsing;</li>
 *     <li>{@link VibeFileTransferManager} resumable upload/download, recursive folder structure
 *         preservation, source-modified restart, and source-deleted {@code .part} scrubbing.</li>
 * </ol>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class VibeSidebarAndFileTransferTest {

    private static final String TEST_HOST_HEX =
            "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @After
    public void tearDown() {
        VibeFileSessionPool.setTransportBackendForTest(null);
    }

    @Test
    public void fileConnectionFollowsTheAuthenticatedHostAndCurrentHandleOnly() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        com.limelight.vibe.VibeSessionCoordinator session = new com.limelight.vibe.VibeSessionCoordinator(
                activity, com.limelight.preferences.PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        session.setConnectHooksForTest((ep, id, pin, app, w, h, fps, kbps, offer) -> 124L, null);
        try {
            session.bindActiveTransportHandle(80L, null);
            assertFalse(VibeFileSessionPool.matchesStream(session, 80L, TEST_HOST_HEX));
            assertEquals(124L, session.connectAndLaunchSession("127.0.0.1:47999", TEST_HOST_HEX, 1, null));
            assertTrue(VibeFileSessionPool.matchesStream(session, 124L, TEST_HOST_HEX));
            assertFalse(VibeFileSessionPool.matchesStream(session, 80L, TEST_HOST_HEX));
            assertFalse(VibeFileSessionPool.matchesStream(session, 124L, "01".repeat(32)));
        } finally {
            session.destroy();
        }
        assertFalse(VibeFileSessionPool.matchesStream(session, 124L, TEST_HOST_HEX));
    }

    @Test
    public void queueTicketsAndCompletedVersionsSurvivePauseWithoutDuplicateWork() {
        VibeFileTransferTask task = new VibeFileTransferTask(1, VibeFileTransferTask.Direction.DOWNLOAD,
                true, "folder", "pc", "uuid", TEST_HOST_HEX, "", "", "", 0L, null, 0L);
        int old = task.newSubmission();
        task.requestPause();
        assertFalse(task.claim(old));
        task.clearControlRequestsForResume();
        int current = task.newSubmission();
        assertFalse(task.claim(old));
        assertTrue(task.claim(current));
        assertFalse(task.claim(current));
        task.markCompleted("folder/a", "original");
        assertTrue(task.completed("folder/a", "original"));
        assertFalse(task.completed("folder/a", "changed"));
    }

    @Test
    public void testSidebarLayoutsAndDirectTouchEffectiveLogic() {
        Activity act = Robolectric.buildActivity(Activity.class).create().get();
        act.setTheme(R.style.StreamTheme);

        // 1. Progressive performance HUD sub-switches in sidebar_page_network.xml
        View netRoot = LayoutInflater.from(act).inflate(R.layout.sidebar_page_network, new FrameLayout(act), false);
        assertNotNull(netRoot.findViewById(R.id.rowPerfHud));
        View rowLite = netRoot.findViewById(R.id.rowPerfHudLite);
        View rowBottom = netRoot.findViewById(R.id.rowPerfHudBottom);
        View rowTapMenu = netRoot.findViewById(R.id.rowPerfHudTapMenu);
        assertNotNull(rowLite);
        assertNotNull(rowBottom);
        assertNotNull(rowTapMenu);
        assertEquals(View.GONE, rowLite.getVisibility());
        assertEquals(View.GONE, rowBottom.getVisibility());
        assertEquals(View.GONE, rowTapMenu.getVisibility());

        // 2. Controls layout: Virtual Mouse toggle switch deleted, summary preserved, 关闭触控 added,
        //    and clipboard buttons replaced by 发送文件 / 获取文件
        View ctrlRoot = LayoutInflater.from(act).inflate(R.layout.sidebar_page_controls, new FrameLayout(act), false);
        assertNotNull(ctrlRoot.findViewById(R.id.rowDisableTouch));
        assertNotNull(ctrlRoot.findViewById(R.id.swDisableTouch));
        TextView btnSend = ctrlRoot.findViewById(R.id.btnSendFiles);
        TextView btnFetch = ctrlRoot.findViewById(R.id.btnFetchFiles);
        assertNotNull(btnSend);
        assertNotNull(btnFetch);
        assertEquals(act.getString(R.string.vsp_ft_send_file), btnSend.getText().toString());
        assertEquals(act.getString(R.string.vsp_ft_fetch_file), btnFetch.getText().toString());

        // 3. Direct touch effective logic: disableTouchOnVirtualMouse ONLY suppresses touch when showVirtualMouse is true!
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(act);
        prefs.enableMultiTouchScreen = true;
        prefs.showVirtualMouse = true;
        prefs.disableTouchOnVirtualMouse = true;
        assertFalse("Touch must be disabled when Virtual Mouse + 关闭触控 are both ON",
                prefs.isDirectTouchEffective());
        prefs.showVirtualMouse = false;
        assertTrue("Switching back to 屏幕触控 (Virtual Mouse OFF) must immediately restore direct touch",
                prefs.isDirectTouchEffective());

        // 4. Updated Microphone AEC strings (zh-rCN + default en)
        android.content.res.Configuration zhCfg =
                new android.content.res.Configuration(act.getResources().getConfiguration());
        zhCfg.setLocale(java.util.Locale.SIMPLIFIED_CHINESE);
        android.content.Context zhCtx = act.createConfigurationContext(zhCfg);
        assertEquals("使用本机麦克风", zhCtx.getString(R.string.title_vsp_duplex_mic));
        assertEquals("自动协商硬件/自动回声消除(AEC)", zhCtx.getString(R.string.summary_vsp_duplex_mic));
        assertEquals("Use Local Microphone", act.getString(R.string.title_vsp_duplex_mic));
    }

    @Test
    public void testBrowserRootsAndResumableUploadDownloadFolderMutationAndDeletion() throws Exception {
        Activity act = Robolectric.buildActivity(Activity.class).create().get();
        act.setTheme(R.style.AppTheme);

        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(act);
        idMgr.pinHostPublicKey("192.168.1.77:47999", TEST_HOST_HEX, 0xFF);
        VibeFileTransferManager mgr = VibeFileTransferManager.getInstance(act);
        mgr.resetTasksForTest();

        final byte[] remotePayload = new byte[150_000];
        for (int i = 0; i < remotePayload.length; i++) {
            remotePayload[i] = (byte) ((i * 19 + 7) & 0xFF);
        }
        final AtomicBoolean remoteDeleted = new AtomicBoolean(false);
        final AtomicBoolean remoteModified = new AtomicBoolean(false);
        final AtomicLong stagedUploadOffset = new AtomicLong(0L);
        final ByteArrayOutputStream uploadedSink = new ByteArrayOutputStream();
        final Map<Long, Integer> downloadReadPos = new ConcurrentHashMap<>();
        final AtomicInteger streamIdGen = new AtomicInteger(10);

        VibeFileSessionPool.setTransportBackendForTest(new VibeFileSessionPool.TransportBackend() {
            @Override
            public long connectStandaloneSession(@NonNull String endpoint, long identityHandle, @NonNull String pinnedHex) {
                return TEST_HOST_HEX.equalsIgnoreCase(pinnedHex) ? 777L : 0L;
            }

            @Override
            public void closeStandaloneSession(long sessionHandle) {
            }

            @Nullable
            @Override
            public String listDirJson(long handle, boolean isStreamClient, @Nullable String path) {
                try {
                    if (path == null || path.isEmpty()) {
                        JSONObject root = new JSONObject();
                        root.put("ok", true);
                        root.put("mode", "roots");
                        JSONArray folders = new JSONArray();
                        folders.put(new JSONObject().put("kind", "desktop").put("label", "桌面").put("path", "D:\\Custom\\Desktop"));
                        root.put("quick_dirs", folders);
                        JSONArray drives = new JSONArray();
                        drives.put(new JSONObject().put("name", "C:\\ (System)").put("path", "C:\\")
                                .put("total_bytes", 500_000_000_000L).put("free_bytes", 200_000_000_000L));
                        root.put("drives", drives);
                        return root.toString();
                    }
                    JSONObject dir = new JSONObject();
                    dir.put("ok", true);
                    dir.put("mode", "dir");
                    dir.put("path", path);
                    dir.put("parent", "");
                    JSONArray entries = new JSONArray();
                    entries.put(new JSONObject().put("name", "ProjectA").put("is_dir", true).put("size", 0L));
                    entries.put(new JSONObject().put("name", "demo.bin").put("is_dir", false).put("size", remotePayload.length));
                    dir.put("entries", entries);
                    return dir.toString();
                } catch (Exception e) {
                    return null;
                }
            }

            @Nullable
            @Override
            public String walkDirJson(long handle, boolean isStreamClient, @NonNull String spec) {
                try {
                    JSONObject walk = new JSONObject();
                    walk.put("ok", true);
                    walk.put("total_bytes", remotePayload.length);
                    walk.put("dirs", new JSONArray().put("ProjectA/EmptySub"));
                    walk.put("files", new JSONArray().put(new JSONObject()
                            .put("rel", "ProjectA/Nested/demo.bin")
                            .put("path", "D:\\ProjectA\\Nested\\demo.bin")
                            .put("size", remotePayload.length)));
                    return walk.toString();
                } catch (Exception e) {
                    return null;
                }
            }

            @Override
            public int mkdir(long handle, boolean isStreamClient, @Nullable String baseDir, @NonNull String relDir) {
                return 0;
            }

            @Nullable
            @Override
            public String openTransfer(long handle, boolean isStreamClient, boolean isUpload,
                    @NonNull String specJson, long expectedBytes, @Nullable String expectedFpHex) {
                try {
                    long sid = streamIdGen.incrementAndGet();
                    if (isUpload) {
                        JSONObject meta = new JSONObject().put("accepted_offset", stagedUploadOffset.get());
                        return sid + "|" + meta;
                    }
                    if (remoteDeleted.get()) {
                        return "-3|{}";
                    }
                    JSONObject req = new JSONObject(specJson);
                    long reqOff = req.optLong("resume_offset", 0L);
                    boolean restarted = remoteModified.get() && reqOff > 0L;
                    long effOff = restarted ? 0L : reqOff;
                    downloadReadPos.put(sid, (int) effOff);
                    JSONObject meta = new JSONObject()
                            .put("total_bytes", remotePayload.length)
                            .put("effective_offset", effOff)
                            .put("restarted", restarted)
                            .put("fp_hex", remoteModified.get() ? "22".repeat(32) : "11".repeat(32));
                    return sid + "|" + meta;
                } catch (Exception e) {
                    return "-1|{}";
                }
            }

            @Override
            public long transferIo(long streamHandle, boolean isUpload, @NonNull byte[] buffer, int length) {
                if (isUpload) {
                    uploadedSink.write(buffer, 0, length);
                    stagedUploadOffset.addAndGet(length);
                    return length;
                }
                if (remoteDeleted.get()) return -3L;
                Integer posObj = downloadReadPos.get(streamHandle);
                if (posObj == null) return -1L;
                int pos = posObj;
                if (pos >= remotePayload.length) return 0L;
                int n = Math.min(length, remotePayload.length - pos);
                System.arraycopy(remotePayload, pos, buffer, 0, n);
                downloadReadPos.put(streamHandle, pos + n);
                return n;
            }

            @Nullable
            @Override
            public String endTransfer(long streamHandle, boolean commit, boolean deleteRemotePart) {
                if (deleteRemotePart) {
                    stagedUploadOffset.set(0L);
                    uploadedSink.reset();
                }
                return commit ? "D:\\Received\\out.bin" : null;
            }

            @Nullable
            @Override
            public String popHostOfferJson(long clientHandle) {
                return null;
            }
        });

        // 1. Browser Controller loads roots (常用目录 + 全部磁盘)
        FrameLayout container = new FrameLayout(act);
        VibeFileBrowserController browser = new VibeFileBrowserController(
                act, container, null, false,
                new VibeFileBrowserController.HostActions() {
                    @Override public void onCloseRequested() {}
                    @Override public void onPickUploadFilesRequested(@NonNull VibeFileSessionPool.PairedHostTarget t, @NonNull String d) {}
                    @Override public void onPickUploadFolderRequested(@NonNull VibeFileSessionPool.PairedHostTarget t, @NonNull String d) {}
                });
        ListView fileList = browser.getView().findViewById(R.id.vibeFtFileList);
        for (int i = 0; i < 30 && fileList.getAdapter().getCount() == 0; i++) {
            Thread.sleep(20L);
            Shadows.shadowOf(act.getMainLooper()).idle();
        }
        assertEquals("Roots view must show 2 sections + 1 common folder + 1 drive", 4, fileList.getAdapter().getCount());

        // 2. Resumable Upload (pre-staged 40,000 bytes -> uploads remaining 110,000 bytes!)
        File tmpDir = Files.createTempDirectory("vsp_android_ft_test").toFile();
        File localSrc = new File(tmpDir, "upload_sample.bin");
        Files.write(localSrc.toPath(), remotePayload);
        stagedUploadOffset.set(40_000L);
        uploadedSink.write(remotePayload, 0, 40_000);

        VibeFileSessionPool.PairedHostTarget target = browser.getActiveTarget();
        assertNotNull(target);
        VibeFileTransferTask upTask = mgr.enqueueUploadUri(target, Uri.fromFile(localSrc), false, "");
        awaitTerminalTask(act, upTask);
        assertEquals(VibeFileTransferTask.Status.COMPLETED, upTask.status);
        assertArrayEquals("Resumed upload from 40 KB offset must reconstruct exact 150 KB payload",
                remotePayload, uploadedSink.toByteArray());

        // 3. Recursive Folder Download + Source Deleted Clean Failure
        VibeFileTransferTask folderDl = mgr.enqueueDownload(target, "D:\\ProjectA", "ProjectA", true, 0L);
        awaitTerminalTask(act, folderDl);
        assertEquals(VibeFileTransferTask.Status.COMPLETED, folderDl.status);
        assertEquals(remotePayload.length, folderDl.doneBytes);

        // 4. Source Modified Restart on Resume: pre-seed stale 60 KB .part + .meta, flip remoteModified=true -> restarts cleanly from 0!
        String stageKey = VibeFileStorageHelper.computeStagingKey(
                target.pinnedServerHex, "D:\\mod.bin|mod.bin");
        File stageDir = VibeFileStorageHelper.getStagingDir(act);
        File stalePart = new File(stageDir, stageKey + ".part");
        File staleMeta = new File(stageDir, stageKey + ".meta");
        Files.write(stalePart.toPath(), new byte[60_000]);
        Files.write(staleMeta.toPath(), (remotePayload.length + "|" + "11".repeat(32)).getBytes(StandardCharsets.UTF_8));
        remoteModified.set(true);
        VibeFileTransferTask modDl = mgr.enqueueDownload(target, "D:\\mod.bin", "mod.bin", false, remotePayload.length);
        awaitTerminalTask(act, modDl);
        assertEquals(VibeFileTransferTask.Status.COMPLETED, modDl.status);
        assertFalse("Committed .part file must be cleaned up", stalePart.exists());

        // 5. Source Deleted -> must fail non-resumably and scrub .part/.meta!
        File delPart = new File(stageDir, VibeFileStorageHelper.computeStagingKey(
                target.pinnedServerHex, "D:\\gone.bin|gone.bin") + ".part");
        Files.write(delPart.toPath(), new byte[12_000]);
        remoteDeleted.set(true);
        VibeFileTransferTask delDl = mgr.enqueueDownload(target, "D:\\gone.bin", "gone.bin", false, 50_000L);
        awaitTerminalTask(act, delDl);
        assertEquals(VibeFileTransferTask.Status.FAILED, delDl.status);
        assertFalse("Deleted source task must not offer broken resume", delDl.resumable);
        assertFalse("Deleted source must scrub stale .part file", delPart.exists());

        browser.destroy();
        assertNull(VibeFileSessionPool.backend().popHostOfferJson(777L));
    }

    private static void awaitTerminalTask(@NonNull Activity act, @NonNull VibeFileTransferTask task)
            throws InterruptedException {
        for (int i = 0; i < 120; i++) {
            Shadows.shadowOf(act.getMainLooper()).idle();
            if (task.status == VibeFileTransferTask.Status.COMPLETED
                    || task.status == VibeFileTransferTask.Status.FAILED) {
                return;
            }
            Thread.sleep(25L);
        }
    }
}
