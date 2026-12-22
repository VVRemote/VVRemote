package com.limelight.vibe;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.util.LruCache;
import android.util.SparseArray;
import android.view.View;
import android.widget.FrameLayout;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

/**
 * 120/144Hz zero-{@code requestLayout()}, zero-{@code onDraw}-allocation local hardware cursor
 * overlay driven by the VSP/1 v1.2 {@code vsp.cursor.v1} named extension channel.
 *
 * <p>Unified directly on the cross-repo SSOT {@code CURSOR_KIND_*} ({@code 1..11}) enum in
 * {@link VibeProtocolConstants} (eliminating divergent legacy {@code SHAPE_*} numbering), rendering
 * diagonal {@code RESIZE_NWSE} / {@code RESIZE_NESW} vector paths, and bounding custom RGBA bitmaps
 * in a {@code 4 MiB} exact-byte {@link LruCache} isolated per {@code trackId}.</p>
 */
public final class VibeLocalCursorOverlayView extends View {

    public static final int CURSOR_KIND_ARROW = VibeProtocolConstants.CURSOR_KIND_ARROW;
    public static final int CURSOR_KIND_IBEAM = VibeProtocolConstants.CURSOR_KIND_IBEAM;
    public static final int CURSOR_KIND_HAND = VibeProtocolConstants.CURSOR_KIND_HAND;
    public static final int CURSOR_KIND_CROSSHAIR = VibeProtocolConstants.CURSOR_KIND_CROSSHAIR;
    public static final int CURSOR_KIND_RESIZE_EW = VibeProtocolConstants.CURSOR_KIND_RESIZE_EW;
    public static final int CURSOR_KIND_RESIZE_NS = VibeProtocolConstants.CURSOR_KIND_RESIZE_NS;
    public static final int CURSOR_KIND_RESIZE_NWSE = VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE;
    public static final int CURSOR_KIND_RESIZE_NESW = VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW;
    public static final int CURSOR_KIND_WAIT = VibeProtocolConstants.CURSOR_KIND_WAIT;
    public static final int CURSOR_KIND_HIDDEN = VibeProtocolConstants.CURSOR_KIND_HIDDEN;
    public static final int CURSOR_KIND_CUSTOM_RGBA = VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA;

    public static final int MAX_CURSOR_CACHE_BYTES = 4 * 1024 * 1024; // 4 MiB exact RGBA ceiling

    private static final int CANVAS_BOX_DP = 36;

    public static final class CachedCursor {
        @NonNull public final Bitmap bitmap;
        public final int width;
        public final int height;
        public final int rawRgbaByteCount;

        public CachedCursor(@NonNull Bitmap bitmap) {
            this(bitmap, bitmap.getWidth(), bitmap.getHeight());
        }

        public CachedCursor(@NonNull Bitmap bitmap, int width, int height) {
            this.bitmap = bitmap;
            this.width = Math.max(0, width);
            this.height = Math.max(0, height);
            this.rawRgbaByteCount = computeRawRgbaByteCount(this.width, this.height);
        }
    }

    private static final class TrackCursorState {
        int cursorKind = CURSOR_KIND_ARROW;
        float hotspotX = -1f;
        float hotspotY = -1f;
        int resizeExtent;
        long customShapeHash = 0L;
        @Nullable Bitmap activeCustomBitmap = null;
    }

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint bitmapPaint = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.ANTI_ALIAS_FLAG);
    private final android.graphics.RectF bitmapBounds = new android.graphics.RectF();
    private final Path arrowPath = new Path();
    private final Path handPath = new Path();
    private final ResizeCursor resizeCursor = new ResizeCursor();
    private int resizeExtent;
    private final LruCache<Long, CachedCursor> shapeLruCache =
            new LruCache<Long, CachedCursor>(MAX_CURSOR_CACHE_BYTES) {
                @Override
                protected int sizeOf(@NonNull Long key, @NonNull CachedCursor entry) {
                    long exactBytes = (long) entry.rawRgbaByteCount;
                    if (exactBytes <= 1L) {
                        return 1;
                    }
                    return exactBytes > Integer.MAX_VALUE ? Integer.MAX_VALUE : (int) exactBytes;
                }
            };
    private final SparseArray<TrackCursorState> perTrackStates = new SparseArray<>(2);

    private final float density;
    private final int boxPx;

    private int activeTrackId = 0;
    private int currentCursorKind = CURSOR_KIND_ARROW;
    private float hotspotX = 0f;
    private float hotspotY = 0f;
    private float pointerX = -1f;
    private float pointerY = -1f;
    private float remoteX = -1f, remoteY = -1f;
    private boolean virtualPosition;
    private float virtualRight, virtualBottom;
    private boolean userEnabled = false;
    private boolean suppressed;
    private float videoScale = 1f;
    private final android.graphics.Rect clip = new android.graphics.Rect();
    private final android.graphics.RectF lastVideoBounds = new android.graphics.RectF();
    private Bitmap activeCustomBitmap;

    public VibeLocalCursorOverlayView(@NonNull Context context) {
        super(context);
        this.density = context.getResources().getDisplayMetrics().density;
        this.boxPx = Math.max(24, Math.round(CANVAS_BOX_DP * density));

        setClickable(false);
        setFocusable(false);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setWillNotDraw(false);
        setLayoutParams(new FrameLayout.LayoutParams(boxPx, boxPx));
        setPivotX(0);
        setPivotY(0);
        setTranslationZ(density);

        fillPaint.setStyle(Paint.Style.FILL);
        fillPaint.setColor(Color.WHITE);

        strokePaint.setStyle(Paint.Style.STROKE);
        strokePaint.setStrokeWidth(Math.max(1.5f, 1.35f * density));
        strokePaint.setStrokeJoin(Paint.Join.ROUND);
        strokePaint.setStrokeCap(Paint.Cap.ROUND);
        strokePaint.setColor(0xDD10141C);

        precomputeVectorPaths();
        setDefaultHotspotForKind(CURSOR_KIND_ARROW);
        TrackCursorState primary = getOrCreateTrackState(0);
        primary.hotspotX = this.hotspotX;
        primary.hotspotY = this.hotspotY;
        setVisibility(GONE);
    }

    /**
     * Normalizes wire {@code CursorShapeMessage.standard_kind} ({@code 1..11}) and {@code visible}
     * directly onto the cross-repo SSOT {@code CURSOR_KIND_*} ({@code 1..11}) domain.
     */
    public static int normalizeWireCursorKind(int standardKind, boolean visible) {
        if (!visible || standardKind == CURSOR_KIND_HIDDEN) {
            return CURSOR_KIND_HIDDEN;
        }
        if (standardKind >= CURSOR_KIND_ARROW && standardKind <= CURSOR_KIND_CUSTOM_RGBA) {
            return standardKind;
        }
        return CURSOR_KIND_ARROW;
    }

    public static int computeRawRgbaByteCount(int width, int height) {
        if (width <= 0 || height <= 0) {
            return 1;
        }
        long raw = (long) width * (long) height * 4L;
        if (raw <= 1L) {
            return 1;
        }
        return raw > Integer.MAX_VALUE ? Integer.MAX_VALUE : (int) raw;
    }

    @Nullable
    public static Bitmap decodeRgbaBytesToBitmap(int width, int height, @Nullable byte[] pixelsRgba) {
        if (width <= 0 || height <= 0 || pixelsRgba == null) {
            return null;
        }
        long expectedBytes = (long) width * (long) height * 4L;
        if (expectedBytes <= 0L || expectedBytes > MAX_CURSOR_CACHE_BYTES || pixelsRgba.length < expectedBytes) {
            return null;
        }
        int pixelCount = width * height;
        int[] argbPixels = new int[pixelCount];
        for (int i = 0, src = 0; i < pixelCount; i++, src += 4) {
            int r = pixelsRgba[src] & 0xFF;
            int g = pixelsRgba[src + 1] & 0xFF;
            int b = pixelsRgba[src + 2] & 0xFF;
            int a = pixelsRgba[src + 3] & 0xFF;
            argbPixels[i] = (a << 24) | (r << 16) | (g << 8) | b;
        }
        Bitmap bitmap = Bitmap.createBitmap(argbPixels, width, height, Bitmap.Config.ARGB_8888);
        // The host already accounted for its DPI. Only the video transform scales these pixels.
        bitmap.setDensity(Bitmap.DENSITY_NONE);
        return bitmap;
    }

    @NonNull
    private TrackCursorState getOrCreateTrackState(int normalizedTrackId) {
        TrackCursorState state = perTrackStates.get(normalizedTrackId);
        if (state == null) {
            state = new TrackCursorState();
            float[] defaults = resolveDefaultHotspot(CURSOR_KIND_ARROW);
            state.hotspotX = defaults[0];
            state.hotspotY = defaults[1];
            perTrackStates.put(normalizedTrackId, state);
        }
        return state;
    }

    private void precomputeVectorPaths() {
        float s = density;
        arrowPath.reset();
        arrowPath.moveTo(2f * s, 2f * s);
        arrowPath.lineTo(2f * s, 19.25f * s);
        arrowPath.lineTo(6.6f * s, 14.9f * s);
        arrowPath.lineTo(9.9f * s, 22.35f * s);
        arrowPath.lineTo(13.35f * s, 20.85f * s);
        arrowPath.lineTo(10.1f * s, 13.4f * s);
        arrowPath.lineTo(16.6f * s, 13.4f * s);
        arrowPath.close();

        handPath.reset();
        handPath.moveTo(8f * s, 3f * s);
        handPath.lineTo(10.5f * s, 3f * s);
        handPath.lineTo(10.5f * s, 11f * s);
        handPath.lineTo(17.5f * s, 11f * s);
        handPath.lineTo(17.5f * s, 21f * s);
        handPath.lineTo(6.5f * s, 21f * s);
        handPath.lineTo(4f * s, 15f * s);
        handPath.lineTo(6.5f * s, 13.5f * s);
        handPath.lineTo(8f * s, 15.5f * s);
        handPath.close();
    }

    public void setActiveTrackId(int trackId) {
        int nextTrack = Math.max(0, trackId);
        if (this.activeTrackId == nextTrack) {
            return;
        }
        this.activeTrackId = nextTrack;
        applyTrackStateToActiveRender(getOrCreateTrackState(nextTrack));
    }

    public int getCurrentCursorKind() {
        return currentCursorKind;
    }

    public float getHotspotX() {
        return hotspotX;
    }

    public float getHotspotY() {
        return hotspotY;
    }

    public int getCachedCursorBytes() {
        return shapeLruCache.size();
    }

    public int getCachedCursorCount() {
        return shapeLruCache.snapshot().size();
    }

    public void clearCursorCache() {
        shapeLruCache.evictAll();
        perTrackStates.clear();
        activeCustomBitmap = null;
        currentCursorKind = CURSOR_KIND_ARROW;
        setDefaultHotspotForKind(currentCursorKind);
        applyScale();
        syncVisibility();
        invalidate();
    }

    public void setUserEnabled(boolean enabled) {
        if (this.userEnabled == enabled) {
            return;
        }
        this.userEnabled = enabled;
        syncVisibility();
    }

    public void setSuppressed(boolean value) {
        suppressed = value;
        syncVisibility();
    }

    public void setVideoScale(float scale) {
        if (!(scale > 0f) || Float.isInfinite(scale)) return;
        float next = Math.max(.2f, Math.min(5f, scale));
        if (videoScale == next) return;
        videoScale = next;
        applyScale();
    }

    private void applyScale() {
        float scale = currentCursorKind == CURSOR_KIND_CUSTOM_RGBA && activeCustomBitmap != null
                ? videoScale * Math.max(1f, (float)Math.max(activeCustomBitmap.getWidth(),
                        activeCustomBitmap.getHeight()) / boxPx) : 1f;
        if (ResizeCursor.supports(currentCursorKind)) {
            int physical = Math.round(resizeExtent > 0 ? resizeExtent * videoScale : 32f * density);
            // Most cursors fit at native pixel size. For extreme zoom retain
            // the full vector in the existing overlay without requesting layout.
            int fit = Math.min(physical, Math.max(20, (boxPx - 2) * 100 / 72));
            if (resizeCursor.resize(fit, currentCursorKind)) invalidate();
            if (physical > fit) scale = (float) physical / fit;
        }
        // Keep a corner-anchored virtual arrow visible at the far edges.
        // A text caret or a centred resize cursor retains its orientation.
        boolean corner = virtualPosition && (currentCursorKind == CURSOR_KIND_ARROW ||
                (currentCursorKind == CURSOR_KIND_CUSTOM_RGBA && hotspotX <= 1 && hotspotY <= 1));
        float sx = corner && pointerX + 14 * density > virtualRight ? -scale : scale;
        float sy = corner && pointerY + 22 * density > virtualBottom ? -scale : scale;
        if (getScaleX() != sx) setScaleX(sx);
        if (getScaleY() != sy) setScaleY(sy);
        alignToPixel();
    }

    private void alignToPixel() {
        if (pointerX >= 0f && pointerY >= 0f) {
            // Fractional wire coordinates can otherwise blur an unscaled pointer
            // differently at every position. Snap only the overlay, never input.
            setTranslationX(Math.round(pointerX - hotspotX * getScaleX()) - getLeft());
            setTranslationY(Math.round(pointerY - hotspotY * getScaleY()) - getTop());
        }
    }

    public void clipToImage(android.graphics.RectF image) {
        lastVideoBounds.set(image);
        if (virtualPosition) return;
        float dx = getX(), dy = getY(), scale = getScaleX();
        clip.set(Math.max(0, (int) Math.floor((image.left - dx) / scale)),
                Math.max(0, (int) Math.floor((image.top - dy) / scale)),
                Math.min(boxPx, (int) Math.ceil((image.right - dx) / scale)),
                Math.min(boxPx, (int) Math.ceil((image.bottom - dy) / scale)));
        setClipBounds(clip);
    }

    public boolean isUserEnabled() {
        return userEnabled;
    }

    public void updatePointerPosition(float viewX, float viewY) {
        remoteX = viewX;
        remoteY = viewY;
        if (virtualPosition) return;
        this.pointerX = viewX;
        this.pointerY = viewY;
        alignToPixel();
        syncVisibility();
    }

    /** The virtual control owns only the position. The live cursor channel
     * still owns the shape, visibility, DPI and hotspot. */
    public void placeVirtualPointer(float x, float y, float right, float bottom) {
        if (!virtualPosition) setClipBounds(null);
        virtualPosition = true;
        virtualRight = right;
        virtualBottom = bottom;
        pointerX = x;
        pointerY = y;
        applyScale();
        syncVisibility();
    }

    public void releaseVirtualPointer() {
        if (!virtualPosition) return;
        virtualPosition = false;
        pointerX = remoteX;
        pointerY = remoteY;
        applyScale();
        if (!lastVideoBounds.isEmpty()) clipToImage(lastVideoBounds);
        syncVisibility();
    }

    public boolean readRemotePosition(float[] position) {
        if (remoteX < 0 || remoteY < 0) return false;
        position[0] = remoteX;
        position[1] = remoteY;
        return true;
    }

    public void applyWireCursorShapeMessage(
            int trackId,
            long shapeHash,
            boolean visible,
            int standardKind,
            int width,
            int height,
            int hotspotX,
            int hotspotY,
            @Nullable byte[] pixelsRgba
    ) {
        if (trackId < 0) {
            return;
        }
        int kind = normalizeWireCursorKind(standardKind, visible);
        if (kind == CURSOR_KIND_HIDDEN) {
            applyServerCursorShape(trackId, CURSOR_KIND_HIDDEN, 0f, 0f, 0L, null);
            return;
        }
        if (kind == CURSOR_KIND_CUSTOM_RGBA) {
            CachedCursor hit = shapeHash == 0 ? null : shapeLruCache.get(shapeHash);
            boolean reusable = hit != null && hit.width == width && hit.height == height && !hit.bitmap.isRecycled();
            Bitmap decoded = (!reusable && pixelsRgba != null && pixelsRgba.length > 0)
                    ? decodeRgbaBytesToBitmap(width, height, pixelsRgba)
                    : null;
            applyServerCursorShape(
                    trackId, CURSOR_KIND_CUSTOM_RGBA, Math.max(0, hotspotX), Math.max(0, hotspotY), shapeHash, decoded);
            return;
        }
        if (ResizeCursor.supports(kind) && width > 0 && width <= 256 && width == height) {
            // The remote overlay uses a centered tip-to-tip shape, independent
            // of padding around the original Windows cursor resource.
            float center = boxPx / 2;
            applyServerCursorShape(trackId, kind, center, center, shapeHash, null, width);
            return;
        }
        boolean hasExplicitHotspot = (width > 0 && height > 0 && hotspotX >= 0 && hotspotY >= 0)
                || hotspotX > 0 || hotspotY > 0;
        applyServerCursorShape(
                trackId,
                kind,
                hasExplicitHotspot ? hotspotX : -1f,
                hasExplicitHotspot ? hotspotY : -1f,
                shapeHash,
                null);
    }

    public void applyServerCursorShape(
            int cursorKind,
            float hotX,
            float hotY,
            long shapeHash,
            @Nullable Bitmap customBitmap
    ) {
        applyServerCursorShape(0, cursorKind, hotX, hotY, shapeHash, customBitmap);
    }

    public void applyServerCursorShape(
            int trackId,
            int cursorKind,
            float hotX,
            float hotY,
            long shapeHash,
            @Nullable Bitmap customBitmap
    ) {
        if (trackId < 0) {
            return;
        }
        applyServerCursorShape(trackId, cursorKind, hotX, hotY, shapeHash, customBitmap, 0);
    }

    private void applyServerCursorShape(int trackId, int cursorKind, float hotX, float hotY,
                                        long shapeHash, @Nullable Bitmap customBitmap, int extent) {
        TrackCursorState trackState = getOrCreateTrackState(trackId);
        trackState.resizeExtent = extent;
        if (customBitmap != null) {
            CachedCursor entry = new CachedCursor(customBitmap);
            if (entry.rawRgbaByteCount <= MAX_CURSOR_CACHE_BYTES) {
                shapeLruCache.put(shapeHash, entry);
            }
            trackState.cursorKind = CURSOR_KIND_CUSTOM_RGBA;
            trackState.customShapeHash = shapeHash;
            trackState.activeCustomBitmap = customBitmap;
            trackState.hotspotX = hotX;
            trackState.hotspotY = hotY;
        } else if (cursorKind == CURSOR_KIND_CUSTOM_RGBA) {
            CachedCursor cached = shapeLruCache.get(shapeHash);
            if (cached != null) {
                trackState.cursorKind = CURSOR_KIND_CUSTOM_RGBA;
                trackState.customShapeHash = shapeHash;
                trackState.activeCustomBitmap = cached.bitmap;
                trackState.hotspotX = hotX;
                trackState.hotspotY = hotY;
            } else {
                trackState.cursorKind = CURSOR_KIND_ARROW;
                trackState.customShapeHash = 0L;
                trackState.activeCustomBitmap = null;
                float[] defaults = resolveDefaultHotspot(CURSOR_KIND_ARROW);
                trackState.hotspotX = defaults[0];
                trackState.hotspotY = defaults[1];
            }
        } else {
            int safeKind = (cursorKind >= CURSOR_KIND_ARROW && cursorKind <= CURSOR_KIND_HIDDEN)
                    ? cursorKind
                    : CURSOR_KIND_ARROW;
            trackState.cursorKind = safeKind;
            trackState.customShapeHash = 0L;
            trackState.activeCustomBitmap = null;
            if (hotX >= 0f && hotY >= 0f) {
                trackState.hotspotX = hotX;
                trackState.hotspotY = hotY;
            } else {
                float[] defaults = resolveDefaultHotspot(safeKind);
                trackState.hotspotX = defaults[0];
                trackState.hotspotY = defaults[1];
            }
        }

        if (trackId == this.activeTrackId) {
            applyTrackStateToActiveRender(trackState);
        }
    }

    private void applyTrackStateToActiveRender(@NonNull TrackCursorState trackState) {
        resizeExtent = trackState.resizeExtent;
        if (trackState.cursorKind == CURSOR_KIND_CUSTOM_RGBA) {
            CachedCursor cached = trackState.customShapeHash != 0L
                    ? shapeLruCache.get(trackState.customShapeHash)
                    : null;
            Bitmap bmp = cached != null ? cached.bitmap : trackState.activeCustomBitmap;
            if (bmp != null && !bmp.isRecycled()) {
                this.activeCustomBitmap = bmp;
                this.currentCursorKind = CURSOR_KIND_CUSTOM_RGBA;
                float scale = Math.min(1f, (float) boxPx / Math.max(bmp.getWidth(), bmp.getHeight()));
                bitmapBounds.set(0f, 0f, bmp.getWidth() * scale, bmp.getHeight() * scale);
                this.hotspotX = trackState.hotspotX * scale;
                this.hotspotY = trackState.hotspotY * scale;
            } else {
                this.activeCustomBitmap = null;
                this.currentCursorKind = CURSOR_KIND_ARROW;
                setDefaultHotspotForKind(CURSOR_KIND_ARROW);
            }
        } else {
            this.activeCustomBitmap = null;
            this.currentCursorKind = trackState.cursorKind;
            if (trackState.hotspotX >= 0f && trackState.hotspotY >= 0f) {
                this.hotspotX = trackState.hotspotX;
                this.hotspotY = trackState.hotspotY;
            } else {
                setDefaultHotspotForKind(trackState.cursorKind);
            }
        }

        applyScale();
        syncVisibility();
        invalidate();
    }

    @NonNull
    private float[] resolveDefaultHotspot(int cursorKind) {
        float s = density;
        switch (cursorKind) {
            case CURSOR_KIND_IBEAM:
            case CURSOR_KIND_CROSSHAIR:
            case CURSOR_KIND_RESIZE_EW:
            case CURSOR_KIND_RESIZE_NS:
            case CURSOR_KIND_RESIZE_NWSE:
            case CURSOR_KIND_RESIZE_NESW:
            case CURSOR_KIND_WAIT:
                return new float[]{12f * s, 12f * s};
            case CURSOR_KIND_HAND:
                return new float[]{8f * s, 3f * s};
            case CURSOR_KIND_ARROW:
            default:
                return new float[]{2f * s, 2f * s};
        }
    }

    private void setDefaultHotspotForKind(int cursorKind) {
        float[] defaults = resolveDefaultHotspot(cursorKind);
        this.hotspotX = defaults[0];
        this.hotspotY = defaults[1];
    }

    // SurfaceView normally advertises the rest of the application surface as
    // transparent. A translated pointer can move far outside the initial opaque
    // island (e.g. a menu button or HUD) without causing a new layout. Reserve
    // the surface once while the pointer is visible, not on every mouse move.
    @Override public boolean gatherTransparentRegion(android.graphics.Region region) {
        if (userEnabled && !suppressed && getVisibility() == VISIBLE) {
            if (region != null) region.setEmpty();
            return false;
        }
        return super.gatherTransparentRegion(region);
    }

    private void syncVisibility() {
        boolean shouldShow = userEnabled && !suppressed && currentCursorKind != CURSOR_KIND_HIDDEN && pointerX >= 0f && pointerY >= 0f;
        int target = shouldShow ? VISIBLE : GONE;
        if (getVisibility() != target) {
            setVisibility(target);
            if (getParent() != null) getParent().requestTransparentRegion(this);
        }
    }

    @Override
    protected void onDraw(@NonNull Canvas canvas) {
        if (!userEnabled || currentCursorKind == CURSOR_KIND_HIDDEN) {
            return;
        }
        if (currentCursorKind == CURSOR_KIND_CUSTOM_RGBA && activeCustomBitmap != null && !activeCustomBitmap.isRecycled()) {
            canvas.drawBitmap(activeCustomBitmap, null, bitmapBounds, bitmapPaint);
            return;
        }
        float s = density;
        switch (currentCursorKind) {
            case CURSOR_KIND_IBEAM: {
                float cx = 12f * s;
                canvas.drawLine(cx, 3f * s, cx, 21f * s, strokePaint);
                canvas.drawLine(8.5f * s, 3f * s, 15.5f * s, 3f * s, strokePaint);
                canvas.drawLine(8.5f * s, 21f * s, 15.5f * s, 21f * s, strokePaint);
                break;
            }
            case CURSOR_KIND_CROSSHAIR: {
                float c = 12f * s;
                canvas.drawLine(c, 3f * s, c, 21f * s, strokePaint);
                canvas.drawLine(3f * s, c, 21f * s, c, strokePaint);
                canvas.drawCircle(c, c, 2.2f * s, fillPaint);
                canvas.drawCircle(c, c, 2.2f * s, strokePaint);
                break;
            }
            case CURSOR_KIND_RESIZE_EW:
            case CURSOR_KIND_RESIZE_NS:
            case CURSOR_KIND_RESIZE_NWSE:
            case CURSOR_KIND_RESIZE_NESW:
                resizeCursor.draw(canvas, currentCursorKind, hotspotX, hotspotY);
                break;
            case CURSOR_KIND_WAIT: {
                float c = 12f * s;
                canvas.drawCircle(c, c, 8f * s, fillPaint);
                canvas.drawCircle(c, c, 8f * s, strokePaint);
                canvas.drawLine(c, c, c, 7f * s, strokePaint);
                canvas.drawLine(c, c, 16f * s, c, strokePaint);
                break;
            }
            case CURSOR_KIND_HAND:
                canvas.drawPath(handPath, fillPaint);
                canvas.drawPath(handPath, strokePaint);
                break;
            case CURSOR_KIND_ARROW:
            default:
                canvas.drawPath(arrowPath, fillPaint);
                canvas.drawPath(arrowPath, strokePaint);
                break;
        }
    }
}
