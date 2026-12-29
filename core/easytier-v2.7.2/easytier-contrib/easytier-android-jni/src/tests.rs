use std::ffi::{CStr, CString, c_char};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JIntArray, JString};
use jni::sys::{jboolean, jbyteArray, jfloat, jint, jlong, jshort, jstring};
use vibe_quic_core::protocol::{
    KEY_EDGE_EXTENDED_E0, PERM_ALL_DEFAULT, POINTER_HAS_WHEEL_RX_RY, VIDEO_FLAG_KEYFRAME,
    VIDEO_FLAG_LTR_MARK,
};
use vibe_quic_core::{
    VIBE_ERR_EINVAL, VibeCAbrDecision, VibeCServerInputEvent, vibe_client_close,
    vibe_client_confirm_ltr_decoded, vibe_client_connect_and_launch,
    vibe_client_notify_path_handover_ex, vibe_client_pop_video_frame,
    vibe_client_send_pointer_key_and_wheel, vibe_free_string, vibe_gcc_create, vibe_gcc_destroy,
    vibe_gcc_mark_server_ltr, vibe_gcc_step_burst, vibe_identity_destroy, vibe_identity_generate,
    vibe_server_authorize_ed25519, vibe_server_pop_input_event,
    vibe_server_send_video_frame_packetized_ex, vibe_server_start, vibe_server_stop,
};

use crate::{
    DEFAULT_ANDROID_LOG_FILTER, LOGGER_INIT,
    platform_media_sink::default_platform_media_sink,
    vibe_jni::*,
    vibe_jni_input::jint_to_u32_bits,
};

/// `ABI-R4-01` Static JNI method descriptor table paired 1-to-1 with Android
/// `com.limelight.vibe.VibeQuicNativeBridge` (all native methods).
pub(crate) const DESCRIPTOR_CHECKS: &[(&str, &str)] = &[
    (
        "nativeLoadOrGenerateEd25519Identity",
        "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
    ),
    ("nativeDestroyIdentity", "(J)V"),
    (
        "nativePairWithServer",
        "(Ljava/lang/String;JLjava/lang/String;Ljava/lang/String;J)Ljava/lang/String;",
    ),
    (
        "nativePairWithEnrollmentUri",
        "(Ljava/lang/String;JLjava/lang/String;J)Ljava/lang/String;",
    ),
    (
        "nativeConnectAndLaunchWithCatalog",
        "(Ljava/lang/String;JLjava/lang/String;IIIIILjava/lang/String;)J",
    ),
    ("nativeMicUplinkActive", "(J)Z"),
    ("nativePerformancePlan", "(J)J"),
    ("nativePatchPresented", "(JII)I"),
    ("nativeHostDisplayMode", "(J)J"),
    ("nativeNetworkDebugJson", "(JZ)Ljava/lang/String;"),
    ("nativeActiveRoute", "(J)Ljava/lang/String;"),
    ("nativePrewarmMesh", "(Ljava/lang/String;Ljava/lang/String;)I"),
    ("nativeQueryApps", "(Ljava/lang/String;JLjava/lang/String;)Ljava/lang/String;"),
    ("nativeDisplayScale", "(JII[I)J"),
    ("nativeNetworkTiming", "(J)J"),
    ("nativeMediaLoss", "(J)J"),
    ("nativeStreamQuality", "(J)I"),
    ("nativeVideoStage", "(JIII)J"),
    ("nativeRequestVideoRepair", "(J)I"),
    ("nativeApplyExperiments", "(JI)J"),
    ("nativeSetCursorMode", "(JZ)I"),
    ("nativeWaitCursor", "(J[I)[B"),
    ("nativeClipboard", "(JI[B)[B"),
    ("nativeReconfigureSessionEx", "(JIIIIIZIIII)I"),
    ("nativeSetRelayPolicy", "(JZI)I"),
    ("nativeSetHostPrivacyCurtain", "(JZ)I"),
    ("nativeSetHostPrivacyScreen", "(JZZ)I"),
    ("nativeSetHostAudioOutputMode", "(JI)I"),
    ("nativeProbeDirectStunEndpoint", "(Ljava/lang/String;II)I"),
    ("nativeProbeHostEndpointIdentity", "(Ljava/lang/String;II)Ljava/lang/String;"),
    ("nativeNotifyPathHandover", "(JJILjava/lang/String;)I"),
    ("nativeConfirmHardwareLtrDecoded", "(JIII)I"),
    ("nativeSetWireObservability", "(JZI)I"),
    ("nativeSendUplinkMicWithFlags", "(JIIII[B)I"),
    ("nativeSendTouchFrame", "(JIIJI[B)I"),
    ("nativePopVideoFrame", "(J[B[I)I"),
    ("nativeWaitVideo", "(JI)I"),
    ("nativePopAudioFrame", "(J[B[I)I"),
    ("nativeWaitAudio", "(JI)I"),
    ("nativePollE2eDiagnosticJson", "(JIII)Ljava/lang/String;"),
    ("nativeCloseSession", "(J)V"),
    ("nativeDropSessionAbrupt", "(J)V"),
    ("nativeSendImeUtf8Commit", "(JLjava/lang/String;)I"),
    ("nativeSendControllerSnapshot", "(JIIIIISSSS)I"),
    ("nativeSetGamepadCapabilities", "(JII)I"),
    ("nativeAllowedGamepadCapabilities", "(JI)I"),
    ("nativeSendGamepadMotion", "(JIIJFFF)I"),
    ("nativePopGamepadRumble", "(J)J"),
    ("nativeSendPointerKeyAndWheel", "(JIIIIIIIIZZII)I"),
    ("nativeSendKeyAllUpSync", "(JII)I"),
    ("nativeFileSessionConnect", "(Ljava/lang/String;JLjava/lang/String;)J"),
    ("nativeFileSessionClose", "(J)V"),
    ("nativeFileListDirJson", "(JZLjava/lang/String;)Ljava/lang/String;"),
    ("nativeFileWalkDirJson", "(JZLjava/lang/String;)Ljava/lang/String;"),
    ("nativeFileMkdir", "(JZLjava/lang/String;Ljava/lang/String;)I"),
    (
        "nativeFileTransferOpen",
        "(JZZLjava/lang/String;JLjava/lang/String;)Ljava/lang/String;",
    ),
    ("nativeFileTransferIo", "(JZ[BI)J"),
    ("nativeFileTransferEnd", "(JZZ)Ljava/lang/String;"),
    ("nativePopHostFileOfferJson", "(J)Ljava/lang/String;"),
];

trait JniTypeToken {
    const TOKEN: &'static str;
}
impl JniTypeToken for () {
    const TOKEN: &'static str = "V";
}
impl JniTypeToken for jint {
    const TOKEN: &'static str = "I";
}
impl JniTypeToken for jfloat {
    const TOKEN: &'static str = "F";
}
impl JniTypeToken for jlong {
    const TOKEN: &'static str = "J";
}
impl JniTypeToken for jshort {
    const TOKEN: &'static str = "S";
}
impl JniTypeToken for jboolean {
    const TOKEN: &'static str = "Z";
}
impl JniTypeToken for jstring {
    const TOKEN: &'static str = "Ljava/lang/String;";
}
impl JniTypeToken for JString<'_> {
    const TOKEN: &'static str = "Ljava/lang/String;";
}
impl JniTypeToken for JByteArray<'_> {
    const TOKEN: &'static str = "[B";
}
impl JniTypeToken for JIntArray<'_> {
    const TOKEN: &'static str = "[I";
}

macro_rules! assert_jni_desc {
    ($counter:ident, $name:literal, $fn_item:ident, ($($arg:ty),*) -> $ret:ty, $expected:literal) => {{
        let _checked: extern "system" fn(JNIEnv<'static>, JClass<'static>, $($arg),*) -> $ret = $fn_item;
        let mut actual = String::from("(");
        $(actual.push_str(<$arg as JniTypeToken>::TOKEN);)*
        actual.push(')');
        // JNI's raw jstring and jbyteArray are both jobject aliases in jni-sys.
        // Preserve the declared return token and still check the exported function type above.
        actual.push_str(match stringify!($ret) {
            "jbyteArray" => "[B",
            _ => <$ret as JniTypeToken>::TOKEN,
        });
        assert_eq!(actual, $expected, "JNI descriptor mismatch on {}", $name);
        let table_entry = DESCRIPTOR_CHECKS
            .iter()
            .find(|&&(n, _)| n == $name)
            .unwrap_or_else(|| panic!("{} missing from DESCRIPTOR_CHECKS", $name));
        assert_eq!(table_entry.1, $expected, "DESCRIPTOR_CHECKS entry mismatch on {}", $name);
        $counter += 1;
    }};
}

#[test]
fn test_static_jni_method_descriptor_table_exact_alignment() {
    let mut verified = 0usize;
    assert_jni_desc!(verified, "nativeLoadOrGenerateEd25519Identity", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeLoadOrGenerateEd25519Identity, (JString<'static>, JString<'static>) -> jstring, "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeDestroyIdentity", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDestroyIdentity, (jlong) -> (), "(J)V");
    assert_jni_desc!(verified, "nativePairWithServer", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePairWithServer, (JString<'static>, jlong, JString<'static>, JString<'static>, jlong) -> jstring, "(Ljava/lang/String;JLjava/lang/String;Ljava/lang/String;J)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativePairWithEnrollmentUri", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePairWithEnrollmentUri, (JString<'static>, jlong, JString<'static>, jlong) -> jstring, "(Ljava/lang/String;JLjava/lang/String;J)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeConnectAndLaunchWithCatalog", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog, (JString<'static>, jlong, JString<'static>, jint, jint, jint, jint, jint, JString<'static>) -> jlong, "(Ljava/lang/String;JLjava/lang/String;IIIIILjava/lang/String;)J");
    assert_jni_desc!(verified, "nativePatchPresented", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePatchPresented, (jlong,jint,jint) -> jint, "(JII)I");
    assert_jni_desc!(verified, "nativeMicUplinkActive", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive, (jlong) -> jboolean, "(J)Z");
    assert_jni_desc!(verified, "nativePerformancePlan", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePerformancePlan, (jlong) -> jlong, "(J)J");
    assert_jni_desc!(verified, "nativeHostDisplayMode", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeHostDisplayMode, (jlong) -> jlong, "(J)J");
    assert_jni_desc!(verified, "nativeNetworkDebugJson", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNetworkDebugJson, (jlong, jboolean) -> jstring, "(JZ)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeActiveRoute", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeActiveRoute, (jlong) -> jstring, "(J)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativePrewarmMesh", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePrewarmMesh, (JString<'static>, JString<'static>) -> jint, "(Ljava/lang/String;Ljava/lang/String;)I");
    assert_jni_desc!(verified, "nativeQueryApps", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeQueryApps, (JString<'static>, jlong, JString<'static>) -> jstring, "(Ljava/lang/String;JLjava/lang/String;)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeDisplayScale", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDisplayScale, (jlong, jint, jint, JIntArray) -> jlong, "(JII[I)J");
    assert_jni_desc!(verified, "nativeNetworkTiming", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNetworkTiming, (jlong) -> jlong, "(J)J");
    assert_jni_desc!(verified, "nativeVideoStage", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeVideoStage, (jlong, jint, jint, jint) -> jlong, "(JIII)J");
    assert_jni_desc!(verified, "nativeMediaLoss", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMediaLoss, (jlong) -> jlong, "(J)J");
    assert_jni_desc!(verified, "nativeStreamQuality", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeStreamQuality, (jlong) -> jint, "(J)I");
    assert_jni_desc!(verified, "nativeRequestVideoRepair", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeRequestVideoRepair, (jlong) -> jint, "(J)I");
    assert_jni_desc!(verified, "nativeApplyExperiments", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeApplyExperiments, (jlong, jint) -> jlong, "(JI)J");
    assert_jni_desc!(verified, "nativeSetCursorMode", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetCursorMode, (jlong, jboolean) -> jint, "(JZ)I");
    assert_jni_desc!(verified, "nativeWaitCursor", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitCursor, (jlong, JIntArray) -> jbyteArray, "(J[I)[B");
    assert_jni_desc!(verified, "nativeClipboard", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeClipboard, (jlong, jint, JByteArray) -> jbyteArray, "(JI[B)[B");
    assert_jni_desc!(verified, "nativeReconfigureSessionEx", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeReconfigureSessionEx, (jlong, jint, jint, jint, jint, jint, jboolean, jint, jint, jint, jint) -> jint, "(JIIIIIZIIII)I");
    assert_jni_desc!(verified, "nativeSetRelayPolicy", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetRelayPolicy, (jlong, jboolean, jint) -> jint, "(JZI)I");
    assert_jni_desc!(verified, "nativeSetHostPrivacyCurtain", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyCurtain, (jlong, jboolean) -> jint, "(JZ)I");
    assert_jni_desc!(verified, "nativeSetHostPrivacyScreen", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyScreen, (jlong, jboolean, jboolean) -> jint, "(JZZ)I");
    assert_jni_desc!(verified, "nativeSetHostAudioOutputMode", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostAudioOutputMode, (jlong, jint) -> jint, "(JI)I");
    assert_jni_desc!(verified, "nativeProbeDirectStunEndpoint", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeDirectStunEndpoint, (JString<'static>, jint, jint) -> jint, "(Ljava/lang/String;II)I");
    assert_jni_desc!(verified, "nativeProbeHostEndpointIdentity", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeHostEndpointIdentity, (JString<'static>, jint, jint) -> jstring, "(Ljava/lang/String;II)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeNotifyPathHandover", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeNotifyPathHandover, (jlong, jlong, jint, JString<'static>) -> jint, "(JJILjava/lang/String;)I");
    assert_jni_desc!(verified, "nativeConfirmHardwareLtrDecoded", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConfirmHardwareLtrDecoded, (jlong, jint, jint, jint) -> jint, "(JIII)I");
    assert_jni_desc!(verified, "nativeSetWireObservability", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetWireObservability, (jlong, jboolean, jint) -> jint, "(JZI)I");
    assert_jni_desc!(verified, "nativeSendUplinkMicWithFlags", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendUplinkMicWithFlags, (jlong, jint, jint, jint, jint, JByteArray<'static>) -> jint, "(JIIII[B)I");
    assert_jni_desc!(verified, "nativeSendTouchFrame", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame, (jlong, jint, jint, jlong, jint, JByteArray<'static>) -> jint, "(JIIJI[B)I");
    assert_jni_desc!(verified, "nativeWaitVideo", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitVideo, (jlong, jint) -> jint, "(JI)I");
    assert_jni_desc!(verified, "nativePopVideoFrame", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame, (jlong, JByteArray<'static>, JIntArray<'static>) -> jint, "(J[B[I)I");
    assert_jni_desc!(verified, "nativeWaitAudio", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeWaitAudio, (jlong, jint) -> jint, "(JI)I");
    assert_jni_desc!(verified, "nativePopAudioFrame", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopAudioFrame, (jlong, JByteArray<'static>, JIntArray<'static>) -> jint, "(J[B[I)I");
    assert_jni_desc!(verified, "nativePollE2eDiagnosticJson", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePollE2eDiagnosticJson, (jlong, jint, jint, jint) -> jstring, "(JIII)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeCloseSession", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeCloseSession, (jlong) -> (), "(J)V");
    assert_jni_desc!(verified, "nativeDropSessionAbrupt", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeDropSessionAbrupt, (jlong) -> (), "(J)V");
    assert_jni_desc!(verified, "nativeSendImeUtf8Commit", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendImeUtf8Commit, (jlong, JString<'static>) -> jint, "(JLjava/lang/String;)I");
    assert_jni_desc!(verified, "nativeSendControllerSnapshot", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendControllerSnapshot, (jlong, jint, jint, jint, jint, jint, jshort, jshort, jshort, jshort) -> jint, "(JIIIIISSSS)I");
    assert_jni_desc!(verified, "nativeSetGamepadCapabilities", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetGamepadCapabilities, (jlong, jint, jint) -> jint, "(JII)I");
    assert_jni_desc!(verified, "nativeAllowedGamepadCapabilities", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeAllowedGamepadCapabilities, (jlong, jint) -> jint, "(JI)I");
    assert_jni_desc!(verified, "nativeSendGamepadMotion", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendGamepadMotion, (jlong, jint, jint, jlong, jfloat, jfloat, jfloat) -> jint, "(JIIJFFF)I");
    assert_jni_desc!(verified, "nativePopGamepadRumble", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopGamepadRumble, (jlong) -> jlong, "(J)J");
    assert_jni_desc!(verified, "nativeSendPointerKeyAndWheel", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendPointerKeyAndWheel, (jlong, jint, jint, jint, jint, jint, jint, jint, jint, jboolean, jboolean, jint, jint) -> jint, "(JIIIIIIIIZZII)I");
    assert_jni_desc!(verified, "nativeSendKeyAllUpSync", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendKeyAllUpSync, (jlong, jint, jint) -> jint, "(JII)I");
    assert_jni_desc!(verified, "nativeFileSessionConnect", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileSessionConnect, (JString<'static>, jlong, JString<'static>) -> jlong, "(Ljava/lang/String;JLjava/lang/String;)J");
    assert_jni_desc!(verified, "nativeFileSessionClose", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileSessionClose, (jlong) -> (), "(J)V");
    assert_jni_desc!(verified, "nativeFileListDirJson", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileListDirJson, (jlong, jboolean, JString<'static>) -> jstring, "(JZLjava/lang/String;)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeFileWalkDirJson", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileWalkDirJson, (jlong, jboolean, JString<'static>) -> jstring, "(JZLjava/lang/String;)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeFileMkdir", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileMkdir, (jlong, jboolean, JString<'static>, JString<'static>) -> jint, "(JZLjava/lang/String;Ljava/lang/String;)I");
    assert_jni_desc!(verified, "nativeFileTransferOpen", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferOpen, (jlong, jboolean, jboolean, JString<'static>, jlong, JString<'static>) -> jstring, "(JZZLjava/lang/String;JLjava/lang/String;)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativeFileTransferIo", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferIo, (jlong, jboolean, JByteArray<'static>, jint) -> jlong, "(JZ[BI)J");
    assert_jni_desc!(verified, "nativeFileTransferEnd", Java_com_limelight_vibe_VibeQuicNativeBridge_nativeFileTransferEnd, (jlong, jboolean, jboolean) -> jstring, "(JZZ)Ljava/lang/String;");
    assert_jni_desc!(verified, "nativePopHostFileOfferJson", Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopHostFileOfferJson, (jlong) -> jstring, "(J)Ljava/lang/String;");
    assert_eq!(verified, DESCRIPTOR_CHECKS.len());
    assert_eq!(DESCRIPTOR_CHECKS.len(), 59);
}

#[test]
fn test_android_log_filter_warn_enabled_and_host_mock_media_sink() {
    LazyLock::force(&LOGGER_INIT);
    assert_eq!(DEFAULT_ANDROID_LOG_FILTER, log::LevelFilter::Warn);
    assert!(log::max_level() >= log::LevelFilter::Warn);

    let sink = default_platform_media_sink();
    assert_eq!(sink.backend_label(), "host-x86_64-pure-memory-mock-sink");
    assert!(!sink.submit_access_unit(1, 0, 0));
    assert!(sink.submit_access_unit(1, 10_000, 1024));
    assert!(sink.submit_pcm_frames(480));
    assert_eq!(sink.submitted_video_frames(), 1);
    assert_eq!(sink.submitted_audio_samples(), 480);
}

#[test]
fn test_jni_round3_cumulative_wheel_273_notch_wrap_14arg_video_and_hw_ltr_confirm() {
    assert_eq!(jint_to_u32_bits(0), 0);
    assert_eq!(jint_to_u32_bits(i32::MIN), 0x8000_0000);
    assert_eq!(jint_to_u32_bits(-1), u32::MAX);

    let gcc_h = vibe_gcc_create(50_000, 3_000, 6_000, 5);
    let high_fid_jint: jint = 0x8000_0077u32 as jint;
    assert_eq!(
        vibe_gcc_mark_server_ltr(gcc_h, jint_to_u32_bits(high_fid_jint)),
        0
    );
    let mut dec = VibeCAbrDecision {
        state: 0,
        target_max_bitrate_kbps: 0,
        min_floor_bitrate_kbps: 0,
        recommended_encoder_bitrate_kbps: 0,
        single_frame_vbv_bytes: 0,
        recommended_fec_pct: 0,
        recovery_kind: 0,
        repair_ltr_slot: 0,
        next_ltr_mark_slot: 0,
        repair_ltr_frame_id: 0,
        observed_recv_rate_kbps: 0,
        trendline_slope_x1000: 0,
        gamma_x1000: 0,
        loss_permille: 0,
    };
    assert_eq!(
        unsafe {
            vibe_gcc_step_burst(
                gcc_h,
                jint_to_u32_bits(0xFFFF_FFFEu32 as jint),
                10_000,
                20_000,
                1_000,
                1_000,
                8,
                1200,
                2,
                0,
                0,
                jint_to_u32_bits(high_fid_jint),
                &mut dec,
            )
        },
        0
    );
    assert_eq!(dec.repair_ltr_frame_id, 0x8000_0077);
    assert_eq!(dec.next_ltr_mark_slot, 1);
    vibe_gcc_destroy(gcc_h);

    let srv_cn = CString::new("jni-srv-r3").unwrap();
    let cli_cn = CString::new("jni-cli-r3").unwrap();
    let (mut srv_pub, mut cli_pub) = (std::ptr::null_mut(), std::ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("JNI-R3-Host").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, host_c.as_ptr(), &mut port) };
    let cli_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );

    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let mut init_kbps: u32 = 0;
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli_id,
            srv_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            25_000,
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);

    let neg_seq_1: jint = 0xFFFF_FFF0u32 as jint;
    let neg_seq_2: jint = 0xFFFF_FFF1u32 as jint;
    let neg_seq_3: jint = 0xFFFF_FFF2u32 as jint;
    let neg_seq_4: jint = 0xFFFF_FFF3u32 as jint;
    let neg_seq_5: jint = 0xFFFF_FFF4u32 as jint;
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h, 0, jint_to_u32_bits(neg_seq_1), 100, 100, 0, 0, 0, 0, 0, 0, 0, 0,
        ),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            jint_to_u32_bits(neg_seq_2),
            145,
            80,
            POINTER_HAS_WHEEL_RX_RY,
            -120,
            240,
            1,
            1,
            1,
            1,
            0x25 | KEY_EDGE_EXTENDED_E0,
        ),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            jint_to_u32_bits(neg_seq_3),
            150,
            80,
            POINTER_HAS_WHEEL_RX_RY,
            -120,
            240,
            1,
            1,
            0,
            2,
            0x25 | KEY_EDGE_EXTENDED_E0,
        ),
        0
    );
    let cum_273: jint = 32_760;
    let cum_274: jint = 32_880;
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            jint_to_u32_bits(neg_seq_4),
            150,
            80,
            0,
            cum_273 as i16,
            0,
            1,
            0,
            0,
            0,
            0,
        ),
        0
    );
    assert_eq!(
        vibe_client_send_pointer_key_and_wheel(
            cli_h,
            0,
            jint_to_u32_bits(neg_seq_5),
            150,
            80,
            0,
            cum_274 as i16,
            0,
            1,
            0,
            0,
            0,
            0,
        ),
        0
    );
    assert_eq!(
        unsafe { vibe_client_notify_path_handover_ex(cli_h, 4321, 7, addr_c.as_ptr()) },
        0
    );
    std::thread::sleep(Duration::from_millis(20));

    let idr = [0, 0, 0, 1, 0x65, 0xAA, 0xBB];
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                0,
                0x8000_0001,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
                0,
                0,
                0,
                0,
                300,
                80,
                700,
                40,
                idr.as_ptr(),
                idr.len(),
            )
        } >= 1
    );

    let deadline = Instant::now() + Duration::from_millis(500);
    // All five pointer snapshots and two reliable keyboard transitions must
    // survive. QUIC need not deliver the two channels in lockstep.
    let mut popped_events = Vec::with_capacity(7);
    let (mut v_tid, mut v_fid, mut v_flags, mut v_slot) = (0u8, 0u32, 0u8, -1i8);
    let mut v_buf = [0u8; 64];
    let mut v_len: isize = 0;
    while Instant::now() < deadline && (popped_events.len() < 7 || v_len <= 0) {
        while popped_events.len() < 7 {
            let mut ev = VibeCServerInputEvent::default();
            if unsafe { vibe_server_pop_input_event(srv_h, &mut ev) } == 1 {
                popped_events.push(ev);
            } else {
                break;
            }
        }
        if v_len <= 0 {
            v_len = unsafe {
                vibe_client_pop_video_frame(
                    cli_h,
                    &mut v_tid,
                    &mut v_fid,
                    &mut v_flags,
                    &mut v_slot,
                    v_buf.as_mut_ptr(),
                    v_buf.len(),
                )
            };
        }
        if popped_events.len() < 7 || v_len <= 0 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    let keys: Vec<_> = popped_events.iter().filter(|e| e.has_key_edge != 0)
        .map(|e| (e.edge_vk_code, e.edge_is_down)).collect();
    let left = 0x25 | KEY_EDGE_EXTENDED_E0;
    assert_eq!(keys, [(left, 1), (left, 0)]);
    popped_events.retain(|e| e.has_key_edge == 0);
    assert_eq!(popped_events.len(), 5);
    let (_ev_init, ev_k1, ev_k2, _ev_w273, ev_w274) = (
        popped_events[0],
        popped_events[1],
        popped_events[2],
        popped_events[3],
        popped_events[4],
    );
    assert_eq!((ev_k1.dx_or_abs_x, ev_k1.dy_or_abs_y), (45, -20));
    assert_eq!((ev_k1.wheel_v_120, ev_k1.wheel_h_120), (-120, 240));
    assert_eq!((ev_k2.wheel_v_120, ev_k2.wheel_h_120), (0, 0));
    assert_eq!((ev_k2.dx_or_abs_x, ev_k2.dy_or_abs_y), (5, 0));
    assert_eq!((ev_k1.button_flags, ev_k2.button_flags), (1, 1));
    assert_eq!(
        ev_w274.wheel_v_120, 120,
        "274th notch across i16::MAX boundary must wrap cleanly to +120"
    );

    assert_eq!((v_len, v_fid, v_slot), (7, 0x8000_0001, 0));
    assert_eq!(vibe_client_confirm_ltr_decoded(cli_h, 0, 0, 0x8000_0001), 0);
    assert_eq!(
        vibe_client_confirm_ltr_decoded(cli_h, 0, 4, 0x8000_0001),
        VIBE_ERR_EINVAL
    );

    let _: *mut c_char = std::ptr::null_mut();
    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}

#[test]
fn test_r6_d1_jni_pause_e1_0x0213_bare_0x0200_and_extended_e0_end_to_end_unmasked() {
    use jni::sys::JNI_TRUE;
    use vibe_quic_core::protocol::{KEY_EDGE_PAUSE_E1, VK_PAUSE};

    let srv_cn = CString::new("jni-r6-srv").unwrap();
    let cli_cn = CString::new("jni-r6-cli").unwrap();
    let (mut sp, mut cp) = (std::ptr::null_mut(), std::ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut sp) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cp) };
    let srv_hex = unsafe { CStr::from_ptr(sp).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cp).to_str().unwrap().to_owned() };
    vibe_free_string(sp);
    vibe_free_string(cp);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let mut port = 0u16;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, srv_cn.as_ptr(), &mut port) };
    let cli_c = CString::new(cli_hex).unwrap();
    assert_eq!(
        unsafe { vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT) },
        0
    );
    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let mut init_kbps = 0u32;
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(), cli_id, srv_c.as_ptr(), 1, 1920, 1080, 6_000, 20_000, &mut init_kbps,
        )
    };
    assert!(cli_h > 0);

    let mut jni_harness = crate::tests_round4_jni::MockJniHarness::new();
    for (seq, vk) in [
        (1, (KEY_EDGE_PAUSE_E1 | VK_PAUSE) as jint),
        (2, KEY_EDGE_PAUSE_E1 as jint),
        (3, (0x0D | KEY_EDGE_EXTENDED_E0) as jint),
    ] {
        assert_eq!(
            Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendPointerKeyAndWheel(
                jni_harness.env(),
                JClass::default(),
                cli_h as jlong,
                0,
                seq,
                0,
                0,
                0,
                0,
                0,
                0,
                JNI_TRUE,
                JNI_TRUE,
                seq,
                vk,
            ),
            0
        );
    }

    let mut received = Vec::new();
    let dl = Instant::now() + Duration::from_millis(400);
    while Instant::now() < dl && received.len() < 3 {
        let mut ev = VibeCServerInputEvent::default();
        while unsafe { vibe_server_pop_input_event(srv_h, &mut ev) } == 1 {
            if ev.has_key_edge != 0 {
                received.push(ev.edge_vk_code);
            }
        }
        if received.len() < 3 {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert_eq!(
        received,
        vec![0x0213, 0x0213, 0x010D],
        "JNI -> QUIC wire -> C-ABI VibeCServerInputEvent must preserve 0x0213, normalize bare 0x0200 -> 0x0213, and preserve 0x010D!"
    );

    Java_com_limelight_vibe_VibeQuicNativeBridge_nativeCloseSession(
        jni_harness.env(),
        JClass::default(),
        cli_h as jlong,
    );
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}

#[test]
fn gcc_ltr_slots_alternate_without_an_android_side_controller() {
    let handle = vibe_quic_core::vibe_gcc_create(80_000, 4_000, 12_000, 0);
    assert_ne!(handle, 0);
    for (id, slot) in [(10, 0), (20, 1), (30, 0)] {
        assert_eq!(vibe_quic_core::vibe_gcc_mark_server_ltr(handle, id), slot);
    }
    vibe_quic_core::vibe_gcc_destroy(handle);
}
