package com.limelight.easytier;

import android.content.Context;
import android.text.method.PasswordTransformationMethod;
import android.util.AttributeSet;
import android.widget.ImageButton;

import androidx.appcompat.widget.AppCompatEditText;

import com.limelight.R;

/** Keep the IME in password mode even when the user briefly reveals the text. */
public final class MeshSecretInput extends AppCompatEditText {
    private ImageButton toggle;

    public MeshSecretInput(Context context, AttributeSet attrs) {
        super(context, attrs);
    }

    void bind(ImageButton button) {
        toggle = button;
        toggle.setOnClickListener(v -> reveal(getTransformationMethod() != null));
    }

    private void reveal(boolean visible) {
        int start = getSelectionStart();
        int end = getSelectionEnd();
        setTransformationMethod(visible ? null : PasswordTransformationMethod.getInstance());
        if (start >= 0 && end >= 0) setSelection(start, end);
        toggle.setImageResource(visible ? R.drawable.vv_secret_eye_off : R.drawable.vv_secret_eye);
        toggle.setContentDescription(getContext().getString(
                visible ? R.string.mesh_secret_hide : R.string.mesh_secret_show));
    }

    @Override protected void onDetachedFromWindow() {
        if (toggle != null && getTransformationMethod() == null) reveal(false);
        super.onDetachedFromWindow();
    }
}
