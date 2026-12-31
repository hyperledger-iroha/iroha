use super::{default_oracle, *};
use iroha_model_base::chain::ChainId;
#[cfg(test)]
use norito::codec::DecodeAll;
use norito::json::{self, JsonDeserialize, JsonSerialize};
use std::{collections::BTreeMap, marker::PhantomData};
#[cfg(test)]
std::thread_local! {
    static SNAPSHOT_NORITO_CANONICAL_PASSES: std::cell::Cell<usize> = const {
        std::cell::Cell::new(0)
    };
}

/// Snapshot syntax is distinct from a local refusal by the original State pool.
#[derive(Debug, thiserror::Error)]
pub enum StateRestoreError {
    /// Original complete parameter graph/control custody refused restoration.
    #[error(transparent)]
    Parameters(parameter_cell::ParameterCellRestoreError),
    /// Original empty World initialization failed before replay.
    #[error(transparent)]
    WorldInitialization(#[from] WorldConstructionError),
    /// The snapshot has no certified complete-State root; reconstruct it by native replay.
    #[error(
        "snapshot restoration without a certified complete-State root requires signed-genesis and certified-history replay"
    )]
    NativeExecutionReplayRequired,
    /// The snapshot does not satisfy the canonical typed schema.
    #[error(transparent)]
    Serialization(#[from] json::Error),
    /// Local resources refused restore; this does not invalidate the snapshot.
    #[error(transparent)]
    Admission(#[from] StateAdmissionError),
    /// Original finite resources refused immutable native lane signer/sample ownership.
    #[error("snapshot native lane custody admission deferred: {0}")]
    NativeLaneCustody(#[source] iroha_data_model::sumeragi_lanes::LaneStateAdmissionError),
    /// Original finite resources refused canonical native schedule ownership.
    #[error("snapshot native schedule admission deferred: {0}")]
    NativeSchedule(#[source] crate::sumeragi::schedule::ScheduleError),
    /// Original resources refused a fully authenticated retained beacon session.
    #[error("snapshot beacon session admission failed: {0}")]
    BeaconSession(#[source] crate::beacon::GlobalThresholdBeaconSessionError),
    /// Original finite resources refused the Global coordinator or native participant graph.
    #[error("snapshot native AMX admission deferred: {0}")]
    NativeAmx(#[source] crate::sumeragi::amx::NativeAmxAdmissionError),
    /// Original resources refused canonical immutable evidence graph restoration.
    #[error("snapshot native evidence admission deferred: {0}")]
    Evidence(#[source] crate::sumeragi::evidence::record::EvidenceRecordRestoreError),
    /// Original resources refused SCCP generation or anchor custody during restore.
    #[error("snapshot SCCP custody admission failed: {0}")]
    Sccp(#[from] sccp_snapshot_state::SccpRestoreError),
    /// The local VM image could not be constructed before restoring State.
    #[error("snapshot State VM initialization deferred: {0}")]
    VmInitialization(#[source] ivm::VMError),
    /// An original storage reader or publication is locally unavailable during restore.
    #[error("snapshot State reader unavailable: {0}")]
    StateRead(#[source] StateViewError),
    /// Original execution resources refused this local restore attempt.
    #[error("snapshot State execution deferred: {0}")]
    ExecutionDeferred(#[source] crate::execution_attempt::ExecutionDeferred),
    /// This release does not implement or qualify the restored selected definition.
    #[error("snapshot runtime selection requires unsupported definition {0}")]
    RuntimeUnsupported(iroha_data_model::runtime::definition::DefinitionId),
    /// The original selected runtime support observation rejected its descriptor language.
    #[error(transparent)]
    RuntimeSupport(crate::runtime::attestation::ReleaseSupportError),
    /// The release catalog could not establish its immutable support inventory.
    #[error(transparent)]
    RuntimeCatalog(crate::runtime::CatalogError),
    /// Kura holds no certified successor of the snapshot tip; under the keyed profile
    /// that successor's certified parent root binds the complete published State.
    #[error("snapshot State at height {height} has no certified successor block in Kura")]
    SuccessorRequired {
        /// Height of the snapshot tip.
        height: u64,
    },
}
impl From<native_execution_tip::TipRestoreError> for StateRestoreError {
    fn from(error: native_execution_tip::TipRestoreError) -> Self {
        match error {
            native_execution_tip::TipRestoreError::GenesisReplayRequired => {
                Self::NativeExecutionReplayRequired
            }
            native_execution_tip::TipRestoreError::SuccessorRequired { height } => {
                Self::SuccessorRequired { height }
            }
            native_execution_tip::TipRestoreError::History(message) => {
                Self::Serialization(json::Error::InvalidField {
                    field: "native_execution_tip".into(),
                    message,
                })
            }
            native_execution_tip::TipRestoreError::Field { field, message } => {
                Self::Serialization(json::Error::InvalidField {
                    field: field.into(),
                    message,
                })
            }
            native_execution_tip::TipRestoreError::Admission(error) => {
                Self::Admission(StateAdmissionError::Storage(error))
            }
            native_execution_tip::TipRestoreError::Deferred(original) => {
                Self::ExecutionDeferred(original)
            }
        }
    }
}

const CURRENT_COMMITTEE: &str = "world.validator_committee";
const PREVIOUS_COMMITTEE: &str = "world.validator_committee.revert";

/// Feed one block of the shared certified walk to the committee cut that contains it.
fn observe_committee<W: WorldReadOnly>(
    progress: &mut Option<validator_committee::CommittedProgress<'_, W>>,
    field: &'static str,
    certified: &native_execution_tip::RestoredCertifiedBlock<'_>,
) -> Result<(), native_execution_tip::TipRestoreError> {
    match progress {
        Some(progress) if certified.height() <= progress.height() => match certified {
            native_execution_tip::RestoredCertifiedBlock::Native(block) => progress.observe(block),
            native_execution_tip::RestoredCertifiedBlock::Portable(block) => {
                progress.observe_portable(block)
            }
            native_execution_tip::RestoredCertifiedBlock::Taira(block) => {
                progress.observe_taira(block)
            }
            native_execution_tip::RestoredCertifiedBlock::Adopted(approval) => {
                progress.observe_adoption(approval)
            }
        }
        .map_err(|error| committee_refusal(field, error)),
        _ => Ok(()),
    }
}

/// A committee-progress refusal names the snapshot field whose cut it checks.
fn committee_refusal(
    field: &'static str,
    error: ExecutionAttemptError<String>,
) -> native_execution_tip::TipRestoreError {
    match error {
        ExecutionAttemptError::Deferred(original) => {
            native_execution_tip::TipRestoreError::Deferred(original)
        }
        ExecutionAttemptError::Rejected(message) => {
            native_execution_tip::TipRestoreError::Field { field, message }
        }
    }
}

/// Validate both complete original versions before either can become a published World.
fn validate_resource_policy_versions(
    world: &World,
    committed_height: u64,
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<(), StateRestoreError> {
    crate::resource_coherence::validate_restored_policy(&world.view(), committed_height).map_err(
        |error| {
            error.map_rejection(|error| json::Error::InvalidField {
                field: "state.world.resource_policy".to_owned(),
                message: error.to_string(),
            })
        },
    )?;
    // Acquire the original undo cut atomically. Reading separate Cell predecessors
    // here would risk mixing parameter, privacy-policy, and schedule generations.
    let previous_world = world.try_block_and_revert(execution_budget)?;
    // At height zero both cuts remain pre-genesis bootstrap state; no earlier
    // committed height exists. Even that retained undo must be coherent.
    let previous_height = committed_height.saturating_sub(1);
    crate::resource_coherence::validate_restored_policy(&previous_world, previous_height).map_err(
        |error| {
            error.map_rejection(|error| json::Error::InvalidField {
                field: "state.world.resource_policy.revert".to_owned(),
                message: error.to_string(),
            })
        },
    )?;
    Ok(())
}

/// Check both stake ledgers at the heights of their actual World cuts. A
/// pre-genesis snapshot has no earlier height, but can still retain undo.
fn validate_staking_versions(
    world: &World,
    committed_height: u64,
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<(), StateRestoreError> {
    fn validate(
        cut: &impl WorldReadOnly,
        height: u64,
        field: &str,
    ) -> Result<(), StateRestoreError> {
        let latest_right =
            validate_public_lane_stake_reserves_for_restore(cut).map_err(|error| {
                error.map_rejection(|message| json::Error::InvalidField {
                    field: format!("public_lane_stake_reserves.{field}"),
                    message,
                })
            })?;
        if latest_right > height {
            return Err(json::Error::InvalidField {
                field: format!("validation_fee_rewards.rights.{field}"),
                message: format!("reward right at {latest_right} exceeds restored height {height}"),
            }
            .into());
        }
        crate::validation_fee_rewards::validate_service_height_at_cut(cut, height).map_err(
            |error| {
                error.map_rejection(|error| json::Error::InvalidField {
                    field: format!("validation_fee_rewards.service_height.{field}"),
                    message: error.to_string(),
                })
            },
        )?;
        stake_reserves::validate_stake_lot_heights_at_cut(cut, height).map_err(|message| {
            json::Error::InvalidField {
                field: format!("public_lane_stake_shares.{field}"),
                message,
            }
        })?;
        Ok(())
    }
    validate(&world.view(), committed_height, "blocks")?;
    let previous = world.try_block_and_revert(execution_budget)?;
    validate(&previous, committed_height.saturating_sub(1), "revert")
}

#[test]
fn unclaimed_reward_owner_is_bound_to_both_snapshot_heights() {
    use iroha_data_model::validation_fee_rewards::{
        ValidationFeeRewardBeneficiaryAlias, ValidationFeeRewardBeneficiaryRevision,
        validation_fee_beneficiary_alias_key, validation_fee_beneficiary_revision_key,
        validation_fee_reward_state_key,
    };

    let chain = crate::validation_fee::policy_history::tests::archived_revision_fixture();
    let world = &chain.state().world;
    let height = chain.height();
    let binding = crate::validation_fee::retained_payout_custody_binding(&world.view())
        .unwrap()
        .unwrap();
    let owner = iroha_test_samples::ALICE_ID.clone();
    let alias = ValidationFeeRewardBeneficiaryAlias {
        account_id: owner.clone(),
        beneficiary_id: owner.clone(),
    };
    let mut revision = ValidationFeeRewardBeneficiaryRevision {
        beneficiary_id: owner.clone(),
        revision: 0,
        account_id: owner.clone(),
        previous_account_id: None,
        authorized_at_height: height,
    };
    let current = validation_fee_reward_state_key(
        &binding,
        &format!(
            "BeneficiaryCurrent/{}",
            hex::encode(iroha_crypto::Hash::new(owner.to_string().as_bytes()).as_ref())
        ),
    )
    .unwrap();
    let historical = validation_fee_beneficiary_revision_key(&binding, &owner, 0).unwrap();
    let check = || {
        validate_staking_versions(
            world,
            height,
            world.sccp_committee_generations.allocation_budget(),
        )
    };
    let mut block = world.block();
    block.smart_contract_state.insert(
        validation_fee_beneficiary_alias_key(&binding, &owner).unwrap(),
        norito::to_bytes(&alias).unwrap(),
    );
    block
        .smart_contract_state
        .insert(current, norito::to_bytes(&0_u64).unwrap());
    block
        .smart_contract_state
        .insert(historical.clone(), norito::to_bytes(&revision).unwrap());
    block.commit();
    check().unwrap();

    // A current owner is never in the retirement journal. Restoring the same
    // authorization on the earlier undo cut must still fail, even without a claim.
    for (at, expected) in [
        (height, "validation_fee_rewards.rights.revert"),
        (height + 1, "validation_fee_rewards.rights.blocks"),
        (0, "public_lane_stake_reserves.blocks"),
    ] {
        revision.authorized_at_height = at;
        let mut block = world.block();
        block
            .smart_contract_state
            .insert(historical.clone(), norito::to_bytes(&revision).unwrap());
        block.commit();
        let error = check().unwrap_err();
        assert!(
            matches!(&error, StateRestoreError::Serialization(json::Error::InvalidField {
                field, ..
            }) if field == expected),
            "{error}"
        );
    }
}

#[test]
fn reward_service_clock_reconciles_activation_and_retired_policy_cuts() {
    use iroha_data_model::validation_fee_rewards::{
        ValidationFeeRewardsState, validation_fee_reward_state_key,
    };

    let mut chain = crate::validation_fee::policy_history::tests::archived_revision_fixture();
    let state = std::sync::Arc::clone(chain.state());
    let world = &state.world;
    let check = |height| {
        validate_staking_versions(
            world,
            height,
            world.sccp_committee_generations.allocation_budget(),
        )
    };
    // Both revisions were enacted at 20. At 21 neither cut has service to
    // fold yet. At 22 compaction retires the first revision while the undo
    // cut still has both. Each must use its own parent's eligibility.
    assert_eq!(chain.height(), 21);
    check(chain.height()).unwrap();
    chain.commit(Vec::new());
    let height = chain.height();
    check(height).unwrap();
    let binding = crate::validation_fee::retained_payout_custody_binding(&world.view())
        .unwrap()
        .unwrap();
    let key = validation_fee_reward_state_key(&binding, "State").unwrap();
    let mut rewards: ValidationFeeRewardsState =
        norito::decode_canonical(world.smart_contract_state.view().get(&key).unwrap()).unwrap();
    assert_eq!(rewards.service_height, height - 1);

    // A forged cursor can skip the next authenticated parent. Once repaired,
    // that same value remains invalid on the independent undo cut.
    for (service, expected) in [
        (height, "validation_fee_rewards.service_height.blocks"),
        (height - 1, "validation_fee_rewards.service_height.revert"),
    ] {
        rewards.service_height = service;
        let mut block = world.block();
        block
            .smart_contract_state
            .insert(key.clone(), norito::to_bytes(&rewards).unwrap());
        block.commit();
        let error = check(height).unwrap_err();
        assert!(
            matches!(&error, StateRestoreError::Serialization(json::Error::InvalidField {
                field, ..
            }) if field == expected),
            "{error}"
        );
    }
}

/// Apply L1 to the committed monetary policy of each complete original World cut.
/// Current and undo generations each retain their own policy; replay configuration
/// is not monetary authority and cannot substitute for a missing committed owner.
fn validate_sccp_policy_versions(
    world: &World,
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<(), StateRestoreError> {
    fn validate(cut: &(impl WorldReadOnly + ?Sized), field: &str) -> Result<(), StateRestoreError> {
        crate::smartcontracts::isi::sccp::params::validate_committed_staking_policy(cut).map_err(
            |error| json::Error::InvalidField {
                field: field.to_owned(),
                message: error.to_string(),
            },
        )?;
        Ok(())
    }
    validate(&world.view(), "state.sccp.staking_policy")?;
    let previous = world.try_block_and_revert(execution_budget)?;
    validate(&previous, "state.sccp.staking_policy.revert")
}

#[cfg(test)]
#[path = "sccp_policy_restore_tests.rs"]
mod sccp_policy_restore_tests;
impl From<mv::storage::AdmittedStorageError> for StateRestoreError {
    fn from(error: mv::storage::AdmittedStorageError) -> Self {
        Self::Admission(StateAdmissionError::Storage(
            StateStorageAdmissionError::World(error),
        ))
    }
}
impl From<storage_transactions::MembershipRestoreError> for StateRestoreError {
    fn from(error: storage_transactions::MembershipRestoreError) -> Self {
        match error {
            storage_transactions::MembershipRestoreError::Json(error) => {
                crate::execution_attempt::json_decode_attempt_error(error, std::convert::identity)
                    .into()
            }
            storage_transactions::MembershipRestoreError::Admission(error) => {
                Self::Admission(StateAdmissionError::Membership(error))
            }
        }
    }
}
fn durable_state_restore_error(error: MergeLedgerCommitError) -> StateRestoreError {
    match error {
        MergeLedgerCommitError::NativeLaneCustodyAdmission(error) => {
            StateRestoreError::NativeLaneCustody(error)
        }
        MergeLedgerCommitError::ExecutionDeferred(reason) => {
            StateRestoreError::ExecutionDeferred(reason)
        }
        MergeLedgerCommitError::VmInitialization(reason) => {
            StateRestoreError::VmInitialization(reason)
        }
        MergeLedgerCommitError::StateStorageAdmission(error) => {
            StateRestoreError::Admission(StateAdmissionError::Storage(error))
        }
        MergeLedgerCommitError::BlockHashAdmission(error) => {
            StateRestoreError::Admission(StateAdmissionError::History(error))
        }
        MergeLedgerCommitError::MembershipAdmission(error) => {
            StateRestoreError::Admission(StateAdmissionError::Membership(error))
        }
        error => json::Error::InvalidField {
            field: "state.durable_merge_ledger".to_owned(),
            message: error.to_string(),
        }
        .into(),
    }
}

enum SnapshotJsonField<'a> {
    Borrowed {
        raw: &'a str,
    },
    #[cfg(test)]
    Owned(json::Value),
}
impl<'a> SnapshotJsonField<'a> {
    /// Restore a retained carrier store directly from its original canonical envelope.
    fn decode_carrier_store<T>(
        self,
        budget: &iroha_allocation::AllocationBudget,
        restore: impl FnOnce(&str, &iroha_allocation::AllocationBudget) -> Result<T, StateRestoreError>,
    ) -> Result<T, StateRestoreError> {
        match self {
            Self::Borrowed { raw } => restore(raw, budget),
            #[cfg(test)]
            Self::Owned(value) => {
                // Test DOM inputs have discarded object member order. Recover the one typed
                // envelope only for this fixture adapter; production always borrows exact bytes.
                let envelope: snapshot_storage::SnapshotStorage = json::value::from_value(value)?;
                restore(&json::to_json(&envelope)?, budget)
            }
        }
    }

    fn decode_with<T: JsonDeserialize>(
        self,
        decode: impl FnOnce(&str) -> Result<T, json::Error>,
    ) -> Result<T, json::Error> {
        match self {
            #[cfg(test)]
            Self::Owned(value) => json::value::from_value(value),
            Self::Borrowed { raw } => decode(raw),
        }
    }
    fn decode_field_with<T: JsonDeserialize>(
        self,
        field: &str,
        decode: impl FnOnce(&str) -> Result<T, json::Error>,
    ) -> Result<T, json::Error> {
        self.decode_with(decode)
            .map_err(|error| json::Error::InvalidField {
                field: field.to_owned(),
                message: error.to_string(),
            })
    }
    fn decode_canonical<T>(self, field: &str) -> Result<T, json::Error>
    where
        T: JsonDeserialize + JsonSerialize,
    {
        self.decode_field_with(field, iroha_world_tables::decode_canonical)
    }
    fn decode_transactions(
        self,
        budget: iroha_allocation::AllocationBudget,
    ) -> Result<TransactionsStorage, StateRestoreError> {
        let decoded: Result<TransactionsStorage, StateRestoreError> = (|| match self {
            Self::Borrowed { raw } => {
                let value = TransactionsStorage::from_json_with_budget(raw, budget)?;
                // Stream the restored pair against the original bytes without a second
                // history map or a transaction-history-sized comparison string.
                if !snapshot_json_matches(&value, raw).map_err(|error| {
                    crate::execution_attempt::norito_decode_attempt_error(
                        error.into_core_error(),
                        |error| json::Error::Message(error.to_string()),
                    )
                })? {
                    return Err(json::Error::Message(
                        "snapshot field is not canonically encoded".to_owned(),
                    )
                    .into());
                }
                Ok(value)
            }
            #[cfg(test)]
            Self::Owned(value) => {
                TransactionsStorage::from_json_with_budget(&json::to_json(&value)?, budget)
                    .map_err(StateRestoreError::from)
            }
        })();
        decoded.map_err(|error| match error {
            StateRestoreError::Serialization(error) => json::Error::InvalidField {
                field: "transactions".to_owned(),
                message: error.to_string(),
            }
            .into(),
            local => local,
        })
    }
    fn decode_evidence(
        self,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<crate::sumeragi::evidence::record::EvidenceStorage, StateRestoreError> {
        let decoded: Result<crate::sumeragi::evidence::record::EvidenceStorage, StateRestoreError> =
            (|| {
                let (raw, has_original_bytes) = match &self {
                    Self::Borrowed { raw } => (std::borrow::Cow::Borrowed(*raw), true),
                    #[cfg(test)]
                    Self::Owned(value) => (std::borrow::Cow::Owned(json::to_json(value)?), false),
                };
                let value = crate::sumeragi::evidence::record::restore_storage(&raw, budget)
                    .map_err(|error| match error {
                        crate::sumeragi::evidence::record::EvidenceRecordRestoreError::Json(
                            error,
                        ) => StateRestoreError::Serialization(error),
                        local => StateRestoreError::Evidence(local),
                    })?;
                // Production borrows the original bytes and requires their exact canonical
                // representation. The test-only DOM adapter has already discarded field
                // order, just like decode_canonical's owned path above. Neither path grants
                // authority to restored claims.
                let canonical = if has_original_bytes {
                    snapshot_json_matches(&value, &raw).map_err(|error| {
                        use crate::sumeragi::evidence::record::EvidenceRecordRestoreError;
                        use json::BoundedJsonError;
                        let original = match error {
                            error @ (BoundedJsonError::DecodeResource(_)
                            | BoundedJsonError::ScopedDecodeResource(_)) => {
                                EvidenceRecordRestoreError::Logical(
                                    json::Error::from_decode_resource(error.into_core_error()),
                                )
                            }
                            BoundedJsonError::AllocationFailed => {
                                EvidenceRecordRestoreError::Preparation(
                                    EvidencePreparationError::Allocator { requested_bytes: 0 },
                                )
                            }
                            _ => EvidenceRecordRestoreError::Preparation(
                                EvidencePreparationError::Invariant,
                            ),
                        };
                        StateRestoreError::Evidence(original)
                    })?
                } else {
                    true
                };
                if !canonical {
                    return Err(StateRestoreError::Serialization(json::Error::WithPos {
                        msg: "consensus_evidence snapshot field is not canonically encoded",
                        byte: 0,
                        line: 1,
                        col: 1,
                    }));
                }
                Ok(value)
            })();
        decoded
    }
    fn into_object(
        self,
        field: &str,
        schema: &[&str],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<SnapshotJsonMap<'a>, StateRestoreError> {
        match self {
            Self::Borrowed { raw } => SnapshotJsonMap::parse_admitted(raw, field, schema, budget),
            #[cfg(test)]
            Self::Owned(json::Value::Object(map)) => Ok(SnapshotJsonMap::from_owned(map)),
            #[cfg(test)]
            Self::Owned(_) => Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: "expected object".to_owned(),
            }
            .into()),
        }
    }
}

/// Compare checked canonical output directly with the authenticated input bytes.
/// The sink owns no scratch and never materializes a second field-sized string.
fn snapshot_json_matches(
    value: &impl JsonSerialize,
    raw: &str,
) -> Result<bool, json::BoundedJsonError> {
    #[cfg(not(all(test, sumeragi_core_mutation = "HC927")))]
    struct Comparison<'a> {
        remaining: &'a [u8],
    }
    #[cfg(not(all(test, sumeragi_core_mutation = "HC927")))]
    impl json::JsonWriteSink for Comparison<'_> {
        fn push(&mut self, value: char) -> Result<(), json::BoundedJsonError> {
            self.push_str(value.encode_utf8(&mut [0; 4]))
        }
        fn push_str(&mut self, value: &str) -> Result<(), json::BoundedJsonError> {
            let Some(remaining) = self.remaining.strip_prefix(value.as_bytes()) else {
                return Err(json::BoundedJsonError::LengthMismatch);
            };
            self.remaining = remaining;
            Ok(())
        }
    }
    #[cfg(all(test, sumeragi_core_mutation = "HC927"))]
    {
        let _ = (value, raw);
        Ok(true)
    }
    #[cfg(not(all(test, sumeragi_core_mutation = "HC927")))]
    {
        let mut sink = Comparison {
            remaining: raw.as_bytes(),
        };
        match value.json_serialize_to(&mut sink) {
            Ok(()) => Ok(sink.remaining.is_empty()),
            Err(json::BoundedJsonError::LengthMismatch) => Ok(false),
            Err(original) => Err(original),
        }
    }
}

struct SnapshotJsonEntry<'a> {
    key: &'a str,
    raw: Option<&'a str>,
}
/// Classify a refusal while indexing the State or World object; neither is the
/// evidence table. An active decode-resource refusal is a local restore deferral,
/// exactly as for every other non-evidence field; completed syntax is rejection.
fn snapshot_index_json_error(error: json::Error) -> StateRestoreError {
    #[cfg(all(test, sumeragi_core_mutation = "HC928"))]
    {
        StateRestoreError::Serialization(error)
    }
    #[cfg(not(all(test, sumeragi_core_mutation = "HC928")))]
    {
        crate::execution_attempt::json_decode_attempt_error(error, std::convert::identity).into()
    }
}
struct SnapshotJsonMap<'a> {
    // This single original-pool allocation owns the complete production index.
    // Keys and values borrow authenticated input; retained keys also record source
    // order after values are removed, so no key copies or ordering Vec are needed.
    admitted: Option<iroha_allocation::ChargedBuffer<SnapshotJsonEntry<'a>>>,
    // Members the snapshot's runtime selection does not install, with the empty default each
    // reads as: the writer leaves them out (`specs/live_runtime_upgrades.md` §5.5).
    omitted: Vec<(&'static str, &'static str)>,
    // Members of a nested owner the selection does not install, by the owner's member: the
    // writer leaves them out of the owner's object, whose decoder reads them as empty.
    omitted_nested: Vec<(&'static str, Vec<&'static str>)>,
    #[cfg(test)]
    fields: BTreeMap<String, SnapshotJsonField<'a>>,
    // Only the DOM-order test fixture records this; admitted maps validate their
    // retained entries directly.
    #[cfg(test)]
    source_order: Option<Vec<String>>,
}
impl<'a> SnapshotJsonMap<'a> {
    /// Index one signed snapshot object `field` whose canonical field list is `schema`.
    ///
    /// Only distinct schema fields can be indexed: an unknown key is refused when it is
    /// read and a repeated key is a duplicate. The original-pool index is therefore
    /// sized by the fixed schema, never by the input's lexical entry count, and its
    /// duplicate scan is bounded by the schema too. Order remains the
    /// `require_source_order` check.
    fn parse_admitted(
        input: &'a str,
        field: &str,
        schema: &[&str],
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<Self, StateRestoreError> {
        let mut parser = json::Parser::new(input);
        let mut visitor = json::MapVisitor::new(&mut parser).map_err(snapshot_index_json_error)?;
        let capacity = if cfg!(all(test, sumeragi_core_mutation = "HC929")) {
            visitor.total_entries()
        } else {
            visitor.total_entries().min(schema.len())
        };
        #[cfg(all(test, sumeragi_core_mutation = "HC926"))]
        let substituted = iroha_allocation::AllocationBudget::new(budget.limit_bytes());
        #[cfg(all(test, sumeragi_core_mutation = "HC926"))]
        let budget = &substituted;
        let layout =
            std::alloc::Layout::array::<SnapshotJsonEntry<'a>>(capacity).map_err(|_| {
                mv::storage::AdmittedStorageError::Allocation(
                    iroha_allocation::AllocationRefusal::DemandOverflow,
                )
            })?;
        let mut entries: iroha_allocation::ChargedBuffer<SnapshotJsonEntry<'a>> =
            iroha_allocation::ChargedBuffer::new(capacity, budget).map_err(
                |error| match error {
                    iroha_allocation::ChargedBufferError::Admission(original) => {
                        mv::storage::AdmittedStorageError::Allocation(original)
                    }
                    iroha_allocation::ChargedBufferError::Allocator { .. } => {
                        mv::storage::AdmittedStorageError::Allocator { layout }
                    }
                },
            )?;
        loop {
            let position = visitor.parser().position();
            let key = visitor
                .next_key_with_buffer(|_| -> Result<[u8; 0], json::Error> {
                    // Signed snapshot schema keys have canonical unescaped ASCII spelling.
                    // Refuse escaped aliases before requesting any scratch allocation.
                    Err(json::Error::WithPos {
                        msg: "snapshot schema keys must be unescaped",
                        byte: position,
                        line: 1,
                        col: position + 1,
                    })
                })
                .map_err(snapshot_index_json_error)?;
            let Some(json::KeyRef::Borrowed(key)) = key else {
                break;
            };
            // Indexed keys are distinct schema fields, so pushes never exceed `capacity`.
            if !schema.contains(&key) {
                return Err(unknown_snapshot_field(field, key).into());
            }
            if entries.as_slice().iter().any(|entry| entry.key == key) {
                return Err(json::Error::WithPos {
                    msg: "duplicate snapshot field",
                    byte: position,
                    line: 1,
                    col: position + 1,
                }
                .into());
            }
            let raw = visitor
                .parse_value_with_parser(|parser| {
                    parser.skip_ws();
                    let start = parser.position();
                    parser.skip_value_lexical()?;
                    Ok(&input[start..parser.position()])
                })
                .map_err(snapshot_index_json_error)?;
            entries.push_reserved(SnapshotJsonEntry {
                key,
                raw: Some(raw),
            });
        }
        visitor.finish().map_err(snapshot_index_json_error)?;
        parser.skip_ws();
        if !parser.eof() {
            return Err(json::Error::WithPos {
                msg: "trailing bytes after snapshot object",
                byte: parser.position(),
                line: 1,
                col: parser.position() + 1,
            }
            .into());
        }
        Ok(Self {
            admitted: Some(entries),
            omitted: Vec::new(),
            omitted_nested: Vec::new(),
            #[cfg(test)]
            fields: BTreeMap::new(),
            #[cfg(test)]
            source_order: None,
        })
    }
    /// Test fixture over the production index, funded by a large private pool so
    /// fixture maps exercise the admitted entries rather than a separate parser.
    #[cfg(test)]
    fn parse_admitted_fixture(
        input: &'a str,
        field: &str,
        schema: &[&str],
    ) -> Result<Self, StateRestoreError> {
        Self::parse_admitted(
            input,
            field,
            schema,
            &iroha_allocation::AllocationBudget::new(1 << 20),
        )
    }
    /// Admitted fixture for one complete canonical World object.
    #[cfg(test)]
    fn parse_world_fixture(input: &'a str) -> Result<Self, StateRestoreError> {
        Self::parse_admitted_fixture(input, "world", canonical_world_field_order())
    }
    #[cfg(test)]
    fn from_owned(map: json::native::Map) -> Self {
        Self {
            admitted: None,
            omitted: Vec::new(),
            omitted_nested: Vec::new(),
            fields: map
                .into_iter()
                .map(|(key, value)| (key, SnapshotJsonField::Owned(value)))
                .collect(),
            source_order: None,
        }
    }
    /// DOM-order fixture kept only for tests that inspect `fields` or its nested
    /// duplicate scan; other fixtures use `parse_admitted_fixture`.
    #[cfg(test)]
    fn parse(input: &'a str, field: &str) -> Result<Self, json::Error> {
        let mut parser = json::Parser::new(input);
        parser
            .expect(b'{')
            .map_err(|error| json::Error::InvalidField {
                field: field.to_owned(),
                message: error.to_string(),
            })?;
        parser.skip_ws();
        let mut fields = BTreeMap::new();
        let mut source_order = Vec::new();
        if parser.peek() == Some(b'}') {
            parser.bump();
        } else {
            loop {
                let key = parser
                    .parse_string()
                    .map_err(|error| json::Error::InvalidField {
                        field: field.to_owned(),
                        message: error.to_string(),
                    })?;
                parser
                    .expect(b':')
                    .map_err(|error| json::Error::InvalidField {
                        field: field.to_owned(),
                        message: error.to_string(),
                    })?;
                parser.skip_ws();
                let start = parser.position();
                parser
                    .skip_value()
                    .map_err(|error| json::Error::InvalidField {
                        field: field.to_owned(),
                        message: error.to_string(),
                    })?;
                let end = parser.position();
                if fields
                    .insert(
                        key.clone(),
                        SnapshotJsonField::Borrowed {
                            raw: &input[start..end],
                        },
                    )
                    .is_some()
                {
                    return Err(json::Error::InvalidField {
                        field: field.to_owned(),
                        message: format!("duplicate field `{key}`"),
                    });
                }
                source_order.push(key);
                parser.skip_ws();
                match parser.bump() {
                    Some(b',') => {}
                    Some(b'}') => break,
                    _ => {
                        return Err(json::Error::InvalidField {
                            field: field.to_owned(),
                            message: "expected comma or object end".to_owned(),
                        });
                    }
                }
            }
        }
        parser.skip_ws();
        if !parser.eof() {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: "trailing bytes after snapshot object".to_owned(),
            });
        }
        Ok(Self {
            admitted: None,
            omitted: Vec::new(),
            omitted_nested: Vec::new(),
            fields,
            source_order: Some(source_order),
        })
    }
    /// Read the World members the snapshot's runtime selection does not install as their empty
    /// defaults (`specs/live_runtime_upgrades.md` §5.5). The writer leaves them out, so they are
    /// absent from the source order too; a present one is refused as an unknown field. A member
    /// of a nested owner is left out of the owner's object, and the owner's decoder applies the
    /// same rule to it ([`Self::uninstalled_children`]).
    ///
    /// Returns whether that selection commits the complete State under the keyed profile.
    /// The answer only chooses which certified root the decoded State must reproduce; the
    /// selection is itself a row of either root, so a false claim fails that comparison.
    fn omit_uninstalled_world_members(&mut self) -> Result<bool, StateRestoreError> {
        let selection: Cell<iroha_data_model::runtime::definition::RootSelectionV1> = self
            .get("runtime_selection")
            .ok_or_else(|| json::Error::missing_field("world.runtime_selection"))?
            .decode_canonical("runtime_selection")?;
        let keyed = crate::runtime::keyed_state::selected(selection.view().get());
        let members = crate::runtime::uninstalled_world_members(selection.view().get()).map_err(
            |message| json::Error::InvalidField {
                field: "world.runtime_selection".to_owned(),
                message,
            },
        )?;
        for member in members.members {
            let default =
                world_member_default(member).map_err(|message| json::Error::InvalidField {
                    field: format!("world.{member}"),
                    message,
                })?;
            self.omitted.push((member, default));
        }
        self.omitted_nested = members.nested;
        Ok(keyed)
    }
    /// The members of the nested owner written as `owner` that the snapshot's runtime selection
    /// does not install: absent from the owner's object and read as empty.
    fn uninstalled_children(&self, owner: &str) -> &[&'static str] {
        self.omitted_nested
            .iter()
            .find(|(member, _)| *member == owner)
            .map_or(&[], |(_, children)| children.as_slice())
    }
    /// The empty default of an omitted World member, if `key` names one.
    fn omitted_default(&self, key: &str) -> Option<SnapshotJsonField<'a>> {
        self.omitted
            .iter()
            .find(|(member, _)| *member == key)
            .map(|(_, raw)| SnapshotJsonField::Borrowed { raw: *raw })
    }
    fn remove(&mut self, key: &str) -> Option<SnapshotJsonField<'a>> {
        if let Some(entries) = self.admitted.as_mut() {
            return entries
                .as_mut_slice()
                .iter_mut()
                .find(|entry| entry.key == key)
                .and_then(|entry| entry.raw.take())
                .map(|raw| SnapshotJsonField::Borrowed { raw })
                .or_else(|| self.omitted_default(key));
        }
        #[cfg(test)]
        return self
            .fields
            .remove(key)
            .or_else(|| self.omitted_default(key));
        #[cfg(not(test))]
        unreachable!("production snapshot maps always retain their admitted index")
    }
    /// Borrow one remaining field without removing it, so a refused admission keeps the
    /// original source in the index for its retry.
    fn get(&self, key: &str) -> Option<SnapshotJsonField<'a>> {
        if let Some(entries) = &self.admitted {
            return entries
                .as_slice()
                .iter()
                .find(|entry| entry.key == key)
                .and_then(|entry| entry.raw)
                .map(|raw| SnapshotJsonField::Borrowed { raw })
                .or_else(|| self.omitted_default(key));
        }
        #[cfg(test)]
        return self
            .fields
            .get(key)
            .map(|field| match field {
                SnapshotJsonField::Borrowed { raw } => SnapshotJsonField::Borrowed { raw },
                SnapshotJsonField::Owned(value) => SnapshotJsonField::Owned(value.clone()),
            })
            .or_else(|| self.omitted_default(key));
        #[cfg(not(test))]
        unreachable!("production snapshot maps always retain their admitted index")
    }
    fn contains_key(&self, key: &str) -> bool {
        if self.omitted.iter().any(|(member, _)| *member == key) {
            return true;
        }
        if let Some(entries) = &self.admitted {
            return entries
                .as_slice()
                .iter()
                .any(|entry| entry.key == key && entry.raw.is_some());
        }
        #[cfg(test)]
        return self.fields.contains_key(key);
        #[cfg(not(test))]
        unreachable!("production snapshot maps always retain their admitted index")
    }
    #[cfg(test)]
    fn is_empty(&self) -> bool {
        self.first_key().is_none()
    }
    fn first_key(&self) -> Option<&str> {
        if let Some(entries) = &self.admitted {
            return entries
                .as_slice()
                .iter()
                .filter(|entry| entry.raw.is_some())
                .map(|entry| entry.key)
                .min();
        }
        #[cfg(test)]
        return self.fields.keys().next().map(String::as_str);
        #[cfg(not(test))]
        unreachable!("production snapshot maps always retain their admitted index")
    }
    /// Require exactly `expected`, in order, less the members the map reads as omitted. Admitted
    /// and fixture maps report the same diagnostics: an unknown key first, then the first
    /// expected key that is absent, then any other difference as an order refusal. Each refusal
    /// is terminal, so it may own its field name.
    fn require_source_order(&self, expected: &[&str], field: &str) -> Result<(), json::Error> {
        let present = || {
            expected
                .iter()
                .copied()
                .filter(|key| !self.omitted.iter().any(|(member, _)| member == key))
        };
        if let Some(entries) = &self.admitted {
            let actual = entries.as_slice();
            if let Some(entry) = actual
                .iter()
                .find(|entry| !present().any(|key| key == entry.key))
            {
                return Err(unknown_snapshot_field(field, entry.key));
            }
            if let Some(key) = present().find(|key| !actual.iter().any(|entry| entry.key == *key)) {
                return Err(missing_snapshot_field(field, key));
            }
            return if actual.iter().map(|entry| entry.key).eq(present()) {
                Ok(())
            } else {
                Err(unordered_snapshot_fields(field))
            };
        }
        #[cfg(not(test))]
        {
            unreachable!("production snapshot maps always retain their admitted index")
        }
        #[cfg(test)]
        {
            let Some(actual) = self.source_order.as_ref() else {
                return Ok(());
            };
            if let Some(unknown) = actual
                .iter()
                .find(|key| !present().any(|present| present == key.as_str()))
            {
                return Err(unknown_snapshot_field(field, unknown));
            }
            if let Some(key) = present().find(|key| !actual.iter().any(|entry| entry == key)) {
                return Err(missing_snapshot_field(field, key));
            }
            if actual.iter().map(String::as_str).eq(present()) {
                Ok(())
            } else {
                Err(unordered_snapshot_fields(field))
            }
        }
    }
}
fn unknown_snapshot_field(field: &str, key: &str) -> json::Error {
    json::Error::InvalidField {
        field: format!("{field}.{key}"),
        message: "unknown field is not permitted in a signed first-release snapshot".to_owned(),
    }
}
fn missing_snapshot_field(field: &str, key: &str) -> json::Error {
    json::Error::missing_field(format!("{field}.{key}"))
}
fn unordered_snapshot_fields(field: &str) -> json::Error {
    json::Error::InvalidField {
        field: field.to_owned(),
        message: "snapshot object fields are not in canonical schema order".to_owned(),
    }
}
fn canonical_world_field_order() -> &'static [&'static str] {
    <World as norito::json::FastJsonWrite>::json_object_field_order()
        .expect("World snapshot has a fixed derived object schema")
}
/// The members of the JSON object `input`, each name with its raw value, in source order.
///
/// # Errors
/// `input` is not exactly one JSON object whose member names are unescaped.
pub(crate) fn json_object_members(input: &str) -> Result<Vec<(&str, &str)>, json::Error> {
    let mut parser = json::Parser::new(input);
    let mut visitor = json::MapVisitor::new(&mut parser)?;
    let mut members = Vec::new();
    loop {
        let position = visitor.parser().position();
        let key = visitor.next_key_with_buffer(|_| -> Result<[u8; 0], json::Error> {
            Err(json::Error::WithPos {
                msg: "member names must be unescaped",
                byte: position,
                line: 1,
                col: position + 1,
            })
        })?;
        let Some(json::KeyRef::Borrowed(key)) = key else {
            break;
        };
        let raw = visitor.parse_value_with_parser(|parser| {
            parser.skip_ws();
            let start = parser.position();
            parser.skip_value_lexical()?;
            Ok(&input[start..parser.position()])
        })?;
        members.push((key, raw));
    }
    visitor.finish()?;
    parser.skip_ws();
    if !parser.eof() {
        return Err(json::Error::WithPos {
            msg: "trailing bytes after the object",
            byte: parser.position(),
            line: 1,
            col: parser.position() + 1,
        });
    }
    Ok(members)
}
/// The canonical JSON of the World member `member` when it is empty: what a field holds while
/// the runtime selection does not install its storage (`specs/live_runtime_upgrades.md` §5.5).
fn world_member_default(member: &str) -> Result<&'static str, String> {
    static DEFAULTS: std::sync::OnceLock<Result<Vec<(&'static str, String)>, String>> =
        std::sync::OnceLock::new();
    let defaults = DEFAULTS
        .get_or_init(|| {
            let empty = json::to_json(&World::default()).map_err(|error| error.to_string())?;
            json_object_members(&empty)
                .map_err(|error| error.to_string())?
                .into_iter()
                .map(|(key, raw)| {
                    canonical_world_field_order()
                        .iter()
                        .find(|member| **member == key)
                        .map(|member| (*member, raw.to_owned()))
                        .ok_or_else(|| format!("the empty World writes unknown member {key}"))
                })
                .collect()
        })
        .as_ref()
        .map_err(Clone::clone)?;
    defaults
        .iter()
        .find(|(name, _)| *name == member)
        .map(|(_, raw)| raw.as_str())
        .ok_or_else(|| format!("the empty World writes no member {member}"))
}
/// Canonical first-release State envelope fields, in signed source order.
const STATE_SNAPSHOT_FIELDS: &[&str] = &[
    "chain_id",
    "network_id",
    "world",
    "nexus_runtime",
    "native_execution_tip",
    "block_hashes",
    "transactions",
    "public_lane_validators",
    "public_lane_stake_shares",
    "public_lane_stake_custody",
    "public_lane_stake_reserves",
    "space_directory_manifests",
    "capacity_fee_ledger",
    "capacity_disputes",
    "provider_credit_ledger",
    "sorafs_pricing",
    "soradns_directory_records",
    "soradns_directory_pending",
    "soradns_directory_history",
    "soradns_directory_prev_of",
    "soradns_directory_revocations",
    "soradns_release_signers",
    "soradns_directory_latest",
    "soradns_rotation_policy",
    "soradns_last_publish_ms",
    "soradns_history_len",
    "sccp",
    "commit_topology",
    "prev_commit_topology",
];
#[derive(Clone, Copy)]
pub struct IvmSeed<'e, T> {
    pub ivm: &'e IVM,
    _marker: PhantomData<T>,
}
impl<'e, T> IvmSeed<'e, T> {
    pub fn cast<U>(&self) -> IvmSeed<'e, U> {
        IvmSeed {
            ivm: self.ivm,
            _marker: PhantomData,
        }
    }
}
impl IvmSeed<'_, TriggerSet> {
    #[allow(clippy::unused_self)]
    /// Decode the snapshot's `triggers` member. `uninstalled` names the members the snapshot's
    /// runtime selection does not install (`specs/live_runtime_upgrades.md` §5.5): the writer
    /// leaves them out, so a present one is refused, an absent one reads as empty, and the
    /// canonical form the source must equal leaves them out too.
    fn parse_trigger_set(
        self,
        value: SnapshotJsonField<'_>,
        uninstalled: &[&'static str],
    ) -> Result<TriggerSet, json::Error> {
        if uninstalled.is_empty() {
            return value.decode_canonical("triggers");
        }
        let invalid = |error: json::Error| json::Error::InvalidField {
            field: "triggers".to_owned(),
            message: error.to_string(),
        };
        let (raw, has_original_bytes) = match &value {
            SnapshotJsonField::Borrowed { raw } => (std::borrow::Cow::Borrowed(*raw), true),
            #[cfg(test)]
            SnapshotJsonField::Owned(value) => (
                std::borrow::Cow::Owned(json::to_json(value).map_err(invalid)?),
                false,
            ),
        };
        let mut parser = json::Parser::new(&raw);
        let set = TriggerSet::json_deserialize_through_selection(&mut parser, uninstalled)
            .map_err(invalid)?;
        parser.skip_ws();
        if !parser.eof() {
            return Err(invalid(json::Error::Message(
                "trailing bytes after the trigger set".to_owned(),
            )));
        }
        if has_original_bytes {
            let mut canonical = String::new();
            set.write_json_through_selection(uninstalled, &mut canonical);
            if canonical.as_bytes() != raw.as_bytes() {
                return Err(invalid(json::Error::Message(
                    "snapshot field is not canonically encoded".to_owned(),
                )));
            }
        }
        Ok(set)
    }
}
pub struct KuraSeed {
    /// Original caller-owned execution pool retained by the restored State.
    pub execution_budget: iroha_allocation::AllocationBudget,
    pub kura: Arc<Kura>,
    /// Immutable configured manifest sources used before the first restored State view.
    pub lane_manifests: LaneManifestRegistryHandle,
    pub query_handle: LiveQueryStoreHandle,
    #[cfg(feature = "telemetry")]
    pub telemetry: StateTelemetry,
}
impl From<crate::execution_attempt::ExecutionAttemptError<json::Error>> for StateRestoreError {
    fn from(error: crate::execution_attempt::ExecutionAttemptError<json::Error>) -> Self {
        match error {
            crate::execution_attempt::ExecutionAttemptError::Rejected(error) => {
                Self::Serialization(error)
            }
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                Self::ExecutionDeferred(reason)
            }
        }
    }
}

#[cfg(test)]
pub fn snapshot_format_error_for_test(error: StateRestoreError) -> json::Error {
    match error {
        StateRestoreError::Serialization(error) => error,
        local => panic!("snapshot format fixture hit a local resource failure: {local}"),
    }
}
#[cfg(test)]
mod state_snapshot_decode_error_tests {
    use super::*;

    fn commit_resource_fixture(world: &World, lower_caps: bool, lower_privacy: bool) {
        use iroha_data_model::{
            parameter::{
                Parameter,
                system::{SumeragiParameter, TransactionParameter},
            },
            privacy::{PrivacyConsensusLimitsV1, PrivacyConsensusPolicyV1},
        };
        use std::num::{NonZeroU32, NonZeroU64};
        let mut overlay = world.block();
        // This caller owns a pristine component fixture. Build the same complete
        // canonical value before funding and publishing its immutable successor.
        let mut authored = Parameters::default();
        if lower_caps {
            authored.set_parameter(Parameter::Transaction(TransactionParameter::MaxTxBytes(
                NonZeroU64::new(3 * 1024 * 1024).unwrap(),
            )));
            authored.set_parameter(Parameter::Sumeragi(SumeragiParameter::MaxBlockBytes(
                NonZeroU32::new(4 * 1024 * 1024).unwrap(),
            )));
        }
        let authored = crate::pipeline_gas_policy::StateParameters::try_from(authored).unwrap();
        let pool = world.sccp_committee_generations.allocation_budget();
        let prepared = overlay
            .parameters
            .get()
            .prepare_replace(&authored, pool)
            .unwrap();
        let successor = prepared
            .into_successor(overlay.parameters.get(), pool)
            .map_err(|(_prepared, original)| original)
            .unwrap();
        *overlay.parameters.get_mut() = successor;
        let mut limits = PrivacyConsensusLimitsV1::taira_default();
        if lower_privacy {
            limits.max_proof_bytes_per_action = 2 * 1024 * 1024;
            limits.max_action_bytes = 2 * 1024 * 1024;
            limits.max_privacy_bytes_per_transaction = 2 * 1024 * 1024;
            limits.max_privacy_bytes_per_block = 3 * 1024 * 1024;
        }
        *overlay.privacy_consensus_policy.get_mut() = PrivacyConsensusPolicyV1 {
            current_limits: limits,
            pending_update: None,
        };
        overlay.commit();
    }

    #[test]
    fn resource_restore_validates_complete_current_and_predecessor_versions() {
        let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
        let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
        commit_resource_fixture(&world, true, true);
        commit_resource_fixture(&world, false, false);
        validate_resource_policy_versions(&world, 0, &budget).unwrap();
        let previous = world.try_block_and_revert(&budget).unwrap();
        assert_eq!(
            previous.parameters().transaction().max_tx_bytes().get(),
            3 * 1024 * 1024
        );
        assert_eq!(
            previous
                .privacy_consensus_policy()
                .current_limits
                .max_action_bytes,
            2 * 1024 * 1024
        );
        assert_ne!(previous.parameters(), world.view().parameters());
    }

    #[test]
    fn resource_restore_rejects_incoherent_original_undo_before_rollback() {
        let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
        let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
        commit_resource_fixture(&world, true, false);
        commit_resource_fixture(&world, false, false);
        crate::resource_coherence::validate_restored_policy(&world.view(), 0).unwrap();
        assert!(matches!(
            validate_resource_policy_versions(&world, 0, &budget),
            Err(StateRestoreError::Serialization(json::Error::InvalidField { ref field, .. }))
                if field == "state.world.resource_policy.revert"
        ));
    }

    #[test]
    fn private_extension_restore_rejects_malformed_current_and_original_undo() {
        use iroha_data_model::{
            parameter::{CustomParameter, Parameter},
            privacy::PrivateSettlementPolicyV1,
        };
        use iroha_primitives::json::Json;
        let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
        let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
        let install = |parameter| {
            let mut overlay = world.block();
            let prepared = overlay
                .parameters
                .get()
                .prepare_parameter(&Parameter::Custom(parameter), &budget)
                .unwrap();
            let successor = prepared
                .into_successor(overlay.parameters.get(), &budget)
                .map_err(|(_, error)| error)
                .unwrap();
            *overlay.parameters.get_mut() = successor;
            overlay.commit();
        };
        let malformed = CustomParameter::new(
            PrivateSettlementPolicyV1::parameter_id().clone(),
            Json::from_str_norito("{}").unwrap(),
        );
        install(malformed);
        assert!(
            matches!(validate_resource_policy_versions(&world, 0, &budget),
            Err(StateRestoreError::Serialization(json::Error::InvalidField { ref field, .. })) if field == "state.world.resource_policy")
        );
        install(
            PrivateSettlementPolicyV1::protocol_default()
                .to_custom_parameter()
                .unwrap(),
        );
        crate::resource_coherence::validate_restored_policy(&world.view(), 0).unwrap();
        assert!(
            matches!(validate_resource_policy_versions(&world, 0, &budget),
            Err(StateRestoreError::Serialization(json::Error::InvalidField { ref field, .. })) if field == "state.world.resource_policy.revert")
        );
        // Local codec refusal remains distinct even when the current value is well formed.
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let refused = norito::with_decode_limits_scope(limits, || {
            validate_resource_policy_versions(&world, 0, &budget)
        })
        .unwrap_err();
        assert!(
            matches!(refused, StateRestoreError::ExecutionDeferred(ref original) if original.decode_refusal().is_some())
        );
    }

    #[test]
    fn resource_restore_keeps_original_undo_acquisition_refusal_local() {
        // Retain fixture generations while checking exact original-pool occupancy.
        let _retirement = crossbeam_epoch::pin();
        let budget = iroha_allocation::AllocationBudget::new(64 * 1024 * 1024);
        let world = World::try_with_execution_budget([], [], [], &budget).unwrap();
        let retained_bytes = budget.reserved_bytes();
        let undo_scope_bytes = iroha_allocation::OwnedAllocationScope::allocation_layout().size();
        crate::resource_coherence::validate_restored_policy(&world.view(), 0).unwrap();
        // The undo cut admits its complete control demand, refund scope included, before any
        // writer. Measure that demand against a limit that cannot hold it.
        budget.set_limit_bytes(retained_bytes);
        let demand = match validate_resource_policy_versions(&world, 0, &budget).unwrap_err() {
            StateRestoreError::Admission(StateAdmissionError::Storage(
                StateStorageAdmissionError::World(mv::storage::AdmittedStorageError::Allocation(
                    iroha_allocation::AllocationRefusal::ExceedsLimit {
                        requested_bytes, ..
                    },
                )),
            )) => requested_bytes,
            other => panic!("the complete undo demand exceeds the retained-only limit: {other:?}"),
        };
        assert!(demand > undo_scope_bytes);
        assert_eq!(budget.reserved_bytes(), retained_bytes);
        // Fund the limit for the demand but occupy it: the refusal is now a capacity wait.
        let limit = retained_bytes + demand;
        budget.set_limit_bytes(limit);
        let blocker = budget.try_reserve_bytes(demand).unwrap();
        let iroha_allocation::AllocationRefusal::Capacity {
            release: original_release,
            ..
        } = budget.try_reserve_bytes(demand).unwrap_err()
        else {
            panic!("the occupied pool refuses the undo demand by capacity");
        };
        let refused = validate_resource_policy_versions(&world, 0, &budget).unwrap_err();
        let StateRestoreError::Admission(StateAdmissionError::Storage(
            StateStorageAdmissionError::World(mv::storage::AdmittedStorageError::Allocation(
                iroha_allocation::AllocationRefusal::Capacity {
                    requested_bytes,
                    reserved_bytes,
                    limit_bytes,
                    release,
                },
            )),
        )) = refused
        else {
            panic!("expected original undo allocation capacity refusal: {refused:?}");
        };
        assert_eq!(requested_bytes, demand);
        assert_eq!(reserved_bytes, limit);
        assert_eq!(limit_bytes, limit);
        assert_eq!(release, original_release);
        assert_eq!(budget.reserved_bytes(), limit);
        drop(blocker);
        assert_eq!(budget.reserved_bytes(), retained_bytes);
        budget.set_limit_bytes(64 * 1024 * 1024);
        validate_resource_policy_versions(&world, 0, &budget).unwrap();
        assert_eq!(budget.reserved_bytes(), retained_bytes);
    }

    fn fee_parameters_snapshot(receiver: &str) -> String {
        let mut parameters = Parameters::default();
        parameters.set_parameter(iroha_data_model::parameter::Parameter::Custom(
            iroha_data_model::parameter::CustomParameter::new(
                "ivm_gas_tech_account_id".parse().unwrap(),
                iroha_primitives::json::Json::new(receiver),
            ),
        ));
        json::to_json(&Cell::new(parameters)).unwrap()
    }

    fn parameters_map(raw: &str) -> SnapshotJsonMap<'_> {
        SnapshotJsonMap {
            admitted: None,
            omitted: Vec::new(),
            omitted_nested: Vec::new(),
            fields: BTreeMap::from([(
                "parameters".to_owned(),
                SnapshotJsonField::Borrowed { raw },
            )]),
            source_order: None,
        }
    }

    #[test]
    fn canonical_parameters_cell_restores_validated_fee_projection() {
        let receiver = iroha_test_samples::ALICE_ID.to_string();
        let canonical = fee_parameters_snapshot(&receiver);
        let restored = take_parameters_cell(
            &mut parameters_map(&canonical),
            "parameters",
            &scalar_cell_custody::default_budget(),
        )
        .expect("canonical original Parameters cell restores its derived fee projection");
        assert_eq!(restored.view().gas().tech_account_id, receiver);
        assert_eq!(json::to_json(&restored).unwrap(), canonical);
    }

    #[test]
    fn parameters_cell_restore_preserves_original_decode_refusal() {
        let canonical = fee_parameters_snapshot(&iroha_test_samples::ALICE_ID.to_string());
        let mut map = parameters_map(&canonical);
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let error = norito::with_decode_limits_scope(limits, || {
            take_parameters_cell(
                &mut map,
                "parameters",
                &scalar_cell_custody::default_budget(),
            )
            .err()
            .expect("original decode budget refuses restore")
        });
        assert!(matches!(error, StateRestoreError::ExecutionDeferred(_)));
        assert!(
            take_parameters_cell(
                &mut parameters_map(&canonical),
                "parameters",
                &scalar_cell_custody::default_budget()
            )
            .is_ok()
        );
    }

    #[test]
    fn parameters_cell_restore_rejects_malformed_fee_as_serialization() {
        let malformed = fee_parameters_snapshot("alias@domain");
        let error = take_parameters_cell(
            &mut parameters_map(&malformed),
            "parameters",
            &scalar_cell_custody::default_budget(),
        )
        .err()
        .expect("malformed committed receiver cannot create a StateParameters owner");
        assert!(matches!(
            error,
            StateRestoreError::Serialization(json::Error::InvalidField { ref field, .. })
                if field == "parameters"
        ));
    }

    #[test]
    fn positive_fast_manifest_cannot_construct_empty_world_at_a_committed_tip() {
        for height in [1, 2, 100] {
            let kura = crate::kura::Kura::blank_kura_for_testing();
            let seed = KuraSeed {
                execution_budget: iroha_allocation::AllocationBudget::new(0),
                kura: Arc::clone(&kura),
                lane_manifests: Arc::new(
                    crate::governance::manifest::LaneManifestRegistry::default(),
                ),
                query_handle: crate::query::store::LiveQueryStore::start_test(),
                #[cfg(feature = "telemetry")]
                telemetry: crate::telemetry::StateTelemetry::default(),
            };
            let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"native-genesis"),
            ));
            let result = seed.into_state_from_emergency_fast_manifest(
                ChainId::from("native-chain"),
                network,
                height,
                None,
            );
            assert!(matches!(
                result,
                Err(StateRestoreError::NativeExecutionReplayRequired)
            ));
            assert_eq!(kura.blocks_count(), 0);
            assert_eq!(kura.exact_durable_blocks_count().unwrap(), 0);
        }
    }

    #[test]
    fn state_owner_refusals_remain_local_and_invalid_content_remains_format() {
        let deferred = crate::execution_attempt::ExecutionDeferred::from(
            ivm::error::ExecutionDeferral::AllocationUnavailable,
        );
        assert!(matches!(
            durable_state_restore_error(MergeLedgerCommitError::ExecutionDeferred(deferred)),
            StateRestoreError::ExecutionDeferred(_)
        ));
        assert!(matches!(
            durable_state_restore_error(MergeLedgerCommitError::BlockHashAdmission(
                BlockHashAdmissionError::Capacity(
                    iroha_allocation::AllocationRefusal::DemandOverflow
                )
            )),
            StateRestoreError::Admission(StateAdmissionError::History(_))
        ));
        assert!(matches!(
            durable_state_restore_error(MergeLedgerCommitError::EmptyEntry),
            StateRestoreError::Serialization(_)
        ));
    }
}
impl KuraSeed {
    #[cfg(test)]
    pub fn into_state_from_json(self, value: json::Value) -> Result<Box<State>, StateRestoreError> {
        self.into_state_from_json_with_recovery_mode(value, true)
    }
    /// Decode a canonical snapshot directly from its authenticated JSON bytes.
    ///
    /// The borrowed field map retains only schema keys and raw value slices;
    /// each field is decoded into its final typed owner before the next field,
    /// so restoration never constructs a recursive full-state JSON tree.
    /// The restored State stays on the heap through validation and handoff;
    /// nested restore calls must not reserve a full State in each stack frame.
    #[cfg(test)]
    pub(crate) fn into_state_from_json_str(
        self,
        input: &str,
    ) -> Result<Box<State>, StateRestoreError> {
        let map = SnapshotJsonMap::parse_admitted(
            input,
            "state",
            STATE_SNAPSHOT_FIELDS,
            &self.execution_budget,
        )?;
        self.into_state_from_snapshot_map(map, true, None.as_ref())
    }
    /// Decode a signed snapshot with the process's validated static Nexus policy.
    /// Snapshot-authenticated ownership and runtime catalog fields still override
    /// the configured baseline before the first State view is constructed.
    pub(crate) fn into_state_from_json_str_with_configured_nexus(
        self,
        input: &str,
        configured_nexus: iroha_config::parameters::actual::Nexus,
    ) -> Result<Box<State>, StateRestoreError> {
        let map = SnapshotJsonMap::parse_admitted(
            input,
            "state",
            STATE_SNAPSHOT_FIELDS,
            &self.execution_budget,
        )?;
        self.into_state_from_snapshot_map(map, true, Some(configured_nexus).as_ref())
    }
    /// Construct an empty State bound to an exact empty emergency manifest boundary.
    ///
    /// The caller has already authenticated the manifest signature, which authenticates an
    /// identity rather than executed World. A nonzero height therefore requires original
    /// signed-genesis and certified-history replay. At height zero, the exact empty Kura
    /// boundary retains empty World, transaction history, topology, and runtime Nexus state.
    pub(crate) fn into_state_from_emergency_fast_manifest(
        self,
        chain_id: ChainId,
        network_id: NetworkId,
        snapshot_height: usize,
        snapshot_tip: Option<HashOf<BlockHeader>>,
    ) -> Result<Box<State>, StateRestoreError> {
        // The signed manifest authenticates an identity, not an executed World.
        if snapshot_height > 0 {
            return Err(StateRestoreError::NativeExecutionReplayRequired);
        }
        let block_hashes =
            emergency_fast_block_hashes(self.kura.as_ref(), snapshot_height, snapshot_tip)?;
        let nexus = iroha_config::parameters::actual::Nexus::default();
        let lane_incarnations = derive_static_lane_incarnations(&nexus.lane_catalog);
        let lane_incarnation_activation_heights = lane_incarnations
            .keys()
            .copied()
            .map(|lane_id| (lane_id, 0))
            .collect::<BTreeMap<_, _>>();
        let lane_incarnation_lineage = lane_incarnations
            .iter()
            .map(|(&lane_id, &incarnation)| {
                (
                    lane_id,
                    LaneIncarnationLineage {
                        generation: 0,
                        incarnation,
                        activation_height: 0,
                    },
                )
            })
            .collect();
        let state = build_state(
            BuildStateInputs {
                execution_budget: self.execution_budget.clone(),
                lane_manifests: self.lane_manifests,
                world: World(Box::new(WorldData::try_new_with_execution_budget(
                    &self.execution_budget,
                )?)),
                block_hashes,
                transactions: TransactionsStorage::try_new(self.kura.transaction_history_budget())
                    .map_err(|error| {
                        StateRestoreError::Admission(StateAdmissionError::Membership(error))
                    })?,
                commit_topology: Cell::new(Vec::new()),
                prev_commit_topology: Cell::new(Vec::new()),
                ivm: IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?,
                native_execution_tip: None,
                canonical_runtime: Cell::new(
                    SnapshotNexusRuntime::from_nexus_with_autoscale_history(
                        &nexus,
                        &lane_incarnations,
                        &lane_incarnation_activation_heights,
                        &VecDeque::new(),
                        &lane_incarnation_lineage,
                    ),
                ),
                nexus,
                chain_id,
                network_id,
                nexus_runtime_restored_from_snapshot: false,
                kura: self.kura,
                query_handle: self.query_handle,
                #[cfg(feature = "telemetry")]
                telemetry: self.telemetry,
            },
            false,
            true,
        )
        .map_err(durable_state_restore_error)?;
        Ok(state)
    }
    /// Decode canonical snapshot bytes without durable journal recovery for
    /// tests that intentionally omit the configured Nexus policy.
    #[cfg(test)]
    pub(crate) fn into_state_from_json_str_without_durable_recovery(
        self,
        input: &str,
    ) -> Result<Box<State>, StateRestoreError> {
        let map = SnapshotJsonMap::parse_admitted(
            input,
            "state",
            STATE_SNAPSHOT_FIELDS,
            &self.execution_budget,
        )?;
        self.into_state_from_snapshot_map(map, false, None.as_ref())
    }
    /// Decode an isolated checkpoint through the same configured static policy as Strict
    /// startup, without recovering durable journals or changing the live node's custody.
    pub(crate) fn into_state_from_json_str_with_configured_nexus_without_durable_recovery(
        self,
        input: &str,
        configured_nexus: iroha_config::parameters::actual::Nexus,
    ) -> Result<Box<State>, StateRestoreError> {
        let map = SnapshotJsonMap::parse_admitted(
            input,
            "state",
            STATE_SNAPSHOT_FIELDS,
            &self.execution_budget,
        )?;
        self.into_state_from_snapshot_map(map, false, Some(configured_nexus).as_ref())
    }
    #[cfg(test)]
    fn into_state_from_json_with_recovery_mode(
        self,
        value: json::Value,
        allow_durable_recovery: bool,
    ) -> Result<Box<State>, StateRestoreError> {
        self.into_state_from_json_with_recovery_mode_and_configured_nexus(
            value,
            allow_durable_recovery,
            None,
        )
    }
    #[cfg(test)]
    fn into_state_from_json_with_recovery_mode_and_configured_nexus(
        self,
        value: json::Value,
        allow_durable_recovery: bool,
        configured_nexus: Option<&iroha_config::parameters::actual::Nexus>,
    ) -> Result<Box<State>, StateRestoreError> {
        let json::Value::Object(map) = value else {
            return Err((json::Error::InvalidField {
                field: "state".into(),
                message: "expected object".into(),
            })
            .into());
        };
        self.into_state_from_snapshot_map(
            SnapshotJsonMap::from_owned(map),
            allow_durable_recovery,
            configured_nexus,
        )
    }
    /// Decode a snapshot against another certified history than the journal of a node.
    ///
    /// Only the offline run at the end of the original Taira archive has one. The decoded
    /// State has no keyed version, so no block executes on it until the caller publishes one.
    #[cfg(feature = "taira-cut")]
    pub(in crate::state) fn into_state_with_history(
        self,
        input: &str,
        configured_nexus: &iroha_config::parameters::actual::Nexus,
        allow_durable_recovery: bool,
        history: &impl SnapshotHistory,
    ) -> Result<Box<State>, StateRestoreError> {
        let map = SnapshotJsonMap::parse_admitted(
            input,
            "state",
            STATE_SNAPSHOT_FIELDS,
            &self.execution_budget,
        )?;
        self.restore_snapshot(
            map,
            allow_durable_recovery,
            Some(configured_nexus),
            history,
            taira_source_build::build_source_state,
        )
    }
    fn into_state_from_snapshot_map(
        self,
        map: SnapshotJsonMap<'_>,
        allow_durable_recovery: bool,
        replay_nexus: Option<&iroha_config::parameters::actual::Nexus>,
    ) -> Result<Box<State>, StateRestoreError> {
        self.restore_snapshot(
            map,
            allow_durable_recovery,
            replay_nexus,
            &NodeHistory,
            build_state,
        )
    }
    fn restore_snapshot(
        self,
        map: SnapshotJsonMap<'_>,
        allow_durable_recovery: bool,
        replay_nexus: Option<&iroha_config::parameters::actual::Nexus>,
        history: &impl SnapshotHistory,
        build: StateBuilder,
    ) -> Result<Box<State>, StateRestoreError> {
        // Only an installed archive can name a migration. Snapshot fields
        // never select the historical transfer rule. The verified walk
        // below must authenticate this very prefix and both publications.
        let archived = history.last_archived(&self.kura);
        let (
            DecodedStorage {
                keyed_state,
                ivm_runtime,
                chain_id,
                mut world,
                block_hashes,
                committed_height,
                network_id,
                canonical_runtime,
            },
            mut map,
        ) = DecodedStorage::decode(map, &self.execution_budget, archived)?;
        // Committee progress of this World and of its predecessor is checked against the
        // same certified walk as the native tip. Revert the original World rather than
        // reconstructing H-1 from the current lane policy. A no-op Cell legitimately has no
        // undo; its original value is still the predecessor and must pass the predecessor
        // height constraints. Heights 0 and 1 never walk: an empty history has nothing to
        // certify, and H1 restarts from signed genesis before any cut is acquired.
        let walked = history.observes(committed_height);
        let current_world = world.view();
        // The imported schema starts at H. It has no H-1 native execution, hence no
        // predecessor committee to reconstruct. A normal H+1 snapshot still checks H.
        let adopted = self
            .kura
            .verified_adoption()
            .filter(|approval| approval.record().height == committed_height);
        if let Some(approval) = adopted
            && (!keyed_state
                || current_world.runtime_selection().id().map_err(|error| {
                    native_execution_tip::TipRestoreError::History(error.to_string())
                })? != approval.record().selection
                || current_world.runtime_boundaries().iter().next().is_some())
        {
            return Err(native_execution_tip::TipRestoreError::from(
                "import requires the approved keyed selection without an existing boundary",
            )
            .into());
        }
        let previous_world = if walked && adopted.is_none() {
            Some(world.try_block_and_revert(&self.execution_budget)?)
        } else {
            None
        };
        let mut current_progress = if walked {
            Some(
                validator_committee::CommittedProgress::start(
                    &current_world,
                    network_id,
                    committed_height,
                )
                .map_err(|error| committee_refusal(CURRENT_COMMITTEE, error))?
                .after_taira(archived),
            )
        } else {
            None
        };
        let mut previous_progress = match &previous_world {
            Some(previous) => Some(
                validator_committee::CommittedProgress::start(
                    previous,
                    network_id,
                    committed_height - 1,
                )
                .map_err(|error| committee_refusal(PREVIOUS_COMMITTEE, error))?
                .after_taira(archived),
            ),
            None => None,
        };
        // A decoded State is unauthenticated until a cold capture of it reproduces the parent
        // State root of its certified successor block, which the native tip restore reads
        // from the prefix it verifies from signed genesis. Only the keyed profile commits
        // the complete selected schema, checked by node preparation (see the claim below).
        // An LtHash root cannot authorize transaction membership or other State-level fields.
        let native_tip_claim: native_execution_tip::NativeExecutionTipSnapshot =
            take_required(&mut map, "native_execution_tip")?;
        let native_execution_tip::RestoredNativeTip {
            cell: native_execution_tip,
            state_root: certified_state_root,
        } = history
            .restore_tip(
                native_tip_claim,
                &self.execution_budget,
                &chain_id,
                &network_id,
                &block_hashes,
                &self.kura,
                &mut |certified| {
                    observe_committee(&mut current_progress, CURRENT_COMMITTEE, &certified)?;
                    observe_committee(&mut previous_progress, PREVIOUS_COMMITTEE, &certified)
                },
            )
            .map_err(StateRestoreError::from)?;
        history.verify_world(
            &self.kura,
            &current_world,
            keyed_state,
            certified_state_root,
        )?;
        // A closing record past retirement is valid only while a registered private-settlement
        // bundle of the same World cut holds its incarnation.
        validate_restored_sumeragi_lane_cut(
            network_id,
            committed_height,
            world.sumeragi_lanes.view().get(),
            &current_world.private_settlement_staged_locks,
            &current_world.private_settlement_lock_counts,
        )
        .map_err(|message| json::Error::InvalidField {
            field: "world.sumeragi_lanes.blocks".to_owned(),
            message,
        })?;
        if committed_height == 0 && world.sumeragi_lanes.predecessor_view().get().is_some() {
            return Err((json::Error::InvalidField {
                field: "world.sumeragi_lanes.revert".to_owned(),
                message: "height-zero lane state cannot retain predecessor undo".to_owned(),
            })
            .into());
        }
        validate_replication_order_completion_anchors(&world, &block_hashes)?;
        validate_musubi_resolver_checkpoint_anchors(&world, &block_hashes)?;
        if committed_height == 0 {
            validator_committee::validate_empty_progress(&current_world)
                .map_err(|error| committee_refusal(CURRENT_COMMITTEE, error))?;
        }
        if let Some(progress) = current_progress {
            progress
                .finish()
                .map_err(|error| committee_refusal(CURRENT_COMMITTEE, error))?;
        }
        if let Some(previous) = &previous_world {
            validate_restored_sumeragi_lane_cut(
                network_id,
                committed_height - 1,
                previous.sumeragi_lanes(),
                &*previous.private_settlement_staged_locks,
                &*previous.private_settlement_lock_counts,
            )
            .map_err(|message| json::Error::InvalidField {
                field: "world.sumeragi_lanes.revert".to_owned(),
                message,
            })?;
        }
        if let Some(progress) = previous_progress {
            progress
                .finish()
                .map_err(|error| committee_refusal(PREVIOUS_COMMITTEE, error))?;
        }
        drop(previous_world);
        drop(current_world);
        let DecodedServices {
            restored_nexus,
            transactions,
            commit_topology,
            prev_commit_topology,
        } = DecodedServices::decode(
            map,
            &mut world,
            &block_hashes,
            &canonical_runtime,
            StoragePolicy {
                execution: &self.execution_budget,
                membership: self.kura.transaction_history_budget(),
                lane_manifests: Some(&self.lane_manifests),
                nexus: replay_nexus,
            },
        )?;
        let nexus_runtime_restored_from_snapshot = true;
        // Refuse World-only authority before State construction can recover durable journals.
        // A local export signature authenticates bytes, not the omitted State-level fields.
        // Only empty history needs no certified complete-State successor.
        let keyed_claim = history
            .keyed_claim(keyed_state, certified_state_root)?
            .map(|certified| (*native_execution_tip.view().get(), certified));
        let state = build(
            BuildStateInputs {
                execution_budget: self.execution_budget,
                lane_manifests: self.lane_manifests,
                world,
                block_hashes: BlockHashes::try_new(
                    block_hashes,
                    self.kura.block_hash_history_budget(),
                )
                .map_err(|error| {
                    StateRestoreError::Admission(StateAdmissionError::History(error))
                })?,
                transactions,
                commit_topology,
                prev_commit_topology,
                ivm: ivm_runtime,
                canonical_runtime,
                native_execution_tip: Some(native_execution_tip),
                nexus: restored_nexus,
                chain_id,
                network_id,
                nexus_runtime_restored_from_snapshot,
                kura: self.kura,
                query_handle: self.query_handle,
                #[cfg(feature = "telemetry")]
                telemetry: self.telemetry,
            },
            allow_durable_recovery,
            false,
        )
        .map_err(durable_state_restore_error)?;
        if let Some((tip, certified)) = keyed_claim {
            // The keyed root also commits lane policy and the policy cells that the node
            // installs from its configuration after this decode (G1-D3), so the complete
            // State can only be rebuilt once that is done. Record the certified root as a
            // claim: until `State::authenticate_restored_keyed_state` discharges it in
            // `sumeragi::node::prepare`, this State has no keyed version at its tip, so no
            // block executes on it and no row proof is served from it.
            let tip = tip.ok_or_else(|| json::Error::InvalidField {
                field: "native_execution_tip".to_owned(),
                message: "a keyed State snapshot requires its authenticated native tip".to_owned(),
            })?;
            state
                .keyed_versions
                .lock()
                .claim_restored(keyed_state::RestoredKeyedClaim { tip, certified });
        }
        Ok(state)
    }
}

/// Builds the State from its decoded parts. A node has exactly one: `build_state`.
type StateBuilder = fn(BuildStateInputs, bool, bool) -> Result<Box<State>, MergeLedgerCommitError>;

/// The certified history that a decoded snapshot is checked against.
///
/// A node has exactly one: its own journal ([`NodeHistory`]). The offline run that makes the
/// first two blocks after the original Taira archive opens the converted State at the last
/// archived height, where no certified successor exists yet. Its history is in
/// `state::taira_successor::source`. Every other check of a restored State is the same for both.
pub(in crate::state) trait SnapshotHistory {
    /// The last height whose block body is kept only as an archived original.
    fn last_archived(&self, kura: &Kura) -> Option<u64>;

    /// Whether [`Self::restore_tip`] shows every certified result up to `committed_height` to
    /// its observer. Only then can the committee progress of both World versions be checked.
    fn observes(&self, committed_height: u64) -> bool;

    /// Authenticate the claimed execution tip and its predecessor.
    fn restore_tip(
        &self,
        claim: native_execution_tip::NativeExecutionTipSnapshot,
        budget: &iroha_allocation::AllocationBudget,
        chain_id: &ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
        observe: &mut dyn FnMut(
            native_execution_tip::RestoredCertifiedBlock<'_>,
        ) -> Result<(), native_execution_tip::TipRestoreError>,
    ) -> Result<native_execution_tip::RestoredNativeTip, native_execution_tip::TipRestoreError>;

    /// Compare the signed objects in the current World with this history.
    fn verify_world(
        &self,
        kura: &Kura,
        world: &impl WorldReadOnly,
        keyed_state: bool,
        certified: Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>,
    ) -> Result<(), StateRestoreError>;

    /// The certified root that the complete State must reproduce before a block executes on it.
    fn keyed_claim(
        &self,
        keyed_state: bool,
        certified: Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>,
    ) -> Result<Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>, StateRestoreError>;
}

/// A reservation refusal names the table. A local resource refusal stays one.
pub(in crate::state) fn reservation_refusal(
    error: ExecutionAttemptError<ValidationFail>,
) -> StateRestoreError {
    match error {
        ExecutionAttemptError::Rejected(error) => {
            StateRestoreError::Serialization(json::Error::InvalidField {
                field: "world.smart_contract_state.multisig/reservation".into(),
                message: error.to_string(),
            })
        }
        ExecutionAttemptError::Deferred(reason) => StateRestoreError::ExecutionDeferred(reason),
    }
}

/// The journal of this node. A snapshot needs the certified successor of its tip.
struct NodeHistory;

impl SnapshotHistory for NodeHistory {
    fn last_archived(&self, kura: &Kura) -> Option<u64> {
        kura.taira_encoding_boundary()
            .map(|pins| pins.last_archived)
    }

    fn observes(&self, committed_height: u64) -> bool {
        committed_height >= 2
    }

    fn restore_tip(
        &self,
        claim: native_execution_tip::NativeExecutionTipSnapshot,
        budget: &iroha_allocation::AllocationBudget,
        chain_id: &ChainId,
        network: &NetworkId,
        hashes: &[HashOf<BlockHeader>],
        kura: &Kura,
        observe: &mut dyn FnMut(
            native_execution_tip::RestoredCertifiedBlock<'_>,
        ) -> Result<(), native_execution_tip::TipRestoreError>,
    ) -> Result<native_execution_tip::RestoredNativeTip, native_execution_tip::TipRestoreError>
    {
        claim.restore(budget, chain_id, network, hashes, kura, observe)
    }

    fn verify_world(
        &self,
        kura: &Kura,
        world: &impl WorldReadOnly,
        keyed_state: bool,
        certified: Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>,
    ) -> Result<(), StateRestoreError> {
        if self
            .last_archived(kura)
            .is_some_and(|h| h >= sccp_snapshot_state::transfers::taira::ANCHOR)
            && (kura.published_taira_source_snapshot().is_none()
                || certified.is_none()
                || !keyed_state)
        {
            return Err(json::Error::InvalidField {
                field: "native_execution_tip".into(),
                message: "Taira transfer history requires both certified publications".into(),
            }
            .into());
        }
        // The walk above certified the archive, its last block and the source snapshot.
        // A retained runtime migration receipt must name exactly those. Without a
        // receipt this check does nothing.
        crate::runtime::lifecycle_activation::taira_migration::verify_restored(world, kura)
            .map_err(|message| json::Error::InvalidField {
                field: "world.smart_contract_state".into(),
                message,
            })?;
        // The same signed facts name the multisig proposals that stay reserved. Without a
        // receipt the State must have no reservation.
        crate::smartcontracts::isi::multisig::verify_restored_reservations(
            world,
            kura.taira_signed_reservations().as_ref(),
        )
        .map_err(reservation_refusal)
    }

    fn keyed_claim(
        &self,
        keyed_state: bool,
        certified: Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>,
    ) -> Result<Option<iroha_data_model::sumeragi_finality::KeyedStateRoot>, StateRestoreError>
    {
        match (keyed_state, certified) {
            (false, None) => Ok(None),
            (false, Some(_)) => Err(StateRestoreError::NativeExecutionReplayRequired),
            // No certified successor binds a keyed State at empty history, and a new World is
            // founded on the baseline selection: only original execution can select the profile.
            (true, None) => Err(StateRestoreError::NativeExecutionReplayRequired),
            (true, Some(certified)) => Ok(Some(certified)),
        }
    }
}

// A private, untrusted storage image. No Kura, authenticated tip or State is
// constructed here. Strict restoration alone checks certified progress between
// the two decoding stages, then binds the result to the keyed successor.
struct DecodedStorage {
    keyed_state: bool,
    ivm_runtime: IVM,
    chain_id: ChainId,
    world: World,
    block_hashes: Vec<HashOf<BlockHeader>>,
    committed_height: u64,
    network_id: NetworkId,
    canonical_runtime: Cell<SnapshotNexusRuntime>,
}

impl DecodedStorage {
    fn decode<'a>(
        mut map: SnapshotJsonMap<'a>,
        budget: &iroha_allocation::AllocationBudget,
        archived: Option<u64>,
    ) -> Result<(Self, SnapshotJsonMap<'a>), StateRestoreError> {
        map.require_source_order(STATE_SNAPSHOT_FIELDS, "state")?;
        let world_value = map
            .remove("world")
            .ok_or_else(|| json::Error::missing_field("world"))?;
        let mut world_map =
            world_value.into_object("world", canonical_world_field_order(), budget)?;
        let keyed_state = world_map.omit_uninstalled_world_members()?;
        world_map.require_source_order(canonical_world_field_order(), "world")?;
        if !world_map.contains_key("contract_subject_bindings") {
            return Err((json::Error::missing_field("world.contract_subject_bindings")).into());
        }
        let ivm_runtime = IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?;
        let ivm_seed = IvmSeed {
            ivm: &ivm_runtime,
            _marker: PhantomData,
        };
        // Apply the same profile admission rule as live execution using the
        // signed State envelope. No node-local setting can enable test profiles.
        let chain_id: ChainId = take_required(&mut map, "chain_id")?;
        let mut world = parse_world_for_chain(budget, world_map, &ivm_seed, Some(&chain_id))?;
        world.public_lane_validators =
            take_required::<snapshot_storage::SnapshotStorage>(&mut map, "public_lane_validators")?
                .decode(
                    "public_lane_validators",
                    public_lane_validator_record_matches_key,
                )?;
        world.public_lane_stake_shares = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_shares",
        )?
        .decode(
            "public_lane_stake_shares",
            public_lane_stake_share_matches_key,
        )?;
        world.public_lane_stake_custody = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_custody",
        )?
        .decode(
            "public_lane_stake_custody",
            |_: &(LaneId, AccountId), value: &(AssetId, Quantity)| !value.1.is_zero(),
        )?;
        world.public_lane_stake_reserves = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_reserves",
        )?
        .decode(
            "public_lane_stake_reserves",
            |_: &AssetId, value: &Quantity| !value.is_zero(),
        )?;
        let block_hashes: Vec<HashOf<BlockHeader>> = take_required(&mut map, "block_hashes")?;
        let committed_height =
            u64::try_from(block_hashes.hash_count()).map_err(|_| json::Error::InvalidField {
                field: "state.block_hashes".to_owned(),
                message: "committed height does not fit u64".to_owned(),
            })?;
        validate_staking_versions(&world, committed_height, budget)?;

        world.space_directory_manifests = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "space_directory_manifests",
        )?
        .decode(
            "space_directory_manifests",
            snapshot_storage::manifest_set_matches_key,
        )?;
        snapshot_service_state::SnapshotServiceState {
            capacity_fee_ledger: take_required(&mut map, "capacity_fee_ledger")?,
            capacity_disputes: take_required(&mut map, "capacity_disputes")?,
            provider_credit_ledger: take_required(&mut map, "provider_credit_ledger")?,
            sorafs_pricing: take_required(&mut map, "sorafs_pricing")?,
            soradns_directory_records: take_required(&mut map, "soradns_directory_records")?,
            soradns_directory_pending: take_required(&mut map, "soradns_directory_pending")?,
            soradns_directory_history: take_required(&mut map, "soradns_directory_history")?,
            soradns_directory_prev_of: take_required(&mut map, "soradns_directory_prev_of")?,
            soradns_directory_revocations: take_required(
                &mut map,
                "soradns_directory_revocations",
            )?,
            soradns_release_signers: take_required(&mut map, "soradns_release_signers")?,
            soradns_directory_latest: take_required(&mut map, "soradns_directory_latest")?,
            soradns_rotation_policy: take_required(&mut map, "soradns_rotation_policy")?,
            soradns_last_publish_ms: take_required(&mut map, "soradns_last_publish_ms")?,
            soradns_history_len: take_required(&mut map, "soradns_history_len")?,
        }
        .restore(&mut world)?;
        let taira_anchor = match archived {
            Some(h) if h >= sccp_snapshot_state::transfers::taira::ANCHOR => {
                if h > committed_height
                    || !keyed_state
                    || chain_id.as_str()
                        != iroha_data_model::sumeragi_finality::pq::TAIRA_CHAIN_ID_V1
                {
                    return Err(json::Error::InvalidField {
                        field: "state.block_hashes".into(),
                        message: "invalid Taira migration prefix".into(),
                    }
                    .into());
                }
                let index = sccp_snapshot_state::transfers::taira::ANCHOR as usize - 1;
                Some(
                    block_hashes
                        .get(index)
                        .ok_or_else(|| json::Error::missing_field("block_hashes"))?
                        .as_ref(),
                )
            }
            _ => None,
        };
        let network_id =
            restore_sccp_at_height(&mut map, &mut world, budget, committed_height, taira_anchor)?;
        let canonical_runtime: Cell<SnapshotNexusRuntime> =
            take_required(&mut map, "nexus_runtime")?;
        Ok((
            Self {
                keyed_state,
                ivm_runtime,
                chain_id,
                world,
                block_hashes,
                committed_height,
                network_id,
                canonical_runtime,
            },
            map,
        ))
    }
}

struct StoragePolicy<'a> {
    execution: &'a iroha_allocation::AllocationBudget,
    membership: iroha_allocation::AllocationBudget,
    lane_manifests: Option<&'a LaneManifestRegistryHandle>,
    nexus: Option<&'a iroha_config::parameters::actual::Nexus>,
}

struct DecodedServices {
    restored_nexus: iroha_config::parameters::actual::Nexus,
    transactions: TransactionsStorage,
    commit_topology: Cell<Vec<PeerId>>,
    prev_commit_topology: Cell<Vec<PeerId>>,
}

impl DecodedServices {
    fn decode(
        mut map: SnapshotJsonMap<'_>,
        world: &mut World,
        block_hashes: &[HashOf<BlockHeader>],
        canonical_runtime: &Cell<SnapshotNexusRuntime>,
        policy: StoragePolicy<'_>,
    ) -> Result<Self, StateRestoreError> {
        let committed_height =
            u64::try_from(block_hashes.len()).map_err(|_| json::Error::InvalidField {
                field: "state.block_hashes".into(),
                message: "committed height does not fit u64".into(),
            })?;
        world
            .privacy_consensus_policy
            .view()
            .get()
            .validate_at_committed_height(committed_height)
            .map_err(|error| json::Error::InvalidField {
                field: "state.world.privacy_consensus_policy".to_owned(),
                message: error.to_string(),
            })?;
        validate_resource_policy_versions(world, committed_height, policy.execution)?;
        validate_sccp_policy_versions(world, policy.execution)?;
        crate::privacy_state::validate_privacy_protocol_policies_at_committed_height_v1(
            &world.privacy_protocol_policies.view(),
            committed_height,
        )
        .map_err(|message| json::Error::InvalidField {
            field: "state.world.privacy_protocol_policies".to_owned(),
            message: message.to_string(),
        })?;
        let (mut restored_nexus, _, _, _, _) = nexus_from_snapshot_runtime(
            canonical_runtime.view().get().clone(),
            block_hashes,
            policy.nexus,
        )?;
        let world_catalog = runtime_catalog_from_world(&world.view()).map_err(|error| {
            json::Error::InvalidField {
                field: "nexus_runtime.blocks".to_owned(),
                message: error.to_string(),
            }
        })?;
        if world_catalog.as_ref().is_some_and(|catalog| {
            policy.lane_manifests.is_none_or(|manifests| {
                catalog.baseline_manifests_hash
                    != Hash::prehashed(manifests.baseline_consensus_policy_digest())
            })
        }) {
            return Err((json::Error::InvalidField {
                field: "state.lane_manifests".to_owned(),
                message: "manifest baseline differs from canonical World catalog".to_owned(),
            })
            .into());
        }
        // Owner policy commits to physical identity and fault tolerance, but deliberately
        // omits operator-facing descriptions. The protected runtime catalog instead binds the
        // *complete* configured baseline, descriptions included. Reconstructing that baseline
        // from owner policy loses those bytes and makes a valid post-catalog snapshot impossible
        // to restart. Strict startup supplies the validated static configuration; use its exact
        // baseline and authenticate it against the committed catalog below. The config-free
        // decoder can still reconstruct snapshots with no runtime catalog.
        restored_nexus.configured_dataspace_catalog = match policy.nexus {
            Some(configured) => configured.configured_dataspace_catalog.clone(),
            None if world_catalog.is_some() => return Err((json::Error::InvalidField {
                field: "nexus_runtime.blocks.owner_policy".to_owned(),
                message: "committed runtime catalog requires the complete configured dataspace baseline at snapshot restore".to_owned(),
            }).into()),
            None => restored_nexus.dataspace_catalog.clone(),
        };
        let reconstructed_dataspaces = runtime_catalog_dataspaces(
            &restored_nexus.configured_dataspace_catalog,
            world_catalog.as_ref(),
        )
        .map_err(|error| json::Error::InvalidField {
            field: "nexus_runtime.blocks.owner_policy".to_owned(),
            message: error.to_string(),
        })?;
        let retained_physical_policy =
            SnapshotNexusOwnerPolicy::from_nexus(&restored_nexus).dataspaces;
        restored_nexus.dataspace_catalog = reconstructed_dataspaces;
        if SnapshotNexusOwnerPolicy::from_nexus(&restored_nexus).dataspaces
            != retained_physical_policy
        {
            return Err((json::Error::InvalidField {
                field: "nexus_runtime.blocks.owner_policy".to_owned(),
                message: "physical ownership differs from canonical World catalog".to_owned(),
            })
            .into());
        }
        let runtime_predecessor = canonical_runtime.predecessor_view();
        // Every real carrier appends its height-bound sample, even when no
        // lifecycle policy changes. Therefore a positive-height runtime cannot
        // be a no-op Cell publication: replacement requires its actual H-1
        // record, not a reconstruction from the current policy or sample tail.
        if committed_height > 0 && runtime_predecessor.get().is_none() {
            return Err((json::Error::InvalidField {
                field: "nexus_runtime.revert".to_owned(),
                message: "committed runtime must retain its predecessor record".to_owned(),
            })
            .into());
        }
        if let Some(previous) = runtime_predecessor.get() {
            let predecessor_len = block_hashes.hash_count().checked_sub(1).ok_or_else(|| {
                json::Error::InvalidField {
                    field: "nexus_runtime.revert".to_owned(),
                    message: "height-zero runtime cannot retain predecessor undo".to_owned(),
                }
            })?;
            let (mut prior_nexus, _, _, _, _) = nexus_from_snapshot_runtime(
                previous.clone(),
                &block_hashes[..predecessor_len],
                policy.nexus,
            )?;
            let prior_world = world.try_block_and_revert(policy.execution)?;
            let prior_catalog = runtime_catalog_from_world(&prior_world).map_err(|error| {
                json::Error::InvalidField {
                    field: "nexus_runtime.revert.owner_policy".to_owned(),
                    message: error.to_string(),
                }
            })?;
            prior_nexus.dataspace_catalog = runtime_catalog_dataspaces(
                &restored_nexus.configured_dataspace_catalog,
                prior_catalog.as_ref(),
            )
            .map_err(|error| json::Error::InvalidField {
                field: "nexus_runtime.revert.owner_policy".to_owned(),
                message: error.to_string(),
            })?;
            if SnapshotNexusOwnerPolicy::from_nexus(&prior_nexus).dataspaces
                != previous.owner_policy.dataspaces
            {
                return Err((json::Error::InvalidField {
                    field: "nexus_runtime.revert.owner_policy".to_owned(),
                    message: "predecessor physical ownership differs from reverted World catalog"
                        .to_owned(),
                })
                .into());
            }
        }
        drop(runtime_predecessor);
        let transactions = map
            .remove("transactions")
            .ok_or_else(|| json::Error::missing_field("transactions"))?
            .decode_transactions(policy.membership)?;
        let commit_topology = take_topology_cell(&mut map, "commit_topology")?;
        let prev_commit_topology = take_topology_cell(&mut map, "prev_commit_topology")?;

        reject_unknown(&map, "state")?;
        super::contract_subject_restore::rebuild(world).map_err(|message| {
            json::Error::InvalidField {
                field: "contract_subject_bindings".into(),
                message,
            }
        })?;
        world
            .validate_quantity_ledger_invariants()
            .map_err(|error| {
                error.map_rejection(|message| json::Error::InvalidField {
                    field: "state.world.numeric_ledgers".to_owned(),
                    message,
                })
            })?;
        Ok(Self {
            restored_nexus,
            transactions,
            commit_topology,
            prev_commit_topology,
        })
    }
}

#[path = "taira_successor/cold/reader.rs"]
pub(super) mod taira_cold;
#[cfg(feature = "taira-cut")]
#[path = "taira_successor/source_build.rs"]
mod taira_source_build;

/// Exercise exact durable Fast boundary admission without constructing native State.
#[cfg(test)]
pub fn emergency_fast_block_hashes_for_testing(
    kura: &Kura,
    snapshot_height: usize,
    snapshot_tip: Option<HashOf<BlockHeader>>,
) -> Result<BlockHashes, json::Error> {
    emergency_fast_block_hashes(kura, snapshot_height, snapshot_tip)
}
fn emergency_fast_block_hashes(
    kura: &Kura,
    snapshot_height: usize,
    snapshot_tip: Option<HashOf<BlockHeader>>,
) -> Result<BlockHashes, json::Error> {
    let (durable_height, durable_tip) = kura
        .emergency_fast_snapshot_boundary(snapshot_height)
        .map_err(|error| json::Error::InvalidField {
            field: "state.block_hashes".to_owned(),
            message: format!("failed to bind the Kura Fast boundary: {error}"),
        })?;
    if durable_height != snapshot_height || durable_tip != snapshot_tip {
        return Err(json::Error::InvalidField {
            field: "state.block_hashes".to_owned(),
            message: format!(
                "snapshot boundary ({snapshot_height}, {snapshot_tip:?}) differs from durable Kura ({durable_height}, {durable_tip:?})"
            ),
        });
    }
    Ok(
        match kura
            .emergency_fast_snapshot_hash_mapping(snapshot_height)
            .map_err(|error| json::Error::InvalidField {
                field: "state.block_hashes".to_owned(),
                message: format!("failed to map the Kura Fast hash prefix: {error}"),
            })? {
            Some(mapping) => BlockHashes::new_emergency_fast_mapped(mapping, snapshot_height),
            None if snapshot_height == 0 => BlockHashes::new_emergency_fast_empty(),
            None => {
                return Err(json::Error::InvalidField {
                    field: "state.block_hashes".to_owned(),
                    message: "nonempty Fast boundary has no durable hash mapping".to_owned(),
                });
            }
        },
    )
}
type RestoredNexusRuntime = (
    iroha_config::parameters::actual::Nexus,
    BTreeMap<LaneId, Hash>,
    BTreeMap<LaneId, u64>,
    BTreeMap<LaneId, LaneIncarnationLineage>,
    VecDeque<AutoscaleSampleRecord>,
);

fn nexus_from_snapshot_runtime(
    runtime: SnapshotNexusRuntime,
    committed_block_hashes: &(impl crate::state::BlockHashRead + ?Sized),
    replay_nexus: Option<&iroha_config::parameters::actual::Nexus>,
) -> Result<RestoredNexusRuntime, json::Error> {
    if runtime.version != SnapshotNexusRuntime::VERSION {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.version".to_owned(),
            message: format!(
                "unsupported Nexus runtime snapshot version {}; expected {}",
                runtime.version,
                SnapshotNexusRuntime::VERSION
            ),
        });
    }
    if runtime
        .lanes
        .windows(2)
        .any(|pair| pair[0].id >= pair[1].id)
    {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.lanes".to_owned(),
            message: "lanes must be in strict canonical lane-id order".to_owned(),
        });
    }
    if runtime
        .lane_incarnation_lineage
        .windows(2)
        .any(|pair| pair[0].lane_id >= pair[1].lane_id)
    {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
            message: "lineage entries must be in strict canonical lane-id order".to_owned(),
        });
    }
    let autoscale_scale_out_window_blocks =
        std::num::NonZeroU16::new(runtime.autoscale_scale_out_window_blocks).ok_or_else(|| {
            json::Error::InvalidField {
                field: "nexus_runtime.autoscale_scale_out_window_blocks".to_owned(),
                message: "autoscale scale-out window must be non-zero".to_owned(),
            }
        })?;
    let autoscale_scale_in_window_blocks =
        std::num::NonZeroU16::new(runtime.autoscale_scale_in_window_blocks).ok_or_else(|| {
            json::Error::InvalidField {
                field: "nexus_runtime.autoscale_scale_in_window_blocks".to_owned(),
                message: "autoscale scale-in window must be non-zero".to_owned(),
            }
        })?;
    let autoscale_sample_history =
        validate_snapshot_autoscale_sample_history(&runtime, committed_block_hashes)?;
    let lane_count =
        std::num::NonZeroU32::new(runtime.lane_count).ok_or_else(|| json::Error::InvalidField {
            field: "nexus_runtime.lane_count".to_owned(),
            message: "lane_count must be non-zero".to_owned(),
        })?;
    let catalog =
        LaneCatalog::new(lane_count, runtime.lanes).map_err(|err| json::Error::InvalidField {
            field: "nexus_runtime.lanes".to_owned(),
            message: err.to_string(),
        })?;
    if !catalog.lanes().iter().any(|lane| lane.id == LaneId::SINGLE) {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.lanes".to_owned(),
            message: "routing default lane 0 is missing".to_owned(),
        });
    }
    let mut lane_incarnation_lineage = BTreeMap::new();
    for entry in runtime.lane_incarnation_lineage {
        if lane_incarnation_is_zero(entry.incarnation) {
            return Err(json::Error::InvalidField {
                field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
                message: format!(
                    "lane {} has an all-zero incarnation commitment",
                    entry.lane_id
                ),
            });
        }
        if lane_incarnation_lineage
            .insert(
                entry.lane_id,
                LaneIncarnationLineage {
                    generation: entry.generation,
                    incarnation: entry.incarnation,
                    activation_height: entry.activation_height,
                },
            )
            .is_some()
        {
            return Err(json::Error::InvalidField {
                field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
                message: format!("duplicate entry for lane {}", entry.lane_id),
            });
        }
    }
    let mut lane_incarnations = BTreeMap::new();
    let mut lane_incarnation_activation_heights = BTreeMap::new();
    for lane in catalog.lanes() {
        let entry =
            lane_incarnation_lineage
                .get(&lane.id)
                .ok_or_else(|| json::Error::InvalidField {
                    field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
                    message: format!("active lane {} is missing lineage", lane.id),
                })?;
        lane_incarnations.insert(lane.id, entry.incarnation);
        lane_incarnation_activation_heights.insert(lane.id, entry.activation_height);
    }
    let committed_height = u64::try_from(committed_block_hashes.hash_count()).unwrap_or(u64::MAX);
    validate_lane_incarnation_lineage(
        &catalog,
        &lane_incarnations,
        &lane_incarnation_activation_heights,
        &lane_incarnation_lineage,
    )
    .map_err(|err| json::Error::InvalidField {
        field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
        message: err.to_string(),
    })?;
    if lane_incarnation_activation_heights.get(&LaneId::SINGLE) != Some(&0) {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
            message: "physical primary lane 0 must have activation height 0".to_owned(),
        });
    }
    if let Some((lane_id, activation_height)) = lane_incarnation_lineage
        .iter()
        .map(|(lane_id, entry)| (lane_id, entry.activation_height))
        .find(|(_, activation_height)| *activation_height > committed_height)
    {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.lane_incarnation_lineage".to_owned(),
            message: format!(
                "lane {lane_id} activation height {activation_height} exceeds snapshot height {committed_height}"
            ),
        });
    }
    if runtime.autoscale_last_transition_height > committed_height {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.autoscale_last_transition_height".to_owned(),
            message: format!(
                "transition height {} exceeds snapshot height {committed_height}",
                runtime.autoscale_last_transition_height
            ),
        });
    }
    let mut latest_managed_creation_height = 0_u64;
    for lane in catalog.lanes() {
        if !lane_uses_reserved_autoscale_metadata(lane) {
            continue;
        }
        ensure_autoscale_managed_lane_shape(lane)
            .and_then(|()| {
                ensure_autoscale_managed_lane_created_height_not_future(lane, committed_height)
            })
            .map_err(|err| json::Error::InvalidField {
                field: format!("nexus_runtime.lanes[{}]", lane.id.as_u32()),
                message: err.to_string(),
            })?;
        let committee = decode_autoscale_lane_committee(lane)
            .ok()
            .flatten()
            .expect("validated autoscale lane carries a canonical committee pin");
        validate_autoscale_lane_committee_pops(&committee).map_err(|reason| {
            json::Error::InvalidField {
                field: format!("nexus_runtime.lanes[{}]", lane.id.as_u32()),
                message: reason.to_owned(),
            }
        })?;
        latest_managed_creation_height = latest_managed_creation_height.max(
            lane.autoscale_created_height()
                .expect("validated managed lane carries a creation height"),
        );
    }
    if runtime.autoscale_last_transition_height < latest_managed_creation_height {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.autoscale_last_transition_height".to_owned(),
            message: format!(
                "transition height {} precedes managed lane creation height {latest_managed_creation_height}",
                runtime.autoscale_last_transition_height
            ),
        });
    }
    let mut nexus = replay_nexus.cloned().unwrap_or_default();
    restore_snapshot_nexus_owner_policy(&mut nexus, runtime.owner_policy)?;
    nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&catalog);
    nexus.lane_catalog = catalog;
    validate_lane_authority_geometry(&nexus.lane_catalog, &nexus.dataspace_catalog).map_err(
        |error| json::Error::InvalidField {
            field: "nexus_runtime.owner_policy.dataspaces".to_owned(),
            message: error.to_string(),
        },
    )?;
    validate_nexus_routing_policy(
        &nexus.routing_policy,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
    )
    .map_err(|error| json::Error::InvalidField {
        field: "nexus_runtime.owner_policy".to_owned(),
        message: error.to_string(),
    })?;
    // These windows determine both the serialized history cap and which retained samples
    // influence the first post-restart autoscale decision. Restore the snapshot-authenticated
    // values before canonical reserialization; substituting process defaults here makes a
    // writer-created snapshot non-canonical whenever operators tune either window.
    nexus.autoscale.scale_out_window_blocks = autoscale_scale_out_window_blocks;
    nexus.autoscale.scale_in_window_blocks = autoscale_scale_in_window_blocks;
    nexus.autoscale.last_transition_height = runtime.autoscale_last_transition_height;
    Ok((
        nexus,
        lane_incarnations,
        lane_incarnation_activation_heights,
        lane_incarnation_lineage,
        autoscale_sample_history,
    ))
}
fn restore_snapshot_nexus_owner_policy(
    nexus: &mut iroha_config::parameters::actual::Nexus,
    policy: SnapshotNexusOwnerPolicy,
) -> Result<(), json::Error> {
    let invalid = |message: String| json::Error::InvalidField {
        field: "nexus_runtime.owner_policy".to_owned(),
        message,
    };
    if policy
        .dataspaces
        .windows(2)
        .any(|pair| pair[0].id >= pair[1].id)
    {
        return Err(invalid(
            "dataspaces must be in strict canonical id order".to_owned(),
        ));
    }
    let dataspaces = DataSpaceCatalog::new(
        policy
            .dataspaces
            .into_iter()
            .map(|entry| {
                iroha_data_model::nexus::DataSpaceMetadata {
                    id: entry.id,
                    alias: entry.alias,
                    // Descriptions are operator-facing and excluded from the execution-policy digest.
                    description: None,
                    fault_tolerance: entry.fault_tolerance,
                }
            })
            .collect(),
    )
    .map_err(|error| invalid(error.to_string()))?;
    let nonzero = |value, field| {
        std::num::NonZeroU32::new(value).ok_or_else(|| invalid(format!("{field} must be non-zero")))
    };
    nexus.staking.max_validators = nonzero(policy.max_validators, "max_validators")?;
    nexus.autoscale.min_lane_id = nonzero(policy.autoscale_min_lane_id, "autoscale_min_lane_id")?;
    nexus.autoscale.max_lane_id_exclusive = nonzero(
        policy.autoscale_max_lane_id_exclusive,
        "autoscale_max_lane_id_exclusive",
    )?;
    ensure_autoscale_runtime_lane_bounds(&nexus.autoscale)
        .map_err(|error| invalid(error.to_string()))?;
    nexus.dataspace_catalog = dataspaces;
    nexus.staking.public_validator_mode = policy.public_validator_mode.into();
    nexus.staking.restricted_validator_mode = policy.restricted_validator_mode.into();
    nexus.routing_policy.default_lane = policy.routing_default_lane;
    nexus.routing_policy.default_dataspace = policy.routing_default_dataspace;
    nexus.autoscale.enabled = policy.autoscale_enabled;
    Ok(())
}
/// Bind messages, block commitments and peaks to the enclosing network
/// and chain tip while both World images are private.
fn restore_sccp_at_height(
    map: &mut SnapshotJsonMap<'_>,
    world: &mut World,
    budget: &iroha_allocation::AllocationBudget,
    height: u64,
    taira_anchor: Option<&[u8; 32]>,
) -> Result<NetworkId, StateRestoreError> {
    let network_id: NetworkId = take_required(map, "network_id")?;
    take_required_scoped::<sccp_snapshot_state::SnapshotSccpState>(
        map,
        sccp_snapshot_state::SCCP_SNAPSHOT_MEMBER,
    )?
    .restore(world, budget, &network_id)?;
    sccp_snapshot_state::transfers::validate(world, &network_id, height, taira_anchor)?;
    sccp_snapshot_state::history::validate(world, height)?;
    Ok(network_id)
}

/// Decode the governed tables and their separate SCCP envelope together at
/// the fixture's execution height. This grants no State or native tip.
#[cfg(test)]
pub(crate) fn decode_sccp_projection_for_testing(
    input: &str,
    height: u64,
    budget: &iroha_allocation::AllocationBudget,
) -> Result<World, StateRestoreError> {
    let mut map = SnapshotJsonMap::parse_admitted(input, "state", STATE_SNAPSHOT_FIELDS, budget)?;
    map.require_source_order(STATE_SNAPSHOT_FIELDS, "state")?;
    let mut fields = map
        .remove("world")
        .ok_or_else(|| json::Error::missing_field("world"))?
        .into_object("world", canonical_world_field_order(), budget)?;
    fields.omit_uninstalled_world_members()?;
    fields.require_source_order(canonical_world_field_order(), "world")?;
    let ivm = IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?;
    let seed = IvmSeed {
        ivm: &ivm,
        _marker: PhantomData,
    };
    let chain_id: ChainId = take_required(&mut map, "chain_id")?;
    let mut world = parse_world_for_chain(budget, fields, &seed, Some(&chain_id))?;
    restore_sccp_at_height(&mut map, &mut world, budget, height, None)?;
    validate_sccp_policy_versions(&world, budget)?;
    Ok(world)
}

/// Decode typed World and external lane projection fields against an independently
/// supplied reference prefix. This test-only component validator grants no State,
/// authenticated native tip, committed root or snapshot restoration authority.
#[cfg(test)]
pub(in crate::state) fn decode_world_snapshot_projection_for_testing(
    value: json::Value,
    reference_block_hashes: &[HashOf<BlockHeader>],
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<World, StateRestoreError> {
    (|| {
        let json::Value::Object(fields) = value else {
            return Err(json::Error::Message(
                "World projection requires its exact State envelope".into(),
            )
            .into());
        };
        let mut map = SnapshotJsonMap::from_owned(fields);
        let mut world_map = map
            .remove("world")
            .ok_or_else(|| json::Error::missing_field("world"))?
            .into_object("world", canonical_world_field_order(), execution_budget)?;
        world_map.omit_uninstalled_world_members()?;
        world_map.require_source_order(canonical_world_field_order(), "world")?;
        let ivm = IVM::try_new(0).map_err(StateRestoreError::VmInitialization)?;
        let seed = IvmSeed {
            ivm: &ivm,
            _marker: PhantomData,
        };
        let chain_id: ChainId = take_required(&mut map, "chain_id")?;
        let mut world = parse_world_for_chain(execution_budget, world_map, &seed, Some(&chain_id))?;
        world.public_lane_validators =
            take_required::<snapshot_storage::SnapshotStorage>(&mut map, "public_lane_validators")?
                .decode(
                    "public_lane_validators",
                    public_lane_validator_record_matches_key,
                )?;
        world.public_lane_stake_shares = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_shares",
        )?
        .decode(
            "public_lane_stake_shares",
            public_lane_stake_share_matches_key,
        )?;
        world.public_lane_stake_custody = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_custody",
        )?
        .decode(
            "public_lane_stake_custody",
            |_: &(LaneId, AccountId), value: &(AssetId, Quantity)| !value.1.is_zero(),
        )?;
        world.public_lane_stake_reserves = take_required::<snapshot_storage::SnapshotStorage>(
            &mut map,
            "public_lane_stake_reserves",
        )?
        .decode(
            "public_lane_stake_reserves",
            |_: &AssetId, value: &Quantity| !value.is_zero(),
        )?;
        validate_staking_versions(
            &world,
            u64::try_from(reference_block_hashes.len()).expect("test history fits u64"),
            execution_budget,
        )?;

        validate_replication_order_completion_anchors(&world, reference_block_hashes)?;
        validate_musubi_resolver_checkpoint_anchors(&world, reference_block_hashes)?;
        Ok(world)
    })()
}

/// Decode and validate both Nexus runtime component cuts without constructing
/// a State or granting an authenticated native execution tip. The supplied
/// original hash prefix and World remain independently owned by the test.
#[cfg(test)]
pub(in crate::state) fn decode_nexus_runtime_component_for_testing(
    value: json::Value,
    committed_block_hashes: &[HashOf<BlockHeader>],
    world: &World,
    execution_budget: &iroha_allocation::AllocationBudget,
    baseline_manifests_hash: Hash,
    configured: Option<&iroha_config::parameters::actual::Nexus>,
) -> Result<
    (
        Cell<SnapshotNexusRuntime>,
        iroha_config::parameters::actual::Nexus,
    ),
    StateRestoreError,
> {
    let runtime: Cell<SnapshotNexusRuntime> = json::from_value(value)?;
    let (mut nexus, _, _, _, _) = nexus_from_snapshot_runtime(
        runtime.view().get().clone(),
        committed_block_hashes,
        configured,
    )?;
    let invalid = |field: &str, message: String| json::Error::InvalidField {
        field: field.to_owned(),
        message,
    };
    let catalog = runtime_catalog_from_world(&world.view())
        .map_err(|error| invalid("nexus_runtime.blocks", error.to_string()))?;
    if catalog
        .as_ref()
        .is_some_and(|catalog| catalog.baseline_manifests_hash != baseline_manifests_hash)
    {
        return Err(invalid(
            "state.lane_manifests",
            "manifest baseline differs from canonical World catalog".to_owned(),
        )
        .into());
    }
    nexus.configured_dataspace_catalog = match configured {
        Some(configured) => configured.configured_dataspace_catalog.clone(),
        None if catalog.is_some() => return Err(invalid("nexus_runtime.blocks.owner_policy",
            "committed runtime catalog requires the complete configured dataspace baseline at snapshot restore".to_owned()).into()),
        None => nexus.dataspace_catalog.clone(),
    };
    let physical_policy = SnapshotNexusOwnerPolicy::from_nexus(&nexus).dataspaces;
    nexus.dataspace_catalog =
        runtime_catalog_dataspaces(&nexus.configured_dataspace_catalog, catalog.as_ref())
            .map_err(|error| invalid("nexus_runtime.blocks.owner_policy", error.to_string()))?;
    if SnapshotNexusOwnerPolicy::from_nexus(&nexus).dataspaces != physical_policy {
        return Err(invalid(
            "nexus_runtime.blocks.owner_policy",
            "physical ownership differs from canonical World catalog".to_owned(),
        )
        .into());
    }
    let previous = runtime.predecessor_view();
    if committed_block_hashes.is_empty() && previous.get().is_some() {
        return Err(invalid(
            "nexus_runtime.revert",
            "height-zero runtime cannot retain predecessor undo".to_owned(),
        )
        .into());
    }
    if !committed_block_hashes.is_empty() && previous.get().is_none() {
        return Err(invalid(
            "nexus_runtime.revert",
            "committed runtime must retain its predecessor record".to_owned(),
        )
        .into());
    }
    if let Some(prior) = previous.get() {
        let prefix = &committed_block_hashes[..committed_block_hashes.len() - 1];
        let (mut prior_nexus, _, _, _, _) =
            nexus_from_snapshot_runtime(prior.clone(), prefix, configured)?;
        let prior_world = world.try_block_and_revert(execution_budget)?;
        let prior_catalog = runtime_catalog_from_world(&prior_world)
            .map_err(|error| invalid("nexus_runtime.revert.owner_policy", error.to_string()))?;
        prior_nexus.dataspace_catalog =
            runtime_catalog_dataspaces(&nexus.configured_dataspace_catalog, prior_catalog.as_ref())
                .map_err(|error| invalid("nexus_runtime.revert.owner_policy", error.to_string()))?;
        if SnapshotNexusOwnerPolicy::from_nexus(&prior_nexus).dataspaces
            != prior.owner_policy.dataspaces
        {
            return Err(invalid(
                "nexus_runtime.revert.owner_policy",
                "predecessor physical ownership differs from reverted World catalog".to_owned(),
            )
            .into());
        }
    }
    drop(previous);
    Ok((runtime, nexus))
}

fn validate_snapshot_autoscale_sample_history(
    runtime: &SnapshotNexusRuntime,
    committed_block_hashes: &(impl crate::state::BlockHashRead + ?Sized),
) -> Result<VecDeque<AutoscaleSampleRecord>, json::Error> {
    let field = "nexus_runtime.autoscale_sample_history";
    let cap = usize::try_from(runtime.autoscale_sample_history_cap).map_err(|_| {
        json::Error::InvalidField {
            field: "nexus_runtime.autoscale_sample_history_cap".to_owned(),
            message: "history cap does not fit this platform".to_owned(),
        }
    })?;
    if !(2..=MAX_AUTOSCALE_SAMPLE_HISTORY_ENTRIES).contains(&cap) {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.autoscale_sample_history_cap".to_owned(),
            message: format!(
                "history cap {cap} is outside the supported range 2..={MAX_AUTOSCALE_SAMPLE_HISTORY_ENTRIES}"
            ),
        });
    }
    let scale_out_window = usize::from(runtime.autoscale_scale_out_window_blocks);
    let scale_in_window = usize::from(runtime.autoscale_scale_in_window_blocks);
    if scale_out_window == 0 || scale_in_window == 0 {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.autoscale_sample_history_cap".to_owned(),
            message: "autoscale snapshot windows must be non-zero".to_owned(),
        });
    }
    let required_cap = scale_out_window.max(scale_in_window).saturating_add(1);
    if cap != required_cap {
        return Err(json::Error::InvalidField {
            field: "nexus_runtime.autoscale_sample_history_cap".to_owned(),
            message: format!(
                "history cap {cap} does not match the configured snapshot windows (required {required_cap})"
            ),
        });
    }
    let history = &runtime.autoscale_sample_history;
    if history.len() > cap {
        return Err(json::Error::InvalidField {
            field: field.to_owned(),
            message: format!(
                "history contains {} records but its declared cap is {cap}",
                history.len()
            ),
        });
    }
    if committed_block_hashes.hash_count() == 0 {
        if history.is_empty() {
            return Ok(VecDeque::new());
        }
        return Err(json::Error::InvalidField {
            field: field.to_owned(),
            message: "history must be empty at snapshot height zero".to_owned(),
        });
    }
    if history.is_empty() {
        return Err(json::Error::InvalidField {
            field: field.to_owned(),
            message: "history must retain the latest committed block".to_owned(),
        });
    }
    let committed_height = u64::try_from(committed_block_hashes.hash_count()).map_err(|_| {
        json::Error::InvalidField {
            field: field.to_owned(),
            message: "committed height does not fit u64".to_owned(),
        }
    })?;
    let history_len = u64::try_from(history.len()).map_err(|_| json::Error::InvalidField {
        field: field.to_owned(),
        message: "history length does not fit u64".to_owned(),
    })?;
    let expected_first_height = committed_height
        .checked_sub(history_len.saturating_sub(1))
        .ok_or_else(|| json::Error::InvalidField {
            field: field.to_owned(),
            message: "history is longer than the committed chain".to_owned(),
        })?;
    if expected_first_height == 0 {
        return Err(json::Error::InvalidField {
            field: field.to_owned(),
            message: "history contains a zero block height".to_owned(),
        });
    }
    let mut previous_timestamp = None;
    for (index, record) in history.iter().enumerate() {
        let offset = u64::try_from(index).map_err(|_| json::Error::InvalidField {
            field: field.to_owned(),
            message: "history index does not fit u64".to_owned(),
        })?;
        let expected_height =
            expected_first_height
                .checked_add(offset)
                .ok_or_else(|| json::Error::InvalidField {
                    field: field.to_owned(),
                    message: "history height overflow".to_owned(),
                })?;
        if record.block_height != expected_height {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!(
                    "record {index} has height {}; expected consecutive height {expected_height}",
                    record.block_height
                ),
            });
        }
        let hash_index = usize::try_from(record.block_height.saturating_sub(1)).map_err(|_| {
            json::Error::InvalidField {
                field: field.to_owned(),
                message: format!("record {index} height does not fit this platform"),
            }
        })?;
        if committed_block_hashes.hash_at(hash_index) != Some(&record.block_hash) {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!(
                    "record {index} hash does not match committed height {}",
                    record.block_height
                ),
            });
        }
        if record.creation_time_ms == 0 || record.creation_time_ms == u64::MAX {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!(
                    "record {index} has an invalid creation timestamp {}",
                    record.creation_time_ms
                ),
            });
        }
        if previous_timestamp.is_some_and(|previous| record.creation_time_ms <= previous) {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!(
                    "record {index} creation timestamp {} is not strictly increasing",
                    record.creation_time_ms
                ),
            });
        }
        if record.work_count == u64::MAX {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!("record {index} work count is outside the supported range"),
            });
        }
        previous_timestamp = Some(record.creation_time_ms);
    }
    Ok(history.iter().copied().collect())
}
#[cfg(test)]
fn decode_snapshot_records<T>(
    records: Vec<SnapshotNoritoBlob>,
    field: &str,
) -> Result<Vec<T>, json::Error>
where
    T: DecodeAll + Encode,
{
    records
        .into_iter()
        .enumerate()
        .map(|(index, record)| {
            let bytes =
                hex::decode(&record.encoded_hex).map_err(|err| json::Error::InvalidField {
                    field: field.to_owned(),
                    message: format!("record {index} hex decode failed: {err}"),
                })?;
            let mut cursor = bytes.as_slice();
            let decoded = T::decode_all(&mut cursor).map_err(|err| json::Error::InvalidField {
                field: field.to_owned(),
                message: format!("record {index} norito decode failed: {err}"),
            })?;
            #[cfg(test)]
            SNAPSHOT_NORITO_CANONICAL_PASSES.with(|passes| passes.set(passes.get() + 1));
            if decoded.encode() != bytes {
                return Err(json::Error::InvalidField {
                    field: field.to_owned(),
                    message: format!("record {index} is not canonical Norito"),
                });
            }
            Ok(decoded)
        })
        .collect()
}
#[cfg(test)]
fn validate_canonical_snapshot_record_order<T, K>(
    records: &[T],
    field: &str,
    key: impl Fn(&T) -> K,
) -> Result<(), json::Error>
where
    K: Ord,
{
    let mut previous = None;
    for (index, record) in records.iter().enumerate() {
        let current = key(record);
        if previous
            .as_ref()
            .is_some_and(|previous| previous >= &current)
        {
            return Err(json::Error::InvalidField {
                field: field.to_owned(),
                message: format!(
                    "record {index} is duplicated or not in canonical semantic key order"
                ),
            });
        }
        previous = Some(current);
    }
    Ok(())
}
/// Preserve the original decoder scope before adding a completed schema diagnostic.
fn take_required_scoped<T>(map: &mut SnapshotJsonMap<'_>, key: &str) -> Result<T, StateRestoreError>
where
    T: JsonDeserialize + JsonSerialize,
{
    map.remove(key)
        .ok_or_else(|| json::Error::missing_field(key))?
        .decode_with(iroha_world_tables::decode_canonical)
        .map_err(|error| {
            crate::execution_attempt::json_decode_attempt_error(error, |error| {
                json::Error::InvalidField {
                    field: key.to_owned(),
                    message: error.to_string(),
                }
            })
            .into()
        })
}

// The enclosing map still owns field order, omission and missing-field errors.
// Only ordinary model-backed tables use the concrete current/undo decoders.
fn take_required_table<T: iroha_world_tables::RestoreTable>(
    map: &mut SnapshotJsonMap<'_>,
    key: &str,
) -> Result<T, json::Error> {
    map.remove(key)
        .ok_or_else(|| json::Error::missing_field(key))?
        .decode_field_with(key, T::decode_table)
}

fn take_optional_table<T: iroha_world_tables::RestoreTable>(
    map: &mut SnapshotJsonMap<'_>,
    key: &str,
) -> Result<Option<T>, json::Error> {
    map.remove(key)
        .map(|value| value.decode_field_with(key, T::decode_table))
        .transpose()
}

fn take_required<T>(map: &mut SnapshotJsonMap<'_>, key: &str) -> Result<T, json::Error>
where
    T: JsonDeserialize + JsonSerialize,
{
    let value = map
        .remove(key)
        .ok_or_else(|| json::Error::missing_field(key))?;
    value.decode_canonical(key)
}
fn take_musubi_namespace_bindings(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Storage<MusubiNamespaceV1, MusubiNamespaceBindingV1>, json::Error> {
    let bindings: Storage<MusubiNamespaceV1, MusubiNamespaceBindingV1> =
        take_required_table(map, "musubi_namespace_bindings")?;
    for (namespace, binding) in bindings.view().iter() {
        if namespace != &binding.namespace {
            return Err(json::Error::InvalidField {
                field: "musubi_namespace_bindings".to_owned(),
                message: format!(
                    "binding key '{namespace}' does not match embedded namespace '{}'",
                    binding.namespace
                ),
            });
        }
        binding
            .validate()
            .map_err(|error| json::Error::InvalidField {
                field: "musubi_namespace_bindings".to_owned(),
                message: error.to_string(),
            })?;
    }
    Ok(bindings)
}
fn take_musubi_domain_ownership_generations(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Storage<DomainId, u64>, json::Error> {
    let generations: Storage<DomainId, u64> =
        take_required_table(map, "musubi_domain_ownership_generations")?;
    for (domain, generation) in generations.view().iter() {
        if *generation < 2 {
            return Err(json::Error::InvalidField {
                field: "musubi_domain_ownership_generations".to_owned(),
                message: format!(
                    "domain '{domain}' stores noncanonical generation {generation}; absent means generation 1 and persisted entries start at 2"
                ),
            });
        }
    }
    Ok(generations)
}
fn take_musubi_pin_outbox_high_waters(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Storage<AccountId, MusubiPinOutboxHighWaterV1>, json::Error> {
    let records: Storage<AccountId, MusubiPinOutboxHighWaterV1> =
        take_required_table(map, "musubi_pin_outbox_high_waters")?;
    for (authority, record) in records.view().iter() {
        record
            .validate()
            .map_err(|error| json::Error::InvalidField {
                field: "musubi_pin_outbox_high_waters".to_owned(),
                message: error.to_string(),
            })?;
        if authority != &record.pin_authority {
            return Err(json::Error::InvalidField {
                field: "musubi_pin_outbox_high_waters".to_owned(),
                message: "pin-outbox high-water key differs from its signer".to_owned(),
            });
        }
    }
    Ok(records)
}
fn take_musubi_registry_policy(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Cell<MusubiRegistryPolicyV1>, json::Error> {
    let policy: Cell<MusubiRegistryPolicyV1> = take_required(map, "musubi_registry_policy")?;
    policy
        .view()
        .get()
        .validate()
        .map_err(|error| json::Error::InvalidField {
            field: "musubi_registry_policy".to_owned(),
            message: error.to_string(),
        })?;
    Ok(policy)
}
fn take_musubi_resolver_index_revision(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Cell<MusubiResolverIndexRevisionV1>, json::Error> {
    let revision: Cell<MusubiResolverIndexRevisionV1> =
        take_required(map, "musubi_resolver_index_revision")?;
    if revision.view().get().get() == 0 {
        return Err(json::Error::InvalidField {
            field: "musubi_resolver_index_revision".to_owned(),
            message: "Musubi resolver-index revision must be non-zero".to_owned(),
        });
    }
    Ok(revision)
}
fn take_musubi_resolver_index_checkpoints(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Storage<MusubiResolverIndexRevisionV1, MusubiRegistrySnapshotV1>, json::Error> {
    take_required(map, "musubi_resolver_index_checkpoints")
}
fn take_musubi_replication_shortfall_releases(
    map: &mut SnapshotJsonMap<'_>,
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<Cell<u64, iroha_allocation::AllocationCharge>, StateRestoreError> {
    // Reserve every concrete outer allocation before decoding either scalar.
    // Refusal leaves the original encoded field available for exact retry.
    let initial = mv::cell::CellInitialization::<u64>::try_reserve(execution_budget)
        .map_err(super::scalar_cell_custody::admission_error)?;
    let field = map
        .remove("musubi_replication_shortfall_releases")
        .ok_or_else(|| json::Error::missing_field("musubi_replication_shortfall_releases"))?;
    let decoded = match field {
        SnapshotJsonField::Borrowed { raw } => super::scalar_cell_custody::decode_snapshot(raw),
        #[cfg(test)]
        SnapshotJsonField::Owned(json::Value::Object(mut fields)) => {
            // Owned fixture maps have no source ordering. Render just their
            // two exact values through the same production decoder.
            let revert = fields
                .remove("revert")
                .ok_or_else(|| json::Error::missing_field("revert"))?;
            let blocks = fields
                .remove("blocks")
                .ok_or_else(|| json::Error::missing_field("blocks"))?;
            if !fields.is_empty() {
                return Err(json::Error::Message("unexpected scalar snapshot field".into()).into());
            }
            super::scalar_cell_custody::decode_snapshot(&format!(
                "{{\"revert\":{},\"blocks\":{}}}",
                json::to_json(&revert)?,
                json::to_json(&blocks)?,
            ))
        }
        #[cfg(test)]
        SnapshotJsonField::Owned(_) => Err(json::Error::Message(
            "scalar snapshot must be an object".into(),
        )),
    };
    let (blocks, revert) = decoded.map_err(|error| json::Error::InvalidField {
        field: "musubi_replication_shortfall_releases".into(),
        message: error.to_string(),
    })?;
    Ok(initial.initialize(blocks, revert))
}
fn validate_provider_ingest_completion_authorities(
    provider_owners: &Storage<ProviderId, AccountId>,
    authorities: &Storage<ProviderId, ProviderIngestCompletionAuthorityV1>,
) -> Result<(), json::Error> {
    let owners = provider_owners.view();
    for (provider_id, authority) in authorities.view().iter() {
        if !authority.is_valid() || owners.get(provider_id) != Some(&authority.provider_owner) {
            return Err(json::Error::InvalidField {
                field: "provider_ingest_completion_authorities".to_owned(),
                message: format!(
                    "provider {} has a noncanonical or owner-mismatched completion authority",
                    hex::encode(provider_id.as_bytes())
                ),
            });
        }
    }
    Ok(())
}
fn validate_capacity_declarations(
    declarations: &Storage<ProviderId, CapacityDeclarationRecord>,
    provider_owners: &Storage<ProviderId, AccountId>,
) -> Result<(), json::Error> {
    let provider_owners = provider_owners.view();
    let owner_metadata_key: Name = "sorafs.owner_account_id"
        .parse()
        .expect("static capacity owner metadata key");
    for (provider_id, record) in declarations.view().iter() {
        let provider_label = hex::encode(provider_id.as_bytes());
        if record.provider_id != *provider_id {
            return Err(json::Error::InvalidField {
                field: "world.capacity_declarations".to_owned(),
                message: format!(
                    "capacity declaration key {provider_label} does not match its stored provider"
                ),
            });
        }
        crate::smartcontracts::isi::sorafs::validate_stored_capacity_declaration(
            record,
            &provider_label,
        )
        .map_err(|error| json::Error::InvalidField {
            field: "world.capacity_declarations".to_owned(),
            message: error.to_string(),
        })?;
        let provider_owner = provider_owners.get(provider_id).ok_or_else(|| {
            json::Error::InvalidField {
                field: "world.capacity_declarations".to_owned(),
                message: format!(
                    "capacity declaration {provider_label} has no governance-established provider owner"
                ),
            }
        })?;
        let owner_literal = record.metadata.get(&owner_metadata_key).ok_or_else(|| {
            json::Error::InvalidField {
                field: "world.capacity_declarations".to_owned(),
                message: format!(
                    "capacity declaration {provider_label} omits metadata `sorafs.owner_account_id`"
                ),
            }
        })?;
        let owner_literal: String = owner_literal.try_into_any().map_err(|error| {
            json::Error::InvalidField {
                field: "world.capacity_declarations".to_owned(),
                message: format!(
                    "capacity declaration {provider_label} owner metadata must be a canonical account string: {error}"
                ),
            }
        })?;
        if owner_literal != provider_owner.to_string() {
            return Err(json::Error::InvalidField {
                field: "world.capacity_declarations".to_owned(),
                message: format!(
                    "capacity declaration {provider_label} owner metadata does not exactly match its governance-established provider owner"
                ),
            });
        }
    }
    Ok(())
}
fn validate_replication_order_completion_anchors(
    world: &World,
    block_hashes: &(impl crate::state::BlockHashRead + ?Sized),
) -> Result<(), json::Error> {
    for (order_id, order) in world.replication_orders.view().iter() {
        let order_label = hex::encode(order_id.as_bytes());
        for completion in &order.provider_completions {
            let height = completion.finalized_anchor.height;
            let index = usize::try_from(height)
                .ok()
                .and_then(|height| height.checked_sub(1))
                .ok_or_else(|| json::Error::InvalidField {
                    field: "state.world.replication_orders".to_owned(),
                    message: format!(
                        "replication order {order_label} completion for provider {} has a finalized anchor height outside the committed block prefix",
                        hex::encode(completion.provider_id.as_bytes()),
                    ),
                })?;
            let Some(committed_hash) = block_hashes.hash_at(index) else {
                return Err(json::Error::InvalidField {
                    field: "state.world.replication_orders".to_owned(),
                    message: format!(
                        "replication order {order_label} completion for provider {} anchors unavailable committed height {height}",
                        hex::encode(completion.provider_id.as_bytes()),
                    ),
                });
            };
            if *committed_hash.as_ref() != completion.finalized_anchor.block_hash {
                return Err(json::Error::InvalidField {
                    field: "state.world.replication_orders".to_owned(),
                    message: format!(
                        "replication order {order_label} completion for provider {} finalized anchor hash does not match committed block height {height}",
                        hex::encode(completion.provider_id.as_bytes()),
                    ),
                });
            }
        }
    }
    Ok(())
}
fn validate_automatic_replication_capacity_state(
    indexed: bool,
    declarations: &Storage<ProviderId, CapacityDeclarationRecord>,
    provider_owners: &Storage<ProviderId, AccountId>,
    completion_authorities: &Storage<ProviderId, ProviderIngestCompletionAuthorityV1>,
    pin_manifests: &Storage<ManifestDigest, PinManifestRecord>,
    replication_orders: &Storage<ReplicationOrderId, ReplicationOrderRecord>,
) -> Result<(), json::Error> {
    let invalid = |message: String| json::Error::InvalidField {
        field: "world.replication_orders".to_owned(),
        message,
    };
    let declarations = declarations.view();
    let provider_owners = provider_owners.view();
    let completion_authorities = completion_authorities.view();
    let pin_manifests = pin_manifests.view();
    let mut allocations = BTreeMap::<(ProviderId, String), u64>::new();
    for (order_id, order) in replication_orders.view().iter() {
        let order_label = hex::encode(order_id.as_bytes());
        let pin = pin_manifests.get(&order.manifest_digest).ok_or_else(|| {
            invalid(format!(
                "replication order {order_label} references a missing pin manifest"
            ))
        })?;
        let recovery =
            crate::smartcontracts::isi::sorafs::reliability::recovery::payload(pin, order)
                .map_err(|error| invalid(error.to_string()))?;
        if !order_id.is_auto() && recovery.is_none() {
            continue;
        }
        if !indexed && recovery.is_some() {
            return Err(invalid(format!(
                "manual order {order_label} below its original replica requirement"
            )));
        }
        if !indexed && order.assignment_revision != 1 {
            return Err(invalid(format!(
                "unselected automatic reassignment for order {order_label}"
            )));
        }
        let payload = if let Some(payload) = recovery {
            payload
        } else {
            crate::smartcontracts::isi::sorafs::validate_stored_automatic_replication_order(
                pin,
                order,
                &order_label,
            )
            .map_err(|error| invalid(error.to_string()))?
        };
        if !matches!(pin.status, PinStatus::Approved(_))
            || !matches!(
                order.status,
                ReplicationOrderStatus::Pending | ReplicationOrderStatus::Completed(_)
            )
        {
            continue;
        }
        for assignment in &payload.assignments {
            let provider_id = ProviderId::new(assignment.provider_id);
            let provider_label = hex::encode(provider_id.as_bytes());
            let declaration = declarations.get(&provider_id).ok_or_else(|| {
                invalid(format!(
                    "automatic replication order {order_label} assigns provider {provider_label} without a retained capacity declaration"
                ))
            })?;
            let Some(profile_capacity) =
                crate::smartcontracts::isi::sorafs::automatic_replication_profile_capacity_gib(
                    declaration,
                    pin,
                    order.issued_epoch,
                    if indexed {
                        pin.policy.retention_epoch
                    } else {
                        order.deadline_epoch
                    },
                )
                .map_err(|error| invalid(error.to_string()))?
            else {
                return Err(invalid(format!(
                    "automatic replication order {order_label} assigns provider {provider_label} without exact profile, storage-class, and deadline capacity"
                )));
            };
            let provider_owner = provider_owners.get(&provider_id).ok_or_else(|| {
                invalid(format!(
                    "automatic replication order {order_label} assigns provider {provider_label} without a governed owner"
                ))
            })?;
            // A retained completion is immutable self-contained evidence and remains valid across
            // a later governed owner rotation. Only an assignment that still needs completion
            // depends on the current owner-bound authority.
            if order.provider_completion(provider_id).is_none()
                && !completion_authorities
                    .get(&provider_id)
                    .is_some_and(|authority| {
                        authority.is_valid() && &authority.provider_owner == provider_owner
                    })
            {
                return Err(invalid(format!(
                    "pending automatic replication order {order_label} assigns provider {provider_label} without a valid owner-bound completion authority"
                )));
            }
            let allocated = allocations
                .entry((provider_id, payload.chunking_profile.clone()))
                .or_default();
            let debit = if indexed {
                pin.content_length
            } else {
                assignment.slice_gib
            };
            *allocated = allocated.checked_add(debit).ok_or_else(|| {
                invalid(format!(
                    "automatic replication allocation overflowed for provider {provider_label}"
                ))
            })?;
            let unit = if indexed { "bytes" } else { "GiB" };
            let limit = u128::from(profile_capacity) * if indexed { 1_u128 << 30 } else { 1 };
            if u128::from(*allocated) > limit {
                return Err(invalid(format!(
                    "automatic replication allocations oversubscribe provider {provider_label} profile `{}`: allocated {} {unit}, committed {profile_capacity} GiB",
                    payload.chunking_profile, *allocated
                )));
            }
        }
    }
    Ok(())
}
pub(super) fn validate_ram_lfe_program_policies(
    policies: &Storage<RamLfeProgramId, RamLfeProgramPolicy>,
    chain_id: Option<&ChainId>,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<json::Error>> {
    for (program_id, policy) in policies.view().iter() {
        if program_id != &policy.program_id {
            return Err(json::Error::InvalidField {
                field: format!("world.ram_lfe_program_policies.{program_id}"),
                message: format!(
                    "RAM-LFE program policy key {program_id} does not match embedded program id {}",
                    policy.program_id
                ),
            }
            .into());
        }
        use crate::smartcontracts::isi::ram_lfe;
        match chain_id {
            Some(id) => ram_lfe::validate_program_policy_for_chain(policy, id),
            None => ram_lfe::validate_program_policy(policy).map_err(Into::into),
        }
        .map_err(|error| {
            error.map_rejection(|err| json::Error::InvalidField {
                field: format!("world.ram_lfe_program_policies.{program_id}"),
                message: err.to_string(),
            })
        })?;
    }
    Ok(())
}

fn take_ram_lfe_program_policies(
    map: &mut SnapshotJsonMap<'_>,
) -> Result<Storage<RamLfeProgramId, RamLfeProgramPolicy>, json::Error> {
    take_required_table(map, "ram_lfe_program_policies")
}
fn take_parameters_cell(
    map: &mut SnapshotJsonMap<'_>,
    key: &str,
    execution_budget: &iroha_allocation::AllocationBudget,
) -> Result<Cell<RetainedStateParameters, iroha_allocation::AllocationCharge>, StateRestoreError> {
    let source = map
        .remove(key)
        .ok_or_else(|| json::Error::missing_field(key))?;
    let result = match source {
        SnapshotJsonField::Borrowed { raw } => parameter_cell::restore(raw, execution_budget),
        #[cfg(test)]
        SnapshotJsonField::Owned(value) => {
            // Authored test Value has no authenticated original byte order. Its
            // rendering belongs to fixture construction, never production ingress.
            let authored = json::to_json(&value)?;
            parameter_cell::restore_authored_fixture(&authored, execution_budget)
        }
    };
    result.map_err(|error| {
        use crate::pipeline_gas_policy::{ParameterIngressAttemptError, ParameterIngressError};
        use parameter_cell::ParameterCellRestoreError;
        let invalid = |reason: String| {
            StateRestoreError::Serialization(json::Error::InvalidField {
                field: key.to_owned(),
                message: reason,
            })
        };
        match error {
            ParameterCellRestoreError::Ingress(ParameterIngressAttemptError::Codec(original)) => {
                match original.into_local_refusal() {
                    Ok(refusal) => StateRestoreError::ExecutionDeferred(refusal.into()),
                    Err(invalid_source) => invalid(invalid_source.to_string()),
                }
            }
            ParameterCellRestoreError::Ingress(ParameterIngressAttemptError::Original(
                error @ (ParameterIngressError::Pipeline(_)
                | ParameterIngressError::Fraud(_)
                | ParameterIngressError::Zk(_)
                | ParameterIngressError::Staking(_)),
            )) => invalid(error.to_string()),
            original => StateRestoreError::Parameters(original),
        }
    })
}
fn take_topology_cell(
    map: &mut SnapshotJsonMap<'_>,
    key: &str,
) -> Result<Cell<Vec<PeerId>>, json::Error> {
    let value = map
        .remove(key)
        .ok_or_else(|| json::Error::missing_field(key))?;
    match value {
        SnapshotJsonField::Borrowed { raw } if raw.as_bytes().first() == Some(&b'[') => {
            SnapshotJsonField::Borrowed { raw }
                .decode_canonical(key)
                .map(Cell::new)
        }
        #[cfg(test)]
        SnapshotJsonField::Owned(json::Value::Array(values)) => {
            SnapshotJsonField::Owned(json::Value::Array(values))
                .decode_canonical(key)
                .map(Cell::new)
        }
        other => other.decode_canonical(key),
    }
}
fn reject_legacy_musubi_state(
    smart_contract_state: &Storage<StatePath, Vec<u8>>,
) -> Result<(), json::Error> {
    let legacy = smart_contract_state.view().iter().find_map(|(key, _)| {
        let key = key.as_ref();
        is_legacy_musubi_state_path(key).then_some(key.to_owned())
    });
    if let Some(key) = legacy {
        return Err(json::Error::InvalidField {
            field: "smart_contract_state".to_owned(),
            message: format!(
                "legacy pre-release Musubi state `{key}` is unsupported; reset registry state"
            ),
        });
    }
    Ok(())
}
fn is_legacy_musubi_state_path(path: &str) -> bool {
    path == "musubi"
        || path.starts_with("musubi_")
        || path.starts_with("musubi/")
        || path.starts_with("musubi.")
        || path.starts_with("musubi:")
}
#[allow(clippy::too_many_lines)]
pub fn validate_musubi_location_reverse_indices(
    archives: &Storage<ArchiveId, MusubiArchiveRecordV1>,
    locations: &Storage<MusubiArchiveLocationKeyV1, MusubiArchiveLocationV1>,
    pin_manifests: &Storage<ManifestDigest, PinManifestRecord>,
    replication_orders: &Storage<ReplicationOrderId, ReplicationOrderRecord>,
    by_pin: &Storage<ManifestDigest, MusubiPinLocationReferenceV1>,
    by_order: &Storage<ReplicationOrderId, MusubiReplicationOrderLocationReferenceV1>,
    by_provider: &Storage<MusubiProviderLocationKeyV1, ()>,
) -> Result<(), json::Error> {
    let invalid = |message: String| json::Error::InvalidField {
        field: "world.musubi_location_reverse_indices".to_owned(),
        message,
    };
    let archives = archives.view();
    let locations = locations.view();
    let pin_manifests = pin_manifests.view();
    let replication_orders = replication_orders.view();
    let by_pin = by_pin.view();
    let by_order = by_order.view();
    let by_provider = by_provider.view();
    for (order, record) in replication_orders.iter() {
        let pin = pin_manifests
            .get(&record.manifest_digest)
            .ok_or_else(|| invalid("replication order targets a missing pin manifest".into()))?;
        let order_label = hex::encode(order.as_bytes());
        let approved_epoch =
            crate::smartcontracts::isi::sorafs::validate_stored_pin_approval_history(
                pin,
                &hex::encode(pin.digest.as_bytes()),
            )
            .map_err(|error| invalid(error.to_string()))?
            .ok_or_else(|| {
                invalid(format!(
                    "replication order {order_label} targets a pin that was never approved"
                ))
            })?;
        if record.issued_epoch < approved_epoch {
            return Err(invalid(format!(
                "replication order {order_label} predates its target pin approval epoch {approved_epoch}"
            )));
        }
        if let PinStatus::Retired(retired_epoch) = pin.status
            && (record.issued_epoch > retired_epoch
                || matches!(record.status, ReplicationOrderStatus::Pending)
                || matches!(record.status, ReplicationOrderStatus::Completed(epoch) | ReplicationOrderStatus::Expired(epoch) if epoch > retired_epoch)
                || order.is_auto()
                    && matches!(record.status, ReplicationOrderStatus::Completed(_))
                    && retired_epoch < pin.policy.retention_epoch)
        {
            return Err(invalid(format!(
                "replication order {order_label} lifecycle falls outside its target pin retirement epoch {retired_epoch}"
            )));
        }
        let canonical_order = if order.is_auto() {
            crate::smartcontracts::isi::sorafs::validate_stored_automatic_replication_order(
                pin,
                record,
                &order_label,
            )
        } else {
            crate::smartcontracts::isi::sorafs::validate_stored_replication_order(
                record,
                &order_label,
            )
        }
        .map_err(|error| invalid(error.to_string()))?;
        if record.order_id != *order
            || pin.digest != record.manifest_digest
            || pin.root_cid != record.manifest_root_cid
            || canonical_order.chunking_profile != pin.chunker.to_handle()
            || (canonical_order.target_replicas < pin.policy.min_replicas
                && canonical_order.recovery_ticket().is_none())
            || record.deadline_epoch >= pin.policy.retention_epoch
        {
            return Err(invalid(
                "replication order does not match its immutable pin commitment or retention policy"
                    .into(),
            ));
        }
        if let ReplicationOrderStatus::Cancelled(cancelled_epoch) = record.status
            && !matches!(pin.status, PinStatus::Retired(retired_epoch) if retired_epoch == cancelled_epoch)
        {
            return Err(invalid(
                "cancelled replication order must exactly match its target pin retirement epoch"
                    .into(),
            ));
        }
        let reference = by_order.get(order);
        match (record.musubi_archive, reference) {
            (None, None) => {}
            (Some(archive_id), Some(reference))
                if reference.binding.replication_order == *order
                    && reference.binding.archive_id == archive_id => {}
            (Some(_), None) => {
                return Err(invalid(
                    "Musubi-purpose replication order is missing its archive binding".into(),
                ));
            }
            (None, Some(_)) => {
                return Err(invalid(
                    "generic replication order cannot carry a Musubi archive binding".into(),
                ));
            }
            (Some(_), Some(_)) => {
                return Err(invalid(
                    "replication-order Musubi purpose does not match its archive binding".into(),
                ));
            }
        }
    }
    for (digest, reference) in by_pin.iter() {
        reference
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
        if digest != &reference.pin_manifest {
            return Err(invalid(
                "pin reverse-index key does not match its duplicated manifest digest".into(),
            ));
        }
        let target = locations
            .get(&reference.location)
            .ok_or_else(|| invalid("pin reverse reference targets a missing location".into()))?;
        if reference.active
            && (target.state == MusubiArchiveLocationStateV1::Retired
                || target.pin_manifest != *digest)
        {
            return Err(invalid(
                "active pin reverse reference does not match its current location".into(),
            ));
        }
    }
    for (order, reference) in by_order.iter() {
        reference
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
        if order != &reference.binding.replication_order {
            return Err(invalid(
                "order reverse-index key does not match its duplicated order identity".into(),
            ));
        }
        let archive = archives
            .get(&reference.binding.archive_id)
            .ok_or_else(|| invalid("order binding targets a missing Musubi archive".into()))?;
        archive
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
        if archive.archive_id != reference.binding.archive_id
            || archive.commitment != reference.binding.commitment
        {
            return Err(invalid(
                "order binding does not match the authoritative archive commitment".into(),
            ));
        }
        let order_record = replication_orders
            .get(order)
            .ok_or_else(|| invalid("order binding targets a missing replication order".into()))?;
        if order_record.order_id != *order
            || order_record.musubi_archive != Some(reference.binding.archive_id)
            || order_record.manifest_root_cid != archive.commitment.root_cid
        {
            return Err(invalid(
                "order binding does not match its authoritative replication order".into(),
            ));
        }
        let canonical_order =
            crate::smartcontracts::isi::sorafs::validate_stored_replication_order(
                order_record,
                &hex::encode(order.as_bytes()),
            )
            .map_err(|error| invalid(error.to_string()))?;
        let pin = pin_manifests
            .get(&order_record.manifest_digest)
            .ok_or_else(|| {
                invalid("order binding replication order targets a missing pin manifest".into())
            })?;
        if pin.digest != order_record.manifest_digest
            || pin.root_cid != archive.commitment.root_cid
            || pin.chunker != archive.commitment.chunker
            || pin.chunk_digest_sha3_256 != *archive.commitment.chunk_plan_digest.as_bytes()
            || pin.por_root != *archive.commitment.por_root.as_bytes()
            || pin.content_length != archive.commitment.content_length
            || canonical_order.chunking_profile != pin.chunker.to_handle()
            || canonical_order.target_replicas
                < iroha_data_model::musubi::MUSUBI_MIN_HEALTHY_REPLICAS_V1
            || canonical_order.target_replicas < pin.policy.min_replicas
            || pin.policy.min_replicas < iroha_data_model::musubi::MUSUBI_MIN_HEALTHY_REPLICAS_V1
            || order_record.deadline_epoch >= pin.policy.retention_epoch
        {
            return Err(invalid(
                "order binding does not match its immutable pin commitment or retention policy"
                    .into(),
            ));
        }
        let mut completed_providers = order_record
            .provider_completions
            .iter()
            .map(|completion| completion.provider_id)
            .collect::<Vec<_>>();
        completed_providers.sort();
        match &reference.lifecycle {
            MusubiReplicationOrderLocationLifecycleV1::PreLocation => {}
            MusubiReplicationOrderLocationLifecycleV1::Active(location) => {
                let target = locations.get(location).ok_or_else(|| {
                    invalid("active order binding targets a missing location".into())
                })?;
                if !matches!(
                    target.state,
                    MusubiArchiveLocationStateV1::Healthy | MusubiArchiveLocationStateV1::Degraded
                ) || target.archive_id != archive.archive_id
                    || target.replication_order != *order
                    || !matches!(
                        order_record.status,
                        iroha_data_model::sorafs::pin_registry::ReplicationOrderStatus::Completed(
                            _
                        )
                    )
                    || completed_providers != target.providers
                {
                    return Err(invalid(
                        "active order binding does not match its completed provider location"
                            .into(),
                    ));
                }
            }
            MusubiReplicationOrderLocationLifecycleV1::Retired(retired) => {
                let target = locations.get(&retired.location).ok_or_else(|| {
                    invalid("retired order binding targets a missing location".into())
                })?;
                if target.archive_id != archive.archive_id
                    || !matches!(
                        order_record.status,
                        iroha_data_model::sorafs::pin_registry::ReplicationOrderStatus::Completed(
                            _
                        )
                    )
                    || completed_providers != retired.providers
                    || target.state != MusubiArchiveLocationStateV1::Retired
                        && target.replication_order == *order
                    || target.replication_order == *order && target.providers != retired.providers
                {
                    return Err(invalid(
                        "retired order binding does not match its completed historical location"
                            .into(),
                    ));
                }
            }
        }
    }
    for (key, ()) in by_provider.iter() {
        key.validate().map_err(|error| invalid(error.to_string()))?;
        let location = locations.get(&key.location).ok_or_else(|| {
            invalid("provider reverse reference targets a missing location".into())
        })?;
        if location.state == MusubiArchiveLocationStateV1::Retired
            || location.providers.binary_search(&key.provider_id).is_err()
        {
            return Err(invalid(
                "provider reverse reference does not match its current location".into(),
            ));
        }
    }
    for (key, location) in locations.iter() {
        location
            .validate()
            .map_err(|error| invalid(error.to_string()))?;
        if key != &location.key() {
            return Err(invalid(
                "archive-location key does not match the stored record".into(),
            ));
        }
        if location.state == MusubiArchiveLocationStateV1::Retired {
            if !by_pin
                .get(&location.pin_manifest)
                .is_some_and(|reference| !reference.active && reference.location == *key)
                || by_order
                    .get(&location.replication_order)
                    .is_none_or(|reference| reference.retired_location() != Some(*key))
            {
                return Err(invalid(
                    "retired archive location is missing an immutable reuse tombstone".into(),
                ));
            }
            continue;
        }
        if !by_pin
            .get(&location.pin_manifest)
            .is_some_and(|reference| reference.active && reference.location == *key)
            || by_order
                .get(&location.replication_order)
                .is_none_or(|reference| reference.active_location() != Some(*key))
            || location.providers.iter().any(|provider| {
                by_provider
                    .get(&MusubiProviderLocationKeyV1::new(*provider, *key))
                    .is_none()
            })
        {
            return Err(invalid(
                "current archive location is missing an exact reverse-index entry".into(),
            ));
        }
    }
    for (manifest_digest, pin) in pin_manifests.iter() {
        if manifest_digest != &pin.digest {
            return Err(invalid(
                "pin-manifest key does not match its embedded manifest digest".into(),
            ));
        }
        let approval_epoch =
            crate::smartcontracts::isi::sorafs::validate_stored_pin_approval_history(
                pin,
                &hex::encode(manifest_digest.as_bytes()),
            )
            .map_err(|error| invalid(error.to_string()))?;
        let expected_order_id =
            iroha_data_model::sorafs::pin_registry::derive_sorafs_auto_replication_order_id_v1(
                &pin.digest,
            );
        if approval_epoch.is_none() {
            if replication_orders.get(&expected_order_id).is_some() {
                return Err(invalid(format!(
                    "never-approved pin manifest {} has an automatic replication order {}",
                    hex::encode(manifest_digest.as_bytes()),
                    hex::encode(expected_order_id.as_bytes()),
                )));
            }
            continue;
        }
        let record = replication_orders.get(&expected_order_id).ok_or_else(|| {
            invalid(format!(
                "approved pin history for manifest {} is missing its mandatory automatic replication order {}",
                hex::encode(manifest_digest.as_bytes()),
                hex::encode(expected_order_id.as_bytes()),
            ))
        })?;
        crate::smartcontracts::isi::sorafs::validate_stored_automatic_replication_order(
            pin,
            record,
            &hex::encode(expected_order_id.as_bytes()),
        )
        .map_err(|error| invalid(error.to_string()))?;
    }
    Ok(())
}
fn invalid_musubi_state(field: &str, message: impl Into<String>) -> json::Error {
    json::Error::InvalidField {
        field: format!("world.{field}"),
        message: message.into(),
    }
}
fn validate_musubi_resolver_checkpoint_structure(
    checkpoints: &Storage<MusubiResolverIndexRevisionV1, MusubiRegistrySnapshotV1>,
    current_revision: u64,
) -> Result<(), json::Error> {
    let checkpoints = checkpoints.view();
    let mut previous_height = None;
    let mut latest_revision = None;
    for (revision, checkpoint) in checkpoints.iter() {
        checkpoint.validate().map_err(|error| {
            invalid_musubi_state("musubi_resolver_index_checkpoints", error.to_string())
        })?;
        if revision.get() != checkpoint.index_revision {
            return Err(invalid_musubi_state(
                "musubi_resolver_index_checkpoints",
                "resolver checkpoint key does not match its embedded revision",
            ));
        }
        if previous_height.is_none() && checkpoint.finalized_height != 1 {
            return Err(invalid_musubi_state(
                "musubi_resolver_index_checkpoints",
                "resolver checkpoint history must begin at genesis",
            ));
        }
        if previous_height.is_some_and(|height| height >= checkpoint.finalized_height) {
            return Err(invalid_musubi_state(
                "musubi_resolver_index_checkpoints",
                "resolver checkpoint activation heights must increase strictly",
            ));
        }
        previous_height = Some(checkpoint.finalized_height);
        latest_revision = Some(revision.get());
    }
    if latest_revision.is_some_and(|revision| revision != current_revision) {
        return Err(invalid_musubi_state(
            "musubi_resolver_index_checkpoints",
            "latest resolver checkpoint does not match the current resolver-index revision",
        ));
    }
    Ok(())
}
fn validate_musubi_resolver_checkpoint_anchors(
    world: &World,
    block_hashes: &(impl crate::state::BlockHashRead + ?Sized),
) -> Result<(), json::Error> {
    let current_revision = world.musubi_resolver_index_revision.view().get().get();
    validate_musubi_resolver_checkpoint_structure(
        &world.musubi_resolver_index_checkpoints,
        current_revision,
    )?;
    let checkpoints = world.musubi_resolver_index_checkpoints.view();
    let history_is_empty = checkpoints.is_empty();
    if block_hashes.hash_count() == 0 {
        if !history_is_empty {
            return Err(invalid_musubi_state(
                "musubi_resolver_index_checkpoints",
                "pregenesis state cannot contain resolver checkpoints",
            ));
        }
        return Ok(());
    }
    if history_is_empty {
        return Err(invalid_musubi_state(
            "musubi_resolver_index_checkpoints",
            "committed state must retain the genesis resolver checkpoint",
        ));
    }
    for (_, checkpoint) in checkpoints.iter() {
        let index = checkpoint
            .finalized_height
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok());
        let canonical_hash = index
            .and_then(|index| block_hashes.hash_at(index))
            .map(|hash| *hash.as_ref());
        if canonical_hash != Some(checkpoint.finalized_block_hash) {
            return Err(invalid_musubi_state(
                "musubi_resolver_index_checkpoints",
                "resolver checkpoint is not anchored to its canonical finalized block",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
include!("deserialize_transaction_history_tests.rs");

#[cfg(test)]
mod evidence_record_restore_adapter_tests {
    use super::*;
    use crate::snapshot::TryReadError;
    use crate::state::EvidencePreparationError;
    use crate::sumeragi::evidence::record::{EvidenceRecordRestoreError, EvidenceStorage};
    use iroha_allocation::{AllocationBudget, AllocationRefusal};

    #[test]
    fn borrowed_evidence_canonical_refusal_allocates_no_diagnostic_buffers() {
        let budget = AllocationBudget::new(1 << 20);
        let mut restored = None;
        let admitted_allocations = crate::test_allocations::allocations_during(|| {
            restored = Some(
                SnapshotJsonField::Borrowed {
                    raw: r#"{"revert":{},"blocks":{}}"#,
                }
                .decode_evidence(&budget),
            );
        });
        drop(
            restored
                .unwrap()
                .expect("canonical evidence table restores"),
        );
        assert_eq!(budget.reserved_bytes(), 0);
        let mut refused = None;
        let refused_allocations = crate::test_allocations::allocations_during(|| {
            refused = Some(
                SnapshotJsonField::Borrowed {
                    raw: r#"{"blocks":{},"revert":{}}"#,
                }
                .decode_evidence(&budget),
            );
        });
        assert!(matches!(
            refused.unwrap(),
            Err(StateRestoreError::Serialization(json::Error::WithPos {
                msg: "consensus_evidence snapshot field is not canonically encoded",
                byte: 0,
                line: 1,
                col: 1,
            }))
        ));
        assert_eq!(
            refused_allocations, admitted_allocations,
            "canonical refusal adds no unadmitted diagnostic allocations"
        );
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn evidence_snapshot_requires_canonical_borrowed_bytes_but_restores_owned_projection() {
        let source = AllocationBudget::new(1 << 20);
        let storage = EvidenceStorage::try_new_admitted(source).unwrap();
        let canonical = json::to_json(&storage).unwrap();
        let projection = json::to_value(&storage).unwrap();
        let reordered = json::to_json(&projection).unwrap();
        assert_ne!(
            canonical, reordered,
            "the DOM has discarded declaration order"
        );
        let budget = AllocationBudget::new(1 << 20);
        let restored = SnapshotJsonField::Borrowed { raw: &canonical }
            .decode_evidence(&budget)
            .expect("canonical native snapshot bytes restore");
        assert_eq!(json::to_json(&restored).unwrap(), canonical);
        assert!(restored.allocation_budget().same_pool(&budget));
        drop(restored);
        assert_eq!(budget.reserved_bytes(), 0);
        let rejected = SnapshotJsonField::Borrowed { raw: &reordered }
            .decode_evidence(&budget)
            .err()
            .expect("reordered native snapshot bytes must remain rejected");
        assert!(matches!(
            rejected,
            StateRestoreError::Serialization(json::Error::WithPos {
                msg: "consensus_evidence snapshot field is not canonically encoded",
                byte: 0,
                line: 1,
                col: 1,
            })
        ));
        let restored = SnapshotJsonField::Owned(projection)
            .decode_evidence(&budget)
            .expect("test DOM projection restores through the same admitted record reader");
        assert_eq!(json::to_json(&restored).unwrap(), canonical);
        let mut invalid = json::to_value(&storage).unwrap();
        let json::Value::Object(ref mut fields) = invalid else {
            panic!("native storage is an object");
        };
        fields.insert("retired_field".into(), json::Value::Null);
        assert!(
            SnapshotJsonField::Owned(invalid)
                .decode_evidence(&budget)
                .is_err(),
            "owned fixture projection still rejects unknown storage fields"
        );
        drop(restored);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    fn partial_original_record() -> String {
        let key =
            json::to_json(&iroha_crypto::Hash::new(b"original partial restore claim")).unwrap();
        // The original discriminator control is admitted before inspecting record keys.
        // This malformed record needs no fabricated certificate or retired proof envelope;
        // its short unknown key fits the 64 bytes left after admitting both map writers.
        format!("{{\"revert\":{{}},\"blocks\":{{{key}:{{\"late\":null}}}}}}")
    }

    fn evidence_table_backing() -> usize {
        EvidenceStorage::initial_allocation_demand()
            .unwrap()
            .bytes()
            + EvidenceStorage::writer_start_allocation_demand()
                .unwrap()
                .bytes()
    }

    #[test]
    fn borrowed_evidence_restore_adapter_preserves_original_capacity_before_late_syntax() {
        let source = partial_original_record();
        let budget = AllocationBudget::new(evidence_table_backing() + 64);
        let occupied = budget.try_reserve_bytes(budget.limit_bytes()).unwrap();
        let expected = budget
            .try_reserve_bytes(
                EvidenceStorage::initial_allocation_demand()
                    .unwrap()
                    .bytes(),
            )
            .unwrap_err();
        assert!(matches!(&expected, AllocationRefusal::Capacity { .. }));
        let Err(error) = SnapshotJsonField::Borrowed { raw: &source }.decode_evidence(&budget)
        else {
            panic!("the actual snapshot adapter must preserve original physical refusal");
        };
        let error = TryReadError::from(error);
        assert!(error.halts_restore());
        let TryReadError::StateEvidence(EvidenceRecordRestoreError::Storage(
            mv::storage::AdmittedStorageError::Allocation(actual),
        )) = error
        else {
            panic!("actual adapter must not erase original Capacity into snapshot syntax");
        };
        assert_eq!(actual, expected);
        assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
        drop(occupied);

        // Admit both trees and their original writer shells but no record decoder.
        let held = budget.try_reserve_bytes(64).unwrap();
        let refused = SnapshotJsonField::Borrowed { raw: &source }
            .decode_evidence(&budget)
            .err()
            .expect("the record needs capacity in the same pool");
        let TryReadError::StateEvidence(EvidenceRecordRestoreError::Preparation(
            EvidencePreparationError::Admission(AllocationRefusal::Capacity {
                requested_bytes,
                limit_bytes,
                reserved_bytes,
                ..
            }),
        )) = TryReadError::from(refused)
        else {
            panic!("the decoder refusal must survive unwinding the original maps");
        };
        assert_eq!(
            requested_bytes,
            norito::core::DecodeBudgetContext::allocation_layout().size()
        );
        assert_eq!(reserved_bytes, limit_bytes);
        assert_eq!(budget.reserved_bytes(), 64);
        drop(held);
        let Err(error) = SnapshotJsonField::Borrowed { raw: &source }.decode_evidence(&budget)
        else {
            panic!("after original credit returns the later canonical syntax error is reached");
        };
        assert!(matches!(
            error,
            StateRestoreError::Serialization(json::Error::WithPos {
                msg: "unknown evidence JSON field",
                byte: 0,
                line: 1,
                col: 1,
            })
        ));
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn borrowed_evidence_restore_adapter_preserves_actual_active_logical_refusal() {
        let source = partial_original_record();
        let budget = AllocationBudget::new(evidence_table_backing() + 64);
        let limits = norito::core::DecodeLimits::new(1024, 1024, 1024, 0, 32);
        let Err(error) = norito::core::with_decode_limits_scope(limits, || {
            SnapshotJsonField::Borrowed { raw: &source }.decode_evidence(&budget)
        }) else {
            panic!("active original logical scope must refuse through the real adapter");
        };
        let TryReadError::StateEvidence(EvidenceRecordRestoreError::Logical(original)) =
            TryReadError::from(error)
        else {
            panic!("actual logical origin must not become generic snapshot syntax");
        };
        assert!(original.is_decode_resource_limit());
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

impl From<sccp_forgery_custody::ForgeryStorageError> for StateRestoreError {
    fn from(error: sccp_forgery_custody::ForgeryStorageError) -> Self {
        Self::Admission(StateAdmissionError::Storage(
            StateStorageAdmissionError::SccpForgery(error),
        ))
    }
}

#[cfg(test)]
#[path = "deserialize_snapshot_map_tests.rs"]
mod snapshot_map_tests;

#[cfg(test)]
mod node_history_tests {
    use super::*;
    use crate::state::native_execution_tip::taira_fixture::AdoptedTairaStore;

    /// A node takes the end of the archive from the pins of its own store, not from State.
    #[test]
    fn the_end_of_the_archive_comes_from_the_installed_pins() {
        let store = AdoptedTairaStore::new(2, 1);
        assert_eq!(
            NodeHistory.last_archived(store.kura()),
            Some(store.last_archived())
        );
        let ordinary = Kura::blank_kura_for_testing();
        assert_eq!(NodeHistory.last_archived(&ordinary), None);
    }
}

#[cfg(test)]
mod keyed_snapshot_tests {
    use super::*;

    #[test]
    fn the_decoded_selection_chooses_the_certified_root_a_snapshot_must_reproduce() {
        for keyed in [false, true] {
            let mut world = World::new();
            if keyed {
                crate::runtime::keyed_state::install_for_test(&mut world);
            }
            let raw = norito::json::to_json(&world.runtime_selection).unwrap();
            let text = format!(r#"{{"runtime_selection":{raw}}}"#);
            let mut map = SnapshotJsonMap::parse_world_fixture(&text).unwrap();
            assert_eq!(map.omit_uninstalled_world_members().unwrap(), keyed);
        }
    }
}
