//! `World`-related ISI implementations.

use iroha_data_model::smart_contract::manifest::{ContractManifest, ManifestProvenance};
use iroha_telemetry::metrics;

use super::prelude::*;
use crate::{
    prelude::*,
    state::{
        SmartContractCodeUploadChunkKey, SmartContractCodeUploadDescriptor,
        SmartContractCodeUploadKey, WorldTransaction, fee_sponsor_revision_safe_activation_height,
        nexus_active_lane_dataspace, nexus_active_lane_dataspace_at_height,
        nexus_catalog_geometry_lane_dataspace, public_lane_reward_record_matches_key,
        public_lane_validator_record_matches_key,
    },
};

/// Iroha Special Instructions that have `World` as their target.
#[allow(clippy::used_underscore_binding)]
pub mod isi {
    use core::{
        convert::{TryFrom, TryInto},
        time::Duration,
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        str::FromStr,
    };

    use base64::engine::Engine as _;
    use eyre::Result;
    use iroha_crypto::{
        Algorithm, Hash, Hash as CryptoHash, PublicKey, Signature, blake2::Blake2b512,
    };
    use iroha_executor_data_model::permission::{
        account::CanRegisterAccount,
        asset::{
            CanBurnAsset, CanBurnAssetWithDefinition, CanMintAsset, CanMintAssetWithDefinition,
            CanModifyAssetMetadata, CanModifyAssetMetadataWithDefinition, CanTransferAsset,
            CanTransferAssetWithDefinition,
        },
        asset_definition::{CanModifyAssetDefinitionMetadata, CanUnregisterAssetDefinition},
        domain::{CanModifyDomainMetadata, CanUnregisterDomain},
        governance::{CanEnactGovernance, CanManageVerifyingKeys},
        nexus::{
            CanEnrollFeeSponsorProgram, CanManageFeeSponsorProgram, CanWithdrawFeeSponsorProgram,
        },
        nft::{CanModifyNftMetadata, CanRegisterNft, CanTransferNft, CanUnregisterNft},
        smart_contract::CanRegisterSmartContractCode,
    };
    // Governance ISIs
    use iroha_data_model::isi::confidential;
    // Bring runtime upgrade ISIs into scope
    use iroha_data_model::isi::runtime_upgrade;
    use iroha_data_model::{
        Level,
        account::AccountController,
        asset::{
            AssetBalancePolicy, AssetBalanceScope,
            definition::{
                AssetConfidentialPolicy, ConfidentialPolicyMode, ConfidentialPolicyTransition,
            },
        },
        bridge as bridge_model,
        confidential::ConfidentialStatus,
        consensus::{ConsensusKeyId, ConsensusKeyRecord, ConsensusKeyRole, ConsensusKeyStatus},
        da::{pin_intent::DaPinIntentWithLocation, types::StorageTicketId},
        escrow::AssetEscrowStatus,
        events::data::{
            DataEvent,
            confidential::{
                ConfidentialEvent, ConfidentialShielded, ConfidentialTransferred,
                ConfidentialUnshielded,
            },
            governance::{
                GovernanceBallotAccepted, GovernanceBallotMode, GovernanceBallotRejected,
                GovernanceCitizenRegistered, GovernanceCitizenRevoked,
                GovernanceCitizenServiceRecorded, GovernanceCouncilPersisted, GovernanceEvent,
                GovernanceLockCreated, GovernanceLockExtended, GovernanceLockRestituted,
                GovernanceLockSlashed, GovernanceParliamentApprovalRecorded,
                GovernanceParliamentBallotRecorded, GovernanceParliamentSelected,
                GovernanceProposalEnacted, GovernanceProposalRejected, GovernanceProposalSubmitted,
                GovernanceReferendumClosed, GovernanceReferendumOpened, GovernanceSlashReason,
            },
            prelude::{
                AccountEvent, AccountPermissionChanged, AssetDefinitionEvent, BridgeEvent,
                MetadataChanged, TriggerEvent,
            },
            proof::{ProofEvent, ProofPruneOrigin, ProofPruned, ProofRejected, ProofVerified},
            runtime_upgrade::{
                RuntimeUpgradeActivated, RuntimeUpgradeCanceled, RuntimeUpgradeEvent,
                RuntimeUpgradeProposed,
            },
            smart_contract::{
                ContractCodeRegistered, ContractCodeRemoved, ContractInstanceActivated,
                ContractInstanceDeactivated, SmartContractEvent,
            },
            verifying_keys::{VerifyingKeyEvent, VerifyingKeyRegistered, VerifyingKeyUpdated},
        },
        governance::types::{
            AbiVersion, AtWindow, ContractAbiHash, ContractCodeHash, DeployContractProposal,
            GovernanceFinalizationEvidence, ParliamentBody, ProposalKind, RuntimeUpgradeProposal,
            SccpRouteGovernanceProposal, ValidationFeePayoutLifecycleProposal,
            ValidationFeePolicyProposal,
        },
        isi::{
            bridge, consensus_keys, endorsement,
            error::{InstructionExecutionError, InvalidParameterError, MathError, RepetitionError},
            governance as gov, nexus, smart_contract_code as scode, verifying_keys,
        },
        name::Name,
        nexus as nexus_model,
        nexus::{
            AxtProofEnvelope, DomainCommittee, DomainEndorsement, DomainEndorsementPolicy,
            DomainEndorsementRecord, FeeSponsorProgramRevisionKey, FeeSponsorVaultAllocationClaim,
            LANE_RELAY_FASTPQ_EFFECT_TYPE, LaneRelayEmergencyValidatorSet, LaneRelayEnvelopeRef,
            VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX,
            VerifiedFeeSponsorVaultAllocation, VerifiedLaneRelayRecord,
            fee_sponsor_vault_allocation_claim_digest, fee_sponsor_vault_source_state_root,
            lane_relay_fastpq_claim_digest,
        },
        parameter::{CustomParameter, CustomParameterId, Parameter},
        prelude::*,
        proof as proof_model,
        proof::{ProofId, VerifyingKeyId, VerifyingKeyRecord},
        query::error::FindError,
        runtime as runtime_model,
        smart_contract::{ContractAddress, ContractAlias, manifest::EntryPointKind},
        soracloud::{
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
            SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_GAS_SCHEDULE_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_GAS_SCHEDULE_ID_V1,
            SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
            SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1,
            SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
            soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1,
            soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1,
            soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1,
            soracloud_fhe_input_admission_public_inputs_schema_hash_v1,
        },
        validation_fee::{
            VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1, ValidationFeeFinalizationEvidenceV1,
            ValidationFeeGovernanceVotingModeV1, ValidationFeeGovernanceWindowV1,
            ValidationFeeParliamentAuthorizationV1, ValidationFeePayoutLifecycleReferenceV1,
            ValidationFeePlainElectorateRulesV1, ValidationFeePlainElectorateSnapshotV1,
            ValidationFeePolicyRegistryEntryV1, ValidationFeePolicyRegistryV1,
            ValidationFeePolicyV1, ValidationFeeTreasuryPayoutBindingV1,
        },
        zk::{
            BackendTag, OpenVerifyEnvelope as ZkOpenVerifyEnvelope,
            OpenVerifyEnvelopeValidationError, StarkFriOpenProofV1,
        },
    };
    #[cfg(test)]
    use iroha_primitives::numeric::NumericSpec;
    use iroha_primitives::{
        json::Json,
        numeric::{Numeric, Quantity},
        unique_vec::PushResult,
    };
    #[cfg(feature = "telemetry")]
    use iroha_telemetry::metrics::GovernanceManifestActivation;
    use mv::storage::StorageReadOnly;
    #[cfg(feature = "zk-stark")]
    use proof_model::VerifyingKeyBox;
    use sha2::Digest as _;

    use super::*;
    use crate::{
        governance::draw::{self, derive_parliament_bodies},
        smartcontracts::{
            code::fetch_bound_contract_record,
            isi::{
                asset::isi as asset_isi,
                triggers::{
                    isi::register_trigger_internal,
                    set::{ExecutableRef, SetReadOnly as _},
                    specialized::LoadedActionTrait as _,
                    trigger_is_enabled,
                },
            },
        },
        state::{
            CitizenshipRecord, ElectionState, GovernanceLockCustody, GovernanceLockRecord,
            GovernancePipeline, GovernanceProposalRecord, GovernanceProposalStatus,
            GovernanceReferendumMode, GovernanceReferendumRecord, GovernanceReferendumStatus,
            GovernanceStageApprovals, SccpVerifierWorkV1, ZkAssetState, ZkAssetVerifierBinding,
            derive_validator_key_id,
        },
        sumeragi::status::{
            PeerKeyPolicyRejectReason, record_consensus_key, record_peer_key_policy_reject,
        },
        zk::{self as core_zk, confidential_v2, hash_vk},
    };

    fn ensure_metadata_value(
        metadata: &mut Metadata,
        key: &Name,
        value: iroha_primitives::json::Json,
    ) -> Result<(), Error> {
        if let Some(existing) = metadata.get(key) {
            if existing != &value {
                return Err(invalid_parameter(format!(
                    "trigger metadata `{key}` does not match contract deployment context"
                )));
            }
            return Ok(());
        }
        metadata.insert(key.clone(), value);
        Ok(())
    }

    struct TriggerCallbackContract {
        contract_address: ContractAddress,
        contract_alias: Option<ContractAlias>,
        code_hash: Hash,
        code_bytes: Vec<u8>,
    }

    fn invalid_parameter(message: impl Into<String>) -> Error {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message.into().into(),
        ))
    }

    fn invariant(message: &str) -> Error {
        invariant_boxed(message.into())
    }

    fn invariant_boxed(message: Box<str>) -> Error {
        InstructionExecutionError::InvariantViolation(message)
    }

    fn missing_permission_error(name: &'static str, payload: Json) -> Error {
        FindError::Permission(Box::new(Permission::new(name.into(), payload))).into()
    }

    fn validate_ivm_heap_parameter(parameter: &Parameter) -> Result<(), Error> {
        use iroha_data_model::parameter::SmartContractParameter;

        let (name, limit) = match parameter {
            Parameter::SmartContract(SmartContractParameter::Memory(limit)) => {
                ("smart_contract.memory", limit.get())
            }
            Parameter::Executor(SmartContractParameter::Memory(limit)) => {
                ("executor.memory", limit.get())
            }
            _ => return Ok(()),
        };
        if limit > iroha_data_model::parameter::system::IVM_HEAP_MAX_BYTES {
            return Err(invalid_parameter(format!(
                "{name} exceeds the ABI V1 heap window: {limit} > {} bytes",
                iroha_data_model::parameter::system::IVM_HEAP_MAX_BYTES
            )));
        }
        Ok(())
    }

    #[derive(crate::json_macros::JsonDeserialize)]
    struct GovernedGasRate {
        asset: String,
        units_per_gas: u64,
        twap_local_per_xor: Option<String>,
        liquidity_profile: Option<String>,
        volatility_class: Option<String>,
    }

    fn validate_governed_pipeline_gas_parameter(custom: &CustomParameter) -> Result<(), Error> {
        let parameter_id = CustomParameterId(
            "ivm_gas_units_per_gas"
                .parse()
                .expect("static pipeline gas parameter id"),
        );
        if custom.id() != &parameter_id {
            return Ok(());
        }

        let rates = custom
            .payload()
            .try_into_any_norito::<Vec<GovernedGasRate>>()
            .map_err(|_| {
                invalid_parameter("ivm_gas_units_per_gas must be a list of gas-rate objects")
            })?;
        let mut assets = BTreeSet::new();
        for rate in rates {
            let asset = AssetDefinitionId::parse_address_literal(&rate.asset).map_err(|error| {
                invalid_parameter(format!(
                    "invalid ivm_gas_units_per_gas asset `{}`: {error}",
                    rate.asset
                ))
            })?;
            if rate.asset != asset.canonical_address() {
                return Err(invalid_parameter(format!(
                    "ivm_gas_units_per_gas asset `{}` is not a canonical asset definition address",
                    rate.asset
                )));
            }
            if !assets.insert(asset) {
                return Err(invalid_parameter(format!(
                    "ivm_gas_units_per_gas contains duplicate asset `{}`",
                    rate.asset
                )));
            }
            // A zero rate is an intentional convention for signature-bound gas that is
            // settled by the Nexus component rather than a second pipeline transfer.
            let _units_per_gas = rate.units_per_gas;
            if let Some(value) = rate.twap_local_per_xor.as_deref() {
                let twap = Numeric::from_str(value).map_err(|error| {
                    invalid_parameter(format!(
                        "invalid ivm_gas_units_per_gas twap `{value}` for asset `{}`: {error}",
                        rate.asset
                    ))
                })?;
                if twap <= Numeric::zero() {
                    return Err(invalid_parameter(format!(
                        "invalid ivm_gas_units_per_gas twap `{value}` for asset `{}`: value must be positive",
                        rate.asset
                    )));
                }
            }
            if let Some(value) = rate.liquidity_profile.as_deref()
                && iroha_config::parameters::actual::GasLiquidity::from_str(value).is_err()
            {
                return Err(invalid_parameter(format!(
                    "invalid ivm_gas_units_per_gas liquidity `{value}` for asset `{}`",
                    rate.asset
                )));
            }
            if let Some(value) = rate.volatility_class.as_deref()
                && iroha_config::parameters::actual::GasVolatility::from_str(value).is_err()
            {
                return Err(invalid_parameter(format!(
                    "invalid ivm_gas_units_per_gas volatility `{value}` for asset `{}`",
                    rate.asset
                )));
            }
        }
        Ok(())
    }

    fn validate_reputation_archive_retention_request(
        custom: &CustomParameter,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        use iroha_data_model::sorafs::reputation::ReputationFinalizedArchiveRetentionRequestV1;

        let Some(next) = ReputationFinalizedArchiveRetentionRequestV1::from_custom_parameter(
            custom,
        )
        .map_err(|error| {
            invalid_parameter(format!(
                "invalid finalized-reputation archive retention request: {error}"
            ))
        })?
        else {
            return Ok(());
        };
        if &next.chain_id != &state_transaction.chain_id {
            return Err(invalid_parameter(
                "finalized-reputation archive retention request targets another chain",
            ));
        }
        if next.compact_through.height >= state_transaction.block_height() {
            return Err(invalid_parameter(
                "finalized-reputation archive retention target must precede its authorizing block",
            ));
        }
        let target_index = usize::try_from(next.compact_through.height)
            .ok()
            .and_then(|height| height.checked_sub(1))
            .ok_or_else(|| {
                invalid_parameter(
                    "finalized-reputation archive retention target height is not representable",
                )
            })?;
        let target_hash = state_transaction
            .block_hashes()
            .get(target_index)
            .map(|hash| *hash.as_ref())
            .ok_or_else(|| {
                invalid_parameter(
                    "finalized-reputation archive retention target is not a committed ancestor",
                )
            })?;
        if target_hash != next.compact_through.block_hash {
            return Err(invalid_parameter(
                "finalized-reputation archive retention target hash is not the committed ancestor",
            ));
        }

        let parameter_id = ReputationFinalizedArchiveRetentionRequestV1::parameter_id();
        let previous = state_transaction
            .world
            .parameters
            .get()
            .custom()
            .get(&parameter_id)
            .map(|previous| {
                ReputationFinalizedArchiveRetentionRequestV1::from_custom_parameter(previous)
                    .map_err(|error| {
                        invalid_parameter(format!(
                            "active finalized-reputation archive retention request is malformed: {error}"
                        ))
                    })?
                    .ok_or_else(|| {
                        invalid_parameter(
                            "active finalized-reputation archive retention parameter changed identity",
                        )
                    })
            })
            .transpose()?;
        ReputationFinalizedArchiveRetentionRequestV1::validate_transition(previous.as_ref(), &next)
            .map_err(|error| {
                invalid_parameter(format!(
                    "invalid finalized-reputation archive retention transition: {error}"
                ))
            })
    }

    fn parse_trigger_callback_alias_namespace(namespace: &str) -> Result<ContractAlias, Error> {
        if namespace.contains("::") {
            return namespace.parse().map_err(|err| {
                invalid_parameter(format!(
                    "invalid cross-contract trigger callback namespace `{namespace}`: {err}"
                ))
            });
        }

        ContractAlias::from_components(namespace, None, "universal").map_err(|err| {
            invalid_parameter(format!(
                "invalid cross-contract trigger callback namespace `{namespace}`: {err}"
            ))
        })
    }

    fn resolve_trigger_callback_contract_address(
        state_transaction: &StateTransaction<'_, '_>,
        namespace: &str,
    ) -> Result<ContractAddress, Error> {
        let namespace = namespace.trim();
        if namespace.is_empty() {
            return Err(invalid_parameter(
                "cross-contract trigger callback namespace must not be empty",
            ));
        }
        if let Ok(contract_address) = namespace.parse() {
            return Ok(contract_address);
        }

        let alias = parse_trigger_callback_alias_namespace(namespace)?;
        let Some(contract_address) = state_transaction
            .world
            .contract_aliases
            .get(&alias)
            .cloned()
        else {
            return Err(invalid_parameter(format!(
                "cross-contract trigger callback namespace `{namespace}` does not resolve to an active contract alias"
            )));
        };
        let now_ms = state_transaction.block_unix_timestamp_ms();
        match state_transaction
            .world
            .contract_alias_bindings
            .get(&contract_address)
        {
            Some(binding) if binding.alias == alias && !binding.is_grace_expired_at(now_ms) => {
                Ok(contract_address)
            }
            Some(_) => Err(invalid_parameter(format!(
                "cross-contract trigger callback namespace `{namespace}` resolves to an expired or stale contract alias"
            ))),
            None => Ok(contract_address),
        }
    }

    fn resolve_trigger_callback_contract(
        state_transaction: &StateTransaction<'_, '_>,
        namespace: Option<&str>,
        contract_address: &ContractAddress,
        code_hash: Hash,
        code_bytes: &[u8],
    ) -> Result<TriggerCallbackContract, Error> {
        let Some(namespace) = namespace else {
            return Ok(TriggerCallbackContract {
                contract_address: contract_address.clone(),
                contract_alias: None,
                code_hash,
                code_bytes: code_bytes.to_vec(),
            });
        };

        let target_address =
            resolve_trigger_callback_contract_address(state_transaction, namespace)?;
        let Some(record) = crate::smartcontracts::code::fetch_bound_contract_record(
            state_transaction,
            &target_address,
        ) else {
            return Err(invalid_parameter(format!(
                "cross-contract trigger callback namespace `{}` resolved to inactive contract `{}`",
                namespace.trim(),
                target_address
            )));
        };

        Ok(TriggerCallbackContract {
            contract_address: record.contract_address,
            contract_alias: record.contract_alias,
            code_hash: record.code_hash,
            code_bytes: record.code_bytes,
        })
    }

    fn validate_trigger_callback_dispatch(
        trigger_id: &TriggerId,
        metadata: &Metadata,
        code_bytes: &[u8],
    ) -> Result<(), Error> {
        crate::executor::validate_trigger_call_execution_context(metadata, code_bytes).map_err(
            |err| {
                invalid_parameter(format!(
                    "invalid trigger `{trigger_id}` callback dispatch metadata: {err}"
                ))
            },
        )
    }

    fn register_manifest_triggers(
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
        contract_address: &ContractAddress,
        contract_subject: &AccountId,
        code_bytes: &[u8],
        manifest: &ContractManifest,
    ) -> Result<(), Error> {
        let Some(entrypoints) = manifest.entrypoints.as_ref() else {
            return Ok(());
        };
        let has_triggers = entrypoints
            .iter()
            .any(|entrypoint| !entrypoint.triggers.is_empty());
        if !has_triggers {
            return Ok(());
        }
        let code_hash = manifest.code_hash.ok_or_else(|| {
            invalid_parameter("contract manifest missing code_hash for trigger registration")
        })?;

        for entrypoint in entrypoints {
            for descriptor in &entrypoint.triggers {
                let callback_contract = resolve_trigger_callback_contract(
                    state_transaction,
                    descriptor.callback.namespace.as_deref(),
                    contract_address,
                    code_hash,
                    code_bytes,
                )?;
                let code_hash_string = callback_contract.code_hash.to_string();
                let trigger_id_string = descriptor.id.to_string();
                let mut metadata = descriptor.metadata.clone();
                let address_key = Name::from_str("contract_address").expect("static metadata key");
                let alias_key = Name::from_str("contract_alias").expect("static metadata key");
                let namespace_key =
                    Name::from_str("contract_callback_namespace").expect("static metadata key");
                let ep_key = Name::from_str("contract_entrypoint").expect("static metadata key");
                let code_key = Name::from_str("contract_code_hash").expect("static metadata key");
                let trigger_key = Name::from_str("contract_trigger_id").expect("static metadata");
                ensure_metadata_value(
                    &mut metadata,
                    &address_key,
                    iroha_primitives::json::Json::from(callback_contract.contract_address.as_str()),
                )?;
                if let Some(contract_alias) = callback_contract.contract_alias.as_ref() {
                    let alias_string = contract_alias.to_string();
                    ensure_metadata_value(
                        &mut metadata,
                        &alias_key,
                        iroha_primitives::json::Json::from(alias_string.as_str()),
                    )?;
                }
                if let Some(namespace) = descriptor.callback.namespace.as_deref() {
                    ensure_metadata_value(
                        &mut metadata,
                        &namespace_key,
                        iroha_primitives::json::Json::from(namespace.trim()),
                    )?;
                }
                ensure_metadata_value(
                    &mut metadata,
                    &ep_key,
                    iroha_primitives::json::Json::from(descriptor.callback.entrypoint.as_str()),
                )?;
                ensure_metadata_value(
                    &mut metadata,
                    &code_key,
                    iroha_primitives::json::Json::from(code_hash_string.as_str()),
                )?;
                ensure_metadata_value(
                    &mut metadata,
                    &trigger_key,
                    iroha_primitives::json::Json::from(trigger_id_string.as_str()),
                )?;
                validate_trigger_callback_dispatch(
                    &descriptor.id,
                    &metadata,
                    callback_contract.code_bytes.as_ref(),
                )?;

                let trigger_authority = descriptor
                    .authority
                    .clone()
                    .unwrap_or_else(|| contract_subject.clone());
                let action = iroha_data_model::trigger::action::Action::new(
                    Executable::ContractCall(
                        iroha_data_model::transaction::executable::ContractInvocation {
                            contract_address: callback_contract.contract_address,
                            expected_code_hash: callback_contract.code_hash,
                            entrypoint: descriptor.callback.entrypoint.clone(),
                            arguments: None,
                        },
                    ),
                    descriptor.repeats,
                    trigger_authority,
                    descriptor.filter.clone(),
                )
                .with_metadata(metadata);
                let trigger = Trigger::new(descriptor.id.clone(), action);
                // The lifecycle path may register only a manifest trigger owned
                // by this contract's exact derived subject. The subject account
                // must already exist. Explicit unrelated authorities continue
                // through normal CanRegisterTrigger authorization.
                register_trigger_internal(
                    authority,
                    state_transaction,
                    trigger,
                    Some(contract_subject),
                )?;
            }
        }
        Ok(())
    }

    fn remove_contract_manifest_triggers(
        state_transaction: &mut StateTransaction<'_, '_>,
        code_hash: &Hash,
    ) {
        let trigger_ids: Vec<TriggerId> = state_transaction
            .world
            .contract_manifests
            .get(code_hash)
            .and_then(|manifest| manifest.entrypoints.as_ref())
            .map(|entrypoints| {
                entrypoints
                    .iter()
                    .flat_map(|entrypoint| {
                        entrypoint
                            .triggers
                            .iter()
                            .map(|descriptor| descriptor.id.clone())
                    })
                    .collect()
            })
            .unwrap_or_default();
        for trigger_id in trigger_ids {
            if state_transaction.world.triggers.remove(&trigger_id) {
                crate::smartcontracts::isi::triggers::isi::remove_trigger_associated_permissions(
                    state_transaction,
                    &trigger_id,
                );
                state_transaction
                    .world
                    .emit_events(Some(TriggerEvent::Deleted(trigger_id)));
            }
        }
    }

    fn has_permission(world: &WorldTransaction<'_, '_>, who: &AccountId, name: &str) -> bool {
        if world
            .account_permissions
            .get(who)
            .is_some_and(|perms| perms.iter().any(|p| p.name() == name))
        {
            return true;
        }
        world
            .account_roles_iter(who)
            .filter_map(|role_id| world.roles.get(role_id))
            .any(|role| {
                role.permissions
                    .iter()
                    .any(|permission| permission.name() == name)
            })
    }

    #[inline]
    fn ensure_permission(
        world: &WorldTransaction<'_, '_>,
        authority: &AccountId,
        name: &'static str,
    ) -> Result<(), Error> {
        if has_permission(world, authority, name) {
            Ok(())
        } else {
            Err(invariant_boxed(format!("not permitted: {name}").into()))
        }
    }

    fn has_exact_permission(
        world: &WorldTransaction<'_, '_>,
        who: &AccountId,
        required: &Permission,
    ) -> bool {
        if world
            .account_permissions
            .get(who)
            .is_some_and(|permissions| permissions.iter().any(|permission| permission == required))
        {
            return true;
        }
        world
            .account_roles_iter(who)
            .filter_map(|role_id| world.roles.get(role_id))
            .any(|role| {
                role.permissions
                    .iter()
                    .any(|permission| permission == required)
            })
    }

    fn can_manage_verifying_keys(world: &WorldTransaction<'_, '_>, authority: &AccountId) -> bool {
        let required: Permission = CanManageVerifyingKeys.into();
        has_exact_permission(world, authority, &required)
    }

    const VERIFIED_LANE_RELAY_CONTRACT_MAP_STATE: &str = "VerifiedLaneRelays";

    fn encode_pointer_abi_tlv(
        pointer_type: ivm::PointerType,
        payload: &[u8],
    ) -> Result<Vec<u8>, String> {
        let len = u32::try_from(payload.len())
            .map_err(|_| "pointer-ABI payload exceeds u32 length".to_owned())?;
        let mut out = Vec::with_capacity(7 + payload.len() + CryptoHash::LENGTH);
        out.extend_from_slice(&(pointer_type as u16).to_be_bytes());
        out.push(1);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
        let hash: [u8; CryptoHash::LENGTH] = CryptoHash::new(payload).into();
        out.extend_from_slice(&hash);
        Ok(out)
    }

    fn exact_pointer_abi_tlv_payload(
        payload: &[u8],
    ) -> Result<Option<(ivm::PointerType, &[u8])>, String> {
        if payload.len() < 7 + CryptoHash::LENGTH {
            return Ok(None);
        }
        let inner_len =
            u32::from_be_bytes([payload[3], payload[4], payload[5], payload[6]]) as usize;
        let total_len = 7usize
            .checked_add(inner_len)
            .and_then(|len| len.checked_add(CryptoHash::LENGTH))
            .ok_or_else(|| "pointer-ABI envelope length overflow".to_owned())?;
        if total_len != payload.len() {
            return Ok(None);
        }
        let tlv = ivm::validate_tlv_bytes(payload)
            .map_err(|err| format!("invalid pointer-ABI envelope: {err}"))?;
        Ok(Some((tlv.type_id, tlv.payload)))
    }

    fn verified_lane_relay_record_json_payload<'a>(payload: &'a [u8]) -> Result<&'a [u8], String> {
        let Some((outer_type, outer_payload)) = exact_pointer_abi_tlv_payload(payload)? else {
            return Ok(payload);
        };
        if outer_type != ivm::PointerType::NoritoBytes {
            return Err(format!(
                "verified lane relay state wrapper has type {outer_type:?}, expected NoritoBytes"
            ));
        }
        let Some((inner_type, inner_payload)) = exact_pointer_abi_tlv_payload(outer_payload)?
        else {
            return Err("verified lane relay state wrapper is missing inner pointer value".into());
        };
        if inner_type != ivm::PointerType::Blob {
            return Err(format!(
                "verified lane relay state wrapper contains type {inner_type:?}, expected Blob"
            ));
        }
        Ok(inner_payload)
    }

    fn verified_lane_relay_state_key(relay_ref: &LaneRelayEnvelopeRef) -> Result<StatePath, Error> {
        let key = relay_ref.relay_state_key();
        StatePath::from_str(&key)
            .map_err(|_| invalid_parameter("invalid verified lane relay state key").into())
    }

    fn verified_lane_relay_contract_map_state_key(
        relay_state_key: &StatePath,
    ) -> Result<StatePath, Error> {
        let abi_name = Name::from_str(relay_state_key.as_ref()).map_err(|_| {
            invalid_parameter(
                "verified lane relay state key cannot be represented by the Name pointer ABI",
            )
        })?;
        let key_payload = norito::encode_canonical(&abi_name).map_err(|err| {
            invalid_parameter(format!("verified lane relay map key encode failed: {err}"))
        })?;
        let pointer_body =
            encode_pointer_abi_tlv(ivm::PointerType::Name, &key_payload).map_err(|err| {
                invalid_parameter(format!(
                    "verified lane relay map key pointer encode failed: {err}"
                ))
            })?;

        let digest: [u8; 32] = CryptoHash::new(&pointer_body).into();
        let mut path = String::with_capacity(VERIFIED_LANE_RELAY_CONTRACT_MAP_STATE.len() + 1 + 64);
        path.push_str(VERIFIED_LANE_RELAY_CONTRACT_MAP_STATE);
        path.push('/');
        use core::fmt::Write as _;
        for byte in &digest {
            let _ = write!(&mut path, "{byte:02x}");
        }
        StatePath::from_str(&path)
            .map_err(|_| invalid_parameter("invalid verified lane relay map state key").into())
    }

    fn encode_verified_lane_relay_record_state(
        record: &VerifiedLaneRelayRecord,
    ) -> Result<Vec<u8>, String> {
        let json = Json::try_new(record.clone())
            .map_err(|err| format!("verified lane relay JSON encode failed: {err}"))?;
        norito::to_bytes(&json)
            .map_err(|err| format!("verified lane relay state encode failed: {err}"))
    }

    fn encode_verified_lane_relay_record_contract_map_state(
        record: &VerifiedLaneRelayRecord,
    ) -> Result<Vec<u8>, String> {
        let json_payload = encode_verified_lane_relay_record_state(record)?;
        let blob = encode_pointer_abi_tlv(ivm::PointerType::Blob, &json_payload)?;
        encode_pointer_abi_tlv(ivm::PointerType::NoritoBytes, &blob)
    }

    fn decode_verified_lane_relay_record_state(
        payload: &[u8],
    ) -> Result<VerifiedLaneRelayRecord, String> {
        let json_payload = verified_lane_relay_record_json_payload(payload)?;
        let json: Json = norito::decode_from_bytes(json_payload)
            .map_err(|err| format!("verified lane relay JSON decode failed: {err}"))?;
        norito::json::from_slice(json.get().as_bytes())
            .map_err(|err| format!("verified lane relay JSON materialization failed: {err}"))
    }

    fn load_verified_lane_relay_record(
        state_ro: &impl StateReadOnly,
        relay_ref: &LaneRelayEnvelopeRef,
    ) -> std::result::Result<
        VerifiedLaneRelayRecord,
        iroha_data_model::query::error::QueryExecutionFail,
    > {
        let key = verified_lane_relay_state_key(relay_ref).map_err(|err| {
            iroha_data_model::query::error::QueryExecutionFail::Conversion(err.to_string())
        })?;
        let payload = state_ro
            .world()
            .smart_contract_state()
            .get(&key)
            .ok_or(iroha_data_model::query::error::QueryExecutionFail::NotFound)?;
        let record = decode_verified_lane_relay_record_state(payload).map_err(|err| {
            iroha_data_model::query::error::QueryExecutionFail::Conversion(format!(
                "verified lane relay decode failed: {err}"
            ))
        })?;
        if record.relay_ref != *relay_ref {
            return Err(
                iroha_data_model::query::error::QueryExecutionFail::Conversion(
                    "verified lane relay record/key mismatch".to_owned(),
                ),
            );
        }
        Ok(record)
    }

    fn verified_fee_sponsor_vault_allocation_state_key(
        program_id: &nexus_model::FeeSponsorProgramId,
        asset_definition_id: &AssetDefinitionId,
        lease_id: &CryptoHash,
    ) -> Result<StatePath, Error> {
        let key = VerifiedFeeSponsorVaultAllocation::state_key_for(
            program_id,
            asset_definition_id,
            lease_id,
        );
        StatePath::from_str(&key).map_err(|_| {
            invalid_parameter("invalid verified fee sponsor vault allocation state key").into()
        })
    }

    fn encode_verified_fee_sponsor_vault_allocation_state(
        record: &VerifiedFeeSponsorVaultAllocation,
    ) -> Result<Vec<u8>, String> {
        let json = Json::try_new(record.clone())
            .map_err(|err| format!("verified fee sponsor vault JSON encode failed: {err}"))?;
        norito::to_bytes(&json)
            .map_err(|err| format!("verified fee sponsor vault state encode failed: {err}"))
    }

    fn decode_verified_fee_sponsor_vault_allocation_state(
        payload: &[u8],
    ) -> Result<VerifiedFeeSponsorVaultAllocation, String> {
        let json: Json = norito::decode_from_bytes(payload)
            .map_err(|err| format!("verified fee sponsor vault JSON decode failed: {err}"))?;
        norito::json::from_slice(json.get().as_bytes())
            .map_err(|err| format!("verified fee sponsor vault JSON materialization failed: {err}"))
    }

    fn fee_sponsor_vault_allocation_conflicts_on_live_route(
        existing: &VerifiedFeeSponsorVaultAllocation,
        candidate: &VerifiedFeeSponsorVaultAllocation,
        at_height: u64,
    ) -> bool {
        existing != candidate
            && existing.program_id == candidate.program_id
            && existing.program_revision == candidate.program_revision
            && existing.asset_definition_id == candidate.asset_definition_id
            && existing.source_dataspace_id == candidate.source_dataspace_id
            && existing.expires_at_height >= at_height
    }

    fn fee_sponsor_vault_allocation_usage(
        world: &impl crate::state::WorldReadOnly,
        lease_id: &CryptoHash,
        settled: bool,
    ) -> Result<Quantity, String> {
        let raw = if settled {
            VerifiedFeeSponsorVaultAllocation::settled_usage_state_key_for(lease_id)
        } else {
            VerifiedFeeSponsorVaultAllocation::usage_state_key_for(lease_id)
        };
        let key = StatePath::from_str(&raw)
            .map_err(|_| "invalid verified fee sponsor allocation usage key".to_owned())?;
        world.smart_contract_state().get(&key).map_or_else(
            || Ok(Quantity::zero()),
            |payload| {
                norito::decode_from_bytes(payload).map_err(|err| {
                    format!("verified fee sponsor allocation usage decode failed: {err}")
                })
            },
        )
    }

    fn locked_fee_sponsor_vault_capacity(
        world: &impl crate::state::WorldReadOnly,
        program_id: &nexus_model::FeeSponsorProgramId,
        asset_definition_id: &AssetDefinitionId,
        at_height: u64,
    ) -> Result<Quantity, String> {
        let mut locked = Quantity::zero();
        for (key, payload) in world.smart_contract_state().iter() {
            if !key
                .to_string()
                .starts_with(VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX)
            {
                continue;
            }
            let record = decode_verified_fee_sponsor_vault_allocation_state(payload)?;
            if &record.program_id != program_id
                || &record.asset_definition_id != asset_definition_id
                || record.expires_at_height < at_height
            {
                continue;
            }
            let executed = fee_sponsor_vault_allocation_usage(world, &record.lease_id, false)?;
            let settled = fee_sponsor_vault_allocation_usage(world, &record.lease_id, true)?;
            let spent = core::cmp::max(executed, settled);
            let remaining = record
                .verified_allocation
                .checked_sub(&spent)
                .map_err(|_| {
                    format!(
                        "verified fee sponsor allocation `{}` is overspent",
                        record.lease_id
                    )
                })?;
            locked = locked.checked_add(&remaining).map_err(|_| {
                "verified fee sponsor allocation lock arithmetic overflow".to_owned()
            })?;
        }
        Ok(locked)
    }

    fn fee_sponsor_program_has_unsettled_relay_usage(
        world: &impl crate::state::WorldReadOnly,
        program_id: &nexus_model::FeeSponsorProgramId,
    ) -> Result<bool, String> {
        for (key, payload) in world.smart_contract_state().iter() {
            if !key
                .to_string()
                .starts_with(VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX)
            {
                continue;
            }
            let record = decode_verified_fee_sponsor_vault_allocation_state(payload)?;
            if &record.program_id != program_id {
                continue;
            }
            let executed = fee_sponsor_vault_allocation_usage(world, &record.lease_id, false)?;
            let settled = fee_sponsor_vault_allocation_usage(world, &record.lease_id, true)?;
            if executed > settled {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn protected_contract_namespaces(
        state_transaction: &StateTransaction<'_, '_>,
    ) -> BTreeSet<String> {
        let Ok(name) = core::str::FromStr::from_str("gov_protected_namespaces") else {
            return BTreeSet::new();
        };
        let id = CustomParameterId(name);
        let params = state_transaction.world.parameters.get();
        params
            .custom()
            .get(&id)
            .and_then(|custom| custom.payload().try_into_any_norito::<Vec<String>>().ok())
            .map(|namespaces| {
                namespaces
                    .into_iter()
                    .map(|namespace| namespace.trim().to_owned())
                    .filter(|namespace| !namespace.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn ensure_contract_lifecycle_authority(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let required: Permission = CanRegisterSmartContractCode.into();
        if !has_exact_permission(&state_transaction.world, authority, &required) {
            return Err(invariant_boxed(
                format!("not permitted: {}", required.name()).into(),
            ));
        }
        Ok(())
    }

    fn ensure_contract_binding_governance(
        authority: &AccountId,
        contract_address: &ContractAddress,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_contract_lifecycle_authority(authority, state_transaction)?;
        let protected = protected_contract_namespaces(state_transaction);
        let address_dataspace = contract_address.dataspace_id().ok();
        let protected_address = protected.contains("*")
            || protected.contains(contract_address.as_str())
            || address_dataspace.is_some_and(|dataspace_id| {
                protected.contains(&format!("dataspace:{}", dataspace_id.as_u64()))
                    || protected.iter().any(|namespace| {
                        state_transaction
                            .nexus
                            .dataspace_catalog
                            .by_alias(namespace)
                            .is_some_and(|entry| entry.id == dataspace_id)
                    })
            });
        let governance_permission: Permission = CanEnactGovernance.into();
        if protected_address
            && !has_exact_permission(&state_transaction.world, authority, &governance_permission)
        {
            return Err(invariant("not permitted: CanEnactGovernance"));
        }
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn validate_consensus_key_record(
        record: &ConsensusKeyRecord,
        sumeragi: &iroha_data_model::parameter::system::SumeragiParameters,
        expected_replaces: Option<&ConsensusKeyId>,
        block_height: u64,
        allow_activation_fast_path: bool,
    ) -> Result<(), Error> {
        if record.activation_height < block_height {
            return Err(invalid_parameter(
                "consensus key activation height cannot be in the past",
            ));
        }
        let activation_guard = block_height.saturating_add(sumeragi.key_activation_lead_blocks);
        if record.activation_height < activation_guard
            && !(allow_activation_fast_path && record.activation_height == block_height)
        {
            return Err(invalid_parameter(
                "consensus key activation height violates lead-time policy",
            ));
        }
        if let Some(expiry) = record.expiry_height {
            if expiry <= record.activation_height {
                return Err(invalid_parameter(
                    "consensus key expiry must exceed activation height",
                ));
            }
        }
        if let Some(expected) = expected_replaces {
            if record.replaces.as_ref() != Some(expected) {
                return Err(invalid_parameter(
                    "rotation must reference the key being replaced",
                ));
            }
        } else if record.replaces.is_some() {
            return Err(invalid_parameter(
                "new consensus key must not declare a replacement",
            ));
        }

        let render_list = |values: &[String]| -> String {
            if values.is_empty() {
                "[]".to_owned()
            } else {
                format!("[{}]", values.join(", "))
            }
        };

        let mut allowed_algorithms: Vec<String> = sumeragi
            .key_allowed_algorithms
            .iter()
            .map(ToString::to_string)
            .collect();
        allowed_algorithms.sort();
        allowed_algorithms.dedup();

        let algo = record.public_key.try_algorithm().map_err(|err| {
            invalid_parameter(format!("consensus key public key is malformed: {err}"))
        })?;
        if !sumeragi.key_allowed_algorithms.contains(&algo) {
            return Err(invalid_parameter(format!(
                "consensus key algorithm {algo} is not allowed; allowed: {}",
                render_list(&allowed_algorithms)
            )));
        }

        match algo {
            Algorithm::BlsNormal => {
                let Some(pop) = record.pop.as_deref() else {
                    return Err(invalid_parameter(
                        "BLS proof-of-possession required for consensus key",
                    ));
                };
                if let Err(err) = iroha_crypto::bls_normal_pop_verify(&record.public_key, pop) {
                    return Err(invalid_parameter(format!(
                        "invalid BLS proof-of-possession: {err}"
                    )));
                }
            }
            Algorithm::BlsSmall => {
                let Some(pop) = record.pop.as_deref() else {
                    return Err(invalid_parameter(
                        "BLS proof-of-possession required for consensus key",
                    ));
                };
                if let Err(err) = iroha_crypto::bls_small_pop_verify(&record.public_key, pop) {
                    return Err(invalid_parameter(format!(
                        "invalid BLS proof-of-possession: {err}"
                    )));
                }
            }
            _ => {
                if record.pop.is_some() {
                    return Err(invalid_parameter(
                        "proof-of-possession is only valid for BLS consensus keys",
                    ));
                }
            }
        }

        if sumeragi.key_require_hsm && record.hsm.is_none() {
            return Err(invalid_parameter("HSM binding required for consensus key"));
        }

        let mut allowed_hsm_providers: Vec<String> = sumeragi.key_allowed_hsm_providers.clone();
        allowed_hsm_providers.sort();
        allowed_hsm_providers.dedup();
        if let Some(hsm) = &record.hsm {
            if !sumeragi
                .key_allowed_hsm_providers
                .iter()
                .any(|provider| provider == &hsm.provider)
            {
                return Err(invalid_parameter(format!(
                    "HSM provider {} is not allowed; allowed providers: {}",
                    hsm.provider,
                    render_list(&allowed_hsm_providers)
                )));
            }
        }

        if matches!(record.status, ConsensusKeyStatus::Disabled) {
            return Err(invalid_parameter(
                "cannot register a consensus key with Disabled status",
            ));
        }

        Ok(())
    }

    fn upsert_consensus_key(
        world: &mut WorldTransaction<'_, '_>,
        id: &ConsensusKeyId,
        record: ConsensusKeyRecord,
    ) {
        let pk = record.public_key.to_string();
        world.consensus_keys.insert(id.clone(), record);

        let mut by_pk = world
            .consensus_keys_by_pk
            .get(&pk)
            .cloned()
            .unwrap_or_default();
        if !by_pk.contains(id) {
            by_pk.push(id.clone());
            world.consensus_keys_by_pk.insert(pk, by_pk);
        }
    }

    fn decode_open_verify_envelope(proof: &proof_model::ProofBox) -> Option<ZkOpenVerifyEnvelope> {
        let backend = proof.backend.as_str();
        if !core_zk::is_production_verify_backend_label(backend) {
            return None;
        }
        norito::decode_canonical::<ZkOpenVerifyEnvelope>(&proof.bytes).ok()
    }

    struct VotePublicInputs {
        columns: Vec<Vec<[u8; 32]>>,
        envelope: ZkOpenVerifyEnvelope,
    }

    fn normalize_halo2_circuit_id(raw: &str) -> Option<String> {
        core_zk::normalize_halo2_ipa_circuit_id(raw)
    }

    fn circuit_id_matches(backend: &str, record_id: &str, env_id: &str) -> bool {
        let is_admissible = |circuit_id: &str| {
            circuit_id.len() <= iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
                && iroha_data_model::zk::open_verify_circuit_id_is_portable(circuit_id)
                && !iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
                    circuit_id,
                )
        };
        if !is_admissible(record_id) || !is_admissible(env_id) {
            return false;
        }
        if core_zk::production_verify_backend_tag(backend) == Some(BackendTag::Halo2IpaPasta) {
            if !core_zk::halo2_open_verify_circuit_id_matches_backend(backend, record_id)
                || !core_zk::halo2_open_verify_circuit_id_matches_backend(backend, env_id)
            {
                return false;
            }
            match (
                normalize_halo2_circuit_id(record_id),
                normalize_halo2_circuit_id(env_id),
            ) {
                (Some(rec), Some(env)) => rec == env,
                _ => record_id == env_id,
            }
        } else if core_zk::is_stark_fri_v1_backend(backend) {
            match (
                normalize_stark_fri_circuit_id(backend, record_id),
                normalize_stark_fri_circuit_id(backend, env_id),
            ) {
                (Some(rec), Some(env)) => rec == env,
                _ => record_id == env_id,
            }
        } else {
            record_id == env_id
        }
    }

    const VOTING_BALLOT_CIRCUIT_ID: &str = core_zk::GOVERNANCE_BALLOT_CIRCUIT_ID_V1;
    const VOTING_TALLY_CIRCUIT_ID: &str = core_zk::GOVERNANCE_TALLY_CIRCUIT_ID_V1;

    fn voting_circuit_matches(backend: &str, record_circuit_id: &str, expected_id: &str) -> bool {
        if core_zk::production_verify_backend_tag(backend) != Some(BackendTag::Halo2IpaPasta) {
            // The STARK/FRI Binding AIR proves only generic public-data
            // consistency. A `vote-ballot` or `vote-tally` label does not turn
            // that AIR into a semantic governance circuit.
            return false;
        }
        // Admit only semantic circuits from the closed production registry.
        // The registry intentionally has no governance entries until distinct
        // ballot and tally circuits have been independently reviewed.
        circuit_id_matches(backend, record_circuit_id, expected_id)
    }

    fn ensure_voting_circuit_role(
        label: &str,
        backend: &str,
        record_circuit_id: &str,
        expected_id: &str,
    ) -> Result<(), Error> {
        if !voting_circuit_matches(backend, record_circuit_id, expected_id) {
            return Err(invariant_boxed(
                format!("{label} verifying key circuit mismatch").into(),
            ));
        }
        Ok(())
    }

    fn is_no_trusted_setup_halo2_backend_id(backend: &str) -> bool {
        core_zk::production_verify_backend_tag(backend) == Some(BackendTag::Halo2IpaPasta)
    }

    fn ensure_production_verifying_key_backend_id(backend: &str) -> Result<(), Error> {
        if core_zk::is_production_claim_backend_label(backend) {
            return Err(invalid_parameter(
                "production-claim verifying key backends are not supported",
            ));
        }
        if core_zk::is_trusted_setup_backend_label(backend) {
            return Err(invalid_parameter(
                "trusted-setup verifying key backends are not supported",
            ));
        }
        if core_zk::is_developer_only_backend_label(backend) {
            return Err(invalid_parameter(
                "developer-only verifying key backends are not supported",
            ));
        }
        if !core_zk::is_production_verify_backend_label(backend) {
            return Err(invalid_parameter(
                "unsupported verifying key backends are not supported",
            ));
        }
        Ok(())
    }

    #[derive(Clone, Copy)]
    struct SoracloudFheStarkVerifierProfile {
        label: &'static str,
        circuit_id: &'static str,
        version: u16,
        gas_schedule_id: &'static str,
        public_inputs_schema_hash: fn() -> [u8; 32],
    }

    const SORACLOUD_FHE_STARK_VERIFIER_PROFILES: &[SoracloudFheStarkVerifierProfile] = &[
        SoracloudFheStarkVerifierProfile {
            label: "FHE input admission",
            circuit_id: SORACLOUD_FHE_INPUT_ADMISSION_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_INPUT_ADMISSION_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_INPUT_ADMISSION_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash: soracloud_fhe_input_admission_public_inputs_schema_hash_v1,
        },
        SoracloudFheStarkVerifierProfile {
            label: "FHE bootstrap-key",
            circuit_id: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_BOOTSTRAP_KEY_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_bootstrap_key_proof_public_inputs_schema_hash_v1,
        },
        SoracloudFheStarkVerifierProfile {
            label: "FHE full-bootstrap material",
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_FULL_BOOTSTRAP_MATERIAL_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_full_bootstrap_material_proof_public_inputs_schema_hash_v1,
        },
        SoracloudFheStarkVerifierProfile {
            label: "FHE full-bootstrap execution",
            circuit_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_CIRCUIT_ID_V1,
            version: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_VERSION_V1,
            gas_schedule_id: SORACLOUD_FHE_FULL_BOOTSTRAP_EXECUTION_PROOF_GAS_SCHEDULE_ID_V1,
            public_inputs_schema_hash:
                soracloud_fhe_full_bootstrap_execution_proof_public_inputs_schema_hash_v1,
        },
    ];

    fn validate_soracloud_fhe_stark_verifying_key_records(
        id: &VerifyingKeyId,
        record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        for profile in SORACLOUD_FHE_STARK_VERIFIER_PROFILES {
            validate_soracloud_fhe_stark_verifying_key_record(id, record, *profile)?;
        }
        Ok(())
    }

    fn validate_soracloud_fhe_stark_verifying_key_record(
        id: &VerifyingKeyId,
        record: &VerifyingKeyRecord,
        profile: SoracloudFheStarkVerifierProfile,
    ) -> Result<(), Error> {
        if id.name != profile.circuit_id && record.circuit_id != profile.circuit_id {
            return Ok(());
        }
        if id.name != profile.circuit_id {
            return Err(invalid_parameter(format!(
                "{} verifying key id name must use the canonical v1 circuit",
                profile.label
            )));
        }
        if !core_zk::is_stark_fri_v1_backend(id.backend.as_str()) {
            return Err(invalid_parameter(format!(
                "{} verifying key id backend must target STARK/FRI v1",
                profile.label
            )));
        }
        if record.namespace != "soracloud" {
            return Err(invalid_parameter(format!(
                "{} verifying key must be in the soracloud namespace",
                profile.label
            )));
        }
        if record.backend != BackendTag::Stark {
            return Err(invalid_parameter(format!(
                "{} verifying key must use STARK backend",
                profile.label
            )));
        }
        if record.curve != "goldilocks" {
            return Err(invalid_parameter(format!(
                "{} verifying key must use goldilocks STARK field",
                profile.label
            )));
        }
        if record.circuit_id != profile.circuit_id {
            return Err(invalid_parameter(format!(
                "{} verifying key must use the canonical v1 circuit",
                profile.label
            )));
        }
        if record.version != u32::from(profile.version) {
            return Err(invalid_parameter(format!(
                "{} verifying key must use the canonical v1 circuit version",
                profile.label
            )));
        }
        if record.public_inputs_schema_hash != (profile.public_inputs_schema_hash)() {
            return Err(invalid_parameter(format!(
                "{} verifying key public-input schema mismatch",
                profile.label
            )));
        }
        if record.gas_schedule_id.as_deref() != Some(profile.gas_schedule_id) {
            return Err(invalid_parameter(format!(
                "{} verifying key must use the canonical gas_schedule_id",
                profile.label
            )));
        }
        if let Some(vk) = &record.key {
            #[cfg(feature = "zk-stark")]
            validate_soracloud_fhe_stark_verifying_key_payload(profile, vk)?;
            #[cfg(not(feature = "zk-stark"))]
            let _ = vk;
        }
        if record.status == ConfidentialStatus::Active && record.key.is_none() {
            return Err(invalid_parameter(format!(
                "{} active verifying key bytes missing",
                profile.label
            )));
        }
        Ok(())
    }

    #[cfg(feature = "zk-stark")]
    fn validate_soracloud_fhe_stark_verifying_key_payload(
        profile: SoracloudFheStarkVerifierProfile,
        vk: &VerifyingKeyBox,
    ) -> Result<(), Error> {
        let payload: crate::zk_stark::StarkFriVerifyingKeyV1 = norito::decode_canonical(&vk.bytes)
            .map_err(|_| {
                invalid_parameter(format!(
                    "{} verifying key has invalid STARK payload",
                    profile.label
                ))
            })?;
        crate::zk_stark::validate_stark_fri_canonical_verifying_key_payload(
            &payload,
            profile.circuit_id,
            profile.label,
        )
        .map_err(invalid_parameter)?;
        Ok(())
    }

    fn production_claim_proof_backend_error() -> Error {
        invalid_parameter("production-claim proof backends are not supported").into()
    }

    fn unsupported_proof_backend_error() -> Error {
        invalid_parameter("unsupported proof backends are not supported").into()
    }

    fn ensure_open_verify_circuit_id_is_admitted_v1(
        backend: &str,
        circuit_id: &str,
    ) -> Result<(), Error> {
        if circuit_id.len() > iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
            || !iroha_data_model::zk::open_verify_circuit_id_is_portable(circuit_id)
        {
            return Err(invalid_parameter(
                "generic OpenVerify circuit_id must be a bounded portable identifier",
            )
            .into());
        }
        if iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
            circuit_id,
        ) {
            return Err(invalid_parameter(
                "generic OpenVerify circuit_id uses a reserved privacy protocol label",
            )
            .into());
        }
        if core_zk::production_verify_backend_tag(backend) == Some(BackendTag::Halo2IpaPasta)
            && !core_zk::halo2_open_verify_circuit_id_matches_backend(backend, circuit_id)
        {
            return Err(invalid_parameter(
                "Halo2 OpenVerify circuit_id is not in the production circuit registry",
            )
            .into());
        }
        Ok(())
    }

    fn normalize_stark_fri_circuit_id(backend: &str, raw: &str) -> Option<String> {
        if raw.len() > iroha_data_model::zk::OPEN_VERIFY_DEFAULT_MAX_CIRCUIT_ID_BYTES
            || !iroha_data_model::zk::open_verify_circuit_id_is_portable(raw)
            || iroha_data_model::zk::open_verify_circuit_id_uses_reserved_privacy_protocol_label_v1(
                raw,
            )
        {
            return None;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == backend {
            return None;
        }
        if let Some(rest) = trimmed.strip_prefix(backend) {
            if let Some(rest) = rest.strip_prefix(':') {
                return (!rest.is_empty()).then(|| trimmed.to_string());
            }
            if let Some(rest) = rest.strip_prefix('/') {
                return (!rest.is_empty()).then(|| format!("{backend}:{rest}"));
            }
        }
        Some(format!("{backend}:{trimmed}"))
    }

    fn validate_open_verify_envelope_metadata(
        label: &str,
        backend: &str,
        envelope: &ZkOpenVerifyEnvelope,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        envelope
            .validate_for_admission()
            .map_err(|err| open_verify_envelope_validation_error(label, err))?;
        if !open_verify_backend_tag_matches(backend, vk_record.backend) {
            return Err(invariant_boxed(
                format!("{label} verifying key backend mismatch").into(),
            ));
        }
        if !circuit_id_matches(backend, &vk_record.circuit_id, &envelope.circuit_id) {
            return Err(invariant_boxed(
                format!("{label} verifying key circuit mismatch").into(),
            ));
        }
        if vk_record.public_inputs_schema_hash != [0u8; 32] {
            let observed_hash: [u8; 32] = CryptoHash::new(&envelope.public_inputs).into();
            if observed_hash != vk_record.public_inputs_schema_hash {
                return Err(invariant_boxed(
                    format!("{label} public inputs schema hash mismatch").into(),
                ));
            }
        }
        if envelope.vk_hash != vk_record.commitment {
            return Err(invariant_boxed(
                format!("{label} verifying key commitment mismatch").into(),
            ));
        }
        Ok(())
    }

    fn open_verify_envelope_validation_error(
        label: &str,
        err: OpenVerifyEnvelopeValidationError,
    ) -> InstructionExecutionError {
        let msg = match err {
            OpenVerifyEnvelopeValidationError::ZeroVerifierKeyHash => {
                format!("{label} OpenVerifyEnvelope verifier-key hash must be non-zero")
            }
            OpenVerifyEnvelopeValidationError::NonEmptyAux => {
                format!("{label} envelope auxiliary bytes must be empty")
            }
            _ => format!("{label} invalid OpenVerifyEnvelope: {err}"),
        };
        invariant_boxed(msg.into())
    }

    fn validate_confidential_v2_open_verify_envelope_metadata(
        label: &str,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
        expected_public_inputs: &[u8],
    ) -> Result<(), Error> {
        let envelope: ZkOpenVerifyEnvelope = norito::decode_canonical(&attachment.proof.bytes)
            .map_err(|_| {
                invariant_boxed(format!("{label} proof must use OpenVerifyEnvelope payload").into())
            })?;
        envelope
            .validate_for_admission()
            .map_err(|err| open_verify_envelope_validation_error(label, err))?;
        if envelope.backend != BackendTag::Halo2IpaPasta {
            return Err(invariant_boxed(
                format!("{label} unexpected OpenVerifyEnvelope backend tag").into(),
            ));
        }
        if envelope.public_inputs != expected_public_inputs {
            return Err(invariant_boxed(
                format!("{label} public inputs schema mismatch").into(),
            ));
        }
        if envelope.circuit_id != vk_record.circuit_id {
            return Err(invariant_boxed(
                format!("{label} verifying key circuit mismatch").into(),
            ));
        }
        let circuit_key = (vk_record.circuit_id.clone(), vk_record.version);
        match state_transaction
            .world
            .verifying_keys_by_circuit
            .get(&circuit_key)
        {
            Some(active_id) if active_id == &attachment.vk_ref => {}
            _ => {
                return Err(invariant_boxed(
                    format!("{label} verifying key circuit/version not active").into(),
                ));
            }
        }
        validate_open_verify_envelope_metadata(
            label,
            attachment.backend.as_str(),
            &envelope,
            vk_record,
        )
    }

    fn enforce_vk_max_proof_bytes(
        label: &str,
        vk_record: &VerifyingKeyRecord,
        proof_len: usize,
    ) -> Result<(), Error> {
        let max = vk_record.max_proof_bytes;
        if max > 0 && proof_len > usize::try_from(max).unwrap_or(usize::MAX) {
            return Err(invalid_parameter(format!(
                "{label} proof exceeds verifying key max_proof_bytes"
            )));
        }
        Ok(())
    }

    fn zk_binding_record(
        state_transaction: &StateTransaction<'_, '_>,
        binding: Option<&ZkAssetVerifierBinding>,
    ) -> Option<VerifyingKeyRecord> {
        binding.and_then(|binding| {
            state_transaction
                .world
                .verifying_keys
                .get(&binding.id)
                .cloned()
        })
    }

    fn asset_uses_confidential_transfer_v2(
        state_transaction: &StateTransaction<'_, '_>,
        st: &ZkAssetState,
    ) -> bool {
        zk_binding_record(state_transaction, st.vk_transfer.as_ref()).is_some_and(|record| {
            confidential_v2::is_confidential_transfer_v2_circuit_id(&record.circuit_id)
        })
    }

    fn trim_confidential_root_history(st: &mut ZkAssetState, cap: usize) {
        let max_keep = cap.max(1);
        let len = st.root_history.len();
        if len > max_keep {
            st.root_history.drain(0..(len - max_keep));
        }
    }

    pub(in crate::smartcontracts::isi) fn push_confidential_commitment_for_asset(
        st: &mut ZkAssetState,
        commitment: [u8; 32],
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<[u8; 32], Error> {
        if asset_uses_confidential_transfer_v2(state_transaction, st) {
            push_confidential_commitment_with_v2_root(
                st,
                commitment,
                state_transaction.zk.root_history_cap,
            )
        } else {
            Ok(st.push_commitment(commitment, state_transaction.zk.root_history_cap))
        }
    }

    pub(in crate::smartcontracts::isi) fn push_confidential_commitment_with_v2_root(
        st: &mut ZkAssetState,
        commitment: [u8; 32],
        root_history_cap: usize,
    ) -> Result<[u8; 32], Error> {
        let mut commitments = st.commitments.clone();
        commitments.push(commitment);
        let root = confidential_v2::compute_confidential_root_v2(&commitments).map_err(|err| {
            invariant_boxed(format!("failed to update confidential v2 root: {err}").into())
        })?;
        st.commitments = commitments;
        st.root_history.push(root);
        trim_confidential_root_history(st, root_history_cap);
        Ok(root)
    }

    fn validate_confidential_transfer_v2_public_inputs(
        transfer: &zk::ZkTransfer,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if !confidential_v2::is_confidential_transfer_v2_circuit_id(&vk_record.circuit_id) {
            return Err(invariant(
                "confidential transfer requires the confidential-transfer-v2 circuit",
            ));
        }
        let vk_box = vk_record
            .key
            .as_ref()
            .ok_or_else(|| invariant("confidential transfer verifying key bytes are missing"))?;
        confidential_v2::ensure_confidential_transfer_v2_canonical_vk_box(vk_box).map_err(
            |err| {
                invariant_boxed(
                    format!("invalid confidential-transfer-v2 verifying key: {err}").into(),
                )
            },
        )?;
        if attachment.backend.as_str() != core_zk::ZK_BACKEND_HALO2_IPA {
            return Err(invariant(
                "confidential transfer v2 requires halo2/ipa backend",
            ));
        }
        validate_confidential_v2_open_verify_envelope_metadata(
            "confidential transfer v2",
            attachment,
            state_transaction,
            vk_record,
            confidential_v2::CONFIDENTIAL_TRANSFER_V2_PUBLIC_INPUTS_SCHEMA_V1,
        )?;
        if transfer.inputs().is_empty()
            || transfer.inputs().len() > 2
            || transfer.outputs().is_empty()
            || transfer.outputs().len() > 2
        {
            return Err(invariant(
                "confidential transfer v2 requires 1-2 inputs and 1-2 outputs",
            ));
        }
        let (_input_commitments, proof_nullifiers, proof_outputs, proof_root, asset_tag, chain_tag) =
            confidential_v2::parse_transfer_public_inputs(&attachment.proof.bytes).map_err(
                |err| {
                    invariant_boxed(
                        format!("invalid confidential transfer v2 public inputs: {err}").into(),
                    )
                },
            )?;
        let root_hint = (*transfer.root_hint())
            .ok_or_else(|| invariant("confidential transfer v2 requires root_hint"))?;
        if proof_root != root_hint {
            return Err(invariant("confidential transfer v2 root_hint mismatch"));
        }
        let zero = [0u8; 32];
        for index in 0..2 {
            let expected_nullifier = transfer.inputs().get(index).copied().unwrap_or(zero);
            if proof_nullifiers[index] != expected_nullifier {
                return Err(invariant("confidential transfer v2 nullifier mismatch"));
            }
            let expected_output = transfer.outputs().get(index).copied().unwrap_or(zero);
            if proof_outputs[index] != expected_output {
                return Err(invariant(
                    "confidential transfer v2 output commitment mismatch",
                ));
            }
        }
        let expected_asset_tag =
            confidential_v2::derive_confidential_asset_tag_v2(&transfer.asset().to_string());
        if asset_tag != expected_asset_tag {
            return Err(invariant("confidential transfer v2 asset tag mismatch"));
        }
        let expected_chain_tag =
            confidential_v2::derive_confidential_chain_tag_v2(state_transaction.chain_id.as_str());
        if chain_tag != expected_chain_tag {
            return Err(invariant("confidential transfer v2 chain tag mismatch"));
        }
        Ok(())
    }

    fn protect_anonymous_escrow_commitments_from_generic_transfer(
        transfer: &zk::ZkTransfer,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if state_transaction.native_anonymous_escrow_transfer_depth > 0 {
            return Ok(());
        }

        let active_commitments = state_transaction
            .world
            .anonymous_asset_escrows
            .iter()
            .filter_map(|(_, record)| {
                (record.asset_definition == *transfer.asset()
                    && matches!(
                        record.status,
                        AssetEscrowStatus::Open
                            | AssetEscrowStatus::Accepted
                            | AssetEscrowStatus::PaymentSent
                            | AssetEscrowStatus::Disputed
                    ))
                .then_some(record.escrow_commitment)
            })
            .collect::<BTreeSet<_>>();
        if active_commitments.is_empty() {
            return Ok(());
        }

        if !confidential_v2::is_confidential_transfer_v2_circuit_id(&vk_record.circuit_id) {
            return Err(invariant(
                "anonymous escrow custody requires confidential transfer v2 public inputs",
            ));
        }

        let (input_commitments, _nullifiers, _outputs, _root, _asset_tag, _chain_tag) =
            confidential_v2::parse_transfer_public_inputs(&attachment.proof.bytes).map_err(
                |err| {
                    invariant_boxed(
                        format!("invalid confidential transfer v2 public inputs: {err}").into(),
                    )
                },
            )?;
        let zero = [0u8; 32];
        if input_commitments
            .iter()
            .copied()
            .filter(|commitment| commitment != &zero)
            .any(|commitment| active_commitments.contains(&commitment))
        {
            return Err(invariant(
                "anonymous escrow custody can only be spent by native escrow ISIs",
            ));
        }

        Ok(())
    }

    fn validate_confidential_unshield_v2_public_inputs(
        unshield: &zk::Unshield,
        proof_public_amount: u128,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if attachment.backend.as_str() != core_zk::ZK_BACKEND_HALO2_IPA {
            return Err(invariant(
                "confidential unshield v2 requires halo2/ipa backend",
            ));
        }
        validate_confidential_v2_open_verify_envelope_metadata(
            "confidential unshield v2",
            attachment,
            state_transaction,
            vk_record,
            confidential_v2::CONFIDENTIAL_UNSHIELD_V2_PUBLIC_INPUTS_SCHEMA_V1,
        )?;
        if unshield.inputs().is_empty() || unshield.inputs().len() > 2 {
            return Err(invariant("confidential unshield v2 requires 1-2 inputs"));
        }
        let (_input_commitments, proof_nullifiers, proof_root, public_amount, asset_tag, chain_tag) =
            confidential_v2::parse_unshield_public_inputs(&attachment.proof.bytes).map_err(
                |err| {
                    invariant_boxed(
                        format!("invalid confidential unshield v2 public inputs: {err}").into(),
                    )
                },
            )?;
        let root_hint = (*unshield.root_hint())
            .ok_or_else(|| invariant("confidential unshield v2 requires root_hint"))?;
        if proof_root != root_hint {
            return Err(invariant("confidential unshield v2 root_hint mismatch"));
        }
        let expected_public_amount =
            confidential_v2::encode_confidential_amount_v2(proof_public_amount);
        if public_amount != expected_public_amount {
            return Err(invariant("confidential unshield v2 public amount mismatch"));
        }
        let zero = [0u8; 32];
        for index in 0..2 {
            let expected_nullifier = unshield.inputs().get(index).copied().unwrap_or(zero);
            if proof_nullifiers[index] != expected_nullifier {
                return Err(invariant("confidential unshield v2 nullifier mismatch"));
            }
        }
        let expected_asset_tag =
            confidential_v2::derive_confidential_asset_tag_v2(&unshield.asset().to_string());
        if asset_tag != expected_asset_tag {
            return Err(invariant("confidential unshield v2 asset tag mismatch"));
        }
        let expected_chain_tag =
            confidential_v2::derive_confidential_chain_tag_v2(state_transaction.chain_id.as_str());
        if chain_tag != expected_chain_tag {
            return Err(invariant("confidential unshield v2 chain tag mismatch"));
        }
        Ok(())
    }

    fn validate_confidential_unshield_v3_public_inputs(
        unshield: &zk::Unshield,
        proof_public_amount: u128,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if attachment.backend.as_str() != core_zk::ZK_BACKEND_HALO2_IPA {
            return Err(invariant(
                "confidential unshield v3 requires halo2/ipa backend",
            ));
        }
        validate_confidential_v2_open_verify_envelope_metadata(
            "confidential unshield v3",
            attachment,
            state_transaction,
            vk_record,
            confidential_v2::CONFIDENTIAL_UNSHIELD_V3_PUBLIC_INPUTS_SCHEMA_V1,
        )?;
        if unshield.inputs().is_empty() || unshield.inputs().len() > 2 {
            return Err(invariant("confidential unshield v3 requires 1-2 inputs"));
        }
        if unshield.outputs().len() > 1 {
            return Err(invariant(
                "confidential unshield v3 supports at most one private change output",
            ));
        }
        let (
            _input_commitments,
            proof_nullifiers,
            proof_outputs,
            proof_root,
            public_amount,
            asset_tag,
            chain_tag,
        ) = confidential_v2::parse_unshield_public_inputs_v3(&attachment.proof.bytes).map_err(
            |err| {
                invariant_boxed(
                    format!("invalid confidential unshield v3 public inputs: {err}").into(),
                )
            },
        )?;
        let root_hint = (*unshield.root_hint())
            .ok_or_else(|| invariant("confidential unshield v3 requires root_hint"))?;
        if proof_root != root_hint {
            return Err(invariant("confidential unshield v3 root_hint mismatch"));
        }
        let expected_public_amount =
            confidential_v2::encode_confidential_amount_v2(proof_public_amount);
        if public_amount != expected_public_amount {
            return Err(invariant("confidential unshield v3 public amount mismatch"));
        }
        let zero = [0u8; 32];
        for index in 0..2 {
            let expected_nullifier = unshield.inputs().get(index).copied().unwrap_or(zero);
            if proof_nullifiers[index] != expected_nullifier {
                return Err(invariant("confidential unshield v3 nullifier mismatch"));
            }
        }
        let expected_output = unshield.outputs().first().copied().unwrap_or(zero);
        if proof_outputs != expected_output {
            return Err(invariant(
                "confidential unshield v3 output commitment mismatch",
            ));
        }
        let expected_asset_tag =
            confidential_v2::derive_confidential_asset_tag_v2(&unshield.asset().to_string());
        if asset_tag != expected_asset_tag {
            return Err(invariant("confidential unshield v3 asset tag mismatch"));
        }
        let expected_chain_tag =
            confidential_v2::derive_confidential_chain_tag_v2(state_transaction.chain_id.as_str());
        if chain_tag != expected_chain_tag {
            return Err(invariant("confidential unshield v3 chain tag mismatch"));
        }
        Ok(())
    }

    fn validate_confidential_unshield_public_inputs(
        unshield: &zk::Unshield,
        proof_public_amount: u128,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
        vk_record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if confidential_v2::is_confidential_unshield_v2_circuit_id(&vk_record.circuit_id) {
            let vk_box = vk_record.key.as_ref().ok_or_else(|| {
                invariant("confidential unshield verifying key bytes are missing")
            })?;
            confidential_v2::ensure_confidential_unshield_v2_canonical_vk_box(vk_box).map_err(
                |err| {
                    invariant_boxed(
                        format!("invalid confidential-unshield-v2 verifying key: {err}").into(),
                    )
                },
            )?;
            validate_confidential_unshield_v2_public_inputs(
                unshield,
                proof_public_amount,
                attachment,
                state_transaction,
                vk_record,
            )
        } else if confidential_v2::is_confidential_unshield_v3_circuit_id(&vk_record.circuit_id) {
            let vk_box = vk_record.key.as_ref().ok_or_else(|| {
                invariant("confidential unshield verifying key bytes are missing")
            })?;
            confidential_v2::ensure_confidential_unshield_v3_canonical_vk_box(vk_box).map_err(
                |err| {
                    invariant_boxed(
                        format!("invalid confidential-unshield-v3 verifying key: {err}").into(),
                    )
                },
            )?;
            validate_confidential_unshield_v3_public_inputs(
                unshield,
                proof_public_amount,
                attachment,
                state_transaction,
                vk_record,
            )
        } else {
            Err(invariant_boxed(
                "confidential unshield requires a confidential-unshield-v2 or confidential-unshield-v3 circuit"
                    .into(),
            ))
        }
    }

    fn extract_vote_public_inputs(
        backend: &str,
        proof_bytes: &[u8],
    ) -> Result<VotePublicInputs, Error> {
        if backend == core_zk::ZK_BACKEND_HALO2_IPA {
            let env: ZkOpenVerifyEnvelope = norito::decode_canonical(proof_bytes)
                .map_err(|_| invariant("invalid OpenVerifyEnvelope payload"))?;
            if env.backend != BackendTag::Halo2IpaPasta {
                return Err(invariant("unexpected OpenVerifyEnvelope backend tag"));
            }
            let columns = core_zk::extract_pasta_instance_columns_bytes(&env.proof_bytes)
                .ok_or_else(|| invariant("failed to extract vote public inputs"))?;
            return Ok(VotePublicInputs {
                columns,
                envelope: env,
            });
        }

        if core_zk::is_stark_fri_v1_backend(backend) {
            let env: ZkOpenVerifyEnvelope = norito::decode_canonical(proof_bytes)
                .map_err(|_| invariant("invalid OpenVerifyEnvelope payload"))?;
            if env.backend != BackendTag::Stark {
                return Err(invariant("unexpected OpenVerifyEnvelope backend tag"));
            }
            let open: StarkFriOpenProofV1 = norito::decode_canonical(&env.proof_bytes)
                .map_err(|_| invariant("invalid STARK open proof payload"))?;
            if open.version != 1 {
                return Err(invariant("unsupported STARK open proof version"));
            }
            let columns = open.public_inputs;
            return Ok(VotePublicInputs {
                columns,
                envelope: env,
            });
        }

        Err(unsupported_proof_backend_error())
    }

    fn ballot_inputs_from_columns(
        columns: &[Vec<[u8; 32]>],
    ) -> Result<([u8; 32], [u8; 32]), Error> {
        if columns.len() != 2 || columns.iter().any(|col| col.len() != 1) {
            return Err(invariant(
                "ballot proof must expose commit/root public inputs",
            ));
        }
        Ok((columns[0][0], columns[1][0]))
    }

    fn bytes_to_u64(value: &[u8; 32]) -> Option<u64> {
        if value[8..].iter().any(|b| *b != 0) {
            return None;
        }
        Some(u64::from_le_bytes(
            value[..8].try_into().expect("slice length"),
        ))
    }

    fn tally_from_columns(
        columns: &[Vec<[u8; 32]>],
        expected_len: usize,
    ) -> Result<Vec<u64>, Error> {
        if columns.len() != expected_len || columns.iter().any(|col| col.len() != 1) {
            return Err(invariant(
                "tally proof must expose one public input per option",
            ));
        }
        let mut tally = Vec::with_capacity(expected_len);
        for column in columns {
            let value = bytes_to_u64(&column[0])
                .ok_or_else(|| invariant("tally proof public input out of range"))?;
            tally.push(value);
        }
        Ok(tally)
    }

    fn governance_lock_custody(
        gov: &iroha_config::parameters::actual::Governance,
    ) -> GovernanceLockCustody {
        GovernanceLockCustody {
            escrowed: !gov.min_bond_amount.is_zero(),
            asset_definition_id: gov.voting_asset_id.clone(),
            bond_escrow_account: gov.bond_escrow_account.clone(),
            slash_receiver_account: gov.slash_receiver_account.clone(),
        }
    }

    fn validation_fee_lock_custody(
        rules: &ValidationFeePlainElectorateRulesV1,
    ) -> GovernanceLockCustody {
        GovernanceLockCustody {
            escrowed: true,
            asset_definition_id: rules.voting_asset_id.clone(),
            bond_escrow_account: rules.bond_escrow_account.clone(),
            slash_receiver_account: rules.slash_receiver_account.clone(),
        }
    }

    fn citizenship_asset_ids(
        gov: &iroha_config::parameters::actual::Governance,
        owner: &AccountId,
    ) -> (AssetId, AssetId) {
        let def_id = gov.citizenship_asset_id.clone();
        (
            AssetId::new(def_id.clone(), owner.clone()),
            AssetId::new(def_id, gov.citizenship_escrow_account.clone()),
        )
    }

    const DEFAULT_NULLIFIER_DOMAIN_TAG: &str = "iroha:gov:nullifier:v1";

    fn derive_ballot_nullifier(
        domain_tag: &str,
        chain_id: &iroha_data_model::ChainId,
        election_id: &str,
        commit: &[u8; 32],
    ) -> [u8; 32] {
        let mut input = Vec::with_capacity(
            domain_tag.len() + chain_id.as_str().len() + election_id.len() + commit.len() + 24,
        );
        // Length-prefix fields to avoid delimiter collisions in concatenated inputs.
        let push_len = |input: &mut Vec<u8>, len: usize| {
            let len_u64 = len as u64;
            input.extend_from_slice(&len_u64.to_le_bytes());
        };
        push_len(&mut input, domain_tag.len());
        input.extend_from_slice(domain_tag.as_bytes());
        push_len(&mut input, chain_id.as_str().len());
        input.extend_from_slice(chain_id.as_str().as_bytes());
        push_len(&mut input, election_id.len());
        input.extend_from_slice(election_id.as_bytes());
        input.extend_from_slice(commit);
        let digest = Blake2b512::digest(&input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        out
    }

    /// Convert a public economic quantity to the fixed-width scalar used by a
    /// versioned proof circuit.
    ///
    /// This boundary is intentionally exact: proof circuits cannot silently
    /// round fractional quantities or truncate values wider than `u128`.
    fn quantity_to_u128_proof_scalar(
        quantity: &Quantity,
        field: &'static str,
    ) -> Result<u128, Error> {
        if quantity.scale() != 0 {
            return Err(invalid_parameter(format!(
                "{field} must have scale 0 at the proof boundary"
            )));
        }
        quantity.as_numeric().try_mantissa_u128().ok_or_else(|| {
            invalid_parameter(format!("{field} exceeds the u128 proof-scalar range")).into()
        })
    }

    fn validate_asset_quantity(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_definition: &AssetDefinitionId,
        quantity: &Quantity,
    ) -> Result<(), Error> {
        let spec = state_transaction.numeric_spec_for(asset_definition)?;
        asset_isi::assert_numeric_spec_with(quantity.as_numeric(), spec)?;
        Ok(())
    }

    fn record_asset_definition_metadata(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_definition: &AssetDefinitionId,
        key: Name,
        value: Json,
    ) -> Result<(), Error> {
        state_transaction
            .world
            .asset_definition_mut(asset_definition)
            .map_err(Error::from)?
            .metadata_mut()
            .insert(key.clone(), value.clone());
        state_transaction
            .world
            .emit_events(Some(AssetDefinitionEvent::MetadataInserted(
                MetadataChanged {
                    target: asset_definition.clone(),
                    key,
                    value,
                },
            )));
        Ok(())
    }

    #[inline]
    fn store_zk_asset_state(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_definition: &AssetDefinitionId,
        state: ZkAssetState,
    ) {
        state_transaction
            .world
            .zk_assets
            .remove(asset_definition.clone());
        state_transaction
            .world
            .zk_assets
            .insert(asset_definition.clone(), state);
    }

    fn transaction_call_hash(state_transaction: &StateTransaction<'_, '_>) -> Option<[u8; 32]> {
        state_transaction.tx_call_hash.as_ref().map(|hash| {
            let mut bytes = [0; 32];
            bytes.copy_from_slice(hash.as_ref());
            bytes
        })
    }

    fn proof_audit_hashes(
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> ([u8; 32], String, String, String) {
        let proof_hash = core_zk::hash_proof(&attachment.proof);
        let proof_hash_hex = hex::encode(proof_hash);
        let call_hash_hex = state_transaction
            .tx_call_hash
            .as_ref()
            .map(|hash| hex::encode(hash.as_ref()))
            .unwrap_or_default();
        let envelope_hash_hex = attachment
            .envelope_hash
            .as_ref()
            .map(hex::encode)
            .unwrap_or_default();
        (proof_hash, proof_hash_hex, call_hash_hex, envelope_hash_hex)
    }

    fn unshield_audit_summary(
        input_count: usize,
        public_amount: &Quantity,
        proof_hash_hex: String,
        envelope_hash_hex: String,
        call_hash_hex: String,
    ) -> Json {
        let mut summary = norito::json::native::Map::new();
        summary.insert(
            "inputs".into(),
            norito::json::native::Value::from(input_count as u64),
        );
        summary.insert(
            "public_amount".into(),
            norito::json::native::Value::from(public_amount.to_string()),
        );
        summary.insert(
            "proof_hash".into(),
            norito::json::native::Value::from(proof_hash_hex),
        );
        summary.insert(
            "envelope_hash".into(),
            norito::json::native::Value::from(envelope_hash_hex),
        );
        summary.insert(
            "call_hash".into(),
            norito::json::native::Value::from(call_hash_hex),
        );
        Json::from(norito::json::native::Value::Object(summary))
    }

    fn reset_citizen_epoch(record: &mut CitizenshipRecord, epoch: u64) {
        if record.last_epoch_seen != epoch {
            record.last_epoch_seen = epoch;
            record.seats_in_epoch = 0;
            record.declines_used = 0;
        }
    }

    fn ensure_citizen_available(
        record: &mut CitizenshipRecord,
        epoch: u64,
        current_height: u64,
    ) -> Result<(), Error> {
        reset_citizen_epoch(record, epoch);
        if record.cooldown_until > current_height {
            return Err(invariant("citizen is in cooldown for the requested epoch"));
        }
        Ok(())
    }

    fn assign_citizen_seat(
        record: &mut CitizenshipRecord,
        epoch: u64,
        current_height: u64,
        cfg: &iroha_config::parameters::actual::CitizenServiceDiscipline,
    ) -> Result<(), Error> {
        reset_citizen_epoch(record, epoch);
        if cfg.max_seats_per_epoch > 0 && record.seats_in_epoch >= cfg.max_seats_per_epoch {
            return Err(invariant("citizen seat limit reached for epoch"));
        }
        if record.cooldown_until > current_height {
            return Err(invariant("citizen is in cooldown for the requested epoch"));
        }
        record.seats_in_epoch = record.seats_in_epoch.saturating_add(1);
        let cooldown = current_height.saturating_add(cfg.seat_cooldown_blocks);
        record.cooldown_until = record.cooldown_until.max(cooldown);
        Ok(())
    }

    fn slash_citizenship_bond(
        record: &mut CitizenshipRecord,
        slash_bps: u16,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<Quantity, Error> {
        if slash_bps == 0 || record.amount.is_zero() {
            return Ok(Quantity::zero());
        }
        let slash_amount = record
            .amount
            .try_mul_decimal(&Numeric::new(u32::from(slash_bps), 4))
            .map_err(|_| Error::from(MathError::Overflow))?;
        let def_id = state_transaction.gov.citizenship_asset_id.clone();
        let escrow_asset_id = AssetId::new(
            def_id.clone(),
            state_transaction.gov.citizenship_escrow_account.clone(),
        );
        let receiver_asset_id =
            AssetId::new(def_id, state_transaction.gov.slash_receiver_account.clone());
        let spec = state_transaction.numeric_spec_for(escrow_asset_id.definition())?;
        asset_isi::assert_numeric_spec_with(slash_amount.as_numeric(), spec)?;
        state_transaction
            .world
            .withdraw_numeric_asset(&escrow_asset_id, &slash_amount)?;
        state_transaction
            .world
            .deposit_numeric_asset(&receiver_asset_id, &slash_amount)?;
        record.amount = record
            .amount
            .try_sub(&slash_amount)
            .map_err(|_| Error::from(MathError::Overflow))?;
        Ok(slash_amount)
    }

    fn required_citizenship_bond_for_role(
        gov: &iroha_config::parameters::actual::Governance,
        role: &str,
    ) -> Quantity {
        let multiplier = gov.citizen_service.bond_multiplier_for_role(role).max(1);
        gov.citizenship_bond_amount
            .try_mul_decimal(&Numeric::from(multiplier))
            .expect("bounded governance bond multiplier must remain representable")
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum GovernanceApprovalMode {
        ParliamentSortitionJit,
        LegacyCouncilEpoch,
    }

    fn resolve_governance_approval_mode(
        state_transaction: &StateTransaction<'_, '_>,
    ) -> GovernanceApprovalMode {
        let catalog = &state_transaction.nexus.governance;
        let Some(module_name) = catalog.default_module.as_deref() else {
            return GovernanceApprovalMode::LegacyCouncilEpoch;
        };
        let module_type = catalog
            .modules
            .get(module_name)
            .and_then(|module| module.module_type.as_deref())
            .unwrap_or(module_name);
        let normalized = module_type.trim().to_ascii_lowercase().replace('-', "_");
        if normalized.contains("parliament") || normalized.contains("sortition") {
            GovernanceApprovalMode::ParliamentSortitionJit
        } else {
            GovernanceApprovalMode::LegacyCouncilEpoch
        }
    }

    fn latest_governance_entropy_seed(state_transaction: &StateTransaction<'_, '_>) -> [u8; 32] {
        if let Some((_epoch, record)) = state_transaction.world.vrf_epochs.iter().last() {
            return record.seed;
        }
        let mut input = Vec::with_capacity(
            b"iroha:gov:jit:entropy:fallback:v1|".len()
                + state_transaction.chain_id.as_str().len()
                + core::mem::size_of::<u64>(),
        );
        input.extend_from_slice(b"iroha:gov:jit:entropy:fallback:v1|");
        input.extend_from_slice(state_transaction.chain_id.as_str().as_bytes());
        input.extend_from_slice(&state_transaction._curr_block.height().get().to_le_bytes());
        let digest = Blake2b512::digest(input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        out
    }

    fn derive_epoch_parliament_beacon(
        epoch: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> [u8; 32] {
        let entropy = latest_governance_entropy_seed(state_transaction);
        let mut input = Vec::with_capacity(
            b"iroha:gov:epoch-beacon:v1|".len()
                + state_transaction.chain_id.as_str().len()
                + core::mem::size_of::<u64>()
                + entropy.len(),
        );
        input.extend_from_slice(b"iroha:gov:epoch-beacon:v1|");
        input.extend_from_slice(state_transaction.chain_id.as_str().as_bytes());
        input.extend_from_slice(&epoch.to_le_bytes());
        input.extend_from_slice(&entropy);
        let digest = Blake2b512::digest(input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        out
    }

    fn derive_proposal_parliament_beacon(
        proposal_id: [u8; 32],
        created_height: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> [u8; 32] {
        let entropy = latest_governance_entropy_seed(state_transaction);
        let mut input = Vec::with_capacity(
            b"iroha:gov:proposal-beacon:v1|".len()
                + state_transaction.chain_id.as_str().len()
                + core::mem::size_of::<u64>()
                + proposal_id.len()
                + entropy.len(),
        );
        input.extend_from_slice(b"iroha:gov:proposal-beacon:v1|");
        input.extend_from_slice(state_transaction.chain_id.as_str().as_bytes());
        input.extend_from_slice(&created_height.to_le_bytes());
        input.extend_from_slice(&proposal_id);
        input.extend_from_slice(&entropy);
        let digest = Blake2b512::digest(input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        out
    }

    fn compute_parliament_roster_root(
        bodies: &iroha_data_model::governance::types::ParliamentBodies,
    ) -> Result<[u8; 32], Error> {
        let encoded = norito::encode_canonical(bodies)
            .map_err(|_| invariant("failed to encode parliament roster commitment"))?;
        let digest = Blake2b512::digest(encoded);
        let mut root = [0u8; 32];
        root.copy_from_slice(&digest[..32]);
        Ok(root)
    }

    fn derive_jit_parliament_snapshot(
        proposal_id: [u8; 32],
        created_height: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<crate::state::GovernanceParliamentSnapshot, Error> {
        let selection_epoch = created_height;
        let beacon =
            derive_proposal_parliament_beacon(proposal_id, created_height, state_transaction);
        let current_height = state_transaction._curr_block.height().get();
        let required_bond =
            required_citizenship_bond_for_role(&state_transaction.gov, "parliament").max(
                required_citizenship_bond_for_role(&state_transaction.gov, "council"),
            );
        let candidates: Vec<(AccountId, Quantity)> = state_transaction
            .world
            .citizens
            .iter()
            .filter_map(|(account_id, record)| {
                if record.amount < required_bond || record.cooldown_until > current_height {
                    return None;
                }
                Some((account_id.clone(), record.amount.clone()))
            })
            .collect();
        if candidates.is_empty() {
            return Err(invariant(
                "no eligible citizens available for proposal-time parliament sortition",
            ));
        }
        // Bodies are independently sampled and each actual roster is capped by
        // the number of eligible bonded citizens available at proposal time.
        // Cross-body service is allowed and the immutable proposal snapshot
        // records the exact smaller roster (and therefore its exact quorum).
        let bodies = draw::derive_parliament_bodies_from_bonded_citizens(
            &state_transaction.gov,
            &state_transaction.chain_id,
            selection_epoch,
            &beacon,
            candidates
                .iter()
                .map(|(account_id, bond)| (account_id, bond.clone())),
            iroha_data_model::isi::governance::CouncilDerivationKind::Sortition,
        );
        let roster_root = compute_parliament_roster_root(&bodies)?;
        Ok(crate::state::GovernanceParliamentSnapshot {
            selection_epoch,
            beacon,
            roster_root,
            bodies,
        })
    }

    fn emit_ballot_rejected(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &str,
        reason: &'static str,
    ) {
        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::BallotRejected(
                GovernanceBallotRejected {
                    referendum_id: referendum_id.to_owned(),
                    reason: reason.into(),
                },
            )));
    }

    fn reject_ballot(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &str,
        reason: &'static str,
    ) -> Error {
        reject_ballot_with_reason(state_transaction, referendum_id, reason, reason)
    }

    fn reject_ballot_with_reason(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &str,
        event_reason: &'static str,
        error_reason: &'static str,
    ) -> Error {
        emit_ballot_rejected(state_transaction, referendum_id, event_reason);
        invariant(error_reason)
    }

    fn reject_ballot_with_error(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &str,
        event_reason: &'static str,
        error: Error,
    ) -> Error {
        emit_ballot_rejected(state_transaction, referendum_id, event_reason);
        error
    }

    #[derive(Clone, Copy)]
    enum BallotReferendumMode {
        Zk,
        Plain,
    }

    fn active_ballot_referendum(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &str,
        expected_mode: BallotReferendumMode,
    ) -> Result<GovernanceReferendumRecord, Error> {
        let Some(referendum) = state_transaction
            .world
            .governance_referenda
            .get(referendum_id)
            .copied()
        else {
            return Err(reject_ballot(
                state_transaction,
                referendum_id,
                "referendum not found",
            ));
        };
        let (mode, event_reason, error_reason) = match expected_mode {
            BallotReferendumMode::Zk => (
                GovernanceReferendumMode::Zk,
                "mode mismatch (expected Zk)",
                "referendum mode mismatch: expected Zk",
            ),
            BallotReferendumMode::Plain => (
                GovernanceReferendumMode::Plain,
                "mode mismatch (expected Plain)",
                "referendum mode mismatch: expected Plain",
            ),
        };
        if referendum.mode != mode {
            return Err(reject_ballot_with_reason(
                state_transaction,
                referendum_id,
                event_reason,
                error_reason,
            ));
        }
        let height = state_transaction._curr_block.height().get();
        if height < referendum.h_start || height > referendum.h_end {
            return Err(reject_ballot_with_reason(
                state_transaction,
                referendum_id,
                "referendum not active (outside window)",
                "referendum not active",
            ));
        }
        if matches!(referendum.status, GovernanceReferendumStatus::Closed) {
            return Err(reject_ballot_with_reason(
                state_transaction,
                referendum_id,
                "referendum already closed",
                "referendum closed",
            ));
        }
        Ok(referendum)
    }

    fn lock_voting_bond(
        ballot_amount: &Quantity,
        previous_amount: Option<&Quantity>,
        minimum_bond: &Quantity,
        custody: &GovernanceLockCustody,
        authority: &AccountId,
        referendum_id: &str,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if minimum_bond.is_zero() {
            if custody.escrowed {
                return Err(invariant(
                    "governance lock custody claims escrow for a zero-minimum ballot",
                ));
            }
            return Ok(());
        }
        if !custody.escrowed {
            return Err(invariant(
                "governance lock custody omits escrow for a bonded ballot",
            ));
        }
        if authority == &custody.bond_escrow_account || authority == &custody.slash_receiver_account
        {
            return Err(invariant(
                "governance custody accounts cannot cast bonded ballots",
            ));
        }
        if ballot_amount < minimum_bond {
            return Err(reject_ballot(
                state_transaction,
                &(referendum_id.to_owned()),
                "bond amount below minimum",
            ));
        }
        let delta = ballot_amount
            .try_sub(previous_amount.unwrap_or(&Quantity::zero()))
            .map_err(|_| Error::from(MathError::Overflow))?;
        if delta.is_zero() {
            return Ok(());
        }
        let owner_asset_id = AssetId::new(custody.asset_definition_id.clone(), authority.clone());
        let escrow_asset_id = AssetId::new(
            custody.asset_definition_id.clone(),
            custody.bond_escrow_account.clone(),
        );
        let spec = state_transaction.numeric_spec_for(owner_asset_id.definition())?;
        asset_isi::assert_numeric_spec_with(delta.as_numeric(), spec)?;
        state_transaction.world.transfer_numeric_asset_exact(
            &owner_asset_id,
            &escrow_asset_id,
            &delta,
        )?;
        Ok(())
    }

    fn ensure_citizen_for_ballot(
        authority: &AccountId,
        referendum_id: &str,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let required = &state_transaction.gov.citizenship_bond_amount;
        if required.is_zero() {
            return Ok(());
        }
        let is_citizen = state_transaction
            .world
            .citizens
            .get(authority)
            .is_some_and(|rec| &rec.amount >= required);
        if is_citizen {
            return Ok(());
        }
        Err(reject_ballot(
            state_transaction,
            referendum_id,
            "citizenship bond required",
        ))
    }

    struct GovernanceSlashRequest<'a> {
        referendum_id: &'a str,
        owner: &'a AccountId,
        amount: Quantity,
        reason: GovernanceSlashReason,
        note: &'a str,
    }

    fn governance_slash_percent(
        referendum_id: &str,
        owner: &AccountId,
        bps: u16,
        reason: GovernanceSlashReason,
        note: &str,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<Option<Quantity>, Error> {
        let bps = bps.min(10_000);
        if bps == 0 {
            return Ok(None);
        }
        let Some(mut locks) = state_transaction
            .world
            .governance_locks
            .get(referendum_id)
            .cloned()
        else {
            return Ok(None);
        };
        let Some(mut rec) = locks.locks.get(owner).cloned() else {
            return Ok(None);
        };
        let slash_amount = rec
            .amount
            .try_mul_decimal(&Numeric::new(u32::from(bps), 4))
            .map_err(|_| Error::from(MathError::Overflow))?;
        if slash_amount.is_zero() {
            return Ok(None);
        }
        let request = GovernanceSlashRequest {
            referendum_id,
            owner,
            amount: slash_amount.clone(),
            reason,
            note,
        };
        apply_governance_slash(&request, &mut locks, &mut rec, state_transaction)?;
        Ok(Some(slash_amount))
    }

    fn governance_slash_absolute(
        referendum_id: &str,
        owner: &AccountId,
        amount: Quantity,
        reason: GovernanceSlashReason,
        note: &str,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<Quantity, Error> {
        if amount.is_zero() {
            return Ok(Quantity::zero());
        }
        let Some(mut locks) = state_transaction
            .world
            .governance_locks
            .get(referendum_id)
            .cloned()
        else {
            return Err(invariant("referendum not found for governance lock slash"));
        };
        let Some(mut rec) = locks.locks.get(owner).cloned() else {
            return Err(invariant("governance lock not found for slash"));
        };
        if amount > rec.amount {
            return Err(invalid_parameter("slash amount exceeds locked balance"));
        }
        let request = GovernanceSlashRequest {
            referendum_id,
            owner,
            amount: amount.clone(),
            reason,
            note,
        };
        apply_governance_slash(&request, &mut locks, &mut rec, state_transaction)?;
        Ok(amount)
    }

    fn apply_governance_slash(
        request: &GovernanceSlashRequest<'_>,
        locks: &mut crate::state::GovernanceLocksForReferendum,
        rec: &mut GovernanceLockRecord,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let custody =
            retained_governance_lock_custody(request.referendum_id, rec, state_transaction)?;
        if !custody.escrowed {
            return Err(invariant(
                "governance lock has no escrowed balance to slash",
            ));
        }
        let def_id = custody.asset_definition_id.clone();
        let escrow_asset_id = AssetId::new(def_id.clone(), custody.bond_escrow_account);
        let receiver_account = custody.slash_receiver_account;
        let receiver_asset_id = AssetId::new(def_id, receiver_account.clone());
        let spec = state_transaction.numeric_spec_for(escrow_asset_id.definition())?;
        asset_isi::assert_numeric_spec_with(request.amount.as_numeric(), spec)?;
        let next_amount = rec
            .amount
            .try_sub(&request.amount)
            .map_err(|_| Error::from(MathError::Overflow))?;
        let next_slashed = rec
            .slashed
            .try_add(&request.amount)
            .map_err(|_| Error::from(MathError::Overflow))?;
        let mut ledger = state_transaction
            .world
            .governance_slashes
            .get(request.referendum_id)
            .cloned()
            .unwrap_or_default();
        {
            let entry = ledger
                .slashes
                .entry(request.owner.clone())
                .or_insert_with(crate::state::GovernanceSlashEntry::default);
            entry.total_slashed = entry
                .total_slashed
                .try_add(&request.amount)
                .map_err(|_| Error::from(MathError::Overflow))?;
            entry.last_reason = request.reason;
            entry.last_height = state_transaction._curr_block.height().get();
        }

        // No fallible lock or ledger arithmetic may remain after custody moves.
        state_transaction.world.transfer_numeric_asset_exact(
            &escrow_asset_id,
            &receiver_asset_id,
            &request.amount,
        )?;
        rec.amount = next_amount;
        rec.slashed = next_slashed;
        locks.locks.insert(request.owner.clone(), rec.clone());
        state_transaction
            .world
            .governance_locks
            .insert(request.referendum_id.to_owned(), locks.clone());

        state_transaction
            .world
            .governance_slashes
            .insert(request.referendum_id.to_owned(), ledger);

        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::LockSlashed(GovernanceLockSlashed {
                referendum_id: request.referendum_id.to_owned(),
                owner: request.owner.clone(),
                amount: request.amount.clone(),
                reason: request.reason,
                destination: receiver_account,
                note: request.note.to_owned(),
            })));
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_governance_bond_event("lock_slashed");
        Ok(())
    }

    fn governance_restitute_lock(
        referendum_id: &str,
        owner: &AccountId,
        amount: Quantity,
        reason: GovernanceSlashReason,
        note: &str,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<Quantity, Error> {
        if amount.is_zero() {
            return Err(invalid_parameter("restitution amount must be > 0"));
        }
        let Some(mut locks) = state_transaction
            .world
            .governance_locks
            .get(referendum_id)
            .cloned()
        else {
            return Err(invariant(
                "referendum not found for governance lock restitution",
            ));
        };
        let Some(mut rec) = locks.locks.get(owner).cloned() else {
            return Err(invariant("governance lock not found for restitution"));
        };
        if rec.slashed.is_zero() {
            return Err(invariant("no slashed balance available for restitution"));
        }
        if amount > rec.slashed {
            return Err(invalid_parameter(
                "requested restitution exceeds slashed balance",
            ));
        }
        let custody = retained_governance_lock_custody(referendum_id, &rec, state_transaction)?;
        let next_amount = rec
            .amount
            .try_add(&amount)
            .map_err(|_| Error::from(MathError::Overflow))?;
        let next_slashed = rec
            .slashed
            .try_sub(&amount)
            .map_err(|_| Error::from(MathError::Overflow))?;

        if !custody.escrowed {
            return Err(invariant(
                "governance lock has no escrowed balance to restitute",
            ));
        }
        let def_id = custody.asset_definition_id.clone();
        let escrow_asset_id = AssetId::new(def_id.clone(), custody.bond_escrow_account);
        let receiver_asset_id = AssetId::new(def_id, custody.slash_receiver_account);
        let spec = state_transaction.numeric_spec_for(escrow_asset_id.definition())?;
        asset_isi::assert_numeric_spec_with(amount.as_numeric(), spec)?;
        let mut ledger = state_transaction
            .world
            .governance_slashes
            .get(referendum_id)
            .cloned()
            .unwrap_or_default();
        let Some(entry) = ledger.slashes.get_mut(owner) else {
            return Err(invariant("slash ledger missing for restitution"));
        };
        let available = entry
            .total_slashed
            .try_sub(&entry.total_restituted)
            .map_err(|_| Error::from(MathError::Overflow))?;
        if amount > available {
            return Err(invariant("requested restitution exceeds recorded slashes"));
        }
        entry.total_restituted = entry
            .total_restituted
            .try_add(&amount)
            .map_err(|_| Error::from(MathError::Overflow))?;
        entry.last_reason = reason;
        entry.last_height = state_transaction._curr_block.height().get();

        // No fallible lock or ledger validation may remain after custody moves.
        state_transaction.world.transfer_numeric_asset_exact(
            &receiver_asset_id,
            &escrow_asset_id,
            &amount,
        )?;
        rec.amount = next_amount;
        rec.slashed = next_slashed;
        locks.locks.insert(owner.clone(), rec);
        state_transaction
            .world
            .governance_locks
            .insert(referendum_id.to_owned(), locks);
        state_transaction
            .world
            .governance_slashes
            .insert(referendum_id.to_owned(), ledger);
        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::LockRestituted(
                GovernanceLockRestituted {
                    referendum_id: referendum_id.to_owned(),
                    owner: owner.clone(),
                    amount: amount.clone(),
                    reason,
                    note: note.to_owned(),
                },
            )));
        #[cfg(feature = "telemetry")]
        state_transaction
            .telemetry
            .record_governance_bond_event("lock_restituted");
        Ok(amount)
    }

    fn retained_governance_lock_custody(
        referendum_id: &str,
        rec: &GovernanceLockRecord,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<GovernanceLockCustody, Error> {
        if let Some(proposal) =
            validation_fee_proposal_for_referendum(referendum_id, state_transaction)?
        {
            let rules = validation_fee_plain_electorate_rules(&proposal.kind)
                .expect("validation-fee proposal helper must retain PLAIN electorate rules");
            let expected = validation_fee_lock_custody(rules);
            return match rec.custody.as_ref() {
                Some(actual) if actual == &expected => Ok(expected),
                Some(_) => Err(invariant_boxed(
                    "validation-fee governance lock custody differs from its immutable proposal rules"
                        .into(),
                )
                .into()),
                None => Err(invariant("validation-fee governance lock is missing immutable proposal custody")
                .into()),
            };
        }
        Ok(rec
            .custody
            .clone()
            .unwrap_or_else(|| governance_lock_custody(&state_transaction.gov)))
    }

    fn ensure_manifest_signature(
        manifest: &ContractManifest,
    ) -> Result<&ManifestProvenance, InstructionExecutionError> {
        let provenance = manifest
            .provenance
            .as_ref()
            .ok_or_else(|| invalid_parameter("manifest.provenance missing"))?;
        let payload = manifest.signature_payload_bytes();
        verify_signature_for_signer(&provenance.signature, &provenance.signer, &payload)
            .map_err(|_| invalid_parameter("manifest signature verification failed"))?;
        Ok(provenance)
    }

    fn verify_registered_contract_artifact_for_manifest(
        world: &WorldTransaction<'_, '_>,
        code_hash: &Hash,
        manifest: &ContractManifest,
    ) -> Result<Vec<u8>, InstructionExecutionError> {
        let code_bytes = world.contract_code.get(code_hash).cloned().ok_or_else(|| {
            invalid_parameter("contract bytecode for manifest.code_hash not found")
        })?;
        let verified = ivm::verify_contract_artifact(&code_bytes)
            .map_err(|err| invalid_parameter(err.to_string()))?;
        if verified.code_hash != *code_hash {
            return Err(invariant(
                "stored contract bytecode hash does not match manifest.code_hash",
            ));
        }
        if manifest.signature_payload() != verified.manifest.signature_payload() {
            return Err(invalid_parameter(
                "manifest payload does not match embedded contract artifact",
            ));
        }
        Ok(code_bytes)
    }

    #[cfg(feature = "telemetry")]
    fn root_evictions_since(before_len: usize, appended: usize, after_len: usize) -> u64 {
        let expected = before_len.saturating_add(appended);
        let evicted = expected.saturating_sub(after_len);
        u64::try_from(evicted).unwrap_or(u64::MAX)
    }

    fn validate_verifying_key_material(
        id: &VerifyingKeyId,
        record: &VerifyingKeyRecord,
        reject_empty_stark_circuit_id: bool,
    ) -> Result<(), Error> {
        let id_backend = id.backend.as_str();
        match record.backend {
            BackendTag::Halo2IpaPasta => {
                if record.curve != "pallas" {
                    return Err(invalid_parameter("verifying key curve must be \"pallas\""));
                }
                ensure_production_verifying_key_backend_id(id_backend)?;
                if !is_no_trusted_setup_halo2_backend_id(id_backend) {
                    return Err(invalid_parameter(
                        "verifying key id backend must target no-trusted-setup Halo2 IPA",
                    ));
                }
            }
            BackendTag::Stark => {
                if record.curve != "goldilocks" {
                    return Err(invalid_parameter(
                        "verifying key curve must be \"goldilocks\"",
                    ));
                }
                ensure_production_verifying_key_backend_id(id_backend)?;
                if !core_zk::is_stark_fri_v1_backend(id_backend) {
                    return Err(invalid_parameter(
                        "verifying key id backend must target stark/fri",
                    ));
                }
            }
        }
        let Some(vk) = &record.key else {
            return Ok(());
        };
        if record.commitment != hash_vk(vk) {
            return Err(invariant("verifying key commitment mismatch"));
        }
        if vk.backend != id.backend {
            return Err(invariant("vk backend does not match id backend"));
        }
        if u32::try_from(vk.bytes.len()).ok() != Some(record.vk_len) {
            return Err(invalid_parameter(
                "verifying key vk_len must match inline key bytes length",
            ));
        }
        if record.backend != BackendTag::Stark {
            return Ok(());
        }

        #[cfg(not(feature = "zk-stark"))]
        {
            let _ = reject_empty_stark_circuit_id;
            Err(invalid_parameter(
                "verifying key backend Stark is not enabled",
            ))
        }

        #[cfg(feature = "zk-stark")]
        {
            use crate::zk_stark::{
                STARK_HASH_POSEIDON2_V1, STARK_HASH_SHA256_V1, StarkFriVerifyingKeyV1,
            };
            let expected_hash_fn = if id_backend == core_zk::ZK_BACKEND_STARK_FRI_V1 {
                None
            } else if id_backend.contains("/sha256-") {
                Some(STARK_HASH_SHA256_V1)
            } else if id_backend.contains("/poseidon2-") {
                Some(STARK_HASH_POSEIDON2_V1)
            } else {
                return Err(invalid_parameter("unsupported stark/fri backend variant"));
            };
            let payload: StarkFriVerifyingKeyV1 = norito::decode_canonical(&vk.bytes)
                .map_err(|_| invalid_parameter("invalid STARK verifying key payload"))?;
            if payload.version != 1 {
                return Err(invalid_parameter(
                    "unsupported STARK verifying key payload version",
                ));
            }
            if payload.hash_fn != STARK_HASH_SHA256_V1 && payload.hash_fn != STARK_HASH_POSEIDON2_V1
            {
                return Err(invalid_parameter("unsupported STARK verifying key hash_fn"));
            }
            if expected_hash_fn.is_some_and(|expected| payload.hash_fn != expected) {
                return Err(invalid_parameter("STARK verifying key hash_fn mismatch"));
            }
            if reject_empty_stark_circuit_id && payload.circuit_id.trim().is_empty() {
                return Err(invalid_parameter(
                    "STARK verifying key circuit_id must not be empty",
                ));
            }
            let payload_circuit_id =
                normalize_stark_fri_circuit_id(id_backend, &payload.circuit_id)
                    .ok_or_else(|| invalid_parameter("invalid STARK verifying key circuit_id"))?;
            let record_circuit_id = normalize_stark_fri_circuit_id(id_backend, &record.circuit_id)
                .ok_or_else(|| invalid_parameter("invalid verifying key record circuit_id"))?;
            if payload_circuit_id != record_circuit_id {
                return Err(invalid_parameter(
                    "STARK verifying key circuit_id does not match record",
                ));
            }
            Ok(())
        }
    }

    fn validate_required_verifying_key_fields(
        id: &VerifyingKeyId,
        record: &VerifyingKeyRecord,
    ) -> Result<(), Error> {
        if record.circuit_id.trim().is_empty() {
            return Err(invalid_parameter(
                "verifying key circuit_id must not be empty",
            ));
        }
        if record.public_inputs_schema_hash == [0u8; 32] {
            return Err(invalid_parameter(
                "verifying key public_inputs_schema_hash must be set",
            ));
        }
        if record.gas_schedule_id.is_none() {
            return Err(invalid_parameter(
                "verifying key gas_schedule_id must be set",
            ));
        }
        validate_soracloud_fhe_stark_verifying_key_records(id, record)
    }

    impl Execute for verifying_keys::RegisterVerifyingKey {
        #[allow(clippy::too_many_lines)]
        #[allow(clippy::too_many_lines)]
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if !can_manage_verifying_keys(&state_transaction.world, authority) {
                return Err(invariant("not permitted: CanManageVerifyingKeys"));
            }

            let id = self.id().clone();
            let record = self.record().clone();
            let id_backend = id.backend.as_str();
            ensure_open_verify_circuit_id_is_admitted_v1(id_backend, &record.circuit_id)?;
            if matches!(record.status, ConfidentialStatus::Withdrawn) {
                return Err(invalid_parameter(
                    "cannot register verifying key with Withdrawn status",
                ));
            }
            validate_verifying_key_material(&id, &record, true)?;
            // Ensure entry not present
            if state_transaction.world.verifying_keys.get(&id).is_some() {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::Permission(Permission::new(
                        "VerifyingKey".into(),
                        iroha_primitives::json::Json::from(
                            format!("{}::{}", id.backend, id.name).as_str(),
                        ),
                    )),
                }
                .into());
            }
            let circuit_key = (record.circuit_id.clone(), record.version);
            if let Some(existing) = state_transaction
                .world
                .verifying_keys_by_circuit
                .get(&circuit_key)
            {
                if existing != &id {
                    return Err(invariant(
                        "verifying key circuit/version already registered",
                    ));
                }
            }
            validate_required_verifying_key_fields(&id, &record)?;
            state_transaction
                .world
                .verifying_keys
                .insert(id.clone(), record.clone());
            state_transaction
                .world
                .verifying_keys_by_circuit
                .insert(circuit_key, id.clone());
            // Emit verifying key registered event
            state_transaction
                .world
                .emit_events(Some(VerifyingKeyEvent::Registered(
                    VerifyingKeyRegistered {
                        id: id.clone(),
                        record: record.clone(),
                    },
                )));
            Ok(())
        }
    }

    fn governance_referendum_schedule(
        mode: Option<gov::VotingMode>,
        window: Option<gov::AtWindow>,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(GovernanceReferendumMode, u64, u64, u64), Error> {
        let desired_mode = match mode {
            Some(gov::VotingMode::Plain) => GovernanceReferendumMode::Plain,
            _ => GovernanceReferendumMode::Zk,
        };
        let current_height = state_transaction._curr_block.height().get();
        let minimum_start =
            current_height.saturating_add(state_transaction.gov.min_enactment_delay);
        let (start, end) = if let Some(window) = window {
            if window.upper < window.lower {
                return Err(invalid_parameter("window.upper must be >= window.lower"));
            }
            if window.lower < minimum_start {
                return Err(invalid_parameter(
                    "window.lower below minimum enactment delay",
                ));
            }
            (window.lower, window.upper)
        } else {
            let span = state_transaction.gov.window_span.max(1);
            (
                minimum_start,
                minimum_start.saturating_add(span.saturating_sub(1)),
            )
        };
        if end < start {
            return Err(invalid_parameter("enactment window upper precedes lower"));
        }
        Ok((desired_mode, current_height, start, end))
    }

    fn reconcile_governance_referendum(
        state_transaction: &mut StateTransaction<'_, '_>,
        referendum_id: &String,
        start: u64,
        end: u64,
        mode: GovernanceReferendumMode,
        insert_if_missing: bool,
        mismatch_message: &'static str,
    ) -> Result<(), Error> {
        if let Some(referendum) = state_transaction
            .world
            .governance_referenda
            .get(referendum_id)
        {
            if referendum.h_start != start || referendum.h_end != end || referendum.mode != mode {
                return Err(invariant_boxed(mismatch_message.into()));
            }
        } else if insert_if_missing {
            state_transaction.world.governance_referenda.insert(
                referendum_id.clone(),
                GovernanceReferendumRecord {
                    h_start: start,
                    h_end: end,
                    status: GovernanceReferendumStatus::Proposed,
                    mode,
                },
            );
        }
        Ok(())
    }

    fn finish_governance_proposal_submission(
        state_transaction: &mut StateTransaction<'_, '_>,
        id: [u8; 32],
        proposer: &AccountId,
        kind: ProposalKind,
        contract_address: Option<ContractAddress>,
        voting_mode: Option<gov::VotingMode>,
        window: Option<gov::AtWindow>,
    ) -> Result<(), Error> {
        let referendum_id = hex::encode(id);
        let (mode, created_height, start, end) =
            governance_referendum_schedule(voting_mode, window, state_transaction)?;
        let already_exists = governance_proposal_already_exists(state_transaction, &id, &kind)?;
        reconcile_governance_referendum(
            state_transaction,
            &referendum_id,
            start,
            end,
            mode,
            !already_exists,
            if already_exists {
                "existing referendum parameters mismatch"
            } else {
                "referendum already exists with different parameters"
            },
        )?;
        if already_exists {
            return Ok(());
        }
        let referendum_snapshot = state_transaction
            .world
            .governance_referenda
            .get(&referendum_id)
            .copied();
        insert_governance_proposal(
            state_transaction,
            id,
            proposer,
            kind,
            created_height,
            contract_address,
            referendum_snapshot.as_ref(),
        )
    }

    fn governance_proposal_already_exists(
        state_transaction: &StateTransaction<'_, '_>,
        id: &[u8; 32],
        kind: &ProposalKind,
    ) -> Result<bool, Error> {
        match state_transaction.world.governance_proposals.get(id) {
            Some(existing) if &existing.kind == kind => Ok(true),
            Some(_) => Err(invariant("governance proposal id collision")),
            None => Ok(false),
        }
    }

    fn insert_governance_proposal(
        state_transaction: &mut StateTransaction<'_, '_>,
        id: [u8; 32],
        proposer: &AccountId,
        kind: ProposalKind,
        created_height: u64,
        contract_address: Option<ContractAddress>,
        referendum: Option<&GovernanceReferendumRecord>,
    ) -> Result<(), Error> {
        let pipeline =
            GovernancePipeline::seeded(created_height, referendum, &state_transaction.gov);
        let parliament_snapshot =
            match resolve_governance_approval_mode(state_transaction) {
                GovernanceApprovalMode::ParliamentSortitionJit => Some(
                    derive_jit_parliament_snapshot(id, created_height, state_transaction)?,
                ),
                GovernanceApprovalMode::LegacyCouncilEpoch => None,
            };
        state_transaction.world.governance_proposals.insert(
            id,
            GovernanceProposalRecord {
                proposer: proposer.clone(),
                kind,
                created_height,
                status: GovernanceProposalStatus::Proposed,
                pipeline,
                parliament_snapshot,
                finalization_evidence: None,
                enacted_at_height: None,
            },
        );
        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::ProposalSubmitted(
                GovernanceProposalSubmitted {
                    id,
                    proposer: proposer.clone(),
                    contract_address,
                },
            )));
        Ok(())
    }

    // ---------------- Governance (stubs) ----------------
    impl Execute for gov::ProposeDeployContract {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let canonical_hex32 = |value: &str, field: &str| -> Result<(String, [u8; 32]), Error> {
                let trimmed = value.trim();
                let without_scheme = if let Some((scheme, rest)) = trimmed.split_once(':') {
                    if scheme.is_empty() || scheme.eq_ignore_ascii_case("blake2b32") {
                        rest
                    } else {
                        return Err(invalid_parameter(format!("unsupported {field} scheme")));
                    }
                } else {
                    trimmed
                };
                let body = without_scheme
                    .trim()
                    .strip_prefix("0x")
                    .unwrap_or_else(|| without_scheme.trim());
                if body.len() != 64 || !body.as_bytes().iter().all(u8::is_ascii_hexdigit) {
                    return Err(invalid_parameter(format!("{field} must be 32-byte hex")));
                }
                let canonical = body.to_ascii_lowercase();
                let mut out = [0u8; 32];
                hex::decode_to_slice(&canonical, &mut out)
                    .map_err(|_| invalid_parameter(format!("invalid {field} hex")))?;
                Ok((canonical, out))
            };

            ensure_permission(
                &state_transaction.world,
                authority,
                "CanProposeContractDeployment",
            )?;
            let contract_address = self.contract_address.clone();
            let contract_address_literal = contract_address.as_str();

            let (code_hash_hex_str, code_hash_bytes) =
                canonical_hex32(&self.code_hash_hex, "code_hash")?;
            let (abi_hash_hex_str, abi_hash_bytes) =
                canonical_hex32(&self.abi_hash_hex, "abi_hash")?;
            let code_hash_hex = ContractCodeHash::from_hex_str(&code_hash_hex_str)
                .expect("canonical_hex32 guarantees valid hex");
            let abi_hash_hex = ContractAbiHash::from_hex_str(&abi_hash_hex_str)
                .expect("canonical_hex32 guarantees valid hex");

            let abi_version_trimmed = self.abi_version.trim();
            if abi_version_trimmed != "1" {
                return Err(invalid_parameter(format!(
                    "unsupported abi_version: {abi_version_trimmed}"
                )));
            }
            let expected_abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
            if abi_hash_bytes != expected_abi_hash {
                return Err(invalid_parameter(format!(
                    "abi_hash does not match canonical hash for abi_version {abi_version_trimmed}"
                )));
            }
            let abi_version = AbiVersion::new(1);

            let contract_address_len: u32 = contract_address_literal
                .len()
                .try_into()
                .map_err(|_| invalid_parameter("contract_address length exceeds 2^32 bytes"))?;

            let mut id_input = Vec::with_capacity(
                b"iroha:gov:proposal:v1|".len()
                    + core::mem::size_of::<u32>()
                    + contract_address_literal.len()
                    + code_hash_bytes.len()
                    + abi_hash_bytes.len(),
            );
            id_input.extend_from_slice(b"iroha:gov:proposal:v1|");
            id_input.extend_from_slice(&contract_address_len.to_le_bytes());
            id_input.extend_from_slice(contract_address_literal.as_bytes());
            id_input.extend_from_slice(&code_hash_bytes);
            id_input.extend_from_slice(&abi_hash_bytes);
            let id_bytes = Blake2b512::digest(&id_input);
            let mut id = [0u8; 32];
            id.copy_from_slice(&id_bytes[..32]);

            let payload = DeployContractProposal {
                contract_address: contract_address.clone(),
                code_hash_hex,
                abi_hash_hex,
                abi_version,
                manifest_provenance: self.manifest_provenance.clone(),
            };
            let kind = ProposalKind::DeployContract(payload.clone());
            finish_governance_proposal_submission(
                state_transaction,
                id,
                authority,
                kind,
                Some(payload.contract_address),
                self.mode,
                self.window,
            )
        }
    }

    fn compute_runtime_upgrade_proposal_id(
        manifest: &runtime_model::RuntimeUpgradeManifest,
    ) -> Result<[u8; 32], Error> {
        let canonical = manifest.canonical_bytes();
        let manifest_len: u32 = canonical
            .len()
            .try_into()
            .map_err(|_| invalid_parameter("runtime upgrade manifest length exceeds 2^32 bytes"))?;
        let mut input = Vec::with_capacity(
            b"iroha:gov:runtime-upgrade:proposal:v1|".len()
                + core::mem::size_of::<u32>()
                + canonical.len(),
        );
        input.extend_from_slice(b"iroha:gov:runtime-upgrade:proposal:v1|");
        input.extend_from_slice(&manifest_len.to_le_bytes());
        input.extend_from_slice(&canonical);
        let digest = Blake2b512::digest(&input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        Ok(out)
    }

    fn compute_sccp_route_governance_proposal_id(
        action: &bridge::SccpRouteGovernanceActionV1,
    ) -> Result<[u8; 32], Error> {
        let canonical = norito::codec::Encode::encode(action);
        let action_len: u32 = canonical.len().try_into().map_err(|_| {
            invalid_parameter("SCCP route governance action length exceeds 2^32 bytes")
        })?;
        let mut input = Vec::with_capacity(
            b"iroha:gov:sccp-route-governance:proposal:v1|".len()
                + core::mem::size_of::<u32>()
                + canonical.len(),
        );
        input.extend_from_slice(b"iroha:gov:sccp-route-governance:proposal:v1|");
        input.extend_from_slice(&action_len.to_le_bytes());
        input.extend_from_slice(&canonical);
        let digest = Blake2b512::digest(&input);
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest[..32]);
        Ok(out)
    }

    fn ensure_sccp_route_governance_proposer(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if has_permission(
            &state_transaction.world,
            authority,
            "CanProposeSccpRouteGovernance",
        ) {
            return Ok(());
        }

        let required = &state_transaction.gov.citizenship_bond_amount;
        if let Some(record) = state_transaction.world.citizens.get(authority)
            && &record.amount >= required
        {
            return Ok(());
        }

        Err(invariant(
            "not permitted: registered citizen or CanProposeSccpRouteGovernance required",
        ))
    }

    impl Execute for gov::ProposeRuntimeUpgradeProposal {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanProposeContractDeployment",
            )?;

            if self.manifest.end_height <= self.manifest.start_height {
                return Err(invalid_parameter(
                    "runtime upgrade window must satisfy end_height > start_height",
                ));
            }
            validate_runtime_upgrade_provenance(&self.manifest, state_transaction)?;
            ensure_runtime_upgrade_abi_version(&self.manifest, state_transaction)?;
            validate_runtime_upgrade_surface(&self.manifest, state_transaction)?;
            ensure_runtime_upgrade_no_overlap(&self.manifest, state_transaction)?;

            let id = compute_runtime_upgrade_proposal_id(&self.manifest)?;
            let payload = RuntimeUpgradeProposal {
                manifest: self.manifest.clone(),
            };
            let kind = ProposalKind::RuntimeUpgrade(payload.clone());
            finish_governance_proposal_submission(
                state_transaction,
                id,
                authority,
                kind,
                None,
                self.mode,
                self.window,
            )
        }
    }

    impl Execute for gov::ProposeSccpRouteGovernance {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_sccp_route_governance_proposer(authority, state_transaction)?;
            self.action
                .validate_static()
                .map_err(|error| invalid_parameter(error.to_string()))?;

            let id = compute_sccp_route_governance_proposal_id(&self.action)?;
            let payload = SccpRouteGovernanceProposal {
                action: Box::new(self.action.clone()),
            };
            let kind = ProposalKind::SccpRouteGovernance(payload.clone());
            finish_governance_proposal_submission(
                state_transaction,
                id,
                authority,
                kind,
                None,
                self.mode,
                self.window,
            )
        }
    }

    fn validation_fee_policy_registry(
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<ValidationFeePolicyRegistryV1>, Error> {
        let Some(custom) = state_transaction
            .world
            .parameters()
            .custom()
            .get(&ValidationFeePolicyRegistryV1::parameter_id())
        else {
            return Ok(None);
        };
        let registry = ValidationFeePolicyRegistryV1::from_custom_parameter(custom)
            .ok_or_else(|| invariant("validation-fee policy registry is malformed"))?;
        registry.validate().map_err(|error| {
            invariant_boxed(format!("validation-fee policy registry is invalid: {error}").into())
        })?;
        Ok(Some(registry))
    }

    fn validate_validation_fee_policy_proposal(
        policy: &ValidationFeePolicyV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<ValidationFeePolicyRegistryV1>, Error> {
        if let Some(reason) = policy.policy_invariant_error() {
            return Err(invalid_parameter(format!(
                "invalid validation-fee policy: {reason}"
            )));
        }
        if policy.charging_mode
            == iroha_data_model::validation_fee::ValidationFeeChargingMode::PerQualifyingTransferInstruction
            && policy.treasury_payout_binding.is_none()
        {
            return Err(invalid_parameter(
                    "enabled validation-fee policy requires the exact first-release payout binding"
                        ,
                ));
        }
        if policy.chain_id != state_transaction.chain_id {
            return Err(invalid_parameter(
                "validation-fee policy targets a different chain",
            ));
        }
        let Some(genesis_hash) = state_transaction
            .block_hashes()
            .first()
            .map(|hash| *hash.as_ref())
        else {
            return Err(invariant(
                "validation-fee policy cannot be genesis-bound before genesis is committed",
            ));
        };
        if policy.genesis_hash != genesis_hash {
            return Err(invalid_parameter(
                "validation-fee policy genesis hash mismatch",
            ));
        }
        if policy.ds_asset_id == state_transaction.gov.voting_asset_id {
            return Err(invalid_parameter(
                "validation-fee asset must differ from the governance voting asset",
            ));
        }
        let asset_definition = state_transaction
            .world
            .asset_definition(&policy.ds_asset_id)
            .map_err(Error::from)?;
        if asset_definition.spec().scale() != Some(u32::from(policy.ds_scale)) {
            return Err(invalid_parameter(
                "validation-fee asset numeric scale differs from policy",
            ));
        }
        state_transaction
            .world
            .account(&policy.treasury_account_id)
            .map_err(Error::from)?;

        if let Some(binding) = policy.treasury_payout_binding.as_ref() {
            if binding.treasury_account_id != policy.treasury_account_id
                || binding.sbd_asset_id != policy.ds_asset_id
                || binding.contract_address.subject_id() != policy.treasury_account_id
            {
                return Err(invalid_parameter(
                    "validation-fee treasury payout binding differs from policy",
                ));
            }
        }

        let registry = validation_fee_policy_registry(state_transaction)?;
        match registry
            .as_ref()
            .and_then(ValidationFeePolicyRegistryV1::head)
        {
            None => {
                if policy.policy_version != 1 || policy.previous_policy_hash.is_some() {
                    return Err(invalid_parameter(
                        "initial validation-fee policy must be version 1 without a predecessor",
                    ));
                }
            }
            Some(head) => {
                let expected_version = head
                    .policy
                    .policy_version
                    .checked_add(1)
                    .ok_or_else(|| invariant("validation-fee policy version overflow"))?;
                if policy.policy_version != expected_version
                    || policy.previous_policy_hash != Some(head.policy_hash)
                {
                    return Err(invalid_parameter(
                        "validation-fee policy predecessor is stale or non-contiguous",
                    ));
                }
                if policy.effective_from_height < head.policy.effective_from_height {
                    return Err(invalid_parameter(
                        "validation-fee policy effective height cannot move backwards",
                    ));
                }
            }
        }
        Ok(registry)
    }

    fn validation_fee_plain_electorate_rules(
        kind: &ProposalKind,
    ) -> Option<&ValidationFeePlainElectorateRulesV1> {
        match kind {
            ProposalKind::ValidationFeePolicy(payload) => Some(&payload.plain_electorate_rules),
            ProposalKind::ValidationFeePayoutLifecycle(payload) => {
                Some(&payload.plain_electorate_rules)
            }
            ProposalKind::DeployContract(_)
            | ProposalKind::RuntimeUpgrade(_)
            | ProposalKind::SccpRouteGovernance(_) => None,
        }
    }

    fn validate_validation_fee_plain_electorate_rules(
        rules: &ValidationFeePlainElectorateRulesV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if let Some(reason) = rules.invariant_error() {
            return Err(invalid_parameter(format!(
                "invalid validation-fee PLAIN electorate rules: {reason}"
            )));
        }
        let gov = &state_transaction.gov;
        if !gov.plain_voting_enabled
            || rules.voting_asset_id != gov.voting_asset_id
            || rules.voting_asset_id != gov.citizenship_asset_id
            || rules.bond_escrow_account != gov.bond_escrow_account
            || rules.slash_receiver_account != gov.slash_receiver_account
            || rules.ballot_amount != gov.min_bond_amount
            || rules.ballot_duration_blocks != gov.window_span
            || rules.citizenship_amount != gov.citizenship_bond_amount
            || rules.max_members != VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1
            || rules.conviction_step_blocks != gov.conviction_step_blocks
            || rules.max_conviction != gov.max_conviction
            || rules.min_turnout != gov.min_turnout
            || rules.approval_threshold_numerator != gov.approval_threshold_q_num
            || rules.approval_threshold_denominator != gov.approval_threshold_q_den
        {
            return Err(invalid_parameter(
                "validation-fee PLAIN electorate rules differ from active governance policy",
            ));
        }
        Ok(())
    }

    enum ValidationFeeProposalSubmission {
        Policy(ValidationFeePolicyProposal),
        PayoutLifecycle(ValidationFeePayoutLifecycleProposal),
    }

    fn submit_validation_fee_proposal(
        proposal: ValidationFeeProposalSubmission,
        mode: Option<gov::VotingMode>,
        window: Option<gov::AtWindow>,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let (kind, rules, window_error, overflow_error, span_error, missing_error) = match &proposal
        {
            ValidationFeeProposalSubmission::Policy(payload) => (
                ProposalKind::ValidationFeePolicy(payload.clone()),
                &payload.plain_electorate_rules,
                "validation-fee referendum window is invalid or starts too early",
                "validation-fee referendum window overflows",
                "validation-fee referendum window differs from its bound PLAIN electorate rules",
                "existing validation-fee proposal has no referendum",
            ),
            ValidationFeeProposalSubmission::PayoutLifecycle(payload) => (
                ProposalKind::ValidationFeePayoutLifecycle(payload.clone()),
                &payload.plain_electorate_rules,
                "validation-fee payout lifecycle referendum window is invalid or starts too early",
                "validation-fee payout lifecycle referendum window overflows",
                "validation-fee payout lifecycle referendum window differs from its bound PLAIN electorate rules",
                "existing validation-fee payout lifecycle has no referendum",
            ),
        };
        let id = kind.fingerprint();
        let rid = hex::encode(id);
        let desired_mode = match mode {
            None | Some(gov::VotingMode::Plain) => GovernanceReferendumMode::Plain,
            Some(gov::VotingMode::Zk) => {
                return Err(invalid_parameter(
                    "validation-fee governance supports plain referendum voting only",
                ));
            }
        };
        let now = state_transaction._curr_block.height().get();
        let minimum_start = now.saturating_add(state_transaction.gov.min_enactment_delay);
        let (start, end) = if let Some(window) = window {
            if window.upper < window.lower || window.lower < minimum_start {
                return Err(invalid_parameter(window_error));
            }
            (window.lower, window.upper)
        } else {
            let end = minimum_start
                .saturating_add(state_transaction.gov.window_span.max(1).saturating_sub(1));
            (minimum_start, end)
        };
        let referendum_span = end
            .checked_sub(start)
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| invalid_parameter(overflow_error))?;
        if referendum_span != rules.ballot_duration_blocks {
            return Err(invalid_parameter(span_error));
        }
        if let ValidationFeeProposalSubmission::Policy(payload) = &proposal {
            if payload.policy.effective_from_height < start {
                return Err(invalid_parameter(
                    "validation-fee policy cannot become effective before its referendum window",
                ));
            }
            if payload
                .policy
                .expires_after_height
                .is_some_and(|expiry| end >= expiry)
            {
                return Err(invalid_parameter(
                    "validation-fee referendum must close before policy expiry",
                ));
            }
        }
        if governance_proposal_already_exists(state_transaction, &id, &kind)? {
            let referendum = state_transaction
                .world
                .governance_referenda
                .get(&rid)
                .ok_or_else(|| invariant(missing_error))?;
            if referendum.h_start != start
                || referendum.h_end != end
                || referendum.mode != desired_mode
            {
                return Err(invariant("existing referendum parameters mismatch"));
            }
            return Ok(());
        }

        let referendum = GovernanceReferendumRecord {
            h_start: start,
            h_end: end,
            status: GovernanceReferendumStatus::Proposed,
            mode: desired_mode,
        };
        state_transaction
            .world
            .governance_referenda
            .insert(rid, referendum);
        insert_governance_proposal(
            state_transaction,
            id,
            authority,
            kind,
            now,
            None,
            Some(&referendum),
        )
    }

    impl Execute for gov::ProposeValidationFeePolicy {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if resolve_governance_approval_mode(state_transaction)
                != GovernanceApprovalMode::ParliamentSortitionJit
            {
                return Err(invariant(
                    "validation-fee policy proposals require Parliament JIT sortition",
                ));
            }
            let required_bond = &state_transaction.gov.citizenship_bond_amount;
            let bonded_citizen = state_transaction
                .world
                .citizens
                .get(authority)
                .is_some_and(|record| &record.amount >= required_bond);
            if !bonded_citizen {
                return Err(invariant(
                    "only a currently bonded citizen may propose a validation-fee policy",
                ));
            }
            validate_validation_fee_plain_electorate_rules(
                &self.plain_electorate_rules,
                state_transaction,
            )?;
            let _ = validate_validation_fee_policy_proposal(&self.policy, state_transaction)?;
            match (
                self.policy.treasury_payout_binding.as_ref(),
                self.payout_lifecycle_proposal_id,
            ) {
                (Some(_), Some(id)) if id != [0; 32] => {}
                (None, None) => {}
                (Some(_), _) => {
                    return Err(invalid_parameter(
                        "validation-fee payout policy must identify a non-zero payout lifecycle proposal",
                    ));
                }
                (None, Some(_)) => {
                    return Err(invalid_parameter(
                        "validation-fee policy without a payout binding cannot identify a payout lifecycle",
                    ));
                }
            }

            let payload = ValidationFeePolicyProposal {
                policy: self.policy.clone(),
                payout_lifecycle_proposal_id: self.payout_lifecycle_proposal_id,
                plain_electorate_rules: self.plain_electorate_rules.clone(),
            };
            // Resolve the selector against protected governance state at proposal
            // time as well as enactment time. The proposal carries no caller-made
            // authorization evidence.
            let _ = enacted_validation_fee_payout_lifecycle(&payload, state_transaction)?;
            submit_validation_fee_proposal(
                ValidationFeeProposalSubmission::Policy(payload),
                self.mode,
                self.referendum_window,
                authority,
                state_transaction,
            )
        }
    }

    impl Execute for gov::ProposeValidationFeePayoutLifecycle {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if resolve_governance_approval_mode(state_transaction)
                != GovernanceApprovalMode::ParliamentSortitionJit
            {
                return Err(invariant_boxed(
                    "validation-fee payout lifecycle proposals require Parliament JIT sortition"
                        .into(),
                ));
            }
            let required_bond = &state_transaction.gov.citizenship_bond_amount;
            let bonded_citizen = state_transaction
                .world
                .citizens
                .get(authority)
                .is_some_and(|record| &record.amount >= required_bond);
            if !bonded_citizen {
                return Err(invariant_boxed(
                    "only a currently bonded citizen may propose a validation-fee payout lifecycle"
                        .into(),
                ));
            }
            validate_validation_fee_plain_electorate_rules(
                &self.plain_electorate_rules,
                state_transaction,
            )?;
            if let Some(reason) = self.payout_binding.invariant_error() {
                return Err(invalid_parameter(format!(
                    "invalid validation-fee payout lifecycle: {reason}"
                )));
            }
            let derived_lifecycle_seal = self.payout_binding.lifecycle_seal().map_err(|_| {
                invalid_parameter("failed to derive validation-fee payout lifecycle seal")
            })?;
            if derived_lifecycle_seal == [0; 32] {
                return Err(invalid_parameter(
                    "validation-fee payout lifecycle binding derived an invalid zero seal",
                ));
            }
            let sbd_definition = state_transaction
                .world
                .asset_definition(&self.payout_binding.sbd_asset_id)
                .map_err(Error::from)?;
            if sbd_definition.spec().scale()
                != Some(u32::from(
                    iroha_data_model::validation_fee::VALIDATION_FEE_DS_SCALE,
                ))
            {
                return Err(invalid_parameter(
                    "validation-fee payout lifecycle SBD asset scale must be 2",
                ));
            }
            let xor_definition = state_transaction
                .world
                .asset_definition(&self.payout_binding.xor_asset_id)
                .map_err(Error::from)?;
            if xor_definition
                .spec()
                .check(self.payout_binding.min_xor_out.as_numeric())
                .is_err()
                || xor_definition
                    .spec()
                    .check(self.payout_binding.max_xor_out.as_numeric())
                    .is_err()
            {
                return Err(invalid_parameter(
                    "validation-fee payout lifecycle XOR bounds violate the asset specification",
                ));
            }
            for account_id in core::iter::once(&self.payout_binding.treasury_account_id)
                .chain(core::iter::once(&self.payout_binding.pool_vault_account_id))
                .chain(
                    self.payout_binding
                        .recipients
                        .iter()
                        .map(|recipient| &recipient.account_id),
                )
            {
                state_transaction
                    .world
                    .account(account_id)
                    .map_err(Error::from)?;
            }

            let payload = ValidationFeePayoutLifecycleProposal {
                payout_binding: self.payout_binding.clone(),
                plain_electorate_rules: self.plain_electorate_rules.clone(),
            };
            submit_validation_fee_proposal(
                ValidationFeeProposalSubmission::PayoutLifecycle(payload),
                self.mode,
                self.referendum_window,
                authority,
                state_transaction,
            )
        }
    }

    fn parse_hex32_hint(raw: &str) -> Option<[u8; 32]> {
        let trimmed = raw.trim();
        let without_scheme = if let Some((scheme, rest)) = trimmed.split_once(':') {
            if scheme.is_empty() || scheme.eq_ignore_ascii_case("blake2b32") {
                rest
            } else {
                return None;
            }
        } else {
            trimmed
        };
        let body = without_scheme.trim();
        let body = body
            .strip_prefix("0x")
            .or_else(|| body.strip_prefix("0X"))
            .unwrap_or(body)
            .trim();
        if body.len() != 64 || !body.as_bytes().iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let mut out = [0u8; 32];
        hex::decode_to_slice(body, &mut out).ok()?;
        Some(out)
    }

    impl Execute for gov::CastZkBallot {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let parse_ballot_amount = |value: &norito::json::Value| -> Option<u128> {
                if let Some(n) = value.as_u64() {
                    return Some(u128::from(n));
                }
                value.as_str().and_then(|s| s.trim().parse::<u128>().ok())
            };

            let parse_duration_blocks = |value: &norito::json::Value| -> Option<u64> {
                value
                    .as_u64()
                    .or_else(|| value.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
            };
            let parse_ballot_direction = |value: &norito::json::Value| -> Option<u8> {
                if let Some(n) = value.as_u64() {
                    return u8::try_from(n).ok().filter(|v| *v <= 2);
                }
                let raw = value.as_str()?.trim();
                if raw.eq_ignore_ascii_case("aye") {
                    return Some(0);
                }
                if raw.eq_ignore_ascii_case("nay") {
                    return Some(1);
                }
                if raw.eq_ignore_ascii_case("abstain") {
                    return Some(2);
                }
                raw.parse::<u8>().ok().filter(|v| *v <= 2)
            };

            ensure_permission(
                &state_transaction.world,
                authority,
                "CanSubmitGovernanceBallot",
            )?;
            ensure_citizen_for_ballot(authority, &self.election_id, state_transaction)?;
            let id = self.election_id.clone();
            // Validate ballot proof inputs and enforce governance policy before recording state.

            // 1) Decode proof bytes from base64 (reject empty/invalid)
            let proof_bytes =
                match base64::engine::general_purpose::STANDARD.decode(self.proof_b64.as_bytes()) {
                    Ok(v) if !v.is_empty() => v,
                    _ => {
                        // Non-consensus visibility
                        return Err(reject_ballot(
                            state_transaction,
                            &id,
                            "invalid or empty proof",
                        ));
                    }
                };

            state_transaction.register_confidential_proof(proof_bytes.len())?;
            let max_proof = state_transaction.zk.preverify_max_bytes;
            if max_proof > 0 && proof_bytes.len() > max_proof {
                return Err(reject_ballot_with_error(
                    state_transaction,
                    &id,
                    "proof exceeds configured max bytes",
                    invalid_parameter("proof exceeds configured max bytes"),
                ));
            }

            let public_inputs = if self.public_inputs_json.trim().is_empty() {
                None
            } else {
                let value = if let Ok(value) =
                    norito::json::from_str::<norito::json::Value>(self.public_inputs_json.as_str())
                {
                    value
                } else {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "public inputs must be valid JSON",
                    ));
                };
                if !value.is_object() {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "public inputs must be a JSON object",
                    ));
                }
                Some(value)
            };
            let mut lock_owner: Option<iroha_data_model::account::AccountId> = None;
            let mut lock_amount: Option<u128> = None;
            let mut lock_duration: Option<u64> = None;
            let mut lock_direction: Option<u8> = None;
            let mut root_hint_opt: Option<[u8; 32]> = None;
            let mut nullifier_hint: Option<[u8; 32]> = None;
            if let Some(val) = public_inputs.as_ref() {
                if val.get("durationBlocks").is_some() {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "public inputs must use duration_blocks",
                    ));
                }
                if val.get("root_hint_hex").is_some()
                    || val.get("rootHintHex").is_some()
                    || val.get("rootHint").is_some()
                {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "public inputs must use root_hint",
                    ));
                }
                if let Some(root_val) = val.get("root_hint") {
                    if !matches!(root_val, norito::json::Value::Null) {
                        let rh_str = root_val.as_str().ok_or_else(|| {
                            reject_ballot(state_transaction, &id, "root_hint must be 32-byte hex")
                        })?;
                        if let Some(parsed) = parse_hex32_hint(rh_str) {
                            root_hint_opt = Some(parsed);
                        } else {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "root_hint must be 32-byte hex",
                            ));
                        }
                    }
                }
                if val.get("nullifier_hex").is_some() || val.get("nullifierHex").is_some() {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "public inputs must use nullifier",
                    ));
                }
                if let Some(null_val) = val.get("nullifier") {
                    if !matches!(null_val, norito::json::Value::Null) {
                        let hex_str = null_val.as_str().ok_or_else(|| {
                            reject_ballot(state_transaction, &id, "nullifier must be 32-byte hex")
                        })?;
                        if let Some(parsed) = parse_hex32_hint(hex_str) {
                            nullifier_hint = Some(parsed);
                        } else {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "nullifier must be 32-byte hex",
                            ));
                        }
                    }
                }
            }

            if let Some(val) = public_inputs.as_ref() {
                if let Some(owner_val) = val.get("owner") {
                    if !matches!(owner_val, norito::json::Value::Null) {
                        let owner_str_raw = owner_val.as_str().ok_or_else(|| {
                            reject_ballot(
                                state_transaction,
                                &id,
                                "owner must be a canonical I105 account id",
                            )
                        })?;
                        let owner_str = owner_str_raw.trim();
                        if owner_str != owner_str_raw || owner_str.is_empty() {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "owner must use canonical I105 account id form",
                            ));
                        }

                        let owner_parsed =
                            iroha_data_model::account::AccountId::parse_encoded(owner_str)
                                .map(iroha_data_model::account::ParsedAccountId::into_account_id)
                                .map_err(|_| {
                                    reject_ballot(
                                        state_transaction,
                                        &id,
                                        "owner must be a canonical I105 account id",
                                    )
                                })?;
                        if owner_parsed.to_string() != owner_str {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "owner must use canonical I105 account id form",
                            ));
                        }
                        if lock_owner.is_none() {
                            lock_owner = Some(owner_parsed);
                        }
                    }
                }
                if let Some(amount_val) = val.get("amount") {
                    if !matches!(amount_val, norito::json::Value::Null) {
                        if let Some(parsed) = parse_ballot_amount(amount_val) {
                            lock_amount = Some(parsed);
                        } else {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "amount must be u128",
                            ));
                        }
                    }
                }
                if let Some(duration_val) = val.get("duration_blocks") {
                    if !matches!(duration_val, norito::json::Value::Null) {
                        if let Some(parsed) = parse_duration_blocks(duration_val) {
                            lock_duration = Some(parsed);
                        } else {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "duration_blocks must be u64",
                            ));
                        }
                    }
                }
                if let Some(direction_val) = val.get("direction") {
                    if !matches!(direction_val, norito::json::Value::Null) {
                        if let Some(parsed) = parse_ballot_direction(direction_val) {
                            lock_direction = Some(parsed);
                        } else {
                            return Err(reject_ballot(
                                state_transaction,
                                &id,
                                "direction must be Aye, Nay, or Abstain",
                            ));
                        }
                    }
                }
            }

            let mut st = state_transaction
                .world
                .elections
                .get(&self.election_id)
                .cloned()
                .ok_or_else(|| reject_ballot(state_transaction, &id, "unknown election id"))?;
            if st.finalized {
                return Err(invariant("election already finalized"));
            }
            let domain_tag = if st.domain_tag.is_empty() {
                DEFAULT_NULLIFIER_DOMAIN_TAG.to_string()
            } else {
                st.domain_tag.clone()
            };

            // Early referendum existence/window checks (Zk)
            active_ballot_referendum(state_transaction, &id, BallotReferendumMode::Zk)?;
            let lock_hint_present =
                lock_owner.is_some() || lock_amount.is_some() || lock_duration.is_some();
            if lock_hint_present {
                if lock_owner.is_none() || lock_amount.is_none() || lock_duration.is_none() {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "lock hints must include owner, amount, duration_blocks",
                    ));
                }
            } else if !state_transaction.gov.min_bond_amount.is_zero() {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "lock hints required for governance bond",
                ));
            }

            // 3) Verify the proof against the resolved VK (ZK1/H2* envelope dispatch)
            let vk_id = st
                .vk_ballot
                .clone()
                .or_else(|| {
                    state_transaction.gov.vk_ballot.as_ref().map(|v| {
                        proof_model::VerifyingKeyId::new(v.backend.clone(), v.name.clone())
                    })
                })
                .ok_or_else(|| {
                    reject_ballot(state_transaction, &id, "verifying key not configured")
                })?;
            let Some(vk_rec) = state_transaction.world.verifying_keys.get(&vk_id).cloned() else {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "verifying key not found",
                ));
            };
            if vk_rec.status != iroha_data_model::confidential::ConfidentialStatus::Active {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "verifying key is not Active",
                ));
            }
            if let Some(expected) = st.vk_ballot_commitment {
                if vk_rec.commitment != expected {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "verifying key commitment mismatch",
                    ));
                }
            }
            let Some(vk_box) = vk_rec.key.clone() else {
                return Err(invariant("verifying key bytes not available inline"));
            };
            let computed_commitment = hash_vk(&vk_box);
            if computed_commitment != vk_rec.commitment {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "verifying key commitment mismatch",
                ));
            }
            let backend = vk_id.backend.as_str();
            if vk_box.backend.as_str() != backend {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "verifying key backend mismatch",
                ));
            }
            if let Err(err) = ensure_voting_circuit_role(
                "ballot",
                backend,
                &vk_rec.circuit_id,
                VOTING_BALLOT_CIRCUIT_ID,
            ) {
                return Err(reject_ballot_with_error(
                    state_transaction,
                    &id,
                    "ballot verifying key circuit mismatch",
                    err,
                ));
            }
            if core_zk::is_stark_fri_v1_backend(backend) && !state_transaction.zk.stark.enabled {
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "stark verification is disabled in node configuration",
                ));
            }
            if let Err(err) = enforce_vk_max_proof_bytes("ballot", &vk_rec, proof_bytes.len()) {
                return Err(reject_ballot_with_error(
                    state_transaction,
                    &id,
                    "proof exceeds verifying key max_proof_bytes",
                    err,
                ));
            }
            let proof_box = proof_model::ProofBox::new(vk_id.backend.clone(), proof_bytes.clone());
            let verify_report = core_zk::verify_backend_with_timing_checked(
                backend,
                &proof_box,
                Some(&vk_box),
                &state_transaction.zk,
            );
            if !verify_report.ok {
                let _ = governance_slash_percent(
                    &self.election_id,
                    authority,
                    state_transaction.gov.slash_invalid_proof_bps,
                    GovernanceSlashReason::Misconduct,
                    "invalid_proof",
                    state_transaction,
                )?;
                return Err(reject_ballot(state_transaction, &id, "invalid proof"));
            }
            let proof_verified = true;
            let inputs = match extract_vote_public_inputs(backend, &proof_bytes) {
                Ok(inputs) => inputs,
                Err(err) => {
                    let _ = governance_slash_percent(
                        &self.election_id,
                        authority,
                        state_transaction.gov.slash_invalid_proof_bps,
                        GovernanceSlashReason::Misconduct,
                        "invalid_proof_inputs",
                        state_transaction,
                    )?;
                    return Err(reject_ballot_with_error(
                        state_transaction,
                        &id,
                        "invalid proof inputs",
                        err,
                    ));
                }
            };
            if let Err(err) =
                validate_open_verify_envelope_metadata("ballot", backend, &inputs.envelope, &vk_rec)
            {
                let _ = governance_slash_percent(
                    &self.election_id,
                    authority,
                    state_transaction.gov.slash_invalid_proof_bps,
                    GovernanceSlashReason::Misconduct,
                    "invalid_proof_inputs",
                    state_transaction,
                )?;
                return Err(reject_ballot_with_error(
                    state_transaction,
                    &id,
                    "invalid proof inputs",
                    err,
                ));
            }
            let (commit_bytes, root_bytes) = match ballot_inputs_from_columns(&inputs.columns) {
                Ok(v) => v,
                Err(err) => {
                    let _ = governance_slash_percent(
                        &self.election_id,
                        authority,
                        state_transaction.gov.slash_invalid_proof_bps,
                        GovernanceSlashReason::Misconduct,
                        "invalid_proof_inputs",
                        state_transaction,
                    )?;
                    return Err(reject_ballot_with_error(
                        state_transaction,
                        &id,
                        "invalid proof inputs",
                        err,
                    ));
                }
            };
            if let Some(root_hint) = root_hint_opt {
                if root_hint != root_bytes {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "root_hint does not match proof",
                    ));
                }
            }
            if root_bytes != st.eligible_root {
                let _ = governance_slash_percent(
                    &self.election_id,
                    authority,
                    state_transaction.gov.slash_ineligible_proof_bps,
                    GovernanceSlashReason::IneligibleProof,
                    "ineligible_proof",
                    state_transaction,
                )?;
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "stale or unknown eligibility root",
                ));
            }
            let nullifier = derive_ballot_nullifier(
                &domain_tag,
                &state_transaction.chain_id,
                &self.election_id,
                &commit_bytes,
            );
            if let Some(hint) = nullifier_hint {
                if hint != nullifier {
                    return Err(reject_ballot(
                        state_transaction,
                        &id,
                        "nullifier does not match proof",
                    ));
                }
            }

            // 4) Ensure a referendum record exists and open it if needed; enforce Zk mode
            {
                let rid = self.election_id.clone();
                let Some(mut rr) = state_transaction
                    .world
                    .governance_referenda
                    .get(&rid)
                    .copied()
                else {
                    return Err(invariant("referendum not found"));
                };
                if !matches!(rr.status, GovernanceReferendumStatus::Open) {
                    rr.status = GovernanceReferendumStatus::Open;
                    state_transaction
                        .world
                        .governance_referenda
                        .insert(rid.clone(), rr);
                    state_transaction
                        .world
                        .emit_events(Some(GovernanceEvent::ReferendumOpened(
                            GovernanceReferendumOpened {
                                id: rid.clone(),
                                h_start: rr.h_start,
                                h_end: rr.h_end,
                            },
                        )));
                }
            }
            // 5) Enforce eligibility and nullifier uniqueness on the existing election state
            if st.finalized {
                return Err(invariant("election already finalized"));
            }
            // Resolve verifying key id: prefer election's vk_ballot, else config default
            if let Some(vk_id) =
                st.vk_ballot.clone().or_else(|| {
                    state_transaction.gov.vk_ballot.as_ref().map(|v| {
                        proof_model::VerifyingKeyId::new(v.backend.clone(), v.name.clone())
                    })
                })
            {
                if state_transaction.world.verifying_keys.get(&vk_id).is_none() {
                    return Err(invariant("verifying key not found"));
                }
            }
            if !st.ballot_nullifiers.insert(nullifier) {
                let _ = governance_slash_percent(
                    &self.election_id,
                    authority,
                    state_transaction.gov.slash_double_vote_bps,
                    GovernanceSlashReason::DoubleVote,
                    "double_vote",
                    state_transaction,
                )?;
                return Err(reject_ballot(
                    state_transaction,
                    &id,
                    "duplicate ballot nullifier",
                ));
            }

            if proof_verified {
                if let (Some(owner), Some(amount), Some(duration_blocks)) =
                    (lock_owner.clone(), lock_amount, lock_duration)
                {
                    // The proof circuit commits to a fixed-width integer witness. Keep that
                    // circuit contract and cross the public economic boundary explicitly.
                    let amount = Quantity::from(amount);
                    let direction = lock_direction.unwrap_or(2);
                    if owner != *authority {
                        return Err(reject_ballot(
                            state_transaction,
                            &id,
                            "owner must equal authority",
                        ));
                    }
                    if !state_transaction.gov.min_bond_amount.is_zero()
                        && amount < state_transaction.gov.min_bond_amount
                    {
                        return Err(reject_ballot(
                            state_transaction,
                            &id,
                            "bond amount below minimum",
                        ));
                    }
                    if duration_blocks < state_transaction.gov.conviction_step_blocks {
                        return Err(reject_ballot_with_reason(
                            state_transaction,
                            &id,
                            "lock shorter than minimum",
                            "lock duration shorter than minimum",
                        ));
                    }
                    let rid = self.election_id.clone();
                    let now_h = state_transaction._curr_block.height().get();
                    let new_expiry = now_h.saturating_add(duration_blocks);
                    let mut locks = state_transaction
                        .world
                        .governance_locks
                        .get(&rid)
                        .cloned()
                        .unwrap_or_default();
                    if let Some(prev) = locks.locks.get(&owner) {
                        if !prev.slashed.is_zero() {
                            return Err(reject_ballot(
                                state_transaction,
                                &rid,
                                "re-vote requires prior restitution of the existing slash",
                            ));
                        }
                        if amount < prev.amount || new_expiry < prev.expiry_height {
                            return Err(reject_ballot_with_reason(
                                state_transaction,
                                &rid,
                                "re-vote cannot reduce existing lock (amount/expiry)",
                                "re-vote cannot reduce existing lock",
                            ));
                        }
                    }
                    let custody = locks
                        .locks
                        .get(&owner)
                        .and_then(|record| record.custody.clone())
                        .unwrap_or_else(|| governance_lock_custody(&state_transaction.gov));
                    let minimum_bond = state_transaction.gov.min_bond_amount.clone();
                    lock_voting_bond(
                        &amount,
                        locks.locks.get(&owner).map(|rec| &rec.amount),
                        &minimum_bond,
                        &custody,
                        &owner,
                        &self.election_id,
                        state_transaction,
                    )?;
                    let existed = locks.locks.contains_key(&owner);
                    let slashed = locks
                        .locks
                        .get(&owner)
                        .map_or_else(Quantity::zero, |record| record.slashed.clone());
                    let rec = GovernanceLockRecord {
                        owner: owner.clone(),
                        amount,
                        slashed,
                        expiry_height: new_expiry,
                        direction,
                        duration_blocks,
                        custody: Some(custody),
                    };
                    locks.locks.insert(owner.clone(), rec.clone());
                    state_transaction
                        .world
                        .governance_locks
                        .insert(rid.clone(), locks);
                    if existed {
                        state_transaction
                            .world
                            .emit_events(Some(GovernanceEvent::LockExtended(
                                GovernanceLockExtended {
                                    referendum_id: rid,
                                    owner: rec.owner,
                                    amount: rec.amount,
                                    expiry_height: rec.expiry_height,
                                },
                            )));
                    } else {
                        state_transaction
                            .world
                            .emit_events(Some(GovernanceEvent::LockCreated(
                                GovernanceLockCreated {
                                    referendum_id: rid,
                                    owner: rec.owner,
                                    amount: rec.amount,
                                    expiry_height: rec.expiry_height,
                                },
                            )));
                    }
                }
            }
            // Record commitment bytes and enforce cap
            st.ciphertexts.push(commit_bytes.to_vec());
            let cap = state_transaction.zk.ballot_history_cap.max(1);
            if st.ciphertexts.len() > cap {
                let surplus = st.ciphertexts.len() - cap;
                st.ciphertexts.drain(0..surplus);
            }
            state_transaction.world.elections.remove(id.clone());
            state_transaction.world.elections.insert(id, st);
            // Emit a governance ballot accepted event (mode = Zk, weight not revealed)
            let rid_ev = self.election_id.clone();
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::BallotAccepted(
                    GovernanceBallotAccepted {
                        referendum_id: rid_ev,
                        mode: GovernanceBallotMode::Zk,
                        weight: None,
                    },
                )));
            Ok(())
        }
    }

    fn validation_fee_proposal_for_referendum(
        referendum_id: &str,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<GovernanceProposalRecord>, Error> {
        if referendum_id.len() != 64
            || !referendum_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Ok(None);
        }
        let Some(bytes) = hex::decode(referendum_id).ok() else {
            return Ok(None);
        };
        let Some(proposal_id) = <[u8; 32]>::try_from(bytes).ok() else {
            return Ok(None);
        };
        let Some(proposal) = state_transaction
            .world
            .governance_proposals
            .get(&proposal_id)
            .cloned()
        else {
            return Ok(None);
        };
        if validation_fee_plain_electorate_rules(&proposal.kind).is_none() {
            return Ok(None);
        }
        if proposal.kind.fingerprint() != proposal_id {
            return Err(invariant_boxed(
                "validation-fee proposal storage key differs from its exact typed fingerprint"
                    .into(),
            )
            .into());
        }
        Ok(Some(proposal))
    }

    fn retained_validation_fee_plain_electorate_snapshot<'a>(
        proposal_id: [u8; 32],
        proposal: &GovernanceProposalRecord,
        referendum: GovernanceReferendumRecord,
        approvals: &'a GovernanceStageApprovals,
        rules: &ValidationFeePlainElectorateRulesV1,
    ) -> Result<&'a ValidationFeePlainElectorateSnapshotV1, Error> {
        let snapshot = approvals
            .validation_fee_plain_electorate_snapshot
            .as_ref()
            .ok_or_else(|| {
                invariant("validation-fee proposal has no frozen PLAIN electorate snapshot")
            })?;
        if let Some(reason) = snapshot.context_error(proposal_id, &proposal.proposer, rules) {
            return Err(invariant_boxed(
                format!("invalid validation-fee PLAIN electorate snapshot: {reason}").into(),
            ));
        }
        if snapshot.captured_at_height != referendum.h_start
            || approvals.approval_gate_height != Some(snapshot.approval_gate_height)
        {
            return Err(invariant_boxed(
                "validation-fee PLAIN electorate snapshot anchors differ from retained governance state"
                    .into(),
            ));
        }
        Ok(snapshot)
    }

    fn ensure_validation_fee_plain_ballot_preconditions(
        ballot: &gov::CastPlainBallot,
        authority: &AccountId,
        proposal: &GovernanceProposalRecord,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<ValidationFeePlainElectorateRulesV1, Error> {
        let rules = validation_fee_plain_electorate_rules(&proposal.kind).ok_or_else(|| {
            invariant("validation-fee proposal is missing its PLAIN electorate rules")
        })?;
        if let Some(reason) = rules.invariant_error() {
            return Err(invariant_boxed(
                format!(
                    "validation-fee proposal retained invalid PLAIN electorate rules: {reason}"
                )
                .into(),
            ));
        }
        if ballot.amount != rules.ballot_amount
            || ballot.duration_blocks != rules.ballot_duration_blocks
        {
            return Err(invariant_boxed(
                "validation-fee ballot amount or duration differs from its immutable proposal rules"
                    .into(),
            ));
        }
        if ballot.direction > 2 {
            return Err(invariant(
                "validation-fee ballot direction must be Aye, Nay, or Abstain",
            ));
        }
        if state_transaction
            .world
            .governance_locks
            .get(&ballot.referendum_id)
            .is_some_and(|locks| locks.locks.contains_key(authority))
        {
            return Err(invariant(
                "validation-fee referendum accepts one effective ballot per account",
            ));
        }
        let referendum = state_transaction
            .world
            .governance_referenda
            .get(&ballot.referendum_id)
            .copied()
            .ok_or_else(|| invariant("validation-fee proposal has no retained referendum"))?;
        let approvals = state_transaction
            .world
            .governance_stage_approvals
            .get(&ballot.referendum_id)
            .ok_or_else(|| {
                invariant("validation-fee proposal has no retained Parliament approval gate")
            })?;
        let proposal_id = proposal.kind.fingerprint();
        let electorate = retained_validation_fee_plain_electorate_snapshot(
            proposal_id,
            proposal,
            referendum,
            approvals,
            rules,
        )?;
        if !electorate.contains(authority) {
            return Err(invariant(
                "validation-fee ballot owner is not in the frozen PLAIN electorate",
            ));
        }
        Ok(rules.clone())
    }

    fn ensure_plain_ballot_preconditions(
        ballot: &gov::CastPlainBallot,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<Option<ValidationFeePlainElectorateRulesV1>, Error> {
        if ballot.owner != *authority {
            return Err(reject_ballot(
                state_transaction,
                &ballot.referendum_id,
                "owner must equal authority",
            ));
        }
        if let Some(proposal) =
            validation_fee_proposal_for_referendum(&ballot.referendum_id, state_transaction)?
        {
            return ensure_validation_fee_plain_ballot_preconditions(
                ballot,
                authority,
                &proposal,
                state_transaction,
            )
            .map(Some);
        }
        ensure_citizen_for_ballot(authority, &ballot.referendum_id, state_transaction)?;
        if !state_transaction.gov.min_bond_amount.is_zero()
            && ballot.amount < state_transaction.gov.min_bond_amount
        {
            return Err(reject_ballot(
                state_transaction,
                &(ballot.referendum_id.clone()),
                "bond amount below minimum",
            ));
        }
        quantity_to_voting_units(&ballot.amount)?;
        if !state_transaction.gov.plain_voting_enabled {
            return Err(reject_ballot_with_reason(
                state_transaction,
                &ballot.referendum_id,
                "mode disabled",
                "plain voting mode disabled by policy",
            ));
        }
        if ballot.duration_blocks < state_transaction.gov.conviction_step_blocks {
            return Err(reject_ballot_with_reason(
                state_transaction,
                &ballot.referendum_id,
                "lock shorter than minimum",
                "lock duration shorter than minimum",
            ));
        }
        Ok(None)
    }

    fn ensure_plain_referendum_open(
        ballot: &gov::CastPlainBallot,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<GovernanceReferendumRecord, Error> {
        let rid = ballot.referendum_id.clone();
        let now_h = state_transaction._curr_block.height().get();
        let mut rr =
            active_ballot_referendum(state_transaction, &rid, BallotReferendumMode::Plain)?;

        let proposal = hex::decode(rid.trim_start_matches("0x"))
            .ok()
            .and_then(|bytes| {
                if bytes.len() != 32 {
                    return None;
                }
                let mut proposal_id = [0_u8; 32];
                proposal_id.copy_from_slice(&bytes);
                state_transaction
                    .world
                    .governance_proposals
                    .get(&proposal_id)
                    .cloned()
            });
        if let Some(proposal) = proposal {
            let term_blocks = state_transaction.gov.parliament_term_blocks.max(1);
            let fallback_epoch = now_h.saturating_sub(1).saturating_div(term_blocks);
            let approval_epoch = proposal.approval_epoch(fallback_epoch);
            let approvals = state_transaction
                .world
                .governance_stage_approvals
                .get(&ballot.referendum_id)
                .cloned()
                .unwrap_or_default();
            if !parliament_approval_gate_met(&proposal.kind, &approvals, approval_epoch)
                || required_parliament_bodies(&proposal.kind)
                    .iter()
                    .copied()
                    .any(|body| approvals.rejection_quorum_met(body, approval_epoch))
            {
                return Err(invariant(
                    "proposal-backed referendum has no exact Parliament approval gate",
                ));
            }
        }
        if !matches!(rr.status, GovernanceReferendumStatus::Open) {
            rr.status = GovernanceReferendumStatus::Open;
            state_transaction
                .world
                .governance_referenda
                .insert(ballot.referendum_id.clone(), rr);
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::ReferendumOpened(
                    GovernanceReferendumOpened {
                        id: ballot.referendum_id.clone(),
                        h_start: rr.h_start,
                        h_end: rr.h_end,
                    },
                )));
        }
        Ok(rr)
    }

    fn ensure_plain_ballot_lock_covers_window(
        ballot: &gov::CastPlainBallot,
        referendum: GovernanceReferendumRecord,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let expiry_height = state_transaction
            ._curr_block
            .height()
            .get()
            .checked_add(ballot.duration_blocks)
            .ok_or_else(|| Error::from(MathError::Overflow))?;
        if expiry_height < referendum.h_end {
            return Err(reject_ballot_with_reason(
                state_transaction,
                &ballot.referendum_id,
                "ballot lock expires before the referendum end height",
                "ballot lock must remain active through the referendum end height",
            ));
        }
        Ok(())
    }

    fn apply_plain_ballot_lock(
        ballot: &gov::CastPlainBallot,
        authority: &AccountId,
        weight: u128,
        validation_fee_rules: Option<&ValidationFeePlainElectorateRulesV1>,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let rid = ballot.referendum_id.clone();
        let mut locks = state_transaction
            .world
            .governance_locks
            .get(&rid)
            .cloned()
            .unwrap_or_default();
        let now_h = state_transaction._curr_block.height().get();
        let new_expiry = now_h.saturating_add(ballot.duration_blocks);

        if let Some(prev) = locks.locks.get(authority) {
            if prev.direction != ballot.direction {
                let _ = governance_slash_percent(
                    &rid,
                    authority,
                    state_transaction.gov.slash_double_vote_bps,
                    GovernanceSlashReason::DoubleVote,
                    "double_vote",
                    state_transaction,
                )?;
                return Err(reject_ballot(
                    state_transaction,
                    &(rid.clone()),
                    "re-vote cannot change direction",
                ));
            }
            if !prev.slashed.is_zero() {
                return Err(reject_ballot(
                    state_transaction,
                    &rid,
                    "re-vote requires prior restitution of the existing slash",
                ));
            }
            if ballot.amount < prev.amount || new_expiry < prev.expiry_height {
                return Err(reject_ballot_with_reason(
                    state_transaction,
                    &rid,
                    "re-vote cannot reduce existing lock (amount/expiry)",
                    "re-vote cannot reduce existing lock",
                ));
            }
        }
        let custody = locks
            .locks
            .get(authority)
            .and_then(|record| record.custody.clone())
            .unwrap_or_else(|| {
                validation_fee_rules.map_or_else(
                    || governance_lock_custody(&state_transaction.gov),
                    validation_fee_lock_custody,
                )
            });
        if let Some(rules) = validation_fee_rules
            && custody != validation_fee_lock_custody(rules)
        {
            return Err(invariant_boxed(
                "validation-fee governance lock custody differs from its immutable proposal rules"
                    .into(),
            ));
        }
        let minimum_bond = validation_fee_rules.map_or_else(
            || state_transaction.gov.min_bond_amount.clone(),
            |rules| rules.ballot_amount.clone(),
        );
        lock_voting_bond(
            &ballot.amount,
            locks.locks.get(authority).map(|rec| &rec.amount),
            &minimum_bond,
            &custody,
            authority,
            &ballot.referendum_id,
            state_transaction,
        )?;

        let existed = locks.locks.contains_key(authority);
        let slashed = locks
            .locks
            .get(authority)
            .map_or_else(Quantity::zero, |record| record.slashed.clone());
        let expiry_height = locks.locks.get(authority).map_or(new_expiry, |prev| {
            core::cmp::max(prev.expiry_height, new_expiry)
        });
        let rec = GovernanceLockRecord {
            owner: ballot.owner.clone(),
            amount: ballot.amount.clone(),
            slashed,
            expiry_height,
            direction: ballot.direction,
            duration_blocks: ballot.duration_blocks,
            custody: Some(custody),
        };
        locks.locks.insert(authority.clone(), rec.clone());
        state_transaction
            .world
            .governance_locks
            .insert(rid.clone(), locks);

        record_plain_ballot_events(&rec, existed, &rid, weight, state_transaction);
        Ok(())
    }

    fn record_plain_ballot_events(
        rec: &GovernanceLockRecord,
        existed: bool,
        referendum_id: &str,
        weight: u128,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        let event = if existed {
            GovernanceEvent::LockExtended(GovernanceLockExtended {
                referendum_id: referendum_id.to_owned(),
                owner: rec.owner.clone(),
                amount: rec.amount.clone(),
                expiry_height: rec.expiry_height,
            })
        } else {
            GovernanceEvent::LockCreated(GovernanceLockCreated {
                referendum_id: referendum_id.to_owned(),
                owner: rec.owner.clone(),
                amount: rec.amount.clone(),
                expiry_height: rec.expiry_height,
            })
        };
        state_transaction.world.emit_events(Some(event));
        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::BallotAccepted(
                GovernanceBallotAccepted {
                    referendum_id: referendum_id.to_owned(),
                    mode: GovernanceBallotMode::Plain,
                    weight: Some(weight),
                },
            )));
    }

    impl Execute for gov::CastPlainBallot {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let validation_fee_rules =
                ensure_plain_ballot_preconditions(&self, authority, state_transaction)?;
            let (conviction_step_blocks, max_conviction) = validation_fee_rules
                .as_ref()
                .map(|rules| (rules.conviction_step_blocks, rules.max_conviction))
                .unwrap_or((
                    state_transaction.gov.conviction_step_blocks,
                    state_transaction.gov.max_conviction,
                ));
            // Validate all economic arithmetic before opening the referendum,
            // sweeping locks, moving the bond, or emitting acceptance events.
            let weight = plain_ballot_weight(
                &self.amount,
                self.duration_blocks,
                conviction_step_blocks,
                max_conviction,
            )?;
            let referendum = ensure_plain_referendum_open(&self, state_transaction)?;
            ensure_plain_ballot_lock_covers_window(&self, referendum, state_transaction)?;
            apply_plain_ballot_lock(
                &self,
                authority,
                weight,
                validation_fee_rules.as_ref(),
                state_transaction,
            )?;
            Ok(())
        }
    }

    impl Execute for gov::SlashGovernanceLock {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.amount.is_zero() {
                return Err(invalid_parameter("slash amount must be > 0"));
            }
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanSlashGovernanceLock",
            )?;
            governance_slash_absolute(
                &self.referendum_id,
                &self.owner,
                self.amount.clone(),
                GovernanceSlashReason::Manual,
                &self.reason,
                state_transaction,
            )?;
            Ok(())
        }
    }

    impl Execute for gov::RestituteGovernanceLock {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanRestituteGovernanceLock",
            )?;
            governance_restitute_lock(
                &self.referendum_id,
                &self.owner,
                self.amount.clone(),
                GovernanceSlashReason::Restitution,
                &self.reason,
                state_transaction,
            )?;
            Ok(())
        }
    }

    fn load_proposal(
        state_transaction: &StateTransaction<'_, '_>,
        pid: [u8; 32],
        pid_hex: &str,
    ) -> Result<(GovernanceProposalRecord, bool), Error> {
        let Some(prop) = state_transaction
            .world
            .governance_proposals
            .get(&pid)
            .cloned()
        else {
            return Err(missing_permission_error(
                "GovernanceProposalMissing",
                Json::from(pid_hex),
            ));
        };

        let already_terminal = matches!(
            prop.status,
            GovernanceProposalStatus::Enacted | GovernanceProposalStatus::Superseded
        );
        if !already_terminal && !matches!(prop.status, GovernanceProposalStatus::Approved) {
            return Err(invariant("proposal must be approved before enactment"));
        }
        if !already_terminal
            && !prop
                .finalization_evidence
                .is_some_and(|evidence| evidence.approved)
        {
            return Err(invariant("proposal has no approved finalization evidence"));
        }

        Ok((prop, already_terminal))
    }

    fn validate_referendum_enactment_binding(
        instruction: &gov::EnactReferendum,
        proposal: &GovernanceProposalRecord,
        state_transaction: &StateTransaction<'_, '_>,
        pid_hex: &str,
    ) -> Result<(), Error> {
        let expected_preimage_hash = proposal.kind.fingerprint();
        if instruction.preimage_hash != expected_preimage_hash {
            return Err(invalid_parameter(
                "enactment preimage_hash does not match the stored governance proposal",
            ));
        }

        let Some(referendum) = state_transaction
            .world
            .governance_referenda
            .get(pid_hex)
            .copied()
        else {
            return Err(invariant("governance referendum is missing for enactment"));
        };
        let expected_window = AtWindow {
            lower: referendum.h_start,
            upper: referendum.h_end,
        };
        if instruction.at_window != expected_window {
            return Err(invalid_parameter(
                "enactment at_window does not match the stored referendum window",
            ));
        }

        if referendum.status != GovernanceReferendumStatus::Closed {
            return Err(invariant(
                "governance enactment requires a closed referendum",
            ));
        }
        let finalized_at_height = proposal
            .finalization_evidence
            .as_ref()
            .map(|evidence| evidence.finalized_at_height)
            .ok_or_else(|| {
                invariant("governance enactment requires finalized referendum evidence")
            })?;
        let current_height = state_transaction._curr_block.height().get();
        if current_height <= finalized_at_height {
            return Err(invariant(
                "governance enactment must occur after referendum finalization",
            ));
        }

        Ok(())
    }

    fn parse_hex32(input: &str, what: &str) -> Result<[u8; 32], Error> {
        let bytes = hex::decode(input.trim_start_matches("0x"))
            .map_err(|_| invalid_parameter(format!("invalid {what} hex")))?;
        if bytes.len() != 32 {
            return Err(invalid_parameter(format!("{what} must be 32 bytes")));
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        Ok(out)
    }

    fn extract_hashes(payload: &DeployContractProposal) -> Result<([u8; 32], [u8; 32]), Error> {
        if payload.abi_version != AbiVersion::new(1) {
            return Err(invalid_parameter(format!(
                "unsupported governance contract abi_version {}; expected 1",
                payload.abi_version.get()
            )));
        }
        let code_hash = parse_hex32(&payload.code_hash_hex.to_hex(), "code_hash")?;
        let abi_hash = parse_hex32(&payload.abi_hash_hex.to_hex(), "abi_hash")?;
        Ok((code_hash, abi_hash))
    }

    fn upsert_manifest(
        state_transaction: &mut StateTransaction<'_, '_>,
        key: iroha_crypto::Hash,
        abi_hash: [u8; 32],
        provenance: Option<&ManifestProvenance>,
    ) -> Result<bool, Error> {
        let code_bytes = state_transaction
            .world
            .contract_code
            .get(&key)
            .ok_or_else(|| {
                invalid_parameter(
                    "verified contract bytecode must be registered before governance enactment",
                )
            })?;
        let verified = ivm::verify_contract_artifact(code_bytes).map_err(|error| {
            invalid_parameter(format!(
                "stored governance contract bytecode is invalid: {error}"
            ))
        })?;
        crate::smartcontracts::ivm::validate_cycle_ceiling(
            &verified.metadata,
            state_transaction.pipeline.ivm_max_cycles_upper_bound,
        )
        .map_err(|error| invalid_parameter(error.to_string()))?;
        if verified.code_hash != key {
            return Err(invariant(
                "stored governance contract bytecode hash mismatch",
            ));
        }
        let verified_abi_hash: [u8; 32] = verified.abi_hash.into();
        if verified_abi_hash != abi_hash {
            return Err(invalid_parameter(
                "governance proposal abi_hash does not match the verified contract artifact",
            ));
        }

        if let Some(existing) = state_transaction.world.contract_manifests.get(&key) {
            if existing.signature_payload() != verified.manifest.signature_payload() {
                return Err(invariant(
                    "existing manifest does not match the verified contract artifact",
                ));
            }
            ensure_manifest_signature(existing)?;
            Ok(false)
        } else {
            let provenance = provenance.ok_or_else(|| {
                invalid_parameter(
                    "manifest_provenance for the exact verified manifest is required for governance contract deployment"
                        ,
                )
            })?;
            let mut manifest = verified.manifest;
            manifest.provenance = Some(provenance.clone());
            ensure_manifest_signature(&manifest)?;
            state_transaction
                .world
                .contract_manifests
                .insert(key, manifest);
            Ok(true)
        }
    }

    fn mark_proposal_enacted(state_transaction: &mut StateTransaction<'_, '_>, pid: [u8; 32]) {
        if let Some(mut rec) = state_transaction
            .world
            .governance_proposals
            .get(&pid)
            .cloned()
        {
            rec.status = GovernanceProposalStatus::Enacted;
            rec.enacted_at_height = Some(state_transaction._curr_block.height().get());
            state_transaction
                .world
                .governance_proposals
                .insert(pid, rec);
        }
    }

    fn mark_proposal_superseded(state_transaction: &mut StateTransaction<'_, '_>, pid: [u8; 32]) {
        if let Some(mut record) = state_transaction
            .world
            .governance_proposals
            .get(&pid)
            .cloned()
        {
            record.status = GovernanceProposalStatus::Superseded;
            state_transaction
                .world
                .governance_proposals
                .insert(pid, record);
        }
    }

    fn validation_fee_parliament_authorization(
        proposal_id: [u8; 32],
        proposal: &GovernanceProposalRecord,
        enacted_at_height: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<ValidationFeeParliamentAuthorizationV1, Error> {
        let proposal_fingerprint = proposal.kind.fingerprint();
        if proposal_id != proposal_fingerprint {
            return Err(invariant(
                "validation-fee proposal id differs from its exact typed fingerprint",
            ));
        }
        let evidence = proposal
            .finalization_evidence
            .as_ref()
            .ok_or_else(|| invariant("validation-fee proposal has no finalization evidence"))?;
        if evidence.proposal_id != proposal_id
            || evidence.referendum_id != proposal_id
            || !evidence.approved
        {
            return Err(invariant(
                "validation-fee proposal finalization evidence is not an exact approval",
            ));
        }
        let snapshot = proposal
            .parliament_snapshot
            .as_ref()
            .ok_or_else(|| invariant("validation-fee proposal has no parliament snapshot"))?;
        if compute_parliament_roster_root(&snapshot.bodies)? != snapshot.roster_root {
            return Err(invariant(
                "validation-fee proposal parliament roster commitment mismatch",
            ));
        }
        let referendum_id = hex::encode(proposal_id);
        let referendum = state_transaction
            .world
            .governance_referenda
            .get(&referendum_id)
            .copied()
            .ok_or_else(|| invariant("validation-fee proposal has no retained referendum"))?;
        let rules = validation_fee_plain_electorate_rules(&proposal.kind).ok_or_else(|| {
            invariant("validation-fee proposal is missing its retained PLAIN electorate rules")
        })?;
        if evidence.mode != gov::VotingMode::Plain
            || evidence.finalized_at_height != referendum.h_end
            || evidence.min_turnout != rules.min_turnout
            || evidence.approval_threshold_numerator != rules.approval_threshold_numerator
            || evidence.approval_threshold_denominator != rules.approval_threshold_denominator
        {
            return Err(invariant_boxed(
                "validation-fee finalization evidence differs from its retained PLAIN electorate rules"
                    .into(),
            ));
        }
        let approvals = state_transaction
            .world
            .governance_stage_approvals
            .get(&referendum_id)
            .cloned()
            .ok_or_else(|| {
                invariant("validation-fee proposal has no parliament approval record")
            })?;
        if !parliament_approval_gate_met(&proposal.kind, &approvals, snapshot.selection_epoch)
            || required_parliament_bodies(&proposal.kind)
                .iter()
                .copied()
                .any(|body| approvals.rejection_quorum_met(body, snapshot.selection_epoch))
        {
            return Err(invariant(
                "validation-fee proposal does not retain seven-body Parliament approval",
            ));
        }
        if approvals.approval_gate_height.is_none() {
            return Err(invariant_boxed(
                "validation-fee proposal does not retain its Parliament approval gate height"
                    .into(),
            ));
        }
        let electorate = retained_validation_fee_plain_electorate_snapshot(
            proposal_id,
            proposal,
            referendum,
            &approvals,
            rules,
        )?;

        let authorization = ValidationFeeParliamentAuthorizationV1 {
            proposal_id,
            proposal_fingerprint,
            proposal_time_roster_root: snapshot.roster_root,
            plain_electorate_snapshot_root: electorate.roster_root,
            plain_electorate_snapshot_member_count: electorate.member_count,
            plain_electorate_snapshot_captured_at_height: electorate.captured_at_height,
            plain_electorate_snapshot_approval_gate_height: electorate.approval_gate_height,
            referendum_window: ValidationFeeGovernanceWindowV1 {
                lower: referendum.h_start,
                upper: referendum.h_end,
            },
            finalization: ValidationFeeFinalizationEvidenceV1 {
                referendum_id: evidence.referendum_id,
                finalized_at_height: evidence.finalized_at_height,
                mode: match evidence.mode {
                    gov::VotingMode::Zk => ValidationFeeGovernanceVotingModeV1::Zk,
                    gov::VotingMode::Plain => ValidationFeeGovernanceVotingModeV1::Plain,
                },
                approve: evidence.approve,
                reject: evidence.reject,
                abstain: evidence.abstain,
                min_turnout: evidence.min_turnout,
                approval_threshold_numerator: evidence.approval_threshold_numerator,
                approval_threshold_denominator: evidence.approval_threshold_denominator,
                approved: evidence.approved,
            },
            enacted_at_height,
        };
        if let Some(reason) = authorization.invariant_error() {
            return Err(invariant_boxed(
                format!("invalid validation-fee Parliament authorization: {reason}").into(),
            ));
        }
        Ok(authorization)
    }

    fn enacted_validation_fee_payout_lifecycle(
        payload: &ValidationFeePolicyProposal,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<ValidationFeePayoutLifecycleReferenceV1>, Error> {
        let Some(payout_binding) = payload.policy.treasury_payout_binding.as_ref() else {
            if payload.payout_lifecycle_proposal_id.is_some() {
                return Err(invariant(
                    "validation-fee policy without a payout binding references a lifecycle",
                ));
            }
            return Ok(None);
        };
        let lifecycle_id = payload.payout_lifecycle_proposal_id.ok_or_else(|| {
            invariant("validation-fee payout policy has no lifecycle proposal id")
        })?;
        let lifecycle = state_transaction
            .world
            .governance_proposals
            .get(&lifecycle_id)
            .cloned()
            .ok_or_else(|| invariant("validation-fee payout lifecycle proposal not found"))?;
        if lifecycle.status != GovernanceProposalStatus::Enacted {
            return Err(invariant(
                "validation-fee payout lifecycle must be enacted before policy enactment",
            ));
        }
        let lifecycle_enacted_at_height = lifecycle
            .enacted_at_height
            .ok_or_else(|| invariant("validation-fee payout lifecycle has no enactment height"))?;
        let lifecycle_payload =
            lifecycle
                .as_validation_fee_payout_lifecycle()
                .ok_or_else(|| {
                    invariant("referenced proposal is not a validation-fee payout lifecycle")
                })?;
        if &lifecycle_payload.payout_binding != payout_binding {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle does not authorize the exact policy binding"
                    .into(),
            ));
        }
        if lifecycle_payload.plain_electorate_rules != payload.plain_electorate_rules {
            return Err(invariant_boxed(
                "validation-fee policy and payout lifecycle bind different PLAIN electorate rules"
                    .into(),
            ));
        }
        validate_validation_fee_payout_lifecycle_runtime(payout_binding, state_transaction)?;
        let derived_lifecycle_seal = lifecycle_payload
            .payout_binding
            .lifecycle_seal()
            .map_err(|_| invariant("failed to derive validation-fee payout lifecycle seal"))?;
        if derived_lifecycle_seal == [0; 32] {
            return Err(invariant(
                "enacted validation-fee payout lifecycle derives an invalid zero seal",
            ));
        }
        let parliament_authorization = validation_fee_parliament_authorization(
            lifecycle_id,
            &lifecycle,
            lifecycle_enacted_at_height,
            state_transaction,
        )?;
        Ok(Some(ValidationFeePayoutLifecycleReferenceV1 {
            lifecycle_seal: derived_lifecycle_seal,
            parliament_authorization,
            plain_electorate_rules: lifecycle_payload.plain_electorate_rules.clone(),
        }))
    }

    fn enact_validation_fee_policy(
        proposal_id: [u8; 32],
        proposal: &GovernanceProposalRecord,
        payload: &ValidationFeePolicyProposal,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<bool, Error> {
        let mut registry = validation_fee_policy_registry(state_transaction)?.unwrap_or(
            ValidationFeePolicyRegistryV1 {
                registered_policies: Vec::new(),
            },
        );
        let predecessor_is_current = match registry.head() {
            None => {
                payload.policy.policy_version == 1 && payload.policy.previous_policy_hash.is_none()
            }
            Some(head) => {
                head.policy
                    .policy_version
                    .checked_add(1)
                    .is_some_and(|version| version == payload.policy.policy_version)
                    && payload.policy.previous_policy_hash == Some(head.policy_hash)
            }
        };
        if !predecessor_is_current {
            mark_proposal_superseded(state_transaction, proposal_id);
            return Ok(false);
        }

        let _ = validate_validation_fee_policy_proposal(&payload.policy, state_transaction)?;
        let enacted_at_height = state_transaction._curr_block.height().get();
        ensure_validation_fee_policy_activation_delay(
            payload.policy.effective_from_height,
            enacted_at_height,
        )?;
        let parliament_authorization = validation_fee_parliament_authorization(
            proposal_id,
            proposal,
            enacted_at_height,
            state_transaction,
        )?;
        let payout_lifecycle = enacted_validation_fee_payout_lifecycle(payload, state_transaction)?;
        let entry = ValidationFeePolicyRegistryEntryV1::from_enactment(
            payload.policy.clone(),
            payload.plain_electorate_rules.clone(),
            parliament_authorization,
            payout_lifecycle,
        )
        .map_err(|_| invariant("failed to hash enacted validation-fee policy"))?;
        registry.registered_policies.push(entry);
        registry.validate().map_err(|error| {
            invariant_boxed(format!("enacted validation-fee registry is invalid: {error}").into())
        })?;

        let next = registry.into_custom_parameter();
        let previous = {
            let parameters = state_transaction.world.parameters.get_mut();
            let previous = parameters.custom().get(next.id()).cloned();
            parameters.set_parameter(Parameter::Custom(next.clone()));
            previous
        };
        state_transaction
            .world
            .emit_events(Some(ConfigurationEvent::Changed(ParameterChanged {
                old_value: Parameter::Custom(previous.unwrap_or_else(|| next.clone())),
                new_value: Parameter::Custom(next),
            })));
        Ok(true)
    }

    fn ensure_validation_fee_policy_activation_delay(
        effective_from_height: u64,
        enacted_at_height: u64,
    ) -> Result<u64, Error> {
        let minimum_effective_height = enacted_at_height
            .checked_add(
                iroha_data_model::validation_fee::VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS,
            )
            .ok_or_else(|| {
                invariant("validation-fee activation delay overflows the block-height domain")
            })?;
        if effective_from_height != minimum_effective_height {
            return Err(invalid_parameter(format!(
                "validation-fee policy effective height must equal {minimum_effective_height}"
            )));
        }
        Ok(minimum_effective_height)
    }

    fn ensure_contract_subject_binding(
        state_transaction: &mut StateTransaction<'_, '_>,
        contract_address: &ContractAddress,
    ) -> Result<AccountId, Error> {
        let contract_subject = match state_transaction
            .world
            .contract_subject_bindings
            .get(contract_address)
        {
            Some(binding) => {
                binding
                    .validate_for(contract_address)
                    .map_err(|message| invariant_boxed(message.into()))?;
                binding.subject.clone()
            }
            None => {
                let binding =
                    crate::smartcontracts::code::ContractSubjectBinding::new(contract_address);
                let subject = binding.subject.clone();
                state_transaction
                    .world
                    .contract_subject_bindings
                    .insert(contract_address.clone(), binding);
                subject
            }
        };
        match state_transaction
            .world
            .contract_subject_addresses
            .get(&contract_subject)
        {
            Some(existing) if existing != contract_address => {
                return Err(invariant_boxed(
                    format!(
                        "contract subject `{contract_subject}` is already bound to `{existing}`"
                    )
                    .into(),
                ));
            }
            Some(_) => {}
            None => {
                state_transaction
                    .world
                    .contract_subject_addresses
                    .insert(contract_subject.clone(), contract_address.clone());
            }
        }
        Ok(contract_subject)
    }

    fn bind_contract_instance(
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
        payload: &DeployContractProposal,
        key: iroha_crypto::Hash,
    ) -> Result<bool, Error> {
        let contract_address = payload.contract_address.clone();
        let contract_subject =
            ensure_contract_subject_binding(state_transaction, &contract_address)?;
        let manifest = state_transaction
            .world
            .contract_manifests
            .get(&key)
            .cloned()
            .ok_or_else(|| {
                invalid_parameter(
                    "exact verified manifest must be registered before governance binding",
                )
            })?;
        let code_bytes = verify_registered_contract_artifact_for_manifest(
            &state_transaction.world,
            &key,
            &manifest,
        )?;
        let declares_hajimari = manifest.entrypoints.as_ref().is_some_and(|entrypoints| {
            entrypoints
                .iter()
                .any(|entrypoint| entrypoint.kind == EntryPointKind::Hajimari)
        });
        if let Some(existing) = state_transaction
            .world
            .contract_instances
            .get(&contract_address)
        {
            if *existing != key {
                return Err(invariant(
                    "contract instance already bound to a different code hash",
                ));
            }
            return Ok(false);
        }
        let pending_lifecycle = declares_hajimari
            .then(|| {
                crate::smartcontracts::code::new_pending_contract_lifecycle(
                    state_transaction,
                    &contract_address,
                    None,
                    key,
                    EntryPointKind::Hajimari,
                )
            })
            .transpose()
            .map_err(|error| invariant_boxed(error.to_owned().into()))?;
        register_manifest_triggers(
            authority,
            state_transaction,
            &contract_address,
            &contract_subject,
            &code_bytes,
            &manifest,
        )?;
        state_transaction
            .world
            .contract_instances
            .insert(contract_address.clone(), key);
        crate::smartcontracts::code::set_pending_contract_lifecycle(
            state_transaction,
            &contract_address,
            pending_lifecycle,
        );
        Ok(true)
    }

    #[cfg(feature = "telemetry")]
    fn record_enactment_telemetry(
        state_transaction: &mut StateTransaction<'_, '_>,
        payload: &DeployContractProposal,
        code_hash: [u8; 32],
        abi_hash: [u8; 32],
        manifest_inserted: bool,
        instance_bound_new: bool,
    ) {
        if manifest_inserted {
            state_transaction
                .telemetry
                .record_manifest_activation(None, "manifest_inserted");
        }
        if instance_bound_new {
            let activated_at_ms_u128 = state_transaction._curr_block.creation_time().as_millis();
            let activated_at_ms = u64::try_from(activated_at_ms_u128).unwrap_or(u64::MAX);
            let activation = GovernanceManifestActivation {
                contract_address: payload.contract_address.to_string(),
                code_hash_hex: hex::encode(code_hash),
                abi_hash_hex: Some(hex::encode(abi_hash)),
                height: state_transaction._curr_block.height().get(),
                activated_at_ms,
            };
            state_transaction
                .telemetry
                .record_manifest_activation(Some(activation), "instance_bound");
        }
    }

    fn close_referendum_if_open(state_transaction: &mut StateTransaction<'_, '_>, pid_hex: &str) {
        if let Some(mut ref_rec) = state_transaction
            .world
            .governance_referenda
            .get(pid_hex)
            .copied()
        {
            if ref_rec.status != GovernanceReferendumStatus::Closed {
                ref_rec.status = GovernanceReferendumStatus::Closed;
                state_transaction
                    .world
                    .governance_referenda
                    .insert(pid_hex.to_owned(), ref_rec);
            }
        }
    }

    fn enact_runtime_upgrade_proposal(
        state_transaction: &mut StateTransaction<'_, '_>,
        payload: &RuntimeUpgradeProposal,
        proposer: &AccountId,
    ) -> Result<(), Error> {
        let now_h = state_transaction._curr_block.height().get();
        if now_h > payload.manifest.start_height {
            return Err(invariant(
                "runtime upgrade start_height already passed before enactment",
            ));
        }

        let id = payload.manifest.id();
        if let Some(existing) = state_transaction.world.runtime_upgrades.get(&id) {
            if existing.manifest != payload.manifest {
                return Err(invariant("runtime upgrade id collision"));
            }
            if matches!(
                existing.status,
                runtime_model::RuntimeUpgradeStatus::Canceled
            ) {
                return Err(invariant("runtime upgrade already canceled"));
            }
            return Ok(());
        }

        validate_runtime_upgrade_provenance(&payload.manifest, state_transaction)?;
        ensure_runtime_upgrade_abi_version(&payload.manifest, state_transaction)?;
        validate_runtime_upgrade_surface(&payload.manifest, state_transaction)?;
        ensure_runtime_upgrade_no_overlap(&payload.manifest, state_transaction)?;

        let mut status = runtime_model::RuntimeUpgradeStatus::Proposed;
        if now_h == payload.manifest.start_height {
            status = runtime_model::RuntimeUpgradeStatus::ActivatedAt(now_h);
        }
        state_transaction.world.runtime_upgrades.insert(
            id,
            runtime_model::RuntimeUpgradeRecord {
                manifest: payload.manifest.clone(),
                status,
                proposer: proposer.clone(),
                created_height: now_h,
            },
        );
        state_transaction
            .world
            .emit_events(Some(RuntimeUpgradeEvent::Proposed(
                RuntimeUpgradeProposed {
                    id,
                    abi_version: payload.manifest.abi_version,
                    start_height: payload.manifest.start_height,
                    end_height: payload.manifest.end_height,
                },
            )));
        #[cfg(feature = "telemetry")]
        {
            state_transaction
                .telemetry
                .inc_runtime_upgrade_event("proposed");
        }
        if matches!(status, runtime_model::RuntimeUpgradeStatus::ActivatedAt(_)) {
            state_transaction
                .world
                .emit_events(Some(RuntimeUpgradeEvent::Activated(
                    RuntimeUpgradeActivated {
                        id,
                        abi_version: payload.manifest.abi_version,
                        at_height: now_h,
                    },
                )));
            #[cfg(feature = "telemetry")]
            {
                state_transaction
                    .telemetry
                    .inc_runtime_upgrade_event("activated");
            }
        }
        Ok(())
    }

    fn process_council_members(
        members: &[AccountId],
        epoch: u64,
        required_bond: &Quantity,
        citizen_cfg: &iroha_config::parameters::actual::CitizenServiceDiscipline,
        current_height: u64,
        world: &mut WorldTransaction<'_, '_>,
        updated_citizens: &mut BTreeMap<AccountId, CitizenshipRecord>,
    ) -> Result<(), Error> {
        for account_id in members {
            let Some(mut record) = world.citizens.get(account_id).cloned() else {
                return Err(invariant("council members must be registered citizens"));
            };
            if &record.amount < required_bond {
                return Err(invariant(
                    "council members must meet the citizenship bond floor for the role",
                ));
            }
            assign_citizen_seat(&mut record, epoch, current_height, citizen_cfg)?;
            updated_citizens.insert(account_id.clone(), record);
        }
        Ok(())
    }

    fn process_council_alternates(
        alternates: &[AccountId],
        epoch: u64,
        required_bond: &Quantity,
        current_height: u64,
        world: &mut WorldTransaction<'_, '_>,
        updated_citizens: &mut BTreeMap<AccountId, CitizenshipRecord>,
    ) -> Result<(), Error> {
        for account_id in alternates {
            let Some(mut record) = world.citizens.get(account_id).cloned() else {
                return Err(invariant("council alternates must be registered citizens"));
            };
            if &record.amount < required_bond {
                return Err(invariant(
                    "council alternates must meet the citizenship bond floor for the role",
                ));
            }
            ensure_citizen_available(&mut record, epoch, current_height)?;
            updated_citizens.entry(account_id.clone()).or_insert(record);
        }
        Ok(())
    }

    fn ensure_unique_council_roster(
        members: &[AccountId],
        alternates: &[AccountId],
    ) -> Result<(), Error> {
        let mut members_seen = BTreeSet::new();
        for member in members {
            if !members_seen.insert(member) {
                return Err(invariant("council roster contains duplicate member"));
            }
        }
        let mut alternates_seen = BTreeSet::new();
        for alternate in alternates {
            if members_seen.contains(alternate) {
                return Err(invariant(
                    "council roster account cannot be both member and alternate",
                ));
            }
            if !alternates_seen.insert(alternate) {
                return Err(invariant("council roster contains duplicate alternate"));
            }
        }
        Ok(())
    }

    fn permission_targets_trigger(permission: &Permission, trigger_id: &TriggerId) -> bool {
        iroha_executor_data_model::permission::trigger::CanUnregisterTrigger::try_from(permission)
            .is_ok_and(|token| &token.trigger == trigger_id)
            || iroha_executor_data_model::permission::trigger::CanModifyTrigger::try_from(
                permission,
            )
            .is_ok_and(|token| &token.trigger == trigger_id)
            || iroha_executor_data_model::permission::trigger::CanExecuteTrigger::try_from(
                permission,
            )
            .is_ok_and(|token| &token.trigger == trigger_id)
            || iroha_executor_data_model::permission::trigger::CanModifyTriggerMetadata::try_from(
                permission,
            )
            .is_ok_and(|token| &token.trigger == trigger_id)
    }

    fn require_sole_direct_validation_fee_runtime_permission_holder(
        state_transaction: &StateTransaction<'_, '_>,
        permission: &Permission,
        required_holder: &AccountId,
        selector_label: &str,
    ) -> Result<(), Error> {
        let direct_holders = state_transaction
            .world
            .account_permissions
            .iter()
            .filter_map(|(account_id, permissions)| {
                permissions
                    .iter()
                    .any(|candidate| candidate == permission)
                    .then_some(account_id)
            })
            .collect::<Vec<_>>();
        if direct_holders.len() != 1 || direct_holders[0] != required_holder {
            return Err(invariant_boxed(
                format!(
                    "validation-fee payout lifecycle requires the bound subject to be the sole direct holder of {selector_label}"
                )
                .into(),
            ));
        }
        if state_transaction
            .world
            .roles
            .iter()
            .any(|(_, role)| role.permissions().any(|candidate| candidate == permission))
        {
            return Err(invariant_boxed(
                format!(
                    "validation-fee payout lifecycle forbids role ownership of {selector_label}"
                )
                .into(),
            ));
        }
        Ok(())
    }

    fn validation_fee_payout_effect_permission(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
    ) -> Permission {
        iroha_executor_data_model::permission::asset::CanTransferAsset {
            asset: AssetId::new(
                binding.sbd_asset_id.clone(),
                binding.treasury_account_id.clone(),
            ),
        }
        .into()
    }

    fn require_absent_validation_fee_runtime_permission(
        state_transaction: &StateTransaction<'_, '_>,
        permission: &Permission,
        permission_label: &str,
    ) -> Result<(), Error> {
        if state_transaction
            .world
            .account_permissions
            .iter()
            .any(|(_, permissions)| permissions.iter().any(|candidate| candidate == permission))
        {
            return Err(invariant_boxed(
                format!(
                    "validation-fee payout lifecycle requires {permission_label} to be absent before enactment"
                )
                .into(),
            ));
        }
        if state_transaction
            .world
            .roles
            .iter()
            .any(|(_, role)| role.permissions().any(|candidate| candidate == permission))
        {
            return Err(invariant_boxed(
                format!(
                    "validation-fee payout lifecycle forbids role ownership of {permission_label}"
                )
                .into(),
            ));
        }
        Ok(())
    }

    fn install_derived_validation_fee_runtime_permissions_with_validation<F>(
        permissions: Vec<(Permission, AccountId, &'static str)>,
        state_transaction: &mut StateTransaction<'_, '_>,
        validate_installed: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&StateTransaction<'_, '_>) -> Result<(), Error>,
    {
        for (permission, _, permission_label) in &permissions {
            require_absent_validation_fee_runtime_permission(
                state_transaction,
                permission,
                permission_label,
            )?;
        }
        for (permission, required_holder, _) in &permissions {
            state_transaction
                .world
                .add_account_permission(required_holder, permission.clone());
        }
        if let Err(error) = validate_installed(state_transaction) {
            for (permission, required_holder, _) in &permissions {
                state_transaction
                    .world
                    .remove_account_permission(required_holder, permission);
                state_transaction.invalidate_permission_cache_for_account(required_holder);
            }
            return Err(error);
        }

        for (permission, required_holder, _) in permissions {
            state_transaction
                .world
                .emit_events(Some(AccountEvent::PermissionAdded(
                    AccountPermissionChanged {
                        account: required_holder.clone(),
                        permission,
                    },
                )));
            state_transaction.invalidate_permission_cache_for_account(&required_holder);
        }
        Ok(())
    }

    fn install_derived_validation_fee_runtime_permissions(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        state_transaction
            .world
            .account(&binding.treasury_account_id)
            .map_err(|_| {
                invariant("validation-fee payout lifecycle wrapper subject account does not exist")
            })?;
        state_transaction
            .world
            .account(&binding.pool_vault_account_id)
            .map_err(|_| {
                invariant("validation-fee payout lifecycle pool subject account does not exist")
            })?;
        let pool_contract_address = state_transaction
            .world
            .contract_subject_addresses
            .get(&binding.pool_vault_account_id)
            .cloned()
            .ok_or_else(|| {
                invariant_boxed(
                    "validation-fee payout lifecycle pool vault must be an active contract subject"
                        .into(),
                )
            })?;
        let permissions = validation_fee_runtime_permissions(binding, &pool_contract_address);
        install_derived_validation_fee_runtime_permissions_with_validation(
            permissions,
            state_transaction,
            |state_transaction| {
                validate_validation_fee_payout_lifecycle_runtime(binding, state_transaction)
            },
        )?;
        Ok(())
    }

    fn validation_fee_runtime_permissions(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
        pool_contract_address: &ContractAddress,
    ) -> Vec<(Permission, AccountId, &'static str)> {
        vec![
            (
                iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                    contract: binding.contract_address.clone(),
                    entrypoint: binding.entrypoint.to_string(),
                }
                .into(),
                binding.treasury_account_id.clone(),
                "the wrapper payout selector",
            ),
            (
                iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                    contract: pool_contract_address.clone(),
                    entrypoint: crate::validation_fee::VALIDATION_FEE_POOL_SWAP_ENTRYPOINT.to_owned(),
                }
                .into(),
                binding.treasury_account_id.clone(),
                "the pool swap selector",
            ),
            (
                validation_fee_payout_effect_permission(binding),
                binding.pool_vault_account_id.clone(),
                "the wrapper SBD asset transfer effect",
            ),
        ]
    }

    fn validate_validation_fee_payout_lifecycle_runtime(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        validate_validation_fee_payout_lifecycle_runtime_with_effect(
            binding,
            state_transaction,
            true,
        )
    }

    fn validate_validation_fee_payout_lifecycle_runtime_before_effect_install(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        validate_validation_fee_payout_lifecycle_runtime_with_effect(
            binding,
            state_transaction,
            false,
        )
    }

    fn validate_validation_fee_payout_lifecycle_runtime_with_effect(
        binding: &ValidationFeeTreasuryPayoutBindingV1,
        state_transaction: &StateTransaction<'_, '_>,
        require_derived_permissions: bool,
    ) -> Result<(), Error> {
        let record = fetch_bound_contract_record(state_transaction, &binding.contract_address)
            .ok_or_else(|| {
                invariant("validation-fee payout lifecycle requires an active immutable contract")
            })?;
        if record.contract_address != binding.contract_address
            || record.contract_subject != binding.treasury_account_id
            || binding.contract_address.subject_id() != binding.treasury_account_id
            || <[u8; 32]>::from(sha2::Sha256::digest(&record.code_bytes)) != binding.code_hash
        {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle contract code or subject differs from its typed binding"
                    .into(),
            ));
        }
        let entrypoints = record.manifest.entrypoints.as_ref().ok_or_else(|| {
            invariant("validation-fee payout lifecycle contract has no manifest entrypoints")
        })?;
        let matching_entrypoints = entrypoints
            .iter()
            .filter(|entrypoint| entrypoint.name == binding.entrypoint.as_ref())
            .collect::<Vec<_>>();
        if matching_entrypoints.len() != 1
            || matching_entrypoints[0].kind != EntryPointKind::Kotoage
            || !matching_entrypoints[0].params.is_empty()
            || matching_entrypoints[0].argument_schema.is_some()
            || matching_entrypoints[0].permission.as_deref()
                != Some(crate::validation_fee::VALIDATION_FEE_PAYOUT_WRAPPER_ENTRYPOINT_PERMISSION)
        {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle requires one argument-free autonomous entrypoint protected by exact contract-selector authorization"
                    .into(),
            ));
        }
        if entrypoints
            .iter()
            .any(|entrypoint| entrypoint.kind == EntryPointKind::Kaizen)
        {
            return Err(invariant(
                "validation-fee payout lifecycle contract must not expose kaizen/改善",
            ));
        }
        let active_code_hash = state_transaction
            .world
            .contract_instances
            .get(&binding.contract_address)
            .copied()
            .ok_or_else(|| invariant("validation-fee payout lifecycle contract is not active"))?;
        let invocation_matches =
            |invocation: &iroha_data_model::transaction::executable::ContractInvocation| {
                invocation.contract_address == binding.contract_address
                    && invocation.expected_code_hash == active_code_hash
                    && invocation.entrypoint == binding.entrypoint.as_ref()
                    && invocation.arguments.is_none()
            };
        let matching_triggers = state_transaction
            .world
            .triggers
            .time_triggers()
            .iter()
            .filter(|(_, action)| {
                match action.executable() {
                    ExecutableRef::ContractCall(invocation) => invocation_matches(invocation),
                    ExecutableRef::Batch(items) => items.iter().any(|item| {
                        matches!(
                            item,
                            iroha_data_model::transaction::executable::ExecutableBatchItem::ContractCall(
                                invocation
                            ) if invocation_matches(invocation)
                        )
                    }),
                    ExecutableRef::Ivm(_) | ExecutableRef::Instructions(_) => false,
                }
            })
            .collect::<Vec<_>>();
        if matching_triggers.len() != 1 {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle requires exactly one scheduled Time trigger"
                    .into(),
            ));
        }
        let (trigger_id, action) = matching_triggers[0];
        if action.authority() != &binding.treasury_account_id
            || !matches!(action.executable(), ExecutableRef::ContractCall(invocation) if invocation_matches(invocation))
            || action.repeats != iroha_data_model::trigger::action::Repeats::Indefinitely
            || action.retry_policy.is_some()
            || !trigger_is_enabled(&action.metadata)
        {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle trigger must be enabled, indefinite, and retry-free"
                    .into(),
            ));
        }
        let account_permission_exists =
            state_transaction
                .world
                .account_permissions
                .iter()
                .any(|(_, permissions)| {
                    permissions
                        .iter()
                        .any(|permission| permission_targets_trigger(permission, trigger_id))
                });
        let role_permission_exists = state_transaction.world.roles.iter().any(|(_, role)| {
            role.permissions
                .iter()
                .any(|permission| permission_targets_trigger(permission, trigger_id))
        });
        if account_permission_exists || role_permission_exists {
            return Err(invariant(
                "validation-fee payout lifecycle trigger permissions must not be delegated",
            ));
        }

        let pool_contract_address = state_transaction
            .world
            .contract_subject_addresses
            .get(&binding.pool_vault_account_id)
            .cloned()
            .ok_or_else(|| {
                invariant_boxed(
                    "validation-fee payout lifecycle pool vault must be an active contract subject"
                        .into(),
                )
            })?;
        let pool_record = fetch_bound_contract_record(state_transaction, &pool_contract_address)
            .ok_or_else(|| {
                invariant("validation-fee payout lifecycle requires an active pool contract")
            })?;
        if pool_record.contract_subject != binding.pool_vault_account_id
            || pool_contract_address.subject_id() != binding.pool_vault_account_id
        {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle pool contract subject differs from the bound vault"
                    .into(),
            ));
        }
        let pool_entrypoints = pool_record.manifest.entrypoints.as_ref().ok_or_else(|| {
            invariant("validation-fee payout lifecycle pool contract has no manifest entrypoints")
        })?;
        let matching_pool_entrypoints = pool_entrypoints
            .iter()
            .filter(|entrypoint| {
                entrypoint.name == crate::validation_fee::VALIDATION_FEE_POOL_SWAP_ENTRYPOINT
            })
            .collect::<Vec<_>>();
        if matching_pool_entrypoints.len() != 1
            || matching_pool_entrypoints[0].kind != EntryPointKind::Kotoage
            || matching_pool_entrypoints[0].permission.as_deref()
                != Some(crate::validation_fee::VALIDATION_FEE_PAYOUT_WRAPPER_ENTRYPOINT_PERMISSION)
        {
            return Err(invariant_boxed(
                "validation-fee payout lifecycle requires one exact protected public pool swap selector"
                    .into(),
            ));
        }

        for (permission, required_holder, permission_label) in
            validation_fee_runtime_permissions(binding, &pool_contract_address)
        {
            if require_derived_permissions {
                require_sole_direct_validation_fee_runtime_permission_holder(
                    state_transaction,
                    &permission,
                    &required_holder,
                    permission_label,
                )?;
            } else {
                require_absent_validation_fee_runtime_permission(
                    state_transaction,
                    &permission,
                    permission_label,
                )?;
            }
        }
        Ok(())
    }

    impl Execute for gov::EnactReferendum {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let pid = self.referendum_id;
            let pid_hex = hex::encode(pid);
            let (proposal, already_terminal) = load_proposal(state_transaction, pid, &pid_hex)?;
            validate_referendum_enactment_binding(&self, &proposal, state_transaction, &pid_hex)?;
            if already_terminal {
                // Enactment is idempotent. Replaying an already-enacted referendum must not
                // re-run its payload against newer state (for example, resurrecting a removed
                // SCCP route or overwriting a subsequent governance update).
                return Ok(());
            }
            match &proposal.kind {
                ProposalKind::DeployContract(payload) => {
                    let payload = payload.clone();
                    let (code_hash_b, abi_hash_b) = extract_hashes(&payload)?;
                    let key = iroha_crypto::Hash::prehashed(code_hash_b);

                    let manifest_inserted = upsert_manifest(
                        state_transaction,
                        key,
                        abi_hash_b,
                        payload.manifest_provenance.as_ref(),
                    )?;
                    #[cfg(not(feature = "telemetry"))]
                    let _ = manifest_inserted;

                    let instance_bound_new = bind_contract_instance(
                        &proposal.proposer,
                        state_transaction,
                        &payload,
                        key,
                    )?;
                    #[cfg(not(feature = "telemetry"))]
                    let _ = instance_bound_new;

                    #[cfg(feature = "telemetry")]
                    record_enactment_telemetry(
                        state_transaction,
                        &payload,
                        code_hash_b,
                        abi_hash_b,
                        manifest_inserted,
                        instance_bound_new,
                    );
                }
                ProposalKind::RuntimeUpgrade(payload) => {
                    enact_runtime_upgrade_proposal(state_transaction, payload, &proposal.proposer)?;
                }
                ProposalKind::SccpRouteGovernance(payload) => {
                    apply_sccp_route_governance_action(
                        payload.action.as_ref().clone(),
                        state_transaction,
                    )?;
                }
                ProposalKind::ValidationFeePolicy(payload) => {
                    if !enact_validation_fee_policy(pid, &proposal, payload, state_transaction)? {
                        close_referendum_if_open(state_transaction, &pid_hex);
                        return Ok(());
                    }
                }
                ProposalKind::ValidationFeePayoutLifecycle(payload) => {
                    if let Some(reason) = payload.payout_binding.invariant_error() {
                        return Err(invariant_boxed(
                            format!("invalid enacted validation-fee payout lifecycle: {reason}")
                                .into(),
                        ));
                    }
                    let derived_lifecycle_seal =
                        payload.payout_binding.lifecycle_seal().map_err(|_| {
                            invariant_boxed(
                                "failed to derive enacted validation-fee payout lifecycle seal"
                                    .into(),
                            )
                        })?;
                    if derived_lifecycle_seal == [0; 32] {
                        return Err(invariant_boxed(
                            "enacted validation-fee payout lifecycle derives an invalid zero seal"
                                .into(),
                        ));
                    }
                    validate_validation_fee_payout_lifecycle_runtime_before_effect_install(
                        &payload.payout_binding,
                        state_transaction,
                    )?;
                    let enactment_height = state_transaction._curr_block.height().get();
                    let _ = validation_fee_parliament_authorization(
                        pid,
                        &proposal,
                        enactment_height,
                        state_transaction,
                    )?;
                    install_derived_validation_fee_runtime_permissions(
                        &payload.payout_binding,
                        state_transaction,
                    )?;
                }
            }

            mark_proposal_enacted(state_transaction, pid);

            close_referendum_if_open(state_transaction, &pid_hex);

            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::ProposalEnacted(
                    GovernanceProposalEnacted { id: pid },
                )));
            Ok(())
        }
    }

    impl Execute for scode::ActivateContractInstance {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_binding_governance(
                authority,
                self.contract_address(),
                state_transaction,
            )?;
            let key = *self.code_hash();
            let contract_address = self.contract_address().clone();
            let Some(manifest) = state_transaction
                .world
                .contract_manifests
                .get(&key)
                .cloned()
            else {
                return Err(invalid_parameter("manifest for code_hash not found"));
            };
            let code_bytes = verify_registered_contract_artifact_for_manifest(
                &state_transaction.world,
                &key,
                &manifest,
            )?;
            let contract_subject =
                ensure_contract_subject_binding(state_transaction, &contract_address)?;
            let existing = state_transaction
                .world
                .contract_instances
                .get(&contract_address)
                .copied();
            if existing == Some(key) {
                // idempotent when same
                return Ok(());
            }
            if existing.is_some()
                && crate::validation_fee::is_enacted_validation_fee_payout_contract(
                    state_transaction,
                    &contract_address,
                )
            {
                return Err(invariant(
                    "an enacted validation-fee payout lifecycle pins this contract code",
                ));
            }

            if existing.is_some()
                && !has_permission(&state_transaction.world, authority, "CanEnactGovernance")
            {
                return Err(invariant_boxed(
                    "not permitted: CanEnactGovernance is required for in-place contract kaizen/改善"
                        .into(),
                ));
            }

            if existing.is_some()
                && crate::smartcontracts::code::pending_contract_lifecycle(
                    &state_transaction.world,
                    &contract_address,
                )
                .map_err(|error| invariant_boxed(error.to_string().into()))?
                .is_some()
            {
                return Err(invariant_boxed(
                    "contract instance cannot perform kaizen/改善 while hajimari/始まり or kaizen/改善 is pending"
                        .into(),
                ));
            }

            let pending_lifecycle_kind = match existing {
                None if manifest.entrypoints.as_ref().is_some_and(|entrypoints| {
                    entrypoints
                        .iter()
                        .any(|entrypoint| entrypoint.kind == EntryPointKind::Hajimari)
                }) =>
                {
                    Some((EntryPointKind::Hajimari, None))
                }
                Some(previous_code_hash)
                    if manifest.entrypoints.as_ref().is_some_and(|entrypoints| {
                        entrypoints
                            .iter()
                            .any(|entrypoint| entrypoint.kind == EntryPointKind::Kaizen)
                    }) =>
                {
                    Some((EntryPointKind::Kaizen, Some(previous_code_hash)))
                }
                None | Some(_) => None,
            };
            let pending_lifecycle = pending_lifecycle_kind
                .map(|(kind, previous_code_hash)| {
                    crate::smartcontracts::code::new_pending_contract_lifecycle(
                        state_transaction,
                        &contract_address,
                        previous_code_hash,
                        key,
                        kind,
                    )
                })
                .transpose()
                .map_err(|error| invariant_boxed(error.to_owned().into()))?;

            if let Some(previous_code_hash) = existing {
                remove_contract_manifest_triggers(state_transaction, &previous_code_hash);
            }
            let needs_trigger_registration =
                manifest.entrypoints.as_ref().is_some_and(|entrypoints| {
                    entrypoints
                        .iter()
                        .any(|entrypoint| !entrypoint.triggers.is_empty())
                });
            if needs_trigger_registration {
                register_manifest_triggers(
                    authority,
                    state_transaction,
                    self.contract_address(),
                    &contract_subject,
                    &code_bytes,
                    &manifest,
                )?;
            }
            state_transaction
                .world
                .contract_instances
                .insert(contract_address.clone(), key);
            crate::smartcontracts::code::set_pending_contract_lifecycle(
                state_transaction,
                &contract_address,
                pending_lifecycle,
            );
            state_transaction
                .world
                .emit_events(Some(SmartContractEvent::InstanceActivated(
                    ContractInstanceActivated {
                        contract_address,
                        code_hash: *self.code_hash(),
                        activated_by: authority.clone(),
                    },
                )));
            Ok(())
        }
    }

    impl Execute for scode::CommitContractDeployment {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let scode::CommitContractDeployment {
                expected_deploy_nonce,
                contract_address,
                code_hash,
                contract_alias,
                lease_expiry_ms,
                expected_previous_contract_address,
            } = self;

            // Deployment never creates or repairs its authority implicitly.
            state_transaction
                .world
                .account(authority)
                .map_err(Error::from)?;
            ensure_contract_binding_governance(authority, &contract_address, state_transaction)?;

            let nonce_key = Name::from_str(
                iroha_data_model::smart_contract::CONTRACT_DEPLOY_NONCE_METADATA_KEY,
            )
            .expect("contract deployment nonce metadata key must remain valid");
            let current_nonce = state_transaction
                .world
                .account(authority)
                .map_err(Error::from)?
                .metadata()
                .get(&nonce_key)
                .map_or(Ok(0_u64), |value| {
                    value.clone().try_into_any_norito::<u64>().map_err(|_| {
                        invariant_boxed(
                            format!(
                                "account metadata key `{nonce_key}` contains an invalid native contract deployment nonce"
                            )
                            .into(),
                        )
                    })
                })?;
            if current_nonce != expected_deploy_nonce {
                return Err(invalid_parameter(format!(
                    "stale contract deployment nonce: expected {expected_deploy_nonce}, current {current_nonce}"
                )));
            }
            let next_nonce = current_nonce
                .checked_add(1)
                .ok_or_else(|| invalid_parameter("contract deployment nonce overflow"))?;

            let (_, _, alias_dataspace_id) =
                crate::smartcontracts::isi::domain::isi::resolve_contract_alias_components(
                    state_transaction,
                    &contract_alias,
                )?;
            let address_dataspace_id = contract_address
                .dataspace_id()
                .map_err(|err| invalid_parameter(err.to_string()))?;
            if address_dataspace_id != alias_dataspace_id {
                return Err(invalid_parameter(
                    "contract alias dataspace must match contract address dataspace",
                ));
            }
            let derived_address = ContractAddress::derive(
                iroha_data_model::account::address::chain_discriminant(),
                authority,
                current_nonce,
                alias_dataspace_id,
            )
            .map_err(|err| invalid_parameter(err.to_string()))?;
            if contract_address != derived_address {
                return Err(invalid_parameter(format!(
                    "contract address does not match authority, nonce, chain, and alias dataspace; expected {derived_address}"
                )));
            }
            if state_transaction
                .world
                .contract_instances
                .get(&contract_address)
                .is_some()
            {
                return Err(invariant_boxed(
                    format!("new contract address `{contract_address}` is already active").into(),
                ));
            }

            let now_ms = state_transaction.block_unix_timestamp_ms();
            if lease_expiry_ms.is_some_and(|expiry| expiry <= now_ms) {
                return Err(invalid_parameter(
                    "lease_expiry_ms must be greater than the current block timestamp",
                ));
            }

            let raw_previous_contract_address = state_transaction
                .world
                .contract_aliases
                .get(&contract_alias)
                .cloned();
            let current_previous_contract_address = raw_previous_contract_address
                .as_ref()
                .map(|previous| {
                    let binding = state_transaction
                        .world
                        .contract_alias_bindings
                        .get(previous)
                        .ok_or_else(|| {
                            invariant_boxed(
                                format!(
                                    "contract alias `{contract_alias}` has no canonical binding record"
                                )
                                .into(),
                            )
                        })?;
                    if binding.alias != contract_alias {
                        return Err(invariant_boxed(
                            format!(
                                "contract alias `{contract_alias}` has an inconsistent canonical binding record"
                            )
                            .into(),
                        ));
                    }
                    Ok((!binding.is_grace_expired_at(now_ms)).then_some(previous.clone()))
                })
                .transpose()?
                .flatten();
            if current_previous_contract_address != expected_previous_contract_address {
                return Err(invalid_parameter(format!(
                    "stale contract alias target for `{contract_alias}`: expected {:?}, current {:?}",
                    expected_previous_contract_address, current_previous_contract_address
                )));
            }
            if current_previous_contract_address.as_ref() == Some(&contract_address) {
                return Err(invariant(
                    "contract deployment cannot rotate an alias to the same address",
                ));
            }
            if let Some(previous) = current_previous_contract_address.as_ref() {
                let previous_dataspace_id = previous
                    .dataspace_id()
                    .map_err(|err| invalid_parameter(err.to_string()))?;
                if previous_dataspace_id != alias_dataspace_id {
                    return Err(invariant_boxed(
                        format!(
                            "current contract alias target `{previous}` belongs to the wrong dataspace"
                        )
                        .into(),
                    ));
                }
                if state_transaction
                    .world
                    .contract_instances
                    .get(previous)
                    .is_none()
                {
                    return Err(invariant_boxed(
                        format!(
                            "current contract alias target `{previous}` is not an active contract"
                        )
                        .into(),
                    ));
                }
                ensure_contract_binding_governance(authority, previous, state_transaction)?;
            }

            crate::smartcontracts::isi::domain::isi::ensure_authority_can_manage_contract_alias(
                state_transaction,
                authority,
                &contract_alias,
            )?;
            crate::smartcontracts::isi::domain::isi::ensure_account_alias_namespace_available_for_contract_alias(
                state_transaction,
                &contract_alias,
            )?;

            let manifest = state_transaction
                .world
                .contract_manifests
                .get(&code_hash)
                .cloned()
                .ok_or_else(|| invalid_parameter("manifest for code_hash not found"))?;
            verify_registered_contract_artifact_for_manifest(
                &state_transaction.world,
                &code_hash,
                &manifest,
            )?;

            // Clear a canonical but expired raw binding before rebinding. It is not a live prior
            // target for CAS purposes and therefore is not deactivated here.
            if let Some(raw_previous) = raw_previous_contract_address.as_ref() {
                iroha_data_model::isi::contract_alias::SetContractAlias::clear(
                    raw_previous.clone(),
                )
                .execute(authority, state_transaction)?;
            }
            if let Some(previous) = current_previous_contract_address {
                scode::DeactivateContractInstance {
                    contract_address: previous,
                    reason: Some("atomic contract deployment rotation".to_owned()),
                }
                .execute(authority, state_transaction)?;
            }
            scode::ActivateContractInstance {
                contract_address: contract_address.clone(),
                code_hash,
            }
            .execute(authority, state_transaction)?;
            iroha_data_model::isi::contract_alias::SetContractAlias::bind(
                contract_address,
                contract_alias,
                lease_expiry_ms,
            )
            .execute(authority, state_transaction)?;

            let nonce_value = Json::new(next_nonce);
            state_transaction
                .world
                .account_mut(authority)
                .map_err(Error::from)?
                .insert(nonce_key.clone(), nonce_value.clone());
            state_transaction
                .world
                .emit_events(Some(AccountEvent::MetadataInserted(MetadataChanged {
                    target: authority.clone(),
                    key: nonce_key,
                    value: nonce_value,
                })));
            Ok(())
        }
    }

    impl Execute for scode::DeactivateContractInstance {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if crate::validation_fee::is_enacted_validation_fee_payout_contract(
                state_transaction,
                self.contract_address(),
            ) {
                return Err(invariant(
                    "an enacted validation-fee payout lifecycle pins this contract instance",
                ));
            }
            ensure_contract_binding_governance(
                authority,
                self.contract_address(),
                state_transaction,
            )?;
            let key = self.contract_address().clone();
            let Some(prev_hash) = state_transaction
                .world
                .contract_instances
                .remove(key.clone())
            else {
                return Err(invalid_parameter("contract instance is not active"));
            };
            crate::smartcontracts::code::set_pending_contract_lifecycle(
                state_transaction,
                &key,
                None,
            );
            let reason = self.reason().clone().and_then(|r| {
                let trimmed = r.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            });
            remove_contract_manifest_triggers(state_transaction, &prev_hash);
            state_transaction
                .world
                .emit_events(Some(SmartContractEvent::InstanceDeactivated(
                    ContractInstanceDeactivated {
                        contract_address: key,
                        previous_code_hash: prev_hash,
                        deactivated_by: authority.clone(),
                        reason,
                    },
                )));
            Ok(())
        }
    }

    const DEFAULT_MAX_CONTRACT_CODE_BYTES: u64 = 16 * 1024 * 1024;
    // Keep every accepted descriptor representable as a `Vec` length on supported
    // 32-bit and 64-bit peers before any host-width conversion occurs.
    const MAX_PORTABLE_CONTRACT_CODE_BYTES: u64 = 2_147_483_647;
    const MAX_PENDING_CONTRACT_CODE_UPLOADS_PER_AUTHORITY: usize = 4;

    fn contract_code_cap_bytes(state_transaction: &StateTransaction<'_, '_>) -> u64 {
        let Ok(name) = core::str::FromStr::from_str("max_contract_code_bytes") else {
            return DEFAULT_MAX_CONTRACT_CODE_BYTES;
        };
        let id = CustomParameterId(name);
        state_transaction
            .world
            .parameters
            .get()
            .custom()
            .get(&id)
            .and_then(|custom| custom.payload().try_into_any_norito::<u64>().ok())
            .unwrap_or(DEFAULT_MAX_CONTRACT_CODE_BYTES)
    }

    fn validate_pending_contract_uploads_against_cap(
        cap_bytes: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut totals = BTreeMap::<AccountId, u64>::new();
        for (key, descriptor) in state_transaction.world.contract_code_uploads.iter() {
            let total = totals.entry(key.authority.clone()).or_default();
            *total = total.checked_add(descriptor.total_size).ok_or_else(|| {
                invalid_parameter("pending contract upload declared-byte total overflow")
            })?;
            if *total > cap_bytes {
                return Err(invariant_boxed(
                    format!(
                        "max_contract_code_bytes {cap_bytes} is below pending declared bytes {} for authority {}",
                        *total, key.authority
                    )
                    .into(),
                ));
            }
        }
        Ok(())
    }

    fn validate_contract_upload_descriptor(
        total_size: u64,
        chunk_count: u32,
        cap_bytes: u64,
    ) -> Result<usize, Error> {
        if total_size == 0 {
            return Err(invalid_parameter(
                "contract upload total_size must be non-zero",
            ));
        }
        if total_size > MAX_PORTABLE_CONTRACT_CODE_BYTES {
            return Err(invariant_boxed(
                format!(
                    "contract upload total_size exceeds the portable consensus limit: {total_size} > {MAX_PORTABLE_CONTRACT_CODE_BYTES}"
                )
                .into(),
            ));
        }
        if total_size > cap_bytes {
            return Err(invariant_boxed(
                format!("code bytes exceed cap: {total_size} > {cap_bytes}").into(),
            ));
        }
        let chunk_bytes = u64::try_from(scode::SMART_CONTRACT_CODE_CHUNK_BYTES)
            .map_err(|_| invalid_parameter("contract chunk size exceeds u64 representation"))?;
        let expected_chunk_count = total_size
            .checked_sub(1)
            .and_then(|value| value.checked_div(chunk_bytes))
            .and_then(|value| value.checked_add(1))
            .ok_or_else(|| invalid_parameter("contract upload chunk count overflow"))?;
        let expected_chunk_count = u32::try_from(expected_chunk_count)
            .map_err(|_| invalid_parameter("contract upload requires more than u32::MAX chunks"))?;
        if chunk_count != expected_chunk_count {
            return Err(invalid_parameter(format!(
                "contract upload chunk_count mismatch: expected {expected_chunk_count}, got {chunk_count}"
            )));
        }
        usize::try_from(total_size).map_err(|_| {
            invalid_parameter(
                "contract upload total_size exceeds host pointer-width representation",
            )
        })
    }

    fn validate_contract_upload_chunk(
        total_size: u64,
        chunk_index: u32,
        chunk_count: u32,
        chunk: &[u8],
    ) -> Result<(), Error> {
        if chunk_index >= chunk_count {
            return Err(invalid_parameter(format!(
                "contract upload chunk_index {chunk_index} is outside chunk_count {chunk_count}"
            )));
        }
        let chunk_bytes = u64::try_from(scode::SMART_CONTRACT_CODE_CHUNK_BYTES)
            .map_err(|_| invalid_parameter("contract chunk size exceeds u64 representation"))?;
        let offset = u64::from(chunk_index)
            .checked_mul(chunk_bytes)
            .ok_or_else(|| invalid_parameter("contract chunk offset overflow"))?;
        let remaining = total_size
            .checked_sub(offset)
            .ok_or_else(|| invalid_parameter("contract chunk offset exceeds total_size"))?;
        let expected_len = remaining.min(chunk_bytes);
        let expected_len = usize::try_from(expected_len).map_err(|_| {
            invalid_parameter("contract chunk length exceeds host pointer-width representation")
        })?;
        if chunk.len() != expected_len {
            return Err(invalid_parameter(format!(
                "contract upload chunk {chunk_index} length mismatch: expected {expected_len}, got {}",
                chunk.len()
            )));
        }
        Ok(())
    }

    fn ensure_contract_upload_quota(
        authority: &AccountId,
        candidate: &SmartContractCodeUploadKey,
        candidate_descriptor: SmartContractCodeUploadDescriptor,
        cap_bytes: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut pending_count = 0usize;
        let mut declared_bytes = 0u64;
        let mut candidate_exists = false;
        for (key, descriptor) in state_transaction
            .world
            .contract_code_uploads
            .range(SmartContractCodeUploadKey::authority_range(authority))
        {
            pending_count = pending_count
                .checked_add(1)
                .ok_or_else(|| invalid_parameter("pending contract upload count overflow"))?;
            declared_bytes = declared_bytes
                .checked_add(descriptor.total_size)
                .ok_or_else(|| {
                    invalid_parameter("pending contract upload declared-byte total overflow")
                })?;
            candidate_exists |= key == candidate;
        }
        if !candidate_exists {
            pending_count = pending_count
                .checked_add(1)
                .ok_or_else(|| invalid_parameter("pending contract upload count overflow"))?;
            declared_bytes = declared_bytes
                .checked_add(candidate_descriptor.total_size)
                .ok_or_else(|| {
                    invalid_parameter("pending contract upload declared-byte total overflow")
                })?;
        }
        if pending_count > MAX_PENDING_CONTRACT_CODE_UPLOADS_PER_AUTHORITY {
            return Err(invariant_boxed(
                format!(
                    "at most {MAX_PENDING_CONTRACT_CODE_UPLOADS_PER_AUTHORITY} pending contract uploads are allowed per authority"
                )
                .into(),
            ));
        }
        if declared_bytes > cap_bytes {
            return Err(invariant_boxed(
                format!(
                    "pending contract upload declared bytes exceed authority cap: {declared_bytes} > {cap_bytes}"
                )
                .into(),
            ));
        }
        Ok(())
    }

    fn register_verified_contract_code_bytes(
        authority: &AccountId,
        code_hash: Hash,
        code: Vec<u8>,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let code_len = u64::try_from(code.len()).map_err(|_| {
            invalid_parameter("contract artifact length exceeds u64 representation")
        })?;
        if code_len > MAX_PORTABLE_CONTRACT_CODE_BYTES {
            return Err(invariant_boxed(
                format!(
                    "contract artifact exceeds the portable consensus limit: {code_len} > {MAX_PORTABLE_CONTRACT_CODE_BYTES}"
                )
                .into(),
            ));
        }
        let cap_bytes = contract_code_cap_bytes(state_transaction);
        if code_len > cap_bytes {
            return Err(invariant_boxed(
                format!("code bytes exceed cap: {code_len} > {cap_bytes}").into(),
            ));
        }
        let verified = ivm::verify_contract_artifact(&code)
            .map_err(|err| invalid_parameter(err.to_string()))?;
        crate::smartcontracts::ivm::validate_cycle_ceiling(
            &verified.metadata,
            state_transaction.pipeline.ivm_max_cycles_upper_bound,
        )
        .map_err(|error| invalid_parameter(error.to_string()))?;
        if verified.code_hash != code_hash {
            return Err(invariant(
                "code_hash does not match embedded contract artifact",
            ));
        }
        if let Some(existing) = state_transaction.world.contract_code.get(&code_hash) {
            if existing.as_slice() != code.as_slice() {
                return Err(invariant(
                    "different code bytes already stored for this code_hash",
                ));
            }
            return Ok(());
        }
        if state_transaction
            .world
            .contract_instances
            .iter()
            .any(|(_, existing_hash)| *existing_hash == code_hash)
        {
            return Err(invariant_boxed(
                "contract bytecode cannot be registered after an instance is bound; register and verify bytes first"
                    .into(),
            ));
        }
        state_transaction
            .world
            .contract_code
            .insert(code_hash, code);
        state_transaction
            .world
            .emit_events(Some(SmartContractEvent::CodeRegistered(
                ContractCodeRegistered {
                    code_hash,
                    registrar: authority.clone(),
                },
            )));
        Ok(())
    }

    impl Execute for scode::RegisterSmartContractBytes {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_lifecycle_authority(authority, state_transaction)?;
            register_verified_contract_code_bytes(
                authority,
                *self.code_hash(),
                self.code().clone(),
                state_transaction,
            )
        }
    }

    impl Execute for scode::UploadSmartContractCodeChunk {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_lifecycle_authority(authority, state_transaction)?;
            let cap_bytes = contract_code_cap_bytes(state_transaction);
            let total_size = *self.total_size();
            let chunk_count = *self.chunk_count();
            let chunk_index = *self.chunk_index();
            let chunk = self.chunk().clone();
            let total_size_usize =
                validate_contract_upload_descriptor(total_size, chunk_count, cap_bytes)?;
            validate_contract_upload_chunk(total_size, chunk_index, chunk_count, &chunk)?;

            let upload_key = SmartContractCodeUploadKey::new(authority.clone(), *self.code_hash());
            let descriptor = SmartContractCodeUploadDescriptor {
                total_size,
                chunk_count,
            };
            let descriptor_exists = match state_transaction
                .world
                .contract_code_uploads
                .get(&upload_key)
            {
                Some(existing) if *existing != descriptor => {
                    return Err(invariant(
                        "contract upload descriptor cannot change after staging begins",
                    ));
                }
                Some(_) => true,
                None => false,
            };
            let chunk_key = SmartContractCodeUploadChunkKey::new(upload_key.clone(), chunk_index);
            let chunk_exists = match state_transaction
                .world
                .contract_code_upload_chunks
                .get(&chunk_key)
            {
                Some(existing) if existing.as_slice() != chunk.as_slice() => {
                    return Err(invariant("conflicting duplicate contract upload chunk"));
                }
                Some(_) => true,
                None => false,
            };

            if let Some(existing) = state_transaction.world.contract_code.get(self.code_hash()) {
                if existing.len() != total_size_usize {
                    return Err(invariant(
                        "registered code length conflicts with upload descriptor",
                    ));
                }
                let offset = usize::try_from(chunk_index)
                    .ok()
                    .and_then(|index| index.checked_mul(scode::SMART_CONTRACT_CODE_CHUNK_BYTES))
                    .ok_or_else(|| invalid_parameter("contract chunk offset overflow"))?;
                let end = offset
                    .checked_add(chunk.len())
                    .ok_or_else(|| invalid_parameter("contract chunk end offset overflow"))?;
                if existing.get(offset..end) != Some(chunk.as_slice()) {
                    return Err(invariant(
                        "uploaded chunk conflicts with already registered code",
                    ));
                }
                if descriptor_exists && !chunk_exists {
                    state_transaction
                        .world
                        .contract_code_upload_chunks
                        .insert(chunk_key, chunk);
                }
                return Ok(());
            }

            ensure_contract_upload_quota(
                authority,
                &upload_key,
                descriptor,
                cap_bytes,
                state_transaction,
            )?;
            if chunk_exists {
                if !descriptor_exists {
                    state_transaction
                        .world
                        .contract_code_uploads
                        .insert(upload_key, descriptor);
                }
                return Ok(());
            }

            if !descriptor_exists {
                state_transaction
                    .world
                    .contract_code_uploads
                    .insert(upload_key, descriptor);
            }
            state_transaction
                .world
                .contract_code_upload_chunks
                .insert(chunk_key, chunk);
            Ok(())
        }
    }

    fn clear_contract_code_upload(
        upload_key: &SmartContractCodeUploadKey,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        state_transaction
            .world
            .contract_code_uploads
            .remove(upload_key.clone());
        let chunk_keys = state_transaction
            .world
            .contract_code_upload_chunks
            .range(SmartContractCodeUploadChunkKey::upload_range(upload_key))
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for chunk_key in chunk_keys {
            state_transaction
                .world
                .contract_code_upload_chunks
                .remove(chunk_key);
        }
    }

    impl Execute for scode::FinalizeSmartContractCodeUpload {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_lifecycle_authority(authority, state_transaction)?;
            let cap_bytes = contract_code_cap_bytes(state_transaction);
            let total_size = *self.total_size();
            let chunk_count = *self.chunk_count();
            let total_size_usize =
                validate_contract_upload_descriptor(total_size, chunk_count, cap_bytes)?;
            let upload_key = SmartContractCodeUploadKey::new(authority.clone(), *self.code_hash());
            let descriptor = SmartContractCodeUploadDescriptor {
                total_size,
                chunk_count,
            };

            let staged_descriptor = state_transaction
                .world
                .contract_code_uploads
                .get(&upload_key)
                .copied();
            if let Some(staged_descriptor) = staged_descriptor {
                if staged_descriptor != descriptor {
                    return Err(invariant_boxed(
                        "contract upload finalization descriptor does not match staged descriptor"
                            .into(),
                    ));
                }
            }
            if staged_descriptor.is_none() {
                if let Some(existing) = state_transaction
                    .world
                    .contract_code
                    .get(self.code_hash())
                    .cloned()
                {
                    if existing.len() != total_size_usize {
                        return Err(invariant(
                            "registered code length conflicts with finalization descriptor",
                        ));
                    }
                    register_verified_contract_code_bytes(
                        authority,
                        *self.code_hash(),
                        existing,
                        state_transaction,
                    )?;
                    return Ok(());
                }
                return Err(invalid_parameter(
                    "pending contract upload descriptor not found",
                ));
            }

            let mut code = Vec::new();
            code.try_reserve_exact(total_size_usize).map_err(|error| {
                invalid_parameter(format!(
                    "unable to reserve contract artifact buffer: {error}"
                ))
            })?;
            for chunk_index in 0..chunk_count {
                let chunk_key =
                    SmartContractCodeUploadChunkKey::new(upload_key.clone(), chunk_index);
                let chunk = state_transaction
                    .world
                    .contract_code_upload_chunks
                    .get(&chunk_key)
                    .ok_or_else(|| {
                        invalid_parameter(format!(
                            "contract upload is missing chunk {chunk_index} of {chunk_count}"
                        ))
                    })?;
                validate_contract_upload_chunk(total_size, chunk_index, chunk_count, chunk)?;
                code.extend_from_slice(chunk);
            }
            if code.len() != total_size_usize {
                return Err(invariant_boxed(
                    format!(
                        "reassembled contract size mismatch: expected {total_size_usize}, got {}",
                        code.len()
                    )
                    .into(),
                ));
            }

            register_verified_contract_code_bytes(
                authority,
                *self.code_hash(),
                code,
                state_transaction,
            )?;
            clear_contract_code_upload(&upload_key, state_transaction);
            Ok(())
        }
    }

    impl Execute for scode::CancelSmartContractCodeUpload {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let upload_key = SmartContractCodeUploadKey::new(authority.clone(), *self.code_hash());
            clear_contract_code_upload(&upload_key, state_transaction);
            Ok(())
        }
    }

    impl Execute for scode::RemoveSmartContractBytes {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_lifecycle_authority(authority, state_transaction)?;
            if state_transaction
                .world
                .contract_manifests
                .get(self.code_hash())
                .is_some()
            {
                return Err(invariant(
                    "contract manifest referencing code_hash still exists",
                ));
            }
            let code_in_use = state_transaction
                .world
                .contract_instances
                .iter()
                .any(|(_, hash)| hash == self.code_hash());
            if code_in_use {
                return Err(invariant(
                    "active contract instance references this code_hash",
                ));
            }
            let removed = state_transaction
                .world
                .contract_code
                .remove(*self.code_hash());
            if removed.is_none() {
                return Err(invalid_parameter("contract code for code_hash not found"));
            }
            let reason = self.reason().clone().and_then(|r| {
                let trimmed = r.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                }
            });
            state_transaction
                .world
                .emit_events(Some(SmartContractEvent::CodeRemoved(ContractCodeRemoved {
                    code_hash: *self.code_hash(),
                    removed_by: authority.clone(),
                    reason,
                })));
            Ok(())
        }
    }

    impl Execute for gov::FinalizeReferendum {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use iroha_data_model::events::data::governance as gev;

            let expected_referendum_id = hex::encode(self.proposal_id);
            if self.referendum_id != expected_referendum_id {
                return Err(invalid_parameter(
                    "referendum_id does not match proposal_id",
                ));
            }
            let proposal = state_transaction
                .world
                .governance_proposals
                .get(&self.proposal_id)
                .cloned()
                .ok_or_else(|| invariant("governance proposal not found"))?;
            if proposal.finalization_evidence.is_some() {
                close_referendum_if_open(state_transaction, &self.referendum_id);
                return Ok(());
            }
            if matches!(
                proposal.status,
                GovernanceProposalStatus::Rejected
                    | GovernanceProposalStatus::Enacted
                    | GovernanceProposalStatus::Superseded
            ) {
                close_referendum_if_open(state_transaction, &self.referendum_id);
                return Ok(());
            }

            let referendum = state_transaction
                .world
                .governance_referenda
                .get(&self.referendum_id)
                .copied()
                .ok_or_else(|| invariant("referendum not found for governance proposal"))?;
            if referendum.status == GovernanceReferendumStatus::Proposed {
                return Err(invariant(
                    "all required parliament bodies must approve before finalization",
                ));
            }
            let validation_fee_rules =
                validation_fee_plain_electorate_rules(&proposal.kind).cloned();
            let mut validation_fee_electorate_snapshot = None;
            if let Some(rules) = validation_fee_rules.as_ref() {
                if let Some(reason) = rules.invariant_error() {
                    return Err(invariant_boxed(
                        format!(
                            "validation-fee proposal retained invalid PLAIN electorate rules: {reason}"
                        )
                        .into(),
                    ));
                }
                if referendum.mode != GovernanceReferendumMode::Plain {
                    return Err(invariant(
                        "validation-fee governance supports plain referendum voting only",
                    ));
                }
                let snapshot = proposal.parliament_snapshot.as_ref().ok_or_else(|| {
                    invariant("validation-fee proposal is missing its parliament snapshot")
                })?;
                if compute_parliament_roster_root(&snapshot.bodies)? != snapshot.roster_root {
                    return Err(invariant(
                        "validation-fee parliament snapshot commitment mismatch",
                    ));
                }
                let approvals = state_transaction
                    .world
                    .governance_stage_approvals
                    .get(&self.referendum_id)
                    .cloned()
                    .unwrap_or_default();
                if !parliament_approval_gate_met(
                    &proposal.kind,
                    &approvals,
                    snapshot.selection_epoch,
                ) || required_parliament_bodies(&proposal.kind)
                    .iter()
                    .copied()
                    .any(|body| approvals.rejection_quorum_met(body, snapshot.selection_epoch))
                {
                    return Err(invariant_boxed(
                        "all seven parliament bodies must reach quorum before validation-fee finalization"
                            .into(),
                    ));
                }
                if approvals.approval_gate_height.is_none() {
                    return Err(invariant_boxed(
                        "validation-fee proposal has no retained Parliament approval gate height"
                            .into(),
                    ));
                }
                validation_fee_electorate_snapshot = Some(
                    retained_validation_fee_plain_electorate_snapshot(
                        self.proposal_id,
                        &proposal,
                        referendum,
                        &approvals,
                        rules,
                    )?
                    .clone(),
                );
            }

            let now_h = state_transaction._curr_block.height().get();
            if referendum.mode == GovernanceReferendumMode::Plain && now_h <= referendum.h_end {
                return Err(invariant_boxed(
                    "proposal-backed plain referendum cannot be finalized before its inclusive voting window ends"
                        .into(),
                ));
            }
            if validation_fee_rules.is_some()
                && now_h
                    != referendum
                        .h_end
                        .checked_add(1)
                        .ok_or_else(|| Error::from(MathError::Overflow))?
            {
                return Err(invariant_boxed(
                    "validation-fee PLAIN referendum must finalize exactly one block after its inclusive window"
                        .into(),
                ));
            }
            if referendum.mode == GovernanceReferendumMode::Zk
                && (now_h < referendum.h_start || now_h > referendum.h_end)
            {
                return Err(invariant(
                    "referendum finalization is outside the exact stored window",
                ));
            }
            let tally_height = match referendum.mode {
                GovernanceReferendumMode::Plain => referendum.h_end,
                GovernanceReferendumMode::Zk => now_h,
            };
            let mut approve: u128 = 0;
            let mut reject: u128 = 0;
            let mut abstain: u128 = 0;
            match referendum.mode {
                GovernanceReferendumMode::Plain => {
                    if let Some(locks) = state_transaction
                        .world
                        .governance_locks
                        .get(&self.referendum_id)
                    {
                        let (step, max_c) = validation_fee_rules.as_ref().map_or(
                            (
                                state_transaction.gov.conviction_step_blocks.max(1),
                                state_transaction.gov.max_conviction,
                            ),
                            |rules| (rules.conviction_step_blocks, rules.max_conviction),
                        );
                        for (owner, rec) in &locks.locks {
                            if validation_fee_rules.is_some()
                                && !validation_fee_electorate_snapshot
                                    .as_ref()
                                    .is_some_and(|snapshot| snapshot.contains(owner))
                            {
                                return Err(invariant_boxed(
                                    "validation-fee citizen lock owner is outside the frozen PLAIN electorate"
                                        .into(),
                                ));
                            }
                            if let Some(rules) = validation_fee_rules.as_ref()
                                && (&rec.owner != owner
                                    || rec.amount != rules.ballot_amount
                                    || !rec.slashed.is_zero()
                                    || rec.duration_blocks != rules.ballot_duration_blocks
                                    || rec.custody.as_ref()
                                        != Some(&validation_fee_lock_custody(rules))
                                    || rec.direction > 2)
                            {
                                return Err(invariant_boxed(
                                    "validation-fee citizen lock differs from retained PLAIN electorate rules"
                                        .into(),
                                ));
                            }
                            if rec.expiry_height < tally_height {
                                if validation_fee_rules.is_some() {
                                    return Err(
                                        invariant_boxed(
                                            "validation-fee citizen lock expires before the retained referendum end"
                                                .into(),
                                        ),
                                    );
                                }
                                continue;
                            }
                            let weight =
                                plain_ballot_weight(&rec.amount, rec.duration_blocks, step, max_c)?;
                            let tally = match rec.direction {
                                0 => &mut approve,
                                1 => &mut reject,
                                2 => &mut abstain,
                                _ => continue,
                            };
                            *tally = tally
                                .checked_add(weight)
                                .ok_or_else(|| Error::from(MathError::Overflow))?;
                        }
                    }
                }
                GovernanceReferendumMode::Zk => {
                    let election = state_transaction
                        .world
                        .elections
                        .get(&self.referendum_id)
                        .ok_or_else(|| invariant("ZK election not found for referendum"))?;
                    if !election.finalized {
                        return Err(invariant("election tally not finalized"));
                    }
                    if election.tally.len() < 2 {
                        return Err(invariant("election tally missing options"));
                    }
                    approve = u128::from(election.tally[0]);
                    reject = u128::from(election.tally[1]);
                    abstain = election.tally.get(2).copied().map_or(0, u128::from);
                }
            }

            let turnout = approve
                .checked_add(reject)
                .and_then(|value| value.checked_add(abstain))
                .ok_or_else(|| Error::from(MathError::Overflow))?;
            let (min_turnout, num, den) = validation_fee_rules.as_ref().map_or(
                (
                    state_transaction.gov.min_turnout,
                    state_transaction.gov.approval_threshold_q_num,
                    state_transaction.gov.approval_threshold_q_den.max(1),
                ),
                |rules| {
                    (
                        rules.min_turnout,
                        rules.approval_threshold_numerator,
                        rules.approval_threshold_denominator,
                    )
                },
            );
            let decision_approve = if turnout >= min_turnout {
                let lhs = approve
                    .checked_mul(u128::from(den))
                    .ok_or_else(|| Error::from(MathError::Overflow))?;
                let rhs = turnout
                    .checked_mul(u128::from(num))
                    .ok_or_else(|| Error::from(MathError::Overflow))?;
                lhs >= rhs
            } else {
                false
            };
            let evidence = GovernanceFinalizationEvidence {
                proposal_id: self.proposal_id,
                referendum_id: self.proposal_id,
                finalized_at_height: tally_height,
                mode: match referendum.mode {
                    GovernanceReferendumMode::Zk => gov::VotingMode::Zk,
                    GovernanceReferendumMode::Plain => gov::VotingMode::Plain,
                },
                approve,
                reject,
                abstain,
                min_turnout,
                approval_threshold_numerator: num,
                approval_threshold_denominator: den,
                approved: decision_approve,
            };
            if decision_approve {
                state_transaction
                    .world
                    .emit_events(Some(gev::GovernanceEvent::ProposalApproved(
                        gev::GovernanceProposalApproved {
                            id: self.proposal_id,
                        },
                    )));
                if let Some(rec) = state_transaction
                    .world
                    .governance_proposals
                    .get_mut(&self.proposal_id)
                {
                    rec.status = GovernanceProposalStatus::Approved;
                    rec.finalization_evidence = Some(evidence);
                }
            } else {
                state_transaction
                    .world
                    .emit_events(Some(gev::GovernanceEvent::ProposalRejected(
                        gev::GovernanceProposalRejected {
                            id: self.proposal_id,
                        },
                    )));
                if let Some(rec) = state_transaction
                    .world
                    .governance_proposals
                    .get_mut(&self.proposal_id)
                {
                    rec.status = GovernanceProposalStatus::Rejected;
                    rec.finalization_evidence = Some(evidence);
                }
            }
            close_referendum_if_open(state_transaction, &self.referendum_id);
            Ok(())
        }
    }

    impl Execute for gov::ApproveGovernanceProposal {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            record_parliament_stage_decision(
                self.body,
                self.proposal_id,
                gov::ParliamentDecision::Approve,
                authority,
                state_transaction,
            )
        }
    }

    impl Execute for gov::CastParliamentBallot {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            record_parliament_stage_decision(
                self.body,
                self.proposal_id,
                self.decision,
                authority,
                state_transaction,
            )
        }
    }

    struct ApprovalContext {
        proposal_id: [u8; 32],
        rid: String,
        referendum: GovernanceReferendumRecord,
        proposal_kind: ProposalKind,
        bodies: iroha_data_model::governance::types::ParliamentBodies,
        roster: iroha_data_model::governance::types::ParliamentRoster,
        epoch: u64,
        persist_epoch_bodies: bool,
        now_h: u64,
        quorum_bps: u16,
    }

    fn record_parliament_stage_decision(
        body: ParliamentBody,
        proposal_id: [u8; 32],
        decision: gov::ParliamentDecision,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let ctx = load_approval_context(body, proposal_id, state_transaction)?;
        ensure_parliament_member(authority, &ctx.roster)?;
        if ctx.persist_epoch_bodies {
            persist_parliament_bodies_if_missing(&ctx, state_transaction);
        }

        let Some(record) =
            record_parliament_decision(body, decision, authority, &ctx, state_transaction)
        else {
            return Ok(());
        };

        state_transaction
            .world
            .emit_events(Some(GovernanceEvent::ParliamentBallotRecorded(
                GovernanceParliamentBallotRecorded {
                    proposal_id,
                    epoch: ctx.epoch,
                    body,
                    decision,
                    approvals: record.approvals,
                    rejections: record.rejections,
                    abstentions: record.abstentions,
                    required: record.required,
                },
            )));
        if matches!(decision, gov::ParliamentDecision::Approve) {
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::ParliamentApprovalRecorded(
                    GovernanceParliamentApprovalRecorded {
                        proposal_id,
                        epoch: ctx.epoch,
                        body,
                        approvals: record.approvals,
                        required: record.required,
                    },
                )));
        }
        maybe_apply_parliament_decision(body, &ctx, &record.approvals_snapshot, state_transaction);
        Ok(())
    }

    fn load_approval_context(
        body: ParliamentBody,
        proposal_id: [u8; 32],
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<ApprovalContext, Error> {
        let proposal = state_transaction
            .world
            .governance_proposals
            .get(&proposal_id)
            .cloned()
            .ok_or_else(|| invariant("governance proposal not found"))?;
        if matches!(
            proposal.status,
            GovernanceProposalStatus::Approved
                | GovernanceProposalStatus::Rejected
                | GovernanceProposalStatus::Enacted
                | GovernanceProposalStatus::Superseded
        ) {
            return Err(invariant(
                "governance proposal is no longer open for parliament ballots",
            ));
        }
        let rid = hex::encode(proposal_id);
        let referendum = state_transaction
            .world
            .governance_referenda
            .get(&rid)
            .copied()
            .ok_or_else(|| invariant("referendum not found for governance proposal"))?;
        if referendum.status == GovernanceReferendumStatus::Closed {
            return Err(invariant("referendum already closed"));
        }
        if referendum.status != GovernanceReferendumStatus::Proposed {
            return Err(invariant("referendum already left parliament stage"));
        }
        let now_h = state_transaction._curr_block.height().get();
        if now_h > referendum.h_end {
            return Err(invariant(
                "referendum window elapsed for parliament ballots",
            ));
        }
        if !required_parliament_bodies(&proposal.kind).contains(&body) {
            return Err(invariant(
                "parliament body is not required for this proposal",
            ));
        }
        let (bodies, epoch, persist_epoch_bodies) =
            if resolve_governance_approval_mode(state_transaction)
                == GovernanceApprovalMode::ParliamentSortitionJit
            {
                if let Some(snapshot) = proposal.parliament_snapshot.as_ref() {
                    if snapshot.bodies.selection_epoch != snapshot.selection_epoch {
                        return Err(invariant("proposal parliament snapshot epoch mismatch"));
                    }
                    let roster_root = compute_parliament_roster_root(&snapshot.bodies)?;
                    if roster_root != snapshot.roster_root {
                        return Err(invariant(
                            "proposal parliament snapshot commitment mismatch",
                        ));
                    }
                    (snapshot.bodies.clone(), snapshot.selection_epoch, false)
                } else {
                    let term_blocks = state_transaction.gov.parliament_term_blocks.max(1);
                    let fallback_epoch = now_h.saturating_sub(1).saturating_div(term_blocks);
                    let council = state_transaction
                        .world
                        .council
                        .get(&fallback_epoch)
                        .cloned()
                        .ok_or_else(|| {
                            invariant_boxed(
                            "proposal parliament snapshot missing and council roster unavailable"
                                .into(),
                        )
                        })?;
                    let beacon = derive_epoch_parliament_beacon(fallback_epoch, state_transaction);
                    let bodies = state_transaction
                        .world
                        .parliament_bodies
                        .get(&fallback_epoch)
                        .cloned()
                        .unwrap_or_else(|| {
                            derive_parliament_bodies(
                                &state_transaction.gov,
                                &state_transaction.chain_id,
                                fallback_epoch,
                                &beacon,
                                &council,
                            )
                        });
                    (bodies, fallback_epoch, true)
                }
            } else {
                let term_blocks = state_transaction.gov.parliament_term_blocks.max(1);
                let epoch = now_h.saturating_sub(1).saturating_div(term_blocks);
                let council = state_transaction
                    .world
                    .council
                    .get(&epoch)
                    .cloned()
                    .ok_or_else(|| invariant("council roster missing for current epoch"))?;
                let beacon = derive_epoch_parliament_beacon(epoch, state_transaction);
                let bodies = state_transaction
                    .world
                    .parliament_bodies
                    .get(&epoch)
                    .cloned()
                    .unwrap_or_else(|| {
                        derive_parliament_bodies(
                            &state_transaction.gov,
                            &state_transaction.chain_id,
                            epoch,
                            &beacon,
                            &council,
                        )
                    });
                (bodies, epoch, true)
            };
        if bodies.selection_epoch != epoch {
            return Err(invariant("parliament roster epoch mismatch"));
        }
        let Some(roster) = bodies.rosters.get(&body).cloned() else {
            return Err(invariant("parliament roster missing for requested body"));
        };
        if roster.body != body {
            return Err(invariant("parliament roster body mismatch"));
        }
        if roster.epoch != epoch {
            return Err(invariant("parliament body roster epoch mismatch"));
        }
        if roster.members.is_empty() {
            return Err(invariant("parliament roster empty for requested body"));
        }

        Ok(ApprovalContext {
            proposal_id,
            rid,
            referendum,
            proposal_kind: proposal.kind,
            bodies,
            roster,
            epoch,
            persist_epoch_bodies,
            now_h,
            quorum_bps: state_transaction.gov.parliament_quorum_bps,
        })
    }

    fn ensure_parliament_member(
        authority: &AccountId,
        roster: &iroha_data_model::governance::types::ParliamentRoster,
    ) -> Result<(), Error> {
        let eligible = roster.members.iter().any(|member| member == authority);
        if eligible {
            Ok(())
        } else {
            Err(invariant(
                "only seated parliament members may vote for this body",
            ))
        }
    }

    fn persist_parliament_bodies_if_missing(
        ctx: &ApprovalContext,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        if state_transaction
            .world
            .parliament_bodies
            .get(&ctx.epoch)
            .is_none()
        {
            state_transaction
                .world
                .parliament_bodies
                .insert(ctx.epoch, ctx.bodies.clone());
        }
    }

    struct ParliamentDecisionRecord {
        approvals: u32,
        rejections: u32,
        abstentions: u32,
        required: u32,
        approvals_snapshot: GovernanceStageApprovals,
    }

    fn record_parliament_decision(
        body: ParliamentBody,
        decision: gov::ParliamentDecision,
        authority: &AccountId,
        ctx: &ApprovalContext,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Option<ParliamentDecisionRecord> {
        let committee_size = ctx.roster.members.len();
        let required = crate::state::council_quorum_threshold(committee_size, ctx.quorum_bps);
        let mut approvals = state_transaction
            .world
            .governance_stage_approvals
            .get(&ctx.rid)
            .cloned()
            .unwrap_or_default();
        let (inserted, approvals_count, rejections_count, abstentions_count, required) = {
            let stage_record = approvals.ensure_stage(body, ctx.epoch, required, ctx.quorum_bps);
            let inserted = stage_record.record_decision(authority.clone(), decision);
            let approvals_count = u32::try_from(stage_record.approvers.len()).unwrap_or(u32::MAX);
            let rejections_count = u32::try_from(stage_record.rejections.len()).unwrap_or(u32::MAX);
            let abstentions_count =
                u32::try_from(stage_record.abstentions.len()).unwrap_or(u32::MAX);
            let required = stage_record.required;
            (
                inserted,
                approvals_count,
                rejections_count,
                abstentions_count,
                required,
            )
        };
        if !inserted {
            return None;
        }
        if approvals.approval_gate_height.is_none()
            && parliament_approval_gate_met(&ctx.proposal_kind, &approvals, ctx.epoch)
        {
            approvals.approval_gate_height = Some(ctx.now_h);
        }
        let approvals_snapshot = approvals.clone();
        state_transaction
            .world
            .governance_stage_approvals
            .insert(ctx.rid.clone(), approvals_snapshot);
        Some(ParliamentDecisionRecord {
            approvals: approvals_count,
            rejections: rejections_count,
            abstentions: abstentions_count,
            required,
            approvals_snapshot: approvals,
        })
    }

    fn required_parliament_bodies(proposal_kind: &ProposalKind) -> &'static [ParliamentBody] {
        match proposal_kind {
            ProposalKind::DeployContract(_) => &[
                ParliamentBody::RulesCommittee,
                ParliamentBody::AgendaCouncil,
                ParliamentBody::InterestPanel,
                ParliamentBody::ReviewPanel,
                ParliamentBody::PolicyJury,
                ParliamentBody::OversightCommittee,
            ],
            ProposalKind::RuntimeUpgrade(_)
            | ProposalKind::SccpRouteGovernance(_)
            | ProposalKind::ValidationFeePolicy(_)
            | ProposalKind::ValidationFeePayoutLifecycle(_) => &[
                ParliamentBody::RulesCommittee,
                ParliamentBody::AgendaCouncil,
                ParliamentBody::InterestPanel,
                ParliamentBody::ReviewPanel,
                ParliamentBody::PolicyJury,
                ParliamentBody::OversightCommittee,
                ParliamentBody::FmaCommittee,
            ],
        }
    }

    fn parliament_approval_gate_met(
        proposal_kind: &ProposalKind,
        approvals: &GovernanceStageApprovals,
        epoch: u64,
    ) -> bool {
        required_parliament_bodies(proposal_kind)
            .iter()
            .copied()
            .all(|body| approvals.quorum_met(body, epoch))
    }

    fn reject_proposal_by_parliament(
        ctx: &ApprovalContext,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        if let Some(mut proposal) = state_transaction
            .world
            .governance_proposals
            .get(&ctx.proposal_id)
            .cloned()
        {
            if !matches!(
                proposal.status,
                GovernanceProposalStatus::Rejected
                    | GovernanceProposalStatus::Enacted
                    | GovernanceProposalStatus::Superseded
            ) {
                proposal.status = GovernanceProposalStatus::Rejected;
                state_transaction
                    .world
                    .governance_proposals
                    .insert(ctx.proposal_id, proposal);
                state_transaction
                    .world
                    .emit_events(Some(GovernanceEvent::ProposalRejected(
                        GovernanceProposalRejected {
                            id: ctx.proposal_id,
                        },
                    )));
            }
        }
        if let Some(mut rec) = state_transaction
            .world
            .governance_referenda
            .get(&ctx.rid)
            .copied()
        {
            if rec.status != GovernanceReferendumStatus::Closed {
                rec.status = GovernanceReferendumStatus::Closed;
                state_transaction
                    .world
                    .governance_referenda
                    .insert(ctx.rid.clone(), rec);
                state_transaction
                    .world
                    .emit_events(Some(GovernanceEvent::ReferendumClosed(
                        GovernanceReferendumClosed {
                            id: ctx.rid.clone(),
                            at_height: ctx.now_h,
                        },
                    )));
            }
        }
    }

    fn approve_proposal_by_parliament(
        ctx: &ApprovalContext,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        if ctx.referendum.status == GovernanceReferendumStatus::Proposed
            && ctx.now_h >= ctx.referendum.h_start
            && ctx.now_h <= ctx.referendum.h_end
        {
            let mut rec = ctx.referendum;
            rec.status = GovernanceReferendumStatus::Open;
            state_transaction
                .world
                .governance_referenda
                .insert(ctx.rid.clone(), rec);
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::ReferendumOpened(
                    GovernanceReferendumOpened {
                        id: ctx.rid.clone(),
                        h_start: rec.h_start,
                        h_end: rec.h_end,
                    },
                )));
        }
    }

    fn maybe_apply_parliament_decision(
        body: ParliamentBody,
        ctx: &ApprovalContext,
        approvals: &GovernanceStageApprovals,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        if approvals.rejection_quorum_met(body, ctx.epoch) {
            reject_proposal_by_parliament(ctx, state_transaction);
        } else if parliament_approval_gate_met(&ctx.proposal_kind, approvals, ctx.epoch) {
            approve_proposal_by_parliament(ctx, state_transaction);
        }
    }

    // Persist council membership for an epoch.
    impl Execute for gov::PersistCouncilForEpoch {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(&state_transaction.world, authority, "CanManageParliament")?;
            let required_bond =
                required_citizenship_bond_for_role(&state_transaction.gov, "council");
            let mut updated_citizens: BTreeMap<AccountId, CitizenshipRecord> = BTreeMap::new();
            let citizen_cfg = &state_transaction.gov.citizen_service;
            let current_height = state_transaction._curr_block.height().get();

            ensure_unique_council_roster(&self.members, &self.alternates)?;
            if !state_transaction.gov.citizenship_bond_amount.is_zero() {
                process_council_members(
                    &self.members,
                    self.epoch,
                    &required_bond,
                    citizen_cfg,
                    current_height,
                    &mut state_transaction.world,
                    &mut updated_citizens,
                )?;
                process_council_alternates(
                    &self.alternates,
                    self.epoch,
                    &required_bond,
                    current_height,
                    &mut state_transaction.world,
                    &mut updated_citizens,
                )?;
            }
            for (account, record) in updated_citizens {
                state_transaction.world.citizens.insert(account, record);
            }
            let candidate_count =
                u32::try_from(self.members.len().saturating_add(self.alternates.len()))
                    .unwrap_or(u32::MAX);
            // This instruction is the privileged manual-roster path. Derivation metadata is
            // ledger-owned so callers cannot assert that unverified cryptographic work occurred.
            let mut rec = crate::state::CouncilState {
                epoch: self.epoch,
                members: self.members.clone(),
                alternates: self.alternates.clone(),
                candidate_count,
                derived_by: iroha_data_model::isi::governance::CouncilDerivationKind::Manual,
            };
            if let Some(existing) = state_transaction.world.council.get(&self.epoch) {
                let same_members = existing.members == self.members;
                let same_alternates = existing.alternates == self.alternates;
                if same_members && same_alternates {
                    rec = existing.clone();
                    let already_recorded = state_transaction
                        .world
                        .parliament_bodies
                        .get(&self.epoch)
                        .is_some();
                    if already_recorded {
                        return Ok(());
                    }
                } else {
                    rec.epoch = existing.epoch; // ensure consistent
                }
            }
            state_transaction
                .world
                .council
                .insert(self.epoch, rec.clone());
            // Emit event for auditability
            let members_count = u32::try_from(self.members.len()).unwrap_or(u32::MAX);
            let alternates_count = u32::try_from(self.alternates.len()).unwrap_or(u32::MAX);
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::CouncilPersisted(
                    GovernanceCouncilPersisted {
                        epoch: self.epoch,
                        members_count,
                        alternates_count,
                        candidates_count: candidate_count,
                        derived_by:
                            iroha_data_model::isi::governance::CouncilDerivationKind::Manual,
                    },
                )));
            let beacon = derive_epoch_parliament_beacon(rec.epoch, state_transaction);
            let bodies = derive_parliament_bodies(
                &state_transaction.gov,
                &state_transaction.chain_id,
                rec.epoch,
                &beacon,
                &rec,
            );
            state_transaction
                .world
                .parliament_bodies
                .insert(rec.epoch, bodies.clone());
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::ParliamentSelected(
                    GovernanceParliamentSelected {
                        selection_epoch: rec.epoch,
                        bodies,
                    },
                )));
            Ok(())
        }
    }

    impl Execute for gov::RegisterCitizen {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.owner != *authority {
                return Err(invariant("owner must equal authority"));
            }
            if self.amount < state_transaction.gov.citizenship_bond_amount {
                return Err(invariant("citizenship bond below minimum"));
            }
            let existing = state_transaction.world.citizens.get(&self.owner).cloned();
            if let Some(ref rec) = existing {
                if self.amount < rec.amount {
                    return Err(invariant("citizenship bond cannot decrease"));
                }
            }
            let previous_amount = existing
                .as_ref()
                .map_or_else(Quantity::zero, |rec| rec.amount.clone());
            let delta = self
                .amount
                .try_sub(&previous_amount)
                .map_err(|_| Error::from(MathError::Overflow))?;
            if !delta.is_zero() {
                let (owner_asset_id, escrow_asset_id) =
                    citizenship_asset_ids(&state_transaction.gov, &self.owner);
                let spec = state_transaction.numeric_spec_for(owner_asset_id.definition())?;
                asset_isi::assert_numeric_spec_with(delta.as_numeric(), spec)?;
                state_transaction
                    .world
                    .withdraw_numeric_asset(&owner_asset_id, &delta)?;
                state_transaction
                    .world
                    .deposit_numeric_asset(&escrow_asset_id, &delta)?;
            }
            let record = if let Some(mut record) = existing {
                // A top-up (including a same-amount no-op) continues the
                // original citizenship interval and must not erase service,
                // cooldown, or discipline state.
                record.amount = self.amount.clone();
                record
            } else {
                CitizenshipRecord::new(
                    self.owner.clone(),
                    self.amount.clone(),
                    state_transaction._curr_block.height().get(),
                )
            };
            state_transaction
                .world
                .citizens
                .insert(self.owner.clone(), record.clone());
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::CitizenRegistered(
                    GovernanceCitizenRegistered {
                        owner: record.owner,
                        amount: record.amount.clone(),
                    },
                )));
            #[cfg(feature = "telemetry")]
            {
                let citizens_total = u64::try_from(state_transaction.world.citizens.iter().count())
                    .unwrap_or(u64::MAX);
                state_transaction
                    .telemetry
                    .record_citizens_total(citizens_total);
            }
            Ok(())
        }
    }

    impl Execute for gov::UnregisterCitizen {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.owner != *authority {
                return Err(invariant("owner must equal authority"));
            }
            let Some(record) = state_transaction.world.citizens.get(&self.owner).cloned() else {
                return Err(invariant("citizen not found"));
            };
            let (owner_asset_id, escrow_asset_id) =
                citizenship_asset_ids(&state_transaction.gov, &self.owner);
            let spec = state_transaction.numeric_spec_for(owner_asset_id.definition())?;
            asset_isi::assert_numeric_spec_with(record.amount.as_numeric(), spec)?;
            state_transaction
                .world
                .withdraw_numeric_asset(&escrow_asset_id, &record.amount)?;
            state_transaction
                .world
                .deposit_numeric_asset(&owner_asset_id, &record.amount)?;
            state_transaction.world.citizens.remove(self.owner.clone());
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::CitizenRevoked(
                    GovernanceCitizenRevoked {
                        owner: record.owner,
                        amount: record.amount,
                    },
                )));
            #[cfg(feature = "telemetry")]
            {
                let citizens_total = u64::try_from(state_transaction.world.citizens.iter().count())
                    .unwrap_or(u64::MAX);
                state_transaction
                    .telemetry
                    .record_citizens_total(citizens_total);
            }
            Ok(())
        }
    }

    impl Execute for gov::RecordCitizenServiceOutcome {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if self.role.trim().is_empty() {
                return Err(invalid_parameter("role must not be blank"));
            }
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanRecordCitizenService",
            )?;
            let Some(mut record) = state_transaction.world.citizens.get(&self.owner).cloned()
            else {
                return Err(invariant("citizen not found for service record"));
            };
            let required_bond =
                required_citizenship_bond_for_role(&state_transaction.gov, &self.role);
            if record.amount < required_bond {
                return Err(invariant("citizenship bond below role requirement"));
            }
            let citizen_cfg = state_transaction.gov.citizen_service.clone();
            let current_height = state_transaction._curr_block.height().get();
            reset_citizen_epoch(&mut record, self.epoch);
            let slashed = match self.event {
                gov::CitizenServiceEvent::Decline => {
                    let penalty = if record.declines_used >= citizen_cfg.free_declines_per_epoch {
                        slash_citizenship_bond(
                            &mut record,
                            citizen_cfg.decline_slash_bps,
                            state_transaction,
                        )?
                    } else {
                        Quantity::zero()
                    };
                    record.declines_used = record.declines_used.saturating_add(1);
                    let cooldown = current_height.saturating_add(citizen_cfg.seat_cooldown_blocks);
                    record.cooldown_until = record.cooldown_until.max(cooldown);
                    penalty
                }
                gov::CitizenServiceEvent::NoShow => {
                    record.no_show_strikes = record.no_show_strikes.saturating_add(1);
                    let cooldown = current_height.saturating_add(citizen_cfg.seat_cooldown_blocks);
                    record.cooldown_until = record.cooldown_until.max(cooldown);
                    slash_citizenship_bond(
                        &mut record,
                        citizen_cfg.no_show_slash_bps,
                        state_transaction,
                    )?
                }
                gov::CitizenServiceEvent::Misconduct => {
                    record.misconduct_strikes = record.misconduct_strikes.saturating_add(1);
                    let cooldown = current_height.saturating_add(citizen_cfg.seat_cooldown_blocks);
                    record.cooldown_until = record.cooldown_until.max(cooldown);
                    slash_citizenship_bond(
                        &mut record,
                        citizen_cfg.misconduct_slash_bps,
                        state_transaction,
                    )?
                }
            };
            state_transaction
                .world
                .citizens
                .insert(self.owner.clone(), record.clone());
            state_transaction
                .world
                .emit_events(Some(GovernanceEvent::CitizenServiceRecorded(
                    GovernanceCitizenServiceRecorded {
                        owner: self.owner.clone(),
                        epoch: self.epoch,
                        role: self.role.clone(),
                        event: self.event,
                        slashed: slashed.clone(),
                        cooldown_until: record.cooldown_until,
                    },
                )));
            #[cfg(feature = "telemetry")]
            state_transaction
                .telemetry
                .record_citizen_service_event(self.event, &slashed);
            Ok(())
        }
    }

    /// Convert a plain-governance bond to the fixed integer domain used by
    /// quadratic tallying.
    ///
    /// # Errors
    ///
    /// Rejects fractional quantities and values wider than the consensus
    /// tally's `u128` domain.
    pub(crate) fn quantity_to_voting_units(amount: &Quantity) -> Result<u128, Error> {
        if amount.scale() != 0 {
            return Err(invalid_parameter(
                "plain governance ballot amount must be an exact integer",
            ));
        }
        amount.as_numeric().try_mantissa_u128().ok_or_else(|| {
            invalid_parameter("plain governance ballot amount exceeds the quadratic tally domain")
                .into()
        })
    }

    /// Compute the exact quadratic-vote weight in the consensus tally domain.
    ///
    /// The conviction factor is evaluated in `u128` before it is capped so a
    /// `u64::MAX` duration cannot wrap at `1 + duration / step`.
    fn plain_ballot_weight(
        amount: &Quantity,
        duration_blocks: u64,
        conviction_step_blocks: u64,
        max_conviction: u64,
    ) -> Result<u128, Error> {
        let base = integer_sqrt_u128(quantity_to_voting_units(amount)?);
        let step = conviction_step_blocks.max(1);
        let factor = (u128::from(duration_blocks / step) + 1).min(u128::from(max_conviction));
        base.checked_mul(factor)
            .ok_or_else(|| Error::from(MathError::Overflow))
    }

    fn integer_sqrt_u128(n: u128) -> u128 {
        if n == 0 {
            return 0;
        }
        // Newton's method
        let mut x0 = n;
        let mut x1 = u128::midpoint(x0, n / x0);
        while x1 < x0 {
            x0 = x1;
            x1 = u128::midpoint(x0, n / x0);
        }
        x0
    }

    fn require_runtime_upgrade_permission(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_permission(
            &state_transaction.world,
            authority,
            "CanManageRuntimeUpgrades",
        )
    }

    fn load_authorized_runtime_upgrade(
        id: runtime_model::RuntimeUpgradeId,
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<runtime_model::RuntimeUpgradeRecord, Error> {
        require_runtime_upgrade_permission(authority, state_transaction)?;
        state_transaction
            .world
            .runtime_upgrades
            .get(&id)
            .cloned()
            .ok_or_else(|| missing_permission_error("RuntimeUpgradeNotFound", Json::from("id")))
    }

    fn decode_runtime_upgrade_manifest(
        bytes: &[u8],
    ) -> Result<(runtime_model::RuntimeUpgradeManifest, Vec<u8>), Error> {
        let manifest: runtime_model::RuntimeUpgradeManifest = norito::decode_canonical(bytes)
            .map_err(|e| {
                if matches!(&e, norito::Error::NonCanonicalEncoding) {
                    invariant("manifest bytes must use canonical Norito framing")
                } else {
                    invariant_boxed(format!("invalid manifest: {e}").into())
                }
            })?;
        // `decode_canonical` proves these exact admission bytes are the unique V1 frame.
        // Retain them directly so ambient encode flags cannot alter the upgrade identity.
        let canonical_bytes = bytes.to_vec();
        if manifest.end_height <= manifest.start_height {
            return Err(invariant(
                "invalid window: end_height must be > start_height",
            ));
        }
        Ok((manifest, canonical_bytes))
    }

    fn runtime_upgrade_provenance_error(
        reason: runtime_model::RuntimeUpgradeProvenanceError,
        _state_transaction: &StateTransaction<'_, '_>,
    ) -> Error {
        #[cfg(feature = "telemetry")]
        _state_transaction
            .telemetry
            .record_runtime_upgrade_provenance_rejection(reason);
        invalid_parameter(format!("runtime_upgrade_provenance:{}", reason.as_label()))
    }

    fn verify_signature_for_signer(
        signature: &Signature,
        signer: &PublicKey,
        payload: &[u8],
    ) -> Result<(), iroha_crypto::Error> {
        match signer.try_algorithm() {
            Ok(Algorithm::Ed25519) => {
                iroha_crypto::ed25519_parse_signature(signature.payload())?;
            }
            Ok(Algorithm::MlDsa) => {
                iroha_crypto::mldsa65_parse_signature(signature.payload())?;
            }
            _ => {}
        }
        signature.verify(signer, payload)
    }

    fn validate_runtime_upgrade_provenance(
        manifest: &runtime_model::RuntimeUpgradeManifest,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        use runtime_model::RuntimeUpgradeProvenanceError;

        let policy = &state_transaction.gov.runtime_upgrade_provenance;
        let has_provenance = !(manifest.sbom_digests.is_empty()
            && manifest.slsa_attestation.is_empty()
            && manifest.provenance.is_empty());
        if policy.mode.is_required() && !has_provenance {
            return Err(runtime_upgrade_provenance_error(
                RuntimeUpgradeProvenanceError::MissingProvenance,
                state_transaction,
            ));
        }
        if !has_provenance {
            return Ok(());
        }

        if policy.require_sbom && manifest.sbom_digests.is_empty() {
            return Err(runtime_upgrade_provenance_error(
                RuntimeUpgradeProvenanceError::MissingSbom,
                state_transaction,
            ));
        }
        for entry in &manifest.sbom_digests {
            if entry.algorithm.trim().is_empty() || entry.digest.is_empty() {
                return Err(runtime_upgrade_provenance_error(
                    RuntimeUpgradeProvenanceError::InvalidSbomDigest,
                    state_transaction,
                ));
            }
        }
        if policy.require_slsa && manifest.slsa_attestation.is_empty() {
            return Err(runtime_upgrade_provenance_error(
                RuntimeUpgradeProvenanceError::MissingSlsaAttestation,
                state_transaction,
            ));
        }

        if policy.signature_threshold > 0 && manifest.provenance.is_empty() {
            return Err(runtime_upgrade_provenance_error(
                RuntimeUpgradeProvenanceError::MissingSignatures,
                state_transaction,
            ));
        }
        if !manifest.provenance.is_empty() {
            let payload = manifest.signature_payload_bytes();
            let mut trusted_signers = BTreeSet::new();
            for provenance in &manifest.provenance {
                verify_signature_for_signer(&provenance.signature, &provenance.signer, &payload)
                    .map_err(|_| {
                        runtime_upgrade_provenance_error(
                            RuntimeUpgradeProvenanceError::InvalidSignature,
                            state_transaction,
                        )
                    })?;
                if !policy.trusted_signers.is_empty()
                    && !policy.trusted_signers.contains(&provenance.signer)
                {
                    return Err(runtime_upgrade_provenance_error(
                        RuntimeUpgradeProvenanceError::UntrustedSigner,
                        state_transaction,
                    ));
                }
                if policy.trusted_signers.contains(&provenance.signer) {
                    trusted_signers.insert(provenance.signer.clone());
                }
            }
            if policy.signature_threshold > 0 && trusted_signers.len() < policy.signature_threshold
            {
                return Err(runtime_upgrade_provenance_error(
                    RuntimeUpgradeProvenanceError::SignatureThresholdNotMet,
                    state_transaction,
                ));
            }
        }

        Ok(())
    }

    fn policy_for_abi_version(
        abi_version: u16,
    ) -> Result<(ivm::SyscallPolicy, u8), InstructionExecutionError> {
        if abi_version != 1 {
            return Err(invariant_boxed(
                format!("unsupported abi_version {abi_version}; expected 1").into(),
            ));
        }
        Ok((ivm::SyscallPolicy::AbiV1, 1))
    }

    fn allowed_syscalls_for_policy(policy: ivm::SyscallPolicy) -> BTreeSet<u32> {
        ivm::syscalls::syscalls_for_policy(policy)
            .iter()
            .copied()
            .collect()
    }

    fn allowed_pointer_types_for_policy(policy: ivm::SyscallPolicy) -> BTreeSet<ivm::PointerType> {
        ivm::pointer_abi::policy_pointer_types(policy)
            .iter()
            .copied()
            .collect()
    }

    fn latest_active_abi_version(state_transaction: &StateTransaction<'_, '_>) -> u16 {
        state_transaction
            .world
            .runtime_upgrades
            .iter()
            .filter_map(|(_, rec)| match rec.status {
                runtime_model::RuntimeUpgradeStatus::ActivatedAt(_) => {
                    Some(rec.manifest.abi_version)
                }
                _ => None,
            })
            .max()
            .unwrap_or(1)
    }

    fn validate_runtime_upgrade_surface(
        manifest: &runtime_model::RuntimeUpgradeManifest,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let (policy, _) = policy_for_abi_version(manifest.abi_version)?;
        let computed = ivm::syscalls::compute_abi_hash(policy);
        if manifest.abi_hash != computed {
            return Err(invariant_boxed(
                format!("abi_hash mismatch for abi_version {}", manifest.abi_version).into(),
            ));
        }

        let previous = latest_active_abi_version(state_transaction);
        let (prev_policy, _) = policy_for_abi_version(previous)?;
        let prev_syscalls = allowed_syscalls_for_policy(prev_policy);
        let new_syscalls = allowed_syscalls_for_policy(policy);
        if !new_syscalls.is_superset(&prev_syscalls) {
            return Err(invariant("syscall surface must be additive"));
        }
        let expected_syscall_delta: BTreeSet<u32> =
            new_syscalls.difference(&prev_syscalls).copied().collect();
        let manifest_syscalls: BTreeSet<u32> = manifest
            .added_syscalls
            .iter()
            .copied()
            .map(u32::from)
            .collect();
        if expected_syscall_delta != manifest_syscalls {
            return Err(invariant(
                "added_syscalls must list exactly the new syscall numbers",
            ));
        }

        let prev_ptrs = allowed_pointer_types_for_policy(prev_policy);
        let new_ptrs = allowed_pointer_types_for_policy(policy);
        if !new_ptrs.is_superset(&prev_ptrs) {
            return Err(invariant("pointer-type surface must be additive"));
        }
        let expected_ptr_delta: BTreeSet<u16> = new_ptrs
            .difference(&prev_ptrs)
            .map(|ty| *ty as u16)
            .collect();
        let manifest_ptrs: BTreeSet<u16> = manifest.added_pointer_types.iter().copied().collect();
        if expected_ptr_delta != manifest_ptrs {
            return Err(invariant(
                "added_pointer_types must list exactly the new pointer-type identifiers",
            ));
        }

        Ok(())
    }

    fn ensure_runtime_upgrade_abi_version(
        manifest: &runtime_model::RuntimeUpgradeManifest,
        _state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        // Runtime upgrades in the first release keep ABI v1 fixed; no version bumping is allowed.
        policy_for_abi_version(manifest.abi_version)?;
        Ok(())
    }

    fn ensure_runtime_upgrade_no_overlap(
        manifest: &runtime_model::RuntimeUpgradeManifest,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let new_start = manifest.start_height;
        let new_end = manifest.end_height;
        for (_id, rec) in state_transaction.world.runtime_upgrades.iter() {
            if matches!(
                rec.status,
                runtime_model::RuntimeUpgradeStatus::Proposed
                    | runtime_model::RuntimeUpgradeStatus::ActivatedAt(_)
            ) {
                let s = rec.manifest.start_height;
                let e = rec.manifest.end_height;
                if new_start < e && s < new_end {
                    return Err(invariant(
                        "runtime upgrade window overlaps existing proposal/activation",
                    ));
                }
            }
        }
        Ok(())
    }

    fn handle_existing_runtime_upgrade(
        id: runtime_model::RuntimeUpgradeId,
        manifest: &runtime_model::RuntimeUpgradeManifest,
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<bool, Error> {
        if let Some(existing) = state_transaction.world.runtime_upgrades.get(&id) {
            if existing.manifest == *manifest
                && matches!(
                    existing.status,
                    runtime_model::RuntimeUpgradeStatus::Proposed
                )
                && existing.proposer == *authority
            {
                return Ok(true);
            }
            return Err(invariant("runtime upgrade already proposed"));
        }
        Ok(false)
    }

    fn validate_verifying_key_update(
        id: &VerifyingKeyId,
        new: &VerifyingKeyRecord,
        old: &VerifyingKeyRecord,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if matches!(old.status, ConfidentialStatus::Withdrawn) {
            return Err(invariant("cannot update withdrawn verifying key"));
        }
        if new.version <= old.version {
            return Err(invariant("verifying key version must increase"));
        }
        if new.backend != old.backend {
            return Err(invariant("verifying key backend cannot change"));
        }
        if new.circuit_id != old.circuit_id {
            return Err(invariant_boxed(
                "verifying key circuit_id cannot change; register a distinct key id for a new circuit"
                    .into(),
            ));
        }
        let id_backend = id.backend.as_str();
        ensure_open_verify_circuit_id_is_admitted_v1(id_backend, &new.circuit_id)?;
        validate_verifying_key_material(id, new, false)?;
        let new_key = (new.circuit_id.clone(), new.version);
        if let Some(existing) = state_transaction
            .world
            .verifying_keys_by_circuit
            .get(&new_key)
        {
            if existing != id {
                return Err(invariant(
                    "verifying key circuit/version already registered",
                ));
            }
        }
        validate_required_verifying_key_fields(id, new)?;
        Ok(())
    }

    // Runtime Upgrade Governance — minimal implementation (see specs/runtime_upgrades.md)
    impl Execute for runtime_upgrade::ProposeRuntimeUpgrade {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            require_runtime_upgrade_permission(authority, state_transaction)?;
            let (manifest, canonical_bytes) =
                decode_runtime_upgrade_manifest(self.manifest_bytes())?;
            let id = runtime_model::RuntimeUpgradeId::from_manifest_bytes(&canonical_bytes);
            if handle_existing_runtime_upgrade(id, &manifest, authority, state_transaction)? {
                return Ok(());
            }
            validate_runtime_upgrade_provenance(&manifest, state_transaction)?;
            ensure_runtime_upgrade_abi_version(&manifest, state_transaction)?;
            validate_runtime_upgrade_surface(&manifest, state_transaction)?;
            ensure_runtime_upgrade_no_overlap(&manifest, state_transaction)?;
            let created_height = state_transaction._curr_block.height().get();
            let record = runtime_model::RuntimeUpgradeRecord {
                manifest: manifest.clone(),
                status: runtime_model::RuntimeUpgradeStatus::Proposed,
                proposer: authority.clone(),
                created_height,
            };
            state_transaction.world.runtime_upgrades.insert(id, record);
            // Emit Proposed event
            state_transaction
                .world
                .emit_events(Some(RuntimeUpgradeEvent::Proposed(
                    RuntimeUpgradeProposed {
                        id,
                        abi_version: manifest.abi_version,
                        start_height: manifest.start_height,
                        end_height: manifest.end_height,
                    },
                )));
            #[cfg(feature = "telemetry")]
            {
                state_transaction
                    .telemetry
                    .inc_runtime_upgrade_event("proposed");
            }
            Ok(())
        }
    }

    impl Execute for runtime_upgrade::ActivateRuntimeUpgrade {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let id = *self.id();
            let rec = load_authorized_runtime_upgrade(id, authority, state_transaction)?;
            validate_runtime_upgrade_provenance(&rec.manifest, state_transaction)?;
            validate_runtime_upgrade_surface(&rec.manifest, state_transaction)?;
            let h = state_transaction._curr_block.height().get();
            match rec.status {
                runtime_model::RuntimeUpgradeStatus::Proposed => {
                    if h != rec.manifest.start_height || h >= rec.manifest.end_height {
                        return Err(invariant(
                            "activation height is outside of the scheduled window",
                        ));
                    }
                    // Flip to ActivatedAt(h)
                    let mut new_rec = rec.clone();
                    new_rec.status = runtime_model::RuntimeUpgradeStatus::ActivatedAt(h);
                    state_transaction.world.runtime_upgrades.insert(id, new_rec);
                    // Emit Activated event
                    state_transaction
                        .world
                        .emit_events(Some(RuntimeUpgradeEvent::Activated(
                            RuntimeUpgradeActivated {
                                id,
                                abi_version: rec.manifest.abi_version,
                                at_height: h,
                            },
                        )));
                    #[cfg(feature = "telemetry")]
                    {
                        state_transaction
                            .telemetry
                            .inc_runtime_upgrade_event("activated");
                    }
                    Ok(())
                }
                runtime_model::RuntimeUpgradeStatus::ActivatedAt(prev) if prev == h => {
                    // Idempotent replay: already activated at this height.
                    Ok(())
                }
                runtime_model::RuntimeUpgradeStatus::ActivatedAt(prev) => Err(invariant_boxed(
                    format!(
                        "cannot activate: already activated at height {prev}, current block {h}"
                    )
                    .into(),
                )),
                _ => Err(invariant("cannot activate: status is not Proposed")),
            }
        }
    }

    impl Execute for runtime_upgrade::CancelRuntimeUpgrade {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let id = *self.id();
            let rec = load_authorized_runtime_upgrade(id, authority, state_transaction)?;
            if !matches!(rec.status, runtime_model::RuntimeUpgradeStatus::Proposed) {
                return Err(invariant("cannot cancel: status is not Proposed"));
            }
            let h = state_transaction._curr_block.height().get();
            if h >= rec.manifest.start_height {
                return Err(invariant("cannot cancel at/after start_height"));
            }
            // Flip to Canceled
            let mut new_rec = rec.clone();
            new_rec.status = runtime_model::RuntimeUpgradeStatus::Canceled;
            state_transaction.world.runtime_upgrades.insert(id, new_rec);
            // Emit Canceled event
            state_transaction
                .world
                .emit_events(Some(RuntimeUpgradeEvent::Canceled(
                    RuntimeUpgradeCanceled { id },
                )));
            #[cfg(feature = "telemetry")]
            {
                state_transaction
                    .telemetry
                    .inc_runtime_upgrade_event("canceled");
            }
            Ok(())
        }
    }

    impl Execute for verifying_keys::UpdateVerifyingKey {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if !can_manage_verifying_keys(&state_transaction.world, authority) {
                return Err(invariant("not permitted: CanManageVerifyingKeys"));
            }
            let id = self.id().clone();
            let new = self.record().clone();
            let Some(old) = state_transaction.world.verifying_keys.get(&id).cloned() else {
                return Err(missing_permission_error(
                    "VerifyingKeyMissing",
                    Json::from(format!("{}::{}", id.backend, id.name).as_str()),
                ));
            };
            validate_verifying_key_update(&id, &new, &old, state_transaction)?;
            let new_key = (new.circuit_id.clone(), new.version);
            let old_key = (old.circuit_id.clone(), old.version);
            state_transaction.world.verifying_keys.remove(id.clone());
            state_transaction
                .world
                .verifying_keys
                .insert(id.clone(), new.clone());
            state_transaction
                .world
                .verifying_keys_by_circuit
                .remove(old_key);
            state_transaction
                .world
                .verifying_keys_by_circuit
                .insert(new_key, id.clone());
            // Emit verifying key updated event
            state_transaction
                .world
                .emit_events(Some(VerifyingKeyEvent::Updated(VerifyingKeyUpdated {
                    id: id.clone(),
                    record: new.clone(),
                })));
            Ok(())
        }
    }

    impl Execute for consensus_keys::RegisterConsensusKey {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_consensus_keys(authority, state_transaction)?;

            let id = self.id().clone();
            let params = state_transaction.world.parameters.get();
            let block_height = state_transaction.block_height();
            let record = prepare_consensus_key_registration(
                &id,
                self.record().clone(),
                block_height,
                state_transaction,
            )?;
            validate_consensus_key_record(
                &record,
                &params.sumeragi,
                None,
                block_height,
                state_transaction._curr_block.is_genesis(),
            )?;
            commit_consensus_key_registration(state_transaction, &id, record);
            Ok(())
        }
    }

    fn ensure_can_manage_consensus_keys(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_permission(
            &state_transaction.world,
            authority,
            "CanManageConsensusKeys",
        )
    }

    fn prepare_consensus_key_registration(
        id: &ConsensusKeyId,
        mut record: ConsensusKeyRecord,
        block_height: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<ConsensusKeyRecord, Error> {
        if &record.id != id {
            return Err(invalid_parameter(
                "consensus key id mismatch between instruction and record",
            ));
        }
        if state_transaction.world.consensus_keys.get(id).is_some() {
            return Err(RepetitionError {
                instruction: InstructionType::Register,
                id: IdBox::Permission(Permission::new(
                    "ConsensusKey".into(),
                    iroha_primitives::json::Json::from(id.to_string().as_str()),
                )),
            }
            .into());
        }
        record.status = if record.activation_height > block_height {
            ConsensusKeyStatus::Pending
        } else {
            ConsensusKeyStatus::Active
        };
        Ok(record)
    }

    fn commit_consensus_key_registration(
        state_transaction: &mut StateTransaction<'_, '_>,
        id: &ConsensusKeyId,
        record: ConsensusKeyRecord,
    ) {
        let lifecycle_record = record.clone();
        let log_id = id.clone();
        let log_record = lifecycle_record.clone();
        upsert_consensus_key(&mut state_transaction.world, id, record);
        record_consensus_key(lifecycle_record);
        iroha_logger::info!(
            key = %log_id,
            activation = log_record.activation_height,
            expiry = ?log_record.expiry_height,
            "registered consensus key"
        );
    }

    fn load_prev_record_for_rotation(
        new_record: &ConsensusKeyRecord,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(ConsensusKeyId, ConsensusKeyRecord), Error> {
        let Some(prev_id) = new_record.replaces.clone() else {
            return Err(invalid_parameter(
                "rotation must reference the key being replaced",
            ));
        };
        let Some(prev_record) = state_transaction
            .world
            .consensus_keys
            .get(&prev_id)
            .cloned()
        else {
            return Err(invalid_parameter("referenced key not found for rotation"));
        };
        Ok((prev_id, prev_record))
    }

    fn validate_rotation_pair(
        new_record: &ConsensusKeyRecord,
        prev_record: &ConsensusKeyRecord,
    ) -> Result<(), Error> {
        if new_record.id.role != prev_record.id.role {
            return Err(invalid_parameter(
                "replacement consensus key must preserve the role",
            ));
        }
        if matches!(prev_record.status, ConsensusKeyStatus::Disabled) {
            return Err(invalid_parameter("cannot rotate from a disabled key"));
        }
        Ok(())
    }

    fn enforce_rotation_overlap(
        prev_record: &mut ConsensusKeyRecord,
        new_record: &ConsensusKeyRecord,
        overlap: u64,
    ) -> Result<(), Error> {
        if let Some(expiry) = prev_record.expiry_height {
            if new_record.activation_height > expiry.saturating_add(overlap) {
                return Err(invalid_parameter(
                    "replacement consensus key activation exceeds overlap window",
                ));
            }
        } else {
            let retire_at = new_record.activation_height.saturating_add(overlap);
            prev_record.expiry_height = Some(retire_at);
        }
        Ok(())
    }

    fn ensure_rotation_target_unique(
        state_transaction: &StateTransaction<'_, '_>,
        new_id: &ConsensusKeyId,
    ) -> Result<(), Error> {
        if state_transaction.world.consensus_keys.get(new_id).is_some() {
            return Err(RepetitionError {
                instruction: InstructionType::Register,
                id: IdBox::Permission(Permission::new(
                    "ConsensusKey".into(),
                    iroha_primitives::json::Json::from(new_id.to_string().as_str()),
                )),
            }
            .into());
        }
        Ok(())
    }

    fn apply_consensus_key_rotation(
        state_transaction: &mut StateTransaction<'_, '_>,
        new_id: &ConsensusKeyId,
        mut new_record: ConsensusKeyRecord,
        prev_id: ConsensusKeyId,
        mut prev_record: ConsensusKeyRecord,
        block_height: u64,
    ) {
        prev_record.status = ConsensusKeyStatus::Retiring;
        let log_prev = prev_id.clone();
        record_consensus_key(prev_record.clone());
        state_transaction
            .world
            .consensus_keys
            .insert(prev_id, prev_record);

        new_record.status = if new_record.activation_height > block_height {
            ConsensusKeyStatus::Pending
        } else {
            ConsensusKeyStatus::Active
        };
        let lifecycle_record = new_record.clone();
        let log_new = new_id.clone();
        let log_record = lifecycle_record.clone();
        upsert_consensus_key(&mut state_transaction.world, new_id, new_record);
        record_consensus_key(lifecycle_record);
        iroha_logger::info!(
            replaced = %log_prev,
            key = %log_new,
            activation = log_record.activation_height,
            expiry = ?log_record.expiry_height,
            "rotated consensus key"
        );
    }

    impl Execute for consensus_keys::RotateConsensusKey {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_consensus_keys(authority, state_transaction)?;
            let new_id = self.id().clone();
            let new_record = self.record().clone();
            let params = state_transaction.world.parameters.get();
            let block_height = state_transaction.block_height();
            if new_record.id != new_id {
                return Err(invalid_parameter(
                    "consensus key id mismatch between instruction and record",
                ));
            }
            let (prev_id, mut prev_record) =
                load_prev_record_for_rotation(&new_record, state_transaction)?;

            validate_consensus_key_record(
                &new_record,
                &params.sumeragi,
                Some(&prev_id),
                block_height,
                false,
            )?;
            validate_rotation_pair(&new_record, &prev_record)?;
            enforce_rotation_overlap(
                &mut prev_record,
                &new_record,
                params.sumeragi.key_overlap_grace_blocks,
            )?;
            ensure_rotation_target_unique(state_transaction, &new_id)?;
            apply_consensus_key_rotation(
                state_transaction,
                &new_id,
                new_record,
                prev_id,
                prev_record,
                block_height,
            );
            Ok(())
        }
    }

    impl Execute for consensus_keys::DisableConsensusKey {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_consensus_keys(authority, state_transaction)?;

            let id = self.id().clone();
            let Some(mut record) = state_transaction.world.consensus_keys.get(&id).cloned() else {
                return Err(invalid_parameter("consensus key not found"));
            };

            record.status = ConsensusKeyStatus::Disabled;
            record
                .expiry_height
                .get_or_insert_with(|| state_transaction.block_height());
            let pk = record.public_key.to_string();
            state_transaction
                .world
                .consensus_keys
                .insert(id.clone(), record);
            if let Some(updated) = state_transaction.world.consensus_keys.get(&id).cloned() {
                record_consensus_key(updated);
            }
            let mut by_pk = state_transaction
                .world
                .consensus_keys_by_pk
                .get(&pk)
                .cloned()
                .unwrap_or_default();
            if !by_pk.contains(&id) {
                by_pk.push(id.clone());
                state_transaction
                    .world
                    .consensus_keys_by_pk
                    .insert(pk, by_pk);
            }
            iroha_logger::info!(
                key = %id,
                expiry = ?state_transaction
                    .world
                    .consensus_keys
                    .get(&id)
                    .and_then(|rec| rec.expiry_height),
                "disabled consensus key"
            );
            Ok(())
        }
    }

    fn ensure_can_manage_confidential_params(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        ensure_permission(
            &state_transaction.world,
            authority,
            "CanManageConfidentialParams",
        )
    }

    impl Execute for confidential::PublishPedersenParams {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_confidential_params(authority, state_transaction)?;

            let params = self.params().clone();
            let id = params.params_id;
            if state_transaction.world.pedersen_params.get(&id).is_some() {
                return Err(invariant("pedersen parameter set already exists"));
            }
            if matches!(params.status, ConfidentialStatus::Withdrawn) {
                return Err(invalid_parameter(
                    "cannot publish pedersen params with Withdrawn status",
                ));
            }
            state_transaction.world.pedersen_params.insert(id, params);
            Ok(())
        }
    }

    impl Execute for confidential::SetPedersenParamsLifecycle {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_confidential_params(authority, state_transaction)?;

            let id = self.params_id();
            let Some(mut current) = state_transaction.world.pedersen_params.get(id).cloned() else {
                return Err(missing_permission_error(
                    "PedersenParamsMissing",
                    Json::from(format!("{id}").as_str()),
                ));
            };
            if matches!(current.status, ConfidentialStatus::Withdrawn) {
                return Err(invariant("cannot update withdrawn pedersen params"));
            }
            current.status = *self.status();
            current.activation_height = *self.activation_height();
            current.withdraw_height = *self.withdraw_height();

            state_transaction.world.pedersen_params.remove(*id);
            state_transaction.world.pedersen_params.insert(*id, current);
            Ok(())
        }
    }

    impl Execute for confidential::PublishPoseidonParams {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_confidential_params(authority, state_transaction)?;

            let params = self.params().clone();
            let id = params.params_id;
            if state_transaction.world.poseidon_params.get(&id).is_some() {
                return Err(invariant("poseidon parameter set already exists"));
            }
            if matches!(params.status, ConfidentialStatus::Withdrawn) {
                return Err(invalid_parameter(
                    "cannot publish poseidon params with Withdrawn status",
                ));
            }
            state_transaction.world.poseidon_params.insert(id, params);
            Ok(())
        }
    }

    impl Execute for confidential::SetPoseidonParamsLifecycle {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_confidential_params(authority, state_transaction)?;

            let id = self.params_id();
            let Some(mut current) = state_transaction.world.poseidon_params.get(id).cloned() else {
                return Err(missing_permission_error(
                    "PoseidonParamsMissing",
                    Json::from(format!("{id}").as_str()),
                ));
            };
            if matches!(current.status, ConfidentialStatus::Withdrawn) {
                return Err(invariant("cannot update withdrawn poseidon params"));
            }
            current.status = *self.status();
            current.activation_height = *self.activation_height();
            current.withdraw_height = *self.withdraw_height();

            state_transaction.world.poseidon_params.remove(*id);
            state_transaction.world.poseidon_params.insert(*id, current);
            Ok(())
        }
    }

    fn validate_proof_attachment<'a>(
        attachment: &'a proof_model::ProofAttachment,
        proof: &'a proof_model::ProofBox,
        expects_envelope: bool,
        envelope_meta: Option<&'a ZkOpenVerifyEnvelope>,
    ) -> Result<Option<&'a ZkOpenVerifyEnvelope>, Error> {
        if attachment.backend != proof.backend {
            return Err(invariant("proof backend mismatch"));
        }
        if attachment.vk_ref.backend != attachment.backend {
            return Err(invariant("verifying key backend mismatch"));
        }
        if core_zk::is_production_claim_backend_label(attachment.backend.as_str()) {
            return Err(production_claim_proof_backend_error());
        }
        if core_zk::is_trusted_setup_backend_label(attachment.backend.as_str()) {
            return Err(invalid_parameter(
                "trusted-setup proof backends are not supported",
            ));
        }
        if core_zk::is_developer_only_backend_label(attachment.backend.as_str()) {
            return Err(invalid_parameter(
                "developer-only proof backends are not supported",
            ));
        }
        if !core_zk::is_production_verify_backend_label(attachment.backend.as_str()) {
            return Err(unsupported_proof_backend_error());
        }
        if expects_envelope && envelope_meta.is_none() {
            return Err(invalid_parameter(
                "proofs for this backend must use OpenVerifyEnvelope payload",
            ));
        }
        if expects_envelope && let Some(envelope) = envelope_meta {
            ensure_open_verify_circuit_id_is_admitted_v1(
                attachment.backend.as_str(),
                &envelope.circuit_id,
            )?;
        }
        if expects_envelope
            && let Some(envelope) = envelope_meta
            && !open_verify_backend_tag_matches(attachment.backend.as_str(), envelope.backend)
        {
            return Err(invariant("OpenVerifyEnvelope backend tag mismatch"));
        }
        Ok(envelope_meta)
    }

    fn open_verify_backend_tag_matches(backend: &str, tag: BackendTag) -> bool {
        core_zk::production_verify_backend_tag(backend).is_some_and(|expected| expected == tag)
    }

    fn backend_requires_open_verify_envelope(backend: &str) -> bool {
        matches!(
            core_zk::production_verify_backend_tag(backend),
            Some(BackendTag::Halo2IpaPasta | BackendTag::Stark)
        )
    }

    struct ProofEventArgs<'a> {
        pid: &'a proof_model::ProofId,
        attachment: &'a proof_model::ProofAttachment,
        vk_commitment: Option<[u8; 32]>,
        call_hash: Option<[u8; 32]>,
        prune: ProofPruneEventArgs<'a>,
    }

    struct ProofPruneEventArgs<'a> {
        outcome: Option<ProofPruneOutcome>,
        cap: usize,
        grace_blocks: u64,
        prune_batch: usize,
        height: u64,
        authority: &'a AccountId,
        origin: ProofPruneOrigin,
    }

    fn proof_pruned_event(args: ProofPruneEventArgs<'_>) -> Option<ProofEvent> {
        args.outcome.map(|outcome| {
            ProofEvent::Pruned(ProofPruned {
                backend: outcome.backend,
                removed: outcome.removed,
                remaining: outcome.remaining,
                cap: args.cap as u64,
                grace_blocks: args.grace_blocks,
                prune_batch: args.prune_batch as u64,
                pruned_at_height: args.height,
                pruned_by: args.authority.clone(),
                origin: args.origin,
            })
        })
    }

    fn proof_events_for_result(ok: bool, args: ProofEventArgs<'_>) -> Vec<ProofEvent> {
        let mut events = Vec::new();
        if ok {
            events.push(ProofEvent::Verified(ProofVerified {
                id: args.pid.clone(),
                vk_ref: Some(args.attachment.vk_ref.clone()),
                vk_commitment: args.vk_commitment,
                call_hash: args.call_hash,
                envelope_hash: args.attachment.envelope_hash,
            }));
        } else {
            events.push(ProofEvent::Rejected(ProofRejected {
                id: args.pid.clone(),
                vk_ref: Some(args.attachment.vk_ref.clone()),
                vk_commitment: args.vk_commitment,
                call_hash: args.call_hash,
                envelope_hash: args.attachment.envelope_hash,
            }));
        }
        events.extend(proof_pruned_event(args.prune));
        events
    }

    fn invalid_bridge_proof(message: impl Into<String>) -> Error {
        invalid_parameter(message).into()
    }

    fn invalid_bridge_receipt(message: impl Into<String>) -> Error {
        invalid_parameter(message).into()
    }

    fn canonical_bridge_proof_size_bytes(proof_size: usize) -> Result<u32, Error> {
        u32::try_from(proof_size).map_err(|_| {
            invalid_bridge_proof(
                "bridge proof encoded length exceeds the canonical u32 storage domain",
            )
        })
    }

    fn validate_sccp_finality_against_state(
        context: &iroha_sccp::SccpVerifiedDestinationContextV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        crate::bridge::verify_sccp_destination_context_against_local_state(
            state_transaction,
            context,
        )
        .map(|_| ())
        .map_err(|err| {
            invalid_bridge_proof(format!(
                "SCCP finality proof is not locally anchored: {err}"
            ))
        })
    }

    fn sccp_local_sora_network_for_chain_id(
        chain_id: &iroha_data_model::ChainId,
    ) -> Option<bridge_model::SccpNetworkV1> {
        crate::state::sccp_local_sora_network_for_chain_id(chain_id)
    }

    fn validate_sccp_bridge_proof_range_matches_artifact(
        proof: &bridge_model::BridgeProof,
        artifact: &iroha_sccp::SccpVerifiedDestinationCallV1,
    ) -> Result<(), Error> {
        validate_sccp_bridge_proof_range(proof, artifact.public_inputs.finality_height)
    }

    fn validate_sccp_bridge_proof_range(
        proof: &bridge_model::BridgeProof,
        finality_height: u64,
    ) -> Result<(), Error> {
        if proof.range.start_height == finality_height && proof.range.end_height == finality_height
        {
            return Ok(());
        }

        Err(invalid_bridge_proof(format!(
            "SCCP message proof range must match finality height {finality_height}"
        )))
    }

    fn bridge_proof_uses_iroha_height_window(payload: &bridge_model::BridgeProofPayload) -> bool {
        matches!(
            payload,
            bridge_model::BridgeProofPayload::Ics(_)
                | bridge_model::BridgeProofPayload::TransparentZk(_)
        )
    }

    fn validate_bridge_proof_height_window(
        proof: &bridge_model::BridgeProof,
        current_height: u64,
        past_window: u64,
        future_window: u64,
    ) -> Result<(), Error> {
        if !bridge_proof_uses_iroha_height_window(&proof.payload) {
            return Ok(());
        }
        if past_window > 0 {
            let floor = current_height.saturating_sub(past_window);
            if proof.range.end_height < floor {
                return Err(invalid_parameter(format!(
                    "bridge proof range ends before the allowed past window (end_height={} < floor={floor})",
                    proof.range.end_height
                )));
            }
        }

        if future_window > 0 {
            let ceiling = current_height.saturating_add(future_window);
            if proof.range.end_height > ceiling {
                return Err(invalid_parameter(format!(
                    "bridge proof range ends after the allowed future window (end_height={} > ceiling={ceiling})",
                    proof.range.end_height
                )));
            }
        }
        Ok(())
    }

    #[derive(Clone, Copy, Debug)]
    struct ValidatedSccpOutboundProofV1 {
        key: bridge_model::SccpOutboundMessageKeyV1,
        payload_hash: [u8; 32],
        destination_binding_hash: [u8; 32],
        route_configuration_hash: [u8; 32],
        finality_height: u64,
        commitment_index: u32,
        finality_block_hash: [u8; 32],
    }

    #[derive(Clone, Debug)]
    struct PreparedSccpOutboundTerminalTransitionV1 {
        key: bridge_model::SccpOutboundMessageKeyV1,
        pending: bridge_model::SccpOutboundPendingMessageRecordV1,
        terminal: bridge_model::SccpOutboundProofRecordV1,
        next_usage: bridge_model::SccpOutboundPendingUsageV1,
    }

    fn validate_sccp_destination_bridge_proof(
        proof: &bridge_model::BridgeProof,
        destination_proof: &bridge_model::BridgeSccpDestinationProofV1,
        parsed: iroha_sccp::SccpParsedDestinationProofV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<ValidatedSccpOutboundProofV1, Error> {
        let bundle = parsed.bundle();
        if iroha_sccp::sccp_message_source_domain(&bundle.payload) != iroha_sccp::SCCP_DOMAIN_SORA {
            return Err(invalid_bridge_proof(
                "SCCP destination proof bundle is not a structurally valid SORA-origin message",
            ));
        }
        let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &bundle.payload;
        let context = bundle.commitment.context;
        let local_network = sccp_local_sora_network_for_chain_id(&state_transaction.chain_id)
            .ok_or_else(|| {
                invalid_bridge_proof(format!(
                    "SCCP local chain id `{}` is not a canonical public SORA chain id",
                    state_transaction.chain_id
                ))
            })?;
        if context.lane.source != local_network {
            return Err(invalid_bridge_proof(
                "SCCP destination proof context does not originate on this exact SORA profile",
            ));
        }
        let key = state_transaction
            .world
            .sccp_outbound_message_locator
            .get(&bundle.commitment.message_id)
            .copied()
            .ok_or_else(|| {
                invalid_bridge_proof(
                    "SCCP destination proof has no finalized global outbound message locator",
                )
            })?;
        if key.lane != context.lane {
            return Err(invalid_bridge_proof(
                "SCCP destination proof lane differs from its global outbound locator",
            ));
        }
        if state_transaction
            .world
            .sccp_outbound_proofs
            .get(&key)
            .is_some()
        {
            return Err(invalid_bridge_proof(
                "an SCCP destination proof for this exact outbound lane and message has already been accepted",
            ));
        }
        let record = state_transaction
            .world
            .sccp_outbound_pending_messages
            .get(&key)
            .cloned()
            .ok_or_else(|| {
                invalid_bridge_proof(
                    "SCCP destination proof locator names no pending authoritative payload record",
                )
            })?;
        let outbox_projection = crate::bridge::validate_sccp_outbound_message_record_v1(
            &key, &record,
        )
        .ok_or_else(|| {
            invalid_bridge_proof(
                "SCCP destination proof names malformed authoritative outbox payload evidence",
            )
        })?;
        if outbox_projection.commitment != bundle.commitment
            || outbox_projection.payload != bundle.payload
            || destination_proof.route_configuration_hash != record.route_configuration_hash
        {
            return Err(invalid_bridge_proof(
                "SCCP destination proof does not match its durable payload, destination binding, or exact route configuration",
            ));
        }
        if !destination_proof.is_well_formed_for(
            record.destination_binding_hash,
            parsed.artifact().result.result_hash,
        ) {
            return Err(invalid_bridge_proof(
                "SCCP destination proof aliases its binding, route configuration, or artifact commitments",
            ));
        }
        let route = state_transaction
            .sccp_registry
            .historical_route_by_destination_binding(record.destination_binding_hash)
            .ok_or_else(|| {
                invalid_bridge_proof(
                    "SCCP destination proof binding has no retained historical governed route",
                )
            })?;
        let configuration_route = state_transaction
            .sccp_registry
            .historical_route_by_configuration(record.route_configuration_hash)
            .ok_or_else(|| {
                invalid_bridge_proof(
                    "SCCP destination proof configuration has no retained historical governed route",
                )
            })?;
        let expected_outbound_lane = bridge_model::SccpLaneIdV1 {
            source: route.lane_id.target,
            target: route.lane_id.source,
        };
        if configuration_route.key() != route.key()
            || expected_outbound_lane != context.lane
            || route.route_id.as_bytes() != transfer.route_id
            || route.asset_key.as_bytes() != transfer.asset_id
            || route.revision != transfer.route_revision
        {
            return Err(invalid_bridge_proof(
                "SCCP destination proof payload or configuration selects another route revision",
            ));
        }
        let verified = iroha_sccp::verify_parsed_sccp_destination_proof_v1(parsed, route)
            .ok_or_else(|| {
            invalid_bridge_proof(
                "SCCP destination artifact failed exact governed request, key, pairing, or calldata verification",
            )
        })?;
        let artifact = verified.call();
        validate_sccp_bridge_proof_range_matches_artifact(proof, artifact)?;
        validate_sccp_finality_against_state(&verified, state_transaction)?;
        if record.recorded_at_height != artifact.public_inputs.finality_height {
            return Err(invalid_bridge_proof(
                "SCCP destination proof finality height differs from the authoritative outbound record height",
            ));
        }
        Ok(ValidatedSccpOutboundProofV1 {
            key,
            payload_hash: record.payload_hash,
            destination_binding_hash: record.destination_binding_hash,
            route_configuration_hash: record.route_configuration_hash,
            finality_height: artifact.public_inputs.finality_height,
            commitment_index: record.commitment_index,
            finality_block_hash: artifact.public_inputs.finality_block_hash,
        })
    }

    #[derive(Debug)]
    enum SccpInboundSettlementV1 {
        Transfer(asset_isi::PreparedSccpInboundNumericAssetRelease),
    }

    #[derive(Debug)]
    struct ValidatedSccpNativeBridgeMessageV1 {
        admission: iroha_sccp::ValidatedSccpNativeInboundMessageV1,
        route_configuration_hash: [u8; 32],
        settlement: SccpInboundSettlementV1,
    }

    fn parse_sccp_taira_recipient_v1(recipient_literal: &str) -> Result<AccountId, Error> {
        let recipient_address = iroha_data_model::account::AccountAddress::parse_encoded(
            recipient_literal,
            Some(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1),
        )
        .map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP inbound SORA recipient is not an exact Taira I105 address: {error}"
            ))
        })?;
        let canonical_recipient = recipient_address
            .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
            .map_err(|error| {
                invalid_bridge_proof(format!(
                    "SCCP inbound SORA recipient cannot be rendered canonically: {error}"
                ))
            })?;
        if canonical_recipient != recipient_literal {
            return Err(invalid_bridge_proof(
                "SCCP inbound SORA recipient must use its exact canonical Taira I105 spelling",
            ));
        }
        let recipient = recipient_address.to_account_id().map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP inbound SORA recipient controller is invalid: {error}"
            ))
        })?;
        let Some(recipient_key) = recipient.try_signatory() else {
            return Err(invalid_bridge_proof(
                "SCCP inbound SORA recipient must use a single-key Ed25519 controller",
            ));
        };
        if recipient_key.algorithm() != Algorithm::Ed25519 {
            return Err(invalid_bridge_proof(
                "SCCP inbound SORA recipient must use a single-key Ed25519 controller",
            ));
        }
        Ok(recipient)
    }

    fn validate_sccp_native_protocol_bridge_proof(
        proof: &bridge_model::BridgeProof,
        native: &bridge_model::BridgeNativeProtocolProofV1,
        decoded: iroha_sccp::SccpNativeInboundMessageProofV1,
        proof_size: usize,
        verifier_work: SccpVerifierWorkV1,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<ValidatedSccpNativeBridgeMessageV1, Error> {
        let decoded_backend = decoded.source.proof.backend();
        if native.backend != decoded_backend {
            return Err(invalid_bridge_proof(
                "SCCP native bridge container backend does not match its typed proof variant",
            ));
        }
        let local_network = sccp_local_sora_network_for_chain_id(&state_transaction.chain_id)
            .ok_or_else(|| {
                invalid_bridge_proof(format!(
                    "SCCP native settlement is unavailable on non-canonical chain id `{}`",
                    state_transaction.chain_id
                ))
            })?;
        if decoded.source.lane.target != local_network {
            return Err(invalid_bridge_proof(
                "SCCP native proof targets a different exact SORA profile",
            ));
        }
        let replay_key = bridge_model::SccpInboundMessageKeyV1::new(
            decoded.source.lane,
            decoded.source.message_id,
        )
        .ok_or_else(|| {
            invalid_bridge_proof("SCCP native message cannot form an exact durable lane replay key")
        })?;
        if state_transaction
            .world
            .sccp_inbound_messages
            .get(&replay_key)
            .is_some()
        {
            return Err(invalid_bridge_proof(
                "SCCP native message has already been admitted on this exact lane",
            ));
        }
        let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &decoded.payload;
        let governed_lane = state_transaction
            .sccp_registry
            .lane(decoded.source.lane)
            .ok_or_else(|| {
                invalid_bridge_proof(format!(
                    "SCCP native proof lane {} -> {} is not active in the on-chain registry",
                    decoded.source.lane.source.profile_key(),
                    decoded.source.lane.target.profile_key(),
                ))
            })?;
        let submitted_anchor = decoded.source.trust_anchor;
        let (governed_anchor, inclusive_successor_boundary) = state_transaction
            .sccp_registry
            .native_trust_anchor_interval(decoded.source.lane, submitted_anchor.anchor_hash)
            .ok_or_else(|| {
                invalid_bridge_proof(
                    "SCCP native proof names an unknown historical lane trust anchor",
                )
            })?;
        if *governed_anchor != submitted_anchor {
            return Err(invalid_bridge_proof(
                "SCCP native proof forges governed historical trust-anchor material",
            ));
        }
        if governed_anchor.backend != native.backend {
            return Err(invalid_bridge_proof(
                "SCCP native proof backend does not match its governed historical lane anchor",
            ));
        }
        let route = resolve_sccp_settlement_route(
            state_transaction.sccp_registry.as_ref(),
            governed_lane.lane_id,
            &transfer.route_id,
            &transfer.asset_id,
            transfer.route_revision,
            true,
            Some(decoded.source.source_identity_hash),
            local_network,
        )?;
        if native.route_configuration_hash == decoded.source.source_identity_hash
            || native.route_configuration_hash == governed_anchor.anchor_hash
            || native.route_configuration_hash == decoded.source.message_id
            || native.route_configuration_hash == decoded.source.payload_hash
            || native.route_configuration_hash == decoded.source.source_event_digest
            || native.route_configuration_hash == decoded.source.source_finality.block_hash
        {
            return Err(invalid_bridge_proof(
                "SCCP native route configuration aliases another authenticated hash role",
            ));
        }
        if native.route_configuration_hash != route.route_configuration_hash {
            return Err(invalid_bridge_proof(
                "SCCP native bridge proof binding does not equal the exact historical route configuration",
            ));
        }
        let governed_route = (*state_transaction
            .sccp_registry
            .route(&route.route_key)
            .expect("resolved historical route exists in the validated registry"))
        .clone();
        let governed_anchor = *governed_anchor;
        let settlement = {
            validate_sccp_route_fields_match_manifest(
                transfer.route_id_codec,
                &transfer.route_id,
                transfer.asset_id_codec,
                &transfer.asset_id,
                transfer.route_revision,
                &route,
            )?;
            if transfer.source_domain != decoded.source.lane.source.domain_id()
                || transfer.dest_domain != iroha_sccp::SCCP_DOMAIN_SORA
                || transfer.asset_home_domain != iroha_sccp::SCCP_DOMAIN_SORA
            {
                return Err(invalid_bridge_proof(
                    "first-release SCCP inbound transfer must move a SORA-home asset from the exact external lane to SORA",
                ));
            }
            let local_account_codec =
                iroha_sccp::sccp_counterparty_account_codec(iroha_sccp::SCCP_DOMAIN_SORA)
                    .expect("SORA account codec is defined by the SCCP profile");
            if transfer.sender_codec != route.counterparty_account_codec
                || transfer.recipient_codec != local_account_codec
            {
                return Err(invalid_bridge_proof(
                    "SCCP inbound sender/recipient codecs do not match the exact external and SORA profiles",
                ));
            }
            let recipient_literal = core::str::from_utf8(&transfer.recipient).map_err(|_| {
                invalid_bridge_proof("SCCP inbound SORA recipient is not valid UTF-8")
            })?;
            let recipient = parse_sccp_taira_recipient_v1(recipient_literal)?;
            if recipient == route.custody_account_id {
                return Err(invalid_bridge_proof(
                    "SCCP inbound recipient must differ from the custody account",
                ));
            }
            state_transaction
                .world
                .asset_definition(&route.settlement_asset_definition_id)?;
            state_transaction.world.account(&route.custody_account_id)?;
            let amount = sccp_payload_amount(transfer.amount, &route)?;
            let source = AssetId::new(
                route.settlement_asset_definition_id.clone(),
                route.custody_account_id.clone(),
            );
            let prepared = asset_isi::prepare_sccp_inbound_numeric_asset_release(
                state_transaction,
                source,
                recipient,
                amount,
            )?;
            SccpInboundSettlementV1::Transfer(prepared)
        };

        // Ledger-domain failures are completely determined before this reservation. From this
        // point onward, rejected source proofs intentionally consume their deterministic work
        // allowance so repeated invalid cryptography cannot bypass transaction quotas.
        state_transaction.register_sccp_proof(proof_size, verifier_work)?;
        let validated = iroha_sccp::verify_sccp_native_inbound_message_proof_v1(
            &decoded,
            &governed_route.source_identity,
            governed_anchor,
        )
        .map_err(|error| {
            invalid_bridge_proof(format!("SCCP native source verification failed: {error}"))
        })?;
        if !governed_anchor.admits_anchor_interval_height(
            validated.anchor_interval_height,
            inclusive_successor_boundary,
        ) {
            return Err(invalid_bridge_proof(format!(
                "SCCP native proof consensus progress {} is outside the governed trust-anchor interval",
                validated.anchor_interval_height
            )));
        }
        if !governed_route.allows_inbound_at(validated.anchor_interval_height) {
            return Err(invalid_bridge_proof(
                "SCCP native proof is above the retired route's authenticated anchor-interval cutoff",
            ));
        }
        if proof.range.start_height != validated.source_finality.height
            || proof.range.end_height != validated.source_finality.height
        {
            return Err(invalid_bridge_proof(format!(
                "SCCP native proof range must equal authenticated event/source finality height {}",
                validated.source_finality.height
            )));
        }
        Ok(ValidatedSccpNativeBridgeMessageV1 {
            admission: validated,
            route_configuration_hash: route.route_configuration_hash,
            settlement,
        })
    }

    fn sccp_solana_native_verifier_work(
        encoded_envelope_len: usize,
    ) -> Result<SccpVerifierWorkV1, Error> {
        let native_header_bytes = u64::try_from(encoded_envelope_len).map_err(|_| {
            invalid_bridge_proof("SCCP Solana native proof byte count overflows u64")
        })?;
        Ok(SccpVerifierWorkV1 {
            native_header_bytes,
            bn254_pairing_checks: 1,
            ..SccpVerifierWorkV1::default()
        })
    }

    fn sccp_native_verifier_work(
        decoded: &iroha_sccp::SccpNativeInboundMessageProofV1,
        encoded_envelope_len: usize,
    ) -> Result<SccpVerifierWorkV1, Error> {
        use iroha_sccp::SccpNativeSourceProofV1;

        match &decoded.source.proof {
            SccpNativeSourceProofV1::EthereumBeacon(proof) => {
                let updates = u64::try_from(proof.updates.len()).map_err(|_| {
                    invalid_bridge_proof("SCCP Ethereum light-client update count overflows u64")
                })?;
                if proof.updates.len() > iroha_sccp::ETHEREUM_NATIVE_MAX_LIGHT_CLIENT_UPDATES {
                    return Err(invalid_bridge_proof(format!(
                        "SCCP Ethereum native proof has too many light-client updates ({} > {})",
                        proof.updates.len(),
                        iroha_sccp::ETHEREUM_NATIVE_MAX_LIGHT_CLIENT_UPDATES,
                    )));
                }
                // A trusted anchor validates 512 committee keys plus its aggregate key. Every
                // update validates another complete next committee and may aggregate all 512
                // current-committee participants. Reserve the upper bound before entering the
                // light-client verifier; malformed short committees cannot increase this cost.
                let bls_signer_contributions = updates
                    .checked_mul(1_025)
                    .and_then(|value| value.checked_add(513))
                    .ok_or_else(|| {
                        invalid_bridge_proof("SCCP Ethereum BLS work estimate overflow")
                    })?;
                let native_header_bytes = u64::try_from(encoded_envelope_len).map_err(|_| {
                    invalid_bridge_proof("SCCP Ethereum native proof byte count overflows u64")
                })?;
                Ok(SccpVerifierWorkV1 {
                    ethereum_light_client_updates: updates,
                    native_header_bytes,
                    bls_aggregate_checks: updates,
                    bls_signer_contributions,
                    ..SccpVerifierWorkV1::default()
                })
            }
            SccpNativeSourceProofV1::BscParlia(proof) => {
                let estimate = iroha_sccp::bsc_native_finality_work_estimate(&proof.finality)
                    .map_err(|error| {
                        invalid_bridge_proof(format!(
                            "SCCP BSC native proof exceeds verifier work bounds: {error:?}"
                        ))
                    })?;
                // The governed anchor can validate active, pending, and header-embedded
                // 64-validator rosters. Across the admitted 1,004-header interval at most two
                // continuation epoch rosters can also be decoded. Attestation contributions are
                // already covered by the estimator's 64-per-header term, so five extra rosters
                // conservatively cover all independent public-key validation passes.
                let bls_signer_contributions =
                    u64::from(estimate.bls_signer_contributions_upper_bound)
                        .checked_add(5 * 64)
                        .ok_or_else(|| {
                            invalid_bridge_proof("SCCP BSC BLS work estimate overflow")
                        })?;
                Ok(SccpVerifierWorkV1 {
                    native_headers: u64::from(estimate.continuation_headers),
                    native_header_bytes: u64::from(estimate.framed_header_bytes),
                    secp256k1_recoveries: u64::from(estimate.secp256k1_recoveries),
                    bls_aggregate_checks: u64::from(estimate.bls_aggregate_checks_upper_bound),
                    bls_signer_contributions,
                    ..SccpVerifierWorkV1::default()
                })
            }
            SccpNativeSourceProofV1::SolanaAgave(_) => {
                sccp_solana_native_verifier_work(encoded_envelope_len)
            }
            SccpNativeSourceProofV1::TronDpos(proof) => {
                let estimate = iroha_sccp::tron_native_finality_work_estimate(&proof.finality)
                    .map_err(|error| {
                        invalid_bridge_proof(format!(
                            "SCCP TRON native proof exceeds verifier work bounds: {error:?}"
                        ))
                    })?;
                Ok(SccpVerifierWorkV1 {
                    native_headers: u64::from(estimate.continuation_headers),
                    native_header_bytes: u64::from(estimate.framed_header_bytes),
                    secp256k1_recoveries: u64::from(estimate.secp256k1_recoveries),
                    ..SccpVerifierWorkV1::default()
                })
            }
        }
    }

    struct ValidatedBridgeProof {
        encoded: Vec<u8>,
        size_bytes: u32,
        outbound_proof: Option<ValidatedSccpOutboundProofV1>,
        native_message: Option<ValidatedSccpNativeBridgeMessageV1>,
    }

    fn find_bridge_range_overlap_conflict(
        state_transaction: &StateTransaction<'_, '_>,
        backend: &str,
        new_range: &bridge_model::BridgeProofRange,
        is_closed_sccp: bool,
    ) -> Option<proof_model::ProofId> {
        if is_closed_sccp {
            return None;
        }
        find_overlapping_bridge_range(state_transaction, backend, new_range)
    }

    fn encode_bridge_proof_identity(proof: &bridge_model::BridgeProof) -> Result<Vec<u8>, Error> {
        norito::encode_canonical(proof).map_err(|err| {
            invalid_parameter(format!("failed to encode bridge proof: {err}")).into()
        })
    }

    fn encode_and_validate_bridge_proof(
        proof: &bridge_model::BridgeProof,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<ValidatedBridgeProof, Error> {
        let zk_cfg = &state_transaction.zk;
        let current_height = state_transaction._curr_block.height.get();
        if !proof.range.is_valid() {
            return Err(invalid_parameter(
                "bridge proof range must satisfy start_height <= end_height",
            ));
        }
        if !proof.binding().is_well_formed() {
            return Err(invalid_parameter(
                "bridge proof payload binding must not be all zeros",
            ));
        }

        let range_len = proof.range.len();
        let max_range = zk_cfg.bridge_proof_max_range_len;
        if max_range > 0 && range_len > max_range {
            return Err(invalid_parameter(format!(
                "bridge proof range too large ({range_len} > {max_range})"
            )));
        }

        // Closed SCCP proofs carry heights whose validity is established by their own exact
        // finality anchors. Native heights live in an external chain's namespace; destination
        // proofs may legitimately settle an old, finalized SORA outbox record long after the
        // generic proof window. Comparing either with the current admission height would reject
        // valid proofs as the ledgers advance independently. Their variant-specific validation
        // below binds the range to authenticated finality and durable local records. Only generic
        // ICS/ZK proofs retain the Iroha-relative age policy.
        validate_bridge_proof_height_window(
            proof,
            current_height,
            zk_cfg.bridge_proof_max_past_age_blocks,
            zk_cfg.bridge_proof_max_future_drift_blocks,
        )?;

        let encoded = encode_bridge_proof_identity(proof)?;
        let proof_size = encoded.len();
        let size_bytes = canonical_bridge_proof_size_bytes(proof_size)?;
        let is_closed_sccp = matches!(
            &proof.payload,
            bridge_model::BridgeProofPayload::SccpDestination(_)
                | bridge_model::BridgeProofPayload::NativeProtocol(_)
        );
        let max_bytes = if is_closed_sccp {
            usize::try_from(zk_cfg.sccp.max_proof_bytes_per_proof.get()).unwrap_or(usize::MAX)
        } else {
            zk_cfg.max_proof_size_bytes as usize
        };
        if max_bytes > 0 && proof_size > max_bytes {
            return Err(invalid_parameter(format!(
                "bridge proof exceeds its configured per-proof byte cap ({proof_size} > {max_bytes})"
            )));
        }
        let backend_label = proof.backend_label();
        let proof_id = proof_model::ProofId {
            backend: backend_label.clone(),
            proof_hash: hash_bridge_proof(&backend_label, &encoded),
        };
        if state_transaction.world.proofs.get(&proof_id).is_some() {
            let message = match &proof.payload {
                bridge_model::BridgeProofPayload::SccpDestination(_) => {
                    "an SCCP destination proof for this exact outbound lane and message has already been accepted"
                }
                bridge_model::BridgeProofPayload::NativeProtocol(_) => {
                    "SCCP native message has already been admitted on this exact lane"
                }
                bridge_model::BridgeProofPayload::Ics(_)
                | bridge_model::BridgeProofPayload::TransparentZk(_) => {
                    "bridge proof has already been recorded"
                }
            };
            return Err(invalid_bridge_proof(message));
        }
        if is_closed_sccp {
            // Reject exhausted count/byte quotas before any proof-controlled canonical decode.
            // Full registration repeats this check atomically with the derived crypto work.
            state_transaction.preflight_sccp_proof(proof_size)?;
        }

        let (outbound_proof, native_message) = match &proof.payload {
            bridge_model::BridgeProofPayload::Ics(_) => {
                return Err(invalid_bridge_proof(
                    "generic ICS bridge proof submission is unavailable until an authoritative on-chain verifier is implemented",
                ));
            }
            bridge_model::BridgeProofPayload::TransparentZk(_) => {
                return Err(invalid_bridge_proof(
                    "generic transparent bridge proof submission is unavailable until an authoritative on-chain verifier is implemented",
                ));
            }
            bridge_model::BridgeProofPayload::SccpDestination(destination) => {
                let parsed = iroha_sccp::parse_sccp_destination_proof_v1(destination)
                    .ok_or_else(|| {
                        invalid_bridge_proof(
                            "SCCP destination proof or its embedded message/finality bundle is non-canonical or internally inconsistent",
                        )
                    })?;
                let parsed_bundle = parsed.bundle();
                if let Some(key) = state_transaction
                    .world
                    .sccp_outbound_message_locator
                    .get(&parsed_bundle.commitment.message_id)
                    .copied()
                    && key.lane == parsed_bundle.commitment.context.lane
                    && state_transaction
                        .world
                        .sccp_outbound_proofs
                        .get(&key)
                        .is_some()
                {
                    return Err(invalid_bridge_proof(
                        "an SCCP destination proof for this exact outbound lane and message has already been accepted",
                    ));
                }
                // Reserve two passes over the full admitted Taira roster before cryptographically
                // validating any proof-controlled public keys: one for key validation/hash reconstruction and
                // one for the worst-case all-signer PoP/aggregate contribution. Canonical parsing
                // above is bounded by the byte preflight and exposes the durable replay key, so an
                // exact retained replay does not consume verifier work. The proof-count cap is one
                // per transaction, so this conservative reservation cannot crowd out another
                // legitimate proof in the same transaction.
                state_transaction.register_sccp_proof(
                    proof_size,
                    SccpVerifierWorkV1 {
                        bls_aggregate_checks: 1,
                        bls_signer_contributions: u64::try_from(
                            iroha_sccp::SCCP_TAIRA_MAX_FINALITY_VALIDATORS_V1,
                        )
                        .ok()
                        .and_then(|value| value.checked_mul(2))
                        .ok_or_else(|| {
                            invalid_bridge_proof("SCCP Taira validator work bound overflows u64")
                        })?,
                        bn254_pairing_checks: 1,
                        ..SccpVerifierWorkV1::default()
                    },
                )?;
                let validated_proof = validate_sccp_destination_bridge_proof(
                    proof,
                    destination,
                    parsed,
                    state_transaction,
                )?;
                (Some(validated_proof), None)
            }
            bridge_model::BridgeProofPayload::NativeProtocol(native) => {
                let decoded = iroha_sccp::decode_sccp_native_inbound_message_proof_v1(
                    &native.encoded_envelope,
                )
                .map_err(|error| {
                    invalid_bridge_proof(format!(
                        "SCCP native protocol proof is not canonical: {error}"
                    ))
                })?;
                let work = sccp_native_verifier_work(&decoded, native.encoded_envelope.len())?;
                let validated = validate_sccp_native_protocol_bridge_proof(
                    proof,
                    native,
                    decoded,
                    proof_size,
                    work,
                    state_transaction,
                )?;
                (None, Some(validated))
            }
        };

        Ok(ValidatedBridgeProof {
            encoded,
            size_bytes,
            outbound_proof,
            native_message,
        })
    }

    struct BridgeProofEventArgs<'a> {
        pid: &'a proof_model::ProofId,
        call_hash: Option<[u8; 32]>,
        envelope_hash: Option<[u8; 32]>,
        prune: ProofPruneEventArgs<'a>,
    }

    fn bridge_proof_events(args: BridgeProofEventArgs<'_>) -> Vec<ProofEvent> {
        let mut events = Vec::new();
        events.push(ProofEvent::Verified(ProofVerified {
            id: args.pid.clone(),
            vk_ref: None,
            vk_commitment: None,
            call_hash: args.call_hash,
            envelope_hash: args.envelope_hash,
        }));
        events.extend(proof_pruned_event(args.prune));
        events
    }

    fn execute_sccp_inbound_settlement(
        settlement: SccpInboundSettlementV1,
        submitting_authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        match settlement {
            SccpInboundSettlementV1::Transfer(prepared) => {
                asset_isi::apply_prepared_sccp_inbound_numeric_asset_release(
                    state_transaction,
                    submitting_authority,
                    prepared,
                )
            }
        }
    }

    impl Execute for zk::VerifyProof {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let attachment = self.attachment().clone();
            let proof = attachment.proof.clone();
            let envelope_meta = decode_open_verify_envelope(&proof);
            let backend_label = attachment.backend.as_str();
            let expects_envelope = backend_requires_open_verify_envelope(backend_label);

            let envelope_ref = validate_proof_attachment(
                &attachment,
                &proof,
                expects_envelope,
                envelope_meta.as_ref(),
            )?;
            state_transaction.register_confidential_proof(proof.bytes.len())?;

            let vk_commitment =
                resolve_vk_commitment(&attachment, envelope_ref, state_transaction)?;

            let pid = proof_model::ProofId {
                backend: attachment.backend.clone(),
                proof_hash: core_zk::hash_proof(&proof),
            };

            ensure_unique_proof(state_transaction, &pid)?;

            let (ok, verify_elapsed) =
                verify_proof_backend(&attachment, &proof, state_transaction)?;
            let status = if ok {
                proof_model::ProofStatus::Verified
            } else {
                proof_model::ProofStatus::Rejected
            };

            #[cfg(feature = "telemetry")]
            {
                let latency_ms = u64::try_from(verify_elapsed.as_millis()).unwrap_or(u64::MAX);
                let proof_bytes = proof.bytes.len();
                state_transaction.telemetry.record_zk_verify(
                    attachment.backend.as_str(),
                    status,
                    proof_bytes,
                    latency_ms,
                );
            }
            #[cfg(not(feature = "telemetry"))]
            let _ = &verify_elapsed;

            index_proof_tags(&mut state_transaction.world, &pid, &proof.bytes);

            let height = state_transaction._curr_block.height.get();
            let call_hash_opt: Option<[u8; 32]> = state_transaction
                .tx_call_hash
                .as_ref()
                .map(|h| <[u8; 32]>::from(*h));
            let record = proof_model::ProofRecord {
                id: pid.clone(),
                vk_ref: Some(attachment.vk_ref.clone()),
                vk_commitment,
                status,
                verified_at_height: Some(height),
                bridge: None,
            };
            state_transaction.world.insert_proof_record(record);

            let cap = state_transaction.zk.proof_history_cap;
            let prune_outcome = enforce_proof_history_cap(
                state_transaction,
                backend_label,
                cap,
                state_transaction.zk.proof_retention_grace_blocks,
                state_transaction.zk.proof_prune_batch,
                height,
            );
            let events = proof_events_for_result(
                ok,
                ProofEventArgs {
                    pid: &pid,
                    attachment: &attachment,
                    vk_commitment,
                    call_hash: call_hash_opt,
                    prune: ProofPruneEventArgs {
                        outcome: prune_outcome,
                        cap,
                        grace_blocks: state_transaction.zk.proof_retention_grace_blocks,
                        prune_batch: state_transaction.zk.proof_prune_batch,
                        height,
                        authority,
                        origin: ProofPruneOrigin::Insert,
                    },
                },
            );
            state_transaction.world.emit_events(events);
            Ok(())
        }
    }

    impl Execute for zk::PruneProofs {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let cap = state_transaction.zk.proof_history_cap;
            let grace = state_transaction.zk.proof_retention_grace_blocks;
            let prune_batch = state_transaction.zk.proof_prune_batch;
            let height = state_transaction._curr_block.height.get();

            let mut backends: BTreeSet<String> = BTreeSet::new();
            if let Some(spec) = &self.backend {
                backends.insert(spec.clone());
            } else {
                for (id, _) in state_transaction.world.proofs.iter() {
                    backends.insert(id.backend.clone());
                }
            }

            let mut events = Vec::new();
            for backend in backends {
                events.extend(proof_pruned_event(ProofPruneEventArgs {
                    outcome: enforce_proof_history_cap(
                        state_transaction,
                        &backend,
                        cap,
                        grace,
                        prune_batch,
                        height,
                    ),
                    cap,
                    grace_blocks: grace,
                    prune_batch,
                    height,
                    authority,
                    origin: ProofPruneOrigin::Manual,
                }));
            }

            if !events.is_empty() {
                state_transaction.world.emit_events(events);
            }
            Ok(())
        }
    }

    impl Execute for bridge::SubmitBridgeProof {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if matches!(
                &self.proof.payload,
                bridge_model::BridgeProofPayload::NativeProtocol(_)
            ) {
                state_transaction
                    .require_transfer_transcript_identity("SCCP native inbound settlement")?;
            }
            let current_height = state_transaction._curr_block.height.get();
            let validated = encode_and_validate_bridge_proof(&self.proof, state_transaction)?;
            let proof_size = validated.size_bytes;
            let outbound_proof = validated.outbound_proof;
            let native_message = validated.native_message;
            let is_closed_sccp = outbound_proof.is_some() || native_message.is_some();
            let backend_label = self.proof.backend_label();
            let commitment = hash_bridge_proof(&backend_label, &validated.encoded);
            let pid = proof_model::ProofId {
                backend: backend_label.clone(),
                proof_hash: commitment,
            };

            if state_transaction.world.proofs.get(&pid).is_some() {
                return Err(invalid_parameter("bridge proof has already been recorded"));
            }

            let outbound_proof_replay_entry = if let Some(validated_proof) = outbound_proof {
                if state_transaction
                    .world
                    .sccp_outbound_proofs
                    .get(&validated_proof.key)
                    .is_some()
                {
                    return Err(invalid_bridge_proof(
                        "an SCCP destination proof for this exact outbound lane and message has already been accepted",
                    ));
                }
                let record = bridge_model::SccpOutboundProofRecordV1 {
                    payload_hash: validated_proof.payload_hash,
                    destination_binding_hash: validated_proof.destination_binding_hash,
                    route_configuration_hash: validated_proof.route_configuration_hash,
                    finality_block_hash: validated_proof.finality_block_hash,
                    destination_proof_commitment: commitment,
                    finality_height: validated_proof.finality_height,
                    commitment_index: validated_proof.commitment_index,
                    accepted_at_height: current_height,
                };
                if !record.is_well_formed_for_key(&validated_proof.key) {
                    return Err(invalid_bridge_proof(
                        "validated SCCP destination proof produced an invalid durable outbound-proof replay record",
                    ));
                }
                Some((validated_proof.key, record))
            } else {
                None
            };

            let outbound_terminal_transition = if let Some((key, terminal)) =
                outbound_proof_replay_entry
            {
                let pending = state_transaction
                    .world
                    .sccp_outbound_pending_messages
                    .get(&key)
                    .cloned()
                    .ok_or_else(|| {
                        invariant_boxed(
                            "validated SCCP destination proof lost its pending payload record"
                                .into(),
                        )
                    })?;
                if pending.descriptor() != terminal.descriptor() {
                    return Err(invariant_boxed(
                            "validated SCCP destination proof descriptor changed before terminal transition"
                                .into(),
                        ));
                }
                let expected_index = bridge_model::SccpOutboundMessageIndexKeyV1::new(
                    key, &pending,
                )
                .ok_or_else(|| {
                    invariant_boxed(
                        "validated SCCP pending payload cannot form its ordered index".into(),
                    )
                })?;
                if state_transaction
                    .world
                    .sccp_outbound_message_locator
                    .get(&key.message_id)
                    != Some(&key)
                    || state_transaction
                        .world
                        .sccp_outbound_message_index
                        .get(&expected_index)
                        .is_none()
                {
                    return Err(invariant_boxed(
                        "validated SCCP pending payload lost its global locator or ordered index"
                            .into(),
                    ));
                }
                let current_usage = *state_transaction.world.sccp_outbound_pending_usage.get();
                if !current_usage.is_structurally_valid() {
                    return Err(invariant_boxed(
                            "SCCP pending outbound usage is structurally corrupt during terminal transition"
                                .into(),
                        ));
                }
                let next_usage = current_usage
                    .checked_remove_payload(pending.payload_bytes.len())
                    .ok_or_else(|| {
                        invariant_boxed(
                            "SCCP pending outbound usage underflow during terminal transition"
                                .into(),
                        )
                    })?;
                if !next_usage.is_structurally_valid() {
                    return Err(invariant_boxed(
                            "SCCP pending outbound usage became structurally corrupt during terminal transition"
                                .into(),
                        ));
                }
                Some(PreparedSccpOutboundTerminalTransitionV1 {
                    key,
                    pending,
                    terminal,
                    next_usage,
                })
            } else {
                None
            };

            let native_replay_entry = if let Some(native) = native_message.as_ref() {
                let admission = &native.admission;
                let key = bridge_model::SccpInboundMessageKeyV1::new(
                    admission.message_key.lane,
                    admission.message_key.message_id,
                )
                .ok_or_else(|| {
                    invalid_bridge_proof(
                        "validated SCCP native message produced an invalid durable replay key",
                    )
                })?;
                if state_transaction
                    .world
                    .sccp_inbound_messages
                    .get(&key)
                    .is_some()
                {
                    return Err(invalid_bridge_proof(
                        "SCCP native message has already been admitted on this exact lane",
                    ));
                }
                let record = bridge_model::SccpInboundMessageRecordV1 {
                    payload_hash: admission.payload_hash,
                    source_identity_hash: admission.source_identity_hash,
                    route_configuration_hash: native.route_configuration_hash,
                    trust_anchor: admission.trust_anchor,
                    anchor_interval_height: admission.anchor_interval_height,
                    source_finality_height: admission.source_finality.height,
                    source_finality_hash: admission.source_finality.block_hash,
                    source_proof_commitment: commitment,
                    admitted_at_height: current_height,
                };
                if !record.is_well_formed_for_lane(key.lane) {
                    return Err(invalid_bridge_proof(
                        "validated SCCP native message produced an invalid durable replay record",
                    ));
                }
                let high_water_key = bridge_model::SccpInboundAnchorHighWaterKeyV1::new(
                    key.lane,
                    record.trust_anchor.anchor_hash,
                )
                .ok_or_else(|| {
                    invalid_bridge_proof(
                        "validated SCCP native message produced an invalid anchor high-water key",
                    )
                })?;
                Some((key, record, high_water_key))
            } else {
                None
            };

            if let Some(conflict) = find_bridge_range_overlap_conflict(
                state_transaction,
                &backend_label,
                &self.proof.range,
                is_closed_sccp,
            ) {
                return Err(invalid_parameter(format!(
                    "bridge proof range overlaps existing proof {conflict}"
                )));
            }

            ensure_unique_proof(state_transaction, &pid)?;
            if let Some(native) = native_message {
                execute_sccp_inbound_settlement(native.settlement, authority, state_transaction)?;
            }

            let height = current_height;
            let call_hash_opt: Option<[u8; 32]> = state_transaction
                .tx_call_hash
                .as_ref()
                .map(|h| <[u8; 32]>::from(*h));
            let envelope_hash: Option<[u8; 32]> = Some(<[u8; 32]>::from(iroha_crypto::Hash::new(
                &validated.encoded,
            )));

            let record = proof_model::ProofRecord {
                id: pid.clone(),
                vk_ref: None,
                vk_commitment: None,
                status: proof_model::ProofStatus::Verified,
                verified_at_height: Some(height),
                bridge: Some(bridge_model::BridgeProofRecord {
                    proof: self.proof,
                    commitment,
                    size_bytes: proof_size,
                }),
            };
            state_transaction.world.insert_proof_record(record);
            if let Some(transition) = outbound_terminal_transition {
                let removed = state_transaction
                    .world
                    .sccp_outbound_pending_messages
                    .remove(transition.key);
                debug_assert_eq!(removed.as_ref(), Some(&transition.pending));
                *state_transaction
                    .world
                    .sccp_outbound_pending_usage
                    .get_mut() = transition.next_usage;
                state_transaction
                    .world
                    .sccp_outbound_proofs
                    .insert(transition.key, transition.terminal);
            }
            if let Some((key, record, high_water_key)) = native_replay_entry {
                let high_water = state_transaction
                    .world
                    .sccp_inbound_anchor_high_water
                    .get(&high_water_key)
                    .copied()
                    .unwrap_or_default()
                    .max(record.anchor_interval_height);
                state_transaction
                    .world
                    .sccp_inbound_messages
                    .insert(key, record);
                state_transaction
                    .world
                    .sccp_inbound_anchor_high_water
                    .insert(high_water_key, high_water);
            }
            state_transaction
                .bridge_receipt_proofs_available_in_tx
                .insert(commitment);

            let cap = state_transaction.zk.proof_history_cap;
            let prune_outcome = enforce_bridge_history_cap(
                state_transaction,
                &backend_label,
                cap,
                state_transaction.zk.proof_retention_grace_blocks,
                state_transaction.zk.proof_prune_batch,
                height,
            );

            let events = bridge_proof_events(BridgeProofEventArgs {
                pid: &pid,
                call_hash: call_hash_opt,
                envelope_hash,
                prune: ProofPruneEventArgs {
                    outcome: prune_outcome,
                    cap,
                    grace_blocks: state_transaction.zk.proof_retention_grace_blocks,
                    prune_batch: state_transaction.zk.proof_prune_batch,
                    height,
                    authority,
                    origin: ProofPruneOrigin::Insert,
                },
            });
            state_transaction.world.emit_events(events);
            Ok(())
        }
    }

    fn verified_bridge_proof_record_for_receipt<'a>(
        receipt: &bridge_model::BridgeReceipt,
        state_transaction: &'a StateTransaction<'_, '_>,
    ) -> Option<(
        &'a proof_model::ProofId,
        &'a bridge_model::BridgeProofRecord,
    )> {
        state_transaction
            .world
            .proofs
            .iter()
            .find_map(|(id, record)| {
                if record.status != proof_model::ProofStatus::Verified {
                    return None;
                }
                if record.id != *id || id.proof_hash != receipt.proof_hash {
                    return None;
                }
                let Some(bridge_record) = &record.bridge else {
                    return None;
                };
                if bridge_record.commitment == receipt.proof_hash
                    && bridge_record.proof.backend_label() == id.backend
                {
                    Some((id, bridge_record))
                } else {
                    None
                }
            })
    }

    fn derive_sccp_bridge_receipt_projection(
        lane: nexus_model::LaneId,
        proof_hash: [u8; 32],
        message: &iroha_sccp::SccpPayloadV1,
        message_id: [u8; 32],
    ) -> bridge_model::BridgeReceipt {
        let iroha_sccp::SccpPayloadV1::Transfer(payload) = message;
        let direction = if payload.asset_home_domain == iroha_sccp::SCCP_DOMAIN_SORA {
            b"release".to_vec()
        } else {
            b"mint".to_vec()
        };
        // Spell every field out so adding another caller-controlled receipt field is a compile
        // error until its authenticated projection is defined here. SCCP V1 authenticates no
        // destination transaction hash, so accepting any `dest_tx` would forge proof provenance.
        bridge_model::BridgeReceipt {
            lane,
            direction,
            source_tx: message_id,
            dest_tx: None,
            proof_hash,
            amount: payload.amount.into(),
            asset_id: payload.asset_id.clone(),
            recipient: payload.recipient.clone(),
        }
    }

    fn derive_bridge_receipt_projection(
        lane: nexus_model::LaneId,
        proof_hash: [u8; 32],
        proof: &bridge_model::BridgeProof,
    ) -> Result<bridge_model::BridgeReceipt, Error> {
        match &proof.payload {
            bridge_model::BridgeProofPayload::NativeProtocol(native) => {
                let decoded = iroha_sccp::decode_bridge_native_protocol_proof_v1(native).map_err(
                    |error| {
                        invalid_bridge_receipt(format!(
                            "SCCP native bridge receipt proof could not be decoded: {error}"
                        ))
                    },
                )?;
                Ok(derive_sccp_bridge_receipt_projection(
                    lane,
                    proof_hash,
                    &decoded.payload,
                    decoded.source.message_id,
                ))
            }
            bridge_model::BridgeProofPayload::SccpDestination(destination) => {
                let parsed =
                    iroha_sccp::parse_sccp_destination_proof_v1(destination).ok_or_else(|| {
                        invalid_bridge_receipt(
                            "SCCP destination receipt proof artifact could not be decoded",
                        )
                    })?;
                let bundle = parsed.bundle();
                Ok(derive_sccp_bridge_receipt_projection(
                    lane,
                    proof_hash,
                    &bundle.payload,
                    bundle.commitment.message_id,
                ))
            }
            bridge_model::BridgeProofPayload::Ics(_)
            | bridge_model::BridgeProofPayload::TransparentZk(_) => Err(invalid_bridge_receipt(
                "generic bridge proofs have no authenticated receipt projection; only closed SCCP proof variants may emit bridge receipts",
            )),
        }
    }

    fn validate_bridge_receipt_lane_matches_transaction(
        receipt: &bridge_model::BridgeReceipt,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<nexus_model::LaneId, Error> {
        let Some(current_lane_id) = state_transaction.current_lane_id else {
            return Err(invalid_bridge_receipt(
                "bridge receipt requires an active transaction lane",
            ));
        };
        if !state_transaction.nexus.enabled {
            return Err(invalid_bridge_receipt(
                "bridge receipt requires nexus.enabled=true",
            ));
        }
        if nexus_active_lane_dataspace(current_lane_id, &state_transaction.nexus).is_none() {
            return Err(invalid_bridge_receipt(format!(
                "bridge receipt requires active Nexus lane {current_lane_id}"
            )));
        }
        if receipt.lane != current_lane_id {
            return Err(invalid_bridge_receipt(format!(
                "bridge receipt lane {} does not match transaction lane {current_lane_id}",
                receipt.lane
            )));
        }
        Ok(current_lane_id)
    }

    fn consume_bridge_receipt_proof(
        receipt: &bridge_model::BridgeReceipt,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let current_lane =
            validate_bridge_receipt_lane_matches_transaction(receipt, state_transaction)?;
        {
            let (proof_id, bridge_record) =
                verified_bridge_proof_record_for_receipt(receipt, state_transaction).ok_or_else(
                    || {
                        invalid_bridge_receipt(
                            "bridge receipt proof_hash does not reference a verified bridge proof",
                        )
                    },
                )?;
            let expected = derive_bridge_receipt_projection(
                current_lane,
                proof_id.proof_hash,
                &bridge_record.proof,
            )?;
            if receipt != &expected {
                return Err(invalid_bridge_receipt(
                    "SCCP bridge receipt does not exactly match the complete proof-derived projection",
                ));
            }
        }
        if !state_transaction
            .bridge_receipt_proofs_available_in_tx
            .remove(&receipt.proof_hash)
        {
            return Err(invalid_bridge_receipt(
                "bridge receipt requires a newly recorded bridge proof in the same transaction",
            ));
        }
        Ok(())
    }

    const CAN_MANAGE_SCCP_GOVERNANCE: &str = "CanManageSccpGovernance";

    fn ensure_can_manage_sccp_governance(
        authority: &AccountId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if state_transaction._curr_block.is_genesis()
            || has_permission(
                &state_transaction.world,
                authority,
                CAN_MANAGE_SCCP_GOVERNANCE,
            )
        {
            Ok(())
        } else {
            Err(invariant_boxed(
                format!("not permitted: {CAN_MANAGE_SCCP_GOVERNANCE}").into(),
            ))
        }
    }

    fn commit_sccp_registry_action(
        state_transaction: &mut StateTransaction<'_, '_>,
        payload: crate::state::SccpOnChainRegistryV1,
        operation: SccpRegistryOperation,
        lane_id: bridge_model::SccpLaneIdV1,
        route: Option<bridge_model::SccpRouteKeyV1>,
    ) -> Result<(), Error> {
        payload
            .validate()
            .map_err(|error| invalid_parameter(error.to_string()))?;
        let next_registry = crate::state::ValidatedSccpRegistryV1::try_from_wire(payload.clone())
            .map_err(|message| invalid_parameter(message))?;
        crate::state::validate_sccp_registry_local_profile(
            next_registry.as_ref(),
            &state_transaction.chain_id,
        )
        .map_err(|message| invalid_parameter(message))?;
        let old_digest = state_transaction.sccp_registry.event_digest();
        let new_digest = next_registry.event_digest();
        // Persist the already-validated canonical aggregate, not the caller's
        // presentation order.  The typed cell is consensus state and must be
        // byte-stable so subsequent readers can reuse the validated registry
        // without repeating curve and subgroup checks.
        *state_transaction.world.sccp_registry.get_mut() = next_registry.to_wire();
        state_transaction.sccp_registry = next_registry;
        state_transaction
            .world
            .emit_events(Some(ConfigurationEvent::SccpRegistryChanged(
                SccpRegistryChanged {
                    operation,
                    lane_id,
                    route,
                    old_digest,
                    new_digest,
                },
            )));
        Ok(())
    }

    fn sccp_route_has_durable_history(
        route: &bridge_model::SccpGovernedRouteV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<bool, Error> {
        let configuration_hash = route
            .route_configuration_hash()
            .map_err(|error| invalid_parameter(error.to_string()))?;
        Ok(state_transaction
            .world
            .sccp_inbound_messages
            .iter()
            .any(|(key, record)| {
                key.lane == route.lane_id && record.route_configuration_hash == configuration_hash
            })
            || state_transaction
                .world
                .sccp_outbound_pending_messages
                .iter()
                .any(|(key, record)| {
                    key.lane.source == route.lane_id.target
                        && key.lane.target == route.lane_id.source
                        && record.route_configuration_hash == configuration_hash
                })
            || state_transaction
                .world
                .sccp_outbound_proofs
                .iter()
                .any(|(key, record)| {
                    key.lane.source == route.lane_id.target
                        && key.lane.target == route.lane_id.source
                        && record.route_configuration_hash == configuration_hash
                }))
    }

    fn validate_sccp_route_registration_resources(
        route: &bridge_model::SccpGovernedRouteV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let verifying_key = match route.destination {
            bridge_model::SccpDestinationDeploymentV1::Evm(deployment) => deployment.verifying_key,
            bridge_model::SccpDestinationDeploymentV1::Tron(deployment) => deployment.verifying_key,
            bridge_model::SccpDestinationDeploymentV1::Solana(deployment) => {
                deployment.verifying_key
            }
        };
        if !iroha_sccp::sccp_groth16_bn254_verifying_key_is_well_formed_v1(&verifying_key) {
            return Err(invalid_parameter(
                "SCCP governed Groth16 key contains an invalid curve, infinity, or subgroup point"
                    .to_owned(),
            )
            .into());
        }

        let definition = state_transaction
            .world
            .asset_definition(&route.settlement.asset_definition_id)
            .map_err(|error| {
                invalid_parameter(format!(
                    "SCCP settlement asset definition is not registered: {error}"
                ))
            })?;
        if definition
            .spec()
            .scale()
            .is_some_and(|scale| scale < route.settlement.payload_amount_scale)
        {
            return Err(invalid_parameter(
                "SCCP settlement asset numeric precision cannot represent payload amounts"
                    .to_owned(),
            )
            .into());
        }
        state_transaction
            .world
            .account(&route.settlement.custody_account_id)
            .map_err(|error| {
                invalid_parameter(format!("SCCP custody account is not registered: {error}"))
            })?;
        let custody_asset = AssetId::new(
            route.settlement.asset_definition_id.clone(),
            route.settlement.custody_account_id.clone(),
        );
        state_transaction
            .world
            .asset(&custody_asset)
            .map_err(|error| {
                invalid_parameter(format!(
                    "SCCP custody asset account must exist before route registration: {error}"
                ))
            })?;
        if crate::smartcontracts::isi::offline::is_offline_escrow_source_asset(
            state_transaction,
            &custody_asset,
        )? || crate::smartcontracts::isi::escrow::is_native_escrow_custody_asset(
            state_transaction,
            &custody_asset,
        )? {
            return Err(invalid_parameter(
                "SCCP custody asset cannot overlap offline or native escrow custody".to_owned(),
            )
            .into());
        }
        Ok(())
    }

    fn apply_sccp_route_governance_action(
        action: bridge::SccpRouteGovernanceActionV1,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        action
            .validate_static()
            .map_err(|error| invalid_parameter(error.to_string()))?;
        let mut payload = state_transaction.sccp_registry.to_wire();
        let (operation, lane_id, event_route) = match action {
            bridge::SccpRouteGovernanceActionV1::Register(registration) => {
                let route = registration.route;
                validate_sccp_route_registration_resources(&route, state_transaction)?;
                let key = route.key();
                if let Some(lane) = payload
                    .lanes
                    .iter_mut()
                    .find(|lane| lane.lane_id == route.lane_id)
                {
                    if lane.current_native_trust_anchor() != registration.native_trust_anchor {
                        return Err(invalid_parameter(
                                    "SCCP route registration anchor does not match the existing lane's current anchor"
                                        .to_owned(),
                                )
                            .into());
                    }
                    let previous_revision = lane
                        .routes
                        .iter()
                        .filter(|existing| {
                            existing.route_id == route.route_id
                                && existing.asset_key == route.asset_key
                        })
                        .map(|existing| existing.revision)
                        .max();
                    let expected_revision = match previous_revision {
                        Some(revision) => revision.checked_add(1).ok_or_else(|| {
                            invalid_parameter(
                                "SCCP route revision overflow has no valid successor".to_owned(),
                            )
                        })?,
                        None => 1,
                    };
                    if route.revision != expected_revision {
                        return Err(invalid_parameter(
                            "SCCP route revision is not the monotonic lineage successor".to_owned(),
                        )
                        .into());
                    }
                    lane.routes.push(route);
                } else {
                    if route.revision != 1 {
                        return Err(invalid_parameter(
                            "the first SCCP route revision on a lane must be 1".to_owned(),
                        )
                        .into());
                    }
                    let native_trust_anchors =
                        registration.native_trust_anchor.into_iter().collect();
                    payload.lanes.push(bridge_model::SccpGovernedLaneV1 {
                        lane_id: route.lane_id,
                        native_trust_anchors,
                        current_native_trust_anchor_hash: registration
                            .native_trust_anchor
                            .map(|anchor| anchor.anchor_hash),
                        routes: vec![route],
                    });
                }
                (SccpRegistryOperation::RegisterRoute, key.lane_id, Some(key))
            }
            bridge::SccpRouteGovernanceActionV1::SetActivation(update) => {
                let lane = payload
                    .lanes
                    .iter_mut()
                    .find(|lane| lane.lane_id == update.key.lane_id)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP activation lane was not found".to_owned())
                    })?;
                if update
                    .inbound_finality_cutoff
                    .is_some_and(|cutoff| !lane.is_complete_inbound_finality_interval(cutoff))
                {
                    return Err(invalid_parameter(
                            "SCCP retirement cutoff must equal one complete closed historical anchor interval"
                                .to_owned(),
                        )
                    .into());
                }
                let route = lane
                    .routes
                    .iter_mut()
                    .find(|route| route.key() == update.key)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP activation target was not found".to_owned())
                    })?;
                if route.activation != update.expected_current
                    || !route.activation.can_transition_to(update.next)
                {
                    return Err(invalid_parameter(
                        "stale or illegal SCCP activation compare-and-swap".to_owned(),
                    )
                    .into());
                }
                route.activation = update.next;
                route.inbound_finality_cutoff = update.inbound_finality_cutoff;
                (
                    SccpRegistryOperation::SetRouteActivation,
                    update.key.lane_id,
                    Some(update.key),
                )
            }
            bridge::SccpRouteGovernanceActionV1::SwitchRevision(update) => {
                let lane = payload
                    .lanes
                    .iter_mut()
                    .find(|lane| lane.lane_id == update.previous_key.lane_id)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP revision-switch lane was not found".to_owned())
                    })?;
                let previous_index = lane
                    .routes
                    .iter()
                    .position(|route| route.key() == update.previous_key)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP previous revision was not found".to_owned())
                    })?;
                let successor_index = lane
                    .routes
                    .iter()
                    .position(|route| route.key() == update.successor_key)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP successor revision was not found".to_owned())
                    })?;
                if previous_index == successor_index
                    || lane.routes[previous_index].activation != update.expected_previous
                    || lane.routes[successor_index].activation
                        != bridge_model::SccpRouteActivationV1::Staged
                {
                    return Err(invalid_parameter(
                        "stale SCCP revision-switch compare-and-swap".to_owned(),
                    )
                    .into());
                }
                if update
                    .previous_inbound_finality_cutoff
                    .is_some_and(|cutoff| !lane.is_complete_inbound_finality_interval(cutoff))
                {
                    return Err(invalid_parameter(
                            "SCCP atomic cutover cutoff must equal one complete closed historical anchor interval"
                                .to_owned(),
                        )
                    .into());
                }
                lane.routes[previous_index].activation = update.previous_next;
                lane.routes[previous_index].inbound_finality_cutoff =
                    update.previous_inbound_finality_cutoff;
                lane.routes[successor_index].activation = update.successor_next;
                (
                    SccpRegistryOperation::SwitchRouteRevision,
                    update.successor_key.lane_id,
                    Some(update.successor_key),
                )
            }
            bridge::SccpRouteGovernanceActionV1::InitializeTrustAnchor(update) => {
                let lane = payload
                    .lanes
                    .iter_mut()
                    .find(|lane| lane.lane_id == update.lane_id)
                    .ok_or_else(|| {
                        invalid_parameter(
                            "SCCP anchor-initialization lane was not found".to_owned(),
                        )
                    })?;
                if lane.current_native_trust_anchor() != update.expected_current
                    || update.expected_current.is_some()
                    || !lane.native_trust_anchors.is_empty()
                {
                    return Err(invalid_parameter(
                        "stale SCCP trust-anchor initialization compare-and-swap".to_owned(),
                    )
                    .into());
                }
                lane.native_trust_anchors.push(update.initial);
                lane.current_native_trust_anchor_hash = Some(update.initial.anchor_hash);
                (
                    SccpRegistryOperation::InitializeLaneTrustAnchor,
                    update.lane_id,
                    None,
                )
            }
            bridge::SccpRouteGovernanceActionV1::AdvanceTrustAnchor(update) => {
                let lane = payload
                    .lanes
                    .iter_mut()
                    .find(|lane| lane.lane_id == update.lane_id)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP anchor-advance lane was not found".to_owned())
                    })?;
                if lane.current_native_trust_anchor() != Some(update.expected_current) {
                    return Err(invalid_parameter(
                        "stale SCCP trust-anchor compare-and-swap".to_owned(),
                    )
                    .into());
                }
                let high_water_key = bridge_model::SccpInboundAnchorHighWaterKeyV1::new(
                    update.lane_id,
                    update.expected_current.anchor_hash,
                )
                .ok_or_else(|| {
                    invalid_parameter(
                        "SCCP trust-anchor advance cannot form a valid high-water key".to_owned(),
                    )
                })?;
                if state_transaction
                    .world
                    .sccp_inbound_anchor_high_water
                    .get(&high_water_key)
                    .is_some_and(|high_water| update.next.checkpoint_height < *high_water)
                {
                    return Err(invalid_parameter(
                            "SCCP successor checkpoint is below already-admitted consensus progress for the current anchor"
                                .to_owned(),
                        )
                    .into());
                }
                if lane
                    .native_trust_anchor_by_hash(update.next.anchor_hash)
                    .is_some()
                {
                    return Err(invalid_parameter(
                        "SCCP trust-anchor advance cannot reuse a historical anchor hash"
                            .to_owned(),
                    )
                    .into());
                }
                lane.native_trust_anchors.push(update.next);
                lane.current_native_trust_anchor_hash = Some(update.next.anchor_hash);
                (
                    SccpRegistryOperation::AdvanceLaneTrustAnchor,
                    update.lane_id,
                    None,
                )
            }
            bridge::SccpRouteGovernanceActionV1::Remove(key) => {
                let lane_index = payload
                    .lanes
                    .iter()
                    .position(|lane| lane.lane_id == key.lane_id)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP removal lane was not found".to_owned())
                    })?;
                let route_index = payload.lanes[lane_index]
                    .routes
                    .iter()
                    .position(|route| route.key() == key)
                    .ok_or_else(|| {
                        invalid_parameter("SCCP removal target was not found".to_owned())
                    })?;
                let route = &payload.lanes[lane_index].routes[route_index];
                if route.activation != bridge_model::SccpRouteActivationV1::Staged
                    || sccp_route_has_durable_history(route, state_transaction)?
                {
                    return Err(invalid_parameter(
                        "only a never-used staged SCCP route revision can be removed".to_owned(),
                    )
                    .into());
                }
                payload.lanes[lane_index].routes.remove(route_index);
                if payload.lanes[lane_index].routes.is_empty() {
                    payload.lanes.remove(lane_index);
                }
                (
                    SccpRegistryOperation::RemoveStagedRoute,
                    key.lane_id,
                    Some(key),
                )
            }
        };
        commit_sccp_registry_action(state_transaction, payload, operation, lane_id, event_route)
    }

    impl Execute for bridge::ApplySccpRouteGovernance {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_sccp_governance(authority, state_transaction)?;
            apply_sccp_route_governance_action(self.action, state_transaction)
        }
    }

    impl Execute for bridge::RecordBridgeReceipt {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            consume_bridge_receipt_proof(&self.receipt, state_transaction)?;
            state_transaction
                .world
                .emit_events(Some(BridgeEvent::Emitted(self.receipt)));
            Ok(())
        }
    }

    fn ensure_sccp_outbound_lane_is_active(
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let Some(lane_id) = state_transaction.current_lane_id else {
            return Err(invariant(
                "SCCP message recording requires an active transaction lane",
            ));
        };
        if !state_transaction.nexus.enabled {
            return Err(invariant(
                "SCCP message recording requires nexus.enabled=true",
            ));
        }
        let Some(active_dataspace_id) = nexus_active_lane_dataspace_at_height(
            lane_id,
            &state_transaction.nexus,
            state_transaction.block_height(),
        ) else {
            return Err(invariant_boxed(
                format!("SCCP message recording requires active Nexus lane {lane_id}").into(),
            ));
        };
        let Some(dataspace_id) = state_transaction.current_dataspace_id else {
            return Err(invariant(
                "SCCP message recording requires an active transaction dataspace",
            ));
        };
        if let Some(world_dataspace_id) = state_transaction.world.current_dataspace_id
            && world_dataspace_id != dataspace_id
        {
            return Err(invariant_boxed(
                format!(
                    "SCCP message recording transaction dataspace {} does not match world dataspace {}",
                    dataspace_id.as_u64(),
                    world_dataspace_id.as_u64()
                )
                .into(),
            ));
        }
        if dataspace_id != active_dataspace_id {
            return Err(invariant_boxed(
                format!(
                    "SCCP message recording transaction dataspace {} does not match active Nexus lane {} dataspace {}",
                    dataspace_id.as_u64(),
                    lane_id.as_u32(),
                    active_dataspace_id.as_u64()
                )
                .into(),
            ));
        }
        Ok(())
    }

    #[derive(Clone, Debug)]
    struct ResolvedSccpSettlementRouteV1 {
        route_key: bridge_model::SccpRouteKeyV1,
        route_id: String,
        asset_key: String,
        route_configuration_hash: [u8; 32],
        destination: bridge_model::SccpDestinationDeploymentV1,
        sora_outbound_execution_policy: bridge_model::SccpSoraOutboundExecutionPolicyV1,
        settlement_asset_definition_id: AssetDefinitionId,
        custody_account_id: AccountId,
        payload_amount_scale: u32,
        counterparty_account_codec: u8,
    }

    fn resolve_sccp_settlement_route(
        registry: &crate::state::ValidatedSccpRegistryV1,
        lane_id: bridge_model::SccpLaneIdV1,
        route_id: &[u8],
        asset_key: &[u8],
        route_revision: u32,
        inbound: bool,
        source_identity_hash: Option<[u8; 32]>,
        local_network: bridge_model::SccpNetworkV1,
    ) -> Result<ResolvedSccpSettlementRouteV1, Error> {
        if !lane_id.source.is_external() || lane_id.target != local_network {
            return Err(invalid_bridge_proof(
                "SCCP settlement requires an active exact external-to-local-SORA lane",
            ));
        }
        if inbound && source_identity_hash.is_none() {
            return Err(invalid_bridge_proof(
                "SCCP inbound settlement requires authenticated source identity",
            ));
        }
        let route_id = core::str::from_utf8(route_id)
            .map_err(|_| invalid_bridge_proof("SCCP route id is not canonical UTF-8"))?;
        let asset_key = core::str::from_utf8(asset_key)
            .map_err(|_| invalid_bridge_proof("SCCP asset key is not canonical UTF-8"))?;
        let key = bridge_model::SccpRouteKeyV1::new(
            lane_id,
            route_id.to_owned(),
            asset_key.to_owned(),
            route_revision,
        )
        .map_err(|error| invalid_bridge_proof(format!("invalid SCCP route key: {error}")))?;
        let route = registry
            .route(&key)
            .filter(|route| {
                (!inbound
                    || bridge_model::sccp_source_identity_hash_v1(&route.source_identity)
                        == source_identity_hash)
                    && (inbound || route.activation.allows_outbound())
            })
            .ok_or_else(|| {
                invalid_bridge_proof("SCCP settlement has no enabled exact route revision")
            })?;
        let expected_codec = iroha_sccp::sccp_counterparty_account_codec(
            lane_id.source.domain_id(),
        )
        .ok_or_else(|| invalid_bridge_proof("SCCP settlement lane account codec is unknown"))?;
        let route_configuration_hash = route.route_configuration_hash().map_err(|error| {
            invalid_bridge_proof(format!("SCCP route configuration is invalid: {error}"))
        })?;
        Ok(ResolvedSccpSettlementRouteV1 {
            route_key: route.key(),
            route_id: route.route_id.clone(),
            asset_key: route.asset_key.clone(),
            route_configuration_hash,
            destination: route.destination,
            sora_outbound_execution_policy: route.sora_outbound_execution_policy.clone(),
            settlement_asset_definition_id: route.settlement.asset_definition_id.clone(),
            custody_account_id: route.settlement.custody_account_id.clone(),
            payload_amount_scale: route.settlement.payload_amount_scale,
            counterparty_account_codec: expected_codec,
        })
    }

    fn validate_current_sccp_outbound_record_governance(
        context: bridge_model::SccpOutboundMessageContextV1,
        transfer: &iroha_sccp::TransferPayloadV1,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<ResolvedSccpSettlementRouteV1, Error> {
        let local_network = sccp_local_sora_network_for_chain_id(&state_transaction.chain_id)
            .ok_or_else(|| {
                invalid_bridge_proof(format!(
                    "SCCP local chain id `{}` is not one of the canonical public SORA chain ids",
                    state_transaction.chain_id
                ))
            })?;
        if context.lane.source != local_network {
            return Err(invalid_bridge_proof(format!(
                "SCCP outbound context source profile `{}` does not match local profile `{}`",
                context.lane.source.profile_key(),
                local_network.profile_key()
            )));
        }
        let governed_lane_id = bridge_model::SccpLaneIdV1 {
            source: context.lane.target,
            target: context.lane.source,
        };
        let lane = state_transaction
            .sccp_registry
            .lane(governed_lane_id)
            .ok_or_else(|| {
                invalid_bridge_proof(format!(
                    "SCCP outbound context has no active exact governed reverse lane {} -> {}",
                    governed_lane_id.source.profile_key(),
                    governed_lane_id.target.profile_key()
                ))
            })?;
        let settlement = resolve_sccp_settlement_route(
            state_transaction.sccp_registry.as_ref(),
            lane.lane_id,
            &transfer.route_id,
            &transfer.asset_id,
            transfer.route_revision,
            false,
            None,
            local_network,
        )?;
        let route_binding_hash = settlement
            .destination
            .destination_binding_hash(governed_lane_id)
            .map_err(|error| invalid_bridge_proof(error.to_string()))?;
        if route_binding_hash != context.destination_binding_hash {
            return Err(invalid_bridge_proof(
                "SCCP outbound context destination binding is stale or belongs to another exact lane",
            ));
        }
        if settlement.route_configuration_hash != context.route_configuration_hash {
            return Err(invalid_bridge_proof(
                "SCCP outbound context route configuration is stale or belongs to another exact route revision",
            ));
        }
        Ok(settlement)
    }

    fn validate_sccp_route_fields_match_manifest(
        route_id_codec: u8,
        route_id: &[u8],
        asset_id_codec: u8,
        asset_id: &[u8],
        route_revision: u32,
        settlement: &ResolvedSccpSettlementRouteV1,
    ) -> Result<(), Error> {
        if route_id_codec != iroha_sccp::SCCP_CODEC_CANONICAL_TEXT
            || asset_id_codec != iroha_sccp::SCCP_CODEC_CANONICAL_TEXT
            || route_id != settlement.route_id.as_bytes()
            || asset_id != settlement.asset_key.as_bytes()
            || route_revision != settlement.route_key.revision
        {
            return Err(invalid_bridge_proof(
                "SCCP payload route_id, asset_id, and revision must exactly match the governed route configuration",
            ));
        }
        Ok(())
    }

    fn sccp_payload_amount(
        amount: u128,
        settlement: &ResolvedSccpSettlementRouteV1,
    ) -> Result<Quantity, Error> {
        if amount == 0 {
            return Err(invalid_bridge_proof(
                "SCCP settlement amount must be non-zero",
            ));
        }
        let amount = Numeric::try_new(amount, settlement.payload_amount_scale).map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP settlement amount is not exactly representable at governed scale {}: {error}",
                settlement.payload_amount_scale
            ))
        })?;
        Quantity::from_canonical_numeric(amount).map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP settlement amount is outside the non-negative quantity domain: {error}"
            ))
        })
    }

    fn validate_sccp_outbound_transfer_and_lock(
        transfer: &iroha_sccp::TransferPayloadV1,
        authority: &AccountId,
        settlement: &ResolvedSccpSettlementRouteV1,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        validate_sccp_route_fields_match_manifest(
            transfer.route_id_codec,
            &transfer.route_id,
            transfer.asset_id_codec,
            &transfer.asset_id,
            transfer.route_revision,
            settlement,
        )?;
        if transfer.asset_home_domain != iroha_sccp::SCCP_DOMAIN_SORA {
            return Err(invalid_bridge_proof(
                "first-release SCCP settlement only supports SORA-home assets",
            ));
        }
        let local_account_codec =
            iroha_sccp::sccp_counterparty_account_codec(iroha_sccp::SCCP_DOMAIN_SORA)
                .expect("SORA account codec is defined by the SCCP profile");
        if transfer.sender_codec != local_account_codec {
            return Err(invalid_bridge_proof(
                "SCCP outbound sender must use the canonical SORA account codec",
            ));
        }
        let sender_literal = core::str::from_utf8(&transfer.sender)
            .map_err(|_| invalid_bridge_proof("SCCP outbound sender is not valid UTF-8"))?;
        let sender_address = iroha_data_model::account::AccountAddress::parse_encoded(
            sender_literal,
            Some(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1),
        )
        .map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP outbound sender is not an exact Taira I105 account: {error}"
            ))
        })?;
        let canonical_sender = sender_address
            .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
            .map_err(|error| {
                invalid_bridge_proof(format!(
                    "SCCP outbound sender cannot be rendered canonically: {error}"
                ))
            })?;
        let sender = sender_address.to_account_id().map_err(|error| {
            invalid_bridge_proof(format!(
                "SCCP outbound sender controller is invalid: {error}"
            ))
        })?;
        if canonical_sender != sender_literal || &sender != authority {
            return Err(invalid_bridge_proof(
                "SCCP outbound sender must be the exact canonical transaction authority",
            ));
        }
        if !iroha_sccp::sccp_destination_contract_supports_account_v1(authority) {
            return Err(invalid_bridge_proof(
                "SCCP outbound sender controller is not supported by the V1 destination contracts",
            ));
        }
        if transfer.recipient_codec != settlement.counterparty_account_codec {
            return Err(invalid_bridge_proof(
                "SCCP outbound recipient codec does not match the exact external profile",
            ));
        }
        if settlement.custody_account_id == *authority {
            return Err(invalid_bridge_proof(
                "SCCP custody account must differ from the outbound sender",
            ));
        }
        state_transaction
            .world
            .asset_definition(&settlement.settlement_asset_definition_id)?;
        state_transaction
            .world
            .account(&settlement.custody_account_id)?;
        let amount = sccp_payload_amount(transfer.amount, settlement)?;
        let source = AssetId::new(
            settlement.settlement_asset_definition_id.clone(),
            authority.clone(),
        );
        state_transaction.require_transfer_transcript_identity("SCCP message recording")?;
        asset_isi::execute_user_numeric_asset_transfer(
            state_transaction,
            authority,
            source,
            settlement.custody_account_id.clone(),
            amount,
        )
    }

    impl Execute for bridge::RecordSccpMessage {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let execution_binding = state_transaction
                .sccp_ivm_proved_execution_binding
                .clone()
                .ok_or_else(|| {
                    invariant_boxed(
                        "SCCP message recording requires a structured verified IVM execution binding"
                            .into(),
                    )
                })?;
            ensure_sccp_outbound_lane_is_active(state_transaction)?;
            let validated = match crate::bridge::validate_recorded_sccp_message_payload_bytes(
                self.context,
                &self.payload_bytes,
            ) {
                Ok(validated) => validated,
                Err(crate::bridge::RecordedSccpMessageValidationError::InvalidPayload) => {
                    return Err(invalid_parameter("SCCP payload bytes could not be decoded"));
                }
                Err(crate::bridge::RecordedSccpMessageValidationError::InvalidContext) => {
                    return Err(invalid_parameter(
                        "SCCP outbound context must be an exact SORA-to-external lane with distinct nonzero destination-binding and route-configuration hashes",
                    ));
                }
                Err(crate::bridge::RecordedSccpMessageValidationError::NonSoraSource {
                    ..
                }) => {
                    return Err(invalid_parameter(
                        "SCCP message recording only accepts SORA-origin payloads; submit non-SORA source messages with a verified source-chain proof envelope",
                    ));
                }
                Err(crate::bridge::RecordedSccpMessageValidationError::TargetProfileMismatch {
                    target,
                    payload_target_domain,
                }) => {
                    return Err(invalid_parameter(format!(
                        "SCCP outbound payload target domain {payload_target_domain} does not match exact context profile `{}`",
                        target.profile_key()
                    )));
                }
                Err(crate::bridge::RecordedSccpMessageValidationError::HashRoleCollision) => {
                    return Err(invalid_parameter(
                        "SCCP outbound destination binding, route configuration, message id, and payload hash must be pairwise distinct",
                    ));
                }
                Err(crate::bridge::RecordedSccpMessageValidationError::RouteBinding { error }) => {
                    return Err(invalid_parameter(format!(
                        "SORA-origin SCCP outbound payload {error}"
                    )));
                }
            };
            let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &validated.payload;
            let settlement = validate_current_sccp_outbound_record_governance(
                validated.context,
                transfer,
                state_transaction,
            )?;
            let execution_policy = &settlement.sora_outbound_execution_policy;
            if execution_binding.contract_artifact_sha256
                != execution_policy.contract_artifact_sha256
                || !execution_policy.vk_ref.matches(
                    &execution_binding.vk_ref,
                    execution_binding.vk_version,
                    execution_binding.vk_commitment,
                )
                || execution_binding.gas_limit != execution_policy.gas_limit
                || execution_binding.gas_used > execution_binding.gas_limit
            {
                return Err(invariant_boxed(
                    "SCCP message recording proved execution does not match the enabled route's governed contract artifact, verification key, and gas policy"
                        .into(),
                ));
            }
            let key = validated.key.clone();
            if state_transaction
                .world
                .sccp_outbound_pending_messages
                .get(&key)
                .is_some()
                || state_transaction
                    .world
                    .sccp_outbound_message_locator
                    .get(&key.message_id)
                    .is_some()
            {
                return Err(invalid_parameter(
                    "SCCP outbound message has already been recorded",
                ));
            }
            let recorded_at_height = state_transaction._curr_block.height.get();
            let commitment_index = match crate::bridge::next_sccp_outbound_commitment_index(
                &state_transaction.world.sccp_outbound_message_index,
                recorded_at_height,
            ) {
                Ok(Some(index)) => index,
                Ok(None) => {
                    return Err(invalid_parameter(format!(
                        "SCCP outbound messages at block height {recorded_at_height} reached the fixed {}-message limit",
                        bridge_model::SCCP_OUTBOUND_MESSAGES_MAX_PER_BLOCK_V1
                    )));
                }
                Err(reason) => {
                    return Err(invariant_boxed(
                        format!(
                            "SCCP outbound commitment index is corrupt before insertion: {reason}"
                        )
                        .into(),
                    ));
                }
            };
            let record = validated
                .outbound_record(recorded_at_height, commitment_index)
                .ok_or_else(|| {
                    invariant_boxed(
                    "validated SCCP outbound message could not form its durable canonical record"
                        .into(),
                )
                })?;
            let index_key = bridge_model::SccpOutboundMessageIndexKeyV1::new(key, &record)
                .ok_or_else(|| {
                    invariant_boxed(
                        "validated SCCP outbound message could not form its ordered locator".into(),
                    )
                })?;
            let current_usage = *state_transaction.world.sccp_outbound_pending_usage.get();
            if !current_usage.is_structurally_valid() {
                return Err(invariant(
                    "SCCP pending outbound usage is structurally corrupt before insertion",
                ));
            }
            let next_usage = current_usage
                .checked_add_payload(record.payload_bytes.len())
                .ok_or_else(|| {
                    invariant("SCCP pending outbound usage overflow before insertion")
                })?;
            let limits = state_transaction.zk.sccp;
            if next_usage.message_count > limits.max_pending_outbound_messages.get()
                || next_usage.payload_bytes > limits.max_pending_outbound_payload_bytes.get()
            {
                return Err(invalid_parameter(format!(
                    "SCCP pending outbound capacity exceeded: requested messages={} bytes={}, configured maxima messages={} bytes={}",
                    next_usage.message_count,
                    next_usage.payload_bytes,
                    limits.max_pending_outbound_messages,
                    limits.max_pending_outbound_payload_bytes,
                )));
            }
            validate_sccp_outbound_transfer_and_lock(
                transfer,
                authority,
                &settlement,
                state_transaction,
            )?;
            state_transaction
                .world
                .sccp_outbound_pending_messages
                .insert(key, record);
            state_transaction
                .world
                .sccp_outbound_message_locator
                .insert(key.message_id, key);
            state_transaction
                .world
                .sccp_outbound_message_index
                .insert(index_key, ());
            *state_transaction
                .world
                .sccp_outbound_pending_usage
                .get_mut() = next_usage;
            Ok(())
        }
    }

    fn resolve_vk_commitment(
        attachment: &proof_model::ProofAttachment,
        envelope: Option<&ZkOpenVerifyEnvelope>,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<Option<[u8; 32]>, Error> {
        let id = &attachment.vk_ref;

        let Some(rec) = state_transaction.world.verifying_keys.get(id) else {
            return Err(invariant_boxed(
                "proof must reference a registered verifying key reference; inline verifying keys are not supported"
                    .into(),
            )
            .into());
        };
        if rec.status != ConfidentialStatus::Active {
            return Err(invariant("verifying key is not active"));
        }
        if rec.gas_schedule_id.is_none() {
            return Err(invariant("verifying key missing gas_schedule_id"));
        }
        let circuit_key = (rec.circuit_id.clone(), rec.version);
        match state_transaction
            .world
            .verifying_keys_by_circuit
            .get(&circuit_key)
        {
            Some(mapped) if mapped == id => {}
            _ => {
                return Err(invariant("verifying key circuit/version not active"));
            }
        }
        if let Some(env) = envelope {
            validate_open_verify_envelope_metadata("proof", attachment.backend.as_str(), env, rec)?;
        }

        Ok(Some(rec.commitment))
    }

    fn ensure_unique_proof(
        state_transaction: &StateTransaction<'_, '_>,
        pid: &ProofId,
    ) -> Result<(), Error> {
        if state_transaction.world.proofs.get(pid).is_some() {
            return Err(RepetitionError {
                instruction: InstructionType::Register,
                id: IdBox::Permission(Permission::new(
                    "Proof".into(),
                    iroha_primitives::json::Json::from(
                        format!("{}:{:x?}", &pid.backend, &pid.proof_hash[..4]).as_str(),
                    ),
                )),
            }
            .into());
        }
        Ok(())
    }

    fn verify_proof_backend(
        attachment: &proof_model::ProofAttachment,
        proof: &proof_model::ProofBox,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(bool, Duration), Error> {
        if core_zk::is_stark_fri_v1_backend(attachment.backend.as_str())
            && !state_transaction.zk.stark.enabled
        {
            return Err(invariant(
                "stark verification is disabled in node configuration",
            ));
        }

        let record = state_transaction
            .world
            .verifying_keys
            .get(&attachment.vk_ref)
            .cloned()
            .ok_or_else(|| invariant_boxed("verifying key not found".into()))?;
        let vk_box = record
            .key
            .clone()
            .ok_or_else(|| invariant_boxed("verifying key bytes missing".into()))?;
        let commitment = hash_vk(&vk_box);
        if record.commitment != commitment {
            return Err(invariant("verifying key commitment mismatch"));
        }
        if vk_box.backend != attachment.backend {
            return Err(invariant("verifying key backend mismatch"));
        }
        let report = core_zk::verify_backend_with_timing_checked(
            attachment.backend.as_str(),
            proof,
            Some(&vk_box),
            &state_transaction.zk,
        );
        Ok((report.ok, report.elapsed))
    }

    fn index_proof_tags(world: &mut WorldTransaction<'_, '_>, pid: &ProofId, proof_bytes: &[u8]) {
        let mut tags = zk1_list_tags(proof_bytes);
        if tags.is_empty() {
            return;
        }
        tags.sort_unstable();
        tags.dedup();
        world.proof_tags.insert(pid.clone(), tags.clone());
        for tag in tags {
            let tag_slice: &[u8] = &tag;
            let mut ids = world
                .proofs_by_tag
                .get(tag_slice)
                .cloned()
                .unwrap_or_default();
            if !ids.iter().any(|existing| existing == pid) {
                ids.push(pid.clone());
                ids.sort();
            }
            world.proofs_by_tag.insert(tag, ids);
        }
    }

    fn proof_retention_removals(
        mut items: Vec<(ProofId, u64)>,
        cap: usize,
        grace_blocks: u64,
        prune_batch: usize,
        current_height: u64,
    ) -> Vec<ProofId> {
        if items.is_empty() {
            return Vec::new();
        }
        items.sort_by_key(|(_, height)| *height);
        let retention_floor =
            (grace_blocks > 0).then(|| current_height.saturating_sub(grace_blocks));
        // Always keep at least this many newest entries even if they fall outside the grace window
        // so we do not prune the entire registry when all proofs are old.
        let min_keep = if cap == 0 {
            usize::try_from(grace_blocks).unwrap_or(usize::MAX)
        } else {
            let cap_u64 = u64::try_from(cap).unwrap_or(u64::MAX);
            let bounded = grace_blocks.min(cap_u64);
            usize::try_from(bounded).unwrap_or(usize::MAX)
        };

        let mut retained: Vec<(ProofId, u64)> = Vec::new();
        let mut stale: Vec<(ProofId, u64)> = Vec::new();

        for (id, height) in items {
            if let Some(floor) = retention_floor {
                if height < floor {
                    stale.push((id, height));
                } else {
                    retained.push((id, height));
                }
            } else {
                retained.push((id, height));
            }
        }

        if retained.len() < min_keep {
            let deficit = min_keep - retained.len();
            let keep_from_stale = stale.split_off(stale.len().saturating_sub(deficit));
            retained.extend(keep_from_stale);
        }
        retained.sort_by_key(|(_, height)| *height);

        let mut removals: Vec<ProofId> = stale.into_iter().map(|(id, _)| id).collect();

        if cap > 0 && retained.len() > cap {
            let overflow = retained.len() - cap;
            removals.extend(retained.into_iter().take(overflow).map(|(id, _)| id));
        }

        if prune_batch > 0 && removals.len() > prune_batch {
            removals.truncate(prune_batch);
        }

        removals
    }

    #[cfg(test)]
    mod retention_tests {
        use super::*;

        #[test]
        fn retention_prunes_entries_older_than_grace_window() {
            let backend = "halo2/ipa";
            let items: Vec<_> = (1u64..=4)
                .map(|height| {
                    let proof_height = u8::try_from(height).unwrap_or(u8::MAX);
                    (
                        ProofId {
                            backend: backend.into(),
                            proof_hash: [proof_height; 32],
                        },
                        height,
                    )
                })
                .collect();

            let removals = proof_retention_removals(items, 10, 2, 10, 9);
            assert_eq!(removals.len(), 2);
            let hashes: Vec<u8> = removals.iter().map(|id| id.proof_hash[0]).collect();
            assert!(hashes.contains(&1));
            assert!(hashes.contains(&2));
        }

        #[test]
        fn retention_respects_prune_batch_limit() {
            let backend = "halo2/ipa";
            let items: Vec<_> = (0u64..5)
                .map(|height| {
                    let proof_height = u8::try_from(height).unwrap_or(u8::MAX);
                    (
                        ProofId {
                            backend: backend.into(),
                            proof_hash: [proof_height; 32],
                        },
                        height,
                    )
                })
                .collect();

            let removals = proof_retention_removals(items, 1, 0, 2, 5);
            assert_eq!(removals.len(), 2);
            let hashes: Vec<u8> = removals.iter().map(|id| id.proof_hash[0]).collect();
            assert!(hashes.contains(&0));
            assert!(hashes.contains(&1));
        }

        #[test]
        fn retention_keeps_minimum_entries_when_all_are_stale() {
            let backend = "halo2/ipa";
            let items: Vec<_> = (1u64..=6)
                .map(|height| {
                    let proof_height = u8::try_from(height).unwrap_or(u8::MAX);
                    (
                        ProofId {
                            backend: backend.into(),
                            proof_hash: [proof_height; 32],
                        },
                        height,
                    )
                })
                .collect();

            // Everything is older than the grace window; we still keep the newest three
            // entries because grace_blocks acts as a floor when cap=0.
            let removals = proof_retention_removals(items, 0, 3, 10, 20);
            let hashes: Vec<u8> = removals.iter().map(|id| id.proof_hash[0]).collect();
            assert_eq!(hashes.len(), 3);
            assert!(hashes.contains(&1));
            assert!(hashes.contains(&2));
            assert!(hashes.contains(&3));
            assert!(!hashes.contains(&4));
            assert!(!hashes.contains(&5));
            assert!(!hashes.contains(&6));
        }
    }

    struct ProofPruneOutcome {
        backend: String,
        removed: Vec<ProofId>,
        remaining: u64,
    }

    fn prune_proof_entries(state_transaction: &mut StateTransaction<'_, '_>, removals: &[ProofId]) {
        for old_id in removals {
            if let Some(existing_tags) = state_transaction.world.proof_tags.get(old_id) {
                for tag in existing_tags {
                    let tag_slice: &[u8] = &tag[..];
                    let mut ids = state_transaction
                        .world
                        .proofs_by_tag
                        .get(tag_slice)
                        .cloned()
                        .unwrap_or_default();
                    ids.retain(|entry| entry != old_id);
                    if ids.is_empty() {
                        state_transaction.world.proofs_by_tag.remove(*tag);
                    } else {
                        state_transaction.world.proofs_by_tag.insert(*tag, ids);
                    }
                }
            }
            state_transaction.world.proof_tags.remove(old_id.clone());
            state_transaction.world.remove_proof_record(old_id);
        }
    }

    fn enforce_proof_history_cap(
        state_transaction: &mut StateTransaction<'_, '_>,
        backend: &str,
        cap: usize,
        grace_blocks: u64,
        prune_batch: usize,
        current_height: u64,
    ) -> Option<ProofPruneOutcome> {
        let items: Vec<(ProofId, u64)> = state_transaction
            .world
            .proofs
            .iter()
            .filter(|(id, _)| id.backend == backend)
            .map(|(id, rec)| (id.clone(), rec.verified_at_height.unwrap_or(0)))
            .collect();
        let removals =
            proof_retention_removals(items, cap, grace_blocks, prune_batch, current_height);

        if removals.is_empty() {
            return None;
        }

        iroha_logger::info!(
            backend,
            removed = removals.len(),
            cap,
            grace_blocks,
            prune_batch,
            "pruned proof registry entries for retention"
        );

        let removed = removals;
        prune_proof_entries(state_transaction, &removed);

        let remaining = state_transaction
            .world
            .proofs
            .iter()
            .filter(|(id, _)| id.backend == backend)
            .count() as u64;
        Some(ProofPruneOutcome {
            backend: backend.to_owned(),
            removed,
            remaining,
        })
    }

    fn enforce_bridge_history_cap(
        state_transaction: &mut StateTransaction<'_, '_>,
        backend: &str,
        cap: usize,
        grace_blocks: u64,
        prune_batch: usize,
        current_height: u64,
    ) -> Option<ProofPruneOutcome> {
        let items: Vec<(ProofId, u64)> = state_transaction
            .world
            .proofs
            .iter()
            .filter(|(id, rec)| id.backend == backend && rec.bridge.is_some())
            .map(|(id, rec)| (id.clone(), rec.verified_at_height.unwrap_or(0)))
            .collect();
        let removals =
            proof_retention_removals(items, cap, grace_blocks, prune_batch, current_height);
        if removals.is_empty() {
            return None;
        }

        iroha_logger::info!(
            backend,
            removed = removals.len(),
            cap,
            grace_blocks,
            prune_batch,
            "pruned bridge proof registry entries for retention"
        );

        let removed = removals;
        prune_proof_entries(state_transaction, &removed);

        let remaining = state_transaction
            .world
            .proofs
            .iter()
            .filter(|(id, rec)| id.backend == backend && rec.bridge.is_some())
            .count() as u64;
        Some(ProofPruneOutcome {
            backend: backend.to_owned(),
            removed,
            remaining,
        })
    }

    fn hash_bridge_proof(backend: &str, payload: &[u8]) -> [u8; 32] {
        core_zk::hash_proof(&proof_model::ProofBox::new(
            backend.to_owned(),
            payload.to_vec(),
        ))
    }

    fn find_overlapping_bridge_range(
        state_transaction: &StateTransaction<'_, '_>,
        backend: &str,
        new_range: &bridge_model::BridgeProofRange,
    ) -> Option<ProofId> {
        state_transaction.world.proofs.iter().find_map(|(id, rec)| {
            let bridge = rec.bridge.as_ref()?;
            if id.backend != backend {
                return None;
            }
            if ranges_overlap(&bridge.proof.range, new_range) {
                Some(id.clone())
            } else {
                None
            }
        })
    }

    fn ranges_overlap(
        a: &bridge_model::BridgeProofRange,
        b: &bridge_model::BridgeProofRange,
    ) -> bool {
        a.start_height <= b.end_height && b.start_height <= a.end_height
    }

    fn zk1_list_tags(bytes: &[u8]) -> Vec<[u8; 4]> {
        if bytes.len() < 8 {
            return Vec::new();
        }
        if &bytes[..4] != b"ZK1\0" {
            return Vec::new();
        }
        let mut pos = 4usize;
        let mut out = Vec::new();
        while pos + 8 <= bytes.len() {
            let mut tag = [0u8; 4];
            tag.copy_from_slice(&bytes[pos..pos + 4]);
            let len = u32::from_le_bytes([
                bytes[pos + 4],
                bytes[pos + 5],
                bytes[pos + 6],
                bytes[pos + 7],
            ]) as usize;
            pos += 8;
            if pos + len > bytes.len() {
                break;
            }
            out.push(tag);
            pos += len;
        }
        out
    }

    // --- ZK Asset policy & ledger ---

    fn enforce_vk_binding(
        binding: &ZkAssetVerifierBinding,
        attachment: &proof_model::ProofAttachment,
    ) -> Result<(), Error> {
        if attachment.backend.as_str() != binding.id.backend {
            return Err(invariant(
                "proof backend does not match asset verifying key",
            ));
        }
        if attachment.vk_ref != binding.id {
            return Err(invariant("verifying key reference mismatch"));
        }
        if let Some(commitment) = attachment.vk_commitment {
            if commitment != binding.commitment {
                return Err(invariant("verifying key commitment mismatch"));
            }
        }
        Ok(())
    }

    fn resolve_bound_asset_vk(
        context: &str,
        state_transaction: &StateTransaction<'_, '_>,
        binding: Option<&ZkAssetVerifierBinding>,
        attachment: &proof_model::ProofAttachment,
    ) -> Result<(proof_model::VerifyingKeyBox, VerifyingKeyRecord), Error> {
        let binding = binding.ok_or_else(|| {
            invariant_boxed(format!("{context} verifying key is not configured").into())
        })?;
        enforce_vk_binding(binding, attachment)?;
        let record = state_transaction
            .world
            .verifying_keys
            .get(&binding.id)
            .cloned()
            .ok_or_else(|| {
                missing_permission_error(
                    "VerifyingKeyMissing",
                    Json::from(format!("{}::{}", binding.id.backend, binding.id.name).as_str()),
                )
            })?;
        if record.status != ConfidentialStatus::Active {
            return Err(invariant("verifying key is not active"));
        }
        if record.commitment != binding.commitment {
            return Err(invariant("verifying key commitment mismatch"));
        }
        let vk_box = record
            .key
            .clone()
            .ok_or_else(|| invariant_boxed("verifying key bytes missing".into()))?;
        if vk_box.backend != attachment.backend {
            return Err(invariant("verifying key backend mismatch"));
        }
        Ok((vk_box, record))
    }

    #[derive(Clone)]
    struct PolicyMetadataContext {
        allow_shield: bool,
        allow_unshield: bool,
        vk_transfer: Option<proof_model::VerifyingKeyId>,
        vk_transfer_commitment: Option<[u8; 32]>,
        vk_unshield: Option<proof_model::VerifyingKeyId>,
        vk_unshield_commitment: Option<[u8; 32]>,
        vk_shield: Option<proof_model::VerifyingKeyId>,
        vk_shield_commitment: Option<[u8; 32]>,
    }

    fn metadata_context_from_state(state: Option<&ZkAssetState>) -> PolicyMetadataContext {
        state.map_or(
            PolicyMetadataContext {
                allow_shield: false,
                allow_unshield: false,
                vk_transfer: None,
                vk_transfer_commitment: None,
                vk_unshield: None,
                vk_unshield_commitment: None,
                vk_shield: None,
                vk_shield_commitment: None,
            },
            |st| PolicyMetadataContext {
                allow_shield: st.allow_shield,
                allow_unshield: st.allow_unshield,
                vk_transfer: st.vk_transfer.as_ref().map(|binding| binding.id.clone()),
                vk_transfer_commitment: st.vk_transfer.as_ref().map(|binding| binding.commitment),
                vk_unshield: st.vk_unshield.as_ref().map(|binding| binding.id.clone()),
                vk_unshield_commitment: st.vk_unshield.as_ref().map(|binding| binding.commitment),
                vk_shield: st.vk_shield.as_ref().map(|binding| binding.id.clone()),
                vk_shield_commitment: st.vk_shield.as_ref().map(|binding| binding.commitment),
            },
        )
    }

    fn persist_policy_metadata(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_def_id: &AssetDefinitionId,
        policy: &AssetConfidentialPolicy,
        context: &PolicyMetadataContext,
    ) -> Result<(), Error> {
        let mut policy_map = BTreeMap::new();
        policy_map.insert(
            "mode".into(),
            norito::json::native::Value::from(format!("{:?}", policy.mode())),
        );
        policy_map.insert(
            "allow_shield".into(),
            norito::json::native::Value::from(context.allow_shield),
        );
        policy_map.insert(
            "allow_unshield".into(),
            norito::json::native::Value::from(context.allow_unshield),
        );
        let vk_to_value = |vk: Option<proof_model::VerifyingKeyId>| -> norito::json::native::Value {
            vk.map_or(norito::json::native::Value::Null, |id| {
                norito::json::native::Value::from(format!("{}::{}", id.backend, id.name))
            })
        };
        policy_map.insert(
            "vk_transfer".into(),
            vk_to_value(context.vk_transfer.clone()),
        );
        policy_map.insert(
            "vk_transfer_commitment".into(),
            context
                .vk_transfer_commitment
                .map_or(norito::json::native::Value::Null, |commitment| {
                    norito::json::native::Value::from(hex::encode(commitment))
                }),
        );
        policy_map.insert(
            "vk_unshield".into(),
            vk_to_value(context.vk_unshield.clone()),
        );
        policy_map.insert(
            "vk_unshield_commitment".into(),
            context
                .vk_unshield_commitment
                .map_or(norito::json::native::Value::Null, |commitment| {
                    norito::json::native::Value::from(hex::encode(commitment))
                }),
        );
        policy_map.insert("vk_shield".into(), vk_to_value(context.vk_shield.clone()));
        policy_map.insert(
            "vk_shield_commitment".into(),
            context
                .vk_shield_commitment
                .map_or(norito::json::native::Value::Null, |commitment| {
                    norito::json::native::Value::from(hex::encode(commitment))
                }),
        );

        let pending_value =
            policy
                .pending_transition()
                .map_or(norito::json::native::Value::Null, |pending| {
                    let mut pending_map = BTreeMap::new();
                    pending_map.insert(
                        "new_mode".into(),
                        norito::json::native::Value::from(format!("{:?}", pending.new_mode())),
                    );
                    pending_map.insert(
                        "effective_height".into(),
                        norito::json::native::Value::from(pending.effective_height()),
                    );
                    pending_map.insert(
                        "previous_mode".into(),
                        norito::json::native::Value::from(format!("{:?}", pending.previous_mode())),
                    );
                    pending_map.insert(
                        "transition_id".into(),
                        norito::json::native::Value::from(hex::encode(
                            pending.transition_id().as_ref(),
                        )),
                    );
                    if let Some(window) = pending.conversion_window() {
                        pending_map.insert(
                            "conversion_window".into(),
                            norito::json::native::Value::from(*window),
                        );
                    }
                    norito::json::native::Value::Object(pending_map)
                });
        policy_map.insert("pending_transition".into(), pending_value);

        let features_digest_hex = hex::encode(policy.features_digest().as_ref());
        policy_map.insert(
            "features_digest".into(),
            norito::json::native::Value::from(features_digest_hex),
        );

        let policy_json =
            iroha_primitives::json::Json::from(norito::json::native::Value::Object(policy_map));
        let key: Name = "zk.policy".parse().unwrap();
        record_asset_definition_metadata(state_transaction, asset_def_id, key, policy_json)
    }

    pub(crate) fn apply_policy_if_due(
        state_transaction: &mut StateTransaction<'_, '_>,
        asset_def_id: &AssetDefinitionId,
    ) -> Result<AssetConfidentialPolicy, Error> {
        let block_height = state_transaction.block_height();
        let mut changed = false;
        let current_policy = {
            let asset_definition = state_transaction
                .world
                .asset_definition(asset_def_id)
                .map_err(Error::from)?;
            *asset_definition.confidential_policy()
        };
        let mut working_policy = current_policy;
        let mut aborted = false;
        let pending_transition = working_policy.pending_transition;
        if let Some(transition) = pending_transition {
            if block_height >= transition.effective_height()
                && transition.new_mode() == ConfidentialPolicyMode::ShieldedOnly
            {
                let transparent_total = state_transaction
                    .world
                    .asset_total_amount(asset_def_id)
                    .map_err(Error::from)?;
                if transparent_total > Quantity::zero() {
                    aborted = true;
                    working_policy.pending_transition = None;
                    working_policy.mode = transition.previous_mode();
                    iroha_logger::warn!(
                        asset = %asset_def_id,
                        total = %transparent_total,
                        "aborting confidential policy transition: non-zero transparent supply"
                    );
                }
            }
        }
        let (candidate_policy, did_change) = if aborted {
            let changed_flag = working_policy != current_policy;
            (working_policy, changed_flag)
        } else {
            working_policy.apply_if_due(block_height)
        };

        let applied_policy = if did_change {
            {
                let asset_definition = state_transaction
                    .world
                    .asset_definition_mut(asset_def_id)
                    .map_err(Error::from)?;
                asset_definition.set_confidential_policy(candidate_policy);
            }
            changed = true;
            candidate_policy
        } else {
            current_policy
        };

        if changed {
            let context =
                metadata_context_from_state(state_transaction.world.zk_assets.get(asset_def_id));
            persist_policy_metadata(state_transaction, asset_def_id, &applied_policy, &context)?;
        }
        Ok(applied_policy)
    }

    struct PolicyTransitionValidation {
        current_mode: ConfidentialPolicyMode,
        new_mode: ConfidentialPolicyMode,
        commitments_empty: bool,
        block_height: u64,
        effective_height: u64,
        delay_blocks: u64,
        window_blocks: u64,
        requested_window: Option<u64>,
    }

    fn validate_policy_transition(args: &PolicyTransitionValidation) -> Result<(), Error> {
        ensure_mode_change(args)?;
        let lead_time = ensure_effective_height(args)?;
        let window_for_shield = ensure_notice_window(args, lead_time)?;
        ensure_transition_allowed(args, window_for_shield)
    }

    fn ensure_mode_change(args: &PolicyTransitionValidation) -> Result<(), Error> {
        if args.new_mode == args.current_mode {
            Err(invalid_parameter(
                "confidential policy transition keeps the same mode",
            ))
        } else {
            Ok(())
        }
    }

    fn ensure_effective_height(args: &PolicyTransitionValidation) -> Result<u64, Error> {
        if args.effective_height <= args.block_height {
            return Err(invalid_parameter("effective height must be in the future"));
        }
        let lead_time = args.effective_height.saturating_sub(args.block_height);
        if lead_time < args.delay_blocks {
            return Err(invalid_parameter(format!(
                "effective height must be at least {delay_blocks} blocks ahead",
                delay_blocks = args.delay_blocks,
            )));
        }
        Ok(lead_time)
    }

    fn ensure_notice_window(
        args: &PolicyTransitionValidation,
        lead_time: u64,
    ) -> Result<Option<u64>, Error> {
        if matches!(
            args.new_mode,
            ConfidentialPolicyMode::ShieldedOnly | ConfidentialPolicyMode::TransparentOnly
        ) && args.window_blocks > 0
            && lead_time < args.window_blocks
        {
            return Err(invalid_parameter(format!(
                "confidential policy transition must provide at least {window_blocks} blocks of notice",
                window_blocks = args.window_blocks,
            )));
        }

        if args.new_mode == ConfidentialPolicyMode::ShieldedOnly {
            let window = args.requested_window.ok_or_else(|| {
                invalid_parameter(
                    "conversion window is required when transitioning to ShieldedOnly",
                )
            })?;
            if window == 0 {
                return Err(invalid_parameter(
                    "conversion window must be greater than zero",
                ));
            }
            if window < args.window_blocks {
                return Err(invalid_parameter(format!(
                    "conversion window must be at least {window_blocks} blocks",
                    window_blocks = args.window_blocks,
                )));
            }
            if window > lead_time {
                return Err(invalid_parameter(
                    "conversion window cannot exceed lead time before effective height",
                ));
            }
            Ok(Some(window))
        } else {
            if args.requested_window.is_some() {
                return Err(invalid_parameter(
                    "conversion window is only supported for ShieldedOnly transitions",
                ));
            }
            Ok(None)
        }
    }

    fn ensure_transition_allowed(
        args: &PolicyTransitionValidation,
        window_for_shield: Option<u64>,
    ) -> Result<(), Error> {
        match (args.current_mode, args.new_mode) {
            (ConfidentialPolicyMode::TransparentOnly, ConfidentialPolicyMode::Convertible) => {
                Ok(())
            }
            (ConfidentialPolicyMode::TransparentOnly, ConfidentialPolicyMode::ShieldedOnly) => {
                let _ = window_for_shield;
                Ok(())
            }
            (ConfidentialPolicyMode::Convertible, ConfidentialPolicyMode::ShieldedOnly)
            | (ConfidentialPolicyMode::ShieldedOnly, ConfidentialPolicyMode::Convertible) => Ok(()),
            (
                ConfidentialPolicyMode::Convertible | ConfidentialPolicyMode::ShieldedOnly,
                ConfidentialPolicyMode::TransparentOnly,
            ) => {
                if args.commitments_empty {
                    Ok(())
                } else {
                    Err(invariant_boxed(
                        "cannot transition to TransparentOnly while shielded commitments exist"
                            .into(),
                    ))
                }
            }
            _ => Err(invalid_parameter(
                "unsupported confidential policy transition",
            )),
        }
    }

    impl Execute for zk::RegisterZkAsset {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_def_id = self.asset().clone();
            let asset_definition_owner = state_transaction
                .world
                .asset_definition(&asset_def_id)
                .map_err(Error::from)?
                .owned_by()
                .clone();
            let required: Permission = CanModifyAssetDefinitionMetadata {
                asset_definition: asset_def_id.clone(),
            }
            .into();
            if &asset_definition_owner != authority
                && !has_exact_permission(&state_transaction.world, authority, &required)
            {
                return Err(invariant_boxed(
                    "not permitted: asset-definition owner or exact CanModifyAssetDefinitionMetadata grant required"
                        .into(),
                ));
            }
            // Derive canonical confidential policy for asset definition.
            let policy_mode = match self.mode() {
                iroha_data_model::isi::zk::ZkAssetMode::ZkNative => {
                    ConfidentialPolicyMode::ShieldedOnly
                }
                iroha_data_model::isi::zk::ZkAssetMode::Hybrid => {
                    if !*self.allow_shield() && !*self.allow_unshield() {
                        ConfidentialPolicyMode::TransparentOnly
                    } else {
                        ConfidentialPolicyMode::Convertible
                    }
                }
            };
            let resolve_binding = |vk: &Option<proof_model::VerifyingKeyId>| -> Result<
                Option<ZkAssetVerifierBinding>,
                Error,
            > {
                let Some(id) = vk.clone() else {
                    return Ok(None);
                };
                let Some(rec) = state_transaction.world.verifying_keys.get(&id) else {
                    return Err(missing_permission_error(
                        "VerifyingKeyMissing",
                        Json::from(format!("{}::{}", id.backend, id.name).as_str()),
                    ));
                };
                if rec.status != iroha_data_model::confidential::ConfidentialStatus::Active {
                    return Err(invariant("verifying key is not active"));
                }
                Ok(Some(ZkAssetVerifierBinding {
                    id,
                    commitment: rec.commitment,
                }))
            };

            let vk_transfer_binding = resolve_binding(self.vk_transfer())?;
            let vk_unshield_binding = resolve_binding(self.vk_unshield())?;
            let vk_shield_binding = resolve_binding(self.vk_shield())?;
            if let Some(binding) = vk_transfer_binding.as_ref() {
                let record = state_transaction
                    .world
                    .verifying_keys
                    .get(&binding.id)
                    .expect("binding was resolved from the verifying-key registry");
                if !confidential_v2::is_confidential_transfer_v2_circuit_id(&record.circuit_id) {
                    return Err(invariant(
                        "vk_transfer must name the confidential-transfer-v2 circuit",
                    ));
                }
                let vk_box = record
                    .key
                    .as_ref()
                    .ok_or_else(|| invariant("vk_transfer verifying key bytes are missing"))?;
                confidential_v2::ensure_confidential_transfer_v2_canonical_vk_box(vk_box).map_err(
                    |err| {
                        invariant_boxed(format!("invalid vk_transfer verifying key: {err}").into())
                    },
                )?;
            }
            if let Some(binding) = vk_unshield_binding.as_ref() {
                let record = state_transaction
                    .world
                    .verifying_keys
                    .get(&binding.id)
                    .expect("binding was resolved from the verifying-key registry");
                let is_v2 =
                    confidential_v2::is_confidential_unshield_v2_circuit_id(&record.circuit_id);
                let is_v3 =
                    confidential_v2::is_confidential_unshield_v3_circuit_id(&record.circuit_id);
                if !is_v2 && !is_v3 {
                    return Err(invariant_boxed(
                        "vk_unshield must name a confidential-unshield-v2 or confidential-unshield-v3 circuit"
                            .into(),
                    ));
                }
                let vk_box = record
                    .key
                    .as_ref()
                    .ok_or_else(|| invariant("vk_unshield verifying key bytes are missing"))?;
                let result = if is_v2 {
                    confidential_v2::ensure_confidential_unshield_v2_canonical_vk_box(vk_box)
                } else {
                    confidential_v2::ensure_confidential_unshield_v3_canonical_vk_box(vk_box)
                };
                result.map_err(|err| {
                    invariant_boxed(format!("invalid vk_unshield verifying key: {err}").into())
                })?;
            }

            let mut vk_fingerprints: Vec<String> = [
                self.vk_transfer().clone(),
                self.vk_unshield().clone(),
                self.vk_shield().clone(),
            ]
            .into_iter()
            .flatten()
            .map(|vk| format!("{}::{}", vk.backend, vk.name))
            .collect();
            vk_fingerprints.sort();
            let vk_set_hash = if vk_fingerprints.is_empty() {
                None
            } else {
                let joined = vk_fingerprints.join("|");
                Some(iroha_crypto::Hash::new(joined.as_bytes()))
            };
            let policy_struct = AssetConfidentialPolicy {
                mode: policy_mode,
                vk_set_hash,
                poseidon_params_id: state_transaction.zk.poseidon_params_id,
                pedersen_params_id: state_transaction.zk.pedersen_params_id,
                pending_transition: None,
            };
            {
                let asset_definition = state_transaction
                    .world
                    .asset_definition_mut(&asset_def_id)
                    .map_err(Error::from)?;
                asset_definition.set_confidential_policy(policy_struct);
            }
            let metadata_context = PolicyMetadataContext {
                allow_shield: *self.allow_shield(),
                allow_unshield: *self.allow_unshield(),
                vk_transfer: self.vk_transfer().clone(),
                vk_transfer_commitment: vk_transfer_binding
                    .as_ref()
                    .map(|binding| binding.commitment),
                vk_unshield: self.vk_unshield().clone(),
                vk_unshield_commitment: vk_unshield_binding
                    .as_ref()
                    .map(|binding| binding.commitment),
                vk_shield: self.vk_shield().clone(),
                vk_shield_commitment: vk_shield_binding.as_ref().map(|binding| binding.commitment),
            };
            persist_policy_metadata(
                state_transaction,
                &asset_def_id,
                &policy_struct,
                &metadata_context,
            )?;
            // Persist/Update internal ZK policy state
            let mut st = state_transaction
                .world
                .zk_assets
                .get(&asset_def_id)
                .cloned()
                .unwrap_or_default();
            st.mode = *self.mode();
            st.allow_shield = *self.allow_shield();
            st.allow_unshield = *self.allow_unshield();
            st.vk_transfer = vk_transfer_binding;
            st.vk_unshield = vk_unshield_binding;
            st.vk_shield = vk_shield_binding;
            store_zk_asset_state(state_transaction, &asset_def_id, st);
            Ok(())
        }
    }

    impl Execute for zk::ScheduleConfidentialPolicyTransition {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_def_id = self.asset().clone();
            let mut policy = apply_policy_if_due(state_transaction, &asset_def_id)?;
            if policy.pending_transition().is_some() {
                return Err(invariant(
                    "confidential policy transition already scheduled",
                ));
            }
            let st = state_transaction
                .world
                .zk_assets
                .get(&asset_def_id)
                .ok_or_else(|| invariant("asset has no confidential state"))?;
            let commitments_empty = st.commitments.is_empty();
            let context = metadata_context_from_state(Some(st));
            let validation = PolicyTransitionValidation {
                current_mode: policy.mode(),
                new_mode: *self.new_mode(),
                commitments_empty,
                block_height: state_transaction.block_height(),
                effective_height: *self.effective_height(),
                delay_blocks: state_transaction.zk.policy_transition_delay_blocks,
                window_blocks: state_transaction.zk.policy_transition_window_blocks,
                requested_window: *self.conversion_window(),
            };
            validate_policy_transition(&validation)?;
            let transition = ConfidentialPolicyTransition {
                new_mode: *self.new_mode(),
                effective_height: *self.effective_height(),
                previous_mode: policy.mode(),
                transition_id: *self.transition_id(),
                conversion_window: *self.conversion_window(),
            };
            policy.pending_transition = Some(transition);
            {
                let asset_definition = state_transaction
                    .world
                    .asset_definition_mut(&asset_def_id)
                    .map_err(Error::from)?;
                asset_definition.set_confidential_policy(policy);
            }
            persist_policy_metadata(state_transaction, &asset_def_id, &policy, &context)?;
            Ok(())
        }
    }

    impl Execute for zk::CancelConfidentialPolicyTransition {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let asset_def_id = self.asset().clone();
            let mut policy = apply_policy_if_due(state_transaction, &asset_def_id)?;
            let context =
                metadata_context_from_state(state_transaction.world.zk_assets.get(&asset_def_id));
            let pending = policy
                .pending_transition()
                .ok_or_else(|| invariant("no confidential policy transition scheduled"))?;
            if pending.transition_id() != self.transition_id() {
                return Err(invalid_parameter(
                    "transition id does not match pending transition",
                ));
            }
            policy.pending_transition = None;
            {
                let asset_definition = state_transaction
                    .world
                    .asset_definition_mut(&asset_def_id)
                    .map_err(Error::from)?;
                asset_definition.set_confidential_policy(policy);
            }
            persist_policy_metadata(state_transaction, &asset_def_id, &policy, &context)?;
            Ok(())
        }
    }

    pub(crate) fn privacy_public_asset_id(
        state_transaction: &StateTransaction<'_, '_>,
        asset_def_id: &AssetDefinitionId,
        account_id: &AccountId,
    ) -> Result<AssetId, Error> {
        let asset_definition = state_transaction
            .world
            .asset_definition(asset_def_id)
            .map_err(Error::from)?;
        let scope = match asset_definition.balance_scope_policy() {
            AssetBalancePolicy::Global => AssetBalanceScope::Global,
            AssetBalancePolicy::DataspaceRestricted => {
                let route_dataspace = state_transaction
                    .current_dataspace_id
                    .or(state_transaction.world.current_dataspace_id);
                let dataspace = if let Some(dataspace) = route_dataspace
                    .filter(|dataspace| *dataspace != DataSpaceId::UNIVERSAL)
                {
                    Some(dataspace)
                } else if let Some(dataspace) =
                    asset_definition_declared_home_dataspace_id(state_transaction, &asset_definition)
                {
                    Some(dataspace)
                } else {
                    asset_isi::unique_account_dataspace_hint(
                        state_transaction,
                        account_id,
                    )?
                }
                .ok_or_else(|| {
                    invariant_boxed(
                        "dataspace-restricted shield requires a non-universal execution dataspace or a single account dataspace binding"
                            .into(),
                    )
                })?;
                AssetBalanceScope::Dataspace(dataspace)
            }
        };
        let asset_id = AssetId::with_scope(asset_def_id.clone(), account_id.clone(), scope);
        state_transaction
            .world
            .resolve_asset_id_for_current_scope(&asset_id)
    }

    fn asset_definition_declared_home_dataspace_id(
        state_transaction: &StateTransaction<'_, '_>,
        asset_definition: &iroha_data_model::asset::AssetDefinition,
    ) -> Option<DataSpaceId> {
        let dataspace_alias = state_transaction
            .world
            .asset_definition_alias_bindings
            .get(asset_definition.id())
            .map(|binding| binding.alias.dataspace_segment().to_owned())
            .or_else(|| {
                asset_definition
                    .alias()
                    .as_ref()
                    .map(|alias| alias.dataspace_segment().to_owned())
            })
            .or_else(|| {
                asset_definition
                    .id()
                    .try_domain()
                    .map(|domain| domain.dataspace().as_ref().to_owned())
            })?;

        if dataspace_alias.eq_ignore_ascii_case("universal") {
            return None;
        }

        state_transaction
            .nexus
            .dataspace_catalog
            .by_alias(&dataspace_alias)
            .or_else(|| {
                state_transaction
                    .world
                    .dataspace_catalog
                    .by_alias(&dataspace_alias)
            })
            .map(|entry| entry.id)
            .filter(|dataspace| *dataspace != DataSpaceId::UNIVERSAL)
    }

    impl Execute for zk::Shield {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            // Debit public balance by burning, then append a note commitment to shielded ledger.
            // Policy: ZkNative always ok; Hybrid requires allow_shield.
            let def_id = self.asset().clone();
            validate_asset_quantity(state_transaction, &def_id, self.amount())?;
            let policy_mode = apply_policy_if_due(state_transaction, &def_id)?.mode();
            match policy_mode {
                ConfidentialPolicyMode::TransparentOnly => {
                    return Err(invariant("shield not permitted by policy"));
                }
                ConfidentialPolicyMode::Convertible => {
                    if let Some(st) = state_transaction.world.zk_assets.get(&def_id) {
                        if !st.allow_shield {
                            return Err(invariant("shield not permitted by policy"));
                        }
                    } else {
                        return Err(invariant("shield not permitted by policy"));
                    }
                }
                ConfidentialPolicyMode::ShieldedOnly => {}
            }
            let asset_id = privacy_public_asset_id(state_transaction, &def_id, self.from())?;
            self.enc_payload()
                .validate()
                .map_err(|err| invalid_parameter(err.to_string()))?;
            let burn = Burn::asset_quantity(self.amount().clone(), asset_id);
            burn.execute(authority, state_transaction)?;
            state_transaction.register_commitments(1)?;
            // Append commitment and update root; emit audit metadata with roots and commitment.
            let mut st = state_transaction
                .world
                .zk_assets
                .get(&def_id)
                .cloned()
                .unwrap_or_default();
            let root_before = st.root_history.last().copied();
            let root_before_hex = root_before.map_or_else(|| hex::encode([0u8; 32]), hex::encode);
            #[cfg(feature = "telemetry")]
            let root_history_before = st.root_history.len();
            let new_root = push_confidential_commitment_for_asset(
                &mut st,
                *self.note_commitment(),
                state_transaction,
            )?;
            let frontier_update = st.record_frontier_checkpoint(
                state_transaction.block_height(),
                state_transaction.zk.tree_frontier_checkpoint_interval,
                state_transaction.zk.reorg_depth_bound,
            );
            #[cfg(feature = "telemetry")]
            let frontier_evictions = frontier_update.evicted;
            #[cfg(not(feature = "telemetry"))]
            let _ = frontier_update;
            let root_after_hex = hex::encode(new_root);
            #[cfg(feature = "telemetry")]
            let telemetry_stats = {
                let root_evictions =
                    root_evictions_since(root_history_before, 1, st.root_history.len());
                st.telemetry_stats(root_evictions, frontier_evictions)
            };
            store_zk_asset_state(state_transaction, &def_id, st);
            #[cfg(feature = "telemetry")]
            state_transaction
                .telemetry
                .record_confidential_tree_stats(&def_id, telemetry_stats);
            // Emit audit metadata pulse under `zk.shield.last`
            let key: Name = "zk.shield.last".parse().unwrap();
            let mut last_map = BTreeMap::new();
            last_map.insert(
                "commitment".into(),
                norito::json::native::Value::from(hex::encode(self.note_commitment())),
            );
            last_map.insert(
                "root_before".into(),
                norito::json::native::Value::from(root_before_hex),
            );
            last_map.insert(
                "root_after".into(),
                norito::json::native::Value::from(root_after_hex),
            );
            let summary =
                iroha_primitives::json::Json::from(norito::json::native::Value::Object(last_map));
            record_asset_definition_metadata(state_transaction, &def_id, key, summary)?;
            let call_hash = transaction_call_hash(state_transaction);
            state_transaction
                .world
                .emit_events(Some(DataEvent::Confidential(ConfidentialEvent::Shielded(
                    ConfidentialShielded {
                        asset_definition: def_id,
                        account: self.from().clone(),
                        commitment: *self.note_commitment(),
                        root_before,
                        root_after: new_root,
                        call_hash,
                    },
                ))));
            Ok(())
        }
    }

    impl Execute for zk::ZkTransfer {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            // Consume nullifiers and append outputs in shielded ledger; no public balance change here.
            // Emit a metadata pulse for observability under a reserved transient key.
            let asset_def_id = self.asset().clone();
            let mut st = state_transaction
                .world
                .zk_assets
                .get(&asset_def_id)
                .cloned()
                .unwrap_or_default();
            state_transaction.register_nullifiers(self.inputs().len())?;
            state_transaction.register_commitments(self.outputs().len())?;
            let attachment = self.proof();
            if attachment.backend != attachment.proof.backend {
                return Err(invariant("proof backend mismatch"));
            }
            let policy_mode = apply_policy_if_due(state_transaction, &asset_def_id)?.mode();
            if matches!(policy_mode, ConfidentialPolicyMode::TransparentOnly) {
                return Err(invariant("transfer not permitted by policy"));
            }
            // Reject both previously spent nullifiers and repeated inputs within this transfer.
            let mut seen_nullifiers = std::collections::BTreeSet::new();
            for &nullifier in self.inputs() {
                if !seen_nullifiers.insert(nullifier) || st.nullifiers.contains(&nullifier) {
                    return Err(invariant("duplicate nullifier"));
                }
            }
            let root_hint = (*self.root_hint())
                .ok_or_else(|| invariant("confidential transfer requires root_hint"))?;
            if !st.root_history.iter().any(|root| root == &root_hint) {
                return Err(invariant("stale or unknown Merkle root"));
            }
            let (vk_box, vk_record) = resolve_bound_asset_vk(
                "confidential transfer",
                state_transaction,
                st.vk_transfer.as_ref(),
                attachment,
            )?;
            validate_confidential_transfer_v2_public_inputs(
                &self,
                attachment,
                state_transaction,
                &vk_record,
            )?;
            protect_anonymous_escrow_commitments_from_generic_transfer(
                &self,
                attachment,
                state_transaction,
                &vk_record,
            )?;
            let proof_len = attachment.proof.bytes.len();
            enforce_vk_max_proof_bytes("transfer", &vk_record, proof_len)?;
            state_transaction.register_confidential_proof(proof_len)?;
            let report = core_zk::verify_backend_with_timing_checked(
                attachment.backend.as_str(),
                &attachment.proof,
                Some(&vk_box),
                &state_transaction.zk,
            );
            if !report.ok {
                if state_transaction.trust_committed_execution_results {
                    iroha_logger::warn!(
                        backend = attachment.backend.as_str(),
                        proof_len,
                        "replay rejected committed ZK transfer result after local proof verifier rejection"
                    );
                }
                return Err(invariant("invalid transfer proof"));
            }
            for &nullifier in self.inputs() {
                st.nullifiers.insert(nullifier);
            }
            let root_before = st.root_history.last().copied();
            let root_before_hex = root_before.map_or_else(|| hex::encode([0u8; 32]), hex::encode);
            let mut outputs_sorted = self.outputs().clone();
            // Enforce deterministic output ordering to keep the shielded tree consistent
            // across peers regardless of transaction construction order.
            outputs_sorted.sort_unstable();
            #[cfg(feature = "telemetry")]
            let root_history_before = st.root_history.len();
            #[cfg(feature = "telemetry")]
            let appended_outputs = outputs_sorted.len();
            for &commitment in &outputs_sorted {
                let _ =
                    push_confidential_commitment_for_asset(&mut st, commitment, state_transaction)?;
            }
            let frontier_update = st.record_frontier_checkpoint(
                state_transaction.block_height(),
                state_transaction.zk.tree_frontier_checkpoint_interval,
                state_transaction.zk.reorg_depth_bound,
            );
            #[cfg(feature = "telemetry")]
            let frontier_evictions = frontier_update.evicted;
            #[cfg(not(feature = "telemetry"))]
            let _ = frontier_update;
            let root_after = st.root_history.last().copied().unwrap_or([0u8; 32]);
            let root_after_hex = hex::encode(root_after);
            #[cfg(feature = "telemetry")]
            let telemetry_stats = {
                let root_evictions = root_evictions_since(
                    root_history_before,
                    appended_outputs,
                    st.root_history.len(),
                );
                st.telemetry_stats(root_evictions, frontier_evictions)
            };
            let key: Name = "zk.transfer.last".parse().unwrap();
            // Include envelope/proof hash for auditability
            let (proof_hash, proof_hash_hex, call_hash_hex, env_hash_hex) =
                proof_audit_hashes(self.proof(), state_transaction);
            let mut summary_map = norito::json::native::Map::new();
            summary_map.insert(
                "inputs".into(),
                norito::json::native::Value::from(self.inputs().len() as u64),
            );
            summary_map.insert(
                "outputs".into(),
                norito::json::native::Value::from(outputs_sorted.len() as u64),
            );
            summary_map.insert(
                "proof_hash".into(),
                norito::json::native::Value::from(proof_hash_hex),
            );
            summary_map.insert(
                "envelope_hash".into(),
                norito::json::native::Value::from(env_hash_hex),
            );
            summary_map.insert(
                "call_hash".into(),
                norito::json::native::Value::from(call_hash_hex),
            );
            summary_map.insert(
                "root_before".into(),
                norito::json::native::Value::from(root_before_hex),
            );
            summary_map.insert(
                "root_after".into(),
                norito::json::native::Value::from(root_after_hex),
            );
            let outputs_value = outputs_sorted
                .iter()
                .map(|commitment| norito::json::native::Value::from(hex::encode(commitment)))
                .collect();
            summary_map.insert(
                "outputs_commitments".into(),
                norito::json::native::Value::Array(outputs_value),
            );
            let summary = iroha_primitives::json::Json::from(norito::json::native::Value::Object(
                summary_map,
            ));
            record_asset_definition_metadata(state_transaction, &asset_def_id, key, summary)?;
            // Write back updated ZK state
            store_zk_asset_state(state_transaction, &asset_def_id, st);
            #[cfg(feature = "telemetry")]
            state_transaction
                .telemetry
                .record_confidential_tree_stats(&asset_def_id, telemetry_stats);
            let call_hash = transaction_call_hash(state_transaction);
            state_transaction
                .world
                .emit_events(Some(DataEvent::Confidential(
                    ConfidentialEvent::Transferred(ConfidentialTransferred {
                        asset_definition: asset_def_id,
                        nullifiers: self.inputs().clone(),
                        outputs: outputs_sorted,
                        root_before,
                        root_after,
                        proof_hash,
                        envelope_hash: self.proof().envelope_hash,
                        call_hash,
                    }),
                )));
            Ok(())
        }
    }

    impl Execute for zk::Unshield {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            // Consume nullifiers and credit public balance by minting.
            let proof_public_amount =
                quantity_to_u128_proof_scalar(self.public_amount(), "unshield public amount")?;
            validate_asset_quantity(state_transaction, self.asset(), self.public_amount())?;
            let asset_id = AssetId::of(self.asset().clone(), self.to().clone());
            let def_id = self.asset().clone();
            let policy_mode = apply_policy_if_due(state_transaction, &def_id)?.mode();
            match policy_mode {
                ConfidentialPolicyMode::TransparentOnly | ConfidentialPolicyMode::ShieldedOnly => {
                    return Err(invariant("unshield not permitted by policy"));
                }
                ConfidentialPolicyMode::Convertible => {
                    if let Some(st) = state_transaction.world.zk_assets.get(&def_id) {
                        if !st.allow_unshield {
                            return Err(invariant("unshield not permitted by policy"));
                        }
                    } else {
                        return Err(invariant("unshield not permitted by policy"));
                    }
                }
            }
            let mut st = state_transaction
                .world
                .zk_assets
                .get(&def_id)
                .cloned()
                .unwrap_or_default();
            state_transaction.register_nullifiers(self.inputs().len())?;
            state_transaction.register_commitments(self.outputs().len())?;
            let attachment = self.proof();
            if attachment.backend != attachment.proof.backend {
                return Err(invariant("proof backend mismatch"));
            }
            let root_hint = (*self.root_hint())
                .ok_or_else(|| invariant("confidential unshield requires root_hint"))?;
            if !st.root_history.iter().any(|root| root == &root_hint) {
                return Err(invariant("stale or unknown Merkle root"));
            }
            let (vk_box, vk_record) = resolve_bound_asset_vk(
                "confidential unshield",
                state_transaction,
                st.vk_unshield.as_ref(),
                attachment,
            )?;
            validate_confidential_unshield_public_inputs(
                &self,
                proof_public_amount,
                attachment,
                state_transaction,
                &vk_record,
            )?;
            let proof_len = attachment.proof.bytes.len();
            enforce_vk_max_proof_bytes("unshield", &vk_record, proof_len)?;
            state_transaction.register_confidential_proof(proof_len)?;
            let report = core_zk::verify_backend_with_timing_checked(
                attachment.backend.as_str(),
                &attachment.proof,
                Some(&vk_box),
                &state_transaction.zk,
            );
            if !report.ok {
                return Err(invariant("invalid unshield proof"));
            }
            for &nullifier in self.inputs() {
                if !st.nullifiers.insert(nullifier) {
                    return Err(invariant("duplicate nullifier"));
                }
            }
            let root_before = st.root_history.last().copied();
            let mut outputs_sorted = self.outputs().clone();
            outputs_sorted.sort_unstable();
            for &commitment in &outputs_sorted {
                let _ =
                    push_confidential_commitment_for_asset(&mut st, commitment, state_transaction)?;
            }
            let _frontier_update = st.record_frontier_checkpoint(
                state_transaction.block_height(),
                state_transaction.zk.tree_frontier_checkpoint_interval,
                state_transaction.zk.reorg_depth_bound,
            );
            let mint = Mint::asset_quantity(self.public_amount().clone(), asset_id);
            mint.execute(authority, state_transaction)?;
            // Emit an audit pulse with latest unshield info, including proof hash
            let key: Name = "zk.unshield.last".parse().unwrap();
            let (proof_hash, proof_hash_hex, call_hash_hex, env_hash_hex) =
                proof_audit_hashes(self.proof(), state_transaction);
            let summary = unshield_audit_summary(
                self.inputs().len(),
                self.public_amount(),
                proof_hash_hex,
                env_hash_hex,
                call_hash_hex,
            );
            record_asset_definition_metadata(state_transaction, &def_id, key, summary)?;
            store_zk_asset_state(state_transaction, &def_id, st);
            let call_hash = transaction_call_hash(state_transaction);
            state_transaction
                .world
                .emit_events(Some(DataEvent::Confidential(
                    ConfidentialEvent::Unshielded(ConfidentialUnshielded {
                        asset_definition: def_id,
                        account: self.to().clone(),
                        public_amount: self.public_amount().clone(),
                        nullifiers: self.inputs().clone(),
                        root_hint: *self.root_hint(),
                        proof_hash,
                        envelope_hash: self.proof().envelope_hash,
                        call_hash,
                    }),
                )));
            let _ = root_before;
            Ok(())
        }
    }

    // --- ZK Voting ---

    fn election_vk_commitment(
        vk_id: &proof_model::VerifyingKeyId,
        label: &str,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<[u8; 32], Error> {
        let record = state_transaction
            .world
            .verifying_keys
            .get(vk_id)
            .cloned()
            .ok_or_else(|| invariant_boxed(format!("{label} verifying key not found").into()))?;
        if record.status != ConfidentialStatus::Active {
            return Err(invariant_boxed(
                format!("{label} verifying key is not Active").into(),
            ));
        }
        let vk_box = record.key.clone().ok_or_else(|| {
            invariant_boxed(format!("{label} verifying key bytes missing").into())
        })?;
        let commitment = hash_vk(&vk_box);
        if record.commitment != commitment {
            return Err(invariant_boxed(
                format!("{label} verifying key commitment mismatch").into(),
            ));
        }
        Ok(commitment)
    }

    #[derive(Clone, Copy)]
    enum VotingVerifyingKeyRole {
        Ballot,
        Tally,
    }

    fn resolve_voting_vk(
        role: VotingVerifyingKeyRole,
        st: &ElectionState,
        attachment: &proof_model::ProofAttachment,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<
        (
            proof_model::VerifyingKeyId,
            proof_model::VerifyingKeyBox,
            VerifyingKeyRecord,
        ),
        Error,
    > {
        let (
            vk_id,
            expected_commitment,
            label,
            reference_error,
            missing_error,
            commitment_error,
            backend_error,
            circuit_id,
        ) = match role {
            VotingVerifyingKeyRole::Ballot => (
                st.vk_ballot.clone().or_else(|| {
                    state_transaction.gov.vk_ballot.as_ref().map(|v| {
                        proof_model::VerifyingKeyId::new(v.backend.clone(), v.name.clone())
                    })
                }),
                st.vk_ballot_commitment,
                "ballot",
                "ballot verifying key ref mismatch",
                "verifying key not found",
                "ballot verifying key commitment mismatch",
                "ballot verifying key backend mismatch",
                VOTING_BALLOT_CIRCUIT_ID,
            ),
            VotingVerifyingKeyRole::Tally => (
                st.vk_tally.clone().or_else(|| {
                    state_transaction.gov.vk_tally.as_ref().map(|v| {
                        proof_model::VerifyingKeyId::new(v.backend.clone(), v.name.clone())
                    })
                }),
                st.vk_tally_commitment,
                "tally",
                "tally verifying key ref mismatch",
                "verifying key for tally not found",
                "tally verifying key commitment mismatch",
                "tally vk backend mismatch",
                VOTING_TALLY_CIRCUIT_ID,
            ),
        };
        let vk_id = vk_id.ok_or_else(|| invariant("verifying key not configured"))?;
        if attachment.vk_ref != vk_id {
            return Err(invariant(reference_error));
        }
        let record = state_transaction
            .world
            .verifying_keys
            .get(&vk_id)
            .cloned()
            .ok_or_else(|| invariant(missing_error))?;
        if record.status != ConfidentialStatus::Active {
            return Err(invariant("verifying key is not Active"));
        }
        if let Some(expected) = expected_commitment {
            if record.commitment != expected {
                return Err(invariant(commitment_error));
            }
        }
        if let Some(expected) = attachment.vk_commitment {
            if record.commitment != expected {
                return Err(invariant(commitment_error));
            }
        }
        let vk_box = if let Some(vk) = record.key.clone() {
            let commit = hash_vk(&vk);
            if record.commitment != commit {
                return Err(invariant(commitment_error));
            }
            vk
        } else {
            return Err(invariant("verifying key bytes missing"));
        };
        let backend = vk_id.backend.as_str();
        if backend != attachment.backend.as_str() || vk_box.backend.as_str() != backend {
            return Err(invariant(backend_error));
        }
        ensure_voting_circuit_role(label, backend, &record.circuit_id, circuit_id)?;
        Ok((vk_id, vk_box, record))
    }

    impl Execute for zk::CreateElection {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(&state_transaction.world, authority, "CanManageParliament")?;
            let options = *self.options();
            let tally_slots = zk::validate_election_options_v1(options)
                .map_err(|error| invalid_parameter(error.to_string()))?;
            // Insert a new election if it doesn't exist.
            let id = self.election_id().clone();
            if state_transaction.world.elections.get(&id).is_some() {
                return Err(invariant("election id already exists"));
            }
            if self.end_ts() < self.start_ts() {
                return Err(invariant("end_ts must be >= start_ts"));
            }
            // If a matching referendum is present, require Zk mode; otherwise seed one in Zk mode using config windows.
            if let Some(existing) = state_transaction.world.governance_referenda.get(&id) {
                if existing.mode != GovernanceReferendumMode::Zk {
                    return Err(invariant(
                        "referendum mode mismatch for election (expected Zk)",
                    ));
                }
            } else {
                let start = state_transaction
                    ._curr_block
                    .height()
                    .get()
                    .saturating_add(state_transaction.gov.min_enactment_delay);
                let span = state_transaction.gov.window_span.max(1);
                let end = start.saturating_add(span.saturating_sub(1));
                state_transaction.world.governance_referenda.insert(
                    id.clone(),
                    GovernanceReferendumRecord {
                        h_start: start,
                        h_end: end,
                        status: GovernanceReferendumStatus::Proposed,
                        mode: GovernanceReferendumMode::Zk,
                    },
                );
            }
            // Require ballot/tally verifying keys to be attested and active.
            let ballot_vk_id = self.vk_ballot().clone();
            let ballot_rec = state_transaction
                .world
                .verifying_keys
                .get(&ballot_vk_id)
                .cloned()
                .ok_or_else(|| invariant("ballot verifying key not found"))?;
            ensure_voting_circuit_role(
                "ballot",
                ballot_vk_id.backend.as_str(),
                &ballot_rec.circuit_id,
                VOTING_BALLOT_CIRCUIT_ID,
            )?;
            let ballot_commitment =
                election_vk_commitment(&ballot_vk_id, "ballot", state_transaction)?;

            let tally_vk_id = self.vk_tally().clone();
            let tally_rec = state_transaction
                .world
                .verifying_keys
                .get(&tally_vk_id)
                .cloned()
                .ok_or_else(|| invariant("tally verifying key not found"))?;
            if tally_rec.status != ConfidentialStatus::Active {
                return Err(invariant("tally verifying key is not Active"));
            }
            ensure_voting_circuit_role(
                "tally",
                tally_vk_id.backend.as_str(),
                &tally_rec.circuit_id,
                VOTING_TALLY_CIRCUIT_ID,
            )?;
            let tally_commitment =
                election_vk_commitment(&tally_vk_id, "tally", state_transaction)?;
            let st = ElectionState {
                options,
                eligible_root: *self.eligible_root(),
                start_ts: *self.start_ts(),
                end_ts: *self.end_ts(),
                finalized: false,
                tally: vec![0; tally_slots],
                ballot_nullifiers: std::collections::BTreeSet::default(),
                ciphertexts: Vec::new(),
                vk_ballot: Some(self.vk_ballot().clone()),
                vk_ballot_commitment: Some(ballot_commitment),
                vk_tally: Some(self.vk_tally().clone()),
                vk_tally_commitment: Some(tally_commitment),
                domain_tag: self.domain_tag().clone(),
            };
            state_transaction.world.elections.insert(id, st);
            Ok(())
        }
    }

    impl Execute for zk::SubmitBallot {
        #[allow(clippy::too_many_lines)]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanSubmitGovernanceBallot",
            )?;
            ensure_citizen_for_ballot(authority, &self.election_id, state_transaction)?;

            let id = self.election_id().clone();
            let mut st = state_transaction
                .world
                .elections
                .get(&id)
                .cloned()
                .ok_or_else(|| invariant_boxed("unknown election id".into()))?;
            if st.finalized {
                return Err(invariant("election already finalized"));
            }
            let now_ms = u64::try_from(state_transaction._curr_block.creation_time().as_millis())
                .unwrap_or(u64::MAX);
            if now_ms < st.start_ts || now_ms > st.end_ts {
                return Err(invariant("election not active"));
            }
            if self.ballot_proof.backend != self.ballot_proof.proof.backend {
                return Err(invariant("proof backend mismatch"));
            }
            let (vk_id, vk_box, vk_rec) = resolve_voting_vk(
                VotingVerifyingKeyRole::Ballot,
                &st,
                &self.ballot_proof,
                state_transaction,
            )?;
            let backend = vk_id.backend.as_str();
            if core_zk::is_stark_fri_v1_backend(backend) && !state_transaction.zk.stark.enabled {
                return Err(invariant(
                    "stark verification is disabled in node configuration",
                ));
            }

            let proof_len = self.ballot_proof.proof.bytes.len();
            enforce_vk_max_proof_bytes("ballot", &vk_rec, proof_len)?;
            state_transaction.register_confidential_proof(proof_len)?;
            let report = core_zk::verify_backend_with_timing_checked(
                backend,
                &self.ballot_proof.proof,
                Some(&vk_box),
                &state_transaction.zk,
            );
            if !report.ok {
                return Err(invariant("invalid ballot proof"));
            }
            let inputs = extract_vote_public_inputs(backend, &self.ballot_proof.proof.bytes)?;
            validate_open_verify_envelope_metadata("ballot", backend, &inputs.envelope, &vk_rec)?;
            let (commit_bytes, root_bytes) = ballot_inputs_from_columns(&inputs.columns)?;
            if root_bytes != st.eligible_root {
                return Err(invariant("stale or unknown eligibility root"));
            }
            let domain_tag = if st.domain_tag.is_empty() {
                DEFAULT_NULLIFIER_DOMAIN_TAG.to_string()
            } else {
                st.domain_tag.clone()
            };
            let expected_nullifier = derive_ballot_nullifier(
                &domain_tag,
                &state_transaction.chain_id,
                &id,
                &commit_bytes,
            );
            if *self.nullifier() != expected_nullifier {
                return Err(invariant("ballot nullifier does not match proof"));
            }
            if self.ciphertext().len() != commit_bytes.len()
                || self.ciphertext().as_slice() != commit_bytes.as_slice()
            {
                return Err(invariant("ciphertext does not match proof"));
            }
            if !st.ballot_nullifiers.insert(expected_nullifier) {
                return Err(invariant("duplicate ballot nullifier"));
            }
            st.ciphertexts.push(self.ciphertext().clone());
            // Enforce ballot history cap from config
            let cap = state_transaction.zk.ballot_history_cap.max(1);
            if st.ciphertexts.len() > cap {
                let surplus = st.ciphertexts.len() - cap;
                st.ciphertexts.drain(0..surplus);
            }
            state_transaction.world.elections.remove(id.clone());
            state_transaction.world.elections.insert(id, st);
            Ok(())
        }
    }

    impl Execute for zk::FinalizeElection {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(&state_transaction.world, authority, "CanEnactGovernance")?;
            let id = self.election_id().clone();
            let now_ms = u64::try_from(state_transaction._curr_block.creation_time().as_millis())
                .unwrap_or(u64::MAX);
            let (mut st, expected_tally_len) = {
                let st = state_transaction
                    .world
                    .elections
                    .get(&id)
                    .ok_or_else(|| invariant_boxed("unknown election id".into()))?;
                if st.finalized {
                    return Err(invariant("election already finalized"));
                }
                if now_ms < st.end_ts {
                    return Err(invariant("election still active"));
                }
                let expected_tally_len = zk::validate_election_tally_v1(st.options, st.tally.len())
                    .map_err(|error| {
                        invariant_boxed(format!("invalid stored election shape: {error}").into())
                    })?;
                ((*st).clone(), expected_tally_len)
            };
            if self.tally().len() != expected_tally_len {
                return Err(invariant("tally length does not match options"));
            }

            let att = self.tally_proof();
            if att.backend != att.proof.backend {
                return Err(invariant("proof backend mismatch"));
            }
            let (vk_id, vk_box, vk_rec) =
                resolve_voting_vk(VotingVerifyingKeyRole::Tally, &st, att, state_transaction)?;
            let backend = vk_id.backend.as_str();
            if core_zk::is_stark_fri_v1_backend(backend) && !state_transaction.zk.stark.enabled {
                return Err(invariant(
                    "stark verification is disabled in node configuration",
                ));
            }
            let proof_len = att.proof.bytes.len();
            enforce_vk_max_proof_bytes("tally", &vk_rec, proof_len)?;
            state_transaction.register_confidential_proof(proof_len)?;
            let report = core_zk::verify_backend_with_timing_checked(
                backend,
                &att.proof,
                Some(&vk_box),
                &state_transaction.zk,
            );
            if !report.ok {
                return Err(invariant("invalid tally proof"));
            }
            let inputs = extract_vote_public_inputs(backend, &att.proof.bytes)?;
            validate_open_verify_envelope_metadata("tally", backend, &inputs.envelope, &vk_rec)?;
            let expected_tally = tally_from_columns(&inputs.columns, expected_tally_len)?;
            if expected_tally != *self.tally() {
                return Err(invariant("tally does not match proof"));
            }
            st.tally.clone_from(self.tally());
            st.finalized = true;
            state_transaction.world.elections.remove(id.clone());
            state_transaction.world.elections.insert(id, st);
            Ok(())
        }
    }

    impl Execute for smart_contract_code::RegisterSmartContractCode {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_contract_lifecycle_authority(authority, state_transaction)?;
            let manifest = self.manifest().clone();
            let Some(key @ Hash { .. }) = manifest.code_hash else {
                return Err(invalid_parameter("manifest.code_hash missing"));
            };
            if manifest.abi_hash.is_none() {
                return Err(invalid_parameter("manifest.abi_hash missing"));
            }
            let provenance = ensure_manifest_signature(&manifest)?;

            let signer_allowed = match authority.controller() {
                AccountController::Single(signatory) => signatory == &provenance.signer,
                AccountController::Multisig(policy) => policy
                    .members()
                    .iter()
                    .any(|member| member.public_key() == &provenance.signer),
            };
            if !signer_allowed {
                return Err(invalid_parameter(
                    "manifest signer is not authorised for the submitting account",
                ));
            }
            let _code_bytes = verify_registered_contract_artifact_for_manifest(
                &state_transaction.world,
                &key,
                &manifest,
            )?;
            if let Some(existing) = state_transaction.world.contract_manifests.get(&key) {
                if existing == &manifest {
                    return Ok(());
                }
                return Err(invariant(
                    "different contract manifest already stored for this code_hash",
                ));
            }
            // A code hash has one immutable manifest. In particular, a later submitter cannot
            // re-sign the same bytecode with a broader entrypoint/trigger surface and change the
            // behavior of an already reviewed active instance.
            state_transaction
                .world
                .contract_manifests
                .insert(key, manifest);
            Ok(())
        }
    }

    impl ValidSingularQuery
        for iroha_data_model::query::smart_contract::prelude::FindContractManifestByCodeHash
    {
        #[metrics(+"find_contract_manifest_by_code_hash")]
        fn execute(
            &self,
            state_ro: &impl StateReadOnly,
        ) -> Result<
            iroha_data_model::smart_contract::manifest::ContractManifest,
            iroha_data_model::query::error::QueryExecutionFail,
        > {
            state_ro
                .world()
                .contract_manifests()
                .get(&self.code_hash)
                .cloned()
                .ok_or(iroha_data_model::query::error::QueryExecutionFail::NotFound)
        }
    }

    /// Collect consensus key identifiers bound to a public key.
    fn consensus_key_ids_for_public_key(
        world: &WorldTransaction<'_, '_>,
        public_key_label: &str,
    ) -> Vec<ConsensusKeyId> {
        world
            .consensus_keys_by_pk
            .get(public_key_label)
            .cloned()
            .unwrap_or_default()
    }

    /// Register a peer (BLS-normal with `PoP`)
    impl Execute for iroha_data_model::isi::register::RegisterPeerWithPop {
        #[metrics(+"register_peer")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            fn peer_key_policy_reason(
                err: &InstructionExecutionError,
            ) -> Option<PeerKeyPolicyRejectReason> {
                let InstructionExecutionError::InvalidParameter(
                    InvalidParameterError::SmartContract(msg),
                ) = err
                else {
                    return None;
                };
                if msg.contains("lead-time policy") {
                    Some(PeerKeyPolicyRejectReason::LeadTimeViolation)
                } else if msg.contains("activation height cannot be in the past") {
                    Some(PeerKeyPolicyRejectReason::ActivationInPast)
                } else if msg.contains("expiry must exceed activation height") {
                    Some(PeerKeyPolicyRejectReason::ExpiryBeforeActivation)
                } else if msg.contains("algorithm") && msg.contains("not allowed") {
                    Some(PeerKeyPolicyRejectReason::DisallowedAlgorithm)
                } else if msg.contains("HSM binding required") {
                    Some(PeerKeyPolicyRejectReason::MissingHsm)
                } else if msg.contains("HSM provider") {
                    Some(PeerKeyPolicyRejectReason::DisallowedProvider)
                } else if msg.contains("identifier collision") {
                    Some(PeerKeyPolicyRejectReason::IdentifierCollision)
                } else {
                    None
                }
            }

            // Validators must support BLS batching: require non-zero cap in pipeline config.
            if state_transaction.pipeline.signature_batch_max_bls == 0 {
                iroha_logger::error!(
                    peer = %self.peer,
                    cap = state_transaction.pipeline.signature_batch_max_bls,
                    "RegisterPeerWithPop rejected: signature_batch_max_bls is zero"
                );
                return Err(invalid_parameter(
                    "signature_batch_max_bls must be > 0 to register a validator peer",
                ));
            }
            let peer_id = self.peer.clone();
            // Enforce BLS-normal only for consensus peers.
            if !crate::sumeragi::is_bls_normal_public_key(peer_id.public_key()) {
                record_peer_key_policy_reject(PeerKeyPolicyRejectReason::DisallowedAlgorithm);
                return Err(invalid_parameter(
                    "peer public_key must use BLS-Normal (BLS-Small unsupported for peers)",
                ));
            }
            // Verify PoP
            if let Err(err) = iroha_crypto::bls_normal_pop_verify(peer_id.public_key(), &self.pop) {
                iroha_logger::error!(
                    %peer_id,
                    ?err,
                    "RegisterPeerWithPop rejected: invalid BLS PoP"
                );
                return Err(invalid_parameter(format!(
                    "invalid BLS proof-of-possession: {err}"
                )));
            }
            let (activation_lead_blocks, sumeragi_params) = {
                let params = state_transaction.world.parameters.get();
                (
                    params.sumeragi.key_activation_lead_blocks,
                    params.sumeragi.clone(),
                )
            };
            let world = &mut state_transaction.world;
            if world.peers.iter().any(|id| id == &peer_id) {
                if state_transaction._curr_block.is_genesis() {
                    iroha_logger::debug!(
                        %peer_id,
                        "Duplicate RegisterPeerWithPop during genesis; treating as no-op"
                    );
                    return Ok(());
                }
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::PeerId(peer_id),
                }
                .into());
            }
            let block_height = state_transaction._curr_block.height().get();
            let activation_expected = if state_transaction._curr_block.is_genesis() {
                block_height
            } else {
                block_height.saturating_add(activation_lead_blocks)
            };
            let activation_height = self.activation_at.unwrap_or(activation_expected);
            if activation_height < block_height {
                record_peer_key_policy_reject(PeerKeyPolicyRejectReason::ActivationInPast);
                return Err(invalid_parameter(
                    "consensus key activation height cannot be in the past",
                ));
            }
            if activation_height != activation_expected
                && !(state_transaction._curr_block.is_genesis()
                    && activation_height == block_height)
            {
                record_peer_key_policy_reject(PeerKeyPolicyRejectReason::LeadTimeViolation);
                return Err(invalid_parameter(format!(
                    "activation height {activation_height} violates lead-time policy; expected {activation_expected}"
                )));
            }
            let status = if activation_height > block_height {
                ConsensusKeyStatus::Pending
            } else {
                ConsensusKeyStatus::Active
            };
            let hsm_binding = match (self.hsm.clone(), sumeragi_params.key_require_hsm) {
                (Some(binding), _) => Some(binding),
                (None, true) => {
                    record_peer_key_policy_reject(PeerKeyPolicyRejectReason::MissingHsm);
                    return Err(invalid_parameter("HSM binding required for consensus key"));
                }
                (None, false) => None,
            };
            let key_label = peer_id.public_key().to_string();
            let candidate_id = derive_validator_key_id(peer_id.public_key());
            if let Some(conflict) = consensus_key_ids_for_public_key(world, &key_label)
                .into_iter()
                .find(|id| id != &candidate_id)
            {
                record_peer_key_policy_reject(PeerKeyPolicyRejectReason::IdentifierCollision);
                return Err(invalid_parameter(format!(
                    "consensus key identifier collision for peer public key; existing id: {conflict}"
                )));
            }
            if let Some(existing) = world.consensus_keys.get(&candidate_id) {
                if existing.public_key != *peer_id.public_key() {
                    record_peer_key_policy_reject(PeerKeyPolicyRejectReason::IdentifierCollision);
                    return Err(invalid_parameter(
                        "consensus key identifier collision for peer public key",
                    ));
                }
            }
            let lifecycle_record = ConsensusKeyRecord {
                id: candidate_id,
                public_key: peer_id.public_key().clone(),
                pop: Some(self.pop.clone()),
                activation_height,
                expiry_height: self.expiry_at,
                hsm: hsm_binding,
                replaces: None,
                status,
            };
            if let Err(err) = validate_consensus_key_record(
                &lifecycle_record,
                &sumeragi_params,
                None,
                block_height,
                state_transaction._curr_block.is_genesis(),
            ) {
                if let Some(reason) = peer_key_policy_reason(&err) {
                    record_peer_key_policy_reject(reason);
                }
                return Err(err);
            }
            if let PushResult::Duplicate(duplicate) = world.peers.push(peer_id.clone()) {
                if state_transaction._curr_block.is_genesis() {
                    iroha_logger::debug!(
                        %duplicate,
                        "Duplicate RegisterPeerWithPop during genesis; treating as no-op"
                    );
                    return Ok(());
                }
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::PeerId(duplicate),
                }
                .into());
            }
            upsert_consensus_key(world, &lifecycle_record.id, lifecycle_record.clone());
            record_consensus_key(lifecycle_record);
            world.emit_events(Some(PeerEvent::Added(peer_id)));
            Ok(())
        }
    }

    impl Execute for Unregister<Peer> {
        #[metrics(+"unregister_peer")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let peer_id = self.object().clone();
            let world = &mut state_transaction.world;
            let Some(index) = world.peers.iter().position(|id| id == &peer_id) else {
                return Err(FindError::Peer(peer_id).into());
            };

            world.peers.remove(index);
            // Mark any validators tied to this peer as exited to avoid dangling roster entries.
            let exited_keys: Vec<_> = world
                .public_lane_validators
                .iter()
                .filter(|(key, record)| {
                    public_lane_validator_record_matches_key(key, record)
                        && record
                            .validator
                            .try_signatory()
                            .is_some_and(|pk| pk == peer_id.public_key())
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in exited_keys {
                if let Some(record) = world.public_lane_validators.get_mut(&key) {
                    record.status = nexus_model::PublicLaneValidatorStatus::Exited;
                    // Prune stake shares so roster/state snapshots do not retain exited validators.
                    let share_keys: Vec<_> = world
                        .public_lane_stake_shares
                        .iter()
                        .filter(|((lane, validator_id, _), _)| {
                            *lane == key.0 && validator_id == &record.validator
                        })
                        .map(|(share_key, _)| share_key.clone())
                        .collect();
                    for share_key in share_keys {
                        world.public_lane_stake_shares.remove(share_key);
                    }
                }
            }

            let key_label = peer_id.public_key().to_string();
            let block_height = state_transaction._curr_block.height().get();
            let candidate_id = derive_validator_key_id(peer_id.public_key());
            let existing_pop = world
                .consensus_keys
                .get(&candidate_id)
                .and_then(|record| record.pop.clone());
            let lifecycle_record = ConsensusKeyRecord {
                id: candidate_id,
                public_key: peer_id.public_key().clone(),
                pop: existing_pop,
                activation_height: block_height,
                expiry_height: Some(block_height),
                hsm: None,
                replaces: None,
                status: ConsensusKeyStatus::Disabled,
            };
            upsert_consensus_key(world, &lifecycle_record.id, lifecycle_record.clone());
            record_consensus_key(lifecycle_record.clone());
            let mut ids = consensus_key_ids_for_public_key(world, &key_label);
            if !ids.contains(&lifecycle_record.id) {
                ids.push(lifecycle_record.id.clone());
            }
            ids.sort();
            ids.dedup();
            world.consensus_keys_by_pk.insert(key_label, ids.clone());
            for id in ids {
                if id == lifecycle_record.id {
                    continue;
                }
                if let Some(mut record) = world.consensus_keys.get(&id).cloned() {
                    if !matches!(record.status, ConsensusKeyStatus::Disabled) {
                        record.status = ConsensusKeyStatus::Disabled;
                        record.expiry_height.get_or_insert(block_height);
                        world.consensus_keys.insert(id.clone(), record.clone());
                        record_consensus_key(record);
                    }
                }
            }
            world.emit_events(Some(PeerEvent::Removed(peer_id)));

            Ok(())
        }
    }

    impl Execute for Register<Domain> {
        #[metrics("register_domain")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let Register { object: new_domain } = self;
            let raw_domain_id = new_domain.id.clone();

            let canonical_id = DomainId::try_new(raw_domain_id.name(), raw_domain_id.dataspace())
                .map_err(|err| invalid_parameter(err.reason()))?;

            if canonical_id == *iroha_genesis::GENESIS_DOMAIN_ID {
                return Err(invariant_boxed(
                    "Not allowed to register genesis domain".to_owned().into(),
                ));
            }

            if state_transaction.world.domains.get(&canonical_id).is_some() {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::DomainId(canonical_id.clone()),
                }
                .into());
            }
            let now_ms = state_transaction.block_unix_timestamp_ms();
            let bootstrap_domain_name_lease = state_transaction.block_hashes.is_empty();
            let should_seed_domain_name_lease = match crate::sns::active_domain_owner(
                state_transaction.world(),
                &canonical_id,
                now_ms,
            ) {
                Some(owner) if owner == *authority => false,
                Some(owner) => {
                    if state_transaction.replay_compatibility {
                        false
                    } else {
                        return Err(invariant_boxed(
                        format!(
                            "active SNS domain-name lease for `{canonical_id}` is owned by `{owner}`, not `{authority}`"
                        )
                        .into(),
                    ));
                    }
                }
                None if bootstrap_domain_name_lease => true,
                None => {
                    if state_transaction.replay_compatibility {
                        false
                    } else {
                        return Err(invariant_boxed(
                        format!(
                            "active SNS domain-name lease is required before registering `{canonical_id}`"
                        )
                        .into(),
                    ));
                    }
                }
            };
            let selector =
                iroha_data_model::account::AccountDomainSelector::from_domain(&canonical_id)
                    .map_err(|err| invalid_parameter(err.code_str()))?;
            if let Some(existing) = state_transaction.world.domain_selectors.get(&selector) {
                return Err(invariant_boxed(
                    format!("Domain selector {selector:?} already bound to domain {existing}")
                        .into(),
                ));
            }

            let mut domain = new_domain.build(authority);
            domain.id = canonical_id.clone();
            let requires_endorsement = state_transaction
                .world
                .domain_endorsement_policies
                .get(&canonical_id)
                .map_or(
                    state_transaction.nexus.enabled
                        && state_transaction.nexus.endorsement.quorum > 0,
                    |policy| policy.required,
                );
            if requires_endorsement {
                validate_domain_endorsement(&canonical_id, &domain.metadata, state_transaction)?;
            }
            let event_domain = domain.clone();
            let world = &mut state_transaction.world;

            if world.domains.get(&canonical_id).is_some() {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::DomainId(canonical_id.clone()),
                }
                .into());
            }
            world.insert_domain_entry(canonical_id.clone(), domain);
            if world
                .domain_selectors
                .insert(selector, canonical_id.clone())
                .is_some()
            {
                world.remove_domain_entry(&canonical_id);
                return Err(invariant_boxed(
                    "Domain selector already registered".to_owned().into(),
                ));
            }
            if should_seed_domain_name_lease {
                let lease_selector = crate::sns::selector_for_domain(&canonical_id)
                    .map_err(|err| invalid_parameter(err.to_string()))?;
                let address = iroha_data_model::account::AccountAddress::from_account_id(authority)
                    .map_err(|err| {
                        invariant_boxed(
                            format!(
                                "failed to derive genesis account address for SNS bootstrap: {err}"
                            )
                            .into(),
                        )
                    })?;
                let record = iroha_data_model::sns::NameRecordV1::new(
                    lease_selector.clone(),
                    authority.clone(),
                    vec![iroha_data_model::sns::NameControllerV1::account(&address)],
                    0,
                    0,
                    u64::MAX,
                    u64::MAX,
                    u64::MAX,
                    Metadata::default(),
                );
                world.smart_contract_state.insert(
                    crate::sns::record_storage_key(&lease_selector),
                    norito::codec::Encode::encode(&record),
                );
            }

            world.emit_events(Some(DomainEvent::Created(event_domain)));

            Ok(())
        }
    }

    fn endorsement_error(message: impl Into<String>) -> InstructionExecutionError {
        invalid_parameter(message)
    }

    fn validate_domain_endorsement(
        canonical_id: &DomainId,
        metadata: &Metadata,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        const ENDORSEMENT_KEY: &str = "endorsement";
        let key = Name::from_str(ENDORSEMENT_KEY)
            .map_err(|err| invalid_parameter(format!("invalid endorsement metadata key: {err}")))?;
        let Some(raw) = metadata.get(&key) else {
            return Err(endorsement_error(
                "domain endorsement required (nexus.endorsement.quorum > 0)",
            ));
        };
        let endorsement: DomainEndorsement = raw.clone().try_into_any_norito().map_err(|err| {
            invalid_parameter(format!("invalid domain endorsement payload: {err}"))
        })?;

        verify_domain_endorsement_payload(canonical_id, endorsement, state_transaction, None)
    }

    fn ensure_endorsement_identity(
        domain_id: &DomainId,
        endorsement: &DomainEndorsement,
    ) -> Result<(), InstructionExecutionError> {
        if endorsement.domain_id != *domain_id {
            return Err(endorsement_error("domain endorsement domain_id mismatch"));
        }
        let expected_hash = Hash::new(domain_id.to_string().as_bytes());
        if endorsement.statement_hash != expected_hash {
            return Err(endorsement_error(
                "domain endorsement statement_hash mismatch",
            ));
        }
        if endorsement.version != nexus_model::DOMAIN_ENDORSEMENT_VERSION_V1 {
            return Err(endorsement_error("domain endorsement version unsupported"));
        }
        Ok(())
    }

    fn resolve_endorsement_policy(
        domain_id: &DomainId,
        policy_override: Option<DomainEndorsementPolicy>,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<DomainEndorsementPolicy, InstructionExecutionError> {
        policy_override
            .or_else(|| {
                state_transaction
                    .world
                    .domain_endorsement_policies
                    .get(domain_id)
                    .cloned()
            })
            .or_else(|| {
                if state_transaction.nexus.enabled && state_transaction.nexus.endorsement.quorum > 0
                {
                    Some(DomainEndorsementPolicy {
                        committee_id: "default".to_owned(),
                        max_endorsement_age: u64::MAX,
                        required: true,
                    })
                } else {
                    None
                }
            })
            .ok_or_else(|| endorsement_error("domain endorsement policy missing"))
    }

    fn validate_endorsement_scope(
        endorsement: &DomainEndorsement,
        policy: &DomainEndorsementPolicy,
        height: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if endorsement.committee_id != policy.committee_id {
            return Err(endorsement_error(
                "domain endorsement committee_id mismatch",
            ));
        }
        if endorsement.expires_at_height <= height {
            return Err(endorsement_error("domain endorsement expired"));
        }
        if height < endorsement.issued_at_height {
            return Err(endorsement_error(
                "domain endorsement issued_at_height in future",
            ));
        }
        if height.saturating_sub(endorsement.issued_at_height) > policy.max_endorsement_age {
            return Err(endorsement_error("domain endorsement is stale"));
        }
        if let (Some(start), Some(end)) =
            (endorsement.scope.block_start, endorsement.scope.block_end)
        {
            if start > end {
                return Err(invalid_parameter(
                    "domain endorsement scope start exceeds end",
                ));
            }
        }
        if !endorsement.scope.contains_height(height) {
            return Err(endorsement_error(
                "domain endorsement outside declared block window",
            ));
        }
        if let Some(dataspace) = endorsement.scope.dataspace {
            let known = state_transaction
                .nexus
                .dataspace_catalog
                .entries()
                .iter()
                .any(|entry| entry.id == dataspace);
            if !known {
                return Err(invalid_parameter("domain endorsement dataspace unknown"));
            }
        }
        Ok(())
    }

    fn resolve_endorsement_committee(
        policy: &DomainEndorsementPolicy,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<DomainCommittee, InstructionExecutionError> {
        state_transaction
            .world
            .domain_committees
            .get(&policy.committee_id)
            .cloned()
            .or_else(|| {
                let keys = &state_transaction.nexus.endorsement.committee_keys;
                if keys.is_empty() {
                    None
                } else {
                    Some(DomainCommittee {
                        committee_id: policy.committee_id.clone(),
                        members: keys
                            .iter()
                            .filter_map(|key| PublicKey::from_str(key).ok())
                            .collect(),
                        quorum: state_transaction.nexus.endorsement.quorum,
                        metadata: Metadata::default(),
                    })
                }
            })
            .ok_or_else(|| endorsement_error("domain endorsement committee not found"))
    }

    fn ensure_unique_endorsement(
        msg_hash: &iroha_crypto::HashOf<DomainEndorsement>,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if state_transaction
            .world
            .domain_endorsements
            .get(msg_hash)
            .is_some()
        {
            return Err(endorsement_error("domain endorsement already recorded"));
        }
        Ok(())
    }

    fn count_endorsement_approvals(
        endorsement: &DomainEndorsement,
        committee: &DomainCommittee,
        height: u64,
        overlap: u64,
        expiry_grace: u64,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<u16, InstructionExecutionError> {
        let committee_keys: BTreeSet<_> = committee.members.iter().cloned().collect();
        if committee_keys.is_empty() {
            return Err(endorsement_error(
                "domain endorsement committee has no members",
            ));
        }
        let msg_hash = endorsement.body_hash();
        let mut seen = BTreeSet::new();
        let mut approvals: u16 = 0;
        for sig in &endorsement.signatures {
            if !committee_keys.contains(&sig.signer) {
                continue;
            }
            if !seen.insert(sig.signer.clone()) {
                continue;
            }
            let key_ids = state_transaction
                .world
                .consensus_keys_by_pk
                .get(&sig.signer.to_string())
                .cloned()
                .unwrap_or_default();
            let mut signature_valid = false;
            for key_id in key_ids {
                let Some(rec) = state_transaction.world.consensus_keys.get(&key_id) else {
                    continue;
                };
                if rec.id.role != ConsensusKeyRole::Endorsement {
                    continue;
                }
                if !rec.is_live_at(height, overlap, expiry_grace) {
                    continue;
                }
                if verify_signature_for_signer(&sig.signature, &rec.public_key, msg_hash.as_ref())
                    .is_ok()
                {
                    signature_valid = true;
                    break;
                }
            }
            if signature_valid {
                approvals = approvals.saturating_add(1);
            }
        }
        Ok(approvals)
    }

    fn persist_endorsement_record(
        domain_id: &DomainId,
        endorsement: DomainEndorsement,
        height: u64,
        msg_hash: iroha_crypto::HashOf<DomainEndorsement>,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) {
        state_transaction.world.domain_endorsements.insert(
            msg_hash,
            DomainEndorsementRecord {
                endorsement,
                accepted_at_height: height,
            },
        );
        let mut domain_index = state_transaction
            .world
            .domain_endorsements_by_domain
            .get(domain_id)
            .cloned()
            .unwrap_or_default();
        if !domain_index.contains(&msg_hash) {
            domain_index.push(msg_hash);
            state_transaction
                .world
                .domain_endorsements_by_domain
                .insert(domain_id.clone(), domain_index);
        }
    }

    fn verify_domain_endorsement_payload(
        domain_id: &DomainId,
        endorsement: DomainEndorsement,
        state_transaction: &mut StateTransaction<'_, '_>,
        policy_override: Option<DomainEndorsementPolicy>,
    ) -> Result<(), InstructionExecutionError> {
        let height = state_transaction.block_height();
        ensure_endorsement_identity(domain_id, &endorsement)?;
        let policy = resolve_endorsement_policy(domain_id, policy_override, state_transaction)?;
        if !policy.required {
            return Ok(());
        }
        validate_endorsement_scope(&endorsement, &policy, height, state_transaction)?;
        let committee = resolve_endorsement_committee(&policy, state_transaction)?;
        if !committee.is_valid() {
            return Err(invariant(
                "domain endorsement committee invalid (quorum/members)",
            ));
        }
        let params = state_transaction.world.parameters.get();
        let overlap = params.sumeragi.key_overlap_grace_blocks;
        let expiry_grace = params.sumeragi.key_expiry_grace_blocks;
        let msg_hash = endorsement.body_hash();
        ensure_unique_endorsement(&msg_hash, state_transaction)?;
        let approvals = count_endorsement_approvals(
            &endorsement,
            &committee,
            height,
            overlap,
            expiry_grace,
            state_transaction,
        )?;
        if approvals < committee.quorum {
            return Err(invariant("domain endorsement does not meet quorum"));
        }
        persist_endorsement_record(domain_id, endorsement, height, msg_hash, state_transaction);
        Ok(())
    }

    impl Execute for endorsement::RegisterDomainCommittee {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_consensus_keys(authority, state_transaction)?;

            let committee = self.committee().clone();
            if !committee.is_valid() {
                return Err(invalid_parameter(
                    "invalid domain committee shape (members/quorum)",
                ));
            }
            let mut seen = BTreeSet::new();
            let params = state_transaction.world.parameters.get();
            let overlap = params.sumeragi.key_overlap_grace_blocks;
            let expiry_grace = params.sumeragi.key_expiry_grace_blocks;
            for member in &committee.members {
                if !seen.insert(member.clone()) {
                    return Err(invalid_parameter("duplicate domain committee member"));
                }
                let key_ids = state_transaction
                    .world
                    .consensus_keys_by_pk
                    .get(&member.to_string())
                    .cloned()
                    .unwrap_or_default();
                let mut has_live_endorsement_key = false;
                for key_id in key_ids {
                    let Some(rec) = state_transaction.world.consensus_keys.get(&key_id) else {
                        continue;
                    };
                    if rec.id.role != ConsensusKeyRole::Endorsement {
                        continue;
                    }
                    if rec.is_live_at(state_transaction.block_height(), overlap, expiry_grace) {
                        has_live_endorsement_key = true;
                        break;
                    }
                }
                if !has_live_endorsement_key {
                    return Err(invalid_parameter(
                        "committee member lacks a live endorsement key",
                    ));
                }
            }

            if state_transaction
                .world
                .domain_committees
                .get(&committee.committee_id)
                .is_some()
            {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::Permission(Permission::new(
                        "DomainCommittee".into(),
                        iroha_primitives::json::Json::from(committee.committee_id.as_str()),
                    )),
                }
                .into());
            }

            state_transaction
                .world
                .domain_committees
                .insert(committee.committee_id.clone(), committee);
            Ok(())
        }
    }

    impl Execute for endorsement::SetDomainEndorsementPolicy {
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_can_manage_consensus_keys(authority, state_transaction)?;

            let domain = self.domain().clone();
            if state_transaction.world.domains.get(&domain).is_none() {
                return Err(invalid_parameter("domain not found for endorsement policy"));
            }

            let mut policy = self.policy().clone();
            if policy.max_endorsement_age == 0 {
                return Err(invalid_parameter("max_endorsement_age must be positive"));
            }

            let Some(committee) = state_transaction
                .world
                .domain_committees
                .get(&policy.committee_id)
                .cloned()
            else {
                return Err(invalid_parameter(
                    "committee not registered for endorsement policy",
                ));
            };

            if !committee.is_valid() {
                return Err(invalid_parameter(
                    "committee invalid for endorsement policy",
                ));
            }

            // Normalize committee id casing to avoid duplicates.
            policy.committee_id.clone_from(&committee.committee_id);
            state_transaction
                .world
                .domain_endorsement_policies
                .insert(domain, policy);
            Ok(())
        }
    }

    impl Execute for endorsement::SubmitDomainEndorsement {
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let endorsement = self.endorsement().clone();
            let domain_id = endorsement.domain_id.clone();
            verify_domain_endorsement_payload(&domain_id, endorsement, state_transaction, None)?;
            Ok(())
        }
    }

    impl Execute for nexus::SetLaneRelayEmergencyValidators {
        #[metrics(+"set_lane_relay_emergency_validators")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            ensure_permission(
                &state_transaction.world,
                authority,
                "CanManageLaneRelayEmergency",
            )?;
            if !state_transaction.nexus.enabled {
                return Err(invariant(
                    "lane relay emergency override requires nexus.enabled=true",
                ));
            }
            if !state_transaction.nexus.lane_relay_emergency.enabled {
                return Err(invariant_boxed(
                    "lane relay emergency override requires nexus.lane_relay_emergency.enabled=true"
                        .into(),
                ));
            }

            let required_threshold = state_transaction
                .nexus
                .lane_relay_emergency
                .multisig_threshold;
            let required_members = state_transaction
                .nexus
                .lane_relay_emergency
                .multisig_members;
            let Some(policy) = authority.controller().multisig_policy() else {
                return Err(invariant_boxed(
                    format!(
                        "lane relay emergency override requires multisig authority (threshold >= {required_threshold}, members >= {required_members})"
                    )
                    .into(),
                ));
            };
            if policy.threshold() < required_threshold.get()
                || policy.members().len() < usize::from(required_members.get())
            {
                return Err(invariant_boxed(
                    format!(
                        "lane relay emergency override requires multisig authority (threshold >= {required_threshold}, members >= {required_members})"
                    )
                    .into(),
                ));
            }

            let lane_id = *self.lane_id();
            let current_height = state_transaction.block_height();
            if nexus_active_lane_dataspace_at_height(
                lane_id,
                &state_transaction.nexus,
                current_height,
            )
            .is_none()
            {
                return Err(invalid_parameter(format!(
                    "unknown lane id {}",
                    lane_id.as_u32()
                )));
            }

            let mut peers = self.peers().clone();
            peers.sort();
            peers.dedup();
            if peers.is_empty() {
                iroha_logger::info!(
                    %authority,
                    lane_id = lane_id.as_u32(),
                    "clearing lane relay emergency override"
                );
                state_transaction
                    .world
                    .lane_relay_emergency_validators
                    .remove(lane_id);
                return Ok(());
            }

            let expires_at_height = self.expires_at_height().ok_or_else(|| {
                invalid_parameter(
                    "lane relay emergency override requires expires_at_height for non-empty peer rosters"
                        ,
                )
            })?;
            if expires_at_height < current_height {
                return Err(invalid_parameter(format!(
                    "lane relay emergency override expiry {} is already in the past at current height {}",
                    expires_at_height, current_height
                )));
            }
            let max_ttl_blocks = u64::from(
                state_transaction
                    .nexus
                    .lane_relay_emergency
                    .max_ttl_blocks
                    .get(),
            );
            if expires_at_height.saturating_sub(current_height) > max_ttl_blocks {
                return Err(invalid_parameter(format!(
                    "lane relay emergency override expiry {} exceeds max_ttl_blocks {} at current height {}",
                    expires_at_height, max_ttl_blocks, current_height
                )));
            }

            let present_peers: BTreeSet<_> =
                state_transaction.world.peers().iter().cloned().collect();
            let topology_peers: BTreeSet<_> = state_transaction
                .commit_topology()
                .get()
                .iter()
                .cloned()
                .collect();
            let enforce_topology_membership = !topology_peers.is_empty();
            for peer in &peers {
                if !present_peers.contains(peer) {
                    return Err(invalid_parameter(format!(
                        "lane relay emergency peer {} is not registered",
                        peer.public_key()
                    )));
                }
                if enforce_topology_membership && !topology_peers.contains(peer) {
                    return Err(invalid_parameter(format!(
                        "lane relay emergency peer {} is not in the current commit topology",
                        peer.public_key()
                    )));
                }
                if crate::state::live_consensus_key_pop_for_peer(
                    &state_transaction.world,
                    peer,
                    current_height,
                )
                .is_none()
                {
                    return Err(invalid_parameter(format!(
                        "lane relay emergency peer {} does not have a live consensus key",
                        peer.public_key()
                    )));
                }
            }

            iroha_logger::warn!(
                %authority,
                lane_id = lane_id.as_u32(),
                peer_count = peers.len(),
                expires_at_height,
                "setting lane relay emergency override"
            );
            state_transaction
                .world
                .lane_relay_emergency_validators
                .insert(
                    lane_id,
                    LaneRelayEmergencyValidatorSet {
                        peers,
                        expires_at_height,
                        metadata: self.metadata().clone(),
                    },
                );
            Ok(())
        }
    }

    impl Execute for nexus::RegisterVerifiedLaneRelay {
        #[metrics(+"register_verified_lane_relay")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            // Registration is permissionless transport. Durable authority comes exclusively from
            // the finalized lane-committee QC authenticated before either state key is written.
            if !state_transaction.nexus.enabled {
                return Err(invariant(
                    "verified lane relay registration requires nexus.enabled=true",
                ));
            }
            if self.effect_proof_blob.is_some() {
                return Err(invalid_parameter(
                        "verified lane relay business-effect promotion is disabled until an effect-specific statement is derived from a finalized, QC-anchored settlement ledger entry"
                            ,
                    )
                .into());
            }

            let envelope = self.envelope().clone();
            envelope.verify().map_err(|err| {
                invalid_parameter(format!("lane relay envelope failed verification: {err}"))
            })?;
            envelope.validate_fastpq_proof_metadata().map_err(|err| {
                invalid_parameter(format!(
                    "lane relay envelope FastPQ metadata is invalid: {err}"
                ))
            })?;

            let Some(lane_dataspace_id) =
                nexus_catalog_geometry_lane_dataspace(envelope.lane_id, &state_transaction.nexus)
            else {
                return Err(invalid_parameter(format!(
                    "unknown lane id {}",
                    envelope.lane_id.as_u32()
                ))
                .into());
            };
            if lane_dataspace_id != envelope.dataspace_id {
                return Err(invalid_parameter(format!(
                    "lane {} belongs to dataspace {}, not {}",
                    envelope.lane_id.as_u32(),
                    lane_dataspace_id.as_u64(),
                    envelope.dataspace_id.as_u64()
                ))
                .into());
            }
            if !state_transaction
                .nexus
                .dataspace_catalog
                .entries()
                .iter()
                .any(|entry| entry.id == envelope.dataspace_id)
            {
                return Err(invalid_parameter(format!(
                    "unknown dataspace id {}",
                    envelope.dataspace_id.as_u64()
                ))
                .into());
            }

            let proposal_height = envelope.block_header.height().get();
            let verified_at_height = state_transaction.block_height();
            if proposal_height > verified_at_height {
                return Err(
                    invalid_parameter("lane relay proposal height is in the future").into(),
                );
            }
            let expected_incarnation = state_transaction
                .lane_incarnation_at_height(envelope.lane_id, proposal_height)
                .ok_or_else(|| {
                    invalid_parameter(format!(
                        "lane {} has no active incarnation at proposal height {proposal_height}",
                        envelope.lane_id.as_u32()
                    ))
                })?;
            if envelope.lane_incarnation != expected_incarnation {
                return Err(invalid_parameter(format!(
                        "lane {} relay incarnation does not match the active proposal-height incarnation",
                        envelope.lane_id.as_u32()
                    ))
                .into());
            }

            let manifest_root = envelope
                .manifest_root
                .ok_or_else(|| invalid_parameter("lane relay envelope is missing manifest_root"))?;
            if manifest_root.iter().all(|byte| *byte == 0) {
                return Err(invalid_parameter("lane relay manifest_root cannot be zeroed").into());
            }

            let proof_blob = self.proof_blob().clone();
            if proof_blob.payload.is_empty() {
                return Err(invalid_parameter("verified lane relay proof payload is empty").into());
            }
            let proof_payload_hash = CryptoHash::new(&proof_blob.payload);
            let Some(fastpq_material) = envelope.fastpq_proof.as_ref() else {
                return Err(
                    invalid_parameter("verified lane relay proof material is missing").into(),
                );
            };
            if fastpq_material.proof_digest != proof_payload_hash {
                return Err(invalid_parameter(
                    "verified lane relay proof digest does not match proof_blob payload",
                )
                .into());
            }

            let material_verified_at_height = fastpq_material.verified_at_height;
            if material_verified_at_height > verified_at_height {
                return Err(invalid_parameter(
                    "verified lane relay proof metadata height is in the future",
                )
                .into());
            }
            if let Some(expiry_slot) = proof_blob.expiry_slot
                && verified_at_height > expiry_slot
            {
                return Err(invalid_parameter(format!(
                    "verified lane relay proof expired at slot {expiry_slot}"
                ))
                .into());
            }
            let proof_envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof_blob.payload)
                .map_err(|err| {
                    invalid_parameter(format!(
                        "verified lane relay proof envelope decode failed: {err}"
                    ))
                })?;
            if proof_envelope.dsid != envelope.dataspace_id
                || proof_envelope.manifest_root != manifest_root
            {
                return Err(invalid_parameter(
                    "verified lane relay proof does not match the declared manifest_root",
                )
                .into());
            }
            let Some(binding) = proof_envelope.fastpq_binding.clone() else {
                return Err(invalid_parameter(
                    "verified lane relay proof is missing fastpq_binding",
                )
                .into());
            };
            if binding.source_dsid != envelope.dataspace_id.as_u64() {
                return Err(
                    invalid_parameter("verified lane relay proof source_dsid mismatch").into(),
                );
            }
            if binding.verified_effect_type != LANE_RELAY_FASTPQ_EFFECT_TYPE {
                return Err(invalid_parameter(
                    "verified lane relay proof effect must be lane_relay_block",
                )
                .into());
            }
            if binding.effect_binding.is_some() {
                return Err(invalid_parameter(
                    "verified lane relay block proof must not carry a business-effect binding",
                )
                .into());
            }
            let expected_claim_digest =
                lane_relay_fastpq_claim_digest(&envelope).map_err(|err| {
                    invalid_parameter(format!("verified lane relay claim digest failed: {err}"))
                })?;
            if binding.claim_digest != hex::encode(expected_claim_digest.as_ref()) {
                return Err(
                    invalid_parameter("verified lane relay proof claim_digest mismatch").into(),
                );
            }
            let verified_fastpq = fastpq_prover::verify_axt_proof_envelope(&proof_envelope)
                .map_err(|err| {
                    invariant_boxed(
                        format!("verified lane relay FASTPQ verification failed: {err}").into(),
                    )
                })?;
            let record_statement_digest = verified_fastpq.statement_digest;
            let record_proof_digest = verified_fastpq.proof_digest;
            let record_binding = binding;

            let record = VerifiedLaneRelayRecord::new(
                envelope,
                proof_payload_hash,
                record_statement_digest,
                record_proof_digest,
                verified_at_height,
                manifest_root,
                record_binding,
            );
            let key = verified_lane_relay_state_key(&record.relay_ref)?;
            let contract_map_key = verified_lane_relay_contract_map_state_key(&key)?;
            let encoded = encode_verified_lane_relay_record_state(&record)
                .map_err(|err| invalid_parameter(err))?;
            let contract_map_encoded =
                encode_verified_lane_relay_record_contract_map_state(&record)
                    .map_err(|err| invalid_parameter(err))?;

            for existing_key in [&key, &contract_map_key] {
                let Some(existing) = state_transaction
                    .world
                    .smart_contract_state
                    .get(existing_key)
                else {
                    continue;
                };
                let decoded = decode_verified_lane_relay_record_state(existing)
                    .map_err(|err| invalid_parameter(format!("stored {err}")))?;
                if decoded != record {
                    return Err(invariant("conflicting verified lane relay already exists").into());
                }
            }

            state_transaction
                .authenticate_finalized_lane_relay(&record.relay_envelope)
                .map_err(|err| {
                    invalid_parameter(format!("lane relay finality authentication failed: {err}"))
                })?;

            let mut inserted = false;
            if state_transaction
                .world
                .smart_contract_state
                .get(&key)
                .is_none()
            {
                state_transaction
                    .world
                    .smart_contract_state
                    .insert(key, encoded.clone());
                inserted = true;
            }
            if state_transaction
                .world
                .smart_contract_state
                .get(&contract_map_key)
                .is_none()
            {
                state_transaction
                    .world
                    .smart_contract_state
                    .insert(contract_map_key, contract_map_encoded);
                inserted = true;
            }
            if inserted {
                state_transaction.stage_verified_lane_relay_record(record);
                return Ok(());
            }

            state_transaction.stage_verified_lane_relay_record(record);
            Ok(())
        }
    }

    impl Execute for nexus::RegisterVerifiedFeeSponsorVaultAllocation {
        #[metrics(+"register_verified_fee_sponsor_vault_allocation")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            if !state_transaction.nexus.enabled {
                return Err(invariant(
                    "verified fee sponsor vault allocation requires nexus.enabled=true",
                ));
            }
            if *self.program_revision() == 0 {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation revision must be non-zero",
                ));
            }
            let program_id = self.program_id().clone();
            let revision_key =
                FeeSponsorProgramRevisionKey::new(program_id.clone(), *self.program_revision());
            let program = state_transaction
                .world
                .fee_sponsor_programs
                .get(&program_id)
                .cloned()
                .ok_or_else(|| {
                    invalid_fee_sponsor_program(
                        "verified fee sponsor vault allocation references an unknown program",
                    )
                })?;
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            if program.lifecycle != nexus_model::FeeSponsorProgramLifecycle::Active
                || program.active_revision != Some(*self.program_revision())
                || state_transaction
                    .world
                    .fee_sponsor_program_revisions
                    .get(&revision_key)
                    .is_none()
            {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation requires the exact active program revision",
                ));
            }
            let definition = state_transaction
                .world
                .asset_definitions
                .get(self.asset_definition_id())
                .ok_or_else(|| {
                    invalid_fee_sponsor_program(
                        "verified fee sponsor vault allocation references an unknown fee asset",
                    )
                })?;
            ensure_global_fee_sponsor_asset(definition, "verified fee sponsor vault allocation")?;
            if self.verified_allocation().is_zero() {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation must be positive",
                ));
            }
            let vault_key = nexus_model::FeeSponsorVaultKey {
                program_id: program_id.clone(),
                asset_definition_id: self.asset_definition_id().clone(),
            };
            let vault = state_transaction
                .world
                .fee_sponsor_vaults
                .get(&vault_key)
                .ok_or_else(|| {
                    invalid_fee_sponsor_program(
                        "verified fee sponsor vault allocation references an unfunded vault",
                    )
                })?;
            let verified_at_height = state_transaction.block_height();
            if *self.source_height() == 0
                || *self.source_height() > verified_at_height
                || self
                    .source_state_root()
                    .as_ref()
                    .iter()
                    .all(|byte| *byte == 0)
                || self.lease_id().as_ref().iter().all(|byte| *byte == 0)
            {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation has an invalid source height, state root, or lease id",
                ));
            }
            let expected_source_state_root = fee_sponsor_vault_source_state_root(
                &program_id,
                *self.program_revision(),
                self.asset_definition_id(),
                &vault.balance,
                *self.source_dataspace_id(),
                *self.source_height(),
            );
            if *self.source_state_root() != expected_source_state_root {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation source snapshot does not match the authoritative vault",
                ));
            }
            if *self.expires_at_height() < verified_at_height {
                return Err(invalid_fee_sponsor_program(format!(
                    "verified fee sponsor vault allocation expired at height {}",
                    self.expires_at_height()
                )));
            }
            if self.manifest_root().iter().all(|byte| *byte == 0) {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation manifest root cannot be zeroed",
                ));
            }

            let proof_blob = self.proof_blob().clone();
            if proof_blob.payload.is_empty() {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault allocation proof payload is empty",
                ));
            }
            if let Some(expiry_slot) = proof_blob.expiry_slot
                && verified_at_height > expiry_slot
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "verified fee sponsor vault allocation proof expired at slot {expiry_slot}",
                )));
            }
            let proof_envelope = norito::decode_canonical::<AxtProofEnvelope>(&proof_blob.payload)
                .map_err(|err| {
                    invalid_fee_sponsor_program(format!(
                        "verified fee sponsor vault allocation proof decode failed: {err}",
                    ))
                })?;
            if proof_envelope.dsid != *self.source_dataspace_id()
                || proof_envelope.manifest_root != *self.manifest_root()
            {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault proof source dataspace or manifest root mismatch",
                ));
            }
            if let Some(committed_amount) = proof_envelope.committed_amount {
                let expected = self
                    .verified_allocation()
                    .as_numeric()
                    .try_mantissa_u128()
                    .ok_or_else(|| {
                        invalid_fee_sponsor_program(
                            "verified fee sponsor vault allocation is outside the u128 proof domain",
                        )
                    })?;
                if self.verified_allocation().scale() != 0 || committed_amount != expected {
                    return Err(invalid_fee_sponsor_program(
                        "verified fee sponsor vault committed amount mismatch",
                    ));
                }
            }

            let claim = FeeSponsorVaultAllocationClaim {
                program_id: program_id.clone(),
                program_revision: *self.program_revision(),
                asset_definition_id: self.asset_definition_id().clone(),
                verified_allocation: self.verified_allocation().clone(),
                source_dataspace_id: *self.source_dataspace_id(),
                source_height: *self.source_height(),
                source_state_root: *self.source_state_root(),
                expires_at_height: *self.expires_at_height(),
                lease_id: *self.lease_id(),
            };
            let binding = proof_envelope.fastpq_binding.clone().ok_or_else(|| {
                invalid_fee_sponsor_program(
                    "verified fee sponsor vault proof is missing fastpq_binding",
                )
            })?;
            if binding.source_dsid != self.source_dataspace_id().as_u64()
                || binding.verified_effect_type != "fee_sponsor_vault_allocation"
            {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault proof has the wrong source or effect type",
                ));
            }
            let expected_claim_digest = fee_sponsor_vault_allocation_claim_digest(&claim);
            if binding.claim_digest != hex::encode(expected_claim_digest.as_ref()) {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault proof claim digest mismatch",
                ));
            }
            if binding
                .effect_binding
                .as_ref()
                .and_then(|effect| effect.source_asset_definition_id.as_deref())
                != Some(self.asset_definition_id().to_string().as_str())
            {
                return Err(invalid_fee_sponsor_program(
                    "verified fee sponsor vault proof asset binding mismatch",
                ));
            }

            let verified_fastpq = fastpq_prover::verify_axt_proof_envelope(&proof_envelope)
                .map_err(|err| {
                    invariant_boxed(
                        format!("verified fee sponsor vault FASTPQ verification failed: {err}",)
                            .into(),
                    )
                })?;
            let record = VerifiedFeeSponsorVaultAllocation::new(
                program_id.clone(),
                *self.program_revision(),
                self.asset_definition_id().clone(),
                self.verified_allocation().clone(),
                *self.source_dataspace_id(),
                *self.source_height(),
                *self.source_state_root(),
                *self.expires_at_height(),
                *self.lease_id(),
                CryptoHash::new(&proof_blob.payload),
                verified_fastpq.statement_digest,
                verified_fastpq.proof_digest,
                verified_at_height,
                *self.manifest_root(),
                binding,
            );
            let key = verified_fee_sponsor_vault_allocation_state_key(
                &program_id,
                self.asset_definition_id(),
                self.lease_id(),
            )?;
            let encoded = encode_verified_fee_sponsor_vault_allocation_state(&record)
                .map_err(invalid_fee_sponsor_program)?;

            for (existing_key, payload) in state_transaction.world.smart_contract_state.iter() {
                if !existing_key
                    .to_string()
                    .starts_with(VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX)
                {
                    continue;
                }
                let existing = decode_verified_fee_sponsor_vault_allocation_state(payload)
                    .map_err(invalid_fee_sponsor_program)?;
                if existing.lease_id == record.lease_id && existing != record {
                    return Err(invariant_boxed(
                        "fee sponsor vault spend lease id is already bound to another allocation"
                            .into(),
                    )
                    .into());
                }
                if fee_sponsor_vault_allocation_conflicts_on_live_route(
                    &existing,
                    &record,
                    verified_at_height,
                ) {
                    return Err(invalid_fee_sponsor_program(format!(
                        "fee sponsor vault route already has an unexpired spend lease through height {}",
                        existing.expires_at_height
                    )));
                }
            }
            if let Some(existing) = state_transaction.world.smart_contract_state.get(&key) {
                let existing = decode_verified_fee_sponsor_vault_allocation_state(existing)
                    .map_err(invalid_fee_sponsor_program)?;
                if existing == record {
                    return Ok(());
                }
                return Err(invariant(
                    "conflicting verified fee sponsor vault allocation already exists",
                )
                .into());
            }
            if let Some(activation) = program.scheduled_activation
                && record.expires_at_height >= activation.activate_at_height
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor vault spend lease must expire before scheduled revision activation height {}",
                    activation.activate_at_height
                )));
            }
            let locked = locked_fee_sponsor_vault_capacity(
                &state_transaction.world,
                &program_id,
                self.asset_definition_id(),
                verified_at_height,
            )
            .map_err(invalid_fee_sponsor_program)?;
            let required = locked
                .checked_add(self.verified_allocation())
                .map_err(|_| {
                    invalid_fee_sponsor_program(
                        "verified fee sponsor vault allocation lock arithmetic overflow",
                    )
                })?;
            if required > vault.balance {
                return Err(invalid_fee_sponsor_program(format!(
                    "verified fee sponsor vault allocations exceed source capacity: requires {required}, available {}",
                    vault.balance
                )));
            }
            state_transaction
                .world
                .smart_contract_state
                .insert(key, encoded);
            Ok(())
        }
    }

    fn invalid_fee_sponsor_program(message: impl Into<String>) -> Error {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message.into().into(),
        ))
    }

    fn load_fee_sponsor_program(
        program_id: &nexus_model::FeeSponsorProgramId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<nexus_model::FeeSponsorProgram, Error> {
        state_transaction
            .world
            .fee_sponsor_programs
            .get(program_id)
            .cloned()
            .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor program not found"))
    }

    fn ensure_global_fee_sponsor_asset(
        definition: &AssetDefinition,
        operation: &str,
    ) -> Result<(), Error> {
        if definition.balance_scope_policy() == AssetBalancePolicy::Global {
            return Ok(());
        }

        // TODO: Carry balance scope through sponsor vault keys, queue reservations, relay leases,
        // and settlement accounting before permitting DataspaceRestricted sponsorship.
        Err(invalid_fee_sponsor_program(format!(
            "{operation} requires global-balance fee assets; `{}` is DataspaceRestricted",
            definition.id()
        )))
    }

    #[derive(Clone, Copy)]
    enum SponsorGrant {
        Manage,
        Enroll,
        Withdraw,
    }

    fn has_fee_sponsor_permission(
        authority: &AccountId,
        program_id: &nexus_model::FeeSponsorProgramId,
        kind: SponsorGrant,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> bool {
        let matches = |permission: &Permission| match kind {
            SponsorGrant::Manage => CanManageFeeSponsorProgram::try_from(permission)
                .is_ok_and(|token| token.sponsor.subject_id() == program_id.sponsor.subject_id()),
            SponsorGrant::Enroll => CanEnrollFeeSponsorProgram::try_from(permission)
                .is_ok_and(|token| &token.program_id == program_id),
            SponsorGrant::Withdraw => CanWithdrawFeeSponsorProgram::try_from(permission)
                .is_ok_and(|token| &token.program_id == program_id),
        };
        state_transaction
            .world
            .account_permissions
            .get(authority)
            .is_some_and(|permissions| permissions.iter().any(&matches))
            || state_transaction
                .world
                .account_roles_iter(authority)
                .filter_map(|role_id| state_transaction.world.roles.get(role_id))
                .any(|role| role.permissions.iter().any(&matches))
    }

    fn ensure_fee_sponsor_program_owner(
        authority: &AccountId,
        program_id: &nexus_model::FeeSponsorProgramId,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if authority != &program_id.sponsor
            && !has_fee_sponsor_permission(
                authority,
                program_id,
                SponsorGrant::Manage,
                state_transaction,
            )
        {
            return Err(invariant_boxed(
                format!("authority `{authority}` cannot manage fee sponsor program `{program_id}`")
                    .into(),
            ));
        }
        Ok(())
    }

    fn ensure_sponsor(
        authority: &AccountId,
        program_id: &nexus_model::FeeSponsorProgramId,
        kind: SponsorGrant,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if ensure_fee_sponsor_program_owner(authority, program_id, state_transaction).is_ok() {
            return Ok(());
        }
        if has_fee_sponsor_permission(authority, program_id, kind, state_transaction) {
            Ok(())
        } else {
            let message = match kind {
                SponsorGrant::Enroll => format!(
                    "authority `{authority}` cannot manage enrollments for fee sponsor program `{program_id}`"
                ),
                SponsorGrant::Withdraw => format!(
                    "authority `{authority}` cannot withdraw from fee sponsor program `{program_id}`"
                ),
                SponsorGrant::Manage => {
                    return ensure_fee_sponsor_program_owner(
                        authority,
                        program_id,
                        state_transaction,
                    );
                }
            };
            Err(invariant_boxed(message.into()))
        }
    }

    fn validate_fee_sponsor_revision(
        revision: &nexus_model::FeeSponsorProgramRevision,
        state_transaction: &StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        use nexus_model::{FeeSponsorRuleEffect, FeeSponsorRuleSelector};

        revision
            .validate()
            .map_err(|error| invalid_fee_sponsor_program(error.to_string()))?;
        if revision.revision == 0 {
            return Err(invalid_fee_sponsor_program(
                "fee sponsor program revision must be non-zero",
            ));
        }
        if revision.rules.is_empty()
            || !revision
                .rules
                .iter()
                .any(|rule| rule.effect == FeeSponsorRuleEffect::Allow)
        {
            return Err(invalid_fee_sponsor_program(
                "fee sponsor program revision must contain an allow rule",
            ));
        }
        let mut rule_ids = BTreeSet::new();
        for rule in &revision.rules {
            if !rule_ids.insert(rule.id.clone()) {
                return Err(invalid_fee_sponsor_program(format!(
                    "duplicate fee sponsor rule id `{}`",
                    rule.id
                )));
            }
            if rule.selectors.is_empty() {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor rule `{}` has no selectors",
                    rule.id
                )));
            }
            for selector in &rule.selectors {
                match selector {
                    FeeSponsorRuleSelector::NativeInstruction(selector) => {
                        if selector.wire_id.trim().is_empty()
                            || !iroha_data_model::isi::registry::is_instruction_wire_id_registered(
                                &selector.wire_id,
                            )
                        {
                            return Err(invalid_fee_sponsor_program(format!(
                                "fee sponsor rule `{}` references unknown instruction wire id `{}`",
                                rule.id, selector.wire_id
                            )));
                        }
                        if let Some(asset_definition_id) = &selector.asset_definition_id
                            && state_transaction
                                .world
                                .asset_definitions
                                .get(asset_definition_id)
                                .is_none()
                        {
                            return Err(invalid_fee_sponsor_program(format!(
                                "fee sponsor rule `{}` references unknown asset definition `{asset_definition_id}`",
                                rule.id
                            )));
                        }
                    }
                    FeeSponsorRuleSelector::ContractCall(selector) => {
                        if state_transaction
                            .world
                            .contract_instances
                            .get(&selector.contract_address)
                            != Some(&selector.code_hash)
                        {
                            return Err(invalid_fee_sponsor_program(format!(
                                "fee sponsor rule `{}` contract selector does not match a live address/code binding",
                                rule.id
                            )));
                        }
                        if selector
                            .entrypoints
                            .iter()
                            .any(|entrypoint| entrypoint.trim().is_empty())
                        {
                            return Err(invalid_fee_sponsor_program(format!(
                                "fee sponsor rule `{}` contains an empty contract entrypoint",
                                rule.id
                            )));
                        }
                    }
                    FeeSponsorRuleSelector::Multisig(_) => {}
                    FeeSponsorRuleSelector::Ivm(_) | FeeSponsorRuleSelector::IvmProved(_) => {}
                }
            }
        }

        if revision.asset_budgets.is_empty() {
            return Err(invalid_fee_sponsor_program(
                "fee sponsor program revision must contain an asset budget",
            ));
        }
        let mut previous_asset = None;
        for budget in &revision.asset_budgets {
            if previous_asset
                .as_ref()
                .is_some_and(|previous| previous >= &budget.asset_definition_id)
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor asset budgets must be uniquely sorted by asset definition",
                ));
            }
            previous_asset = Some(budget.asset_definition_id.clone());
            let definition = state_transaction
                .world
                .asset_definitions
                .get(&budget.asset_definition_id)
                .ok_or_else(|| {
                    invalid_fee_sponsor_program(format!(
                        "fee sponsor budget references unknown asset definition `{}`",
                        budget.asset_definition_id
                    ))
                })?;
            ensure_global_fee_sponsor_asset(definition, "fee sponsor program revision")?;
            if budget.per_transaction.is_zero()
                || budget.per_block.is_zero()
                || budget.per_program_epoch.is_zero()
                || budget.per_beneficiary_epoch.is_zero()
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor budget for `{}` contains a zero spending limit",
                    budget.asset_definition_id
                )));
            }
            if budget.per_transaction > budget.per_block
                || budget.per_transaction > budget.per_program_epoch
                || budget.per_transaction > budget.per_beneficiary_epoch
                || budget.per_beneficiary_epoch > budget.per_program_epoch
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor budget limits for `{}` are internally inconsistent",
                    budget.asset_definition_id
                )));
            }
        }
        Ok(())
    }

    fn fee_sponsor_asset_scope(
        definition: &AssetDefinition,
        dataspace: nexus_model::DataSpaceId,
    ) -> AssetBalanceScope {
        match definition.balance_scope_policy() {
            AssetBalancePolicy::Global => AssetBalanceScope::Global,
            AssetBalancePolicy::DataspaceRestricted => AssetBalanceScope::Dataspace(dataspace),
        }
    }

    impl Execute for nexus::CreateFeeSponsorProgram {
        #[metrics(+"create_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::FeeSponsorProgramLifecycle;

            let program = self.program().clone();
            ensure_fee_sponsor_program_owner(authority, &program.id, state_transaction)?;
            if state_transaction
                .world
                .accounts
                .get(&program.id.sponsor)
                .is_none()
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "unknown fee sponsor account `{}`",
                    program.id.sponsor
                )));
            }
            if program.lifecycle != FeeSponsorProgramLifecycle::Staged
                || program.active_revision.is_some()
                || program.staged_revision.is_some()
                || program.scheduled_activation.is_some()
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor programs must be created staged with no revisions",
                ));
            }
            if state_transaction
                .world
                .fee_sponsor_programs
                .get(&program.id)
                .is_some()
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program already exists or is a closed tombstone",
                ));
            }
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program.id.clone(), program);
            Ok(())
        }
    }

    impl Execute for nexus::StageFeeSponsorProgramRevision {
        #[metrics(+"stage_fee_sponsor_program_revision")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::FeeSponsorProgramLifecycle;

            let revision = self.revision().clone();
            ensure_fee_sponsor_program_owner(authority, &revision.program_id, state_transaction)?;
            let mut program = load_fee_sponsor_program(&revision.program_id, state_transaction)?;
            if matches!(
                program.lifecycle,
                FeeSponsorProgramLifecycle::Closing | FeeSponsorProgramLifecycle::Closed
            ) {
                return Err(invalid_fee_sponsor_program(
                    "closing or closed fee sponsor program cannot stage revisions",
                ));
            }
            if program.staged_revision.is_some() || program.scheduled_activation.is_some() {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program already has a staged revision",
                ));
            }
            if state_transaction
                .world
                .fee_sponsor_program_revisions
                .get(&FeeSponsorProgramRevisionKey::new(
                    revision.program_id.clone(),
                    revision.revision,
                ))
                .is_some()
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program revision is immutable and already exists",
                ));
            }
            if program
                .active_revision
                .is_some_and(|active| revision.revision <= active)
            {
                return Err(invalid_fee_sponsor_program(
                    "staged fee sponsor program revision must increase monotonically",
                ));
            }
            validate_fee_sponsor_revision(&revision, state_transaction)?;
            state_transaction
                .world
                .fee_sponsor_program_revisions
                .insert(
                    FeeSponsorProgramRevisionKey::new(
                        revision.program_id.clone(),
                        revision.revision,
                    ),
                    revision.clone(),
                );
            program.staged_revision = Some(revision.revision);
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program.id.clone(), program);
            Ok(())
        }
    }

    impl Execute for nexus::ActivateFeeSponsorProgramRevision {
        #[metrics(+"activate_fee_sponsor_program_revision")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::{
                FeeSponsorEligibility, FeeSponsorProgramActivation, FeeSponsorProgramLifecycle,
            };

            let program_id = self.program_id().clone();
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            if *self.activate_at_height() < state_transaction.block_height() {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor revision activation height cannot precede executing block height {}",
                    state_transaction.block_height()
                )));
            }
            let mut program = load_fee_sponsor_program(&program_id, state_transaction)?;
            if program.staged_revision != Some(*self.revision()) {
                return Err(invalid_fee_sponsor_program(
                    "requested fee sponsor revision is not staged",
                ));
            }
            if matches!(
                program.lifecycle,
                FeeSponsorProgramLifecycle::Closing | FeeSponsorProgramLifecycle::Closed
            ) {
                return Err(invalid_fee_sponsor_program(
                    "closing or closed fee sponsor program cannot activate",
                ));
            }
            let revision = state_transaction
                .world
                .fee_sponsor_program_revisions
                .get(&FeeSponsorProgramRevisionKey::new(
                    program_id.clone(),
                    *self.revision(),
                ))
                .cloned()
                .ok_or_else(|| invalid_fee_sponsor_program("staged revision record is missing"))?;
            for budget in &revision.asset_budgets {
                let vault_key = nexus_model::FeeSponsorVaultKey {
                    program_id: program_id.clone(),
                    asset_definition_id: budget.asset_definition_id.clone(),
                };
                let minimum = budget
                    .reserve_floor
                    .checked_add(&budget.per_transaction)
                    .map_err(|_| {
                        invalid_fee_sponsor_program("fee sponsor readiness sum overflow")
                    })?;
                let balance = state_transaction
                    .world
                    .fee_sponsor_vaults
                    .get(&vault_key)
                    .map_or_else(Quantity::zero, |vault| vault.balance.clone());
                if balance < minimum {
                    return Err(invalid_fee_sponsor_program(format!(
                        "fee sponsor vault `{}` requires at least {minimum} before activation; available {balance}",
                        budget.asset_definition_id
                    )));
                }
            }
            let has_enrollment = state_transaction
                .world
                .fee_sponsor_enrollments
                .iter()
                .any(|(key, _)| key.program_id == program_id);
            let is_route_default = state_transaction
                .nexus
                .dataspace_fee_sponsor_program_ids
                .values()
                .any(|default| default == &program_id);
            if !has_enrollment
                && (revision.eligibility == FeeSponsorEligibility::EnrolledOnly
                    || !is_route_default)
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program has no eligible beneficiary or exact route-default binding",
                ));
            }
            let safe_activation_height = fee_sponsor_revision_safe_activation_height(
                &state_transaction.world,
                &program_id,
                revision.revision,
                state_transaction.block_height(),
                *self.activate_at_height(),
            )
            .map_err(invalid_fee_sponsor_program)?;
            if safe_activation_height == state_transaction.block_height() {
                program.active_revision = Some(revision.revision);
                program.staged_revision = None;
                program.scheduled_activation = None;
                program.lifecycle = FeeSponsorProgramLifecycle::Active;
            } else {
                program.scheduled_activation = Some(FeeSponsorProgramActivation {
                    revision: revision.revision,
                    activate_at_height: safe_activation_height,
                });
            }
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program_id, program);
            Ok(())
        }
    }

    impl Execute for nexus::PauseFeeSponsorProgram {
        #[metrics(+"pause_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::FeeSponsorProgramLifecycle;

            let program_id = self.program_id().clone();
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            let mut program = load_fee_sponsor_program(&program_id, state_transaction)?;
            if program.lifecycle != FeeSponsorProgramLifecycle::Active {
                return Err(invalid_fee_sponsor_program(
                    "only an active fee sponsor program can be paused",
                ));
            }
            program.lifecycle = FeeSponsorProgramLifecycle::Paused;
            program.scheduled_activation = None;
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program_id, program);
            Ok(())
        }
    }

    impl Execute for nexus::BeginCloseFeeSponsorProgram {
        #[metrics(+"begin_close_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::FeeSponsorProgramLifecycle;

            let program_id = self.program_id().clone();
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            let mut program = load_fee_sponsor_program(&program_id, state_transaction)?;
            if program.lifecycle != FeeSponsorProgramLifecycle::Paused {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program must be paused before closing",
                ));
            }
            program.lifecycle = FeeSponsorProgramLifecycle::Closing;
            program.staged_revision = None;
            program.scheduled_activation = None;
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program_id, program);
            Ok(())
        }
    }

    impl Execute for nexus::CloseFeeSponsorProgram {
        #[metrics(+"close_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::FeeSponsorProgramLifecycle;

            let program_id = self.program_id().clone();
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            let mut program = load_fee_sponsor_program(&program_id, state_transaction)?;
            if program.lifecycle != FeeSponsorProgramLifecycle::Closing {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program must be closing before final closure",
                ));
            }
            if state_transaction
                .world
                .fee_sponsor_enrollments
                .iter()
                .any(|(key, _)| key.program_id == program_id)
                || state_transaction
                    .world
                    .fee_sponsor_vaults
                    .iter()
                    .any(|(key, vault)| key.program_id == program_id && !vault.balance.is_zero())
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program cannot close until enrollments and vaults are empty",
                ));
            }
            if fee_sponsor_program_has_unsettled_relay_usage(&state_transaction.world, &program_id)
                .map_err(invalid_fee_sponsor_program)?
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program cannot close while relay receipts remain unsettled",
                ));
            }
            program.lifecycle = FeeSponsorProgramLifecycle::Closed;
            program.active_revision = None;
            program.staged_revision = None;
            program.scheduled_activation = None;
            state_transaction
                .world
                .fee_sponsor_programs
                .insert(program_id, program);
            Ok(())
        }
    }

    impl Execute for nexus::EnrollFeeSponsorBeneficiary {
        #[metrics(+"enroll_fee_sponsor_beneficiary")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::{
                FeeSponsorEnrollment, FeeSponsorEnrollmentKey, FeeSponsorProgramLifecycle,
            };

            let program_id = self.program_id().clone();
            ensure_sponsor(
                authority,
                &program_id,
                SponsorGrant::Enroll,
                state_transaction,
            )?;
            let program = state_transaction
                .world
                .fee_sponsor_programs
                .get(&program_id)
                .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor program not found"))?;
            if program.lifecycle == FeeSponsorProgramLifecycle::Closed {
                return Err(invalid_fee_sponsor_program(
                    "closed fee sponsor program cannot enroll beneficiaries",
                ));
            }
            if state_transaction
                .world
                .accounts
                .get(self.beneficiary())
                .is_none()
            {
                return Err(invalid_fee_sponsor_program(format!(
                    "unknown fee sponsor beneficiary `{}`",
                    self.beneficiary()
                )));
            }
            let key = FeeSponsorEnrollmentKey {
                program_id,
                beneficiary: self.beneficiary().clone(),
            };
            if state_transaction
                .world
                .fee_sponsor_enrollments
                .get(&key)
                .is_none()
            {
                state_transaction.world.fee_sponsor_enrollments.insert(
                    key.clone(),
                    FeeSponsorEnrollment {
                        key,
                        enrolled_at_height: state_transaction.block_height(),
                    },
                );
            }
            Ok(())
        }
    }

    impl Execute for nexus::UnenrollFeeSponsorBeneficiary {
        #[metrics(+"unenroll_fee_sponsor_beneficiary")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let program_id = self.program_id().clone();
            ensure_sponsor(
                authority,
                &program_id,
                SponsorGrant::Enroll,
                state_transaction,
            )?;
            if state_transaction
                .world
                .fee_sponsor_programs
                .get(&program_id)
                .is_none()
            {
                return Err(invalid_fee_sponsor_program("fee sponsor program not found"));
            }
            state_transaction.world.fee_sponsor_enrollments.remove(
                nexus_model::FeeSponsorEnrollmentKey {
                    program_id,
                    beneficiary: self.beneficiary().clone(),
                },
            );
            Ok(())
        }
    }

    impl Execute for nexus::FundFeeSponsorProgram {
        #[metrics(+"fund_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::{FeeSponsorProgramLifecycle, FeeSponsorVault, FeeSponsorVaultKey};

            let program_id = self.program_id().clone();
            ensure_fee_sponsor_program_owner(authority, &program_id, state_transaction)?;
            if self.amount().is_zero() {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor vault funding amount must be positive",
                ));
            }
            let program = load_fee_sponsor_program(&program_id, state_transaction)?;
            if matches!(
                program.lifecycle,
                FeeSponsorProgramLifecycle::Closing | FeeSponsorProgramLifecycle::Closed
            ) {
                return Err(invalid_fee_sponsor_program(
                    "closing or closed fee sponsor program cannot be funded",
                ));
            }
            let definition = state_transaction
                .world
                .asset_definitions
                .get(self.asset_definition_id())
                .cloned()
                .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor vault asset not found"))?;
            ensure_global_fee_sponsor_asset(&definition, "fee sponsor vault funding")?;
            if state_transaction
                .world
                .accounts
                .get(
                    &state_transaction
                        .nexus
                        .fees
                        .sponsor_vault_custody_account_id,
                )
                .is_none()
            {
                return Err(invalid_fee_sponsor_program(
                    "configured sponsor vault custody account is not registered",
                ));
            }
            let dataspace = state_transaction
                .current_dataspace_id
                .unwrap_or(nexus_model::DataSpaceId::UNIVERSAL);
            let source = AssetId::with_scope(
                self.asset_definition_id().clone(),
                program_id.sponsor.clone(),
                fee_sponsor_asset_scope(&definition, dataspace),
            );
            Transfer::<Asset, Quantity, Account>::asset_quantity(
                source,
                self.amount().clone(),
                state_transaction
                    .nexus
                    .fees
                    .sponsor_vault_custody_account_id
                    .clone(),
            )
            .execute(authority, state_transaction)?;

            let key = FeeSponsorVaultKey {
                program_id: program_id.clone(),
                asset_definition_id: self.asset_definition_id().clone(),
            };
            let balance = state_transaction
                .world
                .fee_sponsor_vaults
                .get(&key)
                .map_or_else(Quantity::zero, |vault| vault.balance.clone())
                .checked_add(self.amount())
                .map_err(|_| invalid_fee_sponsor_program("fee sponsor vault balance overflow"))?;
            state_transaction
                .world
                .fee_sponsor_vaults
                .insert(key.clone(), FeeSponsorVault { key, balance });
            Ok(())
        }
    }

    impl Execute for nexus::WithdrawFeeSponsorProgram {
        #[metrics(+"withdraw_fee_sponsor_program")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            use nexus_model::{FeeSponsorProgramLifecycle, FeeSponsorVaultKey};

            let program_id = self.program_id().clone();
            ensure_sponsor(
                authority,
                &program_id,
                SponsorGrant::Withdraw,
                state_transaction,
            )?;
            if self.amount().is_zero() {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor vault withdrawal amount must be positive",
                ));
            }
            let program = state_transaction
                .world
                .fee_sponsor_programs
                .get(&program_id)
                .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor program not found"))?;
            if !matches!(
                program.lifecycle,
                FeeSponsorProgramLifecycle::Paused | FeeSponsorProgramLifecycle::Closing
            ) {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program must be paused or closing before withdrawal",
                ));
            }
            if program.scheduled_activation.is_some() {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor program cannot withdraw while activation is scheduled",
                ));
            }
            if state_transaction
                .world
                .accounts
                .get(self.destination())
                .is_none()
            {
                return Err(invalid_fee_sponsor_program(
                    "fee sponsor vault withdrawal destination is not registered",
                ));
            }
            let definition = state_transaction
                .world
                .asset_definitions
                .get(self.asset_definition_id())
                .cloned()
                .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor vault asset not found"))?;
            let key = FeeSponsorVaultKey {
                program_id: program_id.clone(),
                asset_definition_id: self.asset_definition_id().clone(),
            };
            let mut vault = state_transaction
                .world
                .fee_sponsor_vaults
                .get(&key)
                .cloned()
                .ok_or_else(|| invalid_fee_sponsor_program("fee sponsor vault is not funded"))?;
            let remaining = vault
                .balance
                .checked_sub(self.amount())
                .map_err(|_| invalid_fee_sponsor_program("fee sponsor vault is insufficient"))?;
            let locked = locked_fee_sponsor_vault_capacity(
                &state_transaction.world,
                &program_id,
                self.asset_definition_id(),
                state_transaction.block_height(),
            )
            .map_err(invalid_fee_sponsor_program)?;
            if remaining < locked {
                return Err(invalid_fee_sponsor_program(format!(
                    "fee sponsor vault withdrawal would consume {locked} of unexpired relay allocation capacity"
                )));
            }
            vault.balance = remaining;
            let dataspace = state_transaction
                .current_dataspace_id
                .unwrap_or(nexus_model::DataSpaceId::UNIVERSAL);
            let source = AssetId::with_scope(
                self.asset_definition_id().clone(),
                state_transaction
                    .nexus
                    .fees
                    .sponsor_vault_custody_account_id
                    .clone(),
                fee_sponsor_asset_scope(&definition, dataspace),
            );
            asset_isi::execute_fee_sponsor_custody_transfer(
                state_transaction,
                authority,
                source,
                self.destination().clone(),
                self.amount().clone(),
            )?;
            if vault.balance.is_zero() {
                state_transaction.world.fee_sponsor_vaults.remove(key);
            } else {
                state_transaction
                    .world
                    .fee_sponsor_vaults
                    .insert(key, vault);
            }
            Ok(())
        }
    }

    fn parse_config_asset_definition_id(
        world: &impl crate::state::WorldReadOnly,
        raw: &str,
        now_ms: u64,
    ) -> Option<AssetDefinitionId> {
        crate::block::parse_asset_definition_literal_with_world(world, raw, now_ms)
    }

    fn is_permission_domain_associated(permission: &Permission, domain_id: &DomainId) -> bool {
        let asset_definition_matches_domain = |asset_definition: &AssetDefinitionId| -> bool {
            asset_definition.try_domain() == Some(domain_id)
        };
        if let Ok(permission) = CanUnregisterDomain::try_from(permission) {
            return &permission.domain == domain_id;
        }
        if let Ok(permission) = CanModifyDomainMetadata::try_from(permission) {
            return &permission.domain == domain_id;
        }
        if let Ok(permission) = CanRegisterAccount::try_from(permission) {
            return &permission.domain == domain_id;
        }
        if let Ok(permission) = CanUnregisterAssetDefinition::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanModifyAssetDefinitionMetadata::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanMintAssetWithDefinition::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanBurnAssetWithDefinition::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanTransferAssetWithDefinition::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanModifyAssetMetadataWithDefinition::try_from(permission) {
            return asset_definition_matches_domain(&permission.asset_definition);
        }
        if let Ok(permission) = CanMintAsset::try_from(permission) {
            return asset_definition_matches_domain(permission.asset.definition());
        }
        if let Ok(permission) = CanBurnAsset::try_from(permission) {
            return asset_definition_matches_domain(permission.asset.definition());
        }
        if let Ok(permission) = CanTransferAsset::try_from(permission) {
            return asset_definition_matches_domain(permission.asset.definition());
        }
        if let Ok(permission) = CanModifyAssetMetadata::try_from(permission) {
            return asset_definition_matches_domain(permission.asset.definition());
        }
        if let Ok(permission) = CanRegisterNft::try_from(permission) {
            return &permission.domain == domain_id;
        }
        if let Ok(permission) = CanUnregisterNft::try_from(permission) {
            return permission.nft.domain() == domain_id;
        }
        if let Ok(permission) = CanTransferNft::try_from(permission) {
            return permission.nft.domain() == domain_id;
        }
        if let Ok(permission) = CanModifyNftMetadata::try_from(permission) {
            return permission.nft.domain() == domain_id;
        }

        false
    }

    fn remove_domain_associated_permissions(
        state_transaction: &mut StateTransaction<'_, '_>,
        domain_id: &DomainId,
    ) {
        let account_ids: Vec<AccountId> = state_transaction
            .world
            .account_permissions
            .iter()
            .map(|(account_id, _)| account_id.clone())
            .collect();

        for account_id in account_ids {
            let should_remove = state_transaction
                .world
                .account_permissions
                .get(&account_id)
                .is_some_and(|permissions| {
                    permissions
                        .iter()
                        .any(|permission| is_permission_domain_associated(permission, domain_id))
                });
            if !should_remove {
                continue;
            }

            let remove_entry = if let Some(permissions) = state_transaction
                .world
                .account_permissions
                .get_mut(&account_id)
            {
                permissions
                    .retain(|permission| !is_permission_domain_associated(permission, domain_id));
                permissions.is_empty()
            } else {
                false
            };

            if remove_entry {
                state_transaction
                    .world
                    .account_permissions
                    .remove(account_id.clone());
            }

            state_transaction.invalidate_permission_cache_for_account(&account_id);
        }

        let role_ids: Vec<RoleId> = state_transaction
            .world
            .roles
            .iter()
            .map(|(role_id, _)| role_id.clone())
            .collect();

        for role_id in role_ids {
            let should_remove = state_transaction
                .world
                .roles
                .get(&role_id)
                .is_some_and(|role| {
                    role.permissions()
                        .any(|permission| is_permission_domain_associated(permission, domain_id))
                });
            if !should_remove {
                continue;
            }

            let impacted_accounts = state_transaction.accounts_with_role(&role_id);

            if let Some(role) = state_transaction.world.roles.get_mut(&role_id) {
                role.permissions
                    .retain(|permission| !is_permission_domain_associated(permission, domain_id));
                role.permission_epochs
                    .retain(|permission, _| role.permissions.contains(permission));
            }

            if !impacted_accounts.is_empty() {
                state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());
            }
        }
    }

    impl Execute for Unregister<Domain> {
        #[metrics("unregister_domain")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let domain_id = self.object().clone();

            let relabeled_accounts: Vec<AccountId> = state_transaction
                .world
                .accounts_in_domain_iter(&domain_id)
                .map(|account| account.id().clone())
                .collect();
            let remove_asset_definitions: Vec<AssetDefinitionId> = state_transaction
                .world
                .asset_definitions_in_domain_iter(&domain_id)
                .map(|ad| ad.id().clone())
                .collect();
            let orchard_pool_references =
                crate::privacy_state::load_privacy_orchard_pool_references_v1(
                    &state_transaction.world.privacy_commitments,
                )
                .map_err(|message| {
                    invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: persisted Orchard pool state is invalid: {message}"
                        )
                        .into(),
                    )
                })?;
            if let Some(reference) = orchard_pool_references.iter().find(|reference| {
                remove_asset_definitions.contains(reference.asset_definition_id())
            }) {
                return Err(invariant_boxed(
                    format!(
                        "cannot unregister domain {domain_id}: asset definition {} backs governed Orchard pool {:?}",
                        reference.asset_definition_id(),
                        reference.namespace()
                    )
                    .into(),
                )
                .into());
            }

            for account_id in &relabeled_accounts {
                if account_id == &state_transaction.gov.bond_escrow_account
                    || account_id == &state_transaction.gov.slash_receiver_account
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: account {account_id} is configured as active governance bond custody; update governance config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some((referendum_id, _)) = state_transaction
                    .world
                    .governance_locks
                    .iter()
                    .find(|(_, locks)| {
                        locks.locks.values().any(|record| {
                            record.custody.as_ref().is_some_and(|custody| {
                                custody.bond_escrow_account == *account_id
                                    || custody.slash_receiver_account == *account_id
                            })
                        })
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: account {account_id} is retained by immutable governance lock custody (referendum {referendum_id}); clear the governance locks first"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some((proposal_id, _)) = state_transaction
                    .world
                    .governance_proposals
                    .iter()
                    .find(|(_, proposal)| {
                        matches!(
                            proposal.status,
                            GovernanceProposalStatus::Proposed | GovernanceProposalStatus::Approved
                        ) && validation_fee_plain_electorate_rules(&proposal.kind).is_some_and(
                            |rules| {
                                rules.bond_escrow_account == *account_id
                                    || rules.slash_receiver_account == *account_id
                            },
                        )
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: account {account_id} is retained by immutable validation-fee proposal custody (proposal {proposal_id:?}); reject or supersede the proposal first"
                        )
                        .into(),
                    )
                    .into());
                }
            }
            for asset_definition_id in &remove_asset_definitions {
                if let Some((referendum_id, _)) = state_transaction
                    .world
                    .governance_locks
                    .iter()
                    .find(|(_, locks)| {
                        locks.locks.values().any(|record| {
                            record.custody.as_ref().is_some_and(|custody| {
                                custody.asset_definition_id == *asset_definition_id
                            })
                        })
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is retained by immutable governance lock custody (referendum {referendum_id}); clear the governance locks first"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some((proposal_id, _)) = state_transaction
                    .world
                    .governance_proposals
                    .iter()
                    .find(|(_, proposal)| {
                        matches!(
                            proposal.status,
                            GovernanceProposalStatus::Proposed | GovernanceProposalStatus::Approved
                        ) && validation_fee_plain_electorate_rules(&proposal.kind)
                            .is_some_and(|rules| rules.voting_asset_id == *asset_definition_id)
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is retained by immutable validation-fee proposal custody (proposal {proposal_id:?}); reject or supersede the proposal first"
                        )
                        .into(),
                    )
                    .into());
                }
            }

            remove_domain_associated_permissions(state_transaction, &domain_id);

            state_transaction
                .world
                .domain_endorsement_policies
                .remove(domain_id.clone());

            let mut endorsement_hashes = BTreeSet::new();
            if let Some(hashes) = state_transaction
                .world
                .domain_endorsements_by_domain
                .remove(domain_id.clone())
            {
                endorsement_hashes.extend(hashes);
            }
            for (hash, record) in state_transaction.world.domain_endorsements.iter() {
                if record.endorsement.domain_id == domain_id {
                    endorsement_hashes.insert(*hash);
                }
            }
            for hash in endorsement_hashes {
                state_transaction.world.domain_endorsements.remove(hash);
            }

            let remove_nfts: BTreeSet<NftId> = state_transaction
                .world
                .nfts_in_domain_iter(&domain_id)
                .map(|nft| nft.id().clone())
                .collect();

            if let Some(rwa_id) = state_transaction
                .world
                .rwas_in_domain_iter(&domain_id)
                .map(|rwa| rwa.id().clone())
                .next()
            {
                return Err(invariant_boxed(
                    format!(
                        "cannot unregister domain {domain_id}: RWA {rwa_id} still exists in the domain; transfer or redeem all RWAs first"
                    )
                    .into(),
                )
                .into());
            }

            for nft_id in remove_nfts {
                crate::smartcontracts::isi::nft::isi::remove_nft_associated_permissions(
                    state_transaction,
                    &nft_id,
                );
                state_transaction.world.remove_nft_entry(&nft_id);
                state_transaction
                    .world
                    .emit_events(Some(DomainEvent::Nft(NftEvent::Deleted(nft_id))));
            }

            for asset_definition_id in &remove_asset_definitions {
                if asset_definition_id == &state_transaction.gov.voting_asset_id {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as governance voting asset definition (`gov.voting_asset_id`); update governance config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id == &state_transaction.gov.citizenship_asset_id {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as governance citizenship asset definition (`gov.citizenship_asset_id`); update governance config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id == &state_transaction.gov.parliament_eligibility_asset_id {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as governance parliament eligibility asset definition (`gov.parliament_eligibility_asset_id`); update governance config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id
                    == &state_transaction
                        .gov
                        .viral_incentives
                        .reward_asset_definition_id
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as governance viral reward asset definition (`gov.viral_incentives.reward_asset_definition_id`); update governance config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id == &state_transaction.oracle.economics.reward_asset {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as oracle reward asset definition (`oracle.economics.reward_asset`); update oracle config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id == &state_transaction.oracle.economics.slash_asset {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as oracle slash asset definition (`oracle.economics.slash_asset`); update oracle config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if asset_definition_id == &state_transaction.oracle.economics.dispute_bond_asset {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as oracle dispute bond asset definition (`oracle.economics.dispute_bond_asset`); update oracle config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if parse_config_asset_definition_id(
                    &state_transaction.world,
                    &state_transaction.nexus.fees.fee_asset_id,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .is_some_and(|configured| &configured == asset_definition_id)
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as nexus fee asset definition (`nexus.fees.fee_asset_id`); update nexus config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if parse_config_asset_definition_id(
                    &state_transaction.world,
                    &state_transaction.nexus.staking.stake_asset_id,
                    state_transaction.block_unix_timestamp_ms(),
                )
                .is_some_and(|configured| &configured == asset_definition_id)
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is configured as nexus staking asset definition (`nexus.staking.stake_asset_id`); update nexus config first"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some((agreement_id, _)) = state_transaction
                    .world
                    .repo_agreements
                    .iter()
                    .find(|(_, agreement)| {
                        agreement.cash_leg().asset_definition_id() == asset_definition_id
                            || agreement.collateral_leg().asset_definition_id()
                                == asset_definition_id
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is referenced by repo agreement state ({agreement_id}); retain asset definition for settlement audit references"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some((settlement_id, _)) = state_transaction
                    .world
                    .settlement_receipts
                    .iter()
                    .find(|(_, receipt)| {
                        receipt
                            .legs
                            .iter()
                            .any(|leg| leg.leg.asset_definition_id() == asset_definition_id)
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} is referenced by committed settlement receipt {settlement_id}"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some(((lane_id, epoch), _)) = state_transaction
                    .world
                    .public_lane_rewards
                    .iter()
                    .find(|(key, record)| {
                        public_lane_reward_record_matches_key(key, record)
                            && record.asset.definition() == asset_definition_id
                    })
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} has active public-lane reward ledger state (lane {lane_id}, epoch {epoch}); settle or prune rewards first"
                        )
                        .into(),
                    )
                    .into());
                }
                if let Some(((lane_id, claimant, asset_id), _)) = state_transaction
                    .world
                    .public_lane_reward_claims
                    .iter()
                    .find(|((_, _, asset_id), _)| asset_id.definition() == asset_definition_id)
                {
                    return Err(invariant_boxed(
                        format!(
                            "cannot unregister domain {domain_id}: asset definition {asset_definition_id} has pending public-lane reward claim state (lane {lane_id}, account {claimant}, asset {asset_id}); claim or clear rewards first"
                        )
                        .into(),
                    )
                    .into());
                }
            }

            let remove_assets: Vec<AssetId> = state_transaction
                .world
                .assets
                .iter()
                .filter(|(asset_id, _)| asset_id.definition().try_domain() == Some(&domain_id))
                .map(|(asset_id, _)| asset_id.clone())
                .collect();
            for asset_id in remove_assets {
                state_transaction
                    .world
                    .remove_asset_and_metadata_with_total(&asset_id)?;
            }

            for asset_definition_id in remove_asset_definitions {
                state_transaction
                    .settlement
                    .offline
                    .escrow_accounts
                    .remove(&asset_definition_id);
                state_transaction
                    .world
                    .zk_assets
                    .remove(asset_definition_id.clone());
                state_transaction
                    .world
                    .remove_asset_definition_entry(&asset_definition_id);
            }

            for account_id in relabeled_accounts {
                let alias_matches_domain =
                    |label: &AccountAlias| -> Result<bool, InstructionExecutionError> {
                        label
                            .domain_id(&state_transaction.nexus.dataspace_catalog)
                            .map(|resolved| resolved.as_ref() == Some(&domain_id))
                            .map_err(|err| {
                                invariant_boxed(
                                    format!(
                                        "account alias `{:?}` could not resolve its qualified domain: {err}",
                                        label
                                    )
                                    .into(),
                                )
                            })
                    };
                let labels = state_transaction
                    .world
                    .account_aliases_by_account
                    .get(&account_id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|label| match alias_matches_domain(&label) {
                        Ok(true) => Some(Ok(label)),
                        Ok(false) => None,
                        Err(err) => Some(Err(err)),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let clear_primary_label = state_transaction
                    .world
                    .accounts
                    .get(&account_id)
                    .and_then(|account| account.label().cloned())
                    .map_or(Ok(false), |label| alias_matches_domain(&label))?;
                if clear_primary_label
                    && let Some(account) = state_transaction.world.accounts.get_mut(&account_id)
                {
                    account.set_label(None);
                }
                for label in labels {
                    state_transaction
                        .world
                        .account_rekey_records
                        .remove(label.clone());
                    state_transaction.world.remove_account_alias_binding(&label);
                }
            }
            let selector =
                iroha_data_model::account::AccountDomainSelector::from_domain(&domain_id)
                    .map_err(|err| invalid_parameter(err.code_str()))?;
            if state_transaction
                .world
                .remove_domain_entry(&domain_id)
                .is_none()
            {
                return Err(FindError::Domain(domain_id).into());
            }
            state_transaction.world.domain_selectors.remove(selector);

            state_transaction
                .world
                .emit_events(Some(DomainEvent::Deleted(domain_id)));

            Ok(())
        }
    }

    impl Execute for Register<Role> {
        #[metrics(+"register_role")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            // Preserve the requested initial owner before building the role.
            let new_role = self.object().clone();
            let initial_owner = new_role.grant_to().clone();
            let mut role = new_role.build(authority);
            role.ensure_permission_epochs(state_transaction.block_height());

            if role.permissions().any(|permission| {
                crate::validation_fee::permission_targets_enacted_validation_fee_payout_trigger(
                    state_transaction,
                    permission,
                ) || crate::validation_fee::enacted_validation_fee_payout_runtime_permission_owner(
                    state_transaction,
                    permission,
                )
                .is_some()
            }) {
                return Err(invariant_boxed(
                    "an enacted validation-fee payout lifecycle forbids role delegation of its trigger or exact runtime permissions"
                        .into(),
                ));
            }

            if state_transaction.world.roles.get(role.id()).is_some() {
                return Err(RepetitionError {
                    instruction: InstructionType::Register,
                    id: IdBox::RoleId(role.id().clone()),
                }
                .into());
            }

            let world = &mut state_transaction.world;
            let role_id = role.id().clone();
            world.roles.insert(role_id.clone(), role.clone());

            // Emit the RoleCreated event first so the observable order matches
            // how clients expect to see events related to this role.
            world.emit_events(Some(RoleEvent::Created(role)));

            // Auto‑grant the newly created role to the designated initial owner
            // to reflect the semantic of `NewRole { grant_to, .. }`.
            // Reuse the existing Grant<RoleId, Account> execution to keep
            // validation and event emission consistent.
            // If the `initial_owner` account does not exist, surface a precise
            // "find account" error to the caller via the Grant path.
            Grant::account_role(role_id, initial_owner).execute(authority, state_transaction)?;

            Ok(())
        }
    }

    impl Execute for Unregister<Role> {
        #[metrics("unregister_role")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let role_id = self.object().clone();

            let accounts_with_role = state_transaction
                .world
                .account_roles
                .iter()
                .map(|(role, ())| role)
                .filter(|role| role.id.eq(&role_id))
                .map(|role| &role.account)
                .cloned()
                .collect::<Vec<_>>();

            for account_id in accounts_with_role {
                let revoke = Revoke::account_role(role_id.clone(), account_id);
                revoke.execute(authority, state_transaction)?
            }

            let world = &mut state_transaction.world;
            if world.roles.remove(role_id.clone()).is_none() {
                return Err(FindError::Role(role_id).into());
            }

            world.emit_events(Some(RoleEvent::Deleted(role_id)));

            Ok(())
        }
    }

    impl Execute for Grant<Permission, Role> {
        #[metrics(+"grant_role_permission")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let role_id = self.destination().clone();
            let permission = self.object().clone();
            let current_epoch = state_transaction.block_height();

            if crate::validation_fee::permission_targets_enacted_validation_fee_payout_trigger(
                state_transaction,
                &permission,
            ) || crate::validation_fee::enacted_validation_fee_payout_runtime_permission_owner(
                state_transaction,
                &permission,
            )
            .is_some()
            {
                return Err(invariant_boxed(
                    "an enacted validation-fee payout lifecycle forbids role delegation of its trigger or exact runtime permissions"
                        .into(),
                ));
            }

            let Some(existing_role) = state_transaction.world.roles.get(&role_id) else {
                return Err(FindError::Role(role_id).into());
            };

            if existing_role.permissions().any(|p| p == &permission) {
                return Err(RepetitionError {
                    instruction: InstructionType::Grant,
                    id: permission.clone().into(),
                }
                .into());
            }

            let impacted_accounts = state_transaction.accounts_with_role(&role_id);

            // Rebuild role with added permission
            let mut new_role = Role::new(existing_role.id().clone(), authority.clone());
            for p in existing_role.permissions() {
                let epoch = existing_role.permission_epoch(p).unwrap_or_default();
                new_role = new_role.add_permission_with_epoch(p.clone(), epoch);
            }
            new_role = new_role.add_permission_with_epoch(permission.clone(), current_epoch);
            let new_role = new_role.build(authority);
            state_transaction
                .world
                .roles
                .insert(role_id.clone(), new_role);

            state_transaction
                .world
                .emit_events(Some(RoleEvent::PermissionAdded(RolePermissionChanged {
                    role: role_id,
                    permission,
                })));

            state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());

            Ok(())
        }
    }

    impl Execute for Revoke<Permission, Role> {
        #[metrics(+"grant_role_permission")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let role_id = self.destination().clone();
            let permission = self.object().clone();

            let Some(existing_role) = state_transaction.world.roles.get(&role_id) else {
                return Err(FindError::Role(role_id).into());
            };

            if existing_role.permissions().all(|p| p != &permission) {
                return Err(FindError::Permission(permission.clone().into()).into());
            }

            let impacted_accounts = state_transaction.accounts_with_role(&role_id);

            // Rebuild role with removed permission
            let mut new_role = Role::new(existing_role.id().clone(), authority.clone());
            for p in existing_role.permissions() {
                if p != &permission {
                    let epoch = existing_role.permission_epoch(p).unwrap_or_default();
                    new_role = new_role.add_permission_with_epoch(p.clone(), epoch);
                }
            }
            let new_role = new_role.build(authority);
            state_transaction
                .world
                .roles
                .insert(role_id.clone(), new_role);

            state_transaction
                .world
                .emit_events(Some(RoleEvent::PermissionRemoved(RolePermissionChanged {
                    role: role_id,
                    permission,
                })));

            state_transaction.invalidate_permission_cache_for(impacted_accounts.iter());

            Ok(())
        }
    }

    impl Execute for SetParameter {
        #[metrics(+"set_parameter")]
        fn execute(
            self,
            _authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            validate_ivm_heap_parameter(self.inner())?;
            if let Parameter::Custom(custom) = self.inner() {
                validate_governed_pipeline_gas_parameter(custom)?;
                validate_reputation_archive_retention_request(custom, state_transaction)?;
                match nexus_model::LaneLifecycleParameterV1::from_custom_parameter(custom) {
                    Ok(Some(payload)) => state_transaction
                        .stage_consensus_lane_lifecycle(&payload)
                        .map_err(|err| {
                            invalid_parameter(format!(
                                "invalid Nexus lane lifecycle transition: {err}"
                            ))
                        })?,
                    Ok(None) => {}
                    Err(err) => {
                        return Err(invalid_parameter(format!(
                            "invalid Nexus lane lifecycle parameter payload: {err}"
                        )));
                    }
                }
            }
            macro_rules! set_parameter {
                ($($container:ident($param:ident.$field:ident) => $single:ident::$variant:ident),* $(,)?) => {
                    match self.inner().clone() { $(
                        Parameter::$container(iroha_data_model::parameter::$single::$variant(next)) => {
                            let params = state_transaction.world.parameters.get_mut();
                            let prev_value = params.$param.$field;
                            let prev_param = Parameter::$container(
                                iroha_data_model::parameter::$single::$variant(prev_value),
                            );
                            let new_param = Parameter::$container(
                                iroha_data_model::parameter::$single::$variant(next),
                            );

                            params.set_parameter(new_param.clone());

                            state_transaction.world.emit_events(
                                Some(ConfigurationEvent::Changed(ParameterChanged {
                                    old_value: prev_param,
                                    new_value: new_param,
                                }))
                            );
                        })*
                        Parameter::Custom(next) => {
                            if iroha_data_model::validation_fee::is_reserved_validation_fee_parameter_id(
                                next.id(),
                            ) {
                                return Err(invalid_parameter(
                                        "validation-fee governance parameters can only be changed by an enacted SORA Parliament proposal"
                                            .to_owned(),
                                    ));
                            }
                            if next.id()
                                == &iroha_data_model::parameter::system::consensus_metadata::handshake_meta_id()
                            {
                                if state_transaction.block_height() != 1 {
                                    return Err(invalid_parameter(
                                            "signed consensus handshake metadata is immutable after genesis"
                                                .to_owned(),
                                        ));
                                }
                                let metadata: iroha_data_model::parameter::system::ConsensusHandshakeMetadata = next
                                    .payload()
                                    .try_into_any()
                                    .map_err(|error| {
                                        invalid_parameter(format!(
                                                "invalid signed consensus handshake metadata payload: {error}"
                                            ))
                                    })?;
                                metadata.validate().map_err(|error| {
                                    invalid_parameter(format!(
                                            "invalid signed consensus handshake metadata: {error}"
                                        ))
                                })?;
                                state_transaction
                                    .world
                                    .parameters
                                    .get_mut()
                                    .sumeragi
                                    .block_cadence_ms = metadata.block_cadence_ms;
                            }
                            if crate::state::is_retired_sccp_registry_parameter(&next) {
                                return Err(invalid_parameter(
                                        "the reserved SCCP registry can only be changed by ApplySccpRouteGovernance"
                                            .to_owned(),
                                    ));
                            }
                            if next.id()
                                == &iroha_data_model::isi::settlement::FxCorridorPolicyRegistry::parameter_id()
                            {
                                return Err(invalid_parameter(
                                        "the reserved FX corridor policy registry can only be changed by SetFxCorridorPolicy"
                                            .to_owned(),
                                    ));
                            }
                            let contract_code_cap_id = CustomParameterId(
                                "max_contract_code_bytes"
                                    .parse()
                                    .expect("static contract code cap parameter id"),
                            );
                            if next.id() == &contract_code_cap_id {
                                let cap_bytes = next
                                    .payload()
                                    .try_into_any_norito::<u64>()
                                    .map_err(|_| {
                                        invalid_parameter(
                                            "max_contract_code_bytes must be a Norito u64",
                                        )
                                    })?;
                                if cap_bytes > MAX_PORTABLE_CONTRACT_CODE_BYTES {
                                    return Err(invalid_parameter(format!(
                                        "max_contract_code_bytes exceeds the portable consensus limit: {cap_bytes} > {MAX_PORTABLE_CONTRACT_CODE_BYTES}"
                                    )));
                                }
                                validate_pending_contract_uploads_against_cap(
                                    cap_bytes,
                                    state_transaction,
                                )?;
                            }
                            if next.id()
                                == &iroha_data_model::parameter::system::SumeragiNposParameters::parameter_id()
                            {
                                let payload =
                                    norito::json::from_str::<norito::json::Value>(
                                        next.payload().get(),
                                    )
                                    .map_err(|error| {
                                        invalid_parameter(format!(
                                                "invalid signed NPoS parameter payload: {error}"
                                            ))
                                    })?;
                                // The typed decoder validates all reconfiguration bounds as one
                                // group. Preflight explicit numeric zeroes so callers retain the
                                // exact governed field diagnostic; typed decoding below still
                                // rejects missing, unknown, or mistyped fields.
                                for field in [
                                    "finality_margin_blocks",
                                    "evidence_horizon_blocks",
                                    "activation_lag_blocks",
                                    "slashing_delay_blocks",
                                ] {
                                    if payload.get(field).and_then(norito::json::Value::as_u64)
                                        == Some(0)
                                    {
                                        return Err(invalid_parameter(format!(
                                                "sumeragi.npos.reconfig.{field} must be greater than zero"
                                            )));
                                    }
                                }
                                let npos = norito::json::value::from_value::<
                                    iroha_data_model::parameter::system::SumeragiNposParameters,
                                >(payload)
                                .map_err(|error| {
                                    invalid_parameter(format!(
                                            "invalid signed NPoS parameter payload: {error}"
                                        ))
                                })?;
                                npos.validate().map_err(|error| {
                                    invalid_parameter(format!(
                                            "invalid signed NPoS parameters: {error}"
                                        ))
                                })?;
                            }
                            let previous = {
                                let params = state_transaction.world.parameters.get_mut();
                                let previous = params.custom().get(next.id()).cloned();
                                params.set_parameter(Parameter::Custom(next.clone()));
                                previous
                            };
                            state_transaction.world.emit_events(Some(
                                ConfigurationEvent::Changed(ParameterChanged {
                                    old_value: Parameter::Custom(
                                        previous.unwrap_or_else(|| next.clone()),
                                    ),
                                    new_value: Parameter::Custom(next),
                                }),
                            ));
                        }
                        _ => {}
                    }
                };
            }

            set_parameter!(
                Sumeragi(sumeragi.max_clock_drift_ms) => SumeragiParameter::MaxClockDriftMs,

                Block(block.max_transactions) => BlockParameter::MaxTransactions,

                Transaction(transaction.max_instructions) => TransactionParameter::MaxInstructions,
                Transaction(transaction.ivm_bytecode_size) => TransactionParameter::IvmBytecodeSize,
                Transaction(transaction.max_tx_bytes) => TransactionParameter::MaxTxBytes,
                Transaction(transaction.max_decompressed_bytes) => TransactionParameter::MaxDecompressedBytes,
                Transaction(transaction.max_metadata_depth) => TransactionParameter::MaxMetadataDepth,
                Transaction(transaction.max_time_to_live_ms) => TransactionParameter::MaxTimeToLiveMs,

                SmartContract(smart_contract.fuel) => SmartContractParameter::Fuel,
                SmartContract(smart_contract.memory) => SmartContractParameter::Memory,
                SmartContract(smart_contract.execution_depth) => SmartContractParameter::ExecutionDepth,
                SmartContract(smart_contract.max_output_items) => SmartContractParameter::MaxOutputItems,
                SmartContract(smart_contract.max_output_bytes) => SmartContractParameter::MaxOutputBytes,

                Executor(executor.fuel) => SmartContractParameter::Fuel,
                Executor(executor.memory) => SmartContractParameter::Memory,
                Executor(executor.execution_depth) => SmartContractParameter::ExecutionDepth,
                Executor(executor.max_output_items) => SmartContractParameter::MaxOutputItems,
                Executor(executor.max_output_bytes) => SmartContractParameter::MaxOutputBytes,
            );

            Ok(())
        }
    }

    impl Execute for Upgrade {
        #[metrics(+"upgrade_executor")]
        fn execute(
            self,
            authority: &AccountId,
            state_transaction: &mut StateTransaction<'_, '_>,
        ) -> Result<(), Error> {
            let raw_executor = self.executor();

            // Cloning executor to avoid multiple mutable borrows of `state_transaction`.
            let mut upgraded_executor = state_transaction.world.executor.clone();
            upgraded_executor
                .migrate(raw_executor.clone(), state_transaction, authority)
                .map_err(|migration_error| {
                    InvalidParameterError::SmartContract(format!(
                        "{:?}",
                        eyre::eyre!(migration_error).wrap_err("Migration failed"),
                    ))
                })?;

            *state_transaction.world.executor.get_mut() = upgraded_executor;

            state_transaction
                .world
                .emit_events(Some(ExecutorEvent::Upgraded(ExecutorUpgrade {
                    new_data_model: state_transaction.world.executor_data_model.clone(),
                })));

            Ok(())
        }
    }

    impl Execute for Log {
        fn execute(
            self,
            _authority: &AccountId,
            _state_transaction: &mut StateTransaction<'_, '_>,
        ) -> std::result::Result<(), Error> {
            const TARGET: &str = "log_isi";
            let Self { level, msg } = self;

            match level {
                Level::TRACE => iroha_logger::trace!(target: TARGET, "{}", msg),
                Level::DEBUG => iroha_logger::debug!(target: TARGET, "{}", msg),
                Level::INFO => iroha_logger::info!(target: TARGET, "{}", msg),
                Level::WARN => iroha_logger::warn!(target: TARGET, "{}", msg),
                Level::ERROR => iroha_logger::error!(target: TARGET, "{}", msg),
            }

            Ok(())
        }
    }

    #[cfg(test)]
    mod tests;
    /// Query module provides `IrohaQuery` Peer related implementations.
    pub mod query {
        use std::collections::BTreeSet;

        use eyre::Result;
        use iroha_data_model::{
            parameter::Parameters,
            prelude::*,
            proof::{ProofId, ProofRecord, ProofStatus},
            query::{
                dsl::{CompoundPredicate, EvaluatePredicate},
                error::QueryExecutionFail as Error,
                json::PredicateJson,
            },
            role::Role,
        };
        use norito::json::Value;

        use super::*;
        use crate::{
            smartcontracts::ValidQuery,
            state::{StateReadOnly, WorldReadOnly},
        };

        fn role_id_from_value(value: &Value) -> Option<RoleId> {
            norito::json::from_value(value.clone()).ok()
        }

        fn intersect_role_candidate_ids(
            best: &mut Option<BTreeSet<RoleId>>,
            candidates: BTreeSet<RoleId>,
        ) {
            let Some(current) = best.take() else {
                *best = Some(candidates);
                return;
            };
            *best = Some(current.intersection(&candidates).cloned().collect());
        }

        fn role_candidate_ids(predicate: &PredicateJson) -> Option<BTreeSet<RoleId>> {
            let mut best = None;

            for cond in &predicate.equals {
                if cond.field == "id" {
                    intersect_role_candidate_ids(
                        &mut best,
                        role_id_from_value(&cond.value).into_iter().collect(),
                    );
                }
            }

            for cond in &predicate.r#in {
                if cond.field == "id" {
                    intersect_role_candidate_ids(
                        &mut best,
                        cond.values.iter().filter_map(role_id_from_value).collect(),
                    );
                }
            }

            best
        }

        #[cfg(test)]
        mod role_candidate_tests {
            use super::*;

            #[test]
            fn role_candidate_ids_are_intersected() {
                let admin_id: RoleId = "intersect_admin".parse().unwrap();
                let writer_id: RoleId = "intersect_writer".parse().unwrap();
                let reader_id: RoleId = "intersect_reader".parse().unwrap();
                let mut candidates = None;

                intersect_role_candidate_ids(
                    &mut candidates,
                    BTreeSet::from([admin_id.clone(), writer_id]),
                );
                intersect_role_candidate_ids(
                    &mut candidates,
                    BTreeSet::from([admin_id.clone(), reader_id]),
                );

                assert_eq!(candidates, Some(BTreeSet::from([admin_id])));
            }
        }

        fn role_id_alias_values(id: &RoleId, field: &str) -> Vec<String> {
            match field {
                "id" => vec![id.to_string()],
                _ => Vec::new(),
            }
        }

        fn predicate_matches_role_id(predicate: &PredicateJson, id: &RoleId) -> bool {
            crate::smartcontracts::isi::predicate_matches_json_aliases(
                predicate,
                id,
                role_id_alias_values,
            )
        }

        impl ValidQuery for FindRoles {
            #[metrics(+"find_roles")]
            fn execute(
                self,
                filter: CompoundPredicate<Role>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                let world = state_ro.world();
                let predicate_json = filter
                    .json_payload()
                    .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());
                if let Some(candidate_ids) = predicate_json.as_ref().and_then(role_candidate_ids) {
                    let iter: Box<dyn Iterator<Item = Role> + '_> =
                        Box::new(candidate_ids.into_iter().filter_map(move |role_id| {
                            world
                                .roles()
                                .get(&role_id)
                                .filter(|role| filter.applies(*role))
                                .cloned()
                        }));
                    return Ok(iter);
                }

                let iter: Box<dyn Iterator<Item = Role> + '_> = Box::new(
                    world
                        .roles()
                        .iter()
                        .map(|(_, role)| role)
                        .filter(move |&role| filter.applies(role))
                        .cloned(),
                );
                Ok(iter)
            }
        }

        impl ValidQuery for FindRoleIds {
            #[metrics(+"find_role_ids")]
            fn execute(
                self,
                filter: CompoundPredicate<RoleId>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                let world = state_ro.world();
                let predicate_json = filter
                    .json_payload()
                    .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());
                if let Some(candidate_ids) = predicate_json.as_ref().and_then(role_candidate_ids) {
                    let iter: Box<dyn Iterator<Item = RoleId> + '_> =
                        Box::new(candidate_ids.into_iter().filter(move |role_id| {
                            world.roles().get(role_id).is_some()
                                && predicate_json.as_ref().map_or_else(
                                    || filter.applies(role_id),
                                    |predicate| predicate_matches_role_id(predicate, role_id),
                                )
                        }));
                    return Ok(iter);
                }

                let iter: Box<dyn Iterator<Item = RoleId> + '_> =
                    Box::new(world.roles().iter().filter_map(move |(role_id, role)| {
                        let matches = predicate_json.as_ref().map_or_else(
                            || filter.applies(role.id()),
                            |predicate| predicate_matches_role_id(predicate, role.id()),
                        );
                        matches.then(|| role_id.clone())
                    }));
                Ok(iter)
            }
        }

        impl ValidQuery for FindPeers {
            #[metrics(+"find_peers")]
            fn execute(
                self,
                filter: CompoundPredicate<PeerId>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                Ok(state_ro
                    .world()
                    .peers()
                    .into_iter()
                    .filter(move |peer| filter.applies(peer))
                    .cloned())
            }
        }

        impl ValidSingularQuery for FindExecutorDataModel {
            #[metrics(+"find_executor_data_model")]
            fn execute(&self, state_ro: &impl StateReadOnly) -> Result<ExecutorDataModel, Error> {
                let model = state_ro.world().executor_data_model().clone();
                if model.permissions().is_empty() {
                    return Ok(crate::executor::initial_executor_data_model_fallback());
                }
                Ok(model)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::runtime::prelude::FindAbiVersion {
            #[metrics(+"find_abi_version")]
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<iroha_data_model::query::runtime::AbiVersion, Error> {
                Ok(iroha_data_model::query::runtime::AbiVersion {
                    abi_version: state_ro.world().abi_version(),
                })
            }
        }

        impl ValidSingularQuery for FindParameters {
            #[metrics(+"find_parameters")]
            fn execute(&self, state_ro: &impl StateReadOnly) -> Result<Parameters, Error> {
                let params = state_ro.world().parameters().clone();
                iroha_logger::debug!(
                    max_tx = params.block().max_transactions().get(),
                    sc_depth = params.smart_contract().execution_depth(),
                    exec_depth = params.executor().execution_depth(),
                    "serving FindParameters"
                );
                Ok(params)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::proof::prelude::FindProofRecordById {
            #[metrics(+"find_proof_record_by_id")]
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<proof_model::ProofRecord, Error> {
                state_ro
                    .world()
                    .proofs()
                    .get(&self.id)
                    .cloned()
                    .ok_or_else(|| Error::Conversion("ProofRecord not found".to_string()))
            }
        }

        impl ValidSingularQuery
            for iroha_data_model::query::endorsement::prelude::FindDomainEndorsementPolicy
        {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<DomainEndorsementPolicy, Error> {
                state_ro
                    .world()
                    .domain_endorsement_policies()
                    .get(&self.domain_id)
                    .cloned()
                    .ok_or_else(|| {
                        Error::Conversion("Domain endorsement policy not found".to_string())
                    })
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::endorsement::prelude::FindDomainCommittee {
            fn execute(&self, state_ro: &impl StateReadOnly) -> Result<DomainCommittee, Error> {
                state_ro
                    .world()
                    .domain_committees()
                    .get(&self.committee_id)
                    .cloned()
                    .ok_or_else(|| Error::Conversion("Domain committee not found".to_string()))
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::sorafs::prelude::FindSorafsProviderOwner {
            #[metrics(+"find_sorafs_provider_owner")]
            fn execute(&self, state_ro: &impl StateReadOnly) -> Result<AccountId, Error> {
                state_ro
                    .world()
                    .provider_owners()
                    .get(&self.provider_id)
                    .cloned()
                    .ok_or_else(|| Error::Conversion("SoraFS provider owner not found".to_string()))
            }
        }

        fn da_pin_intent_by_ticket(
            state_ro: &impl StateReadOnly,
            ticket: &StorageTicketId,
        ) -> Result<DaPinIntentWithLocation, Error> {
            state_ro
                .world()
                .da_pin_intents_by_ticket()
                .get(ticket)
                .cloned()
                .ok_or_else(|| Error::Conversion("DA pin intent not found".to_string()))
        }

        impl ValidSingularQuery for iroha_data_model::query::da::prelude::FindDaPinIntentByTicket {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<DaPinIntentWithLocation, Error> {
                da_pin_intent_by_ticket(state_ro, &self.storage_ticket)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::da::prelude::FindDaPinIntentByManifest {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<DaPinIntentWithLocation, Error> {
                let ticket = state_ro
                    .world()
                    .da_pin_intents_by_manifest()
                    .get(&self.manifest_hash)
                    .copied()
                    .ok_or_else(|| Error::Conversion("DA pin intent not found".to_string()))?;
                da_pin_intent_by_ticket(state_ro, &ticket)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::da::prelude::FindDaPinIntentByAlias {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<DaPinIntentWithLocation, Error> {
                let ticket = state_ro
                    .world()
                    .da_pin_intents_by_alias()
                    .get(&self.alias)
                    .copied()
                    .ok_or_else(|| Error::Conversion("DA pin intent not found".to_string()))?;
                da_pin_intent_by_ticket(state_ro, &ticket)
            }
        }

        impl ValidSingularQuery
            for iroha_data_model::query::da::prelude::FindDaPinIntentByLaneEpochSequence
        {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<DaPinIntentWithLocation, Error> {
                let ticket = state_ro
                    .world()
                    .da_pin_intents_by_lane_epoch()
                    .get(&(self.lane_id, self.epoch, self.sequence))
                    .copied()
                    .ok_or_else(|| Error::Conversion("DA pin intent not found".to_string()))?;
                da_pin_intent_by_ticket(state_ro, &ticket)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::nexus::prelude::FindLaneRelayEnvelopeByRef {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<VerifiedLaneRelayRecord, Error> {
                load_verified_lane_relay_record(state_ro, &self.relay_ref)
            }
        }

        impl ValidQuery for iroha_data_model::query::nexus::prelude::FindFeeSponsorPrograms {
            #[metrics(+"find_fee_sponsor_programs")]
            fn execute(
                self,
                filter: CompoundPredicate<nexus_model::FeeSponsorProgram>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                Ok(state_ro
                    .world()
                    .fee_sponsor_programs()
                    .iter()
                    .map(|(_, policy)| policy)
                    .filter(move |policy| filter.applies(policy))
                    .cloned())
            }
        }

        impl ValidQuery for iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramIds {
            #[metrics(+"find_fee_sponsor_program_ids")]
            fn execute(
                self,
                filter: CompoundPredicate<nexus_model::FeeSponsorProgramId>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                Ok(state_ro
                    .world()
                    .fee_sponsor_programs()
                    .iter()
                    .map(|(id, _)| id)
                    .filter(move |id| filter.applies(id))
                    .cloned())
            }
        }

        impl ValidQuery for iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramsBySponsor {
            #[metrics(+"find_fee_sponsor_programs_by_sponsor")]
            fn execute(
                self,
                filter: CompoundPredicate<nexus_model::FeeSponsorProgram>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = Self::Item>, Error> {
                let sponsor = self.sponsor;
                Ok(state_ro
                    .world()
                    .fee_sponsor_programs()
                    .iter()
                    .filter(move |(id, _)| id.sponsor == sponsor)
                    .map(|(_, policy)| policy)
                    .filter(move |policy| filter.applies(policy))
                    .cloned())
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramById {
            #[metrics(+"find_fee_sponsor_program_by_id")]
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<nexus_model::FeeSponsorProgram, Error> {
                state_ro
                    .world()
                    .fee_sponsor_programs()
                    .get(&self.id)
                    .cloned()
                    .ok_or_else(|| Error::Conversion("FeeSponsorProgram not found".to_string()))
            }
        }

        fn load_fx_corridor_policy_registry(
            state_ro: &impl StateReadOnly,
        ) -> Result<iroha_data_model::isi::settlement::FxCorridorPolicyRegistry, Error> {
            use iroha_data_model::isi::settlement::FxCorridorPolicyRegistry;

            let parameter = state_ro
                .world()
                .parameters()
                .custom()
                .get(&FxCorridorPolicyRegistry::parameter_id())
                .ok_or_else(|| {
                    Error::Conversion("FX corridor policy registry is not initialized".to_string())
                })?;
            FxCorridorPolicyRegistry::from_custom_parameter(parameter)
                .map_err(|error| {
                    Error::Conversion(format!("FX corridor policy registry is malformed: {error}"))
                })?
                .ok_or_else(|| {
                    Error::Conversion("FX corridor policy registry is malformed".to_string())
                })
        }

        impl ValidSingularQuery
            for iroha_data_model::query::settlement::prelude::FindFxCorridorPolicyRegistry
        {
            #[metrics(+"find_fx_corridor_policy_registry")]
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<iroha_data_model::isi::settlement::FxCorridorPolicyRegistry, Error>
            {
                load_fx_corridor_policy_registry(state_ro)
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::settlement::prelude::FindFxCorridorPolicyById {
            #[metrics(+"find_fx_corridor_policy_by_id")]
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<iroha_data_model::isi::settlement::FxCorridorPolicy, Error> {
                load_fx_corridor_policy_registry(state_ro)?
                    .get(&self.policy_id)
                    .cloned()
                    .ok_or_else(|| {
                        Error::Conversion(format!(
                            "FX corridor policy `{}` was not found",
                            self.policy_id
                        ))
                    })
            }
        }

        impl ValidSingularQuery for iroha_data_model::query::endorsement::prelude::FindDomainEndorsements {
            fn execute(
                &self,
                state_ro: &impl StateReadOnly,
            ) -> Result<Vec<nexus_model::DomainEndorsementRecord>, Error> {
                let hashes = state_ro
                    .world()
                    .domain_endorsements_by_domain()
                    .get(&self.domain_id)
                    .cloned()
                    .unwrap_or_default();
                let records = hashes
                    .into_iter()
                    .filter_map(|h| state_ro.world().domain_endorsements().get(&h).cloned())
                    .collect();
                Ok(records)
            }
        }

        fn proof_id_from_value(value: &Value) -> Option<ProofId> {
            norito::json::from_value(value.clone()).ok()
        }

        fn proof_status_from_value(value: &Value) -> Option<ProofStatus> {
            norito::json::from_value(value.clone()).ok()
        }

        fn proof_backend_from_value(value: &Value) -> Option<String> {
            value.as_str().map(ToOwned::to_owned)
        }

        fn proof_status_label(status: ProofStatus) -> &'static str {
            match status {
                ProofStatus::Submitted => "Submitted",
                ProofStatus::Verified => "Verified",
                ProofStatus::Rejected => "Rejected",
            }
        }

        fn intersect_proof_candidate_ids(
            selected: &mut Option<BTreeSet<ProofId>>,
            candidates: BTreeSet<ProofId>,
        ) {
            if let Some(selected) = selected {
                selected.retain(|proof_id| candidates.contains(proof_id));
            } else {
                *selected = Some(candidates);
            }
        }

        fn proof_ids_for_backends(
            world: &impl WorldReadOnly,
            backends: impl IntoIterator<Item = String>,
        ) -> BTreeSet<ProofId> {
            let mut ids = BTreeSet::new();
            for backend in backends {
                ids.extend(
                    world
                        .proofs_by_backend_iter(&backend)
                        .map(|(proof_id, _)| proof_id.clone()),
                );
            }
            ids
        }

        fn proof_ids_for_statuses(
            world: &impl WorldReadOnly,
            statuses: impl IntoIterator<Item = ProofStatus>,
        ) -> BTreeSet<ProofId> {
            let mut ids = BTreeSet::new();
            for status in statuses {
                ids.extend(
                    world
                        .proofs_by_status_iter(&status)
                        .map(|(proof_id, _)| proof_id.clone()),
                );
            }
            ids
        }

        fn proof_record_candidate_ids(
            predicate: &PredicateJson,
            world: &impl WorldReadOnly,
        ) -> Option<BTreeSet<ProofId>> {
            let mut best = None;

            for cond in &predicate.equals {
                match cond.field.as_str() {
                    "id" => intersect_proof_candidate_ids(
                        &mut best,
                        proof_id_from_value(&cond.value).into_iter().collect(),
                    ),
                    "backend" | "id.backend" => intersect_proof_candidate_ids(
                        &mut best,
                        proof_ids_for_backends(world, proof_backend_from_value(&cond.value)),
                    ),
                    "status" => intersect_proof_candidate_ids(
                        &mut best,
                        proof_ids_for_statuses(world, proof_status_from_value(&cond.value)),
                    ),
                    _ => {}
                }
            }

            for cond in &predicate.r#in {
                match cond.field.as_str() {
                    "id" => intersect_proof_candidate_ids(
                        &mut best,
                        cond.values.iter().filter_map(proof_id_from_value).collect(),
                    ),
                    "backend" | "id.backend" => intersect_proof_candidate_ids(
                        &mut best,
                        proof_ids_for_backends(
                            world,
                            cond.values.iter().filter_map(proof_backend_from_value),
                        ),
                    ),
                    "status" => intersect_proof_candidate_ids(
                        &mut best,
                        proof_ids_for_statuses(
                            world,
                            cond.values.iter().filter_map(proof_status_from_value),
                        ),
                    ),
                    _ => {}
                }
            }

            best
        }

        fn proof_record_alias_values(record: &ProofRecord, field: &str) -> Vec<String> {
            match field {
                "id" => vec![record.id.to_string()],
                "backend" | "id.backend" => vec![record.id.backend.to_string()],
                "status" => vec![proof_status_label(record.status).to_owned()],
                _ => Vec::new(),
            }
        }

        fn predicate_matches_proof_record(predicate: &PredicateJson, record: &ProofRecord) -> bool {
            crate::smartcontracts::isi::predicate_matches_json_aliases(
                predicate,
                record,
                proof_record_alias_values,
            )
        }

        impl ValidQuery for iroha_data_model::query::proof::prelude::FindProofRecords {
            #[metrics(+"find_proof_records")]
            fn execute(
                self,
                filter: CompoundPredicate<proof_model::ProofRecord>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = proof_model::ProofRecord>, Error> {
                let world = state_ro.world();
                let predicate_json = filter
                    .json_payload()
                    .and_then(|raw| norito::json::from_str::<PredicateJson>(raw).ok());
                if let Some(candidate_ids) = predicate_json
                    .as_ref()
                    .and_then(|predicate| proof_record_candidate_ids(predicate, world))
                {
                    let iter: Box<dyn Iterator<Item = proof_model::ProofRecord> + '_> =
                        Box::new(candidate_ids.into_iter().filter_map(move |proof_id| {
                            world
                                .proofs()
                                .get(&proof_id)
                                .filter(|record| {
                                    if let Some(predicate) = predicate_json.as_ref() {
                                        predicate_matches_proof_record(predicate, record)
                                    } else {
                                        filter.applies(*record)
                                    }
                                })
                                .cloned()
                        }));
                    return Ok(iter);
                }

                let iter: Box<dyn Iterator<Item = proof_model::ProofRecord> + '_> =
                    Box::new(world.proofs().iter().filter_map(move |(_, record)| {
                        let matches = if let Some(predicate) = predicate_json.as_ref() {
                            predicate_matches_proof_record(predicate, record)
                        } else {
                            filter.applies(record)
                        };
                        matches.then(|| record.clone())
                    }));
                Ok(iter)
            }
        }

        impl ValidQuery for iroha_data_model::query::proof::prelude::FindProofRecordsByBackend {
            #[metrics(+"find_proof_records_by_backend")]
            #[allow(clippy::needless_collect)]
            fn execute(
                self,
                filter: CompoundPredicate<proof_model::ProofRecord>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = proof_model::ProofRecord>, Error> {
                let backend = self.backend.to_string();
                let requested_backend = backend.clone();
                // Own the backend-range results because the returned iterator cannot borrow the
                // query's owned backend string after this function returns.
                let proofs = state_ro
                    .world()
                    .proofs_by_backend_iter(&backend)
                    .map(|(_, rec)| rec)
                    .filter(move |rec| {
                        rec.id.backend.as_str() == requested_backend.as_str() && filter.applies(rec)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                Ok(proofs.into_iter())
            }
        }

        impl ValidQuery for iroha_data_model::query::proof::prelude::FindProofRecordsByStatus {
            #[metrics(+"find_proof_records_by_status")]
            #[allow(clippy::needless_collect)]
            fn execute(
                self,
                filter: CompoundPredicate<proof_model::ProofRecord>,
                state_ro: &impl StateReadOnly,
            ) -> Result<impl Iterator<Item = proof_model::ProofRecord>, Error> {
                let status = self.status;
                let requested_status = status;
                // Own the status-index results because the returned iterator cannot borrow the
                // query's owned status value after this function returns.
                let proofs = state_ro
                    .world()
                    .proofs_by_status_iter(&status)
                    .map(|(_, rec)| rec)
                    .filter(move |rec| rec.status == requested_status && filter.applies(rec))
                    .cloned()
                    .collect::<Vec<_>>();
                Ok(proofs.into_iter())
            }
        }
    }
}
