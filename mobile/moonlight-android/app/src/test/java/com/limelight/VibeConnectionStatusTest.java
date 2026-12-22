package com.limelight;

import static org.junit.Assert.*;

import android.app.Activity;
import android.app.Dialog;
import android.view.View;
import android.widget.TextView;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.VibeConnectionStatus;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VibeConnectionStatusTest {
    @Test public void dialogChangesPhaseWithoutStackingAndUnlocksOnCancel() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        activity.setTheme(R.style.StreamTheme);
        VibeProgressDialog progress = VibeProgressDialog.show(activity, "Connecting", "Session", true);
        Dialog visible = ShadowDialog.getLatestDialog();
        assertNotNull(visible);
        assertTrue(visible.isShowing());
        assertNotNull(visible.findViewById(R.id.vibeConnectionIndicator));
        progress.setMessage("Waiting for first frame");
        ShadowLooper.idleMainLooper();
        assertSame(visible, ShadowDialog.getLatestDialog());
        TextView detail = visible.findViewById(R.id.vibeConnectionMessage);
        assertEquals("Waiting for first frame", detail.getText().toString());
        visible.findViewById(R.id.vibeConnectionCancel).performClick();
        ShadowLooper.idleMainLooper();
        assertTrue(activity.isFinishing());
        assertFalse(visible.isShowing());
        progress.dismiss();
    }

    @Test @Config(qualifiers = "zh-rCN-w320dp-h640dp-night")
    public void compactOverlayUsesTheSameLayoutAndDoesNotConsumeTouch() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        View view = VibeConnectionStatus.create(activity, activity.getText(R.string.vibe_status_resuming),
                activity.getText(R.string.vsp_stream_resuming_toast), true);
        assertFalse(view.isClickable());
        assertFalse(view.isFocusable());
        assertNotNull(view.findViewById(R.id.vibeConnectionIndicator));
        VibeConnectionStatus.update(view, activity.getText(R.string.vsp_link_stalled_reconnecting_toast));
        int available = Math.round(288 * activity.getResources().getDisplayMetrics().density);
        view.measure(View.MeasureSpec.makeMeasureSpec(available, View.MeasureSpec.AT_MOST),
                View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED));
        assertTrue(view.getMeasuredWidth() <= available);
        assertTrue(view.findViewById(R.id.vibeConnectionMessage).getMeasuredWidth() > 0);
        VibeProgressDialog spinner = VibeProgressDialog.show(activity, "Loading", "Please wait", false);
        Dialog dialog = ShadowDialog.getLatestDialog();
        assertTrue(dialog.isShowing());
        assertFalse(dialog.findViewById(R.id.vibeConnectionCancel).isShown());
        spinner.dismiss();
        assertFalse(dialog.isShowing());
        assertFalse(activity.isFinishing());
    }

    @Test public void aLateCallbackCannotHideANewerConnectionWindow() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        VibeProgressDialog first = VibeProgressDialog.show(activity, "Opening", "One", true);
        Dialog oldWindow = ShadowDialog.getLatestDialog();
        VibeProgressDialog.show(activity, "Connecting", "Two", true);
        Dialog current = ShadowDialog.getLatestDialog();
        first.setMessage("Old callback");
        first.dismiss();
        ShadowLooper.idleMainLooper();
        assertNotSame(oldWindow, current);
        assertFalse(oldWindow.isShowing());
        assertTrue(current.isShowing());
        assertEquals("Two", ((TextView) current.findViewById(R.id.vibeConnectionMessage)).getText().toString());
        VibeProgressDialog.dismissFor(activity);
        assertFalse(current.isShowing());
        assertFalse(activity.isFinishing());
    }
}
