package com.limelight.vibe.files;

import android.app.Activity;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Bundle;
import android.widget.FrameLayout;
import android.widget.Toast;

import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.UiHelper;

/**
 * Standalone non-streaming Remote PC File Browser &amp; Resumable Transfer Manager Activity.
 */
public class VibeFileTransferActivity extends AppCompatActivity {

    public static final String EXTRA_PC_UUID = "pc_uuid";
    public static final String EXTRA_OPEN_TRANSFERS_TAB = "open_transfers_tab";

    private VibeFileBrowserController controller;
    @Nullable private VibeFileSessionPool.PairedHostTarget pendingUploadTarget;
    @NonNull private String pendingRemoteDir = "";

    private final ActivityResultLauncher<Intent> pickFilesLauncher =
            registerForActivityResult(new ActivityResultContracts.StartActivityForResult(), result -> {
                if (result.getResultCode() != Activity.RESULT_OK || result.getData() == null) return;
                VibeFileSessionPool.PairedHostTarget target = pendingUploadTarget != null
                        ? pendingUploadTarget : (controller != null ? controller.getActiveTarget() : null);
                if (target == null) return;
                int count = dispatchPickedFilesToManager(this, target, pendingRemoteDir, result.getData());
                if (count > 0 && controller != null) {
                    controller.switchTab(true);
                }
            });

    private final ActivityResultLauncher<Intent> pickFolderLauncher =
            registerForActivityResult(new ActivityResultContracts.StartActivityForResult(), result -> {
                if (result.getResultCode() != Activity.RESULT_OK || result.getData() == null) return;
                Uri treeUri = result.getData().getData();
                if (treeUri == null) return;
                takeReadPermissionBestEffort(this, treeUri);
                VibeFileSessionPool.PairedHostTarget target = pendingUploadTarget != null
                        ? pendingUploadTarget : (controller != null ? controller.getActiveTarget() : null);
                if (target == null) return;
                VibeFileTransferTask t = VibeFileTransferManager.getInstance(this)
                        .enqueueUploadUri(target, treeUri, true, pendingRemoteDir);
                Toast.makeText(this, getString(R.string.vsp_ft_toast_queued_upload, t.title), Toast.LENGTH_SHORT).show();
                if (controller != null) controller.switchTab(true);
            });

    public static void open(@NonNull Context context, @Nullable ComputerDetails computer) {
        Intent intent = new Intent(context, VibeFileTransferActivity.class);
        if (computer != null && computer.uuid != null) {
            intent.putExtra(EXTRA_PC_UUID, computer.uuid);
        }
        if (!(context instanceof Activity)) {
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        }
        context.startActivity(intent);
    }

    static int dispatchPickedFilesToManager(
            @NonNull Context ctx,
            @NonNull VibeFileSessionPool.PairedHostTarget target,
            @NonNull String remoteDir,
            @NonNull Intent data
    ) {
        VibeFileTransferManager mgr = VibeFileTransferManager.getInstance(ctx);
        int count = 0;
        String firstTitle = "";
        ClipData clip = data.getClipData();
        if (clip != null && clip.getItemCount() > 0) {
            for (int i = 0; i < clip.getItemCount(); i++) {
                Uri u = clip.getItemAt(i).getUri();
                if (u != null) {
                    takeReadPermissionBestEffort(ctx, u);
                    VibeFileTransferTask t = mgr.enqueueUploadUri(target, u, false, remoteDir);
                    if (count == 0) firstTitle = t.title;
                    count++;
                }
            }
        } else if (data.getData() != null) {
            Uri u = data.getData();
            takeReadPermissionBestEffort(ctx, u);
            VibeFileTransferTask t = mgr.enqueueUploadUri(target, u, false, remoteDir);
            firstTitle = t.title;
            count = 1;
        }
        if (count > 0) {
            String label = count > 1 ? (firstTitle + " +" + (count - 1)) : firstTitle;
            Toast.makeText(ctx, ctx.getString(R.string.vsp_ft_toast_queued_upload, label), Toast.LENGTH_SHORT).show();
        }
        return count;
    }

    static void takeReadPermissionBestEffort(@NonNull Context ctx, @NonNull Uri uri) {
        try {
            ctx.getContentResolver().takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
        } catch (Throwable ignored) {
        }
    }

    @NonNull
    public static Intent buildOpenMultiFilesIntent() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        intent.addCategory(Intent.CATEGORY_OPENABLE);
        intent.setType("*/*");
        intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        return intent;
    }

    @NonNull
    public static Intent buildOpenFolderTreeIntent() {
        Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        return intent;
    }

    @Override
    protected void onCreate(@Nullable Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);

        FrameLayout hostFrame = new FrameLayout(this);
        setContentView(hostFrame);
        UiHelper.notifyNewRootView(this);

        String pcUuid = getIntent() != null ? getIntent().getStringExtra(EXTRA_PC_UUID) : null;
        boolean startTransfers = getIntent() != null && getIntent().getBooleanExtra(EXTRA_OPEN_TRANSFERS_TAB, false);

        controller = new VibeFileBrowserController(
                this,
                hostFrame,
                pcUuid,
                startTransfers,
                new VibeFileBrowserController.HostActions() {
                    @Override
                    public void onCloseRequested() {
                        finish();
                    }

                    @Override
                    public void onPickUploadFilesRequested(
                            @NonNull VibeFileSessionPool.PairedHostTarget target,
                            @NonNull String remoteDir
                    ) {
                        pendingUploadTarget = target;
                        pendingRemoteDir = remoteDir;
                        try {
                            pickFilesLauncher.launch(buildOpenMultiFilesIntent());
                        } catch (Exception e) {
                            Toast.makeText(VibeFileTransferActivity.this, e.getMessage(), Toast.LENGTH_SHORT).show();
                        }
                    }

                    @Override
                    public void onPickUploadFolderRequested(
                            @NonNull VibeFileSessionPool.PairedHostTarget target,
                            @NonNull String remoteDir
                    ) {
                        pendingUploadTarget = target;
                        pendingRemoteDir = remoteDir;
                        try {
                            pickFolderLauncher.launch(buildOpenFolderTreeIntent());
                        } catch (Exception e) {
                            Toast.makeText(VibeFileTransferActivity.this, e.getMessage(), Toast.LENGTH_SHORT).show();
                        }
                    }
                });
        hostFrame.addView(controller.getView());
        UiHelper.applyStatusBarPadding(controller.getView());
    }

    @SuppressWarnings("deprecation")
    @Override
    public void onBackPressed() {
        if (controller != null && controller.handleBackPressed()) {
            return;
        }
        super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        if (controller != null) {
            controller.destroy();
            controller = null;
        }
        super.onDestroy();
    }
}
