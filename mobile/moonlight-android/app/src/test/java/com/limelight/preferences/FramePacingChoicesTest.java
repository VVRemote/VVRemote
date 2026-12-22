package com.limelight.preferences;

import android.content.Context;
import androidx.preference.PreferenceManager;
import com.limelight.R;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class FramePacingChoicesTest {
    @Test public void choicesStayAlignedAndUnknownValuesUseTheRealDefault() {
        Context context = RuntimeEnvironment.getApplication();
        String[] choices = context.getResources().getStringArray(R.array.video_frame_pacing_values);
        assertArrayEquals(new String[]{"latency","balanced","cap-fps","smoothness"}, choices);
        assertEquals(choices.length, context.getResources().getStringArray(R.array.video_frame_pacing_names).length);
        var prefs = PreferenceManager.getDefaultSharedPreferences(context);
        for (String choice:choices) {
            prefs.edit().putString(StreamPrefContract.KEY_FRAME_PACING,choice).commit();
            assertEquals(choice,PreferenceConfiguration.getSelectedFramePacingName(context));
        }
        prefs.edit().putString(StreamPrefContract.KEY_FRAME_PACING,"unknown").commit();
        assertEquals("latency",PreferenceConfiguration.getSelectedFramePacingName(context));
    }
}
