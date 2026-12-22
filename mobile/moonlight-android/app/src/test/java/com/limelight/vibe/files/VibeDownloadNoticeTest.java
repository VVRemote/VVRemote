package com.limelight.vibe.files;

import android.app.Application;
import android.app.NotificationManager;
import android.content.Context;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowToast;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class VibeDownloadNoticeTest {
    @Test public void completionLinksToDownloadsAndFallsBackWhenDisabled() {
        Application app = RuntimeEnvironment.getApplication();
        NotificationManager manager = (NotificationManager) app.getSystemService(Context.NOTIFICATION_SERVICE);
        VibeFileTransferTask task = new VibeFileTransferTask(112, VibeFileTransferTask.Direction.DOWNLOAD,
                false, "图纸.pdf", "host", "pc1", "", "", "", "图纸.pdf", 0, null, 2000);
        Shadows.shadowOf(manager).setNotificationsEnabled(true);
        VibeDownloadNotice.show(app, task);
        assertEquals(1, manager.getActiveNotifications().length);
        assertNotNull(manager.getActiveNotifications()[0].getNotification().contentIntent);
        manager.cancelAll();
        Shadows.shadowOf(manager).setNotificationsEnabled(false);
        VibeDownloadNotice.show(app, task);
        assertEquals(0, manager.getActiveNotifications().length);
        assertTrue(ShadowToast.getTextOfLatestToast().contains("图纸.pdf"));
    }
}
