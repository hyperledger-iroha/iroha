//! Shared executed native genesis fixtures for data-space and Unix deployment tests.

use iroha_config::parameters::actual::Governance;
use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, address::ChainDiscriminantGuard},
    block::{SignedBlock, consensus::SumeragiGenesisContextParameters},
    parameter::{Parameter, system::SumeragiConsensusMode},
};
use iroha_model_base::peer::PeerId;
use iroha_primitives::numeric::NumericSpec;
use std::{num::NonZeroU64, path::PathBuf};

use crate::taira::parliament_seating::{
    BallotCustody, CANONICAL_TAIRA_PROFILE, CITIZENS_PER_TRANSACTION, civic_genesis_instructions,
    fixture_ballot_custody,
};

// These fixed test-network pins are shared by every consumer of this executed fixture.
const CHAIN_ID: &str = "fc56984b-2be7-431d-840e-21514d1883f0";
const CHAIN_DISCRIMINANT: u16 = 369;

pub fn key(seed: u8, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm).expect("valid deterministic fixture seed")
}

#[derive(Clone)]
pub struct Fixture {
    pub(crate) block: SignedBlock,
    pub(crate) manifest: iroha_genesis::RawGenesisTransaction,
    pub(crate) genesis: KeyPair,
    pub(crate) canary: KeyPair,
    pub(crate) nexus_context: Vec<u8>,
}

pub fn fixture_staking_policy() -> iroha_data_model::block::consensus::PublicLaneStakingPolicy {
    let fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    iroha_genesis::default_staking_policy(
        fees.fee_asset_id,
        fees.fee_sink_account_id.clone(),
        fees.fee_sink_account_id,
    )
}

/// The founding selection with SCCP and citizen referenda, whose offices the fixture seats.
fn seated_recipe() -> iroha_data_model::parameter::CustomParameter {
    iroha_core::runtime::catalog::sccp_testnets_citizen_referenda_genesis_parameter_v1()
        .expect("compiled recipe")
}

impl Fixture {
    pub(crate) fn new() -> Self {
        static FIXTURE: std::sync::OnceLock<Fixture> = std::sync::OnceLock::new();
        FIXTURE.get_or_init(Self::build).clone()
    }

    pub(crate) fn build() -> Self {
        Self::build_with_epoch(20)
    }

    /// A signed Taira selection with referenda, ballot custody, citizens and SCCP committee.
    pub(crate) fn seated() -> Self {
        static FIXTURE: std::sync::OnceLock<Fixture> = std::sync::OnceLock::new();
        FIXTURE.get_or_init(|| Self::build_seated(false)).clone()
    }

    /// The same selection with a court member and an FHE governor.
    pub(crate) fn seated_with_offices() -> Self {
        static FIXTURE: std::sync::OnceLock<Fixture> = std::sync::OnceLock::new();
        FIXTURE.get_or_init(|| Self::build_seated(true)).clone()
    }

    fn build_seated(appoint: bool) -> Self {
        let recipe = seated_recipe();
        let custody = fixture_ballot_custody();
        let court =
            appoint.then(|| AccountId::new(key(103, Algorithm::Ed25519).public_key().clone()));
        let governor =
            appoint.then(|| AccountId::new(key(104, Algorithm::Ed25519).public_key().clone()));
        let governance = seated_governance(Some(&custody));
        let mut instructions = seated_citizen_instructions(&governance, NumericSpec::fractional(9));
        instructions.extend(civic_genesis_instructions(
            Some(&custody),
            court.as_ref(),
            governor.as_ref(),
            |_| false,
        ));
        Self::build_with_governance(
            20,
            vec![Parameter::Custom(recipe)],
            instructions,
            Some(&governance),
        )
    }

    pub(crate) fn build_with_epoch(epoch: u64) -> Self {
        Self::build_with_epoch_and_instructions(epoch, Vec::new())
    }

    pub(crate) fn build_with_epoch_and_instructions(
        epoch: u64,
        instructions: Vec<iroha_data_model::isi::InstructionBox>,
    ) -> Self {
        Self::build_with_governance(epoch, Vec::new(), instructions, None)
    }

    /// Build and execute the fixture genesis with these additional custom parameters.
    /// `governance`, when given, replaces the default `[gov]` settings the genesis executes with.
    pub(crate) fn build_with_governance(
        epoch: u64,
        parameters: Vec<Parameter>,
        instructions: Vec<iroha_data_model::isi::InstructionBox>,
        governance: Option<&Governance>,
    ) -> Self {
        let _profile = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
        let genesis = key(101, Algorithm::Ed25519);
        let canary = key(102, Algorithm::Ed25519);
        let topology = (110..114)
            .map(|seed| {
                let validator = key(seed, Algorithm::BlsNormal);
                iroha_genesis::GenesisTopologyEntry::new(
                    PeerId::new(validator.public_key().clone()),
                    iroha_crypto::bls_normal_pop_prove(validator.private_key()).unwrap(),
                )
            })
            .collect();
        let public_taira =
            !parameters.is_empty() && parameters.contains(&Parameter::Custom(seated_recipe()));
        let mut staking = fixture_staking_policy();
        let crypto = if public_taira {
            staking.unbonding_delay_ms = iroha_deploy::genesis::sccp::UNBONDING_DELAY_MS;
            staking.max_slash_bps = iroha_deploy::genesis::sccp::MAX_SLASH_BPS;
            iroha_deploy::sora_network::public_nexus_crypto_policy()
        } else {
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
                iroha_crypto::Algorithm::BlsNormal,
            ])
            .expect("explicit fixture policy")
        };
        let npos = iroha_data_model::parameter::system::SumeragiNposParameters {
            xor_asset_definition_id: staking.stake_asset_id.clone(),
            max_validators: 4,
            epoch_length_blocks: NonZeroU64::new(epoch).unwrap(),
            evidence_horizon_blocks: epoch,
            slashing_delay_blocks: 1,
            ..iroha_data_model::parameter::system::SumeragiNposParameters::default()
        };
        npos.validate().unwrap();
        let mut builder =
            iroha_genesis::GenesisBuilder::new_without_executor(CHAIN_ID.into(), ".", crypto)
                .with_staking_policy(staking)
                .expect("explicit fixture staking policy")
                .with_sumeragi_context_parameters(SumeragiGenesisContextParameters::recommended())
                .set_topology(topology)
                .append_parameter(Parameter::Sumeragi(
                    iroha_data_model::parameter::system::SumeragiParameter::EpochLengthBlocks(
                        NonZeroU64::new(epoch).unwrap(),
                    ),
                ))
                .append_parameter(Parameter::Custom(npos.into_custom_parameter()));
        for parameter in parameters {
            builder = builder.append_parameter(parameter);
        }
        if !instructions.is_empty() {
            // Genesis serializes topology registrations after a transaction's
            // explicit instructions. Staking must execute in the next batch,
            // after those peers and their consensus keys exist.
            builder = builder.next_transaction();
        }
        // Match the production limit on mint and bond deltas per transaction.
        let mut citizens = 0;
        for instruction in instructions {
            if citizens == CITIZENS_PER_TRANSACTION {
                builder = builder.next_transaction();
                citizens = 0;
            }
            if instruction
                .as_any()
                .is::<iroha_data_model::isi::governance::RegisterCitizen>()
            {
                citizens += 1;
            }
            builder = builder.append_instruction(instruction);
        }
        if public_taira {
            builder = builder.next_transaction();
            for instruction in validator_registrations() {
                builder = builder.append_instruction(instruction);
            }
        }
        let manifest = builder
            .build_raw()
            .unwrap()
            .with_chain_discriminant(CHAIN_DISCRIMINANT)
            .with_consensus_mode(SumeragiConsensusMode::Npos);
        let manifest = if public_taira {
            iroha_deploy::genesis::sccp::append_profile(manifest, [0x53; 32]).unwrap()
        } else {
            manifest
        };
        let manifest = manifest
            .with_consensus_meta()
            .expect("valid fixture consensus parameters");
        // Match Kagami's signing boundary: the unpublished draft may have unbound
        // policy commitments. Only the native validator's typed mismatch may supply
        // their actual values; the newly signed final fixture must pass unchanged.
        let (nexus_hash, execution_hash) = execute_fixture_genesis(&manifest, &genesis, governance)
            .map_or_else(
                |derived_policies| derived_policies,
                |(_, nexus, execution, _)| (nexus, execution),
            );
        let mut context = manifest.sumeragi_context_parameters();
        context.nexus_amx_context_hash = nexus_hash.into();
        context.execution_policy_hash = execution_hash.into();
        let manifest = manifest
            .with_sumeragi_context_parameters(context)
            .with_consensus_meta()
            .expect("valid fixture consensus parameters");
        let (mut block, final_nexus_hash, final_execution_hash, nexus_context) =
            execute_fixture_genesis(&manifest, &genesis, governance)
                .expect("newly signed fixture must reproduce both exact native policies");
        assert_eq!(nexus_hash, final_nexus_hash);
        assert_eq!(execution_hash, final_execution_hash);
        block
            .replace_signatures(
                iroha_data_model::block::BlockSignatures::try_from_iter([
                    iroha_data_model::block::BlockSignature::new(
                        0,
                        iroha_crypto::SignatureOf::try_from_hash(
                            genesis.private_key(),
                            block.hash(),
                        )
                        .unwrap(),
                    ),
                ])
                .expect("at most 31 block signatures"),
            )
            .unwrap();
        iroha_genesis::validate_prepared_genesis_bundle(
            &block.encode_wire().unwrap(),
            &manifest,
            genesis.public_key(),
            block.hash(),
        )
        .unwrap();
        // The same production validator called by assembly must accept this fixture.
        iroha_core::release_identity::genesis_identity(
            &block.encode_wire().unwrap(),
            genesis.public_key(),
        )
        .unwrap();
        Self {
            block,
            manifest,
            genesis,
            canary,
            nexus_context,
        }
    }
}

/// Match the seated validator's asset and escrow settings. The Taira voting
/// asset and ballot custody apply only when genesis enables citizen referenda.
fn seated_governance(custody: Option<&BallotCustody>) -> Governance {
    let profile: toml::Table = toml::from_str(CANONICAL_TAIRA_PROFILE).unwrap();
    let asset = |key: &str| profile["gov"][key].as_str().unwrap().parse().unwrap();
    let mut governance = Governance {
        citizenship_asset_id: asset("citizenship_asset_id"),
        citizenship_escrow_account: crate::taira::parliament_seating::fixture_citizenship_escrow(),
        ..Governance::default()
    };
    if let Some([(_, escrow), (_, receiver)]) = custody {
        governance.voting_asset_id = asset("voting_asset_id");
        governance.bond_escrow_account = escrow.clone();
        governance.slash_receiver_account = receiver.clone();
    }
    governance
}

/// Bond sixteen genesis citizens at the canonical Taira amount (`specs/sccp.md` §4.14.5)
/// using the asset and escrow in the signed governance policy.
fn seated_citizen_instructions(
    governance: &Governance,
    spec: NumericSpec,
) -> Vec<iroha_data_model::isi::InstructionBox> {
    use iroha_data_model::{
        asset::{AssetBalancePolicy, AssetDefinition},
        domain::Domain,
        isi::Register,
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::numeric::Quantity;

    let _profile = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    let asset = &governance.citizenship_asset_id;
    let citizens = (150_u8..166)
        .map(|seed| AccountId::new(key(seed, Algorithm::Ed25519).public_key().clone()))
        .collect::<Vec<_>>();
    let mut instructions: Vec<iroha_data_model::isi::InstructionBox> = vec![
        Register::domain(Domain::new(
            DomainId::parse_fully_qualified("universal.universal").unwrap(),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::new(
            asset.clone(),
            "xor",
            spec,
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
    ];
    instructions.extend(
        crate::taira::parliament_seating::citizen_genesis_instructions(
            &citizens,
            asset,
            crate::taira::parliament_seating::SeatingProfile::canonical()
                .unwrap()
                .citizenship_bond(),
            &Quantity::from(1_000_u32),
            Some(&governance.citizenship_escrow_account),
            None,
        )
        .unwrap(),
    );
    instructions
}

// Exercise the same public Core validation/execution boundary as Kagami. A raw
// GenesisBuilder proposal is not release evidence: only actual execution may
// populate results and determine the two signed consensus context commitments.
type FixtureGenesisResult = std::result::Result<(SignedBlock, Hash, Hash, Vec<u8>), (Hash, Hash)>;

pub fn execute_fixture_genesis(
    manifest: &iroha_genesis::RawGenesisTransaction,
    key: &KeyPair,
    governance: Option<&Governance>,
) -> FixtureGenesisResult {
    use iroha_config::{
        kura::InitMode,
        parameters::{actual, defaults},
    };
    use iroha_core::{
        block::ValidBlock,
        kura::Kura,
        query::store::LiveQueryStore,
        smartcontracts::isi::Registrable as _,
        state::{State, World},
        sumeragi::network_topology::Topology,
    };
    use iroha_data_model::{account::Account, domain::Domain};
    // Sign the same computed native policy as Kagami; the data-model fallback
    // constant is not the configured Core policy used by this execution fixture.
    let provisional = manifest
        .clone()
        .build_and_sign_with_da_proof_policies_and_confidential_policy_hash_at(
            key,
            None,
            Some(iroha_core::state::default_genesis_confidential_policy_hash()),
            1_000,
        )
        .unwrap();
    let authority = AccountId::new(key.public_key().clone());
    // World and State must share the same original finite execution pool.
    let execution_budget = iroha_core::state::AllocationBudget::new(
        iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
    );
    let world = World::try_with_execution_budget(
        [Domain::new(iroha_genesis::GENESIS_DOMAIN_ID.clone()).build(&authority)],
        [Account::new(authority.clone()).build(&authority)],
        [],
        &execution_budget,
    )
    .expect("initialize original World storage for native genesis fixture");
    let reprofile = |literal: &str| {
        iroha_data_model::account::address::AccountAddress::from_i105_for_discriminant(
            literal,
            Some(iroha_config::parameters::defaults::common::chain_discriminant()),
        )
        .unwrap()
        .to_i105_for_discriminant(CHAIN_DISCRIMINANT)
        .unwrap()
    };
    let nexus = iroha_config::parameters::actual::Nexus::default();
    // Monetary identities are typed original genesis parameters, independent of
    // the presentation discriminant used for node-local observer settings.

    let kura_config = actual::Kura {
        init_mode: InitMode::Strict,
        // The temporary constructor supplies and retains its isolated directory.
        store_dir: iroha_config::base::WithOrigin::inline(PathBuf::new()),
        max_disk_usage_bytes: defaults::kura::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::kura::BLOCKS_IN_MEMORY,
        native_context_archive_max_bytes:
            iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity:
            iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes:
            iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes:
            iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
        membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::kura::FASTPQ_ARTIFACT_POLICY,
        debug_output_new_blocks: false,
        fsync_mode: defaults::kura::FSYNC_MODE,
        fsync_interval: defaults::kura::FSYNC_INTERVAL,
    };
    let kura = Kura::new_temporary_with_configured_lane_catalog(
        &kura_config,
        &nexus.lane_config,
        &nexus.configured_lane_catalog,
    )
    .expect("initialize authenticated temporary Kura for native genesis");
    let mut state = State::try_new_with_chain_and_network_id_with_default_telemetry(
        execution_budget,
        world,
        kura,
        LiveQueryStore::start_test(),
        manifest.chain_id().clone(),
        NetworkId::from_genesis_hash(provisional.0.hash()),
    )
    .unwrap();
    // Match Kagami's configured startup: install the policy owner before any
    // runtime projection, then bind physical storage to this exact genesis network.
    let manifests = iroha_core::governance::manifest::LaneManifestRegistry::from_config(
        &nexus.lane_catalog,
        &nexus.governance,
        &nexus.registry,
    );
    manifests
        .validate_active_coverage_for_catalog(&nexus.lane_catalog)
        .unwrap();
    state.install_lane_manifests_for_testing(&std::sync::Arc::new(manifests));
    let mut pipeline = actual::Pipeline {
        workers: 1,
        ..actual::Pipeline::default()
    };
    pipeline.gas.tech_account_id = reprofile(&pipeline.gas.tech_account_id);
    state.set_pipeline(pipeline);
    state
        .prepare_configured_primary_geometry_anchor(&nexus.configured_lane_catalog)
        .expect("bind signed genesis network and configured primary geometry");
    state
        .restore_kura_lane_segments_before_startup_replay()
        .expect("restore authenticated primary before genesis execution");
    state
        .set_nexus_from_config(nexus)
        .expect("install the exact configured genesis Nexus baseline");
    state.set_crypto(actual::Crypto::default());
    if let Some(governance) = governance {
        state.set_gov(governance.clone());
    }
    let topology = Topology::new(
        iroha_core::sumeragi::startup::genesis_committee_peers(&provisional.0).unwrap(),
    );
    let root_scope = iroha_genesis::signed_genesis_consensus_metadata(&provisional.0)
        .unwrap()
        .sumeragi_context
        .root_scope;
    // Genesis timestamps advance one millisecond per transaction. Validate at
    // the signed block time so fixture execution cannot race the wall clock.
    let time_source =
        iroha_primitives::time::TimeSource::new_fixed(provisional.0.header().creation_time());
    let validation = ValidBlock::validate_signed_genesis(
        provisional.0,
        &topology,
        &authority,
        &time_source,
        &state,
        iroha_data_model::block::consensus::ConsensusMode::Npos,
        root_scope,
    )
    .unpack(|_| {});
    let (valid, staged) = match validation {
        Ok(executed) => executed,
        Err((block, error)) => {
            if let iroha_core::block::BlockValidationError::GenesisPolicyMismatch {
                actual_execution,
                actual_nexus,
                ..
            } = *error
            {
                return Err((actual_nexus, actual_execution));
            }
            let output_errors = block
                .failed_outputs()
                .map(|(index, reason)| format!("output[{index}]: {reason:?}"))
                .collect::<Vec<_>>();
            panic!(
                "native fixture genesis execution failed: {error:?}; {}",
                output_errors.join("; ")
            )
        }
    };
    let nexus_context = iroha_core::sumeragi::staged_genesis_nexus_amx_context_preimage(&staged);
    let nexus_hash = Hash::new(&nexus_context);
    let execution_hash =
        iroha_core::sumeragi::staged_genesis_execution_policy_hash(&staged).unwrap();
    drop(staged);
    Ok((valid.into(), nexus_hash, execution_hash, nexus_context))
}

pub fn deployment_genesis_fixture() -> (SignedBlock, KeyPair) {
    let fixture = Fixture::new();
    (fixture.block, fixture.genesis)
}

/// Reuse the exact executed genesis and independently checked native manifest binding.
pub fn deployment_validated_genesis_fixture() -> iroha_genesis::ValidatedGenesisBundle {
    let fixture = Fixture::new();
    iroha_genesis::validate_prepared_genesis_bundle(
        &fixture.block.encode_wire().unwrap(),
        &fixture.manifest,
        fixture.genesis.public_key(),
        fixture.block.hash(),
    )
    .unwrap()
}

/// Register the four stake authorities after the fixture has created XOR.
fn validator_registrations() -> Vec<iroha_data_model::isi::InstructionBox> {
    use iroha_data_model::{
        account::Account,
        asset::AssetId,
        isi::{ActivatePublicLaneValidator, Mint, Register, RegisterPublicLaneValidator},
    };
    use iroha_model_base::{metadata::Metadata, topology::LaneId};
    let staking = fixture_staking_policy();
    // Lane zero must satisfy both the staking policy and the global election floor.
    let bond = staking
        .min_validator_stake
        .max(iroha_data_model::parameter::system::SumeragiNposParameters::default().min_self_bond);
    let escrow = staking.stake_escrow_account_id;
    let stake_asset = staking.stake_asset_id;
    let mut instructions: Vec<iroha_data_model::isi::InstructionBox> =
        vec![Register::account(Account::new(escrow.clone())).into()];
    for seed in 110..114 {
        let validator = AccountId::new(key(seed + 20, Algorithm::Ed25519).public_key().clone());
        let peer = PeerId::new(key(seed, Algorithm::BlsNormal).public_key().clone());
        instructions.extend([
            Register::account(Account::new(validator.clone())).into(),
            Mint::asset_quantity(
                bond.clone(),
                AssetId::new(stake_asset.clone(), validator.clone()),
            )
            .into(),
            RegisterPublicLaneValidator::new(
                LaneId::SINGLE,
                validator.clone(),
                peer,
                validator.clone(),
                bond.clone(),
                Metadata::default(),
                iroha_data_model::nexus::PublicLaneMonetaryPlanV1::genesis_registration(
                    AssetId::new(stake_asset.clone(), validator.clone()),
                    AssetId::new(stake_asset.clone(), escrow.clone()),
                    bond.clone(),
                ),
            )
            .into(),
            ActivatePublicLaneValidator::new(LaneId::SINGLE, validator).into(),
        ]);
    }
    instructions
}

/// Execute and sign explicit active lane bindings with authority keys distinct from peer keys.
pub fn deployment_lane_genesis_fixture() -> (SignedBlock, KeyPair) {
    static FIXTURE: std::sync::OnceLock<Fixture> = std::sync::OnceLock::new();
    let fixture = FIXTURE.get_or_init(|| {
        use iroha_data_model::{
            asset::{AssetBalancePolicy, AssetDefinition},
            domain::Domain,
            isi::Register,
        };
        use iroha_model_base::domain::DomainId;

        let _profile = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
        let stake_asset = fixture_staking_policy().stake_asset_id;
        let mut instructions: Vec<iroha_data_model::isi::InstructionBox> = vec![
            Register::domain(Domain::new(
                DomainId::parse_fully_qualified("nexus.universal").unwrap(),
            ))
            .into(),
            Register::asset_definition(AssetDefinition::new(
                stake_asset.clone(),
                "Fixture stake",
                NumericSpec::fractional(9),
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        ];
        instructions.extend(validator_registrations());
        Fixture::build_with_epoch_and_instructions(20, instructions)
    });
    (fixture.block.clone(), fixture.genesis.clone())
}

#[test]
fn executed_lane_genesis_bonds_every_global_validator_at_the_required_minimum() {
    use iroha_data_model::{
        asset::AssetId, isi::RegisterPublicLaneValidator, nexus::PublicLaneMonetaryPlanV1,
        parameter::system::SumeragiNposParameters, transaction::Executable,
    };
    use iroha_model_base::topology::LaneId;

    let (block, _) = deployment_lane_genesis_fixture();
    let policy = fixture_staking_policy();
    let election = SumeragiNposParameters::default();
    let mut peers = std::collections::BTreeSet::new();
    for transaction in block.external_transactions() {
        let Executable::Instructions(instructions) = transaction.instructions() else {
            continue;
        };
        for instruction in instructions.iter() {
            let Some(registration) = instruction
                .as_any()
                .downcast_ref::<RegisterPublicLaneValidator>()
            else {
                continue;
            };
            assert_eq!(registration.lane_id, LaneId::SINGLE);
            assert!(peers.insert(registration.peer_id.clone()));
            let stake = &registration.initial_stake;
            assert!(stake >= &policy.min_validator_stake && stake >= &election.min_self_bond);
            assert!(stake == &policy.min_validator_stake || stake == &election.min_self_bond);
            assert_eq!(
                registration.monetary_plan,
                PublicLaneMonetaryPlanV1::genesis_registration(
                    AssetId::new(
                        policy.stake_asset_id.clone(),
                        registration.validator.clone()
                    ),
                    AssetId::new(
                        policy.stake_asset_id.clone(),
                        policy.stake_escrow_account_id.clone()
                    ),
                    stake.clone(),
                )
            );
        }
    }
    assert_eq!(peers.len(), 4);
}

#[test]
fn native_fixture_rejects_changed_signed_policies_after_draft_binding() {
    let _profile = ChainDiscriminantGuard::enter(CHAIN_DISCRIMINANT);
    let fixture = Fixture::new();
    let bound = fixture.manifest.sumeragi_context_parameters();
    let expected = (
        Hash::prehashed(bound.nexus_amx_context_hash),
        Hash::prehashed(bound.execution_policy_hash),
    );
    assert!(execute_fixture_genesis(&fixture.manifest, &fixture.genesis, None).is_ok());
    for change_execution in [true, false] {
        let mut changed = bound;
        let foreign = Hash::new(b"foreign signed fixture policy").into();
        if change_execution {
            changed.execution_policy_hash = foreign;
        } else {
            changed.nexus_amx_context_hash = foreign;
        }
        let manifest = fixture
            .manifest
            .clone()
            .with_sumeragi_context_parameters(changed)
            .with_consensus_meta()
            .expect("valid fixture consensus parameters");
        assert_eq!(
            execute_fixture_genesis(&manifest, &fixture.genesis, None).unwrap_err(),
            expected,
            "native execution must reject either changed commitment"
        );
    }
}

#[test]
fn a_fixture_founds_the_given_epoch_and_carries_the_given_instructions() {
    use iroha_data_model::{Level, isi::Log, parameter::system::SumeragiNposParameters};

    let note = Log::new(Level::INFO, "fixture".to_owned());
    let fixture = Fixture::build_with_epoch_and_instructions(9, vec![note.clone().into()]);
    let parameters = fixture.manifest.effective_parameters().unwrap();
    let npos = SumeragiNposParameters::from_custom_parameter(
        &parameters.custom()[&SumeragiNposParameters::parameter_id()],
    )
    .unwrap()
    .unwrap();
    assert_eq!(npos.epoch_length_blocks.get(), 9);
    let notes = fixture
        .manifest
        .instructions()
        .filter_map(|instruction| instruction.as_any().downcast_ref::<Log>())
        .collect::<Vec<_>>();
    assert_eq!(notes, [&note]);
}

#[test]
fn a_fixture_signs_the_given_parameters_and_governance_policy() {
    let recipe = iroha_core::runtime::catalog::citizen_referenda_genesis_parameter_v1().unwrap();
    let seated = Governance {
        citizenship_escrow_account: crate::taira::parliament_seating::fixture_citizenship_escrow(),
        ..Default::default()
    };
    let build = |governance| {
        Fixture::build_with_governance(
            20,
            vec![Parameter::Custom(recipe.clone())],
            Vec::new(),
            governance,
        )
    };
    let own = build(Some(&seated));
    let default = build(None);
    for fixture in [&own, &default] {
        let parameters = fixture.manifest.effective_parameters().unwrap();
        assert_eq!(parameters.custom().get(recipe.id()), Some(&recipe));
    }
    // Changing the citizenship escrow alone must change the signed execution policy.
    let policy = |fixture: &Fixture| {
        fixture
            .manifest
            .sumeragi_context_parameters()
            .execution_policy_hash
    };
    assert_ne!(policy(&own), policy(&default));
    assert_ne!(own.block.hash(), default.block.hash());
}

#[test]
fn seated_governance_uses_taira_xor_and_a_fresh_citizenship_escrow() {
    let seated = seated_governance(None);
    let default = Governance::default();
    assert_eq!(
        seated.citizenship_asset_id,
        fixture_staking_policy().stake_asset_id
    );
    assert_eq!(seated.voting_asset_id, default.voting_asset_id);
    assert_eq!(
        seated.citizenship_escrow_account,
        crate::taira::parliament_seating::fixture_citizenship_escrow()
    );
    assert_ne!(
        seated.citizenship_escrow_account,
        default.citizenship_escrow_account
    );
    assert_eq!(seated.bond_escrow_account, default.bond_escrow_account);
    assert_eq!(
        seated.slash_receiver_account,
        default.slash_receiver_account
    );
    assert_eq!(
        seated.citizenship_bond_amount,
        default.citizenship_bond_amount
    );
}

#[test]
fn referendum_governance_uses_taira_xor_and_the_fixture_ballot_custody() {
    let custody = fixture_ballot_custody();
    let governance = seated_governance(Some(&custody));
    assert_eq!(governance.citizenship_asset_id, governance.voting_asset_id);
    assert_eq!(
        governance.voting_asset_id.to_string(),
        crate::taira::DEFAULT_GAS_ASSET_ID
    );
    let [(_, escrow), (_, receiver)] = custody;
    assert_eq!(governance.bond_escrow_account, escrow);
    assert_eq!(governance.slash_receiver_account, receiver);
}

#[test]
fn seated_citizens_bond_in_an_asset_of_the_given_scale() {
    use iroha_data_model::{
        asset::AssetDefinition,
        isi::{Register, governance::RegisterCitizen, register::RegisterBox},
    };

    let governance = seated_governance(None);
    for spec in [NumericSpec::default(), NumericSpec::fractional(9)] {
        let instructions = seated_citizen_instructions(&governance, spec);
        let assets = instructions
            .iter()
            .filter_map(
                |instruction| match instruction.as_any().downcast_ref::<RegisterBox>() {
                    Some(RegisterBox::AssetDefinition(register)) => Some(register),
                    _ => instruction
                        .as_any()
                        .downcast_ref::<Register<AssetDefinition>>(),
                },
            )
            .map(|register| (&register.object.id, register.object.spec))
            .collect::<Vec<_>>();
        assert_eq!(assets, [(&governance.citizenship_asset_id, spec)]);
        let bonds = instructions
            .iter()
            .filter_map(|instruction| instruction.as_any().downcast_ref::<RegisterCitizen>())
            .map(|citizen| citizen.owner.clone())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(bonds.len(), 16);
    }
}
