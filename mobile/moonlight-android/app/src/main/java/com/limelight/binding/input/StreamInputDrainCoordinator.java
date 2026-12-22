package com.limelight.binding.input;

import static com.limelight.binding.input.KeyboardTranslator.getModifier;

import android.os.Handler;
import android.util.SparseIntArray;
import android.view.MotionEvent;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.binding.input.touch.TouchContext;
import com.limelight.binding.input.virtual_controller.VirtualController;
import com.limelight.nvstream.NvConnection;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.nvstream.input.MouseButtonPacket;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.WindowsVkConstants;
import com.limelight.vibe.VibeSessionCoordinator;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;

/**
 * Orthogonal multi-domain input drain &amp; exact 9-bit ({@code 0..511}) VK/touch/pen/mouse state
 * tracker for streaming sessions. Ensures zero stuck keys (releasing non-modifiers before modifiers
 * in reverse press order with exact {@link MoonBridge#SS_KBE_FLAG_EXTENDED} isolation between
 * concurrent Main {@code Enter 0x0D} and Numpad {@code Enter 0x010D}, PS/2 {@code 0xE1}
 * {@code 0x0213} {@code VK_PAUSE} promotion, and {@code VK_RSHIFT 0xA1} non-extended invariant),
 * zero stuck mouse buttons, {@code CANCEL_ALL}, and neutral controller state across Sidebar open,
 * PiP, rotation, backgrounding, and teardown.
 */
public final class StreamInputDrainCoordinator {

    public static final int NO_RECORDED_VK = 0;

    public static int packVkAndFlags(short wireVk, byte flags) {
        if (wireVk == 0) {
            return NO_RECORDED_VK;
        }
        return ((flags & 0xFF) << 16) | (wireVk & 0xFFFF);
    }

    public static short unpackWireVk(int packedVkAndFlags) {
        return (short) (packedVkAndFlags & 0xFFFF);
    }

    public static byte unpackFlags(int packedVkAndFlags) {
        return (byte) ((packedVkAndFlags >>> 16) & 0xFF);
    }

    public static short normalizeWireVk(short rawOrWireKey) {
        int vkLow = rawOrWireKey & 0xFF;
        if (vkLow == 0 && WindowsVkConstants.hasValidPauseE1HighBits(rawOrWireKey)) {
            vkLow = WindowsVkConstants.VK_PAUSE;
        }
        return vkLow == 0 ? 0 : KeyboardTranslator.toWireKeyCode(vkLow);
    }

    public static byte defaultFlagsForVk(short rawOrWireKey) {
        int vkLow = rawOrWireKey & 0xFF;
        if (WindowsVkConstants.hasValidPauseE1HighBits(rawOrWireKey)
                || WindowsVkConstants.neverCarriesExtendedE0(vkLow)
                || vkLow == 0) {
            return 0;
        }
        boolean extended = WindowsVkConstants.hasValidExtendedE0HighBits(rawOrWireKey)
                || WindowsVkConstants.isDefaultExtendedVk(vkLow);
        return extended ? MoonBridge.SS_KBE_FLAG_EXTENDED : 0;
    }

    /**
     * Sanitizes effective {@link MoonBridge#SS_KBE_FLAG_EXTENDED} wire flags for a raw or wire
     * 16-bit key code against {@link WindowsVkConstants#KEY_EDGE_CLEAN_HIGH_MASK} ({@code 0x8300}),
     * stripping {@code 0xE0} on {@code VK_PAUSE} ({@code 0x13} / {@code 0x0200} / {@code 0xE100})
     * and {@code VK_RSHIFT} ({@code 0xA1}) while promoting valid {@code 0x0100}/{@code 0xE000}
     * extended keys in 1:1 parity with {@code Vibepollo/src/vsp_host_input_mapping.h}.
     */
    public static byte sanitizeEffectiveFlags(short rawOrWireKey, short normalizedWireVk, byte flags) {
        int vkLow = normalizedWireVk & 0xFF;
        if (WindowsVkConstants.hasValidPauseE1HighBits(rawOrWireKey)
                || WindowsVkConstants.neverCarriesExtendedE0(vkLow)
                || vkLow == 0) {
            return (byte) (flags & ~MoonBridge.SS_KBE_FLAG_EXTENDED);
        }
        boolean ext = ((flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0)
                || WindowsVkConstants.hasValidExtendedE0HighBits(rawOrWireKey);
        return ext ? (byte) (flags | MoonBridge.SS_KBE_FLAG_EXTENDED) : flags;
    }

    public static int toKeySlot512(short wireVk, byte flags) {
        int vkLow = wireVk & 0xFF;
        if (vkLow == 0) {
            return 0;
        }
        boolean ext = !WindowsVkConstants.neverCarriesExtendedE0(vkLow)
                && (flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0;
        return (ext ? 0x0100 : 0) | vkLow;
    }

    public interface KeyboardEdgeSender {
        void sendKeyboardInput(short wireVk, byte keyDirection, byte modifier, byte flags);
    }

    private static final class PendingComboRelease implements Runnable {
        private final KeyboardEdgeSender sender;
        private final short[] keySnapshot;
        private final byte[] flagSnapshot;
        private final byte initialModifier;
        private final List<PendingComboRelease> ownerList;
        private boolean released = false;

        PendingComboRelease(
                @NonNull KeyboardEdgeSender sender,
                @NonNull short[] keySnapshot,
                @NonNull byte[] flagSnapshot,
                byte initialModifier,
                @NonNull List<PendingComboRelease> ownerList
        ) {
            this.sender = sender;
            this.keySnapshot = keySnapshot;
            this.flagSnapshot = flagSnapshot;
            this.initialModifier = initialModifier;
            this.ownerList = ownerList;
        }

        @Override
        public void run() {
            flushRelease(true);
        }

        void flushRelease(boolean sendPackets) {
            if (released) {
                return;
            }
            released = true;
            ownerList.remove(this);
            if (!sendPackets) {
                return;
            }
            byte mod = initialModifier;
            for (int pos = keySnapshot.length - 1; pos >= 0; pos--) {
                short key = keySnapshot[pos];
                if (key != 0 && getModifier(key) == 0) {
                    sender.sendKeyboardInput(key, KeyboardPacket.KEY_UP, mod, flagSnapshot[pos]);
                }
            }
            for (int pos = keySnapshot.length - 1; pos >= 0; pos--) {
                short key = keySnapshot[pos];
                byte keyMod = getModifier(key);
                if (key != 0 && keyMod != 0) {
                    mod &= (byte) ~keyMod;
                    sender.sendKeyboardInput(key, KeyboardPacket.KEY_UP, mod, flagSnapshot[pos]);
                }
            }
        }
    }

    private final SparseIntArray pressedAndroidKeys = new SparseIntArray(32);
    private final SparseIntArray activeVkByAndroidKey = new SparseIntArray(32);
    private final LinkedHashMap<Integer, Integer> activeDirectVkPackedBySlot512 = new LinkedHashMap<>(16);
    private final SparseIntArray activeTouchPointerIds = new SparseIntArray(10);
    private final List<PendingComboRelease> pendingCombos = new ArrayList<>(4);
    private int activeVirtualMouseMask = 0;
    private boolean activeStylusPen = false;
    @Nullable
    private volatile VibeSessionCoordinator attachedVspCoordinator = null;

    public void attachVspSessionCoordinator(@Nullable VibeSessionCoordinator coordinator) {
        this.attachedVspCoordinator = coordinator;
    }

    public void recordAndroidKeyDown(int androidKeyCode) {
        if (androidKeyCode >= 0 && pressedAndroidKeys.get(androidKeyCode, 0) == 0) {
            pressedAndroidKeys.put(androidKeyCode, 1);
        }
    }

    public void recordSentVkDown(int androidKeyCode, short sentVk, byte flags) {
        short wireVk = normalizeWireVk(sentVk);
        byte effectiveFlags = sanitizeEffectiveFlags(sentVk, wireVk, flags);
        if (androidKeyCode >= 0 && wireVk != 0) {
            pressedAndroidKeys.put(androidKeyCode, 2);
            activeVkByAndroidKey.put(androidKeyCode, packVkAndFlags(wireVk, effectiveFlags));
        }
    }

    public void recordDirectVkDown(short sentVk, byte flags) {
        short wireVk = normalizeWireVk(sentVk);
        byte effectiveFlags = sanitizeEffectiveFlags(sentVk, wireVk, flags);
        int slot512 = toKeySlot512(wireVk, effectiveFlags);
        if (wireVk != 0 && slot512 != 0) {
            activeDirectVkPackedBySlot512.remove(slot512);
            activeDirectVkPackedBySlot512.put(slot512, packVkAndFlags(wireVk, effectiveFlags));
        }
    }

    public void recordDirectVkUp(short sentVk, byte flags) {
        short wireVk = normalizeWireVk(sentVk);
        byte effectiveFlags = sanitizeEffectiveFlags(sentVk, wireVk, flags);
        int slot512 = toKeySlot512(wireVk, effectiveFlags);
        if (slot512 != 0) {
            activeDirectVkPackedBySlot512.remove(slot512);
        }
    }

    public void recordDirectVkUp(short sentVk) {
        recordDirectVkUp(sentVk, defaultFlagsForVk(sentVk));
    }

    public void recordVirtualMouseButton(byte mouseButton, boolean down) {
        if (mouseButton <= 0 || mouseButton > 8) {
            return;
        }
        int bit = 1 << mouseButton;
        if (down) {
            activeVirtualMouseMask |= bit;
        } else {
            activeVirtualMouseMask &= ~bit;
        }
    }

    public void recordNativeTouchEvent(byte eventType, int pointerId) {
        switch (eventType) {
            case MoonBridge.LI_TOUCH_EVENT_DOWN:
            case MoonBridge.LI_TOUCH_EVENT_MOVE:
            case MoonBridge.LI_TOUCH_EVENT_HOVER:
                activeTouchPointerIds.put(pointerId, 1);
                break;
            case MoonBridge.LI_TOUCH_EVENT_UP:
            case MoonBridge.LI_TOUCH_EVENT_CANCEL:
            case MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE:
                activeTouchPointerIds.delete(pointerId);
                break;
            case MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL:
                activeTouchPointerIds.clear();
                break;
            default:
                break;
        }
    }

    public void recordNativePenEvent(byte eventType) {
        switch (eventType) {
            case MoonBridge.LI_TOUCH_EVENT_DOWN:
            case MoonBridge.LI_TOUCH_EVENT_MOVE:
            case MoonBridge.LI_TOUCH_EVENT_HOVER:
            case MoonBridge.LI_TOUCH_EVENT_BUTTON_ONLY:
                activeStylusPen = true;
                break;
            case MoonBridge.LI_TOUCH_EVENT_UP:
            case MoonBridge.LI_TOUCH_EVENT_CANCEL:
            case MoonBridge.LI_TOUCH_EVENT_HOVER_LEAVE:
            case MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL:
                activeStylusPen = false;
                break;
            default:
                break;
        }
    }

    public boolean hasActiveNativeTouchOrPen() {
        return activeTouchPointerIds.size() > 0 || activeStylusPen;
    }

    public boolean wasPressedInStream(int androidKeyCode) {
        return androidKeyCode >= 0 && pressedAndroidKeys.get(androidKeyCode, 0) != 0;
    }

    public int consumeRecordedVkForUp(int androidKeyCode) {
        if (androidKeyCode < 0) {
            return NO_RECORDED_VK;
        }
        pressedAndroidKeys.delete(androidKeyCode);
        int idx = activeVkByAndroidKey.indexOfKey(androidKeyCode);
        if (idx < 0) {
            return NO_RECORDED_VK;
        }
        int packed = activeVkByAndroidKey.valueAt(idx);
        activeVkByAndroidKey.removeAt(idx);
        return packed;
    }

    public void clearAndroidKey(int androidKeyCode) {
        if (androidKeyCode >= 0) {
            pressedAndroidKeys.delete(androidKeyCode);
            activeVkByAndroidKey.delete(androidKeyCode);
        }
    }

    public void sendComboKeys(
            @Nullable NvConnection conn,
            @Nullable Handler handler,
            @Nullable short[] keys,
            long releaseDelayMs
    ) {
        if (conn == null) {
            return;
        }
        sendComboKeys(conn::sendKeyboardInput, handler, keys, releaseDelayMs);
    }

    public void sendComboKeys(
            @Nullable KeyboardEdgeSender sender,
            @Nullable Handler handler,
            @Nullable short[] keys,
            long releaseDelayMs
    ) {
        if (sender == null || handler == null || keys == null || keys.length == 0) {
            return;
        }
        short[] snapshot = new short[keys.length];
        byte[] flags = new byte[keys.length];
        byte mod = 0;
        for (int i = 0; i < keys.length; i++) {
            short rawKey = keys[i];
            short wireVk = normalizeWireVk(rawKey);
            if (wireVk == 0) {
                continue;
            }
            byte keyFlags = defaultFlagsForVk(rawKey);
            snapshot[i] = wireVk;
            flags[i] = keyFlags;
            sender.sendKeyboardInput(wireVk, KeyboardPacket.KEY_DOWN, mod, keyFlags);
            mod |= getModifier(wireVk);
        }
        PendingComboRelease pending = new PendingComboRelease(sender, snapshot, flags, mod, pendingCombos);
        pendingCombos.add(pending);
        handler.postDelayed(pending, releaseDelayMs);
    }

    private static void releaseKeyboardEdge(
            @Nullable VibeSessionCoordinator vsp,
            @Nullable NvConnection conn,
            short wireVk,
            byte heldModMask,
            byte flags
    ) {
        int vkCode = wireVk & 0xFF;
        boolean extendedE0 = !WindowsVkConstants.neverCarriesExtendedE0(vkCode)
                && ((flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0
                        || WindowsVkConstants.hasValidExtendedE0HighBits(wireVk));
        if (vkCode != 0 && vsp != null && vsp.getActiveClientHandle() > 0L
                && vsp.dispatchPointerKeyAndWheel(
                        0, 0, 0, 0, vsp.getLastButtonFlags(), false, vkCode, extendedE0)) {
            return;
        }
        if (conn != null) {
            conn.sendKeyboardInput(wireVk, KeyboardPacket.KEY_UP, heldModMask, flags);
        }
    }

    public int drainAllActiveInputs(
            @Nullable NvConnection conn,
            @Nullable Handler comboTimerHandler,
            @Nullable TouchContext[] touchContextMap,
            @Nullable TouchContext[] trackpadContextMap,
            int lastMouseButtonState,
            boolean syntheticTrackpadDragging,
            boolean nativeMultiTouchActive,
            @Nullable VirtualController virtualController,
            @Nullable ControllerHandler controllerHandler,
            boolean sendReleasePackets
    ) {
        final VibeSessionCoordinator vibeSessionCoordinator = this.attachedVspCoordinator;
        if (touchContextMap != null) {
            for (TouchContext ctx : touchContextMap) {
                if (ctx != null) {
                    ctx.cancelActiveGestureAndTimers();
                }
            }
        }
        if (trackpadContextMap != null) {
            for (TouchContext ctx : trackpadContextMap) {
                if (ctx != null) {
                    ctx.cancelActiveGestureAndTimers();
                }
            }
        }

        boolean hadTrackedTouch = activeTouchPointerIds.size() > 0;
        boolean hadTrackedPen = activeStylusPen;
        activeTouchPointerIds.clear();
        activeStylusPen = false;

        boolean vspActive = vibeSessionCoordinator != null
                && vibeSessionCoordinator.getActiveClientHandle() > 0L;
        boolean vspTouchCancelled = false;
        if (sendReleasePackets && vspActive) {
            vspTouchCancelled = vibeSessionCoordinator.sendTouchCancelAllSync();
        }
        if (sendReleasePackets && conn != null && !vspTouchCancelled) {
            if (nativeMultiTouchActive || hadTrackedTouch) {
                conn.sendTouchEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL, 0,
                        0f, 0f, 0f, 0f, 0f, MoonBridge.LI_ROT_UNKNOWN);
            }
            if (hadTrackedPen) {
                conn.sendPenEvent(MoonBridge.LI_TOUCH_EVENT_CANCEL_ALL,
                        MoonBridge.LI_TOOL_TYPE_PEN, (byte) 0,
                        0f, 0f, 0f, 0f, 0f,
                        MoonBridge.LI_ROT_UNKNOWN, MoonBridge.LI_TILT_UNKNOWN);
            }
        }

        int virtMouse = activeVirtualMouseMask;
        activeVirtualMouseMask = 0;
        if (vibeSessionCoordinator != null && vibeSessionCoordinator.getLastButtonFlags() != 0) {
            if (sendReleasePackets && vspActive) {
                vibeSessionCoordinator.dispatchPointerKeyAndWheel(0, 0, 0, 0, 0, false, 0, false);
            } else {
                vibeSessionCoordinator.clearButtonFlagsQuietly();
            }
        }
        if (sendReleasePackets && conn != null) {
            if (syntheticTrackpadDragging
                    || (lastMouseButtonState & MotionEvent.BUTTON_PRIMARY) != 0
                    || (virtMouse & (1 << MouseButtonPacket.BUTTON_LEFT)) != 0) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_LEFT);
            }
            if ((lastMouseButtonState & (MotionEvent.BUTTON_SECONDARY | MotionEvent.BUTTON_STYLUS_PRIMARY)) != 0
                    || (virtMouse & (1 << MouseButtonPacket.BUTTON_RIGHT)) != 0) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_RIGHT);
            }
            if ((lastMouseButtonState & (MotionEvent.BUTTON_TERTIARY | MotionEvent.BUTTON_STYLUS_SECONDARY)) != 0
                    || (virtMouse & (1 << MouseButtonPacket.BUTTON_MIDDLE)) != 0) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_MIDDLE);
            }
            if ((lastMouseButtonState & MotionEvent.BUTTON_BACK) != 0
                    || (virtMouse & (1 << MouseButtonPacket.BUTTON_X1)) != 0) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_X1);
            }
            if ((lastMouseButtonState & MotionEvent.BUTTON_FORWARD) != 0
                    || (virtMouse & (1 << MouseButtonPacket.BUTTON_X2)) != 0) {
                conn.sendMouseButtonUp(MouseButtonPacket.BUTTON_X2);
            }
        }

        if (!pendingCombos.isEmpty()) {
            List<PendingComboRelease> copy = new ArrayList<>(pendingCombos);
            for (PendingComboRelease combo : copy) {
                if (comboTimerHandler != null) {
                    comboTimerHandler.removeCallbacks(combo);
                }
                combo.flushRelease(sendReleasePackets && (conn != null || vspActive));
            }
            pendingCombos.clear();
        }
        if (sendReleasePackets && (conn != null || vspActive)
                && (activeVkByAndroidKey.size() > 0 || !activeDirectVkPackedBySlot512.isEmpty())) {
            int totalActive = activeVkByAndroidKey.size() + activeDirectVkPackedBySlot512.size();
            int[] combinedPacked = new int[totalActive];
            int count = 0;
            byte heldModMask = 0;
            for (int i = 0; i < activeVkByAndroidKey.size(); i++) {
                int packed = activeVkByAndroidKey.valueAt(i);
                short vk = unpackWireVk(packed);
                if (vk != 0) {
                    combinedPacked[count++] = packed;
                    heldModMask |= getModifier(vk);
                }
            }
            for (Integer packedBoxed : activeDirectVkPackedBySlot512.values()) {
                int packed = packedBoxed != null ? packedBoxed : NO_RECORDED_VK;
                short vk = unpackWireVk(packed);
                if (vk != 0) {
                    combinedPacked[count++] = packed;
                    heldModMask |= getModifier(vk);
                }
            }
            for (int i = count - 1; i >= 0; i--) {
                short vk = unpackWireVk(combinedPacked[i]);
                if (getModifier(vk) == 0) {
                    releaseKeyboardEdge(vibeSessionCoordinator, conn, vk, heldModMask, unpackFlags(combinedPacked[i]));
                }
            }
            for (int i = count - 1; i >= 0; i--) {
                short vk = unpackWireVk(combinedPacked[i]);
                byte modBit = getModifier(vk);
                if (modBit != 0) {
                    heldModMask &= (byte) ~modBit;
                    releaseKeyboardEdge(vibeSessionCoordinator, conn, vk, heldModMask, unpackFlags(combinedPacked[i]));
                }
            }
        }
        activeVkByAndroidKey.clear();
        activeDirectVkPackedBySlot512.clear();
        pressedAndroidKeys.clear();

        if (virtualController != null) {
            virtualController.neutralizeAndCancelRetransmits();
        }
        if (controllerHandler != null && sendReleasePackets) {
            controllerHandler.neutralizeActiveControllers();
        }

        return 0;
    }
}
