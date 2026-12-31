package com.limelight.binding.video;

import android.graphics.SurfaceTexture;
import android.media.MediaFormat;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES11Ext;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Process;
import android.view.Surface;

import com.limelight.LimeLog;
import com.limelight.vibe.VibeQuicNativeBridge;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.FloatBuffer;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static android.opengl.GLES20.*;

/**
 * One OES decoder surface and one EGL window, allocated only for negotiated
 * composition. Never read back the desktop or queue a frame per UI tick.
 */
public final class VspGpuPresenter {
    private static final int OES = GLES11Ext.GL_TEXTURE_EXTERNAL_OES;
    private static final String VERTEX =
            "attribute vec4 p; varying highp vec2 uv; uniform mat4 st; uniform vec4 source;"
            + "void main() { gl_Position=vec4(2.0*p.x-1.0,1.0-2.0*p.y,0.0,1.0);"
            + "vec2 xy=source.xy + p.zw*source.zw; uv=(st*vec4(xy.x,1.0-xy.y,0.0,1.0)).xy; }";
    private static final String EXTERNAL = "#extension GL_OES_EGL_image_external : require\n"
            + "precision mediump float; varying highp vec2 uv; uniform samplerExternalOES video;"
            + "void main(){ gl_FragColor=texture2D(video,uv); }";

    // Interpolating UVs independently over the full screen and a smaller
    // viewport can round a padded AV1 row differently. Offset integer pixel
    // centers first, then use exactly the same texture transform for both.
    private static final String COPY_VERTEX =
            "attribute vec4 p; void main(){gl_Position=vec4(2.0*p.x-1.0,1.0-2.0*p.y,0.0,1.0);}";
    private static final String COPY_FRAGMENT = "#extension GL_OES_EGL_image_external : require\n"
            + "precision highp float; uniform samplerExternalOES video;"
            + "uniform vec4 basis; uniform vec4 offset;"
            + "void main(){vec2 p=gl_FragCoord.xy+offset.zw;"
            + "gl_FragColor=texture2D(video,offset.xy+p.x*basis.xy+p.y*basis.zw);}";
    private final VspDesktopLayers layers = new VspDesktopLayers();
    private int patchProgram, patchTexW, patchTexH;
    private final int[] patchTexture = new int[1], atlas = new int[1];
    private VspPatchBatch tiles;
    private boolean atlasUnavailable;
    private final Runnable drawPatch = this::consumePatch;
    private final MediaCodecDecoderRenderer renderer;
    private final HandlerThread thread =
            new HandlerThread("VSP-Compose", Process.THREAD_PRIORITY_URGENT_DISPLAY);
    private final Handler handler;
    private final float[] matrix = new float[16];
    private final FloatBuffer quad = floats(new float[] {0, 0, 0, 0, 1, 0, 1, 0, 0, 1, 0, 1, 1, 1, 1, 1});
    private final int[] size = new int[2];
    private final int[] texture = new int[1];
    private volatile boolean closed;
    private EGLDisplay display = EGL14.EGL_NO_DISPLAY;
    private EGLContext context = EGL14.EGL_NO_CONTEXT;
    private EGLConfig config;
    private EGLSurface window = EGL14.EGL_NO_SURFACE;
    private Surface output, input;
    private volatile Surface requestedWindow;
    private final VspWindowRecovery recovery = new VspWindowRecovery();
    private final Runnable retryWindow = this::restoreWindow;
    private boolean pendingTexture;
    private SurfaceTexture frames;
    private int program, st, source;
    private boolean spatial;
    private float originX, originY;
    private int visibleWidth, visibleHeight, desktopWidth, desktopHeight;
    private final int[] meshBuffer = new int[1];
    private int meshVertices;
    private long lastTextureNs;
    private FloatBuffer pendingMesh;
    private float scaleX = 1, scaleY = 1;
    private boolean haveFrame;

    private VspGpuPresenter(MediaCodecDecoderRenderer renderer) {
        this.renderer = renderer;
        thread.start();
        handler = new Handler(thread.getLooper());
    }

    public static VspGpuPresenter create(MediaCodecDecoderRenderer renderer, Surface target, int width,
            int height, int logicalWidth, int logicalHeight) {
        if (target == null || !target.isValid()) return null;
        VspGpuPresenter p = new VspGpuPresenter(renderer);
        CountDownLatch ready = new CountDownLatch(1);
        p.handler.post(() -> {
            try {
                p.init(target, width, height, logicalWidth, logicalHeight);
            } catch (RuntimeException ex) {
                LimeLog.warning("VSP composition unavailable " + ex);
                p.close();
            } finally {
                ready.countDown();
            }
        });
        try {
            if (ready.await(1500, TimeUnit.MILLISECONDS) && !p.closed && p.input != null) {
                renderer.presenter = p;
                renderer.setRenderTarget(p.input);
                return p;
            }
        } catch (InterruptedException interrupted) {
            Thread.currentThread().interrupt();
        }
        p.close();
        return null;
    }

    private void init(Surface target, int w, int h, int logicalWidth, int logicalHeight) {
        display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        require(EGL14.eglInitialize(display, null, 0, null, 0), "EGL initialize");
        int[] attrs = {EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE,
                EGL14.EGL_WINDOW_BIT, EGL14.EGL_RED_SIZE, 8, EGL14.EGL_GREEN_SIZE, 8, EGL14.EGL_BLUE_SIZE, 8,
                EGL14.EGL_NONE};
        EGLConfig[] configs = new EGLConfig[1];
        int[] count = new int[1];
        require(EGL14.eglChooseConfig(display, attrs, 0, configs, 0, 1, count, 0) && count[0] == 1,
                "RGB8 window");
        config = configs[0];
        context = EGL14.eglCreateContext(display, config, EGL14.EGL_NO_CONTEXT,
                new int[] {EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE}, 0);
        require(!context.equals(EGL14.EGL_NO_CONTEXT), "EGL context");
        requestedWindow = target;
        attach(target);
        spatial = w != logicalWidth || h != logicalHeight;
        program = spatial ? link(VERTEX, EXTERNAL) : link(COPY_VERTEX, COPY_FRAGMENT);
        st = glGetUniformLocation(program, spatial ? "st" : "basis");
        source = glGetUniformLocation(program, spatial ? "source" : "offset");
        glGenTextures(1, texture, 0);
        bindTexture(OES, texture[0]);
        frames = new SurfaceTexture(texture[0]);
        setSize(w, h, logicalWidth, logicalHeight);
        // Allocate the mesh and warm the program on the unswapped window
        // before MediaCodec can enqueue the IDR. Never display this draw.
        if (spatial) {
            glUseProgram(program);
            glViewport(0, 0, 1, 1);
            drawBase();
            glFinish();
            require(glGetError() == GL_NO_ERROR, "spatial warm-up");
        }
        frames.setOnFrameAvailableListener(this::onVideo, handler);
        input = new Surface(frames);
    }

    public static Surface bindWindow(VspGpuPresenter p, Surface target) {
        if (p == null || target == null || !target.isValid()) return target;
        p.requestedWindow = target;
        p.handler.post(() -> {
            if (p.closed || p.requestedWindow != target || !target.isValid()) return;
            if (p.output == target) return;
            p.cancelRetry();
            p.bindAndRedraw(target);
        });
        return p.input;
    }

    public static void detachWindow(VspGpuPresenter p) {
        if (p == null) return;
        // Invalidate a queued retry before the UI releases its Surface.
        p.requestedWindow = null;
        p.handler.post(() -> {
            p.cancelRetry();
            p.detach();
        });
    }

    private void attach(Surface target) {
        detach();
        window = EGL14.eglCreateWindowSurface(display, config, target, new int[] {EGL14.EGL_NONE}, 0);
        require(!window.equals(EGL14.EGL_NO_SURFACE) && EGL14.eglMakeCurrent(display, window, window, context),
                "EGL window");
        output = target;
        renderer.displayRequest.apply(output);
    }

    private void detach() {
        output = null;
        if (window.equals(EGL14.EGL_NO_SURFACE)) return;
        EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
        EGL14.eglDestroySurface(display, window);
        window = EGL14.EGL_NO_SURFACE;
    }

    private void cancelRetry() {
        handler.removeCallbacks(retryWindow);
        recovery.reset();
    }

    private void failedWindow(Surface target, int error, boolean video) {
        // A failed swap can leave the Java Surface valid while its EGL
        // producer has disconnected. Keep OES, decoder and QUIC attached.
        detach();
        if (closed || target == null || target != requestedWindow) return;
        int delay = recovery.failed(error, target.isValid(), video);
        LimeLog.warning("VSP display surface failure 0x" + Integer.toHexString(error)
                + (delay >= 0 ? ", rebind in " + delay + " ms" : ", rebind unavailable"));
        if (delay >= 0) handler.postDelayed(retryWindow, delay);
    }

    private void restoreWindow() {
        Surface target = requestedWindow;
        if (!recovery.takeRetry() || closed || target == null || !target.isValid()) return;
        bindAndRedraw(target);
    }

    private void bindAndRedraw(Surface target) {
        try {
            attach(target);
            if (closed || requestedWindow != target) { detach(); return; }
            // One latch consumes the latest picture from the disconnected
            // interval. A paused desktop can also retry the previous texture.
            boolean video = pendingTexture && latchVideo(frames);
            if (haveFrame) present(video);
        } catch (RuntimeException e) {
            failedWindow(target, EGL14.eglGetError(), false);
        }
    }

    public void resize(int w, int h, int logicalWidth, int logicalHeight) {
        handler.post(() -> {
            if (!closed
                    && (w != visibleWidth || h != visibleHeight || desktopWidth != logicalWidth
                            || desktopHeight != logicalHeight))
                setSize(w, h, logicalWidth, logicalHeight);
        });
    }

    private void setSize(int w, int h, int logicalWidth, int logicalHeight) {
        visibleWidth = w;
        visibleHeight = h;
        desktopWidth = logicalWidth;
        desktopHeight = logicalHeight;
        boolean center = w != logicalWidth || h != logicalHeight;
        pendingMesh = center ? floats(VspFixedCenter.mesh(logicalWidth, logicalHeight)) : null;
        meshVertices = 0;
        frames.setDefaultBufferSize(w, h);
        scaleX = scaleY = 1;
        haveFrame = false;
        pendingTexture = false;
        lastTextureNs = 0;
        layers.reset();
    }

    void noteInput(long ptsUs, int frameId) { layers.noteInput(ptsUs, frameId); }

    public void offer(long handle, int base, int serial, byte[] data, int length) {
        if (closed || !layers.offer(handle, base, serial, data, length)) return;
        handler.post(drawPatch);
    }

    private void consumePatch() {
        if (!closed && layers.consume()) present(false);
    }

    static float crop(int wanted, int visible, int alignment) {
        return wanted > 0 && visible > wanted && visible - wanted < alignment ? (float) wanted / visible : 1f;
    }

    private static int extent(MediaFormat f, String start, String end, String fallback) {
        if (f.containsKey(start) && f.containsKey(end)) return f.getInteger(end) - f.getInteger(start) + 1;
        return f.containsKey(fallback) ? f.getInteger(fallback) : 0;
    }

    void onFormat(MediaFormat format) {
        int w = extent(format, "crop-left", "crop-right", MediaFormat.KEY_WIDTH);
        int h = extent(format, "crop-top", "crop-bottom", MediaFormat.KEY_HEIGHT);
        handler.post(() -> {
            // The SurfaceTexture matrix already applies the decoder's crop.
            // Remove only the padding that is still in the visible area.
            scaleX = crop(visibleWidth, w, 64);
            scaleY = crop(visibleHeight, h, 16);
        });
    }

    private boolean latchVideo(SurfaceTexture stream) {
        stream.updateTexImage();
        pendingTexture = false;
        long ns = stream.getTimestamp();
        if (ns != 0 && ns == lastTextureNs) return false;
        lastTextureNs = ns;
        stream.getTransformMatrix(matrix);
        layers.video(ns / 1000L);
        haveFrame = true;
        return true;
    }

    private void onVideo(SurfaceTexture stream) {
        if (closed) return;
        if (output == null || output != requestedWindow || !output.isValid()) {
            pendingTexture = true;
            return;
        }
        try {
            if (latchVideo(stream)) present(true);
        } catch (IllegalStateException e) {
            if (!closed) LimeLog.warning("VSP texture unavailable " + e);
        }
    }

    private void present(boolean video) {
        if (closed || !haveFrame || output == null || output != requestedWindow || !output.isValid()) return;
        if (!EGL14.eglQuerySurface(display, window, EGL14.EGL_WIDTH, size, 0)
                || !EGL14.eglQuerySurface(display, window, EGL14.EGL_HEIGHT, size, 1)
                || size[0] <= 0 || size[1] <= 0) {
            failedWindow(output, EGL14.eglGetError(), video);
            return;
        }
        glUseProgram(program);
        glBindTexture(OES, texture[0]);
        if (spatial) {
            glUniformMatrix4fv(st, 1, false, matrix, 0);
            glUniform4f(source, 0, 0, scaleX, scaleY);
        } else {
            float dx = scaleX / size[0], dy = scaleY / size[1];
            originX = matrix[12] + (1 - scaleY) * matrix[4];
            originY = matrix[13] + (1 - scaleY) * matrix[5];
            glUniform4f(st, dx * matrix[0], dx * matrix[1], dy * matrix[4], dy * matrix[5]);
            glUniform4f(source, originX, originY, 0, 0);
        }
        glViewport(0, 0, size[0], size[1]);
        drawBase();
        // Include an update that arrived during drawBase. Its posted callback
        // then has nothing to draw. Do not wait for a future frame or VSync.
        VspDesktopLayers.Packet batch = layers.forPresentation();
        if (batch != null) drawUpdate(batch);
        if (EGL14.eglSwapBuffers(display, window)) {
            if (!closed && recovery.submitted(video)) {
                VspOutputTracker.finish(renderer, layers.displayedId(), true);
                renderer.recordFrameRendered();
            }
            if (!closed && batch != null && batch.markSubmitted()) {
                renderer.noteDesktopUpdate(true);
                if (batch.serial != 0 && batch.handle != 0) {
                    VibeQuicNativeBridge.nativePatchPresented(batch.handle, (int) batch.base, batch.serial);
                    batch.serial = 0;
                }
            }
        } else {
            failedWindow(output, EGL14.eglGetError(), video);
        }
    }

    private void drawBase() {
        if (pendingMesh != null) {
            if (meshBuffer[0] == 0) glGenBuffers(1, meshBuffer, 0);
            glBindBuffer(GL_ARRAY_BUFFER, meshBuffer[0]);
            glBufferData(GL_ARRAY_BUFFER, pendingMesh.limit() * 4, pendingMesh, GL_STATIC_DRAW);
            meshVertices = pendingMesh.limit() / 4;
            pendingMesh = null;
        } else if (meshVertices != 0) {
            glBindBuffer(GL_ARRAY_BUFFER, meshBuffer[0]);
        } else {
            draw(quad);
            return;
        }
        glEnableVertexAttribArray(0);
        glVertexAttribPointer(0, 4, GL_FLOAT, false, 0, 0);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, meshVertices);
        glBindBuffer(GL_ARRAY_BUFFER, 0);
    }

    private static int scale(int u, int extent) { return (int) (((long) u * extent + 32767) / 65535); }

    private boolean setViewport(int[] r, int start) {
        int x = scale(r[start], size[0]), y = scale(r[start + 1], size[1]);
        int w = scale(r[start + 2], size[0]) - x, h = scale(r[start + 3], size[1]) - y;
        if (w <= 0 || h <= 0) return false;
        glViewport(x, size[1] - y - h, w, h);
        return true;
    }

    private void drawUpdate(VspDesktopLayers.Packet packet) {
        // Every move samples the unmodified external texture. New pixels
        // overlay these copies, so intersecting sources cannot be corrupted.
        for (int i = 0; i < packet.layout.moveCount; ++i) {
            int[] m = packet.layout.moves[i];
            if (!setViewport(m, 4)) continue;
            glUniform4f(source, originX, originY, scale(m[0], size[0]) - scale(m[4], size[0]),
                    scale(m[5], size[1]) - scale(m[1], size[1]));
            draw(quad);
        }
        if (packet.layout.count == 0) return;
        if (patchProgram == 0) {
            patchProgram = link("attribute vec4 p; varying highp vec2 uv;"
                            + "void main(){gl_Position=vec4(2.0*p.x-1.0,1.0-2.0*p.y,0.0,1.0); uv=p.zw;}",
                    "precision mediump float; varying highp vec2 uv; uniform sampler2D tile;"
                            + "void main(){gl_FragColor=texture2D(tile,uv).bgra;}");
            glGenTextures(1, patchTexture, 0);
            bindTexture(GL_TEXTURE_2D, patchTexture[0]);
        }
        glUseProgram(patchProgram);
        if (drawNativeTiles(packet)) return;
        glBindTexture(GL_TEXTURE_2D, patchTexture[0]);
        int offset = 0;
        for (int i = 0; i < packet.layout.count; ++i) {
            int[] r = packet.layout.rects[i];
            if (setViewport(r, 2)) {
                packet.pixels.position(offset);
                if (r[0] == patchTexW && r[1] == patchTexH) {
                    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, r[0], r[1], GL_RGBA, GL_UNSIGNED_BYTE, packet.pixels);
                } else {
                    patchTexW = r[0];
                    patchTexH = r[1];
                    glTexImage2D(
                            GL_TEXTURE_2D, 0, GL_RGBA, r[0], r[1], 0, GL_RGBA, GL_UNSIGNED_BYTE, packet.pixels);
                }
                draw(quad);
            }
            offset += 4 * r[0] * r[1];
        }
    }

    private boolean drawNativeTiles(VspDesktopLayers.Packet packet) {
        if (atlasUnavailable) return false;
        if (tiles == null) tiles = new VspPatchBatch();
        if (!tiles.prepare(packet.layout, size[0], size[1])) return false;
        if (atlas[0] == 0) {
            glGenTextures(1, atlas, 0);
            glBindTexture(GL_TEXTURE_2D, atlas[0]);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA, VspPatchBatch.EDGE, VspPatchBatch.EDGE,
                    0, GL_RGBA, GL_UNSIGNED_BYTE, null);
            if (glGetError() != GL_NO_ERROR || atlas[0] == 0) {
                if (atlas[0] != 0) glDeleteTextures(1, atlas, 0);
                atlasUnavailable = true;
                return false;
            }
        } else glBindTexture(GL_TEXTURE_2D, atlas[0]);
        int offset = 0;
        for (int i = 0; i < packet.layout.count; ++i) {
            int[] r = packet.layout.rects[i];
            packet.pixels.position(offset);
            glTexSubImage2D(GL_TEXTURE_2D, 0, tiles.x[i], tiles.y[i], r[0], r[1],
                    GL_RGBA, GL_UNSIGNED_BYTE, packet.pixels);
            offset += r[0] * r[1] * 4;
        }
        glViewport(0, 0, size[0], size[1]);
        glEnableVertexAttribArray(0);
        glVertexAttribPointer(0, 4, GL_FLOAT, false, 0, tiles.vertices);
        glDrawArrays(GL_TRIANGLES, 0, tiles.vertices.limit() / 4);
        return true;
    }

    private static FloatBuffer floats(float[] values) {
        FloatBuffer b =
                ByteBuffer.allocateDirect(values.length * 4).order(ByteOrder.nativeOrder()).asFloatBuffer();
        b.put(values).position(0);
        return b;
    }

    private static void draw(FloatBuffer vertices) {
        glEnableVertexAttribArray(0);
        glVertexAttribPointer(0, 4, GL_FLOAT, false, 0, vertices);
        glDrawArrays(GL_TRIANGLE_STRIP, 0, vertices.limit() / 4);
    }

    private static void bindTexture(int type, int name) {
        glBindTexture(type, name);
        glTexParameteri(type, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(type, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(type, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(type, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    }

    private static void require(boolean ok, String what) {
        if (!ok) throw new IllegalStateException(what);
    }

    private static int shader(int type, String code) {
        int s = glCreateShader(type);
        glShaderSource(s, code);
        glCompileShader(s);
        int[] ok = new int[1];
        glGetShaderiv(s, GL_COMPILE_STATUS, ok, 0);
        if (ok[0] == 0) throw new IllegalStateException(glGetShaderInfoLog(s));
        return s;
    }

    private static int link(String vs, String fs) {
        int p = glCreateProgram();
        int v = shader(GL_VERTEX_SHADER, vs), f = shader(GL_FRAGMENT_SHADER, fs);
        glAttachShader(p, v);
        glAttachShader(p, f);
        glBindAttribLocation(p, 0, "p");
        glLinkProgram(p);
        glDeleteShader(v);
        glDeleteShader(f);
        int[] ok = new int[1];
        glGetProgramiv(p, GL_LINK_STATUS, ok, 0);
        if (ok[0] == 0) throw new IllegalStateException(glGetProgramInfoLog(p));
        return p;
    }

    public synchronized void close() {
        if (closed) return;
        closed = true;
        requestedWindow = null;
        if (renderer.presenter == this) renderer.presenter = null;
        handler.post(() -> {
            cancelRetry();
            if (input != null) input.release();
            if (frames != null) frames.release();
            detach();
            if (!context.equals(EGL14.EGL_NO_CONTEXT)) EGL14.eglDestroyContext(display, context);
            if (!display.equals(EGL14.EGL_NO_DISPLAY)) EGL14.eglTerminate(display);
            EGL14.eglReleaseThread();
            thread.quitSafely();
        });
    }
}
