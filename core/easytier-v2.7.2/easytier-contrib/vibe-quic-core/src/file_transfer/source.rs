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
            (self, frames) = self
                .next_batch(offset, offset == start, frames)
                .await
                .map_err(SendFailure::Source)?;
            for frame in &frames {
                pacing.notify_bulk_stream_activity(frame.chunk_bytes.len());
                send_file_msg(tx, frame)
                    .await
                    .map_err(SendFailure::Stream)?;
                offset += frame.chunk_bytes.len() as u64;
            }
        }
        drop(frames);
        self.verify().await.map_err(SendFailure::Source)
    }

    /// Cooperative-cancellation variant of `send`. Only cancels around network
    /// `send_file_msg` awaits, never while a `spawn_blocking` disk read or
    /// verification holds `self.file`, so the OS file handle is guaranteed
    /// closed before the worker returns `Ok(false)`.
    pub(crate) async fn send_cancellable(
        mut self,
        tx: &mut SendStream,
        pacing: &SharedGccPacingHandle,
        action: u32,
        transfer_id: u64,
        start: u64,
        cancel_rx: &mut tokio::sync::watch::Receiver<bool>,
    ) -> Result<bool, SendFailure> {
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
            if *cancel_rx.borrow() {
                return Ok(false);
            }
            (self, frames) = self
                .next_batch(offset, offset == start, frames)
                .await
                .map_err(SendFailure::Source)?;
            for frame in &frames {
                if *cancel_rx.borrow() {
                    return Ok(false);
                }
                pacing.notify_bulk_stream_activity(frame.chunk_bytes.len());
                tokio::select! {
                    biased;
                    _ = cancel_rx.wait_for(|&c| c) => {
                        return Ok(false);
                    }
                    res = send_file_msg(tx, frame) => {
                        res.map_err(SendFailure::Stream)?;
                    }
                }
                offset += frame.chunk_bytes.len() as u64;
            }
        }
        drop(frames);
        if *cancel_rx.borrow() {
            return Ok(false);
        }
        self.verify().await.map_err(SendFailure::Source)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file_transfer::now_unix_ms;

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
