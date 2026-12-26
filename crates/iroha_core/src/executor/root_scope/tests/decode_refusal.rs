//! Original root decoder scope survives mutable, read-only and VM boundaries.

use super::*;
use crate::execution_attempt::{ExecutionAttemptError, ExecutionDeferred};
use iroha_data_model::smart_contract::ContractArtifactId;
use norito::core::{DecodeLocalRefusal, DecodeLocalRefusalKind, DecodeResourceError};

fn assert_original_zero_limit(owner: &ExecutionDeferred) -> DecodeLocalRefusal {
    assert_eq!(
        owner.reason(),
        ivm::error::ExecutionDeferral::ActiveMemoryCapacity
    );
    assert!(owner.allocation_refusal().is_none());
    assert!(owner.verification_refusal().is_none());
    let cause = owner
        .decode_refusal()
        .expect("actual scoped JSON decoder")
        .clone();
    assert_eq!(cause.kind(), DecodeLocalRefusalKind::EnclosingLimit);
    assert!(matches!(cause.resource_error(),
        DecodeResourceError::TotalAllocationExceeded { attempted, limit: 0 } if attempted > 0));
    assert!(matches!(
        cause.clone().into_error(),
        norito::Error::ScopedDecodeResource(_)
    ));
    cause
}

#[test]
fn mutable_root_reader_retains_exact_original_scope_through_owner_move_and_publication() {
    use crate::state::WorldReadOnly as _;
    let (state, ds) = private_state();
    let original_parameter = state
        .world
        .parameters
        .view()
        .custom()
        .get(&iroha_data_model::parameter::system::consensus_metadata::handshake_meta_id())
        .unwrap()
        .clone();
    let mut block = state.block(header(2));
    let original;
    {
        let mut tx = block.transaction();
        bind_scope(&mut tx, ds);
        let context = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            0,
            64,
        ));
        assert!(context.with(|| execution_root_scope(&mut tx)).is_err());
        original = assert_original_zero_limit(&tx.borrow_execution_deferral().unwrap());
        let storage = StateStorageAdmissionError::RootScopeDecode(original.clone());
        assert_eq!(tx.require_storage_admission(), Err(storage.clone()));
        assert!(storage.release_wait().is_none());
        // A second actual parser scope cannot replace either first-refusal latch.
        assert!(context.with(|| execution_root_scope(&mut tx)).is_err());
        assert_eq!(
            tx.borrow_execution_deferral().unwrap().decode_refusal(),
            Some(&original)
        );
        let moved = tx
            .take_execution_deferral()
            .expect("original owning carrier");
        assert_eq!(moved.decode_refusal(), Some(&original));
        assert!(tx.is_execution_deferred());
        let bridged = ExecutionDeferred::try_from_vm_error(moved.into_vm_error()).unwrap();
        assert_eq!(bridged.decode_refusal(), Some(&original));
        assert_eq!(tx.require_storage_admission(), Err(storage));
        assert_eq!(
            tx.world.parameters().custom().get(original_parameter.id()),
            Some(&original_parameter)
        );
        tx.apply();
    }
    assert_eq!(
        block.require_storage_admission(),
        Err(StateStorageAdmissionError::RootScopeDecode(
            original.clone()
        ))
    );
    assert!(matches!(block.commit_world_overlay_for_testing(),
        Err(crate::state::storage_transactions::TransactionsBlockError::LocalStateStorage(
            StateStorageAdmissionError::RootScopeDecode(cause))) if cause == original));
    let mut fresh = state.block(header(2));
    let mut retry = fresh.transaction();
    bind_scope(&mut retry, ds);
    assert!(matches!(execution_root_scope(&mut retry).unwrap(),
        SumeragiRootScope::Dataspace { dataspace_id, .. } if dataspace_id == ds));
    assert!(!retry.is_execution_deferred());
    assert!(retry.require_storage_admission().is_ok());
    assert_eq!(
        retry
            .world
            .parameters()
            .custom()
            .get(original_parameter.id()),
        Some(&original_parameter)
    );
}

#[test]
fn committed_contract_and_artifact_readers_preserve_distinct_actual_scopes_and_retry() {
    let (state, ds) = private_state();
    let view = state.view();
    let address = ContractAddress::derive(state.network_id_ref(), &ALICE_ID, 0, ds).unwrap();
    let artifact = ContractArtifactId::new(ds, Hash::new(b"original root decoder artifact"));
    let mut observed = Vec::new();
    for contract in [true, false] {
        let read = || {
            if contract {
                ensure_committed_contract_scope(view.world(), &address)
            } else {
                ensure_committed_artifact_scope(view.world(), &artifact)
            }
        };
        read().unwrap();
        let context = norito::core::DecodeBudgetContext::new(norito::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            0,
            64,
        ));
        let ExecutionAttemptError::Deferred(owner) = context.with(read).unwrap_err() else {
            panic!("actual local decoder refusal became completed root absence");
        };
        let cause = assert_original_zero_limit(&owner);
        let moved = ExecutionDeferred::try_from_vm_error(owner.into_vm_error()).unwrap();
        assert_eq!(moved.decode_refusal(), Some(&cause));
        observed.push(cause);
        read().unwrap();
    }
    assert_eq!(observed[0].resource_error(), observed[1].resource_error());
    assert_ne!(
        observed[0], observed[1],
        "independent reads retain different opaque owners"
    );
}

// B15: the private-root review classifies a proposal's parse under one observer that covers it.
// The proposal's tolerant envelope (a carrier staged in this root's data space) routes the
// proposal here, and its account registration has no reviewed scope owner, so the review refuses
// it. A local refusal inside the tolerant envelope used to count as "not a multisig instruction":
// the review was skipped and the routed proposal admitted.
//
// The review routes the proposal before it parses it, and routing parses the same JSON several
// times under its own observers, all charged to one cumulative scope. The review's own parse is
// therefore refused only at ceilings just below the one at which the review completes (about
// 34 KiB here, with the tolerant envelope's window a few bytes wide), past any fixed dense range.
// The test finds that completion ceiling by bisection (below it every ceiling defers) and sweeps
// every byte of the two parse lengths below it, which hold the review's parse and the nested
// reviews after it.
#[test]
fn nested_tolerant_refusal_defers_the_private_scope_review_at_every_ceiling() {
    use crate::tx::parse_fixtures::{ceilings, proposal, within};
    let (state, ds) = private_state();
    let mut block = state.block(header(2));
    let carrier: InstructionBox =
        iroha_data_model::isi::runtime_carrier::StageRuntimeCarrierArtifactV1 {
            artifact_id: ContractArtifactId::new(ds, Hash::new(b"private carrier")),
            code: vec![0; 4],
        }
        .into();
    let proposal = proposal(
        ALICE_ID.clone(),
        vec![
            carrier,
            iroha_data_model::isi::Register::account(Account::new(ALICE_ID.clone())).into(),
        ],
    );
    let unreviewed = |result: &Result<(), ValidationFail>| {
        matches!(result, Err(ValidationFail::NotPermitted(reason))
            if reason.contains("reviewed private-root scope owner"))
    };
    // The premise that makes a skipped review visible: the proposal itself routes to this data
    // space, so the review's answer for "not a multisig instruction" admits it (`Ok(())`). The
    // length of one parse bounds the sweep below.
    let parse = {
        let mut tx = block.transaction();
        bind_scope(&mut tx, ds);
        let target = crate::queue::native_instruction_execution_target(
            &*proposal,
            &tx.nexus.dataspace_catalog,
            &tx.world,
            tx.block_unix_timestamp_ms(),
        )
        .expect("the proposal routes");
        assert_eq!(
            target.dataspace,
            Some(ds),
            "the proposal must route to the private root"
        );
        let selection = tx.world.runtime_selection.get();
        ceilings()
            .find(|ceiling| {
                within(*ceiling, || {
                    crate::tx::multisig_instruction_attempt(&proposal, selection)
                })
                .is_ok()
            })
            .expect("the proposal parses")
    };
    // `None` while the review defers, its completed outcome otherwise. No ceiling skips it.
    let mut review = |ceiling: usize| {
        let mut tx = block.transaction();
        bind_scope(&mut tx, ds);
        let scope = execution_root_scope(&mut tx).expect("the fixture's private root");
        let result = within(ceiling, || {
            ensure_private_instruction(&proposal, &ALICE_ID, &mut tx, scope, ds, 0)
        });
        assert!(
            result.is_err(),
            "a local refusal at allocation ceiling {ceiling} skipped the proposal's review"
        );
        (!tx.is_execution_deferred()).then_some(result)
    };
    assert!(review(0).is_none(), "an empty scope must defer the review");
    let (mut deferring, mut completing) = (0_usize, 1_usize << 22);
    let outcome = review(completing).expect("the review completes");
    assert!(unreviewed(&outcome), "{outcome:?}");
    while completing - deferring > 1 {
        let ceiling = deferring + (completing - deferring) / 2;
        if review(ceiling).is_some() {
            completing = ceiling;
        } else {
            deferring = ceiling;
        }
    }
    let mut deferred = 0_usize;
    for ceiling in completing.saturating_sub(2 * parse)..completing {
        assert!(
            review(ceiling).is_none(),
            "ceiling {ceiling} completed below the completion ceiling {completing}"
        );
        deferred += 1;
    }
    let outcome = review(completing).expect("the completion ceiling completes");
    assert!(unreviewed(&outcome), "{outcome:?}");
    assert!(deferred > parse, "the sweep never reached the parse");
}
