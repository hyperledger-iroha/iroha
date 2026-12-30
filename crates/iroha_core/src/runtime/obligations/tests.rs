//! Live escrows and AMX participations, the steps that act on them and the selections that would
//! strand them.

use std::collections::BTreeMap;

use iroha_crypto::Hash;
use iroha_data_model::{
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    escrow::{AssetEscrowKind, AssetEscrowRecord},
    isi::{
        Log,
        escrow::{CancelAssetLock, OpenAssetEscrow},
        sumeragi_amx::{
            BeginAmxV1, PrepareAmxV1, RegisterAmxDataspaceV1, RegisterAmxParticipantV1,
        },
    },
    level::Level,
    runtime::definition::RestrictionEntryV1,
    sumeragi_amx::{
        AmxBeginV1, AmxCertifiedBlockV1, AmxDecidedV1, AmxDecisionV1, AmxForeignInstanceV1,
        AmxGlobalEntryV1, AmxHandoffProofV1, AmxLegV1, AmxOutcomeV1, AmxParticipantStateV1,
        AmxPreparedV1, AmxRecordProofV1, AmxTransactionV1, AmxTransferEscrowV1, AmxTransferLegV1,
        AmxWriteProofV1, native_transfer_effects_hash,
    },
    sumeragi_finality::{
        CertifiedResultScope, authenticated_genesis, test_fixtures::NativeFinalityFixture,
    },
};
use iroha_primitives::numeric::Quantity;

use super::*;
use crate::runtime::{ReleaseCatalog, release_catalog};

fn escrow_id(seed: u8) -> EscrowId {
    EscrowId(Hash::prehashed([seed; 32]))
}

fn asset() -> AssetDefinitionId {
    iroha_config::parameters::defaults::nexus::fees::fee_asset_id()
        .parse()
        .expect("fee asset definition")
}

/// An asset lock of `seed` in `status`.
fn record(seed: u8, status: AssetEscrowStatus) -> AssetEscrowRecord {
    let seller = iroha_test_samples::ALICE_ID.clone();
    AssetEscrowRecord {
        id: escrow_id(seed),
        seller: seller.clone(),
        buyer: None,
        asset_definition: asset(),
        amount: Quantity::one(),
        custody: seller,
        status,
        kind: AssetEscrowKind::Lock,
        remaining_amount: Quantity::one(),
        release_authority: None,
        expires_at_ms: None,
        evidence_hashes: Vec::new(),
        conditions: Vec::new(),
        created_at_ms: 1,
        accepted_at_ms: None,
        payment_sent_at_ms: None,
        disputed_at_ms: None,
        closed_at_ms: None,
        resolution: None,
    }
}

fn release(seed: u8) -> InstructionBox {
    ReleaseAssetEscrow {
        escrow_id: escrow_id(seed),
    }
    .into()
}

/// A State for testing, with nothing live.
fn blank_state() -> crate::state::State {
    crate::state::State::new_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

fn first_header() -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(1).expect("height"),
        None,
        None,
        0,
        0,
    )
}

/// Published definitions with a replacement of the baseline implementation bound to `wire_id`,
/// and the closed baseline successor that rebinds `wire_id` to that replacement.
fn rebound(
    catalog: &ReleaseCatalog,
    wire_id: &str,
) -> (
    BTreeMap<DefinitionId, DefinitionDescriptorV1>,
    RootSelectionV1,
) {
    use iroha_data_model::runtime::definition::ImplementationCodeV1;

    let original = binding(&catalog.baseline, wire_id).expect("baseline binding");
    let mut replacement = catalog.definitions[&original.implementation].clone();
    let DefinitionDescriptorV1::Implementation(implementation) = &mut replacement else {
        panic!("native implementation");
    };
    implementation.code = ImplementationCodeV1::Native {
        module: "iroha.test.rebound".into(),
        reference_closure: [0x71; 32],
    };
    let id = replacement.id().expect("replacement identity");
    let mut published = catalog.definitions.clone();
    published.insert(id, replacement);
    let mut successor = catalog.baseline.clone();
    successor.active.push(id);
    successor.active.sort_unstable();
    successor
        .bindings
        .iter_mut()
        .find(|binding| binding.wire_id == wire_id)
        .expect("retained binding")
        .implementation = id;
    successor
        .check_closure(&published)
        .expect("closed replacement");
    (published, successor)
}

#[test]
fn escrow_instructions_continue_or_complete_and_openings_act_on_nothing() {
    let open: InstructionBox = OpenAssetEscrow::new(escrow_id(1), asset(), 1_u32).into();
    assert_eq!(escrow_step(&open), None, "opening custody is new work");
    let accept: InstructionBox = AcceptAssetEscrow {
        escrow_id: escrow_id(1),
    }
    .into();
    assert_eq!(escrow_step(&accept), Some((escrow_id(1), Step::Continue)));
    assert_eq!(
        escrow_step(&release(2)),
        Some((escrow_id(2), Step::Complete))
    );
    let cancel: InstructionBox = CancelControlledAssetLockV1 {
        cancel: CancelAssetLock {
            escrow_id: escrow_id(3),
            expected_remaining_amount: Quantity::one(),
        },
        waterfall: None,
    }
    .into();
    assert_eq!(escrow_step(&cancel), Some((escrow_id(3), Step::Complete)));
    let log: InstructionBox = Log::new(Level::INFO, "unrelated".into()).into();
    assert_eq!(escrow_step(&log), None);
}

#[test]
fn custody_is_live_until_paid_out_refunded_or_resolved() {
    for status in [
        AssetEscrowStatus::Open,
        AssetEscrowStatus::Accepted,
        AssetEscrowStatus::PaymentSent,
        AssetEscrowStatus::Disputed,
        AssetEscrowStatus::Locked,
    ] {
        assert!(is_live(status), "{status:?}");
    }
    for status in [
        AssetEscrowStatus::Released,
        AssetEscrowStatus::Cancelled,
        AssetEscrowStatus::Resolved,
        AssetEscrowStatus::DrawnDown,
        AssetEscrowStatus::Expired,
    ] {
        assert!(!is_live(status), "{status:?}");
    }
}

#[test]
fn admission_closure_lets_work_continue_and_completion_only_lets_it_complete() {
    for (restriction, continues, completes) in [
        (RestrictionV1::Deprecated(1), true, true),
        (RestrictionV1::AdmissionClosed(1), true, true),
        (RestrictionV1::CompletionOnly(1), false, true),
        (RestrictionV1::Disabled(1), false, false),
    ] {
        assert_eq!(Step::Continue.runs_under(restriction), continues);
        assert_eq!(Step::Complete.runs_under(restriction), completes);
    }
}

#[test]
fn only_a_live_escrow_of_the_world_is_acted_on() {
    let state = blank_state();
    {
        let mut escrows = state.world.asset_escrows.block();
        escrows.insert(escrow_id(1), record(1, AssetEscrowStatus::Locked));
        escrows.insert(escrow_id(2), record(2, AssetEscrowStatus::Released));
        escrows.commit();
    }
    let mut block = state.block(first_header());
    let stx = block.transaction();
    assert_eq!(step(&release(1), &stx.world), Some(Step::Complete));
    assert_eq!(step(&release(2), &stx.world), None, "a released escrow");
    assert_eq!(step(&release(3), &stx.world), None, "an unknown escrow");
    assert_eq!(
        LiveObligations::of(&stx.world),
        LiveObligations::with_escrows(1)
    );
}

#[test]
fn a_successor_keeps_every_live_escrow_completable() {
    let catalog = release_catalog().expect("catalog");
    let baseline = catalog.baseline.clone();
    let live = LiveObligations::with_escrows(2);
    let check = |successor: &RootSelectionV1, live: &LiveObligations| {
        stranded(&baseline, successor, &catalog.definitions, live)
    };
    assert_eq!(check(&baseline, &live), None);
    let wire_id = wire_id_of::<ReleaseAssetEscrow>().expect("registered");
    let binding = baseline
        .bindings
        .iter()
        .find(|binding| binding.wire_id == wire_id)
        .expect("the baseline binds escrow release")
        .clone();

    let mut unbound = baseline.clone();
    unbound
        .bindings
        .retain(|binding| binding.wire_id != wire_id);
    let reason = check(&unbound, &live).expect("an unbound completion strands escrows");
    assert!(reason.contains("2 live Escrow obligations"), "{reason}");
    assert!(reason.contains("is unbound"), "{reason}");

    let restricted = |restriction| {
        let mut restricted = baseline.clone();
        restricted.restrictions = vec![RestrictionEntryV1 {
            definition: binding.interface,
            restriction,
        }];
        restricted
    };
    let reason = check(&restricted(RestrictionV1::Disabled(9)), &live)
        .expect("a disabled completion strands escrows");
    assert!(reason.contains("inactive or disabled"), "{reason}");
    assert_eq!(
        check(&restricted(RestrictionV1::CompletionOnly(9)), &live),
        None,
        "completion-only still completes"
    );
    assert_eq!(
        check(
            &restricted(RestrictionV1::Disabled(9)),
            &LiveObligations::default()
        ),
        None,
        "nothing is stranded once every escrow completed"
    );
}

#[test]
fn a_completion_or_declared_callee_cannot_rebind_while_custody_is_live() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    let live = LiveObligations::with_escrows(1);
    for wire_id in [
        wire_id_of::<ReleaseAssetEscrow>().expect("escrow release"),
        wire_id_of::<Log>().expect("a declared native callee"),
    ] {
        let (published, successor) = rebound(catalog, wire_id);
        let reason = stranded(baseline, &successor, &published, &live)
            .expect("an enabled replacement has not inherited custody");
        assert!(reason.contains(wire_id), "{reason}");
        assert!(reason.contains("rebound"), "{reason}");
        assert_eq!(
            stranded(
                baseline,
                &successor,
                &published,
                &LiveObligations::default()
            ),
            None,
            "rebinding is no longer blocked after custody drains"
        );
    }
}

#[test]
fn completion_dependencies_cannot_be_disabled_or_removed_while_custody_is_live() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    let live = LiveObligations::with_escrows(1);
    for id in &catalog.baseline_definitions {
        let descriptor = &catalog.definitions[id];
        if !matches!(
            descriptor,
            DefinitionDescriptorV1::Event(_)
                | DefinitionDescriptorV1::Permission(_)
                | DefinitionDescriptorV1::Parameter(_)
                | DefinitionDescriptorV1::HostProfile(_)
        ) {
            continue;
        }
        let mut successor = baseline.clone();
        successor.restrictions.push(RestrictionEntryV1 {
            definition: *id,
            restriction: RestrictionV1::Disabled(9),
        });
        successor
            .check_closure(&catalog.definitions)
            .expect("a closed selection can restrict a dependency");
        let reason = stranded(baseline, &successor, &catalog.definitions, &live)
            .expect("completion must retain every enabled dependency");
        assert!(reason.contains(&id.to_string()), "{reason}");
    }
    for storage in &baseline.installed_storage {
        let mut successor = baseline.clone();
        successor.installed_storage.retain(|id| id != storage);
        let reason = stranded(baseline, &successor, &catalog.definitions, &live)
            .expect("completion storage remains installed");
        assert!(reason.contains(&storage.to_string()), "{reason}");
    }

    let mut successor = baseline.clone();
    successor.kernel = DefinitionId([0x72; 32]);
    assert!(stranded(baseline, &successor, &catalog.definitions, &live).is_some());
    let mut successor = baseline.clone();
    successor.commitment_profile = DefinitionId([0x74; 32]);
    assert!(
        stranded(baseline, &successor, &catalog.definitions, &live).is_some(),
        "completion retains the original proof-verification context"
    );
}

#[test]
fn an_unrelated_addition_keeps_the_original_completion_closure() {
    let catalog = release_catalog().expect("catalog");
    let change = crate::runtime::change_set::test_support::add_instruction(
        iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0x73; 32])),
        ),
        9,
    );
    let applied = change
        .apply(&catalog.baseline, &catalog.definitions)
        .expect("closed additive change");
    for live in [
        LiveObligations::with_escrows(1),
        LiveObligations::with_amx(1, 1),
    ] {
        assert_eq!(
            stranded(
                &catalog.baseline,
                &applied.selection,
                &catalog.definitions,
                &live,
            ),
            None,
            "new interfaces and implementations do not change an existing completion"
        );
    }
}

#[test]
fn what_the_predecessor_already_left_unbound_or_disabled_blocks_no_change_set() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    let live = LiveObligations::with_escrows(1);
    let log = wire_id_of::<Log>().expect("a declared native callee");
    let log_interface = binding(baseline, log).expect("baseline binding").interface;
    let mut disabled = baseline.clone();
    disabled.restrictions = vec![RestrictionEntryV1 {
        definition: log_interface,
        restriction: RestrictionV1::Disabled(5),
    }];
    assert_eq!(
        stranded(&disabled, &disabled, &catalog.definitions, &live),
        None,
        "a selection that keeps the predecessor's disabled callee strands nothing"
    );
    assert_eq!(
        stranded(&disabled, baseline, &catalog.definitions, &live),
        None,
        "lifting the restriction restores the same code"
    );
    let (published, rebound_log) = rebound(catalog, log);
    let reason = stranded(&disabled, &rebound_log, &published, &live)
        .expect("a disabled callee still cannot be rebound to new code");
    assert!(reason.contains("rebound"), "{reason}");

    let release = wire_id_of::<ReleaseAssetEscrow>().expect("escrow release");
    let mut unbound = baseline.clone();
    unbound
        .bindings
        .retain(|binding| binding.wire_id != release);
    assert_eq!(
        stranded(&unbound, &unbound, &catalog.definitions, &live),
        None,
        "a completion the predecessor left unbound blocks no change set"
    );
    let reason = stranded(&unbound, baseline, &catalog.definitions, &live)
        .expect("binding a completion again would be new settlement authority");
    assert!(
        reason.contains("is bound without a captured completion capability"),
        "{reason}"
    );
}

/// The dataspace whose native participant the AMX tests install.
const PARTICIPANT: DataSpaceId = DataSpaceId::new(42);
/// The other dataspace of every AMX transaction the tests begin.
const PEER: DataSpaceId = DataSpaceId::new(41);

/// Identity of the AMX transaction of `seed`.
fn tx(seed: u8) -> [u8; 32] {
    [seed; 32]
}

/// The global chain's entry of the transaction of `seed` between `PEER` and `PARTICIPANT`,
/// decided with `outcome` if one is given.
fn global_entry(seed: u8, outcome: Option<AmxOutcomeV1>) -> AmxGlobalEntryV1 {
    AmxGlobalEntryV1 {
        begin: AmxBeginV1 {
            tx: tx(seed),
            participants: vec![PEER, PARTICIPANT],
            deadline: 10,
            expires_at_ms: 1_000,
        },
        begun_at: 1,
        begun_time_ms: 1,
        original_cadence_ms: 100,
        yes: Vec::new(),
        decided: outcome.map(|outcome| AmxDecidedV1 {
            outcome,
            height: 2,
            time_ms: 2,
        }),
    }
}

/// Coordinator state holding `entries`, ascending by transaction.
fn coordinator(entries: Vec<AmxGlobalEntryV1>) -> SumeragiAmxState {
    SumeragiAmxState {
        dataspaces: Vec::new(),
        transactions: entries,
    }
}

/// A certified block that is never verified: classification reads only the instruction.
fn certified_block() -> AmxCertifiedBlockV1 {
    AmxCertifiedBlockV1 {
        consensus_header: vec![1],
        commit_qc: vec![2],
        result_preimage: vec![3],
    }
}

fn proof(record: AmxRecordV1) -> AmxRecordProofV1 {
    AmxRecordProofV1 {
        block: certified_block(),
        record,
        write: AmxWriteProofV1 {
            present: [0; 32],
            siblings: Vec::new(),
        },
    }
}

fn prepared(seed: u8) -> AmxRecordV1 {
    AmxRecordV1::Prepared(AmxPreparedV1 {
        tx: tx(seed),
        participant: PARTICIPANT,
        vote: AmxVoteV1::No,
    })
}

fn decision(seed: u8) -> AmxRecordV1 {
    AmxRecordV1::Decision(AmxDecisionV1 {
        tx: tx(seed),
        outcome: AmxOutcomeV1::Commit,
    })
}

fn relay_prepared(seed: u8) -> InstructionBox {
    RelayAmxPreparedV1 {
        proof: proof(prepared(seed)),
    }
    .into()
}

fn expire(seed: u8) -> InstructionBox {
    ExpireAmxV1 { tx: tx(seed) }.into()
}

fn handoff(dataspace: DataSpaceId) -> InstructionBox {
    RelayAmxHandoffV1 {
        dataspace,
        proof: AmxHandoffProofV1 {
            block: certified_block(),
        },
    }
    .into()
}

fn settle(dataspace: DataSpaceId, seed: u8) -> InstructionBox {
    SettleAmxV1 {
        dataspace,
        decision: proof(decision(seed)),
    }
    .into()
}

fn global_handoff(dataspace: DataSpaceId) -> InstructionBox {
    RelayGlobalAmxHandoffV1 {
        dataspace,
        proof: AmxHandoffProofV1 {
            block: certified_block(),
        },
    }
    .into()
}

fn transaction() -> AmxTransactionV1 {
    AmxTransactionV1 {
        legs: [PEER, PARTICIPANT]
            .into_iter()
            .map(|dataspace| AmxLegV1 {
                dataspace,
                payload: vec![7],
            })
            .collect(),
        deadline: 10,
        expires_at_ms: 1_000,
        nonce: [9; 32],
    }
}

/// Every AMX instruction that starts new work.
fn new_amx_work() -> [InstructionBox; 4] {
    [
        BeginAmxV1 {
            transaction: transaction(),
        }
        .into(),
        PrepareAmxV1 {
            dataspace: PARTICIPANT,
            transaction: transaction(),
            begin: proof(AmxRecordV1::Begin(AmxBeginV1 {
                tx: tx(1),
                participants: vec![PEER, PARTICIPANT],
                deadline: 10,
                expires_at_ms: 1_000,
            })),
        }
        .into(),
        RegisterAmxDataspaceV1 {
            dataspace: PEER,
            instance: [4; 32],
            anchor: vec![5],
        }
        .into(),
        RegisterAmxParticipantV1 {
            dataspace: PARTICIPANT,
            global_chain_id: "amx-obligations".into(),
            global_genesis: vec![6],
            global_successor: vec![7],
        }
        .into(),
    ]
}

/// The native participant `PARTICIPANT` of a genuine signed global genesis, holding one escrow of
/// a `Yes` vote per `(seed, settled)`, seeds ascending.
fn native_participant(escrows: &[(u8, Option<AmxOutcomeV1>)]) -> NativeAmxParticipantStateV1 {
    let fixture = NativeFinalityFixture::start("amx-obligations");
    let epoch = authenticated_genesis(fixture.genesis())
        .expect("signed genesis")
        .into_parts()
        .0;
    let global = AmxForeignInstanceV1::new(
        fixture.verifier().instance().0,
        epoch,
        CertifiedResultScope::TairaGlobal,
    )
    .expect("global tracker");
    let begun_at = global.current.authorization.first_height;
    let genesis = fixture.genesis().encode_wire().expect("genesis wire");
    let custody = iroha_test_samples::CARPENTER_ID.clone();
    let leg = AmxTransferLegV1 {
        source: AssetId::with_scope(
            asset(),
            iroha_test_samples::ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(PARTICIPANT),
        ),
        destination: iroha_test_samples::BOB_ID.clone(),
        retail_assessment: None,
        amount: Quantity::one(),
    };
    let effects_hash = native_transfer_effects_hash(&leg).expect("effects of the leg");
    let mut state = NativeAmxParticipantStateV1 {
        global_genesis: genesis.clone(),
        global_successor: genesis,
        global_chain_label: b"amx-obligations".to_vec(),
        participant: AmxParticipantStateV1::new(PARTICIPANT, global),
        custody: custody.clone(),
        escrows: Vec::new(),
    };
    for &(seed, settled) in escrows {
        state.participant.prepared.push(AmxPreparedEntryV1 {
            tx: tx(seed),
            begun_at,
            begun_time_ms: 1,
            deadline: begun_at + 10,
            expires_at_ms: 1_000,
            vote: AmxVoteV1::Yes(effects_hash),
            settled,
        });
        state.escrows.push(AmxTransferEscrowV1 {
            tx: tx(seed),
            effects_hash,
            leg: leg.clone(),
            custody: custody.clone(),
            settled,
        });
    }
    state
}

#[test]
fn native_amx_activation_retries_local_refusal_before_lapsing_an_actual_gap() {
    use crate::runtime::{
        activate_additions_for_testing,
        catalog::additions::NATIVE_AMX_CAPTURE,
        change_set::{activate_due, lapse_reason, record_attestation, test_support},
        native_amx_capture,
    };
    use crate::sumeragi::amx::{NativeAmxAdmissionError, RetainedNativeAmx};
    use iroha_data_model::runtime::lifecycle::{
        ChangeSetRecordV1, ChangeSetStatusV1, ChangeSetV1, RestrictionKindV1, RootScopeV1,
        SelectionTransitionV1, SupportAttestationV1,
    };
    let state = blank_state();
    activate_additions_for_testing(&state.world, NATIVE_AMX_CAPTURE.module).unwrap();
    let mut block = state.block(first_header());
    let mut stx = block.transaction();
    let source = native_participant(&[(3, None)]);
    let budget = stx.pipeline_ivm_prepared_cache.execution_budget().clone();
    native_amx_capture::prepare_yes(&mut stx, &source, tx(3))
        .unwrap()
        .publish(&mut stx.world);
    *stx.world.sumeragi_amx_participant.get_mut() =
        RetainedNativeAmx::admit(&source, &budget).unwrap();

    let original = stx.world.runtime_selection.canonical().clone();
    let mut after = original.clone();
    let definition = binding(&original, SettleAmxV1::WIRE_ID).unwrap().interface;
    after.restrictions.push(RestrictionEntryV1 {
        definition,
        restriction: RestrictionV1::Disabled(150),
    });
    after
        .restrictions
        .sort_unstable_by_key(|row| row.definition);
    let change = ChangeSetV1 {
        network: stx.network_id,
        root: RootScopeV1::Universal,
        predecessor: original.id().unwrap(),
        successor: after.id().unwrap(),
        effective_height: 150,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::Restrict {
            definition,
            restriction: RestrictionKindV1::Disabled,
        }],
        qualification: [0x35; 32],
    };
    let id = change.id().unwrap();
    let mut scheduled = ChangeSetRecordV1 {
        support_window_blocks: std::num::NonZeroU64::MIN,
        change_set: change.clone(),
        status: ChangeSetStatusV1::Scheduled,
        proposed_ms: 0,
        approved_height: 100,
        approved_ms: 0,
        notice: test_support::short_policy(2).disable,
        attestations: Vec::new(),
    };
    let mut committee = Vec::new();
    for pair in test_support::support_validators() {
        let validator = pair.public_key().clone();
        committee.push(validator.clone());
        let signed = SupportAttestationV1 {
            network: change.network,
            root: change.root,
            change_set: id,
            predecessor: change.predecessor,
            successor: change.successor,
            tested_checkpoint: 90,
            valid_from: 100,
            valid_until: 1_000,
            release: [0x44; 32],
            validator,
        }
        .sign(pair.private_key())
        .unwrap();
        record_attestation(&mut scheduled, signed);
    }
    stx.world.runtime_change_sets.insert(id, scheduled.clone());
    let limit = budget.limit_bytes();
    budget.set_limit_bytes(budget.reserved_bytes());
    assert_eq!(lapse_reason(&stx.world, id, 150, 10_000, &committee), None);
    let result = activate_due(&mut stx.world, 150, 10_000, &committee);
    budget.set_limit_bytes(limit);
    let Err(crate::state::StateStorageAdmissionError::NativeAmx(
        NativeAmxAdmissionError::Admission(iroha_allocation::AllocationRefusal::Capacity {
            release,
            ..
        }),
    )) = result
    else {
        panic!("a local refusal must stop the change before lapse")
    };
    assert!(budget.is_source_of(&release));
    assert_eq!(stx.world.runtime_change_sets.get(&id), Some(&scheduled));
    assert_eq!(stx.world.runtime_selection.canonical(), &original);
    let gap = lapse_reason(&stx.world, id, 150, 10_000, &committee).unwrap();
    assert!(gap.contains("disabled"), "{gap}");
    activate_due(&mut stx.world, 150, 10_000, &committee).unwrap();
    assert_eq!(
        stx.world.runtime_change_sets.get(&id).unwrap().status,
        ChangeSetStatusV1::Lapsed(150)
    );
    assert_eq!(stx.world.runtime_selection.canonical(), &original);
    native_amx_capture::validate_persistence(&*stx.world).unwrap();
}

#[test]
fn native_amx_retirement_uses_borrowed_original_pins_and_defers_local_refusal() {
    use crate::runtime::{
        activate_additions_for_testing, catalog::additions::NATIVE_AMX_CAPTURE,
        change_set::PublishedDefinitions, execution::with_native_obligation, native_amx_capture,
    };
    use crate::sumeragi::amx::{NativeAmxAdmissionError, RetainedNativeAmx};
    let state = blank_state();
    activate_additions_for_testing(&state.world, NATIVE_AMX_CAPTURE.module).unwrap();
    let mut block = state.block(first_header());
    let mut stx = block.transaction();
    let source = native_participant(&[(3, None), (4, None)]);
    let budget = stx.pipeline_ivm_prepared_cache.execution_budget().clone();
    for seed in [3, 4] {
        native_amx_capture::prepare_yes(&mut stx, &source, tx(seed))
            .unwrap()
            .publish(&mut stx.world);
    }
    *stx.world.sumeragi_amx_participant.get_mut() =
        RetainedNativeAmx::admit(&source, &budget).unwrap();
    assert_eq!(stx.world.runtime_amx_captures.iter().count(), 2);
    let expected = LiveObligations::of(&stx.world)
        .required_definitions(
            stx.world.runtime_selection.canonical(),
            &PublishedDefinitions(&stx.world.runtime_definitions),
        )
        .unwrap();
    assert!(!expected.is_empty());
    let before = budget.reserved_bytes();
    let limit = budget.limit_bytes();
    budget.set_limit_bytes(before);
    let refused = LiveObligations::for_retirement(&stx.world, 0).unwrap_err();
    budget.set_limit_bytes(limit);
    let crate::state::StateStorageAdmissionError::NativeAmx(NativeAmxAdmissionError::Admission(
        iroha_allocation::AllocationRefusal::Capacity { release, .. },
    )) = refused
    else {
        panic!("retirement must preserve original pool refusal")
    };
    assert!(budget.is_source_of(&release));
    assert_eq!(budget.reserved_bytes(), before);
    let (other, pins) = LiveObligations::for_retirement(&stx.world, 0).unwrap();
    assert!(other.is_empty());
    assert_eq!(pins, expected);
    assert_eq!(budget.reserved_bytes(), before);

    with_native_obligation(&mut stx, &settle(PARTICIPANT, 3), |tx| {
        assert!(tx.native_execution.is_some());
        assert!(budget.reserved_bytes() > before);
        Ok(())
    })
    .unwrap();
    assert!(stx.native_execution.is_none());
    assert_eq!(budget.reserved_bytes(), before);
    let missing = *stx.world.runtime_amx_captures.iter().next().unwrap().0;
    stx.world.runtime_amx_captures.remove(missing);
    let (conservative, pins) = LiveObligations::for_retirement(&stx.world, 0).unwrap();
    assert!(pins.is_empty());
    assert_eq!(conservative, LiveObligations::with_amx(0, 2));
}

#[test]
fn amx_instructions_complete_live_participations_and_new_work_acts_on_nothing() {
    for work in new_amx_work() {
        assert_eq!(
            amx_step(&work),
            None,
            "registering, beginning and preparing"
        );
    }
    let complete = |participation| Some((participation, Step::Complete));
    assert_eq!(
        amx_step(&relay_prepared(1)),
        complete(AmxParticipation::Decision(tx(1)))
    );
    assert_eq!(
        amx_step(&expire(2)),
        complete(AmxParticipation::Decision(tx(2)))
    );
    assert_eq!(
        amx_step(&handoff(PEER)),
        complete(AmxParticipation::DecisionsOf(PEER))
    );
    assert_eq!(
        amx_step(&settle(PARTICIPANT, 3)),
        complete(AmxParticipation::Settlement {
            dataspace: PARTICIPANT,
            tx: tx(3),
        })
    );
    assert_eq!(
        amx_step(&global_handoff(PARTICIPANT)),
        complete(AmxParticipation::SettlementsOf(PARTICIPANT))
    );
    let misdirected_relay: InstructionBox = RelayAmxPreparedV1 {
        proof: proof(decision(1)),
    }
    .into();
    assert_eq!(amx_step(&misdirected_relay), None, "a relay carries a vote");
    let misdirected_settle: InstructionBox = SettleAmxV1 {
        dataspace: PARTICIPANT,
        decision: proof(prepared(1)),
    }
    .into();
    assert_eq!(
        amx_step(&misdirected_settle),
        None,
        "a settlement carries a decision"
    );
    assert_eq!(escrow_step(&settle(PARTICIPANT, 3)), None);
    assert_eq!(amx_step(&release(1)), None);
    for wire_id in AMX_DECISION_COMPLETIONS
        .into_iter()
        .chain(AMX_SETTLEMENT_COMPLETIONS)
    {
        assert!(
            binding(&release_catalog().expect("catalog").baseline, wire_id).is_some(),
            "the baseline binds {wire_id}"
        );
    }
    assert_eq!(wire_id_of::<SettleAmxV1>(), Some(SettleAmxV1::WIRE_ID));
}

#[test]
fn amx_participations_are_live_until_decided_or_settled() {
    let coordinator = coordinator(vec![
        global_entry(1, None),
        global_entry(2, Some(AmxOutcomeV1::Commit)),
    ]);
    let mut native = native_participant(&[(3, None), (4, Some(AmxOutcomeV1::Abort))]);
    let no = AmxPreparedEntryV1 {
        tx: tx(5),
        vote: AmxVoteV1::No,
        settled: None,
        ..native.participant.prepared[0]
    };
    native.participant.prepared.push(no);
    let live = |participation: AmxParticipation| participation.is_live(&coordinator, Some(&native));
    assert!(live(AmxParticipation::Decision(tx(1))), "undecided");
    assert!(!live(AmxParticipation::Decision(tx(2))), "decided");
    assert!(!live(AmxParticipation::Decision(tx(9))), "unknown");
    assert!(live(AmxParticipation::DecisionsOf(PARTICIPANT)));
    assert!(
        !live(AmxParticipation::DecisionsOf(DataSpaceId::new(77))),
        "takes part in nothing undecided"
    );
    let settlement = |seed| AmxParticipation::Settlement {
        dataspace: PARTICIPANT,
        tx: tx(seed),
    };
    assert!(live(settlement(3)), "unsettled");
    assert!(!live(settlement(4)), "settled");
    assert!(!live(settlement(5)), "a No vote escrows nothing");
    assert!(!live(settlement(9)), "never prepared");
    assert!(
        !live(AmxParticipation::Settlement {
            dataspace: PEER,
            tx: tx(3),
        }),
        "another participant's"
    );
    assert!(live(AmxParticipation::SettlementsOf(PARTICIPANT)));
    assert!(!live(AmxParticipation::SettlementsOf(PEER)));
    assert!(
        !AmxParticipation::SettlementsOf(PARTICIPANT).is_live(&coordinator, None),
        "no participant is installed"
    );
    assert_eq!(
        LiveObligations::amx(&coordinator, Some(&native)),
        LiveObligations::with_amx(1, 1)
    );

    native.escrows[0].settled = Some(AmxOutcomeV1::Commit);
    native.participant.prepared[0].settled = Some(AmxOutcomeV1::Commit);
    assert!(
        !AmxParticipation::SettlementsOf(PARTICIPANT).is_live(&coordinator, Some(&native)),
        "every escrow is settled"
    );
    assert_eq!(
        LiveObligations::amx(&SumeragiAmxState::default(), Some(&native)),
        LiveObligations::default()
    );
}

#[test]
fn only_a_live_amx_participation_of_the_world_is_acted_on() {
    let state = blank_state();
    let mut block = state.block(first_header());
    let mut stx = block.transaction();
    assert_eq!(LiveObligations::of(&stx.world), LiveObligations::default());
    assert_eq!(step(&expire(1), &stx.world), None, "nothing is begun");
    assert_eq!(
        step(&settle(PARTICIPANT, 3), &stx.world),
        None,
        "no participant is installed"
    );

    let source = coordinator(vec![
        global_entry(1, None),
        global_entry(2, Some(AmxOutcomeV1::Abort)),
    ]);
    *stx.world.sumeragi_amx.get_mut() = crate::sumeragi::amx::RetainedGlobalAmx::admit(
        &source,
        stx.pipeline_ivm_prepared_cache.execution_budget(),
    )
    .unwrap();
    let native = native_participant(&[(3, None), (4, Some(AmxOutcomeV1::Commit))]);
    *stx.world.sumeragi_amx_participant.get_mut() = crate::sumeragi::amx::RetainedNativeAmx::admit(
        &native,
        &iroha_allocation::AllocationBudget::new(64 << 20),
    )
    .expect("a valid participant");

    for completion in [
        relay_prepared(1),
        expire(1),
        handoff(PARTICIPANT),
        settle(PARTICIPANT, 3),
        global_handoff(PARTICIPANT),
    ] {
        assert_eq!(step(&completion, &stx.world), Some(Step::Complete));
    }
    assert_eq!(step(&expire(2), &stx.world), None, "a decided transaction");
    assert_eq!(
        step(&settle(PARTICIPANT, 4), &stx.world),
        None,
        "a settled escrow"
    );
    assert_eq!(
        step(&settle(PEER, 3), &stx.world),
        None,
        "another participant's escrow"
    );
    for work in new_amx_work() {
        assert_eq!(step(&work, &stx.world), None, "new work");
    }
    assert_eq!(
        LiveObligations::of(&stx.world),
        LiveObligations::with_amx(1, 1)
    );
}

#[test]
fn a_successor_keeps_every_live_amx_participation_completable() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    let check = |successor: &RootSelectionV1, live: &LiveObligations| {
        stranded(baseline, successor, &catalog.definitions, live)
    };
    let deciding = LiveObligations::with_amx(3, 0);
    let settling = LiveObligations::with_amx(0, 2);
    assert_eq!(check(baseline, &LiveObligations::with_amx(3, 2)), None);

    let mut unbound = baseline.clone();
    unbound
        .bindings
        .retain(|binding| binding.wire_id != SettleAmxV1::WIRE_ID);
    let reason = check(&unbound, &settling).expect("an unbound settlement strands escrows");
    assert!(
        reason.contains("2 live AmxParticipation obligations awaiting settlement"),
        "{reason}"
    );
    assert!(reason.contains("is unbound"), "{reason}");

    let restricted = |wire_id: &str, restriction| {
        let mut restricted = baseline.clone();
        restricted.restrictions = vec![RestrictionEntryV1 {
            definition: binding(baseline, wire_id)
                .expect("baseline binding")
                .interface,
            restriction,
        }];
        restricted
    };
    for wire_id in AMX_SETTLEMENT_COMPLETIONS {
        let reason = check(&restricted(wire_id, RestrictionV1::Disabled(9)), &settling)
            .expect("a disabled settlement step strands escrows");
        assert!(reason.contains("inactive or disabled"), "{reason}");
        assert_eq!(
            check(
                &restricted(wire_id, RestrictionV1::CompletionOnly(9)),
                &settling
            ),
            None,
            "completion-only still settles"
        );
    }
    for wire_id in AMX_DECISION_COMPLETIONS {
        let reason = check(&restricted(wire_id, RestrictionV1::Disabled(9)), &deciding)
            .expect("a disabled decision step strands undecided transactions");
        assert!(
            reason.contains("3 live AmxParticipation obligations awaiting a decision"),
            "{reason}"
        );
    }
    assert_eq!(
        check(
            &restricted(SettleAmxV1::WIRE_ID, RestrictionV1::Disabled(9)),
            &LiveObligations::default()
        ),
        None,
        "nothing is stranded once every participation completed"
    );
}

#[test]
fn an_amx_completion_cannot_rebind_while_participations_are_live() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    for (wire_id, live) in [
        (SettleAmxV1::WIRE_ID, LiveObligations::with_amx(0, 1)),
        (RelayAmxPreparedV1::WIRE_ID, LiveObligations::with_amx(1, 0)),
    ] {
        let (published, successor) = rebound(catalog, wire_id);
        let reason = stranded(baseline, &successor, &published, &live)
            .expect("an enabled replacement has not inherited the participation");
        assert!(reason.contains(wire_id), "{reason}");
        assert!(reason.contains("rebound"), "{reason}");
        assert_eq!(
            stranded(
                baseline,
                &successor,
                &published,
                &LiveObligations::default()
            ),
            None,
            "rebinding is no longer blocked once participations complete"
        );
    }
}

#[test]
fn a_change_cannot_strand_stock_stakes_or_claims() {
    let mut world = crate::state::World::default();
    crate::runtime::stock_replay::install_for_test(&mut world);
    let selection = world.runtime_selection.view().get().clone();
    let catalog = release_catalog().expect("catalog");
    let check = |successor: &RootSelectionV1, live: &LiveObligations| {
        stranded(&selection, successor, &catalog.definitions, live)
    };
    let (races, claims) = (
        LiveObligations::with_stock(2, 0),
        LiveObligations::with_stock(0, 1),
    );
    assert!(!races.is_empty() && !claims.is_empty());
    assert_eq!(check(&selection, &races), None);
    let wires = stock_race_completions();
    assert_eq!(wires.len(), 9);
    for wire in wires {
        let bound = binding(&selection, wire).expect("a selected Stock operation");
        let restricted = |restriction| {
            let mut next = selection.clone();
            next.restrictions = vec![RestrictionEntryV1 {
                definition: bound.interface,
                restriction,
            }];
            next
        };
        let disabled = restricted(RestrictionV1::Disabled(9));
        let reason = check(&disabled, &races).expect("a live race needs every operation");
        assert!(reason.contains("2 live Escrow obligations held by Stock races"));
        // The closure of a claim is wider than its own operation. It keeps every
        // interface that the native bundle of the claim declares.
        if stock_claim_completions().contains(&wire) {
            let reason = check(&disabled, &claims).expect("an award needs its claim");
            assert!(reason.contains("1 live Escrow obligations"), "{reason}");
        }
        assert_eq!(check(&disabled, &LiveObligations::default()), None);
        assert_eq!(
            check(&restricted(RestrictionV1::CompletionOnly(9)), &races),
            None
        );
    }
}

#[test]
fn amx_completions_are_native_and_retain_no_host_profile() {
    let catalog = release_catalog().expect("catalog");
    let baseline = &catalog.baseline;
    let host_profile = baseline
        .active
        .iter()
        .copied()
        .find(|id| {
            matches!(
                catalog.definitions[id],
                DefinitionDescriptorV1::HostProfile(_)
            )
        })
        .expect("the baseline admits a host profile");
    let mut successor = baseline.clone();
    successor.restrictions = vec![RestrictionEntryV1 {
        definition: host_profile,
        restriction: RestrictionV1::Disabled(9),
    }];
    assert_eq!(
        stranded(
            baseline,
            &successor,
            &catalog.definitions,
            &LiveObligations::with_amx(1, 1)
        ),
        None,
        "AMX completions invoke no contract"
    );
    let reason = stranded(
        baseline,
        &successor,
        &catalog.definitions,
        &LiveObligations::with_escrows(1),
    )
    .expect("controlled locks invoke contracts");
    assert!(reason.contains(&host_profile.to_string()), "{reason}");
}

#[test]
fn live_obligations_are_empty_only_without_any_class() {
    assert!(LiveObligations::default().is_empty());
    for live in [
        LiveObligations::with_escrows(1),
        LiveObligations::with_amx(1, 0),
        LiveObligations::with_amx(0, 1),
    ] {
        assert!(!live.is_empty(), "{live:?}");
    }
}

mod authority {
    //! Selected authority obligations retain their original completion closure.
    use super::*;
    use crate::runtime::release_catalog;
    fn blank_state() -> crate::state::State {
        crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        )
    }
    fn first_header() -> iroha_data_model::block::BlockHeader {
        iroha_data_model::block::BlockHeader::new(
            std::num::NonZeroU64::new(1).expect("height"),
            None,
            None,
            0,
            0,
        )
    }
    #[test]
    fn hosted_authority_attempts_keep_their_closure_and_finish_under_completion_only() {
        use crate::state::{GovernanceProposalStatus, StateReadOnly, WorldReadOnly};
        use iroha_data_model::isi::sorafs_authority::{
            CreateSorafsAuthorityParliamentAttemptV1, ProposeSorafsAuthorityGovernanceV1,
            SorafsAuthorityActionV1, SorafsAuthorityProposalV1, SorafsOperatingAuthorityV1,
        };
        let state = blank_state();
        let mut block = state.block(first_header());
        let mut tx = block.transaction();
        let change = crate::runtime::draft_addition(
            &tx.world,
            *tx.network_id(),
            "iroha.sorafs.authority_governance.v1",
            1,
            [0x41; 32],
        )
        .unwrap();
        let applied = change
            .apply(
                tx.world.runtime_selection(),
                &crate::runtime::change_set::PublishedDefinitions(tx.world.runtime_definitions()),
            )
            .unwrap();
        for (id, descriptor) in applied.published {
            tx.world.runtime_definitions.insert(id, descriptor);
        }
        *tx.world.runtime_selection.get_mut() = applied.selection;
        let proposal = SorafsAuthorityProposalV1 {
            grid: iroha_data_model::isi::sorafs_authority::SorafsAuthorityTermGridV1 {
                epoch_length_blocks: 100,
            },
            term: 1,
            network: *tx.network_id(),
            root: iroha_data_model::runtime::lifecycle::RootScopeV1::Universal,
            account: iroha_test_samples::ALICE_ID.clone(),
            authority: SorafsOperatingAuthorityV1::SetReservePolicy,
            action: SorafsAuthorityActionV1::Grant,
            expected_revision: 0,
            completion_policy: None,
        };
        let submit: InstructionBox = ProposeSorafsAuthorityGovernanceV1 {
            proposal: proposal.clone(),
        }
        .into();
        let create: InstructionBox = CreateSorafsAuthorityParliamentAttemptV1 {
            proposal: proposal.clone(),
            attempt_sequence: 0,
        }
        .into();
        assert_eq!(step(&submit, &tx.world), None);
        assert_eq!(step(&create, &tx.world), None);
        let record =
            crate::smartcontracts::isi::sorafs_authority::SorafsAuthorityProposalRecordV1 {
                deadline_closure: None,
                proposer: proposal.account.clone(),
                proposal: proposal.clone(),
                created_height: 1,
                status: GovernanceProposalStatus::Proposed,
            };
        tx.world
            .sorafs_authority_proposals
            .insert(proposal.fingerprint(), record.clone());
        for instruction in [&submit, &create] {
            assert_eq!(step(instruction, &tx.world), Some(Step::Complete));
            assert!(
                step(instruction, &tx.world)
                    .unwrap()
                    .runs_under(RestrictionV1::CompletionOnly(2))
            );
        }
        let live = LiveObligations::of(&tx.world);
        assert!(!live.is_empty());
        let before = tx.world.runtime_selection().clone();
        let published =
            crate::runtime::change_set::PublishedDefinitions(tx.world.runtime_definitions());
        for wire in [
            "iroha.sorafs.authority.propose.v1",
            "iroha.sorafs.authority.attempt.create.v1",
            "iroha.governance.parliament.transition.submit.v1",
        ] {
            let mut after = before.clone();
            after.bindings.retain(|binding| binding.wire_id != wire);
            assert!(
                stranded(&before, &after, &published, &live).is_some(),
                "{wire}"
            );
        }
        let mut after = before.clone();
        after.services_profile = release_catalog().unwrap().baseline.services_profile;
        assert!(stranded(&before, &after, &published, &live).is_some());
        let mut terminal = record;
        terminal.status = GovernanceProposalStatus::Rejected;
        tx.world
            .sorafs_authority_proposals
            .insert(proposal.fingerprint(), terminal);
        assert!(LiveObligations::of(&tx.world).is_empty());
        assert_eq!(
            step(&create, &tx.world),
            None,
            "retry after rejection is new work"
        );
    }
}

#[test]
fn captured_game_work_blocks_executor_replacement_and_stranding_until_completion() {
    use iroha_data_model::runtime::obligation::CompletionCaptureV1;
    let catalog = release_catalog().unwrap();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::prehashed([0x47; 32])),
    );
    let selected = catalog
        .activation(
            crate::runtime::catalog::additions::NATIVE_GAME_CAPTURE.module,
            &catalog.baseline,
            &catalog.definitions,
            network,
            50,
            [1; 32],
        )
        .unwrap()
        .apply(&catalog.baseline, &catalog.definitions)
        .unwrap()
        .selection;
    let mut capture = CompletionCaptureV1::capture(
        &selected,
        &catalog.definitions,
        &["iroha.game_partition.acknowledge_import.v1".to_owned()],
        50,
    )
    .unwrap();
    capture.host_profiles.clear();
    let owner = capture.terminal[0].implementation;
    let live = LiveObligations {
        captured_game: vec![(capture, 1)],
        ..LiveObligations::default()
    };
    assert!(
        !live.is_empty(),
        "executor replacement must retain pending game work"
    );
    assert_eq!(
        stranded(&selected, &selected, &catalog.definitions, &live),
        None
    );
    let mut disabled = selected.clone();
    disabled.restrictions.push(RestrictionEntryV1 {
        definition: owner,
        restriction: RestrictionV1::Disabled(60),
    });
    disabled.restrictions.sort_by_key(|entry| entry.definition);
    let rejection = stranded(&selected, &disabled, &catalog.definitions, &live)
        .expect("the exact native acknowledgement implementation remains owed");
    assert!(
        rejection.contains("pending native game transfers"),
        "{rejection}"
    );
    let completed = LiveObligations::default();
    assert!(completed.is_empty());
    assert_eq!(
        stranded(&selected, &disabled, &catalog.definitions, &completed),
        None
    );
}

mod atomic_settlement {
    //! Registered atomic private settlement bundles: Finalize and Abort complete them, so they
    //! run under closed admission and completion-only, and a successor keeps both executable.
    use super::*;
    use crate::privacy_engines::atomic_private_settlement::test_fixtures::aps_sidecar_material_fixture_v1;
    use iroha_data_model::nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, AtomicPrivateSettlementV1,
        PrivateSettlementAbortReasonV1, PrivateSettlementAuthorityCatalogV1,
        PrivateSettlementCommitBundleV1,
    };

    fn carriers(manifest: &AtomicPrivateSettlementV1) -> [InstructionBox; 2] {
        [
            FinalizeAtomicPrivateSettlementV1::new(PrivateSettlementCommitBundleV1 {
                version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                manifest: manifest.clone(),
                authority_catalog: PrivateSettlementAuthorityCatalogV1 {
                    rosters: Vec::new(),
                    leg_roster_indices: Vec::new(),
                },
                legs: Vec::new(),
            })
            .into(),
            AbortAtomicPrivateSettlementV1::new(
                manifest.clone(),
                PrivateSettlementAbortReasonV1::ParticipantRejected,
            )
            .into(),
        ]
    }

    #[test]
    fn finalize_and_abort_complete_only_a_registered_bundle() {
        let manifest = aps_sidecar_material_fixture_v1().sidecar.manifest;
        for carrier in carriers(&manifest) {
            assert_eq!(
                atomic_settlement_step(&carrier),
                Some((manifest.bundle_id, Step::Complete))
            );
        }
        let state = blank_state();
        {
            let mut block = state.block(first_header());
            let stx = block.transaction();
            for carrier in carriers(&manifest) {
                assert_eq!(step(&carrier, &stx.world), None, "no registered bundle");
            }
            assert!(LiveObligations::of(&stx.world).is_empty());
        }
        {
            let mut counts = state.world.private_settlement_lock_counts.block();
            counts.insert(manifest.bundle_id, 1);
            counts.commit();
        }
        let mut block = state.block(first_header());
        let stx = block.transaction();
        for carrier in carriers(&manifest) {
            let acted = step(&carrier, &stx.world).expect("a registered bundle is live");
            assert_eq!(acted, Step::Complete);
            assert!(acted.runs_under(RestrictionV1::AdmissionClosed(1)));
            assert!(acted.runs_under(RestrictionV1::CompletionOnly(1)));
        }
        assert_eq!(
            LiveObligations::of(&stx.world),
            LiveObligations::with_atomic_bundles(1)
        );
    }

    #[test]
    fn a_successor_keeps_registered_atomic_bundles_completable() {
        let catalog = release_catalog().expect("catalog");
        let baseline = catalog.baseline.clone();
        let live = LiveObligations::with_atomic_bundles(2);
        assert!(!live.is_empty());
        let check = |successor: &RootSelectionV1, live: &LiveObligations| {
            stranded(&baseline, successor, &catalog.definitions, live)
        };
        assert_eq!(check(&baseline, &live), None);
        for wire_id in ATOMIC_SETTLEMENT_COMPLETIONS {
            let bound = binding(&baseline, wire_id)
                .expect("the baseline binds every atomic completion")
                .clone();
            let mut unbound = baseline.clone();
            unbound
                .bindings
                .retain(|binding| binding.wire_id != wire_id);
            let reason = check(&unbound, &live).expect("an unbound completion strands bundles");
            assert!(
                reason.contains("2 live Escrow obligations held by atomic private settlement"),
                "{reason}"
            );
            assert!(reason.contains("is unbound"), "{reason}");
            assert_eq!(
                check(&unbound, &LiveObligations::default()),
                None,
                "nothing is stranded once every bundle is released"
            );
            let mut completion_only = baseline.clone();
            completion_only.restrictions = vec![RestrictionEntryV1 {
                definition: bound.interface,
                restriction: RestrictionV1::CompletionOnly(9),
            }];
            assert_eq!(
                check(&completion_only, &live),
                None,
                "completion-only still completes"
            );
            let mut disabled = completion_only;
            disabled.restrictions[0].restriction = RestrictionV1::Disabled(9);
            assert!(check(&disabled, &live).is_some(), "{wire_id}");
        }
    }
}

mod producer_finance_custody {
    use super::*;
    use crate::{
        runtime::{catalog::additions::PARLIAMENT_ECONOMICS, change_set::PublishedDefinitions},
        state::{StateReadOnly, StateTransaction, WorldReadOnly},
    };
    use iroha_data_model::governance::economics::{
        ActionV1 as Action, OperationV1,
        civic::{CivicActionV1 as Civic, ServiceActionV1 as Service},
        frame,
    };

    fn install(tx: &mut StateTransaction<'_, '_>) {
        let published = PublishedDefinitions(tx.world.runtime_definitions());
        let current = tx.world.runtime_selection();
        let applied = release_catalog()
            .expect("catalog")
            .activation(
                PARLIAMENT_ECONOMICS.module,
                current,
                &published,
                *tx.network_id(),
                1,
                [0x45; 32],
            )
            .expect("finance addition")
            .apply(current, &published)
            .expect("closed selection");
        for (id, descriptor) in applied.published {
            tx.world.runtime_definitions.insert(id, descriptor);
        }
        *tx.world.runtime_selection.get_mut() = applied.selection;
    }

    fn fund(tx: &mut StateTransaction<'_, '_>) {
        // The administration reserve publishes this census marker in the same transaction.
        tx.world
            .economic_records
            .insert("funded".to_owned(), frame(&[1_u8; 32]).expect("facility"));
        assert!(producer_finance::has_obligations(&*tx.world));
    }

    fn instruction(action: Action) -> InstructionBox {
        ExecuteEconomicOperationV1::new(&OperationV1 {
            facility: [1; 32],
            mandate: [2; 32],
            business: if matches!(action, Action::Civic(_) | Action::FundAdministration) {
                [1; 32]
            } else {
                [3; 32]
            },
            operation: [4; 32],
            prior: 5,
            action,
        })
        .expect("economic operation")
        .into()
    }

    #[test]
    fn funded_facilities_pin_their_implementation_storage_and_dependencies() {
        let state = blank_state();
        let mut block = state.block(first_header());
        let mut tx = block.transaction();
        install(&mut tx);
        let empty = LiveObligations::of(&tx.world);
        assert!(empty.is_empty());
        fund(&mut tx);
        let live = LiveObligations::for_activation(&tx.world);
        assert!(!live.is_empty());
        assert_eq!(live, LiveObligations::of(&tx.world));
        let original = tx.world.runtime_selection();
        let published = PublishedDefinitions(tx.world.runtime_definitions());
        let wire = ExecuteEconomicOperationV1::WIRE_ID;
        let bound = binding(original, wire).expect("finance binding");
        let catalog = release_catalog().expect("catalog");
        let storage = catalog.world_storage["world.economic_records"];
        let retained = live
            .required_definitions(original, &published)
            .expect("pins");
        for id in [
            bound.interface,
            bound.implementation,
            storage,
            original.kernel,
        ] {
            assert!(retained.contains(&id));
        }
        let check = |next: &RootSelectionV1| stranded(original, next, &published, &live);
        assert_eq!(check(original), None);
        let mut next = original.clone();
        next.installed_storage.retain(|id| *id != storage);
        assert!(check(&next).is_some());
        assert!(live.required_definitions(&next, &published).is_err());
        assert_eq!(stranded(original, &next, &published, &empty), None);
        let mut next = original.clone();
        next.bindings
            .iter_mut()
            .find(|b| b.wire_id == wire)
            .expect("finance binding")
            .implementation = DefinitionId([0x94; 32]);
        assert!(check(&next).is_some());
        let mut next = original.clone();
        next.bindings.retain(|b| b.wire_id != wire);
        assert!(check(&next).is_some());
        for id in [
            bound.interface,
            bound.implementation,
            storage,
            original.kernel,
        ] {
            let mut next = original.clone();
            next.restrictions = vec![RestrictionEntryV1 {
                definition: id,
                restriction: RestrictionV1::Disabled(1),
            }];
            assert!(check(&next).is_some(), "{id}");
        }
        let mut next = original.clone();
        next.restrictions = vec![RestrictionEntryV1 {
            definition: bound.implementation,
            restriction: RestrictionV1::CompletionOnly(1),
        }];
        assert_eq!(check(&next), None);
    }

    #[test]
    fn servicing_remains_executable_without_admitting_new_custody() {
        let state = blank_state();
        let mut block = state.block(first_header());
        let mut tx = block.transaction();
        install(&mut tx);
        assert_eq!(step(&instruction(Action::Expire), &tx.world), None);
        fund(&mut tx);
        let selected = tx.world.runtime_selection();
        let mut restricted = selected.clone();
        let bound = binding(selected, ExecuteEconomicOperationV1::WIRE_ID).expect("finance");
        let civic = |action: Civic| Action::Civic(frame(&action).expect("civic action"));
        for (action, expected) in [
            (Action::FundAdministration, None),
            (civic(Civic::Subscribe(1)), None),
            (civic(Civic::Service(Service::Fund)), None),
            (civic(Civic::Service(Service::Enroll)), None),
            (Action::Civic(vec![1, 2]), None),
            (Action::Subscribe, Some(Step::Continue)),
            (Action::Deposit, Some(Step::Continue)),
            (Action::Expire, Some(Step::Complete)),
            (Action::Repay(1), Some(Step::Complete)),
            (
                Action::Dispute {
                    claim: [5; 32],
                    objection: [6; 32],
                },
                Some(Step::Complete),
            ),
            (
                Action::Recover {
                    loss: [7; 32],
                    amount: 2,
                },
                Some(Step::Complete),
            ),
            (civic(Civic::ReturnSubscription), Some(Step::Complete)),
            (civic(Civic::ReleasePersonalBond), Some(Step::Complete)),
            (civic(Civic::Service(Service::Refund)), Some(Step::Complete)),
        ] {
            let request = instruction(action);
            assert_eq!(step(&request, &tx.world), expected);
            for (restriction, allowed) in [
                (RestrictionV1::AdmissionClosed(1), expected.is_some()),
                (
                    RestrictionV1::CompletionOnly(1),
                    expected == Some(Step::Complete),
                ),
                (RestrictionV1::Disabled(1), false),
            ] {
                restricted.restrictions = vec![RestrictionEntryV1 {
                    definition: bound.implementation,
                    restriction,
                }];
                let resolved =
                    crate::runtime::resolve(&request, &restricted, 1, || step(&request, &tx.world));
                assert_eq!(resolved.is_ok(), allowed, "{request:?} {restriction:?}");
            }
        }
    }
}

mod kagemusha_ledger {
    //! Completion-only blocks new KAGEMUSHA Loads and permits redemption.
    use super::*;
    use iroha_data_model::{
        account::AccountId,
        isi::kagemusha_wallet::{KagemushaWalletLedgerActionV1 as Action, KagemushaWalletLedgerV1},
    };

    fn ledger(action: Action) -> InstructionBox {
        KagemushaWalletLedgerV1::new([7; 32], action).into()
    }

    #[test]
    fn issuance_is_new_work_and_redemption_completes_under_completion_only() {
        let account = AccountId::new(
            iroha_crypto::KeyPair::from_seed(vec![9; 32], iroha_crypto::Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        let new_work = [
            Action::Register {
                scheme: Vec::new(),
                asset: Vec::new(),
                reserve: account.clone(),
                balance_scope: AssetBalanceScope::Global,
            },
            Action::InstallVerifierPack {
                asset: [1; 32],
                manifest_digest: [2; 32],
                pack: Vec::new(),
            },
            Action::Activate(Vec::new()),
            Action::IssueLoad {
                wallet: [3; 32],
                asset: [1; 32],
                ordinal: 0,
                request_id: [4; 32],
                amount: 5,
                charge: None,
            },
        ];
        for action in new_work {
            assert_eq!(kagemusha_ledger_step(&ledger(action)), None);
        }
        let completions = [
            Action::Abandon(Vec::new()),
            Action::CloseLoads(Vec::new()),
            Action::Unload(Vec::new()),
            Action::ClaimFee(Vec::new()),
            Action::RetainCertificate {
                asset: [1; 32],
                certificate: Vec::new(),
            },
            Action::RetainCredential {
                credential: Vec::new(),
                certificates: Vec::new(),
            },
            Action::RetainRequest(Vec::new()),
            Action::SuffixUnloadBegin {
                wallet: [3; 32],
                authority: [6; 32],
                account: account.clone(),
                ordinal: 0,
                header: Vec::new(),
                anchor: Vec::new(),
            },
            Action::SuffixUnloadAppend {
                wallet: [3; 32],
                authority: [6; 32],
                account: account.clone(),
                ordinal: 1,
                chunk: Vec::new(),
            },
            Action::SuffixUnloadFinalize {
                wallet: [3; 32],
                authority: [6; 32],
                account: account.clone(),
                ordinal: 2,
                unload: Vec::new(),
            },
        ];
        let state = blank_state();
        let mut block = state.block(first_header());
        let stx = block.transaction();
        for action in completions {
            let instruction = ledger(action);
            assert_eq!(kagemusha_ledger_step(&instruction), Some(Step::Complete));
            let acted = step(&instruction, &stx.world).expect("redemption completes");
            assert!(acted.runs_under(RestrictionV1::CompletionOnly(1)));
            assert!(!acted.runs_under(RestrictionV1::Disabled(1)));
        }
        assert_eq!(
            kagemusha_ledger_step(&Log::new(Level::INFO, "x".into()).into()),
            None
        );
    }
}
