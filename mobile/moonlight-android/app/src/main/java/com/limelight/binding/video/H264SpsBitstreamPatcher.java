package com.limelight.binding.video;

import android.os.Build;

import com.limelight.LimeLog;

import org.jcodec.codecs.h264.H264Utils;
import org.jcodec.codecs.h264.io.model.SeqParameterSet;
import org.jcodec.codecs.h264.io.model.VUIParameters;

import java.nio.ByteBuffer;

/**
 * H.264 Sequence Parameter Set (SPS) Annex-B bitstream patcher for low-latency hardware decoding
 * (level reduction, reference frame capping, VUI bitstream restrictions, and baseline profile replay).
 */
public final class H264SpsBitstreamPatcher {

    public static final class PatchOutcome {
        public final byte[] patchedSpsNalu;
        public final SeqParameterSet baselineSavedSps;

        PatchOutcome(byte[] patchedSpsNalu, SeqParameterSet baselineSavedSps) {
            this.patchedSpsNalu = patchedSpsNalu;
            this.baselineSavedSps = baselineSavedSps;
        }
    }

    private H264SpsBitstreamPatcher() {
    }

    public static PatchOutcome patchSpsNalu(
            byte[] decodeUnitData,
            int decodeUnitLength,
            int initialWidth,
            int initialHeight,
            int refreshRate,
            boolean refFrameInvalidationActive,
            boolean hasModernHevcOrAv1Decoder,
            boolean needsSpsBitstreamFixup,
            boolean isExynos4,
            boolean needsBaselineSpsHack,
            boolean constrainedHighProfile
    ) {
        ByteBuffer spsBuf = ByteBuffer.wrap(decodeUnitData, 0, decodeUnitLength);
        int startSeqLen = decodeUnitData[2] == 0x01 ? 3 : 4;
        spsBuf.position(startSeqLen + 1);

        SeqParameterSet sps = H264Utils.readSPS(spsBuf);
        int spsCodedW = (sps.picWidthInMbsMinus1 + 1) * 16;
        int spsCodedH = (sps.picHeightInMapUnitsMinus1 + 1) * 16 * (sps.frameMbsOnlyFlag ? 1 : 2);
        int effWidth = Math.max(initialWidth, spsCodedW);
        int effHeight = Math.max(initialHeight, spsCodedH);

        if (!refFrameInvalidationActive) {
            if (effWidth <= 720 && effHeight <= 480 && refreshRate <= 60) {
                LimeLog.info("Patching level_idc to 31");
                sps.levelIdc = 31;
            } else if (effWidth <= 1280 && effHeight <= 720 && refreshRate <= 60) {
                LimeLog.info("Patching level_idc to 32");
                sps.levelIdc = 32;
            } else if (effWidth <= 1920 && effHeight <= 1080 && refreshRate <= 60) {
                LimeLog.info("Patching level_idc to 42");
                sps.levelIdc = 42;
            }

            LimeLog.info("Patching num_ref_frames in SPS");
            sps.numRefFrames = 1;
        }

        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O
                && sps.vuiParams != null
                && !hasModernHevcOrAv1Decoder) {
            sps.vuiParams.videoSignalTypePresentFlag = false;
            sps.vuiParams.colourDescriptionPresentFlag = false;
            sps.vuiParams.chromaLocInfoPresentFlag = false;
        }

        if (needsSpsBitstreamFixup || isExynos4 || Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            if (sps.vuiParams == null) {
                LimeLog.info("Adding VUI parameters");
                sps.vuiParams = new VUIParameters();
            }

            if (sps.vuiParams.bitstreamRestriction == null) {
                LimeLog.info("Adding bitstream restrictions");
                sps.vuiParams.bitstreamRestriction = new VUIParameters.BitstreamRestriction();
                sps.vuiParams.bitstreamRestriction.motionVectorsOverPicBoundariesFlag = true;
                sps.vuiParams.bitstreamRestriction.maxBytesPerPicDenom = 2;
                sps.vuiParams.bitstreamRestriction.maxBitsPerMbDenom = 1;
                sps.vuiParams.bitstreamRestriction.log2MaxMvLengthHorizontal = 16;
                sps.vuiParams.bitstreamRestriction.log2MaxMvLengthVertical = 16;
            } else {
                LimeLog.info("Patching bitstream restrictions");
            }

            // Unconditionally enforce zero B-frame / DPB output reorder delay across both newly
            // synthesized and pre-existing host VUI bitstream_restriction structs.
            sps.vuiParams.bitstreamRestriction.numReorderFrames = 0;
            sps.vuiParams.bitstreamRestriction.maxDecFrameBuffering = sps.numRefFrames;

            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
                sps.vuiParams.bitstreamRestriction.maxBytesPerPicDenom = 2;
                sps.vuiParams.bitstreamRestriction.maxBitsPerMbDenom = 1;
            }
        } else if (sps.vuiParams != null) {
            sps.vuiParams.bitstreamRestriction = null;
        }

        SeqParameterSet savedForReplay = null;
        if (needsBaselineSpsHack) {
            LimeLog.info("Hacking SPS to baseline");
            sps.profileIdc = 66;
            savedForReplay = sps;
        }

        applyProfileConstraintFlags(sps, constrainedHighProfile);

        ByteBuffer escapedNalu = H264Utils.writeSPS(sps, decodeUnitLength);
        byte[] naluBuffer = new byte[startSeqLen + 1 + escapedNalu.limit()];
        System.arraycopy(decodeUnitData, 0, naluBuffer, 0, startSeqLen + 1);
        escapedNalu.get(naluBuffer, startSeqLen + 1, escapedNalu.limit());

        return new PatchOutcome(naluBuffer, savedForReplay);
    }

    static void writeHighProfileReplayInto(
            ByteBuffer targetInputBuffer,
            SeqParameterSet savedSps,
            boolean constrainedHighProfile
    ) {
        targetInputBuffer.put(new byte[]{0x00, 0x00, 0x00, 0x01, 0x67});
        savedSps.profileIdc = 100;
        applyProfileConstraintFlags(savedSps, constrainedHighProfile);
        ByteBuffer escapedNalu = H264Utils.writeSPS(savedSps, 128);
        targetInputBuffer.put(escapedNalu);
    }

    static void applyProfileConstraintFlags(SeqParameterSet sps, boolean constrainedHighProfile) {
        if (sps.profileIdc == 100 && constrainedHighProfile) {
            LimeLog.info("Setting constraint set flags for constrained high profile");
            sps.constraintSet4Flag = true;
            sps.constraintSet5Flag = true;
        } else {
            sps.constraintSet4Flag = false;
            sps.constraintSet5Flag = false;
        }
    }
}
