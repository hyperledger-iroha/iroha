//! The global chain's AMX instructions and deadline step over a real World: every `Begin` and
//! `Decision` becomes a write of the block's execution witness, proven against genuine
//! certificates of two foreign fixture chains.

use iroha_data_model::{
    block::{
        consensus::{ExecKv, ExecWitness},
        decode_framed_signed_block,
    },
    isi::sumeragi_amx::{BeginAmxV1, RegisterAmxDataspaceV1, RelayAmxPreparedV1},
    sumeragi_amx::{
        AmxCertifiedBlockV1, AmxForeignInstanceV1, AmxLegV1, AmxOutcomeV1, AmxPreparedV1,
        AmxRecordProofV1, AmxRecordV1, AmxTransactionV1, AmxVoteV1, SumeragiAmxState,
    },
    sumeragi_finality::{
        SUMERAGI_LANE_STATE_WITNESS_KEY, SumeragiLaneStateCommitment, authenticated_genesis,
        test_fixtures::NativeFinalityFixture,
    },
    sumeragi_lanes::SumeragiLaneState,
};
use iroha_model_base::topology::DataSpaceId;

use crate::{
    smartcontracts::{
        Execute,
        isi::sccp::test_support::{authority, blank_state, header},
    },
    state::{State, StateBlock},
};

const DS1: DataSpaceId = DataSpaceId::new(21);
const DS2: DataSpaceId = DataSpaceId::new(22);

/// A foreign dataspace chain with genuine native certificates.
struct Dataspace {
    id: DataSpaceId,
    chain: NativeFinalityFixture,
}

impl Dataspace {
    fn new(id: DataSpaceId) -> Self {
        Self {
            id,
            chain: NativeFinalityFixture::start(&format!("amx-dataspace-{}", id.as_u64())),
        }
    }

    fn instance(&self) -> [u8; 32] {
        self.chain.verifier().instance().0
    }

    fn register(&self) -> RegisterAmxDataspaceV1 {
        RegisterAmxDataspaceV1 {
            dataspace: self.id,
            instance: self.instance(),
            anchor: norito::encode_canonical(
                &authenticated_genesis(self.chain.genesis())
                    .map(|genesis| genesis.into_parts().0)
                    .unwrap(),
            )
            .unwrap(),
        }
    }

    /// Certify the next block of this chain, whose execution wrote `record`, and prove it.
    fn prove(&mut self, record: &AmxRecordV1) -> AmxRecordProofV1 {
        let header = self.chain.next_header();
        let height = header.height().get();
        let lanes = SumeragiLaneStateCommitment::from_state(
            self.chain.network_id(),
            height,
            &SumeragiLaneState::default(),
        )
        .unwrap();
        let writes = vec![
            ExecKv {
                key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
                value: norito::encode_canonical(&lanes).unwrap(),
            },
            ExecKv {
                key: record.witness_key().to_vec(),
                value: record.witness_value().unwrap(),
            },
        ];
        let block = self.chain.block_with_submitted_work(header);
        let witness = ExecWitness {
            writes: writes.clone(),
            ..ExecWitness::default()
        };
        let proof = self.chain.certify_with_witness(block, &witness);
        let certified = decode_framed_signed_block(&proof.block_wire).unwrap();
        AmxRecordProofV1::from_writes(
            AmxCertifiedBlockV1::from_certificate(certified.commit_certificate().unwrap()),
            writes
                .iter()
                .map(|write| (write.key.as_slice(), write.value.as_slice())),
            record.clone(),
            self.chain.root_scope().into(),
        )
        .unwrap()
    }
}

fn transaction(deadline: u64, nonce: u8) -> AmxTransactionV1 {
    AmxTransactionV1 {
        legs: [DS1, DS2]
            .into_iter()
            .map(|dataspace| AmxLegV1 {
                dataspace,
                payload: vec![nonce],
            })
            .collect(),
        deadline,
        expires_at_ms: 1_000_000,
        nonce: [nonce; 32],
    }
}

fn yes(tx: &AmxTransactionV1, participant: DataSpaceId) -> AmxRecordV1 {
    AmxRecordV1::Prepared(AmxPreparedV1 {
        tx: tx.id().unwrap(),
        participant,
        vote: AmxVoteV1::Yes(
            [u8::try_from(participant.as_u64()).expect("fixture value fits u8"); 32],
        ),
    })
}

/// Execute `instruction` in its own transaction of `block`.
fn execute(block: &mut StateBlock<'_>, instruction: impl Execute) -> Result<(), String> {
    let mut transaction = block.transaction();
    instruction
        .execute(&authority(7), &mut transaction)
        .map_err(|error| error.to_string())?;
    transaction.apply();
    Ok(())
}

/// The AMX records among `writes`.
fn amx_records(writes: &[ExecKv]) -> Vec<AmxRecordV1> {
    writes
        .iter()
        .filter(|write| write.key.first() == Some(&0xD9))
        .map(|write| AmxRecordV1::from_witness(&write.key, &write.value).unwrap())
        .collect()
}

#[test]
fn sumeragi_amx_begin_and_decisions_are_witness_writes_of_the_block() {
    let mut ds1 = Dataspace::new(DS1);
    let mut ds2 = Dataspace::new(DS2);
    let tx = transaction(5, 1);
    let proof1 = ds1.prove(&yes(&tx, DS1));
    let proof2 = ds2.prove(&yes(&tx, DS2));
    let state: State = blank_state();
    let mut block = state.block(header(1));
    let _guard = crate::exec_witness::exec_witness_guard();
    crate::exec_witness::start_block();
    execute(&mut block, ds1.register()).unwrap();
    execute(&mut block, ds2.register()).unwrap();
    execute(
        &mut block,
        BeginAmxV1 {
            transaction: tx.clone(),
        },
    )
    .unwrap();
    // A second Begin for x is rejected.
    assert!(
        execute(
            &mut block,
            BeginAmxV1 {
                transaction: tx.clone(),
            }
        )
        .is_err()
    );
    // A proof certified by another dataspace's committee is rejected.
    let mut forged = proof1.clone();
    forged.record = yes(&tx, DS2);
    assert!(execute(&mut block, RelayAmxPreparedV1 { proof: forged }).is_err());
    execute(
        &mut block,
        RelayAmxPreparedV1 {
            proof: proof1.clone(),
        },
    )
    .unwrap();
    execute(&mut block, RelayAmxPreparedV1 { proof: proof2 }).unwrap();
    // Later proofs are ignored.
    execute(&mut block, RelayAmxPreparedV1 { proof: proof1 }).unwrap();
    let entry = block
        .world
        .sumeragi_amx
        .get()
        .transaction(&tx.id().unwrap())
        .cloned()
        .unwrap();
    assert_eq!(
        entry.decided.map(|decided| decided.outcome),
        Some(AmxOutcomeV1::Commit)
    );
    let witness = crate::exec_witness::drain_exec_witness();
    assert_eq!(
        amx_records(&witness.writes),
        vec![
            AmxRecordV1::Begin(tx.begin().unwrap()),
            AmxRecordV1::Decision(iroha_data_model::sumeragi_amx::AmxDecisionV1 {
                tx: tx.id().unwrap(),
                outcome: AmxOutcomeV1::Commit,
            }),
        ]
    );
}

#[test]
fn sumeragi_amx_registration_needs_genesis_or_permission() {
    let ds1 = Dataspace::new(DS1);
    let state = blank_state();
    {
        let mut block = state.block(header(2));
        let error = execute(&mut block, ds1.register()).unwrap_err();
        assert!(error.contains("CanSetParameters"), "{error}");
    }
    let mut malformed = ds1.register();
    malformed.anchor = vec![1, 2, 3];
    let mut genesis = state.block(header(1));
    assert!(execute(&mut genesis, malformed).is_err());
    assert!(genesis.require_storage_admission().is_ok());
    execute(&mut genesis, ds1.register()).unwrap();
    assert!(execute(&mut genesis, ds1.register()).is_err());
}

#[test]
fn sumeragi_amx_deadline_step_aborts_in_the_first_block_after_the_deadline() {
    let ds1 = Dataspace::new(DS1);
    let ds2 = Dataspace::new(DS2);
    let mut seeded = SumeragiAmxState::default();
    for dataspace in [&ds1, &ds2] {
        seeded
            .register_dataspace(
                dataspace.id,
                AmxForeignInstanceV1::new(
                    dataspace.instance(),
                    authenticated_genesis(dataspace.chain.genesis())
                        .map(|genesis| genesis.into_parts().0)
                        .unwrap(),
                    iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
                )
                .unwrap(),
            )
            .unwrap();
    }
    let expiring = transaction(5, 2);
    let pending = transaction(9, 3);
    seeded.begin(2, 2 * 4000, 1_000, &expiring).unwrap();
    seeded.begin(2, 2 * 4000, 1_000, &pending).unwrap();
    let state = blank_state();
    for (height, expected) in [(5, vec![]), (6, vec![expiring.id().unwrap()])] {
        let mut block = state.block(header(height));
        *block.world.sumeragi_amx.get_mut() = super::RetainedGlobalAmx::admit(
            &seeded,
            block.pipeline_ivm_prepared_cache.execution_budget(),
        )
        .unwrap();
        let _guard = crate::exec_witness::exec_witness_guard();
        crate::exec_witness::start_block();
        let count = block.advance_sumeragi_amx().unwrap();
        let decisions = expected
            .iter()
            .map(|tx| iroha_data_model::sumeragi_amx::AmxDecisionV1 {
                tx: *tx,
                outcome: AmxOutcomeV1::Abort,
            })
            .collect::<Vec<_>>();
        assert_eq!(count, decisions.len());
        assert_eq!(
            decisions
                .iter()
                .map(|decision| decision.tx)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(
            decisions
                .iter()
                .all(|decision| decision.outcome == AmxOutcomeV1::Abort)
        );
        let witness = crate::exec_witness::drain_exec_witness();
        assert_eq!(
            amx_records(&witness.writes),
            decisions
                .iter()
                .copied()
                .map(AmxRecordV1::Decision)
                .collect::<Vec<_>>()
        );
        let amx = block.world.sumeragi_amx.get();
        assert_eq!(
            amx.transaction(&expiring.id().unwrap()).is_some(),
            expected.is_empty()
        );
        assert!(amx.transaction(&pending.id().unwrap()).is_some());
    }
    // Nothing to expire leaves the cell untouched.
    let mut idle = state.block(header(3));
    *idle.world.sumeragi_amx.get_mut() = super::RetainedGlobalAmx::admit(
        &seeded,
        idle.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .unwrap();
    assert_eq!(idle.advance_sumeragi_amx().unwrap(), 0);
}

#[test]
fn sumeragi_amx_write_proofs_match_the_executor_write_root() {
    use crate::exec_witness::smt::{KvPair, compute_post_state_root};
    use iroha_data_model::sumeragi_amx::{AmxDecisionV1, AmxWriteProofV1, write_set_root};

    // The executor's write-set tree and the record proofs' tree agree, so a record written by a
    // block's execution is proven against the ordinary-write root that `R` certifies.
    let tx = transaction(9, 4);
    let records = [
        AmxRecordV1::Begin(tx.begin().unwrap()),
        AmxRecordV1::Decision(AmxDecisionV1 {
            tx: tx.id().unwrap(),
            outcome: AmxOutcomeV1::Abort,
        }),
        yes(&tx, DS1),
    ];
    let mut writes: Vec<KvPair> = (0u8..48)
        .map(|index| KvPair::new(vec![index, 7, 7], vec![index; usize::from(index) + 1]))
        .collect();
    for record in &records {
        writes.push(KvPair::new(
            record.witness_key().to_vec(),
            record.witness_value().unwrap(),
        ));
    }
    // A later write of a key wins, in both trees.
    writes.push(KvPair::new(vec![3, 7, 7], b"latest".to_vec()));
    let pairs = || {
        writes
            .iter()
            .map(|write| (write.key.as_slice(), write.value.as_slice()))
    };
    let root = compute_post_state_root(&[], &writes);
    assert_eq!(write_set_root(pairs()).unwrap(), root);
    for record in &records {
        let key = record.witness_key();
        let (path, value) = AmxWriteProofV1::from_writes(pairs(), &key).unwrap();
        assert_eq!(value, record.witness_value().unwrap());
        assert_eq!(path.root(&key, &value).unwrap(), root);
    }
}

fn refused_decode_limits() -> norito::DecodeLimits {
    norito::DecodeLimits::new(
        96,
        iroha_data_model::sumeragi_finality::MAX_RESULT_PREIMAGE_BYTES,
        usize::MAX,
        0,
        32,
    )
}

#[test]
fn amx_refusal_projection_uses_original_provenance_after_scope_retirement() {
    let dataspace = Dataspace::new(DS1);
    let bytes = dataspace.register().anchor;
    let original_bytes = bytes.clone();
    let error =
        norito::with_decode_limits_scope(refused_decode_limits(), || super::decode_anchor(&bytes))
            .unwrap_err();
    let owner = super::classified_decode_refusal(&error).expect("captured local origin");
    assert!(
        matches!(owner.resource_error(), norito::core::DecodeResourceError::TotalAllocationExceeded { attempted, limit: 0 } if attempted > 0)
    );
    norito::with_decode_limits_scope(refused_decode_limits(), || {
        assert_eq!(
            super::classified_decode_refusal(&error),
            Some(owner.clone())
        );
        let super::AmxError::Resource(original) = &error else {
            unreachable!()
        };
        assert!(!norito::core::decode_error_matches_active_limits(
            original.error()
        ));
    });
    assert_eq!(bytes, original_bytes);
    assert!(super::decode_anchor(&bytes).is_ok());
    let projected: super::NativeAmxAdmissionError = error.into();
    assert_eq!(projected, super::NativeAmxAdmissionError::Codec(owner));
}

#[test]
fn amx_caught_error_keeps_same_decoder_owner_through_transaction_and_block() {
    use crate::state::{StateStorageAdmissionError, storage_transactions::TransactionsBlockError};
    let bytes = Dataspace::new(DS1).register().anchor;
    let error =
        norito::with_decode_limits_scope(refused_decode_limits(), || super::decode_anchor(&bytes))
            .unwrap_err();
    let original = super::classified_decode_refusal(&error).unwrap();
    let expected = StateStorageAdmissionError::AmxDecode(original.clone());
    let state = blank_state();
    let mut block = state.block(header(1));
    let before = block.world.sumeragi_amx.get().clone();
    let mut transaction = block.transaction();
    norito::with_decode_limits_scope(refused_decode_limits(), || {
        let _caught = super::amx_error(&error, &mut transaction);
        assert_eq!(
            transaction.require_storage_admission(),
            Err(expected.clone())
        );
    });
    assert!(expected.release_wait().is_none());
    transaction.apply();
    assert_eq!(block.require_storage_admission(), Err(expected.clone()));
    assert_eq!(block.world.sumeragi_amx.get(), &before);
    assert!(matches!(
        block.commit_world_overlay_for_testing(),
        Err(TransactionsBlockError::LocalStateStorage(error)) if error == expected
    ));
    assert!(super::decode_anchor(&bytes).is_ok());
}

#[test]
fn amx_intrinsic_decoder_failure_cannot_latch_a_local_storage_refusal() {
    let limits = |bytes| norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, 64);
    let original = norito::with_decode_limits_scope(limits(8), || {
        norito::core::classify_decode_attempt(|| {
            norito::with_decode_limits_scope(limits(8), || {
                norito::core::reserve_decode_allocation(9)
            })
        })
    })
    .unwrap_err();
    assert_eq!(
        original.kind(),
        norito::core::DecodeAttemptErrorKind::Invalid
    );
    // Even a wrongly labelled public wrapper cannot turn the original intrinsic
    // decoder error into the executing transaction's sticky local refusal.
    let error = super::AmxError::Resource(original);
    assert!(super::classified_decode_refusal(&error).is_none());
    let state = blank_state();
    let mut block = state.block(header(1));
    let mut transaction = block.transaction();
    let _ = super::amx_error(&error, &mut transaction);
    assert!(transaction.require_storage_admission().is_ok());
    drop(transaction);
    assert!(block.require_storage_admission().is_ok());
}

#[test]
fn amx_anchor_decode_refusal_cannot_publish_even_when_instruction_error_is_caught() {
    use crate::state::{StateStorageAdmissionError, storage_transactions::TransactionsBlockError};
    use iroha_data_model::sumeragi_amx::AmxError;
    let dataspace = Dataspace::new(DS1);
    let instruction = dataspace.register();
    let original = instruction.anchor.clone();
    let expected = norito::with_decode_limits_scope(refused_decode_limits(), || {
        super::decode_anchor(&original)
    })
    .unwrap_err();
    let AmxError::Resource(resource) = expected else {
        panic!("anchor decoder lost original local category: {expected:?}")
    };
    assert_eq!(
        resource.kind(),
        norito::core::DecodeAttemptErrorKind::EnclosingLimit
    );
    let independent_owner = resource.into_local_refusal().unwrap();
    let state = blank_state();
    let mut block = state.block(header(1));
    let before = block.world.sumeragi_amx.get().clone();
    let mut transaction = block.transaction();
    let error = norito::with_decode_limits_scope(refused_decode_limits(), || {
        instruction.execute(&authority(7), &mut transaction)
    })
    .unwrap_err();
    assert!(error.to_string().contains("resource refusal"));
    let local = transaction.require_storage_admission().unwrap_err();
    let StateStorageAdmissionError::AmxDecode(actual_owner) = &local else {
        panic!("instruction lost original decoder owner: {local:?}");
    };
    assert_eq!(
        actual_owner.resource_error(),
        independent_owner.resource_error()
    );
    assert_ne!(
        actual_owner, &independent_owner,
        "equal counters from separate attempts are distinct owners"
    );
    assert!(local.release_wait().is_none());
    // Catching the inner instruction error cannot grant a successful apply or publication.
    transaction.apply();
    assert_eq!(block.require_storage_admission(), Err(local.clone()));
    assert_eq!(block.world.sumeragi_amx.get(), &before);
    assert!(
        matches!(block.commit_world_overlay_for_testing(), Err(TransactionsBlockError::LocalStateStorage(error)) if error == local)
    );
    let mut retry = state.block(header(1));
    let again = dataspace.register();
    assert_eq!(again.anchor, original);
    execute(&mut retry, again).unwrap();
    assert!(retry.require_storage_admission().is_ok());
    assert_eq!(retry.world.sumeragi_amx.get().dataspaces.len(), 1);
}

#[test]
fn amx_relay_decode_refusal_keeps_original_undecided_record_and_retries_proof() {
    use crate::state::{StateStorageAdmissionError, storage_transactions::TransactionsBlockError};
    let mut first = Dataspace::new(DS1);
    let second = Dataspace::new(DS2);
    let tx = transaction(9, 71);
    let proof = first.prove(&yes(&tx, DS1));
    let original = proof.clone();
    let mut seeded = SumeragiAmxState::default();
    for dataspace in [&first, &second] {
        seeded
            .register_dataspace(
                dataspace.id,
                AmxForeignInstanceV1::new(
                    dataspace.instance(),
                    authenticated_genesis(dataspace.chain.genesis())
                        .map(|genesis| genesis.into_parts().0)
                        .unwrap(),
                    iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
                )
                .unwrap(),
            )
            .unwrap();
    }
    seeded.begin(1, 4000, 1_000, &tx).unwrap();
    let state = blank_state();
    let mut block = state.block(header(2));
    *block.world.sumeragi_amx.get_mut() = super::RetainedGlobalAmx::admit(
        &seeded,
        block.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .unwrap();
    let mut transaction = block.transaction();
    norito::with_decode_limits_scope(refused_decode_limits(), || {
        RelayAmxPreparedV1 { proof }.execute(&authority(7), &mut transaction)
    })
    .unwrap_err();
    let error = transaction.require_storage_admission().unwrap_err();
    assert!(matches!(error, StateStorageAdmissionError::AmxDecode(_)));
    drop(transaction);
    assert_eq!(&**block.world.sumeragi_amx.get(), &seeded);
    assert!(
        matches!(block.commit_world_overlay_for_testing(), Err(TransactionsBlockError::LocalStateStorage(local)) if local == error)
    );
    let mut retry = state.block(header(2));
    *retry.world.sumeragi_amx.get_mut() = super::RetainedGlobalAmx::admit(
        &seeded,
        retry.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .unwrap();
    execute(&mut retry, RelayAmxPreparedV1 { proof: original }).unwrap();
    assert!(retry.require_storage_admission().is_ok());
    let record = retry
        .world
        .sumeragi_amx
        .get()
        .transaction(&tx.id().unwrap())
        .unwrap();
    assert!(record.decided.is_none());
    assert_eq!(record.yes.len(), 1);
}

#[test]
fn amx_registration_borrows_exact_direct_and_role_grants_under_decode_refusal() {
    use crate::{kura::Kura, query::store::LiveQueryStore, role::RoleIdWithOwner, state::World};
    use iroha_data_model::{
        Registrable,
        account::Account,
        permission::Permission,
        role::{Role, RoleId},
    };
    use iroha_executor_data_model::permission::parameter::CanSetParameters;
    use iroha_primitives::json::Json;

    let actor = authority(7);
    let dataspace = Dataspace::new(DS1);
    let required = Permission::from(CanSetParameters);
    assert_eq!(required.name(), "CanSetParameters");
    assert_eq!(required.payload().get().as_str(), "null");
    for through_role in [false, true] {
        for (name, payload, expected) in [
            (required.name(), "null", true),
            (required.name(), "\"null\"", false),
            (required.name(), "{}", false),
            (required.name(), "false", false),
            ("CanSetParametersSubstituted", "null", false),
        ] {
            let grant = Permission::new(
                name.to_owned(),
                Json::from_raw_json(payload.to_owned()).unwrap(),
            );
            assert_eq!(grant == required, expected);
            let mut world = World::with([], [Account::new(actor.clone()).build(&actor)], []);
            if through_role {
                let id: RoleId = "amx_parameters".parse().unwrap();
                let role = Role::new(id.clone(), actor.clone())
                    .add_permission(grant)
                    .build(&actor);
                world.roles.insert(id.clone(), role);
                world
                    .account_roles
                    .insert(RoleIdWithOwner::new(actor.clone(), id), ());
            } else {
                world
                    .account_permissions
                    .insert(actor.clone(), [grant].into_iter().collect());
            }
            let state = State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            let mut block = state.block(header(2));
            let instruction = dataspace.register();
            let mut transaction = block.transaction();
            let (present, usage) =
                norito::core::with_decode_limits_measured(refused_decode_limits(), || {
                    super::has_permission(&transaction.world, &actor)
                });
            assert_eq!(present, expected, "role={through_role} {name}({payload})");
            assert_eq!(usage.total_allocated_bytes(), 0);
            let error = norito::with_decode_limits_scope(refused_decode_limits(), || {
                instruction.execute(&actor, &mut transaction)
            })
            .unwrap_err();
            assert_eq!(transaction.require_storage_admission().is_err(), expected);
            if !expected {
                assert!(error.to_string().contains("CanSetParameters"));
            }
            assert!(transaction.world.sumeragi_amx.get().dataspaces.is_empty());
            drop(transaction);
            drop(block);
            if expected {
                let mut retry = state.block(header(2));
                execute(&mut retry, dataspace.register()).unwrap();
                assert_eq!(retry.world.sumeragi_amx.get().dataspaces.len(), 1);
            }
        }
    }
}

#[test]
fn amx_deadline_record_refusal_keeps_original_pending_state_and_typed_retry() {
    let mut seeded = SumeragiAmxState::default();
    for dataspace in [Dataspace::new(DS1), Dataspace::new(DS2)] {
        seeded
            .register_dataspace(
                dataspace.id,
                AmxForeignInstanceV1::new(
                    dataspace.instance(),
                    authenticated_genesis(dataspace.chain.genesis())
                        .map(|genesis| genesis.into_parts().0)
                        .unwrap(),
                    iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
                )
                .unwrap(),
            )
            .unwrap();
    }
    let first = transaction(5, 21);
    let second = transaction(5, 22);
    let pending = transaction(9, 23);
    for tx in [&first, &second, &pending] {
        seeded.begin(2, 2 * 4000, 1_000, tx).unwrap();
    }
    let state = blank_state();
    let mut block = state.block(header(6));
    *block.world.sumeragi_amx.get_mut() = super::RetainedGlobalAmx::admit(
        &seeded,
        block.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .unwrap();
    let original_pointer = block.world.sumeragi_amx.get().transactions.as_ptr();
    let original_capacity = block.world.sumeragi_amx.get().transactions.capacity();
    let expected = norito::core::DecodeResourceError::AllocationFailed { bytes: 57 };
    let mut original = Some(
        norito::core::classify_decode_attempt(|| {
            Err::<(), _>(norito::Error::AllocationFailed { bytes: 57 })
        })
        .unwrap_err(),
    );
    let _guard = crate::exec_witness::exec_witness_guard();
    crate::exec_witness::start_block();
    let budget = block.pipeline_ivm_prepared_cache.execution_budget().clone();
    let mut calls = 0;
    // Refuse the record callback after one genuine witness write. This is a typed
    // local boundary control, not a claim of physical allocator fault injection.
    let super::AmxWriteError::Record(error) = block
        .advance_sumeragi_amx_with(|record| {
            calls += 1;
            if calls == 2 {
                return Err(super::AmxError::Resource(original.take().unwrap()).into());
            }
            super::write(record, &budget)
        })
        .expect_err("unfinished witness output cannot prune the original source")
    else {
        panic!("the original codec owner was lost")
    };
    assert_eq!(
        super::classified_decode_refusal(&error).map(|owner| owner.resource_error()),
        Some(expected)
    );
    assert_eq!(&**block.world.sumeragi_amx.get(), &seeded);
    assert_eq!(
        block.world.sumeragi_amx.get().transactions.as_ptr(),
        original_pointer
    );
    assert_eq!(
        block.world.sumeragi_amx.get().transactions.capacity(),
        original_capacity
    );
    assert_eq!(block.advance_sumeragi_amx().unwrap(), 2);
    let mut actual = amx_records(&crate::exec_witness::drain_exec_witness().writes);
    actual.sort_by_key(AmxRecordV1::tx);
    let mut expected = [first.id().unwrap(), second.id().unwrap()]
        .map(|tx| {
            AmxRecordV1::Decision(iroha_data_model::sumeragi_amx::AmxDecisionV1 {
                tx,
                outcome: AmxOutcomeV1::Abort,
            })
        })
        .to_vec();
    expected.sort_by_key(AmxRecordV1::tx);
    assert_eq!(actual, expected);
    assert!(
        block
            .world
            .sumeragi_amx
            .get()
            .transaction(&first.id().unwrap())
            .is_none()
    );
    assert!(
        block
            .world
            .sumeragi_amx
            .get()
            .transaction(&second.id().unwrap())
            .is_none()
    );
    assert!(
        block
            .world
            .sumeragi_amx
            .get()
            .transaction(&pending.id().unwrap())
            .is_some()
    );
    assert_eq!(block.advance_sumeragi_amx().unwrap(), 0);
}

fn registered_coordinator() -> SumeragiAmxState {
    let mut source = SumeragiAmxState::default();
    for ds in [Dataspace::new(DS1), Dataspace::new(DS2)] {
        source
            .register_dataspace(
                ds.id,
                AmxForeignInstanceV1::new(
                    ds.instance(),
                    authenticated_genesis(ds.chain.genesis())
                        .unwrap()
                        .into_parts()
                        .0,
                    iroha_data_model::sumeragi_finality::CertifiedResultScope::NonGlobal,
                )
                .unwrap(),
            )
            .unwrap();
    }
    source
}

#[test]
fn global_amx_graph_charges_the_complete_generation_and_shares_its_lifetime() {
    use super::{RetainedGlobalAmx, native::Edit};
    use iroha_allocation::AllocationBudget;

    let mut source = registered_coordinator();
    source.begin(1, 4_000, 1_000, &transaction(9, 84)).unwrap();
    source.transactions[0]
        .yes
        .push(iroha_data_model::sumeragi_amx::AmxYesV1 {
            participant: DS1,
            effects_hash: [0x29; 32],
        });
    source.validate().unwrap();
    let pool = AllocationBudget::new(4 << 20);
    let cut = RetainedGlobalAmx::admit(&source, &pool).unwrap();
    let demand = pool.reserved_bytes();
    assert_eq!(cut.allocation_bytes(), Some(demand));
    assert_eq!(
        norito::encode_canonical(&cut).unwrap(),
        norito::encode_canonical(&source).unwrap()
    );
    assert_eq!(
        norito::json::to_json(&cut).unwrap(),
        norito::json::to_json(&source).unwrap()
    );
    let raw = norito::json::to_json(&source).unwrap();
    let mut parser = norito::json::Parser::new(&raw);
    let restored = RetainedGlobalAmx::decode_snapshot(&mut parser, &pool).unwrap();
    parser.finish_document().unwrap();
    assert_eq!(restored, cut);
    assert_eq!(pool.reserved_bytes(), 2 * demand);
    drop(restored);
    assert_eq!(&*cut, &source);
    assert!(cut.belongs_to(&pool));
    let other = AllocationBudget::new(pool.limit_bytes());
    assert!(!cut.belongs_to(&other));
    let view = cut.clone();
    assert_eq!(view.transactions.as_ptr(), cut.transactions.as_ptr());
    assert_eq!(
        view.dataspaces[1].tracker.current.committee.as_ptr(),
        cut.dataspaces[1].tracker.current.committee.as_ptr()
    );
    drop(cut);
    assert_eq!(pool.reserved_bytes(), demand);
    pool.set_limit_bytes(2 * demand - 1);
    assert!(RetainedGlobalAmx::admit(&view, &pool).is_err());
    assert_eq!(pool.reserved_bytes(), demand);
    pool.set_limit_bytes(2 * demand);
    let copy = RetainedGlobalAmx::admit(&view, &pool).unwrap();
    assert_eq!(pool.reserved_bytes(), 2 * demand);
    assert_ne!(view.transactions.as_ptr(), copy.transactions.as_ptr());
    assert_eq!(view, copy);
    assert_ne!(view, RetainedGlobalAmx::default());
    drop(copy);
    pool.set_limit_bytes(4 << 20);
    // Exercise storage projection in isolation. Authentication of the next context
    // is tested by the certified handoff tests.
    let next_context = &source.dataspaces[1].tracker.current;
    let advanced =
        RetainedGlobalAmx::project(&view, Edit::Handoff(0, next_context), &pool).unwrap();
    assert_eq!(
        advanced.dataspaces[0].tracker.previous.as_ref(),
        Some(&view.dataspaces[0].tracker.current)
    );
    assert_eq!(&advanced.dataspaces[0].tracker.current, next_context);
    assert_eq!(
        pool.reserved_bytes(),
        advanced.allocation_bytes().unwrap() + demand
    );
    drop(advanced);
    assert_eq!(&*view, &source);
    drop(view);
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn global_amx_caught_graph_refusal_preserves_reader_and_blocks_publication() {
    use crate::state::{StateStorageAdmissionError, storage_transactions::TransactionsBlockError};
    let _pin = crossbeam_epoch::pin();
    let state = blank_state();
    let registration = Dataspace::new(DS1);
    let pool = state.ivm_execution_budget();
    let mut block = state.block(header(1));
    let mut tx = block.transaction();
    let before = tx.world.sumeragi_amx.get().clone();
    let occupied = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
        .unwrap();
    assert!(
        registration
            .register()
            .execute(&authority(7), &mut tx)
            .is_err()
    );
    let local = tx.require_storage_admission().unwrap_err();
    assert!(matches!(
        &local,
        StateStorageAdmissionError::NativeAmx(super::NativeAmxAdmissionError::Admission(
            iroha_allocation::AllocationRefusal::Capacity { .. }
        ))
    ));
    assert!(local.release_wait().is_some());
    drop(occupied);
    assert_eq!(tx.world.sumeragi_amx.get(), &before);
    tx.apply();
    assert_eq!(block.require_storage_admission(), Err(local.clone()));
    assert!(matches!(
        block.commit_world_overlay_for_testing(),
        Err(TransactionsBlockError::LocalStateStorage(error)) if error == local
    ));
    let mut retry = state.block(header(1));
    execute(&mut retry, registration.register()).unwrap();
    assert_eq!(retry.world.sumeragi_amx.get().dataspaces.len(), 1);
    assert!(before.dataspaces.is_empty());
}

#[test]
fn global_amx_second_deadline_frame_refusal_discards_the_whole_batch_and_candidate() {
    use super::{AmxWriteError, NativeAmxAdmissionError, RetainedGlobalAmx, native::Edit};
    use crate::state::StateStorageAdmissionError;
    let mut source = registered_coordinator();
    for tx in [transaction(5, 85), transaction(5, 86), transaction(9, 87)] {
        source.begin(2, 8_000, 1_000, &tx).unwrap();
    }
    let _pin = crossbeam_epoch::pin();
    let state = blank_state();
    let pool = state.ivm_execution_budget();
    let original = RetainedGlobalAmx::admit(&source, &pool).unwrap();
    let mut block = state.block(header(6));
    *block.world.sumeragi_amx.get_mut() = original.clone();
    let baseline = pool.reserved_bytes();
    let pruned = RetainedGlobalAmx::project(&original, Edit::Prune(6, 24_000), &pool).unwrap();
    let mut batch = crate::exec_witness::AmxWrites::default();
    let mut expected = Vec::new();
    for entry in source
        .transactions
        .iter()
        .filter(|row| row.begin.is_due(6, 24_000))
    {
        let record = AmxRecordV1::Decision(iroha_data_model::sumeragi_amx::AmxDecisionV1 {
            tx: entry.begin.tx,
            outcome: AmxOutcomeV1::Abort,
        });
        batch.record(&record, &pool).unwrap();
        expected.push(record);
    }
    assert_eq!(expected.len(), 2);
    let demand = pool.reserved_bytes() - baseline;
    drop((batch, pruned));
    assert_eq!(pool.reserved_bytes(), baseline);
    let occupied = pool
        .try_reserve_bytes(pool.limit_bytes() - baseline - demand + 1)
        .unwrap();
    let guard = crate::exec_witness::begin_exec_witness_capture().unwrap();
    let failure = block.advance_sumeragi_amx().unwrap_err();
    let AmxWriteError::Graph(
        error @ NativeAmxAdmissionError::Admission(iroha_allocation::AllocationRefusal::Capacity {
            ..
        }),
    ) = failure
    else {
        panic!("deadline batch must keep its original capacity refusal")
    };
    assert_eq!(
        block.require_storage_admission(),
        Err(StateStorageAdmissionError::NativeAmx(error))
    );
    assert_eq!(
        block.world.sumeragi_amx.get().transactions.as_ptr(),
        original.transactions.as_ptr()
    );
    assert!(crate::exec_witness::drain_exec_witness().writes.is_empty());
    drop(guard);
    drop(occupied);
    assert_eq!(pool.reserved_bytes(), baseline);
    drop(block);
    let mut retry = state.block(header(6));
    *retry.world.sumeragi_amx.get_mut() = original;
    let _guard = crate::exec_witness::begin_exec_witness_capture().unwrap();
    assert_eq!(retry.advance_sumeragi_amx().unwrap(), 2);
    assert_eq!(
        amx_records(&crate::exec_witness::drain_exec_witness().writes),
        expected
    );
    assert_eq!(retry.world.sumeragi_amx.get().transactions.len(), 1);
}

#[test]
fn global_amx_constructor_readmits_both_shells_without_copying_immutable_graphs() {
    use super::{RetainedGlobalAmx, RetainedNativeAmx, admit_world_state};
    use iroha_allocation::AllocationBudget;
    use mv::cell::CellInitialization;
    let _pin = crossbeam_epoch::pin();
    let pool = AllocationBudget::new(1 << 28);
    let mut world = crate::state::World::try_with_execution_budget([], [], [], &pool).unwrap();
    let foreign = AllocationBudget::new(1 << 20);
    let original = RetainedGlobalAmx::admit(&registered_coordinator(), &pool).unwrap();
    world.sumeragi_amx = CellInitialization::try_reserve(&foreign)
        .unwrap()
        .initialize(original.clone(), Some(original.clone()));
    let prior = std::ptr::from_ref(world.sumeragi_amx.view().get());
    assert!(admit_world_state(&mut world, &foreign).is_err());
    let pair_bytes = CellInitialization::<RetainedGlobalAmx>::allocation_layouts()
        .into_iter()
        .chain(CellInitialization::<RetainedNativeAmx>::allocation_layouts())
        .map(|layout| layout.size())
        .sum::<usize>();
    let baseline = pool.reserved_bytes();
    pool.set_limit_bytes(baseline + pair_bytes - 1);
    assert!(admit_world_state(&mut world, &pool).is_err());
    assert_eq!(pool.reserved_bytes(), baseline);
    assert!(std::ptr::eq(world.sumeragi_amx.view().get(), prior));
    pool.set_limit_bytes(baseline + pair_bytes);
    admit_world_state(&mut world, &pool).unwrap();
    assert!(!std::ptr::eq(world.sumeragi_amx.view().get(), prior));
    assert_eq!(
        world.sumeragi_amx.view().get().dataspaces.as_ptr(),
        original.dataspaces.as_ptr()
    );
    assert_eq!(
        world
            .sumeragi_amx
            .predecessor_view()
            .get()
            .as_ref()
            .unwrap()
            .dataspaces
            .as_ptr(),
        original.dataspaces.as_ptr()
    );
}
