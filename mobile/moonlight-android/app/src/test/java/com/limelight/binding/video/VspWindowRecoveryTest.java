package com.limelight.binding.video;

import static org.junit.Assert.*;
import android.opengl.EGL14;
import org.junit.Test;

public class VspWindowRecoveryTest {
    @Test public void transientSwapLossAcknowledgesOnlyTheSuccessfulRedraw() {
        var retry = new VspWindowRecovery();
        for (int i = 0; i < 1000; ++i) {
            assertEquals(8, retry.failed(EGL14.EGL_BAD_SURFACE, true, true));
            assertEquals(-1, retry.failed(EGL14.EGL_BAD_SURFACE, true, false));
            assertTrue(retry.takeRetry());
            assertFalse(retry.takeRetry());
            assertTrue(retry.submitted(false));
            assertFalse(retry.submitted(false));
        }
    }

    @Test public void aNewerFrameCanReplaceTheMissedOneWithoutDoubleCounting() {
        var retry = new VspWindowRecovery();
        assertEquals(8, retry.failed(EGL14.EGL_BAD_NATIVE_WINDOW, true, true));
        assertTrue(retry.takeRetry());
        assertTrue(retry.submitted(true));
        assertFalse(retry.submitted(false));
        assertEquals(8, retry.failed(EGL14.EGL_BAD_SURFACE, true, false));
        assertTrue(retry.takeRetry());
        assertFalse(retry.submitted(false));
    }

    @Test public void repeatedFailureHasABoundedBudgetAndLifecycleDetachCancelsRetries() {
        var retry = new VspWindowRecovery();
        int total = 0;
        for (int ms : new int[]{8,16,32,64,128,256}) {
            assertEquals(ms, retry.failed(EGL14.EGL_BAD_SURFACE, true, true));
            total += ms;
            assertTrue(retry.takeRetry());
        }
        assertEquals(504, total);
        assertEquals(-1, retry.failed(EGL14.EGL_BAD_SURFACE, true, true));
        retry.reset();
        assertEquals(-1, retry.failed(EGL14.EGL_BAD_SURFACE, false, true));
        assertEquals(-1, retry.failed(EGL14.EGL_CONTEXT_LOST, true, true));
        assertEquals(-1, retry.failed(EGL14.EGL_BAD_CONTEXT, true, true));
        assertFalse(retry.takeRetry());
        assertEquals(8, retry.failed(EGL14.EGL_BAD_SURFACE, true, true));
        retry.reset();
        assertFalse(retry.takeRetry());
        assertFalse(retry.submitted(false));
    }
}
