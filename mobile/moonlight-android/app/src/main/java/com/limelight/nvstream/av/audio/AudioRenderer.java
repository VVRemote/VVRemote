package com.limelight.nvstream.av.audio;

import com.limelight.nvstream.jni.MoonBridge;

import java.nio.ByteBuffer;

public interface AudioRenderer {
    int setup(MoonBridge.AudioConfiguration audioConfiguration, int sampleRate, int samplesPerFrame, ByteBuffer directPcmBuffer);

    void start();

    void stop();

    void playDecodedAudio(int bytesDecoded, int pendingAudioDurationMs);

    void cleanup();
}
