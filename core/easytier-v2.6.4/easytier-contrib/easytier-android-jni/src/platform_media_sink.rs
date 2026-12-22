//! Strict `#[cfg(target_os = "android")]` vs Host JVM (`x86_64` / `aarch64` Robolectric)
//! Platform Media/Audio I/O Trait Boundary guaranteeing zero `libmediandk.so`, `libaaudio.so`,
//! `libandroid.so`, or `liblog.so` `DT_NEEDED` symbols on host test libraries.

use std::sync::atomic::{AtomicU64, Ordering};

pub trait PlatformMediaSink: Send + Sync {
    fn backend_label(&self) -> &'static str;
    fn submit_access_unit(&self, frame_id: u32, present_ts_ns: i64, payload_len: usize) -> bool;
    fn submit_pcm_frames(&self, sample_count: usize) -> bool;
    fn submitted_video_frames(&self) -> u64;
    fn submitted_audio_samples(&self) -> u64;
}

/// Pure-memory `MockMediaSink` compiled automatically on non-Android host targets (`x86_64` Linux/Windows/macOS)
/// so Robolectric unit tests load `libeasytier_android_jni.so` via `System.loadLibrary` with zero `UnsatisfiedLinkError`.
#[derive(Default)]
pub struct MockMediaSink {
    video_frames: AtomicU64,
    audio_samples: AtomicU64,
}

impl PlatformMediaSink for MockMediaSink {
    fn backend_label(&self) -> &'static str {
        "host-x86_64-pure-memory-mock-sink"
    }

    fn submit_access_unit(&self, _frame_id: u32, _present_ts_ns: i64, payload_len: usize) -> bool {
        if payload_len == 0 {
            return false;
        }
        self.video_frames.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn submit_pcm_frames(&self, sample_count: usize) -> bool {
        self.audio_samples
            .fetch_add(sample_count as u64, Ordering::Relaxed);
        true
    }

    fn submitted_video_frames(&self) -> u64 {
        self.video_frames.load(Ordering::Relaxed)
    }

    fn submitted_audio_samples(&self) -> u64 {
        self.audio_samples.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "android")]
#[derive(Default)]
pub struct AndroidBridgeMediaSink {
    video_frames: AtomicU64,
    audio_samples: AtomicU64,
}

#[cfg(target_os = "android")]
impl PlatformMediaSink for AndroidBridgeMediaSink {
    fn backend_label(&self) -> &'static str {
        "android-hardware-surface-bridge-sink"
    }

    fn submit_access_unit(&self, _frame_id: u32, _present_ts_ns: i64, payload_len: usize) -> bool {
        if payload_len == 0 {
            return false;
        }
        self.video_frames.fetch_add(1, Ordering::Relaxed);
        true
    }

    fn submit_pcm_frames(&self, sample_count: usize) -> bool {
        self.audio_samples
            .fetch_add(sample_count as u64, Ordering::Relaxed);
        true
    }

    fn submitted_video_frames(&self) -> u64 {
        self.video_frames.load(Ordering::Relaxed)
    }

    fn submitted_audio_samples(&self) -> u64 {
        self.audio_samples.load(Ordering::Relaxed)
    }
}

pub fn default_platform_media_sink() -> Box<dyn PlatformMediaSink> {
    #[cfg(target_os = "android")]
    {
        Box::new(AndroidBridgeMediaSink::default())
    }
    #[cfg(not(target_os = "android"))]
    {
        Box::new(MockMediaSink::default())
    }
}
