package com.limelight.vibe;

import android.os.Process;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.binding.audio.AndroidAudioRenderer;
import com.limelight.nvstream.jni.MoonBridge;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.function.BooleanSupplier;

/**
 * Low-latency VSP/1 downlink Opus audio receiver and native {@code libopus} decoder loop driving
 * {@link AndroidAudioRenderer} during standalone VSP/1 QUIC sessions.
 */
public final class VibeAudioReceiveLoop {

    private static final int SAMPLE_RATE_HZ = 48_000;
    private static final int CHANNELS_STEREO = 2;
    private static final int DEFAULT_SAMPLES_PER_FRAME = 480; // 10 ms @ 48 kHz
    private static final int MAX_OPUS_SAMPLES_PER_CHANNEL = 2_880; // 60 ms ceiling
    private static final int MAX_OPUS_PACKET_BYTES = 4_096;

    private final Object lock = new Object();
    private final ByteBuffer directPcm = ByteBuffer
            .allocateDirect(MAX_OPUS_SAMPLES_PER_CHANNEL * CHANNELS_STEREO * 2)
            .order(ByteOrder.nativeOrder());
    @Nullable private Thread worker;
    @Nullable private volatile AndroidAudioRenderer configuredRenderer;
    private volatile long activeHandle = 0L;
    private volatile boolean running = false;

    public void start(
            long clientHandle,
            @Nullable AndroidAudioRenderer renderer,
            @NonNull BooleanSupplier localPlaybackEnabled
    ) {
        if (clientHandle <= 0L || renderer == null || !VibeQuicNativeBridge.isNativeLoaded()) {
            stop();
            return;
        }
        synchronized (lock) {
            if (running && activeHandle == clientHandle && worker != null && worker.isAlive()) {
                return;
            }
        }
        stop();
        synchronized (lock) {
            this.activeHandle = clientHandle;
            this.running = true;
            Thread t = new Thread(
                    () -> runLoop(clientHandle, renderer, localPlaybackEnabled),
                    "Vsp-AudioRx"
            );
            t.setDaemon(true);
            this.worker = t;
            t.start();
        }
    }

    public void stop() {
        Thread toJoin;
        synchronized (lock) {
            running = false;
            activeHandle = 0L;
            toJoin = worker;
            worker = null;
        }
        if (toJoin != null && toJoin != Thread.currentThread()) {
            toJoin.interrupt();
            try {
                toJoin.join(350L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
    }

    public void resetRendererBinding() {
        stop();
        configuredRenderer = null;
    }

    private void runLoop(
            long handle,
            @NonNull AndroidAudioRenderer renderer,
            @NonNull BooleanSupplier localPlaybackEnabled
    ) {
        try {
            Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO);
        } catch (Throwable ignored) {
        }

        long opusDec = 0L;
        try {
            opusDec = MoonBridge.vspOpusDecoderCreate(SAMPLE_RATE_HZ, CHANNELS_STEREO);
        } catch (UnsatisfiedLinkError e) {
            LimeLog.warning("VibeAudioReceiveLoop: native libopus unavailable: " + e.getMessage());
            return;
        }
        if (opusDec == 0L) {
            return;
        }

        final byte[] opusBuf = new byte[MAX_OPUS_PACKET_BYTES];
        final int[] meta2 = new int[2];
        boolean rendererStarted = (configuredRenderer == renderer);
        if (rendererStarted) {
            renderer.notifyAudioForeground();
        }
        boolean needDecoderReset = false;
        boolean wasSuppressed = false;

        try {
            while (running && activeHandle == handle && !Thread.currentThread().isInterrupted()) {
                boolean suppressedNow = !localPlaybackEnabled.getAsBoolean() || renderer.isMuted();
                if (suppressedNow) {
                    if (!wasSuppressed) {
                        wasSuppressed = true;
                        needDecoderReset = true;
                        if (rendererStarted) {
                            renderer.flushForSilenceTransition();
                        }
                    }
                } else if (wasSuppressed) {
                    wasSuppressed = false;
                    if (rendererStarted) {
                        renderer.notifyAudioForeground();
                    }
                }

                int len = VibeQuicNativeBridge.popAudioFrame(handle, opusBuf, meta2);
                if (len == 0) {
                    int w = VibeQuicNativeBridge.waitAudio(handle, 20);
                    if (w == VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE) {
                        Thread.sleep(10L);
                    } else if (w < 0) {
                        break;
                    }
                    continue;
                }
                if (len < 0) {
                    if (len == VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE) {
                        break;
                    }
                    Thread.sleep(10L);
                    continue;
                }

                if (suppressedNow) {
                    needDecoderReset = true;
                    continue;
                }

                if (needDecoderReset) {
                    MoonBridge.vspOpusDecoderReset(opusDec);
                    needDecoderReset = false;
                }

                int decodedSamples = MoonBridge.vspOpusDecode(
                        opusDec, opusBuf, len, directPcm, MAX_OPUS_SAMPLES_PER_CHANNEL
                );
                if (decodedSamples <= 0) {
                    continue;
                }

                if (!rendererStarted) {
                    int frameSamples = decodedSamples > 0 ? decodedSamples : DEFAULT_SAMPLES_PER_FRAME;
                    if (renderer.setup(
                            MoonBridge.AUDIO_CONFIGURATION_STEREO,
                            SAMPLE_RATE_HZ,
                            frameSamples,
                            directPcm
                    ) != 0) {
                        break;
                    }
                    renderer.start();
                    configuredRenderer = renderer;
                    rendererStarted = true;
                }

                renderer.playDecodedAudio(decodedSamples * CHANNELS_STEREO * 2, 0);
            }
        } catch (InterruptedException ignored) {
            Thread.currentThread().interrupt();
        } catch (Throwable t) {
            LimeLog.warning("VibeAudioReceiveLoop terminated: " + t.getMessage());
        } finally {
            try {
                MoonBridge.vspOpusDecoderDestroy(opusDec);
            } catch (Throwable ignored) {
            }
        }
    }
}
