package com.limelight.vibe.files;

import android.app.Activity;
import android.app.Dialog;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.net.Uri;
import android.util.DisplayMetrics;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.FrameLayout;
import android.widget.ScrollView;
import android.widget.Toast;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.Game;
import com.limelight.R;

import java.util.concurrent.atomic.AtomicInteger;

/**
 * In-stream floating glass File Browser / Transfer Manager and Android native system
 * file/folder picker launcher for {@link Game} Quick Sidebar ({@code 发送文件 / 获取文件}).
 */
public final class VibeInStreamFileHelper {

    private static final AtomicInteger ACTIVE_PICKER_COUNT = new AtomicInteger(0);
    private static final AtomicInteger LAUNCHER_KEY_SEQ = new AtomicInteger(1);

    private VibeInStreamFileHelper() {
    }

    public static boolean isPickingFiles() {
        return ACTIVE_PICKER_COUNT.get() > 0;
    }

    @Nullable
    private static VibeFileSessionPool.PairedHostTarget resolveLiveStreamTarget(@NonNull Game game) {
        return VibeFileSessionPool.liveTarget(game);
    }

    /**
     * Secondary compact floating chooser shown when tapping {@code 发送文件} in Quick Sidebar:
     * offers {@code 选择文件} (native Android system sheet), {@code 选择文件夹}, and {@code 查看传输列表}.
     */
    public static void showSendToPcChooser(@NonNull final Game game) {
        if (game.isFinishing() || game.isDestroyed()) return;
        final VibeFileSessionPool.PairedHostTarget target = resolveLiveStreamTarget(game);
        if (target == null) {
            Toast.makeText(game, R.string.vsp_ft_no_paired_pc, Toast.LENGTH_SHORT).show();
            return;
        }

        android.content.Context themed = com.limelight.utils.VibeDialogs.themed(game);
        View sheet = LayoutInflater.from(themed).inflate(R.layout.dialog_vibe_send_file_sheet, null, false);
        final Dialog dialog = new Dialog(themed, R.style.VibeProgressDialogTheme);
        ScrollView content = new ScrollView(themed);
        content.addView(sheet);
        dialog.setContentView(content);
        dialog.setCanceledOnTouchOutside(true);

        sheet.findViewById(R.id.vibeSheetPickFilesBtn).setOnClickListener(v -> {
            dialog.dismiss();
            launchSystemPickerFromGame(game, target, "", false, null);
        });
        sheet.findViewById(R.id.vibeSheetPickFolderBtn).setOnClickListener(v -> {
            dialog.dismiss();
            launchSystemPickerFromGame(game, target, "", true, null);
        });
        sheet.findViewById(R.id.vibeSheetOpenManagerBtn).setOnClickListener(v -> {
            dialog.dismiss();
            showFloatingFileBrowser(game, true);
        });

        configureDialog(dialog);
        Window w = dialog.getWindow();
        if (w != null) {
            DisplayMetrics dm = game.getResources().getDisplayMetrics();
            WindowManager.LayoutParams params = w.getAttributes();
            params.gravity = Gravity.CENTER_VERTICAL | Gravity.END;
            params.x = Math.round(dm.density * 12);
            params.width = Math.min(Math.max(1, dm.widthPixels - 2 * params.x), Math.round(368 * dm.density));
            params.height = ViewGroup.LayoutParams.WRAP_CONTENT;
            w.setAttributes(params);
        }
        dialog.show();
    }

    /**
     * Opens the floating glass {@code 电脑文件 / 传输列表} window right over the running stream
     * without interrupting video or audio decoding.
     */
    public static void showFloatingFileBrowser(@NonNull final Game game, boolean startOnTransfersTab) {
        if (game.isFinishing() || game.isDestroyed()) return;

        android.content.Context themed = com.limelight.utils.VibeDialogs.themed(game);
        final Dialog dialog = new Dialog(themed, R.style.VibeProgressDialogTheme);
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
        FrameLayout container = new FrameLayout(themed);
        container.setClipToOutline(true);
        container.setBackgroundResource(R.drawable.vibe_bg_card_static);
        int border = Math.max(1, Math.round(game.getResources().getDisplayMetrics().density));
        container.setPadding(border, border, border, border);

        View owner = game.getWindow().getDecorView();
        StreamFileWindow.State state = StreamFileWindow.State.of(owner);
        VibeFileSessionPool.PairedHostTarget live = resolveLiveStreamTarget(game);
        final VibeFileBrowserController[] holder = new VibeFileBrowserController[1];
        VibeFileBrowserController ctrl = new VibeFileBrowserController(
                themed,
                container,
                live == null ? null : live.pcUuid,
                startOnTransfersTab,
                new VibeFileBrowserController.HostActions() {
                    @Override
                    public void onCloseRequested() {
                        dialog.dismiss();
                    }

                    @Override
                    public void onPickUploadFilesRequested(
                            @NonNull VibeFileSessionPool.PairedHostTarget target,
                            @NonNull String remoteDir
                    ) {
                        launchSystemPickerFromGame(game, target, remoteDir, false,
                                () -> { if (holder[0] != null) holder[0].switchTab(true); });
                    }

                    @Override
                    public void onPickUploadFolderRequested(
                            @NonNull VibeFileSessionPool.PairedHostTarget target,
                            @NonNull String remoteDir
                    ) {
                        launchSystemPickerFromGame(game, target, remoteDir, true,
                                () -> { if (holder[0] != null) holder[0].switchTab(true); });
                    }
                }, state);
        holder[0] = ctrl;
        container.addView(ctrl.getView(), new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        dialog.setContentView(container);
        dialog.setCanceledOnTouchOutside(true);
        dialog.setOnKeyListener((d, keyCode, event) -> {
            if (keyCode == KeyEvent.KEYCODE_BACK && event.getAction() == KeyEvent.ACTION_UP) {
                if (ctrl.handleBackPressed()) {
                    return true;
                }
                d.dismiss();
                return true;
            }
            return false;
        });
        configureDialog(dialog);
        StreamFileWindow window = new StreamFileWindow(owner, dialog, state);
        dialog.setOnDismissListener(d -> {
            window.detach();
            holder[0] = null;
            ctrl.destroy();
        });
        dialog.show();
    }

    private static void configureDialog(Dialog dialog) {
        Window w = dialog.getWindow();
        if (w != null) {
            w.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            w.clearFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                    | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM);
            w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
            w.setDimAmount(0.22f);
        }
    }

    private static void launchSystemPickerFromGame(
            @NonNull final Game game,
            @NonNull final VibeFileSessionPool.PairedHostTarget target,
            @NonNull final String remoteDir,
            final boolean folderMode,
            @Nullable final Runnable onQueuedCallback
    ) {
        final String key = "vsp_in_stream_pick_" + LAUNCHER_KEY_SEQ.getAndIncrement();
        @SuppressWarnings("unchecked")
        final ActivityResultLauncher<Intent>[] launcherHolder = new ActivityResultLauncher[1];
        ACTIVE_PICKER_COUNT.incrementAndGet();
        game.onUsbPermissionPromptStarting();

        launcherHolder[0] = game.getActivityResultRegistry().register(
                key,
                new ActivityResultContracts.StartActivityForResult(),
                result -> {
                    try {
                        if (launcherHolder[0] != null) {
                            launcherHolder[0].unregister();
                        }
                        if (result.getResultCode() == Activity.RESULT_OK && result.getData() != null) {
                            if (folderMode) {
                                Uri tree = result.getData().getData();
                                if (tree != null) {
                                    VibeFileTransferActivity.takeReadPermissionBestEffort(game, tree);
                                    VibeFileTransferTask t = VibeFileTransferManager.getInstance(game)
                                            .enqueueUploadUri(target, tree, true, remoteDir);
                                    Toast.makeText(game,
                                            game.getString(R.string.vsp_ft_toast_queued_upload, t.title),
                                            Toast.LENGTH_SHORT).show();
                                    if (onQueuedCallback != null) onQueuedCallback.run();
                                }
                            } else {
                                int cnt = VibeFileTransferActivity.dispatchPickedFilesToManager(
                                        game, target, remoteDir, result.getData());
                                if (cnt > 0 && onQueuedCallback != null) onQueuedCallback.run();
                            }
                        }
                    } finally {
                        ACTIVE_PICKER_COUNT.updateAndGet(v -> Math.max(0, v - 1));
                        game.onUsbPermissionPromptCompleted();
                    }
                });

        try {
            Intent intent = folderMode
                    ? VibeFileTransferActivity.buildOpenFolderTreeIntent()
                    : VibeFileTransferActivity.buildOpenMultiFilesIntent();
            launcherHolder[0].launch(intent);
        } catch (Exception e) {
            if (launcherHolder[0] != null) launcherHolder[0].unregister();
            ACTIVE_PICKER_COUNT.updateAndGet(v -> Math.max(0, v - 1));
            game.onUsbPermissionPromptCompleted();
            Toast.makeText(game, e.getMessage(), Toast.LENGTH_SHORT).show();
        }
    }
}
