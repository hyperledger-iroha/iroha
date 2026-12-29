//! Shared decoder access from within state::deserialize. No Kura is opened.
use super::*;
use crate::state::taira_successor::cold::{ColdError, ColdReadback};
use iroha_allocation::AllocationBudget;
use iroha_data_model::sumeragi_finality::pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1};

pub(in crate::state) fn schema() -> (&'static [&'static str], &'static [&'static str]) {
    (STATE_SNAPSHOT_FIELDS, canonical_world_field_order())
}

pub(in crate::state) fn omitted(
    selection: &str,
) -> Result<Vec<(&'static str, Option<&'static str>)>, ColdError> {
    let cell: Cell<iroha_data_model::runtime::definition::RootSelectionV1> =
        SnapshotJsonField::Borrowed { raw: selection }
            .decode_canonical("runtime_selection")
            .map_err(|_| ColdError::new(209, "runtime_selection"))?;
    let omitted = crate::runtime::uninstalled_world_members(cell.view().get())
        .map_err(|_| ColdError::new(210, "runtime_selection"))?;
    let mut result: Vec<_> = omitted
        .members
        .into_iter()
        .map(|member| (member, None))
        .collect();
    for (owner, children) in omitted.nested {
        result.extend(children.into_iter().map(|member| (owner, Some(member))));
    }
    Ok(result)
}

fn field<'a>(input: &'a str, key: &'static str) -> Result<&'a str, ColdError> {
    json_object_members(input)
        .map_err(|_| ColdError::new(211, "state"))?
        .into_iter()
        .find_map(|(name, raw)| (name == key).then_some(raw))
        .ok_or(ColdError::new(212, "state"))
}

fn raw<'a>(map: &SnapshotJsonMap<'a>, key: &'static str) -> Result<&'a str, ColdError> {
    match map.get(key) {
        Some(SnapshotJsonField::Borrowed { raw }) => Ok(raw),
        _ => Err(ColdError::new(213, key)),
    }
}

fn check_history(
    map: &SnapshotJsonMap<'_>,
    hashes: &[HashOf<BlockHeader>],
    height: u64,
    block: [u8; 32],
) -> Result<(), ColdError> {
    if height < 2
        || usize::try_from(height).ok() != Some(hashes.len())
        || hashes
            .first()
            .is_none_or(|id| id.as_ref() != &TAIRA_NETWORK_ID_V1)
        || hashes.last().is_none_or(|id| id.as_ref() != &block)
    {
        return Err(ColdError::new(214, "block_hashes"));
    }
    let tip = raw(map, "native_execution_tip")?;
    let invalid = ColdError::new(215, "native_execution_tip");
    let previous = field(field(tip, "revert")?, "value")?;
    let current = field(tip, "blocks")?;
    let decode = |source: &str| {
        json::from_str::<native_execution_tip::NativeExecutionTipRecord>(source)
            .map_err(|_| invalid)
    };
    let prior = decode(previous)?;
    let last = decode(current)?;
    if prior.height.checked_add(1) != Some(height)
        || last.height != height
        || prior.iroha_hash != hashes[hashes.len() - 2]
        || last.iroha_hash != hashes[hashes.len() - 1]
        || prior.creation_time_ms > last.creation_time_ms
        || [prior, last].iter().any(|record| {
            record.root_scope != iroha_data_model::block::consensus::SumeragiRootScope::Global
                || record.core_hash == [0; 32]
                || record.result == [0; 32]
        })
    {
        return Err(invalid);
    }
    let membership = field(raw(map, "transactions")?, "latest_block")?;
    if json::from_str::<u64>(field(membership, "height")?).ok() != Some(height) {
        return Err(ColdError::new(216, "transactions"));
    }
    Ok(())
}

// If a composite check has no schema field, distinguish a refusal of
// the World itself from a later refusal while attaching State stores.
// This extra parse is only attempted after rejection. No value from
// either attempt can be returned to a caller as a usable World.
fn check_world_only(input: &str, budget: &AllocationBudget) -> Result<(), StateRestoreError> {
    let mut state = SnapshotJsonMap::parse_admitted(input, "state", STATE_SNAPSHOT_FIELDS, budget)?;
    state.require_source_order(STATE_SNAPSHOT_FIELDS, "state")?;
    let mut map = state
        .remove("world")
        .ok_or_else(|| json::Error::missing_field("world"))?
        .into_object("world", canonical_world_field_order(), budget)?;
    map.omit_uninstalled_world_members()?;
    map.require_source_order(canonical_world_field_order(), "world")?;
    let chain: ChainId = take_required(&mut state, "chain_id")?;
    let ivm = IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?;
    let seed = IvmSeed {
        ivm: &ivm,
        _marker: PhantomData,
    };
    parse_world_for_chain(budget, map, &seed, Some(&chain)).map(drop)
}

pub(in crate::state) fn inspect(
    source: &str,
    height: u64,
    block: [u8; 32],
    budget: &AllocationBudget,
) -> Result<ColdReadback, ColdError> {
    let map = SnapshotJsonMap::parse_admitted(source, "state", STATE_SNAPSHOT_FIELDS, budget)
        .map_err(ColdError::decode)?;
    // This projection never returns a World or a State. Check the original
    // transfer even on the uncommissioned donor used for cold rehearsal.
    let (mut data, mut map) =
        DecodedStorage::decode(map, budget, Some(height)).map_err(|error| {
            let fault = ColdError::phase(error, 270);
            if fault.code() != 270 {
                return fault;
            }
            match check_world_only(source, budget) {
                Ok(()) => ColdError::new(290, "world"),
                Err(second) => {
                    if ColdError::phase(second, 270) == fault {
                        ColdError::new(291, "world")
                    } else {
                        fault
                    }
                }
            }
        })?;
    if data.chain_id.as_str() != TAIRA_CHAIN_ID_V1
        || data.network_id.as_bytes() != &TAIRA_NETWORK_ID_V1
    {
        return Err(ColdError::new(217, "network_id"));
    }
    check_history(&map, &data.block_hashes, height, block)?;
    // A canonical claim is still just data. Only KuraSeed can authenticate it
    // with the journal and supply the resulting authority to build_state.
    take_required::<native_execution_tip::NativeExecutionTipSnapshot>(
        &mut map,
        "native_execution_tip",
    )
    .map_err(|_| ColdError::new(218, "native_execution_tip"))?;
    {
        let current = data.world.view();
        validate_restored_sumeragi_lane_cut(
            data.network_id,
            height,
            data.world.sumeragi_lanes.view().get(),
            &current.private_settlement_staged_locks,
            &current.private_settlement_lock_counts,
        )
        .map_err(|_| ColdError::new(219, "sumeragi_lanes"))?;
        let previous = data
            .world
            .try_block_and_revert(budget)
            .map_err(|_| ColdError::new(401, "world"))?;
        validate_restored_sumeragi_lane_cut(
            data.network_id,
            height - 1,
            previous.sumeragi_lanes(),
            &*previous.private_settlement_staged_locks,
            &*previous.private_settlement_lock_counts,
        )
        .map_err(|_| ColdError::new(220, "sumeragi_lanes"))?;
    }
    validate_replication_order_completion_anchors(&data.world, &data.block_hashes)
        .map_err(|_| ColdError::new(221, "replication_orders"))?;
    validate_musubi_resolver_checkpoint_anchors(&data.world, &data.block_hashes)
        .map_err(|_| ColdError::new(222, "musubi_resolver_index_checkpoints"))?;
    let _services = DecodedServices::decode(
        map,
        &mut data.world,
        &data.block_hashes,
        &data.canonical_runtime,
        StoragePolicy {
            execution: budget,
            membership: budget.clone(),
            lane_manifests: None,
            nexus: None,
        },
    )
    .map_err(|error| ColdError::phase(error, 271))?;
    validate_restored_crypto_policy(&data.world, data.block_hashes.len())
        .map_err(|_| ColdError::new(223, "parameters"))?;
    crate::smartcontracts::isi::multisig::validate_persisted_proposals(
        &data.world.view(),
        Some(&data.network_id),
    )
    .map_err(|_| ColdError::new(224, "smart_contract_state"))?;
    validate_sorafs_authority_versions(&data.world, &data.network_id, height, budget)
        .map_err(|_| ColdError::new(240, "sorafs_authority_heads"))?;
    validate_parliament_anonymous_tables(
        &data.world,
        &data.chain_id,
        &data.network_id,
        height,
        budget,
    )
    .map_err(|_| ColdError::new(241, "parliament_anonymous_attempts"))?;
    validate_tle_ovn_snapshot_network_v1(&data.world, &data.network_id)
        .map_err(|_| ColdError::new(242, "tle_key_sessions"))?;
    // A rekey can change an accumulator while preserving amounts. Read both
    // versions from their own storage and reject any stale derived record.
    let (entries, world_root) = if data.keyed_state {
        (None, None)
    } else {
        let (rows, root) = crate::state::taira_successor::capture(&data.world, budget)
            .map_err(|_| ColdError::new(225, "state_accumulator"))?;
        if data.world.state_accumulator.view().get() != &rows {
            return Err(ColdError::new(243, "state_accumulator"));
        }
        let previous = data
            .world
            .try_block_and_revert(budget)
            .map_err(|_| ColdError::new(401, "world"))?;
        let captured = crate::state::world_projection::WorldStateAccumulator::capture(&previous)
            .map_err(|_| ColdError::new(244, "state_accumulator"))?;
        if previous.state_accumulator.get() != &captured {
            return Err(ColdError::new(245, "state_accumulator"));
        }
        (Some(rows.entries()), Some(root))
    };
    let count = |n: usize| u64::try_from(n).map_err(|_| ColdError::new(226, "world"));
    Ok(ColdReadback {
        height,
        accounts: count(data.world.accounts.view().iter().count())?,
        assets: count(data.world.assets.view().iter().count())?,
        entries,
        world_root,
        keyed: data.keyed_state,
    })
}

// Repeat just the field decoding phase after a rejected restore. Never return
// the partially checked World. Failures in one family can affect another,
// notably when FI references a UID binding, so retain every refusal.
pub(in crate::state) fn inspect_contract_fields(
    input: &str,
    budget: &AllocationBudget,
) -> Result<Vec<ColdError>, StateRestoreError> {
    let mut state = SnapshotJsonMap::parse_admitted(input, "state", STATE_SNAPSHOT_FIELDS, budget)?;
    state.require_source_order(STATE_SNAPSHOT_FIELDS, "state")?;
    let mut map = state
        .remove("world")
        .ok_or_else(|| json::Error::missing_field("world"))?
        .into_object("world", canonical_world_field_order(), budget)?;
    map.omit_uninstalled_world_members()?;
    map.require_source_order(canonical_world_field_order(), "world")?;
    let chain: ChainId = take_required(&mut state, "chain_id")?;
    let network: NetworkId = take_required(&mut state, "network_id")?;
    let ivm = IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?;
    let seed = IvmSeed {
        ivm: &ivm,
        _marker: PhantomData,
    };
    let mut world = decode_world_fields_for_chain(budget, map, &seed, Some(&chain))?;
    let mut errors = Vec::new();
    let mut check = |code, refused| {
        if refused {
            errors.push(ColdError::new(code, "smart_contract_state"));
        }
    };
    {
        use crate::{
            smartcontracts::isi::{escrow, multisig},
            state::{asset_fi, asset_uid, asset_uid_enrollment, asset_uid_reader},
        };
        let view = world.view();
        check(
            246,
            multisig::validate_persisted_proposals(&view, Some(&network)).is_err(),
        );
        check(
            247,
            escrow::controlled::validate_persistence(&view).is_err(),
        );
        check(248, asset_uid::validate_persistence(&view).is_err());
        check(249, asset_fi::validate_persistence(&view).is_err());
        check(
            250,
            asset_uid_enrollment::validate_persistence(&view).is_err(),
        );
        check(251, asset_uid_reader::validate_persistence(&view).is_err());
    }
    check(
        252,
        crate::state::retail_daily_limit_state::validate_persistence(&mut world).is_err(),
    );
    Ok(errors)
}

fn typed<T: JsonDeserialize + JsonSerialize>(
    map: &SnapshotJsonMap<'_>,
    member: &'static str,
    _project: fn(&WorldData) -> &T,
) -> bool {
    map.get(member)
        .is_some_and(|value| value.decode_canonical::<T>(member).is_ok())
}

// Keep the diagnostics on the same Rust types as the storage fields. Dropping
// each value before moving on prevents a second complete World from accumulating.
pub(in crate::state) fn inspect_fields(
    input: &str,
    budget: &AllocationBudget,
) -> Result<Vec<ColdError>, ColdError> {
    let mut state = SnapshotJsonMap::parse_admitted(input, "state", STATE_SNAPSHOT_FIELDS, budget)
        .map_err(ColdError::decode)?;
    state
        .require_source_order(STATE_SNAPSHOT_FIELDS, "state")
        .map_err(|e| ColdError::decode(e.into()))?;
    let mut errors = Vec::new();
    macro_rules! check {
        ($name:expr, $read:expr) => {
            if $read.is_err() {
                errors.push(ColdError::new(230, $name));
            }
        };
    }
    macro_rules! state_fields {
        ($ty:ty; $($name:ident),* $(,)?) => {$(
            check!(stringify!($name), take_required::<$ty>(&mut state, stringify!($name)));
        )*};
    }
    state_fields!(ChainId; chain_id);
    state_fields!(NetworkId; network_id);
    state_fields!(Cell<SnapshotNexusRuntime>; nexus_runtime);
    state_fields!(Vec<HashOf<BlockHeader>>; block_hashes);
    state_fields!(native_execution_tip::NativeExecutionTipSnapshot; native_execution_tip);
    state_fields!(snapshot_storage::SnapshotStorage;
        public_lane_validators,public_lane_stake_shares,public_lane_stake_custody,public_lane_stake_reserves,
        space_directory_manifests,capacity_fee_ledger,capacity_disputes,provider_credit_ledger,
        soradns_directory_records,soradns_directory_pending,soradns_directory_history,
        soradns_directory_prev_of,soradns_directory_revocations,soradns_release_signers,
    );
    state_fields!(Cell<PricingScheduleRecord>; sorafs_pricing);
    state_fields!(Cell<Option<DirectoryId>>; soradns_directory_latest);
    state_fields!(Cell<DirectoryRotationPolicyV1>; soradns_rotation_policy);
    state_fields!(Cell<Option<u64>>; soradns_last_publish_ms);
    state_fields!(Cell<u64>; soradns_history_len);
    state_fields!(sccp_snapshot_state::SnapshotSccpState; sccp);
    for name in ["commit_topology", "prev_commit_topology"] {
        check!(name, take_topology_cell(&mut state, name));
    }
    let transactions = state
        .remove("transactions")
        .ok_or(ColdError::new(232, "transactions"))?;
    check!(
        "transactions",
        transactions.decode_transactions(budget.clone())
    );
    let mut world = state
        .remove("world")
        .ok_or(ColdError::new(233, "world"))?
        .into_object("world", canonical_world_field_order(), budget)
        .map_err(ColdError::decode)?;
    if let Err(error) = world.omit_uninstalled_world_members() {
        errors.push(ColdError::decode(error));
    } else if let Err(error) = world.require_source_order(canonical_world_field_order(), "world") {
        errors.push(ColdError::decode(error.into()));
    }
    macro_rules! world_fields {
        ($($member:ident),* $(,)?) => {$(
            if !typed(&world, stringify!($member), |row| &row.$member) {
                errors.push(ColdError::new(231, stringify!($member)));
            }
        )*};
    }
    world_fields! {
        peers, state_accumulator, domain_committees, domain_endorsement_policies,
        domain_endorsements, domain_endorsements_by_domain, domains, accounts,
        account_controllers, account_aliases, identifier_policies, fee_sponsor_programs,
        fee_sponsor_program_revisions, fee_sponsor_enrollments, fee_sponsor_vaults,
        fee_sponsor_budget_counters, identifier_claims, account_recovery_policies,
        account_recovery_requests, asset_definitions, asset_definition_alias_bindings,
        contract_alias_bindings, assets, account_rekey_records, asset_metadata, nfts, rwas,
        roles, account_permissions, account_roles, oracle_feeds, oracle_observations,
        oracle_history, oracle_provider_stats, oracle_disputes, oracle_changes,
        defi_oracle_attestations, twitter_bindings, twitter_bindings_by_uaid,
        viral_reward_budget, viral_campaign_budget, viral_daily_counters, viral_binding_claims,
        viral_escrows, viral_bonus_paid, axt_policies, axt_handle_counters,
        axt_asset_incarnations, asset_definition_direct_homes, axt_replay_ledger,
        axt_spend_nonce_ledger, axt_source_transfer_replay_ledger, axt_handle_budget_ledger,
        tx_sequences, executor, executor_data_model, external_event_buf, verifying_keys,
        verifying_keys_by_circuit, consensus_keys, consensus_keys_by_pk,
        private_dataspaces, pedersen_params, poseidon_params, runtime_change_sets,
        runtime_containments, runtime_definitions, runtime_selection, runtime_child_admin_state,
        privacy_consensus_policy, privacy_protocol_policies, kagemusha_wallet_ledger,
        private_settlement_governance, private_settlement_padding, private_settlement_pools,
        private_settlement_roots, private_settlement_nullifiers, private_settlement_outputs,
        private_settlement_staged_locks, private_settlement_receipts, private_settlement_aborts,
        sccp_risk, sccp_release_at, private_swap_pools, kaigi_calls, kaigi_roster_pages,
        kaigi_seats, kaigi_deposits, citizen_referenda, citizen_referendum_proposers, economic_records,
        priced_settlement_bundles,
        private_swap_head_locks, private_swap_transitions, privacy_pgc_accounts,
        privacy_pgc_pool_invariants, privacy_nullifiers, privacy_commitments, privacy_roots,
        privacy_root_heads, proofs, proof_tags, contract_manifests, contract_code,
        contract_code_uploads, contract_code_upload_chunks, contract_instances,
        contract_subject_bindings, smart_contract_state, musubi_packages,
        musubi_package_metadata, musubi_package_members, musubi_package_invitations,
        musubi_maintainer_directory, musubi_releases, musubi_archives,
        musubi_provider_bundle_attestations, musubi_archive_locations, musubi_locations_by_pin,
        musubi_locations_by_replication_order, musubi_locations_by_provider,
        musubi_archive_availability, musubi_archive_reverse_references, musubi_resolver_index,
        musubi_public_directory, musubi_aliases, musubi_alias_history,
        musubi_governance_decisions, soracloud_sequence_watermark, soracloud_service_revisions,
        soracloud_service_deployments, soracloud_app_infra_states, soracloud_service_runtime,
        soracloud_inrou_replica_runtime, soracloud_service_audit_events,
        soracloud_app_infra_audit_events, soracloud_service_state_entries,
        soracloud_decryption_request_records, soracloud_agent_apartments,
        soracloud_agent_apartment_audit_events, soracloud_training_jobs,
        soracloud_training_job_audit_events, soracloud_model_registries,
        soracloud_model_weight_versions, soracloud_model_weight_audit_events,
        soracloud_model_artifacts, soracloud_model_artifact_audit_events,
        soracloud_uploaded_model_bundles, soracloud_inrou_host_capabilities,
        soracloud_hf_sources, soracloud_hf_shared_lease_pools, soracloud_hf_shared_lease_members,
        soracloud_hf_shared_lease_audit_events, soracloud_inrou_service_placements,
        soracloud_mailbox_messages, soracloud_runtime_receipts, capacity_declarations,
        pin_manifests, replication_orders, provider_owners,
        provider_ingest_completion_authorities, zk_assets, elections, citizens,
        ministry_agenda_proposals, governance_proposals, governance_referenda, governance_locks,
        governance_slashes, governance_last_unlock_sweep_height, governance_unlock_stats,
        parliament_attempts, tle_key_sessions, tle_key_session_rosters,
        tle_key_session_lifecycles, tle_active_key_session, timed_ovn_evidence,
        validator_committee_transitions, global_beacon_dkg, global_beacon_active_session,
        global_beacon_latest_pulse, global_beacon_pulses, repo_agreements, settlement_receipts,
        bonds, bond_entitlements, manifest_aliases, content_bundles, content_chunks,
        asset_escrows, execution_proof_profiles, execution_proof_verifications, game_sessions,
        replay_game_sessions, game_partitions, account_signing_keys,
        account_signing_key_reservations, runtime_obligations, runtime_deferred_consents,
        runtime_amx_captures, runtime_game_transfers, c10_contract_manifests,
        c10_contract_profiles, c10_triggers, kagemusha_spartan_programs, runtime_retirements,
        runtime_escrow_captures, runtime_migrations, runtime_boundaries,
        sorafs_authority_proposals, sorafs_authority_heads, sorafs_authority_leases,
        parliament_anonymous_attempts, parliament_anonymous_registrations,
        parliament_anonymous_boards, parliament_anonymous_due,
        parliament_anonymous_runtime_enactments, nft_sale_offers, nft_custody_records,
        vpn_leases, merge_hint_roots, merge_global_state_root, da_pin_intents_by_ticket,
        da_pin_intents_by_alias, da_pin_intents_by_manifest, da_pin_intents_by_lane_epoch,
    }
    check!(
        "parameters",
        take_parameters_cell(&mut world, "parameters", budget)
    );
    check!(
        "consensus_schedule",
        take_native_consensus_schedule(&mut world, budget)
    );
    check!(
        "ram_lfe_program_policies",
        take_ram_lfe_program_policies(&mut world)
    );
    check!(
        "sumeragi_lanes",
        take_native_lane_custody(&mut world, budget)
    );
    check!("sumeragi_amx", take_global_amx(&mut world, budget));
    check!(
        "sumeragi_amx_participant",
        take_native_amx_participant(&mut world, budget)
    );
    check!(
        "global_beacon_key_sessions",
        take_native_beacon_sessions(&mut world, budget)
    );
    check!(
        "musubi_namespace_bindings",
        take_musubi_namespace_bindings(&mut world)
    );
    check!(
        "musubi_domain_ownership_generations",
        take_musubi_domain_ownership_generations(&mut world)
    );
    check!(
        "musubi_pin_outbox_high_waters",
        take_musubi_pin_outbox_high_waters(&mut world)
    );
    check!(
        "musubi_registry_policy",
        take_musubi_registry_policy(&mut world)
    );
    check!(
        "musubi_resolver_index_revision",
        take_musubi_resolver_index_revision(&mut world)
    );
    check!(
        "musubi_resolver_index_checkpoints",
        take_musubi_resolver_index_checkpoints(&mut world)
    );
    check!(
        "musubi_replication_shortfall_releases",
        take_musubi_replication_shortfall_releases(&mut world, budget)
    );
    if let Some(value) = world.get("triggers") {
        let ivm = IVM::try_new(0).map_err(|_| ColdError::new(402, "triggers"))?;
        let seed = IvmSeed::<TriggerSet> {
            ivm: &ivm,
            _marker: PhantomData,
        };
        check!(
            "triggers",
            seed.parse_trigger_set(value, world.uninstalled_children("triggers"))
        );
    }
    if let Some(value) = world.get("consensus_evidence") {
        check!("consensus_evidence", value.decode_evidence(budget));
    }
    if let Some(value) = world.get("runtime_generic_values") {
        check!(
            "runtime_generic_values",
            value.decode_carrier_store(budget, snapshot_storage::carrier::restore_carriers)
        );
    }
    if let Some(value) = world.get("runtime_generic_artifacts") {
        check!(
            "runtime_generic_artifacts",
            value.decode_carrier_store(budget, snapshot_storage::carrier::restore_artifacts)
        );
    }
    Ok(errors)
}
