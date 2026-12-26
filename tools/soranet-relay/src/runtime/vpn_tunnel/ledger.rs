//! Usage, prepaid credit and receipts of one paid session.
//!
//! The ledger is pure: callers pass the monotonic and the wall clock. Usage only grows, also
//! across the circuits of a resumed session, and it never exceeds the newest signed voucher.

use std::{sync::Arc, time::Duration};

use iroha_data_model::soranet::{
    vpn::{
        VpnHelperTicketV1, VpnSessionReceiptV1, VpnUsageVoucherEnvelopeV1, VpnUsageVoucherV1,
        vpn_tariff_meter_hash_v1,
    },
    vpn_session::VpnSessionTermsV1,
};
use thiserror::Error;
use tokio::time::Instant;

/// Credit that a client may authorize ahead of recorded usage, and the clock allowance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) struct CreditLimits {
    /// Payload bytes per direction.
    pub(in crate::runtime) bytes: u64,
    /// Service time in milliseconds. It is also the maximum age of a voucher.
    pub(in crate::runtime) active_ms: u64,
    /// Tolerated difference between the client clock and the relay clock.
    pub(in crate::runtime) clock_skew_ms: u64,
}

impl CreditLimits {
    /// Reason for which a client timestamp is unusable at relay time `now_ms`, if any.
    pub(super) fn reject_client_time(self, issued_at_ms: u64, now_ms: u64) -> Option<ClockSkew> {
        let ahead_ms = issued_at_ms.saturating_sub(now_ms);
        let behind_ms = now_ms.saturating_sub(issued_at_ms);
        (ahead_ms > self.clock_skew_ms
            || behind_ms > self.active_ms.saturating_add(self.clock_skew_ms))
        .then_some(ClockSkew {
            direction: if ahead_ms > 0 { "ahead of" } else { "behind" },
            difference_ms: ahead_ms.max(behind_ms),
            allowed_ms: self.clock_skew_ms,
        })
    }
}

/// A client timestamp that is too far from the relay clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("client time is {difference_ms} ms {direction} the relay clock; allowed: {allowed_ms} ms")]
pub(in crate::runtime) struct ClockSkew {
    direction: &'static str,
    difference_ms: u64,
    allowed_ms: u64,
}

/// Cumulative usage of a session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Usage {
    pub(super) ingress_bytes: u64,
    pub(super) egress_bytes: u64,
    pub(super) active_ms: u64,
}

/// Everything that a durable record keeps of a ledger.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct LedgerSnapshot {
    pub(super) voucher: Option<VpnUsageVoucherV1>,
    pub(super) usage: Usage,
    /// Relay clock at the end of the latest service.
    pub(super) service_ended_at_ms: u64,
}

/// Reason for refusing a voucher.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub(in crate::runtime) enum VoucherError {
    #[error("the voucher belongs to another session, quote, relay or metering key")]
    Identity,
    #[error("the voucher signature is invalid")]
    Signature,
    #[error("the voucher sequence, ceilings or time moved backwards")]
    NotCumulative,
    #[error("the voucher was issued outside the validity window of the helper ticket")]
    OutsideTicket,
    #[error(transparent)]
    ClockSkew(#[from] ClockSkew),
    #[error("the voucher authorizes no byte or service-time credit")]
    NoCredit,
    #[error("the voucher fee ceiling does not match the tariff of the helper ticket")]
    Fee,
}

/// Credit that is missing for the next packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shortage {
    Bytes,
    Time,
}

/// Relay-side account of one paid session.
#[derive(Debug, Clone)]
pub(super) struct UsageLedger {
    ticket: Arc<VpnHelperTicketV1>,
    limits: CreditLimits,
    voucher: Option<VpnUsageVoucherV1>,
    usage: Usage,
    /// Service time at which the clock stops until a newer voucher arrives.
    active_ceiling_ms: u64,
    running_since: Option<Instant>,
    service_ended_at_ms: u64,
}

impl UsageLedger {
    /// The account of a session that has not used anything yet.
    #[cfg(test)]
    pub(super) fn new(ticket: Arc<VpnHelperTicketV1>, limits: CreditLimits) -> Self {
        Self::restore(ticket, limits, LedgerSnapshot::default())
    }

    /// Continue from a durable snapshot. The service clock is stopped.
    pub(super) fn restore(
        ticket: Arc<VpnHelperTicketV1>,
        limits: CreditLimits,
        snapshot: LedgerSnapshot,
    ) -> Self {
        let LedgerSnapshot {
            voucher,
            usage,
            service_ended_at_ms,
        } = snapshot;
        let mut ledger = Self {
            ticket,
            limits,
            voucher,
            usage,
            active_ceiling_ms: 0,
            running_since: None,
            service_ended_at_ms,
        };
        ledger.raise_active_ceiling();
        ledger
    }

    fn raise_active_ceiling(&mut self) {
        let signed_ms = self.voucher.as_ref().map_or(0, |v| v.body.active_ms);
        self.active_ceiling_ms =
            signed_ms.min(self.usage.active_ms.saturating_add(self.limits.active_ms));
    }

    pub(super) fn snapshot(&self, now: Instant) -> LedgerSnapshot {
        LedgerSnapshot {
            voucher: self.voucher.clone(),
            usage: self.usage(now),
            service_ended_at_ms: self.service_ended_at_ms,
        }
    }

    /// Usage up to `now`. Time beyond the paid ceiling is not counted.
    pub(super) fn usage(&self, now: Instant) -> Usage {
        let running_ms = self.running_since.map_or(0, |since| {
            u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(u64::MAX)
        });
        Usage {
            active_ms: self
                .usage
                .active_ms
                .saturating_add(running_ms)
                .min(self.active_ceiling_ms.max(self.usage.active_ms)),
            ..self.usage
        }
    }

    /// Move the service time up to `now` from the running clock into the usage.
    ///
    /// The unfinished millisecond stays on the clock. Otherwise a client could avoid paying for
    /// time by sending vouchers often. Time after the paid ceiling was no service and is dropped.
    fn collect_running_time(&mut self, now: Instant) {
        let Some(since) = self.running_since else {
            return;
        };
        let counted_ms = self.usage(now).active_ms;
        let added = Duration::from_millis(counted_ms - self.usage.active_ms);
        self.usage.active_ms = counted_ms;
        self.running_since = Some(if counted_ms < self.active_ceiling_ms {
            since + added
        } else {
            now
        });
    }

    /// Start or stop counting service time. Starting a running clock has no effect on the usage.
    pub(super) fn set_running(&mut self, running: bool, now: Instant, now_ms: u64) {
        self.collect_running_time(now);
        if self.running_since.is_some() {
            self.service_ended_at_ms = self.service_ended_at_ms.max(now_ms);
        }
        self.running_since = running.then(|| self.running_since.unwrap_or(now));
    }

    /// Payload bytes per direction that a client may authorize ahead of its usage.
    pub(super) fn credit_window_bytes(&self) -> u64 {
        self.limits.bytes
    }

    /// Instant at which the paid service time runs out, while the clock is running.
    pub(super) fn time_credit_ends_at(&self) -> Option<Instant> {
        let since = self.running_since?;
        since.checked_add(Duration::from_millis(
            self.active_ceiling_ms.saturating_sub(self.usage.active_ms),
        ))
    }

    pub(super) fn terms(&self, now: Instant) -> VpnSessionTermsV1 {
        let usage = self.usage(now);
        VpnSessionTermsV1 {
            credit_bytes: self.limits.bytes,
            credit_active_ms: self.limits.active_ms,
            used_ingress_bytes: usage.ingress_bytes,
            used_egress_bytes: usage.egress_bytes,
            used_active_ms: usage.active_ms,
            newest_voucher: self.voucher.clone(),
        }
    }

    /// Accept a voucher that is newer than the current one.
    pub(super) fn accept(
        &mut self,
        envelope: &VpnUsageVoucherEnvelopeV1,
        now: Instant,
        now_ms: u64,
    ) -> Result<(), VoucherError> {
        let voucher = &envelope.voucher;
        let body = &voucher.body;
        let ticket = &self.ticket;
        if (body.session_id, body.quote_id, body.relay_id)
            != (ticket.session_id, ticket.quote_id, ticket.relay_id)
            || voucher.client_public_key != ticket.metering_public_key
        {
            return Err(VoucherError::Identity);
        }
        if body.issued_at_ms < ticket.valid_after_ms || body.issued_at_ms >= ticket.expires_at_ms {
            return Err(VoucherError::OutsideTicket);
        }
        if let Some(skew) = self.limits.reject_client_time(body.issued_at_ms, now_ms) {
            return Err(skew.into());
        }
        let usage = self.usage(now);
        if !body.authorizes(usage.ingress_bytes, usage.egress_bytes, usage.active_ms)
            || self.voucher.as_ref().is_some_and(|previous| {
                let previous = &previous.body;
                body.sequence <= previous.sequence
                    || body.issued_at_ms < previous.issued_at_ms
                    || !body.authorizes(
                        previous.ingress_bytes,
                        previous.egress_bytes,
                        previous.active_ms,
                    )
            })
        {
            return Err(VoucherError::NotCumulative);
        }
        if self.voucher.is_none()
            && (body.ingress_bytes == 0 || body.egress_bytes == 0 || body.active_ms == 0)
        {
            return Err(VoucherError::NoCredit);
        }
        if ticket.tariff.fee_ceiling(body).ok().as_ref() != Some(&envelope.fee_ceiling) {
            return Err(VoucherError::Fee);
        }
        voucher.verify().map_err(|_| VoucherError::Signature)?;

        // The old ceiling still applies to the time before this voucher.
        self.collect_running_time(now);
        self.voucher = Some(voucher.clone());
        self.raise_active_ceiling();
        Ok(())
    }

    fn shortage(&self, now: Instant, used: u64, bytes: u64, ceiling: u64) -> Option<Shortage> {
        if self.usage(now).active_ms >= self.active_ceiling_ms {
            Some(Shortage::Time)
        } else if used.checked_add(bytes).is_none_or(|next| next > ceiling) {
            Some(Shortage::Bytes)
        } else {
            None
        }
    }

    /// Credit missing before `bytes` more may be sent to the client.
    pub(super) fn egress_shortage(&self, bytes: u64, now: Instant) -> Option<Shortage> {
        let ceiling = self.voucher.as_ref().map_or(0, |v| v.body.egress_bytes);
        self.shortage(now, self.usage.egress_bytes, bytes, ceiling)
    }

    /// Credit missing before `bytes` more may be taken from the client.
    pub(super) fn ingress_shortage(&self, bytes: u64, now: Instant) -> Option<Shortage> {
        let ceiling = self.voucher.as_ref().map_or(0, |v| v.body.ingress_bytes);
        self.shortage(now, self.usage.ingress_bytes, bytes, ceiling)
    }

    /// Charge a packet that was delivered to the client stream.
    pub(super) fn record_egress(&mut self, bytes: u64) {
        self.usage.egress_bytes = self.usage.egress_bytes.saturating_add(bytes);
    }

    /// Charge a packet that was delivered to the backend.
    pub(super) fn record_ingress(&mut self, bytes: u64) {
        self.usage.ingress_bytes = self.usage.ingress_bytes.saturating_add(bytes);
    }

    /// Receipt for the usage so far, or `None` before the first voucher.
    ///
    /// Consensus requires one interval inside the ticket window whose length is the active time
    /// and which does not end before the voucher was issued. A resumed session was active in
    /// several intervals, so the receipt reports their total as the interval that ends with the
    /// latest service.
    pub(super) fn receipt(
        &self,
        now: Instant,
    ) -> Option<Result<VpnSessionReceiptV1, VoucherError>> {
        let voucher = self.voucher.as_ref()?;
        let ticket = &self.ticket;
        let usage = self.usage(now);
        let ended_at_ms = self
            .service_ended_at_ms
            .max(voucher.body.issued_at_ms)
            .max(ticket.valid_after_ms.saturating_add(usage.active_ms))
            .min(ticket.expires_at_ms);
        let active_ms = usage
            .active_ms
            .min(ended_at_ms.saturating_sub(ticket.valid_after_ms));
        let Ok(earned_fee) =
            ticket
                .tariff
                .fee_for_usage(usage.ingress_bytes, usage.egress_bytes, active_ms)
        else {
            return Some(Err(VoucherError::Fee));
        };
        if !voucher
            .body
            .authorizes(usage.ingress_bytes, usage.egress_bytes, active_ms)
        {
            return Some(Err(VoucherError::NotCumulative));
        }
        Some(Ok(VpnSessionReceiptV1 {
            session_id: ticket.session_id,
            quote_id: ticket.quote_id,
            payment_tx_hash: ticket.payment_tx_hash,
            account_hash: ticket.account_hash,
            relay_id: ticket.relay_id,
            ingress_bytes: usage.ingress_bytes,
            egress_bytes: usage.egress_bytes,
            // Cover traffic is local telemetry, not consensus evidence.
            cover_bytes: 0,
            uptime_secs: u32::try_from(active_ms.div_ceil(1_000)).unwrap_or(u32::MAX),
            started_at_ms: ended_at_ms - active_ms,
            ended_at_ms,
            exit_class: ticket.exit_class,
            meter_hash: vpn_tariff_meter_hash_v1(&ticket.tariff),
            earned_fee,
            highest_voucher_sequence: voucher.body.sequence,
            client_voucher_hash: voucher.hash(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use iroha_data_model::soranet::vpn::VpnUsageVoucherBodyV1;

    use super::super::test_support::{METERING_SEED, key, ticket};
    use super::*;

    const LIMITS: CreditLimits = CreditLimits {
        bytes: 1_000,
        active_ms: 15_000,
        clock_skew_ms: 5_000,
    };
    /// Wall-clock start of the fixture ticket window.
    const OPENED: u64 = 1_000_000;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    fn body(sequence: u64, ingress: u64, egress: u64, active_ms: u64) -> VpnUsageVoucherBodyV1 {
        let ticket = ticket(OPENED);
        VpnUsageVoucherBodyV1 {
            session_id: ticket.session_id,
            quote_id: ticket.quote_id,
            relay_id: ticket.relay_id,
            sequence,
            ingress_bytes: ingress,
            egress_bytes: egress,
            active_ms,
            issued_at_ms: OPENED + 100,
        }
    }

    fn signed(body: VpnUsageVoucherBodyV1) -> VpnUsageVoucherEnvelopeV1 {
        VpnUsageVoucherEnvelopeV1 {
            fee_ceiling: ticket(OPENED)
                .tariff
                .fee_ceiling(&body)
                .expect("fixture fee"),
            voucher: VpnUsageVoucherV1::try_sign(body, key(METERING_SEED).private_key())
                .expect("fixture voucher"),
        }
    }

    fn ledger() -> UsageLedger {
        UsageLedger::new(Arc::new(ticket(OPENED)), LIMITS)
    }

    fn accept(
        ledger: &mut UsageLedger,
        body: VpnUsageVoucherBodyV1,
        now: Instant,
    ) -> Result<(), VoucherError> {
        ledger.accept(&signed(body), now, OPENED + 100)
    }

    #[test]
    fn neither_the_number_nor_the_rate_of_vouchers_changes_the_service_time() {
        let mut ledger = ledger();
        let start = Instant::now();
        accept(&mut ledger, body(0, 1_000, 1_000, 15_000), start).expect("first voucher");
        ledger.set_running(true, start, OPENED + 100);
        // One voucher every 0.9 ms for 10 s.
        for sequence in 1..=11_111 {
            let now = start + Duration::from_micros(900 * sequence);
            accept(&mut ledger, body(sequence, 1_000, 1_000, 15_000), now)
                .unwrap_or_else(|error| panic!("voucher {sequence}: {error}"));
        }
        assert_eq!(ledger.usage(start + ms(10_000)).active_ms, 10_000);
    }

    #[test]
    fn starting_a_running_clock_again_keeps_the_unfinished_millisecond() {
        let mut ledger = ledger();
        let start = Instant::now();
        accept(&mut ledger, body(0, 1_000, 1_000, 15_000), start).expect("voucher");
        for step in 0..10_000 {
            ledger.set_running(true, start + Duration::from_micros(900 * step), OPENED);
        }
        assert_eq!(ledger.usage(start + ms(9_000)).active_ms, 9_000);
    }

    #[test]
    fn vouchers_must_be_newer_and_cumulative() {
        let now = Instant::now();
        let mut ledger = ledger();
        assert_eq!(
            accept(&mut ledger, body(0, 0, 1_000, 1), now),
            Err(VoucherError::NoCredit)
        );
        accept(&mut ledger, body(5, 1_000, 1_000, 10_000), now).expect("first voucher");
        for stale in [
            body(5, 1_000, 1_000, 10_000),
            body(6, 999, 1_000, 10_000),
            body(6, 1_000, 999, 10_000),
            body(6, 1_000, 1_000, 9_999),
            VpnUsageVoucherBodyV1 {
                issued_at_ms: OPENED + 99,
                ..body(6, 1_000, 1_000, 10_000)
            },
        ] {
            assert_eq!(
                accept(&mut ledger, stale, now),
                Err(VoucherError::NotCumulative)
            );
        }
        ledger.record_egress(600);
        // The client alone decides how many bytes it pays ahead. After packets were dropped it
        // counts more bytes than the relay does.
        accept(&mut ledger, body(6, 9_000, 1_600, 10_000), now).expect("refreshed voucher");
    }

    #[test]
    fn vouchers_bind_the_session_key_fee_and_ticket_window() {
        let now = Instant::now();
        let good = body(1, 1_000, 1_000, 10_000);
        let refuse = |envelope: &VpnUsageVoucherEnvelopeV1, expected| {
            assert_eq!(
                ledger().accept(envelope, now, OPENED + 100),
                Err(expected),
                "{envelope:?}"
            );
        };
        for foreign in [
            VpnUsageVoucherBodyV1 {
                session_id: [9; 16],
                ..good
            },
            VpnUsageVoucherBodyV1 {
                quote_id: [9; 32],
                ..good
            },
            VpnUsageVoucherBodyV1 {
                relay_id: [9; 32],
                ..good
            },
        ] {
            refuse(&signed(foreign), VoucherError::Identity);
        }
        let mut other_key = signed(good);
        other_key.voucher = VpnUsageVoucherV1::try_sign(good, key(METERING_SEED + 1).private_key())
            .expect("other signer");
        refuse(&other_key, VoucherError::Identity);
        let mut altered = signed(good);
        altered.voucher.body.active_ms -= 1;
        refuse(&altered, VoucherError::Signature);
        let mut wrong_fee = signed(good);
        wrong_fee.fee_ceiling = ticket(OPENED).tariff.lease_fee;
        refuse(&wrong_fee, VoucherError::Fee);
        for issued_at_ms in [OPENED - 1, ticket(OPENED).expires_at_ms] {
            refuse(
                &signed(VpnUsageVoucherBodyV1 {
                    issued_at_ms,
                    ..good
                }),
                VoucherError::OutsideTicket,
            );
        }
    }

    #[test]
    fn client_clock_may_differ_by_the_allowance_only() {
        let now = 50_000;
        assert_eq!(LIMITS.reject_client_time(now + 5_000, now), None);
        assert_eq!(LIMITS.reject_client_time(now - 20_000, now), None);
        let ahead = LIMITS
            .reject_client_time(now + 5_001, now)
            .expect("too far ahead");
        assert_eq!(
            ahead.to_string(),
            "client time is 5001 ms ahead of the relay clock; allowed: 5000 ms"
        );
        let behind = LIMITS
            .reject_client_time(now - 20_001, now)
            .expect("too far behind");
        assert!(behind.to_string().contains("20001 ms behind the relay"));
    }

    #[test]
    fn service_time_pauses_at_the_ceiling_and_the_pause_is_not_charged() {
        let start = Instant::now();
        let mut ledger = ledger();
        accept(&mut ledger, body(1, 1_000, 1_000, 4_000), start).expect("first voucher");
        ledger.set_running(true, start, OPENED + 100);
        assert_eq!(ledger.time_credit_ends_at(), Some(start + ms(4_000)));
        assert_eq!(ledger.egress_shortage(1, start + ms(3_999)), None);
        let late = start + ms(9_000);
        assert_eq!(ledger.egress_shortage(1, late), Some(Shortage::Time));
        assert_eq!(ledger.ingress_shortage(1, late), Some(Shortage::Time));
        assert_eq!(ledger.usage(late).active_ms, 4_000);
        accept(&mut ledger, body(2, 1_000, 1_000, 6_000), late).expect("late voucher");
        assert_eq!(ledger.egress_shortage(1, late), None);
        assert_eq!(ledger.usage(late + ms(500)).active_ms, 4_500);
        assert_eq!(ledger.time_credit_ends_at(), Some(late + ms(2_000)));
    }

    #[test]
    fn signed_time_beyond_the_window_does_not_extend_credit() {
        let start = Instant::now();
        let mut ledger = ledger();
        accept(&mut ledger, body(1, 1_000, 1_000, 1_000_000), start).expect("generous voucher");
        ledger.set_running(true, start, OPENED + 100);
        assert_eq!(ledger.usage(start + ms(60_000)).active_ms, 15_000);
    }

    #[test]
    fn byte_shortage_is_exact_in_each_direction() {
        let now = Instant::now();
        let mut ledger = ledger();
        assert_eq!(ledger.egress_shortage(1, now), Some(Shortage::Time));
        accept(&mut ledger, body(1, 500, 1_000, 10_000), now).expect("voucher");
        ledger.record_egress(400);
        assert_eq!(ledger.egress_shortage(600, now), None);
        assert_eq!(ledger.egress_shortage(601, now), Some(Shortage::Bytes));
        assert_eq!(ledger.ingress_shortage(500, now), None);
        ledger.record_ingress(1);
        assert_eq!(ledger.ingress_shortage(500, now), Some(Shortage::Bytes));
    }

    #[test]
    fn usage_accumulates_across_circuits_and_restores_from_a_snapshot() {
        let start = Instant::now();
        let mut ledger = ledger();
        accept(&mut ledger, body(1, 1_000, 1_000, 10_000), start).expect("voucher");
        ledger.set_running(true, start, OPENED + 100);
        ledger.record_ingress(10);
        ledger.record_egress(20);
        ledger.set_running(false, start + ms(3_000), OPENED + 3_100);
        assert_eq!(ledger.time_credit_ends_at(), None);
        let snapshot = ledger.snapshot(start + ms(60_000));
        assert_eq!(
            snapshot.usage,
            Usage {
                ingress_bytes: 10,
                egress_bytes: 20,
                active_ms: 3_000
            }
        );
        let mut resumed = UsageLedger::restore(Arc::new(ticket(OPENED)), LIMITS, snapshot);
        let later = start + ms(100_000);
        resumed.set_running(true, later, OPENED + 100_000);
        resumed.record_egress(5);
        resumed.set_running(false, later + ms(2_000), OPENED + 102_000);
        let terms = resumed.terms(later + ms(9_000));
        assert_eq!(
            (
                terms.used_ingress_bytes,
                terms.used_egress_bytes,
                terms.used_active_ms
            ),
            (10, 25, 5_000)
        );
        terms.verify(&ticket(OPENED)).expect("client accepts terms");
    }

    fn assert_consensus_interval(receipt: &VpnSessionReceiptV1, issued_at_ms: u64) {
        let ticket = ticket(OPENED);
        assert!(receipt.started_at_ms >= ticket.valid_after_ms);
        assert!(receipt.ended_at_ms <= ticket.expires_at_ms);
        assert!(issued_at_ms <= receipt.ended_at_ms);
        let active_ms = receipt.ended_at_ms - receipt.started_at_ms;
        assert_eq!(u64::from(receipt.uptime_secs), active_ms.div_ceil(1_000));
        assert_eq!(
            receipt.earned_fee,
            ticket
                .tariff
                .fee_for_usage(receipt.ingress_bytes, receipt.egress_bytes, active_ms)
                .expect("fixture fee")
        );
    }

    #[test]
    fn receipts_project_every_session_into_the_consensus_window() {
        let start = Instant::now();
        assert!(ledger().receipt(start).is_none());
        let expires = ticket(OPENED).expires_at_ms;
        // Voucher time, service end and active time at the edges of the ticket window.
        for (issued_at_ms, active_ms, ended_at_ms) in [
            (OPENED, 0, 0),
            (OPENED + 100, 5_000, OPENED + 3_000),
            (OPENED + 7_000, 1_000, OPENED + 5_000),
            (expires - 1, 599_000, expires + 4_000),
            (expires - 1, 700_000, expires),
        ] {
            let voucher = signed(VpnUsageVoucherBodyV1 {
                issued_at_ms,
                ..body(9, 500, 600, 800_000)
            })
            .voucher;
            let ledger = UsageLedger::restore(
                Arc::new(ticket(OPENED)),
                LIMITS,
                LedgerSnapshot {
                    voucher: Some(voucher.clone()),
                    usage: Usage {
                        ingress_bytes: 500,
                        egress_bytes: 600,
                        active_ms,
                    },
                    service_ended_at_ms: ended_at_ms,
                },
            );
            let receipt = ledger
                .receipt(start)
                .expect("voucher present")
                .expect("valid receipt");
            assert_consensus_interval(&receipt, issued_at_ms);
            assert_eq!(receipt.client_voucher_hash, voucher.hash());
            assert_eq!(receipt.exit_class, ticket(OPENED).exit_class);
            assert_eq!(
                receipt.ended_at_ms - receipt.started_at_ms,
                active_ms.min(expires - OPENED)
            );
        }
    }
}
