package com.limelight;

import android.content.Context;
import android.view.KeyEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.binding.input.ImeCommitRouter;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamView;
import com.limelight.utils.WindowsVkConstants;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33}, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class ImeSurrogatePairUtf8WireTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetBridgeCapture() {
        ShadowMoonBridge.resetCapturedEvents();
    }

    /**
     * Asserts that {@code utf8} contains ZERO Modified UTF-8 / CESU-8 surrogate 3-byte sequences
     * ({@code 0xED 0xA0..0xBF 0x80..0xBF}).
     */
    private static void assertZeroCesu8SurrogateBytes(byte[] utf8) {
        for (int i = 0; i + 2 < utf8.length; i++) {
            int b0 = utf8[i] & 0xFF;
            int b1 = utf8[i + 1] & 0xFF;
            int b2 = utf8[i + 2] & 0xFF;
            boolean isCesu8Surrogate = (b0 == 0xED) && (b1 >= 0xA0 && b1 <= 0xBF) && ((b2 & 0xC0) == 0x80);
            assertFalse("Detected forbidden CESU-8 / Modified UTF-8 surrogate sequence at byte " + i,
                    isCesu8Surrogate);
        }
    }

    @Test
    public void testMoonBridgeSendUtf8TextPreservesAstralEmojiAndRareCjkWithoutCesu8Tearing() {
        String payload = "😀🚀👨‍👩‍👧‍👦𠀀𪚥𰻞中文ABC";
        MoonBridge.sendUtf8Text(payload);

        List<byte[]> captured = ShadowMoonBridge.getCapturedUtf8Payloads();
        assertEquals(1, captured.size());

        byte[] wireBytes = captured.get(0);
        assertZeroCesu8SurrogateBytes(wireBytes);
        assertArrayEquals(payload.getBytes(StandardCharsets.UTF_8), wireBytes);
        assertEquals(payload, new String(wireBytes, StandardCharsets.UTF_8));

        // Verify exact 4-byte UTF-8 prefix for U+1F600 ('😀' -> F0 9F 98 80)
        assertEquals((byte) 0xF0, wireBytes[0]);
        assertEquals((byte) 0x9F, wireBytes[1]);
        assertEquals((byte) 0x98, wireBytes[2]);
        assertEquals((byte) 0x80, wireBytes[3]);
    }

    @Test
    public void testLoneUnpairedSurrogatesAreSanitizedToReplacementCharZeroCesu8() {
        String broken = "Hi\uD83D!\uDE00🚀";
        String sanitized = ImeCommitRouter.sanitizeSurrogates(broken);
        assertEquals("Hi\uFFFD!\uFFFD🚀", sanitized);

        byte[] wire = ImeCommitRouter.encodeCleanUtf8(broken);
        assertZeroCesu8SurrogateBytes(wire);
        assertEquals("Hi\uFFFD!\uFFFD🚀", new String(wire, StandardCharsets.UTF_8));

        ShadowMoonBridge.resetCapturedEvents();
        MoonBridge.sendUtf8Text(broken);
        List<byte[]> bridgeCaptured = ShadowMoonBridge.getCapturedUtf8Payloads();
        assertEquals(1, bridgeCaptured.size());
        assertZeroCesu8SurrogateBytes(bridgeCaptured.get(0));
        assertArrayEquals(wire, bridgeCaptured.get(0));
    }

    @Test
    public void testCommitUnicodeCodePointEliminates16BitCharTruncationAndRoutesVspOrFallback() {
        List<String> vspSent = new ArrayList<>();
        ByteArrayOutputStream fallbackSent = new ByteArrayOutputStream();
        List<short[]> tappedKeys = new ArrayList<>();

        // 1. VSP active -> routes through vsp.ime.v1
        ImeCommitRouter vspRouter = new ImeCommitRouter(
                text -> {
                    vspSent.add(text);
                    return true;
                },
                (utf8, off, len) -> fallbackSent.write(utf8, off, len),
                (wireVk, flags) -> tappedKeys.add(new short[]{wireVk, flags})
        );
        // U+1F680 ('🚀') would have truncated to (char) 0x1F680 == 0xF680 under legacy cast!
        assertTrue(vspRouter.commitUnicodeCodePoint(0x1F680));
        assertEquals(Arrays.asList("🚀"), vspSent);
        assertEquals(0, fallbackSent.size());

        // 2. VSP inactive -> falls back to direct UTF-8 byte array sender
        ImeCommitRouter fallbackRouter = new ImeCommitRouter(
                text -> false,
                (utf8, off, len) -> fallbackSent.write(utf8, off, len),
                (wireVk, flags) -> tappedKeys.add(new short[]{wireVk, flags})
        );
        assertTrue(fallbackRouter.commitUnicodeCodePoint(0x30EDE)); // '𰻞' (Biangbiang noodles ideograph)
        @SuppressWarnings("deprecation")
        KeyEvent actionMultiple = new KeyEvent(0L, "😀", 1, 0);
        assertTrue(fallbackRouter.handleActionMultiple(actionMultiple));

        byte[] fbBytes = fallbackSent.toByteArray();
        assertZeroCesu8SurrogateBytes(fbBytes);
        assertEquals("𰻞😀", new String(fbBytes, StandardCharsets.UTF_8));
    }

    @Test
    public void testTailMirrorCodePointAwareDeleteSurroundingTextForEmojiSurrogatePairs() {
        List<Integer> tappedVk = new ArrayList<>();
        List<Byte> tappedFlags = new ArrayList<>();

        ImeCommitRouter router = new ImeCommitRouter(
                null,
                MoonBridge::sendUtf8Bytes,
                (wireVk, flags) -> {
                    tappedVk.add(wireVk & 0xFFFF);
                    tappedFlags.add(flags);
                }
        );

        // Commit "A" (1 UTF-16 unit) + "😀" (2 UTF-16 units = 1 Unicode code point) + "𠀀" (2 UTF-16 units = 1 code point)
        assertTrue(router.commitText("A😀𠀀"));
        assertEquals(3, router.getMirrorCodePointCount());

        // Android IME calls deleteSurroundingText(2, 1) to delete the last Emoji/CJK surrogate pair (2 UTF-16 chars)
        // before the cursor and 1 character after the cursor.
        // MUST emit exactly ONE VK_BACK (not 2!) and ONE VK_DELETE + SS_KBE_FLAG_EXTENDED!
        assertTrue(router.deleteSurroundingText(2, 1));
        assertEquals(2, router.getMirrorCodePointCount());
        assertEquals(2, tappedVk.size());
        assertEquals((int) (KeyboardTranslator.toWireKeyCode(WindowsVkConstants.VK_BACK) & 0xFFFF),
                (int) tappedVk.get(0));
        assertEquals((byte) 0, (byte) tappedFlags.get(0));
        assertEquals((int) (KeyboardTranslator.toWireKeyCode(WindowsVkConstants.VK_DELETE) & 0xFFFF),
                (int) tappedVk.get(1));
        assertEquals(MoonBridge.SS_KBE_FLAG_EXTENDED, (byte) tappedFlags.get(1));

        // Next deleteSurroundingText(2, 0) deletes "😀" -> 1 more VK_BACK
        tappedVk.clear();
        assertTrue(router.deleteSurroundingText(2, 0));
        assertEquals(1, router.getMirrorCodePointCount());
        assertEquals(1, tappedVk.size());
    }

    @Test
    public void testStreamViewInputConnectionAlwaysAvailableForChineseImeWhenCommitTextDisabled() {
        Context ctx = ApplicationProvider.getApplicationContext();
        StreamView view = new StreamView(ctx);
        AtomicReference<String> committed = new AtomicReference<>(null);
        view.setInputCallbacks(new StreamView.InputCallbacks() {
            @Override
            public boolean handleKeyUp(KeyEvent event) {
                return false;
            }

            @Override
            public boolean handleKeyDown(KeyEvent event) {
                return false;
            }

            @Override
            public boolean handleCommitText(CharSequence text) {
                committed.set(text.toString());
                return true;
            }

            @Override
            public boolean handleDeleteSurroundingText(int beforeLength, int afterLength) {
                return true;
            }

            @Override
            public boolean handleDeleteSurroundingTextInCodePoints(int beforeLength, int afterLength) {
                return true;
            }

            @Override
            public boolean isOnExternalDisplay() {
                return false;
            }

            @Override
            public boolean handleFocusChange(boolean hasFocus) {
                return false;
            }
        });
        view.setCommitTextEnabled(false);

        InputConnection ic = view.onCreateInputConnection(new EditorInfo());
        assertNotNull("InputConnection must remain non-null even when enableCommitText=false so Chinese IMEs attach", ic);

        // Pure ASCII stays suppressed when commitTextEnabled=false
        ic.commitText("hello", 1);
        assertNull(committed.get());

        // Non-ASCII Chinese / Emoji commits seamlessly through InputConnection!
        ic.commitText("你好😀", 1);
        assertEquals("你好😀", committed.get());
    }
}
