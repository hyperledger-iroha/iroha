//! `Transaction`-related functionality of Iroha.
//!
//! Admission enforces the captured physical Nexus policy independently of the
//! authenticated native execution route. Ordinary policy routes stay frozen at
//! the predecessor state; authenticated genesis uses its in-progress bootstrap state.
//!
//! Types represent various stages of a `Transaction`'s lifecycle. For example, `Transaction` is the
//! start, when a transaction had been received by Torii.
//!
//! This is also where the actual execution of instructions, as well
//! as various forms of validation are performed.
use ivm_abi::error::VmTrap;
mod authority_admission;
mod signature_evidence;
use crate::execution_attempt::{
    ExecutionAttemptError, ExecutionDeferred, metadata_field, metadata_hint,
};
#[cfg(any(test, feature = "iroha-core-tests"))]
use crate::queue::evaluate_policy_plan_with_nexus_and_world_at_block_height;
use crate::state::network_policy_routes::CapturedNetworkPolicyRoute;
pub(crate) use signature_evidence::Ed25519EvidenceContext;
#[cfg(test)]
pub(crate) use signature_evidence::isolate_ed25519_evidence;

use crate::{
    compliance::{LaneComplianceContext, LaneComplianceEvaluation},
    governance::manifest::{GovernanceRules, LaneManifestRegistryHandle},
    interlane::{LanePrivacyRegistry, verify_lane_privacy_proofs},
    nexus::space_directory::{
        LaneIdentityMetadataError,
        extract_authority_domains as extract_directory_authority_domains,
        extract_lane_identity_metadata as extract_directory_lane_identity_metadata,
    },
    smartcontracts::{code, ivm::cache::IvmCache},
    state::{
        StateBlock, StateReadOnly, StateReadOnlyWithTransactions, StateTransaction, WorldReadOnly,
    },
};
#[cfg(test)]
pub(crate) use authority_admission::parse_fixtures;
pub use authority_admission::{
    allows_unregistered_authority, allows_unregistered_authority_with_selection,
    executable_self_registers_authority,
};
pub(crate) use authority_admission::{
    instructions_allow_multisig_envelope_authority_with_selection, multisig_envelope_attempt,
    multisig_instruction_attempt,
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use core::{fmt, str::FromStr as _};
use eyre::Result;
use hex;
pub use iroha_data_model::prelude::*;
use iroha_data_model::{
    fraud::types::FraudAssessment,
    isi::error::Mismatch,
    isi::{
        runtime_upgrade::{AttestRuntimeSupportV1, ContainRuntimeV1},
        smart_contract_code::{
            ActivateContractInstance, CommitContractDeployment, DeactivateContractInstance,
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes, RegisterSmartContractCode,
            RemoveSmartContractBytes, UploadSmartContractCodeChunk,
        },
    },
    nexus::UniversalAccountId,
    query::error::FindError,
    smart_contract::manifest::{ContractManifest, MANIFEST_METADATA_KEY},
    transaction::signed::{
        EncodeRefusal, SealedTransactionCommitmentPayload, SealedTransactionReveal,
        SignedSealedTransactionCommitment, try_compute_sealed_transaction_commitment,
    },
    transaction::signed_attachments::{ActionOperationV1, SignedAttachmentErrorV1},
    transaction::{error::TransactionLimitError, signed::TransactionSignatureError},
};
use iroha_logger::{debug, error, warn};
use iroha_macro::FromVariant;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::state_path::StatePath;
use iroha_primitives::time::TimeSource;
use mv::storage::StorageReadOnly;
use std::{
    any::TypeId,
    borrow::Cow,
    collections::BTreeSet,
    sync::{Arc, LazyLock, OnceLock},
    time::{Duration, SystemTime, SystemTimeError},
};
#[cfg(feature = "telemetry")]
type StateTelemetry = crate::telemetry::StateTelemetry;
#[cfg(not(feature = "telemetry"))]
type StateTelemetry = ();
type NexusDataSpaceId = iroha_model_base::topology::DataSpaceId;
type NexusLaneId = iroha_model_base::topology::LaneId;
/// Fixture helper: decode a canonical Norito-framed entrypoint and return its identity.
///
/// The identity is derived from the decoded signed intent rather than the transport frame. This
/// prevents alternate framing, authorization-proof changes, or zero-filled logical tails from
/// creating replay-distinct transaction identifiers. Gossip admission performs this same single
/// canonical decode; fixtures use this helper to pin those identity rules.
#[cfg(test)]
pub(crate) fn entrypoint_hash_from_framed_bytes(
    framed: &[u8],
) -> Result<HashOf<TransactionEntrypoint>, norito::core::Error> {
    let entrypoint: TransactionEntrypoint = norito::decode_canonical(framed)?;
    Ok(entrypoint.hash())
}
/// Return the exact signed-transaction identity carried by an entrypoint, when one exists.
#[must_use]
pub(crate) fn exact_signed_transaction_hash(
    entrypoint: &TransactionEntrypoint,
) -> Option<HashOf<SignedTransaction>> {
    match entrypoint {
        TransactionEntrypoint::External(signed) => Some(signed.hash()),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction().hash()),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    }
}
/// Collect replay identities for fixture comparisons.
/// Production checks the original accepted transaction without allocating this collection.
///
/// A sealed reveal always exposes both its carrier and enclosed signed identity
/// to duplicate/replay validation. This helper does not decide which identities
/// a rejected reveal is authenticated to commit; use
/// [`for_each_canonical_carrier_membership_hash`] at the persistence boundary.
#[cfg(test)]
pub(crate) fn canonical_replay_alias_hashes(
    entrypoints: &[TransactionEntrypoint],
) -> Vec<HashOf<TransactionEntrypoint>> {
    let mut hashes = Vec::with_capacity(entrypoints.len().saturating_mul(2));
    for entrypoint in entrypoints {
        let carrier_hash = entrypoint.hash();
        hashes.push(carrier_hash);
        if let TransactionEntrypoint::SealedReveal(reveal) = entrypoint {
            let execution_hash = reveal.signed_transaction().hash_as_entrypoint();
            if execution_hash != carrier_hash {
                hashes.push(execution_hash);
            }
        }
    }
    hashes
}
/// Collect authenticated carrier identities for fixture comparisons.
/// Production retains the visitor output in its original funded source owner.
///
/// Every entrypoint commits its outer carrier identity. A sealed reveal commits
/// the enclosed signed identity only when it exactly authenticates a pending
/// commitment from the pre-block state at this block's height. Production retains
/// the original identities through execution, rollback and expiry pruning.
#[cfg(test)]
pub(crate) fn canonical_carrier_membership_hashes(
    state_block: &StateBlock<'_>,
    entrypoints: &[TransactionEntrypoint],
) -> Vec<HashOf<TransactionEntrypoint>> {
    let mut hashes = Vec::with_capacity(entrypoints.len().saturating_mul(2));
    for_each_canonical_carrier_membership_hash(
        &state_block.world,
        state_block._curr_block.height().get(),
        entrypoints,
        |carrier, alias| {
            hashes.push(carrier);
            hashes.extend(alias);
        },
    )
    .expect("fixture pending records are readable");
    hashes
}
/// Visit the exact canonical carrier identities without allocating an intermediate collection.
///
/// The caller owns any storage needed to retain these hashes. This keeps the
/// ordinary carrier's pre-effect source buffer on its original charged owner.
pub(crate) fn for_each_canonical_carrier_membership_hash(
    world: &crate::state::WorldBlock<'_>,
    height: u64,
    entrypoints: &[TransactionEntrypoint],
    mut visit: impl FnMut(HashOf<TransactionEntrypoint>, Option<HashOf<TransactionEntrypoint>>),
) -> Result<(), ExecutionDeferred> {
    for entrypoint in entrypoints {
        let Some(carrier) = carrier_outer_identity(entrypoint)? else {
            continue;
        };
        let alias = authenticated_signed_replay_alias(world, height, entrypoint)?
            .filter(|hash| *hash != carrier);
        visit(carrier, alias);
    }
    Ok(())
}
/// These identities belong to an already encoded canonical carrier. If this
/// owner cannot reproduce its encoding, keep the local cause for the caller.
fn carrier_encoding_refusal(error: norito::Error) -> ExecutionDeferred {
    encode_refusal_deferral(EncodeRefusal::classify(&error))
        .unwrap_or(ivm::error::ExecutionDeferral::LocalInvariantViolation)
        .into()
}
/// Compute the canonical carrier identity without panicking on local encode refusal.
pub(crate) fn carrier_outer_identity(
    entrypoint: &TransactionEntrypoint,
) -> Result<Option<HashOf<TransactionEntrypoint>>, ExecutionDeferred> {
    match entrypoint {
        // A signerless ballot is identified by (scope, nullifier). Its carrier
        // joins no committed replay membership (parliament ballot spec §3.5).
        TransactionEntrypoint::AnonymousBallot(_) => return Ok(None),
        TransactionEntrypoint::External(signed) => signed.try_hash_as_entrypoint(),
        _ => HashOf::try_new(entrypoint),
    }
    .map(Some)
    .map_err(carrier_encoding_refusal)
}
/// Return the signed replay alias authenticated by the pre-block state, if any.
pub(crate) fn authenticated_signed_replay_alias(
    world: &crate::state::WorldBlock<'_>,
    height: u64,
    entrypoint: &TransactionEntrypoint,
) -> Result<Option<HashOf<TransactionEntrypoint>>, ExecutionDeferred> {
    let TransactionEntrypoint::SealedReveal(reveal) = entrypoint else {
        return Ok(None);
    };
    let key = sealed_commitment_state_key(&reveal.commitment);
    let Some(record) = pending_sealed_record(world.smart_contract_state.get_before_block(&key))?
    else {
        return Ok(None);
    };
    match validate_sealed_reveal_authentication(reveal, &record, height) {
        Ok(()) => reveal
            .signed_transaction()
            .try_hash_as_entrypoint()
            .map(Some)
            .map_err(carrier_encoding_refusal),
        Err(ExecutionAttemptError::Rejected(_)) => Ok(None),
        Err(ExecutionAttemptError::Deferred(original)) => Err(original),
    }
}
/// Signed metadata key selecting restricted quarantine admission.
pub(crate) const QUARANTINE_METADATA_KEY: &str = "quarantine";

/// Only an exact authenticated Norito JSON boolean opts into quarantine.
pub(crate) fn is_quarantine_transaction(tx: &SignedTransaction) -> bool {
    tx.metadata()
        .get(QUARANTINE_METADATA_KEY)
        .and_then(|value| value.clone().try_into_any_norito::<bool>().ok())
        .unwrap_or(false)
}

/// Retain completed rejection gas unless an internal settlement failure forbids it.
pub(crate) fn rejected_transaction_gas_is_accountable(
    gas_used: u64,
    result: &TransactionResultInner,
) -> bool {
    gas_used > 0
        && !matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::InternalError(_)
            ))
        )
}

/// A signerless ballot reached the instruction executor, which never runs one: the Network
/// output owner decides it against its board. A local invariant failure, never a verdict.
pub(crate) fn anonymous_ballot_outside_its_owner() -> ExecutionDeferred {
    ivm::error::ExecutionDeferral::LocalInvariantViolation.into()
}

/// Whether the root of `world` admits signerless ballot inputs: its selection installs the
/// Parliament or application family that owns the entrypoint
/// (`specs/parliament_private_ballot_design.md` §12.3 "Inactive means absent"). A selection
/// this release cannot resolve installs nothing.
///
/// Routing asks this and nothing more: it reads the root's selection, never the governance
/// State a ballot is decided on, so no consensus path depends on that State.
pub(crate) fn anonymous_ballot_entrypoint_installed(
    world: &(impl crate::state::WorldReadOnly + ?Sized),
) -> bool {
    crate::runtime::anonymous_ballots_installed(world.runtime_selection()).unwrap_or(false)
}

/// The local deferral an encode refusal stands for: a refused allocation, or the caller's
/// encode-work allowance running out, is this node's unfinished work. `None` for a value with
/// no canonical encoding, which every node refuses.
pub(crate) const fn encode_refusal_deferral(
    refusal: EncodeRefusal,
) -> Option<ivm::error::ExecutionDeferral> {
    match refusal {
        EncodeRefusal::Allocation => Some(ivm::error::ExecutionDeferral::AllocationUnavailable),
        EncodeRefusal::EncodeWork => Some(ivm::error::ExecutionDeferral::ActiveMemoryCapacity),
        EncodeRefusal::NoCanonicalEncoding => None,
    }
}
/// The local deferral a transaction signature check's refusal stands for, if any: an
/// implementation this build lacks (step A's local half), or a signed message this node could
/// not encode (`specs/account_id_commitment.md` section 9.4, B5). Every other refusal is a
/// verdict every node reaches. Admission, lane certification and the signed-attachment custody
/// owners share this one map.
pub(crate) fn signature_deferral(
    err: &TransactionSignatureError,
) -> Option<ivm::error::ExecutionDeferral> {
    match err {
        TransactionSignatureError::UnsupportedImplementation(original) => {
            Some(ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(*original))
        }
        TransactionSignatureError::MessageUnencoded(refusal) => encode_refusal_deferral(*refusal),
        _ => None,
    }
}
/// Preserve unfinished admission attempts before projecting completed Network rejections.
pub(crate) fn execution_attempt_from_admission_failure(
    fail: AcceptTransactionFail,
) -> ExecutionAttemptError<TransactionRejectionReason> {
    let fail = match fail.into_execution_deferred() {
        Ok(original) => return ExecutionAttemptError::Deferred(original),
        Err(completed) => completed,
    };
    ExecutionAttemptError::Rejected(match fail {
        AcceptTransactionFail::CryptoImplementationUnavailable(original) => {
            return ExecutionAttemptError::Deferred(
                ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(original).into(),
            );
        }
        AcceptTransactionFail::MetadataDecode(original) => {
            return ExecutionAttemptError::Deferred(original.into());
        }
        AcceptTransactionFail::LengthUnmeasured(deferral)
        | AcceptTransactionFail::MessageUnencoded(deferral) => {
            return ExecutionAttemptError::Deferred(deferral.into());
        }
        AcceptTransactionFail::TransactionLimit(err) => TransactionRejectionReason::LimitCheck(err),
        // The committed rejection keeps the class attachment shape failures
        // always had; the typed violation is its deterministic reason text.
        AcceptTransactionFail::SignedAttachments(violation) => {
            TransactionRejectionReason::LimitCheck(TransactionLimitError {
                reason: format!("Signed attachments rejected: {violation}"),
            })
        }
        AcceptTransactionFail::SignatureVerification(sig_fail) => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!(
                    "signature verification failed: {}",
                    sig_fail.committed_detail()
                ),
            ))
        }
        AcceptTransactionFail::UnexpectedGenesisAccountSignature => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                "unexpected genesis account signature".to_owned(),
            ))
        }
        AcceptTransactionFail::TransactionDomainMismatch(mismatch) => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!(
                    "transaction domain mismatch: expected {:?} got {:?}",
                    mismatch.expected, mismatch.actual
                ),
            ))
        }
        AcceptTransactionFail::TransactionInTheFuture { .. } => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                "transaction creation time is in the future".to_owned(),
            ))
        }
        AcceptTransactionFail::TransactionExpired {
            expires_at_ms,
            now_ms,
        } => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!("transaction expired: expires_at_ms={expires_at_ms} now_ms={now_ms}"),
            ))
        }
        AcceptTransactionFail::NetworkTimeUnhealthy { reason } => {
            TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
                format!("network time service unhealthy: {reason}"),
            ))
        }
    })
}

/// The committed reason text of every step W3 refusal
/// ([`SignatureVerificationFail::committed_detail`]).
const MALFORMED_AUTHORITY_WITNESS_DETAIL: &str = "malformed transaction authority witness";

/// Project a hash known to identify an external signed transaction into its entrypoint identity.
///
/// `TransactionEntrypoint::External` deliberately preserves the signed transaction's digest.
/// Use only after proving an external signed identity; internal APIs use the entrypoint type.
#[must_use]
pub fn external_entrypoint_hash_from_signed_hash(
    hash: HashOf<SignedTransaction>,
) -> HashOf<TransactionEntrypoint> {
    HashOf::from_untyped_unchecked(Hash::from(hash))
}
/// Stateful admission facts that must be committed only if transaction execution succeeds.
#[derive(Debug, Clone)]
pub(crate) struct StatefulAdmission {
    /// Whether this transaction may run before its authority account is materialized.
    pub(crate) allow_unregistered_authority: bool,
    /// Monotonic sequence value to store after successful execution.
    pub(crate) sequence_to_commit: Option<u64>,
    /// Consensus-owned faucet claim record to persist only after complete execution succeeds.
    pub(crate) faucet_claim_to_commit: Option<(StatePath, Vec<u8>)>,
}

const FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1: &str = "faucet_claim_consumed_v1/";
const FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1: &[u8] = b"iroha.faucet.claim.consumed.key.v1\0";
const FAUCET_CLAIM_EXECUTABLE_SHAPE_ERROR: &str = "faucet claim marker requires exactly one \
    non-zero authority-sourced asset transfer to a different account, optionally preceded by a \
    plain registration of the same destination";

#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::FaucetClaimConsumptionRecordV1")]
#[derive(Debug, Clone, norito::codec::Decode, norito::codec::Encode)]
struct FaucetClaimConsumptionRecordV1 {
    marker_version: u64,
    authority: AccountId,
    semantic_hash: [u8; 32],
    first_transaction_hash: HashOf<SignedTransaction>,
}

fn validate_faucet_claim_executable_shape(tx: &SignedTransaction) -> Result<(), ValidationFail> {
    let reject = || ValidationFail::NotPermitted(FAUCET_CLAIM_EXECUTABLE_SHAPE_ERROR.to_owned());
    let Executable::Instructions(instructions) = tx.instructions() else {
        return Err(reject());
    };
    let (registration, transfer) = match instructions.as_ref() {
        [transfer] => (None, transfer),
        [registration, transfer] => (Some(registration), transfer),
        _ => return Err(reject()),
    };
    let Some(TransferBox::Asset(transfer)) = transfer.as_any().downcast_ref::<TransferBox>() else {
        return Err(reject());
    };
    if transfer.source().account() != tx.authority()
        || transfer.destination() == tx.authority()
        || transfer.object().is_zero()
    {
        return Err(reject());
    }
    if let Some(registration) = registration {
        let Some(RegisterBox::Account(registration)) =
            registration.as_any().downcast_ref::<RegisterBox>()
        else {
            return Err(reject());
        };
        let account = registration.object();
        if account.id() != transfer.destination()
            || !account.metadata.is_empty()
            || account.label.is_some()
            || account.uaid.is_some()
            || !account.opaque_ids.is_empty()
        {
            return Err(reject());
        }
    }
    Ok(())
}

/// Parse the signature-bound consensus faucet marker and derive its authority-scoped state key.
pub(crate) fn faucet_claim_consumption_marker(
    tx: &SignedTransaction,
) -> Result<Option<(StatePath, [u8; 32])>, ExecutionAttemptError<ValidationFail>> {
    let Some(version) = tx
        .metadata()
        .get(iroha_data_model::transaction::FAUCET_CLAIM_MARKER_VERSION_METADATA_KEY)
    else {
        let prepared_faucet_without_marker = metadata_hint::<String>(
            tx.metadata()
                .get(iroha_data_model::transaction::PREPARED_OPERATION_METADATA_KEY),
        )
        .map_err(ExecutionAttemptError::Deferred)?
        .is_some_and(|operation| {
            operation == iroha_data_model::transaction::PREPARED_FAUCET_OPERATION
        });
        if prepared_faucet_without_marker {
            return Err(ValidationFail::NotPermitted(
                "prepared faucet operation requires faucet claim marker version metadata"
                    .to_owned(),
            )
            .into());
        }
        return Ok(None);
    };
    let version = metadata_field::<u64, _>(version, |_| {
        ValidationFail::NotPermitted(
            "faucet claim marker version must be an unsigned integer".to_owned(),
        )
    })?;
    if version != iroha_data_model::transaction::FAUCET_CLAIM_MARKER_VERSION_V1 {
        return Err(ValidationFail::NotPermitted(format!(
            "unsupported faucet claim marker version {version}"
        ))
        .into());
    }
    let operation = metadata_field::<String, _>(
        tx.metadata()
            .get(iroha_data_model::transaction::PREPARED_OPERATION_METADATA_KEY)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "faucet claim marker requires prepared-operation metadata".to_owned(),
                )
            })?,
        |_| {
            ValidationFail::NotPermitted(
                "faucet claim prepared-operation metadata must be a string".to_owned(),
            )
        },
    )?;
    if operation != iroha_data_model::transaction::PREPARED_FAUCET_OPERATION {
        return Err(ValidationFail::NotPermitted(
            "faucet claim marker belongs to a non-faucet prepared operation".to_owned(),
        )
        .into());
    }
    let semantic_hash = metadata_field::<String, _>(
        tx.metadata()
            .get(iroha_data_model::transaction::PREPARED_SEMANTIC_HASH_METADATA_KEY)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "faucet claim marker requires semantic-hash metadata".to_owned(),
                )
            })?,
        |_| {
            ValidationFail::NotPermitted(
                "faucet claim semantic-hash metadata must be a string".to_owned(),
            )
        },
    )?;
    if semantic_hash.len() != Hash::LENGTH * 2
        || !semantic_hash
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(ValidationFail::NotPermitted(
            "faucet claim semantic hash must be canonical lowercase hexadecimal".to_owned(),
        )
        .into());
    }
    let semantic_hash: [u8; 32] = hex::decode(semantic_hash)
        .map_err(|_| {
            ValidationFail::NotPermitted("faucet claim semantic hash is malformed".to_owned())
        })?
        .try_into()
        .map_err(|_| {
            ValidationFail::NotPermitted("faucet claim semantic hash is malformed".to_owned())
        })?;
    validate_faucet_claim_executable_shape(tx)?;
    let authority = norito::codec::Encode::encode(tx.authority());
    let key_hash = Hash::new_from_chunks(&[
        FAUCET_CLAIM_CONSUMED_KEY_DOMAIN_V1,
        authority.as_slice(),
        semantic_hash.as_slice(),
    ]);
    let path = format!(
        "{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}",
        hex::encode(key_hash.as_ref())
    )
    .parse()
    .expect("canonical faucet claim key is a valid state path");
    Ok(Some((path, semantic_hash)))
}

fn staged_faucet_claim_consumption(
    tx: &SignedTransaction,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<Option<(StatePath, Vec<u8>)>, ValidationFail> {
    let Some((path, semantic_hash)) = faucet_claim_consumption_marker(tx)
        .map_err(|error| state_transaction.attempt_error_to_validation_fail(error))?
    else {
        return Ok(None);
    };
    if state_transaction
        .world
        .smart_contract_state
        .get(&path)
        .is_some()
    {
        return Err(ValidationFail::NotPermitted(
            "faucet claim was already consumed".to_owned(),
        ));
    }
    let record = FaucetClaimConsumptionRecordV1 {
        marker_version: iroha_data_model::transaction::FAUCET_CLAIM_MARKER_VERSION_V1,
        authority: tx.authority().clone(),
        semantic_hash,
        first_transaction_hash: tx.hash(),
    };
    Ok(Some((path, norito::codec::Encode::encode(&record))))
}

/// Commit a previously admitted faucet claim into the same transactional state overlay.
pub(crate) fn commit_faucet_claim_consumption(
    state_transaction: &mut StateTransaction<'_, '_>,
    admission: &StatefulAdmission,
) {
    if let Some((path, record)) = admission.faucet_claim_to_commit.as_ref() {
        state_transaction
            .world
            .smart_contract_state
            .insert(path.clone(), record.clone());
    }
}
#[derive(Debug, Clone, norito::codec::Decode, norito::codec::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::tx::PendingSealedTransactionCommitment")]
struct PendingSealedTransactionCommitment {
    payload: SealedTransactionCommitmentPayload,
    commit_height: u64,
    commit_index: u64,
}
const SEALED_TRANSACTION_STATE_PREFIX: &str = "sealed_tx_commitment_";
fn sealed_commitment_state_key(commitment: &iroha_crypto::Hash) -> StatePath {
    StatePath::from_str(&format!(
        "{SEALED_TRANSACTION_STATE_PREFIX}{}",
        hex::encode(commitment.as_ref())
    ))
    .expect("sealed transaction commitment key is a valid state path")
}
/// The caller selects the pre-block or current overlay value. Only a missing key
/// means absent. A malformed native-owned record requires local recovery, and a
/// refused read retains its original cause through replay, ordering and execution.
fn pending_sealed_record(
    bytes: Option<&Vec<u8>>,
) -> Result<Option<PendingSealedTransactionCommitment>, ExecutionDeferred> {
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    norito::core::classify_decode_attempt(|| norito::decode_from_bytes(bytes))
        .map(Some)
        .map_err(|error| match error.into_local_refusal() {
            Ok(original) => original.into(),
            Err(error) => {
                crate::execution_attempt::crypto_public_key_decode_deferred(error.error())
                    .unwrap_or_else(|| {
                        ivm::error::ExecutionDeferral::LocalInvariantViolation.into()
                    })
            }
        })
}
fn sealed_state_encode_error(error: impl fmt::Display) -> TransactionRejectionReason {
    TransactionRejectionReason::Validation(ValidationFail::InternalError(format!(
        "sealed transaction commitment state encode failed: {error}"
    )))
}
fn validate_sealed_reveal_authentication(
    reveal: &SealedTransactionReveal,
    record: &PendingSealedTransactionCommitment,
    height: u64,
) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
    let rejected =
        |fail| ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(fail));
    if height < record.payload.reveal_after_height {
        return Err(rejected(ValidationFail::NotPermitted(format!(
            "sealed transaction reveal is too early: height {height}, reveal_after_height {}",
            record.payload.reveal_after_height
        ))));
    }
    if height > record.payload.reveal_deadline_height {
        return Err(rejected(ValidationFail::NotPermitted(format!(
            "sealed transaction reveal deadline {} passed at height {height}",
            record.payload.reveal_deadline_height
        ))));
    }
    let signed = reveal.signed_transaction();
    if signed.network_id() != Some(&record.payload.network_id) {
        return Err(rejected(ValidationFail::NotPermitted(format!(
            "sealed transaction network mismatch: commitment network {} reveal domain {:?}",
            record.payload.network_id,
            signed.domain()
        ))));
    }
    if signed.authority() != &record.payload.authority {
        return Err(rejected(ValidationFail::NotPermitted(
            "sealed transaction reveal authority does not match commitment authority".into(),
        )));
    }
    // Recomputing the commitment encodes the signed transaction under the caller's
    // encode-work scope: this node's refusal defers, and only a transaction with no canonical
    // encoding is refused (`specs/account_id_commitment.md` section 9.4, B5).
    let expected = try_compute_sealed_transaction_commitment(
        &record.payload.network_id,
        signed,
        reveal.salt,
        record.payload.reveal_deadline_height,
    )
    .map_err(|refusal| match encode_refusal_deferral(refusal) {
        Some(deferral) => ExecutionAttemptError::Deferred(deferral.into()),
        None => rejected(ValidationFail::NotPermitted(
            "sealed transaction reveal has no canonical encoding".into(),
        )),
    })?;
    if expected != record.payload.commitment || expected != reveal.commitment {
        return Err(rejected(ValidationFail::NotPermitted(
            "sealed transaction reveal does not match commitment".into(),
        )));
    }
    Ok(())
}
fn sealed_commitment_key_malformed(error: &dyn core::fmt::Display) -> AcceptTransactionFail {
    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
        reason: format!("sealed commitment authority key is malformed: {error}"),
    })
}
/// A sealed commitment's stateless checks before its authority key is decoded, in the order of
/// `specs/account_id_commitment.md` section 5.6: the network, the deadline order, the key's
/// class, structure and binding, the algorithm policy and the implementation. Gossip runs them
/// before it hashes the commitment (section 9.4, D3); stateless validation continues with the
/// key decode and the signature ([`validate_sealed_commitment_stateless`]).
fn sealed_commitment_checks_before_decode(
    commitment: &SignedSealedTransactionCommitment,
    expected_network_id: &NetworkId,
    admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
) -> Result<(), AcceptTransactionFail> {
    let payload = commitment.payload();
    if &payload.network_id != expected_network_id {
        return Err(AcceptTransactionFail::TransactionDomainMismatch(Mismatch {
            expected: TransactionDomain::Network(*expected_network_id),
            actual: TransactionDomain::Network(payload.network_id),
        }));
    }
    if payload.reveal_deadline_height < payload.reveal_after_height {
        return Err(AcceptTransactionFail::TransactionLimit(
            TransactionLimitError {
                reason: "sealed transaction reveal deadline precedes reveal start".into(),
            },
        ));
    }
    let admitted = |algorithm: iroha_crypto::Algorithm| -> Result<iroha_crypto::Algorithm, AcceptTransactionFail> {
        if !admission_policy.allows(algorithm) {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "sealed commitment signing algorithm {algorithm} is not permitted by the committed crypto admission policy"
                    ),
                },
            ));
        }
        Ok(algorithm)
    };
    let malformed = sealed_commitment_key_malformed;
    // The authority key is read through its section 6.2 accessor, which checks the class, the
    // key's structure and its binding before any decoding (`specs/account_id_commitment.md`
    // section 5.6).
    match commitment.authority_key() {
        Ok(witness) => {
            let iroha_data_model::account::AuthorityWitnessRef::Single { algorithm, .. } = witness
            else {
                // `authority_key` returns a single-key view only.
                return Err(AcceptTransactionFail::TransactionLimit(
                    TransactionLimitError {
                        reason: "sealed commitment carrier does not support multisig signatures"
                            .into(),
                    },
                ));
            };
            admitted(algorithm)?
                .require_implementation(iroha_crypto::CryptoOperation::VerifySignature)
                .map_err(AcceptTransactionFail::CryptoImplementationUnavailable)?;
            Ok(())
        }
        // The class refuses a multisig or protocol authority before any member is read: this
        // carrier contains a single signature and grants no multisig threshold authority.
        Err(iroha_data_model::account::SignerKeyError::NotSingleKey(class)) => {
            let error = match class {
                iroha_data_model::account::AccountClass::Protocol => {
                    TransactionSignatureError::ProtocolAuthority
                }
                _ => TransactionSignatureError::UnsupportedMultisigAuthority,
            };
            Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!("sealed commitment carrier refuses its authority: {error}"),
                },
            ))
        }
        Err(error @ iroha_data_model::account::SignerKeyError::MalformedKey) => {
            Err(malformed(&error))
        }
        // A multisig witness or another account's key fails binding before algorithm admission.
        Err(iroha_data_model::account::SignerKeyError::KeyMismatch) => Err(
            AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                reason: TransactionSignatureError::AuthorityWitnessMismatch.to_string(),
            }),
        ),
    }
}
pub(crate) fn validate_sealed_commitment_stateless(
    commitment: &SignedSealedTransactionCommitment,
    expected_network_id: &NetworkId,
    _limits: TransactionParameters,
    admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
) -> Result<(), AcceptTransactionFail> {
    sealed_commitment_checks_before_decode(commitment, expected_network_id, admission_policy)?;
    let refused = |error: &TransactionSignatureError| {
        AcceptTransactionFail::TransactionLimit(TransactionLimitError {
            reason: format!("sealed transaction commitment signature verification failed: {error}"),
        })
    };
    // The verifier decodes the carried key once, after the policy check above.
    commitment.verify_signature().map_err(|err| match err {
        TransactionSignatureError::MalformedAuthorityWitness(detail) => {
            sealed_commitment_key_malformed(&detail)
        }
        TransactionSignatureError::UnsupportedImplementation(original) => {
            AcceptTransactionFail::CryptoImplementationUnavailable(original)
        }
        // This node's refusal to encode the signed payload defers; only a payload with no
        // canonical encoding is refused (`specs/account_id_commitment.md` section 9.4, B5).
        TransactionSignatureError::MessageUnencoded(refusal) => encode_refusal_deferral(refusal)
            .map_or_else(|| refused(&err), AcceptTransactionFail::MessageUnencoded),
        error => refused(&error),
    })
}
/// A sealed commitment's checks before its key is decoded
/// ([`sealed_commitment_checks_before_decode`]), for the lane merge, which runs them before it
/// identifies a merged commitment (`specs/account_id_commitment.md` section 9.4, D2).
pub(crate) fn sealed_commitment_checks_before_identity(
    commitment: &SignedSealedTransactionCommitment,
    expected_network_id: &NetworkId,
    admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
) -> Result<(), AcceptTransactionFail> {
    sealed_commitment_checks_before_decode(commitment, expected_network_id, admission_policy)
        .map(drop)
}
pub(crate) fn sealed_reveal_execution_key(
    state_block: &StateBlock<'_>,
    reveal: &SealedTransactionReveal,
) -> Result<(u64, iroha_crypto::Hash, u64), ExecutionDeferred> {
    let key = sealed_commitment_state_key(&reveal.commitment);
    let Some(record) = pending_sealed_record(state_block.world.smart_contract_state.get(&key))?
    else {
        return Ok((u64::MAX, reveal.commitment, u64::MAX));
    };
    Ok((record.commit_height, reveal.commitment, record.commit_index))
}
/// Complete every pending read before changing the World. Even an unrelated
/// block must defer when its post-execution expiry set cannot be established.
pub(crate) fn prune_expired_sealed_commitments(
    state_block: &mut StateBlock<'_>,
) -> Result<usize, ExecutionDeferred> {
    let height = state_block._curr_block.height().get();
    let mut expired = Vec::new();
    for (key, bytes) in state_block.world.smart_contract_state.iter() {
        if key.as_ref().starts_with(SEALED_TRANSACTION_STATE_PREFIX)
            && let Some(record) = pending_sealed_record(Some(bytes))?
            && height > record.payload.reveal_deadline_height
        {
            expired
                .try_reserve(1)
                .map_err(|_| ivm::error::ExecutionDeferral::AllocationUnavailable)?;
            expired.push(key.clone());
        }
    }
    let count = expired.len();
    for key in expired {
        state_block.world.smart_contract_state.remove(key);
    }
    Ok(count)
}
macro_rules! metadata_names {
    ($($name:ident => $value:expr),+ $(,)?) => {
        $(
            static $name: LazyLock<iroha_model_base::name::Name> = LazyLock::new(|| {
                iroha_model_base::name::Name::from_str($value)
                    .expect("valid static metadata name")
            });
        )+
    };
}
metadata_names! {
    FRAUD_ASSESSMENT_BAND_NAME => "fraud_assessment_band",
    FRAUD_ASSESSMENT_SCORE_NAME => "fraud_assessment_score_bps",
    FRAUD_ASSESSMENT_TENANT_NAME => "fraud_assessment_tenant",
    FRAUD_ASSESSMENT_LATENCY_NAME => "fraud_assessment_latency_ms",
    FRAUD_ASSESSMENT_ENVELOPE_NAME => "fraud_assessment_envelope",
    FRAUD_ASSESSMENT_DIGEST_NAME => "fraud_assessment_digest",
    CONTRACT_MANIFEST_METADATA_NAME => MANIFEST_METADATA_KEY,
    GOV_CONTRACT_ADDRESS_METADATA_KEY => "gov_contract_address",
    GOV_APPROVERS_METADATA_KEY => "gov_manifest_approvers",
    CONTRACT_ADDRESS_METADATA_KEY => "contract_address",
    HEARTBEAT_METADATA_NAME => "sumeragi_heartbeat",
}
pub(crate) const ED25519_SIGNATURE_LENGTH: usize = 64;
const MULTISIG_DIRECT_SIGN_REJECTION: &str =
    "multisig accounts must use the multisig propose/approve flow; direct signatures are rejected";
const CONTRACT_SUBJECT_DIRECT_SIGN_REJECTION: &str =
    "deployed contract subjects cannot originate signed transactions directly";
/// Prefix used in transaction-limit rejection reasons when the signature cap is exceeded.
pub const SIGNATURE_LIMIT_REASON_PREFIX: &str = "Too many signatures in payload";
/// What step S does with a transaction's signature. Every variant is consumed only after
/// the pre-signature checks of the same admission passed (`PreSignatureChecked`).
#[derive(Clone, Debug)]
pub(crate) enum SignatureCheck {
    /// Verify it.
    Verify,
    /// A block verifier established step S for the exact signed envelope.
    Verified(crate::block::valid::VerifiedSignature),
    /// Core's batch established this equation; honoured only if it is the transaction's own
    /// ([`Ed25519EquationReceipt`]).
    Ed25519Receipt(Ed25519EquationReceipt),
    /// The original failure of this transaction's own signature check.
    Failed(TransactionSignatureError),
}
#[cfg(feature = "telemetry")]
#[allow(clippy::module_name_repetitions)]
use iroha_model_base::metadata::Metadata as TelemetryMetadata;
#[cfg(feature = "telemetry")]
#[allow(clippy::module_name_repetitions)]
use iroha_model_base::name::Name as TelemetryName;
/// `AcceptedTransaction` — a transaction accepted by Iroha peer.
#[derive(Debug)]
pub struct AcceptedTransaction<'tx> {
    entrypoint: Cow<'tx, TransactionEntrypoint>,
    validation_time: Option<Duration>,
    entrypoint_hash: OnceLock<HashOf<TransactionEntrypoint>>,
    encoded_len: OnceLock<usize>,
    entrypoint_bytes: OnceLock<Arc<Vec<u8>>>,
    signed_bytes: OnceLock<Option<Arc<Vec<u8>>>>,
    payload_hash:
        OnceLock<Option<HashOf<iroha_data_model::transaction::signed::TransactionPayload>>>,
    single_ed25519_key: OnceLock<Option<iroha_crypto::Ed25519ParsedPublicKey>>,
}
impl Clone for AcceptedTransaction<'_> {
    fn clone(&self) -> Self {
        Self {
            // A borrowed accepted source keeps its original owner and lifetime.
            // TODO: replace owned graph copies at their complete physical custody boundary.
            entrypoint: if cfg!(all(test, sumeragi_core_mutation = "HC135")) {
                Cow::Owned(self.entrypoint().clone())
            } else {
                self.entrypoint.clone()
            },
            validation_time: self.validation_time,
            entrypoint_hash: clone_once_lock(&self.entrypoint_hash),
            encoded_len: clone_once_lock(&self.encoded_len),
            entrypoint_bytes: clone_once_lock(&self.entrypoint_bytes),
            signed_bytes: clone_once_lock(&self.signed_bytes),
            payload_hash: clone_once_lock(&self.payload_hash),
            single_ed25519_key: clone_once_lock(&self.single_ed25519_key),
        }
    }
}
impl PartialEq for AcceptedTransaction<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.entrypoint() == other.entrypoint()
    }
}
impl Eq for AcceptedTransaction<'_> {}
fn clone_once_lock<T: Clone>(source: &OnceLock<T>) -> OnceLock<T> {
    let cloned = OnceLock::new();
    if let Some(value) = source.get() {
        let _ = cloned.set(value.clone());
    }
    cloned
}
/// Accepted transaction that has been verified to be absent from the blockchain.
///
/// This wrapper is constructed by checking an [`AcceptedTransaction`] against a state view and
/// guarantees that the transaction hash was not present in the ledger at the time of creation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTransaction<'tx>(AcceptedTransaction<'tx>);
/// Error returned when trying to mark an already committed transaction as pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransactionAlreadyCommitted;
impl fmt::Display for TransactionAlreadyCommitted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("transaction already committed")
    }
}
impl std::error::Error for TransactionAlreadyCommitted {}
/// Validation identity of the complete signed envelope, including its signature.
/// Canonical entrypoint identity alone cannot authorize signature-check reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct StatelessValidationCacheKey(HashOf<SignedTransaction>);
impl StatelessValidationCacheKey {
    pub(crate) fn new(transaction: &SignedTransaction) -> Self {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(transaction, |work| work.identity_hashes += 1);
        Self(HashOf::new(transaction))
    }
    #[cfg(test)]
    pub(crate) fn for_test(hash: HashOf<SignedTransaction>) -> Self {
        Self(hash)
    }
}
/// Reusable stateless metadata of one signed envelope (`specs/account_id_commitment.md`
/// section 5.3, "Preparation follows L and A").
///
/// Preparation makes only the framing step L reads: the exact framed length, a count, and the
/// byte caches a caller already holds. The identities (envelope, intent and payload hashes)
/// and the metadata nesting depths are derived on first use, and every ingress reads them only
/// after the pre-signature checks (the envelope checks, L, W1 to W4 with the bundle checks, and
/// A) have passed for the envelope, so an over-limit or policy-denied input costs no identity
/// hash, metadata parse or evidence lookup.
///
/// Metadata is held by exactly one owner per candidate ([`DecodedVersionedSignedTransaction`],
/// [`PreparedSigned`], [`PreparedGossipEntrypoint`]), and its identities, depths and key are
/// read only through that owner or the [`PreSignatureChecked`] proof made from the owner's
/// [`Candidate`] (`specs/account_id_commitment.md` section 9.4, D1). Outside this module it can
/// be neither built nor paired with a transaction.
#[derive(Debug, Clone)]
pub(crate) struct PreparedTransactionMetadata {
    /// Exact framed Norito length of the signed transaction (step L).
    pub(crate) encoded_len: usize,
    /// Canonical signed transaction bytes when a caller has already materialized them.
    pub(crate) signed_bytes: Option<Arc<Vec<u8>>>,
    /// Canonical external entrypoint bytes when a caller already holds them.
    pub(crate) entrypoint_bytes: Option<Arc<Vec<u8>>>,
    /// The single Ed25519 key, decoded only after the pre-signature checks.
    single_ed25519_key: PreparedEd25519Key,
    /// The envelope's identities, derived on first use.
    identities: OnceLock<PreparedIdentities>,
    /// Completed metadata depths, in canonical order. A local refusal leaves this empty.
    metadata_depths: OnceLock<Vec<(String, usize)>>,
}
/// The identities of one signed envelope, derived once after its pre-signature checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PreparedIdentities {
    /// Canonical signed transaction hash.
    pub(crate) signed_hash: HashOf<SignedTransaction>,
    /// Exact envelope identity used only for reusable stateless validation.
    pub(crate) stateless_cache_key: StatelessValidationCacheKey,
    /// Canonical entrypoint hash used by block Merkle roots.
    pub(crate) entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Hash of the signed payload, used as the Ed25519 verification message.
    pub(crate) payload_hash: HashOf<iroha_data_model::transaction::signed::TransactionPayload>,
}
impl PreparedIdentities {
    /// Derive the identities of `tx`. Without Norito accounting the envelope digest, the signing
    /// message and the intent identity come from one payload serialization, each equal to its
    /// independent derivation, which a metered caller retains. Installing the intent identity
    /// initializes the memo exactly as reading the intent hash does.
    fn derive(tx: &SignedTransaction) -> Self {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(tx, |work| work.identity_hashes += 1);
        if !norito::core::decode_limits_active()
            && !norito::core::encode_work_accounting_active()
            && let Ok(identities) = tx.canonical_identities()
        {
            let entrypoint_hash = identities.entrypoint.hash();
            identities.entrypoint.install();
            return Self::from_entrypoint_hash(
                entrypoint_hash,
                identities.payload_hash,
                StatelessValidationCacheKey(identities.envelope_hash),
            );
        }
        Self::from_entrypoint_hash(
            tx.hash_as_entrypoint(),
            HashOf::new(tx.payload()),
            StatelessValidationCacheKey::new(tx),
        )
    }
    fn from_entrypoint_hash(
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        payload_hash: HashOf<iroha_data_model::transaction::signed::TransactionPayload>,
        stateless_cache_key: StatelessValidationCacheKey,
    ) -> Self {
        Self {
            signed_hash: HashOf::from_untyped_unchecked(iroha_crypto::Hash::from(entrypoint_hash)),
            stateless_cache_key,
            entrypoint_hash,
            payload_hash,
        }
    }
}
/// The single Ed25519 key of a prepared envelope, decoded at most once and never before the
/// pre-signature checks (`specs/account_id_commitment.md` section 5.3): the only way to decode
/// it is [`Self::get`], which takes the [`PreSignatureChecked`] proof that only
/// [`AcceptedTransaction::pre_signature_checks`] and the genesis checks make. Preparation,
/// decoding and an over-limit or policy-denied input therefore never decompress the point.
#[derive(Clone, Debug, Default)]
pub(crate) struct PreparedEd25519Key(OnceLock<Option<iroha_crypto::Ed25519ParsedPublicKey>>);
impl PreparedEd25519Key {
    /// A key that an earlier owner of the same exact envelope decoded after its own checks (a
    /// node-local evidence record, `signature_evidence`).
    pub(crate) fn decoded(key: iroha_crypto::Ed25519ParsedPublicKey) -> Self {
        let cell = OnceLock::new();
        let _ = cell.set(Some(key));
        Self(cell)
    }
    /// The key of the envelope `checked` was made for, decoded on first use. `None` unless the
    /// bound witness is a single Ed25519 key and the signature has the Ed25519 length. Only
    /// [`PreSignatureChecked::single_ed25519_key`] calls it, on the key cell of the proof's own
    /// metadata.
    ///
    /// A retained key is returned only if its bytes are the bound witness key of `checked`'s
    /// transaction; a key retained for another envelope is never used for this one, whose own
    /// key is then decoded and not retained (review round 2, F3).
    fn get(
        &self,
        checked: &PreSignatureChecked<'_>,
    ) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        let retained = *self
            .0
            .get_or_init(|| AcceptedTransaction::decode_single_ed25519_key(checked));
        match (retained, checked.keys()) {
            (
                Some(key),
                iroha_data_model::transaction::AuthorizingKeys::Single {
                    algorithm: iroha_crypto::Algorithm::Ed25519,
                    key: bound,
                },
            ) if key.as_bytes().as_slice() == *bound => Some(key),
            (Some(_), _) => AcceptedTransaction::decode_single_ed25519_key(checked),
            (None, _) => None,
        }
    }
    /// The key if an earlier step decoded it. Never decodes.
    pub(crate) fn decoded_key(&self) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        self.0.get().copied().flatten()
    }
}
/// One candidate of the checks before step S (`specs/account_id_commitment.md` section 9.4,
/// D1): a signed transaction and, when its owner holds them, the prepared metadata of exactly
/// that envelope.
///
/// Only the owners in this module pair a transaction with metadata
/// ([`DecodedVersionedSignedTransaction`], [`PreparedSigned`], [`PreparedGossipEntrypoint`],
/// [`BlockInputsChecked`]), so step L reads the length, and step S the message, of the
/// candidate that owns them. A bare candidate carries no metadata: step L counts its frame and
/// nothing derived from it is retained.
#[derive(Clone, Copy)]
pub(crate) struct Candidate<'a> {
    tx: &'a SignedTransaction,
    prepared: Option<&'a PreparedTransactionMetadata>,
}
impl<'a> Candidate<'a> {
    /// A candidate without prepared metadata.
    pub(crate) fn bare(tx: &'a SignedTransaction) -> Self {
        Self { tx, prepared: None }
    }
    /// The candidate of an owner: `prepared` is the metadata of exactly `tx`. Private to this
    /// module, so no caller can pair one envelope with another's metadata.
    fn owned(tx: &'a SignedTransaction, prepared: &'a PreparedTransactionMetadata) -> Self {
        Self {
            tx,
            prepared: Some(prepared),
        }
    }
}
/// Lookup key for the exact replay of one expired detached transfer (section 5.3 of
/// `specs/account_id_commitment.md`). This borrows the checked transaction and exposes
/// only its intent. A matching intent says nothing about the submitted signature.
#[must_use]
pub struct ReplayLookupIdentity<'tx>(
    iroha_data_model::transaction::signed::PreparedEntrypointIdentity<'tx>,
);
impl ReplayLookupIdentity<'_> {
    /// The original intent, in the same domain as [`SignedTransaction::hash`].
    #[must_use]
    pub fn intent_hash(&self) -> HashOf<SignedTransaction> {
        HashOf::from_untyped_unchecked(Hash::from(self.0.hash()))
    }
}
/// Proof that every check before step S passed for one candidate, with the keys its bound
/// witness authorizes (`specs/account_id_commitment.md` section 5.3).
///
/// Only [`AcceptedTransaction::pre_signature_checks`] makes one, from a [`Candidate`], so no
/// prepared key is decoded, no identity derived and no batch verdict formed or honoured before
/// the envelope, L, W and A checks of that candidate have passed. The proof holds the candidate
/// it was produced for, and it is the only reader of that candidate's identities, metadata
/// depths and key ([`Self::identities`], [`Self::metadata_depths`],
/// [`Self::single_ed25519_key`]): no proof unlocks another candidate's metadata (section 9.4,
/// D1).
pub(crate) struct PreSignatureChecked<'a> {
    tx: &'a SignedTransaction,
    keys: iroha_data_model::transaction::AuthorizingKeys<'a>,
    prepared: Option<&'a PreparedTransactionMetadata>,
}
impl<'a> PreSignatureChecked<'a> {
    /// The keys the bound witness authorizes: the single key, or the members the bundle
    /// references.
    pub(crate) fn keys(&self) -> &iroha_data_model::transaction::AuthorizingKeys<'a> {
        &self.keys
    }
    /// The equation a checked transaction contributes to an ingress batch.
    pub(crate) fn batch_input(&self, now: Duration) -> Option<Ed25519BatchInput<'a>> {
        let public_key = self.single_ed25519_key()?;
        let identities = self.identities()?;
        Some(Ed25519BatchInput {
            message: identities.payload_hash.as_ref().as_slice(),
            signature: self.tx.signature().payload().payload(),
            public_key,
            ticket: Ed25519BatchTicket {
                envelope: identities.stateless_cache_key,
                now,
            },
        })
    }
    /// Whether the transaction takes the single-Ed25519 fast paths: a bound single Ed25519
    /// key and an Ed25519-length signature.
    pub(crate) fn is_single_ed25519(&self) -> bool {
        AcceptedTransaction::is_single_ed25519(self.tx, &self.keys)
    }
    /// The checked transaction.
    pub(crate) fn tx(&self) -> &'a SignedTransaction {
        self.tx
    }
    /// The identities of the checked candidate, derived from its own metadata on first use.
    /// `None` for a bare candidate, which has no metadata to retain them in.
    pub(crate) fn identities(&self) -> Option<&'a PreparedIdentities> {
        self.prepared
            .map(|prepared| prepared.identities_of(self.tx))
    }
    /// Bind a bare transfer receipt at step S. Only closed, repeatable instructions may
    /// restart the ordinary encoder after a partial scratch write. In-place framing
    /// backfills nested lengths and hashes the complete bare V1 envelope in one update,
    /// including the signature, bundle and witness. Metered scopes retain the original
    /// traversal and every miss leaves any refusal to the ordinary encoder.
    fn staged_receipt_envelope(&self, scratch: &mut [u8]) -> Option<StatelessValidationCacheKey> {
        if self.prepared.is_some() || !norito::core::unmetered_encode_root() {
            return None;
        }
        let Executable::Instructions(instructions) = self.tx.instructions() else {
            return None;
        };
        let [instruction] = instructions.as_ref() else {
            return None;
        };
        let concrete = instruction.as_any();
        if !concrete.is::<iroha_data_model::isi::TransferBox>()
            && !concrete.is::<iroha_data_model::asset::instructions::TransferAsset>()
        {
            return None;
        }
        let len = norito::codec::encode_adaptive_into_scratch(self.tx, scratch).ok()??;
        Some(StatelessValidationCacheKey(HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(&scratch[..len]),
        )))
    }
    /// The metadata nesting depths of the checked candidate, parsed into its own metadata on
    /// first use. `None` for a bare candidate.
    pub(crate) fn metadata_depths(
        &self,
    ) -> Option<Result<&'a [(String, usize)], AcceptTransactionFail>> {
        self.prepared.map(|prepared| prepared.depths_of(self.tx))
    }
    /// The checked candidate's single Ed25519 key, decoded only now: retained in its own
    /// metadata, or for a bare candidate decoded and not retained. `None` unless the bound
    /// witness is a single Ed25519 key and the signature has the Ed25519 length.
    pub(crate) fn single_ed25519_key(&self) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        match self.prepared {
            Some(prepared) => prepared.single_ed25519_key.get(self),
            None => AcceptedTransaction::decode_single_ed25519_key(self),
        }
    }
}
/// The pre-signature checks of one admission context and instant, as every batch precheck
/// applies them before a transaction joins its batch (`specs/account_id_commitment.md`
/// section 5.3, "Batch prechecks"): the block Ed25519 groups and BLS batch, gossip ingress and
/// Torii. With no committed policy nothing joins a batch, and ordinary admission reports the
/// missing policy.
#[derive(Clone, Copy)]
pub(crate) struct BatchGate<'p> {
    /// The network the transaction must belong to.
    pub(crate) expected_network_id: &'p NetworkId,
    /// The admitted clock drift.
    pub(crate) max_clock_drift: Duration,
    /// The committed transaction limits (step L).
    pub(crate) limits: TransactionParameters,
    /// The committed algorithm policy (step A).
    pub(crate) admission_policy:
        Option<&'p iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1>,
    /// The reference time the admission the batch serves uses.
    pub(crate) now: Duration,
}
impl BatchGate<'_> {
    /// The proof for `candidate` if it may join a batch. A refused transaction is left to its
    /// ordinary admission, which refuses it with the same error at the same instant.
    pub(crate) fn check<'a>(&self, candidate: Candidate<'a>) -> Option<PreSignatureChecked<'a>> {
        AcceptedTransaction::pre_signature_checks(
            candidate,
            self.expected_network_id,
            self.max_clock_drift,
            self.limits,
            self.admission_policy?,
            self.now,
        )
        .ok()
    }
}
/// Whether the caller runs inside an active Norito decode-limit or encode-work scope, whose
/// thread-local budget pool workers do not inherit (`specs/account_id_commitment.md` section
/// 9.4, D2).
fn norito_scope_active() -> bool {
    norito::core::decode_limits_active() || norito::core::encode_work_accounting_active()
}
/// The owner of one signed candidate and its prepared metadata (`specs/account_id_commitment.md`
/// section 9.4, D1), for block validation and the shared and queue preparation paths.
///
/// It borrows its transaction and holds metadata derived from exactly that transaction: framing
/// on construction, and identities, depths and key only after the candidate's checks before
/// step S, through the proof made from [`Self::candidate`]. A block input's identities are
/// read with the block's proof instead ([`Self::block_input_identities`]).
#[derive(Debug)]
pub(crate) struct PreparedSigned<'t> {
    tx: &'t SignedTransaction,
    metadata: PreparedTransactionMetadata,
}
impl<'t> PreparedSigned<'t> {
    /// Framing only: the counted framed length step L reads. Nothing is hashed or parsed.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn frame(tx: &'t SignedTransaction) -> Self {
        Self {
            tx,
            metadata: PreparedTransactionMetadata::framed(
                AcceptedTransaction::framed_encoded_len(tx),
                None,
                None,
            ),
        }
    }
    /// The owner of `tx` with the framed length `encoded_len` its block's gate counted.
    fn gated(tx: &'t SignedTransaction, encoded_len: usize) -> Self {
        Self {
            tx,
            metadata: PreparedTransactionMetadata::framed(encoded_len, None, None),
        }
    }
    /// The owner of `tx` with metadata a node-local evidence record holds for exactly this
    /// envelope (`signature_evidence`, after its digest comparison).
    fn with_metadata(tx: &'t SignedTransaction, metadata: PreparedTransactionMetadata) -> Self {
        Self { tx, metadata }
    }
    /// The owned transaction.
    pub(crate) fn tx(&self) -> &'t SignedTransaction {
        self.tx
    }
    /// The candidate of the checks before step S, carrying this owner's metadata.
    pub(crate) fn candidate(&self) -> Candidate<'_> {
        Candidate::owned(self.tx, &self.metadata)
    }
    /// The framed length step L measures.
    pub(crate) fn encoded_len(&self) -> usize {
        self.metadata.encoded_len
    }
    /// The identities of this block input, derived on first use, if `checked` covers it (it
    /// passed the block's gate, or genesis authenticated it). `None` for any other input, which
    /// is not hashed.
    pub(crate) fn block_input_identities(
        &self,
        checked: &BlockInputsChecked<'t>,
    ) -> Option<&PreparedIdentities> {
        checked
            .covers(self.tx)
            .then(|| self.metadata.identities_of(self.tx))
    }
    /// The identities if an earlier step derived them. Never derives.
    #[cfg(test)]
    pub(crate) fn derived_identities(&self) -> Option<PreparedIdentities> {
        self.metadata.derived_identities()
    }
}
#[cfg(test)]
impl PreparedSigned<'_> {
    /// The owned metadata, for tests that compare derivations.
    pub(crate) fn metadata_for_test(&self) -> &PreparedTransactionMetadata {
        &self.metadata
    }
}
/// Refusals in signed-input order on the original proposal, before lane expansion.
/// A refusal can only remove coverage. No permission to hash moves with the block.
#[derive(Debug, Default)]
pub(crate) struct HeldBlockInputs {
    refusals: Vec<(usize, AcceptTransactionFail)>,
    /// The equations started on the same inputs. Only evidence comes of them, so losing them
    /// anywhere on the way, as every refusal does, costs time and changes no verdict.
    equations: Option<crate::block::ahead::EarlyEquations>,
}

impl HeldBlockInputs {
    /// A nonempty set keeps the original proposal intact through lane validation.
    pub(crate) fn is_empty(&self) -> bool {
        self.refusals.is_empty()
    }

    /// The original signed prefix must still contain every refusal in this attempt.
    pub(crate) fn fits(&self, count: usize) -> bool {
        self.refusals.last().is_none_or(|(index, _)| *index < count)
    }

    /// Carry equations started on the inputs of this gate to their verdicts.
    pub(crate) fn with_equations(
        mut self,
        equations: Option<crate::block::ahead::EarlyEquations>,
    ) -> Self {
        self.equations = equations;
        self
    }

    /// Take the refusals of a later gate over the same proposal and keep its equations.
    pub(crate) fn regate(&mut self, later: BlockInputsChecked<'_>) {
        self.refusals = later.into_refusals().refusals;
    }
}

/// Proof that the block's gate ran the checks before step S (the envelope checks, L, W1 to W4
/// with the bundle checks, and A) over its signed inputs at the block's creation time, or that
/// the genesis authority authenticated them (`specs/account_id_commitment.md` section 9.4, D1
/// and D2).
///
/// It borrows the inputs it gated and is neither `Clone` nor `Copy`. Only [`Self::gate`], the
/// genesis constructor (which authenticates the borrowed block itself) and tests make one. An input that passed
/// is covered: block validation reads its identities only through its owner and this proof
/// ([`PreparedSigned::block_input_identities`] or [`Self::installed_alignment`]).
/// An input that did not pass is never hashed, and
/// its refusal is held until its own admission position ([`Self::take_refusal`]), so a check
/// that reads no input keeps its place before it.
#[derive(Debug)]
pub(crate) struct BlockInputsChecked<'b> {
    inputs: Vec<GatedInput<'b>>,
    /// Addresses of the covered inputs, ascending, for [`Self::covers`].
    covered: Vec<usize>,
    /// Equations a driver's earlier gate over the same proposal started.
    equations: Option<crate::block::ahead::EarlyEquations>,
}
/// One gated block input: the framed length step L measured if it passed, or its held refusal.
#[derive(Debug)]
struct GatedInput<'b> {
    tx: &'b SignedTransaction,
    verdict: Result<usize, Option<AcceptTransactionFail>>,
}
impl<'b> BlockInputsChecked<'b> {
    fn from_inputs(inputs: Vec<GatedInput<'b>>) -> Self {
        let mut covered: Vec<usize> = inputs
            .iter()
            .filter(|input| input.verdict.is_ok())
            .map(|input| core::ptr::from_ref(input.tx) as usize)
            .collect();
        covered.sort_unstable();
        Self {
            inputs,
            covered,
            equations: None,
        }
    }
    /// Take the equations started ahead for these inputs. Their proofs still match against
    /// each input's own key, message and signature.
    pub(crate) fn take_equations(&mut self) -> Option<crate::block::ahead::EarlyEquations> {
        self.equations.take()
    }
    /// Each passing verdict contributed exactly one address, without deduplication.
    /// Check completeness before any identity read, then check the exact owners
    /// while comparing. Even a mismatch is provisional until the last memo hits.
    pub(crate) fn installed_alignment(
        &self,
        entries: &[TransactionEntrypoint],
        rows: &[iroha_data_model::block::ExternalExecutionContext],
    ) -> Option<Result<(), usize>> {
        if self.covered.len() != self.inputs.len()
            || self.inputs.len() != entries.len()
            || rows.len() != entries.len()
        {
            return None;
        }
        let mut result = Ok(());
        for (index, ((input, entry), row)) in self.inputs.iter().zip(entries).zip(rows).enumerate()
        {
            if !matches!(entry, TransactionEntrypoint::External(tx) if std::ptr::eq(tx, input.tx)) {
                return None;
            }
            if input.tx.installed_entrypoint_hash()? != row.entrypoint_hash && result.is_ok() {
                result = Err(index);
            }
        }
        Some(result)
    }

    /// Run the checks before step S over `inputs`, in block order, at `now`, reading the
    /// framed length each one's step L measures.
    ///
    /// Without an active Norito scope the inputs are framed and checked on `pool` when one is
    /// given, under the caller's account address profile. Inside a decode-limit or encode-work
    /// scope they are checked on the caller's thread under its budget (D2). Only step L
    /// measures the frame, after the envelope and signature count checks. Keep its first
    /// result, including a local refusal, for the rest of this validation attempt.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn gate(
        inputs: Vec<&'b SignedTransaction>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
        pool: Option<&rayon::ThreadPool>,
    ) -> Self {
        use rayon::prelude::*;
        let check = |tx: &'b SignedTransaction| {
            Self::check_input(
                tx,
                expected_network_id,
                max_clock_drift,
                limits,
                admission_policy,
                now,
            )
        };
        let gated = match pool {
            Some(pool) if inputs.len() > 1 && !norito_scope_active() => {
                let profile = iroha_data_model::account::address::chain_discriminant();
                pool.install(|| {
                    inputs
                        .into_par_iter()
                        .map(|tx| {
                            let _profile =
                                iroha_data_model::account::address::ChainDiscriminantGuard::enter(
                                    profile,
                                );
                            check(tx)
                        })
                        .collect()
                })
            }
            _ => inputs.into_iter().map(check).collect(),
        };
        Self::from_inputs(gated)
    }

    /// The checks before step S for one input, keeping the framed length step L measured or
    /// the input's refusal.
    fn check_input(
        tx: &'b SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> GatedInput<'b> {
        let verdict = AcceptedTransaction::pre_signature_checks_with_len(
            Candidate::bare(tx),
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )
        .map(|(_, len)| len)
        .map_err(Some);
        GatedInput { tx, verdict }
    }

    /// Move only the original refusals across a consuming proposal handoff.
    pub(crate) fn into_refusals(self) -> HeldBlockInputs {
        HeldBlockInputs {
            refusals: self
                .inputs
                .into_iter()
                .enumerate()
                .filter_map(|(index, input)| {
                    input.verdict.err().flatten().map(|error| (index, error))
                })
                .collect(),
            equations: None,
        }
    }

    /// Run the gate without retrying any input already refused during this attempt.
    ///
    /// Return no proof if a held refusal cannot be placed at its original input index (an
    /// index past `inputs`, or one out of order). A held refusal is never lost: even a caller
    /// that omitted the prefix check ([`HeldBlockInputs::fits`]) must reject the handoff.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn gate_preserving(
        inputs: Vec<&'b SignedTransaction>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
        pool: Option<&rayon::ThreadPool>,
        held: HeldBlockInputs,
    ) -> Option<Self> {
        if held.is_empty() {
            let mut checked = Self::gate(
                inputs,
                expected_network_id,
                max_clock_drift,
                limits,
                admission_policy,
                now,
                pool,
            );
            checked.equations = held.equations;
            return Some(checked);
        }
        let mut held = held.refusals.into_iter().peekable();
        let gated = inputs
            .into_iter()
            .enumerate()
            .map(
                |(index, tx)| match held.next_if(|(position, _)| *position == index) {
                    Some((_, error)) => GatedInput {
                        tx,
                        verdict: Err(Some(error)),
                    },
                    None => Self::check_input(
                        tx,
                        expected_network_id,
                        max_clock_drift,
                        limits,
                        admission_policy,
                        now,
                    ),
                },
            )
            .collect();
        held.next().is_none().then(|| Self::from_inputs(gated))
    }
    /// Authenticate and borrow exactly the configured genesis authority's inputs.
    /// Genesis admits only external signed transactions.
    ///
    /// # Errors
    /// Returns the original genesis authentication refusal.
    pub(crate) fn genesis(
        block: &'b iroha_data_model::block::SignedBlock,
        genesis_account: &iroha_data_model::account::AccountId,
    ) -> Result<Self, crate::block::InvalidGenesisError> {
        crate::block::authenticate_genesis_block_intents(block, genesis_account)?;
        Ok(Self::from_inputs(
            block
                .external_transactions()
                .map(|tx| GatedInput {
                    tx,
                    verdict: tx
                        .canonical_frame_len()
                        .map_err(|error| Some(AcceptedTransaction::length_unmeasured(&error))),
                })
                .collect(),
        ))
    }
    /// A proof covering every input, for a test that validates prepared inputs without the
    /// block's gate.
    #[cfg(test)]
    pub(crate) fn for_test(inputs: Vec<&'b SignedTransaction>) -> Self {
        Self::from_inputs(
            inputs
                .into_iter()
                .map(|tx| GatedInput {
                    tx,
                    verdict: Ok(AcceptedTransaction::framed_encoded_len(tx)),
                })
                .collect(),
        )
    }
    /// Whether `tx` is a covered input: one of the borrowed inputs, by address, that passed.
    pub(crate) fn covers(&self, tx: &SignedTransaction) -> bool {
        self.covered
            .binary_search(&(core::ptr::from_ref(tx) as usize))
            .is_ok()
    }
    /// Whether every one of `inputs` is covered, so a check may read each one's identity.
    /// A proof made for another block's inputs covers none of them.
    pub(crate) fn covers_every<'i>(
        &self,
        inputs: impl IntoIterator<Item = &'i SignedTransaction>,
    ) -> bool {
        inputs.into_iter().all(|tx| self.covers(tx))
    }
    /// Check that the signed inputs and prepared owners still appear in the gated order.
    /// A held refusal has no owner. Even byte-identical inputs in another block are distinct.
    pub(crate) fn matches_inputs<'owner>(
        &self,
        inputs: &[&SignedTransaction],
        owners: impl ExactSizeIterator<Item = Option<&'owner SignedTransaction>>,
    ) -> bool {
        inputs.len() == self.inputs.len()
            && owners.len() == inputs.len()
            && self
                .inputs
                .iter()
                .zip(inputs)
                .zip(owners)
                .all(|((gated, &tx), owner)| {
                    core::ptr::eq(gated.tx, tx)
                        && match owner {
                            Some(signed) => gated.verdict.is_ok() && core::ptr::eq(tx, signed),
                            None => gated.verdict.is_err(),
                        }
                })
    }
    /// The number of gated inputs.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.inputs.len()
    }
    /// One owner per gated input, in block order: framed with the length the gate counted for
    /// a covered input, `None` for an input whose refusal is held.
    pub(crate) fn owners(&self) -> Vec<Option<PreparedSigned<'b>>> {
        self.inputs
            .iter()
            .map(|input| {
                input
                    .verdict
                    .as_ref()
                    .ok()
                    .map(|encoded_len| PreparedSigned::gated(input.tx, *encoded_len))
            })
            .collect()
    }
    /// Whether the input at `index`, in block order, is covered.
    #[cfg(test)]
    pub(crate) fn is_covered(&self, index: usize) -> bool {
        self.inputs
            .get(index)
            .is_some_and(|input| input.verdict.is_ok())
    }
    /// Take the held refusal of the input at `index`, in block order: its ordinary admission's
    /// refusal at the block's creation time. `None` for a covered input, or once taken.
    pub(crate) fn take_refusal(&mut self, index: usize) -> Option<AcceptTransactionFail> {
        self.inputs
            .get_mut(index)
            .and_then(|input| input.verdict.as_mut().err())
            .and_then(Option::take)
    }
}
/// Test probe of the work admission spends on the transactions of one watched authority
/// (`specs/account_id_commitment.md` section 5.3: the envelope checks and L precede every
/// witness walk; L and A precede every key decoding, proof-of-possession check and signature
/// equation; section 9.4, unit 1b: L and A precede every identity hash, metadata depth parse
/// and evidence lookup). Counts are kept per watched authority in one process-wide table, so
/// concurrently running tests do not disturb each other, and work on any thread counts,
/// including a blocking pool or rayon worker. Exported only to test builds
/// (`iroha-core-tests`), so a crate above Core can count the work of its real handlers; a
/// production build has neither the probe nor its counting.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub mod admission_work {
    use iroha_data_model::{account::AccountId, transaction::SignedTransaction};
    use std::{
        collections::BTreeMap,
        sync::{LazyLock, Mutex, PoisonError},
    };

    /// The work counted for one authority.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct Work {
        /// Steps W1 to W4 run by core.
        pub witness_walks: usize,
        /// Ed25519 point decompressions of a prepared key.
        pub key_parses: usize,
        /// BLS proof-of-possession checks.
        pub pop_checks: usize,
        /// Signatures put to an equation: individually, in a batch or for evidence.
        pub signature_checks: usize,
        /// Owned member lists allocated from a multisig bundle's referenced members.
        pub member_allocations: usize,
        /// BLS witness keys decoded into a `PublicKey`.
        pub bls_key_decodes: usize,
        /// Signatures copied by step A, which copies one only into a refusal.
        pub signature_copies: usize,
        /// Identity derivations of the envelope (envelope, intent and payload hashes), by
        /// preparation, block alignment or gossip.
        pub identity_hashes: usize,
        /// Metadata JSON depth parses.
        pub json_traversals: usize,
        /// Signature-evidence cache lookups.
        pub evidence_lookups: usize,
    }

    static WATCHED: LazyLock<Mutex<BTreeMap<AccountId, Work>>> = LazyLock::new(Mutex::default);

    /// Count one unit of work for `tx` if its authority is watched.
    pub(crate) fn note(tx: &SignedTransaction, count: fn(&mut Work)) {
        note_authority(tx.authority(), count);
    }

    /// Count one unit of work for an entrypoint of `authority` that is not itself a signed
    /// transaction, such as a sealed commitment, if `authority` is watched.
    pub(crate) fn note_authority(authority: &AccountId, count: fn(&mut Work)) {
        let mut watched = WATCHED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(work) = watched.get_mut(authority) {
            count(work);
        }
    }

    /// Watches one authority until dropped. Counting starts at zero when the watch is made;
    /// a test resets it by dropping the watch and making a new one. One watch per authority at
    /// a time: a second watch of the same authority restarts its count, and dropping either
    /// ends it, so each test signs with its own fresh key.
    pub struct Watch(AccountId);
    impl Watch {
        /// Start counting the work spent on transactions whose authority is `authority`.
        pub fn new(authority: &AccountId) -> Self {
            WATCHED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(authority.clone(), Work::default());
            Self(authority.clone())
        }
        /// The work counted so far.
        #[must_use]
        pub fn work(&self) -> Work {
            WATCHED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&self.0)
                .copied()
                .unwrap_or_default()
        }
    }
    impl Drop for Watch {
        fn drop(&mut self) {
            WATCHED
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&self.0);
        }
    }

    #[cfg(test)]
    static REFUSED_BATCH_KEYS: LazyLock<Mutex<Vec<[u8; 32]>>> = LazyLock::new(Mutex::default);

    /// Until dropped, every Ed25519 batch call with a member under this key fails as a local
    /// refusal does (a scratch allocation), although its equations hold. Keyed by public key,
    /// so it reaches worker threads and leaves concurrently running tests alone.
    #[cfg(test)]
    pub(crate) struct RefuseBatches([u8; 32]);
    #[cfg(test)]
    impl RefuseBatches {
        pub(crate) fn for_key(key: &iroha_crypto::Ed25519ParsedPublicKey) -> Self {
            let bytes = *key.as_bytes();
            REFUSED_BATCH_KEYS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(bytes);
            Self(bytes)
        }
    }
    #[cfg(test)]
    impl Drop for RefuseBatches {
        fn drop(&mut self) {
            let mut keys = REFUSED_BATCH_KEYS
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(position) = keys.iter().position(|key| *key == self.0) {
                keys.swap_remove(position);
            }
        }
    }
    /// Whether a batch over these keys is refused by [`RefuseBatches`].
    #[cfg(test)]
    pub(crate) fn batch_refused(keys: &[iroha_crypto::Ed25519ParsedPublicKey]) -> bool {
        let refused = REFUSED_BATCH_KEYS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        !refused.is_empty() && keys.iter().any(|key| refused.contains(key.as_bytes()))
    }
}
impl PreparedTransactionMetadata {
    /// Framing only: the length step L reads and the byte caches the caller holds. Nothing is
    /// hashed or parsed.
    fn framed(
        encoded_len: usize,
        signed_bytes: Option<Arc<Vec<u8>>>,
        entrypoint_bytes: Option<Arc<Vec<u8>>>,
    ) -> Self {
        Self {
            encoded_len,
            signed_bytes,
            entrypoint_bytes,
            single_ed25519_key: PreparedEd25519Key::default(),
            identities: OnceLock::new(),
            metadata_depths: OnceLock::new(),
        }
    }
    /// Metadata whose identities, depths and key an earlier owner of exactly this envelope
    /// derived after its own checks (a node-local evidence record, or a test fixture).
    fn with_derivation(
        identities: PreparedIdentities,
        encoded_len: usize,
        metadata_depths: Option<Vec<(String, usize)>>,
        single_ed25519_key: PreparedEd25519Key,
    ) -> Self {
        let metadata = Self {
            single_ed25519_key,
            ..Self::framed(encoded_len, None, None)
        };
        let _ = metadata.identities.set(identities);
        if let Some(depths) = metadata_depths {
            let _ = metadata.metadata_depths.set(depths);
        }
        metadata
    }
    /// The identities of `tx`, this metadata's envelope, derived on first use. Private to this
    /// module: callers read them through the owner or the proof that holds this metadata.
    fn identities_of(&self, tx: &SignedTransaction) -> &PreparedIdentities {
        self.identities
            .get_or_init(|| PreparedIdentities::derive(tx))
    }
    /// The identities if an earlier step derived them. Never derives.
    fn derived_identities(&self) -> Option<PreparedIdentities> {
        self.identities.get().copied()
    }
    /// The metadata nesting depths of `tx`, this metadata's envelope, parsed on first use, for
    /// an owner holding its decoded single Ed25519 key, which only the checks before step S
    /// decode ([`PreSignatureChecked::single_ed25519_key`]). `None` without that key.
    fn metadata_depths_with_decoded_key(
        &self,
        tx: &SignedTransaction,
    ) -> Option<Result<&[(String, usize)], AcceptTransactionFail>> {
        self.single_ed25519_key.decoded_key()?;
        Some(self.depths_of(tx))
    }
    fn depths_of(
        &self,
        tx: &SignedTransaction,
    ) -> Result<&[(String, usize)], AcceptTransactionFail> {
        if let Some(depths) = self.metadata_depths.get() {
            return Ok(depths);
        }
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(tx, |work| work.json_traversals += 1);
        let depths = prepare_metadata_depths(tx.metadata())?;
        Ok(self.metadata_depths.get_or_init(|| depths))
    }
}
#[cfg(test)]
impl PreparedTransactionMetadata {
    /// This metadata with the key a test reads from `tx` alone already decoded.
    pub(crate) fn with_decoded_key_for_test(mut self, tx: &SignedTransaction) -> Self {
        if let Some(key) = AcceptedTransaction::parsed_single_ed25519_key(tx) {
            self.single_ed25519_key = PreparedEd25519Key::decoded(key);
        }
        self
    }
    /// Require every derived identity, length, key and depth to equal `original`'s, both
    /// prepared for `tx`. The optional byte caches are not derived from the envelope and are
    /// compared by callers.
    pub(crate) fn assert_same_derivation(&self, original: &Self, tx: &SignedTransaction) {
        assert_eq!(
            self.identities_for_test(tx).stateless_cache_key,
            StatelessValidationCacheKey::new(tx)
        );
        assert_eq!(
            self.identities_for_test(tx),
            original.identities_for_test(tx)
        );
        assert_eq!(self.encoded_len, original.encoded_len);
        // The key is decoded lazily, after the pre-signature checks; two decoded keys agree.
        if let (Some(key), Some(original_key)) = (
            self.single_ed25519_key.decoded_key(),
            original.single_ed25519_key.decoded_key(),
        ) {
            assert_eq!(key, original_key);
        }
        // Depths are parsed on first use and cached only once a parse completes, so either
        // side may still be cold. Every cached side must equal an independent parse of
        // `tx`'s metadata. That parse fills neither cache: the assertion leaves both
        // preparations as it found them.
        let derived = prepare_metadata_depths(tx.metadata()).ok();
        for cached in [self.metadata_depths.get(), original.metadata_depths.get()]
            .into_iter()
            .flatten()
        {
            assert_eq!(Some(cached), derived.as_ref());
        }
    }
    /// The identities of `tx`, this metadata's envelope, derived on first use without a proof.
    pub(crate) fn identities_for_test(&self, tx: &SignedTransaction) -> &PreparedIdentities {
        self.identities
            .get_or_init(|| PreparedIdentities::derive(tx))
    }
    /// The key if an earlier step decoded it, for tests outside this module. Never decodes.
    pub(crate) fn decoded_key_for_test(&self) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        self.single_ed25519_key.decoded_key()
    }
}
/// Signed transaction decoded from a versioned Torii payload with reusable admission metadata.
///
/// This is public only so Torii can pass the decoded transaction across crate boundaries without
/// reframing it. It exposes framing only (`specs/account_id_commitment.md` section 9.4, D4); the
/// metadata is derived internally and cannot be supplied by callers.
#[doc(hidden)]
#[derive(Debug)]
pub struct DecodedVersionedSignedTransaction {
    tx: SignedTransaction,
    prepared: PreparedTransactionMetadata,
}
impl<'tx> CheckedTransaction<'tx> {
    /// Attempt to construct a [`CheckedTransaction`] by verifying the transaction hash against the provided state.
    ///
    /// # Errors
    ///
    /// Returns the original transaction and [`TransactionAlreadyCommitted`] when the hash is already present.
    #[allow(clippy::result_large_err)]
    pub fn new(
        tx: AcceptedTransaction<'tx>,
        state: &impl StateReadOnlyWithTransactions,
    ) -> Result<Self, (AcceptedTransaction<'tx>, TransactionAlreadyCommitted)> {
        if tx.has_committed_replay_identity(state) {
            return Err((tx, TransactionAlreadyCommitted));
        }
        Ok(Self(tx))
    }
    /// Construct a checked transaction fixture whose committed-hash validation is owned by the test.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new_unchecked(tx: AcceptedTransaction<'tx>) -> Self {
        Self(tx)
    }
    /// Borrow the underlying [`AcceptedTransaction`].
    #[must_use]
    pub fn as_accepted(&self) -> &AcceptedTransaction<'tx> {
        &self.0
    }
    /// Consume the wrapper and return the inner [`AcceptedTransaction`].
    #[must_use]
    pub fn into_accepted(self) -> AcceptedTransaction<'tx> {
        self.0
    }
    /// Check whether the transaction is now recorded in the blockchain.
    #[must_use]
    pub fn is_in_blockchain(&self, state: &impl StateReadOnlyWithTransactions) -> bool {
        self.as_accepted().has_committed_replay_identity(state)
    }
}
impl<'tx> core::ops::Deref for CheckedTransaction<'tx> {
    type Target = AcceptedTransaction<'tx>;
    fn deref(&self) -> &Self::Target {
        self.as_accepted()
    }
}
impl<'tx> AsRef<AcceptedTransaction<'tx>> for CheckedTransaction<'tx> {
    fn as_ref(&self) -> &AcceptedTransaction<'tx> {
        self.as_accepted()
    }
}
impl<'tx> From<CheckedTransaction<'tx>> for AcceptedTransaction<'tx> {
    fn from(value: CheckedTransaction<'tx>) -> Self {
        value.into_accepted()
    }
}
fn json_value_depth(value: &norito::json::Value) -> usize {
    match value {
        norito::json::Value::Array(items) => {
            1 + items.iter().map(json_value_depth).max().unwrap_or(0)
        }
        norito::json::Value::Object(map) => {
            1 + map.values().map(json_value_depth).max().unwrap_or(0)
        }
        _ => 1,
    }
}
/// Interface and debug sections can run out of the caller's allowance. The
/// instruction scan currently only checks fixed-width words and reports traps.
fn ivm_admission_failure(error: ivm::VMError, operation: &str) -> AcceptTransactionFail {
    if let ivm::VMError::Deferred(ivm::error::VmDeferral::DecodeDeferred(original)) = error {
        return AcceptTransactionFail::MetadataDecode(original);
    }
    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
        reason: format!("Failed to {operation}: {error}"),
    })
}

/// Capture the parser's allocator or enclosing budget refusal before the observer retires.
/// Only a completed error can supply the diagnostic for a transaction limit verdict.
fn read_transaction_metadata<T>(
    read: impl FnOnce() -> Result<T, norito::Error>,
    invalid: impl FnOnce(norito::Error) -> String,
) -> Result<T, AcceptTransactionFail> {
    norito::core::classify_decode_attempt(read).map_err(|error| match error.into_local_refusal() {
        Ok(original) => AcceptTransactionFail::MetadataDecode(original),
        Err(completed) => AcceptTransactionFail::TransactionLimit(TransactionLimitError {
            reason: invalid(completed.into_error()),
        }),
    })
}
fn prepare_metadata_depths(
    metadata: &Metadata,
) -> Result<Vec<(String, usize)>, AcceptTransactionFail> {
    let entries = metadata.iter();
    let mut depths = Vec::with_capacity(entries.len());
    for (key, value) in entries {
        let parsed = read_transaction_metadata(
            || norito::json::parse_value(value.get()).map_err(norito::json::Error::into_core_error),
            |error| {
                let error = match error {
                    norito::Error::Json(error) => error,
                    other => norito::json::Error::from_decode_resource(other),
                };
                format!("Metadata `{key}` is not valid JSON: {error}")
            },
        )?;
        depths.push((key.to_string(), json_value_depth(&parsed)));
    }
    Ok(depths)
}
/// The metadata depth limit of the candidate `checked` was made for: its owner's depths, parsed
/// once into its metadata, or for a bare candidate a direct parse.
fn ensure_metadata_depth_with_prepared(
    checked: &PreSignatureChecked<'_>,
    max_depth: usize,
) -> Result<(), AcceptTransactionFail> {
    let direct;
    let depths = if let Some(depths) = checked.metadata_depths() {
        depths?
    } else {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(checked.tx, |work| work.json_traversals += 1);
        direct = prepare_metadata_depths(checked.tx.metadata())?;
        &direct
    };
    for (key, depth) in depths {
        if *depth > max_depth {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "Metadata `{key}` nesting depth {depth} exceeds limit {max_depth}"
                    ),
                },
            ));
        }
    }
    Ok(())
}
/// Verification failed of some signature due to following reason
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignatureVerificationFail {
    /// Signature which verification has failed
    pub signature: TransactionSignature,
    /// Stable rejection code associated with the failure.
    pub code: SignatureRejectionCode,
    /// Error which happened during verification, with its diagnostic; Torii returns it to the
    /// submitter.
    pub detail: String,
    /// The fixed text a committed execution rejection carries instead of `detail`, where the
    /// detail is a node-local diagnostic (a step W3 refusal, `specs/account_id_commitment.md`
    /// section 4).
    committed_detail: Option<&'static str>,
}
impl core::fmt::Display for SignatureVerificationFail {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "Failed to verify signatures ({}): {}",
            self.code.as_str(),
            self.detail,
        )
    }
}
impl std::error::Error for SignatureVerificationFail {}
/// Stable codes describing why signature verification was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureRejectionCode {
    /// The authority's class cannot sign this transaction: a protocol account
    /// (`specs/account_id_commitment.md` section 5.3, step W1), or a multisig controller where
    /// multisig signing is unsupported.
    UnsupportedAuthority,
    /// Signature algorithm is excluded by the original committed policy.
    AlgorithmNotPermitted,
    /// Signature failed to verify against the payload.
    InvalidSignature,
    /// Signature bytes are malformed or incomplete.
    MalformedSignature,
    /// Multisig signature bundle is missing.
    MissingSignatures,
    /// Multisig bundle references a signer outside the policy.
    UnknownSigner,
    /// Multisig bundle does not reach the configured threshold.
    InsufficientWeight,
    /// The authority witness has the wrong variant for the authority's class or does not bind
    /// the authority (`specs/account_id_commitment.md` section 5.3, steps W2 and W4).
    AuthorityWitnessMismatch,
}
impl SignatureRejectionCode {
    /// Stable machine-readable code string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedAuthority => "PRTRY:TX_UNSUPPORTED_AUTHORITY",
            Self::AlgorithmNotPermitted => "PRTRY:TX_SIGNATURE_ALGO_DENIED",
            Self::InvalidSignature => "PRTRY:TX_SIGNATURE_INVALID",
            Self::MalformedSignature => "PRTRY:TX_SIGNATURE_MALFORMED",
            Self::MissingSignatures => "PRTRY:TX_SIGNATURE_MISSING",
            Self::UnknownSigner => "PRTRY:TX_SIGNATURE_UNKNOWN_SIGNER",
            Self::InsufficientWeight => "PRTRY:TX_SIGNATURE_INSUFFICIENT",
            Self::AuthorityWitnessMismatch => "PRTRY:TX_AUTHORITY_WITNESS_MISMATCH",
        }
    }
    /// Human-readable summary for logs and envelopes.
    pub const fn summary(self) -> &'static str {
        match self {
            Self::UnsupportedAuthority => "authority type is not supported for transaction signing",
            Self::AlgorithmNotPermitted => {
                "signing algorithm is not permitted by the committed crypto admission policy"
            }
            Self::InvalidSignature => "signature verification failed",
            Self::MalformedSignature => "signature or key encoding is malformed",
            Self::MissingSignatures => "multisig signatures are missing",
            Self::UnknownSigner => "multisig contains a signature from an unknown member",
            Self::InsufficientWeight => "multisig signatures do not satisfy the threshold",
            Self::AuthorityWitnessMismatch => {
                "authority witness does not match the transaction authority"
            }
        }
    }
}
impl SignatureVerificationFail {
    /// Construct a new failure with the given code and detail string.
    pub fn new(
        signature: TransactionSignature,
        code: SignatureRejectionCode,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            signature,
            code,
            detail: detail.into(),
            committed_detail: None,
        }
    }
    /// Accessor for the rejection code.
    pub const fn code(&self) -> SignatureRejectionCode {
        self.code
    }
    /// The reason text of the committed execution rejection this refusal becomes: the detail,
    /// or a fixed text in place of a node-local diagnostic (step W3).
    #[must_use]
    pub fn committed_detail(&self) -> &str {
        self.committed_detail.unwrap_or(&self.detail)
    }
}
/// Error type for transaction from [`SignedTransaction`] to [`AcceptedTransaction`]
#[derive(Debug, displaydoc::Display, PartialEq, Eq, FromVariant, thiserror::Error)]
pub enum AcceptTransactionFail {
    /// Failure during limits check
    TransactionLimit(#[source] TransactionLimitError),
    /// This node could not finish decoding transaction or IVM metadata: {0}
    MetadataDecode(#[source] norito::core::DecodeLocalRefusal),
    /// Signed attachment schema violation: {0}
    SignedAttachments(#[source] SignedAttachmentErrorV1),
    /// Failure during signature verification
    SignatureVerification(#[source] SignatureVerificationFail),
    /// Required local cryptographic implementation unavailable: {0}
    CryptoImplementationUnavailable(#[source] iroha_crypto::UnsupportedImplementation),
    /// Transaction expired at `{expires_at_ms}` ms since Unix epoch (current time `{now_ms}` ms)
    TransactionExpired {
        /// Millisecond Unix timestamp at which the transaction's TTL elapsed.
        expires_at_ms: u128,
        /// Millisecond Unix timestamp observed during admission.
        now_ms: u128,
    },
    /// Network time service is unhealthy: {reason}
    NetworkTimeUnhealthy {
        /// Health snapshot summary for diagnostics.
        reason: String,
    },
    /// The genesis account can only sign transactions in the genesis block
    UnexpectedGenesisAccountSignature,
    /// Signed transaction domain does not match the admitted domain: {0}
    TransactionDomainMismatch(Mismatch<TransactionDomain>),
    /// This node could not finish counting the transaction's canonical length for step L ({0}); a local resource refusal, never a verdict on the transaction
    LengthUnmeasured(#[skip_from] ivm::error::ExecutionDeferral),
    /// This node could not encode a signed message to check its signature ({0}); a local resource refusal, never a verdict on the transaction
    MessageUnencoded(
        #[skip_from]
        #[skip_try_from]
        ivm::error::ExecutionDeferral,
    ),
    /// Transaction creation time `{creation_time_ms}` ms is in the future (admission time `{now_ms}` ms, maximum drift `{max_clock_drift_ms}` ms)
    TransactionInTheFuture {
        /// Signature-bound transaction creation time in Unix milliseconds.
        creation_time_ms: u128,
        /// Exact network-time snapshot used for this admission decision in Unix milliseconds.
        now_ms: u128,
        /// Configured maximum admitted future drift in milliseconds.
        max_clock_drift_ms: u128,
    },
}
impl AcceptTransactionFail {
    /// Borrow an original local codec refusal without treating it as an admission verdict.
    #[must_use]
    pub fn local_refusal(&self) -> Option<&norito::core::DecodeLocalRefusal> {
        match self {
            Self::MetadataDecode(original)
            | Self::SignedAttachments(SignedAttachmentErrorV1::LocalResource(original)) => {
                Some(original)
            }
            _ => None,
        }
    }

    /// Move the original unfinished admission cause to its local retry owner.
    ///
    /// # Errors
    /// Returns the entire unchanged admission failure when it is a completed verdict.
    pub fn into_execution_deferred(self) -> Result<ExecutionDeferred, Self> {
        match self {
            Self::MetadataDecode(original) => Ok(original.into()),
            Self::SignedAttachments(error) => error
                .into_local_refusal()
                .map(ExecutionDeferred::from)
                .map_err(Self::SignedAttachments),
            Self::CryptoImplementationUnavailable(original) => {
                Ok(ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(original).into())
            }
            Self::LengthUnmeasured(deferral) | Self::MessageUnencoded(deferral) => {
                Ok(deferral.into())
            }
            completed => Err(completed),
        }
    }
}
fn duration_since_epoch_with_fallback(result: Result<Duration, SystemTimeError>) -> Duration {
    match result {
        Ok(duration) => duration,
        Err(error) => {
            let skew = error.duration();
            warn!(
                clock_skew_ms = u64::try_from(skew.as_millis()).unwrap_or(u64::MAX),
                "local clock is before the Unix epoch; falling back to Duration::ZERO for admission"
            );
            Duration::ZERO
        }
    }
}
fn current_unix_time() -> Duration {
    unix_time_from_network_status(crate::time::now())
}
fn unix_time_from_network_status(status: crate::time::NetworkTimeStatus) -> Duration {
    duration_since_epoch_with_fallback(status.now.duration_since(SystemTime::UNIX_EPOCH))
}
fn capture_network_admission() -> (Duration, crate::time::NetworkTimeAdmissionSnapshot) {
    let snapshot = crate::time::admission_snapshot();
    (unix_time_from_network_status(snapshot.status), snapshot)
}
/// One admission instant: the network time and the NTS admission policy, captured together.
///
/// A batch precheck and the admission it serves judge a transaction at the same instant, so
/// the batch admits exactly the transactions whose admission reaches step S
/// (`specs/account_id_commitment.md` section 5.3, "Batch prechecks").
#[derive(Clone, Copy, Debug)]
pub struct AdmissionTime {
    now: Duration,
    nts: crate::time::NetworkTimeAdmissionSnapshot,
}
impl AdmissionTime {
    /// Capture the current admission instant.
    #[must_use]
    pub fn capture() -> Self {
        let (now, nts) = capture_network_admission();
        Self { now, nts }
    }
    /// The network time of this instant.
    pub(crate) fn now(&self) -> Duration {
        self.now
    }
    /// An instant at the given network time with the current NTS admission policy.
    #[cfg(test)]
    pub(crate) fn fixed_for_test(now: Duration) -> Self {
        Self {
            now,
            nts: crate::time::admission_snapshot(),
        }
    }
}
impl DecodedVersionedSignedTransaction {
    /// Decode a versioned signed transaction and keep its canonical signed frame for admission.
    ///
    /// # Errors
    ///
    /// Returns the same versioning and Norito decode errors as the signed transaction
    /// versioned decoder.
    pub fn decode_versioned(input: &[u8]) -> iroha_version::error::Result<Self> {
        let tx =
            <SignedTransaction as iroha_version::codec::DecodeVersioned>::decode_all_versioned(
                input,
            )?;
        // The exact V1 writer just verified the version byte and the complete
        // bare signed envelope, including every authorization proof.
        Ok(Self::from_verified_payload(tx, &input[1..])?)
    }

    fn from_verified_payload(
        tx: SignedTransaction,
        signed_payload: &[u8],
    ) -> Result<Self, norito::Error> {
        // The signed V1 layout has required length-prefixed fields even when
        // metadata and every optional authorization are empty.
        let signed_frame = norito::core::frame_bare_with_header_flags::<SignedTransaction>(
            signed_payload,
            norito::core::default_encode_flags(),
        )?;
        // Decode returns framing only (`specs/account_id_commitment.md` section 5.3,
        // "Preparation follows L and A"): the canonical signed frame, whose length step L
        // reads. The entrypoint frame, the identities and the metadata depths are derived after
        // the pre-signature checks.
        let prepared = PreparedTransactionMetadata::framed(
            signed_frame.len(),
            Some(Arc::new(signed_frame)),
            None,
        );
        Ok(Self { tx, prepared })
    }
    /// The candidate of the checks before step S: this decoded transaction with its own
    /// framing.
    fn candidate(&self) -> Candidate<'_> {
        Candidate::owned(&self.tx, &self.prepared)
    }
    /// Decode an owned versioned signed transaction and keep its canonical signed frame for
    /// admission.
    ///
    /// The verified V1 payload supplies the signed frame, whose length step L reads; the
    /// identities and metadata depths are derived only after the pre-signature checks.
    ///
    /// # Errors
    ///
    /// Returns the same versioning and Norito decode errors as the signed transaction
    /// versioned decoder.
    pub fn decode_versioned_owned(input: Vec<u8>) -> iroha_version::error::Result<Self> {
        let result = Self::decode_versioned(input.as_slice());
        // Owned transport bytes are released at this decode boundary.
        drop(input);
        result
    }
    /// Borrow the decoded signed transaction.
    #[must_use]
    pub fn signed(&self) -> &SignedTransaction {
        &self.tx
    }
    /// Borrow the decoded authority.
    #[must_use]
    pub fn authority(&self) -> &AccountId {
        self.tx.authority()
    }
    /// Return the prepared exact framed signed-transaction length, the count step L reads.
    /// A decoded transaction has no identity accessor: its hashes are read from the accepted
    /// transaction, after its checks (`specs/account_id_commitment.md` section 9.4, D4).
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        self.prepared.encoded_len
    }
    /// This transaction's entry in a deterministic Ed25519 batch formed at `at`: `Some` only
    /// if it passes every check before step S at `at` (`specs/account_id_commitment.md`
    /// section 5.3, "Batch prechecks") and its bound witness is a single Ed25519 key that
    /// decodes.
    ///
    /// The checks run first, so an over-limit or policy-denied input costs no key decoding and
    /// joins no batch. Every input of the batch, with or without an entry, is then admitted by
    /// [`Self::into_accepted_at`] at the same `at`. An input without an entry, and one in a
    /// failed chunk whose failing equation was another input's, takes
    /// [`Ed25519BatchVerdict::NotInBatch`]: it is refused, or its own signature verified, at
    /// the batch's instant exactly as in individual admission.
    #[must_use]
    pub fn single_ed25519_batch_parts(
        &self,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        at: &AdmissionTime,
    ) -> Option<Ed25519BatchInput<'_>> {
        let checked = AcceptedTransaction::pre_signature_checks(
            self.candidate(),
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            at.now,
        )
        .ok()?;
        checked.batch_input(at.now)
    }
    /// Validate and accept the decoded signed transaction on its own, at an instant captured
    /// now, verifying its signature. An input of a Torii batch is admitted by
    /// [`Self::into_accepted_at`] at the batch's instant instead.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    pub fn into_accepted(
        self,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<AcceptedTransaction<'static>, AcceptTransactionFail> {
        self.into_accepted_at(
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            AdmissionTime::capture(),
            Ed25519BatchVerdict::NotInBatch,
        )
    }
    /// Validate and accept the decoded signed transaction at the admission instant `at`, with
    /// the verdict an Ed25519 batch formed at `at` reached for it.
    ///
    /// Torii admits every input of a batch here at the batch's `at`, including one the batch
    /// did not verify ([`Ed25519BatchVerdict::NotInBatch`], whose signature step S verifies),
    /// so batch selection and admission judge clock drift, expiry and NTS health at one
    /// instant. A verdict is honoured only at step S, after every earlier check has passed
    /// again at `at`: an earlier refusal (an expired transaction, a malformed fee intent,
    /// step L, W or A) takes precedence over the verdict exactly as in individual admission
    /// (`specs/account_id_commitment.md` section 5.3). A verdict's [`Ed25519BatchTicket`] must
    /// have been made by [`Self::single_ed25519_batch_parts`] for this decoded transaction at
    /// `at`; any other ticket is refused at step S with [`ED25519_BATCH_TICKET_MISMATCH`] and
    /// never skips verification.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    pub fn into_accepted_at(
        self,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        at: AdmissionTime,
        verdict: Ed25519BatchVerdict,
    ) -> Result<AcceptedTransaction<'static>, AcceptTransactionFail> {
        let refused =
            |detail: String| SignatureCheck::Failed(TransactionSignatureError::CryptoError(detail));
        let signature_check = match verdict {
            Ed25519BatchVerdict::NotInBatch => SignatureCheck::Verify,
            // Step S compares the receipt's equation with this transaction's own.
            Ed25519BatchVerdict::Verified(receipt) if receipt.now == at.now => {
                SignatureCheck::Ed25519Receipt(receipt)
            }
            Ed25519BatchVerdict::Failed(ticket, detail) if ticket.binds(&self, &at) => {
                refused(detail)
            }
            Ed25519BatchVerdict::Verified(_) | Ed25519BatchVerdict::Failed(..) => {
                refused(ED25519_BATCH_TICKET_MISMATCH.to_owned())
            }
        };
        AcceptedTransaction::validate_with_now_and_signature_check(
            self.candidate(),
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            at.now,
            signature_check,
        )?;
        enforce_nts_health_for_time_sensitive(&self.tx, at.nts)?;
        Ok(
            AcceptedTransaction::from_external_with_prepared_metadata(self.tx, self.prepared)
                .with_validation_time(at.now),
        )
    }
}
/// Refusal detail of a Torii batch verdict made for another transaction, key, signature or
/// admission instant ([`Ed25519EquationReceipt`], [`Ed25519BatchTicket`]).
pub const ED25519_BATCH_TICKET_MISMATCH: &str =
    "the Ed25519 batch verdict was made for another transaction, key or admission instant";
/// One input of a deterministic Ed25519 batch, made only by
/// [`DecodedVersionedSignedTransaction::single_ed25519_batch_parts`] (Torii) or by
/// `PreSignatureChecked::batch_input` (gossip), after every check before step S passed at the
/// batch's instant: the message, signature and decoded key the batch verifies
/// ([`verify_ed25519_batch`]).
#[derive(Clone, Copy, Debug)]
pub struct Ed25519BatchInput<'a> {
    message: &'a [u8],
    signature: &'a [u8],
    public_key: iroha_crypto::Ed25519ParsedPublicKey,
    ticket: Ed25519BatchTicket,
}
/// What a failed batch verdict may claim about one transaction: its complete signed envelope
/// (payload, witness, signature and any bundle, by the envelope digest) and the instant its
/// checks before step S passed at. [`DecodedVersionedSignedTransaction::into_accepted_at`]
/// gives the batch's failure detail only to that envelope at that instant, and refuses any
/// other with [`ED25519_BATCH_TICKET_MISMATCH`].
#[derive(Clone, Copy, Debug)]
pub struct Ed25519BatchTicket {
    envelope: StatelessValidationCacheKey,
    now: Duration,
}
impl Ed25519BatchTicket {
    /// Whether this ticket was made for `decoded` at `at`. Only
    /// [`DecodedVersionedSignedTransaction::single_ed25519_batch_parts`] makes a ticket, after
    /// deriving the envelope identity of exactly that owner's metadata, so a ticket binds only
    /// an owner whose identity is derived and nothing is hashed here, before the checks.
    fn binds(&self, decoded: &DecodedVersionedSignedTransaction, at: &AdmissionTime) -> bool {
        self.now == at.now
            && decoded
                .prepared
                .derived_identities()
                .is_some_and(|identities| identities.stateless_cache_key == self.envelope)
    }
    /// A ticket for `decoded` at `at`, made without the checks before step S: the strongest
    /// failed claim a faulty caller could present, for tests.
    #[cfg(test)]
    pub(crate) fn claiming_for_test(
        decoded: &DecodedVersionedSignedTransaction,
        at: &AdmissionTime,
    ) -> Self {
        Self {
            envelope: decoded
                .prepared
                .identities_for_test(&decoded.tx)
                .stateless_cache_key,
            now: at.now,
        }
    }
}
/// Core's record that a batch equation it ran held for one message, key and signature, at the
/// instant the input's checks before step S passed (`specs/account_id_commitment.md` section
/// 5.3, step S).
///
/// Only [`verify_ed25519_batch`] makes one, from a chunk whose equation held, and no caller can
/// build or alter it. Step S honours it only for a transaction whose bound witness is that
/// single Ed25519 key, whose payload hash is that message and whose signature is that
/// signature, admitted at that instant ([`DecodedVersionedSignedTransaction::into_accepted_at`]);
/// for any other it refuses with [`ED25519_BATCH_TICKET_MISMATCH`] and runs no equation. A copy
/// proves nothing beyond the equation it names.
#[derive(Clone, Copy, Debug)]
pub struct Ed25519EquationReceipt {
    message: [u8; iroha_crypto::Hash::LENGTH],
    public_key: [u8; 32],
    signature: [u8; ED25519_SIGNATURE_LENGTH],
    now: Duration,
}
impl Ed25519EquationReceipt {
    /// Whether the equation this receipt names is the step S equation of the candidate
    /// `checked` was made for: its bound single Ed25519 key, its signature and the payload hash
    /// its owner's metadata holds. A receipt for one candidate never proves another's
    /// equation, and a bare candidate, which retains no payload hash, is never proved.
    fn proves(&self, checked: &PreSignatureChecked<'_>) -> bool {
        let iroha_data_model::transaction::AuthorizingKeys::Single {
            algorithm: iroha_crypto::Algorithm::Ed25519,
            key,
        } = checked.keys
        else {
            return false;
        };
        checked.identities().is_some_and(|identities| {
            identities.payload_hash.as_ref().as_slice() == self.message.as_slice()
        }) && key == self.public_key.as_slice()
            && checked.tx.signature().payload().payload() == self.signature.as_slice()
    }
    /// A receipt that claims a batch verified `decoded` under `key` at `at`, made without a
    /// batch: the strongest claim a faulty caller could present, for tests that pin what
    /// admission still refuses.
    #[cfg(test)]
    pub(crate) fn claiming_for_test(
        decoded: &DecodedVersionedSignedTransaction,
        key: &iroha_crypto::PublicKey,
        at: &AdmissionTime,
    ) -> Self {
        Self {
            message: decoded
                .prepared
                .identities_for_test(&decoded.tx)
                .payload_hash
                .as_ref()
                .as_slice()
                .try_into()
                .expect("a payload hash"),
            public_key: key.to_bytes().1.try_into().expect("an Ed25519 fixture key"),
            signature: decoded
                .tx
                .signature()
                .payload()
                .payload()
                .try_into()
                .expect("an Ed25519 signature"),
            now: at.now,
        }
    }
}
/// An ingress Ed25519 batch's verdict for one transaction ([`verify_ed25519_batch`]). Torii
/// consumes it through [`DecodedVersionedSignedTransaction::into_accepted_at`]; gossip turns it
/// into the step S input of that transaction's own admission.
#[derive(Debug)]
pub enum Ed25519BatchVerdict {
    /// No batch verified it: it had no batch input (refused at the batch's instant, no single
    /// Ed25519 key, an undecodable key), or it was in a failed chunk whose failing equation was
    /// another input's. Step S verifies its signature.
    NotInBatch,
    /// Core's batch equation for the input held.
    Verified(Ed25519EquationReceipt),
    /// The batch's equation for the ticket's input failed, with the failure's detail.
    Failed(Ed25519BatchTicket, String),
}
impl Ed25519BatchVerdict {
    /// Whether Core's batch verified the input.
    #[must_use]
    pub const fn is_verified(&self) -> bool {
        matches!(self, Self::Verified(_))
    }
    /// The detail of the input's own failed equation.
    #[must_use]
    pub fn failure_detail(&self) -> Option<&str> {
        match self {
            Self::Failed(_, detail) => Some(detail),
            Self::NotInBatch | Self::Verified(_) => None,
        }
    }
}
/// The bytes one deterministic batch position verifies: equal tuples share a position.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Ed25519Equation {
    message: [u8; iroha_crypto::Hash::LENGTH],
    signature: [u8; ED25519_SIGNATURE_LENGTH],
    public_key: [u8; 32],
}
/// Verify one ingress batch, from Torii or gossip: `inputs[i]` is input `i`'s
/// [`Ed25519BatchInput`] at the batch's instant, or `None` if it has no batch input. Returns
/// one verdict per input, in order, for that input's admission at the same instant.
///
/// Each distinct equation occupies one position in its deterministic chunk of `batch_cap`
/// positions; a repeated equation before that chunk fills shares its verdict. A chunk whose
/// equation holds gives each of its inputs an [`Ed25519EquationReceipt`]; in a failed chunk
/// every input at the first failing position takes the failure's detail and the others
/// [`Ed25519BatchVerdict::NotInBatch`]. A chunk that fails without an established failing
/// equation (a local refusal) gives every input [`Ed25519BatchVerdict::NotInBatch`]. With `state`, chunks run on the node's pipeline pool.
/// `issue` takes an input index and may return an independently established equation
/// ([`DecodedVersionedSignedTransaction::record_verified_ed25519`] for Torii,
/// `PreSignatureChecked::record_verified_gossip_ed25519` for gossip).
#[must_use]
pub fn verify_ed25519_batch(
    state: Option<&crate::state::State>,
    inputs: Vec<Option<Ed25519BatchInput<'_>>>,
    batch_cap: core::num::NonZeroUsize,
    issue: Option<&(dyn Fn(usize) -> Option<iroha_crypto::Ed25519EquationEvidence> + Sync)>,
) -> Vec<Ed25519BatchVerdict> {
    let mut verdicts: Vec<Ed25519BatchVerdict> = (0..inputs.len())
        .map(|_| Ed25519BatchVerdict::NotInBatch)
        .collect();
    let mut placed = Vec::with_capacity(inputs.len());
    let mut unique_inputs = Vec::new();
    let mut chunk_positions = std::collections::BTreeMap::<Ed25519Equation, usize>::new();
    let mut messages = Vec::new();
    let mut signatures = Vec::new();
    let mut public_keys = Vec::new();
    for (index, input) in inputs.into_iter().enumerate() {
        let Some(input) = input else {
            continue;
        };
        let (Ok(message), Ok(signature)) = (input.message.try_into(), input.signature.try_into())
        else {
            continue;
        };
        let equation = Ed25519Equation {
            message,
            signature,
            public_key: *input.public_key.as_bytes(),
        };
        let position = if let Some(&position) = chunk_positions.get(&equation) {
            position
        } else {
            let position = messages.len();
            unique_inputs.push(index);
            chunk_positions.insert(equation, position);
            messages.push(input.message);
            signatures.push(input.signature);
            public_keys.push(input.public_key);
            if chunk_positions.len() == batch_cap.get() {
                chunk_positions.clear();
            }
            position
        };
        placed.push((index, position, equation, input.ticket));
    }
    let issue_at_position = issue.map(|issue| {
        let unique_inputs = &unique_inputs;
        move |position: usize| issue(unique_inputs[position])
    });
    let issue_at_position = issue_at_position.as_ref().map(
        |issue| -> &(dyn Fn(usize) -> Option<iroha_crypto::Ed25519EquationEvidence> + Sync) {
            issue
        },
    );
    let results = crate::gossiper::verify_ingress_ed25519_batches(
        state,
        &messages,
        &signatures,
        &public_keys,
        batch_cap,
        issue_at_position,
    );
    for (index, position, equation, ticket) in placed {
        verdicts[index] = match &results[position / batch_cap.get()] {
            crate::gossiper::ChunkVerdict::Verified => {
                Ed25519BatchVerdict::Verified(Ed25519EquationReceipt {
                    message: equation.message,
                    public_key: equation.public_key,
                    signature: equation.signature,
                    now: ticket.now,
                })
            }
            crate::gossiper::ChunkVerdict::Failed(first_bad, detail)
                if position % batch_cap.get() == *first_bad =>
            {
                Ed25519BatchVerdict::Failed(ticket, detail.clone())
            }
            // The chunk failed at another input, or established no failing equation at all
            // (review round 3A, A1): this equation is unknown and is verified on its own.
            crate::gossiper::ChunkVerdict::Failed(..)
            | crate::gossiper::ChunkVerdict::Unverified => Ed25519BatchVerdict::NotInBatch,
        };
    }
    verdicts
}
fn reject_retired_heartbeat_metadata(tx: &SignedTransaction) -> Result<(), TransactionLimitError> {
    if tx.metadata().get(&*HEARTBEAT_METADATA_NAME).is_some() {
        return Err(TransactionLimitError {
            reason:
                "Transaction metadata `sumeragi_heartbeat` is retired in the first-release protocol"
                    .into(),
        });
    }
    Ok(())
}
fn is_time_sensitive_instruction(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    if let Some(iroha_data_model::isi::register::RegisterBox::Trigger(register)) =
        any.downcast_ref::<iroha_data_model::isi::register::RegisterBox>()
    {
        let trigger = &register.object;
        return is_time_sensitive_executable(trigger.action().executable());
    }
    if let Some(register) = any.downcast_ref::<
        iroha_data_model::isi::register::Register<iroha_data_model::trigger::Trigger>,
    >() {
        let trigger = &register.object;
        return is_time_sensitive_executable(trigger.action().executable());
    }
    is_time_sensitive_instruction_type(any.type_id())
}
fn is_time_sensitive_instruction_type(type_id: TypeId) -> bool {
    macro_rules! matches_any_type {
        ($($ty:ty),+ $(,)?) => {
            false $(|| type_id == TypeId::of::<$ty>())+
        };
    }
    matches_any_type!(
        iroha_data_model::isi::private_settlement::ActivatePrivateSettlementPoolV1,
        iroha_data_model::isi::private_settlement::ActivatePaddedPrivateSettlementPoolV1,
        iroha_data_model::isi::private_settlement::RotatePaddedPrivateSettlementPoolPolicyV1,
        iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1,
        iroha_data_model::isi::private_settlement::AbortAtomicPrivateSettlementV1,
        iroha_data_model::isi::private_settlement::FinalizeAtomicPrivateSettlementV1,
        iroha_data_model::isi::private_swap::RegisterPrivateSwapPoolV1,
        iroha_data_model::isi::private_swap::UpdatePrivateSwapPoolV1,
        iroha_data_model::isi::private_swap::RegisterPricedSettlementPrepareV1,
        iroha_data_model::isi::private_swap::RecordPricedSettlementCommitV1,
        iroha_data_model::isi::private_swap::ReleaseExpiredPricedSettlementV1,
        iroha_data_model::isi::oracle::RecordTwitterBinding,
        iroha_data_model::isi::social::ClaimTwitterFollowReward,
        iroha_data_model::isi::social::SendToTwitter,
        iroha_data_model::isi::repo::RepoInstructionBox,
        iroha_data_model::isi::bond::BondInstructionBox,
        iroha_data_model::isi::settlement::SettlementInstructionBox,
        iroha_data_model::isi::staking::ExitPublicLaneValidator,
        iroha_data_model::isi::staking::SchedulePublicLaneUnbond,
        iroha_data_model::isi::staking::FinalizePublicLaneUnbond,
        iroha_data_model::isi::ExecuteTrigger,
        iroha_data_model::isi::CustomInstruction,
        AttestRuntimeSupportV1,
        ContainRuntimeV1,
        iroha_data_model::isi::governance::ProposeDeployContract,
        iroha_data_model::isi::governance::ProposeContractLifecycleGovernance,
        iroha_data_model::isi::governance::ProposeContractEmergencyHold,
        iroha_data_model::isi::governance::ProposeGlobalDataTriggerPermissionGovernance,
        iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal,
        iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal,
        iroha_data_model::isi::governance::ProposeSccpRouteGovernance,
        iroha_data_model::isi::governance::ProposeSorafsProviderGovernance,
        iroha_data_model::isi::governance::ProposeValidationFeePolicy,
        iroha_data_model::isi::governance::ProposeValidationFeePayoutLifecycle,
        iroha_data_model::isi::governance::CastZkBallot,
        iroha_data_model::isi::governance::CastPlainBallot,
        iroha_data_model::isi::governance::UpdatePlainConviction,
        iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1,
        iroha_data_model::isi::governance::SubmitParliamentLifecycleTransitionV1,
        iroha_data_model::isi::ministry::SubmitAgendaProposal,
    )
}
fn is_time_sensitive_executable(executable: &Executable) -> bool {
    match executable {
        Executable::Instructions(instructions) => {
            instructions.iter().any(is_time_sensitive_instruction)
        }
        Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => true,
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => {
                is_time_sensitive_instruction(instruction)
            }
            ExecutableBatchItem::ContractCall(_) => true,
        }),
    }
}
fn format_nts_health_reason(status: &crate::time::NetworkTimeStatus) -> String {
    format!(
        "fallback={} samples_used={} peers_seen={} offset_ms={} confidence_ms={} min_samples_ok={} offset_ok={} confidence_ok={}",
        status.fallback,
        status.sample_count,
        status.peer_count,
        status.offset_ms,
        status.confidence_ms,
        status.health.min_samples_ok,
        status.health.offset_ok,
        status.health.confidence_ok
    )
}
fn enforce_time_sensitive_with_nts(
    tx: &SignedTransaction,
    status: crate::time::NetworkTimeStatus,
    mode: iroha_config::parameters::actual::NtsEnforcementMode,
) -> Result<(), AcceptTransactionFail> {
    if status.health.healthy {
        return Ok(());
    }
    match mode {
        iroha_config::parameters::actual::NtsEnforcementMode::Warn => {
            warn!(
                tx_hash = %tx.hash(),
                fallback = status.fallback,
                sample_count = status.sample_count,
                peer_count = status.peer_count,
                offset_ms = status.offset_ms,
                confidence_ms = status.confidence_ms,
                min_samples_ok = status.health.min_samples_ok,
                offset_ok = status.health.offset_ok,
                confidence_ok = status.health.confidence_ok,
                "NTS unhealthy during time-sensitive admission; allowing transaction"
            );
            Ok(())
        }
        iroha_config::parameters::actual::NtsEnforcementMode::Reject => {
            Err(AcceptTransactionFail::NetworkTimeUnhealthy {
                reason: format_nts_health_reason(&status),
            })
        }
    }
}
fn enforce_nts_health_for_time_sensitive(
    tx: &SignedTransaction,
    snapshot: crate::time::NetworkTimeAdmissionSnapshot,
) -> Result<(), AcceptTransactionFail> {
    if !is_time_sensitive_executable(tx.instructions()) {
        return Ok(());
    }
    enforce_time_sensitive_with_nts(tx, snapshot.status, snapshot.enforcement_mode)
}
fn enforce_nts_health_for_entrypoint(
    tx: &TransactionEntrypoint,
    snapshot: crate::time::NetworkTimeAdmissionSnapshot,
) -> Result<(), AcceptTransactionFail> {
    match tx {
        TransactionEntrypoint::External(signed) => {
            enforce_nts_health_for_time_sensitive(signed, snapshot)
        }
        TransactionEntrypoint::SealedReveal(reveal) => {
            enforce_nts_health_for_time_sensitive(reveal.signed_transaction(), snapshot)
        }
        // A ballot carries no creation time or TTL and cannot move the clock (design §3.4).
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            Ok(())
        }
    }
}
/// Whether an executor route consumes the attachments of this operation.
///
/// Registration of an instruction wire identifier does not establish support:
/// an attachment-backed action is admitted only when a route verifies its
/// statement and consumes its declared occurrences.
pub(crate) const fn attachment_operation_is_supported(operation: &ActionOperationV1) -> bool {
    match operation {
        // TODO(I.1): metadata preverification is advisory; no complete relation
        // consumes a transaction proof as authority for the declared effects.
        // TODO(M.2): the complete native STARK execution relation is absent;
        // the overlay verifier independently refuses this executable as well.
        // TODO(I.2, I.3): invocation custody and the direct PGC bootstrap bridge
        // exist, but contract/ABI invocation dispatch and complete native-action
        // consumption remain unfinished. Admit an exact native operation only
        // after its verified consumer and atomic State route are complete;
        // wire-ID registration or custody alone grants no execution authority.
        ActionOperationV1::TransactionProof
        | ActionOperationV1::IvmProvedExecution
        | ActionOperationV1::NativeInstruction(_) => false,
    }
}
/// Refuse the first declared action whose operation has no consuming route.
pub(crate) fn first_unsupported_attachment_operation(
    tx: &SignedTransaction,
) -> Option<SignedAttachmentErrorV1> {
    tx.attachments()?
        .actions()
        .iter()
        .find(|action| !attachment_operation_is_supported(&action.operation))
        .map(|action| SignedAttachmentErrorV1::UnsupportedOperation {
            action_index: action.action_index,
        })
}
/// Validate the ordered intent descriptor and the signed attachment occurrences.
///
/// Type, index, length and hash of every occurrence, the reference–occurrence
/// bijection, the closed operation rules, the invocation bindings, the wrapped
/// proof carriers and the statement bindings are checked by the shared
/// data-model predicate. Admission checks the aggregate occurrence byte budget
/// next, then requires an authoritative consuming executor route.
fn validate_signed_attachments(tx: &SignedTransaction) -> Result<(), AcceptTransactionFail> {
    tx.validate_signed_attachments_v1()?;
    Ok(())
}
impl<'tx> AcceptedTransaction<'tx> {
    fn from_entrypoint(entrypoint: Cow<'tx, TransactionEntrypoint>) -> Self {
        Self {
            entrypoint,
            validation_time: None,
            entrypoint_hash: OnceLock::new(),
            encoded_len: OnceLock::new(),
            entrypoint_bytes: OnceLock::new(),
            signed_bytes: OnceLock::new(),
            payload_hash: OnceLock::new(),
            single_ed25519_key: OnceLock::new(),
        }
    }
    fn with_validation_time(mut self, validation_time: Duration) -> Self {
        self.validation_time = Some(validation_time);
        self
    }
    /// Return the exact clock instant used for ingress envelope validation.
    #[must_use]
    pub(crate) fn validation_time(&self) -> Option<Duration> {
        self.validation_time
    }
    /// Return whether the ledger already commits this carrier or an authenticated replay alias.
    #[must_use]
    pub(crate) fn has_committed_replay_identity(
        &self,
        state: &impl StateReadOnlyWithTransactions,
    ) -> bool {
        state.has_entrypoint(self.hash_as_entrypoint()) || self.has_committed_replay_alias(state)
    }
    /// The second replay identity of this input: the signed execution inside a sealed
    /// reveal. Every other input is identified by its carrier hash alone.
    #[must_use]
    pub(crate) fn replay_alias(&self) -> Option<HashOf<TransactionEntrypoint>> {
        match self.entrypoint() {
            TransactionEntrypoint::SealedReveal(reveal) => {
                Some(reveal.signed_transaction().hash_as_entrypoint())
            }
            TransactionEntrypoint::External(_)
            | TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }
    /// The part of [`Self::has_committed_replay_identity`] that a lookup of the carrier hash
    /// does not answer.
    #[must_use]
    pub(crate) fn has_committed_replay_alias(
        &self,
        state: &impl StateReadOnlyWithTransactions,
    ) -> bool {
        self.replay_alias()
            .is_some_and(|signed| state.has_entrypoint(signed))
    }
    fn from_external_with_cached_bytes(
        tx: SignedTransaction,
        signed_bytes: Option<Arc<Vec<u8>>>,
    ) -> Self {
        let canonical_signed_bytes =
            Arc::new(norito::encode_canonical(&tx).expect("encode accepted signed transaction"));
        let signed_bytes = signed_bytes
            .filter(|bytes| bytes.as_slice() == canonical_signed_bytes.as_slice())
            .unwrap_or(canonical_signed_bytes);
        let entrypoint_hash = tx.hash_as_entrypoint();
        let encoded_len = signed_bytes.len();
        let payload_hash = HashOf::new(tx.payload());
        let entrypoint = TransactionEntrypoint::External(tx);
        let accepted = Self::from_entrypoint(Cow::Owned(entrypoint));
        let _ = accepted.signed_bytes.set(Some(signed_bytes));
        let _ = accepted.encoded_len.set(encoded_len);
        let _ = accepted.payload_hash.set(Some(payload_hash));
        let _ = accepted.entrypoint_hash.set(entrypoint_hash);
        accepted
    }
    fn from_entrypoint_with_cached_entrypoint_bytes(
        tx: TransactionEntrypoint,
        entrypoint_bytes: Arc<Vec<u8>>,
        entrypoint_hash: Option<HashOf<TransactionEntrypoint>>,
    ) -> Self {
        let accepted = Self::from_entrypoint(Cow::Owned(tx));
        let _ = accepted.entrypoint_bytes.set(entrypoint_bytes);
        if let Some(entrypoint_hash) = entrypoint_hash {
            let _ = accepted.entrypoint_hash.set(entrypoint_hash);
        }
        accepted
    }
    fn from_external_with_hot_cache(tx: SignedTransaction) -> Self {
        Self::from_external_with_cached_bytes(tx, None)
    }
    #[cfg(test)]
    fn canonical_signed_payload_with_flags(tx: &SignedTransaction) -> (Vec<u8>, u8) {
        let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::codec::encode_with_header_flags(tx)
    }
    #[cfg(test)]
    fn external_entrypoint_hash_from_signed(
        tx: &SignedTransaction,
    ) -> HashOf<TransactionEntrypoint> {
        tx.hash_as_entrypoint()
    }
    #[cfg(test)]
    fn external_entrypoint_hash_from_signed_frame(
        signed_frame: &[u8],
    ) -> Result<HashOf<TransactionEntrypoint>, norito::core::Error> {
        let transaction: SignedTransaction = norito::decode_canonical(signed_frame)?;
        Ok(transaction.hash_as_entrypoint())
    }
    fn framed_padding_for<T>() -> usize {
        let align = norito::core::archived_payload_align::<T>();
        if align <= 1 {
            return 0;
        }
        let remainder = norito::core::Header::SIZE % align;
        if remainder == 0 { 0 } else { align - remainder }
    }
    /// Fixed-V1 bare payload length, counted without materializing the bytes.
    fn bare_encoded_len<T: norito::SerializePayload>(value: &T) -> usize {
        let _flags = norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
        norito::core::encoded_payload_len(value).expect("canonical payload length is countable")
    }
    /// Classify a failed count of the canonical length for step L while the encoder's
    /// accounting scope is still live (review round 3A, A6). A refused allocation, or any
    /// refusal inside a live encode-work scope other than a source refusal, is this node's
    /// unfinished work and defers. An audited source adapter's refusal, and any other codec
    /// error outside such a scope, says the envelope has no canonical frame: every node
    /// reaches it, so it is a completed refusal at step L.
    ///
    /// The source-refusal arm is unreachable for a decoded transaction (review round 3B,
    /// L3). The only source adapter a transaction count reaches is the public key's
    /// structural check (`PublicKey::bounded_encode_structure` in iroha_crypto), and every
    /// key decoder (binary `with_decoded_compact` and JSON `from_canonical_str_for_decode`)
    /// admits only a key that passes full validation, which is stricter. The arm is kept for
    /// callers that build a transaction in memory from a key that no public constructor made,
    /// such as one wiped by `zeroize_for_confidential_discard`. The other
    /// `NonCanonicalEncoding` sources in Norito's frame encoder are its own consistency
    /// checks between passes over one value. Its test therefore uses constructed errors.
    ///
    /// The order is [`EncodeRefusal::classify`]'s, which step S's verifiers share.
    fn length_unmeasured(error: &norito::Error) -> AcceptTransactionFail {
        match encode_refusal_deferral(EncodeRefusal::classify(error)) {
            Some(deferral) => AcceptTransactionFail::LengthUnmeasured(deferral),
            None => Self::unframeable(error),
        }
    }
    /// Step L's completed refusal of an envelope that has no canonical frame to measure.
    fn unframeable(error: &norito::Error) -> AcceptTransactionFail {
        AcceptTransactionFail::TransactionLimit(TransactionLimitError {
            reason: format!("the transaction has no canonical frame to measure: {error}"),
        })
    }
    fn framed_encoded_len<T: norito::SerializePayload>(value: &T) -> usize {
        norito::core::Header::SIZE
            .saturating_add(Self::framed_padding_for::<T>())
            .saturating_add(Self::bare_encoded_len(value))
    }
    fn framed_encoded_payload_len<T>(payload_len: usize) -> usize {
        norito::core::Header::SIZE
            .saturating_add(Self::framed_padding_for::<T>())
            .saturating_add(payload_len)
    }
    fn signed_encoded_len(tx: &SignedTransaction) -> usize {
        Self::framed_encoded_len(tx)
    }
    /// The complete entrypoint frame of an anonymous ballot is at most `E_wire` bytes
    /// (`ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1`): a longer frame is refused like any
    /// transaction above its wire bound, and in a block it invalidates the block.
    fn anonymous_ballot_wire_within_cap(wire_len: usize) -> Result<(), AcceptTransactionFail> {
        iroha_data_model::governance::anonymous_ballot::check_anonymous_ballot_entrypoint_wire_len_v1(
            wire_len,
        )
        .map_err(|error| {
            AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                reason: error.to_string(),
            })
        })
    }
    fn entrypoint_encoded_len(tx: &TransactionEntrypoint) -> usize {
        match tx {
            TransactionEntrypoint::External(signed) => Self::signed_encoded_len(signed),
            TransactionEntrypoint::SealedCommitment(entrypoint) => {
                Self::framed_encoded_len(entrypoint)
            }
            TransactionEntrypoint::SealedReveal(entrypoint) => Self::framed_encoded_len(entrypoint),
            TransactionEntrypoint::AnonymousBallot(entrypoint) => {
                Self::framed_encoded_len(entrypoint)
            }
        }
    }
    /// The framed envelope length step L compares: the prepared length, or a count of the
    /// unprepared envelope that an active encode-work budget can refuse
    /// ([`AcceptTransactionFail::LengthUnmeasured`]).
    fn signed_encoded_len_for_limit_with_prepared(
        tx: &SignedTransaction,
        prepared: Option<&PreparedTransactionMetadata>,
    ) -> Result<usize, AcceptTransactionFail> {
        let encoded_len = match prepared {
            Some(metadata) => metadata
                .signed_bytes
                .as_ref()
                .map_or(metadata.encoded_len, |bytes| bytes.len()),
            None => tx
                .canonical_frame_len()
                .map_err(|error| Self::length_unmeasured(&error))?,
        };
        Ok(encoded_len)
    }
    /// The single Ed25519 key a test reads from a transaction alone, through the checked
    /// accessor (`specs/account_id_commitment.md` section 5.3, steps W1 to W4): a witness that
    /// does not bind the authority, or a bundle on a single-key authority, has none. Production
    /// decodes the key only through [`PreparedEd25519Key::get`], after the pre-signature checks.
    #[cfg(test)]
    fn parsed_single_ed25519_key(
        tx: &SignedTransaction,
    ) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        if tx.authority().class() != iroha_data_model::account::AccountClass::SingleKey
            || tx.authority().single_key_algorithm() != Ok(iroha_crypto::Algorithm::Ed25519)
            || tx.signature().payload().payload().len() != ED25519_SIGNATURE_LENGTH
        {
            return None;
        }
        let Ok(iroha_data_model::transaction::AuthorizingKeys::Single {
            algorithm: iroha_crypto::Algorithm::Ed25519,
            key: public_key,
        }) = tx
            .bound_authority_witness()
            .and_then(|bound| bound.authorizing_keys())
        else {
            return None;
        };
        iroha_crypto::ed25519_parse_public_key(public_key).ok()
    }
    /// Prepare reusable stateless metadata for a signed transaction: framing only, the counted
    /// framed length step L reads (`specs/account_id_commitment.md` section 5.3, "Preparation
    /// follows L and A"). The identities and metadata depths are derived on first use, after
    /// the pre-signature checks.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn prepare_signed_metadata(tx: &SignedTransaction) -> PreparedTransactionMetadata {
        PreparedTransactionMetadata::framed(Self::framed_encoded_len(tx), None, None)
    }
    fn signed_encoded_len_from_external_entrypoint_frame(
        framed: &[u8],
    ) -> Result<usize, norito::core::Error> {
        const EXTERNAL_ENTRYPOINT_TAG: u32 = 0;
        let view = norito::core::from_bytes_view(framed)?;
        if view.schema() != norito::schema::identity::frame_hash::<TransactionEntrypoint>() {
            return Err(norito::core::Error::SchemaMismatch);
        }
        let payload = view.as_bytes();
        let tag_bytes = payload
            .get(..4)
            .ok_or(norito::core::Error::LengthMismatch)?;
        let tag = u32::from_le_bytes(
            tag_bytes
                .try_into()
                .expect("slice length checked for u32 tag"),
        );
        if tag != EXTERNAL_ENTRYPOINT_TAG {
            return Err(norito::core::Error::Message(
                "gossip entrypoint frame does not contain an external signed transaction".into(),
            ));
        }
        let (signed_payload_len, len_prefix_len) =
            norito::core::read_len_from_slice_with_flags(&payload[4..], view.flags())?;
        let signed_payload_start = 4usize
            .checked_add(len_prefix_len)
            .ok_or(norito::core::Error::LengthMismatch)?;
        let signed_payload_end = signed_payload_start
            .checked_add(signed_payload_len)
            .ok_or(norito::core::Error::LengthMismatch)?;
        if signed_payload_end > payload.len() {
            return Err(norito::core::Error::LengthMismatch);
        }
        Ok(Self::framed_encoded_payload_len::<SignedTransaction>(
            signed_payload_len,
        ))
    }
    /// Prepare stateless metadata for a signed transaction decoded from a canonical gossip
    /// frame: framing only, the length read from the frame's own length prefix. The identities
    /// are derived after the pre-signature checks.
    #[must_use]
    fn prepare_gossip_signed_metadata(
        tx: &SignedTransaction,
        entrypoint_bytes: Arc<Vec<u8>>,
    ) -> PreparedTransactionMetadata {
        let encoded_len =
            Self::signed_encoded_len_from_external_entrypoint_frame(entrypoint_bytes.as_slice())
                .unwrap_or_else(|_| Self::signed_encoded_len(tx));
        PreparedTransactionMetadata::framed(encoded_len, None, Some(entrypoint_bytes))
    }
    fn from_external_with_prepared_metadata(
        tx: SignedTransaction,
        prepared: PreparedTransactionMetadata,
    ) -> Self {
        let accepted = Self::from_entrypoint(Cow::Owned(TransactionEntrypoint::External(tx)));
        let _ = accepted.encoded_len.set(prepared.encoded_len);
        let identities = prepared.derived_identities();
        if let Some(identities) = identities {
            let _ = accepted.payload_hash.set(Some(identities.payload_hash));
            let _ = accepted.entrypoint_hash.set(identities.entrypoint_hash);
        }
        if let Some(key) = prepared.single_ed25519_key.decoded_key() {
            let _ = accepted.single_ed25519_key.set(Some(key));
        }
        if let Some(signed_bytes) = prepared.signed_bytes {
            let _ = accepted.signed_bytes.set(Some(signed_bytes));
        }
        if let Some(entrypoint_bytes) = prepared.entrypoint_bytes {
            let _ = accepted.entrypoint_bytes.set(entrypoint_bytes);
        }
        accepted
    }
    fn validate_common(
        tx: &SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        let expected_domain = TransactionDomain::Network(*expected_network_id);
        if tx.domain() != &expected_domain {
            return Err(AcceptTransactionFail::TransactionDomainMismatch(Mismatch {
                expected: expected_domain,
                actual: *tx.domain(),
            }));
        }
        Self::validate_common_envelope(tx, max_clock_drift, now)
    }
    fn validate_common_envelope(
        tx: &SignedTransaction,
        max_clock_drift: Duration,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        if tx.creation_time().saturating_sub(now) > max_clock_drift {
            return Err(AcceptTransactionFail::TransactionInTheFuture {
                creation_time_ms: tx.creation_time().as_millis(),
                now_ms: now.as_millis(),
                max_clock_drift_ms: max_clock_drift.as_millis(),
            });
        }
        tx.payload().validate_fee_payment_intent().map_err(|err| {
            Self::signature_admission_failure(
                tx,
                &TransactionSignatureError::InvalidFeePaymentIntent(err.to_string()),
            )
        })?;
        Ok(())
    }
    /// Steps W1 to W4 of `specs/account_id_commitment.md` section 5.3 and, for a multisig
    /// authority, the bundle checks of section 5.4, through the data model's checked accessors.
    ///
    /// Every admission path runs this before step A, before any signature receipt or
    /// verdict is consumed and before any key is read. The returned keys are the only
    /// keys core reads from a transaction's witness, and they are the authority's own.
    pub(crate) fn bound_authorizing_keys(
        tx: &SignedTransaction,
    ) -> Result<iroha_data_model::transaction::AuthorizingKeys<'_>, AcceptTransactionFail> {
        Self::bound_referenced_keys(tx).map(|keys| Self::allocate_authorizing_keys(tx, &keys))
    }
    /// Steps W1 to W4 and the section 5.4 bundle checks, borrowing the referenced keys: no
    /// member list is allocated and no key decoded, so step A can refuse a denied referenced
    /// algorithm first (`specs/account_id_commitment.md` section 5.3, "Preparation follows L
    /// and A").
    pub(crate) fn bound_referenced_keys(
        tx: &SignedTransaction,
    ) -> Result<iroha_data_model::transaction::ReferencedKeys<'_>, AcceptTransactionFail> {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(tx, |work| work.witness_walks += 1);
        tx.bound_authority_witness()
            .and_then(|bound| bound.referenced_keys())
            .map_err(|error| Self::signature_admission_failure(tx, &error))
    }
    /// The owned keys of `keys`, allocating a multisig bundle's member list.
    fn allocate_authorizing_keys<'a>(
        tx: &SignedTransaction,
        keys: &iroha_data_model::transaction::ReferencedKeys<'a>,
    ) -> iroha_data_model::transaction::AuthorizingKeys<'a> {
        #[cfg(any(test, feature = "iroha-core-tests"))]
        if matches!(
            keys,
            iroha_data_model::transaction::ReferencedKeys::Multisig(_)
        ) {
            admission_work::note(tx, |work| work.member_allocations += 1);
        }
        #[cfg(not(any(test, feature = "iroha-core-tests")))]
        let _ = tx;
        keys.to_authorizing_keys()
    }
    /// Step L of `specs/account_id_commitment.md` section 5.3: the signature count and the
    /// envelope length, before any hashing, key decoding or verification.
    pub(crate) fn ensure_admission_limits(
        tx: &SignedTransaction,
        limits: &TransactionParameters,
        prepared: Option<&PreparedTransactionMetadata>,
    ) -> Result<usize, AcceptTransactionFail> {
        Self::ensure_signature_limit(tx.signature_count(), limits)?;
        let tx_encoded_len = Self::signed_encoded_len_for_limit_with_prepared(tx, prepared)?;
        let max_tx_bytes = limits.max_tx_bytes().get();
        if u64::try_from(tx_encoded_len).map_or(true, |len| len > max_tx_bytes) {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "Transaction size {tx_encoded_len} bytes exceeds limit {max_tx_bytes} bytes"
                    ),
                },
            ));
        }
        Ok(tx_encoded_len)
    }
    /// Every check that precedes step S, in the order of `specs/account_id_commitment.md`
    /// section 5.3: the envelope (retired metadata, network domain, clock drift, fee intent,
    /// time-to-live and expiry), then step L, then steps W1 to W4 with the bundle checks, then
    /// step A on exactly the keys the transaction uses. Step L precedes the witness walk, and
    /// L and A's algorithm checks precede every key decode and signature equation, so an oversized or
    /// policy-denied transaction costs none of them.
    ///
    /// Ordinary admission runs it before step S, and every batch precheck runs it ([`BatchGate`],
    /// [`DecodedVersionedSignedTransaction::single_ed25519_batch_parts`]) at the instant of the
    /// admission it serves before a transaction joins its batch ("Batch prechecks"). A batch
    /// verdict is honoured only at step S, after this has passed again, so a batch never changes
    /// which refusal a transaction receives.
    ///
    /// # Errors
    ///
    /// The first refusal of those steps.
    ///
    /// The proof holds `candidate`: the checked transaction and its owner's metadata, whose
    /// length step L read (`specs/account_id_commitment.md` section 9.4, D1).
    pub(crate) fn pre_signature_checks<'c>(
        candidate: Candidate<'c>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> Result<PreSignatureChecked<'c>, AcceptTransactionFail> {
        Self::pre_signature_checks_with_len(
            candidate,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )
        .map(|(proof, _)| proof)
    }
    /// Keep the exact count from L for block preparation without a second serialization.
    fn pre_signature_checks_with_len<'c>(
        candidate: Candidate<'c>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> Result<(PreSignatureChecked<'c>, usize), AcceptTransactionFail> {
        let Candidate { tx, prepared } = candidate;
        reject_retired_heartbeat_metadata(tx).map_err(AcceptTransactionFail::TransactionLimit)?;
        Self::validate_common(tx, expected_network_id, max_clock_drift, now)?;
        let ttl = tx.time_to_live().ok_or_else(|| {
            AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                reason: "Transaction `time_to_live_ms` is required and must be signature-bound"
                    .into(),
            })
        })?;
        let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
        let max_ttl_ms = limits.max_time_to_live_ms().get();
        if ttl_ms > max_ttl_ms {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "Transaction time-to-live {ttl_ms} ms exceeds the governed limit \
                         {max_ttl_ms} ms"
                    ),
                },
            ));
        }
        let expires_at = tx.creation_time().checked_add(ttl).ok_or_else(|| {
            AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                reason: "Transaction creation time plus time-to-live exceeds the timestamp range"
                    .into(),
            })
        })?;
        if now > expires_at {
            return Err(AcceptTransactionFail::TransactionExpired {
                expires_at_ms: expires_at.as_millis(),
                now_ms: now.as_millis(),
            });
        }
        let (referenced, encoded_len) =
            Self::admitted_referenced_keys(candidate, &limits, admission_policy)?;
        let keys = Self::allocate_authorizing_keys(tx, &referenced);
        Ok((PreSignatureChecked { tx, keys, prepared }, encoded_len))
    }
    /// Steps L, W (including bundle checks) and A, shared with the expired replay lookup.
    /// The borrowed keys alone confer no admission or signature evidence.
    fn admitted_referenced_keys<'a>(
        candidate: Candidate<'a>,
        limits: &TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<(iroha_data_model::transaction::ReferencedKeys<'a>, usize), AcceptTransactionFail>
    {
        let Candidate { tx, prepared } = candidate;
        let encoded_len = Self::ensure_admission_limits(tx, limits, prepared)?;
        let referenced = Self::bound_referenced_keys(tx)?;
        Self::ensure_signing_allowed(tx, &referenced, admission_policy)?;
        // W4 binds the commitment. Even a bound key can still fail canonical
        // decoding at A. Use a prepared Ed25519 key only after the checks above
        // and only for this candidate. Bare callers (including expired replay)
        // and bundles check the referenced encodings without allocating a list.
        if prepared.is_some()
            && matches!(
                &referenced,
                iroha_data_model::transaction::ReferencedKeys::Single {
                    algorithm: iroha_crypto::Algorithm::Ed25519,
                    ..
                }
            )
        {
            let checked = PreSignatureChecked {
                tx,
                keys: referenced.to_authorizing_keys(),
                prepared,
            };
            if checked.single_ed25519_key().is_some() {
                return Ok((referenced, encoded_len));
            }
        }
        referenced
            .check_key_encodings()
            .map_err(|error| Self::signature_admission_failure(tx, &error))?;
        Ok((referenced, encoded_len))
    }
    /// Every check before step S (`Self::pre_signature_checks`) at the instant `at`, for a
    /// caller outside Core that then verifies the signature itself, such as a Torii route that
    /// builds and submits a transaction. A refusal is the one ordinary admission would return
    /// first; an unimplemented referenced key is the `CryptoImplementationUnavailable` that
    /// admission defers.
    ///
    /// # Errors
    ///
    /// The first refusal of those steps.
    pub fn check_before_signature(
        tx: &SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        at: &AdmissionTime,
    ) -> Result<(), AcceptTransactionFail> {
        Self::pre_signature_checks(
            Candidate::bare(tx),
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            at.now,
        )
        .map(drop)
    }
    /// Derive the lookup key for an expired detached transfer after
    /// [`Self::check_before_signature`] returned [`AcceptTransactionFail::TransactionExpired`].
    /// Pass the same admission parameters and instant. A miss must return the original
    /// expiry. A hit still requires verifying the submitted signature before reporting
    /// the known outcome. Never enqueue this replay.
    ///
    /// Recheck the envelope here so the proof is bound to this transaction. A transaction
    /// that passes ordinary checks returns `Ok(None)`. Only expiry allows continuing through
    /// L, W and A without making an admission proof or touching signature evidence.
    ///
    /// # Errors
    ///
    /// Returns any earlier envelope refusal unchanged. A completed refusal at L, W or A
    /// preserves the original expiry. Local codec or implementation refusals defer lookup.
    pub fn expired_replay_lookup(
        tx: &'tx SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        at: &AdmissionTime,
    ) -> Result<Option<ReplayLookupIdentity<'tx>>, AcceptTransactionFail> {
        let expired = match Self::check_before_signature(
            tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            at,
        ) {
            Ok(()) => return Ok(None),
            Err(error @ AcceptTransactionFail::TransactionExpired { .. }) => error,
            Err(error) => return Err(error),
        };
        if let Err(error) =
            Self::admitted_referenced_keys(Candidate::bare(tx), &limits, admission_policy)
        {
            return Err(match error {
                AcceptTransactionFail::TransactionLimit(_)
                | AcceptTransactionFail::SignatureVerification(_) => expired,
                local => local,
            });
        }
        let identity = tx.prepare_entrypoint_identity().map_err(|error| {
            encode_refusal_deferral(EncodeRefusal::classify(&error))
                .map_or(expired, AcceptTransactionFail::MessageUnencoded)
        })?;
        identity.install();
        Ok(Some(ReplayLookupIdentity(identity)))
    }
    /// Decode the single Ed25519 key of the transaction `checked` was made for
    /// ([`PreparedEd25519Key::get`]).
    fn decode_single_ed25519_key(
        checked: &PreSignatureChecked<'_>,
    ) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        let iroha_data_model::transaction::AuthorizingKeys::Single {
            algorithm: iroha_crypto::Algorithm::Ed25519,
            key,
        } = checked.keys
        else {
            return None;
        };
        if checked.tx.signature().payload().payload().len() != ED25519_SIGNATURE_LENGTH {
            return None;
        }
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(checked.tx, |work| work.key_parses += 1);
        iroha_crypto::ed25519_parse_public_key(key).ok()
    }
    fn is_single_ed25519(
        tx: &SignedTransaction,
        keys: &iroha_data_model::transaction::AuthorizingKeys<'_>,
    ) -> bool {
        matches!(
            keys,
            iroha_data_model::transaction::AuthorizingKeys::Single {
                algorithm: iroha_crypto::Algorithm::Ed25519,
                ..
            }
        ) && tx.signature().payload().payload().len() == ED25519_SIGNATURE_LENGTH
    }
    /// Whether `tx` takes the single-Ed25519 fast paths: a bound single Ed25519 witness (steps
    /// W1 to W4) and an Ed25519-length signature. Production paths ask the proof the
    /// pre-signature checks returned ([`PreSignatureChecked::is_single_ed25519`]); the tests pin
    /// the same answer from the transaction alone.
    #[cfg(test)]
    fn has_single_ed25519_signature(tx: &SignedTransaction) -> bool {
        tx.bound_authority_witness()
            .and_then(|bound| bound.authorizing_keys())
            .is_ok_and(|keys| Self::is_single_ed25519(tx, &keys))
    }
    /// Step S. `keys` is what [`Self::bound_authorizing_keys`] returned for `tx`, so steps W1
    /// to W4 and the bundle checks have run (and, outside genesis, step A). No receipt
    /// can accept a witness that does not bind the authority, or a bundle on a single-key
    /// authority (step W2b).
    fn verify_signature_for_check(
        checked: &PreSignatureChecked<'_>,
        signature_check: SignatureCheck,
    ) -> Result<(), AcceptTransactionFail> {
        let tx = checked.tx;
        let single_ed25519 = checked.is_single_ed25519();
        match signature_check {
            SignatureCheck::Failed(error) => {
                return Err(Self::signature_admission_failure(tx, &error));
            }
            SignatureCheck::Verified(receipt) => {
                // For bare Network input bind the envelope after L, W and A,
                // preserving a local encoding refusal for the execution owner.
                let envelope = if let Some(identities) = checked.identities() {
                    identities.stateless_cache_key
                } else if let Some(key) = checked.staged_receipt_envelope(&mut [0; 2048]) {
                    key
                } else {
                    StatelessValidationCacheKey(HashOf::try_new(tx).map_err(|error| {
                        Self::signature_admission_failure(
                            tx,
                            &TransactionSignatureError::MessageUnencoded(EncodeRefusal::classify(
                                &error,
                            )),
                        )
                    })?)
                };
                if receipt.envelope() == envelope {
                    return Ok(());
                }
                // An unrelated receipt says nothing about this signature. Verify it below.
            }
            SignatureCheck::Ed25519Receipt(receipt) => {
                return if single_ed25519 && receipt.proves(checked) {
                    Ok(())
                } else {
                    Err(Self::signature_admission_failure(
                        tx,
                        &TransactionSignatureError::CryptoError(
                            ED25519_BATCH_TICKET_MISMATCH.to_owned(),
                        ),
                    ))
                };
            }
            SignatureCheck::Verify => {}
        }
        #[cfg(any(test, feature = "iroha-core-tests"))]
        admission_work::note(tx, |work| work.signature_checks += 1);
        // Only an owned candidate retains a decoded key and its payload hash; a bare one is
        // verified by the transaction itself below.
        if single_ed25519
            && checked.prepared.is_some()
            && let Some(public_key) = checked.single_ed25519_key()
            && let Some(identities) = checked.identities()
        {
            let message = identities.payload_hash.as_ref().as_slice();
            let signature = tx.signature().payload().payload();
            let messages = [message];
            let signatures = [signature];
            let public_keys = [public_key];
            return iroha_crypto::ed25519_verify_batch_preparsed_deterministic(
                &messages,
                &signatures,
                &public_keys,
            )
            .map_err(|err| {
                Self::signature_admission_failure(
                    tx,
                    &match err {
                        iroha_crypto::Error::UnsupportedImplementation(original) => {
                            TransactionSignatureError::UnsupportedImplementation(original)
                        }
                        error => TransactionSignatureError::CryptoError(error.to_string()),
                    },
                )
            });
        }
        tx.verify_signature()
            .map_err(|err| Self::signature_admission_failure(tx, &err))
    }
    /// Step A of `specs/account_id_commitment.md` section 5.3: the committed crypto admission
    /// policy, then this build's implementation, for exactly the keys the transaction uses.
    ///
    /// `keys` is what [`Self::bound_referenced_keys`] returned, so this runs after steps W1 to
    /// W4 and the section 5.4 bundle checks, on the single key or on the members the multisig
    /// bundle references. A member the bundle does not reference is neither admitted nor
    /// refused here.
    fn ensure_signing_allowed(
        tx: &SignedTransaction,
        keys: &iroha_data_model::transaction::ReferencedKeys<'_>,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<(), AcceptTransactionFail> {
        // The variable-length signature is copied only into a refusal (review round 3A, A3).
        let not_permitted = |detail: String| {
            #[cfg(any(test, feature = "iroha-core-tests"))]
            admission_work::note(tx, |work| work.signature_copies += 1);
            AcceptTransactionFail::SignatureVerification(SignatureVerificationFail::new(
                tx.signature().clone(),
                SignatureRejectionCode::AlgorithmNotPermitted,
                detail,
            ))
        };
        match keys {
            iroha_data_model::transaction::ReferencedKeys::Single {
                algorithm: algo, ..
            } => {
                let algo = *algo;
                if !admission_policy.allows(algo) {
                    return Err(not_permitted(format!(
                        "signing algorithm {algo} is not permitted by the committed crypto admission policy"
                    )));
                }
                algo.require_implementation(iroha_crypto::CryptoOperation::VerifySignature)
                    .map_err(AcceptTransactionFail::CryptoImplementationUnavailable)
            }
            iroha_data_model::transaction::ReferencedKeys::Multisig(members) => {
                for member in members.iter() {
                    let algo = member.algorithm;
                    if !admission_policy.allows(algo) {
                        return Err(not_permitted(format!(
                            "multisig member algorithm {algo} is not permitted by the committed crypto admission policy"
                        )));
                    }
                }
                // Admission is decided for every referenced member before local capability.
                for member in members.iter() {
                    member
                        .algorithm
                        .require_implementation(iroha_crypto::CryptoOperation::VerifySignature)
                        .map_err(AcceptTransactionFail::CryptoImplementationUnavailable)?;
                }
                Ok(())
            }
        }
    }
    fn signature_rejection_code(
        err: &TransactionSignatureError,
    ) -> Result<SignatureRejectionCode, iroha_crypto::UnsupportedImplementation> {
        Ok(match err {
            TransactionSignatureError::UnsupportedImplementation(original) => {
                return Err(*original);
            }
            TransactionSignatureError::UnsupportedMultisigAuthority
            | TransactionSignatureError::ProtocolAuthority => {
                SignatureRejectionCode::UnsupportedAuthority
            }
            TransactionSignatureError::AuthorityWitnessMismatch => {
                SignatureRejectionCode::AuthorityWitnessMismatch
            }
            // Only the signing builders raise it, for a policy that does not control the
            // authority; admission never does. Every total map gives it the witness mismatch's
            // code (`specs/account_id_commitment.md` section 4).
            TransactionSignatureError::AuthorityPolicyMismatch => {
                SignatureRejectionCode::AuthorityWitnessMismatch
            }
            TransactionSignatureError::AlgorithmNotPermitted(_) => {
                SignatureRejectionCode::AlgorithmNotPermitted
            }
            TransactionSignatureError::AuthorityKeyMismatch
            | TransactionSignatureError::CryptoError(_) => SignatureRejectionCode::InvalidSignature,
            TransactionSignatureError::InvalidFeePaymentIntent(_)
            | TransactionSignatureError::MissingTimeToLive
            | TransactionSignatureError::GenesisDomainNotAllowed
            | TransactionSignatureError::GenesisDomainRequired
            | TransactionSignatureError::UnexpectedMultisigSignatures
            | TransactionSignatureError::NonCanonicalMultisigSignatures
            | TransactionSignatureError::MalformedAuthorityWitness(_) => {
                // The witness diagnostic text reaches only `SignatureVerificationFail::detail`,
                // which has no codec; the stored verdict is this fixed code.
                SignatureRejectionCode::MalformedSignature
            }
            // Only a signed message with no canonical encoding reaches here: no signature over
            // it can verify. `signature_admission_failure` defers this node's own encode
            // refusal before it asks for a code.
            TransactionSignatureError::MessageUnencoded(_) => {
                SignatureRejectionCode::MalformedSignature
            }
            TransactionSignatureError::NoSignatures
            | TransactionSignatureError::MissingMultisigSignatures => {
                SignatureRejectionCode::MissingSignatures
            }
            TransactionSignatureError::UnknownMultisigSigner => {
                SignatureRejectionCode::UnknownSigner
            }
            TransactionSignatureError::InsufficientMultisigWeight { .. } => {
                SignatureRejectionCode::InsufficientWeight
            }
        })
    }
    /// Preserve local implementation absence, and a signed message this node could not encode,
    /// before constructing a completed signature verdict.
    pub(crate) fn signature_admission_failure(
        tx: &SignedTransaction,
        err: &TransactionSignatureError,
    ) -> AcceptTransactionFail {
        if let TransactionSignatureError::MessageUnencoded(refusal) = err
            && let Some(deferral) = encode_refusal_deferral(*refusal)
        {
            return AcceptTransactionFail::MessageUnencoded(deferral);
        }
        match Self::signature_rejection_code(err) {
            Ok(code) => {
                let mut failure =
                    SignatureVerificationFail::new(tx.signature().clone(), code, err.to_string());
                // A refusal can become a committed execution rejection
                // (`execution_attempt_from_admission_failure`). A step W3 or A diagnostic names the
                // structural rule or key decoder that failed, which another build may word
                // differently, so the committed text is fixed; the submitter still gets the
                // diagnostic (`specs/account_id_commitment.md` sections 4 and 5.3).
                if matches!(err, TransactionSignatureError::MalformedAuthorityWitness(_)) {
                    failure.committed_detail = Some(MALFORMED_AUTHORITY_WITNESS_DETAIL);
                }
                AcceptTransactionFail::SignatureVerification(failure)
            }
            Err(original) => AcceptTransactionFail::CryptoImplementationUnavailable(original),
        }
    }
    pub(crate) fn signature_verification_result(
        tx: &SignedTransaction,
    ) -> Result<(), TransactionSignatureError> {
        tx.verify_signature()
    }
    fn ensure_signature_limit(
        signature_count: usize,
        limits: &TransactionParameters,
    ) -> Result<(), AcceptTransactionFail> {
        let signature_limit = limits.max_signatures().get();
        let signature_count_u64 = u64::try_from(signature_count).unwrap_or(u64::MAX);
        if signature_count_u64 > signature_limit {
            warn!(
                signature_count,
                signature_limit, "rejecting transaction: signature count exceeds configured limit"
            );
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "{SIGNATURE_LIMIT_REASON_PREFIX}, max number is {}, but got {}",
                        limits.max_signatures(),
                        signature_count
                    ),
                },
            ));
        }
        Ok(())
    }
    /// Verify that the transaction is not yet committed and wrap it in a [`CheckedTransaction`].
    ///
    /// # Errors
    ///
    /// Returns the original transaction and [`TransactionAlreadyCommitted`] when the hash is already present in the ledger.
    #[allow(clippy::result_large_err)]
    pub fn into_checked(
        self,
        state: &impl StateReadOnlyWithTransactions,
    ) -> Result<CheckedTransaction<'tx>, (AcceptedTransaction<'tx>, TransactionAlreadyCommitted)>
    {
        CheckedTransaction::new(self, state)
    }
    /// Validate a genesis transaction, including its individual authorization proof,
    /// against a caller-provided "now" timestamp.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`]
    pub fn validate_genesis_with_now(
        tx: &SignedTransaction,
        max_clock_drift: Duration,
        genesis_account: &AccountId,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        if tx.domain() != &TransactionDomain::Genesis {
            return Err(AcceptTransactionFail::TransactionDomainMismatch(Mismatch {
                expected: TransactionDomain::Genesis,
                actual: *tx.domain(),
            }));
        }
        Self::validate_common_envelope(tx, max_clock_drift, now)?;
        if genesis_account != tx.authority() {
            return Err(AcceptTransactionFail::UnexpectedGenesisAccountSignature);
        }
        // The exact configured genesis root authorizes this purpose independently
        // of ordinary signing/controller policy (no step A); steps W1 to W4 and actual
        // signature verification remain mandatory.
        let keys = Self::bound_authorizing_keys(tx)?;
        Self::verify_signature_for_check(
            &PreSignatureChecked {
                tx,
                keys,
                prepared: None,
            },
            SignatureCheck::Verify,
        )?;
        Ok(())
    }
    /// Like [`Self::accept`], but without wrapping.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`]
    #[allow(clippy::too_many_lines)]
    pub fn validate(
        tx: &SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<(), AcceptTransactionFail> {
        let (now, nts_snapshot) = capture_network_admission();
        Self::validate_with_now(
            tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        enforce_nts_health_for_time_sensitive(tx, nts_snapshot)?;
        Ok(())
    }
    #[allow(clippy::too_many_lines)]
    pub(crate) fn validate_with_now(
        tx: &SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        Self::validate_with_now_and_signature_check(
            Candidate::bare(tx),
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
            SignatureCheck::Verify,
        )
    }
    #[cfg(test)]
    /// Validate a candidate whose owner prepared its metadata once.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    pub(crate) fn validate_with_now_and_prepared_metadata(
        candidate: Candidate<'_>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        Self::validate_with_now_and_signature_check(
            candidate,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
            SignatureCheck::Verify,
        )
    }
    /// Validate at the batch instant. Only step S consumes a receipt.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn validate_with_now_and_signature_check(
        candidate: Candidate<'_>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
        signature_check: SignatureCheck,
    ) -> Result<(), AcceptTransactionFail> {
        let tx = candidate.tx;
        // The order of `specs/account_id_commitment.md` section 5.3 on every path: every check
        // before step S runs before a receipt or failure is consumed. A batch precheck ran
        // the same checks at the same instant before batching.
        let checked = Self::pre_signature_checks(
            candidate,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        Self::verify_signature_for_check(&checked, signature_check)?;
        validate_signed_attachments(tx)?;
        let decompressed_len = tx.attachments().map_or(
            0usize,
            iroha_data_model::transaction::SignedAttachmentsV1::total_occurrence_bytes,
        );
        let decompressed_len = u64::try_from(decompressed_len).unwrap_or(u64::MAX);
        let max_decompressed_bytes = limits.max_decompressed_bytes().get();
        if decompressed_len > max_decompressed_bytes {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: format!(
                        "Transaction attachments expand to {decompressed_len} bytes which exceeds limit {max_decompressed_bytes} bytes"
                    ),
                },
            ));
        }
        if let Some(error) = first_unsupported_attachment_operation(tx) {
            return Err(error.into());
        }
        let expires_at_height_meta = read_transaction_metadata(
            || tx.expires_at_height(),
            |err| {
                format!(
                    "Transaction metadata `expires_at_height` must be an unsigned integer: {err}"
                )
            },
        )?;
        if limits.require_height_ttl && expires_at_height_meta.is_none() {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: "Transaction metadata `expires_at_height` is required by configuration"
                        .into(),
                },
            ));
        }
        let tx_sequence_meta = read_transaction_metadata(
            || tx.tx_sequence(),
            |err| format!("Transaction metadata `tx_sequence` must be an unsigned integer: {err}"),
        )?;
        if limits.require_sequence && tx_sequence_meta.is_none() {
            return Err(AcceptTransactionFail::TransactionLimit(
                TransactionLimitError {
                    reason: "Transaction metadata `tx_sequence` is required by configuration"
                        .into(),
                },
            ));
        }
        let max_metadata_depth = usize::from(limits.max_metadata_depth().get());
        ensure_metadata_depth_with_prepared(&checked, max_metadata_depth)?;
        // Attachment payloads currently carry flat structures; no additional nesting cap required.
        match &tx.instructions() {
            Executable::Instructions(instructions) => {
                if instructions.is_empty() {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: "Transaction must contain at least one instruction".into(),
                        },
                    ));
                }
                let instruction_limit = limits.max_instructions().get();
                let instruction_count = u64::try_from(instructions.len()).unwrap_or(u64::MAX);
                if instruction_count > instruction_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Too many instructions in payload, max number is {}, but got {}",
                                limits.max_instructions(),
                                instructions.len()
                            ),
                        },
                    ));
                }
            }
            Executable::ContractCall(_) => {
                iroha_data_model::transaction::require_transaction_gas_limit(
                    tx.fee_payment_intent(),
                )
                .map_err(|err| {
                    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                        reason: err.to_string(),
                    })
                })?;
            }
            Executable::Batch(items) => {
                if items.is_empty() {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: "Transaction executable batch must not be empty".into(),
                        },
                    ));
                }
                let item_limit = limits.max_instructions().get();
                let item_count = u64::try_from(items.len()).unwrap_or(u64::MAX);
                if item_count > item_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Too many executable batch items, max number is {}, but got {}",
                                limits.max_instructions(),
                                items.len()
                            ),
                        },
                    ));
                }
                if items
                    .iter()
                    .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
                {
                    iroha_data_model::transaction::require_transaction_gas_limit(
                        tx.fee_payment_intent(),
                    )
                    .map_err(|err| {
                        AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                            reason: err.to_string(),
                        })
                    })?;
                }
            }
            Executable::IvmProved(proved) => {
                iroha_data_model::transaction::require_transaction_gas_limit(
                    tx.fee_payment_intent(),
                )
                .map_err(|err| {
                    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                        reason: err.to_string(),
                    })
                })?;
                let instruction_limit = limits.max_instructions().get();
                let instruction_count = u64::try_from(proved.overlay.len()).unwrap_or(u64::MAX);
                if instruction_count > instruction_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Too many instructions in proved overlay, max number is {}, but got {}",
                                limits.max_instructions(),
                                proved.overlay.len()
                            ),
                        },
                    ));
                }
                let ivm_bytecode_size_limit = limits.ivm_bytecode_size().get();
                let bytecode_size = u64::try_from(proved.bytecode.size_bytes()).unwrap_or(u64::MAX);
                if bytecode_size > ivm_bytecode_size_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "IVM bytecode size is too large: max {}, got {} \
                                (configured by \"Parameter::SmartContractLimits\")",
                                limits.ivm_bytecode_size(),
                                proved.bytecode.size_bytes()
                            ),
                        },
                    ));
                }
                // Decode the program header to obtain the code section and enforce the global
                // instruction count limit published via `TransactionParameters`.
                let parsed = ivm::ProgramMetadata::parse_for_profile(
                    proved.bytecode.as_ref(),
                    crate::smartcontracts::ivm::profile::interface_profile_id(),
                )
                .map_err(|err| ivm_admission_failure(err, "parse IVM metadata"))?;
                let code = &proved.bytecode.as_ref()[parsed.code_offset..];
                let decoded_count = ivm::ivm_cache::validate_instruction_stream(code)
                    .map_err(|err| ivm_admission_failure(err, "decode IVM instructions"))?;
                let decoded_bytes = u64::try_from(code.len()).unwrap_or(u64::MAX);
                if decoded_bytes > ivm_bytecode_size_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Decoded IVM instruction stream exceeds byte limit {} with {} bytes",
                                limits.ivm_bytecode_size(),
                                decoded_bytes
                            ),
                        },
                    ));
                }
                let decoded_len = u64::try_from(decoded_count).unwrap_or(u64::MAX);
                if decoded_len > instruction_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Too many IVM instructions in payload, max number is {}, but decoded {}",
                                limits.max_instructions(),
                                decoded_count
                            ),
                        },
                    ));
                }
            }
            Executable::Ivm(smart_contract) => {
                iroha_data_model::transaction::require_transaction_gas_limit(
                    tx.fee_payment_intent(),
                )
                .map_err(|err| {
                    AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                        reason: err.to_string(),
                    })
                })?;
                let ivm_bytecode_size_limit = limits.ivm_bytecode_size().get();
                let bytecode_size = u64::try_from(smart_contract.size_bytes()).unwrap_or(u64::MAX);
                if bytecode_size > ivm_bytecode_size_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "IVM bytecode size is too large: max {}, got {} \
                                (configured by \"Parameter::SmartContractLimits\")",
                                limits.ivm_bytecode_size(),
                                smart_contract.size_bytes()
                            ),
                        },
                    ));
                }
                // Decode the program header to obtain the code section and enforce the global
                // instruction count limit published via `TransactionParameters`.
                let parsed = ivm::ProgramMetadata::parse_for_profile(
                    smart_contract.as_ref(),
                    crate::smartcontracts::ivm::profile::interface_profile_id(),
                )
                .map_err(|err| ivm_admission_failure(err, "parse IVM metadata"))?;
                let code = &smart_contract.as_ref()[parsed.code_offset..];
                let decoded_count = ivm::ivm_cache::validate_instruction_stream(code)
                    .map_err(|err| ivm_admission_failure(err, "decode IVM instructions"))?;
                let decoded_bytes = u64::try_from(code.len()).unwrap_or(u64::MAX);
                if decoded_bytes > ivm_bytecode_size_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Decoded IVM instruction stream exceeds byte limit {} with {} bytes",
                                limits.ivm_bytecode_size(),
                                decoded_bytes
                            ),
                        },
                    ));
                }
                let instruction_limit = limits.max_instructions().get();
                let decoded_len = u64::try_from(decoded_count).unwrap_or(u64::MAX);
                if decoded_len > instruction_limit {
                    return Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: format!(
                                "Too many IVM instructions in payload, max number is {}, but decoded {}",
                                limits.max_instructions(),
                                decoded_count
                            ),
                        },
                    ));
                }
            }
        }
        Ok(())
    }
    /// Create [`Self`] assuming the signed transaction is acceptable.
    pub fn new_unchecked(tx: impl Into<Cow<'tx, SignedTransaction>>) -> Self {
        let entrypoint = match tx.into() {
            Cow::Borrowed(signed) => Cow::Owned(TransactionEntrypoint::External(signed.clone())),
            Cow::Owned(signed) => return Self::from_external_with_hot_cache(signed),
        };
        Self::from_entrypoint(entrypoint)
    }
    /// Create [`Self`] assuming the entrypoint is acceptable.
    pub fn new_unchecked_entrypoint(tx: impl Into<Cow<'tx, TransactionEntrypoint>>) -> Self {
        match tx.into() {
            Cow::Owned(TransactionEntrypoint::External(signed)) => {
                Self::from_external_with_hot_cache(signed)
            }
            entrypoint => Self::from_entrypoint(entrypoint),
        }
    }
    /// Borrow the underlying entrypoint.
    #[must_use]
    pub fn entrypoint(&self) -> &TransactionEntrypoint {
        self.entrypoint.as_ref()
    }
    /// Consume the accepted transaction and return its wrapped entrypoint.
    #[must_use]
    pub fn into_entrypoint(self) -> TransactionEntrypoint {
        self.entrypoint.into_owned()
    }
    /// Borrow the wrapped signed transaction when present.
    #[must_use]
    pub fn external(&self) -> Option<&SignedTransaction> {
        match self.entrypoint() {
            TransactionEntrypoint::External(entrypoint) => Some(entrypoint),
            TransactionEntrypoint::SealedReveal(entrypoint) => {
                Some(entrypoint.signed_transaction())
            }
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }
    /// Return the canonical hash of the complete wrapped entrypoint.
    ///
    /// Sealed carriers keep their outer identity. Signed work inside a reveal has a
    /// separate execution-call identity and must not substitute for this hash.
    #[must_use]
    pub fn hash_as_entrypoint(&self) -> HashOf<TransactionEntrypoint> {
        *self
            .entrypoint_hash
            .get_or_init(|| self.entrypoint().hash())
    }
    /// Return the framed size of the signed transaction or sealed variant for admission limits.
    /// The canonical entrypoint frame includes its enum envelope; queue retention accounts
    /// for those complete bytes through `entrypoint_bytes`.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        *self
            .encoded_len
            .get_or_init(|| Self::entrypoint_encoded_len(self.entrypoint()))
    }
    /// Return cached canonical signed-transaction bytes for queue gossip when this is external.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn signed_bytes(&self) -> Option<Arc<Vec<u8>>> {
        self.signed_bytes
            .get_or_init(|| {
                self.external().map(|signed| {
                    Arc::new(norito::to_bytes(signed).expect("encode signed transaction"))
                })
            })
            .as_ref()
            .map(Arc::clone)
    }
    /// Return cached canonical transaction-entrypoint bytes for queue gossip.
    #[must_use]
    pub(crate) fn entrypoint_bytes(&self) -> Arc<Vec<u8>> {
        Arc::clone(self.entrypoint_bytes.get_or_init(|| {
            Arc::new(
                norito::encode_canonical(self.entrypoint())
                    .expect("encode canonical transaction entrypoint"),
            )
        }))
    }
    /// Return cached payload hash when this is an external transaction.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn payload_hash(
        &self,
    ) -> Option<HashOf<iroha_data_model::transaction::signed::TransactionPayload>> {
        *self
            .payload_hash
            .get_or_init(|| self.external().map(|signed| HashOf::new(signed.payload())))
    }
    /// Return cached parsed Ed25519 key for single-key Ed25519 authorities.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn single_ed25519_key(&self) -> Option<iroha_crypto::Ed25519ParsedPublicKey> {
        *self
            .single_ed25519_key
            .get_or_init(|| self.external().and_then(Self::parsed_single_ed25519_key))
    }
    /// Return prepared metadata for an external transaction.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn prepared_metadata(&self) -> Option<PreparedTransactionMetadata> {
        let TransactionEntrypoint::External(signed) = self.entrypoint() else {
            return None;
        };
        let payload_hash = *self
            .payload_hash
            .get_or_init(|| self.external().map(|signed| HashOf::new(signed.payload())))
            .as_ref()?;
        let single_ed25519_key = *self
            .single_ed25519_key
            .get_or_init(|| self.external().and_then(Self::parsed_single_ed25519_key));
        let mut metadata = PreparedTransactionMetadata::with_derivation(
            PreparedIdentities {
                signed_hash: signed.hash(),
                stateless_cache_key: StatelessValidationCacheKey::new(signed),
                entrypoint_hash: self.hash_as_entrypoint(),
                payload_hash,
            },
            self.encoded_len(),
            prepare_metadata_depths(self.metadata()?).ok(),
            single_ed25519_key
                .map(PreparedEd25519Key::decoded)
                .unwrap_or_default(),
        );
        metadata.signed_bytes = self.signed_bytes();
        metadata.entrypoint_bytes = Some(self.entrypoint_bytes());
        Some(metadata)
    }
    /// Return signed cache metadata only for an original External fixture.
    #[cfg(test)]
    pub(crate) fn stateless_cache_metadata(&self) -> Option<PreparedTransactionMetadata> {
        let TransactionEntrypoint::External(signed) = self.entrypoint() else {
            return None;
        };
        let payload_hash = *self
            .payload_hash
            .get_or_init(|| Some(HashOf::new(signed.payload())))
            .as_ref()?;
        let single_ed25519_key = *self
            .single_ed25519_key
            .get_or_init(|| Self::parsed_single_ed25519_key(signed));
        Some(PreparedTransactionMetadata::with_derivation(
            PreparedIdentities {
                signed_hash: signed.hash(),
                stateless_cache_key: StatelessValidationCacheKey::new(signed),
                entrypoint_hash: self.hash_as_entrypoint(),
                payload_hash,
            },
            self.encoded_len(),
            prepare_metadata_depths(self.metadata()?).ok(),
            single_ed25519_key
                .map(PreparedEd25519Key::decoded)
                .unwrap_or_default(),
        ))
    }
    /// Borrow the transaction authority account identifier when present.
    #[must_use]
    pub fn authority_opt(&self) -> Option<&AccountId> {
        self.entrypoint().authority_opt()
    }
    /// Entry-point metadata when present.
    #[must_use]
    pub fn metadata(&self) -> Option<&Metadata> {
        self.entrypoint().metadata()
    }
    /// Signed creation timestamp, or zero for carriers without one.
    /// Queue expiry uses only the signed projection or a local commitment residence time.
    #[must_use]
    pub fn creation_time(&self) -> Duration {
        match self.entrypoint() {
            TransactionEntrypoint::External(entrypoint) => entrypoint.creation_time(),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => Duration::ZERO,
            TransactionEntrypoint::SealedReveal(entrypoint) => {
                entrypoint.signed_transaction().creation_time()
            }
        }
    }
    /// Entry-point TTL when one exists.
    #[must_use]
    pub fn time_to_live(&self) -> Option<Duration> {
        self.external().and_then(SignedTransaction::time_to_live)
    }
    /// Borrow a source after the same explicit-time envelope/signature admission.
    /// The applying owner separately authenticates any historical time authority.
    ///
    /// `signature_prechecked` is the receipt static validation of the same block left for
    /// this input, if it verified the input's signature. Only a receipt for this exact signed
    /// envelope skips the cryptographic check, and only that check: any other receipt leaves
    /// the signature to be verified here. Algorithm, limit, network and expiry admission
    /// still run here, because block-start effects may change the parameters they read.
    pub(crate) fn accept_borrowed_entrypoint_at_time(
        tx: &'tx TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        validation_time: Duration,
        signature_prechecked: Option<crate::block::valid::VerifiedSignature>,
    ) -> Result<Self, AcceptTransactionFail> {
        let admitted = AdmittedEntrypoint::validate(
            tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            validation_time,
            signature_prechecked,
        )?;
        Ok(Self::from_entrypoint(Cow::Borrowed(admitted.entrypoint()))
            .with_validation_time(validation_time))
    }

    /// Project a previously accepted owner for immediate overlay execution.
    pub(crate) fn admitted(&self) -> AdmittedEntrypoint<'_> {
        AdmittedEntrypoint(self.entrypoint())
    }
}

/// The frozen network plan already holds the original block and its clock.
/// Keep only the checked input borrow in each successful slot. This owner has
/// no owned variant, detached hash, queue caches or independent time authority.
#[derive(Debug)]
pub(crate) struct AdmittedEntrypoint<'tx>(&'tx TransactionEntrypoint);

impl<'tx> AdmittedEntrypoint<'tx> {
    /// Lend the completed check to an attempt that can never apply. The slot
    /// keeps its own admission for the one execution of the input.
    pub(crate) fn lend(&self) -> Self {
        Self(self.0)
    }

    /// Run the same explicit-time check as full borrowed transaction admission.
    pub(crate) fn validate(
        tx: &'tx TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        validation_time: Duration,
        signature_prechecked: Option<crate::block::valid::VerifiedSignature>,
    ) -> Result<Self, AcceptTransactionFail> {
        AcceptedTransaction::<'static>::validate_entrypoint_with_signature_check(
            tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            validation_time,
            signature_prechecked,
        )?;
        Ok(Self(tx))
    }

    /// Only an external source can be admitted by the genesis authority.
    pub(crate) fn validate_genesis(
        input: &'tx TransactionEntrypoint,
        max_clock_drift: Duration,
        account: &AccountId,
        time: Duration,
    ) -> Option<Result<Self, AcceptTransactionFail>> {
        let TransactionEntrypoint::External(signed) = input else {
            return None;
        };
        Some(
            AcceptedTransaction::validate_genesis_with_now(signed, max_clock_drift, account, time)
                .map(|()| Self(input)),
        )
    }

    /// Borrow exactly the entrypoint admitted by this owner.
    pub(crate) fn entrypoint(&self) -> &'tx TransactionEntrypoint {
        self.0
    }
}

impl AcceptedTransaction<'static> {
    fn validate_entrypoint_with_now(
        tx: &TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
    ) -> Result<(), AcceptTransactionFail> {
        Self::validate_entrypoint_with_signature_check(
            tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
            None,
        )
    }
    fn validate_entrypoint_with_signature_check(
        tx: &TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        now: Duration,
        signature_prechecked: Option<crate::block::valid::VerifiedSignature>,
    ) -> Result<(), AcceptTransactionFail> {
        let signature_check =
            || signature_prechecked.map_or(SignatureCheck::Verify, SignatureCheck::Verified);
        match tx {
            // A signerless ballot has no stateless verdict but its wire bound `E_wire`. Its
            // framing, network, scope, stamp and proof are decided against its scope's board:
            // by the ordered admission checks before it enters a queue, and by block
            // execution, where an invalid ballot invalidates its block and is never committed
            // as a rejection (`specs/parliament_private_ballot_design.md` §3.6).
            TransactionEntrypoint::AnonymousBallot(_) => {
                Self::anonymous_ballot_wire_within_cap(Self::entrypoint_encoded_len(tx))?;
            }
            TransactionEntrypoint::External(signed) => {
                Self::validate_with_now_and_signature_check(
                    Candidate::bare(signed),
                    expected_network_id,
                    max_clock_drift,
                    limits,
                    admission_policy,
                    now,
                    signature_check(),
                )?;
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                validate_sealed_commitment_stateless(
                    commitment,
                    expected_network_id,
                    limits,
                    admission_policy,
                )?;
            }
            TransactionEntrypoint::SealedReveal(reveal) => {
                Self::validate_with_now_and_signature_check(
                    Candidate::bare(reveal.signed_transaction()),
                    expected_network_id,
                    max_clock_drift,
                    limits,
                    admission_policy,
                    now,
                    signature_check(),
                )?;
            }
        }
        Ok(())
    }
    /// Accept genesis transaction. Transition from [`SignedTransaction`] to [`AcceptedTransaction`].
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`]
    pub fn accept_genesis(
        tx: SignedTransaction,
        max_clock_drift: Duration,
        genesis_account: &AccountId,
    ) -> Result<Self, AcceptTransactionFail> {
        let now = current_unix_time();
        Self::validate_genesis_with_now(&tx, max_clock_drift, genesis_account, now)?;
        Ok(Self::from_external_with_hot_cache(tx).with_validation_time(now))
    }
    /// Accept transaction. Transition from [`SignedTransaction`] to [`AcceptedTransaction`].
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`]
    pub fn accept(
        tx: SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<Self, AcceptTransactionFail> {
        let (now, nts_snapshot) = capture_network_admission();
        Self::validate_with_now(
            &tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        enforce_nts_health_for_time_sensitive(&tx, nts_snapshot)?;
        Ok(Self::from_external_with_hot_cache(tx).with_validation_time(now))
    }
    /// Accept transaction using caller-provided canonical signed-transaction bytes.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    #[cfg(test)]
    pub(crate) fn accept_with_canonical_signed_bytes(
        tx: SignedTransaction,
        signed_bytes: Arc<Vec<u8>>,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<Self, AcceptTransactionFail> {
        let (now, nts_snapshot) = capture_network_admission();
        Self::validate_with_now(
            &tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        enforce_nts_health_for_time_sensitive(&tx, nts_snapshot)?;
        Ok(Self::from_external_with_cached_bytes(tx, Some(signed_bytes)).with_validation_time(now))
    }
    /// Accept transaction using a caller-provided [`TimeSource`] for envelope checks.
    ///
    /// Time-sensitive instruction policy is still evaluated from one live NTS
    /// snapshot; the caller-provided clock is intentionally used only for the
    /// creation-time and TTL checks.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`]
    pub fn accept_with_time_source(
        tx: SignedTransaction,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        time_source: &TimeSource,
    ) -> Result<Self, AcceptTransactionFail> {
        let now = time_source.get_unix_time();
        Self::validate_with_now(
            &tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        enforce_nts_health_for_time_sensitive(&tx, crate::time::admission_snapshot())?;
        Ok(Self::from_external_with_hot_cache(tx).with_validation_time(now))
    }
    /// Accept any directly submitted transaction entrypoint.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    pub fn accept_entrypoint(
        tx: TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
    ) -> Result<Self, AcceptTransactionFail> {
        let (now, nts_snapshot) = capture_network_admission();
        Self::validate_entrypoint_with_now(
            &tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            now,
        )?;
        enforce_nts_health_for_entrypoint(&tx, nts_snapshot)?;
        Ok(match tx {
            TransactionEntrypoint::External(signed) => Self::from_external_with_hot_cache(signed),
            other => Self::from_entrypoint(Cow::Owned(other)),
        }
        .with_validation_time(now))
    }
    /// Admit a test-chain or queue fixture at one explicit validation instant.
    ///
    /// Fixtures run the same chain, signature, crypto-policy, clock, and limit checks as
    /// ingress with their own clock. Live NTS health is not part of this fixture operation;
    /// production ingress captures and enforces its actual NTS admission snapshot.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn accept_entrypoint_at_time(
        tx: TransactionEntrypoint,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        validation_time: Duration,
    ) -> Result<Self, AcceptTransactionFail> {
        Self::validate_entrypoint_with_now(
            &tx,
            expected_network_id,
            max_clock_drift,
            limits,
            admission_policy,
            validation_time,
        )?;
        Ok(match tx {
            TransactionEntrypoint::External(signed) => Self::from_external_with_hot_cache(signed),
            other => Self::from_entrypoint(Cow::Owned(other)),
        }
        .with_validation_time(validation_time))
    }
}
/// The owner of one decoded gossip entrypoint, its canonical payload frame and, for an external
/// transaction, that transaction's prepared metadata, framing only
/// (`specs/account_id_commitment.md` section 9.4, D1 and D3).
#[derive(Debug)]
pub(crate) struct PreparedGossipEntrypoint {
    entrypoint: TransactionEntrypoint,
    payload: Arc<Vec<u8>>,
    signed: Option<PreparedTransactionMetadata>,
    /// Non-external identity retained by the same owner that ran the gate.
    outer_hash: OnceLock<HashOf<TransactionEntrypoint>>,
    /// The checked ballot type cannot represent an over-cap frame. Supply that count to
    /// one test owner so the actual gossip branch can exercise its defensive refusal.
    #[cfg(test)]
    ballot_wire_len_for_test: Option<usize>,
}
/// A gossip entrypoint that passed its gate ([`PreparedGossipEntrypoint::gate`]): its identity,
/// derived only now, and for an external transaction the proof that its checks before step S
/// passed.
pub(crate) struct GossipChecked<'s> {
    /// The entrypoint's identity.
    pub(crate) entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// The external transaction's proof; `None` for every other kind.
    pub(crate) signed: Option<PreSignatureChecked<'s>>,
}
impl PreparedGossipEntrypoint {
    /// Decode one gossip item together with its own canonical frame.
    ///
    /// # Errors
    /// Propagates the original peer frame decoder refusal.
    pub(crate) fn decode(
        item: crate::gossiper::GossipTransaction,
    ) -> Result<Self, norito::core::Error> {
        let (entrypoint, payload) = item.into_entrypoint_with_payload()?;
        Ok(Self::frame(entrypoint, payload))
    }
    /// Own a decoded gossip entrypoint and its canonical frame. An external transaction is
    /// framed only, its length read from the frame's own length prefix; nothing is hashed.
    #[must_use]
    fn frame(entrypoint: TransactionEntrypoint, payload: Arc<Vec<u8>>) -> Self {
        let signed = match &entrypoint {
            TransactionEntrypoint::External(tx) => Some(
                AcceptedTransaction::prepare_gossip_signed_metadata(tx, Arc::clone(&payload)),
            ),
            _ => None,
        };
        Self {
            entrypoint,
            payload,
            signed,
            outer_hash: OnceLock::new(),
            #[cfg(test)]
            ballot_wire_len_for_test: None,
        }
    }
    /// Run this entrypoint kind's checks that precede its identity at `gate`'s instant
    /// (`specs/account_id_commitment.md` section 9.4, D3), and only if they pass derive its
    /// identity: an external transaction's checks before step S on its own framing, a sealed
    /// reveal's inner transaction's checks before step S, a sealed commitment's checks before
    /// its key is decoded (section 5.6), and an anonymous ballot's wire bound `E_wire`. A
    /// refused entrypoint is never hashed here; its admission refuses it with the same error at
    /// the same instant.
    pub(crate) fn gate(&self, gate: &BatchGate<'_>) -> Option<GossipChecked<'_>> {
        match &self.entrypoint {
            TransactionEntrypoint::External(tx) => {
                let checked = gate.check(Candidate::owned(tx, self.signed.as_ref()?))?;
                let entrypoint_hash = checked.identities()?.entrypoint_hash;
                Some(GossipChecked {
                    entrypoint_hash,
                    signed: Some(checked),
                })
            }
            TransactionEntrypoint::SealedReveal(reveal) => {
                gate.check(Candidate::bare(reveal.signed_transaction()))?;
                Some(GossipChecked {
                    entrypoint_hash: self.identity_after_gate(),
                    signed: None,
                })
            }
            TransactionEntrypoint::SealedCommitment(commitment) => {
                sealed_commitment_checks_before_decode(
                    commitment,
                    gate.expected_network_id,
                    gate.admission_policy?,
                )
                .ok()?;
                Some(GossipChecked {
                    entrypoint_hash: self.identity_after_gate(),
                    signed: None,
                })
            }
            TransactionEntrypoint::AnonymousBallot(_) => {
                let wire_len = AcceptedTransaction::entrypoint_encoded_len(&self.entrypoint);
                #[cfg(test)]
                let wire_len = self.ballot_wire_len_for_test.unwrap_or(wire_len);
                AcceptedTransaction::anonymous_ballot_wire_within_cap(wire_len).ok()?;
                Some(GossipChecked {
                    entrypoint_hash: self.identity_after_gate(),
                    signed: None,
                })
            }
        }
    }
    /// The identity of a sealed or ballot entrypoint whose gate passed: its canonical outer
    /// hash, counted for its authority by the test probe.
    fn identity_after_gate(&self) -> HashOf<TransactionEntrypoint> {
        *self.outer_hash.get_or_init(|| {
            #[cfg(any(test, feature = "iroha-core-tests"))]
            if let Some(authority) = self.entrypoint.authority_opt() {
                admission_work::note_authority(authority, |work| work.identity_hashes += 1);
            }
            self.entrypoint.hash()
        })
    }
    /// Accept this gossip entrypoint at `at` with the step S verdict its batch reached.
    ///
    /// Every admission check runs again, at the batch's instant. An external transaction is
    /// validated as its own candidate and carries the identities its gate derived into its own
    /// metadata. Other kinds reuse only this owner's gated outer hash, when present.
    ///
    /// # Errors
    ///
    /// See [`AcceptTransactionFail`].
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn accept(
        self,
        expected_network_id: &NetworkId,
        max_clock_drift: Duration,
        limits: TransactionParameters,
        admission_policy: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        at: AdmissionTime,
        signature_check: SignatureCheck,
    ) -> Result<AcceptedTransaction<'static>, AcceptTransactionFail> {
        let Self {
            entrypoint,
            payload,
            signed,
            outer_hash,
            #[cfg(test)]
                ballot_wire_len_for_test: _,
        } = self;
        let (now, nts_snapshot) = (at.now, at.nts);
        let entrypoint_hash = match (&entrypoint, signed.as_ref()) {
            (TransactionEntrypoint::External(tx), Some(prepared)) => {
                // A batch verdict reaches step S only (`SignatureCheck`).
                AcceptedTransaction::validate_with_now_and_signature_check(
                    Candidate::owned(tx, prepared),
                    expected_network_id,
                    max_clock_drift,
                    limits,
                    admission_policy,
                    now,
                    signature_check,
                )?;
                None
            }
            _ => {
                AcceptedTransaction::validate_entrypoint_with_now(
                    &entrypoint,
                    expected_network_id,
                    max_clock_drift,
                    limits,
                    admission_policy,
                    now,
                )?;
                outer_hash.into_inner()
            }
        };
        enforce_nts_health_for_entrypoint(&entrypoint, nts_snapshot)?;
        let accepted = AcceptedTransaction::from_entrypoint_with_cached_entrypoint_bytes(
            entrypoint,
            payload,
            entrypoint_hash,
        );
        if let Some(prepared) = signed {
            let _ = accepted.encoded_len.set(prepared.encoded_len);
            if let Some(identities) = prepared.derived_identities() {
                let _ = accepted.payload_hash.set(Some(identities.payload_hash));
                let _ = accepted.entrypoint_hash.set(identities.entrypoint_hash);
            }
            if let Some(key) = prepared.single_ed25519_key.decoded_key() {
                let _ = accepted.single_ed25519_key.set(Some(key));
            }
            if let Some(signed_bytes) = prepared.signed_bytes {
                let _ = accepted.signed_bytes.set(Some(signed_bytes));
            }
            if let Some(entrypoint_bytes) = prepared.entrypoint_bytes {
                let _ = accepted.entrypoint_bytes.set(entrypoint_bytes);
            }
        }
        Ok(accepted.with_validation_time(now))
    }
}
impl StateBlock<'_> {
    /// Carry bounded confidential work from one live overlay into block totals.
    pub(crate) fn account_confidential_work_v1(
        &mut self,
        operations: u32,
        verify_calls: u32,
        proof_bytes: u64,
        confidential_gas: u64,
    ) {
        self.zk_confidential_ops_in_block =
            self.zk_confidential_ops_in_block.saturating_add(operations);
        self.zk_verify_calls_in_block = self.zk_verify_calls_in_block.saturating_add(verify_calls);
        self.zk_proof_bytes_in_block = self.zk_proof_bytes_in_block.saturating_add(proof_bytes);
        self.confidential_gas_used_in_block = self
            .confidential_gas_used_in_block
            .saturating_add(confidential_gas);
    }
    /// Stage the original prevalidated penalties without choosing an apply owner.
    pub(crate) fn stage_rejected_governance_ballot_penalties_v1(
        penalty_tx: &mut StateTransaction<'_, '_>,
        penalties: &[crate::state::DeferredGovernanceBallotPenaltyV1],
    ) -> Result<(), TransactionRejectionReason> {
        for penalty in penalties {
            crate::smartcontracts::isi::world::isi::apply_deferred_governance_ballot_penalty_v1(
                penalty, penalty_tx,
            )
            .map_err(|error| {
                TransactionRejectionReason::Validation(ValidationFail::InternalError(format!(
                    "failed to commit deferred governance ballot penalty: {error}"
                )))
            })?;
        }
        Ok(())
    }
    /// Validate stateful admission rules that must hold before transaction execution.
    ///
    /// This helper intentionally does not execute instructions or apply state. Callers must only
    /// commit the returned sequence after the transaction itself succeeds.
    /// Physical policy uses the captured source capability independently of the native execution
    /// route. Only an authenticated genesis input may omit runtime fraud-assessment metadata.
    pub(crate) fn validate_stateful_admission(
        input: &crate::executor::ExecutionFeeInput<'_>,
        state_transaction: &mut StateTransaction<'_, '_>,
        routing_decision: crate::queue::RoutingDecision,
        policy_route: &CapturedNetworkPolicyRoute,
        genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
    ) -> Result<StatefulAdmission, TransactionRejectionReason> {
        let tx = input.transaction();
        if let Some(genesis) = genesis {
            genesis
                .validate(tx, state_transaction)
                .map_err(reject_not_permitted)?;
        }
        let authority = tx.authority();
        if code::is_historical_contract_subject(&state_transaction.world, authority) {
            warn!(
                authority = %authority,
                "deployed contract subjects cannot sign transactions directly"
            );
            return Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(CONTRACT_SUBJECT_DIRECT_SIGN_REJECTION.into()),
            ));
        }
        let authority_exists = state_transaction.world.accounts.get(authority).is_some();
        let allow_unregistered_authority =
            !authority_exists && absent_authority_admitted(state_transaction, tx, authority)?;
        // Multisig propose/approve envelopes may use an unmaterialized authority because
        // authorization is derived from multisig membership rather than account storage. All
        // other transactions must originate from an existing account.
        if !authority_exists && !allow_unregistered_authority {
            return Err(TransactionRejectionReason::AccountDoesNotExist(
                FindError::Account(authority.clone()),
            ));
        }
        if let Executable::Instructions(instructions) = tx.instructions()
            && instructions.is_empty()
        {
            return Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(
                    "Transaction must contain at least one instruction".to_owned(),
                ),
            ));
        }
        let (require_height_ttl, require_sequence) = {
            let params = state_transaction.world.parameters();
            (
                params.transaction.require_height_ttl,
                params.transaction.require_sequence,
            )
        };
        let expires_at_height = tx.expires_at_height().map_err(|err| {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "Transaction metadata `expires_at_height` must be an unsigned integer: {err}"
            )))
        })?;
        let tx_sequence_value = tx.tx_sequence().map_err(|err| {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "Transaction metadata `tx_sequence` must be an unsigned integer: {err}"
            )))
        })?;
        if require_height_ttl && expires_at_height.is_none() {
            return Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(
                    "Transaction metadata `expires_at_height` is required by configuration".into(),
                ),
            ));
        }
        if let Some(expiry) = expires_at_height {
            let current_height = state_transaction.block_height();
            if current_height >= expiry {
                return Err(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted(format!(
                        "Transaction expired at height {expiry}; current height is {current_height}"
                    )),
                ));
            }
        }
        let mut sequence_to_commit = None;
        if let Some(seq) = tx_sequence_value {
            let previous = state_transaction.world.tx_sequences.get(authority).copied();
            if let Some(prev) = previous {
                if seq <= prev {
                    if require_sequence {
                        return Err(TransactionRejectionReason::Validation(
                            ValidationFail::NotPermitted(format!(
                                "Transaction sequence {seq} for {authority} must exceed previous {prev}"
                            )),
                        ));
                    }
                } else {
                    sequence_to_commit = Some(seq);
                }
            } else {
                sequence_to_commit = Some(seq);
            }
        } else if require_sequence {
            return Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(
                    "Transaction metadata `tx_sequence` is required by configuration".into(),
                ),
            ));
        }
        #[cfg(feature = "telemetry")]
        let telemetry_handle: Option<&StateTelemetry> = Some(state_transaction.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let telemetry_handle: Option<&StateTelemetry> = None;
        // No account mutation intervenes between the original lookup and
        // this gate. Keep the multisig state and controller checks live.
        if authority_exists {
            let local_key;
            let key = match state_transaction
                .prepared_transfer_digests
                .multisig_path(authority)
            {
                Some(path) => path,
                None => {
                    local_key =
                        crate::smartcontracts::isi::multisig::multisig_account_state_key(authority);
                    local_key.as_ref()
                }
            };
            let has_multisig_state = state_transaction
                .world
                .smart_contract_state
                .get(key)
                .is_some();
            // The policy lives only in the controller record (`specs/account_id_commitment.md`
            // section 7.3); no metadata marks an account multisig.
            let has_multisig_controller =
                authority.class() == iroha_data_model::account::AccountClass::Multisig;
            // Only a multisig account's transaction needs the envelope answer.
            if (has_multisig_state || has_multisig_controller)
                && !multisig_envelopes_only(state_transaction, tx)?
            {
                warn!(
                    authority = %authority,
                    "multisig accounts cannot sign transactions directly"
                );
                #[cfg(feature = "telemetry")]
                if let Some(telemetry) = telemetry_handle {
                    crate::telemetry::record_social_rejection(telemetry, "multisig_direct_sign");
                }
                return Err(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted(MULTISIG_DIRECT_SIGN_REJECTION.into()),
                ));
            }
        }
        let physical = policy_route
            .for_signed(tx, state_transaction, routing_decision)
            .map_err(|error| match error {
                ExecutionAttemptError::Rejected(error) => error,
                ExecutionAttemptError::Deferred(reason) => TransactionRejectionReason::Validation(
                    state_transaction.defer_execution(reason),
                ),
            })?
            .decision();
        state_transaction.current_lane_id = Some(routing_decision.lane_id);
        state_transaction.current_dataspace_id = Some(routing_decision.dataspace_id);
        state_transaction.world.current_dataspace_id = Some(routing_decision.dataspace_id);
        crate::executor::reject_committed_direct_payment(state_transaction, tx).map_err(
            |error| {
                TransactionRejectionReason::Validation(
                    state_transaction.attempt_error_to_validation_fail(error),
                )
            },
        )?;
        crate::executor::validate_transaction_fee_admission(state_transaction, input)
            .map_err(TransactionRejectionReason::Validation)?;
        if let Err(error) =
            crate::validation_fee::enforce_validation_fee_admission(tx, state_transaction)
        {
            return Err(match error {
                crate::execution_attempt::ExecutionAttemptError::Rejected(error) => error,
                crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                    TransactionRejectionReason::Validation(
                        state_transaction.defer_execution(reason),
                    )
                }
            });
        }
        let lane_assignment = LaneAssignment {
            lane_id: physical.lane_id,
            dataspace_id: physical.dataspace_id,
            dataspace_catalog: &state_transaction.nexus.dataspace_catalog,
        };
        match enforce_lane_policies(tx, state_transaction, &lane_assignment) {
            Ok(()) => {}
            Err(ExecutionAttemptError::Rejected(error)) => return Err(error),
            Err(ExecutionAttemptError::Deferred(original)) => {
                return Err(TransactionRejectionReason::Validation(
                    state_transaction.defer_execution(original),
                ));
            }
        }
        if genesis.is_none() {
            match enforce_fraud_policy(
                state_transaction.fraud_monitoring,
                tx.metadata(),
                telemetry_handle,
                &lane_assignment,
            ) {
                Ok(()) => {}
                Err(ExecutionAttemptError::Rejected(error)) => return Err(error),
                Err(ExecutionAttemptError::Deferred(original)) => {
                    return Err(TransactionRejectionReason::Validation(
                        state_transaction.defer_execution(original),
                    ));
                }
            }
        }
        let faucet_claim_to_commit = staged_faucet_claim_consumption(tx, state_transaction)
            .map_err(TransactionRejectionReason::Validation)?;
        Ok(StatefulAdmission {
            allow_unregistered_authority,
            sequence_to_commit,
            faucet_claim_to_commit,
        })
    }
    /// Execute admission, business logic and callbacks in the caller's overlay.
    ///
    /// The caller owns rollback, rejection penalties/fees and the output fit check
    /// before applying any successful business changes. This method never applies
    /// the overlay. Returns the trigger sequence, a deterministic rejection, or a
    /// non-serializable local refusal before any completed-output settlement.
    #[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
    pub(crate) fn execute_accepted_transaction_in_overlay(
        tx: AdmittedEntrypoint<'_>,
        state_transaction: &mut StateTransaction<'_, '_>,
        ivm_cache: &mut IvmCache,
        routing_decision: crate::queue::RoutingDecision,
        policy_route: &CapturedNetworkPolicyRoute,
        genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
    ) -> Result<DataTriggerSequence, ExecutionAttemptError<TransactionRejectionReason>> {
        state_transaction
            .ensure_execution_ready()
            .map_err(ExecutionAttemptError::Deferred)?;
        if matches!(tx.entrypoint(), TransactionEntrypoint::AnonymousBallot(_)) {
            return Err(ExecutionAttemptError::Deferred(
                anonymous_ballot_outside_its_owner(),
            ));
        }
        state_transaction.genesis_execution_scope = None;
        if genesis.is_some() && !matches!(tx.entrypoint(), TransactionEntrypoint::External(_)) {
            return Err(
                reject_not_permitted("genesis admission requires an external input").into(),
            );
        }
        let signed = match tx.entrypoint() {
            TransactionEntrypoint::SealedCommitment(commitment) => {
                return Self::validate_sealed_transaction_commitment(commitment, state_transaction);
            }
            TransactionEntrypoint::SealedReveal(reveal) => {
                return Self::validate_sealed_transaction_reveal(
                    reveal,
                    state_transaction,
                    ivm_cache,
                    routing_decision,
                    policy_route,
                );
            }
            TransactionEntrypoint::External(signed) => signed,
            TransactionEntrypoint::AnonymousBallot(_) => {
                return Err(ExecutionAttemptError::Deferred(
                    anonymous_ballot_outside_its_owner(),
                ));
            }
        };
        Self::execute_signed_transaction_in_overlay(
            signed,
            state_transaction,
            ivm_cache,
            routing_decision,
            policy_route,
            genesis,
            true,
        )
    }
    /// Execute the exact external or authenticated reveal-inner signed owner.
    /// Outer route and rollback custody remain with the accepted entrypoint caller.
    /// Only the direct external source may enter the all-four repair boundary.
    #[allow(clippy::too_many_lines)]
    fn execute_signed_transaction_in_overlay(
        signed: &SignedTransaction,
        state_transaction: &mut StateTransaction<'_, '_>,
        ivm_cache: &mut IvmCache,
        routing_decision: crate::queue::RoutingDecision,
        policy_route: &CapturedNetworkPolicyRoute,
        genesis: Option<&crate::block::AuthenticatedGenesisTransaction>,
        external_entrypoint: bool,
    ) -> Result<DataTriggerSequence, ExecutionAttemptError<TransactionRejectionReason>> {
        state_transaction.genesis_execution_scope = None;
        state_transaction
            .ensure_execution_ready()
            .map_err(ExecutionAttemptError::Deferred)?;
        // The first instruction-dependent step of validation (`specs/live_runtime_upgrades.md`
        // §5.2): stop at the first top-level envelope execution can never apply (its wire ID
        // unbound, or the envelope kept opaque), before stateful admission, fee and policy checks
        // that depend on what an instruction is. A release that knows the wire ID and one that
        // kept the envelope opaque commit the same rejection.
        // TODO(§5.2): the policy route the caller captured is still derived from instruction
        // types; an addition's instruction must route like an unknown one until it activates.
        if external_entrypoint {
            crate::runtime::sorafs_repair::prepare_signed_boundary(state_transaction, signed)
                .map_err(|error| {
                    ExecutionAttemptError::from(TransactionRejectionReason::Validation(error))
                })?;
            crate::runtime::taira_activation::prepare_signed_boundary(state_transaction, signed)
                .map_err(|error| {
                    ExecutionAttemptError::from(TransactionRejectionReason::Validation(error))
                })?;
            crate::runtime::taira_keyed_state::prepare_signed_boundary(state_transaction, signed)
                .map_err(|error| {
                ExecutionAttemptError::from(TransactionRejectionReason::Validation(error))
            })?;
        }
        let carrier_admitted = external_entrypoint
            && crate::runtime::generic_carriers::admission::admit(
                &state_transaction.world,
                state_transaction.block_height(),
                signed.instructions(),
            )
            .map_err(|error| error.map_rejection(TransactionRejectionReason::Validation))?;
        if state_transaction.taira_activation_entrypoint.is_none()
            && state_transaction.taira_keyed_state_entrypoint.is_none()
            && !carrier_admitted
        {
            crate::runtime::envelope::admit_envelopes(
                state_transaction.world.runtime_selection.get(),
                state_transaction.block_height(),
                signed.instructions(),
            )
            .map_err(|error| {
                ExecutionAttemptError::from(TransactionRejectionReason::Validation(error))
            })?;
        }
        let signed = &crate::executor::ExecutionFeeInput::new(signed);
        let admission = Self::validate_stateful_admission(
            signed,
            state_transaction,
            routing_decision,
            policy_route,
            genesis,
        )?;
        let tx = signed.transaction();
        state_transaction.genesis_execution_scope =
            policy_route.genesis_execution_scope(tx, state_transaction, genesis)?;
        let authority = tx.authority().clone();
        let allow_unregistered_authority = admission.allow_unregistered_authority;
        match tx.instructions() {
            Executable::ContractCall(call) => {
                if crate::executor::transaction_gas_limit(tx).is_none() {
                    return Err(TransactionRejectionReason::Validation(
                        ValidationFail::NotPermitted(
                            "missing gas limit in fee payment intent".to_owned(),
                        ),
                    )
                    .into());
                }
                code::ensure_contract_execution_allowed(
                    &state_transaction.world,
                    &call.contract_address,
                    state_transaction.block_height(),
                )
                .map_err(|reason| {
                    TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason))
                })?;
                let (code_hash, code_bytes) =
                    code::fetch_bound_contract_program(state_transaction, &call.contract_address)
                        .map_err(|error| {
                            error.map_rejection(TransactionRejectionReason::Validation)
                        })?
                        .ok_or_else(|| {
                            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                                format!(
                                    "contract instance `{}` not found in WSV",
                                    call.contract_address
                                ),
                            ))
                        })?;
                crate::executor::ensure_contract_invocation_code_hash(call, code_hash)
                    .map_err(TransactionRejectionReason::Validation)?;
                let contract_address = Some(call.contract_address.clone());
                Self::validate_ivm(
                    authority.clone(),
                    state_transaction,
                    &IvmBytecode::from_compiled(code_bytes),
                    None,
                    contract_address,
                    ivm_cache,
                )?;
            }
            Executable::Ivm(bytes) => {
                if crate::executor::transaction_gas_limit(tx).is_none() {
                    return Err(TransactionRejectionReason::Validation(
                        ValidationFail::NotPermitted(
                            "missing gas limit in fee payment intent".to_owned(),
                        ),
                    )
                    .into());
                }
                Self::validate_ivm(
                    authority.clone(),
                    state_transaction,
                    bytes,
                    Some(tx.metadata()),
                    None,
                    ivm_cache,
                )?;
            }
            _ => {}
        }
        debug!(tx=%tx.hash_as_entrypoint(), "Validating transaction");
        Self::validate_transaction_with_runtime_executor(signed, state_transaction, ivm_cache)?;
        if let Some(original) = genesis {
            original
                .schedule_keyed_state(signed.transaction(), state_transaction)
                .map_err(|error| error.map_rejection(reject_not_permitted))?;
        }
        let trigger_sequence = if allow_unregistered_authority {
            debug!(
                authority = %authority,
                "transaction authority is not materialized; skipping data trigger dispatch"
            );
            DataTriggerSequence::default()
        } else {
            debug!("Transaction validated successfully; processing data triggers");
            let trigger_result = state_transaction.execute_data_triggers_dfs(&authority);
            state_transaction
                .ensure_execution_ready()
                .map_err(ExecutionAttemptError::Deferred)?;
            let trigger_sequence = trigger_result?;
            debug!("Data triggers executed successfully");
            trigger_sequence
        };
        crate::retail_fee::finalize(state_transaction)?;
        if genesis.is_none() {
            // All instructions and callbacks have completed in this disposable overlay.
            // Authenticated genesis is checked once after its complete signed batch.
            crate::resource_coherence::validate_invocation_policy(
                &state_transaction.world,
                state_transaction.block_height(),
            )
            .map_err(|error| {
                error.map_rejection(
                    crate::resource_coherence::PolicyCoherenceError::into_transaction_rejection,
                )
            })?;
        }
        if let Some(seq) = admission.sequence_to_commit {
            state_transaction
                .world
                .tx_sequences
                .insert(authority.clone(), seq);
        }
        commit_faucet_claim_consumption(state_transaction, &admission);
        Ok(trigger_sequence)
    }
    fn validate_sealed_transaction_commitment(
        commitment: &SignedSealedTransactionCommitment,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<DataTriggerSequence, ExecutionAttemptError<TransactionRejectionReason>> {
        validate_sealed_commitment_stateless(
            commitment,
            &state_transaction.network_id,
            state_transaction.world.parameters().transaction(),
            state_transaction.crypto_admission_policy().map_err(|_| {
                ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
                )
            })?,
        )
        .map_err(execution_attempt_from_admission_failure)?;
        let payload = commitment.payload();
        let height = state_transaction._curr_block.height().get();
        if payload.reveal_after_height <= height {
            return Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(format!(
                    "sealed transaction reveal_after_height {} must be greater than commit height {height}",
                    payload.reveal_after_height
                )),
            ).into());
        }
        let key = sealed_commitment_state_key(&payload.commitment);
        if state_transaction
            .world
            .smart_contract_state
            .get(&key)
            .is_some()
        {
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "sealed transaction commitment already exists".into(),
                ))
                .into(),
            );
        }
        let record = PendingSealedTransactionCommitment {
            payload: payload.clone(),
            commit_height: height,
            commit_index: state_transaction.current_entrypoint_index.unwrap_or(0),
        };
        let bytes = norito::to_bytes(&record).map_err(sealed_state_encode_error)?;
        state_transaction
            .world
            .smart_contract_state
            .insert(key, bytes);
        Ok(DataTriggerSequence::default())
    }
    fn validate_sealed_transaction_reveal(
        reveal: &SealedTransactionReveal,
        state_transaction: &mut StateTransaction<'_, '_>,
        ivm_cache: &mut IvmCache,
        routing_decision: crate::queue::RoutingDecision,
        policy_route: &CapturedNetworkPolicyRoute,
    ) -> Result<DataTriggerSequence, ExecutionAttemptError<TransactionRejectionReason>> {
        let key = sealed_commitment_state_key(&reveal.commitment);
        let Some(record) =
            pending_sealed_record(state_transaction.world.smart_contract_state.get(&key))
                .map_err(ExecutionAttemptError::Deferred)?
        else {
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "sealed transaction commitment is not pending".into(),
                ))
                .into(),
            );
        };
        let height = state_transaction._curr_block.height().get();
        validate_sealed_reveal_authentication(reveal, &record, height)?;
        let signed = reveal.signed_transaction();
        state_transaction.world.smart_contract_state.remove(key);
        // The outer entrypoint's route was authenticated before the reveal was opened. Preserve it
        // for the inner signed transaction so policy drift cannot replace the committed lane.
        Self::execute_signed_transaction_in_overlay(
            signed,
            state_transaction,
            ivm_cache,
            routing_decision,
            policy_route,
            None,
            false,
        )
    }
    #[allow(clippy::too_many_lines, clippy::needless_pass_by_value)]
    fn validate_ivm(
        authority: AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
        contract: &IvmBytecode,
        transaction_metadata: Option<&Metadata>,
        deploy_target: Option<iroha_data_model::smart_contract::ContractAddress>,
        ivm_cache: &mut IvmCache,
    ) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
        // Parse and cache metadata + derived hashes.
        let bytes = contract.as_ref();
        let profile =
            crate::smartcontracts::ivm::profile::resolve_artifact(&state_transaction.world, bytes);
        let summary = ivm_cache
            .summarize_executable_for_profile(bytes, profile.id())
            .map_err(|error| {
                let error = match ExecutionDeferred::try_from_vm_error(error) {
                    Ok(owner) => return ExecutionAttemptError::Deferred(owner),
                    Err(error) => error,
                };
                let failure = match error {
                    ivm::VMError::Trap(VmTrap::UnknownSyscall(number)) => {
                        ValidationFail::NotPermitted(format!(
                            "unknown syscall number 0x{number:02x} for abi_version 1"
                        ))
                    }
                    error => ValidationFail::IvmAdmission(
                        crate::smartcontracts::ivm::projection::admission_error(error),
                    ),
                };
                ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(failure))
            })?;
        let is_contract = matches!(
            &summary,
            crate::smartcontracts::ivm::cache::ExecutableProgramSummary::Contract(_)
        );
        if !is_contract && let Some(metadata) = transaction_metadata {
            crate::smartcontracts::ivm::validate_generic_execution_metadata(metadata)
                .map_err(TransactionRejectionReason::Validation)?;
        }
        let manifest_metadata = transaction_metadata
            .and_then(|metadata| metadata.get(&*CONTRACT_MANIFEST_METADATA_NAME))
            .map(|json| {
                metadata_field::<ContractManifest, _>(json, |_| {
                    TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::ManifestMalformed,
                    ))
                })
            })
            .transpose()?;
        let invalid_address = || {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "invalid gov_contract_address metadata".to_owned(),
            ))
        };
        let metadata_deploy_target = transaction_metadata
            .and_then(|metadata| metadata.get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY))
            .map(|json| metadata_field::<String, _>(json, |_| invalid_address()))
            .transpose()?
            .map(|raw| raw.parse().map_err(|_| invalid_address()))
            .transpose()?;
        let deploy_target = deploy_target.or(metadata_deploy_target);
        let meta = summary.metadata().clone();
        let offset = summary.code_offset();
        // Use the domain-separated full-artifact hash and canonical ABI hash.
        let code_hash = summary.code_hash();
        let artifact_id =
            crate::executor::root_scope::captured_artifact_id(state_transaction, code_hash)
                .map_err(TransactionRejectionReason::Validation)?;
        let abi_hash = summary.abi_hash();
        crate::pipeline::overlay::validate_header_policy(&meta).map_err(|error| {
            TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(error))
        })?;
        // A contract executes only under a host profile its root selected
        // (`specs/live_runtime_upgrades.md` §3.1).
        {
            let active =
                crate::smartcontracts::ivm::active_host_abi_hashes(&state_transaction.world)
                    .map_err(|error| {
                        TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(error))
                    })?;
            if !active.contains(&abi_hash) {
                let expected = active.first().copied().unwrap_or(abi_hash);
                return Err(
                    TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::ManifestAbiHashMismatch(
                            iroha_data_model::executor::ManifestAbiHashMismatchInfo {
                                expected,
                                actual: abi_hash,
                            },
                        ),
                    ))
                    .into(),
                );
            }
        }
        crate::smartcontracts::ivm::validate_zk_trace_bound(
            &meta,
            state_transaction.pipeline.ivm_max_cycles_upper_bound,
        )
        .map_err(|error| {
            TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(error))
        })?;
        // Both summary paths already validated every word and syscall against
        // the resolved profile. Count only the executable suffix. A cache hit
        // must not allocate another decoded stream to recheck the current caps.
        let decoded_bytes = u64::try_from(bytes[offset..].len()).unwrap_or(u64::MAX);
        let inst_cap = state_transaction.pipeline.ivm_max_decoded_instructions;
        let bytes_cap = state_transaction.pipeline.ivm_max_decoded_bytes;
        if inst_cap != 0 {
            let decoded_instr = decoded_bytes / 4; // One 32-bit word per instruction.
            if decoded_instr > inst_cap {
                return Err(TransactionRejectionReason::Validation(
                    ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::DecodedInstructionCountExceeded(
                            iroha_data_model::executor::DecodedInstructionLimitInfo {
                                decoded_instructions: decoded_instr,
                                limit: inst_cap,
                            },
                        ),
                    ),
                ).into());
            }
        }
        if bytes_cap != 0 {
            if decoded_bytes > bytes_cap {
                return Err(
                    TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::DecodedCodeSizeExceeded(
                            iroha_data_model::executor::DecodedCodeSizeLimitInfo {
                                decoded_bytes,
                                limit: bytes_cap,
                            },
                        ),
                    ))
                    .into(),
                );
            }
        }
        // Every present registration binds the complete artifact and its own ABI.
        let stored = crate::smartcontracts::code::registered_manifest::RegisteredManifest::get(
            &state_transaction.world,
            &artifact_id,
        );
        let manifest_error =
            |error| TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(error));
        if is_contract {
            if let Some(manifest) = manifest_metadata.as_ref() {
                crate::smartcontracts::ivm::validate_manifest_hashes(manifest, code_hash, abi_hash)
                    .map_err(manifest_error)?;
            }
            if let Some(manifest) = stored.as_ref() {
                crate::smartcontracts::ivm::validate_manifest_hash_fields(
                    manifest.hashes(),
                    code_hash,
                    abi_hash,
                )
                .map_err(manifest_error)?;
            }
        } else if manifest_metadata.is_some() || stored.is_some() || deploy_target.is_some() {
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                    iroha_data_model::executor::IvmAdmissionError::ManifestMalformed,
                ))
                .into(),
            );
        }
        // Protected namespaces admission (governance gating)
        if let Some(contract_address) = deploy_target {
            let protected = crate::smartcontracts::code::protected_contract_namespaces(
                state_transaction.world.parameters.get(),
            )
            .map_err(|error| {
                error.map_rejection(|error| {
                    TransactionRejectionReason::Validation(ValidationFail::InternalError(format!(
                        "invalid protected-contract namespace policy: {error}"
                    )))
                })
            })?
            .unwrap_or_default();
            if crate::smartcontracts::code::protected_contract_namespaces_cover(
                &protected,
                &contract_address,
                &state_transaction.nexus.dataspace_catalog,
            ) {
                // Require an enacted proposal matching the governed contract address and hashes.
                let want_code = hex::encode(<[u8; 32]>::from(code_hash));
                let want_abi = hex::encode(<[u8; 32]>::from(abi_hash));
                let mut ok = false;
                for (_pid, rec) in state_transaction.world.governance_proposals.iter() {
                    let Some(payload) = rec.as_deploy_contract() else {
                        continue;
                    };
                    if payload.contract_address == contract_address
                        && payload.code_hash.to_hex() == want_code
                        && payload.abi_hash.to_hex() == want_abi
                        && matches!(rec.status, crate::state::GovernanceProposalStatus::Enacted)
                    {
                        ok = true;
                        break;
                    }
                }
                if !ok {
                    #[cfg(feature = "telemetry")]
                    state_transaction
                        .telemetry
                        .record_protected_namespace_enforcement("rejected");
                    return Err(TransactionRejectionReason::Validation(
                        ValidationFail::NotPermitted(
                            "deployment into governed contract address requires enacted governance proposal"
                                .to_owned(),
                        ),
                    ).into());
                }
                #[cfg(feature = "telemetry")]
                state_transaction
                    .telemetry
                    .record_protected_namespace_enforcement("allowed");
            }
        }
        let _ = authority; // reserved for future context-dependent checks
        Ok(())
    }
    /// Validate transaction with runtime executors.
    ///
    /// Note: transaction instructions will be executed on the given `state_transaction`.
    fn validate_transaction_with_runtime_executor(
        input: &crate::executor::ExecutionFeeInput<'_>,
        state_transaction: &mut StateTransaction<'_, '_>,
        ivm_cache: &mut IvmCache,
    ) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
        let authority = input.transaction().authority();
        state_transaction
            .world
            .executor
            .clone()
            .execute_transaction_with_fee_input(state_transaction, authority, input, ivm_cache)
            .map_err(|error| {
                error.map_rejection(|error| {
                    if let ValidationFail::InternalError(msg) = &error {
                        error!(
                            error = msg,
                            "Internal error occurred during transaction validation, \
                         is Runtime Executor correct?"
                        )
                    }
                    error.into()
                })
            })
    }
}
#[cfg(feature = "telemetry")]
static FRAUD_ASSESSMENT_TENANT_KEY: LazyLock<TelemetryName> = LazyLock::new(|| {
    TelemetryName::from_str("fraud_assessment_tenant").expect("static tenant metadata key")
});
#[cfg(feature = "telemetry")]
static FRAUD_ASSESSMENT_SCORE_KEY: LazyLock<TelemetryName> = LazyLock::new(|| {
    TelemetryName::from_str("fraud_assessment_score_bps").expect("static score metadata key")
});
#[cfg(feature = "telemetry")]
static FRAUD_ASSESSMENT_LATENCY_KEY: LazyLock<TelemetryName> = LazyLock::new(|| {
    TelemetryName::from_str("fraud_assessment_latency_ms").expect("static latency metadata key")
});
#[cfg(feature = "telemetry")]
static FRAUD_ASSESSMENT_DISPOSITION_KEY: LazyLock<TelemetryName> = LazyLock::new(|| {
    TelemetryName::from_str("fraud_assessment_disposition")
        .expect("static disposition metadata key")
});
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy)]
enum FraudDisposition {
    Fraud,
    Clean,
}
/// Dataspace routing details needed when enforcing the fraud policy.
pub(crate) struct LaneAssignment<'cfg> {
    /// Lane identifier selected by routing policy.
    pub(crate) lane_id: NexusLaneId,
    /// Dataspace identifier associated with the lane.
    pub(crate) dataspace_id: NexusDataSpaceId,
    /// Catalog used to resolve dataspace metadata.
    pub(crate) dataspace_catalog: &'cfg DataSpaceCatalog,
}
impl LaneAssignment<'_> {
    fn dataspace_label(&self) -> String {
        dataspace_label_from_catalog(self.dataspace_catalog, self.dataspace_id)
    }
}
fn dataspace_label_from_catalog(catalog: &DataSpaceCatalog, id: NexusDataSpaceId) -> String {
    catalog
        .entries()
        .iter()
        .find(|entry| entry.id == id)
        .map_or_else(|| id.as_u64().to_string(), |entry| entry.alias.clone())
}
fn reject_not_permitted(reason: impl Into<String>) -> TransactionRejectionReason {
    TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason.into()))
}
fn reject_lane_policy(alias: &str, reason: impl Into<String>) -> TransactionRejectionReason {
    reject_not_permitted(format!("lane {alias}: {}", reason.into()))
}
fn collect_lane_privacy_proofs(
    tx: &SignedTransaction,
) -> Vec<iroha_data_model::nexus::LanePrivacyProof> {
    // Admission has validated every wrapped carrier. A transaction that
    // bypassed it and holds a malformed carrier contributes no witness, so the
    // lane policy that requires one refuses it.
    tx.lane_privacy_proofs_v1().unwrap_or_default()
}
/// Whether `authority`, absent from world state, may submit `tx` (an exempt shape such as a
/// multisig envelope).
///
/// A local refusal while recognizing a multisig envelope is no verdict on the authority: the
/// deferral is recorded in `state_transaction` instead of `AccountDoesNotExist`.
fn absent_authority_admitted(
    state_transaction: &mut StateTransaction<'_, '_>,
    tx: &SignedTransaction,
    authority: &AccountId,
) -> Result<bool, TransactionRejectionReason> {
    allows_unregistered_authority_with_selection(
        tx.instructions(),
        authority,
        state_transaction.world.runtime_selection.get(),
    )
    .map_err(|reason| {
        TransactionRejectionReason::Validation(state_transaction.defer_execution(reason))
    })
}
/// Whether every instruction of `tx` is a multisig envelope, the only transaction a multisig
/// account may sign directly.
///
/// A local refusal while recognizing an envelope is no verdict: the deferral is recorded in
/// `state_transaction` instead of refusing the multisig account as a direct signer.
fn multisig_envelopes_only(
    state_transaction: &mut StateTransaction<'_, '_>,
    tx: &SignedTransaction,
) -> Result<bool, TransactionRejectionReason> {
    match tx.instructions() {
        Executable::Instructions(instructions) => {
            instructions_allow_multisig_envelope_authority_with_selection(
                instructions,
                state_transaction.world.runtime_selection.get(),
            )
            .map_err(|reason| {
                TransactionRejectionReason::Validation(state_transaction.defer_execution(reason))
            })
        }
        Executable::ContractCall(_)
        | Executable::Batch(_)
        | Executable::IvmProved(_)
        | Executable::Ivm(_) => Ok(false),
    }
}
/// The caller does not call this for a multisig envelope (and defers a local refusal while it
/// recognizes one), so this only counts approvals.
fn enforce_manifest_quorum(
    alias: &str,
    rules: &GovernanceRules,
    tx: &SignedTransaction,
) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
    let Some(quorum) = rules.quorum else {
        return Ok(());
    };
    if quorum <= 1 {
        return Ok(());
    }
    if rules.validators.is_empty() {
        return Ok(());
    }
    let approvals = collect_manifest_approvals(alias, tx)?;
    let validators = canonical_manifest_validators(alias, rules)?;
    let approved = approvals
        .iter()
        .filter(|account| validators.contains(*account))
        .count();
    let required = usize::try_from(quorum).unwrap_or(usize::MAX);
    if approved < required {
        return Err(reject_lane_policy(
            alias,
            format!(
                "lane manifest quorum requires {quorum} validator approvals but {approved} were provided"
            ),
        ).into());
    }
    Ok(())
}
fn collect_manifest_approvals(
    alias: &str,
    tx: &SignedTransaction,
) -> Result<BTreeSet<String>, ExecutionAttemptError<TransactionRejectionReason>> {
    let mut approvals = BTreeSet::new();
    let authority = tx.authority();
    let authority_i105 = authority.canonical_i105().map_err(|err| {
        reject_lane_policy(
            alias,
            format!("failed to encode authority `{authority}` as i105: {err}"),
        )
    })?;
    approvals.insert(authority_i105);
    let metadata = tx.metadata();
    let Some(raw) = metadata.get(&*GOV_APPROVERS_METADATA_KEY) else {
        return Ok(approvals);
    };
    let entries = metadata_field::<Vec<String>, _>(raw, |_| {
        reject_lane_policy(
            alias,
            "`gov_manifest_approvers` metadata must be an array of account identifiers",
        )
    })?;
    for entry in entries {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err(reject_lane_policy(
                alias,
                "`gov_manifest_approvers` metadata entries must not be blank",
            )
            .into());
        }
        let canonical = AccountId::canonicalize(trimmed).map_err(|err| {
            reject_lane_policy(
                alias,
                format!("invalid account id `{trimmed}` in `gov_manifest_approvers`: {err}"),
            )
        })?;
        if !approvals.insert(canonical) {
            return Err(reject_lane_policy(
                alias,
                "`gov_manifest_approvers` metadata must not duplicate approvers",
            )
            .into());
        }
    }
    Ok(approvals)
}
fn canonical_manifest_validators(
    alias: &str,
    rules: &GovernanceRules,
) -> Result<BTreeSet<String>, TransactionRejectionReason> {
    let mut validators = BTreeSet::new();
    for validator in &rules.validators {
        let i105 = validator.canonical_i105().map_err(|err| {
            reject_lane_policy(
                alias,
                format!("failed to encode validator `{validator}` as i105: {err}"),
            )
        })?;
        if !validators.insert(i105) {
            return Err(reject_lane_policy(
                alias,
                "lane manifest validator set contains duplicate validators",
            ));
        }
    }
    Ok(validators)
}
fn tx_contains_runtime_upgrade_instruction(tx: &SignedTransaction) -> bool {
    let contains_runtime_upgrade = |instruction: &InstructionBox| {
        instruction
            .as_any()
            .downcast_ref::<AttestRuntimeSupportV1>()
            .is_some()
            || instruction
                .as_any()
                .downcast_ref::<ContainRuntimeV1>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal>()
                .is_some()
    };
    match tx.instructions() {
        Executable::Instructions(instructions) => instructions.iter().any(contains_runtime_upgrade),
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => contains_runtime_upgrade(instruction),
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => false,
    }
}
fn tx_touches_manifest_protected_namespace_surface(tx: &SignedTransaction) -> bool {
    let metadata = tx.metadata();
    let has_governance_contract_address =
        metadata.get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY).is_some();
    let has_contract_address_hint = metadata.get(&*CONTRACT_ADDRESS_METADATA_KEY).is_some();
    let mut contract_targets_seen = false;
    let mut register_code_seen = false;
    let inspect_instruction = |instruction: &InstructionBox| {
        let is_contract_target = instruction
            .as_any()
            .downcast_ref::<ActivateContractInstance>()
            .is_some()
            || instruction
                .as_any()
                .downcast_ref::<CommitContractDeployment>()
                .is_some()
            || instruction
                .as_any()
                .downcast_ref::<DeactivateContractInstance>()
                .is_some();
        let is_code_registration = if is_contract_target {
            false
        } else {
            let any = instruction.as_any();
            (any.is::<RegisterSmartContractCode>()
                || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                || any.is::<RegisterSmartContractBytes>()
                || any.is::<UploadSmartContractCodeChunk>()
                || any.is::<FinalizeSmartContractCodeUpload>()
                || any.is::<RemoveSmartContractBytes>()
        };
        (is_contract_target, is_code_registration)
    };
    match tx.instructions() {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                let (target, registration) = inspect_instruction(instruction);
                contract_targets_seen |= target;
                register_code_seen |= registration;
            }
        }
        Executable::ContractCall(_) => {
            contract_targets_seen = true;
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        let (target, registration) = inspect_instruction(instruction);
                        contract_targets_seen |= target;
                        register_code_seen |= registration;
                    }
                    ExecutableBatchItem::ContractCall(_) => contract_targets_seen = true,
                }
            }
        }
        Executable::Ivm(_) | Executable::IvmProved(_) => {}
    }
    let ivm_with_contract_metadata = matches!(tx.instructions(), Executable::Ivm(_))
        && (has_governance_contract_address || has_contract_address_hint);
    register_code_seen || contract_targets_seen || ivm_with_contract_metadata
}
fn tx_requires_manifest_validator_gating(rules: &GovernanceRules, tx: &SignedTransaction) -> bool {
    tx_contains_runtime_upgrade_instruction(tx)
        || (!rules.protected_namespaces.is_empty()
            && tx_touches_manifest_protected_namespace_surface(tx))
}
#[allow(clippy::too_many_lines)]
fn enforce_manifest_protected_namespaces(
    alias: &str,
    rules: &GovernanceRules,
    tx: &SignedTransaction,
    world: &impl WorldReadOnly,
) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
    if rules.protected_namespaces.is_empty() {
        return Ok(());
    }
    let metadata = tx.metadata();
    let metadata_governance_contract_address = metadata
        .get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY)
        .map(|value| {
            let raw = metadata_field::<String, _>(value, |_| {
                reject_lane_policy(
                    alias,
                    "`gov_contract_address` metadata must be a string value",
                )
            })?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(reject_lane_policy(
                    alias,
                    "`gov_contract_address` metadata must not be blank",
                ).into());
            }
            trimmed.parse::<iroha_data_model::smart_contract::ContractAddress>().map_err(|err| {
                reject_lane_policy(
                    alias,
                    format!(
                        "`gov_contract_address` metadata `{trimmed}` is not a valid ContractAddress: {err}"
                    ),
                )
            }).map_err(ExecutionAttemptError::Rejected)
        })
        .transpose()?;
    let metadata_contract_address_hint = metadata
        .get(&*CONTRACT_ADDRESS_METADATA_KEY)
        .map(|value| {
            let raw = metadata_field::<String, _>(value, |_| {
                reject_lane_policy(alias, "`contract_address` metadata must be a string value")
            })?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(reject_lane_policy(
                    alias,
                    "`contract_address` metadata must not be blank",
                ).into());
            }
            trimmed.parse::<iroha_data_model::smart_contract::ContractAddress>().map_err(|err| {
                reject_lane_policy(
                    alias,
                    format!(
                        "`contract_address` metadata `{trimmed}` is not a valid ContractAddress: {err}"
                    ),
                )
            }).map_err(ExecutionAttemptError::Rejected)
        })
        .transpose()?;
    let mut contract_targets = BTreeSet::new();
    let mut register_code_seen = false;
    let mut commit_deployment_count = 0_usize;
    let mut activate_seen = false;
    let mut deactivate_seen = false;
    match tx.instructions() {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                if let Some(commit) = instruction
                    .as_any()
                    .downcast_ref::<CommitContractDeployment>()
                {
                    commit_deployment_count += 1;
                    contract_targets.insert(commit.contract_address().clone());
                } else if let Some(activate) = instruction
                    .as_any()
                    .downcast_ref::<ActivateContractInstance>()
                {
                    activate_seen = true;
                    contract_targets.insert(activate.contract_address().clone());
                } else if let Some(deactivate) = instruction
                    .as_any()
                    .downcast_ref::<DeactivateContractInstance>()
                {
                    deactivate_seen = true;
                    contract_targets.insert(deactivate.contract_address().clone());
                } else {
                    let modifies_contract_code = {
                        let any = instruction.as_any();
                        (any.is::<RegisterSmartContractCode>()
                            || any
                                .is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                            || any.is::<RegisterSmartContractBytes>()
                            || any.is::<UploadSmartContractCodeChunk>()
                            || any.is::<FinalizeSmartContractCodeUpload>()
                            || any.is::<RemoveSmartContractBytes>()
                    };
                    if modifies_contract_code {
                        register_code_seen = true;
                    }
                }
            }
        }
        Executable::ContractCall(call) => {
            contract_targets.insert(call.contract_address.clone());
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        if let Some(commit) = instruction
                            .as_any()
                            .downcast_ref::<CommitContractDeployment>()
                        {
                            commit_deployment_count += 1;
                            contract_targets.insert(commit.contract_address().clone());
                        } else if let Some(activate) = instruction
                            .as_any()
                            .downcast_ref::<ActivateContractInstance>()
                        {
                            activate_seen = true;
                            contract_targets.insert(activate.contract_address().clone());
                        } else if let Some(deactivate) = instruction
                            .as_any()
                            .downcast_ref::<DeactivateContractInstance>(
                        ) {
                            deactivate_seen = true;
                            contract_targets.insert(deactivate.contract_address().clone());
                        } else {
                            let any = instruction.as_any();
                            if (any.is::<RegisterSmartContractCode>() || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                                || any.is::<RegisterSmartContractBytes>()
                                || any.is::<UploadSmartContractCodeChunk>()
                                || any.is::<FinalizeSmartContractCodeUpload>()
                                || any.is::<RemoveSmartContractBytes>()
                            {
                                register_code_seen = true;
                            }
                        }
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        contract_targets.insert(call.contract_address.clone());
                    }
                }
            }
        }
        Executable::Ivm(_) | Executable::IvmProved(_) => {}
    }
    if commit_deployment_count > 1
        || (commit_deployment_count == 1 && (activate_seen || deactivate_seen))
        || (activate_seen && deactivate_seen)
    {
        return Err(reject_lane_policy(
            alias,
            "protected contract rotations must use exactly one `CommitContractDeployment` instruction and no legacy activate/deactivate pair",
        ).into());
    }
    if let Some(contract_address) = metadata_governance_contract_address.clone() {
        contract_targets.insert(contract_address);
    }
    let ivm_with_contract_metadata = matches!(tx.instructions(), Executable::Ivm(_))
        && (metadata_governance_contract_address.is_some()
            || metadata_contract_address_hint.is_some());
    let contract_instr_seen =
        register_code_seen || !contract_targets.is_empty() || ivm_with_contract_metadata;
    let explicit_contract_instruction_seen =
        register_code_seen || commit_deployment_count > 0 || activate_seen || deactivate_seen;
    let has_directly_addressed_call = match tx.instructions() {
        Executable::ContractCall(_) => true,
        Executable::Batch(items) => items
            .iter()
            .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_))),
        Executable::Instructions(_) | Executable::Ivm(_) | Executable::IvmProved(_) => false,
    };
    if contract_instr_seen
        && metadata_governance_contract_address.is_none()
        && (!has_directly_addressed_call || explicit_contract_instruction_seen)
    {
        return Err(reject_lane_policy(
            alias,
            "transactions with contract operations must set `gov_contract_address` metadata when lane governance protects namespaces",
        ).into());
    }
    if let (Some(hint), Some(meta)) = (
        metadata_contract_address_hint.as_ref(),
        metadata_governance_contract_address.as_ref(),
    ) && hint != meta
    {
        return Err(reject_lane_policy(
            alias,
            "`contract_address` metadata must match `gov_contract_address` for protected operations",
        ).into());
    }
    if let Some(meta_contract_address) = metadata_governance_contract_address.as_ref()
        && !contract_targets.is_empty()
        && contract_targets
            .iter()
            .any(|contract_address| contract_address != meta_contract_address)
    {
        return Err(reject_lane_policy(
            alias,
            "`gov_contract_address` metadata does not match contract addresses referenced by contract instructions",
        ).into());
    }
    let _ = world;
    Ok(())
}
fn enforce_runtime_upgrade_hook(
    alias: &str,
    rules: &GovernanceRules,
    tx: &SignedTransaction,
) -> Result<bool, ExecutionAttemptError<TransactionRejectionReason>> {
    let contains_runtime_upgrade = contains_runtime_upgrade_instruction(tx);
    if !contains_runtime_upgrade {
        return Ok(false);
    }
    let Some(hook) = rules.hooks.runtime_upgrade.as_ref() else {
        return Ok(true);
    };
    if !hook.allow {
        return Err(reject_lane_policy(
            alias,
            "runtime upgrade hook prohibits runtime upgrade instructions".to_string(),
        )
        .into());
    }
    if hook.require_metadata || hook.allowed_ids.is_some() {
        let Some(key) = hook.metadata_key.as_ref() else {
            return Err(reject_lane_policy(
                alias,
                "runtime upgrade hook missing metadata_key despite requiring metadata".to_string(),
            )
            .into());
        };
        let metadata = tx.metadata();
        let Some(raw_value) = metadata.get(key) else {
            return Err(reject_lane_policy(
                alias,
                format!("runtime upgrade hook requires metadata `{}`", key.as_ref()),
            )
            .into());
        };
        let value = metadata_field::<String, _>(raw_value, |_| {
            reject_lane_policy(
                alias,
                format!(
                    "runtime upgrade metadata `{}` must be a string",
                    key.as_ref()
                ),
            )
        })?;
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Err(reject_lane_policy(
                alias,
                format!(
                    "runtime upgrade metadata `{}` must not be blank",
                    key.as_ref()
                ),
            )
            .into());
        }
        if let Some(ids) = hook.allowed_ids.as_ref()
            && !ids.contains(trimmed)
        {
            return Err(reject_lane_policy(
                alias,
                format!(
                    "runtime upgrade metadata `{}` value `{trimmed}` not permitted by lane manifest",
                    key.as_ref()
                ),
            ).into());
        }
    }
    Ok(contains_runtime_upgrade)
}
fn contains_runtime_upgrade_instruction(tx: &SignedTransaction) -> bool {
    tx_contains_runtime_upgrade_instruction(tx)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimeUpgradeModuleKind {
    Parliament,
    LocalAdmins,
}
fn resolve_runtime_upgrade_module_kind(
    module_name: Option<&str>,
    catalog: &iroha_config::parameters::actual::GovernanceCatalog,
) -> Option<RuntimeUpgradeModuleKind> {
    let configured = module_name.or(catalog.default_module.as_deref())?;
    let module_type = catalog
        .modules
        .get(configured)
        .and_then(|module| module.module_type.as_deref())
        .unwrap_or(configured);
    let normalized = module_type.trim().to_ascii_lowercase().replace('-', "_");
    if normalized.contains("parliament") {
        Some(RuntimeUpgradeModuleKind::Parliament)
    } else {
        Some(RuntimeUpgradeModuleKind::LocalAdmins)
    }
}
fn enforce_runtime_upgrade_dataspace_policy(
    alias: &str,
    dataspace_id: NexusDataSpaceId,
    module_name: Option<&str>,
    catalog: &iroha_config::parameters::actual::GovernanceCatalog,
) -> Result<(), TransactionRejectionReason> {
    let Some(module_kind) = resolve_runtime_upgrade_module_kind(module_name, catalog) else {
        return Err(reject_lane_policy(
            alias,
            "runtime upgrade policy requires a governance module".to_string(),
        ));
    };
    if dataspace_id == NexusDataSpaceId::UNIVERSAL
        && !matches!(module_kind, RuntimeUpgradeModuleKind::Parliament)
    {
        return Err(reject_lane_policy(
            alias,
            "runtime upgrades in universal dataspace require a parliament governance module"
                .to_string(),
        ));
    }
    Ok(())
}
fn extract_lane_identity_metadata(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    dataspace_id: NexusDataSpaceId,
    lane_alias: &str,
) -> Result<(Option<UniversalAccountId>, Vec<String>), TransactionRejectionReason> {
    extract_directory_lane_identity_metadata(world, authority, dataspace_id).map_err(
        |err| match err {
            LaneIdentityMetadataError::MissingDataspaceBinding { uaid, dataspace } => {
                reject_lane_policy(
                    lane_alias,
                    format!(
                        "UAID {uaid} is not bound to dataspace {}",
                        dataspace.as_u64()
                    ),
                )
            }
            LaneIdentityMetadataError::InactiveManifest { uaid, dataspace } => reject_lane_policy(
                lane_alias,
                format!(
                    "UAID {uaid} manifest for dataspace {} is not active",
                    dataspace.as_u64()
                ),
            ),
        },
    )
}
fn extract_lane_authority_domains(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    lane_alias: &str,
    now_ms: u64,
) -> Result<Vec<iroha_model_base::domain::DomainId>, TransactionRejectionReason> {
    extract_directory_authority_domains(world, authority, now_ms).map_err(|err| {
        reject_lane_policy(
            lane_alias,
            format!("authority alias domain resolution failed: {err}"),
        )
    })
}
fn publishes_only_space_directory_manifests(tx: &SignedTransaction) -> bool {
    let is_publish = |instruction: &InstructionBox| {
        instruction
            .as_any()
            .downcast_ref::<iroha_data_model::isi::space_directory::PublishSpaceDirectoryManifest>()
            .is_some()
    };
    match tx.instructions() {
        Executable::Instructions(instructions) if !instructions.is_empty() => {
            instructions.iter().all(is_publish)
        }
        Executable::Batch(items) if !items.is_empty() => items.iter().all(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => is_publish(instruction),
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        _ => false,
    }
}
/// The lane policy verdict block execution would reach for `tx`, from this overlay's own routing
/// and catalogs. Rehearsal evidence only: it executes nothing.
pub(crate) fn lane_policy_verdict(
    tx: &SignedTransaction,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), String> {
    let nexus = &state_transaction.nexus;
    let accepted = AcceptedTransaction::new_unchecked(std::borrow::Cow::Borrowed(tx));
    let decision = crate::queue::evaluate_policy_with_catalog_and_world_at(
        &nexus.routing_policy,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
        &accepted,
        &*state_transaction.world,
        state_transaction.block_unix_timestamp_ms(),
    )
    .map_err(|error| format!("routing: {error:?}"))?;
    let assignment = LaneAssignment {
        lane_id: decision.lane_id,
        dataspace_id: decision.dataspace_id,
        dataspace_catalog: &nexus.dataspace_catalog,
    };
    enforce_lane_policies(tx, state_transaction, &assignment).map_err(|error| format!("{error:?}"))
}

fn enforce_lane_policies(
    tx: &SignedTransaction,
    state_transaction: &StateTransaction<'_, '_>,
    lane_assignment: &LaneAssignment<'_>,
) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
    let lane_id = lane_assignment.lane_id;
    let dataspace_id = lane_assignment.dataspace_id;
    let manifest_registry: &LaneManifestRegistryHandle = &state_transaction.lane_manifests;
    if let Err(err) = manifest_registry.ensure_lane_ready(lane_id) {
        return Err(reject_not_permitted(err.message()).into());
    }
    let manifest_status = manifest_registry.status(lane_id);
    let lane_alias = manifest_status.map_or_else(
        || Cow::Owned(format!("lane-{}", lane_id.as_u32())),
        |status| Cow::Borrowed(status.alias.as_str()),
    );
    let nexus = &state_transaction.nexus;
    let height = state_transaction.block_height();
    let inactive = || {
        reject_lane_policy(
            &lane_alias,
            "lane is not active in the routed dataspace at the current block height".to_string(),
        )
    };
    // Validators, account-to-peer bindings, and quorum are dataspace authority. Hooks and
    // protected namespaces remain sourced from the exact target-lane rules below.
    let dataspace_authority_rules =
        if matches!(nexus.lane_catalog.lanes(), [only] if only.id == lane_id) {
            // An active target with no siblings owns the sole authority slot for
            // both static and elastic lanes. Check the current height every time.
            if crate::state::consensus_lane_dataspace_at_height(lane_id, nexus, height)
                != Some(dataspace_id)
            {
                return Err(inactive().into());
            }
            manifest_registry.dataspace_authority_rules_for_single_lane(lane_id, dataspace_id)
        } else {
            let eligible_lanes = crate::state::nexus_manifest_authority_eligible_lanes_at_height(
                lane_id,
                dataspace_id,
                nexus,
                height,
            );
            if !eligible_lanes.contains(&lane_id) {
                return Err(inactive().into());
            }
            manifest_registry.dataspace_authority_rules_for_lanes(
                lane_id,
                dataspace_id,
                &eligible_lanes,
            )
        }
        .map_err(|err| reject_not_permitted(err.message()))?;
    let mut runtime_upgrade_present = false;
    if let Some(status) = manifest_status
        && let Some(rules) = status.rules()
    {
        let governance_manifest = status.governance.is_some();
        let governance_sensitive =
            governance_manifest && tx_requires_manifest_validator_gating(rules, tx);
        if governance_sensitive {
            // A multisig envelope's authority comes from multisig membership, so it is exempt
            // from validator gating and the lane quorum. Every governance-sensitive shape has a
            // typed top-level instruction, so no all-envelope transaction gets here today
            // (`an_all_envelope_transaction_is_never_governance_sensitive`); the recognizer is
            // asked only where its answer is used.
            let allows_multisig_envelope_authority = match tx.instructions() {
                Executable::Instructions(instructions) => {
                    instructions_allow_multisig_envelope_authority_with_selection(
                        instructions,
                        state_transaction.world.runtime_selection.get(),
                    )
                    .map_err(ExecutionAttemptError::Deferred)?
                }
                Executable::ContractCall(_)
                | Executable::Batch(_)
                | Executable::IvmProved(_)
                | Executable::Ivm(_) => false,
            };
            let manifest_validators = dataspace_authority_rules
                .map(|rules| canonical_manifest_validators(&lane_alias, rules))
                .transpose()?;
            if let Some(validators) = manifest_validators.as_ref()
                && !allows_multisig_envelope_authority
            {
                let authority = tx.authority();
                let authority_i105 = authority.canonical_i105().map_err(|err| {
                    reject_lane_policy(
                        &lane_alias,
                        format!("failed to encode authority `{authority}` as i105: {err}"),
                    )
                })?;
                if !validators.contains(&authority_i105) {
                    return Err(reject_lane_policy(
                        &lane_alias,
                        "authority not part of lane validator set".to_string(),
                    )
                    .into());
                }
            }
            if !allows_multisig_envelope_authority
                && let Some(authority_rules) = dataspace_authority_rules
                && authority_rules.quorum.unwrap_or(0).saturating_sub(1) > 0
            {
                enforce_manifest_quorum(&lane_alias, authority_rules, tx)?;
            }
        }
        if governance_manifest {
            enforce_manifest_protected_namespaces(
                &lane_alias,
                rules,
                tx,
                &state_transaction.world,
            )?;
            runtime_upgrade_present = enforce_runtime_upgrade_hook(&lane_alias, rules, tx)?;
        }
    }
    if !runtime_upgrade_present {
        runtime_upgrade_present = contains_runtime_upgrade_instruction(tx);
    }
    let universal_lane = dataspace_id == NexusDataSpaceId::UNIVERSAL;
    if runtime_upgrade_present
        && !crate::runtime::taira_activation::attests_certified_change_set(
            state_transaction,
            tx,
            universal_lane,
        )
        .map_err(ExecutionAttemptError::Deferred)?
        && !(universal_lane
            && crate::runtime::taira_keyed_state::attests_certified_change_set(
                state_transaction,
                tx,
            ))
        && !(universal_lane
            && crate::runtime::change_set::anonymous::attests_enacted_change_set(
                state_transaction,
                tx,
            )
            .map_err(ExecutionAttemptError::Deferred)?)
    {
        let module_name = manifest_status.and_then(|status| status.governance.as_deref());
        enforce_runtime_upgrade_dataspace_policy(
            &lane_alias,
            dataspace_id,
            module_name,
            &state_transaction.nexus.governance,
        )?;
    }
    // The manifest snapshot is the consensus input. Rebuild the privacy
    // projection here so an old or locally corrupted cache cannot choose a
    // different proof-verification or compliance result on another peer.
    let lane_privacy_registry = LanePrivacyRegistry::try_from_manifest_registry(
        manifest_registry,
        &state_transaction.execution_budget(),
    )
    .map_err(ExecutionAttemptError::Deferred)?;
    let privacy_proofs = collect_lane_privacy_proofs(tx);
    let verified_privacy_commitments = if privacy_proofs.is_empty() {
        BTreeSet::new()
    } else {
        verify_lane_privacy_proofs(&lane_privacy_registry, lane_id, &privacy_proofs).map_err(
            |err| reject_lane_policy(&lane_alias, format!("lane privacy proof rejected: {err}")),
        )?
    };
    let lane_privacy_registry = if lane_privacy_registry.is_empty() {
        None
    } else {
        Some(lane_privacy_registry)
    };
    let publishes_space_directory_manifest = publishes_only_space_directory_manifests(tx);
    let lane_identity = if publishes_space_directory_manifest {
        (None, Vec::new())
    } else {
        extract_lane_identity_metadata(
            &state_transaction.world,
            tx.authority(),
            dataspace_id,
            &lane_alias,
        )?
    };
    if !publishes_space_directory_manifest && let Some(engine) = state_transaction.lane_compliance {
        let (uaid_value, capability_tags) = lane_identity;
        let authority_domains = extract_lane_authority_domains(
            &state_transaction.world,
            tx.authority(),
            &lane_alias,
            state_transaction.block_unix_timestamp_ms(),
        )?;
        let ctx = LaneComplianceContext {
            lane_id,
            dataspace_id,
            authority: tx.authority(),
            authority_domains: authority_domains.as_slice(),
            uaid: uaid_value.as_ref(),
            capability_tags: capability_tags.as_slice(),
            lane_privacy_registry,
            verified_privacy_commitments: &verified_privacy_commitments,
        };
        let evaluation = engine.evaluate(&ctx);
        match evaluation {
            LaneComplianceEvaluation::NotConfigured => {
                if !engine.audit_only() {
                    return Err(reject_lane_policy(
                        &lane_alias,
                        "no exact lane compliance policy is configured".to_string(),
                    )
                    .into());
                }
            }
            LaneComplianceEvaluation::Allowed(record) => {
                record.log(engine.audit_only());
            }
            LaneComplianceEvaluation::Denied(record) => {
                record.log(engine.audit_only());
                if !engine.audit_only() {
                    let reason = record
                        .reason
                        .clone()
                        .unwrap_or_else(|| "lane compliance policy denied".to_string());
                    return Err(reject_lane_policy(&lane_alias, reason).into());
                }
            }
        }
    }
    Ok(())
}
#[cfg(feature = "telemetry")]
fn tenant_label_from(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    }
}
#[cfg(feature = "telemetry")]
struct FraudTelemetryContext<'a> {
    telemetry: &'a StateTelemetry,
    lane_id: NexusLaneId,
    dataspace_label: String,
    tenant: String,
    score_bps: Option<u16>,
    latency_ms: Option<u64>,
    disposition: Option<FraudDisposition>,
}
#[cfg(feature = "telemetry")]
impl<'a> FraudTelemetryContext<'a> {
    fn prepare(
        telemetry: Option<&'a StateTelemetry>,
        routing: &LaneAssignment<'_>,
        metadata: &TelemetryMetadata,
    ) -> Option<Self> {
        let telemetry = telemetry?;
        if !telemetry.is_enabled() {
            return None;
        }
        Some(Self::new(telemetry, routing, metadata))
    }
    #[allow(clippy::too_many_lines)]
    fn new(
        telemetry: &'a StateTelemetry,
        routing: &LaneAssignment<'_>,
        metadata: &TelemetryMetadata,
    ) -> Self {
        let dataspace_label = routing.dataspace_label();
        let lane_id = routing.lane_id;
        let tenant = metadata
            .get(FRAUD_ASSESSMENT_TENANT_KEY.as_ref())
            .map_or_else(
                || "unknown".to_string(),
                |value| {
                    value.try_into_any_norito::<String>().map_or_else(
                        |_| {
                            telemetry.record_fraud_invalid_metadata(
                                lane_id,
                                dataspace_label.as_str(),
                                "unknown",
                                "tenant",
                            );
                            "unknown".to_string()
                        },
                        |raw| {
                            let trimmed = raw.trim();
                            if trimmed.is_empty() {
                                telemetry.record_fraud_invalid_metadata(
                                    lane_id,
                                    dataspace_label.as_str(),
                                    "unknown",
                                    "tenant",
                                );
                                "unknown".to_string()
                            } else if trimmed.len() != raw.len() {
                                trimmed.to_owned()
                            } else {
                                raw
                            }
                        },
                    )
                },
            );
        let tenant_label = tenant_label_from(&tenant);
        let latency_ms: Option<u64> = metadata
            .get(FRAUD_ASSESSMENT_LATENCY_KEY.as_ref())
            .and_then(|value| {
                value.try_into_any_norito::<u64>().map_or_else(
                    |_| {
                        telemetry.record_fraud_invalid_metadata(
                            lane_id,
                            dataspace_label.as_str(),
                            tenant_label,
                            "latency_ms",
                        );
                        None
                    },
                    Some,
                )
            });
        let score_bps: Option<u16> =
            metadata
                .get(FRAUD_ASSESSMENT_SCORE_KEY.as_ref())
                .and_then(|value| {
                    value.try_into_any_norito::<u64>().map_or_else(
                        |_| {
                            telemetry.record_fraud_invalid_metadata(
                                lane_id,
                                dataspace_label.as_str(),
                                tenant_label,
                                "score_bps",
                            );
                            None
                        },
                        |raw| {
                            u16::try_from(raw).map_or_else(
                                |_| {
                                    telemetry.record_fraud_invalid_metadata(
                                        lane_id,
                                        dataspace_label.as_str(),
                                        tenant_label,
                                        "score_bps",
                                    );
                                    None
                                },
                                Some,
                            )
                        },
                    )
                });
        let disposition = metadata
            .get(FRAUD_ASSESSMENT_DISPOSITION_KEY.as_ref())
            .and_then(|value| {
                value.try_into_any_norito::<String>().map_or_else(
                    |_| {
                        telemetry.record_fraud_invalid_metadata(
                            lane_id,
                            dataspace_label.as_str(),
                            tenant_label,
                            "disposition",
                        );
                        None
                    },
                    |raw| {
                        FraudDisposition::from_metadata(&raw).unwrap_or_else(|()| {
                            telemetry.record_fraud_invalid_metadata(
                                lane_id,
                                dataspace_label.as_str(),
                                tenant_label,
                                "disposition",
                            );
                            None
                        })
                    },
                )
            });
        Self {
            telemetry,
            lane_id,
            dataspace_label,
            tenant,
            score_bps,
            latency_ms,
            disposition,
        }
    }
    fn tenant_label(&self) -> &str {
        tenant_label_from(&self.tenant)
    }
    fn dataspace_label(&self) -> &str {
        self.dataspace_label.as_str()
    }
    fn record_missing(&self, cause: &'static str) {
        self.telemetry.record_fraud_missing_assessment(
            self.lane_id,
            self.dataspace_label(),
            self.tenant_label(),
            cause,
        );
    }
    fn record_invalid(&self, field: &'static str) {
        self.telemetry.record_fraud_invalid_metadata(
            self.lane_id,
            self.dataspace_label(),
            self.tenant_label(),
            field,
        );
    }
    fn record_assessment(&self, band: iroha_data_model::fraud::FraudRiskBandV1) {
        self.telemetry.record_fraud_assessment(
            self.lane_id,
            self.dataspace_label(),
            self.tenant_label(),
            band.as_str(),
            self.score_bps,
            self.latency_ms,
        );
        if let Some(direction) = self.outcome_mismatch_direction(band) {
            self.telemetry.record_fraud_outcome_mismatch(
                self.lane_id,
                self.dataspace_label(),
                self.tenant_label(),
                direction,
            );
        }
    }
    fn record_attestation(&self, engine_id: &str, status: &'static str) {
        self.telemetry.record_fraud_attestation(
            self.lane_id,
            self.dataspace_label(),
            self.tenant_label(),
            engine_id,
            status,
        );
    }
    fn outcome_mismatch_direction(
        &self,
        band: iroha_data_model::fraud::FraudRiskBandV1,
    ) -> Option<&'static str> {
        let band_level = match band {
            iroha_data_model::fraud::FraudRiskBandV1::Low => 0,
            iroha_data_model::fraud::FraudRiskBandV1::Medium => 1,
            iroha_data_model::fraud::FraudRiskBandV1::High => 2,
            iroha_data_model::fraud::FraudRiskBandV1::Critical => 3,
        };
        match self.disposition {
            Some(FraudDisposition::Fraud) if band_level < 2 => Some("missed_fraud"),
            Some(FraudDisposition::Clean) if band_level >= 2 => Some("false_positive"),
            _ => None,
        }
    }
}
#[cfg(feature = "telemetry")]
impl FraudDisposition {
    fn from_metadata(raw: &str) -> Result<Option<Self>, ()> {
        let normalized = raw.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return Err(());
        }
        match normalized.as_str() {
            "confirmed_fraud" | "chargeback" | "fraud" | "loss" | "write_off" => {
                Ok(Some(Self::Fraud))
            }
            "approved" | "cleared" | "authorized" | "settled" | "false_positive" | "refunded" => {
                Ok(Some(Self::Clean))
            }
            "declined" | "manual_review" | "review" | "pending" | "blocked" => Ok(None),
            _ => Err(()),
        }
    }
}
/// Classify the original parser error before projecting a completed invalid field
/// onto its policy diagnostic. Enclosing limits and allocator reports leave no verdict.
fn read_execution_metadata<T, E>(
    read: impl FnOnce() -> Result<T, norito::Error>,
    invalid: impl FnOnce(norito::Error) -> E,
) -> Result<T, ExecutionAttemptError<E>> {
    norito::core::classify_decode_attempt(read).map_err(|error| {
        crate::execution_attempt::canonical_decode_attempt_error(error, |completed| {
            invalid(completed.into_error())
        })
    })
}

#[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
#[allow(clippy::too_many_lines)]
/// Enforce the configured fraud monitoring policy against the transaction metadata.
pub(crate) fn enforce_fraud_policy(
    config: &iroha_config::parameters::actual::FraudMonitoring,
    metadata: &iroha_model_base::metadata::Metadata,
    telemetry: Option<&StateTelemetry>,
    routing: &LaneAssignment<'_>,
) -> Result<(), ExecutionAttemptError<TransactionRejectionReason>> {
    let config = &config.policy;
    if !config.enabled {
        return Ok(());
    }
    let lane_id = routing.lane_id;
    let dataspace_id = routing.dataspace_id;
    let dataspace_label = routing.dataspace_label();
    #[cfg(feature = "telemetry")]
    let fraud_ctx = FraudTelemetryContext::prepare(telemetry, routing, metadata);
    let Some(required) = config.required_minimum_band else {
        if config.enabled {
            warn!(
                "Fraud monitoring enabled but required_minimum_band not set; skipping enforcement"
            );
        }
        return Ok(());
    };
    let Some(value) = metadata.get(FRAUD_ASSESSMENT_BAND_NAME.as_ref()) else {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            let cause = if config.missing_assessment_permitted {
                "permitted"
            } else {
                "missing"
            };
            ctx.record_missing(cause);
        }
        if !config.missing_assessment_permitted {
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud monitoring requires an attached assessment".into(),
                ))
                .into(),
            );
        }
        warn!(
            missing_assessment_permitted = config.missing_assessment_permitted,
            lane = ?lane_id,
            dataspace = ?dataspace_id,
            dataspace_label = %dataspace_label,
            "Transaction missing fraud assessment; permitted by committed policy"
        );
        return Ok(());
    };
    let band_str = read_execution_metadata(
        || value.try_into_any_norito::<String>(),
        |_| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("band_type");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment band must be a string".into(),
            ))
        },
    )?;
    let band = if let Ok(band) = band_str.parse::<iroha_data_model::fraud::FraudRiskBandV1>() {
        band
    } else {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("band_value");
        }
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fraud assessment band '{band_str}' is invalid"
            )))
            .into(),
        );
    };
    let tenant_value = if let Some(value) = metadata.get(FRAUD_ASSESSMENT_TENANT_NAME.as_ref()) {
        value
    } else {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("tenant");
        }
        warn!(
            lane = ?lane_id,
            dataspace = ?dataspace_id,
            dataspace_label = %dataspace_label,
            "fraud assessment missing tenant metadata"
        );
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud monitoring requires metadata field 'fraud_assessment_tenant'".into(),
            ))
            .into(),
        );
    };
    let tenant_raw = read_execution_metadata(
        || tenant_value.try_into_any_norito::<String>(),
        |_| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("tenant");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment tenant must be a string".into(),
            ))
        },
    )?;
    if tenant_raw.trim().is_empty() {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("tenant");
        }
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment tenant must not be empty".into(),
            ))
            .into(),
        );
    }
    let tenant = tenant_raw;
    if let Some(latency_value) = metadata.get(FRAUD_ASSESSMENT_LATENCY_NAME.as_ref()) {
        read_execution_metadata(
            || latency_value.try_into_any_norito::<u64>(),
            |_| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("latency_ms");
                }
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment latency must be an unsigned integer".into(),
                ))
            },
        )?;
    }
    let score_value = if let Some(value) = metadata.get(FRAUD_ASSESSMENT_SCORE_NAME.as_ref()) {
        value
    } else {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("score_bps");
        }
        warn!(
            lane = ?lane_id,
            dataspace = ?dataspace_id,
            dataspace_label = %dataspace_label,
            "fraud assessment missing score_bps metadata"
        );
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud monitoring requires metadata field 'fraud_assessment_score_bps'".into(),
            ))
            .into(),
        );
    };
    let score_raw = read_execution_metadata(
        || score_value.try_into_any_norito::<u64>(),
        |_| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("score_bps");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment score must be an integer basis-point value".into(),
            ))
        },
    )?;
    let score_bps = u16::try_from(score_raw).map_err(|_| {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("score_bps");
        }
        TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
            "fraud assessment score {score_raw} exceeds supported range (0-10000 basis points)"
        )))
    })?;
    if score_bps > 10_000 {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("score_bps");
        }
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fraud assessment score {score_bps} exceeds supported range (0-10000 basis points)"
            )))
            .into(),
        );
    }
    let expected_band = expected_band_from_score(score_bps);
    if expected_band != band {
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_invalid("band");
        }
        warn!(
            lane = ?lane_id,
            dataspace = ?dataspace_id,
            dataspace_label = %dataspace_label,
            actual = %band,
            expected = %expected_band,
            score_bps,
            "fraud assessment band does not match reported score"
        );
        return Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(format!(
                "fraud assessment band {band} inconsistent with score {score_bps} bps (expected {expected_band})"
            )),
        ).into());
    }
    #[cfg(feature = "telemetry")]
    if let Some(ctx) = fraud_ctx.as_ref() {
        ctx.record_assessment(band);
    }
    if band < required {
        return Err(
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fraud assessment band {band} below required minimum {required}"
            )))
            .into(),
        );
    }
    if !config.attesters.is_empty() {
        let tenant_label = {
            let trimmed = tenant.trim();
            if trimmed.is_empty() {
                "unknown"
            } else {
                trimmed
            }
        };
        let Some(envelope_value) = metadata.get(FRAUD_ASSESSMENT_ENVELOPE_NAME.as_ref()) else {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_envelope");
                ctx.record_attestation("unknown", "missing_envelope");
            }
            warn!(
                lane = ?lane_id,
                dataspace = ?dataspace_id,
                dataspace_label = %dataspace_label,
                tenant = %tenant_label,
                "fraud assessment missing attestation envelope metadata"
            );
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud monitoring requires metadata field 'fraud_assessment_envelope'".into(),
                ))
                .into(),
            );
        };
        let envelope_raw = read_execution_metadata(
            || envelope_value.try_into_any_norito::<String>(),
            |_| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("attestation_envelope");
                    ctx.record_attestation("unknown", "envelope_type");
                }
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment envelope must be a base64 string".into(),
                ))
            },
        )?;
        let envelope_trimmed = envelope_raw.trim();
        if envelope_trimmed.is_empty() {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_envelope");
                ctx.record_attestation("unknown", "missing_envelope");
            }
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment envelope must not be blank".into(),
                ))
                .into(),
            );
        }
        let envelope_bytes = BASE64_STANDARD
            .decode(envelope_trimmed.as_bytes())
            .map_err(|err| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("attestation_envelope");
                    ctx.record_attestation("unknown", "envelope_decode");
                }
                warn!(
                    lane = ?lane_id,
                    dataspace = ?dataspace_id,
                    dataspace_label = %dataspace_label,
                    tenant = %tenant_label,
                    error = %err,
                    "fraud assessment envelope failed base64 decoding"
                );
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment envelope must be base64-encoded".into(),
                ))
            })?;
        let mut cursor = envelope_bytes.as_slice();
        let assessment: FraudAssessment = read_execution_metadata(
            || norito::codec::Decode::decode(&mut cursor),
            |err| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("attestation_envelope");
                    ctx.record_attestation("unknown", "envelope_decode");
                }
                warn!(
                    lane = ?lane_id,
                    dataspace = ?dataspace_id,
                    dataspace_label = %dataspace_label,
                    tenant = %tenant_label,
                    error = %err,
                    "fraud assessment envelope failed Norito decode"
                );
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment envelope could not be decoded".into(),
                ))
            },
        )?;
        if !cursor.is_empty() {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_envelope");
                ctx.record_attestation("unknown", "envelope_decode");
            }
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment envelope contains trailing bytes".into(),
                ))
                .into(),
            );
        }
        let signature_bytes = assessment.signature.as_ref().ok_or_else(|| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_signature");
                ctx.record_attestation("unknown", "unsigned");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment envelope missing signature".into(),
            ))
        })?;
        let engine_id = assessment.engine_id.trim();
        let attester = config.attester(engine_id).ok_or_else(|| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_attestation(engine_id, "unknown_engine");
            }
            warn!(
                lane = ?lane_id,
                dataspace = ?dataspace_id,
                dataspace_label = %dataspace_label,
                tenant = %tenant_label,
                engine = %assessment.engine_id,
                "fraud assessment engine id not registered for attestation"
            );
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fraud assessment engine id '{}' is not registered with this host",
                assessment.engine_id
            )))
        })?;
        let attester_label = attester.engine_label();
        let mut unsigned = assessment.clone();
        unsigned.signature = None;
        let attester_algorithm = attester.public_key.try_algorithm().map_err(|_| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_signature");
                ctx.record_attestation(attester_label, "public_key");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment attester public key is malformed".into(),
            ))
        })?;
        if attester_algorithm == iroha_crypto::Algorithm::Ed25519
            && signature_bytes.len() != ED25519_SIGNATURE_LENGTH
        {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_signature");
                ctx.record_attestation(attester_label, "signature_parse");
            }
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment signature must be 64 bytes".into(),
                ))
                .into(),
            );
        }
        let signature_parse_rejection = |err: String| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_signature");
                ctx.record_attestation(attester_label, "signature_parse");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                "fraud assessment signature is malformed: {err}"
            )))
        };
        let signature = match attester_algorithm {
            iroha_crypto::Algorithm::Ed25519 => {
                iroha_crypto::ed25519_parse_signature(signature_bytes)
                    .map_err(|err| signature_parse_rejection(err.to_string()))?
            }
            suite @ (iroha_crypto::Algorithm::MlDsa | iroha_crypto::Algorithm::MlDsa87) => {
                iroha_crypto::mldsa_parse_signature(suite, signature_bytes)
                    .map_err(|err| signature_parse_rejection(err.to_string()))?
            }
            _ => iroha_crypto::Signature::try_from_bytes(signature_bytes).map_err(|err| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("attestation_signature");
                    ctx.record_attestation(attester_label, "signature_parse");
                }
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(format!(
                    "fraud assessment signature is malformed: {err}"
                )))
            })?,
        };
        let typed = iroha_crypto::SignatureOf::<FraudAssessment>::from_signature(signature);
        typed.verify(&attester.public_key, &unsigned).map_err(|_| {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_attestation(attester_label, "signature_verify");
            }
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                "fraud assessment signature failed verification".into(),
            ))
        })?;
        if assessment.risk_score_bps != score_bps {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_attestation(attester_label, "score_mismatch");
            }
            warn!(
                lane = ?lane_id,
                dataspace = ?dataspace_id,
                dataspace_label = %dataspace_label,
                tenant = %tenant_label,
                engine = %assessment.engine_id,
                observed = assessment.risk_score_bps,
                metadata = score_bps,
                "fraud assessment risk_score_bps mismatch with metadata"
            );
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment score does not match attested envelope".into(),
                ))
                .into(),
            );
        }
        let unsigned_bytes = norito::codec::Encode::encode(&unsigned);
        let digest_bytes: [u8; 32] = iroha_crypto::Hash::new(&unsigned_bytes).into();
        let expected_digest = hex::encode_upper(digest_bytes);
        let Some(digest_value) = metadata.get(FRAUD_ASSESSMENT_DIGEST_NAME.as_ref()) else {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_invalid("attestation_digest");
                ctx.record_attestation(attester_label, "digest_missing");
            }
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud monitoring requires metadata field 'fraud_assessment_digest'".into(),
                ))
                .into(),
            );
        };
        let digest_str = read_execution_metadata(
            || digest_value.try_into_any_norito::<String>(),
            |_| {
                #[cfg(feature = "telemetry")]
                if let Some(ctx) = fraud_ctx.as_ref() {
                    ctx.record_invalid("attestation_digest");
                    ctx.record_attestation(attester_label, "digest_type");
                }
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment digest must be a hex string".into(),
                ))
            },
        )?;
        let digest_trimmed = digest_str.trim();
        if digest_trimmed.len() != expected_digest.len()
            || !digest_trimmed.eq_ignore_ascii_case(&expected_digest)
        {
            #[cfg(feature = "telemetry")]
            if let Some(ctx) = fraud_ctx.as_ref() {
                ctx.record_attestation(attester_label, "digest_mismatch");
            }
            warn!(
                lane = ?lane_id,
                dataspace = ?dataspace_id,
                dataspace_label = %dataspace_label,
                tenant = %tenant_label,
                engine = %assessment.engine_id,
                expected = %expected_digest,
                provided = %digest_trimmed,
                "fraud assessment digest mismatch"
            );
            return Err(
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    "fraud assessment digest does not match attested payload".into(),
                ))
                .into(),
            );
        }
        #[cfg(feature = "telemetry")]
        if let Some(ctx) = fraud_ctx.as_ref() {
            ctx.record_attestation(attester_label, "verified");
        }
    }
    Ok(())
}
fn expected_band_from_score(score_bps: u16) -> iroha_data_model::fraud::FraudRiskBandV1 {
    use iroha_data_model::fraud::FraudRiskBandV1;
    if score_bps > 1_000 {
        match score_bps {
            ..=2_499 => FraudRiskBandV1::Low,
            2_500..=5_499 => FraudRiskBandV1::Medium,
            5_500..=7_499 => FraudRiskBandV1::High,
            _ => FraudRiskBandV1::Critical,
        }
    } else {
        match score_bps {
            ..=249 => FraudRiskBandV1::Low,
            250..=549 => FraudRiskBandV1::Medium,
            550..=749 => FraudRiskBandV1::High,
            _ => FraudRiskBandV1::Critical,
        }
    }
}
// Transaction-local fixture: exercises the production admission/executor in a bounded
// component overlay. It owns rollback and never creates a Network output or proof.
/// Execute one transaction in an isolated bounded component overlay, with rollback.
///
/// On success, return all actual callbacks in invocation order, including by-call triggers.
/// This uses current stateful admission and execution. It does not construct a Network
/// output, account rejected output work, or authenticate a block or finality proof.
///
/// # Errors
/// Returns the transaction's deterministic rejection and discards its changes.
///
/// # Panics
/// Panics if the fixture has no single route, cannot fund its component owner, or defers locally.
#[cfg(any(test, feature = "iroha-core-tests"))]
pub fn execute_component_transaction_for_testing(
    block: &mut StateBlock<'_>,
    accepted: AcceptedTransaction<'_>,
    cache: &mut IvmCache,
    context: Option<(u64, crate::queue::RoutingDecision)>,
) -> Result<DataTriggerSequence, TransactionRejectionReason> {
    use crate::state::StateReadOnly as _;
    let (index, route) = context.unwrap_or_else(|| {
        let plan = evaluate_policy_plan_with_nexus_and_world_at_block_height(
            block.nexus(),
            &accepted,
            block.world(),
            0,
            block._curr_block.height().get(),
        )
        .expect("component route resolves");
        let crate::queue::RoutingPlan::Single(leg) = plan else {
            panic!("component fixture requires a single route")
        };
        (0, leg.route)
    });
    let call_hash = Hash::from(accepted.entrypoint().execution_call_hash());
    let mut overlay = block.transaction_for_fastpq_testing(call_hash);
    overlay.current_entrypoint_index = Some(index);
    overlay.current_network_entrypoint_hash = Some(accepted.hash_as_entrypoint());
    overlay.current_tx_hash = accepted
        .external()
        .map(iroha_data_model::transaction::SignedTransaction::hash);
    overlay.current_lane_id = Some(route.lane_id);
    overlay.current_dataspace_id = Some(route.dataspace_id);
    overlay.world.current_dataspace_id = Some(route.dataspace_id);
    let policy_route = CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, route)
        .expect("completed original physical policy capture");
    match StateBlock::execute_accepted_transaction_in_overlay(
        accepted.admitted(),
        &mut overlay,
        cache,
        route,
        &policy_route,
        None,
    )
    // The returned DFS steps omit by-call invocations. Only the transaction's
    // journal owns their completion events and authorizes applying the overlay.
    .and_then(|_| overlay.complete_direct_callbacks(call_hash))
    {
        Ok(sequence) => {
            overlay.apply();
            Ok(sequence)
        }
        Err(ExecutionAttemptError::Rejected(reason)) => Err(reason),
        Err(ExecutionAttemptError::Deferred(reason)) => {
            panic!("component locally deferred: {reason:?}")
        }
    }
}

#[cfg(test)]
/// Tests for transaction acceptance and validation.
pub mod tests {
    use super::*;
    use crate::{
        block::{BlockBuilder, CommittedBlock, ValidBlock},
        compliance::LaneComplianceEngine,
        governance::manifest::{
            GovernanceRules, LaneManifestRegistry, LaneManifestStatus, RuntimeUpgradeHook,
        },
        kura::Kura,
        nexus::space_directory::{
            SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet, UaidDataspaceBindings,
        },
        query::store::LiveQueryStore,
        smartcontracts::{Execute, ivm::cache::IvmCache},
        state::{State, StateBlock, StateReadOnly, World},
    };
    use core::panic;
    use iroha_crypto::{
        Algorithm, Hash, KeyPair, MerkleProof,
        privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment},
    };
    use iroha_data_model::transaction::signed::compute_sealed_transaction_commitment;
    use iroha_data_model::transaction::signed::identity_probe;
    use iroha_data_model::{
        account::{Account, AccountController, AccountId, MultisigMember, MultisigPolicy},
        block::{BlockHeader, SignedBlock},
        domain::Domain,
        events::{
            EventBox,
            data::{
                self,
                prelude::{AssetChanged, AssetEvent, AssetTransferred, DomainEvent},
            },
            trigger_completed::{TriggerCompletedEvent, TriggerCompletedOutcome},
        },
        isi::{InstructionBox, Log, governance::ProposeRuntimeUpgradeProposal},
        nexus::{
            AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_MANAGED, AssetPermissionManifest,
            AuditControls, DataSpaceCatalog, JurisdictionSet, LaneCompliancePolicy,
            LaneCompliancePolicyId, LaneComplianceRule, LaneConfig, LanePrivacyMerkleWitness,
            LanePrivacyProof, LanePrivacyWitness, LaneStorageProfile, LaneVisibility,
            ManifestVersion, ParticipantSelector,
        },
        permission::Permissions,
        proof::{ProofAttachment, ProofBox, VerifyingKeyId},
        role::{Role, RoleId},
        smart_contract::ContractArtifactId,
        transaction::{TransactionBuilder, executable::ContractInvocation},
    };
    use iroha_executor_data_model::isi::multisig::{
        DEFAULT_MULTISIG_TTL_MS, MultisigApprove, MultisigRegister, MultisigSpec,
    };
    use iroha_logger::Level;
    use iroha_model_base::chain::ChainId;
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::metadata::Metadata;
    use iroha_model_base::name::Name;

    use iroha_model_base::topology::DataSpaceId;
    use iroha_model_base::{
        topology::DataSpaceId as TestDataSpaceId, topology::LaneId as TestLaneId,
    };
    use iroha_primitives::nonzero;
    use iroha_primitives::{
        const_vec::ConstVec,
        json::Json,
        numeric::{Numeric, Quantity},
        time::TimeSource,
    };
    use iroha_schema::Ident;
    use iroha_test_samples::gen_account_in;
    use std::sync::LazyLock; // for Name::from_str in tests
    use std::{
        borrow::Cow,
        collections::{BTreeMap, BTreeSet},
        num::{NonZeroU16, NonZeroU32, NonZeroU64},
        path::PathBuf,
        str::FromStr,
        sync::Arc,
    };

    fn transaction_fixture_policy()
    -> iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1 {
        iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            Algorithm::Ed25519,
            Algorithm::Secp256k1,
        ])
        .expect("this stateless transaction fixture explicitly selects its two algorithms")
    }
    use crate::block::valid::VerifiedSignature;
    /// A held verdict blocks even memo hits. A cold tail must discard the
    /// provisional mismatch without warming any memo or reading past the miss.
    #[test]
    fn installed_alignment_requires_complete_coverage_and_warm_owners() {
        use iroha_data_model::block::ExternalExecutionContext;
        use norito::codec::{DecodeAll, Encode};

        let (authority, keys) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "alignment".into())])
        .sign(keys.private_key());
        let row = ExternalExecutionContext::new(
            signed.hash_as_entrypoint(),
            TestLaneId::SINGLE,
            DataSpaceId::UNIVERSAL,
        );
        let mut rows = vec![row; 3];
        let bytes = Encode::encode(&signed);
        let entries = (0..3)
            .map(|_| {
                TransactionEntrypoint::External(
                    SignedTransaction::decode_all(&mut bytes.as_slice()).unwrap(),
                )
            })
            .collect::<Vec<_>>();
        let gate = |held| {
            BlockInputsChecked::from_inputs(
                entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let TransactionEntrypoint::External(tx) = entry else {
                            unreachable!()
                        };
                        GatedInput {
                            tx,
                            verdict: if Some(index) == held {
                                Err(None)
                            } else {
                                Ok(1)
                            },
                        }
                    })
                    .collect(),
            )
        };
        let observe = |held, rows: &[ExternalExecutionContext], calls| {
            let watch = identity_probe::Watch::new(&authority);
            let result = gate(held).installed_alignment(&entries, rows);
            assert_eq!((watch.hashes(), watch.computations()), (calls, 0));
            result
        };
        let _ = entries[0].hash();
        let mut wrong = rows.clone();
        wrong[0].entrypoint_hash = HashOf::from_untyped_unchecked(Hash::new(b"other"));
        assert_eq!(observe(None, &wrong, 2), None);
        for entry in &entries[1..] {
            let _ = entry.hash();
        }
        assert_eq!(observe(Some(2), &rows, 0), None);
        assert_eq!(observe(None, &rows, 3), Some(Ok(())));
        let foreign = entries.clone();
        {
            let watch = identity_probe::Watch::new(&authority);
            assert_eq!(gate(None).installed_alignment(&foreign, &rows), None);
            assert_eq!(watch.hashes(), 0);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    assert_eq!(
                        gate(None).installed_alignment(&entries, &rows),
                        Some(Ok(()))
                    );
                });
            });
            assert_eq!((watch.hashes(), watch.computations()), (3, 0));
        }
        rows[1] = wrong[0].clone();
        assert_eq!(observe(None, &rows, 3), Some(Err(1)));
        wrong[2] = rows[1].clone();
        assert_eq!(observe(None, &wrong, 3), Some(Err(0)));
    }

    /// An unrelated real receipt for exercising checks that precede step S.
    pub(crate) fn independent_receipt() -> VerifiedSignature {
        let (authority, keys) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "receipt".into())])
        .sign(keys.private_key());
        VerifiedSignature::verify_for_test(&signed)
    }
    /// Core's verdict for one batch input verified on its own ([`verify_ed25519_batch`]).
    fn verified_alone(input: Option<Ed25519BatchInput<'_>>) -> Ed25519BatchVerdict {
        verify_ed25519_batch(
            None,
            vec![input],
            core::num::NonZeroUsize::new(64).expect("a batch size"),
            None,
        )
        .pop()
        .expect("one verdict per input")
    }

    fn checked_signature_of<T: norito::codec::Encode>(
        private_key: &PrivateKey,
        payload: &T,
    ) -> SignatureOf<T> {
        SignatureOf::try_new(private_key, payload).expect("test fixture signing should succeed")
    }
    fn checked_fixture_keypair(seed: Vec<u8>, algorithm: Algorithm) -> KeyPair {
        KeyPair::try_from_seed(seed, algorithm).expect("test fixture key derivation should succeed")
    }
    /// Ed25519, which [`transaction_fixture_policy`] admits; the default ML-DSA is not admitted.
    fn checked_random_tx_keypair() -> KeyPair {
        checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519)
    }
    /// An account [`transaction_fixture_policy`] admits and the single-Ed25519 paths accept.
    fn gen_ed25519_account() -> (AccountId, KeyPair) {
        let keypair = checked_random_tx_keypair();
        (AccountId::new(keypair.public_key().clone()), keypair)
    }
    fn checked_random_tx_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
        KeyPair::try_random_with_algorithm(algorithm)
            .expect("transaction fixture key generation should succeed")
    }
    fn test_network_id() -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0x15; Hash::LENGTH]),
        ))
    }
    #[test]
    fn tx_fixture_key_generation_preserves_algorithms() {
        assert_eq!(
            checked_random_tx_keypair().public_key().algorithm(),
            Algorithm::Ed25519
        );
        for algorithm in [Algorithm::Ed25519, Algorithm::Secp256k1] {
            assert_eq!(
                checked_random_tx_keypair_with_algorithm(algorithm)
                    .public_key()
                    .algorithm(),
                algorithm
            );
        }
    }
    fn single_lane_assignment(catalog: &DataSpaceCatalog) -> super::LaneAssignment<'_> {
        super::LaneAssignment {
            lane_id: TestLaneId::SINGLE,
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: catalog,
        }
    }
    fn new_account_in_domain(
        account_id: &AccountId,
        _domain_id: &DomainId,
    ) -> iroha_data_model::account::NewAccount {
        Account::new(account_id.clone())
    }
    fn world_with_authority(domain: &str) -> (World, AccountId, KeyPair) {
        let (authority_id, key_pair) = gen_ed25519_account();
        let domain_id = DomainId::try_new(domain, "universal").expect("domain id");
        let domain = Domain::new(domain_id.clone()).build(&authority_id);
        let account = new_account_in_domain(&authority_id, &domain_id).build(&authority_id);
        (World::with([domain], [account], []), authority_id, key_pair)
    }
    fn original_component_successor_header(state: &State) -> BlockHeader {
        let view = state.view();
        let parent = view
            .latest_block()
            .expect("completed original State read")
            .expect("original applied signed genesis or successor");
        BlockHeader::new(
            NonZeroU64::new(u64::try_from(view.height()).expect("height fits") + 1)
                .expect("actual successor height"),
            Some(parent.hash()),
            None,
            u64::try_from(parent.header().creation_time().as_millis()).expect("time fits") + 1,
            0,
        )
    }
    #[test]
    fn transaction_component_fixture_retains_signed_genesis_and_exact_successor() {
        let (world, _, _) = world_with_authority("wonderland");
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        assert!(
            crate::sumeragi::lanes::routing::committed_root_scope(state.view().world()).is_none()
        );
        let chain = crate::block::tests::component_chain(state);
        let header = original_component_successor_header(chain.state());
        assert_eq!(chain.state().committed_height(), 1);
        assert_eq!(header.height().get(), 2);
        assert_eq!(header.prev_block_hash(), Some(chain.genesis().hash()));
        assert_eq!(
            header.creation_time(),
            chain.genesis().header().creation_time() + Duration::from_millis(1)
        );
        assert!(
            crate::sumeragi::lanes::routing::committed_root_scope(chain.state().view().world())
                .is_some()
        );
    }
    #[test]
    fn component_transaction_applies_one_shot_callback_and_its_completion() {
        use crate::smartcontracts::isi::triggers::set::SetReadOnly as _;
        use iroha_data_model::{
            events::execute_trigger::ExecuteTriggerEventFilter,
            isi::ExecuteTrigger,
            trigger::action::{Action, Repeats},
        };

        let (world, authority, keys) = world_with_authority("wonderland");
        let chain = crate::block::tests::component_chain(State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        ));
        let state = chain.state();
        let id: TriggerId = "component_once".parse().unwrap();
        let key: Name = "callback_applied".parse().unwrap();
        let effect = InstructionBox::from(SetKeyValue::account(
            authority.clone(),
            key.clone(),
            Json::new(true),
        ));
        let action = Action::new(
            vec![effect.clone()],
            Repeats::Exactly(1),
            authority.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(id.clone())
                .under_authority(authority.clone()),
        )
        .unwrap();
        let mut builder = TransactionBuilder::new(
            chain.network_id(),
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder.set_creation_time(chain.genesis().header().creation_time());
        let signed = builder
            .with_instructions([
                InstructionBox::from(Register::trigger(Trigger::new(id.clone(), action))),
                InstructionBox::from(ExecuteTrigger::new(id.clone())),
            ])
            .sign(keys.private_key());
        let call = signed.hash_as_entrypoint();
        let (_clock, time_source) = TimeSource::new_mock(signed.creation_time());
        let accepted = AcceptedTransaction::accept_with_time_source(
            signed,
            &chain.network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            &time_source,
        )
        .unwrap();
        let mut block = state.block(original_component_successor_header(state));
        let steps = execute_component_transaction_for_testing(
            &mut block,
            accepted,
            &mut IvmCache::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            steps,
            [DataTriggerStep {
                id: id.clone(),
                instructions: ExecutionStep(vec![effect].into()),
            }]
        );
        let completions: Vec<_> = block
            .world
            .pending_external_events()
            .iter()
            .filter_map(|event| match event {
                EventBox::TriggerCompleted(event) => Some(event),
                _ => None,
            })
            .collect();
        assert_eq!(
            completions,
            [&TriggerCompletedEvent::new(
                id.clone(),
                call,
                0,
                TriggerCompletedOutcome::Success
            )]
        );
        assert!(block.world.triggers().inspect_by_id(&id, |_| ()).is_none());
        block.commit_world_overlay_for_testing().unwrap();
        let view = state.view();
        assert_eq!(
            view.world()
                .account(&authority)
                .unwrap()
                .metadata()
                .get(&key),
            Some(&Json::new(true))
        );
    }
    fn configure_active_same_dataspace_lanes(state: &State, lane_count: NonZeroU32) {
        let lanes = (1..lane_count.get())
            .map(|index| LaneConfig {
                id: TestLaneId::new(index),
                alias: format!("lane-{index}"),
                dataspace_id: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                ..LaneConfig::default()
            })
            .collect();
        state
            .apply_lane_lifecycle(&iroha_data_model::nexus::LaneLifecyclePlan {
                additions: lanes,
                retire: Vec::new(),
            })
            .expect("install same-dataspace lanes through their lifecycle");
    }

    fn configure_active_autoscale_sibling(state: &mut State) {
        let mut elastic_lane = LaneConfig {
            id: TestLaneId::new(1),
            alias: "elastic-lane-1".to_owned(),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            ..LaneConfig::default()
        };
        elastic_lane
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
        elastic_lane
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "1".to_owned());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);

        let mut nexus = state.nexus_snapshot();
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lane_id = nonzero!(1_u32);
        nexus.autoscale.max_lane_id_exclusive = nonzero!(2_u32);
        state
            .set_nexus_from_config(nexus)
            .expect("enable pre-genesis autoscale policy");
        state
            .apply_autoscale_lane_lifecycle_for_tests(&iroha_data_model::nexus::LaneLifecyclePlan {
                additions: vec![elastic_lane],
                retire: Vec::new(),
            })
            .expect("install the authenticated elastic sibling");
    }

    fn lane_manifest_status(
        lane: TestLaneId,
        governance: Option<&str>,
        rules: GovernanceRules,
    ) -> LaneManifestStatus {
        LaneManifestStatus {
            lane,
            alias: format!("lane-{}", lane.as_u32()),
            dataspace: TestDataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: governance.map(str::to_owned),
            manifest_path: Some(PathBuf::from(format!(
                "/tmp/lane-{}.manifest.json",
                lane.as_u32()
            ))),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        }
    }

    fn runtime_upgrade_rules(allow: bool) -> GovernanceRules {
        let mut rules = GovernanceRules::default();
        rules.hooks.runtime_upgrade = Some(RuntimeUpgradeHook {
            allow,
            require_metadata: false,
            metadata_key: None,
            allowed_ids: None,
        });
        rules
    }

    fn runtime_upgrade_transaction(authority: AccountId, keypair: &KeyPair) -> SignedTransaction {
        TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::runtime::change_set::test_support::attest_instruction()])
        .sign(keypair.private_key())
    }

    fn assert_not_permitted_contains<E: Into<ExecutionAttemptError<TransactionRejectionReason>>>(
        result: Result<(), E>,
        expected: &str,
    ) {
        let result: Result<(), ExecutionAttemptError<TransactionRejectionReason>> =
            result.map_err(Into::into);
        match result {
            Err(ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(message),
            ))) => {
                assert!(
                    message.contains(expected),
                    "expected rejection containing `{expected}`, got `{message}`"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
    }
    fn world_with_uaid_account(
        uaid: UniversalAccountId,
        dataspace: TestDataSpaceId,
        with_manifest: bool,
        manifest_active: bool,
    ) -> (World, AccountId) {
        let (authority, _) = gen_account_in("wonderland");
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
        let domain = Domain::new(domain_id.clone()).build(&authority);
        let account = new_account_in_domain(&authority, &domain_id)
            .with_uaid(Some(uaid))
            .build(&authority);
        let mut world = World::with([domain], [account], []);
        if with_manifest {
            let manifest = AssetPermissionManifest {
                version: ManifestVersion::default(),
                uaid,
                dataspace,
                issued_ms: 1,
                activation_epoch: 1,
                expiry_epoch: None,
                entries: Vec::new(),
            };
            let mut record = SpaceDirectoryManifestRecord::new(manifest);
            record.lifecycle.mark_activated(1);
            if !manifest_active {
                record.lifecycle.mark_expired(2);
            }
            let mut set = SpaceDirectoryManifestSet::default();
            set.upsert(record);
            world.space_directory_manifests.insert(uaid, set);
            if manifest_active {
                let mut bindings = UaidDataspaceBindings::default();
                bindings.bind_account(dataspace, authority.clone());
                world.uaid_dataspaces.insert(uaid, bindings);
            }
        }
        (world, authority)
    }
    #[test]
    fn lane_identity_rejects_uaid_without_dataspace_binding() {
        let uaid = UniversalAccountId::from_hash(Hash::new(b"tx::uaid-no-manifest"));
        let dataspace = TestDataSpaceId::new(7);
        let (world, authority) = world_with_uaid_account(uaid, dataspace, false, true);
        let world_view = world.view();
        let err =
            super::extract_lane_identity_metadata(&world_view, &authority, dataspace, "lane-x")
                .expect_err("UAID routing must require a dataspace binding");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg)) => {
                assert!(
                    msg.contains("not bound to dataspace"),
                    "expected missing binding rejection message, got {msg}"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
    }
    #[test]
    fn lane_policy_allows_space_directory_manifest_publish_before_uaid_binding_exists() {
        let chain: ChainId = "space-directory-publish".parse().unwrap();
        let uaid = UniversalAccountId::from_hash(Hash::new(b"tx::publish-manifest"));
        let dataspace = TestDataSpaceId::new(10);
        let (authority, keypair) = gen_account_in("wonderland");
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
        let domain = Domain::new(domain_id.clone()).build(&authority);
        let account = new_account_in_domain(&authority, &domain_id)
            .with_uaid(Some(uaid))
            .build(&authority);
        let world = World::with([domain], [account], []);
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain.clone(),
        );
        let policy = LaneCompliancePolicy {
            id: LaneCompliancePolicyId::new(Hash::prehashed([0xBC; 32])),
            version: 1,
            lane_id: TestLaneId::SINGLE,
            dataspace_id: dataspace,
            jurisdiction: JurisdictionSet::default(),
            deny: vec![LaneComplianceRule {
                selector: ParticipantSelector {
                    account: Some(authority.clone()),
                    ..ParticipantSelector::default()
                },
                reason_code: Some("unbound uaid".to_string()),
                jurisdiction_override: JurisdictionSet::default(),
            }],
            allow: Vec::new(),
            transfer_limits: Vec::new(),
            audit_controls: AuditControls::default(),
            metadata: Metadata::default(),
        };
        let engine = LaneComplianceEngine::from_policies(vec![policy], false).expect("engine");
        state.install_lane_compliance_engine(Some(Arc::new(engine)));
        let manifest = AssetPermissionManifest {
            version: ManifestVersion::default(),
            uaid,
            dataspace,
            issued_ms: 1,
            activation_epoch: 0,
            expiry_epoch: None,
            entries: Vec::new(),
        };
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([PublishSpaceDirectoryManifest { manifest }])
        .sign(keypair.private_key());
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::SINGLE,
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };
        super::enforce_lane_policies(&tx, &stx, &assignment)
            .expect("manifest publication creates the UAID dataspace binding");
    }
    #[test]
    fn lane_identity_rejects_inactive_target_manifest() {
        let uaid = UniversalAccountId::from_hash(Hash::new(b"tx::uaid-inactive-manifest"));
        let dataspace = TestDataSpaceId::new(9);
        let (world, authority) = world_with_uaid_account(uaid, dataspace, true, false);
        let world_view = world.view();
        let err =
            super::extract_lane_identity_metadata(&world_view, &authority, dataspace, "lane-x")
                .expect_err("inactive target manifest must be rejected");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg)) => {
                assert!(
                    msg.contains("not active"),
                    "expected inactive-manifest rejection message, got {msg}"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
    }
    #[test]
    fn dataspace_label_helper_uses_alias_and_fallback() {
        use iroha_data_model::nexus::DataSpaceMetadata;
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: TestDataSpaceId::new(7),
                alias: "alpha".to_string(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .expect("valid catalog");
        let label = super::dataspace_label_from_catalog(&catalog, TestDataSpaceId::new(7));
        assert_eq!(label, "alpha");
        let fallback = super::dataspace_label_from_catalog(&catalog, TestDataSpaceId::new(9));
        assert_eq!(fallback, "9");
    }
    #[test]
    fn duration_since_epoch_with_ok_result_passes_through() {
        let expected = Duration::from_secs(42);
        let actual = super::duration_since_epoch_with_fallback(Ok(expected));
        assert_eq!(actual, expected);
    }
    #[test]
    fn duration_since_epoch_with_err_falls_back_to_zero() {
        let skew_error = SystemTime::UNIX_EPOCH
            .duration_since(SystemTime::UNIX_EPOCH + Duration::from_secs(5))
            .unwrap_err();
        let actual = super::duration_since_epoch_with_fallback(Err(skew_error));
        assert_eq!(actual, Duration::ZERO);
    }
    #[test]
    fn admission_time_uses_the_network_time_snapshot() {
        let expected = Duration::from_secs(42);
        let status = crate::time::NetworkTimeStatus {
            now: SystemTime::UNIX_EPOCH + expected,
            offset_ms: 10,
            confidence_ms: 1,
            sample_count: 3,
            peer_count: 3,
            fallback: false,
            health: crate::time::NtsHealth {
                min_samples_ok: true,
                offset_ok: true,
                confidence_ok: true,
                healthy: true,
            },
        };
        assert_eq!(super::unix_time_from_network_status(status), expected);
    }
    #[test]
    fn future_transaction_rejection_retains_the_exact_admission_clock_boundary() {
        let (_handle, source) = TimeSource::new_mock(Duration::from_secs(12));
        let tx = TransactionBuilder::new_genesis_with_time_source(
            GENESIS_ACCOUNT.id.clone(),
            &source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::DEBUG, "future clock boundary".to_owned())])
        .sign(&GENESIS_ACCOUNT.key);
        let drift = Duration::from_millis(1_000);
        AcceptedTransaction::validate_common_envelope(&tx, drift, Duration::from_secs(11))
            .expect("exact maximum future drift remains accepted");
        let error = AcceptedTransaction::validate_common_envelope(
            &tx,
            drift,
            Duration::from_millis(10_999),
        )
        .expect_err("one millisecond beyond the configured drift is rejected");
        assert_eq!(
            error,
            super::AcceptTransactionFail::TransactionInTheFuture {
                creation_time_ms: 12_000,
                now_ms: 10_999,
                max_clock_drift_ms: 1_000,
            }
        );
        let rendered = error.to_string();
        for value in ["12000", "10999", "1000"] {
            assert!(rendered.contains(value), "{rendered}");
        }
        AcceptedTransaction::validate_common_envelope(&tx, drift, Duration::from_millis(12_001))
            .expect("a transaction created before the admission snapshot is not future-dated");
    }
    #[test]
    fn validate_genesis_with_now_uses_supplied_timestamp() {
        let far_future = Duration::from_secs(10_000_000_000);
        let (_handle, time_source) = TimeSource::new_mock(far_future);
        let tx = TransactionBuilder::new_genesis_with_time_source(
            GENESIS_ACCOUNT.id.clone(),
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::DEBUG,
            "genesis timestamp check".to_string(),
        )])
        .sign(&GENESIS_ACCOUNT.key);
        AcceptedTransaction::validate_genesis_with_now(
            &tx,
            Duration::from_secs(1),
            &GENESIS_ACCOUNT.id,
            far_future,
        )
        .expect("genesis validation should use provided timestamp");
    }
    #[test]
    fn accepted_genesis_records_its_validation_time() {
        let now = super::current_unix_time();
        let (_handle, time_source) = TimeSource::new_mock(now);
        let tx = TransactionBuilder::new_genesis_with_time_source(
            GENESIS_ACCOUNT.id.clone(),
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::DEBUG,
            "genesis validation timestamp".to_string(),
        )])
        .sign(&GENESIS_ACCOUNT.key);
        let accepted =
            AcceptedTransaction::accept_genesis(tx, Duration::from_secs(60), &GENESIS_ACCOUNT.id)
                .expect("genesis transaction should be accepted");
        assert!(accepted.validation_time().is_some());
    }
    #[test]
    fn validate_genesis_with_now_rejects_invalid_transaction_signature() {
        let now = Duration::from_secs(10_000);
        let (_handle, time_source) = TimeSource::new_mock(now);
        let mut tx = TransactionBuilder::new_genesis_with_time_source(
            GENESIS_ACCOUNT.id.clone(),
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::DEBUG,
            "genesis signature check".to_string(),
        )])
        .sign(&GENESIS_ACCOUNT.key);
        let unrelated = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        tx.set_signature(TransactionSignature(checked_signature_of(
            unrelated.private_key(),
            tx.payload(),
        )));
        assert!(matches!(
            AcceptedTransaction::validate_genesis_with_now(
                &tx,
                Duration::from_secs(1),
                &GENESIS_ACCOUNT.id,
                now,
            ),
            Err(AcceptTransactionFail::SignatureVerification(_))
        ));
    }
    #[test]
    fn runtime_and_genesis_transaction_domains_are_disjoint() {
        let now = Duration::from_secs(10_000);
        let (_handle, time_source) = TimeSource::new_mock(now);
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xA5; Hash::LENGTH])),
        );
        let fee_payment =
            || iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None);
        let runtime = TransactionBuilder::new_with_time_source(
            network_id,
            GENESIS_ACCOUNT.id.clone(),
            &time_source,
            fee_payment(),
        )
        .with_instructions([Log::new(Level::DEBUG, "runtime domain".to_string())])
        .sign(&GENESIS_ACCOUNT.key);
        let genesis = TransactionBuilder::new_genesis_with_time_source(
            GENESIS_ACCOUNT.id.clone(),
            &time_source,
            fee_payment(),
        )
        .with_instructions([Log::new(Level::DEBUG, "genesis domain".to_string())])
        .sign(&GENESIS_ACCOUNT.key);
        let crypto_cfg = transaction_fixture_policy();
        assert!(matches!(
            AcceptedTransaction::validate_genesis_with_now(
                &runtime,
                Duration::from_secs(1),
                &GENESIS_ACCOUNT.id,
                now,
            ),
            Err(AcceptTransactionFail::TransactionDomainMismatch(Mismatch {
                expected: TransactionDomain::Genesis,
                actual: TransactionDomain::Network(actual),
            })) if actual == network_id
        ));
        assert!(matches!(
            AcceptedTransaction::validate_with_now(
                &genesis,
                &network_id,
                Duration::from_secs(1),
                TransactionParameters::default(),
                &crypto_cfg,
                now,
            ),
            Err(AcceptTransactionFail::TransactionDomainMismatch(Mismatch {
                expected: TransactionDomain::Network(expected),
                actual: TransactionDomain::Genesis,
            })) if expected == network_id
        ));
    }
    #[test]
    fn signature_limit_allows_count_at_cap() {
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            nonzero!(3_u64),
            nonzero!(16_u64),
            nonzero!(2048_u64),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        super::AcceptedTransaction::ensure_signature_limit(3, &limits)
            .expect("signature count at cap should be accepted");
    }
    #[test]
    fn signature_limit_rejects_counts_above_cap() {
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            nonzero!(3_u64),
            nonzero!(16_u64),
            nonzero!(2048_u64),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        let err = super::AcceptedTransaction::ensure_signature_limit(4, &limits)
            .expect_err("signature count above cap must be rejected");
        match err {
            super::AcceptTransactionFail::TransactionLimit(fail) => {
                assert!(
                    fail.reason.contains("Too many signatures"),
                    "error message should explain the signature cap: {:?}",
                    fail.reason
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    mod signature_rejection_tests {
        //! Verifies stable rejection-code classification for malformed
        //! signature bundles and transaction-domain metadata.
        //!
        //! Kept isolated from the transaction implementation's production code.
        use super::*;
        include!("tx/signature_rejection_tests.rs");
    }
    #[test]
    fn multisig_authority_rejected_with_stable_code() {
        let (authority, keypair) = gen_ed25519_account();
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder = builder.with_instructions([Log::new(Level::INFO, "multisig".into())]);
        let tx = builder.sign(keypair.private_key());
        let member = MultisigMember::new(keypair.public_key().clone(), 1).expect("member is valid");
        let policy = MultisigPolicy::new(1, vec![member]).expect("policy is valid");
        let multisig_authority = AccountId::new_multisig(policy.clone());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let refusal = |tx: SignedTransaction| {
            let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
            match AcceptedTransaction::accept_with_time_source(
                tx,
                &test_network_id(),
                Duration::ZERO,
                limits,
                &crypto_cfg,
                &time_source,
            ) {
                Err(AcceptTransactionFail::SignatureVerification(fail)) => fail,
                other => panic!("expected SignatureVerification failure, got {other:?}"),
            }
        };
        // Step W2: the carried single-key witness does not match a multisig authority.
        let fail = refusal(tx.with_authority(multisig_authority.clone()));
        assert_eq!(
            fail.code(),
            SignatureRejectionCode::AuthorityWitnessMismatch
        );
        assert_eq!(
            fail.detail,
            TransactionSignatureError::AuthorityWitnessMismatch.to_string()
        );
        // Step W2b: the authority's own policy as witness, without its bundle.
        let signed = TransactionBuilder::new(
            test_network_id(),
            multisig_authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "multisig".into())])
        .sign_multisig_with_policy(&policy, [keypair.private_key()]);
        let mut fields = norito::json::to_value(&signed).expect("signed transaction JSON");
        fields
            .as_object_mut()
            .expect("signed transaction object")
            .insert("multisig_signatures".to_owned(), norito::json::Value::Null);
        let unbundled: SignedTransaction =
            norito::json::from_value(fields).expect("a multisig envelope without a bundle decodes");
        let fail = refusal(unbundled);
        assert_eq!(
            fail.code(),
            SignatureRejectionCode::MissingSignatures,
            "expected multisig missing-signatures code"
        );
        assert_eq!(
            fail.detail,
            "missing multisig signatures for multisig authority"
        );
    }
    #[test]
    fn multisig_authority_accepts_mixed_curves_with_quorum() {
        let member_ed = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let member_secp = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let members = vec![
            MultisigMember::new(member_ed.public_key().clone(), 1).expect("member ed"),
            MultisigMember::new(member_secp.public_key().clone(), 1).expect("member secp"),
        ];
        let policy = MultisigPolicy::new(2, members).expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder = builder.with_instructions([Log::new(Level::INFO, "multisig ok".into())]);
        let tx = builder.sign_multisig_with_policy(
            &policy,
            [member_ed.private_key(), member_secp.private_key()],
        );
        let wire = iroha_version::codec::EncodeVersioned::encode_versioned(&tx);
        let decoded = DecodedVersionedSignedTransaction::decode_versioned(&wire).unwrap();
        assert_eq!(
            decoded
                .prepared
                .identities_for_test(decoded.signed())
                .stateless_cache_key,
            StatelessValidationCacheKey::new(&tx)
        );
        assert_eq!(
            decoded.prepared.signed_bytes.as_deref().unwrap().as_slice(),
            norito::encode_canonical(&tx).unwrap()
        );
        // Decoding is framing only (`specs/account_id_commitment.md` section 9.4, D4): the
        // entrypoint frame is built after the checks before step S.
        assert!(decoded.prepared.entrypoint_bytes.is_none());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("multisig with quorum should be accepted");
    }
    #[test]
    fn multisig_authority_rejects_unknown_signer() {
        let member_key = checked_random_tx_keypair();
        let member =
            MultisigMember::new(member_key.public_key().clone(), 2).expect("member is valid");
        let policy = MultisigPolicy::new(2, vec![member]).expect("policy is valid");
        let rogue = checked_random_tx_keypair();
        // A canonical bundle (members strictly increasing, the primary signature first) whose
        // second entry names a member index the one-member policy does not have reaches
        // membership validation.
        let mut tx = TransactionBuilder::new(
            test_network_id(),
            AccountId::new_multisig(policy.clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "multisig".into())])
        .sign_multisig_with_policy(&policy, [member_key.private_key()]);
        let mut entries = tx
            .multisig_signatures()
            .expect("multisig bundle")
            .signatures
            .clone();
        entries.push(
            iroha_data_model::transaction::signed::MultisigSignature::new(
                1,
                checked_signature_of(rogue.private_key(), tx.payload()),
            ),
        );
        tx.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(entries),
        );
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.code(), SignatureRejectionCode::UnknownSigner);
            }
            other => panic!("expected UnknownSigner rejection, got {other:?}"),
        }
    }
    #[test]
    fn multisig_authority_rejects_insufficient_weight_bundle() {
        let signer = checked_random_tx_keypair();
        let other = checked_random_tx_keypair();
        let members = vec![
            MultisigMember::new(signer.public_key().clone(), 1).expect("member"),
            MultisigMember::new(other.public_key().clone(), 1).expect("member"),
        ];
        let policy = MultisigPolicy::new(2, members).expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder = builder
            .with_instructions([Log::new(Level::INFO, "insufficient multisig weight".into())]);
        let tx = builder.sign_multisig_with_policy(&policy, [signer.private_key()]);
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.code(), SignatureRejectionCode::InsufficientWeight);
            }
            other => panic!("expected InsufficientWeight rejection, got {other:?}"),
        }
    }
    #[test]
    fn deactivated_contract_subject_remains_in_the_non_signing_index() {
        use iroha_data_model::{
            isi::smart_contract_code::DeactivateContractInstance, smart_contract::ContractAddress,
        };
        use iroha_model_base::domain::DomainId;
        let chain: ChainId = "contract-subject-direct-sign".parse().unwrap();
        let domain_id: DomainId = DomainId::try_new("contracts", "universal").unwrap();
        let deployer_keypair = checked_random_tx_keypair();
        let deployer = AccountId::new(deployer_keypair.public_key().clone());
        let contract_address = ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &deployer,
            1,
            iroha_model_base::topology::DataSpaceId::new(0),
        )
        .expect("derive contract address");
        let contract_subject = contract_address.subject_id();
        let domain = Domain::new(domain_id.clone()).build(&deployer);
        let deployer_account = new_account_in_domain(&deployer, &domain_id).build(&deployer);
        let mut world = World::with([domain], [deployer_account], []);
        let contract_code_hash = iroha_crypto::Hash::new(b"contract-code");
        let lifecycle_permission: Permission =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode
                .into();
        world
            .account_permissions
            .insert(deployer.clone(), Permissions::from([lifecycle_permission]));
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        let mut state_tx = block.transaction();
        state_tx
            .world
            .bind_inactive_contract_subject_for_testing(contract_address.clone(), deployer.clone());
        state_tx
            .world
            .contract_subject_bindings
            .get_mut(&contract_address)
            .expect("seed retained lifecycle")
            .lifecycle
            .active_code_hash = Some(contract_code_hash);
        state_tx
            .world
            .contract_subject_bindings
            .get_mut(&contract_address)
            .unwrap()
            .lifecycle
            .retained_code_hash = Some(contract_code_hash);
        state_tx
            .world
            .contract_instances
            .insert(contract_address.clone(), contract_code_hash);
        DeactivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            reason: Some("retired for signer-history regression".to_owned()),
        }
        .execute(&deployer, &mut state_tx)
        .expect("deactivate contract instance");
        let retained_binding = state_tx
            .world
            .contract_subject_bindings
            .get(&contract_address)
            .expect("deactivation must retain typed subject history");
        assert_eq!(retained_binding.subject, contract_subject);
        state_tx.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("commit contract deactivation");
        assert!(
            code::is_historical_contract_subject(state.view().world(), &contract_subject),
            "deactivation must retain the canonical subject in the admission-denial index"
        );
    }
    fn registered_multisig_authority() -> (
        crate::sumeragi::test_chain::CertifiedTestChain,
        MultisigPolicy,
        iroha_crypto::KeyPair,
        iroha_crypto::KeyPair,
    ) {
        use iroha_model_base::domain::DomainId;
        let chain: ChainId = "multisig-direct".parse().unwrap();
        let domain_id: DomainId = DomainId::try_new("multisig", "universal").unwrap();
        let signer1 = checked_random_tx_keypair();
        let signer2 = checked_random_tx_keypair();
        let signer1_id = AccountId::new(signer1.public_key().clone());
        let signer2_id = AccountId::new(signer2.public_key().clone());
        let policy = MultisigPolicy::new(
            2,
            vec![
                MultisigMember::new(signer1.public_key().clone(), 1).expect("signer1 member"),
                MultisigMember::new(signer2.public_key().clone(), 1).expect("signer2 member"),
            ],
        )
        .expect("multisig policy");
        let spec = MultisigSpec::new(
            policy.clone(),
            NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("nonzero multisig ttl"),
        );
        let multisig_id = spec.account_id();
        let domain = Domain::new(domain_id.clone()).build(&signer1_id);
        let accounts = [
            new_account_in_domain(&signer1_id, &domain_id).build(&signer1_id),
            new_account_in_domain(&signer2_id, &domain_id).build(&signer2_id),
        ];
        let world = World::with([domain], accounts, []);
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        config.genesis_key = signer1.clone();
        config
            .genesis_instructions
            .push(InstructionBox::from(MultisigRegister::from_spec(
                domain_id.clone(),
                spec,
            )));
        let chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("register the multisig account through the original signed genesis");
        assert_eq!(
            chain
                .state()
                .view()
                .world()
                .account_controller(&multisig_id),
            Some(&AccountController::multisig(policy.clone())),
            "registration recorded the policy"
        );
        (chain, policy, signer1, signer2)
    }

    /// A registered multisig authority's own non-envelope transaction, signed by a quorum
    /// of its members, is refused by stateful admission (`validate_stateful_admission`)
    /// with `MULTISIG_DIRECT_SIGN_REJECTION`: the controller record, not metadata, marks
    /// the account (`specs/account_id_commitment.md` section 7.1). An unregistered
    /// multisig authority reaching execution is refused by execution-start check 1
    /// (`executor_controller_record` `multisig_without_record_requires_registration`).
    #[test]
    fn multisig_account_direct_signing_rejected_in_validation() {
        let (mut chain, policy, signer1, signer2) = registered_multisig_authority();
        let multisig_id = AccountId::new_multisig(policy.clone());
        let tx = TransactionBuilder::new(
            chain.network_id(),
            multisig_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "direct multisig signer bypass".into(),
        )])
        .sign_multisig_with_policy(&policy, [signer1.private_key(), signer2.private_key()]);
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("stateless admission accepts the quorum's signatures");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason))) => {
                assert_eq!(reason, MULTISIG_DIRECT_SIGN_REJECTION);
            }
            other => panic!("expected the multisig direct-sign refusal, got {other:?}"),
        }
    }
    #[test]
    fn multisig_signatory_role_does_not_block_direct_signing() {
        use iroha_model_base::domain::DomainId;
        let chain: ChainId = "multisig-role-only".parse().unwrap();
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
        let (authority_id, keypair) = gen_ed25519_account();
        let domain = Domain::new(domain_id.clone()).build(&authority_id);
        let account = new_account_in_domain(&authority_id, &domain_id).build(&authority_id);
        let mut world = World::with([domain], [account], []);
        let role_id: RoleId = format!("MULTISIG_SIGNATORY/{}/{}", domain_id, keypair.public_key())
            .parse()
            .expect("static multisig role must parse");
        let role = Role {
            id: role_id.clone(),
            permissions: Permissions::new(),
            permission_epochs: BTreeMap::new(),
        };
        world.roles.insert(role_id.clone(), role);
        world.account_roles.insert(
            crate::role::RoleIdWithOwner::new(authority_id.clone(), role_id),
            (),
        );
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply original signed four-validator genesis");
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "multisig direct sign role fallback".into(),
        )])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission must accept the signature shape");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        assert!(
            result.is_ok(),
            "single-key signatories with multisig roles should keep ordinary direct-signing rights: {result:?}"
        );
    }
    #[test]
    fn multisig_signatory_role_can_submit_multisig_propose_envelope() {
        use iroha_executor_data_model::isi::multisig::MultisigPropose;
        use iroha_model_base::domain::DomainId;
        let chain: ChainId = "multisig-propose-role-allowed".parse().unwrap();
        let home_domain: DomainId = DomainId::try_new("banka", "universal").unwrap();
        let target_domain: DomainId = DomainId::try_new("centralbank", "universal").unwrap();
        let signer1 = checked_random_tx_keypair();
        let signer2 = checked_random_tx_keypair();
        let signer1_id = AccountId::new(signer1.public_key().clone());
        let signer2_id = AccountId::new(signer2.public_key().clone());
        let retail_key = checked_random_tx_keypair();
        let retail_id = AccountId::new(retail_key.public_key().clone());
        let spec = MultisigSpec::new(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(signer1.public_key().clone(), 1).expect("signer1 member"),
                    MultisigMember::new(signer2.public_key().clone(), 1).expect("signer2 member"),
                ],
            )
            .expect("multisig policy"),
            NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("nonzero multisig ttl"),
        );
        let multisig_id = AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(signer1.public_key().clone(), 1).expect("signer1 member"),
                    MultisigMember::new(signer2.public_key().clone(), 1).expect("signer2 member"),
                ],
            )
            .expect("multisig policy"),
        );
        let home = Domain::new(home_domain.clone()).build(&signer1_id);
        let target = Domain::new(target_domain.clone()).build(&signer1_id);
        let signer1_account = new_account_in_domain(&signer1_id, &home_domain).build(&signer1_id);
        let signer2_account = new_account_in_domain(&signer2_id, &home_domain).build(&signer2_id);
        let world = World::with([home, target], [signer1_account, signer2_account], []);
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        config.genesis_key = signer1.clone();
        config
            .genesis_instructions
            .push(InstructionBox::from(MultisigRegister::from_spec(
                home_domain.clone(),
                spec,
            )));
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("register canonical multisig through the original signed genesis");
        let registration = Register::account(new_account_in_domain(&retail_id, &target_domain));
        let tx = TransactionBuilder::new(
            chain.network_id(),
            signer1_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([InstructionBox::from(MultisigPropose::new(
            multisig_id,
            iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new([0x61; 32])
                .unwrap(),
            vec![registration.into()],
            None,
        ))])
        .sign(signer1.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission must accept the signature shape");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("signed multisig envelope has a certified execution result")
            .1
            .result
            .0
            .clone();
        assert!(
            result.is_ok(),
            "multisig propose envelope should bypass direct-sign rejection for signatory roles: {result:?}"
        );
    }
    #[test]
    fn lane_validator_gating_allows_multisig_propose_envelope_from_live_signer() {
        use iroha_executor_data_model::isi::multisig::MultisigPropose;
        use iroha_model_base::domain::DomainId;
        let chain: ChainId = "multisig-propose-lane-validator-bypass".parse().unwrap();
        let home_domain: DomainId = DomainId::try_new("banka", "universal").unwrap();
        let target_domain: DomainId = DomainId::try_new("centralbank", "universal").unwrap();
        let signer1 = checked_random_tx_keypair();
        let signer2 = checked_random_tx_keypair();
        let validator = checked_random_tx_keypair();
        let signer1_id = AccountId::new(signer1.public_key().clone());
        let signer2_id = AccountId::new(signer2.public_key().clone());
        let validator_id = AccountId::new(validator.public_key().clone());
        let retail_key = checked_random_tx_keypair();
        let retail_id = AccountId::new(retail_key.public_key().clone());
        let spec = MultisigSpec::new(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(signer1.public_key().clone(), 1).expect("signer1 member"),
                    MultisigMember::new(signer2.public_key().clone(), 1).expect("signer2 member"),
                ],
            )
            .expect("multisig policy"),
            NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS).expect("nonzero multisig ttl"),
        );
        let multisig_id = AccountId::new_multisig(
            MultisigPolicy::new(
                2,
                vec![
                    MultisigMember::new(signer1.public_key().clone(), 1).expect("signer1 member"),
                    MultisigMember::new(signer2.public_key().clone(), 1).expect("signer2 member"),
                ],
            )
            .expect("multisig policy"),
        );
        let home = Domain::new(home_domain.clone()).build(&signer1_id);
        let target = Domain::new(target_domain.clone()).build(&signer1_id);
        let signer1_account = new_account_in_domain(&signer1_id, &home_domain).build(&signer1_id);
        let signer2_account = new_account_in_domain(&signer2_id, &home_domain).build(&signer2_id);
        let validator_account =
            new_account_in_domain(&validator_id, &home_domain).build(&validator_id);
        let world = World::with(
            [home, target],
            [signer1_account, signer2_account, validator_account],
            [],
        );
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 0);
        config.chain_id = chain;
        config
            .genesis_instructions
            .push(InstructionBox::from(MultisigRegister::from_spec(
                home_domain.clone(),
                spec,
            )));
        let chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("register canonical multisig through the original signed genesis source");
        let state = chain.state();
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "centralbank".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("parliament".to_string()),
                manifest_path: Some(std::path::PathBuf::from("/tmp/centralbank.manifest.json")),
                governance_rules: Some(GovernanceRules {
                    validators: vec![validator_id.clone()],
                    ..GovernanceRules::default()
                }),
                privacy_commitments: Vec::new(),
            },
        );
        let registry = std::sync::Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let policy_manifests = Arc::clone(&registry);
        let registration = Register::account(new_account_in_domain(&retail_id, &target_domain));
        let tx = TransactionBuilder::new(
            chain.network_id(),
            signer1_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([InstructionBox::from(MultisigPropose::new(
            multisig_id,
            iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new([0x61; 32])
                .unwrap(),
            vec![registration.into()],
            None,
        ))])
        .sign(signer1.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let accepted = AcceptedTransaction::accept_with_time_source(
            tx,
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission must accept the signature shape");
        let header = original_component_successor_header(state);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let mut ivm_cache = IvmCache::new();
        let result =
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None);
        assert!(
            result.is_ok(),
            "lane validator gating should not reject multisig propose envelopes from live signers: {result:?}"
        );
    }
    #[test]
    fn lane_validator_gating_ignores_non_governance_transactions() {
        let chain: ChainId = "lane-validator-gating-plain-transfer".parse().unwrap();
        let (authority, authority_keypair) = gen_ed25519_account();
        let (validator_a, _) = gen_ed25519_account();
        let (validator_b, _) = gen_ed25519_account();
        let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
        let domain = Domain::new(domain_id.clone()).build(&authority);
        let authority_account = new_account_in_domain(&authority, &domain_id).build(&authority);
        let validator_a_account =
            new_account_in_domain(&validator_a, &domain_id).build(&validator_a);
        let second_validator_registration =
            new_account_in_domain(&validator_b, &domain_id).build(&validator_b);
        let world = World::with(
            [domain],
            [
                authority_account,
                validator_a_account,
                second_validator_registration,
            ],
            [],
        );
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let chain = crate::block::tests::component_chain(state);
        let state = chain.state();
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "paynet".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("parliament".to_string()),
                manifest_path: Some(std::path::PathBuf::from("/tmp/paynet.manifest.json")),
                governance_rules: Some(GovernanceRules {
                    validators: vec![validator_a.clone(), validator_b.clone()],
                    quorum: Some(2),
                    ..GovernanceRules::default()
                }),
                privacy_commitments: Vec::new(),
            },
        );
        let registry = std::sync::Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let policy_manifests = Arc::clone(&registry);
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "retail transfer".into())])
        .sign(authority_keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let accepted = AcceptedTransaction::accept_with_time_source(
            tx,
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission should accept transaction shape");
        let header = original_component_successor_header(state);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let mut ivm_cache = IvmCache::new();
        let result =
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None);
        assert!(
            result.is_ok(),
            "lane validator gating should ignore plain transactions that do not touch governance surfaces: {result:?}"
        );
    }
    #[test]
    fn native_execution_lane_collision_cannot_bypass_the_physical_policy_hook() {
        let (world, authority, keypair) = world_with_authority("wonderland");
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(2_u32));
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(
                    TestLaneId::SINGLE,
                    Some("parliament"),
                    runtime_upgrade_rules(false),
                ),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(true),
                ),
            ),
        ]);
        let mut metadata = Metadata::default();
        metadata.insert("expires_at_height".parse().unwrap(), Json::new(5_u64));
        metadata.insert("tx_sequence".parse().unwrap(), Json::new(1_u64));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([crate::runtime::change_set::test_support::attest_instruction()])
        .sign(keypair.private_key());
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        block.lane_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let mut overlay = block.transaction();
        let native =
            crate::queue::RoutingDecision::new(TestLaneId::new(1), TestDataSpaceId::UNIVERSAL);
        let accepted = AcceptedTransaction::new_unchecked(Cow::Borrowed(&tx));
        let policy_route = CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, native)
            .expect("completed original physical policy capture");
        assert_not_permitted_contains(
            StateBlock::validate_stateful_admission(
                &crate::executor::ExecutionFeeInput::new(&tx),
                &mut overlay,
                native,
                &policy_route,
                None,
            )
            .map(|_| ()),
            "runtime upgrade hook prohibits runtime upgrade instructions",
        );
        assert_eq!(overlay.current_lane_id, Some(native.lane_id));
        assert_eq!(overlay.current_dataspace_id, Some(native.dataspace_id));
        assert!(overlay.world.runtime_change_sets.iter().next().is_none());
    }

    #[test]
    fn native_execution_dataspace_mismatch_refuses_before_application_policy() {
        let (world, authority, keypair) = world_with_authority("wonderland");
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut metadata = Metadata::default();
        metadata.insert("expires_at_height".parse().unwrap(), Json::new(5_u64));
        metadata.insert("tx_sequence".parse().unwrap(), Json::new(1_u64));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([Log::new(Level::INFO, "mismatched scope".into())])
        .sign(keypair.private_key());
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let mut overlay = block.transaction();
        let native =
            crate::queue::RoutingDecision::new(TestLaneId::new(1), TestDataSpaceId::new(7));
        let accepted = AcceptedTransaction::new_unchecked(Cow::Borrowed(&tx));
        let policy_route = CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, native)
            .expect("completed original physical policy capture");
        assert_not_permitted_contains(
            StateBlock::validate_stateful_admission(
                &crate::executor::ExecutionFeeInput::new(&tx),
                &mut overlay,
                native,
                &policy_route,
                None,
            )
            .map(|_| ()),
            "physical policy dataspace differs from authenticated native source",
        );
        assert_eq!(overlay.current_lane_id, None);
        assert_eq!(overlay.current_dataspace_id, None);
    }

    // B15: the multisig envelope exemption from lane validator gating and the manifest quorum is
    // unreachable today. Gating applies to a runtime upgrade instruction, a contract target or
    // code registration (typed top-level instructions), a contract call, or IVM bytecode with
    // contract metadata, so an all-envelope transaction is never governance sensitive, whatever
    // its metadata or the lane's protected namespaces. The exemption stays; its rows need
    // regressions only once this premise fails.
    #[test]
    fn an_all_envelope_transaction_is_never_governance_sensitive() {
        let (authority, keypair) = gen_ed25519_account();
        let mut metadata = Metadata::default();
        metadata.insert(
            (*GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new("governance contract".to_owned()),
        );
        metadata.insert(
            (*CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new("contract".to_owned()),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([crate::tx::parse_fixtures::proposal(
            authority,
            vec![Log::new(Level::INFO, "envelope".into()).into()],
        )])
        .sign(keypair.private_key());
        let Executable::Instructions(instructions) = tx.instructions() else {
            panic!("an instruction transaction");
        };
        assert!(
            instructions_allow_multisig_envelope_authority_with_selection(
                instructions,
                &crate::runtime::release_catalog().unwrap().baseline,
            )
            .unwrap()
        );
        let mut rules = runtime_upgrade_rules(true);
        rules.protected_namespaces.insert("apps".parse().unwrap());
        assert!(
            !super::tx_requires_manifest_validator_gating(&rules, &tx),
            "an all-envelope transaction became governance sensitive: the multisig envelope \
             exemption in `enforce_lane_policies` (validator gating and the guarded \
             `enforce_manifest_quorum`) is now live and needs regressions for a local refusal \
             while it recognizes the envelope"
        );
    }

    /// Stateful admission of `tx` in a fresh overlay of `block`, under `limits` when given, and
    /// whether the overlay recorded a deferral.
    fn stateful_admission_within(
        block: &mut StateBlock<'_>,
        tx: &SignedTransaction,
        limits: Option<norito::DecodeLimits>,
    ) -> (Result<(), TransactionRejectionReason>, bool) {
        let mut overlay = block.transaction();
        let native =
            crate::queue::RoutingDecision::new(TestLaneId::SINGLE, TestDataSpaceId::UNIVERSAL);
        let accepted = AcceptedTransaction::new_unchecked(Cow::Borrowed(tx));
        let policy_route = CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, native)
            .expect("completed original physical policy capture");
        let result = if let Some(limits) = limits {
            norito::with_decode_limits_scope(limits, || {
                StateBlock::validate_stateful_admission(
                    &crate::executor::ExecutionFeeInput::new(tx),
                    &mut overlay,
                    native,
                    &policy_route,
                    None,
                )
                .map(|_| ())
            })
        } else {
            StateBlock::validate_stateful_admission(
                &crate::executor::ExecutionFeeInput::new(tx),
                &mut overlay,
                native,
                &policy_route,
                None,
            )
            .map(|_| ())
        };
        (result, overlay.is_execution_deferred())
    }

    fn zero_allocation_scope() -> Option<norito::DecodeLimits> {
        Some(norito::DecodeLimits::new(
            usize::MAX,
            usize::MAX,
            usize::MAX,
            0,
            usize::MAX,
        ))
    }

    #[test]
    fn stateful_admission_rereads_multisig_state_for_each_signed_authority() {
        let (world, authority, keypair) = world_with_authority("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert("expires_at_height".parse().unwrap(), Json::new(5_u64));
        metadata.insert("tx_sequence".parse().unwrap(), Json::new(1_u64));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([Log::new(Level::INFO, "direct signature".into())])
        .sign(keypair.private_key());
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let direct = |result: &Result<(), TransactionRejectionReason>| {
            matches!(result, Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)))
                if reason == MULTISIG_DIRECT_SIGN_REJECTION)
        };
        let key = crate::smartcontracts::isi::multisig::multisig_account_state_key(&authority);
        assert!(!direct(&stateful_admission_within(&mut block, &tx, None).0));
        let mut update = block.transaction();
        update.world.smart_contract_state.insert(key, vec![1]);
        update.apply();
        let (result, deferred) = stateful_admission_within(&mut block, &tx, None);
        assert!(!deferred && direct(&result), "{result:?}");
    }

    // B15: a local refusal while stateful admission recognizes the multisig envelope that exempts
    // an absent authority is no verdict on that authority. The deferral is recorded instead of
    // `AccountDoesNotExist`; before, the recognizer's error counted as "not an envelope".
    #[test]
    fn absent_authority_envelope_refusal_defers_stateful_admission() {
        let (world, member, _) = world_with_authority("wonderland");
        let (absent, keypair) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            absent,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::tx::parse_fixtures::proposal(
            member,
            vec![Log::new(Level::INFO, "absent authority".into()).into()],
        )])
        .sign(keypair.private_key());
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let absent = |result: &Result<(), TransactionRejectionReason>| {
            matches!(
                result,
                Err(TransactionRejectionReason::AccountDoesNotExist(_))
            )
        };
        let (refused, deferred) =
            stateful_admission_within(&mut block, &tx, zero_allocation_scope());
        assert!(
            deferred && refused.is_err() && !absent(&refused),
            "{refused:?}"
        );
        let (admitted, deferred) = stateful_admission_within(&mut block, &tx, None);
        assert!(!deferred && !absent(&admitted), "{admitted:?}");
    }

    // B15: a local refusal while stateful admission recognizes the multisig envelopes a multisig
    // account may sign directly is no verdict on the signer. The deferral is recorded instead of
    // the direct-signature rejection; before, the recognizer's error counted as "not an envelope".
    #[test]
    fn multisig_signer_envelope_refusal_defers_stateful_admission() {
        let (chain, policy, signer1, signer2) = registered_multisig_authority();
        let multisig_id = AccountId::new_multisig(policy.clone());
        let tx = TransactionBuilder::new(
            chain.network_id(),
            multisig_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::tx::parse_fixtures::proposal(
            multisig_id,
            vec![Log::new(Level::INFO, "multisig signer".into()).into()],
        )])
        .sign_multisig_with_policy(&policy, [signer1.private_key(), signer2.private_key()]);
        let mut block = chain
            .state()
            .block(BlockHeader::new(nonzero!(2_u64), None, None, 0, 0));
        let direct = |result: &Result<(), TransactionRejectionReason>| {
            matches!(result, Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)))
                if reason == MULTISIG_DIRECT_SIGN_REJECTION)
        };
        let (refused, deferred) =
            stateful_admission_within(&mut block, &tx, zero_allocation_scope());
        assert!(
            deferred && refused.is_err() && !direct(&refused),
            "{refused:?}"
        );
        let (admitted, deferred) = stateful_admission_within(&mut block, &tx, None);
        assert!(!deferred && !direct(&admitted), "{admitted:?}");
    }

    #[test]
    fn lane_validator_gating_inherits_same_dataspace_manifest_authority() {
        let chain: ChainId = "same-dataspace-lane-validator-gating".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (validator, _) = gen_account_in("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(2_u32));

        let authority_rules = GovernanceRules {
            validators: vec![validator],
            quorum: Some(1),
            ..GovernanceRules::default()
        };
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(TestLaneId::SINGLE, None, authority_rules),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(true),
                ),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority, &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "authority not part of lane validator set",
        );
    }

    #[test]
    fn lane_validator_gating_inherits_same_dataspace_manifest_quorum() {
        let chain: ChainId = "same-dataspace-lane-validator-quorum".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (secondary_validator, _) = gen_account_in("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(2_u32));

        let authority_rules = GovernanceRules {
            validators: vec![authority.clone(), secondary_validator],
            quorum: Some(2),
            ..GovernanceRules::default()
        };
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(TestLaneId::SINGLE, None, authority_rules),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(true),
                ),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority, &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "lane manifest quorum requires 2 validator approvals",
        );
    }

    #[test]
    fn lane_validator_gating_keeps_hooks_and_protected_namespaces_lane_local() {
        let chain: ChainId = "same-dataspace-lane-local-hook".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(2_u32));

        let mut authority_rules = runtime_upgrade_rules(true);
        authority_rules.validators = vec![authority.clone()];
        authority_rules.quorum = Some(1);
        authority_rules
            .protected_namespaces
            .insert(Name::from_str("apps").expect("protected namespace"));
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(TestLaneId::SINGLE, None, authority_rules),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(false),
                ),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority.clone(), &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "runtime upgrade hook prohibits runtime upgrade instructions",
        );

        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &test_network_id(),
            &authority,
            0,
            TestDataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let contract_tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([ActivateContractInstance {
            contract_address,
            expected_revision: 1,
            code_hash: Hash::prehashed([0_u8; 32]),
        }])
        .sign(keypair.private_key());
        let result = super::enforce_lane_policies(&contract_tx, &stx, &assignment);
        assert!(
            result.is_ok(),
            "a sibling lane's protected namespaces must not gate target-lane policy: {result:?}"
        );
    }

    #[test]
    fn lane_validator_gating_separates_static_and_autoscale_manifest_authority() {
        let chain: ChainId = "static-autoscale-manifest-authority".parse().unwrap();
        let (world, static_validator, static_keypair) = world_with_authority("wonderland");
        let (elastic_validator, elastic_keypair) = gen_account_in("wonderland");
        let mut state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_autoscale_sibling(&mut state);

        let mut static_rules = runtime_upgrade_rules(false);
        static_rules.validators = vec![static_validator.clone()];
        let mut elastic_rules = runtime_upgrade_rules(false);
        elastic_rules.validators = vec![elastic_validator.clone()];
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(TestLaneId::SINGLE, Some("parliament"), static_rules),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(TestLaneId::new(1), Some("parliament"), elastic_rules),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let static_tx = runtime_upgrade_transaction(static_validator, &static_keypair);
        let elastic_tx = runtime_upgrade_transaction(elastic_validator, &elastic_keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let static_assignment = single_lane_assignment(&stx.nexus.dataspace_catalog);
        let elastic_assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        for (tx, assignment) in [
            (&static_tx, &static_assignment),
            (&elastic_tx, &elastic_assignment),
        ] {
            assert_not_permitted_contains(
                super::enforce_lane_policies(tx, &stx, assignment),
                "runtime upgrade hook prohibits runtime upgrade instructions",
            );
        }
    }

    #[test]
    fn lane_validator_gating_rejects_conflicting_same_dataspace_authority() {
        let chain: ChainId = "same-dataspace-lane-validator-conflict".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (conflicting_validator, _) = gen_account_in("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(3_u32));

        let first_authority = GovernanceRules {
            validators: vec![authority.clone()],
            quorum: Some(1),
            ..GovernanceRules::default()
        };
        let conflicting_authority = GovernanceRules {
            validators: vec![conflicting_validator],
            quorum: Some(1),
            ..GovernanceRules::default()
        };
        let statuses = BTreeMap::from([
            (
                TestLaneId::SINGLE,
                lane_manifest_status(TestLaneId::SINGLE, None, first_authority),
            ),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(true),
                ),
            ),
            (
                TestLaneId::new(2),
                lane_manifest_status(TestLaneId::new(2), None, conflicting_authority),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority, &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "conflicting manifest validator pools",
        );
    }

    #[test]
    fn lane_validator_gating_rejects_missing_active_authority_source_manifest() {
        let chain: ChainId = "same-dataspace-missing-authority-manifest".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        configure_active_same_dataspace_lanes(&state, nonzero!(2_u32));

        let mut missing_source = lane_manifest_status(
            TestLaneId::SINGLE,
            Some("parliament"),
            GovernanceRules::default(),
        );
        missing_source.manifest_path = None;
        missing_source.governance_rules = None;
        let statuses = BTreeMap::from([
            (TestLaneId::SINGLE, missing_source),
            (
                TestLaneId::new(1),
                lane_manifest_status(
                    TestLaneId::new(1),
                    Some("parliament"),
                    runtime_upgrade_rules(true),
                ),
            ),
        ]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority, &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::new(1),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "no manifest was loaded",
        );
    }

    #[test]
    fn lane_validator_gating_preserves_exact_lane_authority_when_nexus_is_disabled() {
        let chain: ChainId = "disabled-nexus-lane-validator-gating".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (validator, _) = gen_account_in("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );

        let mut rules = runtime_upgrade_rules(true);
        rules.validators = vec![validator];
        rules.quorum = Some(1);
        let statuses = BTreeMap::from([(
            TestLaneId::SINGLE,
            lane_manifest_status(TestLaneId::SINGLE, Some("parliament"), rules),
        )]);
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));

        let tx = runtime_upgrade_transaction(authority, &keypair);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = single_lane_assignment(&stx.nexus.dataspace_catalog);

        assert_not_permitted_contains(
            super::enforce_lane_policies(&tx, &stx, &assignment),
            "authority not part of lane validator set",
        );
    }

    #[test]
    fn missing_authority_rejected_for_non_multisig_transaction() {
        let chain: ChainId = "missing-authority-regular".parse().unwrap();
        let (authority, keypair) = gen_ed25519_account();
        let world = World::new();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply original signed four-validator genesis");
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "regular".into())])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission should accept transaction shape");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        match result {
            Err(TransactionRejectionReason::AccountDoesNotExist(FindError::Account(id))) => {
                assert_eq!(id, authority, "unexpected missing-account id");
            }
            other => panic!("expected AccountDoesNotExist rejection, got {other:?}"),
        }
    }
    #[test]
    fn unregistered_authority_predicates_require_exact_first_self_registration() {
        let (authority, _) = gen_account_in("wonderland");
        let (other, _) = gen_account_in("wonderland");
        let exact = Executable::Instructions(
            vec![
                InstructionBox::from(Register::account(Account::new(authority.clone()))),
                InstructionBox::from(Log::new(Level::INFO, "after registration".into())),
            ]
            .into(),
        );
        assert!(executable_self_registers_authority(&exact, &authority));
        assert!(allows_unregistered_authority(&exact, &authority).unwrap());
        let registers_other = Executable::Instructions(
            vec![InstructionBox::from(Register::account(Account::new(other)))].into(),
        );
        assert!(!executable_self_registers_authority(
            &registers_other,
            &authority
        ));
        assert!(!allows_unregistered_authority(&registers_other, &authority).unwrap());
        let registration_is_not_first = Executable::Instructions(
            vec![
                InstructionBox::from(Log::new(Level::INFO, "before registration".into())),
                InstructionBox::from(Register::account(Account::new(authority.clone()))),
            ]
            .into(),
        );
        assert!(!executable_self_registers_authority(
            &registration_is_not_first,
            &authority
        ));
        assert!(!allows_unregistered_authority(&registration_is_not_first, &authority).unwrap());
        assert!(
            !allows_unregistered_authority(
                &Executable::Instructions(Vec::<InstructionBox>::new().into()),
                &authority,
            )
            .unwrap()
        );
    }
    #[test]
    fn missing_authority_self_register_allows_transaction() {
        let chain: ChainId = "missing-authority-self-register".parse().unwrap();
        let (authority, keypair) = gen_ed25519_account();
        let world = World::new();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply original signed four-validator genesis");
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([
            InstructionBox::from(Register::account(Account::new(authority.clone()))),
            InstructionBox::from(Log::new(Level::INFO, "self-register".into())),
        ])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission should accept transaction shape");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        assert!(result.is_ok(), "self-register flow should pass: {result:?}");
        assert!(
            chain
                .state()
                .view()
                .world()
                .accounts()
                .get(&authority)
                .is_some(),
            "authority account should be created by the first transaction"
        );
    }
    #[test]
    fn existing_authority_self_register_rejects_repetition_without_mutation() {
        let chain: ChainId = "existing-authority-self-register".parse().unwrap();
        let (authority, keypair) = gen_ed25519_account();
        let existing = Account::new(authority.clone()).build(&authority);
        let world = World::with([], [existing], []);
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply original signed four-validator genesis");
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([
            InstructionBox::from(Register::account(Account::new(authority.clone()))),
            InstructionBox::from(Log::new(Level::INFO, "self-register-again".into())),
        ])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission should accept transaction shape");
        let account_before = chain
            .state()
            .view()
            .world()
            .accounts()
            .get(&authority)
            .cloned();
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        assert!(
            matches!(&result,
                Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                    iroha_data_model::isi::error::InstructionExecutionError::Repetition(error)
                ))) if error.instruction == iroha_data_model::isi::InstructionType::Register
                    && error.id == IdBox::AccountId(authority.clone())
            ),
            "duplicate self-register must reject its exact existing identity: {result:?}"
        );
        assert_eq!(
            chain
                .state()
                .view()
                .world()
                .accounts()
                .get(&authority)
                .cloned(),
            account_before
        );
    }
    #[test]
    fn missing_authority_multisig_approve_reaches_instruction_validation() {
        let chain: ChainId = "missing-authority-multisig-approve".parse().unwrap();
        let (missing_authority, keypair) = gen_ed25519_account();
        let multisig_account = AccountId::new(checked_random_tx_keypair().public_key().clone());
        let instructions_hash = HashOf::new(&Vec::<InstructionBox>::new());
        let world = World::new();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply original signed four-validator genesis");
        let tx = TransactionBuilder::new(
            chain.network_id(),
            missing_authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([MultisigApprove::new(
            multisig_account.clone(),
            iroha_executor_data_model::isi::multisig::MultisigProposalId::derive(
                &chain.network_id(),
                &multisig_account.clone(),
                &iroha_executor_data_model::isi::multisig::MultisigProposalNonce::new([0x61; 32])
                    .unwrap(),
            ),
            instructions_hash,
        )])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("admission should accept transaction shape");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has an authenticated execution row")
            .1
            .result
            .0
            .clone();
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                iroha_data_model::isi::error::InstructionExecutionError::Find(FindError::Account(
                    _,
                )),
            ))) => {}
            other => panic!("expected instruction-level account lookup failure, got {other:?}"),
        }
    }
    #[test]
    fn single_authority_rejects_disallowed_algorithm() {
        let keypair = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let authority = AccountId::new(keypair.public_key().clone());
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "single disallowed algorithm".into())])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
            ])
            .expect("this refusal fixture explicitly permits only Ed25519");
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.code(), SignatureRejectionCode::AlgorithmNotPermitted);
            }
            other => panic!("expected AlgorithmNotPermitted rejection, got {other:?}"),
        }
    }
    #[test]
    fn pq_signature_policy_distinguishes_schemes_at_transaction_admission() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        for (selected, excluded) in [
            (Algorithm::MlDsa, Algorithm::MlDsa87),
            (Algorithm::MlDsa87, Algorithm::MlDsa),
            (Algorithm::AigisSig2Sm3, Algorithm::Sm2),
        ] {
            let keypair = checked_random_tx_keypair_with_algorithm(selected);
            let tx = TransactionBuilder::new(
                test_network_id(),
                AccountId::new(keypair.public_key().clone()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "selected PQ signature suite".into())])
            .sign(keypair.private_key());
            let (_clock, time) = TimeSource::new_mock(tx.creation_time());
            let admit = |algorithm| {
                AcceptedTransaction::accept_with_time_source(
                    tx.clone(),
                    &test_network_id(),
                    Duration::ZERO,
                    TransactionParameters::default(),
                    &CryptoAdmissionPolicyV1::new(vec![algorithm]).unwrap(),
                    &time,
                )
            };
            assert!(admit(selected).is_ok());
            assert!(matches!(admit(excluded),
                Err(AcceptTransactionFail::SignatureVerification(fail))
                if fail.code() == SignatureRejectionCode::AlgorithmNotPermitted));
        }
    }
    #[test]
    fn multisig_authority_rejects_disallowed_algorithm() {
        let member = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let members = vec![MultisigMember::new(member.public_key().clone(), 1).expect("member")];
        let policy = MultisigPolicy::new(1, members).expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder = builder.with_instructions([Log::new(
            Level::INFO,
            "multisig disallowed algorithm".into(),
        )]);
        let tx = builder.sign_multisig_with_policy(&policy, vec![member.private_key()]);
        let limits = TransactionParameters::default();
        let crypto_cfg =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Ed25519,
            ])
            .expect("this refusal fixture explicitly permits only Ed25519");
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.code(), SignatureRejectionCode::AlgorithmNotPermitted);
            }
            other => panic!("expected AlgorithmNotPermitted rejection, got {other:?}"),
        }
    }
    /// Steps L and A precede every member allocation and key decoding (review round 2, F1;
    /// `specs/account_id_commitment.md` section 5.3, "Preparation follows L and A"). An
    /// over-limit multisig input, and an in-limit one whose bundle references a denied
    /// algorithm, allocate no member list and decode no key on the Torii decode path (batch
    /// parts, then admission at the batch's instant) and at the batch gate that the gossip and
    /// block prechecks share. A permitted one allocates its list once, after the checks.
    #[test]
    fn multisig_member_lists_are_allocated_only_after_steps_l_and_a() {
        use admission_work::{Watch, Work};
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let ed25519 = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let secp256k1 = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let policy = MultisigPolicy::new(
            1,
            vec![
                MultisigMember::new(ed25519.public_key().clone(), 1).expect("member"),
                MultisigMember::new(secp256k1.public_key().clone(), 1).expect("member"),
            ],
        )
        .expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        let network = test_network_id();
        let tx = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "member allocation probe".into())])
        .sign_multisig_with_policy(&policy, vec![secp256k1.private_key()]);
        let defaults = TransactionParameters::default();
        let over_limit = TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            core::num::NonZeroU64::new(
                u64::try_from(AcceptedTransaction::prepare_signed_metadata(&tx).encoded_len - 1)
                    .expect("length fits"),
            )
            .expect("nonzero"),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let ed25519_only = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).expect("policy");
        let both = transaction_fixture_policy();
        let at = AdmissionTime::fixed_for_test(tx.creation_time());
        let decode = || {
            DecodedVersionedSignedTransaction::decode_versioned(
                &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(
                    &tx,
                ),
            )
            .expect("the fixture decodes")
        };
        let torii = |limits: TransactionParameters, crypto: &CryptoAdmissionPolicyV1| {
            let decoded = decode();
            assert!(
                decoded
                    .single_ed25519_batch_parts(&network, Duration::ZERO, limits, crypto, &at)
                    .is_none()
            );
            decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    crypto,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop)
        };
        let gate = |limits: TransactionParameters, crypto: &CryptoAdmissionPolicyV1| {
            BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits,
                admission_policy: Some(crypto),
                now: tx.creation_time(),
            }
            .check(Candidate::owned(
                &tx,
                &AcceptedTransaction::prepare_signed_metadata(&tx),
            ))
            .is_some()
        };
        for (case, limits, crypto) in [
            ("over limit", over_limit, &both),
            ("denied referenced algorithm", defaults, &ed25519_only),
        ] {
            let watch = Watch::new(&authority);
            torii(limits, crypto).expect_err(case);
            assert!(!gate(limits, crypto), "{case}");
            let work = watch.work();
            assert_eq!(
                (
                    work.member_allocations,
                    work.key_parses,
                    work.bls_key_decodes,
                    work.signature_checks
                ),
                (0, 0, 0, 0),
                "{case}"
            );
            if case == "over limit" {
                assert_eq!(
                    work,
                    Work::default(),
                    "{case}: step L precedes the witness walk"
                );
            }
        }
        let watch = Watch::new(&authority);
        assert!(gate(defaults, &both), "the permitted input passes the gate");
        assert_eq!(watch.work().member_allocations, 1);
        // Step A copies no signature on its success path (review round 3A, A3).
        assert_eq!(watch.work().signature_copies, 0);
        drop(watch);
        torii(defaults, &both).expect("the permitted input is admitted");
        // A denied algorithm copies the signature once, into its refusal.
        let watch = Watch::new(&authority);
        assert!(!gate(defaults, &ed25519_only));
        assert_eq!(watch.work().signature_copies, 1);
    }
    #[test]
    fn signing_policy_reads_the_authority_witness_and_keeps_its_refusal_messages() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let ed25519 = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let secp256k1 = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let build = |authority: AccountId| {
            TransactionBuilder::new(
                test_network_id(),
                authority,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "witness signing policy".into())])
        };
        let single =
            build(AccountId::new(secp256k1.public_key().clone())).sign(secp256k1.private_key());
        let policy = MultisigPolicy::new(
            1,
            vec![
                MultisigMember::new(ed25519.public_key().clone(), 1).expect("member"),
                MultisigMember::new(secp256k1.public_key().clone(), 1).expect("member"),
            ],
        )
        .expect("policy");
        // Step A admits exactly the members the bundle references
        // (`specs/account_id_commitment.md` section 5.3).
        let multisig = build(AccountId::new_multisig(policy.clone()))
            .sign_multisig_with_policy(&policy, vec![secp256k1.private_key()]);
        let ed25519_referenced = build(AccountId::new_multisig(policy.clone()))
            .sign_multisig_with_policy(&policy, vec![ed25519.private_key()]);
        let both = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::Secp256k1])
            .expect("policy");
        let ed25519_only = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).expect("policy");
        let signing_allowed = |tx: &SignedTransaction, admission: &CryptoAdmissionPolicyV1| {
            let keys = AcceptedTransaction::bound_referenced_keys(tx).expect("bound witness");
            AcceptedTransaction::ensure_signing_allowed(tx, &keys, admission)
        };
        for tx in [&single, &multisig, &ed25519_referenced] {
            signing_allowed(tx, &both).expect("every authority algorithm is permitted");
        }
        // The unreferenced secp256k1 member is not admitted or refused.
        signing_allowed(&ed25519_referenced, &ed25519_only)
            .expect("only the referenced Ed25519 member is admitted");
        for (tx, detail) in [
            (
                &single,
                format!(
                    "signing algorithm {} is not permitted by the committed crypto admission policy",
                    Algorithm::Secp256k1
                ),
            ),
            (
                &multisig,
                format!(
                    "multisig member algorithm {} is not permitted by the committed crypto admission policy",
                    Algorithm::Secp256k1
                ),
            ),
        ] {
            match signing_allowed(tx, &ed25519_only) {
                Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                    assert_eq!(fail.code, SignatureRejectionCode::AlgorithmNotPermitted);
                    assert_eq!(fail.detail, detail);
                }
                other => panic!("expected AlgorithmNotPermitted, got {other:?}"),
            }
        }
        // Only a single Ed25519 witness with an Ed25519-length signature takes the fast path.
        let ed25519_single =
            build(AccountId::new(ed25519.public_key().clone())).sign(ed25519.private_key());
        assert!(AcceptedTransaction::has_single_ed25519_signature(
            &ed25519_single
        ));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&ed25519_single).is_some());
        for tx in [&single, &multisig, &ed25519_referenced] {
            assert!(!AcceptedTransaction::has_single_ed25519_signature(tx));
            assert!(AcceptedTransaction::parsed_single_ed25519_key(tx).is_none());
        }
    }
    #[test]
    fn multisig_authority_rejects_insufficient_weight() {
        let member_a = checked_random_tx_keypair();
        let member_b = checked_random_tx_keypair();
        let members = vec![
            MultisigMember::new(member_a.public_key().clone(), 1).expect("member a"),
            MultisigMember::new(member_b.public_key().clone(), 1).expect("member b"),
        ];
        let policy = MultisigPolicy::new(2, members).expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        builder = builder
            .with_instructions([Log::new(Level::INFO, "multisig insufficient weight".into())]);
        let tx = builder.sign_multisig_with_policy(&policy, vec![member_a.private_key()]);
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.code(), SignatureRejectionCode::InsufficientWeight);
            }
            other => panic!("expected InsufficientWeight rejection, got {other:?}"),
        }
    }
    #[test]
    fn multisig_signature_limit_counts_bundle_entries() {
        let signers = std::array::from_fn::<_, 3, _>(|_| checked_random_tx_keypair());
        let members = signers
            .iter()
            .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).expect("member"))
            .collect();
        let policy = MultisigPolicy::new(1, members).expect("policy");
        let authority = AccountId::new_multisig(policy.clone());
        // Three distinct, correctly ordered signatures reach the two-signature limit.
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "multisig too many signatures".into())])
        .sign_multisig_with_policy(&policy, signers.iter().map(KeyPair::private_key));
        let defaults = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            nonzero!(2_u64),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            defaults.max_tx_bytes(),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let crypto_cfg = transaction_fixture_policy();
        let (_clock_handle, time_source) = TimeSource::new_mock(tx.creation_time());
        match AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            &time_source,
        ) {
            Err(AcceptTransactionFail::TransactionLimit(fail)) => {
                assert!(
                    fail.reason.contains("Too many signatures"),
                    "expected signature limit failure, got {:?}",
                    fail.reason
                );
            }
            other => panic!("expected signature limit rejection, got {other:?}"),
        }
    }
    #[test]
    fn accepted_transaction_into_checked_allows_pending() {
        let (authority, keypair) = gen_account_in("wonderland");
        let instruction = Log::new(Level::INFO, "noop".into());
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .sign(keypair.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let state = State::new_for_testing(World::default(), kura, query);
        let view = state.view();
        let checked = accepted
            .clone()
            .into_checked(&view)
            .expect("transaction should not be committed");
        assert_eq!(checked.hash_as_entrypoint(), accepted.hash_as_entrypoint());
    }
    #[test]
    fn accepted_transaction_into_entrypoint_consumes_wrapped_entrypoint() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "into-entrypoint".into())])
        .sign(keypair.private_key());
        let expected = TransactionEntrypoint::External(signed.clone());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
        assert_eq!(accepted.into_entrypoint(), expected);
    }
    #[test]
    fn accepted_transaction_into_checked_detects_committed() {
        let (authority, keypair) = gen_account_in("wonderland");
        let instruction = Log::new(Level::INFO, "commit".into());
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .sign(keypair.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone()));
        let kura = Kura::blank_kura_for_testing();
        let query = LiveQueryStore::start_test();
        let state = State::new_for_testing(World::default(), kura, query);
        let entrypoint_hash = accepted.hash_as_entrypoint();
        let generation = state.state_view_generation();
        let checked = accepted
            .clone()
            .into_checked(&state.view())
            .expect("the replay identity is initially pending");

        // Exercise committed replay membership through its storage owner. Whole
        // carrier publication also requires the exact finalized block hash.
        let mut membership = state.transactions.block();
        membership.insert_block_with_single_tx(entrypoint_hash, nonzero!(1_usize));
        assert!(
            !checked.is_in_blockchain(&state.view()),
            "staging replay membership must not expose it to committed readers"
        );
        membership.commit().expect("commit replay membership");
        assert!(checked.is_in_blockchain(&state.view()));
        assert_eq!(
            state.committed_entrypoint_height(&entrypoint_hash),
            Some(nonzero!(1_usize))
        );
        assert_eq!(state.committed_height(), 0);
        assert_eq!(state.latest_block_hash_fast(), None);
        assert_eq!(
            state.state_view_generation(),
            generation,
            "the focused membership fixture does not publish World"
        );
        let view = state.view();
        let result = accepted.into_checked(&view);
        assert!(matches!(result, Err((_, TransactionAlreadyCommitted))));
    }
    #[test]
    fn checked_sealed_reveal_rejects_only_a_committed_replay_alias() {
        let (authority, keypair) = gen_account_in("sealed-queue-replay-alias");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed queue alias".into())])
        .sign(keypair.private_key());
        let deadline = 9;
        let first_salt = [0x41; 32];
        let second_salt = [0x42; 32];
        let first = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            compute_sealed_transaction_commitment(
                &test_network_id(),
                &signed,
                first_salt,
                deadline,
            ),
            signed.clone(),
            first_salt,
        ));
        let second = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            compute_sealed_transaction_commitment(
                &test_network_id(),
                &signed,
                second_salt,
                deadline,
            ),
            signed.clone(),
            second_salt,
        ));
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(second.clone()));
        assert_eq!(accepted.replay_alias(), Some(signed.hash_as_entrypoint()));
        assert_eq!(
            AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone())).replay_alias(),
            None,
            "an external input has only its carrier identity"
        );
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut first_membership = state.transactions.block();
        first_membership.insert_block_with_single_tx(first.hash(), nonzero!(1_usize));
        first_membership
            .commit()
            .expect("commit outer-only reveal identity");

        let pending_checked = accepted
            .clone()
            .into_checked(&state.view())
            .expect("a different carrier remains pending while the signed alias is uncommitted");
        assert!(!pending_checked.is_in_blockchain(&state.view()));
        assert!(!pending_checked.has_committed_replay_alias(&state.view()));

        let mut second_membership = state.transactions.block();
        second_membership
            .insert_block_with_single_tx(signed.hash_as_entrypoint(), nonzero!(2_usize));
        second_membership
            .commit()
            .expect("commit authenticated signed replay alias");

        assert!(pending_checked.is_in_blockchain(&state.view()));
        assert!(pending_checked.has_committed_replay_alias(&state.view()));
        assert!(matches!(
            accepted.into_checked(&state.view()),
            Err((_, TransactionAlreadyCommitted))
        ));
    }
    #[test]
    fn accepted_transaction_caches_hashes_and_encoded_length() {
        let (authority, keypair) = gen_ed25519_account();
        let instruction = Log::new(Level::INFO, "cache".into());
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .sign(keypair.private_key());
        let expected_len = norito::to_bytes(&signed)
            .expect("signed transaction encodes")
            .len();
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone()));
        assert_eq!(
            Hash::from(accepted.hash_as_entrypoint()),
            Hash::from(signed.hash())
        );
        assert_eq!(accepted.hash_as_entrypoint(), signed.hash_as_entrypoint());
        assert_eq!(
            external_entrypoint_hash_from_signed_hash(signed.hash()),
            signed.hash_as_entrypoint(),
            "an explicitly external signed identity must project to its canonical entrypoint identity"
        );
        assert_eq!(accepted.encoded_len(), expected_len);
        let signed_bytes = accepted
            .signed_bytes()
            .expect("external transaction should cache signed bytes");
        assert_eq!(signed_bytes.as_slice(), norito::to_bytes(&signed).unwrap());
        assert_eq!(accepted.payload_hash(), Some(HashOf::new(signed.payload())));
        assert!(accepted.single_ed25519_key().is_some());
        let prepared = accepted
            .prepared_metadata()
            .expect("external transaction has prepared metadata");
        let identities = prepared.identities_for_test(&signed);
        assert_eq!(identities.signed_hash, signed.hash());
        assert_eq!(identities.entrypoint_hash, signed.hash_as_entrypoint());
        assert_eq!(prepared.encoded_len, expected_len);
        assert!(
            prepared
                .signed_bytes
                .as_ref()
                .is_some_and(|bytes| Arc::ptr_eq(bytes, &signed_bytes))
        );
        assert_eq!(accepted.clone().encoded_len(), expected_len);
        let cloned_bytes = accepted
            .clone()
            .signed_bytes()
            .expect("clone should preserve signed bytes");
        assert!(Arc::ptr_eq(&signed_bytes, &cloned_bytes));
    }
    #[test]
    fn single_ed25519_fast_path_requires_ed25519_key_and_signature_shape() {
        let (authority, keypair) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "ed25519-fast-path".into())])
        .sign(keypair.private_key());
        assert!(AcceptedTransaction::has_single_ed25519_signature(&signed));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&signed).is_some());
        let secp_keypair = checked_random_tx_keypair_with_algorithm(Algorithm::Secp256k1);
        let secp_authority = AccountId::new(secp_keypair.public_key().clone());
        let secp_signed = TransactionBuilder::new(
            test_network_id(),
            secp_authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "secp256k1-fast-path".into())])
        .sign(secp_keypair.private_key());
        assert!(!AcceptedTransaction::has_single_ed25519_signature(
            &secp_signed
        ));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&secp_signed).is_none());
        let mut short_signature_tx = signed.clone();
        let short_signature = iroha_crypto::Signature::from_bytes(&[0_u8; 1]);
        short_signature_tx.set_signature(TransactionSignature(
            iroha_crypto::SignatureOf::from_signature(short_signature),
        ));
        assert!(!AcceptedTransaction::has_single_ed25519_signature(
            &short_signature_tx
        ));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&short_signature_tx).is_none());
    }
    #[test]
    fn borrowed_external_entrypoint_hash_matches_canonical_hash() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "borrowed-hash".into())])
        .sign(keypair.private_key());
        assert_eq!(
            AcceptedTransaction::external_entrypoint_hash_from_signed(&signed),
            signed.hash_as_entrypoint()
        );
    }
    #[test]
    fn signed_frame_entrypoint_hash_matches_canonical_hash() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "signed-frame-hash".into())])
        .sign(keypair.private_key());
        let signed_bytes =
            norito::encode_canonical(&signed).expect("signed transaction encodes canonically");
        assert_eq!(
            AcceptedTransaction::external_entrypoint_hash_from_signed_frame(&signed_bytes)
                .expect("signed frame hashes"),
            signed.hash_as_entrypoint()
        );
        let mut corrupted = signed_bytes.clone();
        let payload_start = norito::core::Header::SIZE
            + AcceptedTransaction::framed_padding_for::<SignedTransaction>();
        corrupted[payload_start] ^= 0x01;
        assert!(matches!(
            AcceptedTransaction::external_entrypoint_hash_from_signed_frame(&corrupted),
            Err(norito::core::Error::ChecksumMismatch)
        ));
        let alternate_flags =
            norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
        let alternate = {
            let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
            norito::to_bytes(&signed).expect("encode alternate-layout signed transaction")
        };
        assert_ne!(alternate, signed_bytes);
        norito::decode_from_bytes::<SignedTransaction>(&alternate)
            .expect("ordinary Norito accepts its advertised layout");
        assert!(matches!(
            AcceptedTransaction::external_entrypoint_hash_from_signed_frame(&alternate),
            Err(norito::core::Error::NonCanonicalEncoding)
        ));
    }
    #[test]
    fn prepared_governance_transaction_hash_matches_canonical_entrypoint_hash() {
        let (authority, keypair) = gen_account_in("wonderland");
        let action = crate::runtime::change_set::test_support::schedule(test_network_id(), 42);
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([ProposeRuntimeUpgradeProposal { action }])
        .sign(keypair.private_key());
        let prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
        let identities = prepared.identities_for_test(&signed);
        assert_eq!(identities.entrypoint_hash, signed.hash_as_entrypoint());
        assert_eq!(identities.signed_hash, signed.hash());
    }
    #[test]
    fn accept_with_canonical_signed_bytes_reuses_payload_cache() {
        let (authority, keypair) = gen_ed25519_account();
        // This test exercises live ingress, so creation must use its network clock.
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let signed = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "canonical-cache".into())])
        .sign(keypair.private_key());
        let (signed_payload, signed_payload_flags) =
            AcceptedTransaction::canonical_signed_payload_with_flags(&signed);
        let signed_bytes = Arc::new(
            norito::core::frame_bare_with_header_flags::<SignedTransaction>(
                &signed_payload,
                signed_payload_flags,
            )
            .expect("signed transaction encodes"),
        );
        let expected_entrypoint_bytes = Arc::new(
            norito::encode_canonical(&TransactionEntrypoint::External(signed.clone()))
                .expect("external entrypoint encodes canonically"),
        );
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let accepted = AcceptedTransaction::accept_with_canonical_signed_bytes(
            signed,
            Arc::clone(&signed_bytes),
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
        )
        .expect("accepted transaction");
        let cached = accepted.signed_bytes().expect("canonical bytes cached");
        assert!(Arc::ptr_eq(&cached, &signed_bytes));
        assert_eq!(
            accepted.entrypoint_bytes().as_slice(),
            expected_entrypoint_bytes.as_slice()
        );
    }
    #[test]
    fn decoded_versioned_signed_transaction_prepares_exact_length_from_payload() {
        let (authority, keypair) = gen_ed25519_account();
        // This test exercises live ingress, so creation must use its network clock.
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let signed = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "versioned-cache".into())])
        .sign(keypair.private_key());
        let expected_len = norito::to_bytes(&signed)
            .expect("signed transaction encodes")
            .len();
        let expected_entrypoint_bytes =
            norito::encode_canonical(&TransactionEntrypoint::External(signed.clone()))
                .expect("entrypoint transaction encodes canonically");
        let versioned =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        let decoded = {
            let _ambient = norito::core::DecodeFlagsGuard::enter(0);
            let decoded = DecodedVersionedSignedTransaction::decode_versioned(&versioned)
                .expect("versioned signed transaction decodes");
            assert_eq!(norito::core::get_decode_flags(), 0);
            decoded
        };
        // Decoding returns framing only (`specs/account_id_commitment.md` section 9.4, D4): the
        // canonical signed frame and its length. No identity, entrypoint frame or metadata
        // depth is derived before the checks.
        assert!(decoded.prepared.derived_identities().is_none());
        assert!(decoded.prepared.metadata_depths.get().is_none());
        assert!(decoded.prepared.entrypoint_bytes.is_none());
        assert_eq!(decoded.encoded_len(), expected_len);
        assert_eq!(decoded.prepared.encoded_len, expected_len);
        assert_eq!(
            decoded
                .prepared
                .signed_bytes
                .as_ref()
                .expect("canonical signed bytes are seeded from ingress")
                .as_slice(),
            norito::encode_canonical(&signed).unwrap().as_slice()
        );
        // Decoding decodes no key: the gated batch parts decode it once the checks pass.
        assert!(decoded.prepared.single_ed25519_key.decoded_key().is_none());
        // Derived later, the identities are the canonical ones.
        let identities = *decoded.prepared.identities_for_test(decoded.signed());
        assert_eq!(identities.payload_hash, HashOf::new(signed.payload()));
        assert_eq!(identities.signed_hash, signed.hash());
        assert_eq!(identities.entrypoint_hash, signed.hash_as_entrypoint());
        assert_eq!(
            identities.stateless_cache_key,
            StatelessValidationCacheKey::new(&signed)
        );
        assert_eq!(
            AcceptedTransaction::signed_encoded_len_from_external_entrypoint_frame(
                &expected_entrypoint_bytes
            )
            .unwrap(),
            expected_len
        );
        let mut changed = signed.clone();
        let (_, other_keypair) = gen_account_in("wonderland");
        changed.set_signature(iroha_data_model::transaction::TransactionSignature(
            iroha_crypto::SignatureOf::new(other_keypair.private_key(), changed.payload()),
        ));
        let changed_wire = iroha_version::codec::EncodeVersioned::encode_versioned(&changed);
        let changed_ingress = DecodedVersionedSignedTransaction::decode_versioned(&changed_wire)
            .expect("a changed authorization still has a canonical envelope");
        assert!(changed_ingress.prepared.entrypoint_bytes.is_none());
        let changed_identities = *changed_ingress
            .prepared
            .identities_for_test(changed_ingress.signed());
        assert_eq!(changed_identities.signed_hash, identities.signed_hash);
        assert_eq!(
            changed_identities.stateless_cache_key,
            StatelessValidationCacheKey::new(&changed)
        );
        assert_ne!(
            changed_identities.stateless_cache_key,
            identities.stateless_cache_key
        );
        let tiny_budget = norito::core::DecodeLimits::new(128, 65_536, 1024, 1, 64);
        let expected_error = norito::core::with_decode_limits_scope(tiny_budget, || {
            <SignedTransaction as iroha_version::codec::DecodeVersioned>::decode_all_versioned(
                &versioned,
            )
            .unwrap_err()
        });
        let actual_error = norito::core::with_decode_limits_scope(tiny_budget, || {
            DecodedVersionedSignedTransaction::decode_versioned(&versioned).unwrap_err()
        });
        assert!(actual_error.is_decode_resource_limit());
        assert_eq!(actual_error.to_string(), expected_error.to_string());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let accepted = decoded
            .into_accepted(&test_network_id(), Duration::ZERO, limits, &crypto_cfg)
            .expect("decoded transaction accepts");
        assert_eq!(
            Hash::from(accepted.hash_as_entrypoint()),
            Hash::from(signed.hash())
        );
        assert_eq!(accepted.hash_as_entrypoint(), signed.hash_as_entrypoint());
        assert_eq!(accepted.encoded_len(), expected_len);
        assert_eq!(
            accepted.entrypoint_bytes().as_slice(),
            expected_entrypoint_bytes.as_slice()
        );
        assert_eq!(accepted.payload_hash(), Some(HashOf::new(signed.payload())));
        assert!(accepted.single_ed25519_key().is_some());
    }
    #[test]
    fn decoded_versioned_signed_transaction_preserves_exact_confidential_payload_metadata() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([InstructionBox::from(
            iroha_data_model::isi::zk::VerifyProof::new(ProofAttachment::new_ref(
                "halo2/ipa".into(),
                ProofBox::new("halo2/ipa".into(), vec![8; 192]),
                VerifyingKeyId::new("halo2/ipa", "adaptive-zk-proof"),
            )),
        )])
        .sign(keypair.private_key());
        let actual_payload_len = norito::codec::Encode::encode(&signed).len();
        assert_eq!(
            norito::core::SerializePayload::encoded_len_exact(&signed),
            Some(actual_payload_len),
            "the first-release confidential transaction layout must advertise its exact payload length"
        );
        let canonical_len = norito::to_bytes(&signed)
            .expect("signed transaction encodes")
            .len();
        let versioned =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        assert_eq!(versioned.len().saturating_sub(1), actual_payload_len);
        assert_eq!(
            AcceptedTransaction::signed_encoded_len(&signed),
            canonical_len
        );
        let decoded = DecodedVersionedSignedTransaction::decode_versioned(&versioned)
            .expect("versioned signed transaction decodes");
        assert_eq!(decoded.signed(), &signed);
        assert_eq!(
            AcceptedTransaction::external_entrypoint_hash_from_signed(&signed),
            signed.hash_as_entrypoint()
        );
        assert!(decoded.prepared.derived_identities().is_none());
        assert_eq!(decoded.encoded_len(), canonical_len);
        assert_eq!(decoded.prepared.encoded_len, canonical_len);
        assert!(
            decoded.prepared.signed_bytes.is_some(),
            "canonical confidential ingress payload should seed signed bytes"
        );
        assert!(
            decoded.prepared.entrypoint_bytes.is_none(),
            "decoding builds no entrypoint frame before the checks"
        );
    }
    #[test]
    fn decoded_versioned_signed_transaction_owned_supports_ed25519_prechecked_accept() {
        let (authority, keypair) = gen_ed25519_account();
        // This test exercises live ingress, so creation must use its network clock.
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let signed = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "versioned-owned-precheck".into())])
        .sign(keypair.private_key());
        let expected_len = norito::to_bytes(&signed)
            .expect("signed transaction encodes")
            .len();
        let versioned =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        let decoded = DecodedVersionedSignedTransaction::decode_versioned_owned(versioned)
            .expect("owned versioned signed transaction decodes");
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let at = AdmissionTime::capture();
        let input = decoded
            .single_ed25519_batch_parts(
                &test_network_id(),
                Duration::ZERO,
                limits,
                &crypto_cfg,
                &at,
            )
            .expect("single Ed25519 transaction exposes precheck parts");
        assert_eq!(
            input.message,
            HashOf::new(signed.payload()).as_ref().as_slice()
        );
        assert_eq!(input.signature, signed.signature().payload().payload());
        let verdict = verified_alone(Some(input));
        assert!(verdict.is_verified());
        assert_eq!(decoded.encoded_len(), expected_len);
        let accepted = decoded
            .into_accepted_at(
                &test_network_id(),
                Duration::ZERO,
                limits,
                &crypto_cfg,
                at,
                verdict,
            )
            .expect("prechecked decoded transaction accepts");
        assert_eq!(
            Hash::from(accepted.hash_as_entrypoint()),
            Hash::from(signed.hash())
        );
        assert_eq!(accepted.encoded_len(), expected_len);
    }
    #[test]
    fn every_prechecked_signature_path_rejects_invalid_fee_intent() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert(
            "fee_sponsor".parse().expect("valid metadata key"),
            Json::new("retired".to_owned()),
        );
        let builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "invalid fee intent".into())])
        .with_metadata(metadata);
        let signature = Signature::try_new(keypair.private_key(), &builder.payload_hash_bytes())
            .expect("fixture signature");
        let signed = builder
            .try_build_with_signature(signature, keypair.public_key())
            .expect("the fixture key controls its account");
        let prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
        let crypto = transaction_fixture_policy();
        let now = signed.creation_time();
        let assert_rejected = |result: Result<(), AcceptTransactionFail>, path: &str| {
            let error = result.expect_err(path);
            match error {
                AcceptTransactionFail::SignatureVerification(failure) => {
                    assert_eq!(failure.code(), SignatureRejectionCode::MalformedSignature);
                    assert!(
                        failure.detail.contains("fee_sponsor"),
                        "{path} returned an unrelated rejection: {failure}"
                    );
                }
                other => panic!("{path} returned an unrelated rejection: {other:?}"),
            }
        };
        assert_rejected(
            AcceptedTransaction::validate_with_now_and_signature_check(
                Candidate::owned(&signed, &prepared),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &crypto,
                now,
                SignatureCheck::Verified(independent_receipt()),
            ),
            "another envelope's block receipt",
        );
        assert_rejected(
            AcceptedTransaction::validate_with_now_and_signature_check(
                Candidate::owned(&signed, &prepared),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &crypto,
                now,
                SignatureCheck::Verified(VerifiedSignature::claiming_for_test(&signed)),
            ),
            "honoured block receipt",
        );
        assert_rejected(
            AcceptedTransaction::validate_with_now_and_prepared_metadata(
                Candidate::owned(&signed, &prepared),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &crypto,
                now,
            ),
            "prepared deterministic verification",
        );
    }
    #[test]
    fn every_signature_path_rejects_multisig_bundle_on_single_authority() {
        let (authority, keypair) = gen_ed25519_account();
        let honest = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "relayed single-key intent".into())])
        .sign(keypair.private_key());
        // A relay cannot sign as the authority, but the bundle lies outside the signed
        // payload and its hash, so it can attach its own entry to the copy it forwards first.
        let relay = checked_random_tx_keypair();
        let mut relayed = honest.clone();
        relayed.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(vec![
                iroha_data_model::transaction::signed::MultisigSignature::new(
                    0,
                    checked_signature_of(relay.private_key(), honest.payload()),
                ),
            ]),
        );
        assert_eq!(relayed.hash(), honest.hash());
        assert_eq!(
            relayed.verify_signature(),
            Err(TransactionSignatureError::UnexpectedMultisigSignatures)
        );
        // Step W2b runs before any key is read, so the relayed copy prepares no fast-path key;
        // every admission path refuses it with the same code.
        assert!(!AcceptedTransaction::has_single_ed25519_signature(&relayed));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&relayed).is_none());
        assert!(AcceptedTransaction::has_single_ed25519_signature(&honest));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&honest).is_some());
        let crypto = transaction_fixture_policy();
        let now = honest.creation_time();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let assert_unexpected_bundle =
            |result: Result<(), AcceptTransactionFail>, path: &str| match result.expect_err(path) {
                AcceptTransactionFail::SignatureVerification(failure) => {
                    assert_eq!(failure.code(), SignatureRejectionCode::MalformedSignature);
                    assert_eq!(
                        failure.detail,
                        TransactionSignatureError::UnexpectedMultisigSignatures.to_string(),
                        "{path}"
                    );
                }
                other => panic!("{path} returned an unrelated rejection: {other:?}"),
            };
        let validate = |tx: &SignedTransaction, path: &str| {
            let prepared = AcceptedTransaction::prepare_signed_metadata(tx);
            match path {
                "block signature receipt" => {
                    AcceptedTransaction::validate_with_now_and_signature_check(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                        SignatureCheck::Verified(VerifiedSignature::verify_for_test(&honest)),
                    )
                }
                "honoured block receipt" => {
                    AcceptedTransaction::validate_with_now_and_signature_check(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                        SignatureCheck::Verified(VerifiedSignature::claiming_for_test(tx)),
                    )
                }
                "prepared verification" => {
                    AcceptedTransaction::validate_with_now_and_prepared_metadata(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                    )
                }
                "unprepared verification" => AcceptedTransaction::validate_with_now(
                    tx,
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    now,
                ),
                other => panic!("unknown signature path {other}"),
            }
        };
        for path in [
            "block signature receipt",
            "honoured block receipt",
            "prepared verification",
            "unprepared verification",
        ] {
            validate(&honest, path)
                .unwrap_or_else(|error| panic!("{path} refused the honest copy: {error:?}"));
            assert_unexpected_bundle(validate(&relayed, path), path);
        }
        // Torii ingress decodes the relayed envelope and takes its batch-precheck path.
        let decoded = DecodedVersionedSignedTransaction::decode_versioned_owned(
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(
                &relayed,
            ),
        )
        .expect("decoding does not refuse a bundle on a single-key authority");
        let at = AdmissionTime::fixed_for_test(now);
        assert!(
            decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, limits, &crypto, &at)
                .is_none()
        );
        // Admitted at the batch's instant with no verdict, and with the receipt the honest copy
        // (the same payload and witness, no bundle) earned at that instant: step W2b refuses it
        // first either way, so no verdict reaches step S.
        let encoded = |tx: &SignedTransaction| {
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx)
        };
        let honest_decoded =
            DecodedVersionedSignedTransaction::decode_versioned(&encoded(&honest)).unwrap();
        let honest_verdict = verified_alone(Some(
            honest_decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, limits, &crypto, &at)
                .expect("the honest copy joins the batch"),
        ));
        assert!(honest_verdict.is_verified());
        assert_unexpected_bundle(
            decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop),
            "Torii input outside the batch",
        );
        assert_unexpected_bundle(
            DecodedVersionedSignedTransaction::decode_versioned(&encoded(&relayed))
                .unwrap()
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    at,
                    honest_verdict,
                )
                .map(drop),
            "Torii input with another envelope's receipt",
        );
    }
    /// Every check before step S keeps precedence over the signature on every path
    /// (`specs/account_id_commitment.md` section 5.3, "Batch prechecks"). An expired
    /// transaction and a malformed fee intent, each with a bad signature, and a bundle on a
    /// single-key authority and a multisig authority without its bundle, under a policy that
    /// denies their keys, are each refused identically whether the signature is verified,
    /// accompanied by a block failure, another envelope's block receipt or a receipt that
    /// step S would honour for this envelope, or decided by a Torii batch, and no batch
    /// admits them.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn earlier_refusals_take_precedence_over_every_signature_verdict() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let admitting = transaction_fixture_policy();
        let denying = CryptoAdmissionPolicyV1::new(vec![Algorithm::Secp256k1])
            .expect("a one-algorithm policy");
        // `key` is the Ed25519 key a forged Torii ticket claims for `tx`.
        let refusals = |tx: &SignedTransaction,
                        policy: &CryptoAdmissionPolicyV1,
                        now: Duration,
                        key: &iroha_crypto::PublicKey| {
            let prepared = AcceptedTransaction::prepare_signed_metadata(tx);
            let gate = BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits,
                admission_policy: Some(policy),
                now,
            };
            assert!(
                gate.check(Candidate::owned(tx, &prepared)).is_none(),
                "a refused input joins no batch"
            );
            let at = AdmissionTime::fixed_for_test(now);
            let decode = || {
                DecodedVersionedSignedTransaction::decode_versioned(
                    &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(
                        tx,
                    ),
                )
                .expect("the fixture decodes")
            };
            assert!(
                decode()
                    .single_ed25519_batch_parts(&network, Duration::ZERO, limits, policy, &at)
                    .is_none()
            );
            let prechecked = |check| {
                AcceptedTransaction::validate_with_now_and_signature_check(
                    Candidate::owned(tx, &prepared),
                    &network,
                    Duration::ZERO,
                    limits,
                    policy,
                    now,
                    check,
                )
            };
            // A Torii input admitted at the batch's instant. No batch input exists for a refused
            // transaction, so the verdicts below carry the strongest ticket a faulty caller
            // could forge: one bound to exactly this envelope, key and instant.
            let torii =
                |verdict: &dyn Fn(&DecodedVersionedSignedTransaction) -> Ed25519BatchVerdict| {
                    let decoded = decode();
                    let verdict = verdict(&decoded);
                    decoded
                        .into_accepted_at(&network, Duration::ZERO, limits, policy, at, verdict)
                        .map(drop)
                };
            let claim = |decoded: &DecodedVersionedSignedTransaction| {
                Ed25519BatchTicket::claiming_for_test(decoded, &at)
            };
            let receipt = |decoded: &DecodedVersionedSignedTransaction| {
                Ed25519EquationReceipt::claiming_for_test(decoded, key, &at)
            };
            [
                (
                    "verification",
                    AcceptedTransaction::validate_with_now_and_prepared_metadata(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        policy,
                        now,
                    ),
                ),
                (
                    "unprepared verification",
                    AcceptedTransaction::validate_with_now(
                        tx,
                        &network,
                        Duration::ZERO,
                        limits,
                        policy,
                        now,
                    ),
                ),
                (
                    "failed batch",
                    prechecked(SignatureCheck::Failed(
                        TransactionSignatureError::CryptoError("forced batch failure".to_owned()),
                    )),
                ),
                (
                    "another envelope's block receipt",
                    prechecked(SignatureCheck::Verified(independent_receipt())),
                ),
                (
                    "honoured block receipt",
                    prechecked(SignatureCheck::Verified(
                        VerifiedSignature::claiming_for_test(tx),
                    )),
                ),
                (
                    "Torii input outside the batch",
                    torii(&|_| Ed25519BatchVerdict::NotInBatch),
                ),
                (
                    "failed Torii batch",
                    torii(&|decoded| {
                        Ed25519BatchVerdict::Failed(
                            claim(decoded),
                            "forced batch failure".to_owned(),
                        )
                    }),
                ),
                (
                    "passed Torii batch",
                    torii(&|decoded| Ed25519BatchVerdict::Verified(receipt(decoded))),
                ),
            ]
        };
        let assert_all =
            |case: &str,
             results: [(&str, Result<(), AcceptTransactionFail>); 8],
             expected: &dyn Fn(&AcceptTransactionFail) -> bool| {
                let mut errors = results.into_iter().map(|(path, result)| {
                    let error = result.expect_err(&format!("{case}: {path}"));
                    assert!(expected(&error), "{case}: {path} gave {error:?}");
                    (path, error)
                });
                let (_, first) = errors.next().expect("every path");
                for (path, error) in errors {
                    assert_eq!(error, first, "{case}: {path}");
                }
            };
        let (authority, keypair) = gen_ed25519_account();
        let wrong_signer = checked_random_tx_keypair();
        // The authority's own witness with another key's signature: steps W and A pass and
        // step S fails.
        let with_wrong_signature = |metadata: Metadata| {
            let builder = TransactionBuilder::new(
                network,
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "precedence".into())])
            .with_metadata(metadata);
            let signature =
                Signature::try_new(wrong_signer.private_key(), &builder.payload_hash_bytes())
                    .expect("fixture signature");
            builder
                .try_build_with_signature(signature, keypair.public_key())
                .expect("the fixture key controls its account")
        };
        let fresh = with_wrong_signature(Metadata::default());
        let now = fresh.creation_time();
        assert!(matches!(
            AcceptedTransaction::validate_with_now(
                &fresh,
                &network,
                Duration::ZERO,
                limits,
                &admitting,
                now,
            ),
            Err(AcceptTransactionFail::SignatureVerification(_))
        ));
        // A receipt bound to this exact envelope is honoured: step S accepts the bad signature
        // when nothing before it refuses.
        AcceptedTransaction::validate_with_now_and_signature_check(
            Candidate::owned(
                &fresh,
                &AcceptedTransaction::prepare_signed_metadata(&fresh),
            ),
            &network,
            Duration::ZERO,
            limits,
            &admitting,
            now,
            SignatureCheck::Verified(VerifiedSignature::claiming_for_test(&fresh)),
        )
        .expect("step S honours a receipt for the exact envelope");
        let expired_at =
            now + fresh.time_to_live().expect("builder binds a TTL") + Duration::from_millis(1);
        assert_all(
            "expired with a bad signature",
            refusals(&fresh, &admitting, expired_at, keypair.public_key()),
            &|error: &AcceptTransactionFail| {
                matches!(error, AcceptTransactionFail::TransactionExpired { .. })
            },
        );
        let mut fee_metadata = Metadata::default();
        fee_metadata.insert(
            "fee_sponsor".parse().expect("valid metadata key"),
            Json::new("retired".to_owned()),
        );
        let bad_fee = with_wrong_signature(fee_metadata);
        assert_all(
            "invalid fee intent with a bad signature",
            refusals(
                &bad_fee,
                &admitting,
                bad_fee.creation_time(),
                keypair.public_key(),
            ),
            &|error: &AcceptTransactionFail| {
                matches!(
                    error,
                    AcceptTransactionFail::SignatureVerification(failure)
                        if failure.code() == SignatureRejectionCode::MalformedSignature
                            && failure.detail.contains("fee_sponsor")
                )
            },
        );
        // Under the denying policy the honest envelope reaches step A and is refused there.
        let honest = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "precedence".into())])
        .sign(keypair.private_key());
        let not_permitted = |tx: &SignedTransaction| {
            matches!(
                AcceptedTransaction::validate_with_now(
                    tx,
                    &network,
                    Duration::ZERO,
                    limits,
                    &denying,
                    tx.creation_time(),
                ),
                Err(AcceptTransactionFail::SignatureVerification(failure))
                    if failure.code() == SignatureRejectionCode::AlgorithmNotPermitted
            )
        };
        assert!(not_permitted(&honest));
        // After the flip a protocol ID and the commitment of a structurally
        // valid key that is not a curve point both survive envelope decoding.
        // W1 precedes policy, and A checks policy before decoding the key.
        // The all-zero envelope fails W3. The nonzero encoding of y = 2
        // passes W3 but has no Edwards25519 x-coordinate at step A.
        let mut off_curve = vec![0; 32];
        off_curve[0] = 2;
        let witness =
            iroha_data_model::account::AuthorityWitness::single(Algorithm::Ed25519, off_curve);
        assert!(witness.view().check_structure().is_ok());
        assert!(witness.view().single_public_key().is_err());
        let with_authority = |id: AccountId| -> SignedTransaction {
            let mut value = norito::json::to_value(&honest).expect("transaction JSON");
            let object = value.as_object_mut().expect("transaction object");
            object.insert(
                "authority_witness".to_owned(),
                norito::json::to_value(&witness).expect("witness JSON"),
            );
            object
                .get_mut("payload")
                .and_then(norito::json::Value::as_object_mut)
                .expect("payload object")
                .insert(
                    "authority".to_owned(),
                    norito::json::to_value(&id).expect("authority JSON"),
                );
            norito::json::from_value(value).expect("envelope decodes without a key check")
        };
        let protocol = with_authority(AccountId::protocol(
            iroha_data_model::account::protocol_domains::test_only::PROTOCOL_ACCOUNT,
            &[b"precedence"],
        ));
        assert_all(
            "protocol authority under a denying policy",
            refusals(
                &protocol,
                &denying,
                protocol.creation_time(),
                keypair.public_key(),
            ),
            &|error| {
                matches!(error, AcceptTransactionFail::SignatureVerification(failure)
                if failure.code() == SignatureRejectionCode::UnsupportedAuthority)
            },
        );
        let malformed = with_authority(AccountId::from_id_bytes(
            witness
                .commitment_id_bytes()
                .expect("key fits its envelope"),
        ));
        assert_all(
            "malformed bound key under a denying policy",
            refusals(
                &malformed,
                &denying,
                malformed.creation_time(),
                keypair.public_key(),
            ),
            &|error| {
                matches!(error, AcceptTransactionFail::SignatureVerification(failure)
                if failure.code() == SignatureRejectionCode::AlgorithmNotPermitted)
            },
        );
        assert_all(
            "malformed bound key under an admitting policy",
            refusals(
                &malformed,
                &admitting,
                malformed.creation_time(),
                keypair.public_key(),
            ),
            &|error| {
                matches!(error, AcceptTransactionFail::SignatureVerification(failure)
                if failure.code() == SignatureRejectionCode::MalformedSignature
                    && failure.committed_detail() == MALFORMED_AUTHORITY_WITNESS_DETAIL)
            },
        );
        let mut relayed = honest.clone();
        relayed.set_multisig_signatures(
            iroha_data_model::transaction::signed::MultisigSignatures::new(vec![
                iroha_data_model::transaction::signed::MultisigSignature::new(
                    0,
                    checked_signature_of(wrong_signer.private_key(), honest.payload()),
                ),
            ]),
        );
        assert_all(
            "bundle on a single-key authority under a denying policy",
            refusals(
                &relayed,
                &denying,
                relayed.creation_time(),
                keypair.public_key(),
            ),
            &|error: &AcceptTransactionFail| {
                matches!(
                    error,
                    AcceptTransactionFail::SignatureVerification(failure)
                        if failure.detail
                            == TransactionSignatureError::UnexpectedMultisigSignatures.to_string()
                )
            },
        );
        let member = MultisigMember::new(keypair.public_key().clone(), 1).expect("member");
        let policy = MultisigPolicy::new(1, vec![member]).expect("policy");
        let bundled = TransactionBuilder::new(
            network,
            AccountId::new_multisig(policy.clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "precedence".into())])
        .sign_multisig_with_policy(&policy, [keypair.private_key()]);
        assert!(not_permitted(&bundled));
        let mut fields = norito::json::to_value(&bundled).expect("signed transaction JSON");
        fields
            .as_object_mut()
            .expect("signed transaction object")
            .insert("multisig_signatures".to_owned(), norito::json::Value::Null);
        let unbundled: SignedTransaction =
            norito::json::from_value(fields).expect("a multisig envelope without a bundle decodes");
        assert_all(
            "multisig authority without its bundle under a denying policy",
            refusals(
                &unbundled,
                &denying,
                unbundled.creation_time(),
                keypair.public_key(),
            ),
            &|error: &AcceptTransactionFail| {
                matches!(
                    error,
                    AcceptTransactionFail::SignatureVerification(failure)
                        if failure.code() == SignatureRejectionCode::MissingSignatures
                )
            },
        );
    }
    /// The public pre-signature check refuses as admission does and does no signature work.
    #[test]
    fn check_before_signature_refuses_as_admission_does_without_signature_work() {
        use admission_work::Watch;
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let honest = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "check before signature".into())])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let policy = transaction_fixture_policy();
        let at = AdmissionTime::fixed_for_test(honest.creation_time());
        let watch = Watch::new(&authority);
        AcceptedTransaction::check_before_signature(
            &honest,
            &network,
            Duration::ZERO,
            limits,
            &policy,
            &at,
        )
        .expect("the honest transaction passes every check before step S");
        assert_eq!(watch.work().signature_checks, 0);
        assert_eq!(watch.work().key_parses, 0);
        // The forgery input is refused at step W4, as admission refuses it.
        let forged = crate::unit_test_support::forged_witness_transaction(
            &honest,
            &checked_random_tx_keypair(),
        );
        let refusal = AcceptedTransaction::check_before_signature(
            &forged,
            &network,
            Duration::ZERO,
            limits,
            &policy,
            &at,
        )
        .expect_err("a forged witness");
        assert_eq!(
            refusal,
            AcceptedTransaction::validate_with_now(
                &forged,
                &network,
                Duration::ZERO,
                limits,
                &policy,
                honest.creation_time(),
            )
            .expect_err("admission refuses the forgery input")
        );
        assert!(matches!(
            &refusal,
            AcceptTransactionFail::SignatureVerification(failure)
                if failure.code() == SignatureRejectionCode::AuthorityWitnessMismatch
        ));
    }
    /// A fresh authority per watch, with expiry fixed at 15 seconds.
    fn expired_replay_fixture() -> SignedTransaction {
        let (authority, keypair) = gen_ed25519_account();
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "detached replay".into())]);
        builder.set_creation_time(Duration::from_secs(5));
        builder.set_ttl(Duration::from_secs(10));
        builder.sign(keypair.private_key())
    }
    #[test]
    fn expired_replay_lookup_binds_one_intent_and_does_not_verify_or_admit() {
        use admission_work::{Watch, Work};
        let signed = expired_replay_fixture();
        let other = signed.clone();
        let expected = other.hash();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let policy = transaction_fixture_policy();
        let lookup = |ms| {
            AcceptedTransaction::expired_replay_lookup(
                &signed,
                &network,
                Duration::ZERO,
                limits,
                &policy,
                &AdmissionTime::fixed_for_test(Duration::from_millis(ms)),
            )
        };
        let raw = identity_probe::Watch::new(signed.authority());
        assert!(matches!(lookup(15_000), Ok(None)), "still live at expiry");
        assert_eq!(raw.hashes(), 0);
        let watch = Watch::new(signed.authority());
        let proof = lookup(15_001).expect("checks pass").expect("expired");
        assert!(proof.0.is_of(&signed));
        assert!(!proof.0.is_of(&other), "same bytes, distinct transaction");
        assert_eq!(proof.intent_hash(), expected);
        assert_eq!((raw.hashes(), raw.computations()), (1, 1));
        assert_eq!(signed.hash(), expected);
        assert_eq!(raw.computations(), 1, "the response reuses the intent");
        assert_eq!(
            watch.work(),
            Work {
                witness_walks: 1,
                ..Work::default()
            }
        );
        assert!(matches!(
            AcceptedTransaction::validate_with_now(
                &signed,
                &network,
                Duration::ZERO,
                limits,
                &policy,
                Duration::from_millis(15_001)
            ),
            Err(AcceptTransactionFail::TransactionExpired { .. })
        ));
        // Another signature can name the very same intent. A lookup hit cannot replace S.
        let mut substituted = signed.clone();
        substituted.set_signature(TransactionSignature(checked_signature_of(
            checked_random_tx_keypair().private_key(),
            signed.payload(),
        )));
        let replay = AcceptedTransaction::expired_replay_lookup(
            &substituted,
            &network,
            Duration::ZERO,
            limits,
            &policy,
            &AdmissionTime::fixed_for_test(Duration::from_millis(15_001)),
        )
        .expect("checks before S pass")
        .expect("expired");
        assert_eq!(replay.intent_hash(), expected);
        assert!(substituted.verify_signature().is_err());
    }
    #[test]
    fn expired_replay_lookup_honours_the_envelope_then_l_w_and_a_before_hashing() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        use iroha_data_model::transaction::signed::{MultisigSignature, MultisigSignatures};
        let signed = expired_replay_fixture();
        let forged = crate::unit_test_support::forged_witness_transaction(
            &signed,
            &checked_random_tx_keypair(),
        );
        let mut bundled = signed.clone();
        bundled.set_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
            0,
            checked_signature_of(checked_random_tx_keypair().private_key(), signed.payload()),
        )]));
        let at = AdmissionTime::fixed_for_test(Duration::from_millis(15_001));
        let network = test_network_id();
        let policy = transaction_fixture_policy();
        let denied = CryptoAdmissionPolicyV1::new(vec![Algorithm::Secp256k1]).expect("policy");
        let normal = TransactionParameters::default();
        let bytes = u64::try_from(signed.canonical_frame_len().expect("frame")).expect("length");
        let small = TransactionParameters::with_max_signatures(
            normal.max_signatures(),
            normal.max_instructions(),
            normal.ivm_bytecode_size(),
            NonZeroU64::new(bytes - 1).expect("nonempty frame"),
            normal.max_decompressed_bytes(),
            normal.max_metadata_depth(),
        );
        let raw = identity_probe::Watch::new(signed.authority());
        for (tx, limits, algorithms, walks, case) in [
            (&signed, small, &policy, 0, "one byte over L"),
            (&bundled, normal, &policy, 1, "unexpected bundle"),
            (&forged, normal, &policy, 1, "unbound witness"),
            (&signed, normal, &denied, 1, "denied algorithm"),
        ] {
            let watch = admission_work::Watch::new(tx.authority());
            let error = AcceptedTransaction::expired_replay_lookup(
                tx,
                &network,
                Duration::ZERO,
                limits,
                algorithms,
                &at,
            )
            .err()
            .expect(case);
            assert_eq!(
                error,
                AcceptTransactionFail::TransactionExpired {
                    expires_at_ms: 15_000,
                    now_ms: 15_001,
                },
                "{case}"
            );
            let work = watch.work();
            assert_eq!(work.witness_walks, walks, "{case}");
            assert_eq!(
                (work.signature_checks, work.evidence_lookups),
                (0, 0),
                "{case}"
            );
            assert_eq!(raw.hashes(), 0, "{case}");
        }
        let watch = admission_work::Watch::new(signed.authority());
        let foreign = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0x77; Hash::LENGTH]),
        ));
        let short = normal.with_max_time_to_live_ms(nonzero!(9_999_u64));
        for (domain, limits) in [(&foreign, normal), (&network, short)] {
            let expected = AcceptedTransaction::check_before_signature(
                &signed,
                domain,
                Duration::ZERO,
                limits,
                &policy,
                &at,
            )
            .expect_err("an earlier envelope check refuses the transaction");
            assert!(!matches!(
                expected,
                AcceptTransactionFail::TransactionExpired { .. }
            ));
            let actual = AcceptedTransaction::expired_replay_lookup(
                &signed,
                domain,
                Duration::ZERO,
                limits,
                &policy,
                &at,
            )
            .err()
            .expect("no proof");
            assert_eq!(actual, expected);
        }
        assert_eq!(watch.work(), admission_work::Work::default());
        assert_eq!(raw.hashes(), 0);
    }
    #[test]
    fn expired_replay_lookup_defers_local_length_and_intent_refusals() {
        use norito::core::{EncodeWorkBudget, with_cumulative_encode_work};
        let signed = expired_replay_fixture();
        let at = AdmissionTime::fixed_for_test(Duration::from_millis(15_001));
        let policy = transaction_fixture_policy();
        let lookup = || {
            AcceptedTransaction::expired_replay_lookup(
                &signed,
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &policy,
                &at,
            )
        };
        let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
        with_cumulative_encode_work(&mut budget, || {
            under_an_encode_allowance(usize::MAX, || signed.canonical_frame_len())
        })
        .expect("measured the count")
        .expect("canonical frame");
        let count_only = usize::MAX - budget.remaining_operations();
        let raw = identity_probe::Watch::new(signed.authority());
        let local = ivm::error::ExecutionDeferral::ActiveMemoryCapacity;
        assert_eq!(
            under_an_encode_allowance(0, lookup).err(),
            Some(AcceptTransactionFail::LengthUnmeasured(local))
        );
        assert_eq!(raw.hashes(), 0);
        assert_eq!(
            under_an_encode_allowance(count_only, lookup).err(),
            Some(AcceptTransactionFail::MessageUnencoded(local))
        );
        assert_eq!(raw.computations(), 1);
        let proof = lookup()
            .expect("retry under a fresh budget")
            .expect("expired");
        assert_eq!(
            raw.computations(),
            2,
            "the refused hash was never installed"
        );
        assert_eq!(proof.intent_hash(), signed.hash());
    }
    /// Step L precedes every witness walk, and steps L and A precede every key decoding,
    /// proof-of-possession check and signature equation (`specs/account_id_commitment.md`
    /// section 5.3), from Torii decoding through the batch prechecks to admission.
    #[test]
    fn over_limit_and_policy_denied_inputs_cost_no_key_or_signature_work() {
        use admission_work::{Watch, Work};
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let signed = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "work probe".into())])
        .sign(keypair.private_key());
        let wire =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        let decode = || {
            DecodedVersionedSignedTransaction::decode_versioned(&wire).expect("the fixture decodes")
        };
        let defaults = TransactionParameters::default();
        let encoded_len = u64::try_from(decode().encoded_len()).expect("the length fits");
        let over_limit = TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            NonZeroU64::new(encoded_len - 1).expect("a nonempty envelope"),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let admitting = transaction_fixture_policy();
        let denying = CryptoAdmissionPolicyV1::new(vec![Algorithm::Secp256k1])
            .expect("a one-algorithm policy");
        let now = signed.creation_time();
        let at = AdmissionTime::fixed_for_test(now);
        // Decoding, the Torii batch precheck, the block and gossip gate, Torii admission at the
        // batch's instant and individual verification; the first refusal, which all share.
        let refusal = |limits: TransactionParameters, policy: &CryptoAdmissionPolicyV1| {
            let decoded = decode();
            assert!(
                decoded
                    .single_ed25519_batch_parts(&network, Duration::ZERO, limits, policy, &at)
                    .is_none()
            );
            let gate = BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits,
                admission_policy: Some(policy),
                now,
            };
            assert!(
                gate.check(Candidate::owned(
                    &signed,
                    &AcceptedTransaction::prepare_signed_metadata(&signed)
                ),)
                    .is_none()
            );
            let after_batch = decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    policy,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop)
                .expect_err("a refused input");
            let verified = AcceptedTransaction::validate_with_now_and_prepared_metadata(
                Candidate::owned(
                    &signed,
                    &AcceptedTransaction::prepare_signed_metadata(&signed),
                ),
                &network,
                Duration::ZERO,
                limits,
                policy,
                now,
            )
            .expect_err("a refused input");
            assert_eq!(after_batch, verified);
            verified
        };
        {
            let watch = Watch::new(&authority);
            let error = refusal(over_limit, &admitting);
            assert!(
                matches!(error, AcceptTransactionFail::TransactionLimit(_)),
                "{error:?}"
            );
            assert_eq!(
                watch.work(),
                Work::default(),
                "step L precedes every witness walk"
            );
        }
        {
            let watch = Watch::new(&authority);
            let error = refusal(defaults, &denying);
            assert!(
                matches!(
                    &error,
                    AcceptTransactionFail::SignatureVerification(failure)
                        if failure.code() == SignatureRejectionCode::AlgorithmNotPermitted
                ),
                "{error:?}"
            );
            let work = watch.work();
            assert!(work.witness_walks > 0, "step W precedes step A");
            assert_eq!(
                (work.key_parses, work.pop_checks, work.signature_checks),
                (0, 0, 0),
                "step A precedes every key decoding and equation"
            );
        }
        // The probe counts: an admitted input decodes its key once, for the batch, and its
        // verified admission reuses it for its one equation.
        let watch = Watch::new(&authority);
        let decoded = decode();
        assert_eq!(
            watch.work(),
            Work::default(),
            "decoding does no witness or key work"
        );
        assert!(
            decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, defaults, &admitting, &at)
                .is_some()
        );
        assert_eq!(watch.work().key_parses, 1);
        AcceptedTransaction::validate_with_now_and_prepared_metadata(
            Candidate::owned(&signed, &decoded.prepared),
            &network,
            Duration::ZERO,
            defaults,
            &admitting,
            now,
        )
        .expect("the honest input is admitted");
        let work = watch.work();
        assert_eq!((work.key_parses, work.signature_checks), (1, 1));
    }
    /// Preparation follows L and A (`specs/account_id_commitment.md` section 5.3; section 9.4,
    /// unit 1b). Torii decoding with its batch precheck, evidence issue and admission (the calls
    /// the single and batch submission handlers make), the shared admission paths without
    /// prepared metadata, and block and gossip preparation with their gates spend no identity
    /// hash, metadata depth parse or evidence lookup on an envelope one byte over the governed
    /// L or on a correctly bound input with a policy-denied algorithm, and every path refuses
    /// it with the same error. The admitted control derives its identities once, after its
    /// checks, parses its depths once, at admission, and its accepted transaction carries the
    /// identities.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn over_limit_and_policy_denied_inputs_derive_no_identity_before_l_and_a() {
        use admission_work::{Watch, Work};
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let state = Arc::new(crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        ));
        let network = *state.network_id_ref();
        let (authority, keypair) = gen_ed25519_account();
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("depth").expect("name"),
            Json::from_str_norito("[[1]]").expect("valid nested json"),
        );
        let signed = TransactionBuilder::new(
            network,
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "identity probe".into())])
        .with_metadata(metadata)
        .sign(keypair.private_key());
        let wire =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        let decode = || {
            DecodedVersionedSignedTransaction::decode_versioned(&wire).expect("the fixture decodes")
        };
        let defaults = TransactionParameters::default();
        let encoded_len = u64::try_from(decode().encoded_len()).expect("the length fits");
        let over_limit = TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            NonZeroU64::new(encoded_len - 1).expect("a nonempty envelope"),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let admitting = transaction_fixture_policy();
        let denying = CryptoAdmissionPolicyV1::new(vec![Algorithm::Secp256k1])
            .expect("a one-algorithm policy");
        let now = signed.creation_time();
        let at = AdmissionTime::fixed_for_test(now);
        let preparation = |watch: &Watch| {
            let work = watch.work();
            (
                work.identity_hashes,
                work.json_traversals,
                work.evidence_lookups,
            )
        };
        for (limits, policy, case) in [
            (over_limit, &admitting, "one byte over L"),
            (defaults, &denying, "policy-denied algorithm"),
        ] {
            let watch = Watch::new(&authority);
            // Every identity entry point call on the envelope, memo hits included, as the
            // data model counts it (`identity_probe`).
            let raw = identity_probe::Watch::new(&authority);
            // Torii: decoding, the batch precheck, evidence issue and admission at the batch's
            // instant.
            let decoded = decode();
            assert!(
                decoded
                    .single_ed25519_batch_parts(&network, Duration::ZERO, limits, policy, &at)
                    .is_none(),
                "{case}"
            );
            assert!(
                decoded.record_verified_ed25519(&state, policy).is_none(),
                "{case}"
            );
            let torii = decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    policy,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop)
                .expect_err(case);
            // Shared admission without prepared metadata, and the entrypoint path of the queue.
            let shared = AcceptedTransaction::validate_with_now(
                &signed,
                &network,
                Duration::ZERO,
                limits,
                policy,
                now,
            )
            .expect_err(case);
            let entrypoint = AcceptedTransaction::accept_entrypoint_at_time(
                TransactionEntrypoint::External(signed.clone()),
                &network,
                Duration::ZERO,
                limits,
                policy,
                now,
            )
            .map(drop)
            .expect_err(case);
            // Block and gossip preparation are framing only; their gates refuse the input.
            let prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
            let gate = BatchGate {
                expected_network_id: &network,
                max_clock_drift: Duration::ZERO,
                limits,
                admission_policy: Some(policy),
                now,
            };
            assert!(
                gate.check(Candidate::owned(&signed, &prepared)).is_none(),
                "{case}"
            );
            let mut gated = BlockInputsChecked::gate(
                vec![&signed],
                &network,
                Duration::ZERO,
                limits,
                policy,
                now,
                None,
            );
            assert!(!gated.covers(&signed), "{case}");
            let block = gated.take_refusal(0).expect(case);
            assert_eq!(torii, shared, "{case}");
            assert_eq!(entrypoint, shared, "{case}");
            assert_eq!(block, shared, "{case}");
            assert!(prepared.derived_identities().is_none(), "{case}");
            assert_eq!(preparation(&watch), (0, 0, 0), "{case}: {:?}", watch.work());
            assert_eq!(raw.hashes(), 0, "{case}: an identity entry point ran");
        }
        // Watch the two shared paths separately. A positive Torii count proves nothing
        // about a bare candidate, which does not go through PreparedIdentities.
        let time = TimeSource::new_fixed(now);
        for queue in [false, true] {
            let watch = Watch::new(&authority);
            let raw = identity_probe::Watch::new(&authority);
            let accepted = if queue {
                AcceptedTransaction::accept_entrypoint_at_time(
                    TransactionEntrypoint::External(signed.clone()),
                    &network,
                    Duration::ZERO,
                    defaults,
                    &admitting,
                    now,
                )
            } else {
                AcceptedTransaction::accept_with_time_source(
                    signed.clone(),
                    &network,
                    Duration::ZERO,
                    defaults,
                    &admitting,
                    &time,
                )
            };
            accepted.expect("the same shared input passes its limits and policy");
            assert!(raw.hashes() > 0, "queue={queue}: the control is identified");
            assert_eq!(watch.work().json_traversals, 1, "queue={queue}");
        }
        {
            let watch = Watch::new(&authority);
            let _ = StatelessValidationCacheKey::new(&signed);
            assert_eq!(watch.work().identity_hashes, 1, "direct envelope digest");
        }
        // The control: decoding is framing only, the batch precheck derives the identities
        // once after the checks, and admission parses the depths once and reuses the
        // identities, which the accepted transaction carries.
        let watch = Watch::new(&authority);
        let raw = identity_probe::Watch::new(&authority);
        let decoded = decode();
        assert_eq!(watch.work(), Work::default(), "decoding is framing only");
        assert!(
            decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, defaults, &admitting, &at)
                .is_some()
        );
        assert_eq!(preparation(&watch), (1, 0, 0));
        let accepted = decoded
            .into_accepted_at(
                &network,
                Duration::ZERO,
                defaults,
                &admitting,
                at,
                Ed25519BatchVerdict::NotInBatch,
            )
            .expect("the control is admitted");
        assert_eq!(preparation(&watch), (1, 1, 0));
        // The positive control on the same path: the admitted envelope's identities are
        // derived, after its checks, through the counted entry points.
        assert!(raw.hashes() > 0, "the control derives its identities");
        drop(raw);
        assert_eq!(
            accepted.payload_hash.get().copied().flatten(),
            Some(HashOf::new(signed.payload()))
        );
        assert_eq!(
            accepted.entrypoint_hash.get().copied(),
            Some(signed.hash_as_entrypoint())
        );
    }
    /// Preparation follows L and A on the Torii batch path too (`specs/account_id_commitment.md`
    /// section 9.4, D4). A batch is decoded, every input runs its batch precheck at one
    /// instant, Core's batch verifies the gated equations and issues evidence for its members,
    /// and each input is admitted with its verdict. These are the Core calls of Torii's batch
    /// handler (`precheck_transaction_batch_ed25519` and
    /// `accept_decoded_signed_transaction_for_ingress_at`). An input one byte over the governed
    /// L and a bound input whose algorithm the policy denies, batched with an admitted control,
    /// cost no identity hash, metadata depth parse or evidence lookup and are refused. The
    /// control derives its identities once and parses its depths once.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_batch_derives_no_identity_for_its_over_limit_or_policy_denied_inputs() {
        use admission_work::Watch;
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let _evidence = isolate_ed25519_evidence();
        let state = Arc::new(crate::state::State::new_for_testing(
            crate::state::World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        ));
        let network = *state.network_id_ref();
        let sign = |keys: &KeyPair, padding: usize, created_ms: u64| {
            let mut metadata = Metadata::default();
            metadata.insert(
                Name::from_str("depth").expect("name"),
                Json::from_str_norito("[[1]]").expect("valid nested json"),
            );
            if padding > 0 {
                metadata.insert(
                    Name::from_str("padding").expect("name"),
                    Json::new("x".repeat(padding)),
                );
            }
            TransactionBuilder::new_with_time_source(
                network,
                AccountId::new(keys.public_key().clone()),
                &TimeSource::new_fixed(Duration::from_millis(created_ms)),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "batch identity probe".into())])
            .with_metadata(metadata)
            .sign(keys.private_key())
        };
        let control_keys = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let oversized_keys = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let denied_keys = KeyPair::random_with_algorithm(Algorithm::Secp256k1);
        // The last transaction is newer than the control even on a fast host. With zero
        // drift a batch instant taken from the control would stop at the clock check.
        let batch = [
            sign(&oversized_keys, 256, 2_001),
            sign(&control_keys, 0, 2_002),
            sign(&denied_keys, 0, 2_003),
        ];
        let decode = |tx: &SignedTransaction| {
            DecodedVersionedSignedTransaction::decode_versioned(
                &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx),
            )
            .expect("the fixture decodes")
        };
        // Governed L admits the control and the denied input and refuses the padded one by
        // more than one byte; the policy admits only Ed25519.
        let lengths: Vec<u64> = batch
            .iter()
            .map(|tx| u64::try_from(decode(tx).encoded_len()).expect("the length fits"))
            .collect();
        let max_tx_bytes = lengths[0] - 1;
        assert!(lengths[1] <= max_tx_bytes && lengths[2] <= max_tx_bytes);
        let defaults = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            defaults.max_signatures(),
            defaults.max_instructions(),
            defaults.ivm_bytecode_size(),
            NonZeroU64::new(max_tx_bytes).expect("a nonempty envelope"),
            defaults.max_decompressed_bytes(),
            defaults.max_metadata_depth(),
        );
        let policy =
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).expect("a one-algorithm policy");
        let at = AdmissionTime::fixed_for_test(batch[2].creation_time());
        let watches = [
            Watch::new(&AccountId::new(oversized_keys.public_key().clone())),
            Watch::new(&AccountId::new(control_keys.public_key().clone())),
            Watch::new(&AccountId::new(denied_keys.public_key().clone())),
        ];
        // Every identity entry point call, memo hits included (`identity_probe`).
        let raw = [&oversized_keys, &control_keys, &denied_keys]
            .map(|keys| identity_probe::Watch::new(&AccountId::new(keys.public_key().clone())));
        let decoded: Vec<_> = batch.iter().map(decode).collect();
        let inputs = decoded
            .iter()
            .map(|tx| tx.single_ed25519_batch_parts(&network, Duration::ZERO, limits, &policy, &at))
            .collect::<Vec<_>>();
        assert_eq!(
            inputs.iter().map(Option::is_some).collect::<Vec<_>>(),
            [false, true, false],
            "only the control joins the batch"
        );
        let issue = |input: usize| decoded[input].record_verified_ed25519(&state, &policy);
        let issue: &(dyn Fn(usize) -> Option<iroha_crypto::Ed25519EquationEvidence> + Sync) =
            &issue;
        let verdicts = verify_ed25519_batch(
            Some(&state),
            inputs,
            core::num::NonZeroUsize::new(64).expect("a batch size"),
            Some(issue),
        );
        let results: Vec<_> = decoded
            .into_iter()
            .zip(verdicts)
            .map(|(tx, verdict)| {
                tx.into_accepted_at(&network, Duration::ZERO, limits, &policy, at, verdict)
            })
            .collect();
        assert!(matches!(
            results[0],
            Err(AcceptTransactionFail::TransactionLimit(_))
        ));
        let accepted = results[1].as_ref().expect("the control is admitted");
        assert!(matches!(
            &results[2],
            Err(AcceptTransactionFail::SignatureVerification(failure))
                if failure.code() == SignatureRejectionCode::AlgorithmNotPermitted
        ));
        let preparation = |watch: &Watch| {
            let work = watch.work();
            (
                work.identity_hashes,
                work.json_traversals,
                work.evidence_lookups,
            )
        };
        assert_eq!(preparation(&watches[0]), (0, 0, 0), "one byte over L");
        assert_eq!(
            preparation(&watches[2]),
            (0, 0, 0),
            "policy-denied algorithm"
        );
        assert_eq!(preparation(&watches[1]), (1, 1, 0), "the control");
        assert_eq!(
            raw[0].hashes(),
            0,
            "one byte over L: an identity entry point ran"
        );
        assert_eq!(
            raw[2].hashes(),
            0,
            "policy-denied algorithm: an identity entry point ran"
        );
        // The positive control on the same path.
        assert!(raw[1].hashes() > 0, "the control derives its identities");
        drop(raw);
        assert_eq!(
            accepted.entrypoint_hash.get().copied(),
            Some(batch[1].hash_as_entrypoint())
        );
    }
    /// A block proof can read only the identities of an input it covers. It cannot request
    /// metadata depths, which require the input's own pre-signature checks
    /// (`specs/account_id_commitment.md` section 9.4, D1). A's owner under
    /// B's proof yields no identity and no depth and hashes nothing, as the data model counts
    /// every identity entry point call; B's proof does not cover a copy of B, which is another
    /// input; B's own owner under B's proof reads exactly B's identities.
    #[test]
    fn a_block_proof_reads_only_the_inputs_it_gated() {
        use admission_work::{Watch, Work};
        let (a_authority, a_key) = gen_ed25519_account();
        let (b_authority, b_key) = gen_ed25519_account();
        let sign = |authority: &AccountId, key: &KeyPair| {
            TransactionBuilder::new_with_time_source(
                test_network_id(),
                authority.clone(),
                &TimeSource::new_fixed(Duration::from_millis(2_001)),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "block proof pairing".into())])
            .sign(key.private_key())
        };
        let (a, b) = (sign(&a_authority, &a_key), sign(&b_authority, &b_key));
        let b_copy = b.clone();
        let network = test_network_id();
        let b_proof = BlockInputsChecked::gate(
            vec![&b],
            &network,
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            b.creation_time(),
            None,
        );
        assert!(b_proof.covers(&b));
        assert!(!b_proof.covers(&a));
        assert!(!b_proof.covers(&b_copy));
        // A's metadata with B's proof: no identity, no depth, nothing hashed or parsed.
        let a_watch = Watch::new(&a_authority);
        let a_raw = identity_probe::Watch::new(&a_authority);
        let a_owner = PreparedSigned::frame(&a);
        assert!(a_owner.block_input_identities(&b_proof).is_none());
        assert!(a_owner.metadata.metadata_depths.get().is_none());
        assert!(a_owner.derived_identities().is_none());
        assert_eq!(a_raw.hashes(), 0);
        assert_eq!(a_watch.work(), Work::default());
        // A copy of B is another input: its owner reads nothing under B's proof.
        let copy_owner = PreparedSigned::frame(&b_copy);
        assert!(copy_owner.block_input_identities(&b_proof).is_none());
        assert!(copy_owner.derived_identities().is_none());
        // The control: B's own owner under B's proof reads B's identities, once derived.
        let b_raw = identity_probe::Watch::new(&b_authority);
        let b_owner = PreparedSigned::frame(&b);
        let identities = *b_owner
            .block_input_identities(&b_proof)
            .expect("B's proof covers B");
        assert!(b_raw.hashes() > 0, "the control derives its identities");
        drop(b_raw);
        assert_eq!(
            identities,
            *AcceptedTransaction::prepare_signed_metadata(&b).identities_for_test(&b)
        );
        assert!(b_owner.metadata.metadata_depths.get().is_none());
        let checked = AcceptedTransaction::pre_signature_checks(
            b_owner.candidate(),
            &network,
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            b.creation_time(),
        )
        .unwrap();
        checked.metadata_depths().unwrap().unwrap();
        assert!(b_owner.metadata.metadata_depths.get().is_some());
        assert!(a_owner.metadata.metadata_depths.get().is_none());
    }
    /// Under an active Norito encode-work scope the block's gate measures every input's length
    /// on the caller's thread, under the caller's budget, also when given a worker pool
    /// (`specs/account_id_commitment.md` section 9.4, D2; review F3). Its verdicts equal the
    /// serial gate's: a frame the budget refuses to count is held as that input's own step L
    /// refusal, which a pool worker outside the scope would not reach. Outside a scope the pool
    /// and the serial gate both cover every input.
    #[test]
    fn the_block_gate_measures_lengths_on_the_callers_thread_under_its_budget() {
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let crypto = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        let sign = |message: &str| {
            TransactionBuilder::new_with_time_source(
                network,
                authority.clone(),
                &TimeSource::new_fixed(Duration::from_millis(2_001)),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.into())])
            .sign(keypair.private_key())
        };
        let inputs = [sign("first gated input"), sign("second gated input")];
        let now = inputs[0].creation_time().max(inputs[1].creation_time());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .expect("a two-thread pool");
        let verdicts = |pool: Option<&rayon::ThreadPool>| {
            let mut gated = BlockInputsChecked::gate(
                inputs.iter().collect(),
                &network,
                Duration::ZERO,
                limits,
                &crypto,
                now,
                pool,
            );
            (0..gated.len())
                .map(|index| {
                    (
                        gated.is_covered(index),
                        gated
                            .take_refusal(index)
                            .map(|refusal| format!("{refusal:?}")),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(verdicts(Some(&pool)), vec![(true, None), (true, None)]);
        assert_eq!(verdicts(None), verdicts(Some(&pool)));
        // A byte-visit budget below every input's length, which the counting pass of step L
        // charges (`max_frame_bytes` bounds only an output frame). The scope's refusal is
        // sticky, so each run gets its own scope.
        let budget = norito::core::EncodeWorkLimits {
            max_frame_bytes: 1 << 20,
            max_byte_visits: 64,
            max_operations: 1 << 20,
            max_depth: 64,
        };
        let under_budget = |run: &dyn Fn() -> Vec<(bool, Option<String>)>| {
            let mut out = None;
            let _ = norito::core::with_bounded_encode_work(budget, || {
                out = Some(run());
                Ok(())
            });
            out.expect("the scope ran")
        };
        let serial = under_budget(&|| verdicts(None));
        let parallel = under_budget(&|| verdicts(Some(&pool)));
        assert_eq!(parallel, serial);
        assert!(
            serial
                .iter()
                .all(|(covered, refusal)| !covered && refusal.is_some()),
            "{serial:?}"
        );
        // The held refusal is the input's own admission refusal under the same budget.
        let mut admission = None;
        let _ = norito::core::with_bounded_encode_work(budget, || {
            admission = Some(
                AcceptedTransaction::validate_with_now(
                    &inputs[0],
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    now,
                )
                .map(drop)
                .map_err(|refusal| format!("{refusal:?}")),
            );
            Ok(())
        });
        assert_eq!(admission.expect("the scope ran").err(), serial[0].1.clone());
    }
    /// Gossip gates a sealed commitment and a sealed reveal before their identity
    /// (`specs/account_id_commitment.md` section 9.4, D3; review F5): a commitment for another
    /// network and a reveal whose inner transaction is for another network are refused by
    /// their gates without an identity derivation, an identity entry point call on the inner
    /// transaction, or a known-status lookup; each admitted control is identified once, after
    /// its gate. An anonymous ballot's only check before its identity is the wire bound
    /// `E_wire`, which its gate applies first in the same way.
    #[test]
    fn gossip_gates_sealed_entrypoints_before_their_identity() {
        use admission_work::Watch;
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let other_network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::new(b"another gossip network"),
        ));
        let crypto = transaction_fixture_policy();
        let commitment = |network: NetworkId| {
            TransactionEntrypoint::SealedCommitment(SignedSealedTransactionCommitment::sign(
                SealedTransactionCommitmentPayload::new(
                    network,
                    authority.clone(),
                    Hash::new(b"gossip gate commitment"),
                    2,
                    9,
                    None,
                ),
                keypair.private_key(),
            ))
        };
        let signed = |network: NetworkId| {
            TransactionBuilder::new_with_time_source(
                network,
                authority.clone(),
                &TimeSource::new_fixed(Duration::from_millis(2_001)),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "gossip gate reveal".into())])
            .sign(keypair.private_key())
        };
        let reveal = |signed: SignedTransaction| {
            let salt = [0x5a; 32];
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                compute_sealed_transaction_commitment(&network, &signed, salt, 9),
                signed,
                salt,
            ))
        };
        let frame = |entrypoint: TransactionEntrypoint| {
            let payload = Arc::new(norito::encode_canonical(&entrypoint).expect("it encodes"));
            PreparedGossipEntrypoint::frame(entrypoint, payload)
        };
        let honest = signed(network);
        let gate = BatchGate {
            expected_network_id: &network,
            max_clock_drift: Duration::ZERO,
            limits: TransactionParameters::default(),
            admission_policy: Some(&crypto),
            now: honest.creation_time(),
        };
        let denying =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Secp256k1,
            ])
            .unwrap();
        let limits = gate.limits;
        let short = TransactionParameters::with_max_signatures(
            limits.max_signatures(),
            limits.max_instructions(),
            limits.ivm_bytecode_size(),
            NonZeroU64::new(u64::try_from(honest.canonical_frame_len().unwrap()).unwrap() - 1)
                .unwrap(),
            limits.max_decompressed_bytes(),
            limits.max_metadata_depth(),
        );
        let inner = frame(reveal(honest.clone()));
        let sealed = frame(commitment(network));
        let mut ballot = frame(crate::tx::anonymous_ballot_tests::entrypoint());
        // Canonical ballot constructors and decoders already enforce a smaller envelope
        // cap. Simulate a measured frame one byte above E_wire, then restore its real count.
        use iroha_data_model::governance::anonymous_ballot::ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1;
        ballot.ballot_wire_len_for_test = Some(ANONYMOUS_BALLOT_ENTRYPOINT_WIRE_MAX_BYTES_V1 + 1);
        assert!(ballot.gate(&gate).is_none());
        assert!(ballot.outer_hash.get().is_none());
        ballot.ballot_wire_len_for_test = None;
        {
            let raw = identity_probe::Watch::new(&authority);
            let watch = Watch::new(&authority);
            let denied = BatchGate {
                admission_policy: Some(&denying),
                ..gate
            };
            assert!(inner.gate(&denied).is_none());
            assert!(sealed.gate(&denied).is_none());
            assert!(
                inner
                    .gate(&BatchGate {
                        limits: short,
                        ..gate
                    })
                    .is_none()
            );
            assert!(inner.outer_hash.get().is_none());
            assert!(sealed.outer_hash.get().is_none());
            assert_eq!(watch.work().identity_hashes, 0);
            assert_eq!(raw.hashes(), 0);
            for input in [&inner, &sealed, &ballot] {
                let passed = input.gate(&gate).expect("control passes its own gate");
                assert_eq!(input.outer_hash.get(), Some(&passed.entrypoint_hash));
            }
            assert_eq!(
                watch.work().identity_hashes,
                2,
                "the ballot has no authority"
            );
        }
        for (case, refused, admitted) in [
            (
                "sealed commitment",
                frame(commitment(other_network)),
                frame(commitment(network)),
            ),
            (
                "sealed reveal",
                frame(reveal(signed(other_network))),
                frame(reveal(honest.clone())),
            ),
        ] {
            let watch = Watch::new(&authority);
            let raw = identity_probe::Watch::new(&authority);
            assert!(refused.gate(&gate).is_none(), "{case}");
            assert_eq!(watch.work().identity_hashes, 0, "{case}");
            assert_eq!(raw.hashes(), 0, "{case}: an identity entry point ran");
            let passed = admitted.gate(&gate).expect(case);
            assert_eq!(watch.work().identity_hashes, 1, "{case}");
            drop((watch, raw));
            assert_eq!(passed.entrypoint_hash, admitted.entrypoint.hash(), "{case}");
            assert!(passed.signed.is_none(), "{case}");
        }
    }
    /// A Torii batch verdict holds only for the equation Core's batch verified
    /// ([`Ed25519EquationReceipt`]) at the batch's instant (review round 2, F3). Transaction A's
    /// receipt is refused with an envelope of the same payload under another witness (step
    /// W4), with the same payload and witness under another signature, with another
    /// transaction B, and with A at another instant: step S refuses each without decoding a key
    /// or running an equation. A refused admission returns no accepted transaction, so nothing
    /// reaches the queue or the state. A, and a re-decoded copy of A (the same equation), take
    /// the receipt without a second equation; a failed verdict's detail holds only for its own
    /// envelope ([`Ed25519BatchTicket`]).
    #[test]
    #[allow(clippy::too_many_lines)]
    fn a_torii_batch_receipt_admits_only_its_own_equation_and_instant() {
        use admission_work::Watch;
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let crypto = transaction_fixture_policy();
        // One fixed creation time, so every envelope below but B carries A's payload.
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let builder = |message: &str| {
            TransactionBuilder::new_with_time_source(
                test_network_id(),
                authority.clone(),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.into())])
        };
        let a = builder("batch receipt").sign(keypair.private_key());
        let b = builder("another transaction").sign(keypair.private_key());
        let wrong_signer = checked_random_tx_keypair();
        let other_signature = {
            let builder = builder("batch receipt");
            let signature =
                Signature::try_new(wrong_signer.private_key(), &builder.payload_hash_bytes())
                    .expect("fixture signature");
            builder
                .try_build_with_signature(signature, keypair.public_key())
                .expect("the fixture key controls its account")
        };
        let other_witness =
            crate::unit_test_support::forged_witness_transaction(&a, &checked_random_tx_keypair());
        assert_eq!(other_signature.payload(), a.payload());
        assert_eq!(other_witness.payload(), a.payload());
        let at = AdmissionTime::fixed_for_test(a.creation_time());
        let decode = |tx: &SignedTransaction| {
            DecodedVersionedSignedTransaction::decode_versioned(
                &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx),
            )
            .expect("the fixture decodes")
        };
        let admit = |decoded: DecodedVersionedSignedTransaction,
                     at: AdmissionTime,
                     verdict: Ed25519BatchVerdict| {
            decoded
                .into_accepted_at(&network, Duration::ZERO, limits, &crypto, at, verdict)
                .map(drop)
        };
        // A batch of A and B at the batch's instant, verified by Core, and the decoded copies
        // it was made from.
        let batch = || {
            let (decoded_a, decoded_b) = (decode(&a), decode(&b));
            let inputs = [&decoded_a, &decoded_b]
                .map(|decoded| {
                    decoded.single_ed25519_batch_parts(
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        &at,
                    )
                })
                .to_vec();
            let mut verdicts = verify_ed25519_batch(
                None,
                inputs,
                core::num::NonZeroUsize::new(64).expect("a batch size"),
                None,
            );
            assert!(verdicts.iter().all(Ed25519BatchVerdict::is_verified));
            let verdict_b = verdicts.pop().expect("B's verdict");
            let verdict_a = verdicts.pop().expect("A's verdict");
            (decoded_a, verdict_a, decoded_b, verdict_b)
        };
        let assert_mismatch =
            |result: Result<(), AcceptTransactionFail>, case: &str| match result.expect_err(case) {
                AcceptTransactionFail::SignatureVerification(failure) => {
                    assert_eq!(
                        failure.code(),
                        SignatureRejectionCode::InvalidSignature,
                        "{case}"
                    );
                    assert_eq!(failure.detail, ED25519_BATCH_TICKET_MISMATCH, "{case}");
                }
                other => panic!("{case} returned an unrelated rejection: {other:?}"),
            };
        // The same payload under another witness: step W4 refuses it before step S.
        let (_, receipt, ..) = batch();
        match admit(decode(&other_witness), at, receipt).expect_err("another witness") {
            AcceptTransactionFail::SignatureVerification(failure) => assert_eq!(
                failure.code(),
                SignatureRejectionCode::AuthorityWitnessMismatch
            ),
            other => panic!("another witness returned an unrelated rejection: {other:?}"),
        }
        // The same payload and witness under another key's signature, which a bare positive
        // verdict would admit, and another transaction B: A's receipt names another equation,
        // so step A decodes the copy's own key and S refuses it without an equation.
        // B carrying A's signature bytes differs from A's receipt in the message alone
        // (review round 3A, A9): the receipt's message comparison refuses it on its own.
        let mut b_with_a_signature = b.clone();
        b_with_a_signature.set_signature(a.signature().clone());
        assert_eq!(b_with_a_signature.signature(), a.signature());
        assert_ne!(b_with_a_signature.payload(), a.payload());
        for (case, tx) in [
            ("another signature", &other_signature),
            ("B", &b),
            ("B under A's signature bytes", &b_with_a_signature),
        ] {
            let (_, receipt, ..) = batch();
            let watch = Watch::new(&authority);
            assert_mismatch(admit(decode(tx), at, receipt), case);
            let work = watch.work();
            assert_eq!((work.key_parses, work.signature_checks), (1, 0), "{case}");
        }
        // A failed verdict made for A, presented with another envelope.
        let (decoded_a, ..) = batch();
        let failed = Ed25519BatchVerdict::Failed(
            Ed25519BatchTicket::claiming_for_test(&decoded_a, &at),
            "forced batch failure".to_owned(),
        );
        assert_mismatch(
            admit(decode(&other_signature), at, failed),
            "a failed verdict for another signature",
        );
        // Without a verdict, step S verifies that signature and refuses it.
        match admit(
            decode(&other_signature),
            at,
            Ed25519BatchVerdict::NotInBatch,
        )
        .expect_err("a bad signature")
        {
            AcceptTransactionFail::SignatureVerification(failure) => {
                assert_eq!(failure.code(), SignatureRejectionCode::InvalidSignature);
                assert_ne!(failure.detail, ED25519_BATCH_TICKET_MISMATCH);
            }
            other => panic!("a bad signature returned an unrelated rejection: {other:?}"),
        }
        // A at an instant other than the batch's.
        let (decoded_a, receipt, ..) = batch();
        let later = AdmissionTime::fixed_for_test(a.creation_time() + Duration::from_millis(1));
        assert_mismatch(admit(decoded_a, later, receipt), "another instant");
        // A with its own failed verdict is refused with the batch's detail.
        let (decoded_a, ..) = batch();
        let failed = Ed25519BatchVerdict::Failed(
            Ed25519BatchTicket::claiming_for_test(&decoded_a, &at),
            "forced batch failure".to_owned(),
        );
        match admit(decoded_a, at, failed).expect_err("a failed verdict") {
            AcceptTransactionFail::SignatureVerification(failure) => {
                assert_eq!(failure.detail, "forced batch failure");
            }
            other => panic!("a failed verdict returned an unrelated rejection: {other:?}"),
        }
        // A, B and a re-decoded copy of A, each with a receipt for its own equation at the
        // batch's instant: admitted without a second equation.
        let (decoded_a, receipt_a, decoded_b, receipt_b) = batch();
        let watch = Watch::new(&authority);
        admit(decoded_a, at, receipt_a).expect("A takes its own receipt");
        admit(decoded_b, at, receipt_b).expect("B takes its own receipt");
        let (_, receipt_a, ..) = batch();
        admit(decode(&a), at, receipt_a).expect("a copy of A takes A's receipt");
        assert_eq!(watch.work().signature_checks, 0);
        // A batch call that fails without establishing a failing equation (a local refusal,
        // such as a scratch allocation) gives no input a verdict, at any cap; each is then
        // verified on its own and admitted (review round 3A, A1).
        let key = iroha_crypto::ed25519_parse_public_key(keypair.public_key().to_bytes().1)
            .expect("the fixture key decodes");
        let _refused = admission_work::RefuseBatches::for_key(&key);
        for cap in [1, 2, 64] {
            let (decoded_a, decoded_b) = (decode(&a), decode(&b));
            let inputs = [&decoded_a, &decoded_b]
                .map(|decoded| {
                    decoded.single_ed25519_batch_parts(
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        &at,
                    )
                })
                .to_vec();
            let verdicts = verify_ed25519_batch(
                None,
                inputs,
                core::num::NonZeroUsize::new(cap).expect("a batch size"),
                None,
            );
            assert!(
                verdicts
                    .iter()
                    .all(|verdict| matches!(verdict, Ed25519BatchVerdict::NotInBatch)),
                "cap {cap}: {verdicts:?}"
            );
            let mut verdicts = verdicts.into_iter();
            for decoded in [decoded_a, decoded_b] {
                admit(decoded, at, verdicts.next().expect("a verdict"))
                    .expect("verified on its own and admitted");
            }
        }
    }
    /// Equal equations on opposite sides of a cap boundary occupy one position in each chunk,
    /// equal equations within a chunk share one, and the evidence issuer is asked once per
    /// position with the first input that took it. Every input at a failing position takes the
    /// failure, the others in its chunk no verdict (review round 3A, A9).
    #[test]
    fn duplicate_equations_across_a_cap_boundary_keep_their_own_chunk_verdicts() {
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let crypto = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let builder = |message: &str| {
            TransactionBuilder::new_with_time_source(
                test_network_id(),
                authority.clone(),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.into())])
        };
        let good = builder("good equation").sign(keypair.private_key());
        let other = builder("another good equation").sign(keypair.private_key());
        let bad = {
            let builder = builder("bad equation");
            let signature = Signature::try_new(
                checked_random_tx_keypair().private_key(),
                &builder.payload_hash_bytes(),
            )
            .expect("fixture signature");
            builder
                .try_build_with_signature(signature, keypair.public_key())
                .expect("the fixture key controls its account")
        };
        let at = AdmissionTime::fixed_for_test(good.creation_time());
        let run = |txs: &[&SignedTransaction], cap: usize| {
            let decoded: Vec<_> = txs
                .iter()
                .map(|tx| {
                    DecodedVersionedSignedTransaction::decode_versioned(
                        &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx),
                    )
                    .expect("the fixture decodes")
                })
                .collect();
            let inputs = decoded
                .iter()
                .map(|decoded| {
                    decoded.single_ed25519_batch_parts(
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        &at,
                    )
                })
                .collect();
            let asked = std::sync::Mutex::new(Vec::new());
            let issue = |input: usize| {
                asked.lock().expect("issuer log").push(input);
                None
            };
            let issue: &(dyn Fn(usize) -> Option<iroha_crypto::Ed25519EquationEvidence> + Sync) =
                &issue;
            let verdicts = verify_ed25519_batch(
                None,
                inputs,
                core::num::NonZeroUsize::new(cap).expect("a batch size"),
                Some(issue),
            );
            let mut asked = asked.into_inner().expect("issuer log");
            asked.sort_unstable();
            let verdicts: Vec<_> = verdicts
                .iter()
                .map(|verdict| match verdict {
                    Ed25519BatchVerdict::Verified(_) => "verified",
                    Ed25519BatchVerdict::Failed(..) => "failed",
                    Ed25519BatchVerdict::NotInBatch => "none",
                })
                .collect();
            (verdicts, asked)
        };
        // The repeated good equation takes a second position in the second chunk, where its
        // own repeat shares it.
        assert_eq!(
            run(&[&good, &other, &good, &good], 2),
            (
                vec!["verified", "verified", "verified", "verified"],
                vec![0, 1, 2]
            )
        );
        // The repeated bad equation fails in each chunk it occupies.
        assert_eq!(
            run(&[&bad, &good, &bad, &good], 2),
            (vec!["failed", "none", "failed", "none"], vec![0, 1, 2, 3])
        );
        // Within one chunk every input at the failing position fails.
        assert_eq!(
            run(&[&bad, &bad, &good], 4),
            (vec!["failed", "failed", "none"], vec![0, 2])
        );
    }
    /// A prepared key cell holds the key decoded for one envelope. Presented with another
    /// transaction's checks it never returns that key: transaction A's populated cell under
    /// B's proof yields B's own key (review round 2, F3).
    #[test]
    fn a_prepared_key_cell_never_lends_its_key_to_another_transaction() {
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let crypto = transaction_fixture_policy();
        let (a_authority, a_key) = gen_ed25519_account();
        let (b_authority, b_key) = gen_ed25519_account();
        let sign = |authority: AccountId, key: &KeyPair| {
            TransactionBuilder::new(
                network,
                authority,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "key cell".into())])
            .sign(key.private_key())
        };
        let (a, b) = (sign(a_authority, &a_key), sign(b_authority, &b_key));
        let prepared_a = AcceptedTransaction::prepare_signed_metadata(&a);
        fn checked<'t>(
            tx: &'t SignedTransaction,
            network: &NetworkId,
            limits: TransactionParameters,
            crypto: &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1,
        ) -> PreSignatureChecked<'t> {
            AcceptedTransaction::pre_signature_checks(
                Candidate::bare(tx),
                network,
                Duration::ZERO,
                limits,
                crypto,
                tx.creation_time(),
            )
            .expect("an honest transaction passes the checks")
        }
        let key_bytes = |key: &KeyPair| key.public_key().to_bytes().1.to_vec();
        let a_parsed = prepared_a
            .single_ed25519_key
            .get(&checked(&a, &network, limits, &crypto))
            .expect("A's key decodes");
        assert_eq!(a_parsed.as_bytes().to_vec(), key_bytes(&a_key));
        let b_parsed = prepared_a
            .single_ed25519_key
            .get(&checked(&b, &network, limits, &crypto))
            .expect("B's key decodes");
        assert_eq!(b_parsed.as_bytes().to_vec(), key_bytes(&b_key));
        // The cell still holds A's key, for A.
        assert_eq!(prepared_a.single_ed25519_key.decoded_key(), Some(a_parsed));
        // B's own signature verifies under the key its own checks bound.
        let checked_b = checked(&b, &network, limits, &crypto);
        AcceptedTransaction::verify_signature_for_check(&checked_b, SignatureCheck::Verify)
            .expect("B's own signature verifies");
    }
    /// Every input of a Torii batch is admitted at the batch's instant, including one with no
    /// batch input, so selection and admission judge clock drift and expiry at one instant
    /// (review finding 4): an input ahead of the drift bound at that instant is refused with
    /// the error the batch's checks gave it, although its own later instant would admit it.
    #[test]
    fn a_torii_input_outside_the_batch_is_judged_at_the_batch_instant() {
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let crypto = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(super::current_unix_time());
        let signed = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "batch instant".into())])
        .sign(keypair.private_key());
        // The batch's instant is 1 ms before the creation time, and no drift is allowed.
        let at = AdmissionTime::fixed_for_test(
            signed
                .creation_time()
                .checked_sub(Duration::from_millis(1))
                .expect("a creation time after the epoch"),
        );
        let first = AcceptedTransaction::pre_signature_checks(
            Candidate::bare(&signed),
            &network,
            Duration::ZERO,
            limits,
            &crypto,
            at.now(),
        )
        .map(drop)
        .expect_err("ahead of the batch's instant");
        assert!(
            matches!(first, AcceptTransactionFail::TransactionInTheFuture { .. }),
            "{first:?}"
        );
        let decode = || {
            DecodedVersionedSignedTransaction::decode_versioned(
                &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(
                    &signed,
                ),
            )
            .expect("the fixture decodes")
        };
        let decoded = decode();
        assert!(
            decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, limits, &crypto, &at)
                .is_none()
        );
        assert_eq!(
            decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop),
            Err(first)
        );
        // Admitted on its own, it takes its own later instant and passes.
        decode()
            .into_accepted(&network, Duration::ZERO, limits, &crypto)
            .expect("admitted at its own instant");
    }
    /// Every member of a Torii batch is judged at the batch's one instant (review round 2,
    /// F2): a valid member exactly at, and 1 ms past, its expiry and its clock-drift bound gets
    /// the same verdict whether its neighbour's signature is valid or not. With a bad
    /// neighbour the chunk fails at the neighbour, so the member verifies its own signature at
    /// step S; with a good one it takes Core's receipt.
    #[test]
    fn a_batch_member_at_a_time_boundary_is_judged_alike_whatever_its_neighbour() {
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let crypto = transaction_fixture_policy();
        let drift = Duration::from_millis(5);
        let ttl = Duration::from_millis(100);
        let created = super::current_unix_time();
        let time_source = TimeSource::new_fixed(created);
        let builder = |message: &str| {
            let mut builder = TransactionBuilder::new_with_time_source(
                test_network_id(),
                authority.clone(),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, message.into())]);
            builder.set_ttl(ttl);
            builder
        };
        let member = builder("boundary member").sign(keypair.private_key());
        let good_neighbour = builder("neighbour").sign(keypair.private_key());
        let bad_neighbour = {
            let builder = builder("neighbour");
            let signature = Signature::try_new(
                checked_random_tx_keypair().private_key(),
                &builder.payload_hash_bytes(),
            )
            .expect("fixture signature");
            builder
                .try_build_with_signature(signature, keypair.public_key())
                .expect("the fixture key controls its account")
        };
        let decode = |tx: &SignedTransaction| {
            DecodedVersionedSignedTransaction::decode_versioned(
                &<SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx),
            )
            .expect("the fixture decodes")
        };
        let admit_member = |neighbour: &SignedTransaction, now: Duration| {
            let at = AdmissionTime::fixed_for_test(now);
            let mut batch = vec![decode(&member), decode(neighbour)];
            let inputs = batch
                .iter()
                .map(|decoded| {
                    decoded.single_ed25519_batch_parts(&network, drift, limits, &crypto, &at)
                })
                .collect();
            let mut verdicts = verify_ed25519_batch(
                None,
                inputs,
                core::num::NonZeroUsize::new(64).expect("a batch size"),
                None,
            );
            batch
                .swap_remove(0)
                .into_accepted_at(
                    &network,
                    drift,
                    limits,
                    &crypto,
                    at,
                    verdicts.swap_remove(0),
                )
                .map(drop)
        };
        // The signed creation time, in whole milliseconds.
        let created = member.creation_time();
        let ms = Duration::from_millis(1);
        for (case, now, admitted) in [
            ("at its expiry", created + ttl, true),
            ("past its expiry", created + ttl + ms, false),
            ("at its drift bound", created.saturating_sub(drift), true),
            (
                "past its drift bound",
                created.saturating_sub(drift).saturating_sub(ms),
                false,
            ),
        ] {
            let with_good = admit_member(&good_neighbour, now);
            let with_bad = admit_member(&bad_neighbour, now);
            assert_eq!(with_good.is_ok(), admitted, "{case}: {with_good:?}");
            assert_eq!(with_good, with_bad, "{case}");
        }
    }
    #[test]
    #[allow(clippy::too_many_lines)]
    fn every_signature_path_refuses_a_forged_witness_before_any_signature() {
        // The forgery input of `specs/account_id_commitment.md` section 4: the victim's
        // authority, the attacker's single Ed25519 key as witness and the attacker's valid
        // signature over the payload hash. A path that verified under the carried key would
        // accept it; each must refuse it at step W4.
        let (victim_id, victim) = gen_ed25519_account();
        // Created now: the Torii path below admits at the current time.
        let honest = TransactionBuilder::new(
            test_network_id(),
            victim_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "victim intent".into())])
        .sign(victim.private_key());
        let attacker = checked_random_tx_keypair();
        let forged = crate::unit_test_support::forged_witness_transaction(&honest, &attacker);
        forged
            .signature()
            .0
            .verify(attacker.public_key(), forged.payload())
            .expect("the attacker's signature verifies under the attacker's key");
        assert_eq!(
            forged.verify_signature(),
            Err(TransactionSignatureError::AuthorityWitnessMismatch)
        );
        // No fast path reports or prepares a key for it (Torii, gossip and block batches).
        assert!(!AcceptedTransaction::has_single_ed25519_signature(&forged));
        assert!(AcceptedTransaction::parsed_single_ed25519_key(&forged).is_none());
        assert!(
            AcceptedTransaction::prepare_signed_metadata(&forged)
                .single_ed25519_key
                .decoded_key()
                .is_none()
        );
        let crypto = transaction_fixture_policy();
        let now = honest.creation_time();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let assert_witness_mismatch =
            |result: Result<(), AcceptTransactionFail>, path: &str| match result.expect_err(path) {
                AcceptTransactionFail::SignatureVerification(failure) => {
                    assert_eq!(
                        failure.code(),
                        SignatureRejectionCode::AuthorityWitnessMismatch,
                        "{path}"
                    );
                    assert_eq!(
                        failure.detail,
                        TransactionSignatureError::AuthorityWitnessMismatch.to_string(),
                        "{path}"
                    );
                }
                other => panic!("{path} returned an unrelated rejection: {other:?}"),
            };
        let validate = |tx: &SignedTransaction, path: &str| {
            let prepared = AcceptedTransaction::prepare_signed_metadata(tx);
            match path {
                "block signature receipt" => {
                    AcceptedTransaction::validate_with_now_and_signature_check(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                        SignatureCheck::Verified(VerifiedSignature::verify_for_test(&honest)),
                    )
                }
                "honoured block receipt" => {
                    AcceptedTransaction::validate_with_now_and_signature_check(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                        SignatureCheck::Verified(VerifiedSignature::claiming_for_test(tx)),
                    )
                }
                // The prepared-key path of `verify_signature_for_check`.
                "prepared verification" => {
                    AcceptedTransaction::validate_with_now_and_prepared_metadata(
                        Candidate::owned(tx, &prepared),
                        &network,
                        Duration::ZERO,
                        limits,
                        &crypto,
                        now,
                    )
                }
                "unprepared verification" => AcceptedTransaction::validate_with_now(
                    tx,
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    now,
                ),
                other => panic!("unknown signature path {other}"),
            }
        };
        for path in [
            "block signature receipt",
            "honoured block receipt",
            "prepared verification",
            "unprepared verification",
        ] {
            validate(&honest, path)
                .unwrap_or_else(|error| panic!("{path} refused the honest copy: {error:?}"));
            assert_witness_mismatch(validate(&forged, path), path);
        }
        // Every batch precheck runs the checks before step S first and leaves the forged copy
        // out of its batch, so no key of it is decoded.
        let gate = BatchGate {
            expected_network_id: &network,
            max_clock_drift: Duration::ZERO,
            limits,
            admission_policy: Some(&crypto),
            now,
        };
        let honest_prepared = AcceptedTransaction::prepare_signed_metadata(&honest);
        let honest_checked = gate
            .check(Candidate::owned(&honest, &honest_prepared))
            .expect("the honest copy joins a batch");
        assert!(
            honest_prepared
                .single_ed25519_key
                .get(&honest_checked)
                .is_some()
        );
        let forged_prepared = AcceptedTransaction::prepare_signed_metadata(&forged);
        assert!(
            gate.check(Candidate::owned(&forged, &forged_prepared))
                .is_none()
        );
        assert!(forged_prepared.single_ed25519_key.decoded_key().is_none());
        assert_witness_mismatch(
            AcceptedTransaction::pre_signature_checks(
                Candidate::bare(&forged),
                &network,
                Duration::ZERO,
                limits,
                &crypto,
                now,
            )
            .map(drop),
            "batch admission checks",
        );
        // Neither the honest receipt nor one step S would honour for the forged envelope can
        // pre-empt the substituted witness failure.
        let entrypoint = TransactionEntrypoint::External(forged.clone());
        for signature_prechecked in [
            None,
            Some(VerifiedSignature::verify_for_test(&honest)),
            Some(VerifiedSignature::claiming_for_test(&forged)),
        ] {
            assert_witness_mismatch(
                AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                    &entrypoint,
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    now,
                    signature_prechecked,
                )
                .map(drop),
                "borrowed entrypoint",
            );
        }
        // Step A comes after the binding: a policy that refuses Ed25519 still reports W4.
        let secp256k1_only =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::Secp256k1,
            ])
            .expect("policy");
        assert_witness_mismatch(
            AcceptedTransaction::validate_with_now(
                &forged,
                &network,
                Duration::ZERO,
                limits,
                &secp256k1_only,
                now,
            ),
            "algorithm admission",
        );
        // Torii decodes the envelope and takes its batch-precheck path.
        let decoded = DecodedVersionedSignedTransaction::decode_versioned_owned(
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&forged),
        )
        .expect("decoding does not check the binding");
        // Torii's batch runs the checks before step S first and leaves the envelope out of the
        // batch, with no key decoded.
        let at = AdmissionTime::fixed_for_test(now);
        assert!(
            decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, limits, &crypto, &at)
                .is_none()
        );
        assert!(decoded.prepared.single_ed25519_key.decoded_key().is_none());
        // Admitted at the batch's instant with no verdict, and with the receipt the honest copy
        // (the same payload, the victim's witness) earned at that instant: step W4 refuses it
        // first either way.
        let encoded = |tx: &SignedTransaction| {
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(tx)
        };
        let honest_decoded =
            DecodedVersionedSignedTransaction::decode_versioned(&encoded(&honest)).unwrap();
        let honest_verdict = verified_alone(Some(
            honest_decoded
                .single_ed25519_batch_parts(&network, Duration::ZERO, limits, &crypto, &at)
                .expect("the honest copy joins the batch"),
        ));
        assert!(honest_verdict.is_verified());
        assert_witness_mismatch(
            decoded
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    at,
                    Ed25519BatchVerdict::NotInBatch,
                )
                .map(drop),
            "Torii input outside the batch",
        );
        assert_witness_mismatch(
            DecodedVersionedSignedTransaction::decode_versioned(&encoded(&forged))
                .unwrap()
                .into_accepted_at(
                    &network,
                    Duration::ZERO,
                    limits,
                    &crypto,
                    at,
                    honest_verdict,
                )
                .map(drop),
            "Torii input with another envelope's receipt",
        );
    }
    #[test]
    fn genesis_transaction_with_a_forged_witness_is_refused_before_its_signature() {
        let now = Duration::from_secs(10_000);
        let (_handle, time_source) = TimeSource::new_mock(now);
        // A genesis key of this test's own keeps the work probe's counts to it.
        let genesis = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let genesis_account =
            iroha_data_model::account::AccountId::new(genesis.public_key().clone());
        let honest = TransactionBuilder::new_genesis_with_time_source(
            genesis_account.clone(),
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::DEBUG, "genesis intent".to_string())])
        .sign(genesis.private_key());
        AcceptedTransaction::validate_genesis_with_now(
            &honest,
            Duration::from_secs(1),
            &genesis_account,
            now,
        )
        .expect("the configured genesis key authenticates its transaction");
        let attacker = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let forged = crate::unit_test_support::forged_witness_transaction(&honest, &attacker);
        let watch = crate::tx::admission_work::Watch::new(&genesis_account);
        match AcceptedTransaction::validate_genesis_with_now(
            &forged,
            Duration::from_secs(1),
            &genesis_account,
            now,
        ) {
            Err(AcceptTransactionFail::SignatureVerification(failure)) => {
                assert_eq!(
                    failure.code(),
                    SignatureRejectionCode::AuthorityWitnessMismatch
                );
            }
            other => panic!("expected the witness mismatch, got {other:?}"),
        }
        // Core's step W4 refuses it: no signature is put to an equation, here or in the data
        // model's own verification.
        let work = watch.work();
        assert!(work.witness_walks > 0, "step W4 runs");
        assert_eq!(work.signature_checks, 0, "{work:?}");
    }
    #[test]
    fn decoded_versioned_signed_transaction_rejects_malformed_payloads() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "versioned-reject".into())])
        .sign(keypair.private_key());
        let mut versioned =
            <SignedTransaction as iroha_version::codec::EncodeVersioned>::encode_versioned(&signed);
        assert!(DecodedVersionedSignedTransaction::decode_versioned(&[]).is_err());
        let mut unsupported = versioned.clone();
        unsupported[0] = 0x7f;
        assert!(DecodedVersionedSignedTransaction::decode_versioned(&unsupported).is_err());
        versioned.push(0);
        assert!(DecodedVersionedSignedTransaction::decode_versioned(&versioned).is_err());
    }
    fn accepted_hash_carriers() -> [TransactionEntrypoint; 3] {
        let (authority, keypair) = gen_ed25519_account();
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "original carrier identity".into())]);
        builder.set_creation_time(Duration::from_millis(1_000));
        let signed = builder.sign(keypair.private_key());
        let salt = [0x59; 32];
        let deadline = 9;
        let commitment_hash =
            compute_sealed_transaction_commitment(&test_network_id(), &signed, salt, deadline);
        let commitment = SignedSealedTransactionCommitment::sign(
            SealedTransactionCommitmentPayload::new(
                test_network_id(),
                authority,
                commitment_hash,
                2,
                deadline,
                None,
            ),
            keypair.private_key(),
        );
        [
            TransactionEntrypoint::External(signed.clone()),
            TransactionEntrypoint::SealedCommitment(commitment),
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                commitment_hash,
                signed,
                salt,
            )),
        ]
    }

    #[test]
    fn accepted_and_checked_hashes_preserve_each_original_complete_carrier() {
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        for entrypoint in accepted_hash_carriers() {
            let expected = entrypoint.hash();
            let bytes = Arc::new(norito::encode_canonical(&entrypoint).unwrap());
            let borrowed =
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(&entrypoint));
            assert!(std::ptr::eq(borrowed.entrypoint(), &raw const entrypoint));
            assert_eq!(borrowed.hash_as_entrypoint(), expected);
            let admitted = AcceptedTransaction::accept_entrypoint_at_time(
                entrypoint.clone(),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                    iroha_crypto::Algorithm::Ed25519,
                    iroha_crypto::Algorithm::Secp256k1,
                ])
                .expect("explicit current admission fixture policy"),
                Duration::from_millis(1_000),
            )
            .expect("each original carrier passes its actual signature and network checks");
            assert_eq!(admitted.hash_as_entrypoint(), expected);
            assert_eq!(admitted.entrypoint(), &entrypoint);
            let cached = AcceptedTransaction::from_entrypoint_with_cached_entrypoint_bytes(
                admitted.into_entrypoint(),
                Arc::clone(&bytes),
                Some(expected),
            );
            assert_eq!(cached.hash_as_entrypoint(), expected);
            assert!(Arc::ptr_eq(&cached.entrypoint_bytes(), &bytes));
            let checked = cached
                .clone()
                .into_checked(&state.view())
                .expect("the blank ledger contains none of these original carriers");
            assert_eq!(checked.hash_as_entrypoint(), expected);
            assert!(Arc::ptr_eq(&checked.entrypoint_bytes(), &bytes));
            assert_eq!(checked.into_accepted().into_entrypoint(), entrypoint);
            assert_eq!(cached.entrypoint_bytes().as_slice(), bytes.as_slice());
            if let TransactionEntrypoint::SealedReveal(reveal) = &entrypoint {
                assert_ne!(expected, reveal.signed_transaction().hash_as_entrypoint());
                assert_eq!(
                    entrypoint.execution_call_hash(),
                    reveal.signed_transaction().hash_as_entrypoint()
                );
            }
        }
    }

    #[test]
    fn accepted_signed_metadata_requires_an_original_external_carrier() {
        for entrypoint in accepted_hash_carriers() {
            let accepted =
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entrypoint.clone()));
            let frame = accepted.entrypoint_bytes();
            let identity = accepted.hash_as_entrypoint();
            let prepared = accepted.prepared_metadata();
            let cache = accepted.stateless_cache_metadata();
            match &entrypoint {
                TransactionEntrypoint::External(signed) => {
                    let prepared = prepared.expect("the original External has signed metadata");
                    let cache = cache.expect("the original External has signed cache metadata");
                    for metadata in [&prepared, &cache] {
                        let identities = metadata.identities_for_test(signed);
                        assert_eq!(identities.signed_hash, signed.hash());
                        assert_eq!(identities.entrypoint_hash, signed.hash_as_entrypoint());
                        assert_eq!(
                            identities.stateless_cache_key,
                            StatelessValidationCacheKey::new(signed)
                        );
                        assert_eq!(identities.payload_hash, HashOf::new(signed.payload()));
                        assert_eq!(
                            metadata.encoded_len,
                            norito::encode_canonical(signed).unwrap().len()
                        );
                    }
                    assert!(Arc::ptr_eq(
                        prepared.entrypoint_bytes.as_ref().unwrap(),
                        &frame
                    ));
                    assert!(Arc::ptr_eq(
                        prepared.signed_bytes.as_ref().unwrap(),
                        &accepted.signed_bytes().unwrap()
                    ));
                    assert!(cache.entrypoint_bytes.is_none());
                    assert!(cache.signed_bytes.is_none());
                }
                TransactionEntrypoint::SealedCommitment(_)
                | TransactionEntrypoint::SealedReveal(_)
                | TransactionEntrypoint::AnonymousBallot(_) => {
                    assert!(
                        prepared.is_none(),
                        "sealed carrier metadata must not be labeled as an External signed frame"
                    );
                    assert!(cache.is_none());
                    assert!(accepted.signed_bytes.get().is_none());
                    assert!(accepted.payload_hash.get().is_none());
                    assert!(accepted.single_ed25519_key.get().is_none());
                    if let TransactionEntrypoint::SealedReveal(reveal) = &entrypoint {
                        assert_eq!(accepted.external(), Some(reveal.signed_transaction()));
                        assert_ne!(identity, reveal.signed_transaction().hash_as_entrypoint());
                    }
                }
            }
            assert_eq!(accepted.entrypoint(), &entrypoint);
            assert_eq!(accepted.hash_as_entrypoint(), identity);
            assert!(Arc::ptr_eq(&accepted.entrypoint_bytes(), &frame));
            assert_eq!(
                frame.as_slice(),
                norito::encode_canonical(&entrypoint).unwrap()
            );
        }
    }

    #[test]
    fn accepted_transaction_entrypoint_encoded_lengths_match_norito_frames() {
        let (authority, keypair) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "entrypoint-len".into())])
        .sign(keypair.private_key());
        let signed_expected_len = norito::encode_canonical(&signed)
            .expect("signed transaction encodes")
            .len();
        assert_eq!(
            AcceptedTransaction::framed_encoded_len(&signed),
            signed_expected_len
        );
        assert_eq!(
            AcceptedTransaction::new_unchecked(Cow::Owned(signed.clone())).encoded_len(),
            signed_expected_len
        );
        assert_eq!(
            AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
                TransactionEntrypoint::External(signed.clone())
            ))
            .encoded_len(),
            signed_expected_len
        );
        let salt = [0x46; 32];
        let deadline = 9;
        let commitment_hash =
            compute_sealed_transaction_commitment(&test_network_id(), &signed, salt, deadline);
        let commitment = SignedSealedTransactionCommitment::sign(
            SealedTransactionCommitmentPayload::new(
                test_network_id(),
                authority,
                commitment_hash,
                2,
                deadline,
                None,
            ),
            keypair.private_key(),
        );
        commitment
            .verify_signature()
            .expect("real commitment signature");
        let reveal = SealedTransactionReveal::new(commitment_hash, signed.clone(), salt);
        let cases = [
            (
                TransactionEntrypoint::SealedCommitment(commitment.clone()),
                AcceptedTransaction::bare_encoded_len(&commitment),
                AcceptedTransaction::framed_encoded_len(&commitment),
            ),
            (
                TransactionEntrypoint::SealedReveal(reveal.clone()),
                AcceptedTransaction::bare_encoded_len(&reveal),
                AcceptedTransaction::framed_encoded_len(&reveal),
            ),
        ];
        for (entrypoint, payload_len, accounted_len) in cases {
            let frame = norito::encode_canonical(&entrypoint).expect("sealed Network frame");
            assert_eq!(
                norito::decode_canonical::<TransactionEntrypoint>(&frame)
                    .expect("current sealed entrypoint roundtrip"),
                entrypoint,
            );
            assert_eq!(
                AcceptedTransaction::framed_encoded_len(&entrypoint),
                frame.len()
            );
            let view = norito::core::from_bytes_view(&frame).expect("sealed frame envelope");
            let (child_len, prefix_len) =
                norito::core::read_len_from_slice_with_flags(&view.as_bytes()[4..], view.flags())
                    .expect("sealed variant field length");
            assert_eq!(4 + prefix_len + child_len, view.as_bytes().len());
            assert_eq!(payload_len, child_len);
            let accepted =
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(&entrypoint));
            assert_eq!(accepted.encoded_len(), accounted_len);
            assert_eq!(accepted.hash_as_entrypoint(), entrypoint.hash());
            let authenticated = AcceptedTransaction::accept_entrypoint_at_time(
                entrypoint.clone(),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &transaction_fixture_policy(),
                signed.creation_time(),
            )
            .expect("the supported sealed source passes real stateless admission");
            assert_eq!(authenticated.encoded_len(), accounted_len);
            assert_eq!(authenticated.hash_as_entrypoint(), entrypoint.hash());
            assert_eq!(
                authenticated.validation_time(),
                Some(signed.creation_time())
            );
        }
    }
    #[test]
    fn malformed_witness_refusals_project_one_committed_reason() {
        // Two real step W3 refusals (review round 2, F6): envelopes whose witness keys break
        // different structural rules. The submitter's detail, which Torii returns
        // (`accept_transaction_metadata`), keeps each diagnostic; both carry one reject code,
        // and their committed execution rejections serialize to identical bytes, so no node
        // commits the text of the rule or decoder that failed.
        let (authority, keypair) = gen_ed25519_account();
        let network = test_network_id();
        let honest = TransactionBuilder::new(
            network,
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "malformed witness projection".into())])
        .sign(keypair.private_key());
        let short_ed25519 = "ed0101AA".to_owned();
        let uncompressed_prefix = format!("e70121{}{}", "04", "11".repeat(32));
        let [first, second] = [short_ed25519, uncompressed_prefix].map(|key_text| {
            let malformed = crate::unit_test_support::with_single_witness_text(&honest, &key_text);
            AcceptedTransaction::validate_with_now(
                &malformed,
                &network,
                Duration::ZERO,
                TransactionParameters::default(),
                &transaction_fixture_policy(),
                honest.creation_time(),
            )
            .expect_err("a malformed witness")
        });
        let detail = |fail: &AcceptTransactionFail| match fail {
            AcceptTransactionFail::SignatureVerification(failure) => {
                assert_eq!(failure.code(), SignatureRejectionCode::MalformedSignature);
                assert_eq!(
                    failure.committed_detail(),
                    MALFORMED_AUTHORITY_WITNESS_DETAIL
                );
                failure.detail.clone()
            }
            other => panic!("a W3 refusal is a signature refusal: {other:?}"),
        };
        let (first_detail, second_detail) = (detail(&first), detail(&second));
        assert_ne!(
            first_detail, second_detail,
            "the submitter sees each diagnostic"
        );
        let committed =
            |fail: AcceptTransactionFail| match execution_attempt_from_admission_failure(fail) {
                ExecutionAttemptError::Rejected(reason) => {
                    norito::to_bytes(&reason).expect("a rejection encodes")
                }
                ExecutionAttemptError::Deferred(_) => panic!("a W3 refusal is not deferred"),
            };
        assert_eq!(committed(first), committed(second));
        // Other refusals commit their reason text.
        let AcceptTransactionFail::SignatureVerification(mismatch) =
            AcceptedTransaction::signature_admission_failure(
                &honest,
                &TransactionSignatureError::AuthorityWitnessMismatch,
            )
        else {
            panic!("a W4 refusal is a signature refusal");
        };
        assert_eq!(
            mismatch.committed_detail(),
            TransactionSignatureError::AuthorityWitnessMismatch.to_string()
        );
    }
    #[test]
    fn sealed_reveal_refuses_a_forged_witness_before_any_signature() {
        // A sealed reveal admits its inner signed transaction through the common core. The
        // forgery input of `specs/account_id_commitment.md` section 4 inside a reveal is refused
        // at step W4, also when a block precheck attests its signature.
        let (victim_id, victim) = gen_ed25519_account();
        let honest = TransactionBuilder::new(
            test_network_id(),
            victim_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed victim intent".into())])
        .sign(victim.private_key());
        let attacker = checked_random_tx_keypair();
        let forged = crate::unit_test_support::forged_witness_transaction(&honest, &attacker);
        let network = test_network_id();
        let crypto = transaction_fixture_policy();
        let now = honest.creation_time();
        let reveal = |signed: &SignedTransaction| {
            let salt = [0x5a; 32];
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                compute_sealed_transaction_commitment(&network, signed, salt, 9),
                signed.clone(),
                salt,
            ))
        };
        let (honest_reveal, forged_reveal) = (reveal(&honest), reveal(&forged));
        let accept =
            |entrypoint: &TransactionEntrypoint,
             signature_prechecked: Option<crate::block::valid::VerifiedSignature>| {
                AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                    entrypoint,
                    &network,
                    Duration::ZERO,
                    TransactionParameters::default(),
                    &crypto,
                    now,
                    signature_prechecked,
                )
                .map(drop)
            };
        for signature_prechecked in [None, Some(VerifiedSignature::verify_for_test(&honest))] {
            accept(&honest_reveal, signature_prechecked).expect("the honest reveal is admitted");
            match accept(&forged_reveal, signature_prechecked) {
                Err(AcceptTransactionFail::SignatureVerification(failure)) => assert_eq!(
                    failure.code(),
                    SignatureRejectionCode::AuthorityWitnessMismatch,
                    "prechecked: {signature_prechecked:?}"
                ),
                other => panic!("prechecked {signature_prechecked:?}: {other:?}"),
            }
        }
    }
    /// A reveal whose enclosed transaction differs from the committed one in its witness alone
    /// (same payload, same signature) under the OLD commitment: the commitment covers the
    /// whole signed envelope, witness included, so the reveal does not authenticate against
    /// the pending record, and admission refuses the substituted witness at step W4 (review
    /// round 3A, A9).
    #[test]
    fn a_witness_substituted_reveal_under_the_old_commitment_is_refused() {
        let (victim_id, victim) = gen_ed25519_account();
        let network = test_network_id();
        let honest = TransactionBuilder::new(
            network,
            victim_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed witness substitution".into())])
        .sign(victim.private_key());
        let other = checked_random_tx_keypair();
        let substituted = crate::unit_test_support::with_single_witness_text(
            &honest,
            &other.public_key().to_string(),
        );
        assert_eq!(substituted.payload(), honest.payload());
        assert_eq!(substituted.signature(), honest.signature());
        let (salt, deadline) = ([0x5a; 32], 9);
        let commitment = compute_sealed_transaction_commitment(&network, &honest, salt, deadline);
        assert_ne!(
            compute_sealed_transaction_commitment(&network, &substituted, salt, deadline),
            commitment,
            "the commitment covers the witness"
        );
        let record = PendingSealedTransactionCommitment {
            payload: iroha_data_model::transaction::signed::SealedTransactionCommitmentPayload {
                network_id: network,
                authority: victim_id,
                commitment,
                reveal_after_height: 1,
                reveal_deadline_height: deadline,
                nonce: None,
            },
            commit_height: 1,
            commit_index: 0,
        };
        let honest_reveal = SealedTransactionReveal::new(commitment, honest, salt);
        let substituted_reveal = SealedTransactionReveal::new(commitment, substituted, salt);
        validate_sealed_reveal_authentication(&honest_reveal, &record, 2)
            .expect("the committed envelope authenticates");
        match validate_sealed_reveal_authentication(&substituted_reveal, &record, 2) {
            Err(ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(reason),
            ))) => {
                assert_eq!(
                    reason,
                    "sealed transaction reveal does not match commitment"
                );
            }
            other => panic!("a substituted witness authenticated: {other:?}"),
        }
        // Recomputing the commitment under an exhausted encode-work allowance is this node's
        // refusal: the honest reveal defers instead of panicking or being refused (B5).
        match under_an_encode_allowance(0, || {
            validate_sealed_reveal_authentication(&honest_reveal, &record, 2)
        }) {
            Err(ExecutionAttemptError::Deferred(cause)) => assert_eq!(
                cause.reason(),
                ivm::error::ExecutionDeferral::ActiveMemoryCapacity
            ),
            other => panic!("an exhausted allowance is this node's refusal: {other:?}"),
        }
        let now = honest_reveal.signed_transaction().creation_time();
        let entrypoint = TransactionEntrypoint::SealedReveal(substituted_reveal);
        for signature_prechecked in [
            None,
            Some(VerifiedSignature::verify_for_test(
                honest_reveal.signed_transaction(),
            )),
        ] {
            match AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                &entrypoint,
                &network,
                Duration::ZERO,
                TransactionParameters::default(),
                &transaction_fixture_policy(),
                now,
                signature_prechecked,
            ) {
                Err(AcceptTransactionFail::SignatureVerification(failure)) => assert_eq!(
                    failure.code(),
                    SignatureRejectionCode::AuthorityWitnessMismatch,
                    "prechecked: {signature_prechecked:?}"
                ),
                other => panic!("prechecked {signature_prechecked:?}: {other:?}"),
            }
        }
    }
    #[test]
    fn signed_encoded_len_matches_norito_for_optional_metadata_shapes() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("signed-len-tag").expect("name"),
            Json::from("cached"),
        );
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "signed-len".into())])
        .with_metadata(metadata);
        builder.set_nonce(NonZeroU32::new(7).expect("nonce"));
        builder.set_ttl(Duration::from_millis(5_000));
        let signed = builder.sign(keypair.private_key());
        let expected_len = norito::to_bytes(&signed)
            .expect("signed transaction encodes")
            .len();
        assert!(
            norito::SerializePayload::encoded_len_exact(&signed).is_some(),
            "representative signed transaction should have an exact encoded length"
        );
        assert_eq!(
            AcceptedTransaction::signed_encoded_len(&signed),
            expected_len
        );
        let prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
        assert_eq!(prepared.encoded_len, expected_len);
    }
    #[test]
    fn metadata_depth_local_refusal_defers_and_retries_the_same_preparation() {
        use norito::core::{DecodeLimits, DecodeLocalRefusalKind, with_decode_limits_scope};

        let (authority, keypair) = gen_ed25519_account();
        let mut metadata = Metadata::default();
        metadata.insert(
            "depth".parse().unwrap(),
            Json::from_str_norito("[[[1]]]").unwrap(),
        );
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "depth".into())])
        .with_metadata(metadata)
        .sign(keypair.private_key());
        let policy = transaction_fixture_policy();
        let validate = |prepared: Option<&PreparedTransactionMetadata>, limits| {
            AcceptedTransaction::validate_with_now_and_signature_check(
                prepared.map_or_else(
                    || Candidate::bare(&signed),
                    |owner| Candidate::owned(&signed, owner),
                ),
                &test_network_id(),
                Duration::ZERO,
                limits,
                &policy,
                signed.creation_time(),
                SignatureCheck::Verify,
            )
        };
        let limits = TransactionParameters::default();
        for (bytes, depth) in [(0, usize::MAX), (usize::MAX, 2)] {
            let budget = DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, depth);
            let prepared = with_decode_limits_scope(budget, || {
                AcceptedTransaction::prepare_signed_metadata(&signed)
            });
            for owner in [None, Some(&prepared)] {
                let fail =
                    with_decode_limits_scope(budget, || validate(owner, limits)).unwrap_err();
                let original = fail.local_refusal().expect("local parser refusal").clone();
                assert_eq!(original.kind(), DecodeLocalRefusalKind::EnclosingLimit);
                let ExecutionAttemptError::Deferred(deferred) =
                    execution_attempt_from_admission_failure(fail)
                else {
                    panic!("a local parser refusal cannot reject a transaction")
                };
                assert_eq!(deferred.decode_refusal(), Some(&original));
                assert!(prepared.metadata_depths.get().is_none());
                validate(owner, limits).expect("retry with the same metadata");
                if owner.is_some() {
                    let cold = AcceptedTransaction::prepare_signed_metadata(&signed);
                    assert!(prepared.metadata_depths.get().is_some());
                    assert!(cold.metadata_depths.get().is_none());
                    prepared.assert_same_derivation(&cold, &signed);
                    assert!(cold.metadata_depths.get().is_none());
                    cold.depths_of(&signed).expect("independent cold read");
                    prepared.assert_same_derivation(&cold, &signed);
                    with_decode_limits_scope(budget, || validate(owner, limits))
                        .expect("a completed depth is reusable");
                }
                let strict = TransactionParameters {
                    max_metadata_depth: core::num::NonZeroU16::new(3).unwrap(),
                    ..limits
                };
                let failure = validate(owner, strict).unwrap_err();
                assert!(matches!(
                    execution_attempt_from_admission_failure(failure),
                    ExecutionAttemptError::Rejected(TransactionRejectionReason::LimitCheck(error))
                        if error.reason == "Metadata `depth` nesting depth 4 exceeds limit 3"
                ));
            }
        }
    }
    // A real inherited refusal is exercised above. The JSON allocator has no
    // failure switch in Core, so exercise both of its reports at the parser boundary.
    #[test]
    fn metadata_depth_preserves_the_parsers_allocation_report() {
        use norito::json::Error;
        for (error, demand) in [
            (Error::AllocationFailed, 0),
            (
                Error::from_decode_resource(norito::Error::AllocationFailed { bytes: 137 }),
                137,
            ),
        ] {
            let refused = read_transaction_metadata::<()>(
                || Err(error.into_core_error()),
                |_| panic!("allocation cannot decide a metadata verdict"),
            )
            .unwrap_err();
            let original = refused.into_execution_deferred().unwrap();
            assert_eq!(
                original.decode_refusal().unwrap().allocation_bytes(),
                Some(demand)
            );
        }
    }
    #[test]
    fn metadata_depth_refusal_precedes_the_malformed_integer_verdict() {
        let (authority, keypair) = gen_ed25519_account();
        for key in ["expires_at_height", "tx_sequence"] {
            let mut metadata = Metadata::default();
            metadata.insert(
                key.parse().unwrap(),
                Json::from_str_norito("[[[1]]]").unwrap(),
            );
            let signed = TransactionBuilder::new(
                test_network_id(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "typed depth".into())])
            .with_metadata(metadata)
            .sign(keypair.private_key());
            let validate = || {
                AcceptedTransaction::validate_with_now(
                    &signed,
                    &test_network_id(),
                    Duration::ZERO,
                    TransactionParameters::default(),
                    &transaction_fixture_policy(),
                    signed.creation_time(),
                )
            };
            let budget =
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 2);
            let fail = norito::with_decode_limits_scope(budget, validate).unwrap_err();
            assert!(fail.local_refusal().is_some(), "{fail:?}");
            assert!(matches!(
                validate(),
                Err(AcceptTransactionFail::TransactionLimit(error))
                    if error.reason.starts_with(&format!(
                        "Transaction metadata `{key}` must be an unsigned integer:"
                    ))
            ));
        }
    }
    #[test]
    fn prepared_metadata_depth_matches_direct_depth_check() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("depth").expect("name"),
            Json::from_str_norito("[[[1]]]").expect("valid nested json"),
        );
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "prepared-depth".into())])
        .with_metadata(metadata)
        .sign(keypair.private_key());
        let prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
        let checked = AcceptedTransaction::pre_signature_checks(
            Candidate::owned(&signed, &prepared),
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            signed.creation_time(),
        )
        .expect("the fixture passes its checks before step S");
        let bare = AcceptedTransaction::pre_signature_checks(
            Candidate::bare(&signed),
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            signed.creation_time(),
        )
        .unwrap();
        ensure_metadata_depth_with_prepared(&checked, 4)
            .expect("prepared metadata depth should accept equal max depth");
        assert_eq!(
            ensure_metadata_depth_with_prepared(&checked, 3)
                .expect_err("prepared metadata depth should reject too deep metadata"),
            ensure_metadata_depth_with_prepared(&bare, 3)
                .expect_err("direct metadata depth should reject too deep metadata")
        );
    }
    #[test]
    fn gossip_signed_metadata_matches_canonical_preparation() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "gossip-metadata".into())])
        .sign(keypair.private_key());
        let entrypoint = TransactionEntrypoint::External(signed.clone());
        let entrypoint_bytes =
            norito::encode_canonical(&entrypoint).expect("entrypoint transaction encodes");
        let expected = AcceptedTransaction::prepare_signed_metadata(&signed);
        let actual = AcceptedTransaction::prepare_gossip_signed_metadata(
            &signed,
            Arc::new(entrypoint_bytes.clone()),
        );
        // Both are framing only; their identities, derived later, agree.
        assert!(actual.derived_identities().is_none() && expected.derived_identities().is_none());
        assert_eq!(
            actual.identities_for_test(&signed),
            expected.identities_for_test(&signed)
        );
        assert_eq!(actual.encoded_len, expected.encoded_len);
        assert!(actual.signed_bytes.is_none());
        assert_eq!(
            actual
                .entrypoint_bytes
                .as_ref()
                .expect("gossip metadata keeps canonical entrypoint bytes")
                .as_slice(),
            entrypoint_bytes.as_slice()
        );
        // Neither preparation decodes the key (`PreparedEd25519Key`).
        assert!(actual.single_ed25519_key.decoded_key().is_none());
        assert!(expected.single_ed25519_key.decoded_key().is_none());
    }
    #[test]
    fn signed_length_from_entrypoint_frame_checks_owner_tag_and_bounds() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "external frame length".into())])
        .sign(keypair.private_key());
        let signed_frame = norito::encode_canonical(&signed).expect("signed frame");
        let frame = norito::encode_canonical(&TransactionEntrypoint::External(signed.clone()))
            .expect("external entrypoint frame");
        let length = AcceptedTransaction::signed_encoded_len_from_external_entrypoint_frame;
        assert_eq!(
            length(&frame).expect("exact external frame length"),
            signed_frame.len()
        );
        assert!(matches!(
            length(&signed_frame),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(length(&frame[..norito::core::Header::SIZE - 1]).is_err());
        assert!(length(&frame[..frame.len() - 1]).is_err());
        let view = norito::core::from_bytes_view(&frame).expect("valid external frame envelope");
        let payload = view.as_bytes();
        let truncated_child = norito::core::frame_bare_with_header_flags::<TransactionEntrypoint>(
            &payload[..payload.len() - 1],
            view.flags(),
        )
        .expect("frame truncated child with valid current-owner envelope and checksum");
        norito::core::from_bytes_view(&truncated_child)
            .expect("truncated child still has a valid frame envelope");
        assert!(matches!(
            length(&truncated_child),
            Err(norito::Error::LengthMismatch)
        ));
        let salt = [0x47; 32];
        let commitment_hash =
            compute_sealed_transaction_commitment(&test_network_id(), &signed, salt, 9);
        let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            commitment_hash,
            signed,
            salt,
        ));
        let reveal_frame = norito::encode_canonical(&reveal).expect("current non-external frame");
        assert!(matches!(
            length(&reveal_frame),
            Err(norito::Error::Message(message))
                if message == "gossip entrypoint frame does not contain an external signed transaction"
        ));
    }
    #[test]
    fn retired_time_entrypoint_frame_is_rejected_before_identity_or_admission() {
        // Negative bytes only: internal invocations have no Network ingress type.
        #[derive(norito::Encode, norito::NoritoSchema)]
        #[norito_schema(name = "iroha_data_model::trigger::time::TimeTriggerEntrypoint")]
        struct RetiredTimeEntrypoint {
            id: TriggerId,
            instructions: ExecutionStep,
            authority: AccountId,
        }
        #[derive(norito::Encode, norito::NoritoSchema)]
        #[norito_schema(
            name = "iroha_data_model::transaction::signed::model::TransactionEntrypoint"
        )]
        enum RetiredNetworkTime {
            #[codec(index = 3)]
            Time(RetiredTimeEntrypoint),
        }
        let (authority, _) = gen_account_in("retired-time-network-frame");
        let frame = norito::encode_canonical(&RetiredNetworkTime::Time(RetiredTimeEntrypoint {
            id: "retired-time-network-frame".parse().expect("trigger id"),
            instructions: ExecutionStep(ConstVec::from(Vec::<InstructionBox>::new())),
            authority,
        }))
        .expect("encode retired fixture bytes");
        norito::core::from_bytes_view(&frame).expect("valid envelope and current owner identity");
        assert!(norito::decode_canonical::<TransactionEntrypoint>(&frame).is_err());
        assert!(entrypoint_hash_from_framed_bytes(&frame).is_err());
        assert!(matches!(
            AcceptedTransaction::signed_encoded_len_from_external_entrypoint_frame(&frame),
            Err(norito::Error::Message(message))
                if message == "gossip entrypoint frame does not contain an external signed transaction"
        ));
    }
    #[test]
    fn signed_encoded_len_for_limit_uses_cached_canonical_bytes() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "signed-len-cache".into())])
        .sign(keypair.private_key());
        let signed_bytes = Arc::new(norito::to_bytes(&signed).expect("signed transaction encodes"));
        let mut prepared = AcceptedTransaction::prepare_signed_metadata(&signed);
        prepared.encoded_len = usize::MAX;
        prepared.signed_bytes = Some(Arc::clone(&signed_bytes));
        assert_eq!(
            AcceptedTransaction::signed_encoded_len_for_limit_with_prepared(
                &signed,
                Some(&prepared)
            ),
            Ok(signed_bytes.len())
        );
    }
    /// Step L's failed count defers only for this node's own refusal: a refused allocation, or
    /// a refusal inside a live encode-work scope. A source refusal, and a codec error outside
    /// any scope, are the envelope's own and refuse it at step L on every node (review round
    /// 3A, A6).
    #[test]
    fn a_failed_length_count_defers_only_for_local_refusals() {
        let local = |deferral| AcceptTransactionFail::LengthUnmeasured(deferral);
        let completed = |fail: AcceptTransactionFail| {
            matches!(fail, AcceptTransactionFail::TransactionLimit(_))
                && fail.into_execution_deferred().is_err()
        };
        let allocation = norito::Error::AllocationFailed { bytes: 64 };
        assert_eq!(
            AcceptedTransaction::length_unmeasured(&allocation),
            local(ivm::error::ExecutionDeferral::AllocationUnavailable)
        );
        let source = norito::Error::NonCanonicalEncoding;
        let other = norito::Error::LengthMismatch;
        assert!(completed(AcceptedTransaction::length_unmeasured(&source)));
        assert!(completed(AcceptedTransaction::length_unmeasured(&other)));
        let scope = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: usize::MAX,
            max_depth: usize::MAX,
        };
        let mut inside = None;
        let _ = norito::core::with_bounded_encode_work(scope, || {
            inside = Some((
                AcceptedTransaction::length_unmeasured(&other),
                AcceptedTransaction::length_unmeasured(&source),
                AcceptedTransaction::length_unmeasured(&allocation),
            ));
            Ok(())
        });
        let (other, source, allocation) = inside.expect("the scope ran");
        assert_eq!(
            other,
            local(ivm::error::ExecutionDeferral::ActiveMemoryCapacity)
        );
        assert!(completed(source), "a source refusal is the envelope's own");
        assert_eq!(
            allocation,
            local(ivm::error::ExecutionDeferral::AllocationUnavailable)
        );
    }
    /// Step L on an unprepared envelope counts its canonical length; an active Norito
    /// encode-work budget that refuses the count is this node's local refusal, which defers
    /// (review round 2, F7), on every path that counts: ordinary admission, the route helper
    /// `check_before_signature` and the generic carrier's source signature.
    #[test]
    fn an_exhausted_encode_budget_defers_step_l_instead_of_panicking() {
        let (authority, keypair) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "encode budget".into())])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let exhausted = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: usize::MAX,
        };
        let at = AdmissionTime::fixed_for_test(signed.creation_time());
        let mut refusals = None;
        let _ = norito::core::with_bounded_encode_work(exhausted, || {
            refusals = Some((
                AcceptedTransaction::ensure_admission_limits(&signed, &limits, None),
                AcceptedTransaction::check_before_signature(
                    &signed,
                    &test_network_id(),
                    Duration::ZERO,
                    limits,
                    &transaction_fixture_policy(),
                    &at,
                ),
            ));
            Ok(())
        });
        let (refusal, route) = refusals.expect("the counts ran");
        let refusal = refusal.expect_err("the budget refuses the count");
        assert_eq!(
            refusal,
            AcceptTransactionFail::LengthUnmeasured(
                ivm::error::ExecutionDeferral::ActiveMemoryCapacity
            )
        );
        assert_eq!(
            route,
            Err(AcceptTransactionFail::LengthUnmeasured(
                ivm::error::ExecutionDeferral::ActiveMemoryCapacity
            )),
            "the route helper defers alike"
        );
        assert!(matches!(
            execution_attempt_from_admission_failure(refusal),
            ExecutionAttemptError::Deferred(_)
        ));
        // Outside a bounded scope the same count completes and L passes.
        AcceptedTransaction::ensure_admission_limits(&signed, &limits, None)
            .expect("an in-limit envelope");
    }
    /// Run `check` inside a Norito encode-work scope that allows `operations` codec
    /// operations, as Core's metered block preparation does, and return its result.
    fn under_an_encode_allowance<T>(operations: usize, check: impl FnOnce() -> T) -> T {
        let allowance = norito::core::EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: operations,
            max_depth: usize::MAX,
        };
        let mut outcome = None;
        let _ = norito::core::with_bounded_encode_work(allowance, || {
            outcome = Some(check());
            Ok(())
        });
        outcome.expect("the check ran inside the scope")
    }
    /// The allowance B5 is about: one that lasts through step L's count and runs out while
    /// step S hashes the signed message. The checks defer there as they do at L, where the
    /// hash panicked before; every smaller allowance defers too, and none is a verdict
    /// (`specs/account_id_commitment.md` section 9.4, B5). The checks run as block validation
    /// runs them under its metered scope, without building the accepted transaction.
    #[test]
    fn an_allowance_that_runs_out_at_step_s_defers_admission() {
        let (authority, keypair) = gen_ed25519_account();
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "step s allowance".into())])
        .sign(keypair.private_key());
        let limits = TransactionParameters::default();
        let policy = transaction_fixture_policy();
        let mut at_s = Vec::new();
        let mut operations = 0;
        loop {
            let outcome = under_an_encode_allowance(operations, || {
                AcceptedTransaction::validate_with_now(
                    &signed,
                    &test_network_id(),
                    Duration::ZERO,
                    limits,
                    &policy,
                    signed.creation_time(),
                )
            });
            match outcome {
                Ok(()) => break,
                Err(AcceptTransactionFail::MessageUnencoded(deferral)) => {
                    assert_eq!(
                        deferral,
                        ivm::error::ExecutionDeferral::ActiveMemoryCapacity
                    );
                    at_s.push(operations);
                }
                Err(failure) => assert!(
                    failure.into_execution_deferred().is_ok(),
                    "an allowance of {operations} operations is this node's refusal"
                ),
            }
            operations += 1;
            assert!(
                operations < 1 << 20,
                "a finite allowance admits the transaction"
            );
        }
        assert!(
            !at_s.is_empty(),
            "an allowance below {operations} operations lasts through L and runs out at S"
        );
    }
    #[test]
    fn fraud_policy_allows_when_disabled() {
        let cfg = iroha_config::parameters::actual::FraudMonitoring::default();
        let metadata = Metadata::default();
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        assert!(super::enforce_fraud_policy(&cfg, &metadata, None, &assignment).is_ok());
    }
    #[test]
    fn fraud_policy_rejects_missing_assessment() {
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::High),
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let metadata = iroha_model_base::metadata::Metadata::default();
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let result = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
            .map_err(crate::execution_attempt::expect_completed_rejection);
        assert!(matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(_)
            ))
        ));
    }
    #[test]
    fn accept_with_time_source_uses_mock_clock() {
        let (authority, keypair) = gen_ed25519_account();
        let (handle, time_source) = TimeSource::new_mock(Duration::from_secs(5));
        let mut builder = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority.clone(),
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "ttl ok".to_owned())])
        .with_metadata(Metadata::default());
        builder.set_ttl(Duration::from_secs(10));
        let signed = builder.sign(keypair.private_key());
        let default_limits = TransactionParameters::default();
        let tx_limits = TransactionParameters::with_max_signatures(
            nonzero!(1_u64),
            nonzero!(16_u64),
            nonzero!(2048_u64),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        let crypto_cfg = transaction_fixture_policy();
        handle.advance(Duration::from_secs(1));
        let accepted = AcceptedTransaction::accept_with_time_source(
            signed.clone(),
            &test_network_id(),
            Duration::from_secs(0),
            tx_limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("transaction should be accepted with mock clock");
        assert_eq!(accepted.validation_time(), Some(Duration::from_secs(6)));
        handle.set(Duration::from_secs(15));
        let accepted = AcceptedTransaction::accept_with_time_source(
            signed.clone(),
            &test_network_id(),
            Duration::ZERO,
            tx_limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("the exact signed TTL boundary remains valid");
        assert_eq!(accepted.validation_time(), Some(Duration::from_secs(15)));
        handle.advance(Duration::from_millis(1));
        let err = AcceptedTransaction::accept_with_time_source(
            signed.clone(),
            &test_network_id(),
            Duration::ZERO,
            tx_limits,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("one millisecond past the signed TTL must expire");
        assert_eq!(
            err,
            AcceptTransactionFail::TransactionExpired {
                expires_at_ms: 15_000,
                now_ms: 15_001,
            }
        );
        let err = AcceptedTransaction::accept(
            signed,
            &test_network_id(),
            Duration::from_secs(0),
            tx_limits,
            &crypto_cfg,
        )
        .expect_err("network admission clock should see TTL expired relative to mock timestamp");
        assert!(matches!(
            err,
            AcceptTransactionFail::TransactionExpired { .. }
        ));
    }
    #[test]
    fn stateless_admission_rejects_missing_signature_bound_ttl() {
        let (authority, keypair) = gen_account_in("wonderland");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "required ttl".to_owned())])
        .sign(keypair.private_key());
        let encoded = norito::json::to_json(&signed).expect("serialize transaction");
        let ttl_field = format!(
            "\"time_to_live_ms\":{}",
            iroha_data_model::transaction::DEFAULT_TRANSACTION_TIME_TO_LIVE.as_millis()
        );
        assert!(
            encoded.contains(&ttl_field),
            "fixture must carry the builder's signature-bound TTL: {encoded}"
        );
        let malformed_json = encoded.replacen(&ttl_field, "\"time_to_live_ms\":null", 1);
        let malformed: SignedTransaction =
            norito::json::from_str(&malformed_json).expect("decode malformed wire fixture");
        let error = AcceptedTransaction::validate_with_now(
            &malformed,
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            malformed.creation_time(),
        )
        .expect_err("missing TTL must never be stateless-valid");
        match error {
            AcceptTransactionFail::TransactionLimit(limit) => assert!(
                limit.reason.contains("time_to_live_ms") && limit.reason.contains("required"),
                "unexpected missing-TTL reason: {limit:?}"
            ),
            other => panic!("expected TransactionLimit for missing TTL, got {other:?}"),
        }
    }
    #[test]
    fn stateless_admission_enforces_governed_maximum_ttl() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "bounded ttl".to_owned())]);
        builder.set_ttl(Duration::from_millis(5_001));
        let signed = builder.sign(keypair.private_key());
        let limits = TransactionParameters::default().with_max_time_to_live_ms(nonzero!(5_000_u64));
        let error = AcceptedTransaction::validate_with_now(
            &signed,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &transaction_fixture_policy(),
            signed.creation_time(),
        )
        .expect_err("TTL above the governed maximum must be rejected");
        match error {
            AcceptTransactionFail::TransactionLimit(limit) => assert!(
                limit.reason.contains("5001") && limit.reason.contains("5000"),
                "unexpected maximum-TTL reason: {limit:?}"
            ),
            other => panic!("expected TransactionLimit for excessive TTL, got {other:?}"),
        }
    }
    #[test]
    fn bare_transfer_receipt_binds_the_full_envelope_and_respects_metering() {
        let (authority, keypair) = gen_ed25519_account();
        let (recipient, _) = gen_ed25519_account();
        let definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let network = test_network_id();
        let builder = TransactionBuilder::new(
            network,
            authority.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Transfer::asset_quantity(
            AssetId::new(definition, authority),
            1_u32,
            recipient,
        )]);
        let valid = builder.clone().sign(keypair.private_key());
        let now = valid.creation_time();
        let limits = TransactionParameters::default();
        let policy = transaction_fixture_policy();
        let checked = AcceptedTransaction::pre_signature_checks(
            Candidate::bare(&valid),
            &network,
            Duration::ZERO,
            limits,
            &policy,
            now,
        )
        .unwrap();
        let receipt = VerifiedSignature::verify_for_test(&valid);
        let bytes = norito::codec::encode_adaptive(&valid);
        let mut scratch = [0; 2048];
        assert_eq!(
            checked.staged_receipt_envelope(&mut scratch),
            Some(receipt.envelope())
        );
        assert_eq!(&scratch[..bytes.len()], bytes.as_slice());
        assert_eq!(
            checked.staged_receipt_envelope(&mut scratch[..bytes.len() - 1]),
            None
        );
        norito::with_decode_limits_scope(norito::canonical_decode_limits(bytes.len()), || {
            assert_eq!(checked.staged_receipt_envelope(&mut scratch), None);
        });
        let verify = || {
            AcceptedTransaction::verify_signature_for_check(
                &checked,
                SignatureCheck::Verified(receipt),
            )
        };
        let refused = under_an_encode_allowance(0, verify).unwrap_err();
        assert_eq!(
            refused.into_execution_deferred().unwrap().reason(),
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity
        );

        let mut changed = valid.clone();
        changed.set_signature(TransactionSignature(checked_signature_of(
            checked_random_tx_keypair().private_key(),
            changed.payload(),
        )));
        assert_eq!(valid.hash(), changed.hash());
        let watch = admission_work::Watch::new(valid.authority());
        verify().unwrap();
        assert_eq!(watch.work().signature_checks, 0);
        let rejected = AcceptedTransaction::validate_with_now_and_signature_check(
            Candidate::bare(&changed),
            &network,
            Duration::ZERO,
            limits,
            &policy,
            now,
            SignatureCheck::Verified(receipt),
        );
        assert!(matches!(
            rejected,
            Err(AcceptTransactionFail::SignatureVerification(_))
        ));
        assert_eq!(watch.work().signature_checks, 1);
        drop(watch);

        // The fixed scratch size is not an admission limit. A matching receipt
        // still skips signature work when its envelope requires streaming.
        let mut metadata = Metadata::default();
        metadata.insert("memo".parse().unwrap(), Json::new("x".repeat(3072)));
        let large = builder.with_metadata(metadata).sign(keypair.private_key());
        assert!(norito::codec::encode_adaptive(&large).len() > scratch.len());
        let checked = AcceptedTransaction::pre_signature_checks(
            Candidate::bare(&large),
            &network,
            Duration::ZERO,
            limits,
            &policy,
            large.creation_time(),
        )
        .unwrap();
        assert_eq!(checked.staged_receipt_envelope(&mut scratch), None);
        let receipt = VerifiedSignature::verify_for_test(&large);
        let watch = admission_work::Watch::new(large.authority());
        AcceptedTransaction::verify_signature_for_check(
            &checked,
            SignatureCheck::Verified(receipt),
        )
        .unwrap();
        assert_eq!(watch.work().signature_checks, 0);
    }
    #[test]
    fn prepared_admission_rejects_a_receipt_for_another_signature() {
        let (authority, keypair) = gen_ed25519_account();
        let impostor = checked_random_tx_keypair();
        let valid = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "prechecked".into())])
        .sign(keypair.private_key());
        let mut changed = valid.clone();
        changed.set_signature(TransactionSignature(checked_signature_of(
            impostor.private_key(),
            changed.payload(),
        )));
        let policy = transaction_fixture_policy();
        let network = test_network_id();
        let limits = TransactionParameters::default();
        let now = valid.creation_time();
        let prepared = AcceptedTransaction::prepare_signed_metadata(&changed);
        let ordinary = AcceptedTransaction::validate_with_now_and_prepared_metadata(
            Candidate::owned(&changed, &prepared),
            &network,
            Duration::ZERO,
            limits,
            &policy,
            now,
        );
        assert!(matches!(
            ordinary,
            Err(AcceptTransactionFail::SignatureVerification(_))
        ));
        let receipt = VerifiedSignature::verify_for_test(&valid);
        let check = |tx, metadata| {
            AcceptedTransaction::validate_with_now_and_signature_check(
                Candidate::owned(tx, metadata),
                &network,
                Duration::ZERO,
                limits,
                &policy,
                now,
                SignatureCheck::Verified(receipt),
            )
        };
        let mut different = TransactionBuilder::new(
            network,
            valid.authority().clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "different message".into())]);
        different.set_creation_time(now);
        let mut different = different.sign(keypair.private_key());
        different.set_signature(valid.signature().clone());
        let valid_metadata = AcceptedTransaction::prepare_signed_metadata(&valid);
        let different_metadata = AcceptedTransaction::prepare_signed_metadata(&different);
        let watch = admission_work::Watch::new(valid.authority());
        check(&valid, &valid_metadata).unwrap();
        assert_eq!(watch.work().signature_checks, 0);
        assert_eq!(check(&changed, &prepared), ordinary);
        assert!(matches!(
            check(&different, &different_metadata),
            Err(AcceptTransactionFail::SignatureVerification(_))
        ));
        assert_eq!(watch.work().signature_checks, 2);

        // Bare Network admission has to establish its own envelope at S.
        let checked = AcceptedTransaction::pre_signature_checks(
            Candidate::bare(&valid),
            &network,
            Duration::ZERO,
            limits,
            &policy,
            now,
        )
        .unwrap();
        let refused = under_an_encode_allowance(0, || {
            AcceptedTransaction::verify_signature_for_check(
                &checked,
                SignatureCheck::Verified(receipt),
            )
        })
        .unwrap_err();
        assert_eq!(
            refused.into_execution_deferred().unwrap().reason(),
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity
        );
        AcceptedTransaction::verify_signature_for_check(
            &checked,
            SignatureCheck::Verified(receipt),
        )
        .unwrap();
        assert_eq!(watch.work().signature_checks, 2);
    }
    #[test]
    fn borrowed_entrypoint_rejects_a_receipt_for_another_signature() {
        let (authority, keypair) = gen_ed25519_account();
        let (impostor_id, impostor) = gen_ed25519_account();
        let build = |signer_id: &AccountId, signer: &KeyPair| {
            let mut builder = TransactionBuilder::new(
                test_network_id(),
                signer_id.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "precheck".to_owned())]);
            // Both signatures must reach admission at the same explicit fixture time.
            builder.set_creation_time(Duration::from_millis(1_000));
            builder.sign(signer.private_key())
        };
        let genuine = TransactionEntrypoint::External(build(&authority, &keypair));
        // The authority's own witness with the impostor's signature: only the signature fails.
        let forged = {
            let mut signed = build(&authority, &keypair);
            signed.set_signature(TransactionSignature(checked_signature_of(
                impostor.private_key(),
                signed.payload(),
            )));
            TransactionEntrypoint::External(signed)
        };
        // Re-attributed without re-signing: the impostor's witness does not bind the authority.
        let reattributed = TransactionEntrypoint::External(
            build(&impostor_id, &impostor).with_authority(authority.clone()),
        );
        let admission_policy = transaction_fixture_policy();
        let accept = |entrypoint: &TransactionEntrypoint,
                      prechecked: Option<VerifiedSignature>,
                      now: Duration| {
            AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                entrypoint,
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &admission_policy,
                now,
                prechecked,
            )
            .map(|_| ())
        };
        let TransactionEntrypoint::External(signed) = &genuine else {
            unreachable!()
        };
        let now = signed.creation_time();
        let receipt = Some(VerifiedSignature::verify_for_test(signed));
        assert!(accept(&genuine, None, now).is_ok());
        assert!(accept(&genuine, receipt, now).is_ok());
        let unverified = accept(&forged, None, now);
        assert!(
            matches!(
                unverified,
                Err(AcceptTransactionFail::SignatureVerification(_))
            ),
            "a forged signature must fail verification: {unverified:?}"
        );
        let prechecked = accept(&forged, receipt, now);
        assert_eq!(
            prechecked, unverified,
            "only the verified envelope may skip step S"
        );
        for prechecked in [None, receipt] {
            assert!(
                matches!(
                    accept(&reattributed, prechecked, now),
                    Err(AcceptTransactionFail::SignatureVerification(failure))
                        if failure.code() == SignatureRejectionCode::AuthorityWitnessMismatch
                ),
                "steps W1 to W4 run before an attested precheck is honoured"
            );
        }
        let expired =
            now + signed.time_to_live().expect("builder binds a TTL") + Duration::from_millis(1);
        assert!(matches!(
            accept(&genuine, receipt, expired),
            Err(AcceptTransactionFail::TransactionExpired { .. })
        ));
    }
    #[test]
    #[allow(clippy::too_many_lines)]
    fn time_sensitive_instruction_detects_governance_and_non_sensitive() {
        let (authority, _keypair) = gen_account_in("wonderland");
        let (counterparty, _keypair) = gen_account_in("wonderland");
        let parliament_attempt =
            iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1 {
                proposal: iroha_data_model::governance::types::ProposalKind::DeployContract(
                    iroha_data_model::governance::types::DeployContractProposal {
                        proposal_operator: authority.clone(),
                        contract_address: ContractAddress::derive(
                            &test_network_id(),
                            &authority,
                            1,
                            DataSpaceId::UNIVERSAL,
                        )
                        .expect("contract address"),
                        code_hash: iroha_data_model::governance::types::ContractCodeHash::new(
                            [1; 32],
                        ),
                        abi_hash: iroha_data_model::governance::types::ContractAbiHash::new(
                            [2; 32],
                        ),
                        abi_version: 1.into(),
                        manifest_provenance: None,
                    },
                ),
                attempt_sequence: 0,
            };
        let parliament_attempt_box = InstructionBox::from(parliament_attempt);
        assert!(super::is_time_sensitive_instruction(
            &parliament_attempt_box
        ));
        let standalone_ballot = iroha_data_model::isi::governance::CastPlainBallot {
            referendum_id: "standalone-ref-1".into(),
            owner: authority.clone(),
            amount: 1_u64.into(),
            duration_blocks: 1,
            direction: 0,
        };
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            standalone_ballot
        )));
        let agreement_id: iroha_data_model::repo::RepoAgreementId =
            "repo-1".parse().expect("repo id");
        let cash_leg = iroha_data_model::repo::RepoCashLeg {
            asset_definition_id: iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "usd".parse().unwrap(),
            ),
            quantity: 1u32.into(),
        };
        let collateral_leg = iroha_data_model::repo::RepoCollateralLeg::new(
            iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                DomainId::try_new("wonderland", "universal").unwrap(),
                "bond".parse().unwrap(),
            ),
            1u32,
        );
        let governance = iroha_data_model::repo::RepoGovernance::new(100, 3600, false);
        let repo = iroha_data_model::isi::repo::RepoIsi::new(
            agreement_id.clone(),
            counterparty.clone(),
            authority.clone(),
            None,
            cash_leg.clone(),
            collateral_leg.clone(),
            250,
            1_700_000_000_000,
            governance,
        );
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            repo
        )));
        let reverse = iroha_data_model::isi::repo::ReverseRepoIsi::new(agreement_id.clone());
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            reverse
        )));
        let margin_call = iroha_data_model::isi::repo::RepoMarginCallIsi::new(agreement_id.clone());
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            margin_call
        )));
        // Every bond-kernel instruction is gated by committed block time.
        let bond = collateral_leg.asset_definition_id.clone();
        for instruction in [
            InstructionBox::from(iroha_data_model::isi::bond::RecordBondCashflow::new(
                bond.clone(),
                0,
            )),
            InstructionBox::from(iroha_data_model::isi::bond::CallBond::new(
                bond.clone(),
                1_700_000_000_000,
            )),
            InstructionBox::from(iroha_data_model::isi::bond::ClaimBondCashflow::new(
                bond,
                0,
                counterparty.clone(),
            )),
        ] {
            assert!(super::is_time_sensitive_instruction(&instruction));
        }
        let exit = iroha_data_model::isi::staking::ExitPublicLaneValidator {
            lane_id: TestLaneId::SINGLE,
            validator: counterparty.clone(),
            release_at_ms: 1_700_000_000_000,
        };
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            exit
        )));
        let request_id = iroha_crypto::Hash::new("unbond");
        let unbond = iroha_data_model::isi::staking::SchedulePublicLaneUnbond {
            lane_id: TestLaneId::SINGLE,
            validator: counterparty.clone(),
            staker: counterparty.clone(),
            request_id,
            amount: 1u32.into(),
            release_at_ms: 1_700_000_000_000,
        };
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            unbond
        )));
        let pending_unbond = iroha_data_model::nexus::PublicLaneUnbonding {
            request_id,
            lots: [(1, Quantity::one())].into(),
            amount: Quantity::one(),
            release_at_ms: 1_700_000_000_000,
            slashable_through_height: 1,
            liability_release_height: 2,
        };
        let stake_asset = cash_leg.asset_definition_id.clone();
        let finalize = iroha_data_model::isi::staking::FinalizePublicLaneUnbond {
            lane_id: TestLaneId::SINGLE,
            validator: counterparty.clone(),
            staker: counterparty.clone(),
            request_id,
            monetary_plan: iroha_data_model::nexus::PublicLaneMonetaryPlanV1 {
                network_scope: iroha_data_model::nexus::PublicLaneMonetaryScopeV1::Network(
                    test_network_id(),
                ),
                valid_until_height: 2,
                source_asset: AssetId::of(stake_asset.clone(), authority.clone()),
                destination_asset: AssetId::of(stake_asset, counterparty.clone()),
                amount: pending_unbond.amount.clone(),
                precondition: iroha_data_model::nexus::PublicLaneMonetaryPreconditionV1::Unbond(
                    iroha_data_model::nexus::PublicLaneMonetaryUnbondV1 {
                        activation_height: 1,
                        request_hash: iroha_data_model::nexus::public_lane_unbonding_commitment(
                            &pending_unbond,
                        )
                        .unwrap(),
                    },
                ),
            },
        };
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            finalize
        )));
        let settlement_id: iroha_data_model::isi::settlement::SettlementId =
            iroha_data_model::isi::SettlementId::new(
                authority.clone(),
                "settlement-1".parse().expect("settlement reference"),
            );
        let dvp = iroha_data_model::isi::settlement::DvpIsi::new(
            settlement_id.clone(),
            iroha_data_model::isi::settlement::SettlementLeg::new(
                iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").unwrap(),
                    "bond".parse().unwrap(),
                ),
                1u32,
                counterparty.clone(),
                authority.clone(),
            ),
            iroha_data_model::isi::settlement::SettlementLeg::new(
                iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").unwrap(),
                    "usd".parse().unwrap(),
                ),
                1u32,
                authority.clone(),
                counterparty.clone(),
            ),
            iroha_data_model::isi::settlement::SettlementPlan::default(),
        );
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            dvp
        )));
        let pvp = iroha_data_model::isi::settlement::PvpIsi::new(
            settlement_id,
            iroha_data_model::isi::settlement::SettlementLeg::new(
                iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").unwrap(),
                    "eur".parse().unwrap(),
                ),
                1u32,
                counterparty.clone(),
                authority.clone(),
            ),
            iroha_data_model::isi::settlement::SettlementLeg::new(
                iroha_data_model::asset::AssetDefinitionId::derive_from_components(
                    DomainId::try_new("wonderland", "universal").unwrap(),
                    "usd".parse().unwrap(),
                ),
                1u32,
                authority.clone(),
                counterparty.clone(),
            ),
            iroha_data_model::isi::settlement::SettlementPlan::default(),
        );
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            pvp
        )));
        let trigger_id: iroha_data_model::trigger::TriggerId =
            "nts-trigger".parse().expect("trigger id");
        let execute_trigger = iroha_data_model::isi::ExecuteTrigger::new(trigger_id);
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            execute_trigger
        )));
        let log_box = InstructionBox::from(Log::new(Level::INFO, "ok".into()));
        assert!(!super::is_time_sensitive_instruction(&log_box));
    }
    #[test]
    fn time_sensitive_instruction_detects_trigger_registration() {
        let (authority, _keypair) = gen_account_in("wonderland");
        let trigger_id: iroha_data_model::trigger::TriggerId =
            "nts-trigger-reg".parse().expect("trigger id");
        let exec_trigger_id: iroha_data_model::trigger::TriggerId =
            "nts-trigger-exec".parse().expect("trigger id");
        let action = iroha_data_model::trigger::action::Action::new(
            vec![InstructionBox::from(
                iroha_data_model::isi::ExecuteTrigger::new(exec_trigger_id),
            )],
            iroha_data_model::trigger::action::Repeats::Indefinitely,
            authority.clone(),
            iroha_data_model::events::EventFilterBox::ExecuteTrigger(
                iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new(),
            ),
        )
        .expect("trigger action fixture satisfies validation invariants");
        let trigger = iroha_data_model::trigger::Trigger::new(trigger_id, action);
        let register = iroha_data_model::isi::register::Register::trigger(trigger);
        let boxed = InstructionBox::from(register);
        assert!(super::is_time_sensitive_instruction(&boxed));
    }
    #[test]
    fn time_sensitive_instruction_marks_custom_instruction() {
        let custom = iroha_data_model::isi::CustomInstruction::new(Json::new("payload"));
        let boxed = InstructionBox::from(custom);
        assert!(super::is_time_sensitive_instruction(&boxed));
    }
    #[test]
    fn time_sensitive_type_table_covers_settlement_and_governance_operations() {
        let classified = [
            TypeId::of::<iroha_data_model::isi::private_settlement::ActivatePaddedPrivateSettlementPoolV1>(),
            TypeId::of::<iroha_data_model::isi::private_settlement::RotatePaddedPrivateSettlementPoolPolicyV1>(),
            TypeId::of::<iroha_data_model::isi::private_settlement::ActivatePrivateSettlementPoolV1>(
            ),
            TypeId::of::<
                iroha_data_model::isi::private_settlement::RegisterAtomicPrivateSettlementPrepareV1,
            >(),
            TypeId::of::<iroha_data_model::isi::private_settlement::AbortAtomicPrivateSettlementV1>(
            ),
            TypeId::of::<
                iroha_data_model::isi::private_settlement::FinalizeAtomicPrivateSettlementV1,
            >(),
            TypeId::of::<iroha_data_model::isi::private_swap::RegisterPrivateSwapPoolV1>(),
            TypeId::of::<iroha_data_model::isi::private_swap::UpdatePrivateSwapPoolV1>(),
            TypeId::of::<iroha_data_model::isi::private_swap::RegisterPricedSettlementPrepareV1>(),
            TypeId::of::<iroha_data_model::isi::private_swap::RecordPricedSettlementCommitV1>(),
            TypeId::of::<iroha_data_model::isi::private_swap::ReleaseExpiredPricedSettlementV1>(),
            TypeId::of::<AttestRuntimeSupportV1>(),
            TypeId::of::<ContainRuntimeV1>(),
            TypeId::of::<iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal>(),
            TypeId::of::<iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal>(
            ),
            TypeId::of::<iroha_data_model::isi::governance::ProposeSorafsProviderGovernance>(),
            TypeId::of::<
                iroha_data_model::isi::governance::ProposeGlobalDataTriggerPermissionGovernance,
            >(),
            TypeId::of::<iroha_data_model::isi::governance::ProposeValidationFeePolicy>(),
            TypeId::of::<iroha_data_model::isi::governance::ProposeValidationFeePayoutLifecycle>(),
        ];
        for type_id in classified {
            assert!(super::is_time_sensitive_instruction_type(type_id));
        }
        assert!(!super::is_time_sensitive_instruction_type(
            TypeId::of::<Log>()
        ));
    }
    #[test]
    fn time_sensitive_executable_detects_sensitive_and_safe() {
        let (authority, _keypair) = gen_account_in("wonderland");
        let attempt = iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1 {
            proposal: iroha_data_model::governance::types::ProposalKind::DeployContract(
                iroha_data_model::governance::types::DeployContractProposal {
                    proposal_operator: authority.clone(),
                    contract_address: ContractAddress::derive(
                        &test_network_id(),
                        &authority,
                        2,
                        DataSpaceId::UNIVERSAL,
                    )
                    .expect("contract address"),
                    code_hash: iroha_data_model::governance::types::ContractCodeHash::new([3; 32]),
                    abi_hash: iroha_data_model::governance::types::ContractAbiHash::new([4; 32]),
                    abi_version: 1.into(),
                    manifest_provenance: None,
                },
            ),
            attempt_sequence: 0,
        };
        let sensitive = Executable::from(vec![InstructionBox::from(attempt)]);
        assert!(super::is_time_sensitive_executable(&sensitive));
        let safe = Executable::from(vec![InstructionBox::from(Log::new(
            Level::INFO,
            "ok".into(),
        ))]);
        assert!(!super::is_time_sensitive_executable(&safe));
        let ivm = Executable::Ivm(
            iroha_data_model::transaction::executable::IvmBytecode::from_compiled(vec![0xCA]),
        );
        assert!(super::is_time_sensitive_executable(&ivm));
        let proved = Executable::IvmProved(iroha_data_model::transaction::IvmProved {
            bytecode: iroha_data_model::transaction::executable::IvmBytecode::from_compiled(vec![
                0xCA,
            ]),
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"events"),
            gas_policy_commitment: Hash::new(b"gas"),
        });
        assert!(
            super::is_time_sensitive_executable(&proved),
            "proved bytecode remains time-sensitive even with an empty overlay"
        );
        let runtime_upgrade = ProposeRuntimeUpgradeProposal {
            action: crate::runtime::change_set::test_support::schedule(test_network_id(), 42),
        };
        assert!(super::is_time_sensitive_instruction(&InstructionBox::from(
            runtime_upgrade
        )));
    }
    #[test]
    fn nts_enforcement_rejects_time_sensitive_when_unhealthy() {
        let (authority, keypair) = gen_account_in("wonderland");
        let attempt = iroha_data_model::isi::governance::CreateParliamentGovernanceAttemptV1 {
            proposal: iroha_data_model::governance::types::ProposalKind::DeployContract(
                iroha_data_model::governance::types::DeployContractProposal {
                    proposal_operator: authority.clone(),
                    contract_address: ContractAddress::derive(
                        &test_network_id(),
                        &authority,
                        3,
                        DataSpaceId::UNIVERSAL,
                    )
                    .expect("contract address"),
                    code_hash: iroha_data_model::governance::types::ContractCodeHash::new([5; 32]),
                    abi_hash: iroha_data_model::governance::types::ContractAbiHash::new([6; 32]),
                    abi_version: 1.into(),
                    manifest_provenance: None,
                },
            ),
            attempt_sequence: 0,
        };
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([attempt])
        .sign(keypair.private_key());
        let status = crate::time::NetworkTimeStatus {
            now: std::time::SystemTime::UNIX_EPOCH,
            offset_ms: 0,
            confidence_ms: 0,
            sample_count: 0,
            peer_count: 0,
            fallback: true,
            health: crate::time::NtsHealth {
                min_samples_ok: false,
                offset_ok: true,
                confidence_ok: true,
                healthy: false,
            },
        };
        let err = super::enforce_time_sensitive_with_nts(
            &tx,
            status,
            iroha_config::parameters::actual::NtsEnforcementMode::Reject,
        )
        .expect_err("unhealthy NTS should reject in reject mode");
        match err {
            AcceptTransactionFail::NetworkTimeUnhealthy { reason } => {
                assert!(reason.contains("fallback=true"));
                assert!(reason.contains("samples_used=0"));
            }
            other => panic!("expected NetworkTimeUnhealthy, got {other:?}"),
        }
        assert!(
            super::enforce_time_sensitive_with_nts(
                &tx,
                status,
                iroha_config::parameters::actual::NtsEnforcementMode::Warn,
            )
            .is_ok()
        );
    }
    #[test]
    fn nts_enforcement_rejects_runtime_support_attestation_when_unhealthy() {
        let (authority, keypair) = gen_account_in("wonderland");
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([crate::runtime::change_set::test_support::attest_instruction()])
        .sign(keypair.private_key());
        let snapshot = crate::time::NetworkTimeAdmissionSnapshot {
            status: crate::time::NetworkTimeStatus {
                now: SystemTime::UNIX_EPOCH,
                offset_ms: 0,
                confidence_ms: 0,
                sample_count: 0,
                peer_count: 0,
                fallback: true,
                health: crate::time::NtsHealth {
                    min_samples_ok: false,
                    offset_ok: true,
                    confidence_ok: true,
                    healthy: false,
                },
            },
            enforcement_mode: iroha_config::parameters::actual::NtsEnforcementMode::Reject,
        };
        assert!(matches!(
            super::enforce_nts_health_for_time_sensitive(&tx, snapshot),
            Err(AcceptTransactionFail::NetworkTimeUnhealthy { .. })
        ));
    }
    #[test]
    fn nts_enforcement_skips_non_sensitive_transactions() {
        let (authority, keypair) = gen_account_in("wonderland");
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "ok".into())])
        .sign(keypair.private_key());
        assert!(
            super::enforce_nts_health_for_time_sensitive(&tx, crate::time::admission_snapshot(),)
                .is_ok()
        );
    }
    #[test]
    fn durable_replay_validation_does_not_reapply_live_nts_policy() {
        let (authority, keypair) = gen_ed25519_account();
        let trigger_id: iroha_data_model::trigger::TriggerId =
            "nts-replay-trigger".parse().expect("trigger id");
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([iroha_data_model::isi::ExecuteTrigger::new(trigger_id)])
        .sign(keypair.private_key());
        let validation_time = tx.creation_time();
        let reject_snapshot = crate::time::NetworkTimeAdmissionSnapshot {
            status: crate::time::NetworkTimeStatus {
                now: SystemTime::UNIX_EPOCH + validation_time,
                offset_ms: 0,
                confidence_ms: 0,
                sample_count: 0,
                peer_count: 0,
                fallback: true,
                health: crate::time::NtsHealth {
                    min_samples_ok: false,
                    offset_ok: true,
                    confidence_ok: true,
                    healthy: false,
                },
            },
            enforcement_mode: iroha_config::parameters::actual::NtsEnforcementMode::Reject,
        };
        assert!(matches!(
            super::enforce_nts_health_for_time_sensitive(&tx, reject_snapshot),
            Err(AcceptTransactionFail::NetworkTimeUnhealthy { .. })
        ));

        AcceptedTransaction::accept_entrypoint_at_time(
            TransactionEntrypoint::External(tx),
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            validation_time,
        )
        .expect("durable replay must use the persisted admission instant without live NTS gating");
    }
    #[test]
    fn fraud_policy_rejects_insufficient_band() {
        use iroha_primitives::json::Json;
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::High),
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let mut metadata = Metadata::default();
        let band_key = Name::from_str("fraud_assessment_band").expect("static name");
        metadata.insert(band_key, Json::new("medium"));
        let score_key = Name::from_str("fraud_assessment_score_bps").expect("static name");
        metadata.insert(score_key, Json::new(450_u64));
        let tenant_key = Name::from_str("fraud_assessment_tenant").expect("static name");
        metadata.insert(tenant_key, Json::new("tenant-eu"));
        let latency_key = Name::from_str("fraud_assessment_latency_ms").expect("static name");
        metadata.insert(latency_key, Json::new(120_u64));
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let result = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
            .map_err(crate::execution_attempt::expect_completed_rejection);
        assert!(matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(_)
            ))
        ));
    }
    #[test]
    fn fraud_policy_local_refusal_preserves_the_original_decode_cause() {
        use iroha_primitives::json::Json;
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let mut metadata = Metadata::default();
        let band_key = Name::from_str("fraud_assessment_band").expect("static name");
        metadata.insert(band_key, Json::new("high"));
        let score_key = Name::from_str("fraud_assessment_score_bps").expect("static name");
        metadata.insert(score_key, Json::new(650_u64));
        let tenant_key = Name::from_str("fraud_assessment_tenant").expect("static name");
        metadata.insert(tenant_key, Json::new("tenant-eu"));
        let latency_key = Name::from_str("fraud_assessment_latency_ms").expect("static name");
        metadata.insert(latency_key, Json::new(95_u64));
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let read = || super::enforce_fraud_policy(&cfg, &metadata, None, &assignment);
        for bytes in [0, "high".len()] {
            let budget =
                norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, bytes, usize::MAX);
            let failure = norito::with_decode_limits_scope(budget, read).unwrap_err();
            assert!(
                matches!(&failure, ExecutionAttemptError::Deferred(original)
                    if original.decode_refusal().is_some_and(|refusal|
                        refusal.kind() == norito::core::DecodeLocalRefusalKind::EnclosingLimit)),
                "{failure:?}"
            );
        }
        read().expect("sufficient allowance admits the same assessment");
    }
    #[test]
    fn fraud_policy_accepts_sufficient_band() {
        use iroha_primitives::json::Json;
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let mut metadata = Metadata::default();
        let band_key = Name::from_str("fraud_assessment_band").expect("static name");
        metadata.insert(band_key, Json::new("high"));
        let score_key = Name::from_str("fraud_assessment_score_bps").expect("static name");
        metadata.insert(score_key, Json::new(650_u64));
        let tenant_key = Name::from_str("fraud_assessment_tenant").expect("static name");
        metadata.insert(tenant_key, Json::new("tenant-eu"));
        let latency_key = Name::from_str("fraud_assessment_latency_ms").expect("static name");
        metadata.insert(latency_key, Json::new(95_u64));
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        assert!(super::enforce_fraud_policy(&cfg, &metadata, None, &assignment).is_ok());
    }
    #[test]
    fn fraud_policy_rejects_inconsistent_band() {
        use iroha_primitives::json::Json;
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Low),
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("fraud_assessment_band").expect("static name"),
            Json::new("low"),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_score_bps").expect("static name"),
            Json::new(8_000_u64),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_tenant").expect("static name"),
            Json::new("tenant-eu"),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_latency_ms").expect("static name"),
            Json::new(110_u64),
        );
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let result = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("inconsistent band must be rejected");
        match result {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)) => {
                assert!(
                    reason.contains("inconsistent"),
                    "unexpected error message: {reason}"
                );
            }
            other => panic!("expected Validation::NotPermitted, got {other:?}"),
        }
    }
    fn fraud_metadata_with_assessment(assessment: &FraudAssessment) -> Metadata {
        use iroha_primitives::json::Json;
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("fraud_assessment_band").expect("static name"),
            Json::new("high"),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_score_bps").expect("static name"),
            Json::new(u64::from(assessment.risk_score_bps)),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_tenant").expect("static name"),
            Json::new("tenant-eu"),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_latency_ms").expect("static name"),
            Json::new(95_u64),
        );
        let mut unsigned = assessment.clone();
        unsigned.signature = None;
        let unsigned_bytes = norito::codec::Encode::encode(&unsigned);
        let digest_bytes: [u8; 32] = iroha_crypto::Hash::new(&unsigned_bytes).into();
        metadata.insert(
            Name::from_str("fraud_assessment_digest").expect("static name"),
            Json::new(hex::encode_upper(digest_bytes)),
        );
        metadata.insert(
            Name::from_str("fraud_assessment_envelope").expect("static name"),
            Json::new(BASE64_STANDARD.encode(norito::codec::Encode::encode(assessment))),
        );
        metadata
    }
    #[test]
    fn fraud_policy_attester_signature_precheck_uses_checked_public_key_algorithm() {
        let attester =
            checked_fixture_keypair(b"fraud-attester-ed25519".to_vec(), Algorithm::Ed25519);
        let assessment = FraudAssessment::new(
            Vec::new(),
            iroha_data_model::fraud::types::FraudAssessmentParts {
                query_id: [0xFA; 32],
                engine_id: "risk-engine-eu".to_owned(),
                risk_score_bps: 650,
                confidence_bps: 9_000,
                decision: iroha_data_model::fraud::types::AssessmentDecision::Allow,
                generated_at_ms: 1,
                signature: Some(vec![0xAA, 0xBB, 0xCC]),
            },
        );
        let metadata = fraud_metadata_with_assessment(&assessment);
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                attesters: vec![iroha_data_model::fraud::FraudAdmissionAttesterV1 {
                    engine_id: "risk-engine-eu".to_owned(),
                    public_key: attester.public_key().clone(),
                }],
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let err = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("short Ed25519 attestation signature must be rejected");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)) => {
                assert!(
                    reason.contains("64 bytes"),
                    "unexpected rejection reason: {reason}"
                );
            }
            other => panic!("expected Validation::NotPermitted, got {other:?}"),
        }
    }
    #[test]
    fn fraud_policy_rejects_all_zero_attestation_signature_before_backend() {
        let attester =
            checked_fixture_keypair(b"fraud-attester-ed25519".to_vec(), Algorithm::Ed25519);
        let assessment = FraudAssessment::new(
            Vec::new(),
            iroha_data_model::fraud::types::FraudAssessmentParts {
                query_id: [0xFA; 32],
                engine_id: "risk-engine-eu".to_owned(),
                risk_score_bps: 650,
                confidence_bps: 9_000,
                decision: iroha_data_model::fraud::types::AssessmentDecision::Allow,
                generated_at_ms: 1,
                signature: Some(vec![0_u8; ED25519_SIGNATURE_LENGTH]),
            },
        );
        let metadata = fraud_metadata_with_assessment(&assessment);
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                attesters: vec![iroha_data_model::fraud::FraudAdmissionAttesterV1 {
                    engine_id: "risk-engine-eu".to_owned(),
                    public_key: attester.public_key().clone(),
                }],
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        let err = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("all-zero Ed25519 attestation signature must be rejected");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)) => {
                assert!(
                    reason.contains("fraud assessment signature is malformed:")
                        && reason.contains("signature payload must not be empty or all zero"),
                    "unexpected rejection reason: {reason}"
                );
            }
            other => panic!("expected Validation::NotPermitted, got {other:?}"),
        }
    }
    #[test]
    fn fraud_policy_rejects_malformed_ed25519_attestation_signature_r_before_backend() {
        const SMALL_ORDER_R: [u8; 32] = [
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        ];
        const NONCANONICAL_R: [u8; 32] = [
            0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            0xff, 0xff, 0xff, 0x7f,
        ];
        let attester =
            checked_fixture_keypair(b"fraud-attester-ed25519".to_vec(), Algorithm::Ed25519);
        let unsigned = FraudAssessment::new(
            Vec::new(),
            iroha_data_model::fraud::types::FraudAssessmentParts {
                query_id: [0xFA; 32],
                engine_id: "risk-engine-eu".to_owned(),
                risk_score_bps: 650,
                confidence_bps: 9_000,
                decision: iroha_data_model::fraud::types::AssessmentDecision::Allow,
                generated_at_ms: 1,
                signature: None,
            },
        );
        let valid_signature = checked_signature_of(attester.private_key(), &unsigned);
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                attesters: vec![iroha_data_model::fraud::FraudAdmissionAttesterV1 {
                    engine_id: "risk-engine-eu".to_owned(),
                    public_key: attester.public_key().clone(),
                }],
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        for (label, replacement_r) in [
            ("small-order", SMALL_ORDER_R),
            ("noncanonical", NONCANONICAL_R),
        ] {
            let mut signature_bytes = valid_signature.payload().to_vec();
            signature_bytes[..replacement_r.len()].copy_from_slice(&replacement_r);
            let mut assessment = unsigned.clone();
            assessment.signature = Some(signature_bytes);
            let metadata = fraud_metadata_with_assessment(&assessment);
            let err = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
                .map_err(crate::execution_attempt::expect_completed_rejection)
                .expect_err("malformed Ed25519 attestation signature R must be rejected");
            match err {
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)) => {
                    assert!(
                        reason.contains("signature is malformed"),
                        "{label} R produced unexpected rejection reason: {reason}"
                    );
                }
                other => panic!("expected Validation::NotPermitted for {label} R, got {other:?}"),
            }
        }
    }
    #[test]
    fn fraud_policy_rejects_malformed_mldsa_attestation_signature_lengths_before_backend() {
        let attester = checked_fixture_keypair(b"fraud-attester-mldsa".to_vec(), Algorithm::MlDsa);
        let unsigned = FraudAssessment::new(
            Vec::new(),
            iroha_data_model::fraud::types::FraudAssessmentParts {
                query_id: [0xFB; 32],
                engine_id: "risk-engine-eu".to_owned(),
                risk_score_bps: 650,
                confidence_bps: 9_000,
                decision: iroha_data_model::fraud::types::AssessmentDecision::Allow,
                generated_at_ms: 1,
                signature: None,
            },
        );
        let valid_signature = checked_signature_of(attester.private_key(), &unsigned);
        let cfg = iroha_config::parameters::actual::FraudMonitoring {
            policy: iroha_data_model::fraud::FraudAdmissionPolicyV1 {
                enabled: true,
                required_minimum_band: Some(iroha_data_model::fraud::FraudRiskBandV1::Medium),
                attesters: vec![iroha_data_model::fraud::FraudAdmissionAttesterV1 {
                    engine_id: "risk-engine-eu".to_owned(),
                    public_key: attester.public_key().clone(),
                }],
                ..iroha_data_model::fraud::FraudAdmissionPolicyV1::protocol_default()
            },
            ..Default::default()
        };
        let catalog = DataSpaceCatalog::default();
        let assignment = single_lane_assignment(&catalog);
        for label in ["short", "overlong"] {
            let mut signature_bytes = valid_signature.payload().to_vec();
            match label {
                "short" => {
                    signature_bytes
                        .pop()
                        .expect("ML-DSA fraud attestation signature is non-empty");
                }
                "overlong" => signature_bytes.push(0xA5),
                _ => unreachable!("covered labels"),
            }
            let mut assessment = unsigned.clone();
            assessment.signature = Some(signature_bytes);
            let metadata = fraud_metadata_with_assessment(&assessment);
            let err = super::enforce_fraud_policy(&cfg, &metadata, None, &assignment)
                .map_err(crate::execution_attempt::expect_completed_rejection)
                .expect_err("malformed ML-DSA attestation signature length must be rejected");
            match err {
                TransactionRejectionReason::Validation(ValidationFail::NotPermitted(reason)) => {
                    assert!(
                        reason.contains("signature is malformed"),
                        "{label} ML-DSA signature length produced unexpected rejection reason: {reason}"
                    );
                }
                other => {
                    panic!(
                        "expected Validation::NotPermitted for {label} ML-DSA length, got {other:?}"
                    )
                }
            }
        }
    }
    #[test]
    fn tx_rejected_when_pipeline_gas_charge_limit_is_required_but_missing() {
        use iroha_data_model::transaction::{Executable, TransactionBuilder};
        // Minimal state with one domain/account as authority
        let (world, authority_id, kp) = world_with_authority("domain");
        let kura = crate::kura::Kura::blank_kura_for_testing();
        let query_handle = crate::query::store::LiveQueryStore::start_test();
        let chain: ChainId = "chain".parse().unwrap();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        // Commit the pipeline gas allowlist in the original signed genesis.
        let gas = iroha_config::parameters::actual::Gas {
            accepted_assets: vec![
                AssetDefinitionId::derive_from_components(
                    DomainId::try_new("domain", "universal").unwrap(),
                    "xor".parse().unwrap(),
                )
                .canonical_address(),
            ],
            ..Default::default()
        };
        let chain = crate::block::tests::component_chain_with_genesis_parameters(
            state,
            crate::pipeline_gas_policy::parameters_for_testing(gas).into(),
        );
        let state = chain.state();
        // Bind an executable gas limit but omit the required PipelineGas charge limit.
        let program = minimal_ivm_program(1);
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority_id.clone(),
            fee_payment_with_gas_limit(TEST_GAS_LIMIT),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
        .sign(kp.private_key());
        // Height one is the fee-exempt genesis bootstrap boundary. Exercise
        // ordinary admission so the signed PipelineGas limit is mandatory.
        let header = original_component_successor_header(state);
        assert_eq!(header.height().get(), 2);
        assert_eq!(header.prev_block_hash(), Some(chain.genesis().hash()));
        let mut block = state.block(header);
        let fragments = block.committed_fragment_count();
        let mut ivm_cache = IvmCache::new();
        let accepted = super::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
        let res =
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None);
        assert!(
            matches!(&res,
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::NotPermitted(message)
                )) if message == "signed fee intent is missing PipelineGas charge limit"
            ),
            "ordinary signed admission must reject the missing pipeline gas limit: {res:?}"
        );
        assert_eq!(block.committed_fragment_count(), fragments);
    }
    #[test]
    fn signature_limit_rejects_above_bound() {
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            nonzero!(1_u64),
            nonzero!(4096_u64),
            nonzero!(4096_u64),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        let err = AcceptedTransaction::ensure_signature_limit(2, &limits)
            .expect_err("limit should reject excessive signatures");
        assert!(matches!(err, AcceptTransactionFail::TransactionLimit(_)));
    }
    #[test]
    fn signature_limit_allows_at_bound() {
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            nonzero!(2_u64),
            nonzero!(4096_u64),
            nonzero!(4096_u64),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        assert!(AcceptedTransaction::ensure_signature_limit(2, &limits).is_ok());
    }
    const IVM_METADATA_HEADER_LEN: usize = ivm_abi::metadata::HEADER_SIZE;
    const LITERAL_SECTION_MAGIC: [u8; 4] = *b"LTLB";
    const IVM_HALT: u32 = ivm_abi::encoding::encode_halt();
    /// Build a minimal ordinary program with caller-supplied gas.
    fn minimal_ivm_program(abi_version: u8) -> Vec<u8> {
        minimal_ivm_program_with_max_cycles(abi_version, 0)
    }
    /// Build a minimal program declaring `max_cycles`.
    fn minimal_ivm_program_with_max_cycles(abi_version: u8, max_cycles: u64) -> Vec<u8> {
        minimal_ivm_program_with_header(ivm::ProgramMetadata {
            abi_version,
            max_cycles,
            ..ivm::ProgramMetadata::default()
        })
    }
    /// Build `header` + HALT without applying the header rules, so admission sees `header` as is.
    fn minimal_ivm_program_with_header(header: ivm::ProgramMetadata) -> Vec<u8> {
        let mut program = header.encode();
        program.extend_from_slice(&IVM_HALT.to_le_bytes());
        program
    }
    /// Build a minimal ZK-mode program declaring the trace bound `max_cycles`.
    fn minimal_zk_ivm_program(abi_version: u8, max_cycles: u64) -> Vec<u8> {
        minimal_ivm_program_with_header(ivm::ProgramMetadata {
            mode: ivm::ivm_mode::ZK,
            max_cycles,
            abi_version,
            ..ivm::ProgramMetadata::default()
        })
    }
    /// Build a minimal self-describing view returning one initialized Unit table word.
    /// Valid interface-bearing bytecode for contract and admission tests.
    pub(crate) fn minimal_ivm_contract_program() -> Vec<u8> {
        let mut program = ivm::ProgramMetadata {
            max_cycles: 0,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        let interface = ivm::EmbeddedContractInterfaceV1 {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            callables: vec![crate::ivm_test_support::unit_callable(0)],
            seiyaku_name: "TxManifestFixture".to_owned(),
            compiler_fingerprint: "iroha-core-tx-tests".to_owned(),
            abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
            features_bitmap: 0,
            access_set_hints: None,
            kotoba: Vec::new(),
            entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
                name: "inspect".to_owned(),
                kind: iroha_data_model::smart_contract::manifest::EntryPointKind::View,
                params: Vec::new(),
                argument_schema: None,
                return_type: Some("()".to_owned()),
                return_schema: Some(iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                    nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Unit],
                }),
                authorization: iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Anyone,
                read_keys: Vec::new(),
                write_keys: Vec::new(),
                access_hints_complete: Some(true),
                access_hints_skipped: Vec::new(),
                triggers: Vec::new(),
                entry_pc: 0,
            }],
            error_messages: Vec::new(),
            error_types: Vec::new(),
            states: Vec::new(),
        };
        program.extend_from_slice(&interface.encode_section());
        program.extend_from_slice(&crate::ivm_test_support::unit_return());
        program
    }
    #[track_caller]
    fn minimal_ivm_program_with_instruction_count(
        abi_version: u8,
        instruction_count: usize,
    ) -> Vec<u8> {
        assert!(instruction_count > 0, "instruction_count must be non-zero");
        let mut code = Vec::with_capacity(instruction_count * core::mem::size_of::<u32>());
        for _ in 0..instruction_count {
            code.extend_from_slice(&IVM_HALT.to_le_bytes());
        }
        let mut program = ivm::ProgramMetadata {
            abi_version,
            max_cycles: 0,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        program.extend_from_slice(&code);
        program
    }
    /// Build a minimal program and insert a literal-section padding block so the artifact
    /// reaches `total_len` bytes.
    fn minimal_ivm_program_with_literal_padding(abi_version: u8, total_len: usize) -> Vec<u8> {
        assert!(
            total_len >= IVM_METADATA_HEADER_LEN + 4 + 16,
            "literal padding requires at least one opcode and metadata block"
        );
        let mut program = minimal_ivm_program(abi_version);
        let mut code = program.split_off(IVM_METADATA_HEADER_LEN);
        debug_assert_eq!(
            code.len(),
            4,
            "minimal program should contain a single opcode"
        );
        let pad_len = total_len
            .checked_sub(IVM_METADATA_HEADER_LEN + code.len())
            .expect("total_len smaller than header + code");
        assert!(
            pad_len >= 16,
            "literal table header consumes 16 bytes; remaining pad must fit that"
        );
        let data_and_pad = pad_len - 16;
        let literal_data_len = data_and_pad
            .checked_sub(data_and_pad % 4)
            .expect("literal padding underflow");
        let post_pad = data_and_pad - literal_data_len;
        assert!(
            post_pad == (4 - (literal_data_len % 4)) % 4,
            "requested total_len cannot be represented by a valid literal section"
        );
        let literal_data_len_u32 = u32::try_from(literal_data_len)
            .expect("literal data length exceeds literal section encoding");
        let post_pad_u32 =
            u32::try_from(post_pad).expect("pad length exceeds literal section encoding");
        let mut padded = program;
        padded.extend_from_slice(&LITERAL_SECTION_MAGIC);
        padded.extend_from_slice(&0u32.to_le_bytes()); // literal count
        padded.extend_from_slice(&post_pad_u32.to_le_bytes());
        padded.extend_from_slice(&literal_data_len_u32.to_le_bytes());
        padded.resize(padded.len() + literal_data_len + post_pad, 0);
        padded.append(&mut code);
        assert_eq!(
            padded.len(),
            total_len,
            "padding must reach exact target length"
        );
        padded
    }
    /// Build a minimal program that issues a single `SCALL` (24-bit number) followed by HALT.
    fn minimal_ivm_program_with_syscall(abi_version: u8, syscall: u32) -> Vec<u8> {
        let mut program = ivm::ProgramMetadata {
            abi_version,
            max_cycles: 0,
            ..ivm::ProgramMetadata::default()
        }
        .encode();
        program.extend_from_slice(&ivm::encoding::wide::encode_scall(syscall).to_le_bytes());
        program.extend_from_slice(&IVM_HALT.to_le_bytes());
        program
    }
    const TEST_GAS_LIMIT: u64 = 1_000_000;
    fn fee_payment_with_gas_limit(limit: u64) -> FeePaymentIntent {
        FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(limit))
    }
    struct IvmAdmissionFixture {
        state: State,
        authority_id: AccountId,
        keypair: KeyPair,
    }
    impl IvmAdmissionFixture {
        fn new() -> Self {
            let (world, authority_id, keypair) = world_with_authority("wonderland");
            let budget = world.sccp_committee_generations.allocation_budget();
            let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
                .expect("admitted parameter-only fixture block");
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                crate::sumeragi::lanes::routing::test_support::metadata(
                    iroha_data_model::block::consensus::SumeragiRootScope::Global,
                ),
                budget,
            )
            .expect("valid fixture parameters");
            parameters.commit();
            let state = State::new_with_chain(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                "chain".parse().expect("chain id"),
            );
            Self {
                state,
                authority_id,
                keypair,
            }
        }
        fn validate_program(self, program: Vec<u8>) -> Result<(), TransactionRejectionReason> {
            self.validate_program_with(program, None, |_| {})
        }
        fn validate_program_with(
            self,
            program: Vec<u8>,
            metadata: Option<Metadata>,
            prepare_block: impl FnOnce(&mut StateBlock<'_>),
        ) -> Result<(), TransactionRejectionReason> {
            // Admission limits belong to signed chain policy. Preserve local cache settings,
            // but commit the requested validity limits through real genesis before execution.
            let policy =
                crate::pipeline_validity_policy::policy_of(self.state.installed_pipeline());
            let chain = crate::block::tests::component_chain_with_genesis_parameters(
                self.state,
                vec![iroha_data_model::parameter::Parameter::Custom(
                    policy.into_custom_parameter(),
                )],
            );
            let state = chain.state();
            let header = original_component_successor_header(state);
            let mut block = state.block(header);
            assert_eq!(
                crate::pipeline_validity_policy::policy_of(block.pipeline()),
                policy
            );
            prepare_block(&mut block);
            let builder = TransactionBuilder::new(
                chain.network_id(),
                self.authority_id.clone(),
                fee_payment_with_gas_limit(TEST_GAS_LIMIT),
            );
            let builder = match metadata {
                Some(metadata) => builder.with_metadata(metadata),
                None => builder,
            };
            let transaction = builder
                .with_executable(iroha_data_model::transaction::Executable::Ivm(
                    IvmBytecode::from_compiled(program),
                ))
                .sign(self.keypair.private_key());
            let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
            let mut ivm_cache = IvmCache::new();
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None)
                .map(|_| ())
        }
    }
    #[test]
    fn validate_ivm_header_accepts_supported_versions() {
        let result = IvmAdmissionFixture::new().validate_program(minimal_ivm_program(1));
        assert!(result.is_ok(), "valid header should pass: {result:?}");
    }
    #[test]
    fn validate_ivm_header_rejects_unknown_abi() {
        let result = IvmAdmissionFixture::new().validate_program(minimal_ivm_program(3));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::UnsupportedAbiVersion(3),
            ))) => {}
            other => panic!("Expected UnsupportedAbiVersion(3) error, got {other:?}"),
        }
    }
    #[test]
    fn validate_ivm_header_rejects_abi_zero() {
        // abi_version=0 must be rejected in v1-only release
        let result = IvmAdmissionFixture::new().validate_program(minimal_ivm_program(0));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::UnsupportedAbiVersion(0),
            ))) => {}
            other => panic!("Expected UnsupportedAbiVersion(0) error, got {other:?}"),
        }
    }
    #[test]
    fn validate_generic_ivm_rejects_reserved_manifest_metadata_before_decode() {
        let mut metadata = Metadata::default();
        metadata.insert(
            (*CONTRACT_MANIFEST_METADATA_NAME).clone(),
            Json::from("not-a-contract-manifest"),
        );
        let result = IvmAdmissionFixture::new().validate_program_with(
            minimal_ivm_program(1),
            Some(metadata),
            |_| {},
        );
        assert!(matches!(
            result,
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                message
            ))) if message.contains("reserved `contract_manifest`")
        ));
    }
    #[test]
    fn validate_ivm_rejects_stale_authenticated_cntr_abi_hash() {
        let (artifact, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku StaleAbi { view fn inspect() authorize(anyone) -> int { return 1; } }",
            )
            .expect("compile self-describing contract");
        let parsed =
            crate::ivm_test_support::parse_declared(&artifact).expect("parse compiled contract");
        let mut interface = parsed
            .contract_interface
            .expect("compiled contract carries CNTR");
        let original_section_len = interface.encode_section().len();
        let expected = interface.abi_hash;
        interface.abi_hash[0] ^= 0x80;
        let actual = interface.abi_hash;
        let mut stale = artifact[..parsed.header_len].to_vec();
        stale.extend_from_slice(&interface.encode_section());
        stale.extend_from_slice(
            artifact
                .get(parsed.header_len + original_section_len..)
                .expect("post-CNTR artifact suffix is in bounds"),
        );
        let result = IvmAdmissionFixture::new().validate_program(stale);
        assert!(matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::IvmAdmission(
                    iroha_data_model::executor::IvmAdmissionError::ArtifactAbiHashMismatch(info)
                )
            )) if info.expected == iroha_crypto::Hash::prehashed(expected)
                && info.actual == iroha_crypto::Hash::prehashed(actual)
        ));
    }
    #[test]
    fn validate_ivm_manifest_metadata_conflict_rejected_even_if_state_matches() {
        use iroha_data_model::{
            smart_contract::manifest::ContractManifest,
            transaction::{Executable, TransactionBuilder},
        };
        use iroha_primitives::nonzero;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        // Seed block 1 with a correct manifest for the program.
        let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block1 = fixture.state.block(header1);
        let mut tx1 = block1.transaction();
        // Seed synthetic Global scope in this component World/height overlay;
        // the fixture does not authenticate committed genesis or Network finality.
        tx1.world
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ))
            .expect("valid fixture parameters");
        let prog = minimal_ivm_contract_program();
        let code_hash = ivm::contract_code_hash(&prog);
        let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        tx1.world.contract_manifests.insert(
            ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
            ContractManifest {
                events: Vec::new(),
                enum_types: Vec::new(),
                permissions: Vec::new(),
                seiyaku_name: None,
                code_hash: Some(code_hash),
                abi_hash: Some(iroha_crypto::Hash::prehashed(abi_hash)),
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                entrypoints: None,
                states: None,
                kotoba: None,
                error_messages: None,
                error_types: None,
                provenance: None,
            }
            .try_signed(
                manifest_signing.context(),
                manifest_signing.max_frame_bytes(),
                &fixture.keypair,
            )
            .expect("sign bounded fixture manifest"),
        );
        tx1.apply();
        let _ = block1.commit_world_overlay_for_testing();
        // Block 2: metadata manifest advertises the wrong abi_hash; admission must reject even
        // though the stored manifest matches.
        let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
        let mut block2 = fixture.state.block(header2);
        assert_eq!(
            crate::sumeragi::lanes::routing::committed_root_scope(&block2.world),
            Some(iroha_data_model::block::consensus::SumeragiRootScope::Global),
        );
        let mut wrong_abi = abi_hash;
        wrong_abi[0] ^= 0x55;
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(wrong_abi)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        let mut md = Metadata::default();
        md.insert(
            "contract_manifest".parse::<Name>().unwrap(),
            Json::new(manifest),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            fixture.authority_id.clone(),
            fee_payment_with_gas_limit(TEST_GAS_LIMIT),
        )
        .with_metadata(md)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
        .sign(fixture.keypair.private_key());
        let mut ivm_cache = IvmCache::new();
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
        let result =
            execute_component_transaction_for_testing(&mut block2, accepted, &mut ivm_cache, None);
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::ManifestAbiHashMismatch(info),
            ))) => {
                assert_eq!(info.expected, iroha_crypto::Hash::prehashed(wrong_abi));
                assert_eq!(info.actual, iroha_crypto::Hash::prehashed(abi_hash));
            }
            other => panic!(
                "Expected ManifestAbiHashMismatch from metadata manifest conflict, got {other:?}"
            ),
        }
    }
    #[test]
    fn validate_ivm_manifest_abi_and_code_hash_match() {
        use iroha_data_model::smart_contract::manifest::ContractManifest;
        use iroha_primitives::nonzero;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        let header = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
        let mut block = fixture.state.block(header);
        let mut state_tx = block.transaction();
        state_tx.current_dataspace_id = Some(TestDataSpaceId::UNIVERSAL);
        state_tx.world.current_dataspace_id = Some(TestDataSpaceId::UNIVERSAL);
        // Build minimal program with abi_version=1 (current baseline)
        let prog = minimal_ivm_contract_program();
        // Compute the canonical full-artifact contract hash.
        let code_hash = ivm::contract_code_hash(&prog);
        // Compute abi hash for the policy
        let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        // Attach manifest in metadata
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(abi_hash)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        let mut md = Metadata::default();
        md.insert(
            "contract_manifest".parse::<Name>().unwrap(),
            Json::new(manifest),
        );
        let mut ivm_cache = IvmCache::new();
        state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let result = StateBlock::validate_ivm(
            fixture.authority_id.clone(),
            &mut state_tx,
            &IvmBytecode::from_compiled(prog),
            Some(&md),
            None,
            &mut ivm_cache,
        );
        assert!(result.is_ok(), "valid manifest should pass: {result:?}");
    }
    /// Validation decodes other state before the policy. Give the decoder enough for those reads
    /// and no more, so that only the policy read can stay unfinished.
    #[test]
    fn validate_ivm_defers_an_unfinished_protected_namespace_read() {
        use iroha_data_model::parameter::{CustomParameter, CustomParameterId, Parameter};
        use iroha_primitives::nonzero;
        let fixture = IvmAdmissionFixture::new();
        let called = iroha_data_model::smart_contract::ContractAddress::derive(
            &test_network_id(),
            &fixture.authority_id,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let program = IvmBytecode::from_compiled(minimal_ivm_contract_program());
        let name: Name = crate::smartcontracts::code::PROTECTED_CONTRACT_NAMESPACES_PARAMETER
            .parse()
            .expect("parameter name");
        // A refusal stays recorded in its transaction, so every attempt starts a new one.
        let validate = |allocated_bytes: usize, policy: Vec<String>| {
            let header =
                iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
            let mut block = fixture.state.block(header);
            let mut state_tx = block.transaction();
            state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            if !policy.is_empty() {
                state_tx
                    .world
                    .set_parameter_for_testing(Parameter::Custom(CustomParameter::new(
                        CustomParameterId::new(name.clone()),
                        Json::new(policy),
                    )))
                    .expect("valid fixture parameters");
            }
            let limits = norito::DecodeLimits::new(
                usize::MAX,
                usize::MAX,
                usize::MAX,
                allocated_bytes,
                usize::MAX,
            );
            norito::with_decode_limits_scope(limits, || {
                StateBlock::validate_ivm(
                    fixture.authority_id.clone(),
                    &mut state_tx,
                    &program,
                    None,
                    Some(called.clone()),
                    &mut IvmCache::new(),
                )
            })
        };
        validate(usize::MAX, Vec::new()).expect("no policy is stored");
        let other_reads = (0..=16)
            .map(|shift| 1_usize << shift)
            .find(|allocated_bytes| validate(*allocated_bytes, Vec::new()).is_ok())
            .expect("64 KiB cover every read except the policy");

        // One entry for every byte of the allowance cannot fit into it.
        let policy: Vec<String> = (0..other_reads)
            .map(|entry| format!("apps{entry}"))
            .collect();
        let refused = validate(other_reads, policy.clone());
        assert!(
            matches!(&refused, Err(ExecutionAttemptError::Deferred(original))
                if original.decode_refusal().is_some()),
            "{refused:?}"
        );
        validate(usize::MAX, policy).expect("the same policy is readable and covers nothing here");
    }
    #[test]
    fn validate_ivm_manifest_rejects_mismatched_hashes() {
        use iroha_data_model::smart_contract::manifest::ContractManifest;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        let prog = minimal_ivm_contract_program();
        // Compute real code hash; then corrupt expected
        let code_hash = ivm::contract_code_hash(&prog);
        // Compute abi hash then flip
        let mut wrong_abi = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        wrong_abi[0] ^= 0xAA;
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(wrong_abi)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        let mut md = Metadata::default();
        md.insert(
            "contract_manifest".parse::<Name>().unwrap(),
            Json::new(manifest),
        );
        let result = fixture.validate_program_with(prog, Some(md), |_| {});
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::ManifestAbiHashMismatch(..),
            ))) => {}
            other => panic!(
                "Expected ManifestAbiHashMismatch structured error for mismatched manifest, got {other:?}"
            ),
        }
    }
    #[test]
    fn validate_ivm_manifest_rejects_mismatched_code_hash() {
        use iroha_data_model::smart_contract::manifest::ContractManifest;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        let prog = minimal_ivm_contract_program();
        let mut wrong_bytes = [0u8; 32];
        wrong_bytes[0] = 0xFF;
        wrong_bytes[31] = 1; // set LSB as per Hash invariant
        let wrong_code_hash = iroha_crypto::Hash::prehashed(wrong_bytes);
        let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(wrong_code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(abi_hash)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        let mut md = Metadata::default();
        md.insert(
            "contract_manifest".parse::<Name>().unwrap(),
            Json::new(manifest),
        );
        let result = fixture.validate_program_with(prog, Some(md), |_| {});
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::ManifestCodeHashMismatch(..),
            ))) => {}
            other => panic!(
                "Expected ManifestCodeHashMismatch structured error for mismatched manifest, got {other:?}"
            ),
        }
    }
    #[test]
    fn validate_ivm_manifest_state_conflict_rejected_even_if_metadata_matches() {
        use iroha_data_model::{
            smart_contract::manifest::ContractManifest,
            transaction::{Executable, TransactionBuilder},
        };
        use iroha_primitives::nonzero;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        // Seed block 1 with a manifest that has the right code_hash but wrong abi_hash.
        let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block1 = fixture.state.block(header1);
        let mut tx1 = block1.transaction();
        // Seed synthetic Global scope in this component World/height overlay;
        // the fixture does not authenticate committed genesis or Network finality.
        tx1.world
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ))
            .expect("valid fixture parameters");
        let prog = minimal_ivm_contract_program();
        let code_hash = ivm::contract_code_hash(&prog);
        let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        let mut wrong_abi = abi_hash;
        wrong_abi[0] ^= 0x5A;
        tx1.world.contract_manifests.insert(
            ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
            ContractManifest {
                events: Vec::new(),
                enum_types: Vec::new(),
                permissions: Vec::new(),
                seiyaku_name: None,
                code_hash: Some(code_hash),
                abi_hash: Some(iroha_crypto::Hash::prehashed(wrong_abi)),
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                entrypoints: None,
                states: None,
                kotoba: None,
                error_messages: None,
                error_types: None,
                provenance: None,
            }
            .try_signed(
                manifest_signing.context(),
                manifest_signing.max_frame_bytes(),
                &fixture.keypair,
            )
            .expect("sign bounded fixture manifest"),
        );
        tx1.apply();
        let _ = block1.commit_world_overlay_for_testing();
        // Block 2: attach a correct manifest in metadata; validation should still reject
        // because the stored manifest ABI hash mismatches the computed one.
        let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
        let mut block2 = fixture.state.block(header2);
        assert_eq!(
            crate::sumeragi::lanes::routing::committed_root_scope(&block2.world),
            Some(iroha_data_model::block::consensus::SumeragiRootScope::Global),
        );
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(abi_hash)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        let mut md = Metadata::default();
        md.insert(
            "contract_manifest".parse::<Name>().unwrap(),
            Json::new(manifest),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            fixture.authority_id.clone(),
            fee_payment_with_gas_limit(TEST_GAS_LIMIT),
        )
        .with_metadata(md)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
        .sign(fixture.keypair.private_key());
        let mut ivm_cache = IvmCache::new();
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
        let result =
            execute_component_transaction_for_testing(&mut block2, accepted, &mut ivm_cache, None);
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::ManifestAbiHashMismatch(info),
            ))) => {
                assert_eq!(info.expected, iroha_crypto::Hash::prehashed(wrong_abi));
                assert_eq!(info.actual, iroha_crypto::Hash::prehashed(abi_hash));
            }
            other => panic!(
                "Expected ManifestAbiHashMismatch structured error despite metadata manifest, got {other:?}"
            ),
        }
    }
    #[test]
    fn validate_ivm_max_cycles_structured_error() {
        // A program whose cycle limit exceeds the default ceiling; expect a structured error.
        let result =
            IvmAdmissionFixture::new().validate_program(minimal_zk_ivm_program(1, 9_999_999));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::MaxCyclesExceedsUpperBound(..),
            ))) => {}
            other => panic!("Expected MaxCyclesExceedsUpperBound structured error, got {other:?}"),
        }
    }
    #[test]
    fn validate_ivm_missing_max_cycles_rejected() {
        let result = IvmAdmissionFixture::new().validate_program(minimal_zk_ivm_program(1, 0));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::MissingMaxCycles,
            ))) => {}
            other => panic!("Expected MissingMaxCycles error, got {other:?}"),
        }
    }
    #[test]
    fn ordinary_ivm_rejects_trace_bounds_and_accepts_zero() {
        let result =
            IvmAdmissionFixture::new().validate_program(minimal_ivm_program_with_max_cycles(1, 1));
        assert!(
            matches!(
                result,
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::BytecodeDecodingFailed(_)
                    )
                ))
            ),
            "{result:?}"
        );
        let result = IvmAdmissionFixture::new().validate_program(minimal_ivm_program(1));
        assert!(result.is_ok(), "{result:?}");
    }
    #[test]
    fn validate_ivm_instruction_limit_enforced() {
        let mut fixture = IvmAdmissionFixture::new();
        let mut pipeline = fixture.state.installed_pipeline().clone();
        pipeline.ivm_max_decoded_instructions = 2;
        pipeline.ivm_max_decoded_bytes =
            iroha_config::parameters::defaults::pipeline::IVM_MAX_DECODED_BYTES;
        fixture.state.set_pipeline(pipeline);
        let result = fixture.validate_program(minimal_ivm_program_with_instruction_count(1, 4));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::DecodedInstructionCountExceeded(
                    info,
                ),
            ))) => {
                assert_eq!(info.limit, 2);
                assert_eq!(info.decoded_instructions, 4);
            }
            other => panic!("Expected DecodedInstructionCountExceeded error, got {other:?}"),
        }
    }
    #[test]
    fn validate_ivm_cache_retention_limit_does_not_change_admission() {
        let baseline = ivm::ivm_cache::cache_limits();
        let _cache_limits = ivm::ivm_cache::CacheLimitsGuard::new(baseline);
        let mut fixture = IvmAdmissionFixture::new();
        let mut pipeline = fixture.state.installed_pipeline().clone();
        pipeline.ivm_cache_max_decoded_ops = 1;
        pipeline.ivm_max_decoded_instructions = 4;
        pipeline.ivm_max_decoded_bytes =
            iroha_config::parameters::defaults::pipeline::IVM_MAX_DECODED_BYTES;
        fixture.state.set_pipeline(pipeline);

        let result = fixture.validate_program(minimal_ivm_program_with_instruction_count(1, 4));
        assert!(
            result.is_ok(),
            "a process-local cache retention ceiling must not reject valid bytecode: {result:?}"
        );
    }
    #[test]
    fn validate_ivm_warm_admission_counts_only_code_without_a_second_decode() {
        let fixture = IvmAdmissionFixture::new();
        let mut block = fixture.state.block(BlockHeader::new(
            iroha_primitives::nonzero!(2_u64),
            None,
            None,
            0,
            0,
        ));
        let mut tx = block.transaction();
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let mut cache = IvmCache::with_prepared_contract_cache(4, tx.prepared_contract_cache());
        let program = IvmBytecode::from_compiled(minimal_ivm_contract_program());
        let code_bytes = crate::ivm_test_support::unit_return().len() as u64;
        tx.pipeline.ivm_max_decoded_instructions = code_bytes / 4;
        tx.pipeline.ivm_max_decoded_bytes = code_bytes;
        cache
            .summarize_executable(program.as_ref())
            .expect("warm contract");
        let budget = tx.execution_budget();
        let previous_limit = budget.limit_bytes();
        budget.set_limit_bytes(0);
        let result = StateBlock::validate_ivm(
            fixture.authority_id,
            &mut tx,
            &program,
            None,
            None,
            &mut cache,
        );
        budget.set_limit_bytes(previous_limit);
        assert!(
            result.is_ok(),
            "warm admission at both exact limits: {result:?}"
        );
        assert_eq!(cache.stats().metadata_hits, 1);
    }
    #[test]
    fn validate_ivm_decoded_byte_limit_enforced() {
        let mut fixture = IvmAdmissionFixture::new();
        let mut pipeline = fixture.state.installed_pipeline().clone();
        pipeline.ivm_max_decoded_instructions = 0;
        pipeline.ivm_max_decoded_bytes = 8; // allow only two 4-byte instructions
        fixture.state.set_pipeline(pipeline);
        let result = fixture.validate_program(minimal_ivm_program_with_instruction_count(1, 4));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::DecodedCodeSizeExceeded(info),
            ))) => {
                assert_eq!(info.limit, 8);
                assert_eq!(info.decoded_bytes, 16);
            }
            other => panic!("Expected DecodedCodeSizeExceeded error, got {other:?}"),
        }
    }
    #[test]
    fn validate_ivm_manifest_lookup_in_state() {
        use iroha_data_model::smart_contract::manifest::ContractManifest;
        use iroha_primitives::nonzero;
        let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
        let fixture = IvmAdmissionFixture::new();
        // Seed block 1: insert a manifest into WSV directly via state tx
        let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block1 = fixture.state.block(header1);
        let mut tx1 = block1.transaction();
        // Seed synthetic Global scope in this component World/height overlay;
        // the fixture does not authenticate committed genesis or Network finality.
        tx1.world
            .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ))
            .expect("valid fixture parameters");
        // Build a minimal program to compute its code_hash/abi_hash
        let prog = minimal_ivm_contract_program();
        let code_hash = ivm::contract_code_hash(&prog);
        let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
        let manifest = ContractManifest {
            events: Vec::new(),
            enum_types: Vec::new(),
            permissions: Vec::new(),
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(iroha_crypto::Hash::prehashed(abi_hash)),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_messages: None,
            error_types: None,
            provenance: None,
        }
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &fixture.keypair,
        )
        .expect("sign bounded fixture manifest");
        tx1.world.contract_manifests.insert(
            ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
            manifest.clone(),
        );
        tx1.apply();
        let _ = block1.commit_world_overlay_for_testing();
        // Block 2: submit the IVM program; validation should find the manifest in WSV and accept
        let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
        let mut block2 = fixture.state.block(header2);
        assert_eq!(
            crate::sumeragi::lanes::routing::committed_root_scope(&block2.world),
            Some(iroha_data_model::block::consensus::SumeragiRootScope::Global),
        );
        let mut state_tx = block2.transaction();
        state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        assert_eq!(
            crate::executor::root_scope::captured_artifact_id(&mut state_tx, code_hash)
                .expect("fixture captures the exact committed artifact dataspace"),
            iroha_data_model::smart_contract::ContractArtifactId::new(
                DataSpaceId::UNIVERSAL,
                code_hash,
            ),
        );
        let mut ivm_cache = IvmCache::new();
        state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let result = StateBlock::validate_ivm(
            fixture.authority_id.clone(),
            &mut state_tx,
            &IvmBytecode::from_compiled(prog),
            None,
            None,
            &mut ivm_cache,
        );
        assert!(
            result.is_ok(),
            "lookup manifest should allow validation: {result:?}"
        );
    }
    #[test]
    fn validate_ivm_unknown_syscall_rejected_at_admission() {
        let syscall = (0u32..=0xff)
            .find(|number| !ivm::syscalls::is_syscall_allowed(ivm::SyscallPolicy::AbiV1, *number))
            .expect("ABI v1 should leave at least one low syscall number unmapped");
        // Program issues an unmapped SCALL then HALT; admission should reject before the VM runs.
        let result = IvmAdmissionFixture::new()
            .validate_program(minimal_ivm_program_with_syscall(1, syscall));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                let expected = format!("unknown syscall number 0x{syscall:02x}");
                assert!(
                    msg.contains(&expected) && msg.contains("abi_version 1"),
                    "expected UnknownSyscall rejection to surface via NotPermitted, got {msg}"
                );
            }
            other => panic!("Expected UnknownSyscall rejection, got {other:?}"),
        }
    }
    #[test]
    fn validate_ivm_unknown_24_bit_syscall_rejected_at_admission() {
        let syscall = 0x02_0000;
        assert!(!ivm::syscalls::is_syscall_allowed(
            ivm::SyscallPolicy::AbiV1,
            syscall
        ));
        let result = IvmAdmissionFixture::new()
            .validate_program(minimal_ivm_program_with_syscall(1, syscall));
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                let expected = format!("unknown syscall number 0x{syscall:02x}");
                assert!(
                    msg.contains(&expected) && msg.contains("abi_version 1"),
                    "expected UnknownSyscall rejection to surface via NotPermitted, got {msg}"
                );
            }
            other => panic!("Expected UnknownSyscall rejection, got {other:?}"),
        }
    }
    #[test]
    fn invalid_signature_is_rejected() {
        use iroha_data_model::prelude::*;
        use std::time::Duration;
        let (authority_id, keypair) = gen_account_in("wonderland");
        let instruction = SetKeyValue::account(authority_id.clone(), "k".parse().unwrap(), "v");
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .sign(keypair.private_key());
        let mut invalid_tx = tx.clone();
        let mut signature_payload = invalid_tx.signature().payload().payload().to_vec();
        assert!(
            !signature_payload.is_empty(),
            "transaction signature payload should never be empty"
        );
        let flip_index = signature_payload.len() - 1;
        signature_payload[flip_index] ^= 0xFF;
        let forged_signature = iroha_crypto::Signature::try_from_bytes(&signature_payload)
            .expect("tampered transaction signature remains structurally admissible");
        invalid_tx.set_signature(TransactionSignature(
            iroha_crypto::SignatureOf::from_signature(forged_signature),
        ));
        assert_ne!(invalid_tx.signature(), tx.signature());
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(10).unwrap(),
            NonZeroU64::new(1024).unwrap(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        let crypto_cfg = transaction_fixture_policy();
        match AcceptedTransaction::validate_with_now(
            &invalid_tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            invalid_tx.creation_time(),
        ) {
            Err(AcceptTransactionFail::SignatureVerification(fail)) => {
                assert_eq!(fail.signature, invalid_tx.signature().clone());
            }
            other => panic!("Expected signature verification error, got {other:?}"),
        }
    }
    #[test]
    fn ivm_bytecode_oversize_is_rejected_at_admission() {
        use iroha_data_model::transaction::{Executable, TransactionBuilder};
        use std::time::Duration;
        // Build a valid signed transaction with an oversized IVM bytecode blob
        let (authority_id, kp) = gen_ed25519_account();
        // Limit bytecode size to 1024 bytes for this test
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(10).unwrap(),
            NonZeroU64::new(1024).unwrap(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        // Create a blob twice the allowed size (2 KiB) — content need not be a valid IVM header
        let oversize_blob = vec![0u8; 2048];
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            fee_payment_with_gas_limit(TEST_GAS_LIMIT),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(oversize_blob)))
        .sign(kp.private_key());
        // Admission must reject with a TransactionLimit error
        let crypto_cfg = transaction_fixture_policy();
        match AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        ) {
            Err(AcceptTransactionFail::TransactionLimit(_)) => {}
            other => {
                panic!("Expected TransactionLimit error for oversize IVM bytecode, got {other:?}")
            }
        }
    }
    #[test]
    fn ivm_bytecode_at_limit_is_accepted_at_admission() {
        use iroha_data_model::transaction::{Executable, TransactionBuilder};
        use std::time::Duration;
        const BYTECODE_LIMIT: u64 = 1024;
        let (authority_id, kp) = gen_ed25519_account();
        // Both the header and literal section are word aligned.
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(10).unwrap(),
            NonZeroU64::new(BYTECODE_LIMIT).unwrap(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        );
        // Create a blob exactly at the allowed bytecode size.
        let at_limit_blob = minimal_ivm_program_with_literal_padding(
            1,
            usize::try_from(BYTECODE_LIMIT).expect("fixture value fits usize"),
        );
        assert_eq!(
            at_limit_blob.len(),
            usize::try_from(BYTECODE_LIMIT).expect("fixture value fits usize")
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            fee_payment_with_gas_limit(TEST_GAS_LIMIT),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(at_limit_blob)))
        .sign(kp.private_key());
        // Admission should accept this transaction
        let crypto_cfg = transaction_fixture_policy();
        match AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        ) {
            Ok(()) => {}
            other => panic!("Expected Ok for at-limit IVM bytecode, got {other:?}"),
        }
    }
    #[test]
    fn ivm_missing_gas_bound_rejected_at_admission() {
        use iroha_data_model::transaction::{Executable, TransactionBuilder};
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let prog = minimal_ivm_program(1);
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
        .sign(kp.private_key());
        let crypto_cfg = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        )
        .expect_err("missing gas limit in fee payment intent should be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit
                        .reason
                        .contains("missing gas limit in fee payment intent"),
                    "unexpected reason: {}",
                    limit.reason
                );
            }
            other => panic!("Expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn legacy_gas_limit_metadata_is_rejected_before_admission() {
        use iroha_data_model::transaction::{Executable, TransactionBuilder};
        let (authority_id, kp) = gen_account_in("wonderland");
        let prog = minimal_ivm_program(1);
        let mut metadata = Metadata::default();
        metadata.insert("gas_limit".parse().unwrap(), Json::new(0_u64));
        let error = TransactionBuilder::new(
            test_network_id(),
            authority_id,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
        .try_sign(kp.private_key())
        .expect_err("retired gas-limit metadata must fail before admission");
        assert!(
            error
                .to_string()
                .contains("legacy transaction metadata key `gas_limit`"),
            "unexpected error: {error}"
        );
    }
    #[test]
    fn ivm_proved_missing_gas_bound_rejected_at_admission() {
        use iroha_data_model::transaction::{Executable, IvmProved, TransactionBuilder};
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let prog = minimal_ivm_program(1);
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::IvmProved(IvmProved {
            bytecode: IvmBytecode::from_compiled(prog),
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"events"),
            gas_policy_commitment: Hash::new(b"gas"),
        }))
        .sign(kp.private_key());
        let crypto_cfg = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        )
        .expect_err("missing gas limit in fee payment intent should be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit
                        .reason
                        .contains("missing gas limit in fee payment intent"),
                    "unexpected reason: {}",
                    limit.reason
                );
            }
            other => panic!("Expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn contract_call_missing_gas_bound_rejected_at_admission() {
        use iroha_data_model::transaction::{
            Executable, TransactionBuilder, executable::ContractInvocation,
        };
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh"
                .parse()
                .expect("contract address"),
            expected_code_hash: Hash::new(b"admission-contract-code"),
            entrypoint: "call".to_owned(),
            arguments: None,
        }))
        .sign(kp.private_key());
        let crypto_cfg = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        )
        .expect_err("missing gas limit in fee payment intent should be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit
                        .reason
                        .contains("missing gas limit in fee payment intent"),
                    "unexpected reason: {}",
                    limit.reason
                );
            }
            other => panic!("Expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn mixed_batch_missing_gas_bound_rejected_at_admission() {
        let (authority_id, kp) = gen_ed25519_account();
        let call = ContractInvocation {
            contract_address: "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh"
                .parse()
                .expect("contract address"),
            expected_code_hash: Hash::new(b"batch-admission-contract-code"),
            entrypoint: "call".to_owned(),
            arguments: None,
        };
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(InstructionBox::from(Log::new(
                    Level::INFO,
                    "before call".to_owned(),
                ))),
                ExecutableBatchItem::ContractCall(call),
            ]
            .into(),
        ))
        .sign(kp.private_key());
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            tx.creation_time(),
        )
        .expect_err("mixed batch without a signed gas limit must be rejected");
        assert!(matches!(
            err,
            AcceptTransactionFail::TransactionLimit(ref limit)
                if limit.reason.contains("missing gas limit in fee payment intent")
        ));
    }
    #[test]
    fn empty_executable_batch_rejected_at_admission() {
        let (authority_id, kp) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::Batch(ConstVec::new_empty()))
        .sign(kp.private_key());
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::ZERO,
            TransactionParameters::default(),
            &transaction_fixture_policy(),
            tx.creation_time(),
        )
        .expect_err("empty executable batch must be rejected");
        assert!(matches!(
            err,
            AcceptTransactionFail::TransactionLimit(ref limit)
                if limit.reason.contains("must not be empty")
        ));
    }
    #[test]
    fn transaction_size_limit_enforced() {
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let mut metadata = Metadata::default();
        metadata.insert(
            "blob".parse().expect("metadata key"),
            Json::new("x".repeat(1024)),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sized".to_string())])
        .with_metadata(metadata)
        .sign(kp.private_key());
        let limits = TransactionParameters::with_max_signatures(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(10).unwrap(),
            NonZeroU64::new(4096).unwrap(),
            NonZeroU64::new(256).unwrap(),
            NonZeroU64::new(4096).unwrap(),
            NonZeroU16::new(8).unwrap(),
        );
        let crypto_cfg = transaction_fixture_policy();
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        )
        .expect_err("transaction exceeding max_tx_bytes must be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("Transaction size"),
                    "expected max_tx_bytes rejection, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    /// R3 t2 (`specs/account_id_commitment.md` section 7.1, open item 45): a transaction of
    /// the largest policy within `MULTISIG_POLICY_MAX_ENCODED_BYTES_V1`, threshold N, whose
    /// bundle carries every member's signature, is admitted with `max_tx_bytes` at
    /// `MAX_TX_BYTES_FLOOR_V1`: steps L, W1 to W4, A and S pass. `max_signatures` is the
    /// separate count limit and is set to N here; a policy that needs more signers than it
    /// allows acts through `MultisigPropose`. The flip lane re-runs this post-flip, when the
    /// authority ID no longer embeds the policy.
    #[test]
    fn a_maximal_policy_signed_by_every_member_is_admitted_at_the_transaction_floor() {
        use iroha_data_model::{
            account::MULTISIG_POLICY_MAX_ENCODED_BYTES_V1, parameter::system::MAX_TX_BYTES_FLOOR_V1,
        };
        use std::time::Duration;
        let crypto_cfg =
            iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                Algorithm::BlsNormal,
                Algorithm::MlDsa87,
                Algorithm::AigisSig2Sm3,
            ])
            .expect("the measured algorithms");
        for (algorithm, largest) in [
            (Algorithm::MlDsa87, 50_usize),
            (Algorithm::AigisSig2Sm3, 99),
            (Algorithm::BlsNormal, 2_361),
        ] {
            let pairs: Vec<KeyPair> = (0..largest)
                .map(|index| {
                    let mut seed = vec![0x3c; 32];
                    seed[..8].copy_from_slice(&(index as u64).to_le_bytes());
                    KeyPair::from_seed(seed, algorithm)
                })
                .collect();
            let policy = MultisigPolicy::new(
                u16::try_from(largest).expect("N fits u16"),
                pairs
                    .iter()
                    .map(|pair| MultisigMember::new(pair.public_key().clone(), 1).expect("member"))
                    .collect(),
            )
            .expect("the largest policy within the bound");
            assert!(policy.canonical_encoded_len() <= MULTISIG_POLICY_MAX_ENCODED_BYTES_V1);
            let tx = TransactionBuilder::new(
                test_network_id(),
                AccountId::new_multisig(policy.clone()),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "maximal policy".to_string())])
            .sign_multisig_with_policy(&policy, pairs.iter().map(KeyPair::private_key));
            let limits = TransactionParameters::with_max_signatures(
                NonZeroU64::new(u64::try_from(largest).expect("N")).expect("N > 0"),
                NonZeroU64::new(10).expect("instructions"),
                NonZeroU64::new(4096).expect("bytecode"),
                NonZeroU64::new(MAX_TX_BYTES_FLOOR_V1).expect("floor"),
                NonZeroU64::new(MAX_TX_BYTES_FLOOR_V1).expect("decompressed"),
                NonZeroU16::new(8).expect("metadata depth"),
            );
            AcceptedTransaction::validate_with_now(
                &tx,
                &test_network_id(),
                Duration::from_secs(0),
                limits,
                &crypto_cfg,
                tx.creation_time(),
            )
            .unwrap_or_else(|error| panic!("{algorithm}: admitted at the floor: {error:?}"));
        }
    }
    /// Wrap proof attachments as transaction-level carriers without checking them.
    fn unvalidated_proof_carriers(
        attachments: &[ProofAttachment],
    ) -> iroha_data_model::transaction::SignedAttachmentsV1 {
        use iroha_data_model::transaction::signed_attachments::PlannedActionV1;
        let mut plan = iroha_data_model::transaction::SignedAttachmentPlanV1::new();
        for attachment in attachments {
            plan.push_action(
                PlannedActionV1::transaction_proof_unvalidated(attachment)
                    .expect("canonical wrapper"),
            );
        }
        plan.declare()
    }
    fn carrier_attachment(name: &str, proof: Vec<u8>) -> ProofAttachment {
        ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), proof),
            VerifyingKeyId::new("halo2/ipa", name),
        )
    }
    /// A proof attachment whose canonical wrapper frame has exactly `target` bytes.
    fn carrier_attachment_with_frame_len(target: usize) -> ProofAttachment {
        let mut proof_len = target / 2;
        loop {
            let attachment = carrier_attachment("vk_ceiling", vec![0x5a; proof_len]);
            let actual = norito::encode_canonical(&attachment)
                .expect("canonical wrapper")
                .len();
            if actual == target {
                return attachment;
            }
            proof_len = proof_len + target - actual;
        }
    }
    fn admit(
        tx: &SignedTransaction,
        limits: TransactionParameters,
    ) -> Result<(), AcceptTransactionFail> {
        AcceptedTransaction::validate_with_now(
            tx,
            &test_network_id(),
            std::time::Duration::from_secs(0),
            limits,
            &transaction_fixture_policy(),
            tx.creation_time(),
        )
    }
    #[test]
    fn signed_attachment_admission_preserves_original_local_cause_and_same_source_retry() {
        let (authority, key) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "original admission source".into())])
        .with_proof_attachments([carrier_attachment("original_admission", vec![1, 2, 3])])
        .expect("structurally valid carrier")
        .sign(key.private_key());
        let wire = norito::encode_canonical(&tx).unwrap();
        let signature = tx.signature().clone();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let mut prior = None;
        for full_admission in [false, true] {
            let failed = norito::with_decode_limits_scope(limits, || {
                if full_admission {
                    admit(&tx, TransactionParameters::default())
                } else {
                    validate_signed_attachments(&tx)
                }
            })
            .expect_err("actual carrier reader is refused");
            let original = failed
                .local_refusal()
                .expect("actual original owner")
                .clone();
            assert_eq!(
                original.kind(),
                norito::core::DecodeLocalRefusalKind::EnclosingLimit
            );
            assert!(
                matches!(original.resource_error(), norito::core::DecodeResourceError::TotalAllocationExceeded { attempted, limit: 0 } if attempted > 0)
            );
            if let Some(previous) = prior.replace(original.clone()) {
                assert_ne!(
                    previous, original,
                    "independent operations have distinct observers"
                );
            }
            let ExecutionAttemptError::Deferred(retained) =
                execution_attempt_from_admission_failure(failed)
            else {
                panic!("local admission cannot become a committed rejection");
            };
            assert_eq!(retained.decode_refusal(), Some(&original));
            assert!(retained.allocation_refusal().is_none());
            let vm = retained.into_vm_error();
            let retained = ExecutionDeferred::try_from_vm_error(vm).unwrap();
            assert_eq!(retained.decode_refusal(), Some(&original));
        }
        validate_signed_attachments(&tx)
            .expect("same original completes structural checking after scope retirement");
        assert_eq!(
            admit(&tx, TransactionParameters::default()),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            )),
            "the same source reaches the actual missing-route refusal after local capacity returns"
        );
        assert_eq!(norito::encode_canonical(&tx).unwrap(), wire);
        assert_eq!(tx.signature(), &signature);
    }

    #[test]
    fn advisory_transaction_proof_cannot_authorize_admission_or_execution() {
        let (authority, key) = gen_ed25519_account();
        let source = TransactionBuilder::new(
            test_network_id(),
            authority,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(
            Level::INFO,
            "advisory proof is not authority".into(),
        )])
        .with_proof_attachments([carrier_attachment("advisory_only", vec![1, 2, 3])])
        .expect("canonical signed carrier")
        .sign(key.private_key());
        source
            .validate_signed_attachments_v1()
            .expect("valid shape and context");
        source
            .verify_signature()
            .expect("genuine original signed carrier");
        // This unconditional predicate does not inspect backend availability or
        // proof validity: even a canonical carrier cannot establish the absent
        // consuming relation. The executor checks the same predicate before
        // optional metadata preverification or effects.
        let original_wire = norito::encode_canonical(&source).unwrap();
        let expected = SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 };
        assert_eq!(
            first_unsupported_attachment_operation(&source),
            Some(expected.clone())
        );
        assert_eq!(
            admit(&source, TransactionParameters::default()),
            Err(AcceptTransactionFail::SignedAttachments(expected))
        );
        assert!(!attachment_operation_is_supported(
            &ActionOperationV1::IvmProvedExecution
        ));
        assert_eq!(norito::encode_canonical(&source).unwrap(), original_wire);
    }

    #[test]
    fn missing_execution_relation_refuses_ivm_proved_carrier_and_keeps_binding_checks() {
        use iroha_data_model::transaction::{
            IvmProved, SignedAttachmentPlanV1, SignedAttachmentsV1,
            signed_attachments::PlannedActionV1,
        };
        let (authority, key) = gen_ed25519_account();
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(
            PlannedActionV1::ivm_proved_execution(&carrier_attachment(
                "unimplemented_execution_relation",
                vec![1, 2, 3],
            ))
            .expect("canonical carrier, not a valid execution proof"),
        );
        let source = TransactionBuilder::new(
            test_network_id(),
            authority,
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(50_000)),
        )
        .with_executable(Executable::IvmProved(IvmProved {
            bytecode: IvmBytecode::from_compiled(minimal_ivm_program(1)),
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"unimplemented execution events"),
            gas_policy_commitment: Hash::new(b"unimplemented execution gas"),
        }))
        .with_attachment_plan(plan)
        .expect("canonical bound execution carrier")
        .sign(key.private_key());
        source
            .validate_signed_attachments_v1()
            .expect("shape and intent binding do not establish execution validity");
        assert_eq!(
            first_unsupported_attachment_operation(&source),
            Some(SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 })
        );
        assert_eq!(
            admit(&source, TransactionParameters::default()),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            ))
        );

        // Re-sign changed carrier bytes without repairing their declared hash.
        // The existing canonical predicate still rejects the exact defect first.
        let mut changed = source.payload().clone();
        let (actions, mut occurrences) = changed.attachments.take().unwrap().into_parts();
        occurrences[0].bytes[0] ^= 1;
        changed.attachments = Some(SignedAttachmentsV1::from_parts_unvalidated(
            actions,
            occurrences,
        ));
        let changed = TransactionBuilder::from_payload(changed)
            .unwrap()
            .sign(key.private_key());
        assert_eq!(
            admit(&changed, TransactionParameters::default()),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::OccurrenceHashMismatch { index: 0 }
            ))
        );

        // A different signed nonce cannot reuse this action statement. Proved
        // outputs are intentionally normalized out; they need the absent verifier.
        let mut rebound = source.payload().clone();
        rebound.nonce = std::num::NonZeroU32::new(77);
        let expected = rebound.action_statement_digests_v1().unwrap()[0];
        let actual = source.attachments().unwrap().actions()[0].statement_digest;
        assert_ne!(
            expected, actual,
            "the changed nonce is an independent bound input"
        );
        let rebound = TransactionBuilder::from_payload(rebound)
            .unwrap()
            .sign(key.private_key());
        assert_eq!(
            admit(&rebound, TransactionParameters::default()),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::StatementBindingMismatch {
                    action_index: 0,
                    expected,
                    actual,
                }
            ))
        );
    }

    #[test]
    fn completed_signed_attachment_admission_keeps_exact_rejection_diagnostics() {
        use iroha_data_model::transaction::signed_attachments::ActionStatementDigestV1;
        let original = SignedAttachmentErrorV1::StatementBindingMismatch {
            action_index: 7,
            expected: ActionStatementDigestV1::new([0x35; 32]),
            actual: ActionStatementDigestV1::new([0x63; 32]),
        };
        let fail = AcceptTransactionFail::SignedAttachments(original.clone());
        assert!(fail.local_refusal().is_none());
        let fail = fail.into_execution_deferred().unwrap_err();
        assert!(matches!(
            &fail,
            AcceptTransactionFail::SignedAttachments(retained) if retained == &original
        ));
        let expected = format!("Signed attachments rejected: {original}");
        let ExecutionAttemptError::Rejected(TransactionRejectionReason::LimitCheck(actual)) =
            execution_attempt_from_admission_failure(fail)
        else {
            panic!("completed schema failure retains its rejection class");
        };
        assert_eq!(actual.reason, expected);
    }
    #[test]
    fn signed_attachment_schema_violations_are_rejected_at_admission() {
        use iroha_data_model::transaction::signed_attachments::{
            ActionAuthorityBindingV1, ActionIntentV1, ActionInvocationBindingV1,
            ActionPublicInputsDigestV1, ActionRoleV1, AttachmentKindV1, AttachmentRoleV1,
            PlannedActionV1, PlannedAttachmentV1, SignedAttachmentOccurrenceV1,
            SignedAttachmentPlanV1, SignedAttachmentsV1,
        };
        let (authority_id, kp) = gen_ed25519_account();
        let limits = TransactionParameters::default();
        let builder = || {
            TransactionBuilder::new(
                test_network_id(),
                authority_id.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "attachments".to_owned())])
        };
        let valid = builder()
            .with_proof_attachments([
                carrier_attachment("vk_a", vec![1, 2, 3]),
                carrier_attachment("vk_b", vec![4, 5, 6, 7]),
            ])
            .expect("two carriers")
            .sign(kp.private_key());
        validate_signed_attachments(&valid)
            .expect("valid carrier structure and statement bindings");
        assert_eq!(
            admit(&valid, limits),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            ))
        );

        // Sign a payload exactly as given: nothing is rebound or repaired.
        let sign = |payload: TransactionPayload| {
            TransactionBuilder::from_payload(payload)
                .expect("ordinary payload")
                .sign(kp.private_key())
        };
        let tampered =
            |change: &dyn Fn(&mut Vec<ActionIntentV1>, &mut Vec<SignedAttachmentOccurrenceV1>)| {
                let mut payload = valid.payload().clone();
                let (mut actions, mut occurrences) = payload
                    .attachments
                    .take()
                    .expect("attachments")
                    .into_parts();
                change(&mut actions, &mut occurrences);
                payload.attachments = Some(SignedAttachmentsV1::from_parts_unvalidated(
                    actions,
                    occurrences,
                ));
                sign(payload)
            };
        let rejection = |tx: &SignedTransaction| match admit(tx, limits) {
            Err(AcceptTransactionFail::SignedAttachments(error)) => error,
            other => panic!("expected a signed attachment rejection, got {other:?}"),
        };

        // Reorder.
        assert_eq!(
            rejection(&tampered(&|actions, _| actions.swap(0, 1))),
            SignedAttachmentErrorV1::ActionOutOfOrder {
                position: 0,
                action_index: 1
            }
        );
        assert_eq!(
            rejection(&tampered(&|_, occurrences| occurrences.swap(0, 1))),
            SignedAttachmentErrorV1::OccurrenceOutOfOrder {
                position: 0,
                index: 1
            }
        );
        // Substitute: another wrapped proof in a declared slot.
        let substitute = norito::encode_canonical(&carrier_attachment("vk_c", vec![9, 9, 9]))
            .expect("canonical wrapper");
        assert_eq!(
            rejection(&tampered(&|_, occurrences| {
                occurrences[0] = SignedAttachmentOccurrenceV1::new(
                    0,
                    AttachmentKindV1::Proof,
                    substitute.clone(),
                );
            })),
            SignedAttachmentErrorV1::ReferenceHashMismatch {
                action_index: 0,
                index: 0
            }
        );
        // Bytes changed under an unchanged occurrence header.
        assert_eq!(
            rejection(&tampered(&|_, occurrences| occurrences[1].bytes[60] ^= 1)),
            SignedAttachmentErrorV1::OccurrenceHashMismatch { index: 1 }
        );
        assert_eq!(
            rejection(&tampered(&|_, occurrences| occurrences[1].bytes.push(0))),
            SignedAttachmentErrorV1::OccurrenceLengthMismatch {
                index: 1,
                declared: u64::try_from(valid.attachments().unwrap().occurrences()[1].bytes.len())
                    .unwrap(),
                actual: valid.attachments().unwrap().occurrences()[1].bytes.len() + 1
            }
        );
        // Omit.
        assert_eq!(
            rejection(&tampered(&|_, occurrences| {
                occurrences.pop();
            })),
            SignedAttachmentErrorV1::MissingOccurrence {
                action_index: 1,
                index: 1
            }
        );
        // Duplicate.
        assert_eq!(
            rejection(&tampered(&|actions, _| {
                let first = actions[0].attachments[0];
                actions[1].attachments[0] = first;
            })),
            SignedAttachmentErrorV1::DuplicateReference {
                action_index: 1,
                index: 0
            }
        );
        let duplicated = builder()
            .with_signed_attachments(unvalidated_proof_carriers(&[
                carrier_attachment("vk_a", vec![1, 2, 3]),
                carrier_attachment("vk_a", vec![1, 2, 3]),
            ]))
            .sign(kp.private_key());
        assert_eq!(
            rejection(&duplicated),
            SignedAttachmentErrorV1::DuplicateProofContent {
                first: 0,
                second: 1
            }
        );
        // Unused declaration.
        assert_eq!(
            rejection(&tampered(&|_, occurrences| {
                occurrences.push(SignedAttachmentOccurrenceV1::new(
                    2,
                    AttachmentKindV1::Proof,
                    vec![0xEE; 8],
                ));
            })),
            SignedAttachmentErrorV1::UnreferencedOccurrence { index: 2 }
        );
        // Another declared type and role.
        assert_eq!(
            rejection(&tampered(&|actions, _| {
                actions[0].attachments[0].kind = AttachmentKindV1::KeyMaterial;
            })),
            SignedAttachmentErrorV1::ReferenceKindMismatch {
                action_index: 0,
                index: 0
            }
        );
        assert_eq!(
            rejection(&tampered(&|actions, _| {
                actions[0].attachments[0].role = AttachmentRoleV1::VerifyingKey;
            })),
            SignedAttachmentErrorV1::ReferenceRoleMismatch {
                action_index: 0,
                index: 0
            }
        );

        // Replay of a signed descriptor: the same actions and occurrences under
        // another nonce carry statement digests of another ordered intent.
        let mut lifted = valid.payload().clone();
        lifted.nonce = std::num::NonZeroU32::new(77);
        let expected = lifted
            .action_statement_digests_v1()
            .expect("statement digests")[0];
        assert_eq!(
            rejection(&sign(lifted)),
            SignedAttachmentErrorV1::StatementBindingMismatch {
                action_index: 0,
                expected,
                actual: valid.attachments().unwrap().actions()[0].statement_digest,
            }
        );

        // A native instruction action is well formed and bound, but no route
        // consumes its attachments yet.
        let log_wire_id = iroha_data_model::isi::instruction_wire_id(&InstructionBox::from(
            Log::new(Level::INFO, "attachments".to_owned()),
        ))
        .expect("Log is registered")
        .to_owned();
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(PlannedActionV1 {
            operation: ActionOperationV1::NativeInstruction(log_wire_id),
            role: ActionRoleV1::ProofEffect,
            authority: ActionAuthorityBindingV1::TransactionAuthority,
            invocation: ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            },
            public_inputs_digest: ActionPublicInputsDigestV1::new([0x5a; 32]),
            attachments: vec![PlannedAttachmentV1 {
                kind: AttachmentKindV1::Proof,
                role: AttachmentRoleV1::ActionProof,
                bytes: vec![0xAA; 48],
            }],
        });
        let native = builder()
            .with_attachment_plan(plan)
            .expect("schema-valid native action")
            .sign(kp.private_key());
        native
            .validate_signed_attachments_v1()
            .expect("the shared predicate accepts the declaration");
        assert_eq!(
            rejection(&native),
            SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
        );
        assert!(!super::attachment_operation_is_supported(
            &ActionOperationV1::TransactionProof
        ));
        assert!(!super::attachment_operation_is_supported(
            &ActionOperationV1::IvmProvedExecution
        ));
        assert!(!super::attachment_operation_is_supported(
            &native.attachments().unwrap().actions()[0].operation
        ));
        assert_eq!(
            super::first_unsupported_attachment_operation(&valid),
            Some(SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 })
        );
    }
    #[test]
    fn ceiling_sized_carrier_passes_size_checks_but_requires_an_authoritative_route() {
        use iroha_data_model::transaction::signed_attachments::SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1;
        let (authority_id, kp) = gen_ed25519_account();
        let signed_with = |attachment: &ProofAttachment| {
            TransactionBuilder::new(
                test_network_id(),
                authority_id.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "ceiling".to_owned())])
            .with_signed_attachments(unvalidated_proof_carriers(std::slice::from_ref(attachment)))
            .sign(kp.private_key())
        };
        // The committed defaults: a 10 MiB transaction and 10 MiB of attachment bytes.
        let defaults = TransactionParameters::default();

        let at_ceiling = signed_with(&carrier_attachment_with_frame_len(
            SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1,
        ));
        let occurrence_bytes = at_ceiling
            .attachments()
            .expect("attachments")
            .total_occurrence_bytes();
        assert_eq!(occurrence_bytes, SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1);
        let framed_len = norito::encode_canonical(&at_ceiling)
            .expect("canonical frame")
            .len();
        assert!(
            u64::try_from(framed_len).unwrap() <= defaults.max_tx_bytes().get(),
            "a ceiling-sized occurrence must fit the transaction cap"
        );
        validate_signed_attachments(&at_ceiling)
            .expect("a ceiling-sized occurrence has valid structure and bindings");
        assert_eq!(
            admit(&at_ceiling, defaults),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            )),
            "all size checks pass; only the authoritative consuming route is absent"
        );

        let one_over = signed_with(&carrier_attachment_with_frame_len(
            SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1 + 1,
        ));
        assert_eq!(
            admit(&one_over, defaults),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::OccurrenceTooLarge {
                    index: 0,
                    actual: SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1 + 1,
                    maximum: SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1,
                }
            ))
        );

        // The complete framed transaction is measured against the committed cap.
        let limits_with = |max_tx_bytes: usize, max_decompressed_bytes: usize| {
            TransactionParameters::with_max_signatures(
                defaults.max_signatures(),
                defaults.max_instructions(),
                defaults.ivm_bytecode_size(),
                NonZeroU64::new(u64::try_from(max_tx_bytes).unwrap()).unwrap(),
                NonZeroU64::new(u64::try_from(max_decompressed_bytes).unwrap()).unwrap(),
                defaults.max_metadata_depth(),
            )
        };
        assert_eq!(
            admit(&at_ceiling, limits_with(framed_len, occurrence_bytes)),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            )),
            "exactly the transaction cap and attachment byte budget pass before route refusal"
        );
        match admit(&at_ceiling, limits_with(framed_len - 1, occurrence_bytes)) {
            Err(AcceptTransactionFail::TransactionLimit(limit)) => {
                assert!(limit.reason.contains("Transaction size"), "{limit:?}");
            }
            other => panic!("expected the transaction cap to refuse, got {other:?}"),
        }
        match admit(&at_ceiling, limits_with(framed_len, occurrence_bytes - 1)) {
            Err(AcceptTransactionFail::TransactionLimit(limit)) => {
                assert!(limit.reason.contains("attachments expand"), "{limit:?}");
            }
            other => panic!("expected the attachment byte budget to refuse, got {other:?}"),
        }
    }
    #[test]
    fn ceiling_sized_raw_native_proof_passes_every_size_check_and_lacks_only_a_route() {
        use iroha_data_model::transaction::signed_attachments::{
            ActionAuthorityBindingV1, ActionInvocationBindingV1, ActionPublicInputsDigestV1,
            ActionRoleV1, AttachmentKindV1, AttachmentRoleV1, PlannedActionV1, PlannedAttachmentV1,
            SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1, SignedAttachmentPlanV1,
        };
        let (authority_id, kp) = gen_ed25519_account();
        let defaults = TransactionParameters::default();
        let log = || Log::new(Level::INFO, "ceiling".to_owned());
        let log_wire_id = iroha_data_model::isi::instruction_wire_id(&InstructionBox::from(log()))
            .expect("Log is registered")
            .to_owned();
        // One native action whose single occurrence is a raw proof of exactly
        // the 9,437,184-byte proof ceiling: no wrapper counts toward it.
        let mut plan = SignedAttachmentPlanV1::new();
        plan.push_action(PlannedActionV1 {
            operation: ActionOperationV1::NativeInstruction(log_wire_id),
            role: ActionRoleV1::ProofEffect,
            authority: ActionAuthorityBindingV1::TransactionAuthority,
            invocation: ActionInvocationBindingV1::Direct {
                instruction_index: 0,
            },
            public_inputs_digest: ActionPublicInputsDigestV1::new([0x5a; 32]),
            attachments: vec![PlannedAttachmentV1 {
                kind: AttachmentKindV1::Proof,
                role: AttachmentRoleV1::ActionProof,
                bytes: vec![0x5a; SIGNED_ATTACHMENT_OCCURRENCE_MAX_BYTES_V1],
            }],
        });
        let raw_ceiling = TransactionBuilder::new(
            test_network_id(),
            authority_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([log()])
        .with_attachment_plan(plan)
        .expect("a ceiling-sized raw proof is schema-valid")
        .sign(kp.private_key());
        assert_eq!(
            raw_ceiling
                .attachments()
                .expect("attachments")
                .total_occurrence_bytes(),
            9_437_184
        );
        let framed_len = norito::encode_canonical(&raw_ceiling)
            .expect("canonical frame")
            .len();
        assert!(
            u64::try_from(framed_len).unwrap() <= defaults.max_tx_bytes().get(),
            "a ceiling-sized raw proof must fit the 10 MiB transaction cap"
        );
        raw_ceiling
            .validate_signed_attachments_v1()
            .expect("the shared predicate accepts the ceiling-sized declaration");
        // The transaction cap and the schema admit it. The node refuses it only
        // because no executor route consumes a native instruction action yet
        // (`attachment_operation_is_supported`, TODO(I.2, I.3)).
        assert_eq!(
            admit(&raw_ceiling, defaults),
            Err(AcceptTransactionFail::SignedAttachments(
                SignedAttachmentErrorV1::UnsupportedOperation { action_index: 0 }
            ))
        );
    }
    #[test]
    fn attachments_decompressed_limit_enforced() {
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let proof = ProofBox::new("halo2/ipa".into(), vec![0u8; 192]);
        let vk_id = VerifyingKeyId::new("halo2/ipa", "vk_limit");
        let attachment = ProofAttachment::new_ref("halo2/ipa".into(), proof, vk_id);
        let attachments = vec![attachment];
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "proof".to_string())])
        .with_proof_attachments(attachments)
        .expect("valid proof carriers")
        .sign(kp.private_key());
        let limits = TransactionParameters::with_max_signatures(
            NonZeroU64::new(1).unwrap(),
            NonZeroU64::new(10).unwrap(),
            NonZeroU64::new(4096).unwrap(),
            NonZeroU64::new(1_048_576).unwrap(),
            NonZeroU64::new(128).unwrap(),
            NonZeroU16::new(8).unwrap(),
        );
        let crypto_cfg = transaction_fixture_policy();
        let err = AcceptedTransaction::validate_with_now(
            &tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            tx.creation_time(),
        )
        .expect_err("attachments exceeding max_decompressed_bytes must be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("attachments expand"),
                    "expected max_decompressed_bytes rejection, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn malformed_proof_attachments_rejected_at_transaction_admission() {
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let crypto_cfg = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        let mut zero_vk_commitment = ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            VerifyingKeyId::new("halo2/ipa", "vk_admission"),
        );
        zero_vk_commitment.vk_commitment = Some([0u8; 32]);
        let mut zero_envelope_hash = ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            VerifyingKeyId::new("halo2/ipa", "vk_admission"),
        );
        zero_envelope_hash.envelope_hash = Some([0u8; 32]);
        let mut forged_envelope_hash = ProofAttachment::new_ref(
            "halo2/ipa".into(),
            ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
            VerifyingKeyId::new("halo2/ipa", "vk_admission"),
        );
        let mut forged_hash: [u8; 32] =
            iroha_crypto::Hash::new(&forged_envelope_hash.proof.bytes).into();
        forged_hash[0] ^= 0x80;
        forged_envelope_hash.envelope_hash = Some(forged_hash);
        assert!(matches!(
            TransactionBuilder::new(
                test_network_id(),
                authority_id.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_proof_attachments(Vec::new()),
            Err(SignedAttachmentErrorV1::NoActions)
        ));
        let cases = [
            (
                "proof-backend-mismatch",
                vec![ProofAttachment::new_ref(
                    "halo2/ipa".into(),
                    ProofBox::new("stark/fri".into(), vec![1, 2, 3]),
                    VerifyingKeyId::new("halo2/ipa", "vk_admission"),
                )],
                "proof.backend",
            ),
            (
                "nonportable-vk-ref-name",
                vec![ProofAttachment::new_ref(
                    "halo2/ipa".into(),
                    ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
                    VerifyingKeyId::new("halo2/ipa", "VkAdmission"),
                )],
                "vk_ref",
            ),
            (
                "empty-proof-bytes",
                vec![ProofAttachment::new_ref(
                    "halo2/ipa".into(),
                    ProofBox::new("halo2/ipa".into(), Vec::new()),
                    VerifyingKeyId::new("halo2/ipa", "vk_admission"),
                )],
                "proof.bytes",
            ),
            (
                "zero-vk-commitment",
                vec![zero_vk_commitment],
                "vk_commitment",
            ),
            (
                "zero-envelope-hash",
                vec![zero_envelope_hash],
                "envelope_hash",
            ),
            (
                "forged-envelope-hash",
                vec![forged_envelope_hash],
                "envelope_hash",
            ),
        ];
        for (label, attachments, expected_reason) in cases {
            let tx = TransactionBuilder::new(
                test_network_id(),
                authority_id.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, format!("proof-{label}"))])
            .with_signed_attachments(unvalidated_proof_carriers(&attachments))
            .sign(kp.private_key());
            let err = AcceptedTransaction::validate_with_now(
                &tx,
                &test_network_id(),
                Duration::from_secs(0),
                limits,
                &crypto_cfg,
                tx.creation_time(),
            )
            .expect_err("malformed proof attachment must be rejected at admission");
            match err {
                AcceptTransactionFail::SignedAttachments(
                    SignedAttachmentErrorV1::MalformedProofCarrier { index: 0, reason },
                ) => {
                    assert!(
                        reason.contains(expected_reason),
                        "case {label}: expected reason to contain {expected_reason}, got {reason}"
                    );
                }
                other => {
                    panic!("case {label}: expected a malformed proof carrier, got {other:?}")
                }
            }
        }
    }
    #[test]
    fn accept_transaction_requires_expires_at_height_when_configured() {
        use iroha_data_model::isi::Log;
        use iroha_logger::Level;
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "ttl".into())])
        .sign(kp.private_key());
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            default_limits.max_signatures(),
            default_limits.max_instructions(),
            default_limits.ivm_bytecode_size(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        )
        .with_ingress_enforcement(true, false);
        let crypto_cfg = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(tx.creation_time());
        let err = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("transactions must provide expires_at_height when required");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("expires_at_height"),
                    "expected expires_at_height failure, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn accept_transaction_requires_tx_sequence_when_configured() {
        use iroha_data_model::isi::Log;
        use iroha_logger::Level;
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "seq".into())])
        .sign(kp.private_key());
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            default_limits.max_signatures(),
            default_limits.max_instructions(),
            default_limits.ivm_bytecode_size(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        )
        .with_ingress_enforcement(false, true);
        let crypto_cfg = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(tx.creation_time());
        let err = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("transactions must provide tx_sequence when required");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("tx_sequence"),
                    "expected tx_sequence failure, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn sealed_commitment_reads_the_authority_key_and_keeps_its_refusal_messages() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let ed25519 = checked_fixture_keypair(vec![0x55; 32], Algorithm::Ed25519);
        let secp256k1 = checked_fixture_keypair(vec![0x56; 32], Algorithm::Secp256k1);
        let limits = TransactionParameters::default();
        let ed25519_only = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let both =
            CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519, Algorithm::Secp256k1]).unwrap();
        let payload = |authority: AccountId| {
            SealedTransactionCommitmentPayload::new(
                test_network_id(),
                authority,
                Hash::new(b"sealed authority key"),
                2,
                9,
                None,
            )
        };
        let sealed = |signer: &KeyPair| {
            SignedSealedTransactionCommitment::sign(
                payload(AccountId::new(signer.public_key().clone())),
                signer.private_key(),
            )
        };
        // A commitment whose carried key does not bind its authority, assembled as a decoder
        // does: `sign` refuses to build one.
        let unbound = |authority: AccountId, signer: &KeyPair| {
            let payload = payload(authority);
            SignedSealedTransactionCommitment::new(
                iroha_crypto::SignatureOf::try_new(signer.private_key(), &payload).unwrap(),
                payload,
                iroha_data_model::account::AuthorityWitness::try_from_key(signer.public_key())
                    .unwrap(),
            )
        };
        let refusal = |commitment: &SignedSealedTransactionCommitment,
                       policy: &CryptoAdmissionPolicyV1| {
            match validate_sealed_commitment_stateless(
                commitment,
                &test_network_id(),
                limits,
                policy,
            ) {
                Err(AcceptTransactionFail::TransactionLimit(error)) => error.reason,
                other => panic!("expected a transaction limit refusal, got {other:?}"),
            }
        };
        let not_permitted = format!(
            "sealed commitment signing algorithm {} is not permitted by the committed crypto admission policy",
            Algorithm::Secp256k1
        );
        // A single-key authority: the accessor's key is admitted, decoded and then verified.
        let single = sealed(&ed25519);
        assert_eq!(
            single
                .authority_key()
                .expect("a single-key authority has a key")
                .single_public_key()
                .expect("the bound key decodes"),
            *ed25519.public_key()
        );
        validate_sealed_commitment_stateless(&single, &test_network_id(), limits, &ed25519_only)
            .expect("an admitted single-key authority is accepted");
        let secp_single = sealed(&secp256k1);
        assert_eq!(refusal(&secp_single, &ed25519_only), not_permitted);
        // A multisig authority is refused by its class, before any member is read.
        let multisig = AccountId::new_multisig(
            MultisigPolicy::new(
                1,
                vec![
                    MultisigMember::new(ed25519.public_key().clone(), 1).unwrap(),
                    MultisigMember::new(secp256k1.public_key().clone(), 1).unwrap(),
                ],
            )
            .unwrap(),
        );
        let multisig = unbound(multisig, &ed25519);
        let multisig_refusal = format!(
            "sealed commitment carrier refuses its authority: {}",
            TransactionSignatureError::UnsupportedMultisigAuthority
        );
        assert_eq!(refusal(&multisig, &ed25519_only), multisig_refusal);
        assert_eq!(refusal(&multisig, &both), multisig_refusal);
        // A protocol authority never signs.
        let protocol = unbound(
            AccountId::protocol(
                iroha_data_model::account::protocol_domains::test_only::PROTOCOL_ACCOUNT,
                &[b"sealed carrier"],
            ),
            &ed25519,
        );
        // A single-key authority whose carried key is another key's.
        let mismatched = unbound(AccountId::new(secp256k1.public_key().clone()), &ed25519);
        assert_eq!(
            refusal(&mismatched, &both),
            TransactionSignatureError::AuthorityWitnessMismatch.to_string()
        );
        assert_eq!(
            refusal(&protocol, &both),
            format!(
                "sealed commitment carrier refuses its authority: {}",
                TransactionSignatureError::ProtocolAuthority
            )
        );
        // Lane merging must reject both authority classes before computing an identity.
        for commitment in [&multisig, &protocol] {
            assert!(matches!(
                sealed_commitment_checks_before_identity(commitment, &test_network_id(), &both),
                Err(AcceptTransactionFail::TransactionLimit(error))
                    if error.reason == refusal(commitment, &both)
            ));
        }
    }
    /// A sealed commitment whose signed payload this node could not encode defers; it is
    /// never the limit rejection a forged signature gets (`specs/account_id_commitment.md`
    /// section 9.4, B5).
    #[test]
    fn sealed_commitment_verification_defers_when_this_node_cannot_encode_it() {
        let key = checked_fixture_keypair(vec![0x55; 32], Algorithm::Secp256k1);
        let commitment = SignedSealedTransactionCommitment::sign(
            SealedTransactionCommitmentPayload::new(
                test_network_id(),
                AccountId::new(key.public_key().clone()),
                Hash::new(b"sealed encode allowance"),
                2,
                9,
                None,
            ),
            key.private_key(),
        );
        let limits = TransactionParameters::default();
        let policy = transaction_fixture_policy();
        let check = || {
            validate_sealed_commitment_stateless(&commitment, &test_network_id(), limits, &policy)
        };
        assert_eq!(
            under_an_encode_allowance(0, check),
            Err(AcceptTransactionFail::MessageUnencoded(
                ivm::error::ExecutionDeferral::ActiveMemoryCapacity
            ))
        );
        check().expect("outside a scope the commitment verifies");
    }
    #[test]
    fn sealed_commitment_refuses_a_foreign_key_or_variant_before_algorithm_admission() {
        use iroha_data_model::{
            account::{
                AuthorityWitness, AuthorityWitnessMember, AuthorityWitnessPolicy, SignerKeyError,
            },
            crypto_admission_policy::CryptoAdmissionPolicyV1,
        };
        let owner = checked_fixture_keypair(vec![0x51; 32], Algorithm::Secp256k1);
        let other = checked_fixture_keypair(vec![0x52; 32], Algorithm::Secp256k1);
        let payload = SealedTransactionCommitmentPayload::new(
            test_network_id(),
            AccountId::new(owner.public_key().clone()),
            Hash::new(b"sealed binding"),
            2,
            9,
            None,
        );
        let (algorithm, key) = other.public_key().borrowed_parts().unwrap();
        let foreign = AuthorityWitness::single(algorithm, key.to_vec());
        let policy = AuthorityWitness::Multisig(AuthorityWitnessPolicy::new(
            1,
            1,
            vec![AuthorityWitnessMember::new(algorithm, key.to_vec(), 1)],
        ));
        let malformed = AuthorityWitness::single(algorithm, Vec::new());
        let mismatch = TransactionSignatureError::AuthorityWitnessMismatch.to_string();
        let malformed_reason = format!(
            "sealed commitment authority key is malformed: {}",
            SignerKeyError::MalformedKey
        );
        let denied = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let allowed = transaction_fixture_policy();
        for (witness, reason) in [
            (foreign, &mismatch),
            (policy, &mismatch),
            (malformed, &malformed_reason),
        ] {
            // The signature verifies under the foreign key. Binding must fail even when
            // the algorithm would otherwise be allowed, and precede a policy refusal.
            let commitment = SignedSealedTransactionCommitment::new(
                checked_signature_of(other.private_key(), &payload),
                payload.clone(),
                witness,
            );
            for admission in [&allowed, &denied] {
                assert_eq!(
                    validate_sealed_commitment_stateless(
                        &commitment,
                        &test_network_id(),
                        TransactionParameters::default(),
                        admission,
                    ),
                    Err(AcceptTransactionFail::TransactionLimit(
                        TransactionLimitError {
                            reason: reason.clone(),
                        }
                    ))
                );
            }
        }
    }
    #[test]
    fn sealed_commitment_requires_original_policy_before_real_signature_verification() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let key = checked_fixture_keypair(vec![0x53; 32], Algorithm::Secp256k1);
        let authority = AccountId::new(key.public_key().clone());
        let original = SealedTransactionCommitmentPayload::new(
            test_network_id(),
            authority.clone(),
            Hash::new(b"sealed original policy"),
            2,
            9,
            None,
        );
        let commitment =
            SignedSealedTransactionCommitment::sign(original.clone(), key.private_key());
        commitment
            .verify_signature()
            .expect("actual canonical verifier");
        let denied = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let allowed = transaction_fixture_policy();
        let limits = TransactionParameters::default();
        assert!(
            matches!(validate_sealed_commitment_stateless(&commitment, &test_network_id(), limits, &denied),
            Err(AcceptTransactionFail::TransactionLimit(error)) if error.reason.contains("not permitted by the committed crypto admission policy"))
        );
        validate_sealed_commitment_stateless(&commitment, &test_network_id(), limits, &allowed)
            .unwrap();
        let other = checked_fixture_keypair(vec![0x54; 32], Algorithm::Secp256k1);
        // Keep the bound witness so the bad signature reaches verification.
        let forged = SignedSealedTransactionCommitment::new(
            checked_signature_of(other.private_key(), &original),
            original,
            commitment.authority_key().unwrap().to_witness(),
        );
        assert!(
            matches!(validate_sealed_commitment_stateless(&forged, &test_network_id(), limits, &allowed),
            Err(AcceptTransactionFail::TransactionLimit(error)) if error.reason.contains("signature verification failed"))
        );
        let entrypoint = TransactionEntrypoint::SealedCommitment(commitment);
        assert!(
            AcceptedTransaction::validate_entrypoint_with_now(
                &entrypoint,
                &test_network_id(),
                Duration::ZERO,
                limits,
                &denied,
                Duration::ZERO
            )
            .is_err()
        );
        AcceptedTransaction::validate_entrypoint_with_now(
            &entrypoint,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &allowed,
            Duration::ZERO,
        )
        .unwrap();
    }

    #[test]
    fn prechecked_signature_cannot_override_original_policy_and_preserves_backend_cause() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let key = checked_fixture_keypair(vec![0x55; 32], Algorithm::Secp256k1);
        let signed = TransactionBuilder::new(
            test_network_id(),
            AccountId::new(key.public_key().clone()),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "original policy precheck".into())])
        .sign(key.private_key());
        let denied = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let allowed = transaction_fixture_policy();
        let validate = |policy, result| {
            AcceptedTransaction::validate_with_now_and_signature_check(
                Candidate::bare(&signed),
                &test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                policy,
                signed.creation_time(),
                match result {
                    Ok(()) => SignatureCheck::Verified(VerifiedSignature::verify_for_test(&signed)),
                    Err(error) => SignatureCheck::Failed(error),
                },
            )
        };
        assert!(
            matches!(validate(&denied, Ok(())), Err(AcceptTransactionFail::SignatureVerification(error))
            if error.code == SignatureRejectionCode::AlgorithmNotPermitted)
        );
        validate(
            &allowed,
            AcceptedTransaction::signature_verification_result(&signed),
        )
        .unwrap();
        // This verifies transport of the typed precomputed result, not absence of a backend
        // in Core's feature-unified binary. Real absent-backend controls live in Crypto/model.
        let original = iroha_crypto::UnsupportedImplementation {
            algorithm: Algorithm::Secp256k1,
            operation: iroha_crypto::CryptoOperation::VerifySignature,
        };
        let error = validate(
            &allowed,
            Err(TransactionSignatureError::UnsupportedImplementation(
                original,
            )),
        )
        .unwrap_err();
        let expected = ivm::error::ExecutionDeferral::CryptoImplementationUnavailable(original);
        let deferred = error.into_execution_deferred().unwrap();
        assert_eq!(deferred.reason(), expected);
        assert!(deferred.allocation_refusal().is_none());
        assert!(
            matches!(execution_attempt_from_admission_failure(AcceptTransactionFail::CryptoImplementationUnavailable(original)),
            ExecutionAttemptError::Deferred(owner) if owner.reason() == expected && owner.allocation_refusal().is_none())
        );
    }

    #[test]
    fn borrowed_entrypoint_preserves_committed_policy_with_or_without_signature_precheck() {
        use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
        let key = checked_fixture_keypair(vec![0x57; 32], Algorithm::Secp256k1);
        let mut builder = TransactionBuilder::new(
            test_network_id(),
            AccountId::new(key.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "entrypoint original policy".into())]);
        builder.set_creation_time(Duration::from_millis(1_000));
        let signed = builder.sign(key.private_key());
        signed.verify_signature().unwrap();
        let now = signed.creation_time();
        let wire = signed.encode_wire_v1().unwrap();
        let receipt = Some(VerifiedSignature::verify_for_test(&signed));
        let entrypoint = TransactionEntrypoint::External(signed);
        let denied = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let allowed = transaction_fixture_policy();
        for prechecked in [None, receipt] {
            let accept = |policy: &CryptoAdmissionPolicyV1, network: &NetworkId| {
                AcceptedTransaction::accept_borrowed_entrypoint_at_time(
                    &entrypoint,
                    network,
                    Duration::ZERO,
                    TransactionParameters::default(),
                    policy,
                    now,
                    prechecked,
                )
                .map(|_| ())
            };
            assert!(matches!(
                accept(&denied, &test_network_id()),
                Err(AcceptTransactionFail::SignatureVerification(error))
                    if error.code == SignatureRejectionCode::AlgorithmNotPermitted
            ));
            accept(&allowed, &test_network_id()).unwrap();
            let wrong_network =
                crate::unit_test_support::synthetic_network_id("wrong entrypoint network");
            assert!(matches!(
                accept(&allowed, &wrong_network),
                Err(AcceptTransactionFail::TransactionDomainMismatch(_))
            ));
        }
        let TransactionEntrypoint::External(retained) = entrypoint else {
            unreachable!()
        };
        assert_eq!(retained.encode_wire_v1().unwrap(), wire);
        retained.verify_signature().unwrap();
    }
    #[test]
    fn a_completed_admission_verdict_stays_a_rejection() {
        assert!(matches!(
            execution_attempt_from_admission_failure(
                AcceptTransactionFail::TransactionLimit(TransactionLimitError {
                    reason: "completed limit verdict".into(),
                })
            ),
            ExecutionAttemptError::Rejected(TransactionRejectionReason::LimitCheck(error))
                if error.reason == "completed limit verdict"
        ));
    }
    #[test]
    fn signature_verification_result_reports_invalid_signature() {
        use std::time::Duration;
        let (authority_id, kp) = gen_ed25519_account();
        let (other_id, other_kp) = gen_ed25519_account();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sig".into())])
        .sign(kp.private_key());
        // A re-attributed copy keeps the original witness, which does not bind the new
        // authority: step W4 refuses it before any signature.
        assert_eq!(
            AcceptedTransaction::signature_verification_result(
                &tx.clone().with_authority(other_id)
            ),
            Err(TransactionSignatureError::AuthorityWitnessMismatch)
        );
        let mut tampered = tx;
        tampered.set_signature(TransactionSignature(checked_signature_of(
            other_kp.private_key(),
            tampered.payload(),
        )));
        let err =
            AcceptedTransaction::signature_verification_result(&tampered).expect_err("must fail");
        assert!(matches!(err, TransactionSignatureError::CryptoError(_)));
        let now = tampered.creation_time();
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let result = AcceptedTransaction::validate_with_now(
            &tampered,
            &test_network_id(),
            Duration::ZERO,
            limits,
            &crypto_cfg,
            now,
        );
        assert!(matches!(
            result,
            Err(AcceptTransactionFail::SignatureVerification(err))
                if err.code == SignatureRejectionCode::InvalidSignature
        ));
    }
    #[test]
    fn retired_heartbeat_string_marker_is_rejected() {
        use std::time::Duration;
        let signer = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let authority = AccountId::new(signer.public_key().clone());
        let mut metadata = Metadata::default();
        metadata.insert(HEARTBEAT_METADATA_NAME.clone(), Json::new("true"));
        let tx = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .sign(signer.private_key());
        let tx_params = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let error = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            tx_params,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("retired string heartbeat marker must be rejected");
        assert!(matches!(
            error,
            AcceptTransactionFail::TransactionLimit(limit)
                if limit.reason.contains("sumeragi_heartbeat")
                    && limit.reason.contains("retired")
        ));
    }
    #[test]
    fn retired_heartbeat_false_marker_is_rejected() {
        use std::time::Duration;
        let signer = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let authority = AccountId::new(signer.public_key().clone());
        let mut metadata = Metadata::default();
        metadata.insert(HEARTBEAT_METADATA_NAME.clone(), Json::new(false));
        let tx = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .sign(signer.private_key());
        let tx_params = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let err = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            tx_params,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("false heartbeat marker should be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("sumeragi_heartbeat"),
                    "expected heartbeat marker rejection, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn retired_heartbeat_arbitrary_marker_is_rejected() {
        use std::time::Duration;
        let signer = checked_random_tx_keypair_with_algorithm(Algorithm::Ed25519);
        let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
        let authority = AccountId::new(signer.public_key().clone());
        let mut metadata = Metadata::default();
        metadata.insert(HEARTBEAT_METADATA_NAME.clone(), Json::new("nope"));
        let tx = TransactionBuilder::new_with_time_source(
            test_network_id(),
            authority,
            &time_source,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .sign(signer.private_key());
        let tx_params = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let err = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::ZERO,
            tx_params,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("invalid heartbeat marker should be rejected");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("sumeragi_heartbeat"),
                    "expected heartbeat marker rejection, got {limit:?}"
                );
            }
            other => panic!("expected TransactionLimit failure, got {other:?}"),
        }
    }
    #[test]
    fn retired_heartbeat_marker_rejects_non_empty_transactions() {
        use iroha_data_model::isi::Log;
        use iroha_logger::Level;
        use std::time::Duration;
        let (authority_id, kp) = gen_account_in("wonderland");
        let mut metadata = Metadata::default();
        metadata.insert(HEARTBEAT_METADATA_NAME.clone(), Json::new(true));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .with_metadata(metadata)
        .sign(kp.private_key());
        let limits = TransactionParameters::default();
        let crypto_cfg = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(tx.creation_time());
        let err = AcceptedTransaction::accept_with_time_source(
            tx,
            &test_network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect_err("retired heartbeat marker must reject a non-empty transaction");
        match err {
            AcceptTransactionFail::TransactionLimit(limit) => {
                assert!(
                    limit.reason.contains("sumeragi_heartbeat") && limit.reason.contains("retired"),
                    "expected heartbeat rejection, got {limit:?}"
                );
            }
            other => panic!("expected retired heartbeat rejection, got {other:?}"),
        }
    }
    include!("tx_height_expiry_inline_tests.rs");
    #[test]
    fn sequence_not_increasing_is_rejected_by_state() {
        use iroha_data_model::{isi::Log, transaction::TransactionBuilder};
        use iroha_logger::Level;
        use iroha_model_base::metadata::Metadata;
        use iroha_primitives::json::Json;
        use std::time::Duration;
        let (mut world, authority_id, kp) = world_with_authority("wonderland");
        world.tx_sequences.insert(authority_id.clone(), 5);

        let chain: ChainId = "seq-check-chain".parse().unwrap();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        config
            .genesis_parameters
            .push(iroha_data_model::parameter::Parameter::Transaction(
                iroha_data_model::parameter::system::TransactionParameter::RequireSequence(true),
            ));
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply signed genesis with sequence enforcement");
        assert!(
            chain
                .state()
                .view()
                .world()
                .parameters()
                .transaction()
                .require_sequence,
            "the original signed genesis must retain the requested sequence policy"
        );
        assert_eq!(
            chain.state().view().world().tx_sequences.get(&authority_id),
            Some(&5),
            "original signed genesis must retain the independently seeded previous sequence"
        );
        let mut metadata = Metadata::default();
        metadata.insert(
            iroha_model_base::name::Name::from_str("tx_sequence").unwrap(),
            Json::from(5_u64),
        );
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "seq".into())])
        .with_metadata(metadata)
        .sign(kp.private_key());
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            default_limits.max_signatures(),
            default_limits.max_instructions(),
            default_limits.ivm_bytecode_size(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        )
        .with_ingress_enforcement(false, true);
        let crypto_cfg = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("stateless sequence checks should pass when metadata present");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has a certified execution result")
            .1
            .result
            .0
            .clone();
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                assert!(
                    msg.contains("sequence"),
                    "expected sequence rejection, got {msg}"
                );
            }
            other => panic!(
                "expected Validation::NotPermitted for non-increasing sequence, got {other:?}"
            ),
        }
        assert_eq!(
            chain.state().view().world().tx_sequences.get(&authority_id),
            Some(&5),
            "a rejected signed transaction must not advance the committed sequence"
        );
    }
    #[test]
    fn sequence_increasing_is_accepted_by_state() {
        use iroha_data_model::{isi::Log, transaction::TransactionBuilder};
        use iroha_logger::Level;
        use iroha_model_base::metadata::Metadata;
        use iroha_primitives::json::Json;
        use std::time::Duration;
        let (mut world, authority_id, kp) = world_with_authority("wonderland");
        world.tx_sequences.insert(authority_id.clone(), 5);

        let chain: ChainId = "seq-accept-chain".parse().unwrap();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 1_000);
        config.chain_id = chain;
        config
            .genesis_parameters
            .push(iroha_data_model::parameter::Parameter::Transaction(
                iroha_data_model::parameter::system::TransactionParameter::RequireSequence(true),
            ));
        let mut chain = crate::sumeragi::test_chain::CertifiedTestChain::start(config)
            .expect("apply signed genesis with sequence enforcement");
        assert!(
            chain
                .state()
                .view()
                .world()
                .parameters()
                .transaction()
                .require_sequence,
            "the original signed genesis must retain the requested sequence policy"
        );
        assert_eq!(
            chain.state().view().world().tx_sequences.get(&authority_id),
            Some(&5),
            "original signed genesis must retain the independently seeded previous sequence"
        );
        let mut metadata = Metadata::default();
        metadata.insert(
            iroha_model_base::name::Name::from_str("tx_sequence").unwrap(),
            Json::from(6_u64),
        );
        let tx = TransactionBuilder::new(
            chain.network_id(),
            authority_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "seq".into())])
        .with_metadata(metadata)
        .sign(kp.private_key());
        let default_limits = TransactionParameters::default();
        let limits = TransactionParameters::with_max_signatures(
            default_limits.max_signatures(),
            default_limits.max_instructions(),
            default_limits.ivm_bytecode_size(),
            default_limits.max_tx_bytes(),
            default_limits.max_decompressed_bytes(),
            default_limits.max_metadata_depth(),
        )
        .with_ingress_enforcement(false, true);
        let crypto_cfg = transaction_fixture_policy();
        let time_source = TimeSource::new_fixed(tx.creation_time());
        let _accepted = AcceptedTransaction::accept_with_time_source(
            tx.clone(),
            &chain.network_id(),
            Duration::from_secs(0),
            limits,
            &crypto_cfg,
            &time_source,
        )
        .expect("stateless sequence checks should pass when metadata present");
        chain.commit(vec![tx]);
        let committed = chain.committed(2);
        let result = committed
            .block()
            .network_output_at(0)
            .expect("original transaction has a certified execution result")
            .1
            .result
            .0
            .clone();
        result.expect("sequence should be accepted");
        let updated = chain
            .state()
            .view()
            .world()
            .tx_sequences
            .get(&authority_id)
            .copied()
            .expect("sequence entry must exist");
        assert_eq!(updated, 6);
    }
    #[test]
    fn custom_parameter_cannot_disable_committed_ivm_cycle_ceiling() {
        use iroha_data_model::parameter::{
            Parameter,
            custom::{CustomParameter, CustomParameterId},
        };
        use iroha_model_base::name::Name;
        use iroha_primitives::json::Json;
        let mut fixture = IvmAdmissionFixture::new();
        let mut pipeline = fixture.state.installed_pipeline().clone();
        pipeline.ivm_max_cycles_upper_bound =
            std::num::NonZeroU64::new(1_000).expect("test ceiling is non-zero");
        fixture.state.set_pipeline(pipeline);
        // A custom parameter with the retired name must not disable or override
        // the actual committed pipeline policy frozen for this block.
        let id = CustomParameterId::new(Name::from_str("max_ivm_cycles_upper_bound").unwrap());
        let custom = CustomParameter::new(id, Json::new(0_u64));
        // Build a ZK program with the trace bound 2000.
        let result =
            fixture.validate_program_with(minimal_zk_ivm_program(1, 2_000), None, |block| {
                block
                    .world
                    .set_parameter_for_testing(Parameter::Custom(custom))
                    .expect("valid fixture parameters");
            });
        match result {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                iroha_data_model::executor::IvmAdmissionError::MaxCyclesExceedsUpperBound(info),
            ))) => {
                assert_eq!(info.max_cycles, 2_000);
                assert_eq!(info.upper_bound, 1_000);
            }
            other => panic!("committed cycle ceiling must reject the program, got {other:?}"),
        }
    }
    /// `max_cycles` is the ZK trace bound and nothing else. The committed ceiling admits a ZK
    /// program whose bound it covers, inclusively, whatever the retired custom parameter says,
    /// and the ordinary path runs that program only when a ZK backend is enabled locally.
    #[test]
    fn committed_ivm_cycle_ceiling_accepts_within_bound_despite_custom_parameter() {
        use iroha_data_model::{
            executor::IvmAdmissionError,
            parameter::{
                Parameter,
                custom::{CustomParameter, CustomParameterId},
            },
            transaction::{Executable, TransactionBuilder},
        };
        use iroha_model_base::name::Name;
        use iroha_primitives::json::Json;
        const CEILING: u64 = 4_000;
        // Execute one ZK program declaring `trace_bound` on a fresh chain whose committed
        // ceiling is `CEILING`, with or without a locally enabled ZK backend.
        let outcome = |trace_bound: u64, local_backend: bool| {
            let (world, authority_id, kp) = world_with_authority("wonderland");
            let kura = crate::kura::Kura::blank_kura_for_testing();
            let query_handle = crate::query::store::LiveQueryStore::start_test();
            let mut state = State::new(world, kura, query_handle);
            let mut pipeline = state.installed_pipeline().clone();
            pipeline.ivm_max_cycles_upper_bound =
                std::num::NonZeroU64::new(CEILING).expect("test ceiling is non-zero");
            let policy = crate::pipeline_validity_policy::policy_of(&pipeline);
            state.set_pipeline(pipeline);
            let chain = crate::block::tests::component_chain_with_genesis_parameters(
                state,
                vec![Parameter::Custom(policy.into_custom_parameter())],
            );
            let state = chain.state();
            let header = original_component_successor_header(state);
            let mut block = state.block(header);
            // The retired custom parameter cannot lower the committed ceiling.
            let id = CustomParameterId::new(Name::from_str("max_ivm_cycles_upper_bound").unwrap());
            let custom = CustomParameter::new(id, Json::new(1_u64));
            block
                .world
                .set_parameter_for_testing(Parameter::Custom(custom))
                .expect("valid fixture parameters");
            assert!(
                block.zk.pipa_r.enabled || block.zk.stark.enabled,
                "the default fixture enables a local ZK backend"
            );
            if !local_backend {
                block.zk.pipa_r.enabled = false;
                block.zk.stark.enabled = false;
            }
            let prog = minimal_zk_ivm_program(1, trace_bound);
            let tx = TransactionBuilder::new(
                chain.network_id(),
                authority_id.clone(),
                fee_payment_with_gas_limit(TEST_GAS_LIMIT),
            )
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
            .sign(kp.private_key());
            let mut ivm_cache = IvmCache::new();
            let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None)
                .map(|_| ())
        };
        let within = outcome(2_000, true);
        assert!(
            within.is_ok(),
            "a trace bound within the committed ceiling is admitted and run: {within:?}"
        );
        let at_ceiling = outcome(CEILING, true);
        assert!(
            at_ceiling.is_ok(),
            "the committed ceiling is inclusive: {at_ceiling:?}"
        );
        match outcome(CEILING + 1, true) {
            Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                IvmAdmissionError::MaxCyclesExceedsUpperBound(info),
            ))) => {
                assert_eq!(info.max_cycles, CEILING + 1);
                assert_eq!(info.upper_bound, CEILING);
            }
            other => panic!("the committed ceiling alone bounds the trace, got {other:?}"),
        }
        // The ordinary path executes a ZK-mode program only with a locally enabled backend; a
        // trace bound within the ceiling does not replace one.
        let no_backend = outcome(2_000, false);
        assert!(
            matches!(
                &no_backend,
                Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
                    IvmAdmissionError::UnsupportedFeatureBits(bits),
                ))) if *bits == ivm::ivm_mode::ZK
            ),
            "ZK-mode execution without a local ZK backend is refused: {no_backend:?}"
        );
    }
    mod time_trigger {
        use super::*;
        /// # Scenario
        ///
        /// 1. Transaction: Alice sends a large donation to Bob.
        /// 2. Data trigger: Bob forwards the donation to Carol.
        /// 3. Time trigger: Carol attempts to send the donation to Dave; this should fail if step 2 did not occur.
        /// 4. Data trigger: Dave forwards the donation to Eve.
        #[tokio::test]
        async fn fires_after_external_transactions() {
            let mut sandbox = Sandbox::default()
                .with_data_trigger_transfer("bob", 50, "carol")
                .with_time_trigger_transfer("carol", 50, "dave")
                .with_data_trigger_transfer("dave", 50, "eve");
            sandbox.request_transfer("alice", 50, "bob");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _) = block.apply();
            assert_events(&events, "time_trigger/fires_after_external_transactions");
            block.assert_balances([
                ("alice", 10),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 60),
            ]);
        }
    }
    mod data_trigger {
        use super::*;
        /// # Scenario
        ///
        /// 1. Transaction: Alice sends a large donation to Bob.
        /// 2. Data trigger: Bob forwards the donation to Carol.
        /// 3. Transaction: Carol attempts to send the donation to Dave; this should fail if step 2 did not occur.
        #[tokio::test]
        async fn fires_for_each_transaction() {
            let mut sandbox = Sandbox::default().with_data_trigger_transfer("bob", 50, "carol");
            sandbox.request_transfer("alice", 50, "bob");
            sandbox.request_transfer("carol", 50, "dave");
            let mut block = sandbox.block();
            block.assert_balances([("alice", 60), ("bob", 10), ("carol", 10), ("dave", 10)]);
            let (events, _committed_block) = block.apply();
            assert_events(&events, "data_trigger/fires_for_each_transaction");
            block.assert_balances([("alice", 10), ("bob", 10), ("carol", 10), ("dave", 60)]);
        }
        /// # Scenario
        ///
        /// 1. Transaction: Alice sends the asset to Bob in two separate packages, emitting two events.
        /// 2. Data trigger: Bob forwards each package to Carol; it fires once per matching instruction,
        ///    even when the events are emitted within the same transaction.
        #[tokio::test]
        async fn fires_for_each_matching_instruction() {
            let mut sandbox = Sandbox::default().with_data_trigger_transfer("bob", 10, "carol");
            sandbox.request_transfers_batched::<2>("alice", 10, "bob");
            let mut block = sandbox.block();
            block.assert_balances([("alice", 60), ("bob", 10), ("carol", 10)]);
            let (events, _committed_block) = block.apply();
            assert_events(&events, "data_trigger/fires_for_each_matching_instruction");
            block.assert_balances([("alice", 40), ("bob", 10), ("carol", 30)]);
        }
        /// # Scenario
        ///
        /// 1. Transaction: Alice sends a large donation to Bob.
        /// 2. Data triggers: Bob forwards the donation to Carol, Carol forwards it to Dave, and Dave forwards it back to Bob.
        /// 3. Data trigger: Bob forwards the donation to Eve; this should fail if step 2 has not completed.
        #[tokio::test]
        async fn chains_in_depth_first_order() {
            let mut sandbox = Sandbox::default()
                // Carol receives it before Eve because triggers matching the same event are processed in lexicographical order of their IDs.
                .with_data_trigger_transfer_once("bob", 50, "carol")
                // Sibling trigger waits for depth-first resolution.
                .with_data_trigger_transfer_once("bob", 50, "eve")
                .with_data_trigger_transfer("carol", 50, "dave")
                .with_data_trigger_transfer("dave", 50, "bob");
            sandbox.request_transfer("alice", 50, "bob");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _committed_block) = block.apply();
            assert_events(&events, "data_trigger/chains_in_depth_first_order");
            block.assert_balances([
                ("alice", 10),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 60),
            ]);
        }
        /// # Scenario
        ///
        /// 1. Transaction: Alice sends 50 units to Bob.
        /// 2. Data triggers: each branch (Bob -> Carol -> Dave -> Eve) runs independently to a max depth of 3, forwarding 1 unit per step.
        fn depth_three_branch_sandbox(
            profile: Option<iroha_data_model::parameter::FastpqSourcePolicyV1>,
        ) -> Sandbox {
            Sandbox::with_genesis_fastpq_source_policy(profile)
                .with_max_execution_depth(3)
                // Branches: Bob -> Carol
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 0)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 1)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 2)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 3)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 4)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 5)
                .with_data_trigger_transfer_labeled("bob", 1, "carol", 6)
                // Common path: Carol -> Dave -> Eve
                .with_data_trigger_transfer("carol", 1, "dave")
                .with_data_trigger_transfer("dave", 1, "eve")
        }
        #[tokio::test]
        async fn each_branch_is_assigned_depth() {
            // This depth corpus contains one external transfer and 7 * 3 callbacks.
            // Give that exact finite corpus its own signed genesis source profile.
            // Production bootstrap ceilings and all source byte ceilings stay unchanged.
            let parameters = iroha_data_model::parameter::system::Parameters::default();
            let previous = parameters.block().fastpq_source();
            let mut intrinsic = previous.intrinsic;
            intrinsic.max_transcripts = 1 + 7 * 3;
            intrinsic.max_deltas = intrinsic.max_transcripts;
            let profile = iroha_data_model::parameter::FastpqSourcePolicyV1::from_sizing(
                parameters.block().execution_output(),
                intrinsic,
                previous.mandatory,
                iroha_data_model::parameter::FastpqSourcePolicyV1::BOOTSTRAP_NETWORK_INPUTS,
            )
            .expect("exact 22-transfer depth corpus has a coherent finite source policy");
            let mut sandbox = depth_three_branch_sandbox(Some(profile));
            assert_eq!(
                sandbox
                    .state
                    .view()
                    .world()
                    .parameters()
                    .block()
                    .fastpq_source(),
                profile
            );
            sandbox.request_transfer("alice", 50, "bob");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, committed_block) = block.apply();
            let results = committed_block
                .as_ref()
                .output_results()
                .collect::<Vec<_>>();
            assert!(
                results.iter().all(|result| result.is_ok()),
                "each independent depth-three branch must complete under its original configured bound: {results:?}"
            );
            assert_events(&events, "data_trigger/each_branch_is_assigned_depth");
            block.assert_balances([
                ("alice", 10),
                ("bob", 53),
                ("carol", 10),
                ("dave", 10),
                ("eve", 17),
            ]);
        }
        #[tokio::test]
        async fn depth_three_branch_corpus_retains_the_bootstrap_source_limit() {
            let mut sandbox = depth_three_branch_sandbox(None);
            let profile = sandbox
                .state
                .view()
                .world()
                .parameters()
                .block()
                .fastpq_source();
            assert_eq!(
                profile,
                iroha_data_model::parameter::FastpqSourcePolicyV1::bootstrap()
            );
            sandbox.request_transfer("alice", 50, "bob");
            let mut block = sandbox.block();
            let (events, committed) = block.apply();
            let results = committed.as_ref().output_results().collect::<Vec<_>>();
            assert_eq!(results.len(), 1);
            assert!(
                matches!(results[0].baseline().expect("baseline source-limit fixture").as_ref(),
                    Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message)))
                        if message == crate::fastpq::source_reservation::admission::SOURCE_INTRINSIC_REJECTION
                ),
                "the original finite source limit must refuse the entire 22-transfer corpus: {results:?}"
            );
            assert!(
                events
                    .iter()
                    .all(|event| !matches!(event, EventBox::Data(_)))
            );
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
        }
        /// All or none of the initial transaction and subsequent data triggers should take effect.
        #[tokio::test]
        async fn atomically_chains_from_transaction() {
            let sandbox = || {
                let mut res = Sandbox::default();
                res.request_transfer("alice", 50, "bob");
                res
            };
            aborts_on_execution_error(sandbox(), "txn");
            aborts_on_exceeding_depth(sandbox(), "txn");
            commits_on_depleting_lives(sandbox(), "txn");
            commits_on_regular_success(sandbox(), "txn");
        }
        /// All or none of the initial time trigger and subsequent data triggers should take effect.
        #[tokio::test]
        async fn atomically_chains_from_time_trigger() {
            let sandbox = || Sandbox::default().with_time_trigger_transfer("alice", 50, "bob");
            aborts_on_execution_error(sandbox(), "time");
            aborts_on_exceeding_depth(sandbox(), "time");
            commits_on_depleting_lives(sandbox(), "time");
            commits_on_regular_success(sandbox(), "time");
        }
        /// Negative transfer amounts cannot cross the nominal quantity boundary.
        #[test]
        fn negative_transfer_amount_cannot_be_constructed() {
            let negative = Numeric::try_new(-1_i128, 0).expect("negative numeric amount");
            assert!(Quantity::try_from_numeric(negative).is_err());
        }
        /// Data trigger chains must roll back when a transfer uses a zero amount.
        #[tokio::test]
        async fn atomically_aborts_on_zero_amount_from_transaction() {
            let sandbox = || {
                let mut res = Sandbox::default();
                res.request_transfer("alice", 50, "bob");
                res
            };
            aborts_on_zero_amount(sandbox(), "txn");
        }
        /// Zero transfer amounts should abort chains initiated by time triggers as well.
        #[tokio::test]
        async fn atomically_aborts_on_zero_amount_from_time_trigger() {
            let sandbox = || Sandbox::default().with_time_trigger_transfer("alice", 50, "bob");
            aborts_on_zero_amount(sandbox(), "time");
        }
        fn aborts_on_execution_error(sandbox: Sandbox, snapshot_suffix: &str) {
            let mut sandbox = sandbox
                .with_data_trigger_transfer("bob", 10, "carol")
                .with_data_trigger_transfer("bob", 10, "dave")
                // This trigger execution fails.
                .with_data_trigger_transfer("dave", 500, "eve");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _committed_block) = block.apply();
            let data_events = events
                .iter()
                .filter(|event| matches!(event, EventBox::Data(_)))
                .count();
            assert_eq!(
                data_events, 0,
                "failing data trigger must not emit persisted data events"
            );
            assert_events(
                &events,
                format!("data_trigger/aborts_on_execution_error-{snapshot_suffix}"),
            );
            // Everything should be rolled back.
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
        }
        fn aborts_on_zero_amount(sandbox: Sandbox, snapshot_suffix: &str) {
            let mut sandbox = sandbox
                .with_data_trigger_transfer("bob", 10, "carol")
                .with_data_trigger_transfer("bob", 10, "dave")
                .with_data_trigger_transfer_quantity("dave", Quantity::zero(), "eve");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _committed_block) = block.apply();
            let data_events = events
                .iter()
                .filter(|event| matches!(event, EventBox::Data(_)))
                .count();
            assert_eq!(
                data_events, 0,
                "failing data trigger must not emit persisted data events"
            );
            assert_events(
                &events,
                format!("data_trigger/aborts_on_zero_amount-{snapshot_suffix}"),
            );
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
        }
        fn aborts_on_exceeding_depth(sandbox: Sandbox, snapshot_suffix: &str) {
            let mut sandbox = sandbox
                .with_max_execution_depth(2)
                .with_data_trigger_transfer("bob", 50, "carol")
                .with_data_trigger_transfer("carol", 50, "dave")
                // The execution sequence exceeds the depth limit.
                .with_data_trigger_transfer("dave", 50, "eve");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _committed_block) = block.apply();
            assert_events(
                &events,
                format!("data_trigger/aborts_on_exceeding_depth-{snapshot_suffix}"),
            );
            // Everything should be rolled back.
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
        }
        fn commits_on_depleting_lives(sandbox: Sandbox, snapshot_suffix: &str) {
            let mut sandbox = sandbox
                .with_data_trigger_transfer("bob", 50, "carol")
                // This trigger depletes after an execution.
                .with_data_trigger_transfer_once("carol", 50, "bob");
            let mut block = sandbox.block();
            block.assert_balances([("alice", 60), ("bob", 10), ("carol", 10)]);
            let (events, _committed_block) = block.apply();
            assert_events(
                &events,
                format!("data_trigger/commits_on_depleting_lives-{snapshot_suffix}"),
            );
            // The execution sequence should take effect.
            block.assert_balances([("alice", 10), ("bob", 10), ("carol", 60)]);
        }
        fn commits_on_regular_success(sandbox: Sandbox, snapshot_suffix: &str) {
            let mut sandbox = sandbox
                .with_max_execution_depth(3)
                .with_data_trigger_transfer("bob", 50, "carol")
                .with_data_trigger_transfer("carol", 50, "dave")
                .with_data_trigger_transfer("dave", 50, "eve");
            let mut block = sandbox.block();
            block.assert_balances([
                ("alice", 60),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 10),
            ]);
            let (events, _committed_block) = block.apply();
            assert_events(
                &events,
                format!("data_trigger/commits_on_regular_success-{snapshot_suffix}"),
            );
            // The execution sequence should take effect.
            block.assert_balances([
                ("alice", 10),
                ("bob", 10),
                ("carol", 10),
                ("dave", 10),
                ("eve", 60),
            ]);
        }
    }
    include!("tx/empty_instruction_test.rs");
    include!("tx/runtime_envelope_test.rs");
    #[test]
    fn lane_privacy_proofs_collected_from_attachments() {
        let (authority, keypair) = gen_account_in("wonderland");
        let backend = Ident::from_str("halo2/ipa").expect("ident");
        let proof1 = LanePrivacyProof {
            commitment_id: LaneCommitmentId::new(1),
            witness: LanePrivacyWitness::Merkle(LanePrivacyMerkleWitness {
                leaf: [0x11; 32],
                proof: MerkleProof::from_audit_path_bytes(0, vec![[0x33; 32]]),
            }),
        };
        let proof2 = LanePrivacyProof {
            commitment_id: LaneCommitmentId::new(2),
            witness: LanePrivacyWitness::Merkle(LanePrivacyMerkleWitness {
                leaf: [0x22; 32],
                proof: MerkleProof::from_audit_path_bytes(0, vec![[0x44; 32]]),
            }),
        };
        let mut attachment1 = ProofAttachment::new_ref(
            backend.clone(),
            ProofBox::new(backend.clone(), vec![0xAA]),
            VerifyingKeyId::new(backend.clone(), "vk_lane_1"),
        );
        attachment1.lane_privacy = Some(proof1.clone());
        let mut attachment2 = ProofAttachment::new_ref(
            backend.clone(),
            ProofBox::new(backend.clone(), vec![0xCC]),
            VerifyingKeyId::new(backend, "vk_lane_2"),
        );
        attachment2.lane_privacy = Some(proof2.clone());
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .with_proof_attachments(vec![attachment1, attachment2])
        .expect("valid proof carriers")
        .sign(keypair.private_key());
        let collected_proofs = super::collect_lane_privacy_proofs(&tx);
        let ids: BTreeSet<_> = collected_proofs
            .iter()
            .map(iroha_data_model::nexus::LanePrivacyProof::commitment_id)
            .collect();
        assert_eq!(collected_proofs.len(), 2);
        assert!(ids.contains(&LaneCommitmentId::new(1)));
        assert!(ids.contains(&LaneCommitmentId::new(2)));
    }
    #[test]
    fn state_manifest_quorum_requires_approvers() {
        let primary_keypair = checked_fixture_keypair(vec![0x11; 32], Algorithm::Ed25519);
        let secondary_keypair = checked_fixture_keypair(vec![0x22; 32], Algorithm::Ed25519);
        let primary_id = AccountId::new(primary_keypair.public_key().clone());
        let secondary_id = AccountId::new(secondary_keypair.public_key().clone());
        let rules = GovernanceRules {
            validators: vec![primary_id.clone(), secondary_id.clone()],
            quorum: Some(2),
            ..GovernanceRules::default()
        };
        let lane_alias = "gov";
        let tx = TransactionBuilder::new(
            test_network_id(),
            primary_id.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .sign(primary_keypair.private_key());
        match enforce_manifest_quorum(lane_alias, &rules, &tx)
            .map_err(crate::execution_attempt::expect_completed_rejection)
        {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                assert!(
                    msg.contains("quorum"),
                    "expected quorum rejection, got {msg}"
                );
            }
            other => panic!("expected quorum rejection, got {other:?}"),
        }
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_APPROVERS_METADATA_KEY).clone(),
            Json::new(vec![secondary_id.to_string()]),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            primary_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .with_metadata(metadata)
        .sign(primary_keypair.private_key());
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refusal = norito::with_decode_limits_scope(budget, || {
            enforce_manifest_quorum(lane_alias, &rules, &tx)
        });
        assert!(
            matches!(&refusal, Err(ExecutionAttemptError::Deferred(original))
            if original.decode_refusal().is_some()),
            "{refusal:?}"
        );
        let result = enforce_manifest_quorum(lane_alias, &rules, &tx);
        assert!(result.is_ok(), "quorum satisfied should pass: {result:?}");
    }
    #[test]
    fn state_manifest_quorum_rejects_duplicate_validators() {
        let primary_keypair = checked_fixture_keypair(vec![0x11; 32], Algorithm::Ed25519);
        let primary_id = AccountId::new(primary_keypair.public_key().clone());
        let rules = GovernanceRules {
            validators: vec![primary_id.clone(), primary_id],
            ..GovernanceRules::default()
        };
        match super::canonical_manifest_validators("gov", &rules) {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                assert!(
                    msg.contains("duplicate validators"),
                    "expected duplicate validator rejection, got {msg}"
                );
            }
            other => panic!("expected duplicate validator rejection, got {other:?}"),
        }
    }
    #[test]
    fn state_manifest_quorum_rejects_duplicate_approvers() {
        let primary_keypair = checked_fixture_keypair(vec![0x11; 32], Algorithm::Ed25519);
        let secondary_keypair = checked_fixture_keypair(vec![0x22; 32], Algorithm::Ed25519);
        let primary_id = AccountId::new(primary_keypair.public_key().clone());
        let secondary_id = AccountId::new(secondary_keypair.public_key().clone());
        let rules = GovernanceRules {
            validators: vec![primary_id.clone(), secondary_id.clone()],
            quorum: Some(2),
            ..GovernanceRules::default()
        };
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_APPROVERS_METADATA_KEY).clone(),
            Json::new(vec![secondary_id.to_string(), secondary_id.to_string()]),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            primary_id,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .with_metadata(metadata)
        .sign(primary_keypair.private_key());
        match enforce_manifest_quorum("gov", &rules, &tx)
            .map_err(crate::execution_attempt::expect_completed_rejection)
        {
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg))) => {
                assert!(
                    msg.contains("duplicate approvers"),
                    "expected duplicate approver rejection, got {msg}"
                );
            }
            other => panic!("expected duplicate approver rejection, got {other:?}"),
        }
    }
    #[test]
    fn manifest_protected_namespaces_require_metadata() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut rules = GovernanceRules::default();
        rules
            .protected_namespaces
            .insert(Name::from_str("apps").expect("namespace"));
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &authority,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let instruction = iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
            contract_address,
            expected_revision: 1,
            code_hash: Hash::prehashed([0_u8; 32]),
        };
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .sign(keypair.private_key());
        let world = World::default();
        let world_view = world.view();
        let err = super::enforce_manifest_protected_namespaces("lane-0", &rules, &tx, &world_view)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("missing governance metadata should reject");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg)) => {
                assert!(
                    msg.contains("gov_contract_address"),
                    "expected gov_contract_address rejection, got {msg}"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
    }
    #[test]
    fn manifest_protected_rotation_requires_atomic_commit_instruction() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut rules = GovernanceRules::default();
        rules
            .protected_namespaces
            .insert(Name::from_str("apps").expect("namespace"));
        let old_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &authority,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("old contract address");
        let new_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &authority,
            1,
            DataSpaceId::UNIVERSAL,
        )
        .expect("new contract address");
        let code_hash = Hash::new(b"atomic protected rotation");
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(new_address.to_string()),
        );
        let commit = CommitContractDeployment {
            expected_deploy_nonce: 1,
            contract_address: new_address.clone(),
            code_hash,
            contract_alias: "payments::universal".parse().expect("contract alias"),
            lease_expiry_ms: None,
            expected_previous_contract_address: Some(old_address.clone()),
        };
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([commit])
        .with_metadata(metadata.clone())
        .sign(keypair.private_key());
        let world = World::default();
        let world_view = world.view();
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refusal = norito::with_decode_limits_scope(budget, || {
            super::enforce_manifest_protected_namespaces("lane-0", &rules, &tx, &world_view)
        });
        assert!(
            matches!(&refusal, Err(ExecutionAttemptError::Deferred(original))
            if original.decode_refusal().is_some()),
            "{refusal:?}"
        );
        super::enforce_manifest_protected_namespaces("lane-0", &rules, &tx, &world_view)
            .expect("single atomic deployment commit should pass protected address validation");
        let legacy = vec![
            InstructionBox::from(DeactivateContractInstance {
                contract_address: old_address,
                expected_revision: 1,
                reason: Some("legacy rotation".to_owned()),
            }),
            InstructionBox::from(ActivateContractInstance {
                contract_address: new_address,
                expected_revision: 1,
                code_hash,
            }),
        ];
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(legacy)
        .with_metadata(metadata)
        .sign(keypair.private_key());
        let error =
            super::enforce_manifest_protected_namespaces("lane-0", &rules, &tx, &world_view)
                .map_err(crate::execution_attempt::expect_completed_rejection)
                .expect_err("legacy multi-instruction rotation must be rejected");
        match error {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message)) => {
                assert!(
                    message.contains("CommitContractDeployment"),
                    "unexpected protected rotation rejection: {message}"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
    }
    #[test]
    fn state_block_manifest_protects_native_contract_upload_lifecycle() {
        let chain: ChainId = "lane-native-upload-protected-ns".parse().unwrap();
        let (mut world, authority, keypair) = world_with_authority("wonderland");
        let lifecycle_permission: Permission =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode
                .into();
        world
            .account_permissions
            .insert(authority.clone(), Permissions::from([lifecycle_permission]));
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let chain = crate::block::tests::component_chain(state);
        let state = chain.state();
        let mut protected_namespaces = BTreeSet::new();
        protected_namespaces.insert(Name::from_str("apps").expect("protected namespace"));
        let rules = GovernanceRules {
            validators: vec![authority.clone()],
            protected_namespaces,
            ..GovernanceRules::default()
        };
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "apps".to_owned(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("parliament".to_owned()),
                manifest_path: Some(PathBuf::from("/tmp/apps.manifest.json")),
                governance_rules: Some(rules),
                privacy_commitments: Vec::new(),
            },
        );
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &chain.network_id(),
            &authority,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let mut governance_metadata = Metadata::default();
        governance_metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let header = original_component_successor_header(state);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        macro_rules! validate_instruction {
            ($instruction:expr, $metadata:expr) => {{
                let tx = TransactionBuilder::new(
                    chain.network_id(),
                    authority.clone(),
                    iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                )
                .with_instructions([$instruction])
                .with_metadata($metadata)
                .sign(keypair.private_key());
                let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
                let mut ivm_cache = IvmCache::new();
                execute_component_transaction_for_testing(
                    &mut block,
                    accepted,
                    &mut ivm_cache,
                    None,
                )
            }};
        }
        let (code, _) = kotodama_lang::compiler::Compiler::new()
            .compile_source_with_manifest(
                "seiyaku NativeUploadGovernance { view fn inspect() authorize(anyone) -> int { return 1; } }",
            )
            .expect("compile self-describing contract fixture");
        assert!(
            code.len()
                <= iroha_data_model::isi::smart_contract_code::SMART_CONTRACT_CODE_CHUNK_BYTES,
            "governance fixture must fit the declared one-chunk upload"
        );
        let code_hash = ivm::contract_code_hash(&code);
        let total_size = u64::try_from(code.len()).expect("contract fixture size fits u64");
        let descriptor = crate::state::SmartContractCodeUploadDescriptor {
            total_size,
            chunk_count: 1,
        };
        let artifact_id = iroha_data_model::smart_contract::ContractArtifactId::new(
            DataSpaceId::UNIVERSAL,
            code_hash,
        );
        let missing_upload_metadata = validate_instruction!(
            UploadSmartContractCodeChunk {
                artifact_id,
                total_size,
                chunk_index: 0,
                chunk_count: 1,
                chunk: code.clone(),
            },
            Metadata::default()
        );
        assert!(matches!(
            missing_upload_metadata,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(message)
            )) if message.contains("gov_contract_address")
        ));
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &artifact_id),
            None,
            "rejected upload must not create resumable staging"
        );
        let accepted_upload = validate_instruction!(
            UploadSmartContractCodeChunk {
                artifact_id,
                total_size,
                chunk_index: 0,
                chunk_count: 1,
                chunk: code.clone(),
            },
            governance_metadata.clone()
        );
        assert!(
            accepted_upload.is_ok(),
            "explicit code-management permission with required governance context should admit upload: {accepted_upload:?}"
        );
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &artifact_id),
            Some(crate::state::SmartContractCodeUploadProgress {
                descriptor,
                received_chunks: 1,
            })
        );
        let missing_finalize_metadata = validate_instruction!(
            FinalizeSmartContractCodeUpload {
                artifact_id,
                total_size,
                chunk_count: 1,
            },
            Metadata::default()
        );
        assert!(matches!(
            missing_finalize_metadata,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(message)
            )) if message.contains("gov_contract_address")
        ));
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &artifact_id),
            Some(crate::state::SmartContractCodeUploadProgress {
                descriptor,
                received_chunks: 1,
            }),
            "rejected finalization must preserve resumable staging"
        );
        assert!(block.world.contract_code().get(&artifact_id).is_none());
        let accepted_finalize = validate_instruction!(
            FinalizeSmartContractCodeUpload {
                artifact_id,
                total_size,
                chunk_count: 1,
            },
            governance_metadata.clone()
        );
        assert!(
            accepted_finalize.is_ok(),
            "explicit code-management permission with required governance context should admit finalization: {accepted_finalize:?}"
        );
        assert_eq!(
            block
                .world
                .contract_code()
                .get(&artifact_id)
                .map(Vec::as_slice),
            Some(code.as_slice())
        );
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &artifact_id),
            None,
            "successful finalization must clear staging"
        );
        let cancelled_artifact_id = iroha_data_model::smart_contract::ContractArtifactId::new(
            DataSpaceId::UNIVERSAL,
            Hash::new(b"owner-scoped cleanup"),
        );
        let accepted_cancel_stage = validate_instruction!(
            UploadSmartContractCodeChunk {
                artifact_id: cancelled_artifact_id,
                total_size: 1,
                chunk_index: 0,
                chunk_count: 1,
                chunk: vec![0xCA],
            },
            governance_metadata.clone()
        );
        assert!(
            accepted_cancel_stage.is_ok(),
            "cleanup fixture upload should be staged: {accepted_cancel_stage:?}"
        );
        let accepted_cancel = validate_instruction!(
            iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload {
                artifact_id: cancelled_artifact_id,
            },
            Metadata::default()
        );
        assert!(
            accepted_cancel.is_ok(),
            "owner cleanup must remain outside protected deployment governance: {accepted_cancel:?}"
        );
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &cancelled_artifact_id),
            None
        );
        // Registered owners may create their own artifacts without a management grant.
        // Protected deployment still needs the original governance metadata; global
        // artifact removal independently requires the exact management permission.
        block.world.account_permissions.remove(authority.clone());
        let owner_upload_without_management = validate_instruction!(
            UploadSmartContractCodeChunk {
                artifact_id: cancelled_artifact_id,
                total_size: 1,
                chunk_index: 0,
                chunk_count: 1,
                chunk: vec![0xCA],
            },
            governance_metadata.clone()
        );
        assert!(
            owner_upload_without_management.is_ok(),
            "ordinary owner-scoped staging requires governance context, not global management: {owner_upload_without_management:?}"
        );
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &cancelled_artifact_id),
            Some(crate::state::SmartContractCodeUploadProgress {
                descriptor: crate::state::SmartContractCodeUploadDescriptor {
                    total_size: 1,
                    chunk_count: 1,
                },
                received_chunks: 1,
            })
        );
        validate_instruction!(
            iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload {
                artifact_id: cancelled_artifact_id,
            },
            Metadata::default()
        )
        .expect("ordinary owner may still cancel its own staging");
        let missing_management_permission = validate_instruction!(
            iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes {
                artifact_id,
                reason: None,
            },
            governance_metadata
        );
        assert!(
            matches!(&missing_management_permission,
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(message)
                    )
                )) if message.as_ref() == "not permitted: CanManageSmartContractCode"
            ),
            "global removal must retain its explicit management gate: {missing_management_permission:?}"
        );
        assert_eq!(
            block
                .world
                .contract_code_upload_progress(&authority, &cancelled_artifact_id),
            None
        );
        assert_eq!(
            block
                .world
                .contract_code()
                .get(&artifact_id)
                .map(Vec::as_slice),
            Some(code.as_slice())
        );
    }
    #[test]
    fn generic_ivm_cannot_hide_contract_admin_syscalls_from_governance() {
        use iroha_data_model::transaction::{Executable, executable::IvmBytecode};
        let chain: ChainId = "generic-ivm-contract-admin-governance".parse().unwrap();
        let (mut world, authority, keypair) = world_with_authority("wonderland");
        let (second_validator, _) = gen_account_in("wonderland");
        let lifecycle_permission: Permission =
            iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode
                .into();
        world
            .account_permissions
            .insert(authority.clone(), Permissions::from([lifecycle_permission]));
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let mut protected_namespaces = BTreeSet::new();
        protected_namespaces.insert(Name::from_str("apps").expect("protected namespace"));
        let rules = GovernanceRules {
            validators: vec![authority.clone(), second_validator],
            quorum: Some(2),
            protected_namespaces,
            ..GovernanceRules::default()
        };
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "apps".to_owned(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("parliament".to_owned()),
                manifest_path: Some(PathBuf::from("/tmp/apps.manifest.json")),
                governance_rules: Some(rules),
                privacy_commitments: Vec::new(),
            },
        );
        let policy_manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        for syscall in [
            ivm::syscalls::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
            ivm::syscalls::SYSCALL_ACTIVATE_CONTRACT_INSTANCE,
        ] {
            let program = minimal_ivm_program_with_syscall(1, syscall);
            let tx = TransactionBuilder::new(
                test_network_id(),
                authority.clone(),
                fee_payment_with_gas_limit(TEST_GAS_LIMIT),
            )
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(keypair.private_key());
            let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
            let mut ivm_cache = IvmCache::new();
            let result = execute_component_transaction_for_testing(
                &mut block,
                accepted,
                &mut ivm_cache,
                None,
            );
            assert!(matches!(
                result,
                Err(TransactionRejectionReason::Validation(
                    ValidationFail::IvmAdmission(
                        iroha_data_model::executor::IvmAdmissionError::GenericSyscallNotAllowed(
                            rejected
                        )
                    )
                )) if rejected == syscall
            ));
            assert!(
                block.world.contract_code().iter().next().is_none(),
                "rejected generic syscall must not register contract bytes"
            );
            assert!(
                block.world.contract_instances().iter().next().is_none(),
                "rejected generic syscall must not activate a contract instance"
            );
        }
    }
    #[test]
    fn runtime_upgrade_hook_requires_metadata() {
        let (authority, keypair) = gen_account_in("wonderland");
        let mut rules = GovernanceRules::default();
        rules.hooks.runtime_upgrade = Some(RuntimeUpgradeHook {
            allow: true,
            require_metadata: true,
            metadata_key: Some(Name::from_str("upgrade_id").expect("key")),
            allowed_ids: Some(BTreeSet::from(["v1".to_string()])),
        });
        let instruction = crate::runtime::change_set::test_support::attest_instruction();
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction.clone()])
        .sign(keypair.private_key());
        let err = super::enforce_runtime_upgrade_hook("lane-0", &rules, &tx)
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .expect_err("missing metadata should reject");
        match err {
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(msg)) => {
                assert!(
                    msg.contains("requires metadata"),
                    "expected metadata rejection, got {msg}"
                );
            }
            other => panic!("expected NotPermitted rejection, got {other:?}"),
        }
        let mut metadata = Metadata::default();
        metadata.insert(Name::from_str("upgrade_id").expect("key"), Json::new("v1"));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .with_metadata(metadata)
        .sign(keypair.private_key());
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refusal = norito::with_decode_limits_scope(budget, || {
            super::enforce_runtime_upgrade_hook("lane-0", &rules, &tx)
        });
        assert!(
            matches!(&refusal, Err(ExecutionAttemptError::Deferred(original))
            if original.decode_refusal().is_some()),
            "{refusal:?}"
        );
        let ok = super::enforce_runtime_upgrade_hook("lane-0", &rules, &tx)
            .expect("runtime upgrade hook should allow");
        assert!(ok, "runtime upgrade hook should be applied");
    }
    #[test]
    fn state_enforces_lane_compliance_engine() {
        let chain: ChainId = "lane-compliance".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let policy = LaneCompliancePolicy {
            id: LaneCompliancePolicyId::new(Hash::prehashed([0xAA; 32])),
            version: 1,
            lane_id: TestLaneId::SINGLE,
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            jurisdiction: JurisdictionSet::default(),
            deny: vec![LaneComplianceRule {
                selector: ParticipantSelector {
                    account: Some(authority.clone()),
                    ..ParticipantSelector::default()
                },
                reason_code: Some("denied account".to_string()),
                jurisdiction_override: JurisdictionSet::default(),
            }],
            allow: Vec::new(),
            transfer_limits: Vec::new(),
            audit_controls: AuditControls::default(),
            metadata: Metadata::default(),
        };
        let engine = LaneComplianceEngine::from_policies(vec![policy], false).expect("engine");
        state.install_lane_compliance_engine(Some(Arc::new(engine)));
        assert!(
            state.lane_compliance_engine().is_some(),
            "lane compliance engine should be installed"
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "noop".into())])
        .sign(keypair.private_key());
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        let stx = block.transaction();
        let assignment = super::LaneAssignment {
            lane_id: TestLaneId::SINGLE,
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            dataspace_catalog: &stx.nexus.dataspace_catalog,
        };
        let err = super::enforce_lane_policies(&tx, &stx, &assignment)
            .expect_err("compliance denial should reject");
        match err {
            ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(msg),
            )) => {
                assert!(
                    msg.contains("denied account") || msg.contains("lane compliance"),
                    "expected compliance rejection, got {msg}"
                );
            }
            other => panic!("expected compliance rejection, got {other:?}"),
        }
    }
    #[test]
    fn non_governed_manifest_validators_do_not_gate_state_policy_for_ivm_contract_metadata() {
        use iroha_data_model::transaction::{Executable, executable::IvmBytecode};
        let chain: ChainId = "non-governed-manifest-ivm-contract".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (validator, _) = gen_account_in("wonderland");
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let mut rules = GovernanceRules {
            validators: vec![validator],
            quorum: Some(1),
            ..GovernanceRules::default()
        };
        rules
            .protected_namespaces
            .insert(Name::from_str("is").expect("namespace"));
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "is".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: None,
                manifest_path: Some(PathBuf::from("/tmp/is.manifest.json")),
                governance_rules: Some(rules),
                privacy_commitments: Vec::new(),
            },
        );
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let policy_manifests = Arc::clone(&manifests);
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &authority,
            0,
            TestDataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(vec![0xCA])))
        .sign(keypair.private_key());
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let stx = block.transaction();
        let assignment = single_lane_assignment(&stx.nexus.dataspace_catalog);
        let result = super::enforce_lane_policies(&tx, &stx, &assignment);
        assert!(
            result.is_ok(),
            "non-governed manifest validators must not reject contract metadata: {result:?}"
        );
    }
    #[test]
    fn validate_transaction_without_context_uses_live_autoscale_route() {
        use iroha_crypto::bls_normal_pop_prove;
        use iroha_data_model::{
            IntoKeyValue,
            consensus::{ConsensusKeyRecord, ConsensusKeyStatus},
            isi::consensus_keys::RegisterConsensusKey,
            transaction::{Executable, executable::IvmBytecode},
        };
        use iroha_executor_data_model::permission::governance::CanManageConsensusKeys;
        use iroha_model_base::peer::PeerId;
        let chain: ChainId = "tx-live-autoscale-route".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let mut state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let mut elastic_lane = {
            let mut elastic_lane = LaneConfig {
                id: TestLaneId::new(1),
                alias: "elastic-lane-1".to_string(),
                dataspace_id: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                ..LaneConfig::default()
            };
            elastic_lane
                .metadata
                .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
            elastic_lane
                .metadata
                .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "1".to_string());
            let mut nexus = state.nexus_snapshot();
            nexus.autoscale.enabled = true;
            nexus.autoscale.min_lane_id = nonzero!(1_u32);
            nexus.autoscale.max_lane_id_exclusive = nonzero!(8_u32);
            state
                .set_nexus_from_config(nexus)
                .expect("enable pre-genesis autoscale policy");
            elastic_lane
        };
        // The signed genesis configures only the original base geometry. Install
        // the managed lane through its actual runtime lifecycle after genesis;
        // an effective managed lane is never fresh-start configured authority.
        let nexus = state.nexus_snapshot();
        let crypto = state.crypto();
        let zk = state.zk_snapshot();
        let pipeline = state.installed_pipeline().clone();
        let fraud_monitoring = state.fraud_monitoring.clone();
        let governance = state.gov.clone();
        #[cfg(feature = "telemetry")]
        let telemetry = state.telemetry.clone();
        let mut config = crate::sumeragi::test_chain::TestChainConfig::new(state.world, 0);
        config.chain_id = chain;
        config.pipeline = pipeline;
        config.nexus = Some(nexus.clone());
        config.zk = Some(zk);
        config.crypto = Some(crypto.as_ref().clone());
        config.fraud_monitoring = fraud_monitoring;
        config.governance = Some(governance);
        // The exact four global genesis peers also own participant-lane Committee
        // custody. These signed registrations run the ordinary permission and PoP checks.
        let mut validators = (0xC1_u8..=0xC4)
            .map(|seed| {
                KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal)
                    .expect("genuine participant-lane BLS custody")
            })
            .collect::<Vec<_>>();
        validators.sort_by_key(|key| PeerId::new(key.public_key().clone()));
        let peers = validators
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        assert_eq!(peers.len(), 4);
        crate::state::attach_autoscale_committee_for_test(&mut elastic_lane, &validators);
        let pinned = crate::state::autoscale_lane_pinned_committee_with_pops(&elastic_lane)
            .expect("canonical pin of the exact original four holders");
        assert_eq!(
            pinned
                .iter()
                .map(|(peer, _)| peer.clone())
                .collect::<Vec<_>>(),
            peers,
        );
        for ((peer, pop), holder) in pinned.iter().zip(&validators) {
            assert_eq!(peer.public_key(), holder.public_key());
            assert_eq!(pop, &bls_normal_pop_prove(holder.private_key()).unwrap());
            assert!(iroha_crypto::bls_normal_pop_verify(peer.public_key(), pop).is_ok());
        }
        for key in &validators {
            let id = AccountId::new(key.public_key().clone());
            let (id, account) = Account::new(id.clone()).build(&id).into_key_value();
            config.world.accounts.insert(id, account);
        }
        config.world.account_permissions_mut_for_testing().insert(
            AccountId::new(config.genesis_key.public_key().clone()),
            BTreeSet::from([CanManageConsensusKeys.into()]),
        );
        config.validator_keys = Some(validators.clone());
        config.genesis_instructions = validators
            .iter()
            .map(|key| {
                let id = crate::state::derive_committee_key_id(key.public_key());
                RegisterConsensusKey {
                    id: id.clone(),
                    record: ConsensusKeyRecord {
                        id,
                        public_key: key.public_key().clone(),
                        pop: Some(
                            bls_normal_pop_prove(key.private_key())
                                .expect("checked same-key participant-lane proof of possession"),
                        ),
                        activation_height: 1,
                        expiry_height: None,
                        replaces: None,
                        status: ConsensusKeyStatus::Active,
                    },
                }
                .into()
            })
            .collect();
        let bindings = validators
            .iter()
            .map(
                |key| crate::governance::manifest::ManifestValidatorBinding {
                    validator: AccountId::new(key.public_key().clone()),
                    peer_id: PeerId::new(key.public_key().clone()),
                    torii_url: None,
                },
            )
            .collect();
        config.lane_manifests = Some(Arc::new(
            crate::governance::manifest::test_support::validator_registry(
                &nexus.lane_catalog,
                &nexus.governance,
                BTreeMap::from([(TestLaneId::SINGLE, bindings)]),
            ),
        ));
        let mut prepared = crate::sumeragi::test_chain::CertifiedTestChain::prepare(config)
            .expect("derive signed routing fixture genesis with materialized base authority");
        #[cfg(feature = "telemetry")]
        {
            Arc::get_mut(&mut prepared.state)
                .expect("unpublished original routing State")
                .telemetry = telemetry;
        }
        let chain = crate::sumeragi::test_chain::CertifiedTestChain::from_prepared(prepared)
            .expect("original four-peer genesis executes checked Committee registrations");
        let state = chain.state();
        {
            let view = state.view();
            for peer in &peers {
                for lane in [TestLaneId::SINGLE, TestLaneId::new(1)] {
                    assert_eq!(
                        crate::state::peer_consensus_key_gate_for_lane(view.world(), peer, 1, lane,),
                        crate::state::ConsensusKeyGate::Live,
                        "the same genuine peer must own both exact lane key roles"
                    );
                }
            }
        }
        assert_eq!(
            state.nexus_snapshot().configured_lane_catalog.lanes(),
            &[LaneConfig::default()]
        );
        state
            .apply_autoscale_lane_lifecycle_for_tests(&iroha_data_model::nexus::LaneLifecyclePlan {
                additions: vec![elastic_lane],
                retire: Vec::new(),
            })
            .expect("install the authenticated elastic lane after original genesis");
        assert!(
            state
                .nexus_snapshot()
                .lane_catalog
                .lanes()
                .iter()
                .any(|lane| lane.id == TestLaneId::new(1) && lane.claims_autoscale_managed())
        );
        let next_header = original_component_successor_header(state);
        let committee = state
            .resolve_lane_committee_at_height(
                crate::state::LaneAuthorityRoute::new(
                    TestLaneId::new(1),
                    TestDataSpaceId::UNIVERSAL,
                ),
                next_header.height().get(),
            )
            .expect("actual lifecycle pins the original four live Committee peers");
        assert_eq!(committee.validators(), peers.as_slice());
        assert_eq!(committee.fault_tolerance(), 1);
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "base-lane".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("base-governance".to_string()),
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: Vec::new(),
            },
        );
        statuses.insert(
            TestLaneId::new(1),
            LaneManifestStatus {
                lane: TestLaneId::new(1),
                alias: "elastic-lane-1".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: None,
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: Vec::new(),
            },
        );
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        let policy_manifests = Arc::clone(&manifests);
        let mut selected = None;
        for attempt in 0_u64..256 {
            let mut metadata = Metadata::default();
            metadata.insert(
                Name::from_str("route_attempt").expect("static metadata key"),
                Json::new(attempt),
            );
            let tx = TransactionBuilder::new(
                chain.network_id(),
                authority.clone(),
                fee_payment_with_gas_limit(TEST_GAS_LIMIT),
            )
            .with_metadata(metadata)
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(
                minimal_ivm_program(1),
            )))
            .sign(keypair.private_key());
            let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
            let (catalog_only, live_plan) = {
                let view = state.view();
                let ledger_time_ms =
                    u64::try_from(next_header.creation_time().as_millis()).expect("time fits");
                let catalog_only = crate::queue::evaluate_policy_with_catalog_and_world_at(
                    &view.nexus.routing_policy,
                    &view.nexus.lane_catalog,
                    &view.nexus.dataspace_catalog,
                    &accepted,
                    view.world(),
                    ledger_time_ms,
                )
                .expect("catalog-only route resolves");
                let live_plan =
                    crate::queue::evaluate_policy_plan_with_nexus_and_world_at_block_height(
                        &view.nexus,
                        &accepted,
                        view.world(),
                        ledger_time_ms,
                        next_header.height().get(),
                    )
                    .expect("live autoscale route resolves");
                (catalog_only, live_plan)
            };
            if catalog_only.lane_id == TestLaneId::SINGLE
                && live_plan.coordinator_route().lane_id == TestLaneId::new(1)
            {
                selected = Some(tx);
                break;
            }
        }
        let tx = selected.expect("fixture should find a tx routed to elastic lane");
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
        let header = next_header;
        let mut block = state.block(header);
        block.lane_manifests = Arc::clone(&policy_manifests);
        let mut ivm_cache = IvmCache::new();
        let result =
            execute_component_transaction_for_testing(&mut block, accepted, &mut ivm_cache, None);
        result.expect("live autoscale-routed transaction should bypass blocked base lane");
    }
    fn state_with_guarded_base_and_open_elastic_lane(
        chain: &ChainId,
        world: World,
    ) -> (State, Arc<LaneManifestRegistry>) {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let mut state = State::new_with_chain(world, kura, query_handle, chain.clone());
        let elastic_lane_id = TestLaneId::new(1);
        let mut elastic_lane = LaneConfig {
            id: elastic_lane_id,
            alias: "elastic-lane-1".to_string(),
            dataspace_id: TestDataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            ..LaneConfig::default()
        };
        elastic_lane
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
        elastic_lane
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "1".to_string());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);
        {
            let mut nexus = state.nexus_snapshot();
            nexus.autoscale.enabled = true;
            nexus.autoscale.min_lane_id = nonzero!(1_u32);
            nexus.autoscale.max_lane_id_exclusive = nonzero!(8_u32);
            state
                .set_nexus_from_config(nexus)
                .expect("enable pre-genesis autoscale policy");
            state
                .apply_autoscale_lane_lifecycle_for_tests(
                    &iroha_data_model::nexus::LaneLifecyclePlan {
                        additions: vec![elastic_lane],
                        retire: Vec::new(),
                    },
                )
                .expect("install the authenticated elastic lane");
        }
        let mut statuses = BTreeMap::new();
        statuses.insert(
            TestLaneId::SINGLE,
            LaneManifestStatus {
                lane: TestLaneId::SINGLE,
                alias: "base-lane".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("base-governance".to_string()),
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: Vec::new(),
            },
        );
        statuses.insert(
            elastic_lane_id,
            LaneManifestStatus {
                lane: elastic_lane_id,
                alias: "elastic-lane-1".to_string(),
                dataspace: TestDataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: None,
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: Vec::new(),
            },
        );
        // The deliberately unavailable base manifest belongs only to the component overlay;
        // canonical State retains the materialized source established by lane lifecycle.
        (
            state,
            Arc::new(LaneManifestRegistry::from_statuses(statuses)),
        )
    }
    #[test]
    fn accepted_external_and_sealed_inner_execute_from_the_original_signed_owner() {
        for sealed in [false, true] {
            let (world, authority, keypair) = world_with_authority("borrowed-source");
            let state = State::new(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            let chain = crate::block::tests::component_chain(state);
            let state = chain.state();
            let signed = TransactionBuilder::new(
                *state.network_id_ref(),
                authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([Log::new(Level::INFO, "original accepted source".to_owned())])
            .sign(keypair.private_key());
            signed
                .verify_signature()
                .expect("genuine fixture signature");
            let salt = [0x56; 32];
            let commitment =
                compute_sealed_transaction_commitment(state.network_id_ref(), &signed, salt, 3);
            let pending_key = sealed_commitment_state_key(&commitment);
            if sealed {
                // This component fixture supplies the exact prior commitment record; reveal
                // authentication below still checks its actual signed owner, salt and heights.
                let record = PendingSealedTransactionCommitment {
                    payload: SealedTransactionCommitmentPayload {
                        network_id: *state.network_id_ref(),
                        authority: authority.clone(),
                        commitment,
                        reveal_after_height: 2,
                        reveal_deadline_height: 3,
                        nonce: None,
                    },
                    commit_height: 1,
                    commit_index: 0,
                };
                let mut world = state.world.block();
                world
                    .smart_contract_state
                    .insert(pending_key.clone(), norito::to_bytes(&record).unwrap());
                world.commit();
            }
            let entrypoint = if sealed {
                TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                    commitment, signed, salt,
                ))
            } else {
                TransactionEntrypoint::External(signed)
            };
            let original = match &entrypoint {
                TransactionEntrypoint::External(signed) => signed,
                TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
                TransactionEntrypoint::SealedCommitment(_)
                | TransactionEntrypoint::AnonymousBallot(_) => {
                    unreachable!("fixture constructs only External and SealedReveal")
                }
            };
            let signed_bytes = original.encode_wire_v1().unwrap();
            let signed_hash = original.hash();
            let inner_call_hash = Hash::from(original.hash_as_entrypoint());
            let outer_hash = entrypoint.hash();
            let probe = crate::executor::signed_source_observation::Probe::new(original);
            let accepted =
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Borrowed(&entrypoint));
            let header = original_component_successor_header(state);
            let mut block = state.block(header);
            let mut overlay =
                block.transaction_for_fastpq_testing(Hash::from(entrypoint.execution_call_hash()));
            overlay.current_entrypoint_index = Some(1);
            overlay.current_network_entrypoint_hash = Some(outer_hash);
            let route =
                crate::queue::RoutingDecision::new(TestLaneId::SINGLE, TestDataSpaceId::UNIVERSAL);
            let policy_route =
                CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, route)
                    .expect("capture the actual outer route");
            if let TransactionEntrypoint::SealedReveal(reveal) = &entrypoint {
                let read = |reveal: &SealedTransactionReveal,
                            overlay: &mut StateTransaction<'_, '_>| {
                    StateBlock::validate_sealed_transaction_reveal(
                        reveal,
                        overlay,
                        &mut IvmCache::new(),
                        route,
                        &policy_route,
                    )
                };
                let budget =
                    norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
                let refused =
                    norito::with_decode_limits_scope(budget, || read(reveal, &mut overlay));
                assert!(matches!(
                    refused,
                    Err(ExecutionAttemptError::Deferred(original))
                        if original.decode_refusal().is_some()
                ));
                let mut wrong = reveal.clone();
                wrong.salt[0] ^= 1;
                assert!(matches!(
                    read(&wrong, &mut overlay),
                    Err(ExecutionAttemptError::Rejected(TransactionRejectionReason::Validation(
                        ValidationFail::NotPermitted(reason)
                    ))) if reason == "sealed transaction reveal does not match commitment"
                ));
                assert!(
                    overlay
                        .world
                        .smart_contract_state
                        .get(&pending_key)
                        .is_some()
                );
            }
            StateBlock::execute_accepted_transaction_in_overlay(
                accepted.admitted(),
                &mut overlay,
                &mut IvmCache::new(),
                route,
                &policy_route,
                None,
            )
            .expect("accepted body completes authored work from its original signed owner");
            probe.assert_observed_once();
            assert!(overlay.last_tx_gas_used > 0);
            assert!(!overlay.is_execution_deferred());
            assert_eq!(overlay.current_tx_hash, Some(signed_hash));
            assert_eq!(overlay.tx_call_hash, Some(inner_call_hash));
            assert_eq!(overlay.current_network_entrypoint_hash, Some(outer_hash));
            assert_eq!(overlay.current_lane_id, Some(route.lane_id));
            assert_eq!(overlay.current_dataspace_id, Some(route.dataspace_id));
            assert!(
                overlay
                    .world
                    .smart_contract_state
                    .get(&pending_key)
                    .is_none()
            );
            assert_eq!(original.encode_wire_v1().unwrap(), signed_bytes);
            original
                .verify_signature()
                .expect("source survives actual execution");
            drop(overlay);
            assert_eq!(
                block.world.smart_contract_state.get(&pending_key).is_some(),
                sealed,
                "discarding the caller-owned overlay rolls pending commitment removal back"
            );
        }
    }

    #[test]
    fn sealed_reveal_preserves_authenticated_routing_context() {
        use iroha_data_model::transaction::{
            Executable, TransactionBuilder, executable::IvmBytecode,
        };
        let chain: ChainId = "sealed-reveal-authenticated-route".parse().unwrap();
        let (world, authority, keypair) = world_with_authority("wonderland");
        let (state, policy_manifests) =
            state_with_guarded_base_and_open_elastic_lane(&chain, world);
        let signed = (0_u64..256)
            .find_map(|attempt| {
                let mut metadata = Metadata::default();
                metadata.insert(
                    Name::from_str("sealed_route_attempt").expect("static metadata key"),
                    Json::new(attempt),
                );
                let signed = TransactionBuilder::new(
                    *state.network_id_ref(),
                    authority.clone(),
                    fee_payment_with_gas_limit(TEST_GAS_LIMIT),
                )
                .with_metadata(metadata)
                .with_executable(Executable::Ivm(IvmBytecode::from_compiled(
                    minimal_ivm_program(1),
                )))
                .sign(keypair.private_key());
                let accepted = AcceptedTransaction::new_unchecked(Cow::Borrowed(&signed));
                let plan = {
                    let view = state.view();
                    evaluate_policy_plan_with_nexus_and_world_at_block_height(
                        &view.nexus,
                        &accepted,
                        view.world(),
                        0,
                        1,
                    )
                    .expect("fresh sealed-reveal route resolves")
                };
                (plan.coordinator_route().lane_id == TestLaneId::new(1)).then_some(signed)
            })
            .expect("fixture finds a transaction freshly routed to the open elastic lane");
        let salt = [0xA5; 32];
        let reveal_deadline_height = 2;
        let commitment = compute_sealed_transaction_commitment(
            state.network_id_ref(),
            &signed,
            salt,
            reveal_deadline_height,
        );
        let record = PendingSealedTransactionCommitment {
            payload: SealedTransactionCommitmentPayload {
                network_id: *state.network_id_ref(),
                authority: authority.clone(),
                commitment,
                reveal_after_height: 1,
                reveal_deadline_height,
                nonce: None,
            },
            commit_height: 0,
            commit_index: 0,
        };
        {
            let mut world = state.world.block();
            world.smart_contract_state.insert(
                sealed_commitment_state_key(&commitment),
                norito::to_bytes(&record).expect("encode pending sealed commitment"),
            );
            world.commit();
        }
        let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            commitment,
            signed.clone(),
            salt,
        ));
        let explicit_route =
            crate::queue::RoutingDecision::new(TestLaneId::SINGLE, TestDataSpaceId::UNIVERSAL);
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        block.lane_manifests = policy_manifests;
        let mut ivm_cache = IvmCache::new();
        // Capture the governed physical route in this explicit component scope, then
        // reopen elastic routing. Both outer and inner execution must keep that capability.
        let execute = |block: &mut StateBlock<'_>,
                       accepted: AcceptedTransaction<'_>,
                       index,
                       cache: &mut IvmCache| {
            let mut overlay = block.transaction_for_fastpq_testing(Hash::from(
                accepted.entrypoint().execution_call_hash(),
            ));
            overlay.current_entrypoint_index = Some(index);
            overlay.current_network_entrypoint_hash = Some(accepted.hash_as_entrypoint());
            overlay.current_tx_hash = accepted.external().map(SignedTransaction::hash);
            overlay.current_lane_id = Some(explicit_route.lane_id);
            overlay.current_dataspace_id = Some(explicit_route.dataspace_id);
            overlay.world.current_dataspace_id = Some(explicit_route.dataspace_id);
            overlay.nexus.autoscale.enabled = false;
            let captured =
                CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, explicit_route)
                    .expect("completed original physical policy capture");
            overlay.nexus.autoscale.enabled = true;
            StateBlock::execute_accepted_transaction_in_overlay(
                accepted.admitted(),
                &mut overlay,
                cache,
                explicit_route,
                &(captured),
                None,
            )
            .map_err(crate::execution_attempt::expect_completed_rejection)
        };
        let external_result = execute(
            &mut block,
            AcceptedTransaction::new_unchecked(Cow::Owned(signed)),
            0,
            &mut ivm_cache,
        );
        let reveal_result = execute(
            &mut block,
            AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(reveal)),
            1,
            &mut ivm_cache,
        );
        assert!(matches!(
            &external_result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::NotPermitted(_)
            ))
        ));
        assert_eq!(
            reveal_result, external_result,
            "sealed reveal must preserve the captured physical policy instead of re-deriving the open elastic route"
        );
        assert!(
            block
                .world
                .smart_contract_state
                .get(&sealed_commitment_state_key(&commitment))
                .is_some(),
            "a rejected reveal must roll back pending-commitment removal"
        );
    }
    #[test]
    fn sealed_reveal_replay_validation_checks_carrier_and_signed_alias() {
        let (authority, keypair) = gen_account_in("sealed-replay-identities");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed replay identity".to_owned())])
        .sign(keypair.private_key());
        let salt = [0x5A; 32];
        let deadline = 9;
        let commitment =
            compute_sealed_transaction_commitment(&test_network_id(), &signed, salt, deadline);
        let reveal = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            commitment,
            signed.clone(),
            salt,
        ));

        let identities = canonical_replay_alias_hashes(core::slice::from_ref(&reveal));

        assert_eq!(identities.len(), 2);
        assert!(identities.contains(&reveal.hash()));
        assert!(identities.contains(&signed.hash_as_entrypoint()));
    }
    #[test]
    fn sealed_reveal_membership_requires_exact_preblock_authentication() {
        let (authority, keypair) = gen_account_in("sealed-membership-authentication");
        let signed = TransactionBuilder::new(
            test_network_id(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed membership".to_owned())])
        .sign(keypair.private_key());
        let salt = [0x31; 32];
        let wrong_salt = [0x32; 32];
        let deadline = 9;
        let commitment =
            compute_sealed_transaction_commitment(&test_network_id(), &signed, salt, deadline);
        let exact = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            commitment,
            signed.clone(),
            salt,
        ));
        let wrong = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            commitment,
            signed.clone(),
            wrong_salt,
        ));
        let missing = TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
            Hash::new(b"missing sealed commitment"),
            signed.clone(),
            salt,
        ));
        let record = PendingSealedTransactionCommitment {
            payload: SealedTransactionCommitmentPayload {
                network_id: test_network_id(),
                authority,
                commitment,
                reveal_after_height: 2,
                reveal_deadline_height: deadline,
                nonce: None,
            },
            commit_height: 1,
            commit_index: 0,
        };
        let frame = norito::encode_canonical(&record).expect("current pending commitment frame");
        assert_eq!(
            <PendingSealedTransactionCommitment as norito::NoritoSchema>::nominal_name(),
            "iroha_core::tx::PendingSealedTransactionCommitment",
        );
        assert_eq!(
            <PendingSealedTransactionCommitment as norito::NoritoSchema>::frame_name(),
            "iroha_core::tx::PendingSealedTransactionCommitment",
        );
        assert_eq!(
            frame[6..22],
            norito::schema::identity::frame_hash::<PendingSealedTransactionCommitment>()
        );
        let decoded = norito::decode_canonical::<PendingSealedTransactionCommitment>(&frame)
            .expect("current pending commitment roundtrip");
        assert_eq!(decoded.payload, record.payload);
        assert_eq!(
            (decoded.commit_height, decoded.commit_index),
            (record.commit_height, record.commit_index)
        );
        assert_eq!(
            norito::encode_canonical(&decoded).expect("re-encode commitment"),
            frame
        );
        let mut wrong_owner = frame.clone();
        wrong_owner[6..22]
            .copy_from_slice(&norito::schema::identity::frame_hash::<TransactionEntrypoint>());
        assert!(matches!(
            norito::decode_canonical::<PendingSealedTransactionCommitment>(&wrong_owner),
            Err(norito::Error::SchemaMismatch)
        ));
        assert!(
            norito::decode_canonical::<PendingSealedTransactionCommitment>(
                &frame[..frame.len() - 1]
            )
            .is_err()
        );
        let mut trailing = frame;
        trailing.push(0);
        assert!(norito::decode_canonical::<PendingSealedTransactionCommitment>(&trailing).is_err());
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        {
            let mut world = state.world.block();
            world.smart_contract_state.insert(
                sealed_commitment_state_key(&commitment),
                norito::to_bytes(&record).expect("encode pending sealed commitment"),
            );
            world.commit();
        }

        let early_block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, 0, 0));
        let early =
            canonical_carrier_membership_hashes(&early_block, core::slice::from_ref(&exact));
        assert_eq!(early, vec![exact.hash()]);
        drop(early_block);

        let open_block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 0, 0));
        let TransactionEntrypoint::SealedReveal(pending) = &exact else {
            unreachable!()
        };
        let TransactionEntrypoint::SealedReveal(absent) = &missing else {
            unreachable!()
        };
        let budget = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
        norito::with_decode_limits_scope(budget, || {
            let refused = sealed_reveal_execution_key(&open_block, pending).unwrap_err();
            assert!(refused.decode_refusal().is_some());
            assert_eq!(
                sealed_reveal_execution_key(&open_block, absent).unwrap(),
                (u64::MAX, absent.commitment, u64::MAX)
            );
            let refused =
                authenticated_signed_replay_alias(&open_block.world, 2, &exact).unwrap_err();
            assert!(refused.decode_refusal().is_some());
        });
        assert_eq!(
            sealed_reveal_execution_key(&open_block, pending).unwrap(),
            (record.commit_height, commitment, record.commit_index)
        );
        assert!(matches!(pending_sealed_record(Some(&wrong_owner)),
            Err(failure) if failure.reason() == ivm::error::ExecutionDeferral::LocalInvariantViolation));
        let missing_identities =
            canonical_carrier_membership_hashes(&open_block, core::slice::from_ref(&missing));
        assert_eq!(missing_identities, vec![missing.hash()]);
        let wrong_identities =
            canonical_carrier_membership_hashes(&open_block, core::slice::from_ref(&wrong));
        assert_eq!(wrong_identities, vec![wrong.hash()]);
        let exact_identities =
            canonical_carrier_membership_hashes(&open_block, core::slice::from_ref(&exact));
        let mut visited = Vec::new();
        for_each_canonical_carrier_membership_hash(
            &open_block.world,
            2,
            core::slice::from_ref(&exact),
            |carrier, alias| {
                visited.push(carrier);
                visited.extend(alias);
            },
        )
        .unwrap();
        assert_eq!(visited, exact_identities);
        assert_eq!(exact_identities.len(), 2);
        let alias_bytes = std::alloc::Layout::array::<HashOf<TransactionEntrypoint>>(2)
            .unwrap()
            .size();
        let alias_budget = iroha_allocation::AllocationBudget::new(alias_bytes);
        let mut paid_aliases = iroha_allocation::ChargedBuffer::new(2, &alias_budget)
            .expect("exact two-identity backing admits at its capacity boundary");
        for_each_canonical_carrier_membership_hash(
            &open_block.world,
            2,
            core::slice::from_ref(&exact),
            |carrier, alias| {
                paid_aliases.append(std::slice::from_ref(&carrier)).unwrap();
                paid_aliases.append(alias.as_slice()).unwrap();
            },
        )
        .unwrap();
        assert_eq!(paid_aliases.as_slice(), exact_identities);
        assert_eq!(alias_budget.reserved_bytes(), alias_bytes);
        drop(paid_aliases);
        assert_eq!(alias_budget.reserved_bytes(), 0);
        assert!(exact_identities.contains(&exact.hash()));
        assert!(exact_identities.contains(&signed.hash_as_entrypoint()));
        drop(open_block);

        let late_block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, 0, 0));
        let late = canonical_carrier_membership_hashes(&late_block, core::slice::from_ref(&exact));
        assert_eq!(late, vec![exact.hash()]);
    }
    #[test]
    fn rejected_confidential_work_consumes_the_next_overlay_block_budget() {
        let mut state = State::new_for_testing(
            World::new(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut zk = state.installed_zk().clone();
        zk.max_confidential_ops_per_block = 1;
        zk.max_verify_calls_per_block = 1;
        zk.max_verify_calls_per_tx = 2;
        zk.max_proof_bytes_block = 64;
        zk.max_proof_size_bytes = 64;
        state
            .set_zk(zk)
            .expect("empty state accepts focused confidential limits");
        let header = BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        let mut rejected = block.transaction();
        rejected
            .register_confidential_proof(8)
            .expect("first attempted proof fits the block budget");
        let work = (
            rejected.zk_confidential_ops_in_tx,
            rejected.zk_verify_calls_in_tx,
            rejected.zk_proof_bytes_in_tx,
            rejected.confidential_gas_used_in_tx,
        );
        drop(rejected);
        block.account_confidential_work_v1(work.0, work.1, work.2, work.3);

        let mut next = block.transaction();
        let error = next
            .register_confidential_proof(8)
            .expect_err("a rejected proof must still exhaust the one-call block budget");
        assert!(
            matches!(&error,
                iroha_data_model::isi::error::InstructionExecutionError::InvalidParameter(
                    iroha_data_model::isi::error::InvalidParameterError::SmartContract(reason)
                ) if reason == "confidential verify calls per block exceeded"
            ),
            "the next overlay must reject at the block verify-call quota: {error:?}"
        );
    }
    #[test]
    fn zero_block_gas_limit_remains_unlimited_in_transaction_executor() {
        let chain: ChainId = "zero-block-gas-unlimited".parse().expect("chain id");
        let (world, authority, keypair) = world_with_authority("wonderland");
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        let chain = crate::block::tests::component_chain(state);
        let state = chain.state();
        let signed = TransactionBuilder::new(
            *state.network_id_ref(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "unlimited block gas".to_owned())])
        .sign(keypair.private_key());
        let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
        let header = original_component_successor_header(state);
        let mut block = state.block(header);
        block.gas_limit_per_block = 0;
        let mut cache = IvmCache::new();

        let mut overlay = block.transaction_for_fastpq_testing(Hash::from(
            accepted.entrypoint().execution_call_hash(),
        ));
        let route =
            crate::queue::RoutingDecision::new(TestLaneId::SINGLE, TestDataSpaceId::UNIVERSAL);
        let policy_route = CapturedNetworkPolicyRoute::for_component(&accepted, &overlay, route)
            .expect("completed original physical policy capture");
        let result = StateBlock::execute_accepted_transaction_in_overlay(
            accepted.admitted(),
            &mut overlay,
            &mut cache,
            route,
            &policy_route,
            None,
        );
        result.expect("zero block gas limit must mean unlimited");
        assert!(overlay.last_tx_gas_used > 0);
    }
    fn faucet_marker_metadata(semantic_hash: &str) -> Metadata {
        let mut metadata = Metadata::default();
        metadata.insert(
            iroha_data_model::transaction::FAUCET_CLAIM_MARKER_VERSION_METADATA_KEY
                .parse()
                .expect("marker version metadata key"),
            Json::new(iroha_data_model::transaction::FAUCET_CLAIM_MARKER_VERSION_V1),
        );
        metadata.insert(
            iroha_data_model::transaction::PREPARED_OPERATION_METADATA_KEY
                .parse()
                .expect("operation metadata key"),
            Json::new(iroha_data_model::transaction::PREPARED_FAUCET_OPERATION.to_owned()),
        );
        metadata.insert(
            iroha_data_model::transaction::PREPARED_SEMANTIC_HASH_METADATA_KEY
                .parse()
                .expect("semantic hash metadata key"),
            Json::new(semantic_hash.to_owned()),
        );
        metadata
    }

    fn marked_test_transaction(
        network_id: iroha_data_model::NetworkId,
        authority: AccountId,
        keypair: &KeyPair,
        semantic_hash: &str,
        instructions: impl IntoIterator<Item = InstructionBox>,
    ) -> SignedTransaction {
        TransactionBuilder::new(
            network_id,
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(faucet_marker_metadata(semantic_hash))
        .with_instructions(instructions)
        .sign(keypair.private_key())
    }

    fn faucet_test_asset_definition(
        owner: &AccountId,
    ) -> (Domain, AssetDefinitionId, AssetDefinition) {
        let domain_id = DomainId::try_new("faucet", "universal").expect("faucet test domain");
        let definition_id = AssetDefinitionId::derive_from_components(
            domain_id.clone(),
            "claim_coin".parse().expect("faucet test asset name"),
        );
        let domain = Domain::new(domain_id).build(owner);
        let definition = AssetDefinition::new(
            definition_id.clone(),
            "Faucet claim coin".to_owned(),
            NumericSpec::integer(),
            AssetBalancePolicy::Global,
            None,
        )
        .build(owner);
        (domain, definition_id, definition)
    }

    fn faucet_test_transfer(
        definition: &AssetDefinitionId,
        source: &AccountId,
        destination: &AccountId,
        amount: u32,
    ) -> InstructionBox {
        Transfer::asset_quantity(
            AssetId::new(definition.clone(), source.clone()),
            amount,
            destination.clone(),
        )
        .into()
    }

    #[test]
    fn faucet_claim_marker_is_authority_scoped_and_consumed_once() {
        let chain: ChainId = "faucet-claim-consumed-once".parse().expect("chain id");
        let (faucet, faucet_keypair) = gen_ed25519_account();
        let (other, other_keypair) = gen_ed25519_account();
        let (recipient, _) = gen_ed25519_account();
        let (domain, definition_id, definition) = faucet_test_asset_definition(&faucet);
        let original_chain = || {
            let world = World::with_assets(
                [domain.clone()],
                [
                    Account::new(faucet.clone()).build(&faucet),
                    Account::new(other.clone()).build(&other),
                    Account::new(recipient.clone()).build(&recipient),
                ],
                [definition.clone()],
                [
                    Asset::new(AssetId::new(definition_id.clone(), faucet.clone()), 10_u32),
                    Asset::new(AssetId::new(definition_id.clone(), other.clone()), 10_u32),
                ],
                [],
            );
            let mut config = crate::sumeragi::test_chain::TestChainConfig::new(world, 0);
            config.chain_id = chain.clone();
            crate::sumeragi::test_chain::CertifiedTestChain::start(config)
                .expect("same original signed faucet genesis")
        };
        let mut chain = original_chain();
        let semantic_hash = "ab".repeat(Hash::LENGTH);
        let first = marked_test_transaction(
            chain.network_id(),
            faucet.clone(),
            &faucet_keypair,
            &semantic_hash,
            [faucet_test_transfer(&definition_id, &faucet, &recipient, 1)],
        );
        let marker_path = faucet_claim_consumption_marker(&first)
            .expect("valid marker")
            .expect("marker present")
            .0;
        let first_hash = first.hash();
        chain.commit(vec![first]);
        let committed = chain.committed(2);
        let first_result = committed
            .block()
            .network_output_at(0)
            .expect("actual certified original faucet output")
            .1
            .result
            .0
            .clone();
        first_result.expect("first authority-scoped claim succeeds");
        assert!(
            chain
                .state()
                .view()
                .world()
                .smart_contract_state
                .get(&marker_path)
                .is_some(),
            "successful execution persists its claim marker"
        );
        let state = chain.state();
        assert!(
            state
                .view()
                .world()
                .smart_contract_state
                .get(&marker_path)
                .is_some(),
            "claim marker must survive the transaction overlay commit"
        );
        let snapshot =
            norito::json::to_value(state.as_ref()).expect("serialize marker-bearing state");
        assert!(matches!(
            crate::state::deserialize::KuraSeed {
                execution_budget: iroha_allocation::AllocationBudget::new(
                    iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
                ),
                lane_manifests: state.lane_manifests.read().clone(),
                kura: Kura::blank_kura_for_testing(),
                query_handle: LiveQueryStore::start_test(),
                #[cfg(feature = "telemetry")]
                telemetry: crate::telemetry::StateTelemetry::default(),
            }
            .into_state_from_json(snapshot),
            Err(crate::state::deserialize::StateRestoreError::SuccessorRequired { .. })
        ));
        let mut replay = original_chain();
        assert_eq!(replay.network_id(), chain.network_id());
        replay
            .replay_from(&chain)
            .expect("restore only the original certified faucet prefix");
        let restarted = replay.state();
        assert!(
            restarted
                .view()
                .world()
                .smart_contract_state
                .get(&marker_path)
                .is_some(),
            "claim marker must survive original native replay"
        );
        let replay_header = original_component_successor_header(restarted);
        let mut ivm_cache = IvmCache::new();
        let mut replay_block = restarted.block(replay_header);

        let duplicate = marked_test_transaction(
            chain.network_id(),
            faucet.clone(),
            &faucet_keypair,
            &semantic_hash,
            [faucet_test_transfer(&definition_id, &faucet, &recipient, 2)],
        );
        assert_ne!(duplicate.hash(), first_hash);
        let duplicate_result = execute_component_transaction_for_testing(
            &mut replay_block,
            AcceptedTransaction::new_unchecked(Cow::Owned(duplicate)),
            &mut ivm_cache,
            None,
        );
        assert!(
            matches!(
                &duplicate_result,
                Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(
                    message
                ))) if message == "faucet claim was already consumed"
            ),
            "same authority and semantic claim must fail deterministically: {duplicate_result:?}"
        );

        let other_tx = marked_test_transaction(
            chain.network_id(),
            other.clone(),
            &other_keypair,
            &semantic_hash,
            [faucet_test_transfer(&definition_id, &other, &recipient, 1)],
        );
        let other_path = faucet_claim_consumption_marker(&other_tx)
            .expect("valid other marker")
            .expect("other marker present")
            .0;
        assert_ne!(marker_path, other_path);
        let other_result = execute_component_transaction_for_testing(
            &mut replay_block,
            AcceptedTransaction::new_unchecked(Cow::Owned(other_tx)),
            &mut ivm_cache,
            None,
        );
        other_result.expect("another authority cannot be pre-consumed");
    }

    #[test]
    fn failed_faucet_transaction_does_not_burn_claim_marker() {
        let chain: ChainId = "failed-faucet-claim-rolls-back".parse().expect("chain id");
        let (faucet, faucet_keypair) = gen_account_in("faucet");
        let (recipient, _) = gen_account_in("faucet-recipient");
        let (domain, definition_id, definition) = faucet_test_asset_definition(&faucet);
        let world = World::with_assets(
            [domain],
            [
                Account::new(faucet.clone()).build(&faucet),
                Account::new(recipient.clone()).build(&recipient),
            ],
            [definition],
            [Asset::new(
                AssetId::new(definition_id.clone(), faucet.clone()),
                10_u32,
            )],
            [],
        );
        let state = State::new_with_chain(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            chain,
        );
        let chain = crate::block::tests::component_chain(state);
        let state = chain.state();
        let semantic_hash = "cd".repeat(Hash::LENGTH);
        let failing = marked_test_transaction(
            chain.network_id(),
            faucet.clone(),
            &faucet_keypair,
            &semantic_hash,
            [faucet_test_transfer(
                &definition_id,
                &faucet,
                &recipient,
                11,
            )],
        );
        let marker_path = faucet_claim_consumption_marker(&failing)
            .expect("valid marker")
            .expect("marker present")
            .0;
        let header = original_component_successor_header(state);
        let mut block = state.block(header);
        let mut ivm_cache = IvmCache::new();
        let failure = execute_component_transaction_for_testing(
            &mut block,
            AcceptedTransaction::new_unchecked(Cow::Owned(failing)),
            &mut ivm_cache,
            None,
        );
        assert!(failure.is_err(), "overdrawn faucet transfer must fail");
        assert!(
            block.world.smart_contract_state.get(&marker_path).is_none(),
            "failed execution must drop its staged marker"
        );

        let retry = marked_test_transaction(
            chain.network_id(),
            faucet.clone(),
            &faucet_keypair,
            &semantic_hash,
            [faucet_test_transfer(&definition_id, &faucet, &recipient, 1)],
        );
        let retry_result = execute_component_transaction_for_testing(
            &mut block,
            AcceptedTransaction::new_unchecked(Cow::Owned(retry)),
            &mut ivm_cache,
            None,
        );
        retry_result.expect("corrected transaction consumes the unburned claim");
        assert!(block.world.smart_contract_state.get(&marker_path).is_some());
    }

    #[test]
    fn faucet_claim_marker_requires_exact_executable_shape() {
        let (authority, keypair) = gen_account_in("faucet");
        let (foreign_source, _) = gen_account_in("foreign-source");
        let (destination, _) = gen_account_in("destination");
        let (other_destination, _) = gen_account_in("other-destination");
        let (_, definition_id, _) = faucet_test_asset_definition(&authority);
        let semantic_hash = "ef".repeat(Hash::LENGTH);
        let transfer = || faucet_test_transfer(&definition_id, &authority, &destination, 1);
        let registration =
            || InstructionBox::from(Register::account(Account::new(destination.clone())));

        let without_registration = marked_test_transaction(
            test_network_id(),
            authority.clone(),
            &keypair,
            &semantic_hash,
            [transfer()],
        );
        assert!(
            faucet_claim_consumption_marker(&without_registration)
                .expect("one direct faucet transfer is valid")
                .is_some()
        );
        let with_registration = marked_test_transaction(
            test_network_id(),
            authority.clone(),
            &keypair,
            &semantic_hash,
            [registration(), transfer()],
        );
        assert!(
            faucet_claim_consumption_marker(&with_registration)
                .expect("plain destination registration and transfer are valid")
                .is_some()
        );

        let mut annotated_metadata = Metadata::default();
        annotated_metadata.insert(
            "annotation".parse().expect("annotation metadata key"),
            Json::new("not a plain registration".to_owned()),
        );
        let annotated_registration = InstructionBox::from(Register::account(
            Account::new(destination.clone()).with_metadata(annotated_metadata),
        ));
        let identified_registration = InstructionBox::from(Register::account(
            Account::new(destination.clone()).with_uaid(Some(
                iroha_data_model::nexus::UniversalAccountId::from_hash(Hash::new(
                    b"decorated-faucet-registration",
                )),
            )),
        ));
        let cases = [
            (
                "log-only",
                vec![Log::new(Level::INFO, "not a faucet transfer".to_owned()).into()],
            ),
            (
                "non-asset transfer",
                vec![
                    Transfer::asset_definition(
                        authority.clone(),
                        definition_id.clone(),
                        destination.clone(),
                    )
                    .into(),
                ],
            ),
            (
                "zero asset transfer",
                vec![faucet_test_transfer(
                    &definition_id,
                    &authority,
                    &destination,
                    0,
                )],
            ),
            (
                "foreign-source asset transfer",
                vec![faucet_test_transfer(
                    &definition_id,
                    &foreign_source,
                    &destination,
                    1,
                )],
            ),
            (
                "authority self-transfer",
                vec![faucet_test_transfer(
                    &definition_id,
                    &authority,
                    &authority,
                    1,
                )],
            ),
            ("register-only", vec![registration()]),
            (
                "registration destination mismatch",
                vec![
                    Register::account(Account::new(other_destination.clone())).into(),
                    transfer(),
                ],
            ),
            (
                "annotated registration",
                vec![annotated_registration, transfer()],
            ),
            (
                "identified registration",
                vec![identified_registration, transfer()],
            ),
            (
                "registration after transfer",
                vec![transfer(), registration()],
            ),
            (
                "duplicate registration",
                vec![registration(), registration(), transfer()],
            ),
            (
                "extra instruction",
                vec![
                    transfer(),
                    Log::new(Level::INFO, "extra side effect".to_owned()).into(),
                ],
            ),
        ];
        for (case, instructions) in cases {
            let tx = marked_test_transaction(
                test_network_id(),
                authority.clone(),
                &keypair,
                &semantic_hash,
                instructions,
            );
            assert!(
                matches!(
                    faucet_claim_consumption_marker(&tx).map_err(crate::execution_attempt::expect_completed_rejection),
                    Err(ValidationFail::NotPermitted(message))
                        if message == FAUCET_CLAIM_EXECUTABLE_SHAPE_ERROR
                ),
                "{case} must not allocate a consensus faucet marker"
            );
        }

        let indirect = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(faucet_marker_metadata(&semantic_hash))
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(Vec::new())))
        .sign(keypair.private_key());
        assert!(matches!(
            faucet_claim_consumption_marker(&indirect).map_err(crate::execution_attempt::expect_completed_rejection),
            Err(ValidationFail::NotPermitted(message))
                if message == FAUCET_CLAIM_EXECUTABLE_SHAPE_ERROR
        ));
    }

    #[test]
    fn faucet_claim_marker_metadata_fails_closed() {
        let (authority, keypair) = gen_account_in("faucet");
        let mut malformed = faucet_marker_metadata(&"AB".repeat(Hash::LENGTH));
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(core::mem::take(&mut malformed))
        .with_instructions([Log::new(Level::INFO, "malformed marker".to_owned())])
        .sign(keypair.private_key());
        assert!(matches!(
            faucet_claim_consumption_marker(&tx).map_err(crate::execution_attempt::expect_completed_rejection),
            Err(ValidationFail::NotPermitted(message))
                if message.contains("canonical lowercase hexadecimal")
        ));
    }

    #[test]
    fn prepared_faucet_operation_requires_claim_marker() {
        let (authority, keypair) = gen_account_in("faucet");
        let mut metadata = Metadata::default();
        metadata.insert(
            iroha_data_model::transaction::PREPARED_OPERATION_METADATA_KEY
                .parse()
                .expect("operation metadata key"),
            Json::new(iroha_data_model::transaction::PREPARED_FAUCET_OPERATION.to_owned()),
        );
        metadata.insert(
            iroha_data_model::transaction::PREPARED_SEMANTIC_HASH_METADATA_KEY
                .parse()
                .expect("semantic hash metadata key"),
            Json::new("ab".repeat(Hash::LENGTH)),
        );
        let tx = TransactionBuilder::new(
            test_network_id(),
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_instructions([Log::new(Level::INFO, "unmarked faucet claim".to_owned())])
        .sign(keypair.private_key());

        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refusal =
            norito::with_decode_limits_scope(budget, || faucet_claim_consumption_marker(&tx));
        assert!(
            matches!(&refusal, Err(ExecutionAttemptError::Deferred(original))
            if original.decode_refusal().is_some()),
            "{refusal:?}"
        );
        assert!(matches!(
            faucet_claim_consumption_marker(&tx).map_err(crate::execution_attempt::expect_completed_rejection),
            Err(ValidationFail::NotPermitted(message))
                if message
                    == "prepared faucet operation requires faucet claim marker version metadata"
        ));
    }

    include!("tx/lane_manifest_privacy_registry_test.rs");
    /// Lightweight end-to-end harness for exercising transaction, trigger, and block flow in tests.
    pub struct Sandbox {
        /// In-memory state under test.
        pub state: State,
        /// Buffered transactions that will be packed into the next block.
        pub transactions: Vec<SignedTransaction>,
    }
    /// Handle returned by [`Sandbox::block`] for asserting and committing a prepared block.
    pub struct SandboxBlock<'state> {
        /// View into the mutable world state for this block.
        pub state: Box<StateBlock<'state>>,
        /// The signed block prepared from queued transactions.
        pub block: Option<SignedBlock>,
        /// Original recorder acquired before the first block effect.
        recording: Option<crate::exec_witness::ExecWitnessGuard>,
    }
    /// Short names of pre-created test accounts used by the sandbox.
    pub const ACCOUNTS_STR: [&str; 5] = ["alice", "bob", "carol", "dave", "eve"];
    /// Initial balances for the sandbox asset, keyed by account short name.
    pub static INIT_BALANCE: LazyLock<AccountBalance> =
        LazyLock::new(|| ACCOUNTS_STR.into_iter().zip([60, 10, 10, 10, 10]).collect());
    /// Default maximum smart contract execution depth used by the sandbox.
    pub const INIT_EXECUTION_DEPTH: u8 = u8::MAX;
    /// Mapping from account short name to its numeric asset balance.
    pub type AccountBalance = std::collections::BTreeMap<&'static str, u64>;
    /// Mapping from account short name to its credentials (ID and key).
    pub type AccountMap = std::collections::BTreeMap<&'static str, Credential>;
    /// Mapping from account identifier to its short alias.
    pub type AccountAliasMap = std::collections::BTreeMap<AccountId, &'static str>;
    /// Domain used for all sandbox entities.
    pub const DOMAIN_STR: &str = "wonderland";
    /// Asset definition name used by the sandbox.
    pub const ASSET_STR: &str = "rose";
    /// Pre-parsed domain identifier for the sandbox domain.
    pub static DOMAIN: LazyLock<DomainId> =
        LazyLock::new(|| DomainId::try_new(DOMAIN_STR, "universal").unwrap());
    /// Pre-parsed asset definition identifier for the sandbox asset.
    pub static ASSET: LazyLock<AssetDefinitionId> = LazyLock::new(|| {
        AssetDefinitionId::derive_from_components(
            DOMAIN.clone(),
            ASSET_STR.parse().expect("sandbox asset name is valid"),
        )
    });
    const SANDBOX_ACCOUNT_KEYS: [(&str, &str, &str); 5] = [
        (
            "alice",
            "ed0120FF365BDAA7CB998DBE6505CA8911C8C85C9ADBBF3A9CD4DF4FFAE5A09723590F",
            "5309423ca944339f556bdbaa648e6f962ca680c7a07ca4bfdaeb92c2e84c0631",
        ),
        (
            "bob",
            "ed01200B25F5244DCFA449F1A00758C1652F3BD912FE5ADF3244B084D84BC11548C640",
            "79a36c14bca68bd098e2968d03fa0ec1dc44f863aeb2cf775892352696f27943",
        ),
        (
            "carol",
            "ed0120D3E0032F42620A333DC05AF7B72C5D5613286505AD6590356046FA23C3231EDD",
            "64942ccc247311f9265ef5144962da8a462e788174d7a3d586fbd31633a6d7ef",
        ),
        (
            "dave",
            "ed01206AA7B199B45261F2A9C71B7644F9346EF5B1A8DCD59F90B0C6B954DD5DF320DC",
            "608673cd53310dbec45a8cca4716968712d1b4986b4dc7294d75028bcf7ac34e",
        ),
        (
            "eve",
            "ed012040C2A4B02CCAD1EFEBDF9BDB77AACCECC8A7BDEA2C6E543719FDD3B6DD21DA74",
            "bc4ff9e3d5cc415426f864c513f974ccd5ab2f86cda19fc20c4e1fec86585fa1",
        ),
    ];
    /// Pre-derived credentials for sandbox accounts (IDs and private keys).
    pub static ACCOUNT: LazyLock<AccountMap> = LazyLock::new(|| {
        SANDBOX_ACCOUNT_KEYS
            .iter()
            .map(|(name, public, private_hex)| {
                let signatory: iroha_crypto::PublicKey = public.parse().unwrap();
                let id = AccountId::new(signatory);
                let key = iroha_crypto::PrivateKey::from_hex(
                    iroha_crypto::Algorithm::Ed25519,
                    private_hex,
                )
                .unwrap();
                (*name, Credential { id, key })
            })
            .collect()
    });
    /// Reverse lookup from account identifier to its sandbox alias.
    pub static ACCOUNT_ALIAS_BY_ID: LazyLock<AccountAliasMap> = LazyLock::new(|| {
        ACCOUNT
            .iter()
            .map(|(alias, cred)| (cred.id.clone(), *alias))
            .collect()
    });
    include!("tx/sandbox_state_tests.rs");
}
#[cfg(test)]
include!("tx/numeric_to_u64_tests.rs");

#[cfg(test)]
pub(crate) mod anonymous_ballot_tests;
