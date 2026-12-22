#include <Limelight.h>

#include <jni.h>
#include <android/log.h>

#include <arpa/inet.h>
#include <opus.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "minisdl.h"
#include "controller_type.h"
#include "controller_list.h"

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMouseMoveNative(JNIEnv *env, jclass clazz, jshort deltaX, jshort deltaY) {
    (void)env;
    (void)clazz;
    LiSendMouseMoveEvent(deltaX, deltaY);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendExecServerCmdNative(JNIEnv *env, jclass clazz,
                                                                   jint cmdId) {
    (void)env;
    (void)clazz;
    LiSendExecServerCmd(cmdId);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMousePositionNative(JNIEnv *env, jclass clazz,
                                                                   jshort x, jshort y, jshort referenceWidth, jshort referenceHeight) {
    (void)env;
    (void)clazz;
    LiSendMousePositionEvent(x, y, referenceWidth, referenceHeight);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMouseMoveAsMousePositionNative(JNIEnv *env, jclass clazz,
        jshort deltaX, jshort deltaY, jshort referenceWidth, jshort referenceHeight) {
    (void)env;
    (void)clazz;
    LiSendMouseMoveAsMousePositionEvent(deltaX, deltaY, referenceWidth, referenceHeight);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMouseButtonNative(JNIEnv *env, jclass clazz, jbyte buttonEvent, jbyte mouseButton) {
    (void)env;
    (void)clazz;
    LiSendMouseButtonEvent(buttonEvent, mouseButton);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMultiControllerInputNative(JNIEnv *env, jclass clazz, jshort controllerNumber,
                                                                          jshort activeGamepadMask, jint buttonFlags,
                                                                          jbyte leftTrigger, jbyte rightTrigger,
                                                                          jshort leftStickX, jshort leftStickY,
                                                                          jshort rightStickX, jshort rightStickY) {
    (void)env;
    (void)clazz;
    LiSendMultiControllerEvent(controllerNumber, activeGamepadMask, buttonFlags,
        leftTrigger, rightTrigger, leftStickX, leftStickY, rightStickX, rightStickY);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendTouchEventNative(JNIEnv *env, jclass clazz,
                                                                jbyte eventType, jint pointerId,
                                                                jfloat x, jfloat y, jfloat pressureOrDistance,
                                                                jfloat contactAreaMajor, jfloat contactAreaMinor,
                                                                jshort rotation) {
    (void)env;
    (void)clazz;
    return LiSendTouchEvent(eventType, pointerId, x, y, pressureOrDistance,
                            contactAreaMajor, contactAreaMinor, rotation);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendPenEventNative(JNIEnv *env, jclass clazz, jbyte eventType,
                                                              jbyte toolType, jbyte penButtons,
                                                              jfloat x, jfloat y, jfloat pressureOrDistance,
                                                              jfloat contactAreaMajor, jfloat contactAreaMinor,
                                                              jshort rotation, jbyte tilt) {
    (void)env;
    (void)clazz;
    return LiSendPenEvent(eventType, toolType, penButtons, x, y, pressureOrDistance,
                          contactAreaMajor, contactAreaMinor, rotation, tilt);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendControllerArrivalEventNative(JNIEnv *env, jclass clazz,
                                                                            jbyte controllerNumber,
                                                                            jshort activeGamepadMask,
                                                                            jbyte type,
                                                                            jint supportedButtonFlags,
                                                                            jshort capabilities) {
    (void)env;
    (void)clazz;
    return LiSendControllerArrivalEvent(controllerNumber, activeGamepadMask, type, supportedButtonFlags, capabilities);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendControllerTouchEventNative(JNIEnv *env, jclass clazz,
                                                                          jbyte controllerNumber,
                                                                          jbyte eventType,
                                                                          jint pointerId, jfloat x,
                                                                          jfloat y, jfloat pressure) {
    (void)env;
    (void)clazz;
    return LiSendControllerTouchEvent(controllerNumber, eventType, pointerId, x, y, pressure);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendControllerMotionEventNative(JNIEnv *env, jclass clazz,
                                                                           jbyte controllerNumber,
                                                                           jbyte motionType, jfloat x,
                                                                           jfloat y, jfloat z) {
    (void)env;
    (void)clazz;
    return LiSendControllerMotionEvent(controllerNumber, motionType, x, y, z);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendControllerBatteryEventNative(JNIEnv *env, jclass clazz,
                                                                            jbyte controllerNumber,
                                                                            jbyte batteryState,
                                                                            jbyte batteryPercentage) {
    (void)env;
    (void)clazz;
    return LiSendControllerBatteryEvent(controllerNumber, batteryState, batteryPercentage);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendKeyboardInputNative(JNIEnv *env, jclass clazz, jshort keyCode, jbyte keyAction, jbyte modifiers, jbyte flags) {
    (void)env;
    (void)clazz;
    return LiSendKeyboardEvent2(keyCode, keyAction, modifiers, flags);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMouseHighResScrollNative(JNIEnv *env, jclass clazz, jshort scrollAmount) {
    (void)env;
    (void)clazz;
    LiSendHighResScrollEvent(scrollAmount);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendMouseHighResHScrollNative(JNIEnv *env, jclass clazz, jshort scrollAmount) {
    (void)env;
    (void)clazz;
    LiSendHighResHScrollEvent(scrollAmount);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_sendUtf8BytesNative(JNIEnv *env, jclass clazz, jbyteArray utf8, jint offset, jint length) {
    (void)clazz;
    if (utf8 == NULL || offset < 0 || length < 0) {
        return -1;
    }
    if (length == 0) {
        return 0;
    }

    jsize arrayLen = (*env)->GetArrayLength(env, utf8);
    if (offset > arrayLen || length > (arrayLen - offset)) {
        return -1;
    }

    jbyte stackBuf[512];
    jint pos = 0;
    while (pos < length) {
        jint chunk = length - pos;
        if (chunk > (jint)sizeof(stackBuf)) {
            chunk = (jint)sizeof(stackBuf);
        }

        (*env)->GetByteArrayRegion(env, utf8, offset + pos, chunk, stackBuf);
        if ((*env)->ExceptionCheck(env)) {
            (*env)->ExceptionClear(env);
            return pos > 0 ? pos : -1;
        }

        // Align multi-chunk boundaries to full UTF-8 code points so 4-byte code points never tear across chunks
        if (pos + chunk < length) {
            jint trim = chunk;
            while (trim > 0 && (((uint8_t)stackBuf[trim - 1] & 0xC0) == 0x80)) {
                trim--;
            }
            if (trim > 0) {
                uint8_t lead = (uint8_t)stackBuf[trim - 1];
                jint expectedLen = 1;
                if ((lead & 0xE0) == 0xC0) expectedLen = 2;
                else if ((lead & 0xF0) == 0xE0) expectedLen = 3;
                else if ((lead & 0xF8) == 0xF0) expectedLen = 4;
                if (chunk - (trim - 1) < expectedLen && trim > 1) {
                    chunk = trim - 1;
                }
            }
        }

        int sent = LiSendUtf8TextEvent((const char *)stackBuf, (unsigned int)chunk);
        if (sent < 0) {
            return pos > 0 ? pos : sent;
        }
        pos += (jint)sent;
        if (sent < chunk) {
            // LBQ_BOUND_EXCEEDED: return exact byte count already enqueued so Java backs off 8ms and resumes
            return pos;
        }
    }

    return pos;
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_stopConnectionNative(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    LiStopConnection();
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_interruptConnection(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    LiInterruptConnection();
}

JNIEXPORT jstring JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getStageName(JNIEnv *env, jclass clazz, jint stage) {
    (void)clazz;
    if (stage < 0 || stage >= STAGE_MAX) {
        return (*env)->NewStringUTF(env, "unknown");
    }
    const char* stageName = LiGetStageName(stage);
    return (*env)->NewStringUTF(env, stageName != NULL ? stageName : "unknown");
}

JNIEXPORT jstring JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_findExternalAddressIP4(JNIEnv *env, jclass clazz, jstring stunHostName, jint stunPort) {
    (void)clazz;
    if (stunHostName == NULL) {
        return NULL;
    }
    int err;
    struct in_addr wanAddr;
    const char* stunHostNameStr = (*env)->GetStringUTFChars(env, stunHostName, NULL);
    if (stunHostNameStr == NULL) {
        if ((*env)->ExceptionCheck(env)) {
            (*env)->ExceptionClear(env);
        }
        return NULL;
    }

    err = LiFindExternalAddressIP4(stunHostNameStr, (unsigned short)stunPort, &wanAddr.s_addr);
    (*env)->ReleaseStringUTFChars(env, stunHostName, stunHostNameStr);

    if (err == 0) {
        char addrStr[INET_ADDRSTRLEN];

        inet_ntop(AF_INET, &wanAddr, addrStr, sizeof(addrStr));

        __android_log_print(ANDROID_LOG_INFO, "moonlight-common-c", "Resolved WAN address to %s", addrStr);

        return (*env)->NewStringUTF(env, addrStr);
    }
    else {
        __android_log_print(ANDROID_LOG_ERROR, "moonlight-common-c", "STUN failed to get WAN address: %d", err);
        return NULL;
    }
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getPendingAudioDuration(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    return LiGetPendingAudioDuration();
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getPendingVideoFrames(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    return LiGetPendingVideoFrames();
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_testClientConnectivity(JNIEnv *env, jclass clazz, jstring testServerHostName, jint referencePort, jint testFlags) {
    (void)clazz;
    if (testServerHostName == NULL) {
        return -1;
    }
    int ret;
    const char* testServerHostNameStr = (*env)->GetStringUTFChars(env, testServerHostName, NULL);
    if (testServerHostNameStr == NULL) {
        if ((*env)->ExceptionCheck(env)) {
            (*env)->ExceptionClear(env);
        }
        return -1;
    }

    ret = LiTestClientConnectivity(testServerHostNameStr, (unsigned short)referencePort, testFlags);

    (*env)->ReleaseStringUTFChars(env, testServerHostName, testServerHostNameStr);

    return ret;
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getPortFlagsFromStage(JNIEnv *env, jclass clazz, jint stage) {
    (void)env;
    (void)clazz;
    if (stage < 0 || stage >= STAGE_MAX) {
        return 0;
    }
    return LiGetPortFlagsFromStage(stage);
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getPortFlagsFromTerminationErrorCode(JNIEnv *env, jclass clazz, jint errorCode) {
    (void)env;
    (void)clazz;
    return LiGetPortFlagsFromTerminationErrorCode(errorCode);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_stringifyPortFlags(JNIEnv *env, jclass clazz, jint portFlags, jstring separator) {
    (void)clazz;
    char outputBuffer[512];
    outputBuffer[0] = '\0';

    const char* separatorStr = separator != NULL ? (*env)->GetStringUTFChars(env, separator, NULL) : NULL;
    if (separator != NULL && separatorStr == NULL && (*env)->ExceptionCheck(env)) {
        (*env)->ExceptionClear(env);
    }

    LiStringifyPortFlags(portFlags, separatorStr != NULL ? separatorStr : ", ", outputBuffer, sizeof(outputBuffer));

    if (separatorStr != NULL) {
        (*env)->ReleaseStringUTFChars(env, separator, separatorStr);
    }
    return (*env)->NewStringUTF(env, outputBuffer);
}

JNIEXPORT jlong JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getEstimatedRttInfo(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    uint32_t rtt, variance;

    if (!LiGetEstimatedRttInfo(&rtt, &variance)) {
        return -1;
    }

    return (jlong)(((uint64_t)rtt << 32U) | variance);
}

JNIEXPORT jstring JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_getLaunchUrlQueryParameters(JNIEnv *env, jclass clazz) {
    (void)clazz;
    const char* params = LiGetLaunchUrlQueryParameters();
    return (*env)->NewStringUTF(env, params != NULL ? params : "");
}

JNIEXPORT jbyte JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_guessControllerType(JNIEnv *env, jclass clazz, jint vendorId, jint productId) {
    (void)env;
    (void)clazz;
    unsigned int unDeviceID = MAKE_CONTROLLER_ID(vendorId, productId);
    for (size_t i = 0; i < sizeof(arrControllers) / sizeof(arrControllers[0]); i++) {
        if (unDeviceID == arrControllers[i].m_unDeviceID) {
            switch (arrControllers[i].m_eControllerType) {
                case k_eControllerType_XBox360Controller:
                case k_eControllerType_XBoxOneController:
                    return LI_CTYPE_XBOX;

                case k_eControllerType_PS3Controller:
                case k_eControllerType_PS4Controller:
                case k_eControllerType_PS5Controller:
                    return LI_CTYPE_PS;

                case k_eControllerType_WiiController:
                case k_eControllerType_SwitchProController:
                case k_eControllerType_SwitchJoyConLeft:
                case k_eControllerType_SwitchJoyConRight:
                case k_eControllerType_SwitchJoyConPair:
                case k_eControllerType_SwitchInputOnlyController:
                    return LI_CTYPE_NINTENDO;

                default:
                    return LI_CTYPE_UNKNOWN;
            }
        }
    }
    return LI_CTYPE_UNKNOWN;
}

JNIEXPORT jboolean JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_guessControllerHasPaddles(JNIEnv *env, jclass clazz, jint vendorId, jint productId) {
    (void)env;
    (void)clazz;
    return SDL_IsJoystickXboxOneElite(vendorId, productId) || SDL_IsJoystickDualSenseEdge(vendorId, productId);
}

JNIEXPORT jboolean JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_guessControllerHasShareButton(JNIEnv *env, jclass clazz, jint vendorId, jint productId) {
    (void)env;
    (void)clazz;
    return SDL_IsJoystickXboxSeriesX(vendorId, productId);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_requestIdrFrame(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    LiRequestIdrFrame();
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_flushPendingAudioNative(JNIEnv *env, jclass clazz) {
    (void)env;
    (void)clazz;
    LiFlushPendingAudio();
}

JNIEXPORT jlong JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_vspOpusDecoderCreate(JNIEnv *env, jclass clazz, jint sampleRate, jint channels) {
    (void)env;
    (void)clazz;
    if (sampleRate <= 0 || (channels != 1 && channels != 2)) {
        return 0;
    }
    int err = OPUS_OK;
    OpusDecoder *dec = opus_decoder_create((opus_int32)sampleRate, (int)channels, &err);
    if (err != OPUS_OK || dec == NULL) {
        return 0;
    }
    return (jlong)(uintptr_t)dec;
}

JNIEXPORT jint JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_vspOpusDecode(
        JNIEnv *env, jclass clazz, jlong handle,
        jbyteArray opusData, jint opusLen, jobject pcmDirectOut, jint maxSamplesPerChannel) {
    (void)clazz;
    if (handle == 0 || pcmDirectOut == NULL || maxSamplesPerChannel <= 0) {
        return -1;
    }
    OpusDecoder *dec = (OpusDecoder *)(uintptr_t)handle;
    opus_int16 *pcmOut = (opus_int16 *)(*env)->GetDirectBufferAddress(env, pcmDirectOut);
    jlong pcmCapBytes = (*env)->GetDirectBufferCapacity(env, pcmDirectOut);
    if (pcmOut == NULL || pcmCapBytes < (jlong)maxSamplesPerChannel * 2 * (jlong)sizeof(opus_int16)) {
        return -1;
    }
    if (opusData == NULL || opusLen <= 0) {
        return opus_decode(dec, NULL, 0, pcmOut, (int)maxSamplesPerChannel, 0);
    }
    if (opusLen > 4096) {
        return -1;
    }
    unsigned char stackOpus[4096];
    (*env)->GetByteArrayRegion(env, opusData, 0, opusLen, (jbyte *)stackOpus);
    if ((*env)->ExceptionCheck(env)) {
        (*env)->ExceptionClear(env);
        return -1;
    }
    return opus_decode(dec, stackOpus, (opus_int32)opusLen, pcmOut, (int)maxSamplesPerChannel, 0);
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_vspOpusDecoderReset(JNIEnv *env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    if (handle != 0) {
        opus_decoder_ctl((OpusDecoder *)(uintptr_t)handle, OPUS_RESET_STATE);
    }
}

JNIEXPORT void JNICALL
Java_com_limelight_nvstream_jni_MoonBridge_vspOpusDecoderDestroy(JNIEnv *env, jclass clazz, jlong handle) {
    (void)env;
    (void)clazz;
    if (handle != 0) {
        opus_decoder_destroy((OpusDecoder *)(uintptr_t)handle);
    }
}
