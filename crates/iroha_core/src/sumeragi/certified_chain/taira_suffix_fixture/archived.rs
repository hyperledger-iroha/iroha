//! An archived block A that a test committee signed again. For the tests of the Taira cut only.
//!
//! The core starts at A only with a committee that also certified A, because A and A+1 lie in one
//! epoch. No test has a key of the real committee. So a test that lets seats vote A+1 needs an
//! archive whose A already names its own keys. The ledger block, its transactions, its execution
//! and its parent stay those of the public original. The consensus header, the certified schedule,
//! the active SCCP committee root, the availability signature and the commit certificate are new.
//! The archive verifier checks all of them. It cannot know that A-1 certified this committee,
//! so the caller registers that fact with [`TairaHistoryV1::use_test_committee_before_archived`].

use super::*;
use crate::sumeragi::certified_chain::archived_decision::fixture::reframe;
use iroha_data_model::sumeragi_finality::{
    FinalityValidator, SumeragiFinalityProof, context_committee_root, taira_history::TairaHistoryV1,
};

/// The resultless proposal that the validators of an archived block signed.
///
/// The certificate and the result are absent in it. It is right only for a block without a lane
/// merge. The caller compares it with the certified payload hash.
fn proposal(proof: &SumeragiFinalityProof) -> Vec<u8> {
    reframe(&proof.block_wire, 2, || {
        let absent = norito::codec::encode_adaptive(&None::<CommitCertificate>);
        vec![absent.clone(), absent]
    })
}

// Only the test seats certify A. Preserve SCCP activity, messages and history, and
// refuse a change of generation: A lies inside the single fixture epoch.
fn rebind_committee(
    header: SccpFinalityHeaderV1,
    epoch: &ValidatorEpochContextV1,
) -> SccpFinalityHeaderV1 {
    assert!(header.is_active(), "A has an active SCCP generation");
    assert!(!header.is_rotation(), "the fixture does not rotate at A");
    let mut fields = header.fields();
    fields.committee_root = context_committee_root(epoch).unwrap();
    assert_ne!(fields.committee_root, header.committee_root());
    SccpFinalityHeaderV1::from_fields(&fields).unwrap()
}

impl SuffixAuthor {
    /// Sign the archived decision `anchor` again, whose staged file is `proof`.
    ///
    /// Returns the new staged file, and the schedule that the block before it must have certified.
    pub(crate) fn resign_archived(
        proof: &SumeragiFinalityProof,
        anchor: &TairaSourceAnchorV1,
        keys: Vec<KeyPair>,
        last_height: u64,
    ) -> (SumeragiFinalityProof, ScheduleOutcome) {
        let author = Self::after(anchor, keys, last_height);
        let crypto = author.crypto();
        let height = anchor.height();
        let original = anchor.core_header();
        let payload = proposal(proof);
        assert_eq!(
            original.payload_hash,
            payload_hash(&crypto, &payload),
            "the rebuilt proposal is the one that the original certificate binds"
        );
        let header = BlockHeader {
            epoch: schedule::core_epoch(&author.epoch).unwrap().id,
            origin_view: 0,
            availability_digest: Hash32::ZERO,
            proposer: 0,
            skipped_leaders: Vec::new(),
            ..original.clone()
        };
        let (header, availability) = author.seal(&crypto, header, &payload);
        let scope = SumeragiRootScope::Global.into();
        let certified =
            CertifiedResultV1::decode(anchor.archive_certificate().result_preimage(), scope)
                .unwrap();
        certified
            .check_block(
                height,
                u64::try_from(anchor.header().creation_time().as_millis()).unwrap(),
            )
            .unwrap();
        let (original_header, mut commitment) = certified.into_parts();
        assert_eq!(&commitment, anchor.commitment());
        assert_eq!(original_header.is_active(), anchor.active_result());
        assert!(
            commitment.beacon.is_none(),
            "a pulse would name the original committee"
        );
        commitment.schedule = author.outcome(height, None);
        let preimage = CertifiedResultV1::new(
            rebind_committee(original_header, &commitment.schedule.current),
            commitment,
            scope,
        )
        .unwrap()
        .preimage()
        .unwrap();
        let result = result_of_preimage(&preimage).unwrap();
        let qc = author.quorum(&crypto, &header, header.hash(&crypto), result);
        let certificate = CommitCertificate::from_untrusted_parts(
            norito::encode_canonical(&header).unwrap(),
            norito::encode_canonical(&qc).unwrap(),
            preimage,
            availability,
        );
        let resigned = SumeragiFinalityProof {
            block_header: proof.block_header,
            block_wire: reframe(&proof.block_wire, 3, || {
                vec![norito::codec::encode_adaptive(&Some(certificate))]
            }),
            committee: author
                .epoch
                .committee
                .iter()
                .map(|member| FinalityValidator {
                    public_key: member.validator.public_key().clone(),
                    proof_of_possession: member.proof_of_possession.clone(),
                })
                .collect(),
        };
        (resigned, author.outcome(height - 1, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kura::taira_fixture::ArchiveFixture;
    use iroha_crypto::Algorithm;

    #[test]
    fn resigning_preserves_active_sccp_messages_and_history_under_the_new_committee() {
        use iroha_data_model::sumeragi_finality::{
            SccpFinalityHeaderFieldsV1, certified_result::FLAG_ACTIVE,
        };

        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"synthetic committee test"),
        ));
        let mut keys = crate::sumeragi::test_chain::fixture_keys();
        keys.sort_by_key(|key| core_key(key.public_key()).unwrap());
        let epoch = fixture_epoch(network, &keys, 1_000);
        let mut fields = SccpFinalityHeaderFieldsV1 {
            network_id: *network.as_bytes(),
            height: 3,
            timestamp_ms: 3_000,
            flags: FLAG_ACTIVE,
            message_count: 1,
            sccp_root: [2; 32],
            history_size: 2,
            history_root: [3; 32],
            generation: 1,
            committee_root: [4; 32],
            ..SccpFinalityHeaderFieldsV1::default()
        };
        let original = SccpFinalityHeaderV1::from_fields(&fields).unwrap();
        let changed = rebind_committee(original, &epoch);
        fields.committee_root = context_committee_root(&epoch).unwrap();
        assert_eq!(changed.fields(), fields);
    }

    #[test]
    #[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
    fn a_registered_committee_lets_every_walk_take_exactly_the_block_that_it_signed() {
        let archive = ArchiveFixture::new();
        let anchor = archive.anchor();
        let original = archive.proof(anchor.height());
        // Keys of this test alone, so no other test of this process registers this A.
        let keys = || {
            (0x95..=0x98)
                .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
                .collect::<Vec<_>>()
        };
        let (resigned, before) = SuffixAuthor::resign_archived(original, anchor, keys(), 1_000);

        let mut stand = archive.origin().clone().into_history();
        for height in 2..anchor.height() {
            stand.advance(archive.proof(height)).unwrap();
        }
        let refused = |proof: &SumeragiFinalityProof| {
            let mut walk = stand.clone();
            assert!(walk.advance(proof).is_err());
            assert_eq!(walk.tip(), stand.tip());
        };
        // The real A-1 does not authorize the test committee.
        refused(&resigned);

        // With its own committee, the real A is refused.
        let mut replaced = stand.clone().with_test_committee_for_tests(before.clone());
        assert!(replaced.advance(original).is_err());
        replaced.advance(&resigned).unwrap();
        let (_, _, result) = replaced.tip();
        TairaHistoryV1::use_test_committee_before_archived(result, before);

        // Now an ordinary walk takes this A, and still the real one.
        stand.clone().advance(original).unwrap();
        let changed = stand.clone().advance_with_source_anchor(&resigned).unwrap();
        // It takes neither another order of the seats nor another A of the same keys.
        let mut swapped = resigned.clone();
        swapped.committee.swap(0, 1);
        refused(&swapped);
        let (other, _) = SuffixAuthor::resign_archived(original, anchor, keys(), 999);
        refused(&other);
        // The ledger block and its execution are the original ones.
        assert_eq!(changed.header(), anchor.header());
        assert_eq!(changed.block_hash(), anchor.block_hash());
        assert_eq!(changed.active_result(), anchor.active_result());
        assert_eq!(
            changed.commitment().execution,
            anchor.commitment().execution
        );
        assert_eq!(
            changed.commitment().native_lanes,
            anchor.commitment().native_lanes
        );
        assert_eq!(
            changed.core_header().parent_hash,
            anchor.core_header().parent_hash
        );
        // The consensus identity and the certified result are not.
        assert_ne!(changed.core_hash(), anchor.core_hash());
        assert_ne!(changed.result(), anchor.result());
        assert_ne!(changed.committee(), anchor.committee());
        let ScheduledSlot::Ready(next) = &changed.commitment().schedule.next else {
            panic!("A authorizes A+1");
        };
        assert_eq!(next.epoch.committee, changed.committee());
    }
}
