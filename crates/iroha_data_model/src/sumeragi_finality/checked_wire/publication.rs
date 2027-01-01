//! Reuse the exact, checked proposal field within one synchronous durable publication.

use super::*;

/// The outcome of comparing a signed proposal with one immutable execution.
/// This grants no finality, signature or storage authority. Both the graph and
/// the comparison bytes must stay borrowed until the canonical writer returns.
pub struct ComparedProposal<'a> {
    reusable: Option<Payload<'a>>,
}

struct Payload<'a> {
    block: &'a SignedBlock,
    bare: &'a [u8],
    registry: parent::Registry,
    archive_limit: u64,
}

impl<'a> ComparedProposal<'a> {
    /// Capture the codec scope immediately before validating the executed block.
    /// Call the returned check after the proposal comparison, on the same thread.
    /// It bridges those operations only. The consumer must separately check
    /// [`Self::covers_stored_wire`] on the exact block at the point of reuse.
    pub fn validation_scope() -> impl Fn() -> bool {
        let scope = (core::unmetered_encode_root() && core::effective_decode_flags().is_none())
            .then(|| (parent::Registry::capture(), core::max_archive_len()));
        move || {
            scope.as_ref().is_some_and(|(registry, limit)| {
                core::unmetered_encode_root()
                    && core::effective_decode_flags().is_none()
                    && core::max_archive_len() == *limit
                    && registry.current()
            })
        }
    }

    /// Compare the whole original proposal, including signatures and framing.
    /// Mismatches return `None`. A match always succeeds even if the codec must
    /// visit every field again at storage time.
    ///
    /// # Errors
    /// Preserves the projection, archive and codec errors of
    /// [`SignedBlock::matches_original_proposal_wire`].
    pub fn compare(block: &'a SignedBlock, wire: &'a [u8]) -> Result<Option<Self>, Error> {
        let scope = (core::unmetered_encode_root() && core::effective_decode_flags().is_none())
            .then(|| (parent::Registry::capture(), core::max_archive_len()));
        if !block.matches_publication_proposal_wire(wire)? {
            return Ok(None);
        }
        let reusable = scope.and_then(|(registry, archive_limit)| {
            if block.lane_merge().is_some()
                || block.commit_certificate().is_none()
                || !parent::closed_transfer_body(block)
            {
                return None;
            }
            // The successful comparison checked the complete frame, V1 flags,
            // checksum and both option tags. With no lane suffix, the second
            // field is exactly the executed BlockPayload. Never copy the old
            // field length, header, result or certificate into the stored frame.
            let frame = wire.get(1..)?;
            let mut at = core::Header::SIZE;
            let flags = core::default_encode_flags();
            crate::isi::read_aos_field(frame, &mut at, flags).ok()?;
            let bare = crate::isi::read_aos_field(frame, &mut at, flags).ok()?;
            Some(Payload {
                block,
                bare,
                registry,
                archive_limit,
            })
        });
        Ok(Some(Self { reusable }))
    }

    /// Whether a canonical stored wire encoded for this exact comparison may
    /// be moved from quota measurement to the writer. Check both before
    /// encoding and at handoff, under the same immutable borrow. This conveys
    /// no authority over arbitrary bytes, certificates or durable storage.
    #[must_use]
    pub fn covers_stored_wire(&self, block: &SignedBlock) -> bool {
        self.payload_for(block).is_some()
    }

    pub(crate) fn payload_for(&self, block: &SignedBlock) -> Option<&[u8]> {
        let p = self.reusable.as_ref()?;
        (std::ptr::eq(p.block, block)
            && core::unmetered_encode_root()
            && core::effective_decode_flags().is_none()
            && core::max_archive_len() == p.archive_limit
            && p.registry.current())
        .then_some(p.bare)
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests {
    use super::*;
    use crate::isi::{registry, set_instruction_registry};

    #[test]
    fn publication_validation_scope_rechecks_both_ends_of_the_comparison() {
        set_instruction_registry(registry::default());
        assert!(ComparedProposal::validation_scope()());
        let old = ComparedProposal::validation_scope();
        assert!(old());
        set_instruction_registry(registry::default());
        assert!(!old());
        let outside = ComparedProposal::validation_scope();
        let inside = {
            let _flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
            assert!(!outside());
            ComparedProposal::validation_scope()
        };
        assert!(!inside());
        let context = core::DecodeBudgetContext::new(norito::canonical_decode_limits(4096));
        let limited = context.with(ComparedProposal::validation_scope);
        assert!(!limited());
    }

    #[test]
    fn publication_checks_the_whole_proposal_and_reframes_every_stored_field() {
        set_instruction_registry(registry::default());
        let block = parent::tests::parent();
        let original = block.canonical_resultless_proposal().unwrap();
        let wire = original.encode_wire().unwrap();
        let expected = block.encode_wire().unwrap();
        let compared = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
        assert!(compared.payload_for(&block).is_some());
        assert!(compared.covers_stored_wire(&block));
        let stored = block.canonical_wire_with_proposal(Some(&compared)).unwrap();
        assert_eq!(stored.as_framed(), expected);
        let decoded = decode_framed_signed_block(stored.as_framed()).unwrap();
        assert_eq!(decoded, block);
        assert_eq!(decoded.encode_wire().unwrap(), expected);
        assert!(compared.payload_for(&decoded).is_none());
        assert!(!compared.covers_stored_wire(&decoded));
        assert!(compared.payload_for(&original).is_none());
        assert_eq!(
            original
                .canonical_wire_with_proposal(Some(&compared))
                .unwrap()
                .as_framed(),
            wire
        );
        let plain = ComparedProposal::compare(&original, &wire)
            .unwrap()
            .unwrap();
        assert!(plain.payload_for(&original).is_none());
        for at in [0, 1, 1 + core::Header::SIZE, wire.len() / 2, wire.len() - 1] {
            let mut bad = wire.clone();
            bad[at] ^= 1;
            assert!(ComparedProposal::compare(&block, &bad).unwrap().is_none());
        }
        assert!(
            ComparedProposal::compare(&block, &expected)
                .unwrap()
                .is_none()
        );
        assert!(
            ComparedProposal::compare(&block, &wire[..wire.len() - 1])
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn publication_bulk_payload_keeps_canonical_bytes_and_bounded_growth() {
        set_instruction_registry(registry::default());
        let block = parent::tests::transfer_parent(512);
        let wire = block
            .canonical_resultless_proposal()
            .unwrap()
            .encode_wire()
            .unwrap();
        let compared = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
        let payload = compared.payload_for(&block).unwrap();
        let expected = block.encode_wire().unwrap();
        let frame = block
            .canonical_wire_with_proposal(Some(&compared))
            .unwrap()
            .into_vec();
        assert_eq!(frame, expected);
        // This fixture model has a bulk payload and a complete output per
        // transaction. The hint must never become a stored length.
        assert!(payload.len() > 64 * 1024);
        assert!(frame.len() > payload.len());
        assert!(frame.capacity() <= frame.len().next_power_of_two());
        assert_eq!(decode_framed_signed_block(&frame).unwrap(), block);
    }

    #[test]
    fn publication_rechecks_live_codec_scope_and_registry() {
        set_instruction_registry(registry::default());
        let block = parent::tests::parent();
        let wire = block
            .canonical_resultless_proposal()
            .unwrap()
            .encode_wire()
            .unwrap();
        let compared = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
        assert!(compared.payload_for(&block).is_some());
        {
            let _flags = core::DecodeFlagsGuard::enter(core::default_encode_flags());
            assert!(compared.payload_for(&block).is_none());
            assert!(!compared.covers_stored_wire(&block));
            let nested = ComparedProposal::compare(&block, &wire).unwrap().unwrap();
            drop(_flags);
            assert!(nested.payload_for(&block).is_none());
        }
        let context = core::DecodeBudgetContext::new(norito::canonical_decode_limits(wire.len()));
        context.with(|| assert!(compared.payload_for(&block).is_none()));
        let limits = core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: 0,
            max_operations: usize::MAX,
            max_depth: usize::MAX,
        };
        let attempt = core::with_bounded_encode_work(limits, || {
            assert!(compared.payload_for(&block).is_none());
            assert!(!compared.covers_stored_wire(&block));
            block.canonical_wire_with_proposal(Some(&compared))
        });
        assert!(matches!(
            attempt,
            Err(core::BoundedEncodeWorkError::Refused(
                core::EncodeWorkRefusal::ByteVisits
            ))
        ));
        set_instruction_registry(registry::default());
        assert!(compared.payload_for(&block).is_none());
        assert!(!compared.covers_stored_wire(&block));
        assert_eq!(
            block
                .canonical_wire_with_proposal(Some(&compared))
                .unwrap()
                .as_framed(),
            block.encode_wire().unwrap()
        );
    }
}
