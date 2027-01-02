//! Selection and compact leaf checks for the non-SCCP table owners.

use super::*;
use crate::{
    execution_attempt::ExecutionAttemptError::{Deferred, Rejected},
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::{layout_upgrade::tables::TABLES, release_catalog},
    smartcontracts::isi::triggers::{
        owned_data_trigger_scope_metadata_for_testing,
        set::{LoadedActionDto, Set, SetReadOnly},
        specialized::{SpecializedAction, SpecializedTrigger},
    },
    state::{GovernanceProposalRecord, GovernanceProposalStatus, State, StateReadOnly, World},
};
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    bridge::SccpNetworkV1,
    events::{
        EventFilterBox,
        data::prelude::{DataEventFilter, SccpEventFilter},
    },
    governance::types::{ProposalKind, SccpRouteGovernanceProposal},
    sccp::governance::{
        SccpGovernanceActionV1, SccpGovernanceProposalV1, SccpRouteRevisionActionV1,
    },
    smart_contract::{
        ContractArtifactId,
        manifest::{
            ContractManifest, EntryPointKind, EntrypointAuthorizationV1, EntrypointDescriptor,
            TriggerCallback, TriggerDescriptor,
        },
    },
    transaction::Executable,
    trigger::{TriggerId, action::Repeats},
};
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::const_vec::ConstVec;
use mv::storage::StorageReadOnly as _;
use norito::{NoritoSerialize, codec, core::WireLayout};

fn state() -> State {
    State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn authority() -> AccountId {
    let key = KeyPair::from_seed(vec![23; 32], Algorithm::Ed25519);
    AccountId::new(key.public_key().clone())
}

fn leaf(value: &impl NoritoSerialize) -> Vec<u8> {
    codec::encode_bare_with_layout(value, WireLayout::Compact).unwrap()
}

#[test]
fn retained_sponsor_rows_bind_the_program_and_revision_and_refuse_new_terms() {
    use crate::runtime::layout_upgrade::{Row, barrier, stage};
    use iroha_data_model::{
        nexus::{
            FeeSponsorAssetBudget, FeeSponsorBeneficiaryLimit, FeeSponsorEligibility,
            FeeSponsorNativeInstructionSelector, FeeSponsorProgramId, FeeSponsorProgramRevision,
            FeeSponsorProgramRevisionKey, FeeSponsorRule, FeeSponsorRuleEffect,
            FeeSponsorRuleSelector,
        },
        runtime::obligation::MigrationRecordV1,
    };

    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let table = "world.fee_sponsor_program_revisions";
    let storage = release_catalog().unwrap().world_storage[table];
    let program = FeeSponsorProgramId::new(authority(), "shop".parse().unwrap());
    let key = leaf(&FeeSponsorProgramRevisionKey::new(program.clone(), 2));
    let mut revision = FeeSponsorProgramRevision {
        program_id: program.clone(),
        revision: 2,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "pay".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![FeeSponsorRuleSelector::NativeInstruction(
                FeeSponsorNativeInstructionSelector {
                    wire_id: iroha_data_model::isi::TransferBox::WIRE_ID.into(),
                    asset_definition_id: None,
                },
            )],
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap(),
            per_transaction: 1u32.into(),
            per_block: 10u32.into(),
            per_program_epoch: 100u32.into(),
            per_beneficiary_epoch: 5u32.into(),
            reserve_floor: 1u32.into(),
            epoch_length_blocks: std::num::NonZeroU64::new(100).unwrap(),
        }],
    };
    revision.validate().unwrap();
    let value = leaf(&revision);
    source.check_retained_row(storage, &key, &value).unwrap();
    let mut record = MigrationRecordV1::started(1);
    let copied = stage(
        source.network(),
        table,
        &record,
        &[Row {
            key: &key,
            value: &value,
        }],
    )
    .unwrap();
    let [effect] = copied.effects.as_slice() else {
        panic!("one row")
    };
    assert_eq!(
        effect.namespace,
        "world.fee_sponsor_program_revisions_governed_v1"
    );
    assert_eq!(effect.key, key);
    assert_eq!(effect.value.as_ref(), Some(&value));
    record.cursor = copied.cursor;
    let mirrored = barrier(source.network(), table, &record, &key, Some(&value))
        .unwrap()
        .unwrap();
    assert_eq!(&mirrored, effect);

    // Keys without a corresponding value must also identify real revisions.
    let zero = leaf(&FeeSponsorProgramRevisionKey::new(program.clone(), 0));
    let mut invalid_cursor = record.clone();
    invalid_cursor.cursor.clone_from(&zero);
    assert_eq!(
        stage(source.network(), table, &invalid_cursor, &[]),
        Err(MigrationError::InvalidSource)
    );
    assert_eq!(
        barrier(source.network(), table, &invalid_cursor, &key, None),
        Err(MigrationError::InvalidSource)
    );
    assert_eq!(
        barrier(source.network(), table, &record, &zero, None),
        Err(MigrationError::InvalidSource)
    );
    let mut drain = record.clone();
    drain.status = iroha_data_model::runtime::obligation::MigrationStatusV1::CutOver(3);
    assert_eq!(
        stage(
            source.network(),
            table,
            &drain,
            &[Row {
                key: &zero,
                value: &value,
            }],
        ),
        Err(MigrationError::InvalidSource)
    );

    let other = FeeSponsorProgramId::new(authority(), "other".parse().unwrap());
    revision.rules[0]
        .selectors
        .push(FeeSponsorRuleSelector::BeneficiaryLimit(
            FeeSponsorBeneficiaryLimit {
                beneficiary: authority(),
                per_epoch: 2u32.into(),
            },
        ));
    revision.validate().unwrap();
    let new_terms = leaf(&revision);
    for (k, v) in [
        (leaf(&FeeSponsorProgramRevisionKey::new(program, 3)), &value),
        (leaf(&FeeSponsorProgramRevisionKey::new(other, 2)), &value),
        (key, &new_terms),
    ] {
        assert!(matches!(
            source.check_retained_row(storage, &k, v),
            Err(Rejected(MigrationError::InvalidSource))
        ));
        let start = MigrationRecordV1::started(1);
        assert_eq!(
            stage(
                source.network(),
                table,
                &start,
                &[Row { key: &k, value: v }]
            ),
            Err(MigrationError::InvalidSource)
        );
        record.cursor.clone_from(&k);
        assert_eq!(
            barrier(source.network(), table, &record, &k, Some(v)),
            Err(MigrationError::InvalidSource)
        );
    }
}

#[test]
fn selection_admits_exactly_eight_retained_programs_and_no_replacement_owner() {
    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let catalog = release_catalog().unwrap();
    let mut admitted = Vec::new();
    for table in TABLES {
        let id = catalog.world_storage[table.source];
        match source.check_retained_row(id, b"key", b"value") {
            Err(Rejected(MigrationError::InvalidSource)) => admitted.push(table.source),
            Err(Rejected(MigrationError::UnknownTable)) => {
                assert!(table.source.starts_with("world.sccp_"));
            }
            other => panic!("unexpected result for {}: {other:?}", table.source),
        }
    }
    admitted.sort_unstable();
    assert_eq!(
        admitted,
        [
            "triggers.data",
            "world.contract_manifests",
            "world.fee_sponsor_program_revisions",
            "world.governance_proposals",
            "world.private_settlement_receipts",
            "world.private_settlement_staged_locks",
            "world.soracloud_inrou_replica_runtime",
            "world.soracloud_service_deployments",
        ]
    );
    for id in [
        catalog.baseline.kernel,
        catalog.world_storage["world.game_sessions"],
        catalog.world_storage["world.replay_game_sessions"],
        catalog.ironwood.as_ref().unwrap().world_storage["triggers.data"],
    ] {
        assert!(matches!(
            source.check_retained_row(id, b"key", b"value"),
            Err(Rejected(MigrationError::UnknownTable))
        ));
    }
}

fn trigger_row(network: SccpNetworkV1) -> (Vec<u8>, Vec<u8>) {
    let id: TriggerId = "retained_event".parse().unwrap();
    let mut action = SpecializedAction::new(
        Executable::Instructions(ConstVec::new_empty()),
        Repeats::Indefinitely,
        authority(),
        DataEventFilter::Sccp(SccpEventFilter::new().for_network(network)),
    )
    .unwrap();
    action.metadata = owned_data_trigger_scope_metadata_for_testing();
    let set = Set::default();
    let mut block = set.block();
    let mut tx = block.transaction();
    assert!(
        tx.add_data_trigger(SpecializedTrigger::new(id.clone(), action))
            .unwrap()
    );
    let stored = tx.data_triggers().get(&id).unwrap();
    (leaf(&id), leaf(&LoadedActionDto::from(stored)))
}

fn proposal_row(network_id: NetworkId, network: SccpNetworkV1) -> (Vec<u8>, Vec<u8>) {
    let action = SccpGovernanceActionV1::ActivateRevision(SccpRouteRevisionActionV1 {
        network,
        revision: 1,
    });
    let record = GovernanceProposalRecord {
        proposer: authority(),
        kind: ProposalKind::SccpRouteGovernance(SccpRouteGovernanceProposal {
            proposal: Box::new(SccpGovernanceProposalV1 {
                network_id,
                base_revisions: vec![(action.subject(), 0_u64).into()],
                actions: vec![action],
            }),
        }),
        created_height: 2,
        status: GovernanceProposalStatus::Proposed,
    };
    (leaf(&record.kind.fingerprint()), leaf(&record))
}

#[test]
fn proposal_inspection_copy_and_mirror_require_the_same_network_and_content_id() {
    use super::super::{Row, barrier, stage};
    use iroha_data_model::runtime::obligation::{MigrationRecordV1, MigrationStatusV1};

    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let name = "world.governance_proposals";
    let id = release_catalog().unwrap().world_storage[name];
    let root = view.network_id();
    let other = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"another genesis"),
    ));
    assert_ne!(root, &other);
    let (key, value) = proposal_row(*root, SccpNetworkV1::TonTestnet);
    let (foreign, foreign_value) = proposal_row(other, SccpNetworkV1::TonTestnet);
    let copying = MigrationRecordV1::started(1);
    let mirrored = MigrationRecordV1 {
        status: MigrationStatusV1::Complete(1),
        stages: 1,
        ..copying.clone()
    };
    let row = Row {
        key: &key,
        value: &value,
    };
    source.check_retained_row(id, row.key, row.value).unwrap();
    let copied = stage(root, name, &copying, &[row]).unwrap();
    assert_eq!(
        barrier(root, name, &mirrored, row.key, Some(row.value))
            .unwrap()
            .as_ref(),
        copied.effects.first()
    );
    for (key, value) in [
        (&foreign, &foreign_value),
        (&foreign, &value),
        (&key, &foreign_value),
    ] {
        assert!(matches!(
            source.check_retained_row(id, key, value),
            Err(Rejected(MigrationError::InvalidSource))
        ));
        assert_eq!(
            stage(root, name, &copying, &[Row { key, value }]),
            Err(MigrationError::InvalidSource)
        );
        assert_eq!(
            barrier(root, name, &mirrored, key, Some(value)),
            Err(MigrationError::InvalidSource)
        );
    }
}

#[test]
fn copied_governance_records_keep_operator_and_exact_height() {
    use iroha_data_model::governance::types::{
        AbiVersion, ContractAbiHash, ContractCodeHash, DeployContractProposal,
        FIRST_RELEASE_MAX_EXACT_JSON_U64,
    };

    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let name = "world.governance_proposals";
    let id = release_catalog().unwrap().world_storage[name];
    let mut record = GovernanceProposalRecord {
        proposer: authority(),
        kind: ProposalKind::DeployContract(DeployContractProposal {
            proposal_operator: authority(),
            contract_address: "irohac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9gg4yxgjw"
                .parse()
                .unwrap(),
            code_hash: ContractCodeHash::new([0x31; 32]),
            abi_hash: ContractAbiHash::new([0x41; 32]),
            abi_version: AbiVersion::new(1),
            manifest_provenance: None,
        }),
        created_height: FIRST_RELEASE_MAX_EXACT_JSON_U64,
        status: GovernanceProposalStatus::Proposed,
    };
    let key = leaf(&record.kind.fingerprint());
    let check = |record: &GovernanceProposalRecord, valid| {
        let value = leaf(record);
        let inspected = source.check_retained_row(id, &key, &value);
        let copied = (table(name).unwrap().transform)(view.network_id(), name, &key, &value);
        if valid {
            inspected.unwrap();
            assert_eq!(copied.unwrap(), value);
        } else {
            assert!(matches!(
                inspected,
                Err(Rejected(MigrationError::InvalidSource))
            ));
            assert_eq!(copied, Err(MigrationError::InvalidSource));
        }
    };
    check(&record, true);
    record.created_height += 1;
    check(&record, false);
    record.created_height = 2;
    let other = KeyPair::from_seed(vec![27; 32], Algorithm::Ed25519);
    record.proposer = AccountId::new(other.public_key().clone());
    check(&record, false);
}

#[test]
fn installed_filters_and_proposals_reject_the_successor_only_networks() {
    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let catalog = release_catalog().unwrap();
    for network in [
        SccpNetworkV1::TonTestnet,
        SccpNetworkV1::TonTestnetKusd,
        SccpNetworkV1::SolanaTestnet,
        SccpNetworkV1::EthereumSepolia,
    ] {
        for (name, (key, value)) in [
            ("triggers.data", trigger_row(network)),
            (
                "world.governance_proposals",
                proposal_row(*view.network_id(), network),
            ),
        ] {
            let id = catalog.world_storage[name];
            let result = source.check_retained_row(id, &key, &value);
            let copied = (table(name).unwrap().transform)(view.network_id(), name, &key, &value);
            if network == SccpNetworkV1::TonTestnet {
                result.unwrap();
                assert_eq!(copied.unwrap(), value);
            } else {
                assert_eq!(copied, Err(MigrationError::InvalidSource));
                assert!(matches!(
                    result,
                    Err(Rejected(MigrationError::InvalidSource))
                ));
            }
        }
    }
}

fn manifest(code_hash: Hash, network: SccpNetworkV1) -> ContractManifest {
    ContractManifest {
        seiyaku_name: Some("Retained".into()),
        code_hash: Some(code_hash),
        abi_hash: Some(Hash::new(b"declared ABI")),
        compiler_fingerprint: None,
        features_bitmap: Some(0),
        access_set_hints: None,
        permissions: vec![],
        events: vec![],
        entrypoints: Some(vec![EntrypointDescriptor {
            name: "record".into(),
            kind: EntryPointKind::Kotoage,
            params: vec![],
            argument_schema: None,
            return_type: None,
            return_schema: None,
            authorization: EntrypointAuthorizationV1::Anyone,
            read_keys: vec![],
            write_keys: vec![],
            access_hints_complete: None,
            access_hints_skipped: vec![],
            triggers: vec![TriggerDescriptor {
                id: "route_event".parse().unwrap(),
                repeats: Repeats::Indefinitely,
                filter: EventFilterBox::Data(DataEventFilter::Sccp(
                    SccpEventFilter::new().for_network(network),
                )),
                authority: None,
                metadata: Default::default(),
                callback: TriggerCallback {
                    namespace: None,
                    entrypoint: "record".into(),
                },
            }],
        }]),
        states: None,
        error_types: None,
        enum_types: vec![],
        error_messages: None,
        kotoba: None,
        provenance: None,
    }
}

#[test]
fn canonical_manifest_and_key_are_both_required_and_local_refusals_are_retryable() {
    let state = state();
    let view = state.view();
    let source = InstalledSource::bind(&view).unwrap();
    let name = "world.contract_manifests";
    let id = release_catalog().unwrap().world_storage[name];
    let code_hash = Hash::new(b"declared artifact");
    let artifact = ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash);
    let key = leaf(&artifact);
    let mut installed = manifest(code_hash, SccpNetworkV1::TonTestnet);
    let value = leaf(&installed);
    let inspect = |key: &[u8], value: &[u8]| source.check_retained_row(id, key, value);
    inspect(&key, &value).unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
    assert!(matches!(
        norito::with_decode_limits_scope(limits, || inspect(&key, &value)),
        Err(Deferred(_))
    ));
    inspect(&key, &value).unwrap();
    let mut trailing = value.clone();
    trailing.push(0);
    let other = leaf(&ContractArtifactId::new(
        DataSpaceId::UNIVERSAL,
        Hash::new(b"unrelated"),
    ));
    let successor = leaf(&manifest(code_hash, SccpNetworkV1::TonTestnetKusd));
    let framed_key = norito::encode_canonical(&artifact).unwrap();
    let framed_value = norito::encode_canonical(&installed).unwrap();
    let fixed = codec::encode_bare_with_layout(&installed, WireLayout::Fixed).unwrap();
    let transform = |key: &[u8], value: &[u8]| {
        (table(name).unwrap().transform)(view.network_id(), name, key, value)
    };
    assert_eq!(transform(&key, &value).unwrap(), value);
    installed.abi_hash = None;
    let missing_abi = leaf(&installed);
    for (key, value) in [
        (&key[..], &trailing[..]),
        (&key[1..], &value[..]),
        (&value[..], &key[..]),
        (&other[..], &value[..]),
        (&key[..], &successor[..]),
        (&key[..], &missing_abi[..]),
        (&framed_key[..], &value[..]),
        (&key[..], &framed_value[..]),
        (&key[..], &fixed[..]),
    ] {
        assert_eq!(transform(key, value), Err(MigrationError::InvalidSource));
        assert!(matches!(
            inspect(key, value),
            Err(Rejected(MigrationError::InvalidSource))
        ));
    }
}
