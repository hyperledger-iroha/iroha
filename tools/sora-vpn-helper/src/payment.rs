//! What the client prepays, and how much of it one session has used.
//!
//! Vouchers are cumulative: each one authorizes everything before it and a little more. The client
//! signs at most one credit window ahead of the usage that it and the relay have counted, so a
//! relay that stops serving can claim one window that was not delivered. A new circuit starts from
//! the relay's own count, which costs at most one more window. No claim exceeds the lease fee.

use std::{fmt, time::Duration};

use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::soranet::{
    vpn::{
        VPN_DEFAULT_TUNNEL_MTU_BYTES, VPN_USAGE_VOUCHER_CONTROL_MAGIC, VpnHelperTicketV1,
        VpnUsageVoucherBodyV1, VpnUsageVoucherEnvelopeV1, VpnUsageVoucherV1,
    },
    vpn_session::{VpnSessionMessageError, VpnSessionOpenV1, VpnSessionTermsV1},
};
use norito::codec::Encode as _;
use thiserror::Error;
use tokio::time::Instant;
use zeroize::Zeroizing;

/// Smallest byte credit with which a full packet still fits after half of it was used.
const MIN_WINDOW_BYTES: u64 = 2 * VPN_DEFAULT_TUNNEL_MTU_BYTES as u64;
/// Smallest service time that leaves room to renew the credit over a slow path.
const MIN_WINDOW_MS: u64 = 1_000;

/// Most credit that the client gives at once, whatever the relay asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreditCaps {
    /// Payload bytes per direction.
    pub bytes: u64,
    /// Service time in milliseconds.
    pub active_ms: u64,
}

impl Default for CreditCaps {
    fn default() -> Self {
        Self {
            bytes: 4 << 20,
            active_ms: 30_000,
        }
    }
}

/// Reason for which the client does not pay.
#[derive(Debug, Error)]
pub enum PaymentError {
    /// The key and the ticket do not belong together.
    #[error("the metering key does not match the helper ticket")]
    Key,
    /// A message could not be signed or the relay sent an invalid one.
    #[error(transparent)]
    Message(#[from] VpnSessionMessageError),
    /// The relay accepts too little credit to carry packets.
    #[error("the relay accepts only {bytes} bytes and {active_ms} ms of credit")]
    WindowTooSmall {
        /// Offered bytes per direction.
        bytes: u64,
        /// Offered service time in milliseconds.
        active_ms: u64,
    },
    /// The voucher could not be signed or priced.
    #[error("the usage voucher cannot be issued: {0}")]
    Voucher(String),
    /// Vouchers are only issued for a circuit whose terms are known.
    #[error("no circuit has been attached")]
    NotAttached,
}

/// Account of one circuit.
struct Circuit {
    window_bytes: u64,
    window_ms: u64,
    ingress_bytes: u64,
    egress_bytes: u64,
    /// Service time that the relay had recorded when the circuit was attached.
    active_ms: u64,
    /// When the first voucher of this circuit was issued. The relay starts its clock later.
    paid_since: Option<Instant>,
    /// Ceilings and time of the newest voucher of this circuit.
    signed: Option<(VpnUsageVoucherBodyV1, Instant)>,
    /// Wall clock at one monotonic instant. A step of the wall clock during a circuit would
    /// otherwise make the relay refuse its vouchers.
    clock: (Instant, u64),
}

/// The paying side of one session. It outlives the circuits.
pub struct Payer {
    key: KeyPair,
    ticket: VpnHelperTicketV1,
    ticket_frame: Zeroizing<Vec<u8>>,
    caps: CreditCaps,
    attempt: u64,
    newest: Option<VpnUsageVoucherV1>,
    circuit: Option<Circuit>,
}

impl fmt::Debug for Payer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Payer")
            .field("attempt", &self.attempt)
            .field("attached", &self.circuit.is_some())
            .finish_non_exhaustive()
    }
}

impl Payer {
    /// Take the metering key of a verified ticket.
    ///
    /// # Errors
    /// Fails when the seed is unusable or belongs to another ticket.
    pub fn new(
        metering_seed: &[u8; 32],
        ticket: VpnHelperTicketV1,
        ticket_frame: Zeroizing<Vec<u8>>,
        caps: CreditCaps,
    ) -> Result<Self, PaymentError> {
        let key = KeyPair::try_from_seed(metering_seed.to_vec(), Algorithm::Ed25519)
            .map_err(|_| PaymentError::Key)?;
        if key.public_key() != &ticket.metering_public_key {
            return Err(PaymentError::Key);
        }
        Ok(Self {
            key,
            ticket,
            ticket_frame,
            caps,
            attempt: 0,
            newest: None,
            circuit: None,
        })
    }

    /// The ticket that this session was paid with.
    #[must_use]
    pub const fn ticket(&self) -> &VpnHelperTicketV1 {
        &self.ticket
    }

    /// The signed ticket as the relay receives it.
    #[must_use]
    pub fn ticket_frame(&self) -> &[u8] {
        &self.ticket_frame
    }

    /// First handshake frame of the next circuit, bound to its client hello.
    ///
    /// The attempt follows the clock, so it also grows when the client program was restarted. It
    /// never falls behind the previous one when the clock steps back.
    ///
    /// # Errors
    /// Fails when the request cannot be signed.
    pub fn open(
        &mut self,
        client_hello_hash: &[u8; 32],
        now_ms: u64,
    ) -> Result<Zeroizing<Vec<u8>>, PaymentError> {
        self.circuit = None;
        self.attempt = self.attempt.saturating_add(1).max(now_ms);
        let open = VpnSessionOpenV1::try_sign(
            &self.ticket_frame,
            self.attempt,
            now_ms,
            client_hello_hash,
            self.key.private_key(),
        )?;
        Ok(open.to_frame())
    }

    /// Continue the account from the relay's terms for a new circuit.
    ///
    /// # Errors
    /// Fails when the relay claims usage that the client did not authorize, or accepts too little
    /// credit.
    pub fn attach(
        &mut self,
        terms: VpnSessionTermsV1,
        now: Instant,
        now_ms: u64,
    ) -> Result<(), PaymentError> {
        terms.verify(&self.ticket)?;
        let window_bytes = terms.credit_bytes.min(self.caps.bytes);
        let window_ms = terms.credit_active_ms.min(self.caps.active_ms);
        if window_bytes < MIN_WINDOW_BYTES || window_ms < MIN_WINDOW_MS {
            return Err(PaymentError::WindowTooSmall {
                bytes: window_bytes,
                active_ms: window_ms,
            });
        }
        // A restarted client learns its own newest voucher from the relay. Otherwise the relay may
        // have missed the last one.
        if let Some(voucher) = terms.newest_voucher
            && self
                .newest
                .as_ref()
                .is_none_or(|own| own.body.sequence < voucher.body.sequence)
        {
            self.newest = Some(voucher);
        }
        self.circuit = Some(Circuit {
            window_bytes,
            window_ms,
            ingress_bytes: terms.used_ingress_bytes,
            egress_bytes: terms.used_egress_bytes,
            active_ms: terms.used_active_ms,
            paid_since: None,
            signed: None,
            clock: (now, now_ms),
        });
        Ok(())
    }

    /// Count a packet that is sent to the relay.
    pub fn count_ingress(&mut self, bytes: u64) {
        if let Some(circuit) = &mut self.circuit {
            circuit.ingress_bytes = circuit.ingress_bytes.saturating_add(bytes);
        }
    }

    /// Count a packet that the relay delivered, and return whether the credit is due for renewal.
    pub fn count_egress(&mut self, bytes: u64) -> bool {
        let Some(circuit) = &mut self.circuit else {
            return false;
        };
        circuit.egress_bytes = circuit.egress_bytes.saturating_add(bytes);
        circuit.is_low(0)
    }

    /// Whether a new voucher must precede the next packet of this size to the relay, or is due
    /// because one direction has used half of its credit.
    #[must_use]
    pub fn needs_voucher(&self, next_packet_bytes: u64) -> bool {
        self.circuit
            .as_ref()
            .is_some_and(|circuit| circuit.is_low(next_packet_bytes))
    }

    /// When the prepaid service time must be renewed. This leaves two thirds of it for a path that
    /// stalls.
    #[must_use]
    pub fn renewal_due(&self) -> Option<Instant> {
        let circuit = self.circuit.as_ref()?;
        let (_, signed_at) = circuit.signed.as_ref()?;
        Some(*signed_at + Duration::from_millis(circuit.window_ms / 3))
    }

    /// Control payload with a voucher for one window beyond the current usage.
    ///
    /// # Errors
    /// Fails before a circuit is attached, or when the voucher cannot be signed or priced.
    pub fn next_voucher(&mut self, now: Instant) -> Result<Vec<u8>, PaymentError> {
        let circuit = self.circuit.as_mut().ok_or(PaymentError::NotAttached)?;
        let paid_since = *circuit.paid_since.get_or_insert(now);
        let served_ms = millis(now.saturating_duration_since(paid_since));
        let previous = self.newest.as_ref().map(|voucher| &voucher.body);
        let ceiling = |used: u64, window: u64, signed: Option<u64>| {
            used.saturating_add(window).max(signed.unwrap_or(0))
        };
        let (anchor, anchor_ms) = circuit.clock;
        let clock_ms = anchor_ms.saturating_add(millis(now.saturating_duration_since(anchor)));
        let body = VpnUsageVoucherBodyV1 {
            session_id: self.ticket.session_id,
            quote_id: self.ticket.quote_id,
            relay_id: self.ticket.relay_id,
            sequence: previous.map_or(0, |body| body.sequence.saturating_add(1)),
            ingress_bytes: ceiling(
                circuit.ingress_bytes,
                circuit.window_bytes,
                previous.map(|body| body.ingress_bytes),
            ),
            egress_bytes: ceiling(
                circuit.egress_bytes,
                circuit.window_bytes,
                previous.map(|body| body.egress_bytes),
            ),
            active_ms: ceiling(
                circuit.active_ms.saturating_add(served_ms),
                circuit.window_ms,
                previous.map(|body| body.active_ms),
            ),
            issued_at_ms: clock_ms
                .max(previous.map_or(0, |body| body.issued_at_ms))
                .clamp(
                    self.ticket.valid_after_ms,
                    self.ticket.expires_at_ms.saturating_sub(1),
                ),
        };
        let fee_ceiling = self
            .ticket
            .tariff
            .fee_ceiling(&body)
            .map_err(|error| PaymentError::Voucher(error.to_string()))?;
        let voucher = VpnUsageVoucherV1::try_sign(body, self.key.private_key())
            .map_err(|error| PaymentError::Voucher(error.to_string()))?;
        circuit.signed = Some((voucher.body.clone(), now));
        self.newest = Some(voucher.clone());
        let envelope = VpnUsageVoucherEnvelopeV1 {
            voucher,
            fee_ceiling,
        };
        Ok([
            VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice(),
            &envelope.encode(),
        ]
        .concat())
    }
}

impl Circuit {
    fn is_low(&self, next_packet_bytes: u64) -> bool {
        let Some((signed, _)) = &self.signed else {
            return true;
        };
        let reserve = self.window_bytes / 2;
        signed.ingress_bytes.saturating_sub(self.ingress_bytes)
            < reserve.saturating_add(next_packet_bytes)
            || signed.egress_bytes.saturating_sub(self.egress_bytes) < reserve
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use norito::codec::Decode as _;

    use super::*;
    use crate::test_support::{METERING_SEED, key, payer, payer_with, ticket, ticket_frame, wire};

    const NOW_MS: u64 = 1_000_000;

    fn terms(
        used: (u64, u64, u64),
        newest_voucher: Option<VpnUsageVoucherV1>,
    ) -> VpnSessionTermsV1 {
        VpnSessionTermsV1 {
            credit_bytes: 1 << 20,
            credit_active_ms: 15_000,
            used_ingress_bytes: used.0,
            used_egress_bytes: used.1,
            used_active_ms: used.2,
            newest_voucher,
        }
    }

    /// Payer whose first circuit was attached at `start`.
    fn attached(start: Instant) -> Payer {
        let mut payer = payer(NOW_MS);
        payer
            .attach(terms((0, 0, 0), None), start, NOW_MS)
            .expect("attach");
        payer
    }

    fn sign(payer: &mut Payer, now: Instant) -> VpnUsageVoucherV1 {
        let payload = payer.next_voucher(now).expect("voucher");
        let mut encoded = payload
            .strip_prefix(VPN_USAGE_VOUCHER_CONTROL_MAGIC.as_slice())
            .expect("voucher prefix");
        let envelope = VpnUsageVoucherEnvelopeV1::decode(&mut encoded).expect("envelope");
        assert!(encoded.is_empty());
        envelope.voucher.verify().expect("signature");
        assert_eq!(
            payer
                .ticket()
                .tariff
                .fee_ceiling(&envelope.voucher.body)
                .ok(),
            Some(envelope.fee_ceiling)
        );
        envelope.voucher
    }

    fn ceilings(voucher: &VpnUsageVoucherV1) -> (u64, u64, u64) {
        let body = &voucher.body;
        (body.ingress_bytes, body.egress_bytes, body.active_ms)
    }

    #[test]
    fn a_voucher_prepays_one_window_beyond_the_usage() {
        let start = Instant::now();
        assert!(matches!(
            payer(NOW_MS).next_voucher(start),
            Err(PaymentError::NotAttached)
        ));
        let mut payer = attached(start);
        assert!(payer.needs_voucher(0), "nothing is prepaid yet");
        let first = sign(&mut payer, start);
        assert_eq!(ceilings(&first), (1 << 20, 1 << 20, 15_000));
        assert_eq!((first.body.sequence, first.body.issued_at_ms), (0, NOW_MS));

        payer.count_ingress(1_000);
        payer.count_egress(2_000);
        let second = sign(&mut payer, start + Duration::from_secs(5));
        assert_eq!(
            ceilings(&second),
            ((1 << 20) + 1_000, (1 << 20) + 2_000, 20_000)
        );
        assert_eq!(second.body.sequence, 1);
        assert_eq!(second.body.issued_at_ms, NOW_MS + 5_000);
    }

    #[test]
    fn credit_is_renewed_when_half_of_it_or_a_third_of_its_time_is_used() {
        let start = Instant::now();
        let mut payer = attached(start);
        assert_eq!(payer.renewal_due(), None);
        sign(&mut payer, start);
        assert_eq!(payer.renewal_due(), Some(start + Duration::from_secs(5)));
        let half = 1 << 19;
        assert!(!payer.needs_voucher(half));
        assert!(payer.needs_voucher(half + 1));
        payer.count_ingress(half);
        assert!(!payer.needs_voucher(0) && payer.needs_voucher(1));
        assert!(!payer.count_egress(half));
        assert!(payer.count_egress(1));
        sign(&mut payer, start);
        assert!(!payer.needs_voucher(1_280));
    }

    #[test]
    fn the_client_caps_the_credit_and_refuses_too_little_of_it() {
        let mut payer = payer_with(
            NOW_MS,
            CreditCaps {
                bytes: 10_000,
                active_ms: 2_000,
            },
        );
        let start = Instant::now();
        payer
            .attach(terms((0, 0, 0), None), start, NOW_MS)
            .expect("attach");
        assert_eq!(ceilings(&sign(&mut payer, start)), (10_000, 10_000, 2_000));
        for (bytes, active_ms) in [(MIN_WINDOW_BYTES - 1, 15_000), (1 << 20, 0)] {
            let poor = VpnSessionTermsV1 {
                credit_bytes: bytes,
                credit_active_ms: active_ms,
                ..terms((0, 0, 0), None)
            };
            assert!(matches!(
                payer.attach(poor, start, NOW_MS),
                Err(PaymentError::WindowTooSmall { .. })
            ));
        }
    }

    #[test]
    fn a_new_circuit_continues_from_the_count_of_the_relay() {
        let start = Instant::now();
        let mut payer = attached(start);
        let first = sign(&mut payer, start);
        payer.count_egress(600_000);
        let lost = sign(&mut payer, start + Duration::from_secs(5));

        // The relay never received the second voucher, and 100,000 bytes were lost on the way.
        let later = start + Duration::from_secs(60);
        payer
            .attach(
                terms((0, 700_000, 6_000), Some(first)),
                later,
                NOW_MS + 60_000,
            )
            .expect("attach again");
        assert!(payer.needs_voucher(0), "a circuit starts without credit");
        let next = sign(&mut payer, later);
        assert_eq!(next.body.sequence, lost.body.sequence + 1);
        assert_eq!(
            ceilings(&next),
            (1 << 20, 700_000 + (1 << 20), 6_000 + 15_000),
            "time without a circuit is not paid"
        );
    }

    #[test]
    fn a_restarted_client_continues_after_its_newest_voucher() {
        let start = Instant::now();
        let newest = sign(&mut attached(start), start);
        let mut after = payer(NOW_MS);
        after
            .attach(terms((1, 2, 3), Some(newest.clone())), start, NOW_MS + 1)
            .expect("attach");
        let next = sign(&mut after, start);
        assert_eq!(next.body.sequence, newest.body.sequence + 1);
        assert!(next.body.authorizes(
            newest.body.ingress_bytes,
            newest.body.egress_bytes,
            newest.body.active_ms
        ));
    }

    #[test]
    fn usage_that_the_client_never_authorized_is_refused() {
        let mut payer = payer(NOW_MS);
        let start = Instant::now();
        assert!(matches!(
            payer.attach(terms((1, 0, 0), None), start, NOW_MS),
            Err(PaymentError::Message(
                VpnSessionMessageError::UnauthorizedUsage
            ))
        ));
        assert!(matches!(
            payer.next_voucher(start),
            Err(PaymentError::NotAttached)
        ));
    }

    #[test]
    fn a_clock_step_moves_neither_attempts_nor_vouchers_backwards() {
        let mut payer = payer(NOW_MS);
        let hello = [7; 32];
        let attempt = |payer: &mut Payer, now_ms| {
            let frame = payer.open(&hello, now_ms).expect("open");
            let open = VpnSessionOpenV1::from_frame(&frame).expect("frame");
            open.verify(key(METERING_SEED).public_key(), &hello)
                .expect("signature");
            assert_eq!(open.issued_at_ms, now_ms);
            open.attempt
        };
        assert_eq!(attempt(&mut payer, NOW_MS + 10), NOW_MS + 10);
        assert_eq!(attempt(&mut payer, NOW_MS), NOW_MS + 11);
        assert_eq!(attempt(&mut payer, NOW_MS + 500), NOW_MS + 500);

        let start = Instant::now();
        let mut issued_at = |voucher, now_ms| {
            payer
                .attach(terms((0, 0, 0), voucher), start, now_ms)
                .expect("attach");
            sign(&mut payer, start)
        };
        let ahead = issued_at(None, NOW_MS + 9_000);
        let behind = issued_at(Some(ahead.clone()), NOW_MS);
        assert_eq!(behind.body.issued_at_ms, ahead.body.issued_at_ms);
        // A clock outside the ticket window never leaves it.
        let last = issued_at(None, u64::MAX).body.issued_at_ms;
        assert_eq!(last, ticket(NOW_MS).expires_at_ms - 1);
    }

    #[test]
    fn a_key_of_another_ticket_is_refused_and_debug_output_has_no_secrets() {
        let ticket = ticket(NOW_MS);
        let frame = ticket_frame(&ticket);
        assert!(matches!(
            Payer::new(&[1; 32], ticket, frame, CreditCaps::default()),
            Err(PaymentError::Key)
        ));
        assert_eq!(
            format!("{:?}", payer(NOW_MS)),
            "Payer { attempt: 0, attached: false, .. }"
        );
    }

    #[test]
    fn the_open_frame_matches_its_wire_vector() {
        let frame = wire("ticket");
        let ticket =
            VpnHelperTicketV1::parse_at_any_time(&frame, key(9).public_key()).expect("ticket");
        let caps = CreditCaps::default();
        let mut payer = Payer::new(&[7; 32], ticket, Zeroizing::new(frame), caps).expect("payer");
        payer.attempt = 2_039;
        let hello = wire("client_hello_hash").try_into().expect("hash");
        assert_eq!(
            *payer.open(&hello, 2_000).expect("open"),
            wire("session_open_frame")
        );
    }
}
