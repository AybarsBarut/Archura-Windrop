// SPDX-License-Identifier: GPL-2.0-only
//! Two credits circulate between one blocking archive writer and the async
//! TLS writer. A credit is returned *after* write_all, not on dequeue.
use super::{frame_chunk, DeliverError, OutgoingFile, Packer, SendWatch, HEADROOM, UPLOAD_IDLE_TIMEOUT};
use crate::dvzip::BLOCK_BYTES;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::time::{Duration, Instant};
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::mpsc;

const WINDOW: usize = 2;

struct Slot {
    wire: Vec<u8>,
    payload: u64,
    written: Duration,
    wire_bytes: usize,
}

impl Slot {
    fn new() -> Self {
        let mut wire = Vec::with_capacity(HEADROOM + BLOCK_BYTES + 1024);
        wire.resize(HEADROOM, 0);
        Self { wire, payload: 0, written: Duration::ZERO, wire_bytes: 0 }
    }
}

struct Pipe {
    ready: mpsc::Sender<Slot>,
    free: mpsc::Receiver<Slot>,
    block: usize,
    ceiling: usize,
    flush: usize,
    fast: u8,
}

impl Pipe {
    fn new(ready: mpsc::Sender<Slot>, free: mpsc::Receiver<Slot>) -> Self {
        use windrop_transfer::tuning::size;
        let ceiling = size("airdrop", "fileRead").min(BLOCK_BYTES);
        let flush = size("airdrop", "flushThreshold").min(ceiling);
        Self { ready, free, block: ceiling, ceiling, flush, fast: 0 }
    }

    fn feedback(&mut self, elapsed: Duration) {
        // Hysteresis: one stalled write shortens ZIP submissions, four
        // quick ones restore them. Never exceed the user's read ceiling.
        if elapsed > Duration::from_millis(80) {
            self.block = (self.block / 2).max(self.ceiling.min(32 * 1024));
            self.fast = 0;
        } else if elapsed <= Duration::from_millis(10) {
            self.fast += 1;
            if self.fast == 4 {
                self.block = (2 * self.block).min(self.ceiling);
                self.fast = 0;
            }
        } else {
            self.fast = 0;
        }
    }

    fn submit(&mut self, slot: Slot, packer: &mut Packer) -> Result<Slot, DeliverError> {
        self.ready.blocking_send(slot).map_err(|_| DeliverError::Cancelled)?;
        let mut next = self.free.blocking_recv().ok_or(DeliverError::Cancelled)?;
        if next.wire_bytes != 0 {
            self.feedback(next.written);
            if let Packer::Cpio(_, enc, _) = packer {
                enc.written(next.wire_bytes, next.written);
            }
        }
        next.wire.truncate(HEADROOM);
        Ok(next)
    }

    fn produce(mut self, mut packer: Packer, files: Vec<OutgoingFile>) -> Result<(), DeliverError> {
        let broken = |e: crate::cpio::CpioError| failed(e.0);
        let mut slot = self.free.blocking_recv().ok_or(DeliverError::Cancelled)?;
        packer.start(&mut slot.wire).map_err(broken)?;
        let mut payload = 0;
        let mut data = vec![0; self.ceiling];
        let mut prefetched = None;
        for (i, file) in files.iter().enumerate() {
            if self.ready.is_closed() { return Err(DeliverError::Cancelled); }
            let mut f = prefetched.take().unwrap_or_else(|| open(file)).map_err(io_failure)?;
            let meta = f.metadata().map_err(io_failure)?;
            if !meta.is_file() || meta.len() != file.size {
                return Err(failed(format!("file {} changed after the offer", file.name)));
            }
            // Don't wait for another file to fill a large ZIP write. A
            // large member starts with the learned sequential read size.
            let small = file.size <= 64 * 1024;
            let flush = if small { self.flush.min(16 * 1024) } else { self.flush };
            packer.file(file, &mut slot.wire).map_err(broken)?;
            slot.payload = payload;
            if slot.wire.len() > HEADROOM && (matches!(packer, Packer::Cpio(..))
                || slot.wire.len() >= HEADROOM + flush) {
                slot = self.submit(slot, &mut packer)?;
            }
            let mut left = file.size;
            while left > 0 {
                if self.ready.is_closed() { return Err(DeliverError::Cancelled); }
                let room = match &packer {
                    Packer::Cpio(_, enc, _) => enc.room(),
                    Packer::Zip(_) => self.block,
                };
                let want = left.min(room.min(self.block) as u64) as usize;
                let direct = match &mut packer {
                    Packer::Cpio(_, enc, _) => enc.read_stored(&mut f, want, &mut slot.wire).map_err(io_failure)?,
                    _ => false,
                };
                if !direct {
                    f.read_exact(&mut data[..want]).map_err(io_failure)?;
                    packer.data(&data[..want], &mut slot.wire);
                }
                left -= want as u64;
                payload += want as u64;
                slot.payload = payload;
                let made = slot.wire.len() - HEADROOM;
                if made > 0 && (matches!(packer, Packer::Cpio(..)) ||
                    made >= flush.min(self.block) || payload == want as u64) {
                    slot = self.submit(slot, &mut packer)?;
                }
                if left <= self.block as u64 && left != 0 && prefetched.is_none() {
                    // One lookahead only. Open failures are reported in order.
                    prefetched = files.get(i + 1).map(open);
                }
            }
        }
        // A trailer can cross a block boundary. Submit the full block
        // before compressing the final partial one.
        if let Packer::Cpio(writer, enc, scratch) = &mut packer {
            Packer::cpio(|b| writer.finish(b), enc, scratch, &mut slot.wire).map_err(broken)?;
            if slot.wire.len() > HEADROOM {
                slot.payload = payload;
                slot = self.submit(slot, &mut packer)?;
            }
            if let Packer::Cpio(_, enc, _) = &mut packer { enc.finish(&mut slot.wire); }
        } else {
            packer.finish(&mut slot.wire).map_err(broken)?;
        }
        if slot.wire.len() > HEADROOM {
            slot.payload = payload;
            self.ready.blocking_send(slot).map_err(|_| DeliverError::Cancelled)?;
        }
        Ok(())
    }
}

fn open(file: &OutgoingFile) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x0800_0000); // FILE_FLAG_SEQUENTIAL_SCAN
    }
    opts.open(&file.path)
}

fn failed(detail: String) -> DeliverError {
    DeliverError::Failed { reached: true, detail }
}

fn io_failure(e: io::Error) -> DeliverError { failed(e.to_string()) }

pub(super) async fn stream<W: AsyncWrite + Unpin>(
    writer: &mut W, packer: Packer, files: Vec<OutgoingFile>, watch: &SendWatch,
) -> Result<(), DeliverError> {
    let (give, free) = mpsc::channel(WINDOW);
    let (ready, mut take) = mpsc::channel(WINDOW);
    for _ in 0..WINDOW {
        give.try_send(Slot::new()).map_err(|_| DeliverError::Cancelled)?;
    }
    let initial = watch.plan().read;
    let worker = tokio::task::spawn_blocking(move || {
        let mut pipe = Pipe::new(ready, free);
        pipe.block = initial.min(pipe.ceiling);
        pipe.produce(packer, files)
    });
    loop {
        let Some(mut slot) = tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, take.recv())
            .await.map_err(|_| failed("local file read stalled".into()))? else { break };
        slot.wire_bytes = slot.wire.len() - HEADROOM;
        let start = Instant::now();
        tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, writer.write_all(frame_chunk(&mut slot.wire)))
            .await.map_err(|_| DeliverError::Timeout { was_accepted: true })?.map_err(io_failure)?;
        slot.written = start.elapsed();
        watch.wrote(slot.payload, slot.wire_bytes, slot.written);
        // The producer may already have emitted the trailer and exited.
        let _ = give.try_send(slot);
    }
    worker.await.map_err(|e| failed(e.to_string()))??;
    tokio::time::timeout(UPLOAD_IDLE_TIMEOUT, async {
        writer.write_all(b"0\r\n\r\n").await?;
        writer.flush().await
    }).await.map_err(|_| DeliverError::Timeout { was_accepted: true })?.map_err(io_failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_and_user_ceiling() {
        let mut p = Pipe::new(mpsc::channel(2).0, mpsc::channel(2).1);
        p.ceiling = BLOCK_BYTES;
        p.block = BLOCK_BYTES;
        p.feedback(Duration::from_millis(110));
        for _ in 0..3 { p.feedback(Duration::from_millis(2)); }
        assert_eq!(p.block, BLOCK_BYTES / 2);
        p.feedback(Duration::from_millis(2));
        assert_eq!(p.block, BLOCK_BYTES);
    }
}
