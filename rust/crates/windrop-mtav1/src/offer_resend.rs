// SPDX-License-Identifier: GPL-2.0-only
//! When to hand the group credentials to the phone again.

use crate::transfer::{SendOutcome, SenderServer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(8);
const MAX_RESENDS: u8 = 6;
pub const NEVER_JOINED: &str = "the phone never joined the Wi-Fi Direct group";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// The phone has not joined. It may only have remembered our id (MTA-rs 4.3).
    Resend(u8),
    /// It joined, or it had every chance to. Bluetooth is no longer needed.
    Release,
}

/// Runs from the first credential write until the phone joins the group.
/// A phone that knows this PC joins within two seconds, before any resend.
pub struct OfferResend {
    interval: Duration,
    last: Instant,
    sent: u8,
    released: bool,
}

impl OfferResend {
    pub fn new(first_write: Instant) -> Self {
        Self::every(INTERVAL, first_write)
    }

    pub fn every(interval: Duration, first_write: Instant) -> Self {
        Self { interval, last: first_write, sent: 0, released: false }
    }

    pub fn next(&mut self, now: Instant, joined: bool) -> Step {
        if self.released {
            return Step::Wait;
        }
        let due = now.saturating_duration_since(self.last) >= self.interval;
        if joined || (due && self.sent >= MAX_RESENDS) {
            self.released = true;
            return Step::Release;
        }
        if !due {
            return Step::Wait;
        }
        self.last = now;
        self.sent += 1;
        Step::Resend(self.sent)
    }
}

/// Wait for the transfer. Until the phone joins, `offer_again` writes the
/// credentials over `link`, which is dropped as soon as it is not needed.
#[allow(clippy::too_many_arguments)]
pub fn deliver<L>(
    server: &SenderServer,
    cancel: &AtomicBool,
    idle_timeout: Duration,
    mut resend: OfferResend,
    joined: &AtomicBool,
    phone_joined: impl Fn() -> bool,
    link: L,
    offer_again: impl Fn(&L, u8),
) -> SendOutcome {
    let mut link = Some(link);
    let outcome = server.wait_outcome_with(cancel, idle_timeout, || {
        if phone_joined() || server.contacted() {
            joined.store(true, Ordering::Release);
        }
        match resend.next(Instant::now(), joined.load(Ordering::Acquire)) {
            Step::Wait => {}
            Step::Resend(attempt) => {
                if let Some(link) = &link {
                    offer_again(link, attempt);
                }
            }
            Step::Release => drop(link.take()),
        }
    });
    // Nothing may be written once the group is gone.
    let reached = joined.swap(true, Ordering::AcqRel) || server.contacted();
    if !reached && matches!(outcome, SendOutcome::Failed(_)) {
        eprintln!("mtav1: {NEVER_JOINED}");
        return SendOutcome::Failed(NEVER_JOINED.into());
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(joined_at: u64) -> Vec<(u64, Step)> {
        let t0 = Instant::now();
        let mut resend = OfferResend::new(t0);
        (0..120)
            .map(|s| (s, resend.next(t0 + Duration::from_secs(s), s >= joined_at)))
            .filter(|(_, step)| *step != Step::Wait)
            .collect()
    }

    #[test]
    fn a_phone_that_joins_gets_the_credentials_once() {
        assert_eq!(steps(2), [(2, Step::Release)]);
    }

    #[test]
    fn a_first_contact_gets_them_again_until_it_joins() {
        assert_eq!(steps(10), [(8, Step::Resend(1)), (10, Step::Release)]);
    }

    #[test]
    fn resends_are_bounded() {
        let got = steps(u64::MAX);
        assert_eq!(got.len(), usize::from(MAX_RESENDS) + 1);
        assert_eq!(got.last(), Some(&(56, Step::Release)));
    }
}
