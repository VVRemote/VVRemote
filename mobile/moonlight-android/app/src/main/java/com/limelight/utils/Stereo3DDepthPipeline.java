package com.limelight.utils;

import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.opengl.GLES20;

import com.limelight.LimeLog;

import org.opencv.core.Core;
import org.opencv.core.CvType;
import org.opencv.core.Mat;
import org.opencv.core.MatOfFloat;
import org.opencv.core.MatOfInt;
import org.opencv.core.Scalar;
import android.opengl.GLES30;
import org.opencv.imgproc.Imgproc;
import org.tensorflow.lite.Interpreter;
import org.tensorflow.lite.gpu.GpuDelegate;
import org.tensorflow.lite.gpu.GpuDelegateFactory;
import org.tensorflow.lite.nnapi.NnApiDelegate;

import java.io.FileInputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.MappedByteBuffer;
import java.nio.channels.FileChannel;
import java.util.Arrays;
import java.util.Collections;

/**
 * Extracted OpenGL ES texture/shader/FBO builders and OpenCV depth-map post-processing
 * helpers for {@link Stereo3DRenderer}.
 */
final class Stereo3DDepthPipeline {

    static final int GL_TEXTURE_EXTERNAL_OES = 0x8D65;
    private static final double MAX_SMOOTHING_FACTOR = 1.0;
    private static final double MIN_SMOOTHING_FACTOR = 0.005;

    private Stereo3DDepthPipeline() {
    }

    static ByteBuffer createFlatDepthMap(int width, int height) {
        int mapSize = width * height;
        byte[] flatData = new byte[mapSize];
        Arrays.fill(flatData, (byte) 128);
        ByteBuffer flatMap = ByteBuffer.allocateDirect(mapSize).order(ByteOrder.nativeOrder());
        flatMap.put(flatData);
        flatMap.rewind();
        return flatMap;
    }

    static MappedByteBuffer loadModelFile(Context context, String modelPath) throws IOException {
        try (AssetFileDescriptor fd = context.getAssets().openFd(modelPath);
             FileInputStream is = new FileInputStream(fd.getFileDescriptor())) {
            FileChannel ch = is.getChannel();
            return ch.map(FileChannel.MapMode.READ_ONLY, fd.getStartOffset(), fd.getDeclaredLength());
        }
    }

    static int createExternalOESTexture() {
        int[] textures = new int[1];
        GLES20.glGenTextures(1, textures, 0);
        int textureId = textures[0];
        GLES20.glBindTexture(GL_TEXTURE_EXTERNAL_OES, textureId);
        GLES20.glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR);
        return textureId;
    }

    static int createLuminanceTexture(int width, int height) {
        int[] textures = new int[1];
        GLES20.glGenTextures(1, textures, 0);
        int textureId = textures[0];
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, textureId);
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_LUMINANCE, width, height, 0,
                GLES20.GL_LUMINANCE, GLES20.GL_UNSIGNED_BYTE, null);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR);
        return textureId;
    }

    static int createRgbaTexture(int width, int height) {
        int[] textures = new int[1];
        GLES20.glGenTextures(1, textures, 0);
        int textureId = textures[0];
        GLES20.glBindTexture(GLES20.GL_TEXTURE_2D, textureId);
        GLES20.glTexImage2D(GLES20.GL_TEXTURE_2D, 0, GLES20.GL_RGBA, width, height, 0,
                GLES20.GL_RGBA, GLES20.GL_UNSIGNED_BYTE, null);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_S, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_WRAP_T, GLES20.GL_CLAMP_TO_EDGE);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MIN_FILTER, GLES20.GL_LINEAR);
        GLES20.glTexParameteri(GLES20.GL_TEXTURE_2D, GLES20.GL_TEXTURE_MAG_FILTER, GLES20.GL_LINEAR);
        return textureId;
    }

    static int createColorFramebufferForTexture(int textureId, String label) {
        int[] fbos = new int[1];
        GLES20.glGenFramebuffers(1, fbos, 0);
        int fboHandle = fbos[0];
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, fboHandle);
        GLES20.glFramebufferTexture2D(GLES20.GL_FRAMEBUFFER, GLES20.GL_COLOR_ATTACHMENT0,
                GLES20.GL_TEXTURE_2D, textureId, 0);
        if (GLES20.glCheckFramebufferStatus(GLES20.GL_FRAMEBUFFER) != GLES20.GL_FRAMEBUFFER_COMPLETE) {
            LimeLog.warning(label + " Framebuffer is not complete.");
        }
        GLES20.glBindFramebuffer(GLES20.GL_FRAMEBUFFER, 0);
        return fboHandle;
    }

    static int createProgram(String vertex, String fragment) {
        int vertexShader = loadShader(GLES20.GL_VERTEX_SHADER, vertex);
        if (vertexShader == 0) {
            return 0;
        }
        int fragmentShader = loadShader(GLES20.GL_FRAGMENT_SHADER, fragment);
        if (fragmentShader == 0) {
            return 0;
        }
        int program = GLES20.glCreateProgram();
        if (program != 0) {
            GLES20.glAttachShader(program, vertexShader);
            GLES20.glAttachShader(program, fragmentShader);
            GLES20.glLinkProgram(program);
            int[] linkStatus = new int[1];
            GLES20.glGetProgramiv(program, GLES20.GL_LINK_STATUS, linkStatus, 0);
            if (linkStatus[0] != GLES20.GL_TRUE) {
                LimeLog.severe("Could not link program: " + GLES20.glGetProgramInfoLog(program));
                GLES20.glDeleteProgram(program);
                program = 0;
            }
        }
        return program;
    }

    private static int loadShader(int type, String shaderCode) {
        int shader = GLES20.glCreateShader(type);
        GLES20.glShaderSource(shader, shaderCode);
        GLES20.glCompileShader(shader);
        int[] compiled = new int[1];
        GLES20.glGetShaderiv(shader, GLES20.GL_COMPILE_STATUS, compiled, 0);
        if (compiled[0] == 0) {
            LimeLog.severe("Could not compile shader " + type + ": " + GLES20.glGetShaderInfoLog(shader));
            GLES20.glDeleteShader(shader);
            return 0;
        }
        return shader;
    }

    static void convertRgbaToRgb(ByteBuffer rgbaBuffer, ByteBuffer rgbBuffer, int width, int height) {
        Mat rgbaMat = null;
        Mat rgbMat = null;
        try {
            rgbaMat = new Mat(height, width, CvType.CV_8UC4, rgbaBuffer);
            rgbMat = new Mat(height, width, CvType.CV_8UC3, rgbBuffer);
            Imgproc.cvtColor(rgbaMat, rgbMat, Imgproc.COLOR_RGBA2RGB);
        } finally {
            if (rgbaMat != null) rgbaMat.release();
            if (rgbMat != null) rgbMat.release();
        }
    }

    static double calculateAverageDifferenceOCV(ByteBuffer buffer1, ByteBuffer buffer2, int width, int height) {
        if (buffer1 == null || buffer2 == null) {
            return 1;
        }
        Mat mat1 = null;
        Mat mat2 = null;
        Mat diffMat = null;
        try {
            mat1 = new Mat(height, width, CvType.CV_8UC1, buffer1);
            mat2 = new Mat(height, width, CvType.CV_8UC1, buffer2);
            diffMat = new Mat();
            Core.absdiff(mat1, mat2, diffMat);
            Scalar meanDifference = Core.mean(diffMat);
            return meanDifference.val[0] / 255.0;
        } finally {
            if (mat1 != null) mat1.release();
            if (mat2 != null) mat2.release();
            if (diffMat != null) diffMat.release();
        }
    }

    static double hasFrameChangedSignificantlyOCV(
            ByteBuffer newPixelBuffer,
            ByteBuffer oldPixelBuffer,
            int width,
            int height
    ) {
        if (newPixelBuffer == null || oldPixelBuffer == null
                || newPixelBuffer.capacity() != oldPixelBuffer.capacity()) {
            return 1.0;
        }

        Mat mat1 = null;
        Mat mat2 = null;
        Mat gray1 = null;
        Mat gray2 = null;
        Mat edges1 = null;
        Mat edges2 = null;
        Mat histGray1 = null;
        Mat histGray2 = null;
        Mat histEdge1 = null;
        Mat histEdge2 = null;

        try {
            mat1 = new Mat(height, width, CvType.CV_8UC4, newPixelBuffer);
            mat2 = new Mat(height, width, CvType.CV_8UC4, oldPixelBuffer);

            gray1 = new Mat();
            gray2 = new Mat();
            Imgproc.cvtColor(mat1, gray1, Imgproc.COLOR_RGBA2GRAY);
            Imgproc.cvtColor(mat2, gray2, Imgproc.COLOR_RGBA2GRAY);

            edges1 = new Mat();
            edges2 = new Mat();
            Mat gradX1 = new Mat();
            Mat gradY1 = new Mat();
            Mat gradX2 = new Mat();
            Mat gradY2 = new Mat();
            Imgproc.Sobel(gray1, gradX1, CvType.CV_16S, 1, 0);
            Imgproc.Sobel(gray1, gradY1, CvType.CV_16S, 0, 1);
            Core.convertScaleAbs(gradX1, gradX1);
            Core.convertScaleAbs(gradY1, gradY1);
            Core.addWeighted(gradX1, 0.5, gradY1, 0.5, 0, edges1);

            Imgproc.Sobel(gray2, gradX2, CvType.CV_16S, 1, 0);
            Imgproc.Sobel(gray2, gradY2, CvType.CV_16S, 0, 1);
            Core.convertScaleAbs(gradX2, gradX2);
            Core.convertScaleAbs(gradY2, gradY2);
            Core.addWeighted(gradX2, 0.5, gradY2, 0.5, 0, edges2);

            gradX1.release();
            gradY1.release();
            gradX2.release();
            gradY2.release();

            histGray1 = new Mat();
            histGray2 = new Mat();
            Imgproc.calcHist(Collections.singletonList(gray1), new MatOfInt(0), new Mat(), histGray1, new MatOfInt(256), new MatOfFloat(0f, 256f));
            Imgproc.calcHist(Collections.singletonList(gray2), new MatOfInt(0), new Mat(), histGray2, new MatOfInt(256), new MatOfFloat(0f, 256f));

            histEdge1 = new Mat();
            histEdge2 = new Mat();
            Imgproc.calcHist(Collections.singletonList(edges1), new MatOfInt(0), new Mat(), histEdge1, new MatOfInt(256), new MatOfFloat(0f, 256f));
            Imgproc.calcHist(Collections.singletonList(edges2), new MatOfInt(0), new Mat(), histEdge2, new MatOfInt(256), new MatOfFloat(0f, 256f));

            double grayDiff = 1.0 - Imgproc.compareHist(histGray1, histGray2, Imgproc.HISTCMP_CORREL);
            double edgeDiff = 1.0 - Imgproc.compareHist(histEdge1, histEdge2, Imgproc.HISTCMP_CORREL);
            return 0.5 * grayDiff + 0.5 * edgeDiff;
        } finally {
            if (mat1 != null) mat1.release();
            if (mat2 != null) mat2.release();
            if (gray1 != null) gray1.release();
            if (gray2 != null) gray2.release();
            if (edges1 != null) edges1.release();
            if (edges2 != null) edges2.release();
            if (histGray1 != null) histGray1.release();
            if (histGray2 != null) histGray2.release();
            if (histEdge1 != null) histEdge1.release();
            if (histEdge2 != null) histEdge2.release();
        }
    }

    static double hasSceneChangedFast(ByteBuffer currentFrame, ByteBuffer previousFrame, int modelInputWidth) {
        if (currentFrame == null || previousFrame == null
                || currentFrame.capacity() != previousFrame.capacity()) {
            return 0.0;
        }
        currentFrame.rewind();
        previousFrame.rewind();

        long totalDifference = 0;
        int pixelsSampled = 0;
        final int pixelStride = 4;
        final int sampleStride = pixelStride * 32;
        final int rowStride = modelInputWidth * pixelStride * 32;

        for (int row = 0; row < currentFrame.capacity(); row += rowStride) {
            for (int col = 0; col < modelInputWidth * pixelStride; col += sampleStride) {
                int index = row + col;
                if (index + 2 >= currentFrame.capacity()) {
                    break;
                }
                totalDifference += Math.abs((currentFrame.get(index) & 0xFF) - (previousFrame.get(index) & 0xFF));
                totalDifference += Math.abs((currentFrame.get(index + 1) & 0xFF) - (previousFrame.get(index + 1) & 0xFF));
                totalDifference += Math.abs((currentFrame.get(index + 2) & 0xFF) - (previousFrame.get(index + 2) & 0xFF));
                pixelsSampled++;
            }
        }
        return pixelsSampled == 0 ? 0.0 : ((double) totalDifference / pixelsSampled);
    }

    static Mat smoothDepthFrame(
            ByteBuffer rawDepthBuffer,
            Mat previousSmoothedMat,
            byte[] processedDataScratch,
            double imageDifferenceScaled,
            float currentThreeDFps,
            int width,
            int height
    ) {
        Mat rawMat = null;
        Mat processedMat = null;
        try {
            rawMat = new Mat(height, width, CvType.CV_8UC1, rawDepthBuffer);
            processedMat = new Mat();
            Core.normalize(rawMat, processedMat, 0, 255, Core.NORM_MINMAX);

            Mat smoothed = previousSmoothedMat != null ? previousSmoothedMat : processedMat.clone();
            double denom = Math.max(1.0, currentThreeDFps * 3.0);
            double smoothing = Math.max(MIN_SMOOTHING_FACTOR,
                    Math.min(MAX_SMOOTHING_FACTOR, (imageDifferenceScaled * 10.0) / denom));

            Mat diff = new Mat();
            Core.absdiff(processedMat, smoothed, diff);
            Core.MinMaxLocResult mmr = Core.minMaxLoc(diff);
            double thresholdValue = Math.max(1.0, mmr.maxVal * (1.0 - smoothing) * 0.1);
            Mat validMask = new Mat();
            Imgproc.threshold(diff, validMask, thresholdValue, 255, Imgproc.THRESH_BINARY_INV);
            processedMat.copyTo(smoothed, validMask);
            Mat blended = new Mat();
            Core.addWeighted(processedMat, smoothing, smoothed, 1.0 - smoothing, 0.0, blended);
            Mat inverseMask = new Mat();
            Core.bitwise_not(validMask, inverseMask);
            blended.copyTo(smoothed, inverseMask);

            diff.release();
            validMask.release();
            inverseMask.release();
            blended.release();

            smoothed.get(0, 0, processedDataScratch);
            rawDepthBuffer.rewind();
            rawDepthBuffer.put(processedDataScratch);
            rawDepthBuffer.rewind();
            return smoothed;
        } finally {
            if (rawMat != null) rawMat.release();
            if (processedMat != null) processedMat.release();
        }
    }

    static final class TfLiteCascadeBundle {
        Interpreter interpreter;
        GpuDelegate gpuDelegate;
        NnApiDelegate nnApiDelegate;
        String activeDelegateName;
    }

    static void allocateDualPbos(int pboSize, int[] pboHandles) {
        GLES30.glGenBuffers(2, pboHandles, 0);
        GLES30.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, pboHandles[0]);
        GLES30.glBufferData(GLES30.GL_PIXEL_PACK_BUFFER, pboSize, null, GLES30.GL_DYNAMIC_READ);
        GLES30.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, pboHandles[1]);
        GLES30.glBufferData(GLES30.GL_PIXEL_PACK_BUFFER, pboSize, null, GLES30.GL_DYNAMIC_READ);
        GLES30.glBindBuffer(GLES30.GL_PIXEL_PACK_BUFFER, 0);
    }

    static TfLiteCascadeBundle initializeInterpreterCascade(Context context, String modelPath) {
        TfLiteCascadeBundle bundle = new TfLiteCascadeBundle();
        Interpreter.Options options = new Interpreter.Options();
        try {
            GpuDelegateFactory.Options gpuOptions = new GpuDelegateFactory.Options();
            gpuOptions.setQuantizedModelsAllowed(true);
            gpuOptions.setPrecisionLossAllowed(true);
            gpuOptions.setInferencePreference(GpuDelegateFactory.Options.INFERENCE_PREFERENCE_SUSTAINED_SPEED);
            bundle.gpuDelegate = new GpuDelegate(gpuOptions);
            options.addDelegate(bundle.gpuDelegate);
            LimeLog.info("GPU Delegate aktiviert");
            bundle.activeDelegateName = "GPU";
            bundle.interpreter = new Interpreter(loadModelFile(context, modelPath), options);
            return bundle;
        } catch (Exception e) {
            LimeLog.info("GPU Delegate nicht verfügbar: " + e.getMessage());
            if (bundle.gpuDelegate != null) {
                bundle.gpuDelegate.close();
                bundle.gpuDelegate = null;
            }
            Interpreter.Options nnOptions = new Interpreter.Options();
            try {
                bundle.nnApiDelegate = new NnApiDelegate();
                nnOptions.addDelegate(bundle.nnApiDelegate);
                bundle.interpreter = new Interpreter(loadModelFile(context, modelPath), nnOptions);
                LimeLog.info("NNAPI Delegate aktiviert");
                bundle.activeDelegateName = "NNAPI";
                return bundle;
            } catch (Exception exception) {
                LimeLog.info("NNAPI Delegate nicht verfügbar: " + e.getMessage());
                if (bundle.nnApiDelegate != null) {
                    bundle.nnApiDelegate.close();
                    bundle.nnApiDelegate = null;
                }
                try {
                    LimeLog.info("Fallback: CPU");
                    bundle.interpreter = new Interpreter(loadModelFile(context, modelPath), new Interpreter.Options());
                    bundle.activeDelegateName = "CPU";
                } catch (Exception ex) {
                    bundle.interpreter = createCpuFallbackInterpreter(context, modelPath);
                    bundle.activeDelegateName = "CPU";
                }
                return bundle;
            }
        }
    }

    static Interpreter createCpuFallbackInterpreter(Context context, String modelPath) {
        try {
            Interpreter.Options options = new Interpreter.Options();
            options.setUseNNAPI(true);
            options.setNumThreads(4);
            Interpreter interp = new Interpreter(loadModelFile(context, modelPath), options);
            LimeLog.info("Successfully re-initialized TFLite interpreter on CPU.");
            return interp;
        } catch (IOException e) {
            LimeLog.severe("Failed to re-initialize TFLite model on CPU: " + e.getMessage());
            return null;
        }
    }
}
