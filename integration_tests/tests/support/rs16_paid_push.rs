//! Verify a real voter's paid delivery from its persisted cursor on a closed local network.
//! Refuse its notification before and after restart. Only acknowledge the next request
//! once the same job and its additional retry are visible on disk.

#[path = "paid_notification.rs"]
pub(super) mod notification;
use eyre::{Result, bail, ensure, eyre};
use iroha_core::sumeragi::certified_chain::CertifiedBlock;
use iroha_data_model::account::AccountId;
use norito::json::Value;
pub(crate) use notification::configure;
use notification::read_record;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncWriteExt as _,
    runtime::Runtime,
    sync::{mpsc, watch},
};

/// Freeze the receiver's response at accept time. A buffered refusal stays
/// attributable to its original phase even if the test has since enabled acks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    BeforeStop,
    Restarted,
    Acknowledge,
}

/// Read a single bounded loopback request. Do not retain provider headers.
async fn receive(
    stream: &mut tokio::net::TcpStream,
    phase: Phase,
    check: Option<&BeforeAck>,
) -> Result<(Value, Phase)> {
    let body = notification::read_body(stream).await?;
    if let Some(check) = check {
        check.verify(&body)?;
    }
    // A successful APNs POST has no response body. Force a fresh loopback
    // connection for each request, including the retries across process death.
    let response: &[u8] = if phase == Phase::Acknowledge {
        notification::SUCCESS
    } else {
        b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    };
    stream.write_all(response).await?;
    Ok((body, phase))
}

pub(super) struct Probe {
    root: PathBuf,
    recipient: AccountId,
    receiver: tokio::task::JoinHandle<Result<()>>,
    deliveries: mpsc::Receiver<Result<(Value, Phase)>>,
    phase: watch::Sender<(Phase, Option<std::sync::Arc<BeforeAck>>)>,
}

impl Probe {
    /// Serve the already registered device. Keep the listener alive across a restart.
    pub(super) fn start(
        rt: &Runtime,
        listener: Arc<tokio::net::TcpListener>,
        root: PathBuf,
        recipient: AccountId,
    ) -> Self {
        let (tx, deliveries) = mpsc::channel(8);
        let (phase, responses) = watch::channel((Phase::BeforeStop, None));
        let receiver = rt.spawn(async move {
            loop {
                tokio::select! {
                    () = tx.closed() => break Ok(()),
                    result = listener.accept() => {
                        let received = async {
                            let (mut socket, address) = result?;
                            ensure!(address.ip().is_loopback());
                            let (phase, check) = responses.borrow().clone();
                            tokio::time::timeout(Duration::from_secs(5), receive(&mut socket, phase, check.as_deref())).await?
                        }.await;
                        let failed = received.is_err();
                        tx.send(received).await.map_err(|_| eyre!("additional request during listener handoff"))?;
                        if failed { break Ok(()); }
                    }
                }
            }
        });
        Self {
            root,
            recipient,
            receiver,
            deliveries,
            phase,
        }
    }

    /// Return exclusive use of the listener to the next ordinary payment.
    pub(super) fn finish(mut self, rt: &Runtime) -> Result<()> {
        self.deliveries.close();
        rt.block_on(async { tokio::time::timeout(Duration::from_secs(5), self.receiver).await })???;
        ensure!(
            self.deliveries.is_empty(),
            "extra notification after retirement"
        );
        Ok(())
    }

    fn wait_cursor(&self, block: &CertifiedBlock, deadline: Instant) -> Result<()> {
        notification::wait_cursor(&self.root, &block.block().header(), deadline)
    }

    /// Check the entire public activity against the independently certified payment.
    pub(super) fn observe(
        &mut self,
        rt: &Runtime,
        block: &CertifiedBlock,
        deadline: Instant,
    ) -> Result<Value> {
        let [input] = block.block().external_entrypoints_slice() else {
            bail!("expected one payment");
        };
        let expected = notification::incoming(&self.recipient, input.hash(), block.height());
        let phase = self.delivery(rt, block, &expected, deadline)?;
        ensure!(
            phase == self.phase.borrow().0,
            "unexpected push response phase"
        );
        Ok(expected)
    }

    fn delivery(
        &mut self,
        rt: &Runtime,
        block: &CertifiedBlock,
        expected: &Value,
        deadline: Instant,
    ) -> Result<Phase> {
        let (body, phase) = rt
            .block_on(async {
                tokio::time::timeout_at(deadline.into(), self.deliveries.recv()).await
            })?
            .ok_or_else(|| eyre!("push receiver stopped"))??;
        ensure!(
            &body == expected,
            "unexpected notification or response for H{}",
            block.height()
        );
        self.wait_cursor(block, deadline)?;
        if phase == Phase::Acknowledge {
            // The worker retires a job only after processing the HTTP response.
            // Observe that durable effect before allowing the next payment.
            notification::wait_empty(&self.root, deadline)?;
            eprintln!(
                "RS16_PAID_PUSH received=H{} local_response=200 pending=0",
                block.height()
            );
        } else {
            eprintln!(
                "RS16_PAID_PUSH received=H{} local_response=503",
                block.height()
            );
        }
        Ok(phase)
    }

    /// Inspect stable records while the owning validator is stopped. One payment means exactly one job.
    pub(super) fn stopped(&mut self, block: &CertifiedBlock, body: &Value) -> Result<Pending> {
        while let Ok(earlier) = self.deliveries.try_recv() {
            let (previous, phase) = earlier?;
            ensure!(
                phase == Phase::BeforeStop && &previous == body,
                "unexpected notification before restart"
            );
        }
        self.wait_cursor(block, Instant::now())?;
        let jobs = std::fs::read_dir(self.root.join("queue"))?
            .take(2)
            .collect::<std::io::Result<Vec<_>>>()?;
        ensure!(jobs.len() == 1, "missing or duplicate durable payment job");
        let path = jobs[0].path();
        let job = read_record(&path, 16 * 1024)?;
        let retry = Retry::read(&job, wall_ms()?)?;
        ensure!(
            retry.attempts < MAX_ATTEMPTS,
            "no bounded restart retry remains"
        );
        let payload = job
            .get("payload")
            .ok_or_else(|| eyre!("missing payment payload"))?;
        let delivered = body.get("iroha").ok_or_else(|| eyre!("missing delivery"))?;
        ensure!(
            job.get("account_id") == delivered.get("account_id")
                && job.get("target_platform").and_then(Value::as_str) == Some("APNS"),
            "wrong stopped notification owner or platform"
        );
        for key in ["account_id", "tx_hash", "direction", "activity_kind"] {
            ensure!(
                payload.get(key) == delivered.get(key),
                "pending job differs in {key}"
            );
        }
        ensure!(
            payload.get("block_height").and_then(Value::as_u64) == Some(block.height())
                && payload.get("instruction_index").and_then(Value::as_u64) == Some(0)
        );
        eprintln!("RS16_PAID_PUSH durable=H{} pending=1", block.height());
        self.phase
            .send((Phase::Restarted, None))
            .map_err(|_| eyre!("push receiver stopped"))?;
        Ok(Pending { path, job, retry })
    }
}

/// The same on-disk job must have been tried by the new process. Earlier
/// buffered HTTP requests alone cannot establish a retry across process death.
#[derive(Clone)]
pub(super) struct Pending {
    path: PathBuf,
    job: Value,
    retry: Retry,
}

// Torii's push::retry_backoff starts at 30 s times 2^attempts. Bound this
// scenario to four refusals (60, 120, 240, 480 s), including an in-flight
// retry at shutdown and one crossing the acknowledgement transition.
const MAX_ATTEMPTS: u64 = 4;
const DISPATCH_TICK_MS: u64 = 5_000;
// One worker tick, one HTTP request and one response/publication window.
const DELIVERY_GRACE_MS: u64 =
    DISPATCH_TICK_MS + 2 * iroha_config::parameters::defaults::torii::PUSH_REQUEST_TIMEOUT_MS;

fn wall_ms() -> Result<u64> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_millis()
        .try_into()?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Retry {
    attempts: u64,
    due_ms: u64,
}

impl Retry {
    fn read(job: &Value, now_ms: u64) -> Result<Self> {
        let field = |key: &str| {
            job.get(key)
                .and_then(Value::as_u64)
                .ok_or_else(|| eyre!("missing push retry field {key}"))
        };
        let attempts = field("attempts")?;
        ensure!(
            (1..=MAX_ATTEMPTS).contains(&attempts),
            "unexpected push attempts {attempts}"
        );
        let created = field("created_at_ms")?;
        let updated = field("updated_at_ms")?;
        let due_ms = field("next_attempt_ms")?;
        let delay = 30_000_u64 << attempts;
        // Torii samples next_attempt_ms immediately before updated_at_ms.
        // Refuse future timestamps, excessive waits and a counter that could
        // not have accumulated all of its earlier backoffs.
        let scheduled = due_ms
            .checked_sub(delay)
            .ok_or_else(|| eyre!("impossible push due time"))?;
        ensure!(
            created <= scheduled
                && scheduled <= updated
                && updated <= now_ms
                && updated - scheduled <= DISPATCH_TICK_MS
                && due_ms - created >= 2 * delay - 60_000,
            "inconsistent push retry schedule"
        );
        Ok(Self { attempts, due_ms })
    }

    fn wait(self, now_ms: u64) -> Duration {
        Duration::from_millis(self.due_ms.saturating_sub(now_ms) + DELIVERY_GRACE_MS)
    }

    fn deadline(self) -> Result<Instant> {
        let now = wall_ms()?;
        ensure!(
            self.due_ms.saturating_sub(now) <= 30_000_u64 << self.attempts,
            "push clock moved backwards"
        );
        Ok(Instant::now() + self.wait(now))
    }
}

/// Inspect the stopped voter's original job after reading the entire retry
/// and before writing any success bytes to the loopback connection.
struct BeforeAck {
    root: PathBuf,
    cursor: Value,
    body: Value,
    pending: Pending,
    retry: Retry,
}

impl BeforeAck {
    fn verify(&self, body: &Value) -> Result<()> {
        ensure!(
            body == &self.body,
            "unexpected retry before acknowledgement"
        );
        let cursor = read_record(&self.root.join("applied-block-cursor.json"), 1024)?;
        ensure!(
            cursor == self.cursor,
            "cursor changed before acknowledgement"
        );
        let mut jobs = std::fs::read_dir(self.root.join("queue"))?;
        let item = jobs
            .next()
            .transpose()?
            .ok_or_else(|| eyre!("payment retired before acknowledgement"))?;
        ensure!(
            item.path() == self.pending.path && jobs.next().is_none(),
            "missing or duplicate original job before acknowledgement"
        );
        let current = read_record(&item.path(), 16 * 1024)?;
        self.pending.check_job(&current)?;
        let now = wall_ms()?;
        let observed = Retry::read(&current, now)?;
        // A refusal accepted before the phase change can still be buffered.
        // The main loop separately accounts for every intervening response.
        ensure!(
            observed.due_ms <= now
                && (observed == self.retry
                    || (observed.attempts > self.retry.attempts
                        && observed.due_ms - (30_000_u64 << observed.attempts)
                            >= self.retry.due_ms)),
            "retry did not retain the published schedule before acknowledgement"
        );
        eprintln!(
            "RS16_PAID_PRE_ACK cursor={} pending=1 attempts={}",
            cursor
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| eyre!("missing cursor height"))?,
            observed.attempts
        );
        Ok(())
    }
}

impl Pending {
    fn check_job(&self, current: &Value) -> Result<()> {
        for field in [
            "dedupe_key",
            "payload",
            "created_at_ms",
            "token_fingerprint",
            "target_platform",
            "account_id",
        ] {
            ensure!(
                self.job.get(field).is_some() && current.get(field) == self.job.get(field),
                "restart replaced pending job field {field}"
            );
        }
        Ok(())
    }

    /// A 503 can reach the receiver before Torii publishes the updated job.
    /// The prior schedule bounds that publication wait. A stale read never
    /// refreshes the deadline.
    fn advanced(&self, previous: Retry, deadline: Instant) -> Result<Retry> {
        loop {
            let current = read_record(&self.path, 16 * 1024)?;
            self.check_job(&current)?;
            let observed = Retry::read(&current, wall_ms()?)?;
            if observed.attempts > previous.attempts {
                ensure!(
                    observed.due_ms - (30_000_u64 << observed.attempts) >= previous.due_ms,
                    "retry occurred before the previous due time"
                );
                eprintln!(
                    "RS16_PAID_PUSH retry_after_restart previous={} observed={}",
                    previous.attempts, observed.attempts
                );
                return Ok(observed);
            }
            ensure!(
                observed == previous && Instant::now() < deadline,
                "restart lost the pending retry"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    pub(super) fn retry_and_drain(
        self,
        probe: &mut Probe,
        rt: &Runtime,
        block: &CertifiedBlock,
        expected: &Value,
    ) -> Result<()> {
        let mut durable = self.retry;
        let mut deadline = durable.deadline()?;
        let mut seen = durable.attempts;
        loop {
            // Compare every payload. A queued 503 may already be included in
            // the latest persisted counter, so only a new durable attempt
            // grants a new wait and only the same job can authorize it.
            let phase = probe.delivery(rt, block, expected, deadline)?;
            seen = note_response(phase, self.retry.attempts, seen, durable.attempts)?;
            if phase == Phase::Acknowledge {
                probe
                    .phase
                    .send((Phase::Acknowledge, None))
                    .map_err(|_| eyre!("push receiver stopped after acknowledgement"))?;
                return Ok(());
            }
            if seen > durable.attempts {
                durable = self.advanced(durable, deadline)?;
                deadline = durable.deadline()?;
            }
            if seen == self.retry.attempts + 1 {
                let check = BeforeAck {
                    root: probe.root.clone(),
                    cursor: norito::json!({
                        "version": 1,
                        "height": (block.height()),
                        "block_hash": (block.block_hash())
                    }),
                    body: expected.clone(),
                    pending: self.clone(),
                    retry: durable,
                };
                probe
                    .phase
                    .send((Phase::Acknowledge, Some(std::sync::Arc::new(check))))
                    .map_err(|_| eyre!("push receiver stopped before acknowledgement"))?;
            }
        }
    }
}

/// Old refusals never count as fresh work. A later 200 is only meaningful
/// after accounting for all the intervening HTTP and durable retry evidence.
fn note_response(phase: Phase, stopped: u64, seen: u64, durable: u64) -> Result<u64> {
    match phase {
        Phase::BeforeStop => ensure!(seen == stopped, "out-of-order stale refusal"),
        Phase::Restarted => {
            ensure!(seen < MAX_ATTEMPTS, "too many refused push attempts");
            return Ok(seen + 1);
        }
        Phase::Acknowledge => ensure!(
            seen > stopped && seen == durable,
            "missing persisted or observed refusal"
        ),
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(attempts: u64, scheduled: u64, due: u64) -> Value {
        norito::json!({
            "attempts": attempts,
            "created_at_ms": 1_000,
            "updated_at_ms": scheduled,
            "next_attempt_ms": due,
            "dedupe_key": "job",
            "payload": {"block_height": 3},
            "token_fingerprint": "fixture",
            "target_platform": "APNS",
            "account_id": "recipient"
        })
    }

    #[test]
    fn listener_handoff_waits_for_exit_and_rejects_buffered_deliveries() -> Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()?;
        for buffered in [false, true] {
            let (tx, deliveries) = mpsc::channel(1);
            if buffered {
                tx.try_send(Ok((Value::Null, Phase::BeforeStop))).unwrap();
            }
            let (phase, _responses) = watch::channel((Phase::BeforeStop, None));
            let receiver = rt.spawn(async move {
                tx.closed().await;
                Ok(())
            });
            let probe = Probe {
                root: PathBuf::new(),
                recipient: iroha_test_samples::BOB_ID.clone(),
                receiver,
                deliveries,
                phase,
            };
            assert_eq!(probe.finish(&rt).is_err(), buffered);
        }
        Ok(())
    }

    #[test]
    fn delivery_wait_uses_only_the_remaining_scheduled_backoff() -> Result<()> {
        for (attempts, scheduled, delay) in [
            (1, 1_000, 60_000),
            (2, 61_000, 120_000),
            (3, 181_000, 240_000),
            (4, 421_000, 480_000),
        ] {
            let due = scheduled + delay;
            let retry = Retry::read(&record(attempts, scheduled, due), scheduled)?;
            assert_eq!(
                retry.wait(scheduled),
                Duration::from_millis(delay + DELIVERY_GRACE_MS)
            );
            assert_eq!(
                retry.wait(due - 1),
                Duration::from_millis(1 + DELIVERY_GRACE_MS)
            );
            assert_eq!(
                retry.wait(due + 1),
                Duration::from_millis(DELIVERY_GRACE_MS)
            );
        }
        Ok(())
    }

    #[test]
    fn impossible_or_unbounded_delivery_schedules_fail_closed() {
        for job in [
            record(0, 1_000, 31_000),
            record(5, 901_000, 1_861_000),
            record(u64::MAX, 1_000, u64::MAX),
            record(1, 1_000, u64::MAX),
            record(1, 1_000, 59_999),
            record(1, 1_000, 61_001),
            record(2, 1_000, 121_000),
            record(3, 200_000, 430_000),
            record(3, 1_001_000, 1_241_000),
        ] {
            assert!(Retry::read(&job, 1_000_000).is_err());
        }
    }

    #[test]
    fn queued_refusals_must_match_the_durable_attempts_before_acknowledgement() -> Result<()> {
        use Phase::{Acknowledge, BeforeStop, Restarted};
        // Two 503s on disk, and one pre-stop response still in the channel.
        let seen = note_response(BeforeStop, 2, 2, 2)?;
        assert_eq!(seen, 2);
        assert!(note_response(Acknowledge, 2, seen, 2).is_err());
        let seen = note_response(Restarted, 2, seen, 2)?;
        assert_eq!(seen, 3);
        assert!(note_response(BeforeStop, 2, seen, 3).is_err());
        assert!(note_response(Acknowledge, 2, seen, 2).is_err());
        assert_eq!(note_response(Acknowledge, 2, seen, 3)?, 3);
        // Another post-restart response can already be included in a
        // single durable read. It must be consumed before the real 200.
        assert!(note_response(Acknowledge, 2, seen, 4).is_err());
        let seen = note_response(Restarted, 2, seen, 4)?;
        assert_eq!(note_response(Acknowledge, 2, seen, 4)?, 4);
        assert!(note_response(Restarted, 2, seen, 4).is_err());
        Ok(())
    }

    #[test]
    fn acknowledgement_requires_the_certified_cursor_and_pending_retry() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let queue = root.join("queue");
        std::fs::create_dir(&queue)?;
        let path = queue.join("job.json");
        let cursor_path = root.join("applied-block-cursor.json");
        let cursor = norito::json!({"version": 1, "height": 3, "block_hash": "paid"});
        let body = norito::json!({"iroha": {"block_height": "3"}});
        let job = record(1, 1_000, 61_000);
        let current = record(2, 61_000, 181_000);
        let check = BeforeAck {
            root: root.to_owned(),
            cursor: cursor.clone(),
            body: body.clone(),
            pending: Pending {
                path: path.clone(),
                retry: Retry::read(&job, 1_000)?,
                job: job.clone(),
            },
            retry: Retry::read(&current, 61_000)?,
        };
        std::fs::write(&cursor_path, norito::json::to_vec(&cursor)?)?;
        std::fs::write(&path, norito::json::to_vec(&current)?)?;
        check.verify(&body)?;
        assert!(check.verify(&Value::Null).is_err());
        std::fs::write(&path, norito::json::to_vec(&job)?)?;
        assert!(check.verify(&body).is_err());
        std::fs::write(&path, norito::json::to_vec(&current)?)?;
        std::fs::write(
            &cursor_path,
            br#"{"version":1,"height":3,"block_hash":"other"}"#,
        )?;
        assert!(check.verify(&body).is_err());
        std::fs::write(&cursor_path, norito::json::to_vec(&cursor)?)?;
        let extra = queue.join("extra.json");
        std::fs::copy(&path, &extra)?;
        assert!(check.verify(&body).is_err());
        std::fs::remove_file(extra)?;
        std::fs::remove_file(path)?;
        assert!(check.verify(&body).is_err());
        Ok(())
    }

    #[test]
    fn retries_cannot_replace_any_original_job_binding() -> Result<()> {
        let original = record(1, 1_000, 61_000);
        let pending = Pending {
            path: PathBuf::new(),
            retry: Retry::read(&original, 1_000)?,
            job: original,
        };
        let current = record(2, 61_000, 181_000);
        pending.check_job(&current)?;
        for key in [
            "dedupe_key",
            "payload",
            "created_at_ms",
            "token_fingerprint",
            "target_platform",
            "account_id",
        ] {
            let mut changed = current.clone();
            *changed.get_mut(key).unwrap() = Value::Null;
            assert!(pending.check_job(&changed).is_err());
        }
        Ok(())
    }
}
