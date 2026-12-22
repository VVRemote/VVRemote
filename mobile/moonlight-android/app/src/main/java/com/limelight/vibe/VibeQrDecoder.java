package com.limelight.vibe;

import android.content.ContentResolver;
import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.net.Uri;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.google.zxing.BarcodeFormat;
import com.google.zxing.BinaryBitmap;
import com.google.zxing.DecodeHintType;
import com.google.zxing.EncodeHintType;
import com.google.zxing.LuminanceSource;
import com.google.zxing.MultiFormatReader;
import com.google.zxing.NotFoundException;
import com.google.zxing.PlanarYUVLuminanceSource;
import com.google.zxing.RGBLuminanceSource;
import com.google.zxing.Result;
import com.google.zxing.WriterException;
import com.google.zxing.common.BitMatrix;
import com.google.zxing.common.GlobalHistogramBinarizer;
import com.google.zxing.common.HybridBinarizer;
import com.google.zxing.qrcode.QRCodeWriter;

import java.io.InputStream;
import java.util.Collections;
import java.util.EnumMap;
import java.util.Map;

/**
 * Pure-Java QR code decoder for live {@code YUV_420_888} camera frames and local gallery/screenshot
 * images ({@code content://} URIs or {@link Bitmap}s), supporting both normal and dark-theme
 * inverted QR codes.
 */
public final class VibeQrDecoder {

    private static final int MAX_BITMAP_EDGE_PX = 1600;
    private static final Map<DecodeHintType, Object> DECODE_HINTS;

    static {
        Map<DecodeHintType, Object> hints = new EnumMap<>(DecodeHintType.class);
        hints.put(DecodeHintType.POSSIBLE_FORMATS, Collections.singletonList(BarcodeFormat.QR_CODE));
        hints.put(DecodeHintType.CHARACTER_SET, "UTF-8");
        hints.put(DecodeHintType.TRY_HARDER, Boolean.TRUE);
        DECODE_HINTS = Collections.unmodifiableMap(hints);
    }

    private VibeQrDecoder() {
    }

    @Nullable
    public static String decodeUri(@NonNull Context context, @NonNull Uri imageUri) {
        ContentResolver resolver = context.getContentResolver();
        BitmapFactory.Options boundsOpts = new BitmapFactory.Options();
        boundsOpts.inJustDecodeBounds = true;
        try (InputStream boundsIn = resolver.openInputStream(imageUri)) {
            if (boundsIn == null) {
                return null;
            }
            BitmapFactory.decodeStream(boundsIn, null, boundsOpts);
        } catch (Exception e) {
            return null;
        }
        if (boundsOpts.outWidth <= 0 || boundsOpts.outHeight <= 0) {
            return null;
        }

        int sampleSize = 1;
        int maxDim = Math.max(boundsOpts.outWidth, boundsOpts.outHeight);
        while (maxDim / sampleSize > MAX_BITMAP_EDGE_PX) {
            sampleSize *= 2;
        }

        BitmapFactory.Options decodeOpts = new BitmapFactory.Options();
        decodeOpts.inSampleSize = sampleSize;
        decodeOpts.inPreferredConfig = Bitmap.Config.ARGB_8888;
        Bitmap decoded = null;
        try (InputStream imgIn = resolver.openInputStream(imageUri)) {
            if (imgIn == null) {
                return null;
            }
            decoded = BitmapFactory.decodeStream(imgIn, null, decodeOpts);
            if (decoded == null) {
                return null;
            }
            return decodeBitmap(decoded);
        } catch (Exception e) {
            return null;
        } finally {
            if (decoded != null) {
                decoded.recycle();
            }
        }
    }

    @Nullable
    public static String decodeBitmap(@NonNull Bitmap sourceBitmap) {
        Bitmap working = sourceBitmap;
        boolean createdScaled = false;
        try {
            int w = working.getWidth();
            int h = working.getHeight();
            if (w <= 0 || h <= 0) {
                return null;
            }
            int maxEdge = Math.max(w, h);
            if (maxEdge > MAX_BITMAP_EDGE_PX) {
                float scale = (float) MAX_BITMAP_EDGE_PX / (float) maxEdge;
                int nw = Math.max(16, Math.round(w * scale));
                int nh = Math.max(16, Math.round(h * scale));
                working = Bitmap.createScaledBitmap(working, nw, nh, true);
                createdScaled = (working != sourceBitmap);
                w = working.getWidth();
                h = working.getHeight();
            }
            int[] pixels = new int[w * h];
            working.getPixels(pixels, 0, w, 0, 0, w, h);
            RGBLuminanceSource rgbSource = new RGBLuminanceSource(w, h, pixels);
            return decodeLuminanceWithFallbacks(rgbSource);
        } catch (Throwable ignored) {
            return null;
        } finally {
            if (createdScaled && working != null) {
                working.recycle();
            }
        }
    }

    @Nullable
    public static String decodeYuv420Frame(
            @NonNull byte[] yPlane,
            int rowStride,
            int width,
            int height
    ) {
        if (width <= 0 || height <= 0 || rowStride < width || yPlane.length < rowStride * (height - 1) + width) {
            return null;
        }
        try {
            // Focus on central 80% region first for crisp viewfinder locking, then full frame.
            int cropW = Math.max(64, (width * 4) / 5);
            int cropH = Math.max(64, (height * 4) / 5);
            int left = Math.max(0, (width - cropW) / 2);
            int top = Math.max(0, (height - cropH) / 2);
            PlanarYUVLuminanceSource centerSrc = new PlanarYUVLuminanceSource(
                    yPlane, rowStride, height, left, top, cropW, cropH, false);
            String centerHit = decodeSingleSource(centerSrc, false);
            if (centerHit != null) {
                return centerHit;
            }
            PlanarYUVLuminanceSource fullSrc = new PlanarYUVLuminanceSource(
                    yPlane, rowStride, height, 0, 0, width, height, false);
            return decodeLuminanceWithFallbacks(fullSrc);
        } catch (Throwable ignored) {
            return null;
        }
    }

    @Nullable
    private static String decodeLuminanceWithFallbacks(@NonNull LuminanceSource source) {
        String hit = decodeSingleSource(source, false);
        if (hit != null) {
            return hit;
        }
        hit = decodeSingleSource(source, true);
        if (hit != null) {
            return hit;
        }
        LuminanceSource inverted = source.invert();
        hit = decodeSingleSource(inverted, false);
        if (hit != null) {
            return hit;
        }
        return decodeSingleSource(inverted, true);
    }

    @Nullable
    private static String decodeSingleSource(@NonNull LuminanceSource src, boolean globalHistogram) {
        MultiFormatReader reader = new MultiFormatReader();
        reader.setHints(DECODE_HINTS);
        try {
            BinaryBitmap bmp = new BinaryBitmap(globalHistogram
                    ? new GlobalHistogramBinarizer(src)
                    : new HybridBinarizer(src));
            Result res = reader.decodeWithState(bmp);
            String text = res != null && res.getText() != null ? res.getText().trim() : "";
            return text.isEmpty() ? null : text;
        } catch (NotFoundException e) {
            return null;
        } catch (Throwable t) {
            return null;
        } finally {
            reader.reset();
        }
    }

    @NonNull
    public static Bitmap encodeQrBitmap(@NonNull String content, int sizePx) throws WriterException {
        int dim = Math.max(128, sizePx);
        Map<EncodeHintType, Object> hints = new EnumMap<>(EncodeHintType.class);
        hints.put(EncodeHintType.CHARACTER_SET, "UTF-8");
        hints.put(EncodeHintType.MARGIN, 2);
        BitMatrix matrix = new QRCodeWriter().encode(content, BarcodeFormat.QR_CODE, dim, dim, hints);
        int w = matrix.getWidth();
        int h = matrix.getHeight();
        int[] pixels = new int[w * h];
        for (int y = 0; y < h; y++) {
            int rowOff = y * w;
            for (int x = 0; x < w; x++) {
                pixels[rowOff + x] = matrix.get(x, y) ? Color.BLACK : Color.WHITE;
            }
        }
        Bitmap bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        bitmap.setPixels(pixels, 0, w, 0, 0, w, h);
        return bitmap;
    }
}
