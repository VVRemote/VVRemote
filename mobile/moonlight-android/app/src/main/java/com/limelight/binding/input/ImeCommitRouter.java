package com.limelight.binding.input;

import android.os.SystemClock;
import android.view.KeyEvent;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.WindowsVkConstants;

import java.nio.charset.StandardCharsets;
import java.util.function.LongSupplier;

/**
 * Unified IME text commit, cursor-break self-calibrating mirror, and code-point-aware deletion router.
 *
 * <ul>
 *   <li>Routes {@code commitText} and {@code KeyEvent.ACTION_MULTIPLE} through VSP/1
 *       {@code vsp.ime.v1} native UTF-8 when active, falling back to direct byte-array
 *       {@link MoonBridge#sendUtf8Bytes(byte[], int, int)} (never JNI {@code GetStringUTFChars}
 *       Modified UTF-8 / CESU-8).</li>
 *   <li>Sanitizes lone unpaired UTF-16 surrogates, uniformly strips {@code \0} null bytes, and
 *       preserves valid Astral Plane surrogate pairs (Emoji, CJK Extensions B–I) as strict 4-byte
 *       RFC 3629 UTF-8.</li>
 *   <li>Maintains a bounded code-point-aligned {@code tailMirror} that automatically self-calibrates
 *       via {@link #invalidateMirrorOnCursorBreak()} upon mouse clicks, touch {@code ACTION_DOWN},
 *       navigation/editing/shortcut keys, or idle gaps exceeding {@link #CURSOR_IDLE_TIMEOUT_MS}
 *       ({@code 15s}).</li>
 * </ul>
 */
public final class ImeCommitRouter {

    public static final long CURSOR_IDLE_TIMEOUT_MS = 15_000L;

    public interface VspImeSender {
        boolean trySendVspUtf8(@NonNull String utf8Text);
    }

    public interface FallbackUtf8BytesSender {
        void sendUtf8Bytes(@NonNull byte[] utf8, int offset, int length);
    }

    public interface VirtualKeyTapSender {
        void sendKeyTap(short wireKeyMap, byte flags);
    }

    private static final int MAX_MIRROR_CODE_POINTS = 128;
    private static final short WIRE_VK_BACK = KeyboardTranslator.toWireKeyCode(WindowsVkConstants.VK_BACK);
    private static final short WIRE_VK_DELETE = KeyboardTranslator.toWireKeyCode(WindowsVkConstants.VK_DELETE);

    private static final LongSupplier DEFAULT_MONOTONIC_CLOCK_MS = () -> {
        long up = SystemClock.uptimeMillis();
        return up > 0L ? up : (System.nanoTime() / 1_000_000L);
    };

    @Nullable
    private final VspImeSender vspImeSender;
    @NonNull
    private final FallbackUtf8BytesSender fallbackBytesSender;
    @NonNull
    private final VirtualKeyTapSender keyTapSender;
    @NonNull
    private final LongSupplier clockMs;

    private final StringBuilder tailMirror = new StringBuilder(256);
    private long lastMirrorActivityMs = 0L;

    public ImeCommitRouter(
            @Nullable VspImeSender vspImeSender,
            @NonNull FallbackUtf8BytesSender fallbackBytesSender,
            @NonNull VirtualKeyTapSender keyTapSender
    ) {
        this(vspImeSender, fallbackBytesSender, keyTapSender, DEFAULT_MONOTONIC_CLOCK_MS);
    }

    public ImeCommitRouter(
            @Nullable VspImeSender vspImeSender,
            @NonNull FallbackUtf8BytesSender fallbackBytesSender,
            @NonNull VirtualKeyTapSender keyTapSender,
            @NonNull LongSupplier clockMs
    ) {
        this.vspImeSender = vspImeSender;
        this.fallbackBytesSender = fallbackBytesSender;
        this.keyTapSender = keyTapSender;
        this.clockMs = clockMs;
    }

    /**
     * Single Source of Truth helper returning {@code true} whenever {@code text} contains any
     * non-ASCII ({@code >= U+0080}) or UTF-16 surrogate character (CJK, Emoji, accented text) that
     * cannot be synthesized as single-byte ASCII keystrokes by {@code BaseInputConnection} when
     * {@code commitTextEnabled == false}.
     */
    public static boolean containsNonAsciiOrSurrogate(@Nullable CharSequence text) {
        if (text == null) {
            return false;
        }
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (c >= 0x80 || Character.isSurrogate(c)) {
                return true;
            }
        }
        return false;
    }

    /**
     * Normalizes {@code text} by stripping embedded {@code \0} null characters and replacing any
     * lone unpaired UTF-16 surrogate half with {@code U+FFFD} while preserving valid surrogate
     * pairs intact.
     */
    @NonNull
    public static String sanitizeSurrogates(@NonNull CharSequence text) {
        int len = text.length();
        StringBuilder clean = null;
        int i = 0;
        while (i < len) {
            char c = text.charAt(i);
            if (c == '\0') {
                if (clean == null) {
                    clean = new StringBuilder(len);
                    clean.append(text, 0, i);
                }
                i++;
            } else if (Character.isHighSurrogate(c)) {
                if (i + 1 < len && Character.isLowSurrogate(text.charAt(i + 1))) {
                    if (clean != null) {
                        clean.append(c).append(text.charAt(i + 1));
                    }
                    i += 2;
                    continue;
                }
                if (clean == null) {
                    clean = new StringBuilder(len);
                    clean.append(text, 0, i);
                }
                clean.append('\uFFFD');
                i++;
            } else if (Character.isLowSurrogate(c)) {
                if (clean == null) {
                    clean = new StringBuilder(len);
                    clean.append(text, 0, i);
                }
                clean.append('\uFFFD');
                i++;
            } else {
                if (clean != null) {
                    clean.append(c);
                }
                i++;
            }
        }
        return clean != null ? clean.toString() : text.toString();
    }

    @NonNull
    public static byte[] encodeCleanUtf8(@NonNull CharSequence text) {
        if (text.length() == 0) {
            return new byte[0];
        }
        String clean = sanitizeSurrogates(text);
        if (clean.isEmpty()) {
            return new byte[0];
        }
        return clean.getBytes(StandardCharsets.UTF_8);
    }

    public static boolean isCursorBreakingKeyEvent(@Nullable KeyEvent event) {
        if (event == null) {
            return false;
        }
        if (event.isCtrlPressed() || event.isAltPressed() || event.isMetaPressed()) {
            return true;
        }
        return isCursorBreakingAndroidKeyCode(event.getKeyCode());
    }

    public static boolean isCursorBreakingAndroidKeyCode(int androidKeyCode) {
        switch (androidKeyCode) {
            case KeyEvent.KEYCODE_DPAD_UP:
            case KeyEvent.KEYCODE_DPAD_DOWN:
            case KeyEvent.KEYCODE_DPAD_LEFT:
            case KeyEvent.KEYCODE_DPAD_RIGHT:
            case KeyEvent.KEYCODE_DPAD_CENTER:
            case KeyEvent.KEYCODE_MOVE_HOME:
            case KeyEvent.KEYCODE_MOVE_END:
            case KeyEvent.KEYCODE_PAGE_UP:
            case KeyEvent.KEYCODE_PAGE_DOWN:
            case KeyEvent.KEYCODE_ENTER:
            case KeyEvent.KEYCODE_NUMPAD_ENTER:
            case KeyEvent.KEYCODE_TAB:
            case KeyEvent.KEYCODE_DEL:
            case KeyEvent.KEYCODE_FORWARD_DEL:
            case KeyEvent.KEYCODE_INSERT:
            case KeyEvent.KEYCODE_ESCAPE:
            case KeyEvent.KEYCODE_CTRL_LEFT:
            case KeyEvent.KEYCODE_CTRL_RIGHT:
            case KeyEvent.KEYCODE_ALT_LEFT:
            case KeyEvent.KEYCODE_ALT_RIGHT:
            case KeyEvent.KEYCODE_META_LEFT:
            case KeyEvent.KEYCODE_META_RIGHT:
                return true;
            default:
                return false;
        }
    }

    public static boolean isCursorBreakingVk(int rawOrWireVk) {
        switch (rawOrWireVk & 0xFF) {
            case WindowsVkConstants.VK_LEFT:
            case WindowsVkConstants.VK_UP:
            case WindowsVkConstants.VK_RIGHT:
            case WindowsVkConstants.VK_DOWN:
            case WindowsVkConstants.VK_HOME:
            case WindowsVkConstants.VK_END:
            case WindowsVkConstants.VK_PRIOR:
            case WindowsVkConstants.VK_NEXT:
            case WindowsVkConstants.VK_RETURN:
            case WindowsVkConstants.VK_TAB:
            case WindowsVkConstants.VK_BACK:
            case WindowsVkConstants.VK_DELETE:
            case WindowsVkConstants.VK_INSERT:
            case WindowsVkConstants.VK_ESCAPE:
            case WindowsVkConstants.VK_CONTROL:
            case WindowsVkConstants.VK_LCONTROL:
            case WindowsVkConstants.VK_RCONTROL:
            case WindowsVkConstants.VK_MENU:
            case WindowsVkConstants.VK_LMENU:
            case WindowsVkConstants.VK_RMENU:
            case WindowsVkConstants.VK_LWIN:
            case WindowsVkConstants.VK_RWIN:
                return true;
            default:
                return false;
        }
    }

    public synchronized boolean commitText(@Nullable CharSequence text) {
        if (text == null || text.length() == 0) {
            return false;
        }
        String sanitized = sanitizeSurrogates(text);
        if (sanitized.isEmpty()) {
            return false;
        }
        long nowMs = clockMs.getAsLong();
        expireMirrorIfIdleLocked(nowMs);
        appendToMirror(sanitized);
        lastMirrorActivityMs = nowMs;

        if (vspImeSender != null && vspImeSender.trySendVspUtf8(sanitized)) {
            return true;
        }
        byte[] utf8 = sanitized.getBytes(StandardCharsets.UTF_8);
        if (utf8.length == 0) {
            return false;
        }
        fallbackBytesSender.sendUtf8Bytes(utf8, 0, utf8.length);
        return true;
    }

    @SuppressWarnings("deprecation")
    public boolean handleActionMultiple(@Nullable KeyEvent event) {
        if (event == null || event.getKeyCode() != KeyEvent.KEYCODE_UNKNOWN) {
            return false;
        }
        String characters = event.getCharacters();
        if (characters == null || characters.isEmpty()) {
            return false;
        }
        return commitText(characters);
    }

    public boolean commitUnicodeCodePoint(int codePoint) {
        if (codePoint <= 0 || !Character.isValidCodePoint(codePoint)) {
            return false;
        }
        return commitText(new String(Character.toChars(codePoint)));
    }

    public synchronized boolean deleteSurroundingText(int beforeUtf16Length, int afterUtf16Length) {
        if (beforeUtf16Length < 0 && afterUtf16Length < 0) {
            return false;
        }
        long nowMs = clockMs.getAsLong();
        expireMirrorIfIdleLocked(nowMs);
        int backspaces = consumeTailUtf16AsCodePoints(Math.max(0, beforeUtf16Length));
        for (int i = 0; i < backspaces; i++) {
            keyTapSender.sendKeyTap(WIRE_VK_BACK, (byte) 0);
        }

        int forwardDeletes = Math.max(0, afterUtf16Length);
        for (int i = 0; i < forwardDeletes; i++) {
            keyTapSender.sendKeyTap(WIRE_VK_DELETE, MoonBridge.SS_KBE_FLAG_EXTENDED);
        }
        if (tailMirror.length() > 0) {
            lastMirrorActivityMs = nowMs;
        }
        return backspaces > 0 || forwardDeletes > 0 || (beforeUtf16Length == 0 && afterUtf16Length == 0);
    }

    public synchronized boolean deleteSurroundingTextInCodePoints(int beforeCodePoints, int afterCodePoints) {
        if (beforeCodePoints < 0 && afterCodePoints < 0) {
            return false;
        }
        long nowMs = clockMs.getAsLong();
        expireMirrorIfIdleLocked(nowMs);
        int backCount = Math.max(0, beforeCodePoints);
        consumeTailCodePoints(backCount);
        for (int i = 0; i < backCount; i++) {
            keyTapSender.sendKeyTap(WIRE_VK_BACK, (byte) 0);
        }

        int delCount = Math.max(0, afterCodePoints);
        for (int i = 0; i < delCount; i++) {
            keyTapSender.sendKeyTap(WIRE_VK_DELETE, MoonBridge.SS_KBE_FLAG_EXTENDED);
        }
        if (tailMirror.length() > 0) {
            lastMirrorActivityMs = nowMs;
        }
        return backCount > 0 || delCount > 0 || (beforeCodePoints == 0 && afterCodePoints == 0);
    }

    public synchronized void invalidateMirrorOnCursorBreak() {
        tailMirror.setLength(0);
        lastMirrorActivityMs = 0L;
    }

    public synchronized void clearMirror() {
        invalidateMirrorOnCursorBreak();
    }

    public synchronized int getMirrorCodePointCount() {
        expireMirrorIfIdleLocked(clockMs.getAsLong());
        return tailMirror.codePointCount(0, tailMirror.length());
    }

    private void expireMirrorIfIdleLocked(long nowMs) {
        if (tailMirror.length() > 0 && lastMirrorActivityMs > 0L
                && (nowMs - lastMirrorActivityMs) > CURSOR_IDLE_TIMEOUT_MS) {
            tailMirror.setLength(0);
            lastMirrorActivityMs = 0L;
        }
    }

    private void appendToMirror(@NonNull String sanitized) {
        tailMirror.append(sanitized);
        int totalCp = tailMirror.codePointCount(0, tailMirror.length());
        if (totalCp > MAX_MIRROR_CODE_POINTS) {
            int dropCp = totalCp - MAX_MIRROR_CODE_POINTS;
            int cutIndex = tailMirror.offsetByCodePoints(0, dropCp);
            tailMirror.delete(0, cutIndex);
        }
    }

    private int consumeTailUtf16AsCodePoints(int utf16Units) {
        if (utf16Units <= 0) {
            return 0;
        }
        int remaining = utf16Units;
        int codePoints = 0;
        while (remaining > 0 && tailMirror.length() > 0) {
            int lastIdx = tailMirror.length() - 1;
            char lastChar = tailMirror.charAt(lastIdx);
            if (remaining >= 2 && lastIdx >= 1
                    && Character.isLowSurrogate(lastChar)
                    && Character.isHighSurrogate(tailMirror.charAt(lastIdx - 1))) {
                tailMirror.setLength(lastIdx - 1);
                remaining -= 2;
                codePoints++;
            } else {
                tailMirror.setLength(lastIdx);
                remaining -= 1;
                codePoints++;
            }
        }
        codePoints += remaining;
        return codePoints;
    }

    private void consumeTailCodePoints(int count) {
        int remaining = count;
        while (remaining > 0 && tailMirror.length() > 0) {
            int lastIdx = tailMirror.length() - 1;
            if (lastIdx >= 1
                    && Character.isLowSurrogate(tailMirror.charAt(lastIdx))
                    && Character.isHighSurrogate(tailMirror.charAt(lastIdx - 1))) {
                tailMirror.setLength(lastIdx - 1);
            } else {
                tailMirror.setLength(lastIdx);
            }
            remaining--;
        }
    }
}
