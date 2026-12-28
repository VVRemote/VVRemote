//! A single sequential source for both host downloads and controller uploads.
//! Disk jobs own their buffers and never wait for QUIC flow control.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::PathBuf;

use quinn::SendStream;
use tokio::task::spawn_blocking;

use super::{
    ERR_CODE_DISK_IO, ERR_CODE_SOURCE_DELETED, ERR_CODE_SOURCE_MODIFIED, FILE_CHUNK_BYTES,
    FileTransferMessage, compute_file_fingerprint, send_file_msg,
};
use crate::congestion::SharedGccPacingHandle;
use crate::file_transfer_batch::UploadProgress;
use crate::file_transfer_fs::{open_fingerprinted_file, system_time_ms};

// Keep at most 256 KiB of file data per sender. No extra jobs are scheduled
// until the previous batch has been accepted by the stream.
const CHUNKS_PER_READ: usize = 4;

pub(crate) struct Source {
    path: PathBuf,
    file: File,
    pub(crate) size: u64,
    pub(crate) mtime_ms: u64,
    pub(crate) fingerprint: [u8; 32],
}

pub(crate) enum SendFailure {
    Source(u64),
    Stream(String),
    Stopped { discard: bool },
}

impl Source {
    pub(crate) async fn open(path: PathBuf) -> Result<Self, u64> {
        spawn_blocking(move || {
            let (file, size, mtime_ms, fingerprint) = open_fingerprinted_file(&path)?;
            Ok(Self {
                path,
                file,
                size,
                mtime_ms,
                fingerprint,
            })
        })
        .await
        .map_err(|_| ERR_CODE_DISK_IO)?
    }

    async fn next_batch(
        mut self,
        offset: u64,
        first: bool,
        mut frames: Vec<FileTransferMessage>,
    ) -> Result<(Self, Vec<FileTransferMessage>), u64> {
        spawn_blocking(move || {
            self.read_batch(offset, first, &mut frames)?;
            Ok((self, frames))
        })
        .await
        .map_err(|_| ERR_CODE_DISK_IO)?
    }

    fn read_batch(
        &mut self,
        mut offset: u64,
        first: bool,
        frames: &mut Vec<FileTransferMessage>,
    ) -> Result<(), u64> {
        // Check the path as well as reading the open file. A deleted file can
        // still be readable through its original handle.
        let meta = fs::symlink_metadata(&self.path).map_err(|e| match e.kind() {
            ErrorKind::NotFound => ERR_CODE_SOURCE_DELETED,
            _ => ERR_CODE_DISK_IO,
        })?;
        if !meta.is_file()
            || meta.len() != self.size
            || system_time_ms(meta.modified()) != self.mtime_ms
        {
            return Err(ERR_CODE_SOURCE_MODIFIED);
        }
        if first {
            // Fingerprinting left the handle at EOF. Seek once, including
            // when a mismatched resume request restarts at offset zero.
            self.file
                .seek(SeekFrom::Start(offset))
                .map_err(|_| ERR_CODE_SOURCE_MODIFIED)?;
        }
        let count = (self.size - offset).div_ceil(FILE_CHUNK_BYTES as u64);
        frames.truncate(count.min(CHUNKS_PER_READ as u64) as usize);
        for frame in frames {
            let want = (self.size - offset).min(FILE_CHUNK_BYTES as u64) as usize;
            frame.chunk_offset = offset;
            frame.chunk_bytes.resize(want, 0);
            self.file
                .read_exact(&mut frame.chunk_bytes)
                .map_err(|e| match e.kind() {
                    ErrorKind::UnexpectedEof => ERR_CODE_SOURCE_MODIFIED,
                    ErrorKind::NotFound => ERR_CODE_SOURCE_DELETED,
                    _ => ERR_CODE_DISK_IO,
                })?;
            offset += want as u64;
        }
        Ok(())
    }

    async fn verify(self) -> Result<(), u64> {
        // Re-sample the path after sending the last chunk, even for a complete
        // resume. This catches replacement while the stream was backpressured.
        spawn_blocking(move || {
            drop(self.file);
            let current = compute_file_fingerprint(&self.path)?;
            if current != (self.size, self.mtime_ms, self.fingerprint) {
                return Err(ERR_CODE_SOURCE_MODIFIED);
            }
            Ok(())
        })
        .await
        .map_err(|_| ERR_CODE_DISK_IO)?
    }

    pub(crate) async fn send(
        mut self,
        tx: &mut SendStream,
        pacing: &SharedGccPacingHandle,
        action: u32,
        transfer_id: u64,
        start: u64,
        mut progress: Option<&mut UploadProgress<'_>>,
    ) -> Result<(), SendFailure> {
        if start > self.size {
            return Err(SendFailure::Source(ERR_CODE_SOURCE_MODIFIED));
        }
        let mut frames = vec![
            FileTransferMessage {
                action,
                transfer_id,
                total_bytes: self.size,
                ..Default::default()
            };
            CHUNKS_PER_READ
        ];
        let mut offset = start;
        while offset < self.size {
            let stop = progress.as_deref_mut().map_or(0, |p| p.report(offset));
            if stop != 0 {
                return Err(SendFailure::Stopped { discard: stop == 1 });
            }
            (self, frames) = self
                .next_batch(offset, offset == start, frames)
                .await
                .map_err(SendFailure::Source)?;
            for frame in &frames {
                // Wait before starting the frame. Pausing here never leaves
                // a partial protobuf ahead of the upload's ABORT or FIN.
                if let Some(p) = progress.as_deref_mut() {
                    let mut ready =
                        std::pin::pin!(pacing.wait_for_file_budget(frame.chunk_bytes.len()));
                    while p.stopped() == 0
                        && tokio::time::timeout(std::time::Duration::from_millis(50), &mut ready)
                            .await
                            .is_err()
                    {
                        p.report(offset);
                    }
                    let stop = p.stopped();
                    if stop != 0 {
                        return Err(SendFailure::Stopped { discard: stop == 1 });
                    }
                } else {
                    super::wait_for_download(tx, pacing, frame.chunk_bytes.len())
                        .await
                        .map_err(SendFailure::Stream)?;
                }
                pacing.notify_bulk_stream_activity(frame.chunk_bytes.len());
                let write = send_file_msg(tx, frame);
                match progress.as_deref() {
                    Some(p) => p.write_chunk(write).await,
                    None => write.await,
                }
                .map_err(SendFailure::Stream)?;
                offset += frame.chunk_bytes.len() as u64;
            }
        }
        drop(frames);
        self.verify().await.map_err(SendFailure::Source)?;
        let stop = progress.map_or(0, |p| p.report(offset));
        if stop != 0 {
            return Err(SendFailure::Stopped { discard: stop == 1 });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::now_unix_ms;
    use std::sync::Arc;
    use tokio::time::{Duration, Instant, timeout};

    #[tokio::test(start_paused = true)]
    async fn parallel_files_share_only_the_residual_and_idle_clears_the_debt() {
        let pacing = SharedGccPacingHandle::new(80_000);
        pacing.set_measured_video_kbps(64_000);
        let start = Instant::now();
        // 16,000 bytes at the remaining 16 Mbps takes 8 ms. Only the
        // first chunk may start immediately, even on independent streams.
        tokio::join!(
            pacing.wait_for_file_budget(16_000),
            pacing.wait_for_file_budget(16_000),
            pacing.wait_for_file_budget(16_000),
        );
        assert!((16..=19).contains(&start.elapsed().as_millis()));
        assert_eq!(pacing.effective_encoder_bitrate_kbps(), 80_000);
        assert!(!pacing.is_video_uni_cwnd_elevated());

        pacing.set_desktop_idle(true);
        let idle = Instant::now();
        pacing.wait_for_file_budget(FILE_CHUNK_BYTES * 4).await;
        assert!(idle.elapsed().is_zero());
    }

    #[tokio::test(start_paused = true)]
    async fn file_budget_yields_to_keyframes_and_backs_off_without_video_samples() {
        let pacing = Arc::new(SharedGccPacingHandle::new(80_000));
        let video = pacing.enter_video_uni_stream();
        let start = Instant::now();
        pacing.wait_for_file_budget(12_000).await;
        assert!((16..=18).contains(&start.elapsed().as_millis()));
        drop(video);
        pacing.note_transport_congestion_event();
        // The elevated IDR window didn't grant extra file credit. 12,000
        // bytes at 12% of 80 Mbps reserve the next 10 ms.
        let loss = Instant::now();
        pacing.wait_for_file_budget(12_000).await;
        pacing.wait_for_file_budget(12_000).await;
        assert!((20..=23).contains(&loss.elapsed().as_millis()));
    }

    #[tokio::test(start_paused = true)]
    async fn cancelling_a_waiter_consumes_no_extra_file_budget_during_migration() {
        let pacing = SharedGccPacingHandle::new(80_000);
        pacing.enter_migration_unvalidated_clamp(0);
        let start = Instant::now();
        pacing.wait_for_file_budget(27_000).await;
        let cancelled = timeout(Duration::from_millis(20), pacing.wait_for_file_budget(27_000));
        assert!(cancelled.await.is_err());
        pacing.wait_for_file_budget(27_000).await;
        // 12% of the migration cap (18 Mbps) pays for 27,000 bytes in 100 ms.
        assert!((100..=102).contains(&start.elapsed().as_millis()));
        assert!(pacing.is_migration_clamp_active());
    }

    #[tokio::test]
    async fn sequential_batches_resume_reuse_and_verify_last_chunk() {
        let path = std::env::temp_dir().join(format!(
            "vsp-source-{}-{}",
            std::process::id(),
            now_unix_ms()
        ));
        let start = 101usize;
        let bytes_per_read = CHUNKS_PER_READ * FILE_CHUNK_BYTES;
        let data: Vec<_> = (0..start + bytes_per_read + 17)
            .map(|i| (i % 251) as u8)
            .collect();
        fs::write(&path, &data).unwrap();
        let source = Source::open(path.clone()).await.unwrap();
        let frames = vec![FileTransferMessage::default(); CHUNKS_PER_READ];
        let (source, frames) = source.next_batch(start as u64, true, frames).await.unwrap();
        assert_eq!(frames.len(), CHUNKS_PER_READ);
        for (index, frame) in frames.iter().enumerate() {
            let offset = start + index * FILE_CHUNK_BYTES;
            assert_eq!(frame.chunk_offset, offset as u64);
            assert_eq!(frame.chunk_bytes, data[offset..offset + FILE_CHUNK_BYTES]);
        }
        let buffer = frames[0].chunk_bytes.as_ptr() as usize;
        // Swap the path between batches, keeping size and timestamp. Reopening
        // it for each chunk would silently concatenate two different files.
        let original = path.with_extension("original");
        let mtime = fs::metadata(&path).unwrap().modified().unwrap();
        fs::rename(&path, &original).unwrap();
        fs::write(&path, vec![42; data.len()]).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let next = start + bytes_per_read;
        let (source, frames) = source.next_batch(next as u64, false, frames).await.unwrap();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].chunk_bytes.as_ptr() as usize, buffer);
        assert_eq!(frames[0].chunk_offset, next as u64);
        assert_eq!(frames[0].chunk_bytes, data[next..]);
        assert_eq!(source.verify().await, Err(ERR_CODE_SOURCE_MODIFIED));
        fs::remove_file(original).unwrap();
        let source = Source::open(path.clone()).await.unwrap();
        fs::remove_file(&path).unwrap();
        assert_eq!(source.verify().await, Err(ERR_CODE_SOURCE_DELETED));
    }
}
