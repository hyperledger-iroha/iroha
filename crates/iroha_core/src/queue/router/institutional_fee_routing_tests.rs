// Native routing component tests; they do not enact Parliament policy or certify execution.
use super::*;
use iroha_data_model::{
    institutional_fee::InstitutionalFeeProposalV1,
    isi::institutional_fee::{
        ApproveInstitutionalPaymentV1, CancelInstitutionalPaymentV1, ProposeInstitutionalPaymentV1,
    },
    runtime::definition::{RestrictionEntryV1, RestrictionV1},
};

fn operations(original: &InstitutionalFeeProposalV1) -> [InstructionBox; 3] {
    [
        ProposeInstitutionalPaymentV1 {
            proposal_nonce: original.proposal_nonce,
            terms: original.terms.clone(),
        }
        .into(),
        ApproveInstitutionalPaymentV1 {
            account_id: original.terms.account_id.clone(),
            proposal_id: original.proposal_id,
            terms_hash: original.terms_hash,
        }
        .into(),
        CancelInstitutionalPaymentV1 {
            account_id: original.terms.account_id.clone(),
            proposal_id: original.proposal_id,
            terms_hash: original.terms_hash,
        }
        .into(),
    ]
}

#[test]
fn institutional_native_routes_use_original_asset_not_maker_and_checker() {
    crate::institutional_fee::with_pending_original(|stx, original| {
        let catalog = DataSpaceCatalog::default();
        let now = stx.block_unix_timestamp_ms();
        for operation in operations(original) {
            assert!(instruction_transaction_dataspace_target_needs_state(
                &*operation
            ));
            assert!(
                institutional_fee::targets_with_view(&*operation, Some(&catalog), None).is_err()
            );
            assert_eq!(
                institutional_fee::targets_with_world(
                    &*operation,
                    Some(&catalog),
                    &stx.world,
                    Some(now)
                )
                .unwrap(),
                Some(BTreeSet::from([DataSpaceId::UNIVERSAL]))
            );
            assert_eq!(
                instruction_transaction_dataspace_target_with_world(
                    &*operation,
                    Some(&catalog),
                    &stx.world,
                    Some(now)
                )
                .unwrap(),
                Some(DataSpaceId::UNIVERSAL)
            );
            assert!(
                instruction_transaction_target_requires_universal_coordinator_with_world(
                    &*operation,
                    Some(&catalog),
                    &stx.world,
                    Some(now)
                )
                .unwrap()
            );
            let target =
                native_instruction_execution_target(&*operation, &catalog, &stx.world, now)
                    .unwrap();
            assert_eq!(target.dataspace, Some(DataSpaceId::UNIVERSAL));
            assert!(target.global);
        }
        // Real cancellation is wrapped in the existing native quorum protocol. Its nested
        // original must retain the same route, not inherit that wrapper maker's account.
        let cancel = operations(original)[2].clone();
        let instructions = vec![cancel];
        let wrapper: InstructionBox = MultisigPropose::new(
            original.terms.account_id.clone(),
            test_nonce(&HashOf::new(&instructions)),
            instructions,
            None,
        )
        .into();
        let target =
            native_instruction_execution_target(&*wrapper, &catalog, &stx.world, now).unwrap();
        assert_eq!(target.dataspace, Some(DataSpaceId::UNIVERSAL));
        assert!(target.global);
    });
}

#[test]
fn institutional_original_routing_survives_expiry_and_new_admission_containment() {
    crate::institutional_fee::with_pending_original(|stx, original| {
        let catalog = DataSpaceCatalog::default();
        let native = crate::runtime::release_catalog().unwrap();
        let interface =
            native.institutional_payment.interfaces[ProposeInstitutionalPaymentV1::WIRE_ID];
        let height = stx.block_height();
        stx.world
            .runtime_selection
            .get_mut()
            .restrictions
            .push(RestrictionEntryV1 {
                definition: interface,
                restriction: RestrictionV1::AdmissionClosed(height),
            });
        for operation in operations(original).into_iter().skip(1) {
            let target = native_instruction_execution_target(
                &*operation,
                &catalog,
                &stx.world,
                original.terms.expires_at_ms + 1,
            )
            .unwrap();
            assert_eq!(target.dataspace, Some(DataSpaceId::UNIVERSAL));
            assert!(target.global);
        }
        assert_eq!(
            stx.world.institutional_fee_proposals_v1.get(&(
                original.terms.account_id.clone(),
                original.proposal_id.into()
            )),
            Some(original)
        );
    });
}

#[test]
fn institutional_missing_or_substituted_original_never_inherits_actor_route() {
    crate::institutional_fee::with_pending_original(|stx, original| {
        let catalog = DataSpaceCatalog::default();
        let now = stx.block_unix_timestamp_ms();
        let wrong: InstructionBox = ApproveInstitutionalPaymentV1 {
            account_id: original.terms.account_id.clone(),
            proposal_id: original.proposal_id,
            terms_hash: Hash::new(b"different original"),
        }
        .into();
        assert!(native_instruction_execution_target(&*wrong, &catalog, &stx.world, now).is_err());
        let mut changed = original.clone();
        changed.terms.principal_minor_units += 1;
        let key: (AccountId, [u8; 32]) = (
            original.terms.account_id.clone(),
            original.proposal_id.into(),
        );
        stx.world
            .institutional_fee_proposals_v1
            .insert(key.clone().into(), changed);
        for operation in operations(original).into_iter().skip(1) {
            assert!(
                native_instruction_execution_target(&*operation, &catalog, &stx.world, now)
                    .is_err()
            );
        }
        stx.world.institutional_fee_proposals_v1.remove(key.into());
        for operation in operations(original).into_iter().skip(1) {
            assert!(
                native_instruction_execution_target(&*operation, &catalog, &stx.world, now)
                    .is_err()
            );
        }
    });
}

#[test]
fn institutional_routing_includes_exact_treasury_bucket_and_all_native_participants() {
    crate::institutional_fee::with_pending_original(|_stx, original| {
        // These are routing-only shape fixtures, not admitted replacement financial terms.
        let mut world = crate::state::World::default();
        let definition = original.terms.source_asset_id.definition().clone();
        world.asset_definitions.insert(
            definition.clone(),
            AssetDefinition::numeric(
                definition.clone(),
                "routing fixture",
                AssetBalancePolicy::DataspaceRestricted,
                Some(DomainId::try_new("institutional-routing", "universal").unwrap()),
            )
            .build(&original.terms.account_id),
        );
        let source = DataSpaceId::new((1_u64 << 40) + 17);
        let treasury = DataSpaceId::new((1_u64 << 40) + 18);
        let catalog = dataspace_catalog(&[(source, "source"), (treasury, "treasury")]);
        let mut terms = original.terms.clone();
        terms.source_asset_id = AssetId::with_scope(
            definition.clone(),
            terms.account_id.clone(),
            AssetBalanceScope::Dataspace(source),
        );
        terms.fee_source_asset_id = terms.source_asset_id.clone();
        terms.fee_destination_asset_id = AssetId::with_scope(
            definition.clone(),
            original.terms.fee_destination_asset_id.account().clone(),
            AssetBalanceScope::Dataspace(treasury),
        );
        let instruction: InstructionBox = ProposeInstitutionalPaymentV1 {
            proposal_nonce: original.proposal_nonce,
            terms: terms.clone(),
        }
        .into();
        let view = world.view();
        assert_eq!(
            institutional_fee::targets_with_world(&*instruction, Some(&catalog), &view, None)
                .unwrap(),
            Some(BTreeSet::from([source, treasury]))
        );
        let mut participants = BTreeSet::new();
        collect_instruction_native_amx_participants(
            &*instruction,
            &catalog,
            &view,
            None,
            &mut participants,
            &FxCorridorRoutingOverlay::default(),
            &mut MultisigProposalRoutingStack::default(),
        )
        .unwrap();
        assert_eq!(participants, BTreeSet::from([source, treasury]));
        let target =
            native_instruction_execution_target(&*instruction, &catalog, &view, 0).unwrap();
        assert_eq!(target.dataspace, Some(DataSpaceId::UNIVERSAL));
        assert!(target.global);
        terms.fee_destination_asset_id = AssetId::with_scope(
            definition,
            original.terms.fee_destination_asset_id.account().clone(),
            AssetBalanceScope::Dataspace(source),
        );
        let local: InstructionBox = ProposeInstitutionalPaymentV1 {
            proposal_nonce: original.proposal_nonce,
            terms,
        }
        .into();
        let target = native_instruction_execution_target(&*local, &catalog, &view, 0).unwrap();
        assert_eq!(
            institutional_fee::targets_with_world(&*local, Some(&catalog), &view, None).unwrap(),
            Some(BTreeSet::from([source]))
        );
        // NativeExecutionTarget retains the single concrete application scope;
        // global independently selects the Universal coordinator, never that holding.
        assert_eq!(target.dataspace, Some(source));
        assert!(
            target.global,
            "a private holding does not select a private institutional service"
        );
        let lanes = catalog_with_lane_dataspaces(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (LaneId::new(1), source),
            (LaneId::new(2), treasury),
        ]);
        let policy = LaneRoutingPolicy {
            default_lane: LaneId::SINGLE,
            default_dataspace: DataSpaceId::UNIVERSAL,
            rules: Vec::new(),
        };
        let (maker, key) = gen_account_in("institutional-routing");
        for (operation, expected_participants) in [
            (
                &instruction,
                vec![(LaneId::new(1), source), (LaneId::new(2), treasury)],
            ),
            (&local, vec![(LaneId::new(1), source)]),
        ] {
            let transaction =
                sample_transaction(&maker, key.private_key(), vec![operation.clone()]);
            let plan = evaluate_policy_plan_with_catalog_and_world_at(
                &policy,
                &lanes,
                &catalog,
                &transaction,
                &view,
                0,
            )
            .unwrap();
            let RoutingPlan::NativeAmx(plan) = plan else {
                panic!("institutional holdings require an explicit Universal coordinator");
            };
            assert_eq!(
                plan.coordinator.route,
                RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
            );
            assert_eq!(
                plan.participants,
                expected_participants
                    .into_iter()
                    .map(|(lane, dataspace)| {
                        RouteLeg::new(
                            RoutingDecision::new(lane, dataspace),
                            RouteLegRole::Participant,
                        )
                    })
                    .collect::<Vec<_>>()
            );
        }
    });
}

#[test]
fn institutional_original_scope_decode_refusal_is_retryable_without_route_publication() {
    crate::institutional_fee::with_pending_original(|_stx, original| {
        let (beneficiary, _) = gen_account_in("institutional_routing");
        let catalog = DataSpaceCatalog::default();
        let alias = account_alias("holder@universal", &catalog);
        let mut world = crate::state::World::default();
        let (id, value) = Account::new(beneficiary.clone())
            .with_label(Some(alias.clone()))
            .build(&beneficiary)
            .into_key_value();
        world.accounts.insert(id, value);
        world
            .account_aliases
            .insert(alias.clone(), beneficiary.clone());
        world
            .account_aliases_by_account
            .insert(beneficiary.clone(), BTreeSet::from([alias.clone()]));
        world.replace_account_rekey_record_for_testing(
            iroha_data_model::account::rekey::AccountRekeyRecord::new(
                alias.clone(),
                beneficiary.clone(),
            ),
        );
        let selector = crate::sns::selector_for_account_alias(&alias, &catalog).unwrap();
        let address = AccountAddress::from_account_id(&beneficiary).unwrap();
        let record = NameRecordV1::new(
            selector.clone(),
            beneficiary.clone(),
            vec![NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        world
            .smart_contract_state_mut_for_testing()
            .insert(crate::sns::record_storage_key(&selector), record.encode());
        let definition = original.terms.source_asset_id.definition().clone();
        world.asset_definitions.insert(
            definition.clone(),
            AssetDefinition::numeric(
                definition,
                "routing fixture",
                AssetBalancePolicy::Global,
                None,
            )
            .build(&original.terms.account_id),
        );
        let mut terms = original.terms.clone();
        terms.destination_account_id = beneficiary;
        let instruction: InstructionBox = ProposeInstitutionalPaymentV1 {
            proposal_nonce: original.proposal_nonce,
            terms,
        }
        .into();
        let view = world.view();
        let refused = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
            || native_instruction_execution_target(&*instruction, &catalog, &view, 0),
        );
        assert!(
            matches!(refused, Err(RoutingResolveError::Deferred(ref owner)) if owner.decode_refusal().is_some()),
            "native routing must preserve the exact local decode deferral"
        );
        let target =
            native_instruction_execution_target(&*instruction, &catalog, &view, 0).unwrap();
        assert_eq!(target.dataspace, Some(DataSpaceId::UNIVERSAL));
        assert!(target.global);
    });
}

#[test]
fn institutional_private_root_guard_refuses_before_any_occurrence_or_money_effect() {
    use iroha_data_model::{
        block::{BlockHeader, consensus::SumeragiRootScope},
        nexus::DataSpaceMetadata,
    };
    crate::institutional_fee::with_pending_original(|_stx, original| {
        // Shape-only private holding fixture: no claim that a private institutional service exists.
        let ds = DataSpaceId::new((1_u64 << 40) + 17);
        let mut world = crate::state::World::default();
        let definition = original.terms.source_asset_id.definition().clone();
        world.asset_definitions.insert(
            definition.clone(),
            AssetDefinition::numeric(
                definition.clone(),
                "private route boundary",
                AssetBalancePolicy::DataspaceRestricted,
                Some(
                    DomainId::try_new("institutional-routing", "institutional-private-refusal")
                        .unwrap(),
                ),
            )
            .build(&original.terms.account_id),
        );
        let scope = SumeragiRootScope::Dataspace {
            parent_network_id: original.terms.network_id,
            dataspace_id: ds,
        };
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::lanes::routing::test_support::metadata(scope),
            world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
        parameters.commit();
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: ds,
                alias: "institutional-private-refusal".into(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .unwrap();
        let state = crate::state::State::new_with_nexus_for_testing(
            world,
            iroha_config::parameters::actual::Nexus {
                dataspace_catalog: catalog,
                ..Default::default()
            },
            crate::query::store::LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
        let mut tx = block.transaction();
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        let mut terms = original.terms.clone();
        terms.source_asset_id = AssetId::with_scope(
            definition.clone(),
            terms.account_id.clone(),
            AssetBalanceScope::Dataspace(ds),
        );
        terms.fee_source_asset_id = terms.source_asset_id.clone();
        terms.fee_destination_asset_id = AssetId::with_scope(
            definition,
            terms.fee_destination_asset_id.account().clone(),
            AssetBalanceScope::Dataspace(ds),
        );
        let instruction: InstructionBox = ProposeInstitutionalPaymentV1 {
            proposal_nonce: original.proposal_nonce,
            terms,
        }
        .into();
        // Resolve a coherent holding first: this test must reach the global-control guard,
        // rather than pass because an invalid/missing asset home refused routing earlier.
        let target = native_instruction_execution_target(
            &*instruction,
            &tx.nexus.dataspace_catalog,
            &tx.world,
            1000,
        )
        .unwrap();
        // This is the concrete holding, not permission to execute on its private root.
        assert_eq!(target.dataspace, Some(ds));
        assert!(target.global);
        assert_eq!(
            institutional_fee::targets_with_world(
                &*instruction,
                Some(&tx.nexus.dataspace_catalog),
                &tx.world,
                Some(1000),
            )
            .unwrap(),
            Some(BTreeSet::from([ds]))
        );
        let error = crate::executor::root_scope::ensure_instruction_scope(&instruction, &mut tx)
            .unwrap_err();
        assert!(error.to_string().contains("global-control"), "{error}");
        assert!(
            tx.world
                .institutional_fee_proposals_v1
                .iter()
                .next()
                .is_none()
        );
        assert!(
            tx.world
                .institutional_fee_receipts_v1
                .iter()
                .next()
                .is_none()
        );
    });
}
