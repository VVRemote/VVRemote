package com.limelight.easytier;

import android.app.Activity;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;

import com.limelight.R;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.UiHelper;
import com.limelight.utils.VibeMotionHelper;


/** Device list navigation and per-PC virtual IP binding. */
public final class EasyTierUiHelper {
    public static final int CONTEXT_MENU_BIND_EASYTIER_ID = 1090;

    private EasyTierUiHelper() {}

    public static void setupPcViewControls(@NonNull Activity activity) {
        View tab = activity.findViewById(R.id.vibeNavTabMesh);
        if (tab != null) tab.setOnClickListener(v ->
                VibeMotionHelper.switchTopLevelTab(activity, v, EasyTierSettingsActivity.class));
    }

    /** Displays the Stitch EasyTier peer virtual IPv4 binding modal for {@code computer}. */
    public static void showBindVirtualIpDialog(
            @NonNull final Activity activity,
            @NonNull final ComputerDetails computer,
            @Nullable final Runnable onUpdated
    ) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        final EasyTierController controller = EasyTierController.getInstance(activity);
        ComputerDetails.AddressTuple current = computer.easyTierAddress != null
                ? computer.easyTierAddress
                : controller.getBoundVirtualAddress(computer.uuid);

        final View dialogView = LayoutInflater.from(activity)
                .inflate(R.layout.dialog_easytier_bind_ip, null, false);
        TextView titleView = dialogView.findViewById(R.id.etBindDialogTitle);
        if (titleView != null) {
            titleView.setText(activity.getString(R.string.easytier_bind_dialog_title, computer.name));
        }

        final EditText input = dialogView.findViewById(R.id.etBindVirtualIpInput);
        if (current != null && current.address != null) {
            String text = current.port != EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT
                    ? (current.address + ":" + current.port)
                    : current.address;
            input.setText(text);
            input.setSelection(text.length());
        }

        final AlertDialog dialog = new AlertDialog.Builder(activity, R.style.VibeAlertDialogTheme)
                .setView(dialogView)
                .setCancelable(true)
                .create();

        dialogView.findViewById(R.id.etBindCloseBtn).setOnClickListener(v -> dialog.dismiss());
        dialogView.findViewById(R.id.etBindCancelBtn).setOnClickListener(v -> dialog.dismiss());
        dialogView.findViewById(R.id.etBindClearBtn).setOnClickListener(v -> {
            clearVirtualIp(controller, computer, onUpdated);
            dialog.dismiss();
        });
        dialogView.findViewById(R.id.etBindConfirmBtn).setOnClickListener(v -> {
            String raw = input.getText() != null ? input.getText().toString() : "";
            if (EasyTierInputNormalizer.stripInvisibleAndFullWidth(raw).trim().isEmpty()) {
                clearVirtualIp(controller, computer, onUpdated);
                dialog.dismiss();
                return;
            }
            EasyTierInputNormalizer.ParsedHostEndpoint parsed =
                    EasyTierInputNormalizer.parseHostEndpoint(raw, EasyTierLoopbackRegistry.DEFAULT_HTTP_PORT);
            String cleanIp = parsed != null
                    ? EasyTierInputNormalizer.normalizeUnicastIpv4(parsed.host)
                    : null;
            if (parsed == null || cleanIp == null) {
                Toast.makeText(activity, R.string.easytier_bind_invalid_ip, Toast.LENGTH_SHORT).show();
                return;
            }
            if (controller.isLocalEasyTierVirtualIp(cleanIp)) {
                Toast.makeText(activity, R.string.easytier_bind_self_vip_error, Toast.LENGTH_SHORT).show();
                return;
            }
            computer.easyTierAddress = new ComputerDetails.AddressTuple(cleanIp, parsed.port);
            if (computer.uuid != null) {
                controller.bindComputerVirtualIp(
                        computer.uuid, cleanIp, parsed.port, computer.httpsPort, false);
            }
            Toast.makeText(
                    activity,
                    activity.getString(R.string.easytier_bind_saved_toast, cleanIp),
                    Toast.LENGTH_SHORT
            ).show();
            if (onUpdated != null) {
                onUpdated.run();
            }
            dialog.dismiss();
        });

        dialog.show();
        Window window = dialog.getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            int screenWidthPx = activity.getResources().getDisplayMetrics().widthPixels;
            int targetW = Math.min(screenWidthPx - Math.round(UiHelper.dpToPx(activity, 28f)),
                    Math.round(UiHelper.dpToPx(activity, 400f)));
            window.setLayout(Math.max(280, targetW), ViewGroup.LayoutParams.WRAP_CONTENT);
        }
    }

    private static void clearVirtualIp(
            @NonNull EasyTierController controller,
            @NonNull ComputerDetails computer,
            @Nullable Runnable onUpdated
    ) {
        computer.easyTierAddress = null;
        if (computer.uuid != null) {
            controller.bindComputerVirtualIp(computer.uuid, null, 0, 0, false);
        }
        if (onUpdated != null) {
            onUpdated.run();
        }
    }
}
