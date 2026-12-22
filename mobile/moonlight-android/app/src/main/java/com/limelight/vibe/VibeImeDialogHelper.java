package com.limelight.vibe;

import android.app.Activity;
import android.app.AlertDialog;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.text.InputType;
import android.util.DisplayMetrics;
import android.view.KeyEvent;
import android.view.LayoutInflater;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.widget.Button;
import android.widget.EditText;
import android.widget.ImageButton;

import androidx.annotation.NonNull;

import com.limelight.R;

import java.util.function.Consumer;

/**
 * UI dialog builder for VSP/1 UTF-8 IME text commit extracted from {@link VibeSessionCoordinator},
 * styled with the Stitch remote text-commit card ({@code dialog_vsp_send_text.xml}) and clamped width
 * for landscape phones and tablets.
 */
final class VibeImeDialogHelper {

    private VibeImeDialogHelper() {
    }

    static void showCommitDialog(
            @NonNull Activity activity,
            @NonNull Consumer<String> textCommitHandler
    ) {
        if (activity.isFinishing()) {
            return;
        }
        View content = LayoutInflater.from(activity)
                .inflate(R.layout.dialog_vsp_send_text, null, false);
        final EditText input = content.findViewById(R.id.vspSendTextInput);
        ImageButton closeBtn = content.findViewById(R.id.vspSendTextCloseBtn);
        Button cancelBtn = content.findViewById(R.id.vspSendTextCancelBtn);
        Button confirmBtn = content.findViewById(R.id.vspSendTextConfirmBtn);

        input.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        input.setSingleLine(false);
        input.setHorizontallyScrolling(false);
        input.setMinLines(3);
        input.setMaxLines(5);
        input.setImeOptions(EditorInfo.IME_ACTION_SEND | EditorInfo.IME_FLAG_NO_EXTRACT_UI);

        final AlertDialog dialog = new AlertDialog.Builder(activity, R.style.VibeAlertDialogTheme)
                .setView(content)
                .create();

        Runnable commitAndDismiss = () -> {
            String text = input.getText() != null ? input.getText().toString() : "";
            dialog.dismiss();
            textCommitHandler.accept(text);
        };

        closeBtn.setOnClickListener(v -> dialog.dismiss());
        cancelBtn.setOnClickListener(v -> dialog.dismiss());
        confirmBtn.setOnClickListener(v -> commitAndDismiss.run());
        input.setOnEditorActionListener((v, actionId, event) -> {
            if (actionId == EditorInfo.IME_ACTION_SEND || actionId == EditorInfo.IME_ACTION_DONE) {
                commitAndDismiss.run();
                return true;
            }
            return false;
        });
        input.setOnKeyListener((v, keyCode, event) -> {
            if (keyCode == KeyEvent.KEYCODE_ENTER
                    && event != null
                    && event.getAction() == KeyEvent.ACTION_DOWN
                    && (event.isCtrlPressed() || event.isMetaPressed())) {
                commitAndDismiss.run();
                return true;
            }
            return false;
        });

        Window window = dialog.getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
        }
        dialog.show();
        if (window != null) {
            DisplayMetrics dm = activity.getResources().getDisplayMetrics();
            int maxWidthPx = Math.round(360f * dm.density);
            int marginPx = Math.round(32f * dm.density);
            int targetWidth = Math.min(maxWidthPx, Math.max(260, dm.widthPixels - marginPx));
            window.setLayout(targetWidth, ViewGroup.LayoutParams.WRAP_CONTENT);
        }
        input.requestFocus();
    }
}
