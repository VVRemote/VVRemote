//! End-to-End JNI Unit Tests (`< 820` lines) exercising:
//! - `Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame` (`(JIIJI[B)I`, both legacy
//!   `40 B * N` and `[P2-1 & P2-2]` `16 B + 48 B * 32 = 1,552 B` aligned batch with major/minor axes),
//! - `Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendUplinkMicWithFlags` (`(JIIII[B)I`,
//!   `[P1-2]` `164 B` `"VM"` G.711 mu-law speech envelope with `MIC_FLAG_CODEC_G711_VM = 0x10`),
//! - `Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame` (`(J[B[I)I`), and
//! - `nativeConnectAndLaunchWithCatalog` fail-closed `-403L` on Ed25519 pin mismatch.

use std::ffi::{CStr, CString};
use std::ptr;
use std::time::{Duration, Instant};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JIntArray, JString};
use jni::sys::{
    JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6, JNINativeInterface_, jarray, jboolean, jbyte,
    jbyteArray, jclass, jint, jintArray, jlong, jobject, jsize, jstring, jthrowable,
};
use vibe_quic_core::audio_duplex::{
    MIC_FLAG_CLIENT_HW_AEC_ACTIVE, MIC_FLAG_CODEC_G711_VM, MIC_FLAG_VAD_SPEECH,
};
use vibe_quic_core::packetizer::ReassembledVideoFrame;
use vibe_quic_core::protocol::{PERM_ALL_DEFAULT, VIDEO_FLAG_KEYFRAME, VIDEO_FLAG_LTR_MARK};
use vibe_quic_core::{
    VIBE_ERR_EINVAL, VIBE_ERR_ENOSPC, VSP_TOUCH_PHASE_DOWN, VSP_TOUCH_PHASE_MOVE,
    VSP_TOUCH_TOOL_FINGER, VSP_TOUCH_TOOL_PEN_STYLUS, VibeCTouchContact, VibeCTouchFrameInfo,
    VibeCUplinkMicInfo, get_client, vibe_client_close, vibe_client_connect_and_launch,
    vibe_client_connect_and_launch_with_catalog,
    vibe_free_string, vibe_identity_destroy, vibe_identity_generate, vibe_server_authorize_ed25519,
    vibe_server_pop_touch_frame, vibe_server_pop_uplink_mic,
    vibe_server_send_video_frame_packetized_ex, vibe_server_start, vibe_server_stop,
};

use crate::vibe_jni::{
    Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog,
    Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame,
    Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame,
    Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendUplinkMicWithFlags,
};

#[repr(C)]
struct MockByteArrayObj {
    kind: u32,
    data: Vec<jbyte>,
}

#[repr(C)]
struct MockIntArrayObj {
    kind: u32,
    data: Vec<jint>,
}

const KIND_BYTE_ARRAY: u32 = 0xB17E_0001;
const KIND_INT_ARRAY: u32 = 0x1A74_0002;

unsafe extern "system" fn mock_get_version(_env: *mut jni::sys::JNIEnv) -> jint {
    JNI_VERSION_1_6
}

unsafe extern "system" fn mock_exception_check(_env: *mut jni::sys::JNIEnv) -> jboolean {
    JNI_FALSE
}

unsafe extern "system" fn mock_exception_occurred(_env: *mut jni::sys::JNIEnv) -> jthrowable {
    ptr::null_mut()
}

unsafe extern "system" fn mock_exception_clear(_env: *mut jni::sys::JNIEnv) {}

unsafe extern "system" fn mock_get_array_length(
    _env: *mut jni::sys::JNIEnv,
    array: jarray,
) -> jsize {
    if array.is_null() {
        return 0;
    }
    let kind = unsafe { *(array as *const u32) };
    match kind {
        KIND_BYTE_ARRAY => unsafe { (&*(array as *const MockByteArrayObj)).data.len() as jsize },
        KIND_INT_ARRAY => unsafe { (&*(array as *const MockIntArrayObj)).data.len() as jsize },
        _ => 0,
    }
}

unsafe extern "system" fn mock_get_byte_array_region(
    _env: *mut jni::sys::JNIEnv,
    array: jbyteArray,
    start: jsize,
    len: jsize,
    buf: *mut jbyte,
) {
    let obj = unsafe { &*(array as *const MockByteArrayObj) };
    let (s, l) = (start as usize, len as usize);
    unsafe {
        ptr::copy_nonoverlapping(obj.data[s..s + l].as_ptr(), buf, l);
    }
}

unsafe extern "system" fn mock_set_byte_array_region(
    _env: *mut jni::sys::JNIEnv,
    array: jbyteArray,
    start: jsize,
    len: jsize,
    buf: *const jbyte,
) {
    let obj = unsafe { &mut *(array as *mut MockByteArrayObj) };
    let (s, l) = (start as usize, len as usize);
    unsafe {
        ptr::copy_nonoverlapping(buf, obj.data[s..s + l].as_mut_ptr(), l);
    }
}

unsafe extern "system" fn mock_set_int_array_region(
    _env: *mut jni::sys::JNIEnv,
    array: jintArray,
    start: jsize,
    len: jsize,
    buf: *const jint,
) {
    let obj = unsafe { &mut *(array as *mut MockIntArrayObj) };
    let (s, l) = (start as usize, len as usize);
    unsafe {
        ptr::copy_nonoverlapping(buf, obj.data[s..s + l].as_mut_ptr(), l);
    }
}

#[repr(C)]
struct MockStringObj {
    cstr: CString,
}

unsafe extern "system" fn mock_find_class(
    _env: *mut jni::sys::JNIEnv,
    _name: *const std::ffi::c_char,
) -> jclass {
    std::ptr::dangling_mut::<jni::sys::_jobject>()
}

unsafe extern "system" fn mock_get_object_class(
    _env: *mut jni::sys::JNIEnv,
    _obj: jobject,
) -> jclass {
    std::ptr::dangling_mut::<jni::sys::_jobject>()
}

unsafe extern "system" fn mock_is_assignable_from(
    _env: *mut jni::sys::JNIEnv,
    _sub: jclass,
    _sup: jclass,
) -> jboolean {
    JNI_TRUE
}

unsafe extern "system" fn mock_delete_local_ref(_env: *mut jni::sys::JNIEnv, _obj: jobject) {}

unsafe extern "system" fn mock_get_string_utf_chars(
    _env: *mut jni::sys::JNIEnv,
    s: jstring,
    is_copy: *mut jboolean,
) -> *const std::ffi::c_char {
    if !is_copy.is_null() {
        unsafe {
            *is_copy = JNI_FALSE;
        }
    }
    unsafe { (&*(s as *const MockStringObj)).cstr.as_ptr() }
}

unsafe extern "system" fn mock_release_string_utf_chars(
    _env: *mut jni::sys::JNIEnv,
    _s: jstring,
    _chars: *const std::ffi::c_char,
) {
}

pub(crate) struct MockJniHarness {
    vtable: Box<JNINativeInterface_>,
    env_ptr: *const JNINativeInterface_,
}

impl MockJniHarness {
    pub(crate) fn new() -> Self {
        let mut vt: JNINativeInterface_ = unsafe { std::mem::zeroed() };
        vt.GetVersion = Some(mock_get_version);
        vt.ExceptionCheck = Some(mock_exception_check);
        vt.ExceptionOccurred = Some(mock_exception_occurred);
        vt.ExceptionClear = Some(mock_exception_clear);
        vt.GetArrayLength = Some(mock_get_array_length);
        vt.GetByteArrayRegion = Some(mock_get_byte_array_region);
        vt.SetByteArrayRegion = Some(mock_set_byte_array_region);
        vt.SetIntArrayRegion = Some(mock_set_int_array_region);
        vt.FindClass = Some(mock_find_class);
        vt.GetObjectClass = Some(mock_get_object_class);
        vt.IsAssignableFrom = Some(mock_is_assignable_from);
        vt.DeleteLocalRef = Some(mock_delete_local_ref);
        vt.GetStringUTFChars = Some(mock_get_string_utf_chars);
        vt.ReleaseStringUTFChars = Some(mock_release_string_utf_chars);
        let vtable = Box::new(vt);
        let env_ptr: *const JNINativeInterface_ = &*vtable;
        Self { vtable, env_ptr }
    }

    pub(crate) fn env(&mut self) -> JNIEnv<'_> {
        let _ = &self.vtable;
        unsafe { JNIEnv::from_raw((&mut self.env_ptr) as *mut *const JNINativeInterface_).unwrap() }
    }
}

fn pack_contact_le40(c: &VibeCTouchContact, out: &mut Vec<jbyte>) {
    let mut push4 = |bytes: [u8; 4]| {
        for b in bytes {
            out.push(b as jbyte);
        }
    };
    push4(c.pointer_id.to_le_bytes());
    push4(c.tool_type.to_le_bytes());
    push4(c.phase.to_le_bytes());
    push4(c.norm_x.to_le_bytes());
    push4(c.norm_y.to_le_bytes());
    push4(c.pressure.to_le_bytes());
    push4(c.tilt_x_deg.to_le_bytes());
    push4(c.tilt_y_deg.to_le_bytes());
    push4(c.twist_deg.to_le_bytes());
    push4(c.barrel_buttons.to_le_bytes());
}

fn pack_aligned_touch_batch_v12(
    client_ts_us: u64,
    frame_seq: u32,
    track_id: u8,
    contacts: &[(VibeCTouchContact, f32, f32)],
) -> Vec<jbyte> {
    let mut out = Vec::with_capacity(16 + contacts.len() * 48);
    for b in client_ts_us.to_le_bytes() {
        out.push(b as jbyte);
    }
    for b in frame_seq.to_le_bytes() {
        out.push(b as jbyte);
    }
    out.push(track_id as jbyte);
    out.push(contacts.len() as jbyte);
    out.push(0);
    out.push(0);
    for (c, major, minor) in contacts {
        pack_contact_le40(c, &mut out);
        for b in major.to_le_bytes() {
            out.push(b as jbyte);
        }
        for b in minor.to_le_bytes() {
            out.push(b as jbyte);
        }
    }
    out
}

#[test]
fn test_abi_r4_01_native_send_touch_frame_and_native_pop_video_frame_end_to_end() {
    let mut jni_harness = MockJniHarness::new();

    let srv_cn = CString::new("jni-r4-srv").unwrap();
    let cli_cn = CString::new("jni-r4-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (ptr::null_mut(), ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let host_c = CString::new("JNI-R4-Host").unwrap();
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
        vibe_client_connect_and_launch_with_catalog(
            addr_c.as_ptr(),
            cli_id,
            srv_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            25_000,
            cr#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#.as_ptr(),
            &mut init_kbps,
        )
    };
    assert!(cli_h > 0);

    let expected_contacts = [
        VibeCTouchContact {
            pointer_id: 3,
            tool_type: VSP_TOUCH_TOOL_PEN_STYLUS,
            phase: VSP_TOUCH_PHASE_DOWN,
            norm_x: 0.25,
            norm_y: 0.75,
            pressure: 0.875,
            tilt_x_deg: -18,
            tilt_y_deg: 27,
            twist_deg: 210,
            barrel_buttons: 0x05,
        },
        VibeCTouchContact {
            pointer_id: 4,
            tool_type: VSP_TOUCH_TOOL_FINGER,
            phase: VSP_TOUCH_PHASE_MOVE,
            norm_x: 0.625,
            norm_y: 0.125,
            pressure: 0.5,
            tilt_x_deg: 0,
            tilt_y_deg: 0,
            twist_deg: 0,
            barrel_buttons: 0,
        },
    ];
    let mut packed_80 = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: Vec::with_capacity(80),
    };
    for c in &expected_contacts {
        pack_contact_le40(c, &mut packed_80.data);
    }
    assert_eq!(packed_80.data.len(), 80);

    let mut short_79 = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: packed_80.data[..79].to_vec(),
    };
    let mut bad_enum_40 = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: Vec::with_capacity(40),
    };
    pack_contact_le40(
        &VibeCTouchContact {
            pointer_id: 1,
            tool_type: 0,
            phase: 9,
            norm_x: 0.5,
            norm_y: 0.5,
            pressure: 0.5,
            ..Default::default()
        },
        &mut bad_enum_40.data,
    );
    let j_packed =
        unsafe { JByteArray::from_raw((&mut packed_80 as *mut MockByteArrayObj).cast()) };
    let j_short = unsafe { JByteArray::from_raw((&mut short_79 as *mut MockByteArrayObj).cast()) };
    let j_bad_enum =
        unsafe { JByteArray::from_raw((&mut bad_enum_40 as *mut MockByteArrayObj).cast()) };
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            1,
            10,
            50_000,
            1,
            j_bad_enum,
        ),
        VIBE_ERR_EINVAL
    );
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            1,
            10,
            50_000,
            0,
            unsafe { JByteArray::from_raw(j_packed.as_raw()) },
        ),
        VIBE_ERR_EINVAL
    );
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            1,
            10,
            50_000,
            33,
            unsafe { JByteArray::from_raw(j_packed.as_raw()) },
        ),
        VIBE_ERR_EINVAL
    );
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            1,
            10,
            50_000,
            2,
            j_short,
        ),
        VIBE_ERR_EINVAL
    );

    let high_seq = 0x8000_0123u32;
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            3,
            high_seq as jint,
            987_654_321,
            2,
            j_packed,
        ),
        0
    );

    get_client(cli_h)
        .unwrap()
        .received_reassembled_frames
        .lock()
        .unwrap()
        .push_back(ReassembledVideoFrame {
            queued_at: None,
            track_id: 0,
            frame_id: 1,
            media_epoch_low4: 1,
            flags: 0,
            mark_slot: 0,
            ref_slot: 0,
            slice_count: 1,
            sideband_tlvs: Vec::new(),
            payload: Default::default(),
        });
    let mut tiny_out = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: vec![0; 64],
    };
    let mut full_out = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: vec![0; 2048],
    };
    let mut meta4 = MockIntArrayObj {
        kind: KIND_INT_ARRAY,
        data: vec![-99; 4],
    };
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            unsafe { JByteArray::from_raw((&mut full_out as *mut MockByteArrayObj).cast()) },
            unsafe { JIntArray::from_raw((&mut meta4 as *mut MockIntArrayObj).cast()) },
        ),
        0
    );

    let video_payload: Vec<u8> = (0..1500).map(|i| ((i * 41 + 9) & 0xFF) as u8).collect();
    let v_fid = 0x8000_0042u32;
    assert!(
        unsafe {
            vibe_server_send_video_frame_packetized_ex(
                srv_h,
                2,
                v_fid,
                VIDEO_FLAG_KEYFRAME | VIDEO_FLAG_LTR_MARK,
                0,
                0,
                10,
                1,
                250,
                60,
                600,
                30,
                video_payload.as_ptr(),
                video_payload.len(),
            )
        } >= 2
    );

    let deadline = Instant::now() + Duration::from_millis(500);
    let mut tf_info = VibeCTouchFrameInfo::default();
    let mut popped_contacts = [VibeCTouchContact::default(); 4];
    let mut got_touch = false;
    let mut enospc_seen = false;
    while Instant::now() < deadline && (!got_touch || !enospc_seen) {
        if !got_touch
            && unsafe {
                vibe_server_pop_touch_frame(srv_h, &mut tf_info, popped_contacts.as_mut_ptr(), 4)
            } == 1
        {
            got_touch = true;
        }
        if !enospc_seen {
            let rc = Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame(
                jni_harness.env(),
                JClass::default(),
                cli_h as i64,
                unsafe { JByteArray::from_raw((&mut tiny_out as *mut MockByteArrayObj).cast()) },
                unsafe { JIntArray::from_raw((&mut meta4 as *mut MockIntArrayObj).cast()) },
            );
            if rc == VIBE_ERR_ENOSPC {
                enospc_seen = true;
            }
        }
        if !got_touch || !enospc_seen {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(got_touch, "server must receive JNI touch frame");
    assert_eq!(
        (
            tf_info.track_id,
            tf_info.frame_seq,
            tf_info.client_ts_us,
            tf_info.contact_count
        ),
        (3, high_seq, 987_654_321, 2)
    );
    assert_eq!(&popped_contacts[..2], &expected_contacts);

    assert!(enospc_seen);
    assert_eq!(meta4.data[0], 1500);
    assert_eq!(meta4.data[1] as u32, v_fid);
    assert_ne!(meta4.data[2] & (VIDEO_FLAG_KEYFRAME as i32), 0);
    assert_eq!(meta4.data[3], 0);

    let popped_len = Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame(
        jni_harness.env(),
        JClass::default(),
        cli_h as i64,
        unsafe { JByteArray::from_raw((&mut full_out as *mut MockByteArrayObj).cast()) },
        unsafe { JIntArray::from_raw((&mut meta4 as *mut MockIntArrayObj).cast()) },
    );
    assert_eq!(popped_len, 1500);
    assert_eq!(meta4.data[0], 2);
    assert_eq!(meta4.data[1] as u32, v_fid);
    assert_ne!(meta4.data[2] & (VIDEO_FLAG_LTR_MARK as i32), 0);
    assert_eq!(meta4.data[3], 0);
    let actual_bytes: Vec<u8> = full_out.data[..1500].iter().map(|&b| b as u8).collect();
    assert_eq!(actual_bytes, video_payload);

    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativePopVideoFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            unsafe { JByteArray::from_raw((&mut full_out as *mut MockByteArrayObj).cast()) },
            unsafe { JIntArray::from_raw((&mut meta4 as *mut MockIntArrayObj).cast()) },
        ),
        0
    );

    // `[P2-1 & P2-2]` Verify 32-contact `16 + 48 * 32 = 1,552 B` aligned batch + `[P1-2]`
    // `nativeSendUplinkMicWithFlags` `164 B` `"VM"` G.711 mu-law speech envelope end-to-end:
    let mut contacts_32 = Vec::with_capacity(32);
    for idx in 0..32u32 {
        contacts_32.push((
            VibeCTouchContact {
                pointer_id: idx,
                tool_type: VSP_TOUCH_TOOL_FINGER,
                phase: VSP_TOUCH_PHASE_MOVE,
                norm_x: (idx as f32) / 32.0,
                norm_y: 1.0 - (idx as f32) / 64.0,
                pressure: 0.75,
                tilt_x_deg: -5,
                tilt_y_deg: 11,
                twist_deg: 90,
                barrel_buttons: 0,
            },
            0.125,
            0.0625,
        ));
    }
    let mut aligned_1552 = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: pack_aligned_touch_batch_v12(123_456_789, 777, 1, &contacts_32),
    };
    assert_eq!(aligned_1552.data.len(), 1_552);
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendTouchFrame(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            1,
            777,
            123_456_789,
            32,
            unsafe { JByteArray::from_raw((&mut aligned_1552 as *mut MockByteArrayObj).cast()) },
        ),
        0
    );

    let mic_active = crate::vibe_jni::Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive;
    assert_eq!(mic_active(jni_harness.env(), JClass::default(), 0), JNI_FALSE);
    assert_eq!(mic_active(jni_harness.env(), JClass::default(), cli_h as jlong), JNI_TRUE);

    let mut vm_164 = vec![0x55 as jbyte; 164];
    vm_164[0] = b'V' as jbyte;
    vm_164[1] = b'M' as jbyte;
    vm_164[2] = 0x07;
    vm_164[3] = 0x00;
    let mut vm_arr = MockByteArrayObj {
        kind: KIND_BYTE_ARRAY,
        data: vm_164,
    };
    let want_mic_flags =
        (MIC_FLAG_CLIENT_HW_AEC_ACTIVE | MIC_FLAG_VAD_SPEECH | MIC_FLAG_CODEC_G711_VM) as jint;
    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSendUplinkMicWithFlags(
            jni_harness.env(),
            JClass::default(),
            cli_h as i64,
            512,
            want_mic_flags,
            0,
            12_000,
            unsafe { JByteArray::from_raw((&mut vm_arr as *mut MockByteArrayObj).cast()) },
        ),
        0
    );

    let mut got_32 = false;
    let mut got_vm_mic = false;
    let mut popped_32 = [VibeCTouchContact::default(); 32];
    let mut mic_info = VibeCUplinkMicInfo::default();
    let mut mic_out = [0u8; 256];
    let deadline2 = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline2 && (!got_32 || !got_vm_mic) {
        if !got_32
            && unsafe {
                vibe_server_pop_touch_frame(srv_h, &mut tf_info, popped_32.as_mut_ptr(), 32)
            } == 1
        {
            got_32 = true;
        }
        if !got_vm_mic
            && unsafe {
                vibe_server_pop_uplink_mic(srv_h, &mut mic_info, mic_out.as_mut_ptr(), 256)
            } == 1
        {
            got_vm_mic = true;
        }
        if !got_32 || !got_vm_mic {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    assert!(got_32, "server must receive 32-contact 1552B aligned touch frame");
    assert_eq!((tf_info.contact_count, tf_info.frame_seq), (32, 777));
    assert_eq!(popped_32[31].pointer_id, 31);
    assert!(got_vm_mic, "server must receive 164B VM G.711 mic packet");
    assert_eq!(mic_info.opus_len, 164);
    assert_eq!(mic_info.flags, want_mic_flags as u8);
    assert_ne!(mic_info.flags & MIC_FLAG_CODEC_G711_VM, 0);

    // Verify `nativeConnectAndLaunchWithCatalog` translates mTLS Ed25519 pin mismatch into `-403L`
    // (`CONNECT_ERR_SECURITY_PIN_REJECTED`) and clears the thread-local flag cleanly:
    let mut wrong_pub = ptr::null_mut();
    let wrong_cn = CString::new("jni-mitm").unwrap();
    let wrong_id = unsafe { vibe_identity_generate(wrong_cn.as_ptr(), &mut wrong_pub) };
    let wrong_hex = unsafe { CStr::from_ptr(wrong_pub).to_str().unwrap().to_owned() };
    vibe_free_string(wrong_pub);
    let mut j_addr_obj = MockStringObj {
        cstr: addr_c.clone(),
    };
    let mut j_wrong_pin_obj = MockStringObj {
        cstr: CString::new(wrong_hex).unwrap(),
    };
    let rc_pin_mismatch = Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog(
        jni_harness.env(),
        JClass::default(),
        unsafe { JString::from_raw((&mut j_addr_obj as *mut MockStringObj).cast()) },
        cli_id as jlong,
        unsafe { JString::from_raw((&mut j_wrong_pin_obj as *mut MockStringObj).cast()) },
        1,
        1920,
        1080,
        6_000,
        25_000,
        JString::default(),
    );
    assert_eq!(
        rc_pin_mismatch, -403,
        "nativeConnectAndLaunchWithCatalog must return -403L on Ed25519 pin mismatch (fail-closed)!"
    );
    assert!(
        !vibe_quic_core::take_last_connect_security_rejected(),
        "nativeConnectAndLaunchWithCatalog must consume LAST_CONNECT_SECURITY_REJECTED without leaking dirty TLS flag!"
    );
    vibe_identity_destroy(wrong_id);

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}

#[test]
fn test_jni_round4_privacy_curtain_direct_stun_and_self_loopback_409() {
    exercise_live_display_capability(true);
}

#[test]
fn jni_rejects_privacy_without_host_display_support() {
    exercise_live_display_capability(false);
}

fn exercise_live_display_capability(capable: bool) {
    use crate::vibe_jni::{
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeDirectStunEndpoint,
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyCurtain,
    };
    use vibe_quic_core::vibe_server_pop_privacy_curtain_event;

    let mut jni_harness = MockJniHarness::new();
    let srv_cn = CString::new("jni-r4-stun-srv").unwrap();
    let cli_cn = CString::new("jni-r4-stun-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (ptr::null_mut(), ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, srv_cn.as_ptr(), &mut port) };
    assert_ne!(srv_h, 0);
    // The test server advertises the simulated host, independently of the
    // OS running the JVM. Real hosts still publish platform capabilities.
    assert_eq!(vibe_quic_core::ffi::vibe_server_set_virtual_display_capable(
        srv_h, u8::from(capable)), 0);
    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let cli_c = CString::new(cli_hex).unwrap();
    unsafe {
        vibe_server_authorize_ed25519(srv_h, srv_c.as_ptr(), PERM_ALL_DEFAULT);
        vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT);
    }

    // 1. Live JNI single-port STUN probe (`(Ljava/lang/String;II)I` -> microsecond RTT >= 1)
    let mut j_stun_target = MockStringObj {
        cstr: addr_c.clone(),
    };
    let stun_rtt_us = Java_com_limelight_vibe_VibeQuicNativeBridge_nativeProbeDirectStunEndpoint(
        jni_harness.env(),
        JClass::default(),
        unsafe { JString::from_raw((&mut j_stun_target as *mut MockStringObj).cast()) },
        0,
        500,
    );
    assert!(stun_rtt_us >= 1, "JNI STUN probe must return microsecond RTT >= 1");

    // 2. JNI self-loopback anti-avalanche sentinel (`-409L`)
    let mut j_addr_self = MockStringObj {
        cstr: addr_c.clone(),
    };
    let mut j_pin_self = MockStringObj {
        cstr: srv_c.clone(),
    };
    let self_rc = Java_com_limelight_vibe_VibeQuicNativeBridge_nativeConnectAndLaunchWithCatalog(
        jni_harness.env(),
        JClass::default(),
        unsafe { JString::from_raw((&mut j_addr_self as *mut MockStringObj).cast()) },
        srv_id as jlong,
        unsafe { JString::from_raw((&mut j_pin_self as *mut MockStringObj).cast()) },
        1,
        1920,
        1080,
        6_000,
        20_000,
        JString::default(),
    );
    assert_eq!(self_rc, -409, "JNI self-loopback connect must return -409L");

    // 3. JNI live privacy curtain toggle -> host server pops `1` then `0`
    let mut init_kbps = 0u32;
    let cli_h = unsafe {
        vibe_client_connect_and_launch(
            addr_c.as_ptr(),
            cli_id,
            srv_c.as_ptr(),
            1,
            1920,
            1080,
            6_000,
            20_000,
            &mut init_kbps,
        )
    };
    assert!((cli_h as i64) > 0);
    let read_mode = |jni_harness: &mut MockJniHarness| crate::vibe_jni::Java_com_limelight_vibe_VibeQuicNativeBridge_nativeHostDisplayMode(
        jni_harness.env(), JClass::default(), cli_h as jlong,
    ) as u64;
    let before = read_mode(&mut jni_harness);
    assert_eq!(before >> 48, u64::from(!capable) << 1);
    let result = Java_com_limelight_vibe_VibeQuicNativeBridge_nativeSetHostPrivacyCurtain(
        jni_harness.env(), JClass::default(), cli_h as jlong, JNI_TRUE,
    );
    let mut curtain = 99u8;
    let set_screen = |enabled| vibe_quic_core::ffi::vibe_client_set_privacy_screen(cli_h, enabled, false);
    if capable {
        assert_eq!(result, 0);
        for _ in 0..40 {
            if unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain) } == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(curtain, 1);
        assert_eq!(set_screen(true), 0);
        assert_eq!(read_mode(&mut jni_harness), before | (1u64 << 48));
        assert_eq!(set_screen(false), 0);
        assert_eq!(read_mode(&mut jni_harness), before);
    } else {
        assert_eq!(result, -1);
        assert_eq!(set_screen(true), -1);
        assert_eq!(read_mode(&mut jni_harness), before);
        assert_eq!(unsafe { vibe_server_pop_privacy_curtain_event(srv_h, &mut curtain) }, 0);
    }

    vibe_client_close(cli_h);
    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}

#[test]
fn jni_mic_uplink_active_reflects_host_capability() {
    use crate::vibe_jni::Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive;

    let mut jni_harness = MockJniHarness::new();
    let srv_cn = CString::new("jni-mic-cap-srv").unwrap();
    let cli_cn = CString::new("jni-mic-cap-cli").unwrap();
    let (mut srv_pub, mut cli_pub) = (ptr::null_mut(), ptr::null_mut());
    let srv_id = unsafe { vibe_identity_generate(srv_cn.as_ptr(), &mut srv_pub) };
    let cli_id = unsafe { vibe_identity_generate(cli_cn.as_ptr(), &mut cli_pub) };
    let srv_hex = unsafe { CStr::from_ptr(srv_pub).to_str().unwrap().to_owned() };
    let cli_hex = unsafe { CStr::from_ptr(cli_pub).to_str().unwrap().to_owned() };
    vibe_free_string(srv_pub);
    vibe_free_string(cli_pub);

    let bind_c = CString::new("127.0.0.1:0").unwrap();
    let mut port: u16 = 0;
    let srv_h = unsafe { vibe_server_start(bind_c.as_ptr(), srv_id, srv_cn.as_ptr(), &mut port) };
    assert_ne!(srv_h, 0);
    let addr_c = CString::new(format!("127.0.0.1:{}", port)).unwrap();
    let srv_c = CString::new(srv_hex).unwrap();
    let cli_c = CString::new(cli_hex).unwrap();
    unsafe {
        vibe_server_authorize_ed25519(srv_h, cli_c.as_ptr(), PERM_ALL_DEFAULT);
    }

    assert_eq!(
        Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive(
            jni_harness.env(),
            JClass::default(),
            0,
        ),
        JNI_FALSE
    );

    let catalog_c = CString::new(
        r#"{"requestMicUplink":true,"supportsDuplexMicVm":true,"videoProfiles":[{"codec":1}]}"#,
    )
    .unwrap();
    for capable in [0u8, 1u8] {
        assert_eq!(
            vibe_quic_core::ffi::vibe_server_set_mic_uplink_capable(srv_h, capable),
            0
        );
        let mut init_kbps = 0u32;
        let cli_h = unsafe {
            vibe_quic_core::vibe_client_connect_and_launch_with_catalog(
                addr_c.as_ptr(),
                cli_id,
                srv_c.as_ptr(),
                1,
                1920,
                1080,
                6_000,
                20_000,
                catalog_c.as_ptr(),
                &mut init_kbps,
            )
        };
        assert!((cli_h as i64) > 0);
        let active = Java_com_limelight_vibe_VibeQuicNativeBridge_nativeMicUplinkActive(
            jni_harness.env(),
            JClass::default(),
            cli_h as jlong,
        );
        assert_eq!(active, if capable != 0 { JNI_TRUE } else { JNI_FALSE });
        vibe_client_close(cli_h);
        std::thread::sleep(Duration::from_millis(50));
    }

    vibe_server_stop(srv_h);
    vibe_identity_destroy(cli_id);
    vibe_identity_destroy(srv_id);
}
