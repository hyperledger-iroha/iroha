//! Finality routes over an adopted Taira store: archived heights 1 to 3, current from 4.

use super::*;
use crate::{
    state::native_execution_tip::taira_fixture::AdoptedTairaStore, sumeragi::node::NodeIdentity,
};
use iroha_data_model::sumeragi_finality::{CertifiedResultScope, MAX_FINALITY_BLOCK_BYTES};
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const A: u64 = 3;

fn installed_signer() -> KeyPair {
    KeyPair::from_seed(vec![0xC1; 32], Algorithm::BlsNormal)
}

fn status(view: &impl StateReadOnly, height: u64) -> SumeragiStatus {
    SumeragiStatus {
        protocol_version: iroha_data_model::sumeragi::PROTOCOL_VERSION,
        config_fingerprint: match view.kura().taira_origin() {
            Some(origin) => origin.config_fingerprint().unwrap(),
            None => Hash::new(b"ordinary test network configuration"),
        },
        beacon_horizon: None,
        instance: CertifiedChain::new(view).unwrap().instance().0,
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

fn attest(
    view: &impl StateReadOnly,
    height: u64,
) -> Result<SumeragiFinalityAttestation, AttestationBuildError> {
    let status = status(view, height);
    let signer = installed_signer();
    let identity = NodeIdentity {
        node_id: iroha_model_base::peer::PeerId::new(signer.public_key().clone()),
        config_fingerprint: Hash::new(b"adopted store local driver configuration"),
    };
    build_attestation(
        view,
        status,
        &identity,
        Hash::new(b"adopted store build"),
        height,
        [7; 32],
        &signer,
    )
}

/// The statement that a node of the adopted network must be able to make, assembled without the
/// node-side builder so that a client's own check is tested by itself.
fn statement(store: &AdoptedTairaStore, height: u64) -> SumeragiFinalityAttestationBody {
    let view = store.state().view();
    let node_id = iroha_model_base::peer::PeerId::new(installed_signer().public_key().clone());
    let status = status(&view, height);
    SumeragiFinalityAttestationBody {
        challenge: [7; 32],
        observed_at_unix_ms: 1_000_000,
        network_id: *view.network_id(),
        node_fingerprint: Hash::new(node_id.encode()),
        node_id,
        build_fingerprint: Hash::new(b"adopted store build"),
        config_fingerprint: Hash::new(b"adopted store local driver configuration"),
        genesis_block_hash: store.hash(1),
        genesis_finality_proof: store.predecessor_proof(1),
        status,
        finality_proof: expected(store, height),
    }
}

fn sign(body: SumeragiFinalityAttestationBody) -> SumeragiFinalityAttestation {
    let key = installed_signer();
    SumeragiFinalityAttestation {
        signature: SignatureOf::try_from_hash(key.private_key(), body.signing_hash()).unwrap(),
        body,
    }
}

fn interval_budget(frames: iroha_allocation::AllocationBudget) -> NativeFinalityProofBudget {
    NativeFinalityProofBudget::new(
        frames,
        iroha_allocation::AllocationBudget::new(33_312_848),
        norito::DecodeLimits::new(
            2_562_487,
            MAX_FINALITY_BLOCK_BYTES,
            33_312_848,
            33_312_848,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        ),
    )
}

fn interval_limits(from: u64, to: u64) -> NativeFinalityProofIntervalLimits {
    NativeFinalityProofIntervalLimits::new(
        NonZeroU64::new(from).unwrap(),
        NonZeroU64::new(to).unwrap(),
        NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).unwrap(),
        NonZeroUsize::new(usize::MAX).unwrap(),
        Instant::now() + Duration::from_mins(15),
    )
    .unwrap()
}

/// The proof this node must serve at `height`, whichever side of the cut it is on.
fn expected(store: &AdoptedTairaStore, height: u64) -> SumeragiFinalityProof {
    if height <= A {
        return store.predecessor_proof(height);
    }
    let block = store.block(height);
    let proof = SumeragiFinalityProof {
        block_header: block.header(),
        block_wire: block.encode_wire().unwrap(),
        committee: CertifiedChain::new(&store.state().view())
            .unwrap()
            .proof_committee(height)
            .unwrap()
            .into_iter()
            .map(|(public_key, proof_of_possession)| FinalityValidator {
                public_key,
                proof_of_possession,
            })
            .collect(),
    };
    proof
        .decode_checked(CertifiedResultScope::TairaGlobal)
        .unwrap();
    proof
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn proofs_and_bundles_answer_on_both_sides_of_the_cut() {
    let store = AdoptedTairaStore::new(4, 3);
    let view = store.state().view();
    for height in 1..=A + 3 {
        let proof = build_proof(&view, height).unwrap();
        assert_eq!(proof, expected(&store, height), "height {height}");
        let bundle = build_bundle(&view, height).unwrap();
        assert_eq!(bundle.finality_proof, proof);
        assert_eq!(&bundle.network_id, view.network_id());
    }
    for height in [0, A + 4] {
        assert!(build_proof(&view, height).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn sequential_proof_readers_cross_the_cut() {
    let store = AdoptedTairaStore::new(3, 3);
    let view = store.state().view();
    with_proof_reader(&view, |reader| {
        for height in (1..=A + 3).chain([2, A + 1]) {
            assert_eq!(reader.proof(height).unwrap(), expected(&store, height));
        }
    });
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_checkpoint_from_current_genesis_does_not_exist_on_the_adopted_network() {
    let store = AdoptedTairaStore::new(2, 2);
    let error = build_checkpoint(&store.state().view(), A + 2).unwrap_err();
    assert!(error.to_string().contains("archived"), "{error}");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn intervals_answer_before_across_and_after_the_cut() {
    let store = AdoptedTairaStore::new(4, 4);
    let budget = interval_budget(store.state().ivm_execution_budget());
    let tip = A + 4;
    for (from, to) in [
        (1, 2),
        (1, A),
        (2, A + 2),
        (A, A + 1),
        (A + 1, tip),
        (1, tip),
    ] {
        let served = store
            .state()
            .read_finality_proof_interval(
                &budget,
                &interval_limits(from, to),
                &AtomicBool::new(false),
            )
            .unwrap_or_else(|error| panic!("interval {from}..={to}: {error:?}"));
        assert_eq!(served.from_height(), from);
        assert_eq!(served.len() as u64, to - from + 1);
        for (index, height) in (from..=to).enumerate() {
            assert_eq!(
                served.proof(index).unwrap(),
                &expected(&store, height),
                "height {height} in {from}..={to}"
            );
        }
    }
    assert!(
        store
            .state()
            .read_finality_proof_interval(
                &budget,
                &interval_limits(A, tip + 1),
                &AtomicBool::new(false),
            )
            .is_err()
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_retained_proof_ladder_starts_at_the_archive() {
    let store = AdoptedTairaStore::new(3, 3);
    assert_eq!(store.state().finality_ladder_floor(A + 3), A);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn attestations_join_the_tip_to_the_archived_decision() {
    let store = AdoptedTairaStore::new(4, 3);
    let view = store.state().view();
    let attestation = attest(&view, A + 3).unwrap();
    assert_eq!(attestation.body.finality_proof, expected(&store, A + 3));
    assert_eq!(
        attestation.body.genesis_finality_proof,
        store.predecessor_proof(1)
    );
    assert!(attest(&view, A + 2).is_err());
    // The next capture reuses the retained ancestry, and a scrub keeps it.
    attest(&view, A + 3).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_attestation_at_the_first_current_block_is_available() {
    let store = AdoptedTairaStore::new(2, 1);
    let view = store.state().view();
    let attestation = attest(&view, A + 1).unwrap();
    assert_eq!(attestation.body.finality_proof, expected(&store, A + 1));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_client_accepts_the_statement_of_the_adopted_network() {
    const SCOPE: CertifiedResultScope = CertifiedResultScope::TairaGlobal;
    let store = AdoptedTairaStore::new(3, 2);
    let original = statement(&store, A + 2);
    original.validate_consistency(SCOPE).unwrap();
    sign(original.clone()).verify(SCOPE).unwrap();
    let wire = norito::encode_canonical(&sign(original.clone())).unwrap();
    norito::decode_canonical::<SumeragiFinalityAttestation>(&wire)
        .unwrap()
        .verify(SCOPE)
        .unwrap();

    let refused = |change: &dyn Fn(&mut SumeragiFinalityAttestationBody)| {
        let mut body = original.clone();
        change(&mut body);
        assert!(body.validate_consistency(SCOPE).is_err());
        assert!(sign(body).verify(SCOPE).is_err());
    };
    // The network id names another genesis, alone and together with the genesis hash.
    let other = store.hash(2);
    refused(&|body| {
        body.network_id = iroha_data_model::NetworkId::from_genesis_hash(other);
    });
    refused(&|body| {
        body.network_id = iroha_data_model::NetworkId::from_genesis_hash(other);
        body.genesis_block_hash = other;
    });
    // Another archived block, or a changed genesis frame, is not the pinned genesis.
    refused(&|body| body.genesis_finality_proof = store.predecessor_proof(2));
    refused(&|body| {
        let wire = &mut body.genesis_finality_proof.block_wire;
        *wire.last_mut().unwrap() ^= 1;
    });
    refused(&|body| {
        body.genesis_finality_proof.committee.pop();
    });
    refused(&|body| body.genesis_finality_proof.committee.swap(0, 1));
    refused(&|body| {
        *body.finality_proof.block_wire.last_mut().unwrap() ^= 1;
    });
    refused(&|body| body.finality_proof.committee.swap(0, 1));
    // An archived tip is not a current statement, whatever the status says.
    refused(&|body| {
        body.finality_proof = store.predecessor_proof(A);
        body.status.committed_height = A;
        body.status.applied_height = A;
    });
    refused(&|body| {
        body.finality_proof = store.predecessor_proof(1);
        body.status.committed_height = 1;
        body.status.applied_height = 1;
    });
    refused(&|body| body.status.instance[0] ^= 1);
    refused(&|body| body.status.config_fingerprint = body.config_fingerprint);
    let mut altered = sign(original.clone());
    altered.body.challenge[0] ^= 1;
    assert!(altered.verify(SCOPE).is_err());
    // The private scope does not read this network's genesis.
    let private = CertifiedResultScope::NonGlobal;
    assert!(original.validate_consistency(private).is_err());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_attestation_charges_both_proofs_to_the_caller() {
    use iroha_data_model::sumeragi_finality::taira_history::TairaOriginV1;
    use norito::core::DecodeBudgetContext;

    const SCOPE: CertifiedResultScope = CertifiedResultScope::TairaGlobal;
    let store = AdoptedTairaStore::new(3, 2);
    let body = statement(&store, A + 2);
    let budget = |cap| {
        DecodeBudgetContext::new(norito::DecodeLimits::new(
            1024 * 1024,
            MAX_FINALITY_BLOCK_BYTES,
            8 * 1024 * 1024,
            cap,
            norito::core::MAX_VALUE_NESTING_DEPTH,
        ))
    };
    let independent = budget(64 * 1024 * 1024);
    independent
        .with(|| TairaOriginV1::authenticate(&body.genesis_finality_proof))
        .unwrap();
    let genesis_charge = independent.consumed_allocated_bytes();
    independent
        .with(|| body.finality_proof.decode_checked(SCOPE))
        .unwrap();
    let charge = independent.consumed_allocated_bytes();
    assert!(genesis_charge > 0 && charge > genesis_charge);
    let cap = usize::try_from(charge).unwrap();
    let exact = budget(cap);
    exact.with(|| body.validate_consistency(SCOPE)).unwrap();
    assert_eq!(exact.consumed_allocated_bytes(), charge);
    for short in [0, cap - 1] {
        assert!(matches!(
            budget(short).with(|| body.validate_consistency(SCOPE)),
            Err(FinalityReadError::DecodeResource(error))
                if error.kind() == norito::core::DecodeAttemptErrorKind::EnclosingLimit
        ));
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn statements_of_two_networks_cannot_be_mixed() {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    const SCOPE: CertifiedResultScope = CertifiedResultScope::TairaGlobal;
    let store = AdoptedTairaStore::new(3, 2);
    let taira = statement(&store, A + 2);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let other = attest(&chain.state().view(), 2).unwrap();
    // An ordinary network's own statement stays valid; its scope has the same name.
    other.verify(SCOPE).unwrap();
    // It is refused as a statement of the original Taira network, and the reverse.
    let mut claimed = other.body.clone();
    claimed.network_id = taira.network_id;
    assert!(claimed.validate_consistency(SCOPE).is_err());
    claimed.genesis_block_hash = taira.genesis_block_hash;
    assert!(claimed.validate_consistency(SCOPE).is_err());
    claimed.genesis_finality_proof = taira.genesis_finality_proof.clone();
    assert!(claimed.validate_consistency(SCOPE).is_err());
    let mut claimed = taira;
    claimed.finality_proof = other.body.finality_proof.clone();
    claimed.status.committed_height = 2;
    claimed.status.applied_height = 2;
    assert!(claimed.validate_consistency(SCOPE).is_err());
    claimed.status.instance = other.body.status.instance;
    assert!(claimed.validate_consistency(SCOPE).is_err());
    claimed.network_id = other.body.network_id;
    claimed.genesis_block_hash = other.body.genesis_block_hash;
    assert!(claimed.validate_consistency(SCOPE).is_err());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_cursor_from_current_genesis_refuses_the_adopted_store() {
    use iroha_data_model::block::consensus::SumeragiRootScope;
    // The PQ beacon and the optional FastPQ producer use this cursor. It needs a current
    // genesis. On the adopted network it must refuse and keep refusing, never panic or answer.
    let store = AdoptedTairaStore::new(3, 2);
    let view = store.state().view();
    let budget = view.execution_budget();
    let deadline = Instant::now() + Duration::from_mins(15);
    let steps = std::num::NonZeroU16::new(64).unwrap();
    let mut cursor = NativeFinalityCursorV1::new(SumeragiRootScope::Global);
    for _ in 0..2 {
        let read = cursor.advance_current(&view, &budget, deadline, steps);
        eprintln!("cursor on an adopted store: {:?}", read.as_ref().err());
        assert!(read.is_err());
        assert!(
            cursor
                .advance_to_height(
                    &view,
                    NonZeroU64::new(A + 1).unwrap(),
                    &budget,
                    deadline,
                    steps
                )
                .is_err()
        );
    }
}
