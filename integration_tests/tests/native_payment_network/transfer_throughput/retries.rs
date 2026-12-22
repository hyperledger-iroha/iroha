//! Numeric diagnostics for the existing ordered observer. Each preparation
//! publishes one small record to its own slot. The caller accounts for every
//! attempt after all workers retire, including successors dropped on a gap.
//! No network operations, worker waits, response bodies or error strings live here.

use super::{CandidateRead, ordered};
use std::{
    io::{self, Write},
    sync::OnceLock,
    time::{Duration, Instant},
};

// All attempts contribute to totals. Bound both retained detail and end-of-run I/O.
const MAX_RECORDS: usize = 64;

#[derive(Clone, Copy, Debug)]
pub(super) enum Stage {
    Fetch = 1,
    Prepare = 2,
    Admit = 3,
}

/// Only the SDK's own request timeout can abandon an otherwise ready proof.
/// A failed verification is fatal even if the clock crossed the deadline.
pub(super) fn activation_expired(error: &eyre::Report, deadline: Instant) -> bool {
    matches!(
        error.downcast_ref::<iroha::Error>(),
        Some(iroha::Error::Timeout {
            operation: "activation evidence"
        })
    ) && Instant::now() >= deadline
}

fn timeout(error: &eyre::Report) -> bool {
    matches!(
        error.downcast_ref::<iroha::Error>(),
        Some(
            iroha::Error::Timeout { .. }
                | iroha::Error::Transport {
                    kind: iroha::TransportErrorKind::Io(io::ErrorKind::TimedOut),
                    ..
                }
        )
    ) || error.chain().any(|cause| {
        cause
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::TimedOut)
    })
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Failure {
    stage: Stage,
    elapsed: Duration,
    finished: Instant,
    timeout: bool,
    expired: bool,
    http: u16,
}

impl Failure {
    pub(super) fn new(
        stage: Stage,
        error: &eyre::Report,
        started: Instant,
        deadline: Instant,
    ) -> Self {
        let finished = Instant::now();
        Self {
            stage,
            elapsed: finished.saturating_duration_since(started),
            finished,
            timeout: timeout(error),
            expired: finished >= deadline,
            http: error
                .downcast_ref::<iroha::Error>()
                .and_then(iroha::Error::http_status)
                .unwrap_or(0),
        }
    }
}

#[derive(Debug)]
enum Attempt {
    Ready,
    Retry {
        height: u64,
        peer: usize,
        failure: Failure,
    },
    Failed,
}

#[derive(Default)]
pub(super) struct Batch([OnceLock<Attempt>; ordered::MAX_READY as usize]);

impl Batch {
    // After the scoped workers join, the last consumed candidate can have
    // expired during ordered admission. Count it once at its real height.
    pub(super) fn expired_admission(
        &mut self,
        offset: usize,
        height: u64,
        peer: usize,
        failure: Failure,
    ) {
        let slot = self.0[offset].get_mut().expect("prepared proof slot");
        assert!(matches!(slot, Attempt::Ready));
        *slot = Attempt::Retry {
            height,
            peer,
            failure,
        };
    }

    pub(super) fn record(
        &self,
        offset: usize,
        height: u64,
        peer: usize,
        read: &eyre::Result<CandidateRead>,
    ) {
        let attempt = match read {
            Ok(CandidateRead::Retry(_, failure)) => Attempt::Retry {
                height,
                peer,
                failure: *failure,
            },
            Ok(CandidateRead::Ready { .. }) => Attempt::Ready,
            Err(_) => Attempt::Failed,
        };
        self.0[offset]
            .set(attempt)
            .expect("one preparation per requested height");
    }
}

struct Record {
    height: u64,
    peer: usize,
    hint: u64,
    consumed: bool,
    failure: Failure,
}

#[derive(Default)]
pub(super) struct Observer {
    status_polls: usize,
    status_behind: usize,
    status_errors: usize,
    status_timeouts: usize,
    status_time: Duration,
    attempts: usize,
    discarded: usize,
    discarded_ready: usize,
    discarded_retries: usize,
    fetch_retries: usize,
    prepare_retries: usize,
    admit_retries: usize,
    retry_timeouts: usize,
    retry_time: Duration,
    longest: Duration,
    records: Vec<Record>,
}

impl Observer {
    pub(super) fn status(&mut self, elapsed: Duration, error: Option<&eyre::Report>, behind: bool) {
        self.status_polls += 1;
        self.status_time += elapsed;
        self.status_errors += usize::from(error.is_some());
        self.status_timeouts += usize::from(error.is_some_and(timeout));
        self.status_behind += usize::from(behind);
    }

    // Reconcile in height order after scope exit. A consumed retry reached the
    // ordered callback and halted publication. A discarded retry did neither.
    pub(super) fn complete(&mut self, batch: Batch, consumed: usize, hint: u64) {
        for (offset, slot) in batch.0.into_iter().enumerate() {
            let Some(attempt) = slot.into_inner() else {
                continue;
            };
            let consumed = offset < consumed;
            self.attempts += 1;
            self.discarded += usize::from(!consumed);
            match attempt {
                Attempt::Ready => self.discarded_ready += usize::from(!consumed),
                Attempt::Failed => {}
                Attempt::Retry {
                    height,
                    peer,
                    failure,
                } => {
                    self.discarded_retries += usize::from(!consumed);
                    match failure.stage {
                        Stage::Fetch => self.fetch_retries += 1,
                        Stage::Prepare => self.prepare_retries += 1,
                        Stage::Admit => self.admit_retries += 1,
                    }
                    self.retry_timeouts += usize::from(failure.timeout);
                    self.retry_time += failure.elapsed;
                    self.longest = self.longest.max(failure.elapsed);
                    if self.records.len() < MAX_RECORDS {
                        self.records.push(Record {
                            height,
                            peer,
                            hint,
                            consumed,
                            failure,
                        });
                    }
                }
            }
        }
    }

    // Attempt durations can overlap. Timeout uses a typed SDK or I/O cause,
    // expired compares the completion instant with the original shared deadline.
    // An unavailable typed HTTP status is zero. Peers use zero-based indices.
    pub(super) fn write_to(
        &self,
        out: &mut impl Write,
        start: Instant,
        next: u64,
        remaining: usize,
    ) -> io::Result<()> {
        writeln!(
            out,
            "proof_observer=1 status_polls={} status_behind={} status_errors={} status_timeouts={} status_us={} attempts={} retries={} fetch_retries={} prepare_retries={} retry_timeouts={} admit_retries={} retry_us={} max_retry_us={} discarded={} discarded_ready={} discarded_retries={} retry_records={} next_height={next} unreconciled={remaining}",
            self.status_polls,
            self.status_behind,
            self.status_errors,
            self.status_timeouts,
            self.status_time.as_micros(),
            self.attempts,
            self.fetch_retries + self.prepare_retries + self.admit_retries,
            self.fetch_retries,
            self.prepare_retries,
            self.retry_timeouts,
            self.admit_retries,
            self.retry_time.as_micros(),
            self.longest.as_micros(),
            self.discarded,
            self.discarded_ready,
            self.discarded_retries,
            self.records.len()
        )?;
        for (index, record) in self.records.iter().enumerate() {
            let failure = record.failure;
            writeln!(
                out,
                "proof_retry={} height={} peer={} hint={} stage={} timeout={} expired={} http={} elapsed_us={} at_us={} consumed={}",
                index + 1,
                record.height,
                record.peer,
                record.hint,
                failure.stage as u8,
                u8::from(failure.timeout),
                u8::from(failure.expired),
                failure.http,
                failure.elapsed.as_micros(),
                failure
                    .finished
                    .saturating_duration_since(start)
                    .as_micros(),
                u8::from(record.consumed),
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_expired_activation_request_can_retry_admission() {
        let now = Instant::now();
        let expired = eyre::Report::new(iroha::Error::Timeout {
            operation: "activation evidence",
        })
        .wrap_err("reader deadline");
        assert!(activation_expired(&expired, now));
        assert!(!activation_expired(
            &expired,
            now + Duration::from_secs(300)
        ));
        assert!(!activation_expired(
            &eyre::eyre!("activation evidence deadline elapsed"),
            now
        ));
        assert!(!activation_expired(
            &eyre::eyre!("invalid certificate"),
            now
        ));
        let other = iroha::Error::Timeout {
            operation: "status",
        };
        assert!(!activation_expired(&other.into(), now));

        let mut batch = Batch::default();
        for slot in &batch.0 {
            slot.set(Attempt::Ready).unwrap();
        }
        // Height 19 was published. Refuse 20 and discard both prepared successors.
        let failure = Failure::new(Stage::Admit, &expired, now, now);
        batch.expired_admission(1, 20, 3, failure);
        let mut diagnostics = Observer::default();
        diagnostics.complete(batch, 2, 22);
        let mut output = Vec::new();
        diagnostics.write_to(&mut output, now, 20, 100).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("attempts=4 retries=1 fetch_retries=0 prepare_retries=0 retry_timeouts=1 admit_retries=1"));
        assert!(output.contains("discarded=2 discarded_ready=2 discarded_retries=0 retry_records=1 next_height=20 unreconciled=100"));
        assert!(output.contains("height=20 peer=3 hint=22 stage=3 timeout=1 expired=1"));
        assert!(output.ends_with("consumed=1\n"));
    }

    #[test]
    fn ordered_retries_keep_discarded_successors_separate_and_numeric() {
        let now = Instant::now();
        let timeout_error: eyre::Report = io::Error::new(io::ErrorKind::TimedOut, "hidden").into();
        let failed = Failure::new(Stage::Fetch, &timeout_error, now, now);
        let response = iroha::Error::Http {
            operation: "private",
            status: 503,
            retry_after: None,
            body: b"hidden".to_vec(),
        };
        let refused = Failure::new(Stage::Fetch, &response.into(), now, now);
        let mut diagnostics = Observer::default();
        diagnostics.status(Duration::from_micros(3), Some(&timeout_error), false);
        diagnostics.status(Duration::from_micros(5), None, true);
        let batch = Batch::default();
        let mut consumed = 0;
        ordered::visit(
            19,
            22,
            |height| {
                let offset = usize::try_from(height - 19)?;
                match height {
                    19 | 20 => {
                        let read = Ok(CandidateRead::Retry(
                            "private caller diagnostics".to_owned(),
                            if height == 19 { failed } else { refused },
                        ));
                        batch.record(offset, height, (3 + offset) % 4, &read);
                    }
                    21 => batch.0[offset].set(Attempt::Ready).unwrap(),
                    _ => batch.record(offset, height, 2, &Err(eyre::eyre!("hidden"))),
                }
                Ok(())
            },
            |()| {
                consumed += 1;
                Ok(false)
            },
        )
        .unwrap();
        diagnostics.complete(batch, consumed, 22);
        let mut output = Vec::new();
        diagnostics.write_to(&mut output, now, 19, 250).unwrap();
        let output = String::from_utf8(output).unwrap();
        let lines: Vec<_> = output.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("proof_observer=1 status_polls=2 status_behind=1 status_errors=1 status_timeouts=1 status_us=8 attempts=4 retries=2 fetch_retries=2 prepare_retries=0 retry_timeouts=1 "));
        assert!(lines[0].ends_with("discarded=3 discarded_ready=1 discarded_retries=1 retry_records=2 next_height=19 unreconciled=250"));
        assert!(lines[1].starts_with(
            "proof_retry=1 height=19 peer=3 hint=22 stage=1 timeout=1 expired=1 http=0 "
        ));
        assert!(lines[1].ends_with("consumed=1"));
        assert!(lines[2].starts_with(
            "proof_retry=2 height=20 peer=0 hint=22 stage=1 timeout=0 expired=1 http=503 "
        ));
        assert!(lines[2].ends_with("consumed=0"));
        assert!(
            output.split_whitespace().all(|field| field
                .split_once('=')
                .unwrap()
                .1
                .parse::<u128>()
                .is_ok())
        );
        assert!(!output.contains("private") && !output.contains("hidden"));
    }

    #[test]
    fn retries_bound_detail_without_truncating_totals() {
        let now = Instant::now();
        let mut diagnostics = Observer::default();
        let failure = Failure {
            stage: Stage::Prepare,
            elapsed: Duration::from_micros(7),
            finished: now,
            timeout: false,
            expired: false,
            http: 0,
        };
        for _ in 0..=MAX_RECORDS {
            let batch = Batch::default();
            batch.record(0, 9, 0, &Ok(CandidateRead::Retry(String::new(), failure)));
            diagnostics.complete(batch, 1, 9);
        }
        let mut output = Vec::new();
        diagnostics.write_to(&mut output, now, 9, 1).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert_eq!(output.lines().count(), MAX_RECORDS + 1);
        assert!(output.contains(&format!("prepare_retries={} ", MAX_RECORDS + 1)));
        assert!(output.contains(&format!(
            "retry_us={} max_retry_us=7 ",
            7 * (MAX_RECORDS + 1)
        )));
        assert!(
            output.contains("stage=2 timeout=0 expired=0 http=0 elapsed_us=7 at_us=0 consumed=1")
        );
    }
}
