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

    // A single transparent view can hold the largest wire shape at 1:1.
    // Moving the view does not allocate a backing bitmap or trigger layout.
    private static final int CURSOR_BOX_PX = 256;

    public static final class CachedCursor {
        @NonNull public final Bitmap bitmap;
        public final int width;
        public final int height;
        public final int rawRgbaByteCount;
        @Nullable Bitmap scaledBitmap;
        int scaledW;
        int scaledH;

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
        int glyphExtent;
        long customShapeHash = 0L;
        @Nullable Bitmap activeCustomBitmap = null;
    }

    private final Paint fillPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint strokePaint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint bitmapPaint = new Paint(Paint.FILTER_BITMAP_FLAG | Paint.ANTI_ALIAS_FLAG);
    private final android.graphics.RectF bitmapBounds = new android.graphics.RectF();
    private final Path arrowPath = new Path();
    private final PointerGlyph glyph = new PointerGlyph();
    private final ResizeCursor resizeCursor = new ResizeCursor();
    private int glyphExtent;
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
    private long activeCustomShapeHash;
    private Bitmap scaledCustomBitmap;
    private Bitmap scaledSourceBitmap;
    private int scaledTargetW, scaledTargetH;
    private float rawHotspotX = 0f, rawHotspotY = 0f;

    public VibeLocalCursorOverlayView(@NonNull Context context) {
        super(context);
        this.density = context.getResources().getDisplayMetrics().density;
        this.boxPx = CURSOR_BOX_PX;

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

        precomputeArrow();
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
        bitmap.setHasMipMap(true);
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

    private void precomputeArrow() {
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
        activeCustomShapeHash = 0L;
        scaledCustomBitmap = null;
        scaledSourceBitmap = null;
        scaledTargetW = scaledTargetH = 0;
        glyphExtent = 0;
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
        float scale = 1f;
        if (currentCursorKind == CURSOR_KIND_CUSTOM_RGBA && activeCustomBitmap != null && !activeCustomBitmap.isRecycled()) {
            int bw = activeCustomBitmap.getWidth(), bh = activeCustomBitmap.getHeight();
            int physW = Math.max(1, Math.round(bw * videoScale));
            int physH = Math.max(1, Math.round(bh * videoScale));
            int fitW = Math.min(boxPx, physW);
            int fitH = Math.min(boxPx, Math.max(1, Math.round((float) physH * fitW / physW)));
            if (fitH > boxPx) {
                fitW = Math.max(1, Math.round((float) fitW * boxPx / fitH));
                fitH = boxPx;
            }
            if (scaledSourceBitmap != activeCustomBitmap || scaledTargetW != fitW || scaledTargetH != fitH) {
                scaledSourceBitmap = activeCustomBitmap;
                scaledTargetW = fitW;
                scaledTargetH = fitH;
                CachedCursor cachedEntry = activeCustomShapeHash != 0L
                        ? shapeLruCache.get(activeCustomShapeHash) : null;
                if (fitW == bw && fitH == bh) {
                    scaledCustomBitmap = activeCustomBitmap;
                } else if (cachedEntry != null && cachedEntry.scaledBitmap != null
                        && !cachedEntry.scaledBitmap.isRecycled()
                        && cachedEntry.scaledW == fitW && cachedEntry.scaledH == fitH) {
                    scaledCustomBitmap = cachedEntry.scaledBitmap;
                } else {
                    scaledCustomBitmap = PointerGlyph.resampleCursorBitmap(activeCustomBitmap, fitW, fitH);
                    if (cachedEntry != null) {
                        cachedEntry.scaledBitmap = scaledCustomBitmap;
                        cachedEntry.scaledW = fitW;
                        cachedEntry.scaledH = fitH;
                    }
                }
                invalidate();
            }
            bitmapBounds.set(0f, 0f, fitW, fitH);
            this.hotspotX = rawHotspotX * ((float) fitW / bw);
            this.hotspotY = rawHotspotY * ((float) fitH / bh);
            if (physW > fitW) {
                scale = (float) physW / fitW;
            }
        }
        if (ResizeCursor.supports(currentCursorKind) || PointerGlyph.supports(currentCursorKind)) {
            int physical = Math.max(20, Math.round(glyphExtent > 0 ? glyphExtent * videoScale : 32f * density));
            int fit = Math.min(physical, boxPx);
            boolean rebuilt = ResizeCursor.supports(currentCursorKind)
                    ? resizeCursor.resize(fit, currentCursorKind) : glyph.resize(fit);
            if (rebuilt) invalidate();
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
        if ((ResizeCursor.supports(kind) || PointerGlyph.supports(kind)) &&
                width > 0 && height > 0 && Math.max(width, height) <= CURSOR_BOX_PX) {
            // Keep the click point fixed when a DPI/zoom change rebuilds the path.
            float center = boxPx / 2;
            float anchorY = kind == CURSOR_KIND_HAND ? boxPx / 8 : center;
            applyServerCursorShape(trackId, kind, center, anchorY, shapeHash, null, Math.max(width, height));
            return;
        }
        boolean hasExplicitHotspot = (kind != CURSOR_KIND_ARROW && width > 0 && height > 0 && hotspotX >= 0 && hotspotY >= 0)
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
        trackState.glyphExtent = extent;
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
        glyphExtent = trackState.glyphExtent;
        if (trackState.cursorKind == CURSOR_KIND_CUSTOM_RGBA) {
            CachedCursor cached = trackState.customShapeHash != 0L
                    ? shapeLruCache.get(trackState.customShapeHash)
                    : null;
            Bitmap bmp = cached != null ? cached.bitmap : trackState.activeCustomBitmap;
            if (bmp != null && !bmp.isRecycled()) {
                this.activeCustomBitmap = bmp;
                this.activeCustomShapeHash = trackState.customShapeHash;
                this.currentCursorKind = CURSOR_KIND_CUSTOM_RGBA;
                this.rawHotspotX = trackState.hotspotX;
                this.rawHotspotY = trackState.hotspotY;
            } else {
                this.activeCustomBitmap = null;
                this.activeCustomShapeHash = 0L;
                this.currentCursorKind = CURSOR_KIND_ARROW;
                setDefaultHotspotForKind(CURSOR_KIND_ARROW);
            }
        } else {
            this.activeCustomBitmap = null;
            this.activeCustomShapeHash = 0L;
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
            Bitmap toDraw = (scaledCustomBitmap != null && !scaledCustomBitmap.isRecycled())
                    ? scaledCustomBitmap : activeCustomBitmap;
            canvas.drawBitmap(toDraw, null, bitmapBounds, bitmapPaint);
            return;
        }
        if (ResizeCursor.supports(currentCursorKind)) {
            resizeCursor.draw(canvas, currentCursorKind, hotspotX, hotspotY);
        } else if (PointerGlyph.supports(currentCursorKind)) {
            glyph.draw(canvas, currentCursorKind, hotspotX, hotspotY);
        } else {
            canvas.drawPath(arrowPath, fillPaint);
            canvas.drawPath(arrowPath, strokePaint);
        }
    }
}
