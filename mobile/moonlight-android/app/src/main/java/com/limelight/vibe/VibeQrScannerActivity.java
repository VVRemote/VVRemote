package com.limelight.vibe;

import android.Manifest;
import android.app.Service;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.ImageFormat;
import android.graphics.SurfaceTexture;
import android.graphics.drawable.ColorDrawable;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCaptureSession;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CaptureRequest;
import android.hardware.camera2.params.OutputConfiguration;
import android.hardware.camera2.params.SessionConfiguration;
import android.hardware.display.DisplayManager;
import android.media.Image;
import android.media.ImageReader;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.util.Size;
import android.view.Display;
import android.view.LayoutInflater;
import android.view.Surface;
import android.view.TextureView;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.widget.EditText;
import android.widget.TextView;
import android.widget.Toast;

import androidx.activity.result.ActivityResult;
import androidx.activity.result.ActivityResultLauncher;
import androidx.activity.result.contract.ActivityResultContracts;
import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;
import androidx.core.content.ContextCompat;

import com.limelight.R;
import com.limelight.computers.ComputerManagerService;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.SafeServiceBinder;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.utils.UiHelper;

import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

/**
 * Unified VSP/1 QR Code Scanner + Local Gallery Image Decoder + Pairing Key Input activity.
 * Supports rotation-aware rear/front Camera2 viewfinder scanning (instant release on exit),
 * local screenshot/photo selection, and direct {@code vsp://pair?...} pairing key submission.
 */
public class VibeQrScannerActivity extends AppCompatActivity {

    private static final int REQ_CAMERA_PERM = 4801;
    private final ActivityResultLauncher<Intent> imagePicker = registerForActivityResult(
            new ActivityResultContracts.StartActivityForResult(), this::onImagePicked);

    private final Object cameraLock = new Object();
    private TextureView previewTexture;
    private TextView statusHintView;
    @Nullable private View switchCameraBtn;
    @Nullable private HandlerThread cameraThread;
    @Nullable private Handler cameraHandler;
    @Nullable private CameraDevice cameraDevice;
    @Nullable private CameraCaptureSession captureSession;
    @Nullable private Surface previewSurface;
    @Nullable private ImageReader imageReader;
    @Nullable private DisplayManager.DisplayListener displayListener;

    private boolean cameraOpening = false;
    private int cameraOpenGeneration = 0;
    private volatile boolean isActivityActive = false;
    private int preferredLensFacing = CameraCharacteristics.LENS_FACING_BACK;
    private int activeLensFacing = CameraCharacteristics.LENS_FACING_BACK;
    private boolean supportsContinuousAf = true;
    private int sensorOrientationDeg = 90;
    private int previewBufWidth = 1280;
    private int previewBufHeight = 720;

    private final AtomicBoolean enrollmentInFlight = new AtomicBoolean(false);
    private int pendingPairError;
    private volatile ComputerManagerService.ComputerManagerBinder managerBinder;
    private final SafeServiceBinder<ComputerManagerService.ComputerManagerBinder> serviceBinder =
            new SafeServiceBinder<>(
                    ComputerManagerService.ComputerManagerBinder.class,
                    "VibeQrScannerActivity->ComputerManagerService",
                    new SafeServiceBinder.Listener<ComputerManagerService.ComputerManagerBinder>() {
                        @Override
                        public void onConnected(ComputerManagerService.ComputerManagerBinder binder) {
                            managerBinder = binder;
                        }

                        @Override
                        public void onDisconnected() {
                            managerBinder = null;
                        }
                    }
            );

    @Override
    protected void onCreate(@Nullable Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        UiHelper.setLocale(this);
        setContentView(R.layout.activity_vibe_qr_scanner);
        UiHelper.notifyNewRootView(this);

        serviceBinder.bind(this, new Intent(this, ComputerManagerService.class), Service.BIND_AUTO_CREATE);

        previewTexture = findViewById(R.id.vibeQrPreviewTexture);
        statusHintView = findViewById(R.id.vibeQrStatusHint);
        switchCameraBtn = findViewById(R.id.vibeQrSwitchCameraBtn);
        findViewById(R.id.vibeQrBackBtn).setOnClickListener(v -> finish());
        findViewById(R.id.vibeQrPickImageBtn).setOnClickListener(v -> launchLocalImagePicker());
        findViewById(R.id.vibeQrInputKeyBtn).setOnClickListener(v -> showManualKeyDialog());
        if (switchCameraBtn != null) {
            switchCameraBtn.setOnClickListener(v -> toggleCameraFacing());
            updateSwitchCameraVisibility();
        }
        previewTexture.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
            if ((r - l) != (or - ol) || (b - t) != (ob - ot)) {
                configureTextureTransform(r - l, b - t);
            }
        });

        previewTexture.setSurfaceTextureListener(new TextureView.SurfaceTextureListener() {
            @Override
            public void onSurfaceTextureAvailable(@NonNull SurfaceTexture surface, int width, int height) {
                configureTextureTransform(width, height);
                tryStartCameraPreview();
            }

            @Override
            public void onSurfaceTextureSizeChanged(@NonNull SurfaceTexture surface, int width, int height) {
                configureTextureTransform(width, height);
            }

            @Override
            public boolean onSurfaceTextureDestroyed(@NonNull SurfaceTexture surface) {
                closeCameraQuietly();
                return true;
            }

            @Override
            public void onSurfaceTextureUpdated(@NonNull SurfaceTexture surface) {
            }
        });

        DisplayManager dm = (DisplayManager) getSystemService(Context.DISPLAY_SERVICE);
        if (dm != null) {
            displayListener = new DisplayManager.DisplayListener() {
                @Override
                public void onDisplayAdded(int displayId) {
                }

                @Override
                public void onDisplayRemoved(int displayId) {
                }

                @Override
                public void onDisplayChanged(int displayId) {
                    if (previewTexture != null && previewTexture.isAvailable()) {
                        configureTextureTransform(previewTexture.getWidth(), previewTexture.getHeight());
                    }
                }
            };
            dm.registerDisplayListener(displayListener, null);
        }
    }

    @Override
    public void onConfigurationChanged(@NonNull Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (previewTexture != null && previewTexture.isAvailable()) {
            previewTexture.post(() -> configureTextureTransform(previewTexture.getWidth(), previewTexture.getHeight()));
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        isActivityActive = true;
        if (pendingPairError != 0) {
            showEnrollmentFailure(pendingPairError);
            return;
        }
        startCameraBackgroundThread();
        if (previewTexture != null && previewTexture.isAvailable()) {
            configureTextureTransform(previewTexture.getWidth(), previewTexture.getHeight());
            tryStartCameraPreview();
        } else {
            ensureCameraPermissionIfNeeded();
        }
    }

    @Override
    protected void onPause() {
        isActivityActive = false;
        closeCameraQuietly();
        stopCameraBackgroundThread();
        super.onPause();
    }

    @Override
    public void finish() {
        isActivityActive = false;
        closeCameraQuietly();
        stopCameraBackgroundThread();
        super.finish();
    }

    @Override
    protected void onDestroy() {
        isActivityActive = false;
        closeCameraQuietly();
        stopCameraBackgroundThread();
        DisplayManager dm = (DisplayManager) getSystemService(Context.DISPLAY_SERVICE);
        if (dm != null && displayListener != null) {
            dm.unregisterDisplayListener(displayListener);
            displayListener = null;
        }
        serviceBinder.unbind(this);
        managerBinder = null;
        super.onDestroy();
    }

    private void ensureCameraPermissionIfNeeded() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                && checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[]{Manifest.permission.CAMERA}, REQ_CAMERA_PERM);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, @NonNull String[] permissions, @NonNull int[] grantResults) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
        if (requestCode == REQ_CAMERA_PERM) {
            if (grantResults.length > 0 && grantResults[0] == PackageManager.PERMISSION_GRANTED) {
                tryStartCameraPreview();
            } else if (statusHintView != null) {
                statusHintView.setText(R.string.vibe_qr_no_camera);
            }
        }
    }

    private void launchLocalImagePicker() {
        Intent pick = new Intent(Intent.ACTION_GET_CONTENT);
        pick.setType("image/*");
        pick.addCategory(Intent.CATEGORY_OPENABLE);
        try {
            imagePicker.launch(Intent.createChooser(pick, getString(R.string.vibe_qr_pick_image)));
        } catch (Exception e) {
            Toast.makeText(this, e.getMessage(), Toast.LENGTH_SHORT).show();
        }
    }

    private void onImagePicked(ActivityResult result) {
        Intent data = result.getData();
        if (result.getResultCode() == RESULT_OK && data != null && data.getData() != null) {
            final Uri imageUri = data.getData();
            new Thread(() -> {
                String decoded = VibeQrDecoder.decodeUri(VibeQrScannerActivity.this, imageUri);
                runOnUiThread(() -> {
                    if (decoded == null || !decoded.trim().toLowerCase().startsWith("vsp://")) {
                        Toast.makeText(VibeQrScannerActivity.this, R.string.vibe_qr_decode_fail, Toast.LENGTH_LONG).show();
                    } else {
                        handleRecognizedEnrollmentKey(decoded.trim());
                    }
                });
            }, "Vsp-QrGalleryDecode").start();
        }
    }

    private void showManualKeyDialog() {
        if (isFinishing() || isDestroyed()) {
            return;
        }
        View root = LayoutInflater.from(this).inflate(R.layout.dialog_vibe_otp_pair, null, false);
        final EditText keyInput = root.findViewById(R.id.vibeOtpPinInput);
        String clipCandidate = readVspKeyFromClipboard();
        if (clipCandidate != null) {
            keyInput.setText(clipCandidate);
            keyInput.setSelection(clipCandidate.length());
        }

        final AlertDialog dialog = com.limelight.utils.VibeDialogs.builder(this)
                .setView(root)
                .setCancelable(true)
                .create();

        root.findViewById(R.id.vibeOtpCloseBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.vibeOtpCancelBtn).setOnClickListener(v -> dialog.dismiss());
        root.findViewById(R.id.vibeOtpConfirmBtn).setOnClickListener(v -> {
            String raw = keyInput.getText() != null ? keyInput.getText().toString().trim() : "";
            if (!raw.toLowerCase().startsWith("vsp://")) {
                Toast.makeText(this, R.string.vibe_pair_invalid_input, Toast.LENGTH_SHORT).show();
                return;
            }
            dialog.dismiss();
            handleRecognizedEnrollmentKey(raw);
        });

        dialog.show();
        Window window = dialog.getWindow();
        if (window != null) {
            window.setBackgroundDrawable(new ColorDrawable(Color.TRANSPARENT));
            window.clearFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                    | WindowManager.LayoutParams.FLAG_ALT_FOCUSABLE_IM);
            window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE);
            int screenW = getResources().getDisplayMetrics().widthPixels;
            int targetW = Math.min(screenW - Math.round(UiHelper.dpToPx(this, 28f)),
                    Math.round(UiHelper.dpToPx(this, 400f)));
            window.setLayout(Math.max(280, targetW), ViewGroup.LayoutParams.WRAP_CONTENT);
        }
        keyInput.requestFocus();
    }

    @Nullable
    private String readVspKeyFromClipboard() {
        try {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null && cm.hasPrimaryClip()) {
                ClipData clip = cm.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0 && clip.getItemAt(0).getText() != null) {
                    String text = clip.getItemAt(0).getText().toString().trim();
                    if (text.toLowerCase().startsWith("vsp://pair")) {
                        return text;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        return null;
    }

    void handleRecognizedEnrollmentKey(@NonNull final String enrollmentUri) {
        if (isFinishing() || isDestroyed() || !enrollmentInFlight.compareAndSet(false, true)) {
            return;
        }
        closeCameraQuietly();
        final VibeProgressDialog spinner = VibeProgressDialog.show(
                this,
                getString(R.string.pair_pairing_title),
                getString(R.string.pairing),
                false);
        new Thread(() -> {
            int error = 0;
            try {
                ComputerDetails paired = VibeHostDiscoveryBridge.enrollUriAndBuildComputer(
                        VibeQrScannerActivity.this, enrollmentUri);
                ComputerManagerService.ComputerManagerBinder binder = managerBinder;
                for (int wait = 0; binder == null && wait < 8; wait++) {
                    Thread.sleep(50L);
                    binder = managerBinder;
                }
                if (binder != null) {
                    binder.upsertPairedVspComputer(paired);
                } else {
                    new com.limelight.computers.ComputerDatabaseManager(VibeQrScannerActivity.this)
                            .updateComputer(paired);
                }
            } catch (Exception e) {
                error = EnrollmentFailure.messageFor(e);
            }
            final int finalError = error;
            runOnUiThread(() -> {
                spinner.dismiss();
                if (isFinishing() || isDestroyed()) return;
                if (finalError == 0) {
                    Toast.makeText(VibeQrScannerActivity.this, R.string.vibe_pair_success, Toast.LENGTH_SHORT).show();
                    setResult(RESULT_OK);
                    finish();
                } else {
                    pendingPairError = finalError;
                    if (isActivityActive) showEnrollmentFailure(finalError);
                }
            });
        }, "Vsp-QrEnroll").start();
    }

    private void showEnrollmentFailure(int error) {
        // Keep the admission gate closed until an explicit action. Queued
        // frames from the same camera image must not resubmit a credential.
        pendingPairError = 0;
        com.limelight.utils.VibeDialogs.builder(this)
                .setTitle(R.string.pair_fail)
                .setMessage(error)
                .setNegativeButton(R.string.cancel, (d, w) -> finish())
                .setOnCancelListener(d -> finish())
                .setPositiveButton(R.string.vv_pair_scan_again, (d, w) -> {
                    if (!isActivityActive || isFinishing()) return;
                    enrollmentInFlight.set(false);
                    startCameraBackgroundThread();
                    tryStartCameraPreview();
                })
                .show();
    }

    private void startCameraBackgroundThread() {
        synchronized (cameraLock) {
            if (cameraThread != null) {
                return;
            }
            cameraThread = new HandlerThread("Vsp-QrCamera2");
            cameraThread.start();
            cameraHandler = new Handler(cameraThread.getLooper());
        }
    }

    private void stopCameraBackgroundThread() {
        HandlerThread threadToJoin;
        synchronized (cameraLock) {
            threadToJoin = cameraThread;
            cameraThread = null;
            cameraHandler = null;
        }
        if (threadToJoin != null) {
            threadToJoin.quitSafely();
            try {
                threadToJoin.join(250L);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
    }

    private int getCurrentDisplayRotation() {
        // Use the view's own display, including when restored on a secondary screen.
        Display display = previewTexture != null ? previewTexture.getDisplay() : null;
        if (display == null) display = ContextCompat.getDisplayOrDefault(this);
        return display != null ? display.getRotation() : Surface.ROTATION_0;
    }

    private void configureTextureTransform(int viewWidth, int viewHeight) {
        if (previewTexture == null || viewWidth <= 0 || viewHeight <= 0) {
            return;
        }
        int bufW;
        int bufH;
        int sensorDeg;
        synchronized (cameraLock) {
            bufW = previewBufWidth;
            bufH = previewBufHeight;
            sensorDeg = sensorOrientationDeg;
        }
        previewTexture.setTransform(VibeCameraTransformHelper.computeTextureMatrix(
                viewWidth, viewHeight, bufW, bufH, sensorDeg, getCurrentDisplayRotation()));
    }

    private void updateSwitchCameraVisibility() {
        if (switchCameraBtn == null) return;
        CameraManager mgr = (CameraManager) getSystemService(Context.CAMERA_SERVICE);
        switchCameraBtn.setVisibility(VibeCameraTransformHelper.canSwitchCameras(mgr) ? View.VISIBLE : View.GONE);
    }

    private void toggleCameraFacing() {
        if (!isActivityActive || enrollmentInFlight.get()) return;
        synchronized (cameraLock) {
            preferredLensFacing = (activeLensFacing == CameraCharacteristics.LENS_FACING_FRONT)
                    ? CameraCharacteristics.LENS_FACING_BACK
                    : CameraCharacteristics.LENS_FACING_FRONT;
        }
        closeCameraQuietly();
        tryStartCameraPreview();
    }

    private void tryStartCameraPreview() {
        if (!isActivityActive || enrollmentInFlight.get() || previewTexture == null || !previewTexture.isAvailable()) {
            return;
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                && checkSelfPermission(Manifest.permission.CAMERA) != PackageManager.PERMISSION_GRANTED) {
            ensureCameraPermissionIfNeeded();
            return;
        }
        CameraManager mgr = (CameraManager) getSystemService(Context.CAMERA_SERVICE);
        if (mgr == null) {
            if (statusHintView != null) statusHintView.setText(R.string.vibe_qr_no_camera);
            return;
        }

        Handler handler;
        int desiredFacing;
        final int openGen;
        synchronized (cameraLock) {
            if (cameraDevice != null || cameraOpening) {
                return;
            }
            if (cameraHandler == null) {
                startCameraBackgroundThread();
            }
            handler = cameraHandler;
            desiredFacing = preferredLensFacing;
            cameraOpening = true;
            openGen = ++cameraOpenGeneration;
        }

        try {
            String chosenId = VibeCameraTransformHelper.selectCameraIdForFacing(mgr, desiredFacing);
            if (chosenId == null) {
                synchronized (cameraLock) { cameraOpening = false; }
                if (statusHintView != null) statusHintView.setText(R.string.vibe_qr_no_camera);
                return;
            }
            CameraCharacteristics cc = mgr.getCameraCharacteristics(chosenId);
            Integer sensorRot = cc.get(CameraCharacteristics.SENSOR_ORIENTATION);
            Integer actualFacing = cc.get(CameraCharacteristics.LENS_FACING);
            boolean afContinuous = VibeCameraTransformHelper.supportsContinuousPictureAf(cc);
            Size chosenSize = VibeCameraTransformHelper.chooseOptimalPreviewSize(
                    cc.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP));

            ImageReader reader = ImageReader.newInstance(
                    chosenSize.getWidth(), chosenSize.getHeight(), ImageFormat.YUV_420_888, 2);
            reader.setOnImageAvailableListener(this::onCameraFrameAvailable, handler);
            synchronized (cameraLock) {
                activeLensFacing = actualFacing != null ? actualFacing : desiredFacing;
                supportsContinuousAf = afContinuous;
                sensorOrientationDeg = sensorRot != null ? sensorRot : 90;
                previewBufWidth = chosenSize.getWidth();
                previewBufHeight = chosenSize.getHeight();
                imageReader = reader;
            }
            runOnUiThread(() -> {
                if (previewTexture != null && previewTexture.isAvailable()) {
                    configureTextureTransform(previewTexture.getWidth(), previewTexture.getHeight());
                }
            });

            mgr.openCamera(chosenId, new CameraDevice.StateCallback() {
                @Override
                public void onOpened(@NonNull CameraDevice camera) {
                    boolean staleGen;
                    boolean shouldAbortAll;
                    synchronized (cameraLock) {
                        staleGen = (openGen != cameraOpenGeneration);
                        if (!staleGen) {
                            cameraOpening = false;
                        }
                        shouldAbortAll = !staleGen && (!isActivityActive || enrollmentInFlight.get());
                        if (!staleGen && !shouldAbortAll) {
                            cameraDevice = camera;
                        }
                    }
                    if (staleGen || shouldAbortAll) {
                        try { camera.close(); } catch (Exception ignored) {}
                        if (shouldAbortAll) closeCameraQuietly();
                        return;
                    }
                    createPreviewSession(camera);
                }

                @Override
                public void onDisconnected(@NonNull CameraDevice camera) {
                    synchronized (cameraLock) {
                        if (openGen == cameraOpenGeneration) cameraOpening = false;
                        if (cameraDevice == camera) cameraDevice = null;
                    }
                    try { camera.close(); } catch (Exception ignored) {}
                }

                @Override
                public void onError(@NonNull CameraDevice camera, int error) {
                    synchronized (cameraLock) {
                        if (openGen == cameraOpenGeneration) cameraOpening = false;
                        if (cameraDevice == camera) cameraDevice = null;
                    }
                    try { camera.close(); } catch (Exception ignored) {}
                    if (openGen == cameraOpenGeneration) {
                        runOnUiThread(() -> {
                            if (statusHintView != null) statusHintView.setText(R.string.vibe_qr_no_camera);
                        });
                    }
                }
            }, handler);
        } catch (Exception e) {
            synchronized (cameraLock) { cameraOpening = false; }
            closeCameraQuietly();
            if (statusHintView != null) statusHintView.setText(R.string.vibe_qr_no_camera);
        }
    }

    private void createPreviewSession(@NonNull CameraDevice camera) {
        try {
            SurfaceTexture texture = previewTexture != null ? previewTexture.getSurfaceTexture() : null;
            ImageReader reader;
            int bufW;
            int bufH;
            boolean afContinuous;
            Handler handler;
            synchronized (cameraLock) {
                if (!isActivityActive || cameraDevice != camera) {
                    return;
                }
                reader = imageReader;
                bufW = previewBufWidth;
                bufH = previewBufHeight;
                afContinuous = supportsContinuousAf;
                handler = cameraHandler;
            }
            if (texture == null || reader == null || handler == null) {
                return;
            }
            texture.setDefaultBufferSize(bufW, bufH);
            final Surface pSurface = new Surface(texture);
            synchronized (cameraLock) {
                if (previewSurface != null) {
                    try { previewSurface.release(); } catch (Exception ignored) {}
                }
                previewSurface = pSurface;
            }
            final Surface analysisSurface = reader.getSurface();
            final CaptureRequest.Builder reqBuilder = camera.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
            reqBuilder.addTarget(pSurface);
            reqBuilder.addTarget(analysisSurface);
            if (afContinuous) {
                reqBuilder.set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE);
            }

            openCaptureSession(camera, pSurface, analysisSurface,
                    new CameraCaptureSession.StateCallback() {
                        @Override
                        public void onConfigured(@NonNull CameraCaptureSession session) {
                            Handler h;
                            synchronized (cameraLock) {
                                if (!isActivityActive || cameraDevice != camera) {
                                    try { session.close(); } catch (Exception ignored) {}
                                    return;
                                }
                                captureSession = session;
                                h = cameraHandler;
                            }
                            try {
                                session.setRepeatingRequest(reqBuilder.build(), null, h);
                            } catch (Exception ignored) {
                            }
                        }

                        @Override
                        public void onConfigureFailed(@NonNull CameraCaptureSession session) {
                        }
                    }, handler);
        } catch (Exception ignored) {
        }
    }

    private static void openCaptureSession(CameraDevice camera, Surface preview, Surface analysis,
            CameraCaptureSession.StateCallback callback, Handler handler) throws CameraAccessException {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            camera.createCaptureSession(new SessionConfiguration(SessionConfiguration.SESSION_REGULAR,
                    Arrays.asList(new OutputConfiguration(preview), new OutputConfiguration(analysis)),
                    handler::post, callback));
        } else {
            // SessionConfiguration was added in API 28.
            camera.createCaptureSession(Arrays.asList(preview, analysis), callback, handler);
        }
    }

    private void onCameraFrameAvailable(@NonNull ImageReader reader) {
        try (Image image = reader.acquireLatestImage()) {
            if (image == null || !isActivityActive || enrollmentInFlight.get()) {
                return;
            }
            Image.Plane yPlane = image.getPlanes()[0];
            ByteBuffer buf = yPlane.getBuffer();
            byte[] yBytes = new byte[buf.remaining()];
            buf.get(yBytes);
            String hit = VibeQrDecoder.decodeYuv420Frame(
                    yBytes, yPlane.getRowStride(), image.getWidth(), image.getHeight());
            if (hit != null && hit.trim().toLowerCase().startsWith("vsp://")) {
                final String uri = hit.trim();
                runOnUiThread(() -> handleRecognizedEnrollmentKey(uri));
            }
        } catch (Throwable ignored) {
        }
    }

    private void closeCameraQuietly() {
        CameraCaptureSession sessionToClose;
        CameraDevice deviceToClose;
        Surface surfaceToRelease;
        ImageReader readerToClose;
        synchronized (cameraLock) {
            cameraOpening = false;
            cameraOpenGeneration++;
            sessionToClose = captureSession;
            captureSession = null;
            deviceToClose = cameraDevice;
            cameraDevice = null;
            surfaceToRelease = previewSurface;
            previewSurface = null;
            readerToClose = imageReader;
            imageReader = null;
        }
        if (readerToClose != null) {
            try { readerToClose.setOnImageAvailableListener(null, null); } catch (Exception ignored) {}
        }
        if (sessionToClose != null) {
            try { sessionToClose.stopRepeating(); } catch (Exception ignored) {}
            try { sessionToClose.close(); } catch (Exception ignored) {}
        }
        if (deviceToClose != null) {
            try { deviceToClose.close(); } catch (Exception ignored) {}
        }
        if (surfaceToRelease != null) {
            try { surfaceToRelease.release(); } catch (Exception ignored) {}
        }
        if (readerToClose != null) {
            try { readerToClose.close(); } catch (Exception ignored) {}
        }
    }
}
