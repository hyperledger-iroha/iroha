//! Shared access to the ledger of a session, and waiting for credit.

use std::{
    future::pending,
    sync::{Mutex as StdMutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use iroha_data_model::soranet::vpn::VpnUsageVoucherEnvelopeV1;
use tokio::{
    sync::Notify,
    time::{Instant, timeout_at},
};

use super::{
    super::unix_time_ms,
    ledger::{Shortage, UsageLedger, VoucherError},
};

/// Ledger of one session together with the signal that a voucher raised its ceilings.
#[derive(Debug)]
pub(super) struct Meter {
    ledger: StdMutex<UsageLedger>,
    credit: Notify,
}

impl Meter {
    pub(super) fn new(ledger: UsageLedger) -> Self {
        Self {
            ledger: StdMutex::new(ledger),
            credit: Notify::new(),
        }
    }

    pub(super) fn ledger(&self) -> MutexGuard<'_, UsageLedger> {
        // Ledger methods change nothing before their last fallible step.
        self.ledger.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Count service time until the guard is dropped, on whichever path that happens.
    pub(super) fn start(&self) -> RunningMeter<'_> {
        self.set_running(true);
        RunningMeter(self)
    }

    /// Stop counting service time. Repeating it has no effect.
    pub(super) fn stop(&self) {
        self.set_running(false);
    }

    fn set_running(&self, running: bool) {
        self.ledger()
            .set_running(running, Instant::now(), unix_time_ms(SystemTime::now()));
    }

    pub(super) fn accept(&self, envelope: &VpnUsageVoucherEnvelopeV1) -> Result<(), VoucherError> {
        self.ledger()
            .accept(envelope, Instant::now(), unix_time_ms(SystemTime::now()))?;
        self.credit.notify_waiters();
        Ok(())
    }

    /// Wait until `bytes` more may be sent to the client. Returns `false` after `limit`.
    pub(super) async fn wait_for_egress_credit(&self, bytes: u64, limit: Duration) -> bool {
        self.wait(limit, |ledger| {
            ledger.egress_shortage(bytes, Instant::now()).is_none()
        })
        .await
    }

    async fn wait(&self, limit: Duration, ready: impl Fn(&UsageLedger) -> bool) -> bool {
        let deadline = Instant::now() + limit;
        loop {
            // Register before the check, so that a voucher in between is not missed.
            let raised = self.credit.notified();
            tokio::pin!(raised);
            raised.as_mut().enable();
            if ready(&self.ledger()) {
                return true;
            }
            if timeout_at(deadline, raised).await.is_err() {
                return false;
            }
        }
    }

    pub(super) fn ingress_shortage(&self, bytes: u64) -> Option<Shortage> {
        self.ledger().ingress_shortage(bytes, Instant::now())
    }

    /// Return once the client has provided no service time for `limit` after its credit ran out.
    pub(super) async fn abandoned(&self, limit: Duration) {
        loop {
            let raised = self.credit.notified();
            tokio::pin!(raised);
            raised.as_mut().enable();
            let ends_at = self.ledger().time_credit_ends_at();
            let Some(ends_at) = ends_at else {
                pending::<()>().await;
                unreachable!("a pending future never completes")
            };
            if timeout_at(ends_at + limit, raised).await.is_err() {
                return;
            }
        }
    }
}

/// Service clock of the circuit that currently serves a session.
#[derive(Debug)]
pub(super) struct RunningMeter<'a>(&'a Meter);

impl Drop for RunningMeter<'_> {
    fn drop(&mut self) {
        self.0.stop();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        super::{
            ledger::CreditLimits,
            test_support::{METERING_SEED, now_ms, ticket, voucher_envelope},
        },
        *,
    };

    fn meter() -> Meter {
        Meter::new(UsageLedger::new(
            Arc::new(ticket(now_ms())),
            CreditLimits {
                bytes: 1_000,
                active_ms: 15_000,
                clock_skew_ms: 5_000,
            },
        ))
    }

    fn pay(meter: &Meter, sequence: u64, egress: u64, active_ms: u64) {
        let ticket = ticket(now_ms());
        meter
            .accept(&voucher_envelope(
                &ticket,
                METERING_SEED,
                sequence,
                500,
                egress,
                active_ms,
            ))
            .expect("valid voucher");
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_packet_continues_with_the_next_voucher() {
        let meter = meter();
        pay(&meter, 1, 100, 10_000);
        assert!(meter.wait_for_egress_credit(100, Duration::ZERO).await);
        let raise = async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            pay(&meter, 2, 101, 10_000);
        };
        let (raised, ()) = tokio::join!(
            meter.wait_for_egress_credit(101, Duration::from_secs(4)),
            raise
        );
        assert!(raised);
        assert!(
            !meter
                .wait_for_egress_credit(102, Duration::from_secs(4))
                .await
        );
    }

    #[tokio::test(start_paused = true)]
    async fn service_ends_only_after_the_paid_time_and_the_grace_period() {
        let meter = meter();
        pay(&meter, 1, 100, 2_000);
        let running = meter.start();
        let started = Instant::now();
        let refresh = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            pay(&meter, 2, 100, 5_000);
        };
        tokio::join!(meter.abandoned(Duration::from_secs(4)), refresh);
        assert_eq!(started.elapsed(), Duration::from_secs(9));
        drop(running);
        assert_eq!(meter.ledger().usage(Instant::now()).active_ms, 5_000);
        assert!(
            tokio::time::timeout(Duration::from_secs(60), meter.abandoned(Duration::ZERO))
                .await
                .is_err(),
            "a stopped clock never runs out"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn dropping_the_guard_stops_the_clock() {
        let meter = meter();
        pay(&meter, 1, 100, 10_000);
        let service = async {
            let _running = meter.start();
            pending::<()>().await;
        };
        let _ = tokio::time::timeout(Duration::from_secs(3), service).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(meter.ledger().usage(Instant::now()).active_ms, 3_000);
    }
}
