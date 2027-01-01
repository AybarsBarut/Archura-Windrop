// SPDX-License-Identifier: GPL-2.0-only
//! One owner for decoder, archive state, files and admission. No EOF,
//! cancellation or dropped producer commits a partial extraction.
use super::{fill_or_abort, Accepted, Conn, Extractor, Incoming, Lease, UploadFail, READ_IDLE_TIMEOUT};
use crate::extract::Stored;
use std::io;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

type Commit = Result<(u64, Vec<Stored>), UploadFail>;
enum Job {
    Write(Vec<u8>),
    Finish(oneshot::Sender<Commit>),
}
struct Checkpoint {
    buf: Vec<u8>,
    payload: u64,
    whole: bool,
    result: Result<(), UploadFail>,
}

pub(super) struct Sink {
    work: mpsc::Sender<Job>,
    ack: mpsc::Receiver<Checkpoint>,
    spare: Vec<Vec<u8>>,
    pending: usize,
    whole: bool,
    blocked: Duration,
}

fn stopped() -> UploadFail { UploadFail::Http(507, "archive worker stopped".into()) }
fn stalled() -> UploadFail { UploadFail::Http(507, "local extraction or disk write stalled".into()) }

impl Sink {
    pub(super) fn new(mut extractor: Extractor, lease: Lease) -> Self {
        let (work, mut rx) = mpsc::channel(2);
        let (tx, ack) = mpsc::channel(2);
        tokio::task::spawn_blocking(move || {
            let _lease = lease;
            while let Some(job) = rx.blocking_recv() {
                match job {
                    Job::Write(mut buf) => {
                        let result = extractor.feed(&buf).map_err(UploadFail::from);
                        let failed = result.is_err();
                        buf.clear();
                        let checkpoint = Checkpoint { buf, result,
                            payload: extractor.payload_bytes(), whole: extractor.complete() };
                        if tx.blocking_send(checkpoint).is_err() || failed { break; }
                    }
                    Job::Finish(done) => {
                        let payload = extractor.payload_bytes();
                        let _ = done.send(extractor.finish().map(|v| (payload, v)).map_err(Into::into));
                        return;
                    }
                }
            }
            // Extractor::drop rolls back files created by this transfer.
        });
        Self { work, ack, spare: vec![Vec::new(), Vec::new()], pending: 0,
            whole: false, blocked: Duration::ZERO }
    }

    async fn reap(&mut self, incoming: &Incoming, acc: &Accepted) -> Result<(), UploadFail> {
        let start = Instant::now();
        let checkpoint = tokio::select! {
            r = tokio::time::timeout(READ_IDLE_TIMEOUT, self.ack.recv()) =>
                r.map_err(|_| stalled())?.ok_or_else(stopped)?,
            _ = acc.abort.notified() => return Err(UploadFail::Cancelled),
        };
        self.blocked += start.elapsed();
        self.pending -= 1;
        checkpoint.result?;
        self.spare.push(checkpoint.buf);
        self.whole = checkpoint.whole;
        incoming.progress(acc, checkpoint.payload);
        Ok(())
    }

    async fn drain(&mut self, incoming: &Incoming, acc: &Accepted) -> Result<bool, UploadFail> {
        while self.pending > 0 { self.reap(incoming, acc).await?; }
        Ok(self.whole)
    }

    pub(super) fn network_start(&self, start: Instant) -> Instant {
        start + self.blocked.min(start.elapsed())
    }

    pub(super) async fn feed(&mut self, data: &[u8], incoming: &Incoming, acc: &Accepted) -> Result<(), UploadFail> {
        if acc.cancelled.load(Ordering::Acquire) { return Err(UploadFail::Cancelled); }
        if self.spare.is_empty() { self.reap(incoming, acc).await?; }
        let mut buf = self.spare.pop().ok_or_else(stopped)?;
        buf.extend_from_slice(data);
        if self.work.try_send(Job::Write(buf)).is_err() {
            self.drain(incoming, acc).await?;
            return Err(stopped());
        }
        self.pending += 1;
        Ok(())
    }

    /// Read concurrently with disk work. Only shorten the marker timeout
    /// when the decoder has caught up and verified an archive boundary.
    pub(super) async fn boundary<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
        &mut self, conn: &mut Conn<S>, short: Duration, incoming: &Incoming,
        acc: &Accepted, stop: &mut watch::Receiver<bool>,
    ) -> Result<(io::Result<usize>, bool, Duration), UploadFail> {
        let whole = tokio::select! {
            biased;
            r = self.drain(incoming, acc) => r?,
            r = fill_or_abort(conn, READ_IDLE_TIMEOUT, acc, stop) => {
                let whole = if matches!(r, Ok(n) if n > 0) { false }
                    else { self.drain(incoming, acc).await? };
                return Ok((r, whole, READ_IDLE_TIMEOUT));
            }
        };
        let idle = if whole { short } else { READ_IDLE_TIMEOUT };
        Ok((fill_or_abort(conn, idle, acc, stop).await, whole, idle))
    }

    pub(super) async fn finish(mut self, incoming: &Incoming, acc: &Accepted) -> Commit {
        self.drain(incoming, acc).await?;
        if acc.cancelled.load(Ordering::Acquire) { return Err(UploadFail::Cancelled); }
        let (done, rx) = oneshot::channel();
        self.work.send(Job::Finish(done)).await.map_err(|_| stopped())?;
        // Once commit starts, report its actual result even on a late cancel.
        rx.await.map_err(|_| stopped())?
    }
}
