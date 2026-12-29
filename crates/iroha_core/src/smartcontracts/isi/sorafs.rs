use core::convert::TryFrom;
use std::{collections::BTreeSet, str::FromStr, sync::OnceLock};

use blake3::hash as blake3_hash;
use iroha_crypto::{Algorithm, PublicKey, ed25519_parse_signature};
use iroha_data_model::{
    asset::AssetId,
    events::data::sorafs::{
        SorafsGatewayEvent, SorafsProofHealthAlert, SorafsRepairLedgerEvent,
        SorafsRepairLedgerEventKind,
    },
    isi::error::{InstructionExecutionError, InvalidParameterError},
    metadata::Metadata,
    name::Name,
    permission::{Permission, Permissions},
    query::{
        error::{FindError, QueryExecutionFail},
        sorafs::prelude::{
            FindSorafsPinManifest, FindSorafsRepairEvents, FindSorafsRepairStatus,
            FindSorafsRepairTask, FindSorafsRepairTasks,
        },
    },
    sorafs::{
        capacity::{
            CapacityAccrual, CapacityDeclarationRecord, CapacityDisputeEvidence, CapacityDisputeId,
            CapacityDisputeRecord, CapacityDisputeStatus, CapacityFeeLedgerEntry,
            CapacityTelemetryRecord, ProviderId,
        },
        moderation_ledger::{
            REPAIR_LEDGER_MAX_APPEAL_REASON_BYTES_V1, REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1,
            REPAIR_LEDGER_MAX_IDEMPOTENCY_KEY_BYTES_V1, REPAIR_LEDGER_MAX_LEASE_MS_V1,
            REPAIR_LEDGER_MAX_RECEIPTS_V1, REPAIR_LEDGER_MIN_LEASE_MS_V1,
            REPAIR_LEDGER_TASK_VERSION_V1, REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1,
            REPAIR_QUERY_MAX_ITEMS_V1, REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1,
            RepairFinalizedCursorV1, RepairFinalizedEventPageV1, RepairFinalizedEventV1,
            RepairFinalizedStatusV1, RepairFinalizedTaskV1, RepairLedgerActionReceiptV1,
            RepairLedgerAppealRecordV1, RepairLedgerCompletedV1, RepairLedgerEscalatedV1,
            RepairLedgerFailedV1, RepairLedgerLeaseV1, RepairLedgerSlashRecordV1,
            RepairLedgerStatusV1, RepairLedgerTaskPageV1, RepairLedgerTaskV1,
            RepairLedgerTerminalKindV1, RepairLedgerTerminalOutcomeV1,
            sorafs_repair_action_digest_v1, sorafs_repair_appeal_id_v1,
            sorafs_repair_idempotency_digest_v1, sorafs_repair_task_id_v1,
        },
        pin_registry::{
            ChunkerProfileHandle, ManifestAliasBinding, ManifestAliasId, ManifestAliasRecord,
            ManifestDigest, ManifestRootCid, PinFeePayment, PinManifestFinalizedCursorV1,
            PinManifestFinalizedRecordV1, PinManifestRecord, PinPolicy, PinStatus,
            ProviderIngestCompletionAuthorityV1, ProviderIngestFinalizedAnchorV1,
            ReplicationOrderCompletionRecord, ReplicationOrderId, ReplicationOrderRecord,
            ReplicationOrderStatus, StorageClass,
        },
        pricing::{
            PricingComputationError, PricingScheduleRecord, ProviderCreditRecord,
            XOR_QUANTITY_SCALE, checked_mul_div_round_u128,
        },
    },
    state_path::StatePath,
};
use iroha_executor_data_model::permission::sorafs::CanOperateSorafsRepair;
use iroha_primitives::{
    json::Json,
    numeric::{NumericOperationError, Quantity, RoundingMode},
};
use mv::storage::{StorageReadOnly, Transaction as StorageTransaction};
use norito::{
    DecodeLimits, decode_canonical_with_limits, decode_from_bytes_with_limits,
    json::{self, Value},
};
use sorafs_manifest::{
    BLAKE3_256_MULTIHASH_CODE, ManifestValidationError, PinPolicy as ManifestPinPolicy,
    PinPolicyConstraints as ManifestPinPolicyConstraints, ProfileId,
    StorageClass as ManifestStorageClass,
    alias_cache::decode_alias_proof,
    capacity::{
        CapacityDeclarationV1, CapacityDisputeKind, CapacityDisputeV1, CapacityMetadataEntry,
        REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1, ReplicationOrderSlaV1,
        ReplicationOrderV1,
    },
    repair::{RepairReportV1, RepairSlashProposalV1, RepairTicketId},
    validate_chunker_handle, validate_manifest, validate_manifest_root_cid, validate_pin_policy,
};

use super::*;
use crate::{smartcontracts::ValidSingularQuery, state::StateTransaction};

/// Convert governance configuration into manifest validation constraints.
pub fn manifest_pin_policy_constraints_from_config(
    config: &iroha_config::parameters::actual::SorafsPinPolicyConstraints,
) -> ManifestPinPolicyConstraints {
    let allowed_storage_classes = config.allowed_storage_classes.as_ref().map(|set| {
        set.iter()
            .copied()
            .map(convert_storage_class)
            .collect::<BTreeSet<_>>()
    });

    ManifestPinPolicyConstraints {
        min_replicas_floor: config.min_replicas_floor,
        max_replicas_ceiling: config.max_replicas_ceiling,
        max_retention_epoch: config.max_retention_epoch,
        allowed_storage_classes,
        require_council_signatures: config.require_council_signatures,
    }
}

fn manifest_hex(digest: &ManifestDigest) -> String {
    hex::encode(digest.as_bytes())
}

fn round_xor_quantity_ratio(
    value: &Quantity,
    multiplier: u128,
    divisor: u128,
) -> Result<Quantity, NumericOperationError> {
    let multiplier = Quantity::from(multiplier);
    let divisor = Quantity::from(divisor);
    value.try_mul_div_decimal_round(
        multiplier.as_numeric(),
        divisor.as_numeric(),
        XOR_QUANTITY_SCALE,
        RoundingMode::NearestAway,
    )
}

fn quantity_arithmetic_error(
    context: &str,
    error: NumericOperationError,
) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(
        format!("SoraFS {context} calculation failed: {error}").into(),
    )
}

fn pricing_computation_error(
    context: &str,
    error: PricingComputationError,
) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(
        format!("SoraFS {context} calculation failed: {error}").into(),
    )
}

const STORAGE_CLASS_METADATA_KEY: &str = "sorafs.storage_class";
const PROVIDER_OWNER_METADATA_KEY: &str = "sorafs.owner_account_id";
const MAX_COUNCIL_ENVELOPE_BYTES: usize = 1024 * 1024;
const MAX_COUNCIL_ENVELOPE_SIGNATURES: usize = 64;
const MAX_COUNCIL_ENVELOPE_PROFILE_ALIASES: usize = 16;
const MAX_COUNCIL_ENVELOPE_MANIFEST_NAME_BYTES: usize = 255;
const MAX_RETIREMENT_REASON_BYTES: usize = 1024;
const MAX_ALIAS_PROOF_BYTES: usize = 1024 * 1024;
const MAX_REPLICATION_ORDER_PAYLOAD_BYTES: usize = 1024 * 1024;
const MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES: usize = 256 * 1024;
const MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES: usize = 64 * 1024;
const REPLICATION_ORDER_DECODE_LIMITS: DecodeLimits = DecodeLimits::new(
    sorafs_manifest::capacity::MAX_CAPACITY_METADATA_VALUE_BYTES,
    MAX_REPLICATION_ORDER_PAYLOAD_BYTES,
    65_536,
    MAX_REPLICATION_ORDER_PAYLOAD_BYTES * 4,
    32,
);
const CAPACITY_DECLARATION_DECODE_LIMITS: DecodeLimits = DecodeLimits::new(
    sorafs_manifest::capacity::MAX_CAPACITY_METADATA_VALUE_BYTES,
    MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES,
    131_072,
    MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES * 4,
    32,
);
const CAPACITY_DISPUTE_DECODE_LIMITS: DecodeLimits = DecodeLimits::new(
    2_048,
    MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES,
    8_192,
    MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES * 4,
    24,
);

fn decode_capacity_declaration_payload(bytes: &[u8]) -> Result<CapacityDeclarationV1, String> {
    if bytes.is_empty() || bytes.len() > MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES {
        return Err(format!(
            "payload has {} bytes; expected 1..={MAX_CAPACITY_DECLARATION_PAYLOAD_BYTES}",
            bytes.len()
        ));
    }
    decode_canonical_with_limits::<CapacityDeclarationV1>(bytes, CAPACITY_DECLARATION_DECODE_LIMITS)
        .map_err(|error| {
            if matches!(&error, norito::Error::NonCanonicalEncoding) {
                "payload must use canonical first-release Norito".to_owned()
            } else {
                error.to_string()
            }
        })
}

fn decode_capacity_dispute_payload(bytes: &[u8]) -> Result<CapacityDisputeV1, String> {
    if bytes.is_empty() || bytes.len() > MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES {
        return Err(format!(
            "payload has {} bytes; expected 1..={MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES}",
            bytes.len()
        ));
    }
    decode_canonical_with_limits::<CapacityDisputeV1>(bytes, CAPACITY_DISPUTE_DECODE_LIMITS)
        .map_err(|error| {
            if matches!(&error, norito::Error::NonCanonicalEncoding) {
                "payload must use canonical first-release Norito".to_owned()
            } else {
                error.to_string()
            }
        })
}

fn storage_class_metadata_key() -> &'static Name {
    static KEY: OnceLock<Name> = OnceLock::new();
    KEY.get_or_init(|| {
        STORAGE_CLASS_METADATA_KEY
            .parse()
            .expect("static storage class metadata key must parse")
    })
}

fn parse_storage_class_label(
    provider_id: ProviderId,
    value: &str,
) -> Result<StorageClass, InstructionExecutionError> {
    let provider_hex = hex::encode(provider_id.as_bytes());
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid_parameter(format!(
            "capacity declaration metadata `{STORAGE_CLASS_METADATA_KEY}` for provider {provider_hex} must not be empty"
        )));
    }

    let normalized = trimmed.to_ascii_lowercase();
    let class = match normalized.as_str() {
        "hot" => StorageClass::Hot,
        "warm" => StorageClass::Warm,
        "cold" => StorageClass::Cold,
        _ => {
            return Err(invalid_parameter(format!(
                "capacity declaration metadata `{STORAGE_CLASS_METADATA_KEY}` for provider {provider_hex} must be one of hot, warm, or cold (found `{trimmed}`)"
            )));
        }
    };

    Ok(class)
}

fn storage_class_from_declaration_metadata(
    provider_id: ProviderId,
    metadata: &Metadata,
    default: StorageClass,
) -> Result<StorageClass, InstructionExecutionError> {
    let Some(json_value) = metadata.get(storage_class_metadata_key()) else {
        return Ok(default);
    };

    let value: String = json_value.try_into_any().map_err(|err| {
        invalid_parameter(format!(
            "capacity declaration metadata `{STORAGE_CLASS_METADATA_KEY}` for provider {} must be a string: {err}",
            hex::encode(provider_id.as_bytes())
        ))
    })?;
    parse_storage_class_label(provider_id, &value)
}

fn storage_class_from_declaration_record(
    record: &CapacityDeclarationRecord,
    default: StorageClass,
) -> Result<StorageClass, InstructionExecutionError> {
    if record.metadata.get(storage_class_metadata_key()).is_some() {
        return storage_class_from_declaration_metadata(
            record.provider_id,
            &record.metadata,
            default,
        );
    }

    let provider_id = record.provider_id;
    let provider_hex = hex::encode(provider_id.as_bytes());
    let declaration = decode_capacity_declaration_payload(&record.declaration).map_err(|err| {
        invalid_parameter(format!(
            "invalid capacity declaration payload for provider {provider_hex}: {err}"
        ))
    })?;

    for entry in &declaration.metadata {
        if entry.key.trim() == STORAGE_CLASS_METADATA_KEY {
            return parse_storage_class_label(provider_id, &entry.value);
        }
    }

    Ok(default)
}

fn merge_declaration_metadata_into_record(
    provider_id: ProviderId,
    record_metadata: &mut Metadata,
    declaration_metadata: &[CapacityMetadataEntry],
) -> Result<(), InstructionExecutionError> {
    if declaration_metadata.is_empty() {
        return Ok(());
    }

    let provider_hex = hex::encode(provider_id.as_bytes());
    for entry in declaration_metadata {
        let key: Name = entry.key.parse().map_err(|err| {
            invalid_parameter(format!(
                "capacity declaration metadata key `{}` for provider {} is invalid: {err}",
                entry.key, provider_hex
            ))
        })?;

        let payload_value_trimmed = entry.value.trim();
        if let Some(existing) = record_metadata.get(&key) {
            let existing_str: String = existing.try_into_any().map_err(|err| {
                invalid_parameter(format!(
                    "capacity declaration metadata `{}` for provider {} must be a string to match payload: {err}",
                    entry.key, provider_hex
                ))
            })?;
            if existing_str.trim() != payload_value_trimmed {
                return Err(invalid_parameter(format!(
                    "capacity declaration metadata conflict for provider {} on key `{}`: record value `{}`, payload value `{}`",
                    provider_hex, entry.key, existing_str, entry.value
                )));
            }
            continue;
        }

        record_metadata.insert(key, Json::new(payload_value_trimmed));
    }

    Ok(())
}

fn owner_literal_matches_authority(authority: &AccountId, literal: &str) -> bool {
    literal == authority.to_string()
}

fn same_account_subject(left: &AccountId, right: &AccountId) -> bool {
    left.subject_id() == right.subject_id()
}

fn enforce_provider_owner(
    world: &impl crate::state::WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    authority: &AccountId,
    metadata: &Metadata,
    provider_hex: &str,
    now_ms: u64,
) -> Result<(), InstructionExecutionError> {
    let key = Name::from_str(PROVIDER_OWNER_METADATA_KEY).expect("static metadata key");
    let Some(value) = metadata.get(&key) else {
        return Err(invalid_parameter(format!(
            "capacity declaration metadata `{PROVIDER_OWNER_METADATA_KEY}` for provider {provider_hex} must be present"
        )));
    };

    let owner_str: String = value.try_into_any().map_err(|err| {
        invalid_parameter(format!(
            "capacity declaration metadata `{PROVIDER_OWNER_METADATA_KEY}` for provider {provider_hex} must be a string: {err}"
        ))
    })?;

    let owner_literal = owner_str.trim();
    if let Some(owner) = crate::block::parse_account_literal_with_world(
        world,
        dataspace_catalog,
        owner_literal,
        now_ms,
    ) {
        if same_account_subject(&owner, authority) {
            return Ok(());
        }
        return Err(invalid_parameter(format!(
            "capacity declaration metadata `{PROVIDER_OWNER_METADATA_KEY}` for provider {provider_hex} must match the submitting authority"
        )));
    }

    if owner_literal_matches_authority(authority, owner_literal) {
        return Ok(());
    }

    Err(invalid_parameter(format!(
        "capacity declaration metadata `{PROVIDER_OWNER_METADATA_KEY}` for provider {provider_hex} must be a canonical I105 account id or on-chain alias matching the submitting authority"
    )))
}

fn ensure_provider_owner_matches_authority(
    authority: &AccountId,
    record: &CapacityDeclarationRecord,
    world: &impl crate::state::WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    now_ms: u64,
) -> Result<(), InstructionExecutionError> {
    let provider_hex = hex::encode(record.provider_id.as_bytes());
    enforce_provider_owner(
        world,
        dataspace_catalog,
        authority,
        &record.metadata,
        &provider_hex,
        now_ms,
    )
}

fn ensure_provider_owner_registered(
    state_transaction: &StateTransaction<'_, '_>,
    provider: &ProviderId,
    authority: &AccountId,
) -> Result<(), InstructionExecutionError> {
    if let Some(owner) = state_transaction.world.provider_owners.get(provider) {
        if !same_account_subject(owner, authority) {
            return Err(invalid_parameter(format!(
                "provider {provider:?} owned by {owner}, but {authority} attempted a SoraFS operation"
            )));
        }
        return Ok(());
    }

    Err(invalid_parameter(format!(
        "provider {provider:?} has no registered owner"
    )))
}

impl Execute for iroha_data_model::isi::sorafs::RegisterProviderOwner {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanRegisterSorafsProviderOwner",
        )?;

        let provider_hex = hex::encode(self.provider_id.as_bytes());
        if let Some(existing) = state_transaction
            .world
            .provider_owners
            .get(&self.provider_id)
        {
            if same_account_subject(existing, &self.owner) {
                return Ok(());
            }
            return Err(invalid_parameter(format!(
                "provider {provider_hex} already owned by {existing} and cannot be rebound to {}",
                self.owner
            )));
        }

        state_transaction.world.account(&self.owner)?;

        state_transaction
            .world
            .provider_owners
            .insert(self.provider_id, self.owner.clone());
        grant_repair_worker_permission(state_transaction, &self.owner, self.provider_id);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::UnregisterProviderOwner {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanUnregisterSorafsProviderOwner",
        )?;

        let removed = state_transaction
            .world
            .provider_owners
            .remove(self.provider_id);
        let Some(owner) = removed else {
            return Err(invalid_parameter(format!(
                "provider {} has no registered owner",
                hex::encode(self.provider_id.as_bytes())
            )));
        };
        revoke_repair_worker_permission(state_transaction, &owner, self.provider_id);
        state_transaction
            .world
            .provider_ingest_completion_authorities
            .remove(self.provider_id);

        Ok(())
    }
}

fn validate_provider_ingest_completion_authority_successor(
    current: Option<&ProviderIngestCompletionAuthorityV1>,
    next: &ProviderIngestCompletionAuthorityV1,
) -> Result<(), InstructionExecutionError> {
    if !next.is_valid() {
        return Err(invalid_parameter(
            "provider-ingest completion authority has a zero policy identity, revision, or digest",
        ));
    }
    let Some(current) = current else {
        if next.signer_policy.revision != 1 || next.signer_policy.predecessor_digest.is_some() {
            return Err(invalid_parameter(
                "initial provider-ingest completion signer-policy identity must begin at revision 1 without a predecessor",
            ));
        }
        return Ok(());
    };
    if current == next {
        return Ok(());
    }
    let current_policy = current.signer_policy;
    let next_policy = next.signer_policy;
    if current_policy.policy_id == next_policy.policy_id {
        let expected_revision = current_policy.revision.checked_add(1).ok_or_else(|| {
            invalid_parameter("provider-ingest completion signer-policy revision overflow")
        })?;
        if next_policy.revision != expected_revision
            || next_policy.predecessor_digest != Some(current_policy.policy_digest)
            || next_policy.policy_digest == current_policy.policy_digest
        {
            return Err(invalid_parameter(
                "provider-ingest completion signer policy must be an exact predecessor-bound monotonic successor",
            ));
        }
    } else if next_policy.revision != 1 || next_policy.predecessor_digest.is_some() {
        return Err(invalid_parameter(
            "replacement provider-ingest completion signer-policy identity must begin at revision 1 without a predecessor",
        ));
    }
    Ok(())
}

impl Execute for iroha_data_model::isi::sorafs::SetProviderIngestCompletionAuthority {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanRegisterSorafsProviderOwner",
        )?;

        let provider_owner = state_transaction
            .world
            .provider_owners
            .get(&self.provider_id)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "provider {} has no registered owner",
                    hex::encode(self.provider_id.as_bytes())
                ))
            })?;
        if provider_owner != &self.next.provider_owner {
            return Err(invalid_parameter(
                "provider-ingest completion authority owner does not match the registered provider owner",
            )
            .into());
        }
        state_transaction.world.account(&self.next.provider_owner)?;

        let current = state_transaction
            .world
            .provider_ingest_completion_authorities
            .get(&self.provider_id)
            .cloned();
        if current.as_ref() == Some(&self.next) {
            validate_provider_ingest_completion_authority_successor(current.as_ref(), &self.next)?;
            return Ok(());
        }
        if current != self.expected_current {
            return Err(invalid_parameter(
                "provider-ingest completion authority compare-and-set predecessor mismatch",
            )
            .into());
        }
        validate_provider_ingest_completion_authority_successor(current.as_ref(), &self.next)?;
        state_transaction
            .world
            .provider_ingest_completion_authorities
            .insert(self.provider_id, self.next);
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::RevokeProviderIngestCompletionAuthority {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanUnregisterSorafsProviderOwner",
        )?;
        if !self.expected_current.is_valid() {
            return Err(invalid_parameter(
                "provider-ingest completion authority revocation is noncanonical",
            )
            .into());
        }
        let current = state_transaction
            .world
            .provider_ingest_completion_authorities
            .get(&self.provider_id);
        if current != Some(&self.expected_current) {
            return Err(invalid_parameter(
                "provider-ingest completion authority compare-and-remove predecessor mismatch",
            )
            .into());
        }
        state_transaction
            .world
            .provider_ingest_completion_authorities
            .remove(self.provider_id);
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::RegisterPinManifest {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let Self {
            manifest_payload,
            submitted_epoch,
            mut alias,
            successor_of,
        } = self;

        if manifest_payload.is_empty()
            || manifest_payload.len() > sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES
        {
            return Err(invalid_parameter(format!(
                "manifest payload has {} bytes; expected 1..={}",
                manifest_payload.len(),
                sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES,
            )));
        }
        let manifest =
            sorafs_manifest::decode_manifest_v1_canonical(&manifest_payload).map_err(|error| {
                invalid_parameter(format!("invalid canonical ManifestV1 payload: {error}"))
            })?;
        let mut manifest_constraints =
            manifest_pin_policy_constraints_from_config(&state_transaction.gov.sorafs_pin_policy);
        // The separately submitted approval envelope remains the authoritative
        // council gate. Embedded manifest signatures, when present, are still
        // verified by `validate_manifest`.
        manifest_constraints.require_council_signatures = false;
        validate_manifest(&manifest, &manifest_constraints).map_err(|error| {
            invalid_parameter(format!("manifest payload failed validation: {error}"))
        })?;

        let chunk_digest_sha3_256 = manifest.chunk_digest_sha3_256;
        let por_root = manifest.por_root;
        let digest = ManifestDigest::from_manifest(&manifest).map_err(|error| {
            invalid_parameter(format!("failed to derive manifest digest: {error}"))
        })?;
        let root_cid = ManifestRootCid::try_from_slice(&manifest.root_cid).map_err(|error| {
            invalid_parameter(format!("invalid manifest root CID width: {error}"))
        })?;
        let chunker = ChunkerProfileHandle {
            profile_id: manifest.chunking.profile_id.0,
            namespace: manifest.chunking.namespace.clone(),
            name: manifest.chunking.name.clone(),
            semver: manifest.chunking.semver.clone(),
            multihash_code: manifest.chunking.multihash_code,
        };
        let content_length = manifest.content_length;
        let policy = PinPolicy {
            min_replicas: manifest.pin_policy.min_replicas,
            storage_class: match manifest.pin_policy.storage_class {
                ManifestStorageClass::Hot => StorageClass::Hot,
                ManifestStorageClass::Warm => StorageClass::Warm,
                ManifestStorageClass::Cold => StorageClass::Cold,
            },
            retention_epoch: manifest.pin_policy.retention_epoch,
        };

        if policy.retention_epoch <= submitted_epoch {
            return Err(invalid_parameter(format!(
                "manifest retention epoch {} must be greater than submission epoch {submitted_epoch}",
                policy.retention_epoch,
            )));
        }
        ensure_chunker_handle(&chunker)?;
        ensure_pin_policy(&policy, &state_transaction.gov.sorafs_pin_policy)?;

        if let Some(binding) = alias.as_mut() {
            require_permission(state_transaction, authority, "CanBindSorafsAlias")?;
            let canonical_proof = validate_manifest_alias_binding(
                binding,
                &digest,
                &root_cid,
                Some((submitted_epoch, policy.retention_epoch)),
            )?;
            binding.proof = canonical_proof;
            ensure_alias_unique(
                binding,
                &state_transaction.world.pin_manifests,
                &state_transaction.world.manifest_aliases,
                None,
            )?;
        }

        if let Some(successor_of) = &successor_of {
            if successor_of.as_bytes().iter().all(|byte| *byte == 0) {
                return Err(invalid_parameter(
                    "successor manifest digest must not be zero",
                ));
            }
            ensure_successor_chain(
                &state_transaction.world.pin_manifests,
                &digest,
                successor_of,
            )?;
        }

        if state_transaction.world.pin_manifests.get(&digest).is_some() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("manifest {} already registered", manifest_hex(&digest)).into(),
            ));
        }

        let mut record = PinManifestRecord::new(
            digest,
            root_cid,
            chunker,
            chunk_digest_sha3_256,
            por_root,
            content_length,
            policy,
            authority.clone(),
            submitted_epoch,
            alias.clone(),
            successor_of,
            Metadata::default(),
        );

        let requires_council_approval = state_transaction
            .gov
            .sorafs_pin_policy
            .require_council_signatures;
        let auto_order = if requires_council_approval {
            // Consensus must retain governed submissions as pending. Torii-side
            // manifest checks are only an early rejection layer and can be
            // bypassed by clients submitting the instruction directly.
            None
        } else {
            let auto_providers = select_auto_replication_providers(
                state_transaction,
                &record.chunker,
                &record.policy,
                submitted_epoch,
            )?;
            build_auto_replication_order(&record, authority, submitted_epoch, &auto_providers)?
        };

        // Keep every fallible validation/allocation step ahead of fee movement.
        let pin_fee_payment = collect_public_pin_fee(
            state_transaction,
            authority,
            &policy,
            content_length,
            submitted_epoch,
        )?;
        record.record_pin_fee_payment(pin_fee_payment);

        if !requires_council_approval {
            record.approve(submitted_epoch, None);

            if let Some(alias) = &record.alias {
                ensure_alias_unique(
                    alias,
                    &state_transaction.world.pin_manifests,
                    &state_transaction.world.manifest_aliases,
                    Some(&digest),
                )?;
                bind_alias_record(
                    state_transaction,
                    alias,
                    &digest,
                    authority,
                    submitted_epoch,
                    record.policy.retention_epoch,
                );
            }
        }

        state_transaction.world.pin_manifests.insert(digest, record);
        if let Some(order) = auto_order {
            state_transaction
                .world
                .replication_orders
                .insert(order.order_id, order);
        }

        Ok(())
    }
}

#[allow(clippy::too_many_lines)]
impl Execute for iroha_data_model::isi::sorafs::ApprovePinManifest {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(state_transaction, authority, "CanApproveSorafsPin")?;

        let Some(mut record) = state_transaction
            .world
            .pin_manifests
            .get(&self.digest)
            .cloned()
        else {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("manifest {} not registered", manifest_hex(&self.digest)).into(),
            ));
        };

        if self.approved_epoch < record.submitted_epoch {
            return Err(invalid_parameter(format!(
                "manifest {} approval epoch {} predates submission epoch {}",
                manifest_hex(&self.digest),
                self.approved_epoch,
                record.submitted_epoch,
            )));
        }
        if self.approved_epoch >= record.policy.retention_epoch {
            return Err(invalid_parameter(format!(
                "manifest {} approval epoch {} must be earlier than retention epoch {}",
                manifest_hex(&self.digest),
                self.approved_epoch,
                record.policy.retention_epoch,
            )));
        }

        let was_pending = matches!(record.status, PinStatus::Pending);

        let executing_block_height = state_transaction._curr_block.height().get();
        let envelope_digest_from_envelope = self
            .council_envelope
            .as_deref()
            .map(|envelope| {
                verify_council_envelope(
                    &record,
                    envelope,
                    &state_transaction.gov.sorafs_pin_policy,
                    executing_block_height,
                )
            })
            .transpose()?;

        if let (Some(provided), Some(computed)) =
            (self.council_envelope_digest, envelope_digest_from_envelope)
            && provided != computed
        {
            return Err(invalid_parameter(format!(
                "manifest {} approval digest mismatch with provided envelope",
                manifest_hex(&self.digest)
            )));
        }

        let existing_digest = record.council_envelope_digest;

        let digest_to_store = match record.status {
            PinStatus::Pending => envelope_digest_from_envelope.ok_or_else(|| {
                invalid_parameter(format!(
                    "manifest {} approval requires council envelope payload",
                    manifest_hex(&self.digest)
                ))
            })?,
            PinStatus::Approved(existing_epoch) if existing_epoch == self.approved_epoch => {
                if let Some(existing) = existing_digest {
                    if envelope_digest_from_envelope.is_some_and(|digest| digest != existing)
                        || self
                            .council_envelope_digest
                            .is_some_and(|digest| digest != existing)
                    {
                        return Err(invalid_parameter(format!(
                            "manifest {} re-approval cannot replace its stored council envelope digest",
                            manifest_hex(&self.digest)
                        )));
                    }
                    existing
                } else {
                    envelope_digest_from_envelope.ok_or_else(|| {
                        invalid_parameter(format!(
                            "manifest {} re-approval requires council envelope payload because no digest is stored",
                            manifest_hex(&self.digest)
                        ))
                    })?
                }
            }
            PinStatus::Approved(_) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "manifest {} already approved with different epoch",
                        manifest_hex(&self.digest)
                    )
                    .into(),
                ));
            }
            PinStatus::Retired(_) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "manifest {} is retired and cannot be approved",
                        manifest_hex(&self.digest)
                    )
                    .into(),
                ));
            }
        };

        record.approve(self.approved_epoch, Some(digest_to_store));

        if let Some(alias) = &record.alias {
            ensure_alias_unique(
                alias,
                &state_transaction.world.pin_manifests,
                &state_transaction.world.manifest_aliases,
                Some(&self.digest),
            )?;
        }

        let auto_order = if was_pending {
            let auto_providers = select_auto_replication_providers(
                state_transaction,
                &record.chunker,
                &record.policy,
                self.approved_epoch,
            )?;
            build_auto_replication_order(&record, authority, self.approved_epoch, &auto_providers)?
        } else {
            None
        };

        // Do not publish an alias until every fallible approval step has
        // completed. This keeps a failed automatic-order build from exposing a
        // binding for a manifest that remains pending.
        if let Some(alias) = &record.alias {
            bind_alias_record(
                state_transaction,
                alias,
                &self.digest,
                authority,
                self.approved_epoch,
                record.policy.retention_epoch,
            );
        }

        state_transaction
            .world
            .pin_manifests
            .insert(self.digest, record);
        if let Some(order) = auto_order {
            state_transaction
                .world
                .replication_orders
                .insert(order.order_id, order);
        }

        Ok(())
    }
}

fn invalid_parameter(message: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        message.into(),
    ))
}

fn has_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &str,
) -> bool {
    state_transaction
        .world
        .account_permissions
        .get(authority)
        .is_some_and(|perms| perms.iter().any(|perm| perm.name() == permission))
}

fn require_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &str,
) -> Result<(), Error> {
    if has_permission(state_transaction, authority, permission) {
        Ok(())
    } else {
        Err(invalid_parameter(format!(
            "permission {permission} required for SoraFS operation"
        )))
    }
}

fn grant_repair_worker_permission(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    provider_id: ProviderId,
) {
    let permission = Permission::from(CanOperateSorafsRepair { provider_id });
    if let Some(perms) = state_transaction.world.account_permissions.get_mut(owner) {
        perms.insert(permission);
    } else {
        let mut perms = Permissions::new();
        perms.insert(permission);
        state_transaction
            .world
            .account_permissions
            .insert(owner.clone(), perms);
    }
}

fn revoke_repair_worker_permission(
    state_transaction: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    provider_id: ProviderId,
) {
    let permission = Permission::from(CanOperateSorafsRepair { provider_id });
    if let Some(perms) = state_transaction.world.account_permissions.get_mut(owner) {
        perms.remove(&permission);
    }
}

#[allow(clippy::too_many_lines)]
fn verify_council_envelope(
    record: &PinManifestRecord,
    envelope: &[u8],
    approval_policy: &iroha_config::parameters::actual::SorafsPinPolicyConstraints,
    executing_block_height: u64,
) -> Result<[u8; 32], InstructionExecutionError> {
    let manifest_label = manifest_hex(&record.digest);
    validate_council_approval_policy(approval_policy, executing_block_height, &manifest_label)?;
    if envelope.is_empty() || envelope.len() > MAX_COUNCIL_ENVELOPE_BYTES {
        return Err(invalid_parameter(format!(
            "council envelope for manifest {manifest_label} is {} bytes; expected 1..={MAX_COUNCIL_ENVELOPE_BYTES}",
            envelope.len(),
        )));
    }
    let parsed: Value = json::from_slice(envelope).map_err(|err| {
        invalid_parameter(format!(
            "invalid council envelope JSON for manifest {manifest_label}: {err}"
        ))
    })?;
    let obj = parsed.as_object().ok_or_else(|| {
        invalid_parameter(format!(
            "council envelope for manifest {manifest_label} must be a JSON object"
        ))
    })?;
    const ALLOWED_ENVELOPE_FIELDS: &[&str] = &[
        "chunk_digest_sha3_256",
        "manifest",
        "manifest_blake3",
        "profile",
        "profile_aliases",
        "signatures",
    ];
    if let Some(unknown) = obj
        .keys()
        .find(|field| !ALLOWED_ENVELOPE_FIELDS.contains(&field.as_str()))
    {
        return Err(invalid_parameter(format!(
            "council envelope for manifest {manifest_label} contains unknown field `{unknown}`"
        )));
    }

    if let Some(manifest_name) = obj.get("manifest") {
        let manifest_name = manifest_name.as_str().ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope `manifest` field for manifest {manifest_label} must be a string"
            ))
        })?;
        if manifest_name.is_empty()
            || manifest_name.len() > MAX_COUNCIL_ENVELOPE_MANIFEST_NAME_BYTES
            || manifest_name != manifest_name.trim()
            || manifest_name.chars().any(char::is_control)
        {
            return Err(invalid_parameter(format!(
                "council envelope `manifest` field for manifest {manifest_label} is not canonical"
            )));
        }
    }

    let expected_manifest_hex = hex::encode(record.digest.as_bytes());
    let manifest_hex_field = obj
        .get("manifest_blake3")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope for manifest {manifest_label} missing `manifest_blake3` field"
            ))
        })?;
    if manifest_hex_field != expected_manifest_hex {
        return Err(invalid_parameter(format!(
            "council envelope manifest digest `{manifest_hex_field}` does not match registered digest `{expected_manifest_hex}` for manifest {manifest_label}"
        )));
    }
    let expected_chunk_hex = hex::encode(record.chunk_digest_sha3_256);
    let chunk_hex_field = obj
        .get("chunk_digest_sha3_256")
        .and_then(Value::as_str)
        .ok_or_else(|| {
                invalid_parameter(format!(
                    "council envelope for manifest {manifest_label} missing `chunk_digest_sha3_256` field"
                ))
        })?;
    if chunk_hex_field != expected_chunk_hex {
        return Err(invalid_parameter(format!(
            "council envelope chunk digest `{chunk_hex_field}` does not match registered digest `{expected_chunk_hex}` for manifest {manifest_label}"
        )));
    }

    let canonical_profile = record.chunker.to_handle();
    let profile_field = obj.get("profile").and_then(Value::as_str).ok_or_else(|| {
        invalid_parameter(format!(
            "council envelope for manifest {manifest_label} missing `profile` field"
        ))
    })?;
    if profile_field != canonical_profile {
        return Err(invalid_parameter(format!(
            "council envelope profile `{profile_field}` does not match registered profile `{canonical_profile}` for manifest {manifest_label}"
        )));
    }

    if let Some(aliases_value) = obj.get("profile_aliases") {
        let aliases = aliases_value.as_array().ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope aliases for manifest {manifest_label} must be an array"
            ))
        })?;
        if aliases.is_empty() || aliases.len() > MAX_COUNCIL_ENVELOPE_PROFILE_ALIASES {
            return Err(invalid_parameter(format!(
                "council envelope aliases for manifest {manifest_label} must contain 1..={MAX_COUNCIL_ENVELOPE_PROFILE_ALIASES} entries"
            )));
        }
        let descriptor = sorafs_manifest::chunker_registry::lookup(ProfileId(
            record.chunker.profile_id,
        ))
        .ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope for manifest {manifest_label} references unknown chunker profile"
            ))
        })?;
        let mut seen = BTreeSet::new();
        for alias in aliases {
            let alias = alias.as_str().ok_or_else(|| {
                invalid_parameter(format!(
                    "council envelope aliases for manifest {manifest_label} must be strings"
                ))
            })?;
            if !descriptor.aliases.contains(&alias) {
                return Err(invalid_parameter(format!(
                    "council envelope for manifest {manifest_label} contains unknown profile alias `{alias}`"
                )));
            }
            if !seen.insert(alias) {
                return Err(invalid_parameter(format!(
                    "council envelope for manifest {manifest_label} repeats profile alias `{alias}`"
                )));
            }
        }
        if !seen.contains(canonical_profile.as_str()) {
            return Err(invalid_parameter(format!(
                "council envelope aliases for manifest {manifest_label} must include canonical profile `{canonical_profile}`"
            )));
        }
    }

    let signatures = obj
        .get("signatures")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope for manifest {manifest_label} missing `signatures` array"
            ))
        })?;
    if signatures.is_empty() {
        return Err(invalid_parameter(format!(
            "council envelope for manifest {manifest_label} must include at least one signature entry"
        )));
    }
    if signatures.len() > MAX_COUNCIL_ENVELOPE_SIGNATURES {
        return Err(invalid_parameter(format!(
            "council envelope for manifest {manifest_label} contains {} signatures; maximum is {MAX_COUNCIL_ENVELOPE_SIGNATURES}",
            signatures.len(),
        )));
    }

    let mut previous_signer: Option<[u8; 32]> = None;
    let mut verified_signatures = 0_usize;
    for entry in signatures {
        let entry = entry.as_object().ok_or_else(|| {
            invalid_parameter(format!(
                "council envelope signature entries for manifest {manifest_label} must be objects"
            ))
        })?;
        const ALLOWED_SIGNATURE_FIELDS: &[&str] =
            &["algorithm", "signature", "signer", "signer_multihash"];
        if let Some(unknown) = entry
            .keys()
            .find(|field| !ALLOWED_SIGNATURE_FIELDS.contains(&field.as_str()))
        {
            return Err(invalid_parameter(format!(
                "council envelope signature for manifest {manifest_label} contains unknown field `{unknown}`"
            )));
        }

        let algorithm = entry
            .get("algorithm")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "council envelope signature entry for manifest {manifest_label} missing `algorithm` field"
                ))
            })?;
        if algorithm != "ed25519" {
            return Err(invalid_parameter(format!(
                "unsupported council signature algorithm `{algorithm}` for manifest {manifest_label}"
            )));
        }

        let signer_hex = entry
            .get("signer")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "council envelope signature entry for manifest {manifest_label} missing `signer` field"
                ))
            })?;
        if !is_canonical_lower_hex(signer_hex, 32) {
            return Err(invalid_parameter(format!(
                "council signer `{signer_hex}` for manifest {manifest_label} must be exactly 32 bytes of lowercase hex"
            )));
        }
        let signer_bytes = hex::decode(signer_hex).map_err(|err| {
            invalid_parameter(format!(
                "invalid signer hex `{signer_hex}` in council envelope for manifest {manifest_label}: {err}"
            ))
        })?;
        let signer_array: [u8; 32] = signer_bytes.as_slice().try_into().map_err(|_| {
            invalid_parameter(format!(
                "council signer `{signer_hex}` for manifest {manifest_label} must be 32 bytes"
            ))
        })?;
        if previous_signer.is_some_and(|previous| previous >= signer_array) {
            return Err(invalid_parameter(format!(
                "council envelope signatures for manifest {manifest_label} must have distinct signer keys in canonical order"
            )));
        }
        previous_signer = Some(signer_array);
        let public_key = PublicKey::from_bytes(Algorithm::Ed25519, &signer_bytes).map_err(|err| {
            invalid_parameter(format!(
                "failed to parse council signer `{signer_hex}` for manifest {manifest_label}: {err}"
            ))
        })?;
        let trusted_signer = approval_policy
            .approval_signers
            .iter()
            .find(|trusted| trusted.public_key == public_key)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "council signer `{signer_hex}` for manifest {manifest_label} is not present in the governed approval roster"
                ))
            })?;
        if !trusted_signer.is_active_at(executing_block_height) {
            let reason = if executing_block_height < trusted_signer.valid_from_block_height {
                format!(
                    "is not active until block {}",
                    trusted_signer.valid_from_block_height
                )
            } else {
                format!(
                    "was revoked at block {}",
                    trusted_signer
                        .revoked_at_block_height
                        .expect("inactive post-activation signer must be revoked")
                )
            };
            return Err(invalid_parameter(format!(
                "council signer `{signer_hex}` for manifest {manifest_label} {reason}; executing block is {executing_block_height}"
            )));
        }

        let signature_hex = entry
            .get("signature")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "council envelope signature entry for manifest {manifest_label} missing `signature` field"
                ))
            })?;
        if !is_canonical_lower_hex(signature_hex, 64) {
            return Err(invalid_parameter(format!(
                "council signature for signer `{signer_hex}` in manifest {manifest_label} must be exactly 64 bytes of lowercase hex"
            )));
        }
        let signature_bytes = hex::decode(signature_hex).map_err(|err| {
            invalid_parameter(format!(
                "invalid signature hex for signer `{signer_hex}` in manifest {manifest_label}: {err}"
            ))
        })?;
        let signature = ed25519_parse_signature(&signature_bytes).map_err(|err| {
            invalid_parameter(format!(
                "invalid council signature material for signer `{signer_hex}` in manifest {manifest_label}: {err}"
            ))
        })?;
        signature.verify(&public_key, record.digest.as_bytes()).map_err(|err| {
            invalid_parameter(format!(
                "failed to verify council signature for signer `{signer_hex}` in manifest {manifest_label}: {err}"
            ))
        })?;

        if let Some(multihash) = entry.get("signer_multihash") {
            let multihash = multihash.as_str().ok_or_else(|| {
                invalid_parameter(format!(
                    "council signature `signer_multihash` for signer `{signer_hex}` in manifest {manifest_label} must be a string"
                ))
            })?;
            let expected_multihash = public_key.to_string();
            if multihash != expected_multihash {
                return Err(invalid_parameter(format!(
                    "council signature for signer `{signer_hex}` in manifest {manifest_label} has multihash `{multihash}` but expected `{expected_multihash}`"
                )));
            }
        }
        verified_signatures = verified_signatures
            .checked_add(1)
            .ok_or_else(|| invalid_parameter("council signature count overflow"))?;
    }

    if verified_signatures < usize::from(approval_policy.approval_quorum) {
        return Err(invalid_parameter(format!(
            "council envelope for manifest {manifest_label} has {verified_signatures} active trusted signatures; approval quorum is {}",
            approval_policy.approval_quorum
        )));
    }

    let mut digest_bytes = [0u8; 32];
    digest_bytes.copy_from_slice(blake3::hash(envelope).as_bytes());
    Ok(digest_bytes)
}

fn validate_council_approval_policy(
    policy: &iroha_config::parameters::actual::SorafsPinPolicyConstraints,
    executing_block_height: u64,
    manifest_label: &str,
) -> Result<(), InstructionExecutionError> {
    if policy.approval_signers.is_empty() {
        return Err(invalid_parameter(format!(
            "governed approval signer roster is empty for manifest {manifest_label}"
        )));
    }
    if policy.approval_signers.len() > MAX_COUNCIL_ENVELOPE_SIGNATURES {
        return Err(invalid_parameter(format!(
            "governed approval signer roster for manifest {manifest_label} contains {} entries; maximum is {MAX_COUNCIL_ENVELOPE_SIGNATURES}",
            policy.approval_signers.len()
        )));
    }
    if policy.approval_quorum == 0
        || usize::from(policy.approval_quorum) > policy.approval_signers.len()
    {
        return Err(invalid_parameter(format!(
            "governed approval quorum {} is invalid for {} signers on manifest {manifest_label}",
            policy.approval_quorum,
            policy.approval_signers.len()
        )));
    }

    let mut previous_signer_id: Option<&str> = None;
    let mut public_keys = BTreeSet::new();
    let mut active_signers = 0_usize;
    for signer in &policy.approval_signers {
        let signer_id_is_canonical = !signer.signer_id.is_empty()
            && signer.signer_id.len() <= 128
            && signer.signer_id.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'-' | b'_' | b':')
            });
        if !signer_id_is_canonical
            || previous_signer_id.is_some_and(|previous| previous >= signer.signer_id.as_str())
        {
            return Err(invalid_parameter(format!(
                "governed approval signer ids for manifest {manifest_label} must be canonical and strictly ordered"
            )));
        }
        previous_signer_id = Some(&signer.signer_id);
        if signer.public_key.algorithm() != Algorithm::Ed25519 {
            return Err(invalid_parameter(format!(
                "governed approval signer `{}` for manifest {manifest_label} is not Ed25519",
                signer.signer_id
            )));
        }
        if !public_keys.insert(signer.public_key.clone()) {
            return Err(invalid_parameter(format!(
                "governed approval roster for manifest {manifest_label} contains duplicate public keys"
            )));
        }
        if signer
            .revoked_at_block_height
            .is_some_and(|revoked_at| revoked_at <= signer.valid_from_block_height)
        {
            return Err(invalid_parameter(format!(
                "governed approval signer `{}` for manifest {manifest_label} has an invalid activation/revocation window",
                signer.signer_id
            )));
        }
        if signer.is_active_at(executing_block_height) {
            active_signers = active_signers
                .checked_add(1)
                .ok_or_else(|| invalid_parameter("active approval signer count overflow"))?;
        }
    }
    if active_signers < usize::from(policy.approval_quorum) {
        return Err(invalid_parameter(format!(
            "governed approval roster for manifest {manifest_label} has {active_signers} active signers at executing block {executing_block_height}; quorum is {}",
            policy.approval_quorum
        )));
    }
    Ok(())
}

fn is_canonical_lower_hex(value: &str, decoded_len: usize) -> bool {
    decoded_len.checked_mul(2) == Some(value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

fn ensure_chunker_handle(
    chunker: &iroha_data_model::sorafs::pin_registry::ChunkerProfileHandle,
) -> Result<(), InstructionExecutionError> {
    validate_chunker_handle(
        ProfileId(chunker.profile_id),
        &chunker.namespace,
        &chunker.name,
        &chunker.semver,
        chunker.multihash_code,
        None,
    )
    .map(|_| ())
    .map_err(|err| manifest_error(&err))
}

fn ensure_pin_policy(
    policy: &iroha_data_model::sorafs::pin_registry::PinPolicy,
    constraints: &iroha_config::parameters::actual::SorafsPinPolicyConstraints,
) -> Result<(), InstructionExecutionError> {
    let manifest_policy = ManifestPinPolicy {
        min_replicas: policy.min_replicas,
        storage_class: convert_storage_class(policy.storage_class),
        retention_epoch: policy.retention_epoch,
    };
    let manifest_constraints = manifest_pin_policy_constraints_from_config(constraints);
    validate_pin_policy(&manifest_policy, &manifest_constraints).map_err(|err| manifest_error(&err))
}

fn ensure_successor_chain(
    manifests: &impl StorageReadOnly<ManifestDigest, PinManifestRecord>,
    digest: &ManifestDigest,
    successor_of: &ManifestDigest,
) -> Result<(), InstructionExecutionError> {
    let new_hex = manifest_hex(digest);
    if successor_of.as_bytes() == digest.as_bytes() {
        return Err(invalid_parameter(format!(
            "manifest {new_hex} cannot declare itself as successor"
        )));
    }

    let mut cursor_bytes = *successor_of.as_bytes();
    let mut visited = BTreeSet::new();

    loop {
        if !visited.insert(cursor_bytes) {
            return Err(invalid_parameter(format!(
                "successor chain for manifest {new_hex} forms a cycle"
            )));
        }

        if cursor_bytes == *digest.as_bytes() {
            return Err(invalid_parameter(format!(
                "successor chain for manifest {new_hex} would create a cycle"
            )));
        }

        let cursor_digest = ManifestDigest::new(cursor_bytes);
        let Some(record) = manifests.get(&cursor_digest) else {
            return Err(invalid_parameter(format!(
                "successor manifest {} referenced by {new_hex} is not registered",
                manifest_hex(&cursor_digest)
            )));
        };

        match record.status {
            PinStatus::Approved(_) => {}
            PinStatus::Pending => {
                return Err(invalid_parameter(format!(
                    "successor manifest {} must be approved before registering successor {new_hex}",
                    manifest_hex(&cursor_digest)
                )));
            }
            PinStatus::Retired(epoch) => {
                return Err(invalid_parameter(format!(
                    "successor manifest {} was retired at epoch {epoch} and cannot accept successor {new_hex}",
                    manifest_hex(&cursor_digest)
                )));
            }
        }

        if let Some(parent) = &record.successor_of {
            cursor_bytes = *parent.as_bytes();
        } else {
            break;
        }
    }

    Ok(())
}

fn convert_storage_class(
    storage_class: iroha_data_model::sorafs::pin_registry::StorageClass,
) -> ManifestStorageClass {
    match storage_class {
        iroha_data_model::sorafs::pin_registry::StorageClass::Hot => ManifestStorageClass::Hot,
        iroha_data_model::sorafs::pin_registry::StorageClass::Warm => ManifestStorageClass::Warm,
        iroha_data_model::sorafs::pin_registry::StorageClass::Cold => ManifestStorageClass::Cold,
    }
}

fn order_hex(order_id: &ReplicationOrderId) -> String {
    hex::encode(order_id.as_bytes())
}

const AUTO_REPLICATION_ORDER_NAMESPACE: &[u8] = b"sorafs:auto-replication-order:v1";
const AUTO_REPLICATION_ORDER_SLICE_GIB: u64 = 1;
const AUTO_REPLICATION_ORDER_EPOCH_SLACK: u64 = 1;
const AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS: u32 = 86_400;
const AUTO_REPLICATION_ORDER_AVAILABILITY_PERCENT_MILLI: u32 = 99_500;
const AUTO_REPLICATION_ORDER_POR_SUCCESS_PERCENT_MILLI: u32 = 98_000;
const AUTO_REPLICATION_ORDER_SECS_PER_EPOCH: u64 = 3_600;

fn supports_chunker_profile(declaration: &CapacityDeclarationV1, profile: &str) -> bool {
    declaration.chunker_commitments.iter().any(|commitment| {
        commitment.profile_id == profile
            || commitment
                .profile_aliases
                .as_ref()
                .is_some_and(|aliases| aliases.iter().any(|alias| alias == profile))
    })
}

fn select_auto_replication_providers(
    state_transaction: &StateTransaction<'_, '_>,
    chunker: &iroha_data_model::sorafs::pin_registry::ChunkerProfileHandle,
    policy: &PinPolicy,
    submitted_epoch: u64,
) -> Result<Vec<ProviderId>, InstructionExecutionError> {
    let required_replicas = usize::from(policy.min_replicas);
    if required_replicas == 0 {
        return Ok(Vec::new());
    }

    let canonical_profile = chunker.to_handle();
    let default_storage_class = state_transaction
        .world
        .sorafs_pricing
        .get()
        .default_storage_class;
    let mut providers = Vec::new();
    providers.try_reserve_exact(required_replicas).map_err(|_| {
        invalid_parameter(format!(
            "failed to reserve automatic replication provider set of {required_replicas} entries"
        ))
    })?;

    for (provider_id, declaration_record) in state_transaction.world.capacity_declarations.iter() {
        if providers.len() == required_replicas {
            break;
        }

        if submitted_epoch < declaration_record.valid_from_epoch
            || submitted_epoch > declaration_record.valid_until_epoch
        {
            continue;
        }

        let Some(provider_owner) = state_transaction.world.provider_owners.get(provider_id) else {
            continue;
        };
        let Some(completion_authority) = state_transaction
            .world
            .provider_ingest_completion_authorities
            .get(provider_id)
        else {
            continue;
        };
        if !completion_authority.is_valid()
            || &completion_authority.provider_owner != provider_owner
        {
            continue;
        }

        let Ok(storage_class) =
            storage_class_from_declaration_record(declaration_record, default_storage_class)
        else {
            continue;
        };
        if storage_class != policy.storage_class {
            continue;
        }

        let Ok(declaration) = decode_capacity_declaration_payload(&declaration_record.declaration)
        else {
            continue;
        };
        if !supports_chunker_profile(&declaration, &canonical_profile) {
            continue;
        }

        providers.push(*provider_id);
    }

    Ok(providers)
}

fn auto_replication_order_id(
    digest: &ManifestDigest,
    assignments: &[ReplicationAssignmentV1],
) -> ReplicationOrderId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(AUTO_REPLICATION_ORDER_NAMESPACE);
    hasher.update(digest.as_bytes());
    for assignment in assignments {
        hasher.update(&assignment.provider_id);
    }
    ReplicationOrderId::new(*hasher.finalize().as_bytes())
}

fn build_auto_replication_order(
    record: &PinManifestRecord,
    issued_by: &AccountId,
    issued_epoch: u64,
    assignments: &[ProviderId],
) -> Result<Option<ReplicationOrderRecord>, InstructionExecutionError> {
    if assignments.len() < usize::from(record.policy.min_replicas) {
        return Ok(None);
    }

    let assignment_count = usize::from(record.policy.min_replicas);
    let mut canonical_assignments = Vec::new();
    canonical_assignments
        .try_reserve_exact(assignment_count)
        .map_err(|_| {
            invalid_parameter(format!(
                "failed to reserve automatic replication assignment set of {assignment_count} entries"
            ))
        })?;
    canonical_assignments.extend(assignments.iter().take(assignment_count).map(|provider| {
        ReplicationAssignmentV1 {
            provider_id: *provider.as_bytes(),
            slice_gib: AUTO_REPLICATION_ORDER_SLICE_GIB,
            lane: None,
        }
    }));
    let order_id = auto_replication_order_id(&record.digest, &canonical_assignments);
    let deadline_epoch = issued_epoch
        .checked_add(AUTO_REPLICATION_ORDER_EPOCH_SLACK)
        .ok_or_else(|| invalid_parameter("automatic replication deadline epoch overflow"))?;
    let issued_at = issued_epoch
        .checked_mul(AUTO_REPLICATION_ORDER_SECS_PER_EPOCH)
        .ok_or_else(|| invalid_parameter("automatic replication issuance time overflow"))?;
    let deadline_at = issued_at
        .checked_add(u64::from(AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS))
        .ok_or_else(|| invalid_parameter("automatic replication deadline time overflow"))?;
    let order = ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: record.root_cid.as_bytes().to_vec(),
        manifest_digest: *record.digest.as_bytes(),
        chunking_profile: record.chunker.to_handle(),
        target_replicas: record.policy.min_replicas,
        assignments: canonical_assignments,
        issued_at,
        deadline_at,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: AUTO_REPLICATION_ORDER_INGEST_DEADLINE_SECS,
            min_availability_percent_milli: AUTO_REPLICATION_ORDER_AVAILABILITY_PERCENT_MILLI,
            min_por_success_percent_milli: AUTO_REPLICATION_ORDER_POR_SUCCESS_PERCENT_MILLI,
        },
        metadata: Vec::new(),
    };
    order.validate().map_err(|error| {
        InstructionExecutionError::InvariantViolation(
            format!("automatic replication order failed validation: {error}").into(),
        )
    })?;

    let canonical_order = norito::encode_canonical(&order).map_err(|error| {
        InstructionExecutionError::InvariantViolation(
            format!("failed to encode automatic replication order: {error}").into(),
        )
    })?;
    Ok(Some(ReplicationOrderRecord {
        order_id,
        manifest_digest: record.digest,
        manifest_root_cid: record.root_cid,
        issued_by: issued_by.clone(),
        issued_epoch,
        deadline_epoch,
        canonical_order,
        assignment_revision: 1,
        provider_completions: Vec::new(),
        status: ReplicationOrderStatus::Pending,
    }))
}

fn collect_public_pin_fee(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    policy: &PinPolicy,
    content_length: u64,
    submitted_epoch: u64,
) -> Result<PinFeePayment, InstructionExecutionError> {
    let amount = state_transaction
        .world
        .sorafs_pricing
        .get()
        .public_pin_fee(
            policy.storage_class,
            content_length,
            policy.min_replicas,
            submitted_epoch,
            policy.retention_epoch,
        )
        .map_err(|error| pricing_computation_error("public pin fee", error))?;
    let fee_asset_id = state_transaction.gov.sorafs_pin_fee_asset_id.clone();
    let treasury_account_id = state_transaction
        .gov
        .sorafs_pin_fee_treasury_account
        .clone();
    let source_id = AssetId::new(fee_asset_id.clone(), authority.clone());

    crate::smartcontracts::isi::asset::isi::execute_user_numeric_asset_transfer(
        state_transaction,
        authority,
        source_id,
        treasury_account_id.clone(),
        amount.clone(),
    )?;

    Ok(PinFeePayment {
        paid_by: authority.clone(),
        fee_asset_id,
        treasury_account_id,
        amount,
    })
}

fn manifest_error(err: &ManifestValidationError) -> InstructionExecutionError {
    invalid_parameter(format!("manifest validation failed: {err}"))
}

fn validate_manifest_alias_binding(
    alias: &ManifestAliasBinding,
    expected_manifest: &ManifestDigest,
    expected_root_cid: &ManifestRootCid,
    expected_epoch_bounds: Option<(u64, u64)>,
) -> Result<Vec<u8>, InstructionExecutionError> {
    validate_alias_segment(&alias.namespace, "namespace")?;
    validate_alias_segment(&alias.name, "name")?;

    if alias.proof.is_empty() {
        return Err(invalid_parameter(
            "alias proof must not be empty; provide AliasBindingV1 Norito payload".to_string(),
        ));
    }
    if alias.proof.len() > MAX_ALIAS_PROOF_BYTES {
        return Err(invalid_parameter(format!(
            "alias proof is {} bytes; maximum is {MAX_ALIAS_PROOF_BYTES}",
            alias.proof.len(),
        )));
    }

    let bundle = {
        // The manifest helper validates canonicality and recomputes the
        // Norito-derived binding leaf internally. Scope the complete verified
        // decode to the fixed V1 layout so caller ambient state cannot affect
        // proof admission or identity.
        let _canonical_flags =
            norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        decode_alias_proof(&alias.proof)
    }
    .map_err(|err| invalid_parameter(format!("alias proof failed verification: {err}")))?;

    let expected_alias = format!("{}/{}", alias.namespace, alias.name);
    if bundle.binding.alias != expected_alias {
        return Err(invalid_parameter(format!(
            "alias proof alias `{}` does not match requested alias `{expected_alias}`",
            bundle.binding.alias
        )));
    }

    if bundle.binding.manifest_cid.as_slice() != expected_root_cid.as_bytes() {
        return Err(invalid_parameter(format!(
            "alias proof manifest CID does not match content root registered for manifest {}",
            manifest_hex(expected_manifest)
        )));
    }

    if let Some((bound_epoch, expiry_epoch)) = expected_epoch_bounds {
        if bundle.binding.bound_at != bound_epoch {
            return Err(invalid_parameter(format!(
                "alias proof bound_at {} does not match requested bound_epoch {}",
                bundle.binding.bound_at, bound_epoch
            )));
        }
        if bundle.binding.expiry_epoch != expiry_epoch {
            return Err(invalid_parameter(format!(
                "alias proof expiry_epoch {} does not match requested expiry_epoch {}",
                bundle.binding.expiry_epoch, expiry_epoch
            )));
        }
    }

    norito::encode_canonical(&bundle).map_err(|err| {
        invalid_parameter(format!("failed to canonicalize alias proof bundle: {err}"))
    })
}

fn validate_alias_segment(value: &str, field: &str) -> Result<(), InstructionExecutionError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid_parameter(format!(
            "alias {field} must not be empty"
        )));
    }
    if trimmed.len() > 128 {
        return Err(invalid_parameter(format!(
            "alias {field} `{trimmed}` exceeds 128 characters"
        )));
    }
    if trimmed != value {
        return Err(invalid_parameter(format!(
            "alias {field} must not include surrounding whitespace"
        )));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '-' | '_'))
    {
        return Err(invalid_parameter(format!(
            "alias {field} `{trimmed}` contains invalid characters; expected lowercase ASCII, digits, '.', '-', '_'"
        )));
    }
    Ok(())
}

fn alias_label(alias: &ManifestAliasBinding) -> String {
    format!("{}/{}", alias.namespace, alias.name)
}

fn ensure_alias_unique(
    alias: &ManifestAliasBinding,
    manifests: &impl StorageReadOnly<ManifestDigest, PinManifestRecord>,
    alias_records: &impl StorageReadOnly<ManifestAliasId, ManifestAliasRecord>,
    current_manifest: Option<&ManifestDigest>,
) -> Result<(), InstructionExecutionError> {
    let requested = alias_label(alias);
    let alias_id = ManifestAliasId::from(alias);

    for (digest, record) in manifests.iter() {
        if record.alias.as_ref().is_some_and(|existing| {
            existing.namespace == alias.namespace && existing.name == alias.name
        }) && (current_manifest != Some(digest))
        {
            return Err(invalid_parameter(format!(
                "alias `{requested}` is already bound to manifest {}",
                manifest_hex(digest)
            )));
        }
    }

    if let Some(existing) = alias_records.get(&alias_id)
        && current_manifest.is_none_or(|current| !existing.targets_manifest(current))
    {
        return Err(invalid_parameter(format!(
            "alias `{requested}` is already associated with manifest {}",
            manifest_hex(&existing.manifest)
        )));
    }

    Ok(())
}

fn bind_alias_record(
    state_transaction: &mut StateTransaction<'_, '_>,
    alias: &ManifestAliasBinding,
    manifest: &ManifestDigest,
    authority: &AccountId,
    bound_epoch: u64,
    expiry_epoch: u64,
) {
    let alias_id = ManifestAliasId::from(alias);
    drop_alias_binding_if_matches(
        &mut state_transaction.world.manifest_aliases,
        alias,
        manifest,
    );
    let record = ManifestAliasRecord::new(
        alias.clone(),
        *manifest,
        authority.clone(),
        bound_epoch,
        expiry_epoch,
    );
    state_transaction
        .world
        .manifest_aliases
        .insert(alias_id, record);
}

fn drop_alias_binding_if_matches(
    aliases: &mut StorageTransaction<'_, '_, ManifestAliasId, ManifestAliasRecord>,
    alias: &ManifestAliasBinding,
    manifest: &ManifestDigest,
) {
    let alias_id = ManifestAliasId::from(alias);
    if let Some(existing) = aliases.get(&alias_id)
        && existing.targets_manifest(manifest)
    {
        aliases.remove(alias_id);
    }
}

#[cfg(test)]
mod pin_policy_tests {
    use super::*;

    #[test]
    fn manifest_constraints_reflect_config() {
        use iroha_config::parameters::actual::SorafsPinPolicyConstraints as ConfigConstraints;
        use iroha_data_model::sorafs::pin_registry::StorageClass as DmStorageClass;

        let mut allowed = BTreeSet::new();
        allowed.insert(DmStorageClass::Hot);
        allowed.insert(DmStorageClass::Cold);

        let config = ConfigConstraints {
            min_replicas_floor: 2,
            max_replicas_ceiling: Some(4),
            max_retention_epoch: Some(10),
            allowed_storage_classes: Some(allowed.clone()),
            require_council_signatures: true,
            approval_quorum: 1,
            approval_signers: Vec::new(),
        };

        let constraints = manifest_pin_policy_constraints_from_config(&config);
        assert_eq!(constraints.min_replicas_floor, 2);
        assert_eq!(constraints.max_replicas_ceiling, Some(4));
        assert_eq!(constraints.max_retention_epoch, Some(10));
        assert!(constraints.require_council_signatures);
        let produced = constraints
            .allowed_storage_classes
            .expect("allowed storage classes propagated");
        assert_eq!(
            produced,
            allowed
                .into_iter()
                .map(super::convert_storage_class)
                .collect::<BTreeSet<_>>()
        );
    }
}

impl Execute for iroha_data_model::isi::sorafs::RetirePinManifest {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(state_transaction, authority, "CanRetireSorafsPin")?;

        let Some(mut record) = state_transaction
            .world
            .pin_manifests
            .get(&self.digest)
            .cloned()
        else {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("manifest {} not registered", manifest_hex(&self.digest)).into(),
            ));
        };

        if self.retired_epoch < record.submitted_epoch {
            return Err(invalid_parameter(format!(
                "manifest {} retirement epoch {} predates submission epoch {}",
                manifest_hex(&self.digest),
                self.retired_epoch,
                record.submitted_epoch,
            )));
        }
        if let PinStatus::Approved(approved_epoch) = record.status
            && self.retired_epoch < approved_epoch
        {
            return Err(invalid_parameter(format!(
                "manifest {} retirement epoch {} predates approval epoch {}",
                manifest_hex(&self.digest),
                self.retired_epoch,
                approved_epoch,
            )));
        }
        if let Some(reason) = self.reason.as_deref()
            && (reason.is_empty()
                || reason.len() > MAX_RETIREMENT_REASON_BYTES
                || reason != reason.trim()
                || reason.chars().any(char::is_control))
        {
            return Err(invalid_parameter(format!(
                "manifest {} retirement reason must be canonical, non-empty, control-free UTF-8 of at most {MAX_RETIREMENT_REASON_BYTES} bytes",
                manifest_hex(&self.digest),
            )));
        }

        if matches!(record.status, PinStatus::Retired(existing) if existing == self.retired_epoch)
            && record.retirement_reason.as_deref() == self.reason.as_deref()
        {
            return Ok(());
        }

        if let PinStatus::Retired(existing_epoch) = record.status {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "manifest {} already retired at epoch {}",
                    manifest_hex(&self.digest),
                    existing_epoch
                )
                .into(),
            ));
        }

        let pending_order_count = state_transaction
            .world
            .replication_orders
            .iter()
            .filter(|(_, order)| {
                order.manifest_digest == self.digest
                    && matches!(order.status, ReplicationOrderStatus::Pending)
            })
            .count();
        let mut pending_order_ids = Vec::new();
        pending_order_ids
            .try_reserve_exact(pending_order_count)
            .map_err(|_| {
                invalid_parameter(format!(
                    "failed to reserve {pending_order_count} replication-order retirements for manifest {}",
                    manifest_hex(&self.digest),
                ))
            })?;
        pending_order_ids.extend(
            state_transaction
                .world
                .replication_orders
                .iter()
                .filter(|(_, order)| {
                    order.manifest_digest == self.digest
                        && matches!(order.status, ReplicationOrderStatus::Pending)
                })
                .map(|(order_id, _)| *order_id),
        );

        for order_id in pending_order_ids {
            let Some(mut order) = state_transaction
                .world
                .replication_orders
                .get(&order_id)
                .cloned()
            else {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "replication order {} disappeared while retiring manifest {}",
                        order_hex(&order_id),
                        manifest_hex(&self.digest),
                    )
                    .into(),
                ));
            };
            order.status = ReplicationOrderStatus::Expired(self.retired_epoch);
            state_transaction
                .world
                .replication_orders
                .insert(order_id, order);
        }

        if let Some(alias) = &record.alias {
            drop_alias_binding_if_matches(
                &mut state_transaction.world.manifest_aliases,
                alias,
                &self.digest,
            );
        }

        record.retire(self.retired_epoch, self.reason.clone());
        state_transaction
            .world
            .pin_manifests
            .insert(self.digest, record);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::BindManifestAlias {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(state_transaction, authority, "CanBindSorafsAlias")?;

        let Self {
            digest,
            mut binding,
            bound_epoch,
            expiry_epoch,
        } = self;

        if expiry_epoch < bound_epoch {
            return Err(invalid_parameter(
                "alias expiry epoch must be greater than or equal to bound epoch",
            ));
        }

        let manifest_label = manifest_hex(&digest);

        let mut record = state_transaction
            .world
            .pin_manifests
            .get(&digest)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("manifest {manifest_label} not registered").into(),
                )
            })?;

        let canonical_proof = validate_manifest_alias_binding(
            &binding,
            &digest,
            &record.root_cid,
            Some((bound_epoch, expiry_epoch)),
        )?;
        binding.proof = canonical_proof;

        if !matches!(record.status, PinStatus::Approved(_)) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("manifest {manifest_label} must be approved before binding an alias")
                    .into(),
            ));
        }

        let approved_epoch = match record.status {
            PinStatus::Approved(epoch) => epoch,
            _ => unreachable!("checked above"),
        };
        if bound_epoch < approved_epoch {
            return Err(invalid_parameter(format!(
                "alias bound_epoch {bound_epoch} precedes manifest approval epoch {approved_epoch} \
                 for {manifest_label}"
            )));
        }
        if expiry_epoch > record.policy.retention_epoch {
            return Err(invalid_parameter(format!(
                "alias expiry epoch {expiry_epoch} exceeds manifest retention epoch \
                 {retention_epoch} for {manifest_label}",
                retention_epoch = record.policy.retention_epoch,
            )));
        }

        ensure_alias_unique(
            &binding,
            &state_transaction.world.pin_manifests,
            &state_transaction.world.manifest_aliases,
            Some(&digest),
        )?;

        if let Some(existing) = &record.alias
            && ManifestAliasId::from(existing) != ManifestAliasId::from(&binding)
        {
            drop_alias_binding_if_matches(
                &mut state_transaction.world.manifest_aliases,
                existing,
                &digest,
            );
        }

        bind_alias_record(
            state_transaction,
            &binding,
            &digest,
            authority,
            bound_epoch,
            expiry_epoch,
        );

        record.alias = Some(binding);
        state_transaction.world.pin_manifests.insert(digest, record);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::RegisterCapacityDeclaration {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut record: CapacityDeclarationRecord = self.record;
        let provider_id = record.provider_id;
        let provider_hex = hex::encode(provider_id.as_bytes());

        let declaration =
            decode_capacity_declaration_payload(&record.declaration).map_err(|err| {
                invalid_parameter(format!(
                    "invalid capacity declaration payload for provider {provider_hex}: {err}"
                ))
            })?;

        declaration.validate().map_err(|err| {
            invalid_parameter(format!(
                "capacity declaration validation failed for provider {provider_hex}: {err}"
            ))
        })?;

        let payload_provider = ProviderId::new(declaration.provider_id);
        if payload_provider != provider_id {
            return Err(invalid_parameter(format!(
                "capacity declaration provider mismatch: record {provider_hex}, payload {}",
                hex::encode(payload_provider.as_bytes())
            )));
        }

        if declaration.committed_capacity_gib != record.committed_capacity_gib {
            return Err(invalid_parameter(format!(
                "capacity declaration committed capacity mismatch for provider {provider_hex}: \
                 summary {} GiB vs payload {} GiB",
                record.committed_capacity_gib, declaration.committed_capacity_gib
            )));
        }

        merge_declaration_metadata_into_record(
            provider_id,
            &mut record.metadata,
            &declaration.metadata,
        )?;
        enforce_provider_owner(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            authority,
            &record.metadata,
            &provider_hex,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        if let Some(existing_owner) = state_transaction.world.provider_owners.get(&provider_id) {
            if !same_account_subject(existing_owner, authority) {
                return Err(invalid_parameter(format!(
                    "provider {provider_hex} is already owned by {existing_owner} and cannot be rebound to {authority}"
                )));
            }
        }
        state_transaction
            .world
            .provider_owners
            .insert(provider_id, authority.clone());
        grant_repair_worker_permission(state_transaction, authority, provider_id);

        state_transaction
            .world
            .capacity_declarations
            .insert(provider_id, record.clone());

        let mut ledger = state_transaction
            .world
            .capacity_fee_ledger
            .get(&provider_id)
            .cloned()
            .unwrap_or_else(|| CapacityFeeLedgerEntry {
                provider_id,
                ..Default::default()
            });
        ledger.provider_id = provider_id;
        ledger.total_declared_gib = u128::from(declaration.committed_capacity_gib);
        ledger.last_updated_epoch = record.registered_epoch;

        state_transaction
            .world
            .capacity_fee_ledger
            .insert(provider_id, ledger);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::RecordCapacityTelemetry {
    #[allow(clippy::too_many_lines)]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let record: CapacityTelemetryRecord = self.record;
        let provider_id = record.provider_id;
        let policy = &state_transaction.gov.sorafs_telemetry;

        let reject = |reason: &str| {
            #[cfg(feature = "telemetry")]
            {
                state_transaction
                    .telemetry
                    .record_sorafs_capacity_telemetry_reject(
                        &hex::encode(provider_id.as_bytes()),
                        reason,
                    );
            }
            Err(invalid_parameter(format!(
                "capacity telemetry rejected: {reason}"
            )))
        };

        if policy.require_submitter {
            if let Some(overrides) = policy.per_provider_submitters.get(&provider_id) {
                if !overrides
                    .iter()
                    .any(|allowed| same_account_subject(allowed, authority))
                {
                    return reject("unauthorised_submitter_provider");
                }
            } else if !policy
                .submitters
                .iter()
                .any(|allowed| same_account_subject(allowed, authority))
            {
                return reject("unauthorised_submitter");
            }
        }

        if policy.require_nonce && record.nonce == 0 {
            return reject("missing_nonce");
        }

        let declaration_record = state_transaction
            .world
            .capacity_declarations
            .get(&provider_id)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("capacity telemetry received for unknown provider {provider_id:?}")
                        .into(),
                )
            })?;
        ensure_provider_owner_matches_authority(
            authority,
            declaration_record,
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        if let Some(owner) = state_transaction.world.provider_owners.get(&provider_id)
            && !same_account_subject(owner, authority)
        {
            return reject("provider_owner_mismatch");
        }

        let mut ledger = state_transaction
            .world
            .capacity_fee_ledger
            .get(&provider_id)
            .cloned()
            .unwrap_or_else(|| CapacityFeeLedgerEntry {
                provider_id,
                ..Default::default()
            });
        ledger.provider_id = provider_id;

        if policy.reject_zero_capacity
            && (record.declared_gib == 0 || record.effective_gib == 0 || record.utilised_gib == 0)
        {
            return reject("zero_capacity_window");
        }

        let committed_capacity = declaration_record.committed_capacity_gib;
        if record.declared_gib > committed_capacity
            || record.effective_gib > committed_capacity
            || record.utilised_gib > committed_capacity
        {
            return reject("capacity_exceeds_commitment");
        }

        if record.effective_gib > record.declared_gib || record.utilised_gib > record.declared_gib {
            return reject("capacity_exceeds_declaration");
        }

        if record.window_end_epoch <= record.window_start_epoch {
            return reject("invalid_window_bounds");
        }
        let Some(window_secs) = record
            .window_end_epoch
            .checked_sub(record.window_start_epoch)
        else {
            return reject("invalid_window_bounds");
        };

        if record.nonce != 0 && ledger.last_nonce == record.nonce {
            if record.window_start_epoch == ledger.last_window_start_epoch
                && record.window_end_epoch == ledger.last_window_end_epoch
            {
                // Idempotent submission: already applied.
                return Ok(());
            }
            return reject("replayed_nonce");
        }

        if ledger.last_window_end_epoch > 0 {
            if record.window_start_epoch < ledger.last_window_end_epoch {
                return reject("overlapping_window");
            }
            if record.window_end_epoch <= ledger.last_window_end_epoch {
                return reject("stale_window");
            }
            let Some(gap) = record
                .window_start_epoch
                .checked_sub(ledger.last_window_end_epoch)
            else {
                return reject("overlapping_window");
            };
            if gap > policy.max_window_gap.as_secs() {
                return reject("window_gap_exceeded");
            }
        }

        let pricing_schedule = state_transaction.world.sorafs_pricing.get();
        let storage_class = storage_class_from_declaration_record(
            declaration_record,
            pricing_schedule.default_storage_class,
        )?;
        let storage_fee = pricing_schedule
            .storage_charge(storage_class, record.utilised_gib, window_secs)
            .map_err(|error| pricing_computation_error("storage fee", error))?;
        let uptime_bps = u128::from(record.uptime_bps.min(10_000));
        let por_bps = u128::from(record.por_success_bps.min(10_000));
        let health_multiplier = uptime_bps.checked_mul(por_bps).ok_or_else(|| {
            pricing_computation_error(
                "health multiplier",
                PricingComputationError::ArithmeticOverflow("health multiplier"),
            )
        })?;
        let storage_fee =
            round_xor_quantity_ratio(&storage_fee, health_multiplier, 10_000_u128 * 10_000_u128)
                .map_err(|error| quantity_arithmetic_error("health-adjusted storage fee", error))?;
        let egress_fee = pricing_schedule
            .egress_charge_bytes(storage_class, record.egress_bytes)
            .map_err(|error| pricing_computation_error("egress fee", error))?;
        let expected_storage = pricing_schedule
            .expected_settlement_storage_charge(storage_class, record.utilised_gib)
            .map_err(|error| pricing_computation_error("expected settlement", error))?;
        let expected_settlement = expected_storage
            .checked_add(&egress_fee)
            .map_err(|error| quantity_arithmetic_error("expected settlement", error))?;

        ledger
            .accrue(&CapacityAccrual {
                declared_delta_gib: u128::from(record.declared_gib),
                utilised_delta_gib: u128::from(record.utilised_gib),
                storage_fee_delta: storage_fee.clone(),
                egress_fee_delta: egress_fee.clone(),
                expected_settlement: expected_settlement.clone(),
                window_start_epoch: record.window_start_epoch,
                window_end_epoch: record.window_end_epoch,
                nonce: record.nonce,
            })
            .map_err(|error| {
                InstructionExecutionError::InvariantViolation(
                    format!("SoraFS capacity fee ledger accrual failed: {error}").into(),
                )
            })?;
        let mut proof_alert: Option<SorafsProofHealthAlert> = None;
        if let Some(mut credit_record) = state_transaction
            .world
            .provider_credit_ledger
            .get(&provider_id)
            .cloned()
        {
            let debit = storage_fee
                .checked_add(&egress_fee)
                .map_err(|error| quantity_arithmetic_error("credit debit", error))?;
            credit_record
                .apply_charge(&debit, record.window_end_epoch)
                .map_err(|error| {
                    InstructionExecutionError::InvariantViolation(
                        format!("SoraFS provider credit charge failed: {error}").into(),
                    )
                })?;
            credit_record.required_bond = pricing_schedule
                .required_collateral(
                    storage_class,
                    record.utilised_gib,
                    credit_record.onboarding_epoch,
                    record.window_end_epoch,
                )
                .map_err(|error| pricing_computation_error("required collateral", error))?;
            credit_record.expected_settlement = expected_settlement.clone();
            let low_balance_threshold = pricing_schedule
                .low_balance_threshold(&expected_settlement)
                .map_err(|error| pricing_computation_error("low-balance threshold", error))?;
            credit_record.track_low_balance(&low_balance_threshold, record.window_end_epoch);

            let penalty_policy = &state_transaction.gov.sorafs_penalty;
            // Treat failure counters as authoritative even when challenge/window counters are
            // missing, so we don't suppress proof-failure penalties and alerts.
            let pdp_fail = record.pdp_failures > penalty_policy.max_pdp_failures;
            let potr_fail = record.potr_breaches > penalty_policy.max_potr_breaches;
            let proof_failure = pdp_fail || potr_fail;
            let penalties_enabled =
                penalty_policy.penalty_bond_bps > 0 && penalty_policy.strike_threshold > 0;
            if penalties_enabled {
                let utilisation_ratio_bps = if record.declared_gib == 0 {
                    10_000_u128
                } else {
                    checked_mul_div_round_u128(
                        u128::from(record.utilised_gib),
                        10_000,
                        u128::from(record.declared_gib),
                    )
                    .map_err(|error| pricing_computation_error("utilisation ratio", error))?
                };
                let utilisation_floor =
                    u128::from(penalty_policy.utilisation_floor_bps.min(10_000));
                let uptime_floor = u32::from(penalty_policy.uptime_floor_bps.min(10_000));
                let por_floor = u32::from(penalty_policy.por_success_floor_bps.min(10_000));

                let utilisation_fail = utilisation_ratio_bps < utilisation_floor;
                let uptime_fail = record.uptime_bps < uptime_floor;
                let por_success_below_floor = record.por_success_bps < por_floor;

                if proof_failure {
                    let previous_strikes = credit_record.under_delivery_strikes;
                    credit_record.under_delivery_strikes = penalty_policy.strike_threshold;
                    proof_alert = Some(SorafsProofHealthAlert {
                        provider_id,
                        window_start_epoch: record.window_start_epoch,
                        window_end_epoch: record.window_end_epoch,
                        prior_strikes: previous_strikes,
                        strike_threshold: penalty_policy.strike_threshold,
                        pdp_challenges: record.pdp_challenges,
                        pdp_failures: record.pdp_failures,
                        potr_windows: record.potr_windows,
                        potr_breaches: record.potr_breaches,
                        triggered_by_pdp: pdp_fail,
                        triggered_by_potr: potr_fail,
                        max_pdp_failures: penalty_policy.max_pdp_failures,
                        max_potr_breaches: penalty_policy.max_potr_breaches,
                        penalty_bond_bps: penalty_policy.penalty_bond_bps,
                        penalty_applied: Quantity::zero(),
                        cooldown_active: false,
                    });
                    iroha_logger::warn!(
                        provider_id = %hex::encode(provider_id.as_bytes()),
                        pdp_challenges = record.pdp_challenges,
                        pdp_failures = record.pdp_failures,
                        potr_windows = record.potr_windows,
                        potr_breaches = record.potr_breaches,
                        "capacity telemetry reported PDP/PoTR failures; forcing immediate strike"
                    );
                } else if utilisation_fail || uptime_fail || por_success_below_floor {
                    credit_record.add_strike().map_err(|error| {
                        InstructionExecutionError::InvariantViolation(
                            format!("SoraFS provider strike update failed: {error}").into(),
                        )
                    })?;
                } else {
                    credit_record.reset_strikes();
                }

                let strikes_met =
                    credit_record.under_delivery_strikes >= penalty_policy.strike_threshold;
                let cooldown_secs = penalty_policy
                    .cooldown_window_secs(pricing_schedule.credit.settlement_window_secs);
                let within_cooldown = if let Some(epoch) = credit_record.last_penalty_epoch {
                    let Some(elapsed) = record.window_end_epoch.checked_sub(epoch) else {
                        return reject("penalty_epoch_in_future");
                    };
                    cooldown_secs > 0 && elapsed < cooldown_secs
                } else {
                    false
                };
                if let Some(alert) = proof_alert.as_mut() {
                    alert.cooldown_active = within_cooldown;
                }

                if strikes_met && !within_cooldown {
                    let calculated_penalty = round_xor_quantity_ratio(
                        &credit_record.bonded,
                        u128::from(penalty_policy.penalty_bond_bps),
                        10_000,
                    )
                    .map_err(|error| quantity_arithmetic_error("provider penalty", error))?;
                    let penalty_amount = if calculated_penalty > credit_record.bonded {
                        credit_record.bonded.clone()
                    } else {
                        calculated_penalty
                    };
                    if let Some(alert) = proof_alert.as_mut() {
                        alert.penalty_applied = penalty_amount.clone();
                    }

                    if !penalty_amount.is_zero() {
                        credit_record
                            .apply_penalty(&penalty_amount, record.window_end_epoch)
                            .map_err(|error| {
                                InstructionExecutionError::InvariantViolation(
                                    format!("SoraFS provider penalty failed: {error}").into(),
                                )
                            })?;
                        ledger
                            .apply_penalty(&penalty_amount, record.window_end_epoch)
                            .map_err(|error| {
                                InstructionExecutionError::InvariantViolation(
                                    format!("SoraFS capacity penalty ledger failed: {error}")
                                        .into(),
                                )
                            })?;
                    } else {
                        credit_record.reset_strikes();
                    }
                }
            }

            state_transaction
                .world
                .provider_credit_ledger
                .insert(provider_id, credit_record);
        }

        state_transaction
            .world
            .capacity_fee_ledger
            .insert(provider_id, ledger);

        if let Some(alert) = proof_alert {
            #[cfg(feature = "telemetry")]
            {
                state_transaction
                    .telemetry
                    .record_sorafs_proof_health_alert(&alert);
            }
            state_transaction
                .world
                .emit_events(Some(SorafsGatewayEvent::ProofHealth(alert)));
        }

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::RegisterCapacityDispute {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(state_transaction, authority, "CanFileSorafsCapacityDispute")?;

        let mut record: CapacityDisputeRecord = self.record;

        let dispute = decode_capacity_dispute_payload(&record.dispute_payload)
            .map_err(|err| invalid_parameter(format!("invalid capacity dispute payload: {err}")))?;
        dispute.validate().map_err(|err| {
            invalid_parameter(format!("capacity dispute validation failed: {err}"))
        })?;

        let dispute_id = CapacityDisputeId::new(*blake3_hash(&record.dispute_payload).as_bytes());
        if record.dispute_id != dispute_id {
            return Err(invalid_parameter(
                "capacity dispute identifier mismatch with payload digest",
            ));
        }

        let provider_id = ProviderId::new(dispute.provider_id);
        if record.provider_id != provider_id {
            return Err(invalid_parameter(
                "capacity dispute provider identifier mismatch",
            ));
        }
        if record.complainant_id != dispute.complainant_id {
            return Err(invalid_parameter(
                "capacity dispute complainant identifier mismatch",
            ));
        }
        if record.replication_order_id != dispute.replication_order_id {
            return Err(invalid_parameter(
                "capacity dispute replication order identifier mismatch",
            ));
        }

        if matches!(dispute.kind, CapacityDisputeKind::ReplicationShortfall)
            && dispute.replication_order_id.is_none()
        {
            return Err(invalid_parameter(
                "capacity dispute replication order identifier is required for replication shortfall",
            ));
        }

        if let Some(replication_order_id) = dispute.replication_order_id {
            let order_id = ReplicationOrderId::new(replication_order_id);
            if state_transaction
                .world
                .replication_orders
                .get(&order_id)
                .is_none()
            {
                return Err(invalid_parameter(
                    "capacity dispute references unknown replication order",
                ));
            }
        }

        record.kind = dispute.kind as u8;
        record.replication_order_id = dispute.replication_order_id;
        record.submitted_epoch = dispute.submitted_epoch;
        record.description.clone_from(&dispute.description);
        record
            .requested_remedy
            .clone_from(&dispute.requested_remedy);
        record.evidence = CapacityDisputeEvidence {
            digest: dispute.evidence.evidence_digest,
            media_type: dispute.evidence.media_type.clone(),
            uri: dispute.evidence.uri.clone(),
            size_bytes: dispute.evidence.size_bytes,
        };
        record.status = CapacityDisputeStatus::Pending;

        if state_transaction
            .world
            .capacity_declarations
            .get(&provider_id)
            .is_none()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("capacity dispute received for unknown provider {provider_id:?}").into(),
            ));
        }

        if let Some(existing) = state_transaction
            .world
            .capacity_disputes
            .get(&dispute_id)
            .cloned()
        {
            if !capacity_dispute_immutable_fields_match(&existing, &record) {
                return Err(InstructionExecutionError::InvariantViolation(
                    "capacity dispute id aliases different immutable content".into(),
                ));
            }
            super::sorafs_reputation::validate_capacity_dispute_opened_replay(
                state_transaction,
                authority,
                &existing,
            )?;
            return Ok(());
        }

        super::sorafs_reputation::append_capacity_dispute_opened(
            state_transaction,
            authority,
            &record,
        )?;
        state_transaction
            .world
            .capacity_disputes
            .insert(dispute_id, record);

        Ok(())
    }
}

fn capacity_dispute_immutable_fields_match(
    existing: &CapacityDisputeRecord,
    candidate: &CapacityDisputeRecord,
) -> bool {
    // Lifecycle status is intentionally excluded: replaying the canonical
    // intake remains idempotent after the separate governed resolution.
    existing.dispute_id == candidate.dispute_id
        && existing.provider_id == candidate.provider_id
        && existing.complainant_id == candidate.complainant_id
        && existing.replication_order_id == candidate.replication_order_id
        && existing.kind == candidate.kind
        && existing.submitted_epoch == candidate.submitted_epoch
        && existing.description == candidate.description
        && existing.requested_remedy == candidate.requested_remedy
        && existing.evidence == candidate.evidence
        && existing.dispute_payload == candidate.dispute_payload
}

impl Execute for iroha_data_model::isi::sorafs::IssueReplicationOrder {
    #[allow(clippy::too_many_lines)]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanIssueSorafsReplicationOrder",
        )?;

        let order_label = order_hex(&self.order_id);
        if self.deadline_epoch <= self.issued_epoch {
            return Err(invalid_parameter(format!(
                "replication order {order_label} deadline {} must be greater than issued_epoch {}",
                self.deadline_epoch, self.issued_epoch
            )));
        }

        if self.order_payload.is_empty()
            || self.order_payload.len() > MAX_REPLICATION_ORDER_PAYLOAD_BYTES
        {
            return Err(invalid_parameter(format!(
                "replication order {order_label} payload has {} bytes; expected 1..={MAX_REPLICATION_ORDER_PAYLOAD_BYTES}",
                self.order_payload.len(),
            )));
        }

        if state_transaction
            .world
            .replication_orders
            .get(&self.order_id)
            .is_some()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("replication order {order_label} already exists").into(),
            ));
        }

        let order_payload = decode_from_bytes_with_limits::<ReplicationOrderV1>(
            &self.order_payload,
            REPLICATION_ORDER_DECODE_LIMITS,
        )
        .map_err(|err| {
            invalid_parameter(format!(
                "invalid replication order payload for {order_label}: {err}"
            ))
        })?;
        order_payload.validate().map_err(|err| {
            invalid_parameter(format!(
                "replication order validation failed for {order_label}: {err}"
            ))
        })?;
        // Preserve semantic-validation precedence while asking the bounded
        // canonical decoder, rather than a raw decode/re-encode comparison,
        // to enforce the one accepted V1 layout.
        decode_canonical_with_limits::<ReplicationOrderV1>(
            &self.order_payload,
            REPLICATION_ORDER_DECODE_LIMITS,
        )
        .map_err(|err| {
            if matches!(&err, norito::Error::NonCanonicalEncoding) {
                invalid_parameter(format!(
                    "replication order {order_label} payload must use canonical first-release Norito"
                ))
            } else {
                invalid_parameter(format!(
                    "failed to canonicalize replication order {order_label}: {err}"
                ))
            }
        })?;

        if order_payload.order_id != *self.order_id.as_bytes() {
            return Err(invalid_parameter(format!(
                "replication order {order_label} payload uses mismatched identifier"
            )));
        }

        let manifest_digest = ManifestDigest::new(order_payload.manifest_digest);
        let manifest_label = manifest_hex(&manifest_digest);
        let manifest_record = state_transaction
            .world
            .pin_manifests
            .get(&manifest_digest)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "manifest {manifest_label} not registered for replication order {order_label}"
                    )
                    .into(),
                )
            })?;

        if !manifest_record.status.is_active() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "manifest {manifest_label} must be approved before issuing replication orders"
                )
                .into(),
            ));
        }

        if order_payload.manifest_cid.as_slice() != manifest_record.root_cid.as_bytes() {
            return Err(invalid_parameter(format!(
                "replication order {order_label} manifest CID does not match content root registered for manifest {manifest_label}"
            )));
        }

        let canonical_profile = manifest_record.chunker.to_handle();
        if order_payload.chunking_profile != canonical_profile {
            return Err(invalid_parameter(format!(
                "replication order {order_label} chunking profile `{}` does not match manifest profile `{canonical_profile}`",
                order_payload.chunking_profile
            )));
        }

        if order_payload.target_replicas < manifest_record.policy.min_replicas {
            return Err(invalid_parameter(format!(
                "replication order {order_label} target replicas {} below manifest minimum {}",
                order_payload.target_replicas, manifest_record.policy.min_replicas
            )));
        }

        for assignment in &order_payload.assignments {
            let provider = ProviderId::new(assignment.provider_id);
            let provider_owner = state_transaction
                .world
                .provider_owners
                .get(&provider)
                .ok_or_else(|| {
                    invalid_parameter(format!(
                    "replication order {order_label} references provider {} with no registered owner",
                    hex::encode(provider.as_bytes())
                    ))
                })?;
            let completion_authority = state_transaction
                .world
                .provider_ingest_completion_authorities
                .get(&provider)
                .ok_or_else(|| {
                    invalid_parameter(format!(
                        "replication order {order_label} references provider {} with no active completion authority",
                        hex::encode(provider.as_bytes())
                    ))
                })?;
            if !completion_authority.is_valid()
                || &completion_authority.provider_owner != provider_owner
            {
                return Err(invalid_parameter(format!(
                    "replication order {order_label} provider {} has an invalid or owner-mismatched completion authority",
                    hex::encode(provider.as_bytes())
                )));
            }
        }

        let record = ReplicationOrderRecord {
            order_id: self.order_id,
            manifest_digest,
            manifest_root_cid: manifest_record.root_cid,
            issued_by: authority.clone(),
            issued_epoch: self.issued_epoch,
            deadline_epoch: self.deadline_epoch,
            canonical_order: self.order_payload,
            assignment_revision: 1,
            provider_completions: Vec::new(),
            status: ReplicationOrderStatus::Pending,
        };

        state_transaction
            .world
            .replication_orders
            .insert(self.order_id, record);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::ReviseReplicationOrderAssignments {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanIssueSorafsReplicationOrder",
        )?;
        let order_label = order_hex(&self.order_id);
        let expected_successor = self
            .expected_assignment_revision
            .checked_add(1)
            .ok_or_else(|| invalid_parameter("replication assignment revision overflow"))?;
        if self.expected_assignment_revision == 0
            || self.next_assignment_revision != expected_successor
        {
            return Err(invalid_parameter(
                "replication assignment revision must be an exact nonzero monotonic successor",
            )
            .into());
        }

        let mut record = state_transaction
            .world
            .replication_orders
            .get(&self.order_id)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} not found").into(),
                )
            })?;
        if record.assignment_revision != self.expected_assignment_revision {
            return Err(invalid_parameter(format!(
                "replication order {order_label} assignment revision compare-and-set mismatch"
            ))
            .into());
        }
        if !matches!(record.status, ReplicationOrderStatus::Pending)
            || !record.provider_completions.is_empty()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} assignments cannot change after completion processing starts"
                )
                .into(),
            ));
        }

        let mut canonical_order = validate_stored_replication_order(&record, &order_label)?;
        if canonical_order.assignments == self.assignments {
            return Err(invalid_parameter(format!(
                "replication order {order_label} assignment revision does not change assignments"
            ))
            .into());
        }
        canonical_order.assignments = self.assignments;
        canonical_order.validate().map_err(|error| {
            invalid_parameter(format!(
                "replication order {order_label} replacement assignments are invalid: {error}"
            ))
        })?;
        for assignment in &canonical_order.assignments {
            let provider = ProviderId::new(assignment.provider_id);
            let provider_owner = state_transaction
                .world
                .provider_owners
                .get(&provider)
                .ok_or_else(|| {
                    invalid_parameter(format!(
                        "replication order {order_label} replacement provider {} has no registered owner",
                        hex::encode(provider.as_bytes())
                    ))
                })?;
            let completion_authority = state_transaction
                .world
                .provider_ingest_completion_authorities
                .get(&provider)
                .ok_or_else(|| {
                    invalid_parameter(format!(
                        "replication order {order_label} replacement provider {} has no active completion authority",
                        hex::encode(provider.as_bytes())
                    ))
                })?;
            if !completion_authority.is_valid()
                || &completion_authority.provider_owner != provider_owner
            {
                return Err(invalid_parameter(format!(
                    "replication order {order_label} replacement provider {} has an invalid or owner-mismatched completion authority",
                    hex::encode(provider.as_bytes())
                ))
                .into());
            }
        }
        record.canonical_order = norito::to_bytes(&canonical_order).map_err(|error| {
            InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} replacement assignments could not be canonicalized: {error}"
                )
                .into(),
            )
        })?;
        record.assignment_revision = self.next_assignment_revision;
        state_transaction
            .world
            .replication_orders
            .insert(self.order_id, record);
        Ok(())
    }
}

fn validate_stored_replication_order(
    record: &ReplicationOrderRecord,
    order_label: &str,
) -> Result<ReplicationOrderV1, InstructionExecutionError> {
    validate_manifest_root_cid(
        record.manifest_root_cid.as_bytes(),
        sorafs_manifest::chunker_registry::MANIFEST_DAG_CODEC,
        BLAKE3_256_MULTIHASH_CODE,
    )
    .map_err(|error| {
        InstructionExecutionError::InvariantViolation(
            format!("replication order {order_label} stores an invalid manifest root CID: {error}")
                .into(),
        )
    })?;
    let canonical_payload: ReplicationOrderV1 =
        decode_from_bytes_with_limits(&record.canonical_order, REPLICATION_ORDER_DECODE_LIMITS)
            .map_err(|err| {
                InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} canonical payload could not be decoded: {err}"
                )
                .into(),
            )
            })?;
    canonical_payload.validate().map_err(|err| {
        InstructionExecutionError::InvariantViolation(
            format!("replication order {order_label} stored payload failed validation: {err}")
                .into(),
        )
    })?;
    // Keep stored semantic validation ahead of the representation check so
    // corruption reports retain their established precedence.
    decode_canonical_with_limits::<ReplicationOrderV1>(
        &record.canonical_order,
        REPLICATION_ORDER_DECODE_LIMITS,
    )
    .map_err(|err| {
        if matches!(&err, norito::Error::NonCanonicalEncoding) {
            InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} stored payload is not canonical or bound to its record"
                )
                .into(),
            )
        } else {
            InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} stored payload could not be canonicalized: {err}"
                )
                .into(),
            )
        }
    })?;
    if canonical_payload.order_id != *record.order_id.as_bytes()
        || canonical_payload.manifest_digest != *record.manifest_digest.as_bytes()
        || canonical_payload.manifest_cid.as_slice() != record.manifest_root_cid.as_bytes()
    {
        return Err(InstructionExecutionError::InvariantViolation(
            format!(
                "replication order {order_label} stored payload is not canonical or bound to its record"
            )
            .into(),
        ));
    }
    if record.assignment_revision == 0 {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("replication order {order_label} has a zero assignment revision").into(),
        ));
    }

    let target_replicas = usize::from(canonical_payload.target_replicas);
    if record.provider_completions.len() > target_replicas {
        return Err(InstructionExecutionError::InvariantViolation(
            format!(
                "replication order {order_label} stores more provider completions than its redundancy target"
            )
            .into(),
        ));
    }
    let mut completed_providers = BTreeSet::new();
    for completion in &record.provider_completions {
        if !canonical_payload
            .assignments
            .iter()
            .any(|assignment| assignment.provider_id == *completion.provider_id.as_bytes())
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} stores a completion for unassigned provider {}",
                    hex::encode(completion.provider_id.as_bytes())
                )
                .into(),
            ));
        }
        if !completed_providers.insert(*completion.provider_id.as_bytes()) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} stores duplicate completion records for provider {}",
                    hex::encode(completion.provider_id.as_bytes())
                )
                .into(),
            ));
        }
        if completion.completion_epoch < record.issued_epoch
            || completion.completion_epoch > record.deadline_epoch
            || completion.assignment_revision != record.assignment_revision
            || !completion.completion_authority.is_valid()
            || completion.completion_authority.provider_owner != completion.completed_by
            || !completion.finalized_anchor.is_valid()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} stores a completion with invalid epoch, assignment revision, authority, or finalized anchor"
                ).into(),
            ));
        }
    }
    match record.status {
        ReplicationOrderStatus::Pending | ReplicationOrderStatus::Expired(_)
            if record.provider_completions.len() < target_replicas => {}
        ReplicationOrderStatus::Completed(epoch)
            if record.provider_completions.len() == target_replicas
                && record
                    .provider_completions
                    .last()
                    .is_some_and(|completion| completion.completion_epoch == epoch) => {}
        _ => {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} lifecycle is inconsistent with its provider completions"
                )
                .into(),
            ));
        }
    }
    Ok(canonical_payload)
}

fn provider_ingest_anchor_matches_committed_prefix(
    anchor: ProviderIngestFinalizedAnchorV1,
    state_transaction: &StateTransaction<'_, '_>,
) -> bool {
    if !anchor.is_valid() {
        return false;
    }
    let Some(index) = usize::try_from(anchor.height)
        .ok()
        .and_then(|height| height.checked_sub(1))
    else {
        return false;
    };
    state_transaction
        .block_hashes()
        .get(index)
        .is_some_and(|hash| *hash.as_ref() == anchor.block_hash)
}

impl Execute for iroha_data_model::isi::sorafs::CompleteReplicationOrder {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanCompleteSorafsReplicationOrder",
        )?;
        if self.expected_assignment_revision == 0
            || !self.expected_authority.is_valid()
            || !provider_ingest_anchor_matches_committed_prefix(
                self.finalized_anchor,
                state_transaction,
            )
        {
            return Err(invalid_parameter(
                "replication completion authority, assignment revision, or finalized anchor is noncanonical or stale",
            )
            .into());
        }

        let order_label = order_hex(&self.order_id);
        let mut record = state_transaction
            .world
            .replication_orders
            .get(&self.order_id)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} not found").into(),
                )
            })?;
        let canonical_order = validate_stored_replication_order(&record, &order_label)?;
        if record.assignment_revision != self.expected_assignment_revision {
            return Err(invalid_parameter(format!(
                "replication order {order_label} assignment revision changed before completion commit"
            ))
            .into());
        }

        if !canonical_order
            .assignments
            .iter()
            .any(|assignment| assignment.provider_id == *self.provider_id.as_bytes())
        {
            return Err(invalid_parameter(format!(
                "provider {} is not assigned to replication order {order_label}",
                hex::encode(self.provider_id.as_bytes())
            )));
        }
        let retained_completion = ReplicationOrderCompletionRecord {
            provider_id: self.provider_id,
            completed_by: authority.clone(),
            completion_epoch: self.completion_epoch,
            assignment_revision: self.expected_assignment_revision,
            completion_authority: self.expected_authority.clone(),
            finalized_anchor: self.finalized_anchor,
        };
        if let Some(completion) = record.provider_completion(self.provider_id) {
            if completion == &retained_completion {
                return Ok(());
            }
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} provider {} already has a different retained completion context",
                    hex::encode(self.provider_id.as_bytes())
                )
                .into(),
            ));
        }
        let provider_owner = state_transaction
            .world
            .provider_owners
            .get(&self.provider_id)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "replication order {order_label} provider {} has no registered owner",
                        hex::encode(self.provider_id.as_bytes())
                    )
                    .into(),
                )
            })?;
        if provider_owner != authority || provider_owner != &self.expected_authority.provider_owner
        {
            return Err(invalid_parameter(format!(
                "replication order {order_label} completion for provider {} must be authorized by its registered owner",
                hex::encode(self.provider_id.as_bytes())
            )));
        }
        let completion_authority = state_transaction
            .world
            .provider_ingest_completion_authorities
            .get(&self.provider_id)
            .ok_or_else(|| {
                invalid_parameter(format!(
                    "replication order {order_label} provider {} has no active completion authority",
                    hex::encode(self.provider_id.as_bytes())
                ))
            })?;
        if completion_authority != &self.expected_authority {
            return Err(invalid_parameter(format!(
                "replication order {order_label} provider {} completion authority changed before commit",
                hex::encode(self.provider_id.as_bytes())
            )));
        }

        match record.status {
            ReplicationOrderStatus::Pending => {}
            ReplicationOrderStatus::Completed(epoch) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!(
                        "replication order {order_label} reached its redundancy target at epoch {epoch}"
                    )
                    .into(),
                ));
            }
            ReplicationOrderStatus::Expired(epoch) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} expired at epoch {epoch}").into(),
                ));
            }
        }

        if self.completion_epoch < record.issued_epoch {
            return Err(invalid_parameter(format!(
                "completion_epoch {} must be >= issued_epoch {} for replication order {order_label}",
                self.completion_epoch, record.issued_epoch
            )));
        }
        if self.completion_epoch > record.deadline_epoch {
            return Err(invalid_parameter(format!(
                "completion_epoch {} exceeds deadline_epoch {} for replication order {order_label}",
                self.completion_epoch, record.deadline_epoch
            )));
        }

        let manifest = state_transaction
            .world
            .pin_manifests
            .get(&record.manifest_digest)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} references a missing pin manifest")
                        .into(),
                )
            })?;
        if manifest.root_cid != record.manifest_root_cid {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} content root no longer matches its registered manifest"
                )
                .into(),
            ));
        }
        if !manifest.status.is_active() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} cannot complete after its manifest is inactive"
                )
                .into(),
            ));
        }

        record
            .provider_completions
            .try_reserve(1)
            .map_err(|_| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "replication order {order_label} could not reserve bounded provider completion state"
                    )
                    .into(),
                )
            })?;
        record.provider_completions.push(retained_completion);
        if record.provider_completions.len() == usize::from(canonical_order.target_replicas) {
            record.status = ReplicationOrderStatus::Completed(self.completion_epoch);
        }
        state_transaction
            .world
            .replication_orders
            .insert(self.order_id, record);

        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::ExpireReplicationOrder {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanIssueSorafsReplicationOrder",
        )?;

        let order_label = order_hex(&self.order_id);
        let mut record = state_transaction
            .world
            .replication_orders
            .get(&self.order_id)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} not found").into(),
                )
            })?;
        validate_stored_replication_order(&record, &order_label)?;

        let manifest = state_transaction
            .world
            .pin_manifests
            .get(&record.manifest_digest)
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} references a missing pin manifest")
                        .into(),
                )
            })?;
        if manifest.root_cid != record.manifest_root_cid {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "replication order {order_label} content root no longer matches its registered manifest"
                )
                .into(),
            ));
        }

        match record.status {
            ReplicationOrderStatus::Pending => {}
            ReplicationOrderStatus::Expired(epoch) if epoch == self.expiration_epoch => {
                return Ok(());
            }
            ReplicationOrderStatus::Expired(epoch) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} already expired at epoch {epoch}")
                        .into(),
                ));
            }
            ReplicationOrderStatus::Completed(epoch) => {
                return Err(InstructionExecutionError::InvariantViolation(
                    format!("replication order {order_label} completed at epoch {epoch}").into(),
                ));
            }
        }

        if self.expiration_epoch <= record.deadline_epoch {
            return Err(invalid_parameter(format!(
                "expiration_epoch {} must be greater than deadline_epoch {} for replication order {order_label}",
                self.expiration_epoch, record.deadline_epoch
            )));
        }

        record.expire(self.expiration_epoch);
        state_transaction
            .world
            .replication_orders
            .insert(self.order_id, record);
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::SetPricingSchedule {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(state_transaction, authority, "CanSetSorafsPricing")?;

        let schedule: PricingScheduleRecord = self.schedule;
        schedule.validate().map_err(|err| {
            invalid_parameter(format!("pricing schedule validation failed: {err}"))
        })?;
        *state_transaction.world.sorafs_pricing.get_mut() = schedule;
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::UpsertProviderCredit {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        require_permission(
            state_transaction,
            authority,
            "CanUpsertSorafsProviderCredit",
        )?;

        let record: ProviderCreditRecord = self.record;
        ensure_provider_owner_registered(state_transaction, &record.provider_id, authority)?;
        if record.provider_id == ProviderId::default() {
            return Err(invalid_parameter(
                "provider credit record must reference a non-zero provider identifier",
            ));
        }
        if state_transaction
            .world
            .capacity_declarations
            .get(&record.provider_id)
            .is_none()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "provider credit entry references unknown provider {:?}",
                    record.provider_id
                )
                .into(),
            ));
        }

        state_transaction
            .world
            .provider_credit_ledger
            .insert(record.provider_id, record);
        Ok(())
    }
}

const REPAIR_STATUS_STATE_KEY_V1: &str = "sorafs_repair_status_v1";
const REPAIR_TASK_STATE_KEY_PREFIX_V1: &str = "sorafs_repair_task_v1_";
const REPAIR_SOURCE_STATE_KEY_PREFIX_V1: &str = "sorafs_repair_source_v1_";
const REPAIR_EVENT_STATE_KEY_PREFIX_V1: &str = "sorafs_repair_event_v1_";
const REPAIR_EVENT_JOURNAL_HEAD_STATE_KEY_V1: &str = "sorafs_repair_event_head_v1";
const REPAIR_TICKET_STATE_KEY_DOMAIN_V1: &[u8] = b"sorafs.repair.ticket-state-key.v1";
const REPAIR_STATE_MAX_BYTES_V1: usize = 256 * 1024;
const REPAIR_QUERY_MAX_TASK_STATE_READ_BYTES_V1: usize = 16 * 1024 * 1024;
const REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1: usize = 32 * 1024 * 1024;
// Owned Norito decoding retains the bounded archive while materializing the
// report's nested strings and evidence. Sixteen bytes of cumulative allocation
// per encoded byte covers that finite object graph while keeping the allocation
// corridor independently bounded by the canonical wire-size limit.
const REPAIR_PAYLOAD_MAX_DECODE_ALLOCATION_BYTES_V1: usize =
    16 * REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1;
const REPAIR_STATE_MAX_DECODE_ALLOCATION_BYTES_V1: usize = 16 * REPAIR_STATE_MAX_BYTES_V1;
const REPAIR_STATE_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1,
    REPAIR_STATE_MAX_BYTES_V1,
    REPAIR_STATE_MAX_BYTES_V1,
    REPAIR_STATE_MAX_DECODE_ALLOCATION_BYTES_V1,
    64,
);
const REPAIR_PAYLOAD_LIMITS_V1: DecodeLimits = DecodeLimits::new(
    256,
    REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1,
    2_048,
    REPAIR_PAYLOAD_MAX_DECODE_ALLOCATION_BYTES_V1,
    64,
);

#[derive(Clone, Debug, norito::NoritoSerialize, norito::NoritoDeserialize)]
struct RepairSourceBindingV1 {
    source_identity: [u8; 32],
    task_id: [u8; 32],
    ticket_id: String,
    report_digest: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, norito::NoritoSerialize, norito::NoritoDeserialize)]
struct RepairPersistedEventV1 {
    sequence: u64,
    target_block_height: u64,
    event_index: u32,
    event: SorafsRepairLedgerEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, norito::NoritoSerialize, norito::NoritoDeserialize)]
struct RepairEventJournalHeadV1 {
    last_sequence: u64,
    last_target_block_height: u64,
    last_event_index: u32,
}

fn corrupt_repair_state(message: impl Into<String>) -> InstructionExecutionError {
    InstructionExecutionError::InvariantViolation(message.into().into())
}

fn repair_status_key() -> &'static StatePath {
    static KEY: OnceLock<StatePath> = OnceLock::new();
    KEY.get_or_init(|| {
        StatePath::from_str(REPAIR_STATUS_STATE_KEY_V1).expect("static key is valid")
    })
}

fn repair_ticket_digest(ticket_id: &str) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(REPAIR_TICKET_STATE_KEY_DOMAIN_V1);
    hasher.update(
        &u64::try_from(ticket_id.len())
            .expect("string length fits u64")
            .to_le_bytes(),
    );
    hasher.update(ticket_id.as_bytes());
    *hasher.finalize().as_bytes()
}

fn repair_digest_key(prefix: &str, digest: [u8; 32]) -> StatePath {
    StatePath::from_str(&format!("{prefix}{}", hex::encode(digest)))
        .expect("static prefix plus lowercase hex is a valid state key")
}

fn repair_task_key(ticket_id: &str) -> StatePath {
    repair_digest_key(
        REPAIR_TASK_STATE_KEY_PREFIX_V1,
        repair_ticket_digest(ticket_id),
    )
}

fn repair_source_key(source_identity: [u8; 32]) -> StatePath {
    repair_digest_key(
        REPAIR_SOURCE_STATE_KEY_PREFIX_V1,
        sorafs_repair_task_id_v1(source_identity),
    )
}

fn repair_event_key(sequence: u64) -> StatePath {
    StatePath::from_str(&format!(
        "{REPAIR_EVENT_STATE_KEY_PREFIX_V1}{sequence:016x}"
    ))
    .expect("static prefix plus fixed-width lowercase hex is a valid state key")
}

fn repair_event_journal_head_key() -> &'static StatePath {
    static KEY: OnceLock<StatePath> = OnceLock::new();
    KEY.get_or_init(|| {
        StatePath::from_str(REPAIR_EVENT_JOURNAL_HEAD_STATE_KEY_V1)
            .expect("static repair event journal head key is valid")
    })
}

fn encode_repair_state<T: norito::core::NoritoSerialize>(
    value: &T,
    label: &str,
) -> Result<Vec<u8>, InstructionExecutionError> {
    norito::encode_canonical(value).map_err(|error| {
        InstructionExecutionError::InvariantViolation(
            format!("failed to encode {label}: {error}").into(),
        )
    })
}

fn decode_repair_state<T>(bytes: &[u8], label: &str) -> Result<T, InstructionExecutionError>
where
    for<'de> T: norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
{
    if bytes.len() > REPAIR_STATE_MAX_BYTES_V1 {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("{label} exceeds {REPAIR_STATE_MAX_BYTES_V1} bytes").into(),
        ));
    }
    decode_canonical_with_limits::<T>(bytes, REPAIR_STATE_LIMITS_V1).map_err(|error| {
        if matches!(&error, norito::Error::NonCanonicalEncoding) {
            InstructionExecutionError::InvariantViolation(
                format!("{label} is not exact canonical Norito").into(),
            )
        } else {
            InstructionExecutionError::InvariantViolation(
                format!("failed to decode {label}: {error}").into(),
            )
        }
    })
}

fn decode_repair_payload<T>(bytes: &[u8], label: &str) -> Result<T, InstructionExecutionError>
where
    for<'de> T: norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
{
    if bytes.is_empty() || bytes.len() > REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1 {
        return Err(invalid_parameter(format!(
            "{label} payload length {} is outside 1..={REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1}",
            bytes.len()
        )));
    }
    decode_canonical_with_limits::<T>(bytes, REPAIR_PAYLOAD_LIMITS_V1).map_err(|error| {
        if matches!(&error, norito::Error::NonCanonicalEncoding) {
            invalid_parameter(format!("{label} is not exact canonical Norito"))
        } else {
            invalid_parameter(format!("invalid canonical {label}: {error}"))
        }
    })
}

fn decode_stored_repair_payload<T>(
    bytes: &[u8],
    label: &str,
) -> Result<T, InstructionExecutionError>
where
    for<'de> T: norito::core::NoritoDeserialize<'de> + norito::core::NoritoSerialize,
{
    if bytes.is_empty() || bytes.len() > REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1 {
        return Err(InstructionExecutionError::InvariantViolation(
            format!(
                "{label} payload length {} is outside 1..={REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1}",
                bytes.len()
            )
            .into(),
        ));
    }
    decode_canonical_with_limits::<T>(bytes, REPAIR_PAYLOAD_LIMITS_V1).map_err(|error| {
        if matches!(&error, norito::Error::NonCanonicalEncoding) {
            InstructionExecutionError::InvariantViolation(
                format!("{label} is not exact canonical Norito").into(),
            )
        } else {
            InstructionExecutionError::InvariantViolation(
                format!("failed to decode {label}: {error}").into(),
            )
        }
    })
}

fn repair_block_time_ms(
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<u64, InstructionExecutionError> {
    let now = state_transaction.block_unix_timestamp_ms();
    if now == 0 {
        return Err(invalid_parameter(
            "authoritative repair operations require a non-zero block timestamp",
        ));
    }
    Ok(now)
}

fn has_repair_worker_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    provider_id: [u8; 32],
) -> bool {
    let required = Permission::from(CanOperateSorafsRepair {
        provider_id: ProviderId::new(provider_id),
    });
    let direct = state_transaction
        .world
        .account_permissions
        .get(authority)
        .is_some_and(|permissions| permissions.contains(&required));
    direct
        || state_transaction
            .world
            .account_roles_iter(authority)
            .filter_map(|role_id| state_transaction.world.roles.get(role_id))
            .any(|role| role.permissions().any(|permission| permission == &required))
}

fn validate_repair_idempotency_key(key: &str) -> Result<(), InstructionExecutionError> {
    if key.is_empty()
        || key != key.trim()
        || key.len() > REPAIR_LEDGER_MAX_IDEMPOTENCY_KEY_BYTES_V1
        || key.chars().any(char::is_control)
    {
        return Err(invalid_parameter(
            "repair idempotency key is empty, padded, contains control characters, or is too long",
        ));
    }
    Ok(())
}

fn validate_repair_appeal_reason(reason: &str) -> Result<(), InstructionExecutionError> {
    if reason.is_empty()
        || reason != reason.trim()
        || reason.len() > REPAIR_LEDGER_MAX_APPEAL_REASON_BYTES_V1
        || reason.chars().any(char::is_control)
    {
        return Err(invalid_parameter(
            "repair appeal reason is empty, padded, contains control characters, or is too long",
        ));
    }
    Ok(())
}

fn validate_repair_lease_duration(duration_ms: u64) -> Result<(), InstructionExecutionError> {
    if !(REPAIR_LEDGER_MIN_LEASE_MS_V1..=REPAIR_LEDGER_MAX_LEASE_MS_V1).contains(&duration_ms) {
        return Err(invalid_parameter(format!(
            "repair lease duration {duration_ms} ms is outside {REPAIR_LEDGER_MIN_LEASE_MS_V1}..={REPAIR_LEDGER_MAX_LEASE_MS_V1}"
        )));
    }
    Ok(())
}

fn checked_repair_inc(value: u64, label: &str) -> Result<u64, InstructionExecutionError> {
    value.checked_add(1).ok_or_else(|| {
        InstructionExecutionError::InvariantViolation(
            format!("repair {label} counter overflow").into(),
        )
    })
}

fn read_repair_source_binding(
    world: &impl crate::state::WorldReadOnly,
    source_identity: [u8; 32],
) -> Result<Option<RepairSourceBindingV1>, InstructionExecutionError> {
    let Some(bytes) = world
        .smart_contract_state()
        .get(&repair_source_key(source_identity))
    else {
        return Ok(None);
    };
    let binding: RepairSourceBindingV1 = decode_repair_state(bytes, "repair source binding")?;
    let task_id = sorafs_repair_task_id_v1(binding.source_identity);
    if binding.source_identity != source_identity
        || binding.source_identity == [0; 32]
        || binding.task_id != task_id
        || binding.report_digest == [0; 32]
        || RepairTicketId(binding.ticket_id.clone())
            .validate()
            .is_err()
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "stored repair source binding is inconsistent".into(),
        ));
    }
    Ok(Some(binding))
}

fn read_repair_status(
    world: &impl crate::state::WorldReadOnly,
) -> Result<Option<RepairLedgerStatusV1>, InstructionExecutionError> {
    let Some(bytes) = world.smart_contract_state().get(repair_status_key()) else {
        return Ok(None);
    };
    let status: RepairLedgerStatusV1 = decode_repair_state(bytes, "repair ledger status")?;
    let terminal_sum = status
        .completed
        .checked_add(status.failed)
        .and_then(|value| value.checked_add(status.escalated));
    let open_tasks = status.tasks.checked_sub(status.terminal_outcomes);
    if status.updated_at_unix_ms == 0
        || terminal_sum != Some(status.terminal_outcomes)
        || open_tasks.is_none()
        || open_tasks.is_some_and(|open_tasks| status.leased_tasks > open_tasks)
        || status.slash_proposals != status.escalated
        || status.appeals > status.slash_proposals
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "stored repair ledger status is inconsistent".into(),
        ));
    }
    Ok(Some(status))
}

fn repair_namespace_has_key(
    world: &impl crate::state::WorldReadOnly,
    prefix: &str,
) -> Result<bool, InstructionExecutionError> {
    let start = StatePath::from_str(prefix).map_err(|error| {
        corrupt_repair_state(format!(
            "repair state namespace prefix `{prefix}` is invalid: {error}"
        ))
    })?;
    Ok(world
        .smart_contract_state()
        .range(start..)
        .next()
        .is_some_and(|(key, _)| key.to_string().starts_with(prefix)))
}

fn read_repair_status_or_prove_empty(
    world: &impl crate::state::WorldReadOnly,
) -> Result<RepairLedgerStatusV1, InstructionExecutionError> {
    if let Some(status) = read_repair_status(world)? {
        return Ok(status);
    }
    if world
        .smart_contract_state()
        .get(repair_event_journal_head_key())
        .is_some()
        || repair_namespace_has_key(world, REPAIR_TASK_STATE_KEY_PREFIX_V1)?
        || repair_namespace_has_key(world, REPAIR_SOURCE_STATE_KEY_PREFIX_V1)?
        || repair_namespace_has_key(world, REPAIR_EVENT_STATE_KEY_PREFIX_V1)?
    {
        return Err(corrupt_repair_state(
            "repair ledger status is absent while orphaned repair state remains",
        ));
    }
    Ok(RepairLedgerStatusV1::default())
}

fn validate_repair_task_record(
    task: &RepairLedgerTaskV1,
    ticket_id: &str,
) -> Result<(), InstructionExecutionError> {
    let report: RepairReportV1 =
        decode_stored_repair_payload(&task.canonical_report, "stored repair report")?;
    report.validate().map_err(|error| {
        InstructionExecutionError::InvariantViolation(
            format!("stored repair report is invalid: {error}").into(),
        )
    })?;
    let expected_revision = u64::try_from(task.action_receipts.len())
        .ok()
        .and_then(|count| count.checked_add(1));
    if task.version != REPAIR_LEDGER_TASK_VERSION_V1
        || task.source_identity == [0; 32]
        || task.task_id != sorafs_repair_task_id_v1(task.source_identity)
        || task.ticket_id != ticket_id
        || report.ticket_id.0 != task.ticket_id
        || report.evidence.manifest_digest != task.manifest_digest
        || report.evidence.provider_id != task.provider_id
        || report.auditor_account != task.submitted_by.to_string()
        || task.submitted_at_unix_ms == 0
        || task.updated_at_unix_ms < task.submitted_at_unix_ms
        || task.revision == 0
        || expected_revision != Some(task.revision)
        || task.action_receipts.len() > REPAIR_LEDGER_MAX_RECEIPTS_V1
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "stored repair task metadata is inconsistent".into(),
        ));
    }
    let mut receipt_keys = BTreeSet::new();
    let mut last_revision = 1_u64;
    for receipt in &task.action_receipts {
        let expected = last_revision.checked_add(1).ok_or_else(|| {
            InstructionExecutionError::InvariantViolation(
                "stored repair receipt revision overflow".into(),
            )
        })?;
        if receipt.idempotency_digest == [0; 32]
            || receipt.action_digest == [0; 32]
            || !receipt_keys.insert(receipt.idempotency_digest)
            || receipt.resulting_revision != expected
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "stored repair action receipts are inconsistent".into(),
            ));
        }
        last_revision = expected;
    }
    if let Some(lease) = &task.lease {
        if lease.generation == 0
            || lease.acquired_at_unix_ms == 0
            || lease.renewed_at_unix_ms < lease.acquired_at_unix_ms
            || lease.expires_at_unix_ms <= lease.renewed_at_unix_ms
            || task.terminal_outcome.is_some()
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "stored repair lease is inconsistent".into(),
            ));
        }
    }
    match (&task.terminal_outcome, &task.slash, &task.appeal) {
        (None, None, None) => {}
        (
            Some(RepairLedgerTerminalOutcomeV1 {
                kind:
                    RepairLedgerTerminalKindV1::Completed(RepairLedgerCompletedV1 { evidence_digest }),
                ..
            }),
            None,
            None,
        ) if *evidence_digest != [0; 32] => {}
        (
            Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Failed(RepairLedgerFailedV1 { failure_digest }),
                ..
            }),
            None,
            None,
        ) if *failure_digest != [0; 32] => {}
        (
            Some(RepairLedgerTerminalOutcomeV1 {
                kind:
                    RepairLedgerTerminalKindV1::Escalated(RepairLedgerEscalatedV1 {
                        slash_proposal_digest,
                    }),
                finalized_by,
                ..
            }),
            Some(slash),
            appeal,
        ) if *slash_proposal_digest != [0; 32]
            && *slash_proposal_digest == slash.proposal_digest
            && slash.proposal_digest == *blake3_hash(&slash.canonical_proposal).as_bytes()
            && &slash.submitted_by == finalized_by
            && slash.submitted_at_unix_ms != 0
            && appeal.as_ref().is_none_or(|appeal| {
                appeal.slash_proposal_digest == slash.proposal_digest
                    && appeal.evidence_digest != [0; 32]
                    && !appeal.reason.is_empty()
                    && appeal.reason == appeal.reason.trim()
                    && appeal.reason.len() <= REPAIR_LEDGER_MAX_APPEAL_REASON_BYTES_V1
                    && !appeal.reason.chars().any(char::is_control)
                    && appeal.submitted_at_unix_ms >= slash.submitted_at_unix_ms
                    && appeal.appeal_id
                        == sorafs_repair_appeal_id_v1(
                            task.task_id,
                            slash.proposal_digest,
                            &appeal.appellant,
                            appeal.evidence_digest,
                            &appeal.reason,
                        )
            }) => {}
        _ => {
            return Err(InstructionExecutionError::InvariantViolation(
                "stored repair terminal, slash, and appeal records are inconsistent".into(),
            ));
        }
    }
    if let Some(slash) = &task.slash {
        let proposal: RepairSlashProposalV1 =
            decode_repair_state(&slash.canonical_proposal, "stored repair slash proposal")?;
        proposal.validate().map_err(|error| {
            InstructionExecutionError::InvariantViolation(
                format!("stored repair slash proposal is invalid: {error}").into(),
            )
        })?;
        if proposal.ticket_id.0 != task.ticket_id
            || proposal.provider_id != task.provider_id
            || proposal.manifest_digest != task.manifest_digest
            || proposal.auditor_account != task.submitted_by.to_string()
            || proposal.approval.is_some()
            || proposal.submitted_at_unix < report.submitted_at_unix
            || proposal.submitted_at_unix > slash.submitted_at_unix_ms / 1_000
        {
            return Err(InstructionExecutionError::InvariantViolation(
                "stored repair slash proposal does not match its task provenance".into(),
            ));
        }
    }
    if let Some(terminal) = &task.terminal_outcome
        && (terminal.lease_generation == 0
            || terminal.finalized_at_unix_ms < task.submitted_at_unix_ms
            || terminal.finalized_at_unix_ms > task.updated_at_unix_ms
            || task.lease.is_some())
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "stored repair terminal provenance is inconsistent".into(),
        ));
    }
    Ok(())
}

fn read_repair_task(
    world: &impl crate::state::WorldReadOnly,
    ticket_id: &str,
) -> Result<Option<RepairLedgerTaskV1>, InstructionExecutionError> {
    RepairTicketId(ticket_id.to_owned())
        .validate()
        .map_err(|error| invalid_parameter(format!("invalid repair ticket id: {error}")))?;
    let Some(bytes) = world
        .smart_contract_state()
        .get(&repair_task_key(ticket_id))
    else {
        return Ok(None);
    };
    let task: RepairLedgerTaskV1 = decode_repair_state(bytes, "repair task")?;
    validate_repair_task_record(&task, ticket_id)?;
    let binding = read_repair_source_binding(world, task.source_identity)?.ok_or_else(|| {
        InstructionExecutionError::InvariantViolation(
            "stored repair task is missing its source binding".into(),
        )
    })?;
    if binding.task_id != task.task_id
        || binding.ticket_id != task.ticket_id
        || binding.report_digest != *blake3_hash(&task.canonical_report).as_bytes()
    {
        return Err(InstructionExecutionError::InvariantViolation(
            "stored repair task disagrees with its source binding".into(),
        ));
    }
    Ok(Some(task))
}

fn validate_repair_persisted_event(
    record: &RepairPersistedEventV1,
    expected_sequence: u64,
) -> Result<(), InstructionExecutionError> {
    let event = &record.event;
    let revision_floor = match event.kind {
        SorafsRepairLedgerEventKind::TaskSubmitted => 1,
        SorafsRepairLedgerEventKind::LeaseClaimed
        | SorafsRepairLedgerEventKind::LeaseRenewed
        | SorafsRepairLedgerEventKind::Completed
        | SorafsRepairLedgerEventKind::Failed
        | SorafsRepairLedgerEventKind::Escalated => 2,
        SorafsRepairLedgerEventKind::Appealed => 4,
    };
    if record.sequence == 0
        || record.sequence != expected_sequence
        || record.target_block_height == 0
        || event.task_id == [0; 32]
        || event.provider_id.as_bytes() == &[0; 32]
        || event.manifest_digest.as_bytes() == &[0; 32]
        || event.revision < revision_floor
        || event.occurred_at_unix_ms == 0
        || RepairTicketId(event.ticket_id.clone()).validate().is_err()
        || (event.kind == SorafsRepairLedgerEventKind::TaskSubmitted && event.revision != 1)
    {
        return Err(corrupt_repair_state(
            "stored repair event cursor metadata or payload is invalid",
        ));
    }
    Ok(())
}

fn validate_repair_event_successor(
    previous: Option<&RepairPersistedEventV1>,
    current: &RepairPersistedEventV1,
) -> Result<(), InstructionExecutionError> {
    let Some(previous) = previous else {
        if current.sequence != 1
            || current.event_index != 0
            || current.event.kind != SorafsRepairLedgerEventKind::TaskSubmitted
            || current.event.revision != 1
        {
            return Err(corrupt_repair_state(
                "repair event journal does not begin with task submission at sequence one and block index zero",
            ));
        }
        return Ok(());
    };
    if previous
        .sequence
        .checked_add(1)
        .is_none_or(|next| current.sequence != next)
    {
        return Err(corrupt_repair_state(
            "repair event journal sequence is not contiguous",
        ));
    }
    match previous
        .target_block_height
        .cmp(&current.target_block_height)
    {
        core::cmp::Ordering::Less if current.event_index == 0 => Ok(()),
        core::cmp::Ordering::Equal
            if previous
                .event_index
                .checked_add(1)
                .is_some_and(|next| current.event_index == next) =>
        {
            Ok(())
        }
        _ => Err(corrupt_repair_state(
            "repair event journal block height/index ordering is invalid",
        )),
    }
}

fn read_repair_persisted_event(
    world: &impl crate::state::WorldReadOnly,
    sequence: u64,
) -> Result<Option<RepairPersistedEventV1>, InstructionExecutionError> {
    if sequence == 0 {
        return Err(corrupt_repair_state(
            "repair event sequence zero cannot be read",
        ));
    }
    let Some(bytes) = world
        .smart_contract_state()
        .get(&repair_event_key(sequence))
    else {
        return Ok(None);
    };
    let record: RepairPersistedEventV1 = decode_repair_state(bytes, "repair committed event")?;
    validate_repair_persisted_event(&record, sequence)?;
    Ok(Some(record))
}

fn read_repair_event_journal_head(
    world: &impl crate::state::WorldReadOnly,
) -> Result<Option<RepairEventJournalHeadV1>, InstructionExecutionError> {
    let Some(bytes) = world
        .smart_contract_state()
        .get(repair_event_journal_head_key())
    else {
        return Ok(None);
    };
    let head: RepairEventJournalHeadV1 = decode_repair_state(bytes, "repair event journal head")?;
    if head.last_sequence == 0 || head.last_target_block_height == 0 {
        return Err(corrupt_repair_state(
            "stored repair event journal head is invalid",
        ));
    }
    let record = read_repair_persisted_event(world, head.last_sequence)?.ok_or_else(|| {
        corrupt_repair_state("repair event journal head references a missing event")
    })?;
    if record.target_block_height != head.last_target_block_height
        || record.event_index != head.last_event_index
    {
        return Err(corrupt_repair_state(
            "repair event journal head does not match its terminal event",
        ));
    }
    let predecessor = if head.last_sequence == 1 {
        None
    } else {
        let predecessor_sequence = head.last_sequence - 1;
        Some(
            read_repair_persisted_event(world, predecessor_sequence)?.ok_or_else(|| {
                corrupt_repair_state(format!(
                    "repair event journal is missing terminal predecessor sequence {predecessor_sequence}"
                ))
            })?,
        )
    };
    validate_repair_event_successor(predecessor.as_ref(), &record)?;
    Ok(Some(head))
}

fn ensure_no_repair_event_after_head(
    world: &impl crate::state::WorldReadOnly,
    head: Option<RepairEventJournalHeadV1>,
) -> Result<(), InstructionExecutionError> {
    let prefix_start = StatePath::from_str(REPAIR_EVENT_STATE_KEY_PREFIX_V1)
        .expect("static event prefix is valid");
    let first_event_key = world
        .smart_contract_state()
        .range(prefix_start..)
        .next()
        .and_then(|(key, _)| {
            key.to_string()
                .starts_with(REPAIR_EVENT_STATE_KEY_PREFIX_V1)
                .then_some(key)
        });
    match (head, first_event_key) {
        (None, None) => return Ok(()),
        (None, Some(_)) => {
            return Err(corrupt_repair_state(
                "repair event journal contains records without a head",
            ));
        }
        (Some(_), Some(key)) if *key == repair_event_key(1) => {}
        (Some(_), _) => {
            return Err(corrupt_repair_state(
                "repair event journal does not begin at sequence one",
            ));
        }
    }
    let start = head.map_or_else(
        || {
            StatePath::from_str(REPAIR_EVENT_STATE_KEY_PREFIX_V1)
                .expect("static event prefix is valid")
        },
        |head| repair_event_key(head.last_sequence),
    );
    for (key, _) in world.smart_contract_state().range(start..) {
        let rendered = key.to_string();
        if !rendered.starts_with(REPAIR_EVENT_STATE_KEY_PREFIX_V1) {
            break;
        }
        if head.is_some_and(|head| *key == repair_event_key(head.last_sequence)) {
            continue;
        }
        return Err(corrupt_repair_state(
            "repair event journal contains a record beyond its head",
        ));
    }
    Ok(())
}

fn validate_repair_event_task_binding(
    world: &impl crate::state::WorldReadOnly,
    record: &RepairPersistedEventV1,
) -> Result<usize, InstructionExecutionError> {
    let event = &record.event;
    let task_state_bytes = world
        .smart_contract_state()
        .get(&repair_task_key(&event.ticket_id))
        .map_or(0, Vec::len);
    let task = read_repair_task(world, &event.ticket_id)?.ok_or_else(|| {
        corrupt_repair_state(format!(
            "repair event sequence {} references a missing task",
            record.sequence
        ))
    })?;
    let source_state_bytes = world
        .smart_contract_state()
        .get(&repair_source_key(task.source_identity))
        .map_or(0, Vec::len);
    let inspected_state_bytes = task_state_bytes
        .checked_add(source_state_bytes)
        .ok_or_else(|| corrupt_repair_state("repair event binding byte counter overflow"))?;
    if event.task_id != task.task_id
        || event.provider_id.as_bytes() != &task.provider_id
        || event.manifest_digest.as_bytes() != &task.manifest_digest
        || event.revision > task.revision
        || event.occurred_at_unix_ms < task.submitted_at_unix_ms
        || event.occurred_at_unix_ms > task.updated_at_unix_ms
    {
        return Err(corrupt_repair_state(format!(
            "repair event sequence {} disagrees with its authoritative task",
            record.sequence
        )));
    }
    if event.kind == SorafsRepairLedgerEventKind::TaskSubmitted {
        if event.revision != 1
            || event.authority != task.submitted_by
            || event.occurred_at_unix_ms != task.submitted_at_unix_ms
        {
            return Err(corrupt_repair_state(
                "repair task-submission event provenance is inconsistent",
            ));
        }
        return Ok(inspected_state_bytes);
    }
    let receipt_index = event
        .revision
        .checked_sub(2)
        .and_then(|index| usize::try_from(index).ok())
        .ok_or_else(|| {
            corrupt_repair_state("repair event revision cannot index action receipts")
        })?;
    if task
        .action_receipts
        .get(receipt_index)
        .is_none_or(|receipt| receipt.resulting_revision != event.revision)
    {
        return Err(corrupt_repair_state(
            "repair event revision has no matching authoritative action receipt",
        ));
    }
    match event.kind {
        SorafsRepairLedgerEventKind::TaskSubmitted
        | SorafsRepairLedgerEventKind::LeaseClaimed
        | SorafsRepairLedgerEventKind::LeaseRenewed => {}
        SorafsRepairLedgerEventKind::Completed => {
            let Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Completed(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) = &task.terminal_outcome
            else {
                return Err(corrupt_repair_state(
                    "repair completion event has no matching terminal outcome",
                ));
            };
            if finalized_by != &event.authority
                || *finalized_at_unix_ms != event.occurred_at_unix_ms
            {
                return Err(corrupt_repair_state(
                    "repair completion event provenance is inconsistent",
                ));
            }
        }
        SorafsRepairLedgerEventKind::Failed => {
            let Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Failed(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) = &task.terminal_outcome
            else {
                return Err(corrupt_repair_state(
                    "repair failure event has no matching terminal outcome",
                ));
            };
            if finalized_by != &event.authority
                || *finalized_at_unix_ms != event.occurred_at_unix_ms
            {
                return Err(corrupt_repair_state(
                    "repair failure event provenance is inconsistent",
                ));
            }
        }
        SorafsRepairLedgerEventKind::Escalated => {
            let Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Escalated(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) = &task.terminal_outcome
            else {
                return Err(corrupt_repair_state(
                    "repair escalation event has no matching terminal outcome",
                ));
            };
            if finalized_by != &event.authority
                || *finalized_at_unix_ms != event.occurred_at_unix_ms
                || task.slash.is_none()
            {
                return Err(corrupt_repair_state(
                    "repair escalation event provenance is inconsistent",
                ));
            }
        }
        SorafsRepairLedgerEventKind::Appealed => {
            let Some(appeal) = &task.appeal else {
                return Err(corrupt_repair_state(
                    "repair appeal event has no matching appeal record",
                ));
            };
            if appeal.appellant != event.authority
                || appeal.submitted_at_unix_ms != event.occurred_at_unix_ms
            {
                return Err(corrupt_repair_state(
                    "repair appeal event provenance is inconsistent",
                ));
            }
        }
    }
    Ok(inspected_state_bytes)
}

fn validate_repair_event_current_transition(
    task: &RepairLedgerTaskV1,
    event: &SorafsRepairLedgerEvent,
) -> Result<(), InstructionExecutionError> {
    if task.revision != event.revision || task.updated_at_unix_ms != event.occurred_at_unix_ms {
        return Err(corrupt_repair_state(
            "repair event does not describe the latest accepted task transition",
        ));
    }
    let valid = match event.kind {
        SorafsRepairLedgerEventKind::TaskSubmitted => {
            task.revision == 1
                && task.action_receipts.is_empty()
                && task.lease.is_none()
                && task.terminal_outcome.is_none()
                && task.slash.is_none()
                && task.appeal.is_none()
        }
        SorafsRepairLedgerEventKind::LeaseClaimed => {
            task.lease.as_ref().is_some_and(|lease| {
                lease.owner == event.authority
                    && lease.acquired_at_unix_ms == event.occurred_at_unix_ms
                    && lease.renewed_at_unix_ms == event.occurred_at_unix_ms
            }) && task.terminal_outcome.is_none()
        }
        SorafsRepairLedgerEventKind::LeaseRenewed => {
            task.lease.as_ref().is_some_and(|lease| {
                lease.owner == event.authority
                    && lease.renewed_at_unix_ms == event.occurred_at_unix_ms
            }) && task.terminal_outcome.is_none()
        }
        SorafsRepairLedgerEventKind::Completed => matches!(
            &task.terminal_outcome,
            Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Completed(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) if finalized_by == &event.authority
                && *finalized_at_unix_ms == event.occurred_at_unix_ms
                && task.lease.is_none()
        ),
        SorafsRepairLedgerEventKind::Failed => matches!(
            &task.terminal_outcome,
            Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Failed(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) if finalized_by == &event.authority
                && *finalized_at_unix_ms == event.occurred_at_unix_ms
                && task.lease.is_none()
        ),
        SorafsRepairLedgerEventKind::Escalated => matches!(
            &task.terminal_outcome,
            Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Escalated(_),
                finalized_by,
                finalized_at_unix_ms,
                ..
            }) if finalized_by == &event.authority
                && *finalized_at_unix_ms == event.occurred_at_unix_ms
                && task.lease.is_none()
                && task.slash.is_some()
        ),
        SorafsRepairLedgerEventKind::Appealed => task.appeal.as_ref().is_some_and(|appeal| {
            appeal.appellant == event.authority
                && appeal.submitted_at_unix_ms == event.occurred_at_unix_ms
        }),
    };
    if !valid {
        return Err(corrupt_repair_state(
            "repair event kind disagrees with the latest task transition",
        ));
    }
    Ok(())
}

fn append_repair_event_journal(
    state_transaction: &mut StateTransaction<'_, '_>,
    task: &RepairLedgerTaskV1,
    event: &SorafsRepairLedgerEvent,
) -> Result<(), InstructionExecutionError> {
    let committed_parent_height =
        u64::try_from(state_transaction.block_hashes().len()).map_err(|_| {
            corrupt_repair_state("committed repair parent height does not fit into u64")
        })?;
    let target_block_height = committed_parent_height
        .checked_add(1)
        .ok_or_else(|| corrupt_repair_state("repair event target block height overflow"))?;
    let executing_block_height = state_transaction._curr_block.height().get();
    if target_block_height != executing_block_height {
        return Err(corrupt_repair_state(format!(
            "repair event target height {target_block_height} does not match executing block height {executing_block_height}"
        )));
    }
    let head = read_repair_event_journal_head(state_transaction.world())?;
    ensure_no_repair_event_after_head(state_transaction.world(), head)?;
    let (sequence, event_index, previous) = match head {
        Some(head) => {
            let sequence = head
                .last_sequence
                .checked_add(1)
                .ok_or_else(|| corrupt_repair_state("repair event sequence overflow"))?;
            let event_index = match head.last_target_block_height.cmp(&target_block_height) {
                core::cmp::Ordering::Less => 0,
                core::cmp::Ordering::Equal => head
                    .last_event_index
                    .checked_add(1)
                    .ok_or_else(|| corrupt_repair_state("repair event block index overflow"))?,
                core::cmp::Ordering::Greater => {
                    return Err(corrupt_repair_state(
                        "repair event target height regressed behind the journal head",
                    ));
                }
            };
            let previous =
                read_repair_persisted_event(state_transaction.world(), head.last_sequence)?
                    .ok_or_else(|| {
                        corrupt_repair_state("repair event journal head lost its terminal record")
                    })?;
            (sequence, event_index, Some(previous))
        }
        None => {
            let status = read_repair_status(state_transaction.world())?
                .ok_or_else(|| corrupt_repair_state("first repair event has no ledger status"))?;
            let initial_status = status.tasks == 1
                && status.leased_tasks == 0
                && status.terminal_outcomes == 0
                && status.completed == 0
                && status.failed == 0
                && status.escalated == 0
                && status.slash_proposals == 0
                && status.appeals == 0
                && status.updated_at_unix_ms == event.occurred_at_unix_ms;
            if event.kind != SorafsRepairLedgerEventKind::TaskSubmitted
                || event.revision != 1
                || !initial_status
            {
                return Err(corrupt_repair_state(
                    "repair event journal must begin with the first task submission",
                ));
            }
            (1, 0, None)
        }
    };
    let key = repair_event_key(sequence);
    if state_transaction
        .world
        .smart_contract_state
        .get(&key)
        .is_some()
    {
        return Err(corrupt_repair_state(
            "repair event journal sequence already exists",
        ));
    }
    let record = RepairPersistedEventV1 {
        sequence,
        target_block_height,
        event_index,
        event: event.clone(),
    };
    validate_repair_persisted_event(&record, sequence)?;
    validate_repair_event_successor(previous.as_ref(), &record)?;
    validate_repair_event_task_binding(state_transaction.world(), &record)?;
    validate_repair_event_current_transition(task, event)?;
    let next_head = RepairEventJournalHeadV1 {
        last_sequence: sequence,
        last_target_block_height: target_block_height,
        last_event_index: event_index,
    };
    let encoded_record = encode_repair_state(&record, "repair committed event")?;
    let encoded_head = encode_repair_state(&next_head, "repair event journal head")?;
    state_transaction
        .world
        .smart_contract_state
        .insert(key, encoded_record);
    state_transaction
        .world
        .smart_contract_state
        .insert(repair_event_journal_head_key().clone(), encoded_head);
    Ok(())
}

fn repair_action_digest<T: norito::core::NoritoSerialize>(
    authority: &AccountId,
    action: &T,
) -> Result<[u8; 32], InstructionExecutionError> {
    // The data-model helper owns the public domain-separated preimage. Pin any
    // internal encoding it performs to the canonical V1 layout as part of this
    // consensus boundary.
    let _canonical_flags =
        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
    sorafs_repair_action_digest_v1(authority, action)
        .map_err(|error| invalid_parameter(format!("failed to encode repair action: {error}")))
}

fn repair_action_is_replay(
    task: &RepairLedgerTaskV1,
    idempotency_digest: [u8; 32],
    action_digest: [u8; 32],
) -> Result<bool, InstructionExecutionError> {
    let Some(receipt) = task
        .action_receipts
        .iter()
        .find(|receipt| receipt.idempotency_digest == idempotency_digest)
    else {
        return Ok(false);
    };
    if receipt.action_digest == action_digest {
        return Ok(true);
    }
    Err(invalid_parameter(
        "repair idempotency key was already used for a different action",
    ))
}

fn append_repair_receipt(
    task: &mut RepairLedgerTaskV1,
    idempotency_digest: [u8; 32],
    action_digest: [u8; 32],
    now: u64,
) -> Result<(), InstructionExecutionError> {
    if task.action_receipts.len() >= REPAIR_LEDGER_MAX_RECEIPTS_V1 {
        return Err(invalid_parameter(
            "repair task reached the bounded idempotency receipt limit",
        ));
    }
    let revision = task.revision.checked_add(1).ok_or_else(|| {
        InstructionExecutionError::InvariantViolation("repair task revision overflow".into())
    })?;
    task.action_receipts.push(RepairLedgerActionReceiptV1 {
        idempotency_digest,
        action_digest,
        resulting_revision: revision,
    });
    task.revision = revision;
    task.updated_at_unix_ms = now;
    Ok(())
}

fn ensure_repair_receipt_capacity(
    task: &RepairLedgerTaskV1,
    reserved_after: usize,
    action: &str,
) -> Result<(), InstructionExecutionError> {
    let required = task
        .action_receipts
        .len()
        .checked_add(1)
        .and_then(|count| count.checked_add(reserved_after))
        .ok_or_else(|| {
            InstructionExecutionError::InvariantViolation(
                "repair receipt-capacity calculation overflow".into(),
            )
        })?;
    if required > REPAIR_LEDGER_MAX_RECEIPTS_V1 {
        return Err(invalid_parameter(format!(
            "repair {action} would consume receipt capacity reserved for terminal outcome and appeal"
        )));
    }
    Ok(())
}

fn repair_active_lease<'a>(
    task: &'a RepairLedgerTaskV1,
    authority: &AccountId,
    generation: u64,
    now: u64,
) -> Result<&'a RepairLedgerLeaseV1, InstructionExecutionError> {
    let lease = task
        .lease
        .as_ref()
        .ok_or_else(|| invalid_parameter("repair task has no active worker lease"))?;
    if &lease.owner != authority {
        return Err(invalid_parameter(
            "repair task lease is owned by a different account",
        ));
    }
    if generation == 0 || lease.generation != generation {
        return Err(invalid_parameter("repair task lease generation mismatch"));
    }
    if now >= lease.expires_at_unix_ms {
        return Err(invalid_parameter("repair task lease is expired"));
    }
    Ok(lease)
}

fn emit_repair_ledger_event(
    state_transaction: &mut StateTransaction<'_, '_>,
    task: &RepairLedgerTaskV1,
    kind: SorafsRepairLedgerEventKind,
    authority: &AccountId,
    now: u64,
) -> Result<(), InstructionExecutionError> {
    let event = SorafsRepairLedgerEvent {
        kind,
        ticket_id: task.ticket_id.clone(),
        task_id: task.task_id,
        provider_id: ProviderId::new(task.provider_id),
        manifest_digest: ManifestDigest::new(task.manifest_digest),
        revision: task.revision,
        authority: authority.clone(),
        occurred_at_unix_ms: now,
    };
    append_repair_event_journal(state_transaction, task, &event)?;
    state_transaction
        .world
        .emit_events(Some(SorafsGatewayEvent::RepairLedger(event)));
    Ok(())
}

impl Execute for iroha_data_model::isi::sorafs::SubmitSorafsRepairTask {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        if self.source_identity == [0; 32] {
            return Err(invalid_parameter("repair source identity must be non-zero"));
        }
        if state_transaction.world.accounts.get(authority).is_none() {
            return Err(invalid_parameter(
                "repair task authority is not a registered account",
            ));
        }
        let report: RepairReportV1 = decode_repair_payload(&self.report_payload, "repair report")?;
        report
            .validate()
            .map_err(|error| invalid_parameter(format!("invalid repair report: {error}")))?;
        if report.auditor_account != authority.to_string() {
            return Err(invalid_parameter(
                "repair report auditor must equal the transaction authority",
            ));
        }
        if !state_transaction._curr_block.is_genesis()
            && !has_repair_worker_permission(
                state_transaction,
                authority,
                report.evidence.provider_id,
            )
        {
            return Err(invalid_parameter(
                "provider-scoped CanOperateSorafsRepair permission required to submit a repair task",
            ));
        }
        let now = repair_block_time_ms(state_transaction)?;
        if report.submitted_at_unix > now / 1_000 {
            return Err(invalid_parameter(
                "repair report submission time is later than the committing block",
            ));
        }
        let task_id = sorafs_repair_task_id_v1(self.source_identity);
        let report_digest = *blake3_hash(&self.report_payload).as_bytes();
        if let Some(binding) =
            read_repair_source_binding(state_transaction.world(), self.source_identity)?
        {
            let task = read_repair_task(state_transaction.world(), &binding.ticket_id)?
                .ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "repair source binding references a missing task".into(),
                    )
                })?;
            if binding.task_id == task_id
                && binding.report_digest == report_digest
                && task.source_identity == self.source_identity
                && task.canonical_report == self.report_payload
            {
                return Ok(());
            }
            return Err(invalid_parameter(
                "repair source identity is already bound to a different canonical report",
            ));
        }
        if let Some(existing) = read_repair_task(state_transaction.world(), &report.ticket_id.0)? {
            if existing.task_id == task_id
                && existing.source_identity == self.source_identity
                && existing.canonical_report == self.report_payload
            {
                return Err(InstructionExecutionError::InvariantViolation(
                    "repair task exists without its source binding".into(),
                ));
            }
            return Err(invalid_parameter(
                "repair ticket is already bound to a different task",
            ));
        }
        let task = RepairLedgerTaskV1 {
            version: REPAIR_LEDGER_TASK_VERSION_V1,
            task_id,
            source_identity: self.source_identity,
            ticket_id: report.ticket_id.0.clone(),
            canonical_report: self.report_payload,
            manifest_digest: report.evidence.manifest_digest,
            provider_id: report.evidence.provider_id,
            submitted_by: authority.clone(),
            submitted_at_unix_ms: now,
            revision: 1,
            lease: None,
            terminal_outcome: None,
            slash: None,
            appeal: None,
            action_receipts: Vec::new(),
            updated_at_unix_ms: now,
        };
        validate_repair_task_record(&task, &task.ticket_id)?;
        let binding = RepairSourceBindingV1 {
            source_identity: task.source_identity,
            task_id,
            ticket_id: task.ticket_id.clone(),
            report_digest,
        };
        let mut status = read_repair_status(state_transaction.world())?.unwrap_or_default();
        if status.updated_at_unix_ms != 0 && now < status.updated_at_unix_ms {
            return Err(invalid_parameter(
                "repair ledger block time precedes its latest mutation",
            ));
        }
        status.tasks = checked_repair_inc(status.tasks, "task")?;
        status.updated_at_unix_ms = now;
        let encoded_task = encode_repair_state(&task, "repair task")?;
        let encoded_binding = encode_repair_state(&binding, "repair source binding")?;
        let encoded_status = encode_repair_state(&status, "repair ledger status")?;
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_task_key(&task.ticket_id), encoded_task);
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_source_key(task.source_identity), encoded_binding);
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_status_key().clone(), encoded_status);
        emit_repair_ledger_event(
            state_transaction,
            &task,
            SorafsRepairLedgerEventKind::TaskSubmitted,
            authority,
            now,
        )?;
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction {
    #[allow(clippy::too_many_lines)]
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        use iroha_data_model::isi::sorafs::SorafsRepairTaskActionV1;

        RepairTicketId(self.ticket_id.clone())
            .validate()
            .map_err(|error| invalid_parameter(format!("invalid repair ticket id: {error}")))?;
        validate_repair_idempotency_key(self.action.idempotency_key())?;
        let now = repair_block_time_ms(state_transaction)?;
        let action_digest = repair_action_digest(authority, &self)?;
        let idempotency_digest =
            sorafs_repair_idempotency_digest_v1(&self.ticket_id, self.action.idempotency_key());
        let mut task = read_repair_task(state_transaction.world(), &self.ticket_id)?
            .ok_or_else(|| invalid_parameter("repair task does not exist"))?;
        if repair_action_is_replay(&task, idempotency_digest, action_digest)? {
            return Ok(());
        }
        if !has_repair_worker_permission(state_transaction, authority, task.provider_id) {
            return Err(invalid_parameter(
                "current provider-scoped CanOperateSorafsRepair permission required to mutate a repair task",
            ));
        }
        if self.expected_revision != task.revision {
            return Err(invalid_parameter(format!(
                "repair task revision mismatch: expected {}, found {}",
                self.expected_revision, task.revision
            )));
        }
        if task.terminal_outcome.is_some() {
            return Err(invalid_parameter(
                "repair task already has its terminal outcome",
            ));
        }
        if now < task.updated_at_unix_ms {
            return Err(invalid_parameter(
                "repair action block time precedes the task's latest mutation",
            ));
        }
        let mut status = read_repair_status(state_transaction.world())?.ok_or_else(|| {
            InstructionExecutionError::InvariantViolation(
                "repair task exists without ledger status".into(),
            )
        })?;
        if now < status.updated_at_unix_ms {
            return Err(invalid_parameter(
                "repair action block time precedes the ledger's latest mutation",
            ));
        }
        let kind = match self.action {
            SorafsRepairTaskActionV1::Claim(action) => {
                ensure_repair_receipt_capacity(&task, 2, "lease claim")?;
                let lease_duration_ms = action.lease_duration_ms;
                validate_repair_lease_duration(lease_duration_ms)?;
                let generation = if let Some(lease) = &task.lease {
                    let owner_remains_authorized = has_repair_worker_permission(
                        state_transaction,
                        &lease.owner,
                        task.provider_id,
                    );
                    if now < lease.expires_at_unix_ms && owner_remains_authorized {
                        return Err(invalid_parameter(format!(
                            "repair task lease is held by {} until {}",
                            lease.owner, lease.expires_at_unix_ms
                        )));
                    }
                    lease.generation.checked_add(1).ok_or_else(|| {
                        InstructionExecutionError::InvariantViolation(
                            "repair lease generation overflow".into(),
                        )
                    })?
                } else {
                    status.leased_tasks = checked_repair_inc(status.leased_tasks, "leased-task")?;
                    1
                };
                let expires_at_unix_ms = now
                    .checked_add(lease_duration_ms)
                    .ok_or_else(|| invalid_parameter("repair lease expiry overflows u64"))?;
                task.lease = Some(RepairLedgerLeaseV1 {
                    owner: authority.clone(),
                    generation,
                    acquired_at_unix_ms: now,
                    renewed_at_unix_ms: now,
                    expires_at_unix_ms,
                });
                SorafsRepairLedgerEventKind::LeaseClaimed
            }
            SorafsRepairTaskActionV1::Renew(action) => {
                ensure_repair_receipt_capacity(&task, 2, "lease renewal")?;
                let lease_generation = action.lease_generation;
                let lease_duration_ms = action.lease_duration_ms;
                validate_repair_lease_duration(lease_duration_ms)?;
                repair_active_lease(&task, authority, lease_generation, now)?;
                let expires_at_unix_ms = now
                    .checked_add(lease_duration_ms)
                    .ok_or_else(|| invalid_parameter("repair lease expiry overflows u64"))?;
                let lease = task.lease.as_mut().ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "validated repair lease disappeared".into(),
                    )
                })?;
                lease.renewed_at_unix_ms = now;
                lease.expires_at_unix_ms = expires_at_unix_ms;
                SorafsRepairLedgerEventKind::LeaseRenewed
            }
            SorafsRepairTaskActionV1::Complete(action) => {
                ensure_repair_receipt_capacity(&task, 0, "completion")?;
                let lease_generation = action.lease_generation;
                let evidence_digest = action.evidence_digest;
                if evidence_digest == [0; 32] {
                    return Err(invalid_parameter(
                        "repair completion evidence digest must be non-zero",
                    ));
                }
                repair_active_lease(&task, authority, lease_generation, now)?;
                task.terminal_outcome = Some(RepairLedgerTerminalOutcomeV1 {
                    kind: RepairLedgerTerminalKindV1::Completed(RepairLedgerCompletedV1 {
                        evidence_digest,
                    }),
                    lease_generation,
                    finalized_by: authority.clone(),
                    finalized_at_unix_ms: now,
                });
                task.lease = None;
                status.leased_tasks = status.leased_tasks.checked_sub(1).ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "repair leased-task counter underflow".into(),
                    )
                })?;
                status.terminal_outcomes =
                    checked_repair_inc(status.terminal_outcomes, "terminal-outcome")?;
                status.completed = checked_repair_inc(status.completed, "completed")?;
                SorafsRepairLedgerEventKind::Completed
            }
            SorafsRepairTaskActionV1::Fail(action) => {
                ensure_repair_receipt_capacity(&task, 0, "failure")?;
                let lease_generation = action.lease_generation;
                let failure_digest = action.failure_digest;
                if failure_digest == [0; 32] {
                    return Err(invalid_parameter("repair failure digest must be non-zero"));
                }
                repair_active_lease(&task, authority, lease_generation, now)?;
                task.terminal_outcome = Some(RepairLedgerTerminalOutcomeV1 {
                    kind: RepairLedgerTerminalKindV1::Failed(RepairLedgerFailedV1 {
                        failure_digest,
                    }),
                    lease_generation,
                    finalized_by: authority.clone(),
                    finalized_at_unix_ms: now,
                });
                task.lease = None;
                status.leased_tasks = status.leased_tasks.checked_sub(1).ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "repair leased-task counter underflow".into(),
                    )
                })?;
                status.terminal_outcomes =
                    checked_repair_inc(status.terminal_outcomes, "terminal-outcome")?;
                status.failed = checked_repair_inc(status.failed, "failed")?;
                SorafsRepairLedgerEventKind::Failed
            }
            SorafsRepairTaskActionV1::Escalate(action) => {
                ensure_repair_receipt_capacity(&task, 1, "escalation")?;
                let lease_generation = action.lease_generation;
                let slash_proposal_payload = action.slash_proposal_payload;
                repair_active_lease(&task, authority, lease_generation, now)?;
                let proposal: RepairSlashProposalV1 =
                    decode_repair_payload(&slash_proposal_payload, "repair slash proposal")?;
                proposal.validate().map_err(|error| {
                    invalid_parameter(format!("invalid repair slash proposal: {error}"))
                })?;
                let report: RepairReportV1 =
                    decode_stored_repair_payload(&task.canonical_report, "stored repair report")?;
                if proposal.ticket_id.0 != task.ticket_id
                    || proposal.provider_id != task.provider_id
                    || proposal.manifest_digest != task.manifest_digest
                    || proposal.auditor_account != report.auditor_account
                    || proposal.approval.is_some()
                    || proposal.submitted_at_unix < report.submitted_at_unix
                    || proposal.submitted_at_unix > now / 1_000
                {
                    return Err(invalid_parameter(
                        "repair slash proposal does not match the authoritative task or carries an embedded approval",
                    ));
                }
                let proposal_digest = *blake3_hash(&slash_proposal_payload).as_bytes();
                task.terminal_outcome = Some(RepairLedgerTerminalOutcomeV1 {
                    kind: RepairLedgerTerminalKindV1::Escalated(RepairLedgerEscalatedV1 {
                        slash_proposal_digest: proposal_digest,
                    }),
                    lease_generation,
                    finalized_by: authority.clone(),
                    finalized_at_unix_ms: now,
                });
                task.slash = Some(RepairLedgerSlashRecordV1 {
                    canonical_proposal: slash_proposal_payload,
                    proposal_digest,
                    submitted_by: authority.clone(),
                    submitted_at_unix_ms: now,
                });
                task.lease = None;
                status.leased_tasks = status.leased_tasks.checked_sub(1).ok_or_else(|| {
                    InstructionExecutionError::InvariantViolation(
                        "repair leased-task counter underflow".into(),
                    )
                })?;
                status.terminal_outcomes =
                    checked_repair_inc(status.terminal_outcomes, "terminal-outcome")?;
                status.escalated = checked_repair_inc(status.escalated, "escalated")?;
                status.slash_proposals =
                    checked_repair_inc(status.slash_proposals, "slash-proposal")?;
                SorafsRepairLedgerEventKind::Escalated
            }
        };
        append_repair_receipt(&mut task, idempotency_digest, action_digest, now)?;
        status.updated_at_unix_ms = now;
        validate_repair_task_record(&task, &task.ticket_id)?;
        let encoded_task = encode_repair_state(&task, "repair task")?;
        let encoded_status = encode_repair_state(&status, "repair ledger status")?;
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_task_key(&task.ticket_id), encoded_task);
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_status_key().clone(), encoded_status);
        emit_repair_ledger_event(state_transaction, &task, kind, authority, now)?;
        Ok(())
    }
}

impl Execute for iroha_data_model::isi::sorafs::SubmitSorafsRepairAppeal {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        RepairTicketId(self.ticket_id.clone())
            .validate()
            .map_err(|error| invalid_parameter(format!("invalid repair ticket id: {error}")))?;
        validate_repair_idempotency_key(&self.idempotency_key)?;
        validate_repair_appeal_reason(&self.reason)?;
        if self.evidence_digest == [0; 32] {
            return Err(invalid_parameter(
                "repair appeal evidence digest must be non-zero",
            ));
        }
        let now = repair_block_time_ms(state_transaction)?;
        let action_digest = repair_action_digest(authority, &self)?;
        let idempotency_digest =
            sorafs_repair_idempotency_digest_v1(&self.ticket_id, &self.idempotency_key);
        let mut task = read_repair_task(state_transaction.world(), &self.ticket_id)?
            .ok_or_else(|| invalid_parameter("repair task does not exist"))?;
        if repair_action_is_replay(&task, idempotency_digest, action_digest)? {
            return Ok(());
        }
        if task.revision != self.expected_revision {
            return Err(invalid_parameter(format!(
                "repair task revision mismatch: expected {}, found {}",
                self.expected_revision, task.revision
            )));
        }
        let provider_id = ProviderId::new(task.provider_id);
        ensure_provider_owner_registered(state_transaction, &provider_id, authority)?;
        let slash = task
            .slash
            .as_ref()
            .ok_or_else(|| invalid_parameter("repair task has no slash proposal to appeal"))?;
        if task.appeal.is_some() {
            return Err(invalid_parameter(
                "repair slash proposal already has its single appeal",
            ));
        }
        if !matches!(
            task.terminal_outcome,
            Some(RepairLedgerTerminalOutcomeV1 {
                kind: RepairLedgerTerminalKindV1::Escalated(_),
                ..
            })
        ) {
            return Err(InstructionExecutionError::InvariantViolation(
                "repair slash exists without escalated terminal outcome".into(),
            ));
        }
        if now < slash.submitted_at_unix_ms || now < task.updated_at_unix_ms {
            return Err(invalid_parameter(
                "repair appeal block time precedes the slash or latest task mutation",
            ));
        }
        let slash_proposal_digest = slash.proposal_digest;
        task.appeal = Some(RepairLedgerAppealRecordV1 {
            appeal_id: sorafs_repair_appeal_id_v1(
                task.task_id,
                slash_proposal_digest,
                authority,
                self.evidence_digest,
                &self.reason,
            ),
            slash_proposal_digest,
            appellant: authority.clone(),
            evidence_digest: self.evidence_digest,
            reason: self.reason,
            submitted_at_unix_ms: now,
        });
        append_repair_receipt(&mut task, idempotency_digest, action_digest, now)?;
        let mut status = read_repair_status(state_transaction.world())?.ok_or_else(|| {
            InstructionExecutionError::InvariantViolation(
                "repair task exists without ledger status".into(),
            )
        })?;
        if now < status.updated_at_unix_ms {
            return Err(invalid_parameter(
                "repair appeal block time precedes the ledger's latest mutation",
            ));
        }
        status.appeals = checked_repair_inc(status.appeals, "appeal")?;
        status.updated_at_unix_ms = now;
        validate_repair_task_record(&task, &task.ticket_id)?;
        let encoded_task = encode_repair_state(&task, "repair task")?;
        let encoded_status = encode_repair_state(&status, "repair ledger status")?;
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_task_key(&task.ticket_id), encoded_task);
        state_transaction
            .world
            .smart_contract_state
            .insert(repair_status_key().clone(), encoded_status);
        emit_repair_ledger_event(
            state_transaction,
            &task,
            SorafsRepairLedgerEventKind::Appealed,
            authority,
            now,
        )?;
        Ok(())
    }
}

fn repair_query_failure(error: InstructionExecutionError) -> QueryExecutionFail {
    QueryExecutionFail::Conversion(error.to_string())
}

fn checked_repair_query_limit(limit: u32) -> Result<usize, QueryExecutionFail> {
    if !(1..=REPAIR_QUERY_MAX_ITEMS_V1).contains(&limit) {
        return Err(QueryExecutionFail::Conversion(format!(
            "SoraFS repair query limit {limit} is outside 1..={REPAIR_QUERY_MAX_ITEMS_V1}"
        )));
    }
    usize::try_from(limit).map_err(|_| {
        QueryExecutionFail::Conversion("SoraFS repair query limit conversion failed".to_owned())
    })
}

fn charge_repair_query_state_bytes(
    total: &mut usize,
    additional: usize,
    maximum: usize,
    label: &str,
) -> Result<(), QueryExecutionFail> {
    *total = (*total).checked_add(additional).ok_or_else(|| {
        QueryExecutionFail::Conversion(format!("{label} state-read byte counter overflow"))
    })?;
    if *total > maximum {
        return Err(QueryExecutionFail::Conversion(format!(
            "{label} inspected more than {maximum} state bytes"
        )));
    }
    Ok(())
}

fn charge_repair_query_inspected_records(
    total: &mut usize,
    additional: usize,
    maximum: usize,
    label: &str,
) -> Result<(), QueryExecutionFail> {
    *total = (*total).checked_add(additional).ok_or_else(|| {
        QueryExecutionFail::Conversion(format!("{label} inspected-record counter overflow"))
    })?;
    if *total > maximum {
        return Err(QueryExecutionFail::Conversion(format!(
            "{label} inspected more than {maximum} records"
        )));
    }
    Ok(())
}

fn ensure_repair_query_encoded_budget<T: norito::core::NoritoSerialize>(
    value: &T,
    maximum: usize,
    label: &str,
) -> Result<(), QueryExecutionFail> {
    let encoded_len = norito::encode_canonical(value)
        .map_err(|error| {
            QueryExecutionFail::Conversion(format!("failed to encode {label}: {error}"))
        })?
        .len();
    if encoded_len > maximum {
        return Err(QueryExecutionFail::Conversion(format!(
            "{label} encodes to {encoded_len} bytes, above {maximum}"
        )));
    }
    Ok(())
}

fn resolve_pin_manifest_finalized_cursor(
    state_ro: &impl crate::state::StateReadOnly,
) -> Result<PinManifestFinalizedCursorV1, QueryExecutionFail> {
    let height = u64::try_from(state_ro.block_hashes().len()).map_err(|_| {
        QueryExecutionFail::Conversion(
            "finalized pin-manifest height does not fit into u64".to_owned(),
        )
    })?;
    let block_hash = state_ro
        .block_hashes()
        .last()
        .map(|hash| *hash.as_ref())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "pin-manifest queries require at least one committed block".to_owned(),
            )
        })?;
    if height == 0 || block_hash == [0; 32] {
        return Err(QueryExecutionFail::Conversion(
            "finalized pin-manifest query anchor is invalid".to_owned(),
        ));
    }
    Ok(PinManifestFinalizedCursorV1 { height, block_hash })
}

fn resolve_repair_finalized_cursor(
    state_ro: &impl crate::state::StateReadOnly,
) -> Result<RepairFinalizedCursorV1, QueryExecutionFail> {
    let height = u64::try_from(state_ro.block_hashes().len()).map_err(|_| {
        QueryExecutionFail::Conversion("finalized repair height does not fit into u64".to_owned())
    })?;
    let block_hash = state_ro
        .block_hashes()
        .last()
        .map(|hash| *hash.as_ref())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "finalized repair queries require at least one committed block".to_owned(),
            )
        })?;
    if height == 0 || block_hash == [0; 32] {
        return Err(QueryExecutionFail::Conversion(
            "finalized repair query anchor is invalid".to_owned(),
        ));
    }
    Ok(RepairFinalizedCursorV1 { height, block_hash })
}

fn resolve_repair_query_finalized_cursor(
    expected: Option<RepairFinalizedCursorV1>,
    state_ro: &impl crate::state::StateReadOnly,
) -> Result<RepairFinalizedCursorV1, QueryExecutionFail> {
    let actual = resolve_repair_finalized_cursor(state_ro)?;
    if expected.is_some_and(|expected| expected != actual) {
        return Err(QueryExecutionFail::Expired);
    }
    Ok(actual)
}

fn resolve_repair_committed_event(
    state_ro: &impl crate::state::StateReadOnly,
    record: &RepairPersistedEventV1,
) -> Result<RepairFinalizedEventV1, QueryExecutionFail> {
    let hash_index = record
        .target_block_height
        .checked_sub(1)
        .and_then(|height| usize::try_from(height).ok())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "repair event target height cannot index finalized block hashes".to_owned(),
            )
        })?;
    let block_hash = state_ro
        .block_hashes()
        .get(hash_index)
        .map(|hash| *hash.as_ref())
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(format!(
                "repair event sequence {} targets non-finalized block height {}",
                record.sequence, record.target_block_height
            ))
        })?;
    if block_hash == [0; 32] {
        return Err(QueryExecutionFail::Conversion(format!(
            "repair event sequence {} resolved a zero block hash",
            record.sequence
        )));
    }
    Ok(RepairFinalizedEventV1 {
        sequence: record.sequence,
        block_height: record.target_block_height,
        block_hash,
        event_index: record.event_index,
        event: record.event.clone(),
    })
}

fn read_repair_event_sequence(
    state_ro: &impl crate::state::StateReadOnly,
    sequence: u64,
    previous: Option<&RepairPersistedEventV1>,
) -> Result<(RepairPersistedEventV1, RepairFinalizedEventV1, usize), QueryExecutionFail> {
    let event_state_bytes = state_ro
        .world()
        .smart_contract_state()
        .get(&repair_event_key(sequence))
        .map_or(0, Vec::len);
    let record = read_repair_persisted_event(state_ro.world(), sequence)
        .map_err(repair_query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(format!(
                "repair event journal is missing sequence {sequence}"
            ))
        })?;
    validate_repair_event_successor(previous, &record).map_err(repair_query_failure)?;
    let binding_state_bytes = validate_repair_event_task_binding(state_ro.world(), &record)
        .map_err(repair_query_failure)?;
    let inspected_state_bytes = event_state_bytes
        .checked_add(binding_state_bytes)
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "repair event state-read byte counter overflow".to_owned(),
            )
        })?;
    let resolved = resolve_repair_committed_event(state_ro, &record)?;
    Ok((record, resolved, inspected_state_bytes))
}

fn query_repair_task_page(
    query: &FindSorafsRepairTasks,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: RepairFinalizedCursorV1,
) -> Result<RepairLedgerTaskPageV1, QueryExecutionFail> {
    let limit = checked_repair_query_limit(query.limit)?;
    let world = state_ro.world();
    let start = repair_digest_key(
        REPAIR_SOURCE_STATE_KEY_PREFIX_V1,
        query.after_task_id.unwrap_or([0; 32]),
    );
    let read_budget = limit.saturating_add(2);
    let task_payload_budget = REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1.saturating_sub(1_024);
    let mut reads = 0usize;
    let mut state_read_bytes = 0usize;
    let mut encoded_task_bytes = 0usize;
    let mut tasks = Vec::with_capacity(limit);
    let mut has_more = false;
    for (key, payload) in world.smart_contract_state().range(start..) {
        if !key
            .to_string()
            .starts_with(REPAIR_SOURCE_STATE_KEY_PREFIX_V1)
        {
            break;
        }
        charge_repair_query_inspected_records(&mut reads, 1, read_budget, "repair task page")?;
        state_read_bytes = state_read_bytes.checked_add(payload.len()).ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "repair task-page state-read byte counter overflow".to_owned(),
            )
        })?;
        if state_read_bytes > REPAIR_QUERY_MAX_TASK_STATE_READ_BYTES_V1 {
            return Err(QueryExecutionFail::Conversion(format!(
                "repair task page inspected more than {REPAIR_QUERY_MAX_TASK_STATE_READ_BYTES_V1} state bytes"
            )));
        }
        let binding: RepairSourceBindingV1 =
            decode_repair_state(payload, "repair source binding").map_err(repair_query_failure)?;
        if binding.source_identity == [0; 32]
            || binding.task_id == [0; 32]
            || binding.task_id != sorafs_repair_task_id_v1(binding.source_identity)
            || binding.report_digest == [0; 32]
            || repair_source_key(binding.source_identity) != *key
            || RepairTicketId(binding.ticket_id.clone())
                .validate()
                .is_err()
        {
            return Err(QueryExecutionFail::Conversion(
                "authoritative repair source-binding key or record is inconsistent".to_owned(),
            ));
        }
        if query
            .after_task_id
            .is_some_and(|cursor| binding.task_id <= cursor)
        {
            continue;
        }
        let indexed_state_bytes = world
            .smart_contract_state()
            .get(&repair_task_key(&binding.ticket_id))
            .map_or(0, Vec::len)
            .checked_add(payload.len())
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "repair task-page indexed-read byte counter overflow".to_owned(),
                )
            })?;
        state_read_bytes = state_read_bytes
            .checked_add(indexed_state_bytes)
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "repair task-page state-read byte counter overflow".to_owned(),
                )
            })?;
        if state_read_bytes > REPAIR_QUERY_MAX_TASK_STATE_READ_BYTES_V1 {
            return Err(QueryExecutionFail::Conversion(format!(
                "repair task page inspected more than {REPAIR_QUERY_MAX_TASK_STATE_READ_BYTES_V1} state bytes"
            )));
        }
        let task = read_repair_task(world, &binding.ticket_id)
            .map_err(repair_query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "authoritative repair task disappeared during page read".to_owned(),
                )
            })?;
        if task.task_id != binding.task_id {
            return Err(QueryExecutionFail::Conversion(
                "authoritative repair task disagrees with its page index".to_owned(),
            ));
        }
        let task_len = norito::encode_canonical(&task)
            .map_err(|error| {
                QueryExecutionFail::Conversion(format!(
                    "failed to encode authoritative repair task: {error}"
                ))
            })?
            .len();
        let next_encoded_task_bytes =
            encoded_task_bytes.checked_add(task_len).ok_or_else(|| {
                QueryExecutionFail::Conversion("repair task-page byte counter overflow".to_owned())
            })?;
        if tasks.len() >= limit || next_encoded_task_bytes > task_payload_budget {
            if tasks.is_empty() {
                return Err(QueryExecutionFail::Conversion(format!(
                    "one repair task cannot fit within the {REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1}-byte page budget"
                )));
            }
            has_more = true;
            break;
        }
        encoded_task_bytes = next_encoded_task_bytes;
        tasks.push(task);
    }
    let next_after_task_id = if has_more {
        Some(
            tasks
                .last()
                .ok_or_else(|| {
                    QueryExecutionFail::Conversion(
                        "repair task-page cursor invariant failed".to_owned(),
                    )
                })?
                .task_id,
        )
    } else {
        None
    };
    let page = RepairLedgerTaskPageV1 {
        finalized_cursor,
        tasks,
        has_more,
        next_after_task_id,
    };
    ensure_repair_query_encoded_budget(
        &page,
        REPAIR_QUERY_MAX_TASK_PAGE_BYTES_V1,
        "authoritative repair task page",
    )?;
    Ok(page)
}

fn query_repair_event_page(
    query: &FindSorafsRepairEvents,
    state_ro: &impl crate::state::StateReadOnly,
    finalized_cursor: RepairFinalizedCursorV1,
) -> Result<RepairFinalizedEventPageV1, QueryExecutionFail> {
    let limit = checked_repair_query_limit(query.limit)?;
    let world = state_ro.world();
    let head_state_bytes = world
        .smart_contract_state()
        .get(repair_event_journal_head_key())
        .map_or(0, Vec::len);
    let head = read_repair_event_journal_head(world)
        .map_err(repair_query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "active repair state has no committed-event journal".to_owned(),
            )
        })?;
    let terminal_event_state_bytes = world
        .smart_contract_state()
        .get(&repair_event_key(head.last_sequence))
        .map_or(0, Vec::len);
    let head_predecessor_state_bytes = head
        .last_sequence
        .checked_sub(1)
        .filter(|sequence| *sequence != 0)
        .and_then(|sequence| {
            world
                .smart_contract_state()
                .get(&repair_event_key(sequence))
                .map(Vec::len)
        })
        .unwrap_or(0);
    let terminal = read_repair_persisted_event(world, head.last_sequence)
        .map_err(repair_query_failure)?
        .ok_or_else(|| {
            QueryExecutionFail::Conversion(
                "repair event journal terminal record disappeared during read".to_owned(),
            )
        })?;
    let terminal_binding_state_bytes =
        validate_repair_event_task_binding(world, &terminal).map_err(repair_query_failure)?;
    let inspected_record_budget = limit.saturating_add(6);
    let mut inspected_records = 2usize + usize::from(head.last_sequence > 1);
    let mut state_read_bytes = 0usize;
    charge_repair_query_state_bytes(
        &mut state_read_bytes,
        head_state_bytes,
        REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
        "repair event page",
    )?;
    charge_repair_query_state_bytes(
        &mut state_read_bytes,
        terminal_event_state_bytes
            .checked_mul(2)
            .and_then(|bytes| bytes.checked_add(head_predecessor_state_bytes))
            .and_then(|bytes| bytes.checked_add(terminal_binding_state_bytes))
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "repair event-page initial read-byte counter overflow".to_owned(),
                )
            })?,
        REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
        "repair event page",
    )?;
    resolve_repair_committed_event(state_ro, &terminal)?;
    ensure_no_repair_event_after_head(world, Some(head)).map_err(repair_query_failure)?;
    let mut previous = match query.after {
        Some(after) => {
            if after.sequence == 0 || after.sequence > head.last_sequence {
                return Err(QueryExecutionFail::Expired);
            }
            let cursor_event_state_bytes = world
                .smart_contract_state()
                .get(&repair_event_key(after.sequence))
                .map_or(0, Vec::len);
            let record = read_repair_persisted_event(world, after.sequence)
                .map_err(repair_query_failure)?
                .ok_or(QueryExecutionFail::Expired)?;
            let cursor_binding_state_bytes =
                validate_repair_event_task_binding(world, &record).map_err(repair_query_failure)?;
            charge_repair_query_state_bytes(
                &mut state_read_bytes,
                cursor_event_state_bytes
                    .checked_add(cursor_binding_state_bytes)
                    .ok_or_else(|| {
                        QueryExecutionFail::Conversion(
                            "repair event cursor read-byte counter overflow".to_owned(),
                        )
                    })?,
                REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
                "repair event page",
            )?;
            charge_repair_query_inspected_records(
                &mut inspected_records,
                1,
                inspected_record_budget,
                "repair event page",
            )?;
            let resolved = resolve_repair_committed_event(state_ro, &record)?;
            if resolved.cursor() != after {
                return Err(QueryExecutionFail::Expired);
            }
            let predecessor = if after.sequence == 1 {
                None
            } else {
                let predecessor_sequence = after.sequence - 1;
                let predecessor_state_bytes = world
                    .smart_contract_state()
                    .get(&repair_event_key(predecessor_sequence))
                    .map_or(0, Vec::len);
                charge_repair_query_state_bytes(
                    &mut state_read_bytes,
                    predecessor_state_bytes,
                    REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
                    "repair event page",
                )?;
                charge_repair_query_inspected_records(
                    &mut inspected_records,
                    1,
                    inspected_record_budget,
                    "repair event page",
                )?;
                Some(
                    read_repair_persisted_event(world, predecessor_sequence)
                        .map_err(repair_query_failure)?
                        .ok_or_else(|| {
                            QueryExecutionFail::Conversion(format!(
                                "repair event journal is missing predecessor sequence {predecessor_sequence}"
                            ))
                        })?,
                )
            };
            validate_repair_event_successor(predecessor.as_ref(), &record)
                .map_err(repair_query_failure)?;
            Some(record)
        }
        None => None,
    };
    let mut sequence = query
        .after
        .map_or(Some(1), |after| after.sequence.checked_add(1));
    let mut events = Vec::with_capacity(limit);
    let mut encoded_event_bytes = 0usize;
    while let Some(current_sequence) = sequence {
        if current_sequence > head.last_sequence || events.len() >= limit {
            break;
        }
        charge_repair_query_inspected_records(
            &mut inspected_records,
            1,
            inspected_record_budget,
            "repair event page",
        )?;
        let (record, resolved, inspected_state_bytes) =
            read_repair_event_sequence(state_ro, current_sequence, previous.as_ref())?;
        charge_repair_query_state_bytes(
            &mut state_read_bytes,
            inspected_state_bytes,
            REPAIR_QUERY_MAX_EVENT_STATE_READ_BYTES_V1,
            "repair event page",
        )?;
        encoded_event_bytes = encoded_event_bytes
            .checked_add(
                norito::encode_canonical(&resolved)
                    .map_err(|error| {
                        QueryExecutionFail::Conversion(format!(
                            "failed to encode committed repair event: {error}"
                        ))
                    })?
                    .len(),
            )
            .ok_or_else(|| {
                QueryExecutionFail::Conversion(
                    "committed repair event-page byte counter overflow".to_owned(),
                )
            })?;
        if encoded_event_bytes > REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1 {
            return Err(QueryExecutionFail::Conversion(format!(
                "committed repair event page exceeds {REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1} bytes"
            )));
        }
        previous = Some(record);
        events.push(resolved);
        sequence = current_sequence.checked_add(1);
    }
    let has_more = events
        .last()
        .is_some_and(|event| event.sequence < head.last_sequence);
    let next_after = has_more.then(|| {
        events
            .last()
            .expect("has_more requires a non-empty repair event page")
            .cursor()
    });
    let page = RepairFinalizedEventPageV1 {
        finalized_cursor,
        events,
        has_more,
        next_after,
    };
    ensure_repair_query_encoded_budget(
        &page,
        REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1,
        "committed repair event page",
    )?;
    Ok(page)
}

impl ValidSingularQuery for FindSorafsPinManifest {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<PinManifestFinalizedRecordV1, QueryExecutionFail> {
        if self.digest.as_bytes() == &[0; 32] {
            return Err(QueryExecutionFail::Conversion(
                "pin-manifest digest must be non-zero".to_owned(),
            ));
        }
        let finalized_cursor = resolve_pin_manifest_finalized_cursor(state_ro)?;
        if self
            .expected_finalized_cursor
            .is_some_and(|expected| expected != finalized_cursor)
        {
            return Err(QueryExecutionFail::Expired);
        }
        let manifest = state_ro
            .world()
            .pin_manifests()
            .get(&self.digest)
            .cloned()
            .ok_or(QueryExecutionFail::Find(FindError::SorafsPinManifest(
                self.digest,
            )))?;
        Ok(PinManifestFinalizedRecordV1 {
            finalized_cursor,
            manifest,
        })
    }
}

impl ValidSingularQuery for FindSorafsRepairTask {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<RepairFinalizedTaskV1, QueryExecutionFail> {
        let finalized_cursor =
            resolve_repair_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        let task = read_repair_task(state_ro.world(), &self.ticket_id)
            .map_err(repair_query_failure)?
            .ok_or_else(|| {
                QueryExecutionFail::Find(FindError::SorafsRepairTask(self.ticket_id.clone()))
            })?;
        Ok(RepairFinalizedTaskV1 {
            finalized_cursor,
            task,
        })
    }
}

impl ValidSingularQuery for FindSorafsRepairTasks {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<RepairLedgerTaskPageV1, QueryExecutionFail> {
        read_repair_status_or_prove_empty(state_ro.world()).map_err(repair_query_failure)?;
        let finalized_cursor =
            resolve_repair_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        query_repair_task_page(self, state_ro, finalized_cursor)
    }
}

impl ValidSingularQuery for FindSorafsRepairStatus {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<RepairFinalizedStatusV1, QueryExecutionFail> {
        let finalized_cursor =
            resolve_repair_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        let status =
            read_repair_status_or_prove_empty(state_ro.world()).map_err(repair_query_failure)?;
        Ok(RepairFinalizedStatusV1 {
            finalized_cursor,
            status,
        })
    }
}

impl ValidSingularQuery for FindSorafsRepairEvents {
    fn execute(
        &self,
        state_ro: &impl crate::state::StateReadOnly,
    ) -> Result<RepairFinalizedEventPageV1, QueryExecutionFail> {
        let status =
            read_repair_status_or_prove_empty(state_ro.world()).map_err(repair_query_failure)?;
        let finalized_cursor =
            resolve_repair_query_finalized_cursor(self.expected_finalized_cursor, state_ro)?;
        if status.tasks == 0 {
            checked_repair_query_limit(self.limit)?;
            if self.after.is_some() {
                return Err(QueryExecutionFail::Expired);
            }
            let page = RepairFinalizedEventPageV1 {
                finalized_cursor,
                events: Vec::new(),
                has_more: false,
                next_after: None,
            };
            ensure_repair_query_encoded_budget(
                &page,
                REPAIR_QUERY_MAX_EVENT_PAGE_BYTES_V1,
                "committed repair event page",
            )?;
            return Ok(page);
        }
        query_repair_event_page(self, state_ro, finalized_cursor)
    }
}

#[cfg(test)]
mod sorafs_tests;
