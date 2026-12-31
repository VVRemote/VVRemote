package com.limelight.vibe;

import android.view.Surface;

import com.limelight.LimeLog;
import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.binding.video.VspDecoderOptions;
import com.limelight.binding.video.VspGpuPresenter;
import com.limelight.binding.video.VspFixedCenter;
import com.limelight.nvstream.jni.MoonBridge;

/** The negotiated codec is fixed for the session. Touch always uses the logical desktop. */
public final class VibeVideoPlan {
    private volatile long packed;
    private volatile long clientHandle;
    private volatile java.util.List<VibeMediaCapCatalog.VideoProfileEntry> offered = java.util.Collections.emptyList();

    synchronized void bindLaunch(long handle, VibeStreamProfile profile,
            java.util.List<VibeMediaCapCatalog.VideoProfileEntry> formats) {
        bind(handle, profile);
        offered = java.util.Collections.unmodifiableList(new java.util.ArrayList<>(formats));
    }

    // Reconfiguration must use the same size/rate tuples sent to the host.
    // A second decoder for this MIME may support higher rates but isn't the one in this session.
    public int rateLimit(int width, int height) {
        return rateLimit(offered, codec(), width, height);
    }

    static int rateLimit(java.util.List<VibeMediaCapCatalog.VideoProfileEntry> profiles,
                         int codec, int width, int height) {
        if (profiles.isEmpty()) return 24000;
        int best = 0;
        for (VibeMediaCapCatalog.VideoProfileEntry p : profiles) {
            if (p.codec == codec && p.maxWidth >= width && p.maxHeight >= height)
                best = Math.max(best, p.maxFpsX100);
        }
        return best;
    }
    private VspGpuPresenter presenter;
    private VibeAnnexBFrameSplitter activeParser;
    private MediaCodecDecoderRenderer activeRenderer;
    private volatile boolean receivedVideo;

    public boolean receivedVideo() { return receivedVideo; }

    synchronized void bind(long handle, VibeStreamProfile profile) {
        setPlan(VibeQuicNativeBridge.nativePerformancePlan(handle), profile);
        if (clientHandle != handle) {
            receivedVideo = false;
            if (activeRenderer != null) activeRenderer.bindVspClient(handle);
        }
        clientHandle = handle;
    }

    void setPlan(long value, VibeStreamProfile profile) {
        int width = (int) (value >>> 16) & 65535, height = (int) (value >>> 32) & 65535;
        if (width == 0 || height == 0) {
            value = (value & ~0x0000ffffffff0000L) | ((long) profile.width << 16) | ((long) profile.height << 32);
        }
        packed = value;
    }

    public long current() { return packed; }
    int codec() { return Math.max(1, (int) (packed >>> 8) & 255); }
    private int coded(int n) { return enabled(VspDecoderOptions.CENTER) ? VspFixedCenter.coded(n) : n; }
    int width() { return coded((int) (packed >>> 16) & 65535); }
    int height() { return coded((int) (packed >>> 32) & 65535); }
    boolean enabled(int mask) { return (packed & mask) != 0; }

    boolean canResize(VibeStreamProfile next) {
        if (next.fpsX100 > rateLimit(next.width, next.height)) return false;
        return !enabled(VspDecoderOptions.CODEC | VspDecoderOptions.CENTER)
                || VspDecoderOptions.supports(codec(), coded(next.width), coded(next.height), next.fpsX100);
    }

    // This host's unaligned AV1 may have extra visible rows (e.g. 2138
    // for a 2136-line desktop). Keep the OES crop for those streams. A
    // direct surface can still receive ordinary rectangles via the overlay.
    static boolean needsComposition(int codec, long options, int w, int h) {
        if ((options & (VspDecoderOptions.MOVES | VspDecoderOptions.CENTER)) != 0) return true;
        return codec == VibeMediaCapCatalog.CODEC_AV1 && (w <= 0 || h <= 0 ||
                (w & 63) != 0 || (h & 15) != 0);
    }

    public synchronized boolean resizeNeedsPresenter() {
        return activeRenderer != null && presenter == null &&
                needsComposition(codec(), packed, width(), height());
    }

    public synchronized int setup(
            MediaCodecDecoderRenderer renderer, VibeStreamProfile profile, Surface output) {
        if (codec() > 3 || width() <= 0 || height() <= 0) return -1;
        if (enabled(VspDecoderOptions.CODEC | VspDecoderOptions.CENTER)
                && !VspDecoderOptions.select(renderer, codec(), width(), height(), profile.fpsX100))
            return -2;
        if (needsComposition(codec(), packed, width(), height())) {
            presenter =
                    VspGpuPresenter.create(renderer, output, width(), height(), profile.width, profile.height);
            if (presenter == null) return -3;
        }
        renderer.bindVspClient(clientHandle);
        activeRenderer = renderer;
        LimeLog.info("VSP desktop codec " + codec() + ", visible video " + width() + "x" + height()
                + ", logical " + profile.width + "x" + profile.height + ", options " + (packed & 255));
        return renderer.setup(
                VspDecoderOptions.format(codec()), width(), height(), Math.round(profile.fpsX100 / 100f));
    }

    public synchronized void resize(MediaCodecDecoderRenderer renderer, VibeStreamProfile profile) {
        if (presenter != null) {
            presenter.resize(width(), height(), profile.width, profile.height);
        }
        renderer.updateStreamFormat(width(), height(), Math.round(profile.fpsX100 / 100f));
    }

    /** Only apply host-acknowledged plans for this session. The logical display stays in place. */
    public synchronized void updateExperiments(long plan) {
        if (plan <= 0 || ((plan ^ packed) & 0x0000ffffffff0000L) != 0) return;
        int next = (int) (plan >>> 8) & 255;
        if (next < 1 || next > 3) return;
        packed = plan;
        if (activeParser != null) activeParser.updateReuse(enabled(VspDecoderOptions.REUSE));
    }

    public synchronized VibeVideoReceiveLoop.FrameSink sink(MediaCodecDecoderRenderer renderer) {
        VibeAnnexBFrameSplitter parser = new VibeAnnexBFrameSplitter(codec(), enabled(VspDecoderOptions.REUSE));
        activeParser = parser;
        final VspGpuPresenter gl = presenter;
        return new VibeVideoReceiveLoop.FrameSink() {
            @Override
            public int onVideoAccessUnit(int track, int id, int flags, int ltr, byte[] data, int length) {
                // This renderer's nativeVideoStage reports only the primary track.
                if (track != 0) return MoonBridge.DR_NEED_IDR;
                if (length > 0) {
                    renderer.progress.received();
                    if (!receivedVideo) receivedVideo = true;
                }
                return parser.submitAccessUnit(renderer, id, flags, data, length);
            }

            @Override
            public void onDesktopSubmitted() { renderer.noteDesktopUpdate(true); }

            @Override
            public void onIdleStatsTick() { renderer.noteIdleStats(); }

            @Override
            public boolean onDesktopUpdate(long handle, int base, int serial, byte[] data, int length) {
                renderer.progress.received();
                renderer.noteDesktopUpdate(false);
                if (gl == null) return false;
                gl.offer(handle, base, serial, data, length);
                return true;
            }
        };
    }

    /** Call after detaching the sink and stopping the old codec. Retains the live QUIC handle. */
    public synchronized void detachPresenter() {
        activeParser = null;
        activeRenderer = null;
        if (presenter != null) presenter.close();
        presenter = null;
    }

    synchronized void close() {
        clientHandle = 0;
        detachPresenter();
    }
}
