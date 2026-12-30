//! Retained current attestations: bounded request reads, unchanged signed bodies, the
//! stated historical-corruption interval, and admissions that hold from proof through
//! signing to release.

use super::*;
use crate::{
    state::World,
    sumeragi::{
        certified_chain::relation_counts,
        finality::{AttestationBuildError, build_attestation, build_attestation_with_release},
        node::NodeIdentity,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    sumeragi::SumeragiStatus,
    sumeragi_finality::{CertifiedResultScope, SumeragiFinalityAttestation},
};
use norito::codec::Encode as _;

fn installed_signer() -> KeyPair {
    KeyPair::from_seed(vec![0xC1; 32], Algorithm::BlsNormal)
}

fn status_at(chain: &CertifiedTestChain, height: u64) -> SumeragiStatus {
    SumeragiStatus {
        instance: chain.instance().0,
        ..status_of(height)
    }
}

/// Coherent running status at `height`. The caller supplies the consensus instance.
fn status_of(height: u64) -> SumeragiStatus {
    SumeragiStatus {
        protocol_version: iroha_data_model::sumeragi::PROTOCOL_VERSION,
        config_fingerprint: Hash::new(b"exact attestation proof reader configuration"),
        beacon_horizon: None,
        instance: [0; 32],
        height: height + 1,
        view: 0,
        stage: 0,
        leader: None,
        proxy_tail: None,
        high_qc_view: None,
        level: 0,
        start_level: 0,
        t_retx_ms: 100,
        committed_height: height,
        applied_height: height,
        awaiting: false,
        signer: Some(installed_signer().public_key().clone()),
        unanchored: false,
        abstaining: false,
        halted: None,
        footprint: iroha_data_model::sumeragi::SumeragiFootprint::default(),
    }
}

fn identity() -> NodeIdentity {
    NodeIdentity {
        node_id: iroha_model_base::peer::PeerId::new(installed_signer().public_key().clone()),
        config_fingerprint: Hash::new(b"exact attestation proof reader configuration"),
    }
}

fn attest(
    view: &impl StateReadOnly,
    status: SumeragiStatus,
    height: u64,
    challenge: [u8; 32],
) -> Result<SumeragiFinalityAttestation, AttestationBuildError> {
    build_attestation(
        view,
        status,
        &identity(),
        Hash::new(b"exact attestation proof reader build"),
        height,
        challenge,
        &installed_signer(),
    )
}

fn attest_tip(
    chain: &CertifiedTestChain,
    challenge: [u8; 32],
) -> Result<SumeragiFinalityAttestation, AttestationBuildError> {
    let view = chain.state().view();
    attest(
        &view,
        status_at(chain, chain.height()),
        chain.height(),
        challenge,
    )
}

// A route's statement: signed now, released later.
fn attest_tip_released(
    chain: &CertifiedTestChain,
    challenge: [u8; 32],
) -> Result<(SumeragiFinalityAttestation, AttestationRelease), AttestationBuildError> {
    let view = chain.state().view();
    build_attestation_with_release(
        &view,
        status_at(chain, chain.height()),
        &identity(),
        Hash::new(b"exact attestation proof reader build"),
        chain.height(),
        challenge,
        &installed_signer(),
    )
}

fn retained_refusal(error: AttestationBuildError) -> RetainedUnavailable {
    match error {
        AttestationBuildError::FinalityProof(ProofError::RetainedUnavailable(refusal)) => refusal,
        other => panic!("expected a temporary retained-authority refusal, got {other:?}"),
    }
}

fn chain_at(height: u64) -> CertifiedTestChain {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 10_000)).unwrap();
    while chain.height() < height {
        chain.commit(Vec::new());
    }
    chain
}

fn minted(chain: &CertifiedTestChain) -> RetainedAttestationProducer {
    let mut producer = RetainedAttestationProducer::attach(Arc::clone(chain.state())).unwrap();
    producer.step();
    assert!(
        chain.kura().retained_attestation().current().is_some(),
        "one complete walk mints the authority"
    );
    producer
}

fn same_body_except_fresh_clock(
    actual: &SumeragiFinalityAttestation,
    original: &SumeragiFinalityAttestation,
) {
    actual.verify(CertifiedResultScope::TairaGlobal).unwrap();
    original.verify(CertifiedResultScope::TairaGlobal).unwrap();
    let mut expected = original.body.clone();
    expected.observed_at_unix_ms = actual.body.observed_at_unix_ms;
    assert_eq!(actual.body.encode(), expected.encode());
}

fn expire_coverage(holder: &RetainedAttestation) {
    let mut slot = holder.published.write();
    let mut expired = Published::clone(slot.as_ref().unwrap());
    expired.coverage_expires_at = Instant::now();
    *slot = Some(Arc::new(expired));
}

#[test]
fn early_attestations_with_attached_producer_keep_complete_native_proofs() {
    for height in [1, 2] {
        let chain = chain_at(height);
        let original = attest_tip(&chain, [81; 32]).unwrap();
        let mut producer = RetainedAttestationProducer::attach(Arc::clone(chain.state())).unwrap();
        assert!(!producer.step());
        assert!(chain.kura().retained_attestation().current().is_none());
        let (actual, checked) = relation_counts::measure(|| attest_tip(&chain, [81; 32]));
        let actual = actual.expect("H1/H2 complete proofs do not require a retained authority");
        same_body_except_fresh_clock(&actual, &original);
        assert_eq!(
            checked.frames,
            if height == 1 {
                vec![1, 1]
            } else {
                vec![1, 1, 2]
            }
        );
        assert_eq!(checked.qcs, if height == 1 { vec![] } else { vec![2] });
        let (_, release) = attest_tip_released(&chain, [81; 32]).unwrap();
        assert!(retained_attestation_releasable(chain.state(), &release));

        let tip = NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap();
        chain.kura().corrupt_native_frame_for_test(tip);
        assert!(
            attest_tip(&chain, [82; 32]).is_err(),
            "early proofs still read the original native frame"
        );
        chain.kura().corrupt_native_frame_for_test(tip);
        attest_tip(&chain, [83; 32]).unwrap();
    }
}

#[test]
fn early_attestations_preserve_poison_and_later_unminted_refusal() {
    for height in [1, 2, 3] {
        let chain = chain_at(height);
        let _producer = RetainedAttestationProducer::attach(Arc::clone(chain.state())).unwrap();
        let early = (height <= 2).then(|| attest_tip_released(&chain, [84; 32]).unwrap().1);
        if height > 2 {
            assert_eq!(
                retained_refusal(attest_tip(&chain, [84; 32]).unwrap_err()),
                RetainedUnavailable::NotMinted,
                "an attached authority that has not minted is temporarily unavailable"
            );
        }
        chain
            .kura()
            .retained_attestation()
            .poison("test historical contradiction");
        let error = attest_tip(&chain, [85; 32]).unwrap_err();
        assert!(error.to_string().contains("poisoned"));
        if let Some(release) = early {
            assert!(!retained_attestation_releasable(chain.state(), &release));
        }
    }
}

#[test]
fn retained_attestation_reads_only_the_target_pair_and_signs_the_same_body() {
    let chain = chain_at(12);
    let original = attest_tip(&chain, [71; 32]).unwrap();
    let (legacy, walked) = relation_counts::measure(|| attest_tip(&chain, [71; 32]));
    legacy.unwrap();
    assert!(
        (1..=12).all(|height| walked.frames.contains(&height)),
        "without a producer every frame is still read: {:?}",
        walked.frames
    );
    let _producer = minted(&chain);
    let (actual, bounded) = relation_counts::measure(|| attest_tip(&chain, [71; 32]));
    let actual = actual.unwrap();
    eprintln!(
        "retained attestation frames={:?} qcs={:?} legacy_frames={}",
        bounded.frames,
        bounded.qcs,
        walked.frames.len()
    );
    assert!(
        bounded
            .frames
            .iter()
            .all(|height| [1, 11, 12].contains(height)),
        "only genesis and the target pair are read: {:?}",
        bounded.frames
    );
    assert_eq!(bounded.qcs, vec![12], "only the target quorum is verified");
    same_body_except_fresh_clock(&actual, &original);
}

#[test]
fn historical_corruption_is_detected_by_the_scrub_not_the_next_challenge() {
    let chain = chain_at(12);
    let mut producer = minted(&chain);
    let at = NonZeroUsize::new(6).unwrap();
    chain.kura().corrupt_native_frame_for_test(at);
    // The stated contract: a warm authority does not reread frame 6 for this challenge.
    attest_tip(&chain, [72; 32]).unwrap();
    // The next scrub pass rereads it; the authority then refuses until restart.
    producer.next_scrub = Instant::now();
    for _ in 0..4 {
        producer.step();
    }
    let holder = chain.kura().retained_attestation();
    assert!(holder.poisoned.load(Ordering::Acquire));
    assert!(attest_tip(&chain, [73; 32]).is_err());
    chain.kura().corrupt_native_frame_for_test(at);
    for _ in 0..4 {
        producer.step();
    }
    assert!(
        attest_tip(&chain, [74; 32]).is_err(),
        "repaired storage and later work never clear poison"
    );
    drop(producer);
    assert!(
        attest_tip(&chain, [75; 32]).is_err(),
        "a detached poisoned authority still refuses"
    );
}

#[test]
fn a_refused_walk_withdraws_the_authority_before_it_is_classified() {
    let chain = chain_at(12);
    let mut producer = minted(&chain);
    let holder = chain.kura().retained_attestation();
    let (_, signed) = attest_tip_released(&chain, [96; 32]).unwrap();
    let view = chain.state().view();
    let genesis = holder.current().unwrap().genesis;
    let admitted = holder.admit(&view, 12, &genesis).unwrap();
    let at = NonZeroUsize::new(6).unwrap();
    chain.kura().corrupt_native_frame_for_test(at);
    producer.next_scrub = Instant::now();
    producer.step();
    // The scrub recorded the contradiction; it is classified only on the next step,
    // which busy or non-durable State could delay indefinitely.
    assert!(producer.fault.is_some());
    assert!(!holder.poisoned.load(Ordering::Acquire));
    assert_eq!(
        retained_refusal(attest_tip(&chain, [97; 32]).unwrap_err()),
        RetainedUnavailable::NotMinted,
        "no new request admits meanwhile"
    );
    assert!(
        holder.check(admitted).is_err(),
        "a request admitted before the contradiction cannot sign"
    );
    assert!(
        !retained_attestation_releasable(chain.state(), &signed),
        "a statement signed before it cannot leave the node"
    );
    producer.step();
    assert!(holder.poisoned.load(Ordering::Acquire));
    chain.kura().corrupt_native_frame_for_test(at);
}

#[test]
fn an_admission_refuses_once_its_producer_detaches_or_mints_again() {
    let chain = chain_at(12);
    let producer = minted(&chain);
    let holder = chain.kura().retained_attestation();
    let view = chain.state().view();
    let genesis = holder.current().unwrap().genesis;
    let admitted = holder.admit(&view, 12, &genesis).unwrap();
    assert!(matches!(admitted, RetainedAdmission::Retained { .. }));
    let (_, signed) = attest_tip_released(&chain, [98; 32]).unwrap();
    assert!(retained_attestation_releasable(chain.state(), &signed));
    drop(producer);
    assert!(
        holder.check(admitted).is_err(),
        "a fast-path request paused before signing refuses after detach"
    );
    assert!(!retained_attestation_releasable(chain.state(), &signed));
    // A fresh detached request takes the complete walk and releases.
    let (_, walked) = attest_tip_released(&chain, [99; 32]).unwrap();
    assert!(retained_attestation_releasable(chain.state(), &walked));
    let _again = minted(&chain);
    assert!(
        holder.check(admitted).is_err(),
        "a newly minted authority is not the admitted one"
    );
    assert!(!retained_attestation_releasable(chain.state(), &signed));
    assert!(retained_attestation_releasable(chain.state(), &walked));
}

#[test]
fn a_clean_scrub_pass_renews_expired_coverage() {
    let chain = chain_at(12);
    let mut producer = minted(&chain);
    let holder = chain.kura().retained_attestation();
    expire_coverage(holder);
    assert_eq!(
        retained_refusal(attest_tip(&chain, [76; 32]).unwrap_err()),
        RetainedUnavailable::CoverageExpired,
        "expired coverage refuses"
    );
    producer.next_scrub = Instant::now();
    while producer.step() {}
    assert!(!holder.poisoned.load(Ordering::Acquire));
    attest_tip(&chain, [77; 32]).unwrap();
}

#[test]
fn a_lagging_authority_refuses_until_the_producer_advances() {
    let mut chain = chain_at(12);
    let mut producer = minted(&chain);
    for _ in 0..=MAX_LEAD {
        chain.commit(Vec::new());
    }
    assert_eq!(
        retained_refusal(attest_tip(&chain, [78; 32]).unwrap_err()),
        RetainedUnavailable::NotCovered,
        "a view more than MAX_LEAD ahead of the published tip refuses"
    );
    producer.step();
    let holder = chain.kura().retained_attestation();
    assert_eq!(holder.current().unwrap().tip.height(), chain.height());
    attest_tip(&chain, [79; 32]).unwrap();
    // A short lead is served directly; the producer closes it on its next step.
    chain.commit(Vec::new());
    attest_tip(&chain, [80; 32]).unwrap();
}

#[test]
fn a_short_lead_is_authenticated_by_the_request() {
    let mut chain = chain_at(12);
    let _producer = minted(&chain);
    for _ in 0..3 {
        chain.commit(Vec::new());
    }
    let at = NonZeroUsize::new(13).unwrap();
    chain.kura().corrupt_native_frame_for_test(at);
    assert!(
        attest_tip(&chain, [100; 32]).is_err(),
        "a corrupt frame inside the lead refuses although the target pair is intact"
    );
    chain.kura().corrupt_native_frame_for_test(at);
    let (attested, read) = relation_counts::measure(|| attest_tip(&chain, [101; 32]));
    attested.unwrap();
    assert!(
        (13..=15).all(|height| read.frames.contains(&height)),
        "every lead frame is read: {:?}",
        read.frames
    );
    assert!(
        read.frames
            .iter()
            .all(|height| [1, 13, 14, 15].contains(height)),
        "nothing at or below the retained tip but genesis is read: {:?}",
        read.frames
    );
}

#[test]
fn coverage_compares_the_full_native_identity() {
    let chain = chain_at(12);
    let mut producer = minted(&chain);
    let holder = chain.kura().retained_attestation();
    {
        let mut slot = holder.published.write();
        let mut replaced = Published::clone(slot.as_ref().unwrap());
        let other = replaced
            .tip
            .with_result_for_test(iroha_sumeragi::types::Hash32([0xBB; 32]));
        replaced.tip = other;
        replaced.recent = Arc::from([other]);
        *slot = Some(Arc::new(replaced));
    }
    // The same height and Iroha hash with another execution result is not this view's
    // authority.
    assert_eq!(
        retained_refusal(attest_tip(&chain, [102; 32]).unwrap_err()),
        RetainedUnavailable::NotCovered
    );
    assert!(!holder.poisoned.load(Ordering::Acquire));
    // The State no longer holds the retained identity, so the producer mints again.
    assert!(producer.step());
    producer.step();
    let tip = chain.state().view().native_execution_tip().unwrap();
    assert_eq!(
        holder.current().unwrap().tip,
        AuthenticatedExecutionIdentity::tip(tip)
    );
    attest_tip(&chain, [103; 32]).unwrap();
}

#[test]
fn a_view_trailing_a_fresh_advance_still_resolves() {
    let mut chain = chain_at(12);
    let mut producer = minted(&chain);
    let state = Arc::clone(chain.state());
    let trailing = state.view();
    let status = status_at(&chain, 12);
    chain.commit(Vec::new());
    producer.step();
    assert_eq!(
        chain
            .kura()
            .retained_attestation()
            .current()
            .unwrap()
            .tip
            .height(),
        13
    );
    attest(&trailing, status, 12, [81; 32]).unwrap();
}

#[test]
fn a_genesis_frame_contradicting_the_retained_decision_poisons() {
    let chain = chain_at(12);
    let _producer = minted(&chain);
    let holder = chain.kura().retained_attestation();
    {
        let mut slot = holder.published.write();
        let mut tampered = Published::clone(slot.as_ref().unwrap());
        tampered.genesis.result = iroha_sumeragi::types::Hash32([0xAA; 32]);
        *slot = Some(Arc::new(tampered));
    }
    assert!(attest_tip(&chain, [82; 32]).is_err());
    assert!(holder.poisoned.load(Ordering::Acquire));
}

#[test]
fn one_producer_per_store_and_dropping_it_restores_the_complete_walk() {
    let chain = chain_at(12);
    let producer = minted(&chain);
    assert!(RetainedAttestationProducer::attach(Arc::clone(chain.state())).is_err());
    drop(producer);
    let (attested, read) = relation_counts::measure(|| attest_tip(&chain, [83; 32]));
    attested.unwrap();
    assert!(
        (1..=12).all(|height| read.frames.contains(&height)),
        "a detached store reads every frame again: {:?}",
        read.frames
    );
    let _again = minted(&chain);
}

#[test]
fn concurrent_current_attestations_share_one_retained_authority() {
    let chain = chain_at(12);
    let _producer = minted(&chain);
    let state = Arc::clone(chain.state());
    let status = status_at(&chain, 12);
    std::thread::scope(|scope| {
        // Every caller supplies a distinct nonzero challenge admitted by the signed-body contract.
        for index in 1..=32_u8 {
            let state = &state;
            let status = status.clone();
            scope.spawn(move || {
                let view = state.view();
                let attestation = attest(&view, status, 12, [index; 32]).unwrap();
                assert_eq!(attestation.body.challenge, [index; 32]);
                attestation
                    .verify(CertifiedResultScope::TairaGlobal)
                    .unwrap();
            });
        }
    });
}

#[test]
fn release_follows_the_admitted_authority() {
    let chain = chain_at(12);
    let (_, walked) = attest_tip_released(&chain, [86; 32]).unwrap();
    assert!(
        retained_attestation_releasable(chain.state(), &walked),
        "a detached store's complete walk releases"
    );
    let _producer = minted(&chain);
    assert!(
        retained_attestation_releasable(chain.state(), &walked),
        "a complete walk needs no retained authority"
    );
    let (_, retained) = attest_tip_released(&chain, [87; 32]).unwrap();
    assert!(retained_attestation_releasable(chain.state(), &retained));
    expire_coverage(chain.kura().retained_attestation());
    assert!(
        !retained_attestation_releasable(chain.state(), &retained),
        "coverage that expires after signing refuses release"
    );
    chain.kura().retained_attestation().revoke();
    assert!(!retained_attestation_releasable(chain.state(), &retained));
    chain
        .kura()
        .retained_attestation()
        .poison("test historical contradiction");
    assert!(
        !retained_attestation_releasable(chain.state(), &walked),
        "poison refuses every release"
    );
}

#[test]
fn portable_resume_attests_the_first_native_frame_and_scrubs_the_sealed_prefix() {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            use crate::sumeragi::node::{PrepareInputs, prepare};
            use iroha_data_model::parameter::system::ConsensusMode;

            for height in [3_u64, 4] {
                let mut fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
                if height == 4 {
                    fixture.source.commit(Vec::new());
                    fixture
                        .kura
                        .store_block(fixture.source.committed(4).block().clone())
                        .unwrap();
                }
                let _prepared = prepare(PrepareInputs {
                    state: Arc::clone(&fixture.restored),
                    events: tokio::sync::broadcast::channel(64).0,
                    genesis: None,
                    genesis_account: fixture.source.genesis_account().clone(),
                    consensus_mode: ConsensusMode::Permissioned,
                })
                .unwrap();
                let read = || {
                    attest(
                        &fixture.restored.view(),
                        status_at(&fixture.source, height),
                        height,
                        [92; 32],
                    )
                };
                let original = attest_tip(&fixture.source, [92; 32]).unwrap();
                same_body_except_fresh_clock(&read().unwrap(), &original);
                let mut producer =
                    RetainedAttestationProducer::attach(Arc::clone(&fixture.restored)).unwrap();
                producer.step();
                let holder = fixture.kura.retained_attestation();
                same_body_except_fresh_clock(&read().unwrap(), &original);
                if height == 3 {
                    assert!(
                        holder.current().is_none(),
                        "the first native frame has no full parent"
                    );
                    continue;
                }
                let generation = holder
                    .current()
                    .expect("the native suffix established authority");
                let mut foreign = generation.genesis;
                foreign.result.0[0] ^= 1;
                let view = fixture.restored.view();
                let chain = CertifiedChain::new(&view).unwrap();
                assert!(matches!(
                    super::super::complete_attestation_proof(&view, &chain, height, foreign),
                    Err(ProofError::Chain(
                        crate::sumeragi::certified_chain::ChainReadError::ForeignGenesis
                    ))
                ));
                drop(chain);
                drop(view);
                expire_coverage(holder);
                producer.next_scrub = Instant::now();
                producer.step();
                same_body_except_fresh_clock(&read().unwrap(), &original);
                // Removing old proof data invalidates coverage on the next scrub, even
                // when the original native target and its parent are both still held.
                let directory = fixture
                    .directory
                    .path()
                    .join("transfer/kura/checkpoint_prefix");
                std::fs::remove_file(directory.join(format!("{:020}.norito", 2))).unwrap();
                producer.next_scrub = Instant::now();
                producer.next_scrub_chunk = Instant::now();
                producer.step();
                producer.step();
                assert!(holder.poisoned.load(Ordering::Acquire));
                assert!(read().is_err());
            }
        })
        .unwrap()
        .join()
        .unwrap_or_else(|error| std::panic::resume_unwind(error));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_store_mints_scrubs_and_serves_from_the_archived_decision() {
    // A complete scrub pass reaches A+1 and joins it to the archived decision. Before the floor
    // it read the archive as current frames, and the refusal poisoned every later attestation.
    let store = crate::sumeragi::certified_chain::AdoptedTairaStore::new(4, 4);
    let tip = store.last_archived() + 4;
    let attest_adopted = |challenge| {
        let view = store.state().view();
        let status = SumeragiStatus {
            config_fingerprint: store
                .kura()
                .taira_origin()
                .unwrap()
                .config_fingerprint()
                .unwrap(),
            instance: crate::sumeragi::certified_chain::CertifiedChain::new(&view)
                .unwrap()
                .instance()
                .0,
            ..status_of(tip)
        };
        attest(&view, status, tip, challenge)
    };
    let before = attest_adopted([91; 32]).unwrap();
    let mut producer = RetainedAttestationProducer::attach(Arc::clone(store.state())).unwrap();
    producer.step();
    let holder = store.kura().retained_attestation();
    let minted = holder
        .current()
        .expect("one complete walk mints the authority");
    assert_eq!(minted.tip.height(), tip);
    producer.next_scrub = Instant::now();
    for _ in 0..4 {
        producer.next_scrub_chunk = Instant::now();
        producer.step();
    }
    assert!(producer.scrub.is_none(), "the scrub pass completed");
    assert!(producer.fault.is_none());
    assert!(!holder.poisoned.load(Ordering::Acquire));
    let after = attest_adopted([91; 32]).unwrap();
    same_body_except_fresh_clock(&after, &before);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_first_current_tip_keeps_its_complete_proof() {
    let store = crate::sumeragi::certified_chain::AdoptedTairaStore::new(2, 1);
    let mut producer = RetainedAttestationProducer::attach(Arc::clone(store.state())).unwrap();
    assert!(!producer.step());
    assert!(store.kura().retained_attestation().current().is_none());
    assert!(
        !store
            .kura()
            .retained_attestation()
            .poisoned
            .load(Ordering::Acquire)
    );
}
