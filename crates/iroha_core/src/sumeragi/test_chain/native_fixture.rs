//! The model's synthetic-result proof builder for tests that already depend on Core.
//!
//! The node test graph uses the same builder as the data model's own tests,
//! without enabling adversarial block mutators or other model test APIs.

use crate::sumeragi::crypto::BlsCrypto;
use iroha_data_model::{
    self as model,
    sumeragi_finality::{FinalityValidator, global_committee},
};
use iroha_sumeragi::types::Committee;

#[path = "../../../../iroha_data_model/src/sumeragi_finality/test_fixtures/chain.rs"]
mod chain;
#[path = "../../../../iroha_data_model/src/sumeragi_finality/test_fixtures/empty_lane.rs"]
mod empty_lane;
pub use chain::NativeFinalityFixture;

// Use the node's checked committee admission. The builder verifies the full
// proof against the model's independently authenticated schedule after signing.
fn fixture_committee(validators: &[FinalityValidator]) -> (BlsCrypto, Committee) {
    assert!(iroha_model_base::topology::is_valid_committee_size(
        validators.len()
    ));
    let crypto = BlsCrypto::new();
    let ordered = crypto
        .admit_committee(
            validators
                .iter()
                .map(|member| (&member.public_key, member.proof_of_possession.as_slice())),
        )
        .expect("fixture committee proof of possession");
    // Committee construction sorts its input. Reject a reordered roster first.
    assert!(ordered.is_sorted(), "fixture committee is out of order");
    let committee = global_committee(ordered).expect("valid global fixture committee");
    (crypto, committee)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture as ModelFixture;

    #[test]
    fn shared_native_fixture_matches_model_proof_and_checkpoint() {
        let node = NativeFinalityFixture::new();
        let model = ModelFixture::new();
        assert_eq!(node.genesis_proof(), model.genesis_proof());
        assert_eq!(node.latest(), model.latest());
        assert_eq!(node.checkpoint(), model.checkpoint());
        model
            .verifier()
            .verify_retained_decision(node.latest())
            .unwrap();
    }

    #[test]
    fn shared_native_fixture_verifies_pq_committee_and_proof() {
        let label = "shared-pq-committee";
        let mut node = NativeFinalityFixture::start_pq(label);
        let model = ModelFixture::start_pq(label);
        assert_eq!(node.latest().committee, model.latest().committee);
        let mut verifier = node.verifier();
        let block = node.block_with_submitted_work(node.next_header());
        let proof = node.certify(block);
        assert_eq!(verifier.verify(&proof).unwrap().height(), 2);
    }

    #[test]
    fn shared_native_fixture_rejects_invalid_rosters() {
        let original = ModelFixture::start("fixture-roster")
            .latest()
            .committee
            .clone();
        let refuse = |roster: &[FinalityValidator]| {
            assert!(std::panic::catch_unwind(|| fixture_committee(roster)).is_err());
        };
        refuse(&original[..3]);
        let mut reordered = original.clone();
        reordered.swap(0, 1);
        refuse(&reordered);
        let mut duplicate = original.clone();
        duplicate[1] = duplicate[0].clone();
        refuse(&duplicate);
        let mut mixed = original.clone();
        mixed[0] = ModelFixture::start_pq("fixture-roster").latest().committee[0].clone();
        refuse(&mixed);
        let mut tampered = original;
        tampered[0].proof_of_possession[0] ^= 1;
        refuse(&tampered);
    }
}
