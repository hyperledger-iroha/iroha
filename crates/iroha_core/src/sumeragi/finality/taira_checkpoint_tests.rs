//! Checkpoints above the cut of an adopted Taira store: archived heights 1 to 3, current from 4.

use super::*;
use crate::{
    kura::taira_fixture::{ArchiveFixture, Startup},
    state::{
        World,
        native_execution_tip::taira_fixture::{AdoptedTairaStore, Adoption},
    },
    sumeragi::{
        certified_chain::taira_suffix_fixture::SuffixAuthor,
        crypto::BlsCrypto,
        schedule::ScheduledConfig,
        test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    },
};
use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    NetworkId,
    sumeragi_finality::{
        CertifiedResultScope, CertifiedResultV1, PortablePrefixFrameV1, PortablePrefixVerifierV1,
        SumeragiCommitCertificateV1, SumeragiCommitVerifierV1, pq::TAIRA_CHAIN_ID_V1,
        verify_checkpoint_page,
    },
};
use iroha_sumeragi::{
    availability::{AvailabilityFrame, AvailabilitySource, BodyRestoration, PayloadBytes},
    message::BlockHeader,
};

const A: u64 = 3;
const PAGE_BYTES: usize = 64 * 1024 * 1024;

/// An adopted store whose fixture committee may also sign after the root of a checkpoint.
fn adopted(stored: usize) -> AdoptedTairaStore {
    let store = AdoptedTairaStore::new(stored, stored);
    store.use_fixture_committee_for_checkpoints();
    store
}

fn build(store: &AdoptedTairaStore, height: u64) -> SumeragiFinalityCheckpoint {
    build_taira_checkpoint(&store.state().view(), height)
        .unwrap_or_else(|error| panic!("checkpoint {height}: {error}"))
}

fn proof(store: &AdoptedTairaStore, height: u64) -> SumeragiFinalityProof {
    build_proof(&store.state().view(), height).unwrap()
}

/// What a client does with the canonical bytes that its own publisher selected. The boundary of
/// the store stands in for the one that the release of the client pins.
fn load(
    store: &AdoptedTairaStore,
    checkpoint: &SumeragiFinalityCheckpoint,
) -> Result<SumeragiFinalityVerifier, FinalityReadError> {
    let bytes = checkpoint.encode_canonical()?;
    let decoded = SumeragiFinalityCheckpoint::decode_canonical(&bytes)?;
    assert_eq!(&decoded, checkpoint);
    SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
        &decoded,
        &store.pins.network,
        TAIRA_CHAIN_ID_V1,
        Some(&store.pins),
    )
    .map(|(verifier, _)| verifier)
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_checkpoint_above_the_cut_loads_and_admits_the_next_block() {
    let store = adopted(5);
    for height in A + 1..=A + 4 {
        let checkpoint = build(&store, height);
        assert_eq!(checkpoint.height(), height);
        assert_eq!(checkpoint.network_id(), store.pins.network);
        assert_eq!(checkpoint.chain_id(), TAIRA_CHAIN_ID_V1);
        assert_eq!(checkpoint.tip(), &proof(&store, height));

        let mut client = load(&store, &checkpoint).unwrap();
        assert_eq!(client.authenticated_height(), Some(height));
        let next = proof(&store, height + 1);
        client.verify(&next).unwrap();
        // The client continues with its own export, and the node builds the same bytes.
        assert_eq!(
            client.export_checkpoint(&next).unwrap(),
            build(&store, height + 1)
        );
        // A page has no argument for the boundary yet, so it must refuse this network by name.
        let error = verify_checkpoint_page(
            store.pins.network,
            &checkpoint,
            &[proof(&store, height), next],
            2,
            PAGE_BYTES,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("requires the caller's encoding boundary"),
            "{error}"
        );
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn no_checkpoint_exists_at_or_below_the_cut_or_beyond_the_tip() {
    let store = adopted(2);
    let view = store.state().view();
    for height in 0..=A {
        let error = build_taira_checkpoint(&view, height).unwrap_err();
        assert!(error.to_string().contains("is not above"), "{error}");
    }
    assert!(build_taira_checkpoint(&view, A + 3).is_err());
    // The entry from a decoded genesis keeps its refusal on this network.
    assert!(build_checkpoint(&view, A + 1).is_err());
}

#[test]
fn only_the_original_network_has_a_checkpoint_from_an_archive() {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let view = chain.state().view();
    let error = build_taira_checkpoint(&view, 2).unwrap_err();
    assert!(error.to_string().contains("no audited archive"), "{error}");
    let ordinary = build_checkpoint(&view, 2).unwrap();
    SumeragiFinalityVerifier::from_trusted_checkpoint(
        &ordinary,
        view.network_id(),
        view.chain_id().as_ref(),
    )
    .unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_client_refuses_another_genesis_and_every_changed_saved_decision() {
    let store = adopted(3);
    let checkpoint = build(&store, A + 1);
    load(&store, &checkpoint).unwrap();
    // The caller's own network and chain decide, not the content of the checkpoint.
    let other = NetworkId::from_genesis_hash(store.hash(2));
    for (network, chain) in [
        (&other, TAIRA_CHAIN_ID_V1),
        (&store.pins.network, "another chain"),
    ] {
        let error = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
            &checkpoint,
            network,
            chain,
            Some(&store.pins),
        )
        .map(|(verifier, _)| verifier)
        .unwrap_err();
        assert!(
            error.to_string().contains("selected network or chain"),
            "{error}"
        );
    }
    // Heights A and A+1 are the whole window here. The archived one, A, is compared to the root.
    for field in 0..3 {
        for height in [A, A + 1] {
            let changed = checkpoint
                .clone()
                .with_changed_decision_for_tests(height, field);
            assert!(load(&store, &changed).is_err(), "field {field} at {height}");
        }
    }
    let changed = checkpoint.with_changed_decision_for_tests(A, 2);
    let error = load(&store, &changed).unwrap_err();
    assert!(error.to_string().contains("archived"), "{error}");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_archive_root_refuses_another_genesis_and_another_first_block() {
    let store = adopted(2);
    let anchor = store.archive.anchor();
    let archived = |height| store.archive.proof(height);
    let first = proof(&store, A + 1);
    let start = |pins: &_| anchor.start_current(pins, archived(1), archived(A), None);
    start(&store.pins).unwrap().verify(&first).unwrap();
    assert!(
        anchor
            .start_current(&store.pins, archived(2), archived(A), None)
            .is_err()
    );
    assert!(
        anchor
            .start_current(&store.pins, archived(1), archived(2), None)
            .is_err()
    );
    // The committee of A signed this block, but the cut names another result for it.
    let mut pins = store.pins;
    pins.current_result[0] ^= 1;
    let error = start(&pins).unwrap().verify(&first).unwrap_err();
    assert!(
        error.to_string().contains("expected encoding boundary"),
        "{error}"
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_committee_that_the_archive_did_not_certify_cannot_sign_the_first_block() {
    // The chain readers accept this store, because its author registered its keys with them.
    // Nothing registered them for checkpoints, so the certified committee of A decides here.
    // Another epoch length keeps these blocks apart from the other fixtures of this process.
    let archive = ArchiveFixture::new();
    let blocks = SuffixAuthor::after(archive.anchor(), fixture_keys(), 999).extend(2);
    let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
    let store = AdoptedTairaStore::assemble(
        archive,
        pins,
        blocks,
        Adoption {
            stored: 2,
            committed: 2,
            startup: Startup::Complete,
            anchored: true,
        },
    );
    let view = store.state().view();
    build_proof(&view, A + 1).unwrap();
    assert!(matches!(
        build_taira_checkpoint(&view, A + 1),
        Err(ProofError::Portable(_))
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_new_walk_of_a_loaded_checkpoint_starts_at_the_cut() {
    let store = adopted(4);
    let client = load(&store, &build(&store, A + 4)).unwrap();
    let mut walk = client.clone().into_start_verifier();
    assert_eq!(walk.authenticated_height(), Some(A));
    assert!(walk.verify(&store.predecessor_proof(A)).is_err());
    assert!(walk.verify(&proof(&store, A + 2)).is_err());
    for height in A + 1..=A + 4 {
        walk.verify(&proof(&store, height)).unwrap();
    }
    // The older restart asks for block 1, which nobody can read. It refuses and never answers.
    let mut stranded = client.into_genesis_verifier();
    for height in [1, A, A + 1] {
        assert!(stranded.verify(&proof(&store, height)).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_compact_reader_certifies_blocks_from_a_loaded_checkpoint() {
    let store = adopted(3);
    let client = load(&store, &build(&store, A + 1)).unwrap();
    let mut reader = SumeragiCommitVerifierV1::new(&client).unwrap();
    assert_eq!(reader.network(), store.pins.network);
    for height in [A + 2, A + 3] {
        let certificate = SumeragiCommitCertificateV1::from_proof(&proof(&store, height)).unwrap();
        let certified = reader.verify(&certificate).unwrap();
        assert_eq!(certified.height(), height);
        assert_eq!(certified.core_hash(), store.suffix(height).core_hash);
        let mut changed = certificate;
        *changed.commit_qc.last_mut().unwrap() ^= 1;
        assert!(reader.verify(&changed).is_err());
    }
}

/// The transfer frame of one current block, with rows from its exact signed payload.
fn portable_frame(
    store: &AdoptedTairaStore,
    reader: &PortablePrefixVerifierV1,
    height: u64,
) -> PortablePrefixFrameV1 {
    let block = store.block(height);
    let parent = if height == A + 1 {
        store.predecessor_proof(A).block_header
    } else {
        store.block(height - 1).header()
    };
    let original = block.commit_certificate().unwrap();
    let mut acquisition = reader
        .acquisition(
            SumeragiCommitCertificateV1 {
                consensus_header: original.consensus_header().to_vec(),
                commit_qc: original.commit_qc().to_vec(),
                result_preimage: original.result_preimage().to_vec(),
            },
            original.availability().to_vec(),
            parent,
        )
        .unwrap();
    let result = CertifiedResultV1::decode(
        original.result_preimage(),
        CertifiedResultScope::TairaGlobal,
    )
    .unwrap();
    let schedule = &result.commitment().schedule;
    let config = ScheduledConfig {
        height,
        epoch: schedule.current.clone(),
        params: *schedule.next.params(),
    }
    .height_config()
    .unwrap();
    let crypto = BlsCrypto::new();
    crypto
        .admit_committee(schedule.current.committee.iter().map(|member| {
            (
                member.validator.public_key(),
                member.proof_of_possession.as_slice(),
            )
        }))
        .unwrap();
    let header: BlockHeader = norito::decode_canonical(original.consensus_header()).unwrap();
    let availability: AvailabilityFrame =
        norito::decode_canonical(original.availability()).unwrap();
    let payload = crate::sumeragi::payload::encode(block).unwrap();
    let source =
        AvailabilitySource::new(header.instance, height, header.hash(&crypto), config).unwrap();
    let body = BodyRestoration::new(
        source,
        header,
        availability,
        PayloadBytes::from_untrusted(payload).unwrap(),
    )
    .complete(&AllocationBudget::new(256 * 1024 * 1024), &crypto)
    .unwrap_or_else(|(_, error)| panic!("fixture payload of {height}: {error:?}"));
    acquisition.acquire_from_body(&body).unwrap();
    acquisition
        .into_proof()
        .unwrap_or_else(|_| panic!("complete signed row prefix of {height}"))
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_portable_prefix_starts_at_the_cut_and_first_publishes_the_block_after_it() {
    let store = adopted(3);
    let client = load(&store, &build(&store, A + 3)).unwrap();
    let mut reader = PortablePrefixVerifierV1::above_taira_archive(&client).unwrap();
    assert_eq!(reader.height(), A);
    let first = portable_frame(&store, &reader, A + 1);
    // Its parent is an archived block, so this frame cannot publish a checkpoint.
    let error = reader.verify(&first).unwrap_err();
    assert!(
        error.to_string().contains("not a portable checkpoint"),
        "{error}"
    );
    assert_eq!(reader.height(), A);
    reader.verify_first_current(&first).unwrap();
    assert!(reader.verify_first_current(&first).is_err());
    assert_eq!(reader.height(), A + 1);

    let second = portable_frame(&store, &reader, A + 2);
    let checkpoint = reader.verify(&second).unwrap();
    assert_eq!(checkpoint.network_id(), store.pins.network);
    assert_eq!(checkpoint.checkpoint().header().hash(), store.hash(A + 1));
    assert_eq!(
        checkpoint.predecessor().unwrap().header().hash(),
        store.hash(A)
    );
    let third = portable_frame(&store, &reader, A + 3);
    reader.verify(&third).unwrap();
}
