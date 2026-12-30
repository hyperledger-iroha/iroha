//! Certified readers over an adopted Taira store: archived heights 1 to 3, current from 4.

use super::*;
use crate::{
    kura::taira_fixture::{ArchiveFixture, Startup, damage_archived_frame},
    state::native_execution_tip::taira_fixture::{AdoptedTairaStore, Adoption},
    sumeragi::certified_chain::taira_suffix_fixture::SuffixAuthor,
};
use iroha_data_model::{
    query::error::QueryExecutionFail, sumeragi_finality::taira_history::TairaEncodingBoundaryV1,
};
use iroha_fs::PublishMode;

const A: u64 = 3;

fn complete(stored: usize, committed: usize) -> Adoption {
    Adoption {
        stored,
        committed,
        startup: Startup::Complete,
        anchored: true,
    }
}

fn refusal<T>(read: Result<T, ExecutionAttemptError<ChainReadError>>) -> ChainReadError {
    match read {
        Err(ExecutionAttemptError::Rejected(error)) => error,
        Err(ExecutionAttemptError::Deferred(error)) => panic!("deferred, not refused: {error:?}"),
        Ok(_) => panic!("the read must fail closed"),
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_genesis_rooted_constructor_cannot_read_an_adopted_store() {
    // The first step of every reader before this change: decode block 1 as a current block.
    let store = AdoptedTairaStore::new(2, 1);
    let view = store.state().view();
    for height in 1..=A {
        let index = NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap();
        let budget = view.execution_budget();
        let read = read_durable_pinned_block(store.kura(), index, store.hash(height), &budget);
        eprintln!("genesis-rooted read at {height}: {:?}", read.as_ref().err());
        assert!(read.is_err());
        assert!(store.kura().get_block(index, &budget).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn certified_chain_starts_after_the_archive() {
    let store = AdoptedTairaStore::new(4, 3);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    assert_eq!(chain.first_current_height(), A + 1);
    assert_eq!(chain.genesis_hash(), store.hash(1));
    assert_eq!(chain.root_scope(), SumeragiRootScope::Global);
    assert_eq!(
        authenticated_root(&view).unwrap(),
        (chain.instance(), SumeragiRootScope::Global)
    );
    assert_eq!(
        refusal(chain.signed_genesis().cloned().map_err(Into::into)),
        ChainReadError::Archived { height: 1 }
    );
    for height in A + 1..=A + 3 {
        let certified = chain.certified(height).unwrap();
        assert_eq!(certified.verification(), QcVerification::Verified);
        assert_eq!(certified.committed().block_hash(), store.hash(height));
        assert_eq!(
            certified.committed().core_hash(),
            store.suffix(height).core_hash
        );
        assert_eq!(certified.committed().result(), store.suffix(height).result);
        let execution = chain.authenticated_execution(height).unwrap();
        assert_eq!(execution.committed().block_hash(), store.hash(height));
    }
    let walked = chain
        .walk(A + 1, A + 3)
        .map(|block| block.unwrap().height())
        .collect::<Vec<_>>();
    assert_eq!(walked, [A + 1, A + 2, A + 3]);
    // The journal holds A+4, but this State has not committed it.
    assert_eq!(
        refusal(chain.certified(A + 4)),
        ChainReadError::NotCommitted { height: A + 4 }
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_archive_root_is_admitted_as_two_source_frames() {
    let store = AdoptedTairaStore::new(2, 1);
    let view = store.state().view();
    let mut admitted = Vec::new();
    let chain = CertifiedChain::new_with_source_admission(&view, |blocks, bytes| {
        admitted.push((blocks, bytes));
        Ok(())
    })
    .unwrap();
    assert_eq!(chain.first_current_height(), A + 1);
    // One unit for each frame. The height of A must not become a number of blocks.
    let frame = |height: usize| (1, store.frames[height - 1].len() as u64);
    assert_eq!(admitted, [frame(1), frame(3)]);
    let refused = CertifiedChain::new_with_source_admission(&view, |_, _| {
        Err(ExecutionAttemptError::Rejected(
            QueryExecutionFail::CapacityLimit,
        ))
    });
    assert!(matches!(
        refused,
        Err(ExecutionAttemptError::Rejected(
            QueryExecutionFail::CapacityLimit
        ))
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_first_current_tip_and_a_reverse_read_order_are_certified() {
    let store = AdoptedTairaStore::new(3, 1);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    assert_eq!(chain.certified(A + 1).unwrap().height(), A + 1);
    let execution = chain.authenticated_execution(A + 1).unwrap();
    assert_eq!(execution.committed().result(), store.suffix(A + 1).result);

    let store = AdoptedTairaStore::new(3, 3);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    for height in (A + 1..=A + 3).rev() {
        assert_eq!(chain.certified(height).unwrap().height(), height);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn archived_heights_are_never_current_blocks() {
    let store = AdoptedTairaStore::new(2, 2);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    for height in 1..=A {
        let archived = ChainReadError::Archived { height };
        assert_eq!(refusal(chain.certified(height)), archived);
        assert_eq!(refusal(chain.committed(height)), archived);
        assert_eq!(refusal(chain.authenticated_execution(height)), archived);
        assert_eq!(refusal(chain.proof_committee(height)), archived);
    }
    let mut walk = chain.walk(1, A + 2);
    assert_eq!(
        refusal(walk.next().unwrap()),
        ChainReadError::Archived { height: 1 }
    );
    assert!(walk.next().is_none());
    assert_eq!(
        refusal(chain.certified(0)),
        ChainReadError::NotCommitted { height: 0 }
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn archived_reads_return_the_predecessor_frame_and_committee() {
    let store = AdoptedTairaStore::new(2, 2);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    for height in 1..=A {
        let decision = chain.archived(height).unwrap();
        assert_eq!(decision.height(), height);
        assert_eq!(decision.header().hash(), store.hash(height));
        assert_eq!(decision.commitment().height, height);
        assert_eq!(decision.into_proof(), store.predecessor_proof(height));
    }
    for height in [0, A + 1, A + 9] {
        assert_eq!(
            refusal(chain.archived(height)),
            ChainReadError::NotCommitted { height }
        );
    }
}

#[test]
fn an_ordinary_chain_has_no_archived_heights() {
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
    };
    let chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let view = chain.state().view();
    let reader = CertifiedChain::new(&view).unwrap();
    assert_eq!(reader.first_current_height(), 1);
    assert!(reader.taira_root().is_none());
    assert_eq!(
        reader.signed_genesis().unwrap().hash(),
        chain.genesis().hash()
    );
    assert_eq!(reader.genesis_hash(), chain.genesis().hash());
    assert_eq!(
        refusal(reader.archived(1)),
        ChainReadError::NotCommitted { height: 1 }
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn pinned_execution_reads_start_after_the_archive() {
    let store = AdoptedTairaStore::new(4, 3);
    let view = store.state().view();
    let wire = |height| store.block(height).encode_wire().unwrap();
    let limits = |height| NativeExecutionReadLimits {
        admitted_target_wire_bytes: wire(height).len() as u64,
        max_source_blocks: 3,
        max_source_wire_bytes: u64::MAX,
        max_frame_wire_bytes: u64::MAX,
    };
    let budget = view.execution_budget();
    let read = |height, limits| {
        read_authenticated_execution(
            store.kura(),
            view.chain_id(),
            *view.network_id(),
            view.block_hashes(),
            height,
            limits,
            &budget,
        )
    };
    for height in A + 1..=A + 3 {
        let native = read(height, limits(height)).unwrap();
        assert_eq!(native.wire.as_slice(), wire(height));
        assert_eq!(native.authority.committed().height(), height);
        assert_eq!(native.source_blocks, height - A);
    }
    let short = NativeExecutionReadLimits {
        max_source_blocks: 1,
        ..limits(A + 2)
    };
    assert!(matches!(
        read(A + 2, short),
        Err(NativeExecutionReadError::Capacity {
            resource: NativeExecutionReadResource::SourceBlocks,
            ..
        })
    ));
    for height in 1..=A {
        let error = read(height, limits(A + 1)).map(drop).unwrap_err();
        assert!(error.to_string().contains("archived"), "{error}");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_incomplete_adoption_never_yields_a_reader() {
    let refused = |adoption| {
        let store = AdoptedTairaStore::with(adoption);
        let view = store.state().view();
        assert_eq!(
            refusal(CertifiedChain::new(&view)),
            ChainReadError::ForeignGenesis
        );
        assert_eq!(
            refusal(authenticated_root(&view)),
            ChainReadError::ForeignGenesis
        );
    };
    for startup in [Startup::Unaudited, Startup::Uninstalled] {
        refused(Adoption {
            startup,
            ..complete(2, 2)
        });
    }
    // World has not ratified the foundation checkpoint.
    refused(Adoption {
        anchored: false,
        ..complete(2, 2)
    });
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn another_chain_id_or_network_is_foreign() {
    let store = AdoptedTairaStore::new(2, 2);
    let mut view = store.state().view();
    let budget = view.execution_budget();
    let hash_at = |index| view.block_hashes().get(index);
    let root = |chain: &ChainId, network: &NetworkId| {
        taira_prefix::checked_root(store.kura(), chain, network, &hash_at, &budget)
    };
    assert!(root(view.chain_id(), view.network_id()).unwrap().is_some());
    assert_eq!(
        refusal(root(&ChainId::from("other"), view.network_id())),
        ChainReadError::ForeignGenesis
    );
    assert_eq!(
        refusal(root(
            view.chain_id(),
            &NetworkId::from_genesis_hash(store.hash(2))
        )),
        ChainReadError::ForeignGenesis
    );
    // The identity reader states the same conditions in its own text. Ask both through a State.
    let (chain_id, network_id) = (view.chain_id.clone(), view.network_id);
    assert!(authenticated_root(&view).is_ok());
    for (chain, network) in [
        (ChainId::from("other"), network_id),
        (chain_id, NetworkId::from_genesis_hash(store.hash(2))),
    ] {
        view.chain_id = chain;
        view.network_id = network;
        assert_eq!(
            refusal(authenticated_root(&view)),
            ChainReadError::ForeignGenesis
        );
        assert_eq!(
            refusal(CertifiedChain::new(&view)),
            ChainReadError::ForeignGenesis
        );
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_changed_durable_frame_refuses_the_root_or_the_height() {
    // Genesis and A bind the root itself, for the reader and for the identity.
    for height in [1_usize, 3] {
        let store = AdoptedTairaStore::new(2, 2);
        let mut wire = store.frames[height - 1].clone();
        *wire.last_mut().unwrap() ^= 1;
        damage_archived_frame(store.kura(), &store.frames, height, &wire);
        let view = store.state().view();
        let changed = ChainReadError::NotInView {
            height: height as u64,
        };
        assert_eq!(refusal(CertifiedChain::new(&view)), changed);
        assert_eq!(refusal(authenticated_root(&view)), changed);
    }
    // Another archived frame is compared when it is read.
    let store = AdoptedTairaStore::new(2, 2);
    let mut wire = store.frames[1].clone();
    let middle = wire.len() / 2;
    wire[middle] ^= 1;
    damage_archived_frame(store.kura(), &store.frames, 2, &wire);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    refusal(chain.archived(2));
    chain.archived(1).unwrap();
    chain.archived(3).unwrap();
    // The identity compares only 1 and A.
    authenticated_root(&view).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_staged_proof_changed_after_the_audit_is_refused() {
    let store = AdoptedTairaStore::new(2, 2);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    chain.archived(2).unwrap();
    // The third proof is itself valid, but it is not what the audit verified at 2.
    let staged = store.archive.staged();
    let third = norito::encode_canonical(store.archive.proof(3)).unwrap();
    staged
        .write_atomic("2.norito", &third, PublishMode::Replace)
        .unwrap();
    refusal(chain.archived(2));
    assert!(staged.remove_private("2.norito").unwrap());
    refusal(chain.archived(2));
    // Current heights do not depend on that file.
    chain.certified(A + 2).unwrap();
}

/// Signed blocks and pins of one store, with a change applied before assembly.
fn changed(change: impl FnOnce(&mut TairaEncodingBoundaryV1)) -> AdoptedTairaStore {
    let archive = ArchiveFixture::new();
    let keys = crate::sumeragi::test_chain::fixture_keys();
    let blocks = SuffixAuthor::after(archive.anchor(), keys, 1_000).extend(2);
    let mut pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
    change(&mut pins);
    AdoptedTairaStore::assemble(archive, pins, blocks, complete(2, 2))
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_first_current_block_must_carry_the_commissioned_result() {
    let store = changed(|pins| pins.current_result[0] ^= 1);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    assert_eq!(
        refusal(chain.certified(A + 1)),
        ChainReadError::ResultMismatch { height: A + 1 }
    );
    // No later height is reachable without A+1.
    assert_eq!(
        refusal(chain.certified(A + 2)),
        ChainReadError::ResultMismatch { height: A + 1 }
    );
    assert_eq!(
        refusal(chain.authenticated_execution(A + 2)),
        ChainReadError::ResultMismatch { height: A + 1 }
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_first_current_block_of_another_committee_is_refused() {
    // Both suffixes are validly signed. Only the electorate that A authorized may sign A+1.
    let archive = ArchiveFixture::new();
    let foreign = (0x31..=0x34_u8)
        .map(|seed| {
            iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal)
        })
        .collect();
    let mut author = SuffixAuthor::after(archive.anchor(), foreign, 1_001);
    let blocks = author.extend(2);
    // Register the ordinary fixture committee as the electorate of A for this exact block.
    SuffixAuthor::after(
        archive.anchor(),
        crate::sumeragi::test_chain::fixture_keys(),
        1_000,
    )
    .authorize(A, &blocks[0]);
    let pins = archive.pins(blocks[0].block.hash(), blocks[0].result.0);
    let store = AdoptedTairaStore::assemble(archive, pins, blocks, complete(2, 2));
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    let error = refusal(chain.certified(A + 1));
    eprintln!("foreign electorate: {error}");
    refusal(chain.certified(A + 2));
    refusal(chain.authenticated_execution(A + 2));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_local_refusal_stays_retryable() {
    let store = AdoptedTairaStore::new(2, 2);
    let view = store.state().view();
    let chain = CertifiedChain::new(&view).unwrap();
    let budget = view.execution_budget();
    let held = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    assert!(matches!(
        CertifiedChain::new(&view),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    assert!(matches!(
        chain.archived(2),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    drop(held);
    chain.archived(2).unwrap();
    chain.certified(A + 1).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn no_epoch_of_this_network_can_select_the_pq_beacon() {
    use iroha_data_model::{
        block::BlockHeader as LedgerHeader,
        parameter::Parameter,
        sumeragi::epoch::{
            BeaconEpochBindingV1, InstalledBeaconEpochBindingV1, ValidatorEpochAuthorizationV1,
            ValidatorEpochDecisionV1,
        },
        sumeragi_finality::pq_beacon_parameter_v1,
    };
    // Every reader that starts at a current-format genesis, such as the native finality cursor
    // of the PQ beacon, would stop on an adopted store. These two rules keep it unreachable.
    let store = AdoptedTairaStore::new(2, 2);
    let current = store
        .archive
        .anchor()
        .commitment()
        .schedule
        .current
        .authorization;
    assert_ne!(current.beacon, BeaconEpochBindingV1::PqV1);
    let installed = BeaconEpochBindingV1::Installed(InstalledBeaconEpochBindingV1 {
        session_id: [7; 32],
        transcript_hash: [8; 32],
    });
    for (decision, generation) in [
        (
            ValidatorEpochDecisionV1::Retain,
            current.authority_generation,
        ),
        (
            ValidatorEpochDecisionV1::RetainAndCancel,
            current.authority_generation,
        ),
        (
            ValidatorEpochDecisionV1::Activate,
            current.authority_generation + 1,
        ),
    ] {
        let mut next = ValidatorEpochAuthorizationV1 {
            epoch: current.epoch + 1,
            first_height: current.last_height + 1,
            last_height: current.last_height + 3_600,
            authority_generation: generation,
            beacon: installed,
            previous_authorization_id: current.authorization_id().unwrap(),
            transition_id: [u8::from(decision != ValidatorEpochDecisionV1::Retain); 32],
            decision,
            ..current
        };
        if decision == ValidatorEpochDecisionV1::Activate {
            next.authority_id = [9; 32];
        }
        next.validate_successor(&current).unwrap();
        next.beacon = BeaconEpochBindingV1::PqV1;
        assert!(next.validate_successor(&current).is_err());
    }
    // Governance cannot select it either: the parameter belongs to signed genesis.
    let header = LedgerHeader::new(
        std::num::NonZeroU64::new(A + 3).unwrap(),
        Some(store.hash(A + 2)),
        None,
        u64::MAX / 2,
        0,
    );
    let mut block = store.state().block(header);
    let transaction = block.transaction();
    let refused = transaction
        .prepare_parameter_change(&Parameter::Custom(pq_beacon_parameter_v1()), None, None)
        .map(drop);
    // The error type is private to State, so its variant and text are compared as printed.
    assert_eq!(
        format!("{refused:?}"),
        r#"Err(Invalid("the PQ epoch beacon can only be selected by signed genesis"))"#
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_body_read_of_an_archived_height_names_the_original_block() {
    use iroha_data_model::query::error::CanonicalHistoryError;
    let store = AdoptedTairaStore::new(3, 3);
    let budget = crate::state::CanonicalHistoryReadBudget::new(
        iroha_allocation::AllocationBudget::new(64 * 1024 * 1024),
        norito::core::DecodeBudgetContext::new(norito::canonical_decode_limits(64 * 1024 * 1024)),
    );
    let read = |height: u64| {
        let index = NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap();
        store.state().read_canonical_history_block(index, &budget)
    };
    for height in 1..=A {
        let Err(ExecutionAttemptError::Rejected(QueryExecutionFail::CanonicalHistory(error))) =
            read(height)
        else {
            panic!("archived height {height} must be an unavailable body")
        };
        assert_eq!(
            error,
            CanonicalHistoryError::BodyUnavailable {
                height,
                expected_hash: store.hash(height),
            }
        );
    }
    assert_eq!(read(A + 1).unwrap().hash(), store.hash(A + 1));
}
