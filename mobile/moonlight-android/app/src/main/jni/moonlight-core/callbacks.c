#include <jni.h>

#include <pthread.h>
#include <stdlib.h>
#include <stdbool.h>
#include <string.h>
#include <sys/resource.h>

#include <Limelight.h>

#include <opus_multistream.h>
#include <android/log.h>

#include <cpu-features.h>

static OpusMSDecoder* Decoder;
static OPUS_MULTISTREAM_CONFIGURATION OpusConfig;

static JavaVM *JVM;
static pthread_key_t JniEnvKey;
static pthread_once_t JniEnvKeyInitOnce = PTHREAD_ONCE_INIT;
static jclass GlobalBridgeClass;
static jmethodID BridgeDrSetupMethod;
static jmethodID BridgeDrStartMethod;
static jmethodID BridgeDrStopMethod;
static jmethodID BridgeDrCleanupMethod;
static jmethodID BridgeDrSubmitDecodeUnitMethod;
static jmethodID BridgeArInitMethod;
static jmethodID BridgeArStartMethod;
static jmethodID BridgeArStopMethod;
static jmethodID BridgeArCleanupMethod;
static jmethodID BridgeArPlaySampleMethod;
static jmethodID BridgeClStageStartingMethod;
static jmethodID BridgeClStageCompleteMethod;
static jmethodID BridgeClStageFailedMethod;
static jmethodID BridgeClConnectionStartedMethod;
static jmethodID BridgeClConnectionTerminatedMethod;
static jmethodID BridgeClRumbleMethod;
static jmethodID BridgeClConnectionStatusUpdateMethod;
static jmethodID BridgeClSetHdrModeMethod;
static jmethodID BridgeClRumbleTriggersMethod;
static jmethodID BridgeClSetMotionEventStateMethod;
static jmethodID BridgeClSetControllerLEDMethod;
static jbyteArray DecodedFrameBuffer = NULL;
static jobject DirectAudioByteBuffer = NULL;
static opus_int16* NativeAudioPcmBuffer = NULL;
volatile int g_AudioMutedFlag = 0;
static volatile int s_AudioDecoderNeedsReset = 0;

static bool ClearAndLogPendingException(JNIEnv* env, const char* where) {
    if ((*env)->ExceptionCheck(env)) {
        __android_log_print(ANDROID_LOG_ERROR, "moonlight-jni", "Cleared pending Java exception in %s", where);
        (*env)->ExceptionDescribe(env);
        (*env)->ExceptionClear(env);
        return true;
    }
    return false;
}

static bool ReallocateGlobalFrameBuffer(JNIEnv* env, jsize requiredSize) {
    if (requiredSize <= 0) {
        return false;
    }
    if (DecodedFrameBuffer != NULL) {
        (*env)->DeleteGlobalRef(env, DecodedFrameBuffer);
        DecodedFrameBuffer = NULL;
    }
    jbyteArray localBuf = (*env)->NewByteArray(env, requiredSize);
    if (localBuf == NULL || ClearAndLogPendingException(env, "ReallocateGlobalFrameBuffer:NewByteArray")) {
        if (localBuf != NULL) {
            (*env)->DeleteLocalRef(env, localBuf);
        }
        return false;
    }
    DecodedFrameBuffer = (*env)->NewGlobalRef(env, localBuf);
    (*env)->DeleteLocalRef(env, localBuf);
    return DecodedFrameBuffer != NULL;
}

void DetachThread(void* context) {
    if (JVM != NULL) {
        (*JVM)->DetachCurrentThread(JVM);
    }
}

void JniEnvKeyInit(void) {
    pthread_key_create(&JniEnvKey, DetachThread);
}

JNIEnv* GetThreadEnv(void) {
    JNIEnv* env = NULL;

    if ((*JVM)->GetEnv(JVM, (void**)&env, JNI_VERSION_1_4) == JNI_OK) {
        return env;
    }

    pthread_once(&JniEnvKeyInitOnce, JniEnvKeyInit);

    env = pthread_getspecific(JniEnvKey);
    if (env != NULL) {
        return env;
    }

    if ((*JVM)->AttachCurrentThread(JVM, &env, NULL) == JNI_OK && env != NULL) {
        pthread_setspecific(JniEnvKey, env);
    }

    return env;
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_init(JNIEnv *env, jclass clazz) {
    (*env)->GetJavaVM(env, &JVM);
    jclass localBridgeClass = (*env)->FindClass(env, "com/limelight/nvstream/jni/MoonBridge");
    if (localBridgeClass != NULL) {
        GlobalBridgeClass = (*env)->NewGlobalRef(env, localBridgeClass);
        (*env)->DeleteLocalRef(env, localBridgeClass);
    }
    BridgeDrSetupMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeDrSetup", "(IIII)I");
    BridgeDrStartMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeDrStart", "()V");
    BridgeDrStopMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeDrStop", "()V");
    BridgeDrCleanupMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeDrCleanup", "()V");
    BridgeDrSubmitDecodeUnitMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeDrSubmitDecodeUnit", "([BIIIICJJ)I");
    BridgeArInitMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeArInit", "(IIILjava/nio/ByteBuffer;)I");
    BridgeArStartMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeArStart", "()V");
    BridgeArStopMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeArStop", "()V");
    BridgeArCleanupMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeArCleanup", "()V");
    BridgeArPlaySampleMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeArPlaySample", "(II)V");
    BridgeClStageStartingMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClStageStarting", "(I)V");
    BridgeClStageCompleteMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClStageComplete", "(I)V");
    BridgeClStageFailedMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClStageFailed", "(II)V");
    BridgeClConnectionStartedMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClConnectionStarted", "()V");
    BridgeClConnectionTerminatedMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClConnectionTerminated", "(I)V");
    BridgeClRumbleMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClRumble", "(SSS)V");
    BridgeClConnectionStatusUpdateMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClConnectionStatusUpdate", "(I)V");
    BridgeClSetHdrModeMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClSetHdrMode", "(Z[B)V");
    BridgeClRumbleTriggersMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClRumbleTriggers", "(SSS)V");
    BridgeClSetMotionEventStateMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClSetMotionEventState", "(SBS)V");
    BridgeClSetControllerLEDMethod = (*env)->GetStaticMethodID(env, clazz, "bridgeClSetControllerLED", "(SBBB)V");
}

int BridgeDrSetup(int videoFormat, int width, int height, int redrawRate, void* context, int drFlags) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) {
        return -1;
    }

    int err = (*env)->CallStaticIntMethod(env, GlobalBridgeClass, BridgeDrSetupMethod, videoFormat, width, height, redrawRate);
    if (ClearAndLogPendingException(env, "BridgeDrSetup")) {
        return -1;
    }
    if (err != 0) {
        return err;
    }

    if (!ReallocateGlobalFrameBuffer(env, 32768)) {
        return -1;
    }

    return 0;
}

void BridgeDrStart(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeDrStartMethod);
    ClearAndLogPendingException(env, "BridgeDrStart");
}

void BridgeDrStop(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeDrStopMethod);
    ClearAndLogPendingException(env, "BridgeDrStop");
}

void BridgeDrCleanup(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    if (DecodedFrameBuffer != NULL) {
        (*env)->DeleteGlobalRef(env, DecodedFrameBuffer);
        DecodedFrameBuffer = NULL;
    }

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeDrCleanupMethod);
    ClearAndLogPendingException(env, "BridgeDrCleanup");
}

int BridgeDrSubmitDecodeUnit(PDECODE_UNIT decodeUnit) {
    if (decodeUnit == NULL || decodeUnit->fullLength <= 0) {
        return DR_OK;
    }
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) {
        return DR_NEED_IDR;
    }

    if (DecodedFrameBuffer == NULL || (*env)->GetArrayLength(env, DecodedFrameBuffer) < decodeUnit->fullLength) {
        if (!ReallocateGlobalFrameBuffer(env, decodeUnit->fullLength)) {
            return DR_NEED_IDR;
        }
    }

    PLENTRY currentEntry = decodeUnit->bufferList;
    int offset = 0;
    int ret;

    while (currentEntry != NULL) {
        if (currentEntry->length > 0 && currentEntry->data != NULL) {
            if (currentEntry->bufferType != BUFFER_TYPE_PICDATA) {
                (*env)->SetByteArrayRegion(env, DecodedFrameBuffer, 0, currentEntry->length, (jbyte*)currentEntry->data);
                if (ClearAndLogPendingException(env, "BridgeDrSubmitDecodeUnit:SetParamSet")) {
                    return DR_NEED_IDR;
                }

                ret = (*env)->CallStaticIntMethod(env, GlobalBridgeClass, BridgeDrSubmitDecodeUnitMethod,
                                                  DecodedFrameBuffer, currentEntry->length, currentEntry->bufferType,
                                                  decodeUnit->frameNumber, decodeUnit->frameType, (jchar)decodeUnit->frameHostProcessingLatency,
                                                  (jlong)decodeUnit->receiveTimeMs, (jlong)decodeUnit->enqueueTimeMs);
                if (ClearAndLogPendingException(env, "BridgeDrSubmitDecodeUnit:ParamSet")) {
                    return DR_NEED_IDR;
                }
                if (ret != DR_OK) {
                    return ret;
                }
            }
            else {
                (*env)->SetByteArrayRegion(env, DecodedFrameBuffer, offset, currentEntry->length, (jbyte*)currentEntry->data);
                if (ClearAndLogPendingException(env, "BridgeDrSubmitDecodeUnit:SetPicData")) {
                    return DR_NEED_IDR;
                }
                offset += currentEntry->length;
            }
        }

        currentEntry = currentEntry->next;
    }

    ret = (*env)->CallStaticIntMethod(env, GlobalBridgeClass, BridgeDrSubmitDecodeUnitMethod,
                                       DecodedFrameBuffer, offset, BUFFER_TYPE_PICDATA,
                                       decodeUnit->frameNumber, decodeUnit->frameType, (jchar)decodeUnit->frameHostProcessingLatency,
                                       (jlong)decodeUnit->receiveTimeMs, (jlong)decodeUnit->enqueueTimeMs);
    if (ClearAndLogPendingException(env, "BridgeDrSubmitDecodeUnit:PicData")) {
        return DR_NEED_IDR;
    }
    return ret;
}

int BridgeArInit(int audioConfiguration, POPUS_MULTISTREAM_CONFIGURATION opusConfig, void* context, int flags) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL || opusConfig == NULL) {
        return -1;
    }
    int err;
    size_t pcmBytes = (size_t)opusConfig->channelCount * (size_t)opusConfig->samplesPerFrame * sizeof(opus_int16);
    if (pcmBytes == 0) {
        return -1;
    }

    if (posix_memalign((void**)&NativeAudioPcmBuffer, 16, pcmBytes) != 0 || NativeAudioPcmBuffer == NULL) {
        NativeAudioPcmBuffer = NULL;
        return -1;
    }
    memset(NativeAudioPcmBuffer, 0, pcmBytes);

    jobject localBuf = (*env)->NewDirectByteBuffer(env, NativeAudioPcmBuffer, (jlong)pcmBytes);
    if (localBuf == NULL || ClearAndLogPendingException(env, "BridgeArInit:NewDirectByteBuffer")) {
        if (localBuf != NULL) {
            (*env)->DeleteLocalRef(env, localBuf);
        }
        free(NativeAudioPcmBuffer);
        NativeAudioPcmBuffer = NULL;
        return -1;
    }
    DirectAudioByteBuffer = (*env)->NewGlobalRef(env, localBuf);
    (*env)->DeleteLocalRef(env, localBuf);

    err = (*env)->CallStaticIntMethod(env, GlobalBridgeClass, BridgeArInitMethod,
                                      audioConfiguration, opusConfig->sampleRate,
                                      opusConfig->samplesPerFrame, DirectAudioByteBuffer);
    if (ClearAndLogPendingException(env, "BridgeArInit")) {
        err = -1;
    }
    if (err == 0) {
        memcpy(&OpusConfig, opusConfig, sizeof(*opusConfig));
        Decoder = opus_multistream_decoder_create(opusConfig->sampleRate,
                                                  opusConfig->channelCount,
                                                  opusConfig->streams,
                                                  opusConfig->coupledStreams,
                                                  opusConfig->mapping,
                                                  &err);
        if (Decoder != NULL) {
            __atomic_store_n(&s_AudioDecoderNeedsReset, 0, __ATOMIC_RELAXED);
            return 0;
        }
        (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeArCleanupMethod);
        ClearAndLogPendingException(env, "BridgeArInit:RollbackCleanup");
    }

    if (DirectAudioByteBuffer != NULL) {
        (*env)->DeleteGlobalRef(env, DirectAudioByteBuffer);
        DirectAudioByteBuffer = NULL;
    }
    if (NativeAudioPcmBuffer != NULL) {
        free(NativeAudioPcmBuffer);
        NativeAudioPcmBuffer = NULL;
    }
    return -1;
}

void BridgeArStart(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeArStartMethod);
    ClearAndLogPendingException(env, "BridgeArStart");
}

void BridgeArStop(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeArStopMethod);
    ClearAndLogPendingException(env, "BridgeArStop");
}

void BridgeArCleanup(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    if (Decoder != NULL) {
        opus_multistream_decoder_destroy(Decoder);
        Decoder = NULL;
    }

    if (DirectAudioByteBuffer != NULL) {
        (*env)->DeleteGlobalRef(env, DirectAudioByteBuffer);
        DirectAudioByteBuffer = NULL;
    }

    if (NativeAudioPcmBuffer != NULL) {
        free(NativeAudioPcmBuffer);
        NativeAudioPcmBuffer = NULL;
    }

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeArCleanupMethod);
    ClearAndLogPendingException(env, "BridgeArCleanup");
}

void BridgeArDecodeAndPlaySample(char* sampleData, int sampleLength) {
    static __thread int s_AudioDecPrioBoosted = 0;
    if (!s_AudioDecPrioBoosted) {
        setpriority(PRIO_PROCESS, 0, -19);
        s_AudioDecPrioBoosted = 1;
    }

    if (__atomic_load_n(&g_AudioMutedFlag, __ATOMIC_RELAXED) != 0 || Decoder == NULL || NativeAudioPcmBuffer == NULL) {
        return;
    }

    if (__atomic_exchange_n(&s_AudioDecoderNeedsReset, 0, __ATOMIC_ACQ_REL) != 0) {
        opus_multistream_decoder_ctl(Decoder, OPUS_RESET_STATE);
        if (sampleData == NULL) {
            return;
        }
    }

    int pendingMs = LiGetPendingAudioDuration();
    if (sampleData == NULL && pendingMs >= 10) {
        return;
    }

    int decodeLen = opus_multistream_decode(Decoder,
                                            (const unsigned char*)sampleData,
                                            sampleLength,
                                            NativeAudioPcmBuffer,
                                            OpusConfig.samplesPerFrame,
                                            0);
    if (decodeLen > 0 && pendingMs <= 45) {
        JNIEnv* env = GetThreadEnv();
        if (env == NULL) return;
        jint bytesDecoded = (jint)(decodeLen * OpusConfig.channelCount * (int)sizeof(opus_int16));
        (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeArPlaySampleMethod, bytesDecoded, (jint)pendingMs);
        ClearAndLogPendingException(env, "BridgeArDecodeAndPlaySample");
    }
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_setAudioMutedNative(JNIEnv *env, jclass clazz, jboolean muted) {
    int prev = __atomic_exchange_n(&g_AudioMutedFlag, muted ? 1 : 0, __ATOMIC_ACQ_REL);
    if (prev != 0 && !muted) {
        __atomic_store_n(&s_AudioDecoderNeedsReset, 1, __ATOMIC_RELEASE);
    }
}

void BridgeClStageStarting(int stage) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClStageStartingMethod, stage);
    ClearAndLogPendingException(env, "BridgeClStageStarting");
}

void BridgeClStageComplete(int stage) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClStageCompleteMethod, stage);
    ClearAndLogPendingException(env, "BridgeClStageComplete");
}

void BridgeClStageFailed(int stage, int errorCode) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClStageFailedMethod, stage, errorCode);
    ClearAndLogPendingException(env, "BridgeClStageFailed");
}

void BridgeClConnectionStarted(void) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClConnectionStartedMethod);
    ClearAndLogPendingException(env, "BridgeClConnectionStarted");
}

void BridgeClConnectionTerminated(int errorCode) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClConnectionTerminatedMethod, errorCode);
    ClearAndLogPendingException(env, "BridgeClConnectionTerminated");
}

void BridgeClRumble(unsigned short controllerNumber, unsigned short lowFreqMotor, unsigned short highFreqMotor) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClRumbleMethod, controllerNumber, (short)lowFreqMotor, (short)highFreqMotor);
    ClearAndLogPendingException(env, "BridgeClRumble");
}

void BridgeClConnectionStatusUpdate(int connectionStatus) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClConnectionStatusUpdateMethod, connectionStatus);
    ClearAndLogPendingException(env, "BridgeClConnectionStatusUpdate");
}

void BridgeClSetHdrMode(bool enabled) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    jbyteArray hdrMetadataByteArray = NULL;
    SS_HDR_METADATA hdrMetadata;

    if (enabled && LiGetHdrMetadata(&hdrMetadata)) {
        hdrMetadataByteArray = (*env)->NewByteArray(env, sizeof(SS_HDR_METADATA));
        if (hdrMetadataByteArray != NULL && !ClearAndLogPendingException(env, "BridgeClSetHdrMode:NewByteArray")) {
            (*env)->SetByteArrayRegion(env, hdrMetadataByteArray, 0, sizeof(SS_HDR_METADATA), (jbyte*)&hdrMetadata);
            ClearAndLogPendingException(env, "BridgeClSetHdrMode:SetRegion");
        }
    }

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClSetHdrModeMethod, enabled, hdrMetadataByteArray);
    ClearAndLogPendingException(env, "BridgeClSetHdrMode");

    if (hdrMetadataByteArray != NULL) {
        (*env)->DeleteLocalRef(env, hdrMetadataByteArray);
    }
}

void BridgeClRumbleTriggers(unsigned short controllerNumber, unsigned short leftTrigger, unsigned short rightTrigger) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClRumbleTriggersMethod, controllerNumber, (short)leftTrigger, (short)rightTrigger);
    ClearAndLogPendingException(env, "BridgeClRumbleTriggers");
}

void BridgeClSetMotionEventState(uint16_t controllerNumber, uint8_t motionType, uint16_t reportRateHz) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClSetMotionEventStateMethod, controllerNumber, motionType, reportRateHz);
    ClearAndLogPendingException(env, "BridgeClSetMotionEventState");
}

void BridgeClSetControllerLED(uint16_t controllerNumber, uint8_t r, uint8_t g, uint8_t b) {
    JNIEnv* env = GetThreadEnv();
    if (env == NULL) return;

    (*env)->CallStaticVoidMethod(env, GlobalBridgeClass, BridgeClSetControllerLEDMethod, controllerNumber, (jbyte)r, (jbyte)g, (jbyte)b);
    ClearAndLogPendingException(env, "BridgeClSetControllerLED");
}

void BridgeClLogMessage(const char* format, ...) {
    va_list va;
    va_start(va, format);
    __android_log_vprint(ANDROID_LOG_INFO, "moonlight-common-c", format, va);
    va_end(va);
}

static DECODER_RENDERER_CALLBACKS BridgeVideoRendererCallbacks = {
        .setup = BridgeDrSetup,
        .start = BridgeDrStart,
        .stop = BridgeDrStop,
        .cleanup = BridgeDrCleanup,
        .submitDecodeUnit = BridgeDrSubmitDecodeUnit,
};

static AUDIO_RENDERER_CALLBACKS BridgeAudioRendererCallbacks = {
        .init = BridgeArInit,
        .start = BridgeArStart,
        .stop = BridgeArStop,
        .cleanup = BridgeArCleanup,
        .decodeAndPlaySample = BridgeArDecodeAndPlaySample,
        .capabilities = CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION
};

static CONNECTION_LISTENER_CALLBACKS BridgeConnListenerCallbacks = {
        .stageStarting = BridgeClStageStarting,
        .stageComplete = BridgeClStageComplete,
        .stageFailed = BridgeClStageFailed,
        .connectionStarted = BridgeClConnectionStarted,
        .connectionTerminated = BridgeClConnectionTerminated,
        .logMessage = BridgeClLogMessage,
        .rumble = BridgeClRumble,
        .connectionStatusUpdate = BridgeClConnectionStatusUpdate,
        .setHdrMode = BridgeClSetHdrMode,
        .rumbleTriggers = BridgeClRumbleTriggers,
        .setMotionEventState = BridgeClSetMotionEventState,
        .setControllerLED = BridgeClSetControllerLED,
};

static bool
hasFastAes() {
    if (android_getCpuCount() <= 2) {
        return false;
    }

    switch (android_getCpuFamily()) {
        case ANDROID_CPU_FAMILY_ARM:
            return !!(android_getCpuFeatures() & ANDROID_CPU_ARM_FEATURE_AES);
        case ANDROID_CPU_FAMILY_ARM64:
            return !!(android_getCpuFeatures() & ANDROID_CPU_ARM64_FEATURE_AES);
        case ANDROID_CPU_FAMILY_X86:
        case ANDROID_CPU_FAMILY_X86_64:
            return !!(android_getCpuFeatures() & ANDROID_CPU_X86_FEATURE_AES_NI);
        case ANDROID_CPU_FAMILY_MIPS:
        case ANDROID_CPU_FAMILY_MIPS64:
            return false;
        default:
            return true;
    }
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_startConnectionNative(JNIEnv *env, jclass clazz,
                                                           jstring address, jstring appVersion, jstring gfeVersion,
                                                           jstring rtspSessionUrl, jint serverCodecModeSupport,
                                                           jint width, jint height, jint fps,
                                                           jint bitrate, jint packetSize, jint streamingRemotely,
                                                           jint audioConfiguration, jint supportedVideoFormats,
                                                           jint clientRefreshRateX100,
                                                           jbyteArray riAesKey, jbyteArray riAesIv,
                                                           jint videoCapabilities,
                                                           jint colorSpace, jint colorRange) {
    __atomic_store_n(&g_AudioMutedFlag, 0, __ATOMIC_RELEASE);
    __atomic_store_n(&s_AudioDecoderNeedsReset, 0, __ATOMIC_RELEASE);

    if (address == NULL || appVersion == NULL || riAesKey == NULL || riAesIv == NULL) {
        __android_log_print(ANDROID_LOG_ERROR, "moonlight-jni", "startConnection rejected null required argument");
        return -1;
    }

    STREAM_CONFIGURATION streamConfig = {
            .width = width,
            .height = height,
            .fps = fps,
            .bitrate = bitrate,
            .packetSize = packetSize,
            .streamingRemotely = streamingRemotely,
            .audioConfiguration = audioConfiguration,
            .supportedVideoFormats = supportedVideoFormats,
            .clientRefreshRateX100 = clientRefreshRateX100,
            .encryptionFlags = ENCFLG_AUDIO,
            .colorSpace = colorSpace,
            .colorRange = colorRange
    };

    if ((*env)->GetArrayLength(env, riAesKey) < (jsize)sizeof(streamConfig.remoteInputAesKey) ||
        (*env)->GetArrayLength(env, riAesIv) < (jsize)sizeof(streamConfig.remoteInputAesIv)) {
        __android_log_print(ANDROID_LOG_ERROR, "moonlight-jni", "startConnection rejected short RI AES key/IV");
        return -1;
    }

    const char* addressChars = (*env)->GetStringUTFChars(env, address, 0);
    const char* appVersionChars = addressChars != NULL ? (*env)->GetStringUTFChars(env, appVersion, 0) : NULL;
    const char* gfeVersionChars = (appVersionChars != NULL && gfeVersion != NULL)
                                  ? (*env)->GetStringUTFChars(env, gfeVersion, 0) : NULL;
    const char* rtspUrlChars = (appVersionChars != NULL && rtspSessionUrl != NULL)
                               ? (*env)->GetStringUTFChars(env, rtspSessionUrl, 0) : NULL;

    if (addressChars == NULL || appVersionChars == NULL ||
        (gfeVersion != NULL && gfeVersionChars == NULL) ||
        (rtspSessionUrl != NULL && rtspUrlChars == NULL)) {
        ClearAndLogPendingException(env, "startConnection:GetStringUTFChars");
        if (rtspUrlChars != NULL) (*env)->ReleaseStringUTFChars(env, rtspSessionUrl, rtspUrlChars);
        if (gfeVersionChars != NULL) (*env)->ReleaseStringUTFChars(env, gfeVersion, gfeVersionChars);
        if (appVersionChars != NULL) (*env)->ReleaseStringUTFChars(env, appVersion, appVersionChars);
        if (addressChars != NULL) (*env)->ReleaseStringUTFChars(env, address, addressChars);
        return -1;
    }

    SERVER_INFORMATION serverInfo = {
            .address = addressChars,
            .serverInfoAppVersion = appVersionChars,
            .serverInfoGfeVersion = gfeVersionChars,
            .rtspSessionUrl = rtspUrlChars,
            .serverCodecModeSupport = serverCodecModeSupport,
    };

    jbyte* riAesKeyBuf = (*env)->GetByteArrayElements(env, riAesKey, NULL);
    jbyte* riAesIvBuf = riAesKeyBuf != NULL ? (*env)->GetByteArrayElements(env, riAesIv, NULL) : NULL;
    if (riAesKeyBuf == NULL || riAesIvBuf == NULL) {
        ClearAndLogPendingException(env, "startConnection:GetByteArrayElements");
        if (riAesKeyBuf != NULL) (*env)->ReleaseByteArrayElements(env, riAesKey, riAesKeyBuf, JNI_ABORT);
        if (riAesIvBuf != NULL) (*env)->ReleaseByteArrayElements(env, riAesIv, riAesIvBuf, JNI_ABORT);
        if (rtspUrlChars != NULL) (*env)->ReleaseStringUTFChars(env, rtspSessionUrl, rtspUrlChars);
        if (gfeVersionChars != NULL) (*env)->ReleaseStringUTFChars(env, gfeVersion, gfeVersionChars);
        (*env)->ReleaseStringUTFChars(env, appVersion, appVersionChars);
        (*env)->ReleaseStringUTFChars(env, address, addressChars);
        return -1;
    }
    memcpy(streamConfig.remoteInputAesKey, riAesKeyBuf, sizeof(streamConfig.remoteInputAesKey));
    (*env)->ReleaseByteArrayElements(env, riAesKey, riAesKeyBuf, JNI_ABORT);

    memcpy(streamConfig.remoteInputAesIv, riAesIvBuf, sizeof(streamConfig.remoteInputAesIv));
    (*env)->ReleaseByteArrayElements(env, riAesIv, riAesIvBuf, JNI_ABORT);

    BridgeVideoRendererCallbacks.capabilities = videoCapabilities;

    if (hasFastAes()) {
        streamConfig.encryptionFlags = ENCFLG_ALL;
    }

    int ret = LiStartConnection(&serverInfo,
                                &streamConfig,
                                &BridgeConnListenerCallbacks,
                                &BridgeVideoRendererCallbacks,
                                &BridgeAudioRendererCallbacks,
                                NULL, 0,
                                NULL, 0);

    (*env)->ReleaseStringUTFChars(env, address, serverInfo.address);
    (*env)->ReleaseStringUTFChars(env, appVersion, serverInfo.serverInfoAppVersion);
    if (gfeVersion != NULL && serverInfo.serverInfoGfeVersion != NULL) {
        (*env)->ReleaseStringUTFChars(env, gfeVersion, serverInfo.serverInfoGfeVersion);
    }
    if (rtspSessionUrl != NULL && serverInfo.rtspSessionUrl != NULL) {
        (*env)->ReleaseStringUTFChars(env, rtspSessionUrl, serverInfo.rtspSessionUrl);
    }

    return ret;
}