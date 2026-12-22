package com.limelight.vibe;

import android.graphics.Matrix;
import android.graphics.RectF;
import android.graphics.SurfaceTexture;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.util.Size;
import android.view.Surface;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

/**
 * Pure Camera2 preview geometry &amp; lens-selection helpers for {@link VibeQrScannerActivity}.
 * Computes isotropic, rotation-compensated {@link android.view.TextureView} matrices across
 * {@link Surface#ROTATION_0}, {@link Surface#ROTATION_90}, {@link Surface#ROTATION_180}, and
 * {@link Surface#ROTATION_270} for both phone (90/270° sensor) and tablet (0/180° sensor) cameras.
 */
public final class VibeCameraTransformHelper {

    private VibeCameraTransformHelper() {
    }

    @NonNull
    public static Matrix computeTextureMatrix(
            int viewWidth,
            int viewHeight,
            int previewBufWidth,
            int previewBufHeight,
            int sensorOrientationDeg,
            int displayRotation
    ) {
        Matrix matrix = new Matrix();
        if (viewWidth <= 0 || viewHeight <= 0 || previewBufWidth <= 0 || previewBufHeight <= 0) {
            return matrix;
        }
        boolean sensorSwappedAtRot0 = (sensorOrientationDeg == 90 || sensorOrientationDeg == 270);
        float natW = sensorSwappedAtRot0 ? previewBufHeight : previewBufWidth;
        float natH = sensorSwappedAtRot0 ? previewBufWidth : previewBufHeight;

        RectF viewRect = new RectF(0, 0, viewWidth, viewHeight);
        float centerX = viewRect.centerX();
        float centerY = viewRect.centerY();

        if (displayRotation == Surface.ROTATION_90 || displayRotation == Surface.ROTATION_270) {
            RectF bufferRect = new RectF(0, 0, natW, natH);
            bufferRect.offset(centerX - bufferRect.centerX(), centerY - bufferRect.centerY());
            matrix.setRectToRect(viewRect, bufferRect, Matrix.ScaleToFit.FILL);
            float scale = Math.max((float) viewHeight / natW, (float) viewWidth / natH);
            matrix.postScale(scale, scale, centerX, centerY);
            matrix.postRotate(90f * (displayRotation - 2), centerX, centerY);
        } else {
            float scale = Math.max((float) viewWidth / natW, (float) viewHeight / natH);
            float scaleX = (scale * natW) / viewWidth;
            float scaleY = (scale * natH) / viewHeight;
            matrix.postScale(scaleX, scaleY, centerX, centerY);
            if (displayRotation == Surface.ROTATION_180) {
                matrix.postRotate(180f, centerX, centerY);
            }
        }
        return matrix;
    }

    @NonNull
    public static Size chooseOptimalPreviewSize(@Nullable StreamConfigurationMap map) {
        if (map == null) {
            return new Size(1280, 720);
        }
        Size[] sizes = map.getOutputSizes(SurfaceTexture.class);
        if (sizes == null || sizes.length == 0) {
            return new Size(1280, 720);
        }
        Size best = null;
        int bestScore = Integer.MAX_VALUE;
        for (Size s : sizes) {
            int w = s.getWidth();
            int h = s.getHeight();
            if (w < 640 || h < 480 || w > 1920 || h > 1088) {
                continue;
            }
            int score = Math.abs(w - 1280) + Math.abs(h - 720);
            if (score < bestScore) {
                bestScore = score;
                best = s;
            }
        }
        return best != null ? best : sizes[0];
    }

    public static boolean canSwitchCameras(@Nullable CameraManager mgr) {
        if (mgr == null) {
            return false;
        }
        boolean hasFront = false;
        boolean hasBack = false;
        int count = 0;
        try {
            for (String cid : mgr.getCameraIdList()) {
                count++;
                Integer f = mgr.getCameraCharacteristics(cid).get(CameraCharacteristics.LENS_FACING);
                if (f != null && f == CameraCharacteristics.LENS_FACING_FRONT) hasFront = true;
                if (f != null && f == CameraCharacteristics.LENS_FACING_BACK) hasBack = true;
            }
        } catch (Exception ignored) {
        }
        return (hasFront && hasBack) || count >= 2;
    }

    @Nullable
    public static String selectCameraIdForFacing(@NonNull CameraManager mgr, int desiredFacing) throws Exception {
        String[] ids = mgr.getCameraIdList();
        String primaryId = (desiredFacing == CameraCharacteristics.LENS_FACING_FRONT) ? "1" : "0";
        for (String cid : ids) {
            if (primaryId.equals(cid)) {
                Integer facing = mgr.getCameraCharacteristics(cid).get(CameraCharacteristics.LENS_FACING);
                if (facing != null && facing == desiredFacing) {
                    return cid;
                }
            }
        }
        String fallbackId = null;
        for (String cid : ids) {
            Integer facing = mgr.getCameraCharacteristics(cid).get(CameraCharacteristics.LENS_FACING);
            if (facing != null && facing == desiredFacing) {
                return cid;
            }
            if (fallbackId == null) {
                fallbackId = cid;
            }
        }
        return fallbackId;
    }

    public static boolean supportsContinuousPictureAf(@NonNull CameraCharacteristics cc) {
        int[] afModes = cc.get(CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES);
        if (afModes != null) {
            for (int m : afModes) {
                if (m == CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE) {
                    return true;
                }
            }
        }
        return false;
    }
}
