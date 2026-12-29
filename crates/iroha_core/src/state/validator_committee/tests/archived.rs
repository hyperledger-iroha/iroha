//! The certified history of a World ends at A, the last archived block, and a test signed A again.
//! The check takes this A only with the entry of that test, and it takes no other block for it.

use super::*;
use crate::{
    execution_attempt::expect_completed_rejection, kura::taira_fixture::ArchiveFixture,
    sumeragi::certified_chain::taira_suffix_fixture::SuffixAuthor,
};
use iroha_data_model::sumeragi_finality::taira_history::{TairaHistoryV1, TairaSourceAnchorV1};

const CHANGED: &str = "certified result changes its signing incumbent";

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_archived_block_that_a_test_signed_again_passes_only_with_its_own_entry() {
    let archive = ArchiveFixture::new();
    let real = archive.anchor();
    let last = real.height();
    let mut walk = archive.origin().clone().into_history();
    let earlier = (2..last)
        .map(|height| {
            walk.advance_with_source_anchor(archive.proof(height))
                .unwrap()
        })
        .collect::<Vec<_>>();

    // The schedule after the certified blocks before A and `archived` itself.
    let world = World::new();
    let view = world.view();
    let observe = |archived: &TairaSourceAnchorV1| {
        let origin = archive.origin();
        let mut cut = CommittedProgress::start(&view, real.network_id(), last)
            .unwrap()
            .after_taira(Some(last));
        cut.observe_commitment(&origin.header(), origin.commitment())
            .unwrap();
        for block in &earlier {
            cut.observe_commitment(&block.header(), block.commitment())
                .unwrap();
        }
        cut.observe_commitment(&archived.header(), archived.commitment())
            .map_err(expect_completed_rejection)?;
        Ok::<_, String>(cut.graph.unwrap())
    };
    let refused = |archived: &TairaSourceAnchorV1| {
        let reason = observe(archived).unwrap_err();
        assert!(reason.contains(CHANGED), "{reason}");
    };
    let takes = |archived: &TairaSourceAnchorV1| {
        let schedule = observe(archived).unwrap();
        let next = schedule.ready(last + 1).unwrap();
        assert_eq!(next.epoch.committee, archived.committee());
    };

    // Keys of this test alone, so no other test of this process names this A.
    let keys = || {
        (0x99..=0x9C)
            .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal))
            .collect::<Vec<_>>()
    };
    let [(resigned, before), (other, other_before)] = [1_000, 999].map(|last_height| {
        SuffixAuthor::resign_archived(archive.proof(last), real, keys(), last_height)
    });
    // This walk reads what a file certified and needs no entry.
    let changed = walk
        .clone()
        .with_test_committee_for_tests(before.clone())
        .advance_with_source_anchor(&resigned)
        .unwrap();
    let other = walk
        .clone()
        .with_test_committee_for_tests(other_before)
        .advance_with_source_anchor(&other)
        .unwrap();

    // With an empty table the check knows the committee from genesis on.
    refused(&changed);
    // The name alone is not enough. A walk must have verified the block with it.
    TairaHistoryV1::use_test_committee_before_archived(changed.result(), before);
    refused(&changed);
    walk.clone().advance(&resigned).unwrap();
    takes(&changed);
    // Another block of the same keys is refused as before, and the real A passes as before.
    refused(&other);
    takes(real);
}
