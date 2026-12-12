//! Participant acknowledgments for a host-published stream.
//!
//! Both peers refresh their committed snapshot after each accepted usage report.
//! The viewer signs the duration it independently observed. The host verifies
//! the same duration and its own cumulative budget before reporting usage.
//! This is off-ledger evidence of agreement. It does not certify media quality,
//! authorize asset transfers, or turn an arbitrary on-chain report into a receipt.

use iroha_data_model::kaigi::{KAIGI_MAX_USAGE_COMMITMENTS_V1, kaigi_cumulative_gas_v1};

use super::*;

pub(super) struct Meter {
    rate: u64,
    duration: u64,
    billed: u64,
    segment: u32,
    capacity: bool,
}

impl From<&KaigiRecord> for Meter {
    fn from(call: &KaigiRecord) -> Self {
        Self {
            rate: call.gas_rate_per_minute,
            duration: call.total_duration_ms,
            billed: call.total_billed_gas,
            segment: call.segments_recorded,
            capacity: call.privacy_mode == KaigiPrivacyMode::Transparent
                || (call.usage_commitments.len() < KAIGI_MAX_USAGE_COMMITMENTS_V1
                    && usize::try_from(call.segments_recorded).ok()
                        == Some(call.usage_commitments.len())),
        }
    }
}

#[derive(Default)]
pub(super) struct Progress {
    sequence: u64,
    next_segment: u32,
}

/// Reporting amounts agreed by the publisher and the viewer for a single segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AcknowledgedUsage {
    /// Zero-based position before appending the segment.
    pub segment: u32,
    /// Independently agreed duration of this segment in milliseconds.
    pub duration_ms: u64,
    /// Incremental charge in reporting units for this segment.
    pub billed_gas: u64,
    /// Charge for the whole call through this segment, including previous reports.
    pub total_billed_gas: u64,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha::kaigi::UsageReceiptV1")]
struct Receipt {
    sequence: u64,
    signature: Signature,
}

impl KaigiMediaSession {
    fn receipt_context(
        &self,
        view: KaigiMediaView<'_>,
        viewer: &PublicKey,
        duration_ms: u64,
        budget: u64,
        sequence: u64,
    ) -> Result<(Digest, AcknowledgedUsage, Progress)> {
        let roster = view.roster;
        let observer = identity(&AccountId::new(viewer.clone()))?;
        let pair = commit(
            b"ordered-peers",
            &[&roster.digest, &roster.host_signer, &observer],
        )?;
        if pair != self.pair || observer == roster.host_signer {
            return Err(KaigiMediaError::Membership);
        }
        let m = &roster.meter;
        if sequence <= self.receipts.sequence || m.segment < self.receipts.next_segment {
            return Err(KaigiMediaError::Replay);
        }
        let next = Progress {
            sequence,
            next_segment: m.segment.checked_add(1).ok_or(KaigiMediaError::Usage)?,
        };
        let duration = m
            .duration
            .checked_add(duration_ms)
            .ok_or(KaigiMediaError::Usage)?;
        if !m.capacity
            || duration_ms == 0
            || duration > view.ledger_ms - roster.created_at_ms
            || kaigi_cumulative_gas_v1(m.rate, m.duration) != Some(m.billed)
        {
            return Err(KaigiMediaError::Usage);
        }
        let total = kaigi_cumulative_gas_v1(m.rate, duration).ok_or(KaigiMediaError::Usage)?;
        if total > budget {
            return Err(KaigiMediaError::Budget);
        }
        let usage = AcknowledgedUsage {
            segment: m.segment,
            duration_ms,
            billed_gas: total.checked_sub(m.billed).ok_or(KaigiMediaError::Usage)?,
            total_billed_gas: total,
        };
        let digest = commit(
            b"viewer-usage",
            &[
                &self.epoch.channel,
                &pair,
                &sequence.to_le_bytes(),
                &m.rate.to_le_bytes(),
                &m.segment.to_le_bytes(),
                &m.duration.to_le_bytes(),
                &m.billed.to_le_bytes(),
                &duration_ms.to_le_bytes(),
                &total.to_le_bytes(),
            ],
        )?;
        Ok((digest, usage, next))
    }

    /// Sign one independently measured interval through the latest authenticated
    /// frame. Retain the returned wire bytes for retransmission on packet loss.
    ///
    /// # Errors
    /// Fails for non-viewers, inactive sessions, missing new frames, repeated
    /// segments, impossible elapsed time, overflow or a cumulative charge above
    /// the caller's local limit.
    pub fn acknowledge_usage(
        &mut self,
        view: KaigiMediaView<'_>,
        viewer: &KeyPair,
        duration_ms: u64,
        cumulative_limit: u64,
    ) -> Result<Vec<u8>> {
        self.epoch.authorize(view)?;
        if self.publisher {
            return Err(KaigiMediaError::Membership);
        }
        let sequence = self.epoch.received;
        let (digest, _, next) = self.receipt_context(
            view,
            viewer.public_key(),
            duration_ms,
            cumulative_limit,
            sequence,
        )?;
        let signature = Signature::try_new(viewer.private_key(), &digest)
            .map_err(|_| KaigiMediaError::Authentication)?;
        let wire = encode(&Receipt {
            sequence,
            signature,
        })?;
        self.receipts = next;
        Ok(wire)
    }

    /// Check the intended viewer's receipt against the host's own measurement,
    /// the last committed usage totals and the host's cumulative spending limit.
    /// On success, use the returned amounts in the host's usage instruction.
    ///
    /// # Errors
    /// Fails on a forged or stale acknowledgment, mismatched channel, observer,
    /// interval or meter, an unsent sequence, expired membership or overspending.
    pub fn verify_usage_receipt(
        &mut self,
        view: KaigiMediaView<'_>,
        viewer: &PublicKey,
        duration_ms: u64,
        cumulative_limit: u64,
        wire: &[u8],
    ) -> Result<AcknowledgedUsage> {
        self.epoch.authorize(view)?;
        if !self.publisher {
            return Err(KaigiMediaError::Membership);
        }
        if wire.len() > MAX_WIRE_BYTES {
            return Err(KaigiMediaError::Frame);
        }
        let receipt: Receipt =
            norito::decode_canonical_with_limits(wire, norito::canonical_decode_limits(wire.len()))
                .map_err(|_| KaigiMediaError::Frame)?;
        if receipt.sequence > self.epoch.sent {
            return Err(KaigiMediaError::Replay);
        }
        let (digest, usage, next) = self.receipt_context(
            view,
            viewer,
            duration_ms,
            cumulative_limit,
            receipt.sequence,
        )?;
        receipt
            .signature
            .verify(viewer, &digest)
            .map_err(|_| KaigiMediaError::Authentication)?;
        self.receipts = next;
        Ok(usage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kaigi::tests::{connect, key, room, roster};

    #[test]
    fn authenticated_delivery_requires_agreement_fresh_frames_and_a_new_ledger_segment() {
        let (host, member) = (key(1), key(2));
        let mut call = room(&host, &member);
        call.gas_rate_per_minute = 3;
        let state = roster(&call, 1);
        let view = state.at(30_010);
        let (mut tx, mut rx) = connect(view, &host, &member);
        let pk = member.public_key();
        assert!(rx.acknowledge_usage(view, &member, 1, 1).is_err());
        rx.open(view, &tx.seal(view, b"first").unwrap()).unwrap();
        assert!(rx.acknowledge_usage(view, &host, 1, 1).is_err());
        assert_eq!(
            rx.acknowledge_usage(view, &member, 30_001, 2),
            Err(KaigiMediaError::Usage)
        );
        assert_eq!(
            rx.acknowledge_usage(view, &member, 1, 0),
            Err(KaigiMediaError::Budget)
        );
        let receipt = rx.acknowledge_usage(view, &member, 1, 1).unwrap();
        assert!(tx.verify_usage_receipt(view, pk, 2, 1, &receipt).is_err());
        assert_eq!(
            tx.verify_usage_receipt(view, pk, 1, 0, &receipt),
            Err(KaigiMediaError::Budget)
        );
        assert!(
            tx.verify_usage_receipt(view, key(3).public_key(), 1, 1, &receipt)
                .is_err()
        );
        let first = tx.verify_usage_receipt(view, pk, 1, 1, &receipt).unwrap();
        assert_eq!(
            (first.segment, first.duration_ms, first.billed_gas),
            (0, 1, 1)
        );
        assert!(tx.verify_usage_receipt(view, pk, 1, 1, &receipt).is_err());
        rx.open(view, &tx.seal(view, b"second").unwrap()).unwrap();
        assert!(rx.acknowledge_usage(view, &member, 1, 1).is_err());
        call.total_duration_ms = 1;
        call.total_billed_gas = 1;
        call.segments_recorded = 1;
        let updated = roster(&call, 1);
        let next = updated.at(30_011);
        let receipt = rx.acknowledge_usage(next, &member, 19_999, 1).unwrap();
        let second = tx
            .verify_usage_receipt(next, pk, 19_999, 1, &receipt)
            .unwrap();
        assert_eq!(
            (second.segment, second.billed_gas, second.total_billed_gas),
            (1, 0, 1)
        );
    }

    #[test]
    fn private_usage_requires_a_remaining_commitment_slot() {
        let mut call = room(&key(1), &key(2));
        call.segments_recorded = u32::try_from(KAIGI_MAX_USAGE_COMMITMENTS_V1).unwrap();
        assert!(Meter::from(&call).capacity);
        call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
        assert!(!Meter::from(&call).capacity);
        call.usage_commitments
            .resize(KAIGI_MAX_USAGE_COMMITMENTS_V1, Default::default());
        assert!(!Meter::from(&call).capacity);
        call.segments_recorded -= 1;
        call.usage_commitments.pop();
        assert!(Meter::from(&call).capacity);
    }

    #[test]
    fn receipts_never_cross_channels_or_survive_viewer_expiry() {
        let (host, member) = (key(4), key(5));
        let call = room(&host, &member);
        let state = roster(&call, 1);
        let view = state.at(100);
        let (mut tx, mut rx) = connect(view, &host, &member);
        let (mut other, _) = connect(view, &host, &member);
        other.seal(view, b"other").unwrap();
        rx.open(view, &tx.seal(view, b"ok").unwrap()).unwrap();
        let receipt = rx.acknowledge_usage(view, &member, 1, 0).unwrap();
        let pk = member.public_key();
        assert!(
            other
                .verify_usage_receipt(view, pk, 1, 0, &receipt)
                .is_err()
        );
        assert!(
            tx.verify_usage_receipt(view, pk, 1, 0, &receipt[1..])
                .is_err()
        );
        assert_eq!(
            tx.verify_usage_receipt(state.at(call.expires_at_ms()), pk, 1, 0, &receipt),
            Err(KaigiMediaError::Inactive)
        );
        assert!(tx.verify_usage_receipt(view, pk, 1, 0, &receipt).is_err());
        assert_eq!(
            other.verify_usage_receipt(state.at(call.expires_at_ms()), pk, 1, 0, &[]),
            Err(KaigiMediaError::Inactive)
        );
        assert_eq!(other.seal(view, b"stale"), Err(KaigiMediaError::Rekey));
    }
}
