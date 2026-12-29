//! Built-in handling for multisig instructions without requiring an executor upgrade.

use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
    sync::LazyLock,
};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    ValidationFail,
    account::{AccountId, MultisigMember, MultisigPolicy},
    isi::{
        AddSignatory, InstructionBox, RemoveSignatory, SetAccountQuorum,
        error::{InstructionExecutionError, InvalidParameterError},
    },
    metadata::Metadata,
    name::Name,
    prelude::{Grant, Json, Level, Log, Register, Revoke},
    query::error::{FindError, QueryExecutionFail},
    role::{Role, RoleId},
    state_path::StatePath,
};
use iroha_executor_data_model::isi::multisig::{
    DEFAULT_MULTISIG_TTL_MS, MultisigAccountState, MultisigApprovalOutcomeStatusV1,
    MultisigApprovalOutcomeV1, MultisigApprove, MultisigCancel, MultisigInstructionBox,
    MultisigProposalState, MultisigProposalTerminalExecutionStateV1, MultisigProposalTerminalState,
    MultisigProposalTerminalStatus, MultisigProposalValue, MultisigPropose, MultisigRegister,
    MultisigSpec,
};
use mv::storage::StorageReadOnly;

use crate::{
    smartcontracts::Execute,
    smartcontracts::isi::domain::isi::ensure_controller_capabilities,
    state::{
        StateTransaction, WorldReadOnly, public_lane_reward_record_matches_key,
        public_lane_stake_share_matches_key, public_lane_validator_record_matches_key,
    },
};

const DELIMITER: char = '/';
const MULTISIG: &str = "multisig";
const MULTISIG_ACCOUNT_STATE: &str = "account";
const MULTISIG_PROPOSAL_STATE: &str = "proposal";
const MULTISIG_PROPOSAL_TERMINAL_STATE: &str = "proposal-terminal";
const MULTISIG_PROPOSAL_TERMINAL_EXECUTION_STATE: &str = "proposal-terminal-execution";
const MULTISIG_APPROVAL_OUTCOME_STATE: &str = "approval-outcome";
const MULTISIG_SIGNATORY_INDEX_STATE: &str = "signatory";
const MULTISIG_SIGNATORY: &str = "MULTISIG_SIGNATORY";
const DOMAINLESS_NAMESPACE: &str = "domainless";
const MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH: usize = 64;
type MultisigDeferredExecutionId = (AccountId, HashOf<Vec<InstructionBox>>);
static MULTISIG_CREATED_VIA_KEY: LazyLock<Name> = LazyLock::new(|| {
    "iroha:created_via"
        .parse()
        .expect("multisig created_via metadata key must be valid")
});
static MULTISIG_HOME_DOMAIN_KEY: LazyLock<Name> = LazyLock::new(|| {
    "iroha:multisig_home_domain"
        .parse()
        .expect("multisig home-domain metadata key must be valid")
});
static MULTISIG_PROPOSAL_METADATA_PREFIX: LazyLock<String> =
    LazyLock::new(|| format!("{MULTISIG}{DELIMITER}proposals{DELIMITER}"));

/// Execute a multisig instruction directly in the initial executor.
///
/// # Errors
///
/// Propagates [`ValidationFail`] when validation or execution of the instruction fails.
pub fn execute_multisig_instruction(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: MultisigInstructionBox,
) -> Result<(), ValidationFail> {
    match instruction {
        MultisigInstructionBox::Register(instruction) => {
            execute_register(state_transaction, authority, instruction)
        }
        MultisigInstructionBox::Propose(instruction) => {
            execute_propose(state_transaction, authority, &instruction)
        }
        MultisigInstructionBox::Approve(instruction) => {
            execute_approve(state_transaction, authority, &instruction)
        }
        MultisigInstructionBox::Cancel(instruction) => {
            execute_cancel(state_transaction, authority, &instruction)
        }
    }
}

/// Return the concrete instructions a live multisig approval can execute.
///
/// This read-only projection is used by non-bypassable deferred-execution admission. Missing,
/// expired, terminal, or malformed proposals cannot execute instructions and therefore resolve to
/// `None`.
pub(crate) fn live_proposal_instructions_for_approval(
    state_transaction: &StateTransaction<'_, '_>,
    approve: &MultisigApprove,
) -> Option<(AccountId, Vec<InstructionBox>)> {
    let proposal = proposal_state(
        state_transaction,
        &approve.account,
        &approve.instructions_hash,
    )
    .ok()?;
    if now_ms(state_transaction) >= proposal.expires_at_ms || proposal.is_relayed == Some(true) {
        return None;
    }
    Some((proposal.multisig_account_id, proposal.instructions))
}

pub(crate) fn is_reserved_multisig_metadata_key(key: &Name) -> bool {
    let literal = key.as_ref();
    literal == spec_key().as_ref()
        || literal == home_domain_key().as_ref()
        || literal.starts_with(MULTISIG_PROPOSAL_METADATA_PREFIX.as_str())
}

impl Execute for AddSignatory {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let AddSignatory {
            account: input_account,
            signatory,
        } = self;
        let account = resolve_account_for_instruction(state_transaction, &input_account)?;
        let home_domain =
            multisig_home_domain(state_transaction, &account).map_err(map_validation_fail)?;
        let previous_account_state =
            load_multisig_account_state_optional(state_transaction, &account)
                .map_err(map_validation_fail)?;
        let mut spec = multisig_spec_strict(state_transaction, &account)?;
        let signatory_account = AccountId::new(signatory);
        if spec_contains_signatory_subject(&spec, &signatory_account) {
            return Err(InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(format!(
                    "signatory `{signatory_account}` already present in multisig spec for `{account}`"
                )),
            ));
        }
        spec.signatories.insert(signatory_account.clone(), 1);
        validate_registration(state_transaction, &account, &spec).map_err(map_validation_fail)?;
        let updated_account =
            rekey_multisig_account(state_transaction, &account, home_domain.as_ref(), &spec)?;
        persist_multisig_account_state(
            state_transaction,
            previous_account_state.as_ref(),
            &MultisigAccountState::new(updated_account.clone(), home_domain.clone(), spec.clone()),
        )
        .map_err(map_validation_fail)?;
        materialize_missing_signatory_accounts(
            state_transaction,
            home_domain.as_ref(),
            &updated_account,
            &spec,
        )
        .map_err(map_validation_fail)?;
        let role_owner = if let Some(home_domain) = home_domain.as_ref() {
            domain_owner(state_transaction, home_domain).map_err(map_validation_fail)?
        } else {
            updated_account.clone()
        };
        configure_roles(
            state_transaction,
            &role_owner,
            home_domain.as_ref(),
            &updated_account,
            &spec,
        )
        .map_err(map_validation_fail)?;
        Ok(())
    }
}

impl Execute for RemoveSignatory {
    fn execute(
        self,
        authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let RemoveSignatory {
            account: input_account,
            signatory,
        } = self;
        let account = resolve_account_for_instruction(state_transaction, &input_account)?;
        let home_domain =
            multisig_home_domain(state_transaction, &account).map_err(map_validation_fail)?;
        let previous_account_state =
            load_multisig_account_state_optional(state_transaction, &account)
                .map_err(map_validation_fail)?;
        let mut spec = multisig_spec_strict(state_transaction, &account)?;
        let signatory_candidate = AccountId::new(signatory);
        let Some(signatory_account) = spec
            .signatories
            .keys()
            .find(|existing| existing.subject_id() == signatory_candidate.subject_id())
            .cloned()
        else {
            return Err(InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(format!(
                    "signatory `{signatory_candidate}` not present in multisig spec for `{account}`"
                )),
            ));
        };
        let _removed = spec.signatories.remove(&signatory_account);
        let total_weight: u32 = spec
            .signatories
            .values()
            .map(|weight| u32::from(*weight))
            .sum();
        let quorum = u32::from(spec.quorum.get());
        if total_weight > 0 && total_weight < quorum {
            // Keep the quorum reachable after removing a signatory.
            let adjusted = u16::try_from(total_weight).map_err(|_| {
                InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                    format!("multisig total weight {total_weight} exceeds u16"),
                ))
            })?;
            spec.quorum = std::num::NonZeroU16::new(adjusted)
                .expect("total_weight > 0 implies nonzero quorum");
        }
        validate_registration(state_transaction, &account, &spec).map_err(map_validation_fail)?;
        let updated_account =
            rekey_multisig_account(state_transaction, &account, home_domain.as_ref(), &spec)?;
        persist_multisig_account_state(
            state_transaction,
            previous_account_state.as_ref(),
            &MultisigAccountState::new(updated_account.clone(), home_domain.clone(), spec.clone()),
        )
        .map_err(map_validation_fail)?;
        let resolved_signatory_account =
            resolve_signatory_account(state_transaction, &signatory_account)
                .map_err(map_validation_fail)?;

        let multisig_role_id = multisig_role_for(home_domain.as_ref(), &updated_account);
        if has_role(
            state_transaction,
            &resolved_signatory_account,
            &multisig_role_id,
        )
        .map_err(map_validation_fail)?
        {
            Revoke::account_role(multisig_role_id.clone(), resolved_signatory_account.clone())
                .execute(authority, state_transaction)?;
        }
        let signatory_role_id =
            multisig_role_for(home_domain.as_ref(), &resolved_signatory_account);
        if has_role(state_transaction, &updated_account, &signatory_role_id)
            .map_err(map_validation_fail)?
        {
            Revoke::account_role(signatory_role_id, updated_account.clone())
                .execute(authority, state_transaction)?;
        }

        Ok(())
    }
}

impl Execute for SetAccountQuorum {
    fn execute(
        self,
        _authority: &AccountId,
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError> {
        let SetAccountQuorum {
            account: input_account,
            quorum,
        } = self;
        let account = resolve_account_for_instruction(state_transaction, &input_account)?;
        let home_domain =
            multisig_home_domain(state_transaction, &account).map_err(map_validation_fail)?;
        let previous_account_state =
            load_multisig_account_state_optional(state_transaction, &account)
                .map_err(map_validation_fail)?;
        let mut spec = multisig_spec_strict(state_transaction, &account)?;
        spec.quorum = quorum;
        validate_registration(state_transaction, &account, &spec).map_err(map_validation_fail)?;
        let updated_account =
            rekey_multisig_account(state_transaction, &account, home_domain.as_ref(), &spec)?;
        persist_multisig_account_state(
            state_transaction,
            previous_account_state.as_ref(),
            &MultisigAccountState::new(updated_account, home_domain, spec),
        )
        .map_err(map_validation_fail)?;
        Ok(())
    }
}

pub(crate) fn spec_key() -> Name {
    Name::from_str(&format!("{MULTISIG}{DELIMITER}spec"))
        .expect("constant string must be a valid name")
}

fn home_domain_key() -> Name {
    (*MULTISIG_HOME_DOMAIN_KEY).clone()
}

pub(crate) fn multisig_account_state_key(account: &AccountId) -> StatePath {
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_ACCOUNT_STATE}{DELIMITER}{}",
        HashOf::new(account)
    ))
    .expect("multisig account state path must be valid")
}

fn multisig_signatory_index_key(signatory: &AccountId) -> StatePath {
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_SIGNATORY_INDEX_STATE}{DELIMITER}{}",
        HashOf::new(&signatory.subject_id())
    ))
    .expect("multisig signatory state path must be valid")
}

fn multisig_proposal_state_prefix(account: &AccountId) -> StatePath {
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_PROPOSAL_STATE}{DELIMITER}{}{DELIMITER}",
        HashOf::new(account)
    ))
    .expect("multisig proposal state prefix must be valid")
}

fn multisig_proposal_state_key(
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> StatePath {
    StatePath::from_str(&format!(
        "{}{}",
        multisig_proposal_state_prefix(multisig_account),
        instructions_hash
    ))
    .expect("constant string must be a valid state path")
}

fn multisig_proposal_terminal_state_prefix(account: &AccountId) -> StatePath {
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_PROPOSAL_TERMINAL_STATE}{DELIMITER}{}{DELIMITER}",
        HashOf::new(account)
    ))
    .expect("multisig proposal terminal state prefix must be valid")
}

fn multisig_proposal_terminal_state_key(
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> StatePath {
    StatePath::from_str(&format!(
        "{}{}",
        multisig_proposal_terminal_state_prefix(multisig_account),
        instructions_hash
    ))
    .expect("multisig proposal terminal state path must be valid")
}

fn multisig_proposal_terminal_execution_state_key(
    terminal_entrypoint_hash: [u8; Hash::LENGTH],
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> StatePath {
    let terminal_entrypoint_hash = Hash::prehashed(terminal_entrypoint_hash);
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_PROPOSAL_TERMINAL_EXECUTION_STATE}{DELIMITER}{terminal_entrypoint_hash}{DELIMITER}{}{DELIMITER}{instructions_hash}",
        HashOf::new(multisig_account),
    ))
    .expect("multisig proposal terminal execution path must be valid")
}

fn multisig_approval_outcome_state_key(
    entrypoint_hash: [u8; Hash::LENGTH],
    entrypoint_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> StatePath {
    let entrypoint_hash = Hash::prehashed(entrypoint_hash);
    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_APPROVAL_OUTCOME_STATE}{DELIMITER}{entrypoint_hash}{DELIMITER}{}{DELIMITER}{instructions_hash}",
        HashOf::new(entrypoint_account),
    ))
    .expect("multisig approval outcome path must be valid")
}

fn account_role_suffix(account: &AccountId) -> String {
    const MAX_CANONICAL_SUFFIX_LEN: usize = 128;
    if let Ok(canonical_suffix) = account.canonical_i105() {
        if canonical_suffix.len() <= MAX_CANONICAL_SUFFIX_LEN {
            return canonical_suffix;
        }
    }
    HashOf::new(account).to_string()
}

fn multisig_role_for(
    home_domain: Option<&iroha_data_model::domain::DomainId>,
    account: &AccountId,
) -> RoleId {
    let suffix = account_role_suffix(account);
    let literal = if let Some(home_domain) = home_domain {
        format!(
            "{MULTISIG_SIGNATORY}{DELIMITER}{}{DELIMITER}{}",
            home_domain, suffix,
        )
    } else {
        format!("{MULTISIG_SIGNATORY}{DELIMITER}{DOMAINLESS_NAMESPACE}{DELIMITER}{suffix}")
    };
    literal.parse().expect("multisig role name must be valid")
}

fn rekey_multisig_account(
    state_transaction: &mut StateTransaction<'_, '_>,
    account: &AccountId,
    home_domain: Option<&iroha_data_model::domain::DomainId>,
    spec: &MultisigSpec,
) -> Result<AccountId, InstructionExecutionError> {
    ensure_signatories_are_single(spec).map_err(map_validation_fail)?;
    let policy = multisig_policy_from_spec(spec)?;
    let updated_account = AccountId::new_multisig(policy);
    ensure_controller_capabilities(
        updated_account.controller(),
        &state_transaction.crypto.allowed_signing,
        &state_transaction.crypto.allowed_curve_ids,
    )?;

    if &updated_account == account {
        return Ok(account.clone());
    }

    if account_exists(state_transaction, &updated_account).map_err(map_validation_fail)? {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("multisig account `{updated_account}` already exists").into(),
        ));
    }

    rekey_account_id(state_transaction, account, &updated_account, home_domain)?;
    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_account_state_key(account));
    move_multisig_proposals(state_transaction, account, &updated_account)
        .map_err(map_validation_fail)?;
    Ok(updated_account)
}

fn multisig_policy_from_spec(
    spec: &MultisigSpec,
) -> Result<MultisigPolicy, InstructionExecutionError> {
    let mut members = Vec::with_capacity(spec.signatories.len());
    for (account, weight) in &spec.signatories {
        let Some(signatory) = account.controller().single_signatory() else {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("multisig signatory `{account}` must be a single-key account").into(),
            ));
        };
        let member = MultisigMember::new(signatory.clone(), u16::from(*weight)).map_err(|err| {
            InstructionExecutionError::InvariantViolation(format!("{err}").into())
        })?;
        members.push(member);
    }
    MultisigPolicy::new(spec.quorum.get(), members)
        .map_err(|err| InstructionExecutionError::InvariantViolation(format!("{err}").into()))
}

fn rekey_account_id(
    state_transaction: &mut StateTransaction<'_, '_>,
    old_account: &AccountId,
    new_account: &AccountId,
    home_domain: Option<&iroha_data_model::domain::DomainId>,
) -> Result<(), InstructionExecutionError> {
    if state_transaction.world.accounts.get(new_account).is_some() {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("account `{new_account}` already exists").into(),
        ));
    }

    let account_value = state_transaction
        .world
        .accounts
        .get(old_account)
        .cloned()
        .ok_or_else(|| InstructionExecutionError::Find(FindError::Account(old_account.clone())))?;

    let mut labels_to_repoint: BTreeSet<_> = state_transaction
        .world
        .account_aliases_by_account
        .get(old_account)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .collect();
    labels_to_repoint.extend(
        state_transaction
            .world
            .account_aliases
            .view()
            .iter()
            .filter(|(_, account_id)| *account_id == old_account)
            .map(|(label, _)| label.clone()),
    );
    labels_to_repoint.extend(
        state_transaction
            .world
            .account_rekey_records
            .view()
            .iter()
            .filter(|(_, record)| &record.active_account_id == old_account)
            .map(|(label, _)| label.clone()),
    );
    if let Some(label) = account_value.label().cloned() {
        labels_to_repoint.insert(label);
    }

    // Alias bindings and authoritative SNS ownership are one invariant. Scan the authoritative
    // namespace, rather than only the binding indexes, so acquired-but-unbound and
    // binding-cleared leases are migrated too. Preflight every update before mutating state.
    let alias_lease_updates = crate::sns::prepare_all_account_alias_lease_rekeys(
        state_transaction,
        old_account,
        new_account,
    )
    .map_err(|err| {
        InstructionExecutionError::InvariantViolation(
            format!("cannot preflight account-alias leases for rekey: {err}").into(),
        )
    })?;
    let now_ms = state_transaction.block_unix_timestamp_ms();
    for label in &labels_to_repoint {
        let Some((_, record)) = alias_lease_updates.get(label) else {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("cannot rekey account alias `{label:?}`: authoritative SNS lease is missing or owned by another account").into(),
            ));
        };
        if !matches!(
            crate::sns::effective_status(record, now_ms),
            iroha_data_model::sns::NameStatus::Active
        ) {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "cannot rekey account alias `{label:?}`: authoritative SNS lease is not active"
                )
                .into(),
            ));
        }
    }

    // Build every continuity update before changing the account table. A malformed or missing
    // record must fail this canonical rekey atomically instead of leaving a partially moved
    // account when this helper is exercised directly.
    let mut rekey_record_updates = Vec::with_capacity(labels_to_repoint.len());
    for label in &labels_to_repoint {
        let record = state_transaction
            .world
            .account_rekey_records
            .get(label)
            .cloned()
            .ok_or_else(|| {
                InstructionExecutionError::InvariantViolation(
                    format!(
                        "cannot rekey account alias `{label:?}` without its canonical continuity record"
                    )
                    .into(),
                )
            })?;
        if &record.label != label || &record.active_account_id != old_account {
            return Err(InstructionExecutionError::InvariantViolation(
                format!(
                    "cannot rekey account alias `{label:?}` whose continuity record does not target `{old_account}`"
                )
                .into(),
            ));
        }
        let record = record
            .repoint_for_account_id_rekey(new_account.clone())
            .map_err(|error| {
                InstructionExecutionError::InvariantViolation(
                    format!("cannot extend malformed account rekey history: {error}").into(),
                )
            })?;
        rekey_record_updates.push((label.clone(), record));
    }

    let old_multisig_role = multisig_role_for(home_domain, old_account);
    let new_multisig_role = multisig_role_for(home_domain, new_account);
    if old_multisig_role != new_multisig_role
        && state_transaction
            .world
            .roles
            .get(&new_multisig_role)
            .is_some()
    {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("role `{new_multisig_role}` already exists").into(),
        ));
    }

    let assets_to_move: Vec<_> = state_transaction
        .world
        .assets_in_account_iter(old_account)
        .map(|asset| asset.id().clone())
        .collect();
    for asset_id in &assets_to_move {
        let new_asset_id = iroha_data_model::asset::AssetId::with_scope(
            asset_id.definition().clone(),
            new_account.clone(),
            *asset_id.scope(),
        );
        if state_transaction.world.assets.get(&new_asset_id).is_some() {
            return Err(InstructionExecutionError::InvariantViolation(
                format!("asset `{new_asset_id}` already exists").into(),
            ));
        }
    }

    state_transaction
        .world
        .accounts
        .remove(old_account.clone())
        .expect("account existence was preflighted");
    state_transaction
        .world
        .accounts
        .insert(new_account.clone(), account_value.clone());

    for (label, record) in rekey_record_updates {
        state_transaction
            .world
            .insert_account_alias_binding(label.clone(), new_account.clone());
        state_transaction
            .world
            .account_rekey_records
            .insert(label, record);
    }
    for (_, (storage_key, record)) in alias_lease_updates {
        state_transaction
            .world
            .smart_contract_state
            .insert(storage_key, norito::codec::Encode::encode(&record));
    }

    if let Some(uaid) = account_value.uaid().copied() {
        state_transaction
            .world
            .uaid_accounts
            .insert(uaid, new_account.clone());
        state_transaction.rebuild_space_directory_bindings(uaid);
    }

    if let Some(sequence) = state_transaction
        .world
        .tx_sequences
        .remove(old_account.clone())
    {
        state_transaction
            .world
            .tx_sequences
            .insert(new_account.clone(), sequence);
    }

    if let Some(perms) = state_transaction
        .world
        .account_permissions
        .remove(old_account.clone())
    {
        state_transaction
            .world
            .account_permissions
            .insert(new_account.clone(), perms);
    }

    if old_multisig_role != new_multisig_role {
        if let Some(mut role) = state_transaction
            .world
            .roles
            .remove(old_multisig_role.clone())
        {
            role.id = new_multisig_role.clone();
            state_transaction
                .world
                .roles
                .insert(new_multisig_role.clone(), role);
        }
    }

    let mut role_updates = Vec::new();
    for (role_id, _) in state_transaction.world.account_roles.iter() {
        let mut updated = role_id.clone();
        if updated.account == *old_account {
            updated.account = new_account.clone();
        }
        if updated.id == old_multisig_role {
            updated.id = new_multisig_role.clone();
        }
        if &updated != role_id {
            role_updates.push((role_id.clone(), updated));
        }
    }
    for (old_key, new_key) in role_updates {
        state_transaction.world.account_roles.remove(old_key);
        state_transaction.world.account_roles.insert(new_key, ());
    }

    for asset_id in assets_to_move {
        let new_asset_id = iroha_data_model::asset::AssetId::with_scope(
            asset_id.definition().clone(),
            new_account.clone(),
            *asset_id.scope(),
        );
        if let Some(value) = state_transaction.world.assets.remove(asset_id.clone()) {
            state_transaction
                .world
                .untrack_asset_holder_if_empty(&asset_id);
            state_transaction
                .world
                .assets
                .insert(new_asset_id.clone(), value);
            state_transaction.world.track_asset_holder(&new_asset_id);
        }
        if let Some(meta) = state_transaction
            .world
            .asset_metadata
            .remove(asset_id.clone())
        {
            state_transaction
                .world
                .asset_metadata
                .insert(new_asset_id, meta);
        }
    }

    let nft_ids: Vec<_> = state_transaction
        .world
        .nfts_in_account_iter(old_account)
        .map(|nft| nft.id().clone())
        .collect();
    for nft_id in nft_ids {
        if let Some(value) = state_transaction.world.nfts.get_mut(&nft_id) {
            value.owned_by = new_account.clone();
        }
        state_transaction
            .world
            .replace_nft_owner_index(&nft_id, old_account, new_account);
    }

    let domain_ids: Vec<_> = state_transaction
        .world
        .domains_owned_by_iter(old_account)
        .map(|domain| domain.id.clone())
        .collect();
    for domain_id in domain_ids {
        if let Some(domain) = state_transaction.world.domains.get_mut(&domain_id) {
            domain.owned_by = new_account.clone();
        }
        state_transaction
            .world
            .replace_domain_owner_index(&domain_id, old_account, new_account);
    }

    let asset_def_ids: Vec<_> = state_transaction
        .world
        .asset_definitions_owned_by_iter(old_account)
        .map(|definition| definition.id.clone())
        .collect();
    for asset_def_id in asset_def_ids {
        if let Some(definition) = state_transaction
            .world
            .asset_definitions
            .get_mut(&asset_def_id)
        {
            definition.owned_by = new_account.clone();
        }
        state_transaction
            .world
            .replace_asset_definition_owner_index(&asset_def_id, old_account, new_account);
    }

    let provider_ids: Vec<_> = state_transaction
        .world
        .provider_owners
        .iter()
        .filter(|(_, owner)| *owner == old_account)
        .map(|(id, _)| id.clone())
        .collect();
    for provider_id in provider_ids {
        state_transaction
            .world
            .provider_owners
            .insert(provider_id, new_account.clone());
    }

    replace_account_id_in_offline(state_transaction, old_account, new_account);
    replace_account_id_in_public_lane(state_transaction, old_account, new_account);
    replace_account_id_in_repo_agreements(state_transaction, old_account, new_account);
    replace_account_id_in_settlements(state_transaction, old_account, new_account);
    replace_account_id_in_citizens(state_transaction, old_account, new_account);
    replace_account_id_in_governance(state_transaction, old_account, new_account);
    replace_account_id_in_oracle(state_transaction, old_account, new_account);
    replace_account_id_in_content_bundles(state_transaction, old_account, new_account);

    state_transaction
        .world
        .triggers
        .replace_account_id(old_account, new_account);

    state_transaction.invalidate_permission_cache_for_account(old_account);
    state_transaction.invalidate_permission_cache_for_account(new_account);

    Ok(())
}

pub(crate) fn replace_account_controller(
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
    old_account: &AccountId,
    new_controller: iroha_data_model::account::AccountController,
) -> Result<AccountId, InstructionExecutionError> {
    let new_account = match new_controller {
        iroha_data_model::account::AccountController::Single(signatory) => {
            AccountId::new(signatory)
        }
        iroha_data_model::account::AccountController::Multisig(policy) => {
            AccountId::new_multisig(policy)
        }
    };
    ensure_controller_capabilities(
        new_account.controller(),
        &state_transaction.crypto.allowed_signing,
        &state_transaction.crypto.allowed_curve_ids,
    )?;

    if &new_account == old_account {
        return Err(InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(format!(
                "replacement controller for `{old_account}` must change the canonical account id"
            )),
        ));
    }

    if account_exists(state_transaction, &new_account).map_err(map_validation_fail)? {
        return Err(InstructionExecutionError::InvariantViolation(
            format!("account `{new_account}` already exists").into(),
        ));
    }

    let previous_state = load_multisig_account_state_optional(state_transaction, old_account)
        .map_err(map_validation_fail)?;
    if old_account.multisig_policy().is_some() && previous_state.is_none() {
        return Err(InstructionExecutionError::InvariantViolation(
            format!(
                "multisig account `{old_account}` is missing its canonical native account state"
            )
            .into(),
        ));
    }
    let home_domain = previous_state
        .as_ref()
        .and_then(|state| state.home_domain.clone());

    rekey_account_id(
        state_transaction,
        old_account,
        &new_account,
        home_domain.as_ref(),
    )?;

    if previous_state.is_some() {
        state_transaction
            .world
            .smart_contract_state
            .remove(multisig_account_state_key(old_account));
        move_multisig_proposals(state_transaction, old_account, &new_account)
            .map_err(map_validation_fail)?;
    }

    let next_state = if let Some(policy) = new_account.multisig_policy() {
        Some(
            multisig_state_from_policy(
                state_transaction,
                &new_account,
                home_domain.clone(),
                policy,
            )
            .map_err(map_validation_fail)?,
        )
    } else {
        None
    };

    reconcile_multisig_transition(
        authority,
        state_transaction,
        &new_account,
        previous_state.as_ref(),
        next_state.as_ref(),
    )
    .map_err(map_validation_fail)?;

    Ok(new_account)
}

fn replace_account_id(target: &mut AccountId, old: &AccountId, new: &AccountId) -> bool {
    if target == old {
        *target = new.clone();
        true
    } else {
        false
    }
}

fn replace_account_id_in_asset_id(
    asset_id: &iroha_data_model::asset::AssetId,
    old: &AccountId,
    new: &AccountId,
) -> iroha_data_model::asset::AssetId {
    if asset_id.account() == old {
        iroha_data_model::asset::AssetId::with_scope(
            asset_id.definition().clone(),
            new.clone(),
            *asset_id.scope(),
        )
    } else {
        asset_id.clone()
    }
}

fn replace_account_id_in_vec(accounts: &mut Vec<AccountId>, old: &AccountId, new: &AccountId) {
    for account in accounts.iter_mut() {
        replace_account_id(account, old, new);
    }
}

fn replace_account_id_in_set(accounts: &mut BTreeSet<AccountId>, old: &AccountId, new: &AccountId) {
    if accounts.remove(old) {
        accounts.insert(new.clone());
    }
}

fn reconcile_multisig_transition(
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
    active_account: &AccountId,
    previous_state: Option<&MultisigAccountState>,
    next_state: Option<&MultisigAccountState>,
) -> Result<(), ValidationFail> {
    let home_domain = previous_state
        .and_then(|state| state.home_domain.clone())
        .or_else(|| next_state.and_then(|state| state.home_domain.clone()));

    let previous_members = previous_state
        .map(|state| resolved_signatory_accounts(state_transaction, &state.spec))
        .transpose()?
        .unwrap_or_default();
    let next_members = next_state
        .map(|state| resolved_signatory_accounts(state_transaction, &state.spec))
        .transpose()?
        .unwrap_or_default();

    if previous_state.is_some() {
        let multisig_role_id = multisig_role_for(home_domain.as_ref(), active_account);

        for removed in previous_members
            .iter()
            .filter(|candidate| !next_members.contains(candidate))
        {
            revoke_role_if_present(state_transaction, &multisig_role_id, removed, authority)?;
            let signatory_role_id = multisig_role_for(home_domain.as_ref(), removed);
            revoke_role_if_present(
                state_transaction,
                &signatory_role_id,
                active_account,
                authority,
            )?;
        }

        if next_state.is_none() {
            revoke_role_if_present(
                state_transaction,
                &multisig_role_id,
                active_account,
                authority,
            )?;
            sync_multisig_signatory_index(state_transaction, previous_state, None)?;
            clear_multisig_account_metadata(state_transaction, active_account)
                .map_err(map_find_error)?;
        }
    }

    if let Some(next_state) = next_state {
        persist_multisig_account_state(state_transaction, previous_state, next_state)?;
        let role_owner = if let Some(home_domain) = next_state.home_domain.as_ref() {
            domain_owner(state_transaction, home_domain)?
        } else {
            next_state.account_id.clone()
        };
        configure_roles(
            state_transaction,
            &role_owner,
            next_state.home_domain.as_ref(),
            &next_state.account_id,
            &next_state.spec,
        )?;
    }

    Ok(())
}

fn clear_multisig_account_metadata(
    state_transaction: &mut StateTransaction<'_, '_>,
    account: &AccountId,
) -> Result<(), FindError> {
    let account = state_transaction.world.account_mut(account)?;
    let _ = account.remove(&spec_key());
    let _ = account.remove(&home_domain_key());
    Ok(())
}

fn revoke_role_if_present(
    state_transaction: &mut StateTransaction<'_, '_>,
    role_id: &RoleId,
    account: &AccountId,
    authority: &AccountId,
) -> Result<(), ValidationFail> {
    if has_role(state_transaction, account, role_id)? {
        Revoke::account_role(role_id.clone(), account.clone())
            .execute(authority, state_transaction)
            .map_err(ValidationFail::InstructionFailed)?;
    }
    Ok(())
}

fn multisig_state_from_policy(
    state_transaction: &mut StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    home_domain: Option<iroha_data_model::domain::DomainId>,
    policy: &MultisigPolicy,
) -> Result<MultisigAccountState, ValidationFail> {
    let spec = multisig_spec_from_policy(multisig_account, policy)?;
    materialize_missing_signatory_accounts(
        state_transaction,
        home_domain.as_ref(),
        multisig_account,
        &spec,
    )?;

    Ok(MultisigAccountState::new(
        multisig_account.clone(),
        home_domain,
        spec,
    ))
}

fn multisig_spec_from_policy(
    multisig_account: &AccountId,
    policy: &MultisigPolicy,
) -> Result<MultisigSpec, ValidationFail> {
    let mut signatories = BTreeMap::new();
    for member in policy.members() {
        let signatory_account = AccountId::new(member.public_key().clone());
        let weight = u8::try_from(member.weight()).map_err(|_| {
            ValidationFail::QueryFailed(QueryExecutionFail::Conversion(format!(
                "multisig member weight {} exceeds u8 for `{multisig_account}`",
                member.weight()
            )))
        })?;
        signatories.insert(signatory_account, weight);
    }

    let quorum = std::num::NonZeroU16::new(policy.threshold()).ok_or_else(|| {
        ValidationFail::QueryFailed(QueryExecutionFail::Conversion(format!(
            "multisig threshold is zero for `{multisig_account}`"
        )))
    })?;

    let transaction_ttl_ms = std::num::NonZeroU64::new(DEFAULT_MULTISIG_TTL_MS)
        .expect("default multisig ttl must be non-zero");

    Ok(MultisigSpec {
        signatories,
        quorum,
        transaction_ttl_ms,
    })
}

fn replace_account_id_in_offline(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let _ = (state_transaction, old, new);
}

fn replace_account_id_in_public_lane(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let mut validator_updates = Vec::new();
    for (key, record) in state_transaction.world.public_lane_validators.iter() {
        if public_lane_validator_record_matches_key(key, record) && key.1 == *old {
            validator_updates.push((key.clone(), (key.0, new.clone())));
        }
    }
    for (old_key, new_key) in validator_updates {
        if let Some(mut record) = state_transaction
            .world
            .public_lane_validators
            .remove(old_key)
        {
            replace_account_id(&mut record.validator, old, new);
            replace_account_id(&mut record.stake_account, old, new);
            state_transaction
                .world
                .public_lane_validators
                .insert(new_key, record);
        }
    }

    let validator_keys: Vec<_> = state_transaction
        .world
        .public_lane_validators
        .iter()
        .map(|(key, _)| key.clone())
        .collect();
    for key in validator_keys {
        if let Some(record) = state_transaction.world.public_lane_validators.get_mut(&key)
            && public_lane_validator_record_matches_key(&key, record)
        {
            replace_account_id(&mut record.validator, old, new);
            replace_account_id(&mut record.stake_account, old, new);
        }
    }

    let mut stake_updates = Vec::new();
    for (key, record) in state_transaction.world.public_lane_stake_shares.iter() {
        if !public_lane_stake_share_matches_key(key, record) {
            continue;
        }
        if key.1 == *old || key.2 == *old {
            let new_validator = if key.1 == *old {
                new.clone()
            } else {
                key.1.clone()
            };
            let new_staker = if key.2 == *old {
                new.clone()
            } else {
                key.2.clone()
            };
            stake_updates.push((key.clone(), (key.0, new_validator, new_staker)));
        }
    }
    for (old_key, new_key) in stake_updates {
        if let Some(mut record) = state_transaction
            .world
            .public_lane_stake_shares
            .remove(old_key)
        {
            replace_account_id(&mut record.validator, old, new);
            replace_account_id(&mut record.staker, old, new);
            state_transaction
                .world
                .public_lane_stake_shares
                .insert(new_key, record);
        }
    }

    let reward_keys: Vec<_> = state_transaction
        .world
        .public_lane_rewards
        .iter()
        .map(|(key, _)| key.clone())
        .collect();
    for key in reward_keys {
        if let Some(record) = state_transaction.world.public_lane_rewards.get_mut(&key)
            && public_lane_reward_record_matches_key(&key, record)
        {
            record.asset = replace_account_id_in_asset_id(&record.asset, old, new);
            for share in &mut record.shares {
                replace_account_id(&mut share.account, old, new);
            }
        }
    }

    let mut claim_updates = Vec::new();
    for (key, value) in state_transaction.world.public_lane_reward_claims.iter() {
        let (lane_id, account_id, asset_id) = key;
        let mut updated = false;
        let updated_account = if account_id == old {
            updated = true;
            new.clone()
        } else {
            account_id.clone()
        };
        let updated_asset = replace_account_id_in_asset_id(asset_id, old, new);
        if &updated_asset != asset_id {
            updated = true;
        }
        if updated {
            claim_updates.push((
                key.clone(),
                (lane_id.clone(), updated_account, updated_asset),
                *value,
            ));
        }
    }
    for (old_key, new_key, value) in claim_updates {
        state_transaction
            .world
            .public_lane_reward_claims
            .remove(old_key);
        state_transaction
            .world
            .public_lane_reward_claims
            .insert(new_key, value);
    }
}

fn replace_account_id_in_repo_agreements(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let agreement_ids: Vec<_> = state_transaction
        .world
        .repo_agreements
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for agreement_id in agreement_ids {
        if let Some(agreement) = state_transaction
            .world
            .repo_agreements
            .get_mut(&agreement_id)
        {
            replace_account_id(&mut agreement.initiator, old, new);
            replace_account_id(&mut agreement.counterparty, old, new);
            if let Some(custodian) = agreement.custodian.as_mut() {
                replace_account_id(custodian, old, new);
            }
        }
    }
}

fn replace_account_id_in_settlements(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let receipt_ids: Vec<_> = state_transaction
        .world
        .settlement_receipts
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for receipt_id in receipt_ids {
        if let Some(receipt) = state_transaction
            .world
            .settlement_receipts
            .get_mut(&receipt_id)
        {
            replace_account_id(&mut receipt.authority, old, new);
            for leg in &mut receipt.legs {
                replace_account_id(&mut leg.leg.from, old, new);
                replace_account_id(&mut leg.leg.to, old, new);
            }
            if let Some(fx_corridor) = receipt.fx_corridor.as_mut() {
                replace_account_id(&mut fx_corridor.source_account, old, new);
                replace_account_id(&mut fx_corridor.source_sink, old, new);
                replace_account_id(&mut fx_corridor.destination_reserve, old, new);
                replace_account_id(&mut fx_corridor.recipient, old, new);
            }
        }
    }
}

fn replace_account_id_in_citizens(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    if let Some(mut record) = state_transaction.world.citizens.remove(old.clone()) {
        replace_account_id(&mut record.owner, old, new);
        state_transaction.world.citizens.insert(new.clone(), record);
    }

    let citizen_ids: Vec<_> = state_transaction
        .world
        .citizens
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for citizen_id in citizen_ids {
        if let Some(record) = state_transaction.world.citizens.get_mut(&citizen_id) {
            replace_account_id(&mut record.owner, old, new);
        }
    }
}

fn replace_account_id_in_governance(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let proposal_ids: Vec<_> = state_transaction
        .world
        .governance_proposals
        .iter()
        .map(|(id, _)| *id)
        .collect();
    for proposal_id in proposal_ids {
        if let Some(record) = state_transaction
            .world
            .governance_proposals
            .get_mut(&proposal_id)
        {
            replace_account_id(&mut record.proposer, old, new);
        }
    }

    let approval_ids: Vec<_> = state_transaction
        .world
        .governance_stage_approvals
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for approval_id in approval_ids {
        if let Some(approvals) = state_transaction
            .world
            .governance_stage_approvals
            .get_mut(&approval_id)
        {
            for stage in approvals.stages.values_mut() {
                replace_account_id_in_set(&mut stage.approvers, old, new);
            }
        }
    }

    let lock_ids: Vec<_> = state_transaction
        .world
        .governance_locks
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for lock_id in lock_ids {
        if let Some(locks) = state_transaction.world.governance_locks.get_mut(&lock_id) {
            let mut updated = BTreeMap::new();
            for (account, mut record) in std::mem::take(&mut locks.locks) {
                let key = if account == *old {
                    new.clone()
                } else {
                    account
                };
                replace_account_id(&mut record.owner, old, new);
                updated.insert(key, record);
            }
            locks.locks = updated;
        }
    }

    let slash_ids: Vec<_> = state_transaction
        .world
        .governance_slashes
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for slash_id in slash_ids {
        if let Some(slashes) = state_transaction
            .world
            .governance_slashes
            .get_mut(&slash_id)
        {
            let mut updated = BTreeMap::new();
            for (account, record) in std::mem::take(&mut slashes.slashes) {
                let key = if account == *old {
                    new.clone()
                } else {
                    account
                };
                updated.insert(key, record);
            }
            slashes.slashes = updated;
        }
    }

    let council_epochs: Vec<_> = state_transaction
        .world
        .council
        .iter()
        .map(|(epoch, _)| *epoch)
        .collect();
    for epoch in council_epochs {
        if let Some(term) = state_transaction.world.council.get_mut(&epoch) {
            replace_account_id_in_vec(&mut term.members, old, new);
            replace_account_id_in_vec(&mut term.alternates, old, new);
        }
    }

    let body_epochs: Vec<_> = state_transaction
        .world
        .parliament_bodies
        .iter()
        .map(|(epoch, _)| *epoch)
        .collect();
    for epoch in body_epochs {
        if let Some(bodies) = state_transaction.world.parliament_bodies.get_mut(&epoch) {
            for roster in bodies.rosters.values_mut() {
                replace_account_id_in_vec(&mut roster.members, old, new);
                replace_account_id_in_vec(&mut roster.alternates, old, new);
            }
        }
    }
}

fn replace_account_id_in_oracle(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let feed_ids: Vec<_> = state_transaction
        .world
        .oracle_feeds
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for feed_id in feed_ids {
        if let Some(feed) = state_transaction.world.oracle_feeds.get_mut(&feed_id) {
            replace_account_id_in_vec(&mut feed.providers, old, new);
        }
    }

    let change_ids: Vec<_> = state_transaction
        .world
        .oracle_changes
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for change_id in change_ids {
        if let Some(change) = state_transaction.world.oracle_changes.get_mut(&change_id) {
            replace_account_id(&mut change.proposer, old, new);
            replace_account_id_in_vec(&mut change.feed.providers, old, new);
            for stage in &mut change.stages {
                replace_account_id_in_set(&mut stage.approvals, old, new);
                replace_account_id_in_set(&mut stage.rejections, old, new);
            }
        }
    }

    let dispute_ids: Vec<_> = state_transaction
        .world
        .oracle_disputes
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for dispute_id in dispute_ids {
        if let Some(dispute) = state_transaction.world.oracle_disputes.get_mut(&dispute_id) {
            replace_account_id(&mut dispute.challenger, old, new);
            replace_account_id(&mut dispute.target, old, new);
        }
    }

    let mut provider_updates = Vec::new();
    for (key, value) in state_transaction.world.oracle_provider_stats.iter() {
        if key.provider_id == *old {
            let new_key =
                iroha_data_model::oracle::OracleProviderKey::new(key.feed_id.clone(), new.clone());
            provider_updates.push((key.clone(), new_key, *value));
        }
    }
    for (old_key, new_key, value) in provider_updates {
        state_transaction
            .world
            .oracle_provider_stats
            .remove(old_key);
        state_transaction
            .world
            .oracle_provider_stats
            .insert(new_key, value);
    }

    let observation_keys: Vec<_> = state_transaction
        .world
        .oracle_observations
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for observation_key in observation_keys {
        if let Some(window) = state_transaction
            .world
            .oracle_observations
            .get_mut(&observation_key)
        {
            if window.observations.contains_key(old) {
                let mut updated = BTreeMap::new();
                for (provider, observation) in std::mem::take(&mut window.observations) {
                    let provider = if provider == *old {
                        new.clone()
                    } else {
                        provider
                    };
                    updated.insert(provider, observation);
                }
                window.observations = updated;
            }
        }
    }
}

fn replace_account_id_in_content_bundles(
    state_transaction: &mut StateTransaction<'_, '_>,
    old: &AccountId,
    new: &AccountId,
) {
    let bundle_ids: Vec<_> = state_transaction
        .world
        .content_bundles
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    for bundle_id in bundle_ids {
        if let Some(bundle) = state_transaction.world.content_bundles.get_mut(&bundle_id) {
            replace_account_id(&mut bundle.created_by, old, new);
        }
    }
}

fn execute_register(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: MultisigRegister,
) -> Result<(), ValidationFail> {
    let MultisigRegister {
        account: multisig_account_id,
        home_domain,
        spec,
    } = instruction;
    validate_registration(state_transaction, &multisig_account_id, &spec)?;

    if account_exists(state_transaction, &multisig_account_id)? {
        let expected_account = AccountId::new_multisig(
            multisig_policy_from_spec(&spec).map_err(ValidationFail::InstructionFailed)?,
        );
        if expected_account != multisig_account_id {
            return Err(ValidationFail::NotPermitted(format!(
                "multisig account `{multisig_account_id}` already exists and cannot be rekeyed to `{expected_account}` by registration"
            )));
        }
        let previous_state = load_multisig_account_state_optional(
            state_transaction,
            &multisig_account_id,
        )?
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!(
                "multisig account `{multisig_account_id}` already exists without canonical native account state"
            ))
        })?;
        if previous_state.home_domain != home_domain {
            return Err(ValidationFail::NotPermitted(format!(
                "multisig account `{multisig_account_id}` already exists with a different home domain"
            )));
        }
        if previous_state.spec.signatories != spec.signatories
            || previous_state.spec.quorum != spec.quorum
        {
            return Err(ValidationFail::NotPermitted(format!(
                "multisig account `{multisig_account_id}` already exists with a different signatory policy"
            )));
        }
        let next_state = MultisigAccountState::new(multisig_account_id.clone(), home_domain, spec);
        reconcile_multisig_transition(
            authority,
            state_transaction,
            &multisig_account_id,
            Some(&previous_state),
            Some(&next_state),
        )?;
        return Ok(());
    }

    let register_account = iroha_data_model::account::NewAccount::new(multisig_account_id.clone());
    Register::account(register_account)
        .execute(authority, state_transaction)
        .map_err(ValidationFail::InstructionFailed)?;

    let updated_account = rekey_multisig_account(
        state_transaction,
        &multisig_account_id,
        home_domain.as_ref(),
        &spec,
    )
    .map_err(ValidationFail::InstructionFailed)?;
    persist_multisig_account_state(
        state_transaction,
        None,
        &MultisigAccountState::new(updated_account.clone(), home_domain.clone(), spec.clone()),
    )?;
    let role_owner = if let Some(home_domain) = home_domain.as_ref() {
        domain_owner(state_transaction, home_domain)?
    } else {
        updated_account.clone()
    };
    materialize_missing_signatory_accounts(
        state_transaction,
        home_domain.as_ref(),
        &updated_account,
        &spec,
    )?;
    configure_roles(
        state_transaction,
        &role_owner,
        home_domain.as_ref(),
        &updated_account,
        &spec,
    )?;

    Ok(())
}

fn execute_propose(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &MultisigPropose,
) -> Result<(), ValidationFail> {
    let proposer = authority.clone();
    let multisig_account = match resolve_signatory_account(state_transaction, &instruction.account)
    {
        Ok(value) => value,
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                requested_multisig_account = %instruction.account,
                error = ?err,
                "multisig propose failed to resolve multisig account"
            );
            return Err(err);
        }
    };
    let home_domain = match multisig_home_domain(state_transaction, &multisig_account) {
        Ok(value) => value,
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                error = ?err,
                "multisig propose failed to load multisig home domain"
            );
            return Err(err);
        }
    };
    let instructions_hash = HashOf::new(&instruction.instructions);
    let multisig_spec = match multisig_spec(state_transaction, &multisig_account) {
        Ok(value) => value,
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                error = ?err,
                "multisig propose failed to load multisig spec"
            );
            return Err(err);
        }
    };
    let home_domain_literal = home_domain
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| "-".to_owned());
    iroha_logger::info!(
        proposer = %proposer,
        multisig_account = %multisig_account,
        instructions_hash = %instructions_hash,
        instruction_count = instruction.instructions.len(),
        home_domain = %home_domain_literal,
        quorum = multisig_spec.quorum.get(),
        ttl_ms = multisig_spec.transaction_ttl_ms.get(),
        signatory_count = multisig_spec.signatories.len(),
        "multisig propose evaluating proposal"
    );
    let proposer_role = multisig_role_for(home_domain.as_ref(), &proposer);
    let multisig_role = multisig_role_for(home_domain.as_ref(), &multisig_account);
    let is_downward_proposal = state_transaction
        .world
        .account_roles_iter(&multisig_account)
        .any(|role| role == &proposer_role);
    let has_multisig_role = state_transaction
        .world
        .account_roles_iter(&proposer)
        .any(|role| role == &multisig_role);
    let is_signatory = spec_contains_signatory_subject(&multisig_spec, &proposer);
    let is_self_proposal = proposer.subject_id() == multisig_account.subject_id();
    let has_not_longer_ttl = instruction
        .transaction_ttl_ms
        .is_none_or(|override_ttl_ms| override_ttl_ms <= multisig_spec.transaction_ttl_ms);

    if !has_not_longer_ttl {
        iroha_logger::error!(
            proposer = %proposer,
            multisig_account = %multisig_account,
            instructions_hash = %instructions_hash,
            requested_ttl_ms = ?instruction.transaction_ttl_ms,
            spec_ttl_ms = multisig_spec.transaction_ttl_ms.get(),
            "multisig propose rejected because ttl exceeds multisig spec"
        );
        return Err(ValidationFail::NotPermitted(
            "ttl violates the restriction".to_owned(),
        ));
    }

    if !(is_downward_proposal || has_multisig_role || is_signatory || is_self_proposal) {
        iroha_logger::error!(
            proposer = %proposer,
            multisig_account = %multisig_account,
            instructions_hash = %instructions_hash,
            proposer_role = ?proposer_role,
            multisig_role = ?multisig_role,
            is_downward_proposal,
            has_multisig_role,
            is_signatory,
            is_self_proposal,
            "multisig propose rejected because proposer is not authorized"
        );
        return Err(ValidationFail::NotPermitted(
            "not qualified to propose multisig".to_owned(),
        ));
    }

    match proposal_state(state_transaction, &multisig_account, &instructions_hash) {
        Ok(existing) if now_ms(state_transaction) < existing.expires_at_ms => {
            iroha_logger::warn!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                now_ms = now_ms(state_transaction),
                expires_at_ms = existing.expires_at_ms,
                "multisig propose rejected as duplicate active proposal"
            );
            return Err(ValidationFail::NotPermitted(
                "multisig proposal duplicates".to_owned(),
            ));
        }
        Ok(_) => {}
        Err(ValidationFail::QueryFailed(QueryExecutionFail::NotFound)) => {}
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                error = ?err,
                "multisig propose failed while checking existing proposal state"
            );
            return Err(err);
        }
    }

    let now_ms = now_ms(state_transaction);
    if proposal_state(state_transaction, &multisig_account, &instructions_hash).is_ok() {
        if let Err(err) = prune_expired(
            state_transaction,
            &multisig_account,
            &instructions_hash,
            &instruction.account,
        ) {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                error = ?err,
                "multisig propose failed while pruning expired proposal state"
            );
            return Err(err);
        }
    }
    let expires_at_ms = {
        let ttl_ms = instruction
            .transaction_ttl_ms
            .unwrap_or(multisig_spec.transaction_ttl_ms);
        now_ms.saturating_add(ttl_ms.into())
    };
    let proposal_value = MultisigProposalValue::new(
        instruction.instructions.clone(),
        now_ms,
        expires_at_ms,
        BTreeSet::from([proposer.clone()]),
        None,
    );

    let approve_me = MultisigApprove::new(multisig_account.clone(), instructions_hash);
    let resolved_signatories = match resolved_signatory_accounts(state_transaction, &multisig_spec)
    {
        Ok(value) => value,
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                error = ?err,
                "multisig propose failed to resolve signatory accounts"
            );
            return Err(err);
        }
    };
    let resolved_signatory_summary = resolved_signatories
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    iroha_logger::info!(
        proposer = %proposer,
        multisig_account = %multisig_account,
        instructions_hash = %instructions_hash,
        resolved_signatory_count = resolved_signatories.len(),
        resolved_signatories = %resolved_signatory_summary,
        "multisig propose resolved signatory accounts"
    );
    for signatory in resolved_signatories {
        let signatory_is_multisig = match is_multisig(state_transaction, &signatory) {
            Ok(value) => value,
            Err(err) => {
                iroha_logger::error!(
                    proposer = %proposer,
                    multisig_account = %multisig_account,
                    instructions_hash = %instructions_hash,
                    signatory = %signatory,
                    error = ?err,
                    "multisig propose failed while checking signatory multisig state"
                );
                return Err(err);
            }
        };
        if signatory_is_multisig
            && let Err(err) = deploy_relayer(
                state_transaction,
                &signatory,
                &approve_me,
                now_ms,
                expires_at_ms,
            )
        {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %multisig_account,
                instructions_hash = %instructions_hash,
                relayer = %signatory,
                error = ?err,
                "multisig propose failed to deploy nested multisig relayer"
            );
            return Err(err);
        }
    }

    let proposal_state = MultisigProposalState::new(
        multisig_account,
        instructions_hash,
        proposal_value.instructions,
        proposal_value.proposed_at_ms,
        proposal_value.expires_at_ms,
        proposal_value.approvals,
        proposal_value.is_relayed,
    );
    match store_multisig_proposal_state(state_transaction, &proposal_state) {
        Ok(()) => {
            iroha_logger::info!(
                proposer = %proposer,
                multisig_account = %proposal_state.multisig_account_id,
                instructions_hash = %proposal_state.instructions_hash,
                proposed_at_ms = proposal_state.proposed_at_ms,
                expires_at_ms = proposal_state.expires_at_ms,
                approvals = proposal_state.approvals.len(),
                "multisig propose stored proposal state"
            );
            Ok(())
        }
        Err(err) => {
            iroha_logger::error!(
                proposer = %proposer,
                multisig_account = %proposal_state.multisig_account_id,
                instructions_hash = %proposal_state.instructions_hash,
                error = ?err,
                "multisig propose failed to store proposal state"
            );
            Err(err)
        }
    }
}

fn execute_approve(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &MultisigApprove,
) -> Result<(), ValidationFail> {
    let approver = authority.clone();
    let multisig_account = resolve_signatory_account(state_transaction, &instruction.account)?;
    let home_domain = multisig_home_domain(state_transaction, &multisig_account)?;
    let instructions_hash = instruction.instructions_hash;

    let spec = multisig_spec(state_transaction, &multisig_account)?;
    let has_multisig_role = state_transaction
        .world
        .account_roles_iter(&approver)
        .any(|role| role == &multisig_role_for(home_domain.as_ref(), &multisig_account));
    let is_signatory = spec_contains_signatory_subject(&spec, &approver);
    let is_self_approval = approver.subject_id() == multisig_account.subject_id();

    if !(has_multisig_role || is_signatory || is_self_approval) {
        return Err(ValidationFail::NotPermitted(
            "not qualified to approve multisig".to_owned(),
        ));
    }
    if let Err(err) = prune_expired(
        state_transaction,
        &multisig_account,
        &instructions_hash,
        &instruction.account,
    ) {
        iroha_logger::error!(
            multisig_account = %multisig_account,
            instructions_hash = %instructions_hash,
            approver = %authority,
            error = ?err,
            "multisig approval proposal lookup failed before approval"
        );
        return Err(err);
    }

    let Ok(mut proposal_state) =
        proposal_state(state_transaction, &multisig_account, &instructions_hash)
    else {
        store_multisig_approval_outcome(
            state_transaction,
            &instruction.account,
            &multisig_account,
            &instructions_hash,
            MultisigApprovalOutcomeStatusV1::NotExecuted,
        )?;
        let log = Log::new(
            Level::INFO,
            format!(
                "multisig proposal expired:\naccount: {multisig_account}\ninstructions hash: {instructions_hash}"
            ),
        );
        return log
            .execute(&multisig_account, state_transaction)
            .map_err(ValidationFail::InstructionFailed);
    };
    if let Some(true) = proposal_state.is_relayed {
        store_multisig_approval_outcome(
            state_transaction,
            &instruction.account,
            &multisig_account,
            &instructions_hash,
            MultisigApprovalOutcomeStatusV1::NotExecuted,
        )?;
        return Ok(());
    }

    upsert_subject_approval(&mut proposal_state.approvals, approver);
    let approved_weight = approved_weight_by_subject(&spec, &proposal_state.approvals);
    let is_authenticated = approved_weight >= u32::from(spec.quorum.get());
    iroha_logger::info!(
        multisig_account = %multisig_account,
        instructions_hash = %instructions_hash,
        approved_weight,
        quorum = u32::from(spec.quorum.get()),
        is_authenticated,
        "multisig approval evaluated quorum"
    );

    if !is_authenticated {
        iroha_logger::info!(
            multisig_account = %multisig_account,
            instructions_hash = %instructions_hash,
            approvals = proposal_state.approvals.len(),
            "multisig approval storing updated proposal state"
        );
        store_multisig_proposal_state(state_transaction, &proposal_state)?;
        store_multisig_approval_outcome(
            state_transaction,
            &instruction.account,
            &multisig_account,
            &instructions_hash,
            MultisigApprovalOutcomeStatusV1::NotExecuted,
        )?;
        iroha_logger::info!(
            multisig_account = %multisig_account,
            instructions_hash = %instructions_hash,
            "multisig approval stored updated proposal state"
        );
        return Ok(());
    }

    if is_authenticated {
        crate::validation_fee::enforce_deferred_instruction_list(
            &multisig_account,
            proposal_state.instructions.as_slice(),
            state_transaction,
        )
        .map_err(|reason| ValidationFail::NotPermitted(reason.to_string()))?;

        let execution_id = (multisig_account.clone(), instructions_hash);
        begin_multisig_deferred_execution(
            &mut state_transaction.multisig_deferred_execution_stack,
            &execution_id,
        )?;
        let executor = state_transaction.world.executor.clone();
        let execution_result = (|| {
            match proposal_state.is_relayed {
                None => {
                    iroha_logger::info!(
                        multisig_account = %multisig_account,
                        instructions_hash = %instructions_hash,
                        "multisig approval pruning proposal tree"
                    );
                    maybe_store_terminal_proposal_state(
                        state_transaction,
                        &proposal_state,
                        MultisigProposalTerminalStatus::Finalized,
                        &instruction.account,
                    )?;
                    prune_down(state_transaction, &multisig_account, &instructions_hash)?;
                    iroha_logger::info!(
                        multisig_account = %multisig_account,
                        instructions_hash = %instructions_hash,
                        "multisig approval pruned proposal tree"
                    );
                }
                Some(false) => {
                    proposal_state.is_relayed = Some(true);
                    maybe_store_relayed_proposal_execution_state(
                        state_transaction,
                        &proposal_state,
                        &instruction.account,
                    )?;
                    store_multisig_proposal_state(state_transaction, &proposal_state)?;
                }
                _ => unreachable!("proposal_state.is_relayed checked above"),
            }

            for instruction in proposal_state.instructions {
                let instruction_debug = format!("{instruction:?}");
                iroha_logger::info!(
                    multisig_account = %multisig_account,
                    instructions_hash = %instructions_hash,
                    approver = %authority,
                    instruction = %instruction_debug,
                    "multisig approval executing authenticated instruction"
                );
                if let Err(err) =
                    executor.execute_instruction(state_transaction, &multisig_account, instruction)
                {
                    iroha_logger::error!(
                        multisig_account = %multisig_account,
                        instructions_hash = %instructions_hash,
                        approver = %authority,
                        instruction = %instruction_debug,
                        error = ?err,
                        "multisig approval authenticated instruction failed"
                    );
                    return Err(err);
                }
                iroha_logger::info!(
                    multisig_account = %multisig_account,
                    instructions_hash = %instructions_hash,
                    approver = %authority,
                    "multisig approval finished authenticated instruction"
                );
            }

            store_multisig_approval_outcome(
                state_transaction,
                &instruction.account,
                &multisig_account,
                &instructions_hash,
                MultisigApprovalOutcomeStatusV1::Executed,
            )
        })();
        finish_multisig_deferred_execution(
            &mut state_transaction.multisig_deferred_execution_stack,
            &execution_id,
        );
        execution_result?;
    }

    Ok(())
}

fn canceler_is_authorized(multisig_account: &AccountId, canceler: &AccountId) -> bool {
    canceler.subject_id() == multisig_account.subject_id()
}

fn execute_cancel(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &MultisigCancel,
) -> Result<(), ValidationFail> {
    let canceler = authority.clone();
    let multisig_account = resolve_signatory_account(state_transaction, &instruction.account)?;
    let instructions_hash = instruction.instructions_hash;

    if !canceler_is_authorized(&multisig_account, &canceler) {
        return Err(ValidationFail::NotPermitted(
            "multisig cancel must execute as the multisig account".to_owned(),
        ));
    }

    prune_expired(
        state_transaction,
        &multisig_account,
        &instructions_hash,
        &instruction.account,
    )?;

    let proposal_state = proposal_state(state_transaction, &multisig_account, &instructions_hash)?;
    if let Some(true) = proposal_state.is_relayed {
        return Err(ValidationFail::NotPermitted(
            "cannot cancel an executed relayed approval".to_owned(),
        ));
    }

    maybe_store_terminal_proposal_state(
        state_transaction,
        &proposal_state,
        MultisigProposalTerminalStatus::Canceled,
        &instruction.account,
    )?;
    prune_down(state_transaction, &multisig_account, &instructions_hash)
}

fn deploy_relayer(
    state_transaction: &mut StateTransaction<'_, '_>,
    relayer: &AccountId,
    relay: &MultisigApprove,
    now_ms: u64,
    parent_expires_at_ms: u64,
) -> Result<(), ValidationFail> {
    let spec = multisig_spec(state_transaction, relayer)?;
    let relay_expires_at_ms =
        capped_relay_expiry(now_ms, parent_expires_at_ms, spec.transaction_ttl_ms.get());

    let relay_hash = HashOf::new(&vec![InstructionBox::from(relay.clone())]);
    let sub_relay = MultisigApprove::new(relayer.clone(), relay_hash);

    for signatory in resolved_signatory_accounts(state_transaction, &spec)? {
        if is_multisig(state_transaction, &signatory)? {
            deploy_relayer(
                state_transaction,
                &signatory,
                &sub_relay,
                now_ms,
                relay_expires_at_ms,
            )?;
        }
    }

    let relay_value = MultisigProposalValue::new(
        vec![InstructionBox::from(relay.clone())],
        now_ms,
        relay_expires_at_ms,
        BTreeSet::new(),
        Some(false),
    );
    store_multisig_proposal_state(
        state_transaction,
        &MultisigProposalState::new(
            relayer.clone(),
            relay_hash,
            relay_value.instructions,
            relay_value.proposed_at_ms,
            relay_value.expires_at_ms,
            relay_value.approvals,
            relay_value.is_relayed,
        ),
    )
}

fn capped_relay_expiry(now_ms: u64, parent_expires_at_ms: u64, relayer_ttl_ms: u64) -> u64 {
    let local_expiry = now_ms.saturating_add(relayer_ttl_ms);
    local_expiry.min(parent_expires_at_ms)
}

fn begin_multisig_deferred_execution(
    execution_stack: &mut Vec<MultisigDeferredExecutionId>,
    execution_id: &MultisigDeferredExecutionId,
) -> Result<(), ValidationFail> {
    if execution_stack.iter().any(|active| active == execution_id) {
        return Err(ValidationFail::NotPermitted(
            "multisig deferred execution contains a proposal cycle".to_owned(),
        ));
    }
    if execution_stack.len() >= MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH {
        return Err(ValidationFail::TooComplex);
    }
    execution_stack.push(execution_id.clone());
    Ok(())
}

fn finish_multisig_deferred_execution(
    execution_stack: &mut Vec<MultisigDeferredExecutionId>,
    execution_id: &MultisigDeferredExecutionId,
) {
    let finished = execution_stack.pop();
    debug_assert_eq!(finished.as_ref(), Some(execution_id));
}

fn prune_expired(
    state_transaction: &mut StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
    entrypoint_account: &AccountId,
) -> Result<(), ValidationFail> {
    prune_expired_with_guard(
        state_transaction,
        multisig_account,
        instructions_hash,
        entrypoint_account,
        0,
        &mut BTreeSet::new(),
    )
}

fn prune_expired_with_guard(
    state_transaction: &mut StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
    entrypoint_account: &AccountId,
    depth: usize,
    active_path: &mut BTreeSet<MultisigDeferredExecutionId>,
) -> Result<(), ValidationFail> {
    if depth >= MAX_MULTISIG_DEFERRED_EXECUTION_DEPTH {
        return Err(ValidationFail::TooComplex);
    }
    let proposal_state = proposal_state(state_transaction, multisig_account, instructions_hash)?;
    let execution_id = (
        proposal_state.multisig_account_id.clone(),
        proposal_state.instructions_hash,
    );
    if !active_path.insert(execution_id.clone()) {
        return Err(ValidationFail::NotPermitted(
            "multisig proposal expiry traversal contains a cycle".to_owned(),
        ));
    }

    let result = (|| {
        if now_ms(state_transaction) < proposal_state.expires_at_ms {
            return Ok(());
        }

        for instruction in &proposal_state.instructions {
            if let Ok(MultisigInstructionBox::Approve(approve)) =
                MultisigInstructionBox::try_from(instruction)
            {
                prune_expired_with_guard(
                    state_transaction,
                    &approve.account,
                    &approve.instructions_hash,
                    &approve.account,
                    depth.saturating_add(1),
                    active_path,
                )?;
            }
        }

        maybe_store_terminal_proposal_state(
            state_transaction,
            &proposal_state,
            MultisigProposalTerminalStatus::Expired,
            entrypoint_account,
        )?;
        prune_down(state_transaction, multisig_account, instructions_hash)
    })();
    active_path.remove(&execution_id);
    result
}

fn prune_down(
    state_transaction: &mut StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> Result<(), ValidationFail> {
    let spec = multisig_spec(state_transaction, multisig_account)?;

    state_transaction
        .world
        .smart_contract_state
        .remove(multisig_proposal_state_key(
            multisig_account,
            instructions_hash,
        ));

    for signatory in resolved_signatory_accounts(state_transaction, &spec)? {
        let relay_hash = {
            let relay = MultisigApprove::new(multisig_account.clone(), *instructions_hash);
            HashOf::new(&vec![InstructionBox::from(relay)])
        };
        if is_multisig(state_transaction, &signatory)? {
            prune_down(state_transaction, &signatory, &relay_hash)?;
        }
    }

    Ok(())
}

fn validate_registration(
    state_transaction: &mut StateTransaction<'_, '_>,
    _multisig_account: &AccountId,
    spec: &MultisigSpec,
) -> Result<(), ValidationFail> {
    ensure_quorum_reachable(spec)?;
    ensure_signatories_are_single(spec)?;
    let roots = spec.signatories.keys().cloned();
    ensure_multisig_graph_is_acyclic(roots, state_transaction)?;
    Ok(())
}

fn ensure_quorum_reachable(spec: &MultisigSpec) -> Result<(), ValidationFail> {
    let total_weight: u32 = spec
        .signatories
        .values()
        .map(|weight| u32::from(*weight))
        .sum();
    let quorum = u32::from(spec.quorum.get());

    if total_weight < quorum {
        return Err(ValidationFail::NotPermitted(format!(
            "multisig quorum {quorum} exceeds total signatory weight {total_weight}"
        )));
    }

    Ok(())
}

fn ensure_signatories_are_single(spec: &MultisigSpec) -> Result<(), ValidationFail> {
    for account in spec.signatories.keys() {
        if account.controller().single_signatory().is_none() {
            return Err(ValidationFail::NotPermitted(format!(
                "multisig signatory `{account}` must be a single-key account"
            )));
        }
    }
    Ok(())
}

fn ensure_multisig_graph_is_acyclic(
    roots: impl IntoIterator<Item = AccountId>,
    state_transaction: &StateTransaction<'_, '_>,
) -> Result<(), ValidationFail> {
    ensure_multisig_graph_is_acyclic_with(roots.into_iter().collect(), |account| {
        if !is_multisig(state_transaction, &account)? {
            return Ok(Vec::new());
        }
        let spec = multisig_spec(state_transaction, &account)?;
        Ok(spec.signatories.keys().cloned().collect())
    })
}

fn spec_contains_signatory_subject(spec: &MultisigSpec, account: &AccountId) -> bool {
    let subject = account.subject_id();
    spec.signatories
        .keys()
        .any(|signatory| signatory.subject_id() == subject)
}

fn approved_weight_by_subject(spec: &MultisigSpec, approvals: &BTreeSet<AccountId>) -> u32 {
    let approved_subjects: BTreeSet<_> = approvals.iter().map(AccountId::subject_id).collect();
    spec.signatories
        .iter()
        .filter(|(signatory, _)| approved_subjects.contains(&signatory.subject_id()))
        .map(|(_, weight)| u32::from(*weight))
        .sum()
}

fn upsert_subject_approval(approvals: &mut BTreeSet<AccountId>, approver: AccountId) {
    let approver_subject = approver.subject_id();
    approvals.retain(|approved| approved.subject_id() != approver_subject);
    approvals.insert(approver);
}

fn resolve_signatory_account(
    state_transaction: &StateTransaction<'_, '_>,
    signatory: &AccountId,
) -> Result<AccountId, ValidationFail> {
    state_transaction
        .world
        .account(signatory)
        .map(|account| account.id().clone())
        .map_err(map_find_error)
}

fn resolve_account_for_instruction(
    state_transaction: &StateTransaction<'_, '_>,
    account: &AccountId,
) -> Result<AccountId, InstructionExecutionError> {
    resolve_signatory_account(state_transaction, account).map_err(map_validation_fail)
}

fn materialize_missing_signatory_accounts(
    state_transaction: &mut StateTransaction<'_, '_>,
    home_domain: Option<&iroha_data_model::domain::DomainId>,
    multisig_account: &AccountId,
    spec: &MultisigSpec,
) -> Result<(), ValidationFail> {
    let authority = if let Some(home_domain) = home_domain {
        domain_owner(state_transaction, home_domain)?
    } else {
        multisig_account.clone()
    };
    for signatory in spec.signatories.keys() {
        if signatory.subject_id() == multisig_account.subject_id() {
            continue;
        }
        ensure_signatory_account_exists(state_transaction, signatory, &authority, home_domain)?;
    }
    Ok(())
}

fn ensure_signatory_account_exists(
    state_transaction: &mut StateTransaction<'_, '_>,
    signatory: &AccountId,
    authority: &AccountId,
    _home_domain: Option<&iroha_data_model::domain::DomainId>,
) -> Result<(), ValidationFail> {
    match resolve_signatory_account(state_transaction, signatory) {
        Ok(_) => Ok(()),
        Err(ValidationFail::InstructionFailed(InstructionExecutionError::Find(
            FindError::Account(_),
        )))
        | Err(ValidationFail::QueryFailed(QueryExecutionFail::Find(FindError::Account(_)))) => {
            let mut metadata = Metadata::default();
            metadata.insert((*MULTISIG_CREATED_VIA_KEY).clone(), Json::new("multisig"));
            let register_account = iroha_data_model::account::NewAccount::new(signatory.clone());
            Register::account(register_account.with_metadata(metadata))
                .execute(authority, state_transaction)
                .map_err(ValidationFail::InstructionFailed)
        }
        Err(err) => Err(err),
    }
}

fn resolved_signatory_accounts(
    state_transaction: &StateTransaction<'_, '_>,
    spec: &MultisigSpec,
) -> Result<Vec<AccountId>, ValidationFail> {
    let mut accounts = Vec::new();
    let mut seen = BTreeSet::new();
    for signatory in spec.signatories.keys() {
        let subject = signatory.subject_id();
        if !seen.insert(subject) {
            continue;
        }
        accounts.push(resolve_signatory_account(state_transaction, signatory)?);
    }
    Ok(accounts)
}

fn ensure_multisig_graph_is_acyclic_with<F>(
    roots: Vec<AccountId>,
    mut next: F,
) -> Result<(), ValidationFail>
where
    F: FnMut(AccountId) -> Result<Vec<AccountId>, ValidationFail>,
{
    let mut stack: Vec<(AccountId, Vec<AccountId>)> = roots
        .into_iter()
        .map(|root| {
            let path = vec![root.clone()];
            (root, path)
        })
        .collect();

    while let Some((current, path)) = stack.pop() {
        let children = next(current.clone())?;
        for child in children {
            if let Some(idx) = path.iter().position(|seen| seen == &child) {
                let mut cycle = path[idx..].to_vec();
                cycle.push(child.clone());
                let message = cycle
                    .into_iter()
                    .map(|id| id.to_string())
                    .collect::<Vec<_>>()
                    .join(" -> ");
                return Err(ValidationFail::NotPermitted(format!(
                    "multisig spec forms a cycle: {message}"
                )));
            }
            let mut next_path = path.clone();
            next_path.push(child.clone());
            stack.push((child, next_path));
        }
    }

    Ok(())
}

fn multisig_spec(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
) -> Result<MultisigSpec, ValidationFail> {
    Ok(load_multisig_account_state(state_transaction, multisig_account)?.spec)
}

fn is_multisig(
    state_transaction: &StateTransaction<'_, '_>,
    account: &AccountId,
) -> Result<bool, ValidationFail> {
    match load_multisig_account_state_optional(state_transaction, account) {
        Ok(Some(_)) => Ok(true),
        Ok(None) => Ok(false),
        Err(ValidationFail::InstructionFailed(InstructionExecutionError::Find(
            FindError::Account(_),
        ))) => Ok(false),
        Err(ValidationFail::QueryFailed(QueryExecutionFail::Find(FindError::Account(_)))) => {
            Ok(false)
        }
        Err(ValidationFail::QueryFailed(QueryExecutionFail::NotFound)) => Ok(false),
        Err(err) => Err(err),
    }
}

fn domain_owner(
    state_transaction: &StateTransaction<'_, '_>,
    domain_id: &iroha_data_model::domain::DomainId,
) -> Result<AccountId, ValidationFail> {
    state_transaction
        .world
        .domain(domain_id)
        .map(|domain| domain.owned_by().clone())
        .map_err(map_find_error)
}

fn account_exists(
    state_transaction: &StateTransaction<'_, '_>,
    account_id: &AccountId,
) -> Result<bool, ValidationFail> {
    match state_transaction.world.account(account_id) {
        Ok(_) => Ok(true),
        Err(FindError::Account(_)) => Ok(false),
        Err(err) => Err(map_find_error(err)),
    }
}

fn configure_roles(
    state_transaction: &mut StateTransaction<'_, '_>,
    role_owner: &AccountId,
    home_domain: Option<&iroha_data_model::domain::DomainId>,
    multisig_account: &AccountId,
    spec: &MultisigSpec,
) -> Result<(), ValidationFail> {
    let signatories = resolved_signatory_accounts(state_transaction, spec)?;

    let multisig_role_id = multisig_role_for(home_domain, multisig_account);
    ensure_role_available(
        state_transaction,
        role_owner,
        &multisig_role_id,
        &signatories,
    )?;
    grant_role_if_needed(
        state_transaction,
        &multisig_role_id,
        multisig_account,
        role_owner,
    )?;

    for signatory in &signatories {
        let signatory_role_id = multisig_role_for(home_domain, signatory);
        let delegates = [signatory.clone(), multisig_account.clone()];

        ensure_role_available(
            state_transaction,
            role_owner,
            &signatory_role_id,
            &delegates,
        )?;
        grant_role_if_needed(state_transaction, &signatory_role_id, signatory, role_owner)?;
        grant_role_if_needed(
            state_transaction,
            &signatory_role_id,
            multisig_account,
            role_owner,
        )?;
        grant_role_if_needed(state_transaction, &multisig_role_id, signatory, role_owner)?;
    }

    Ok(())
}

fn multisig_spec_strict(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
) -> Result<MultisigSpec, InstructionExecutionError> {
    load_multisig_account_state(state_transaction, multisig_account)
        .map(|state| state.spec)
        .map_err(map_validation_fail)
}

fn multisig_home_domain(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
) -> Result<Option<iroha_data_model::domain::DomainId>, ValidationFail> {
    Ok(load_multisig_account_state(state_transaction, multisig_account)?.home_domain)
}

fn ensure_role_available(
    state_transaction: &mut StateTransaction<'_, '_>,
    domain_owner: &AccountId,
    role_id: &RoleId,
    delegates: &[AccountId],
) -> Result<(), ValidationFail> {
    if !role_exists(state_transaction, role_id) {
        Register::role(Role::new(role_id.clone(), domain_owner.clone()))
            .execute(domain_owner, state_transaction)
            .map_err(ValidationFail::InstructionFailed)?;
        return Ok(());
    }

    if has_role(state_transaction, domain_owner, role_id)? {
        return Ok(());
    }

    for delegate in delegates {
        if delegate == domain_owner || !has_role(state_transaction, delegate, role_id)? {
            continue;
        }

        Grant::account_role(role_id.clone(), domain_owner.clone())
            .execute(delegate, state_transaction)
            .map_err(ValidationFail::InstructionFailed)?;

        if has_role(state_transaction, domain_owner, role_id)? {
            return Ok(());
        }
    }

    Err(ValidationFail::NotPermitted(format!(
        "domain owner `{domain_owner}` must hold role `{role_id}` to configure multisig"
    )))
}

fn grant_role_if_needed(
    state_transaction: &mut StateTransaction<'_, '_>,
    role_id: &RoleId,
    account: &AccountId,
    authority: &AccountId,
) -> Result<(), ValidationFail> {
    if has_role(state_transaction, account, role_id)? {
        return Ok(());
    }

    Grant::account_role(role_id.clone(), account.clone())
        .execute(authority, state_transaction)
        .map_err(ValidationFail::InstructionFailed)
}

fn has_role(
    state_transaction: &StateTransaction<'_, '_>,
    account: &AccountId,
    role_id: &RoleId,
) -> Result<bool, ValidationFail> {
    let resolved_account = match resolve_signatory_account(state_transaction, account) {
        Ok(account) => account,
        Err(ValidationFail::InstructionFailed(InstructionExecutionError::Find(
            FindError::Account(_),
        )))
        | Err(ValidationFail::QueryFailed(QueryExecutionFail::Find(FindError::Account(_)))) => {
            return Ok(false);
        }
        Err(err) => return Err(err),
    };

    state_transaction
        .world
        .account(&resolved_account)
        .map_err(map_find_error)?;

    Ok(state_transaction
        .world
        .account_roles_iter(&resolved_account)
        .any(|role| role == role_id))
}

fn role_exists(state_transaction: &StateTransaction<'_, '_>, role_id: &RoleId) -> bool {
    state_transaction.world.roles.get(role_id).is_some()
}

fn persist_multisig_account_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    previous_account_state: Option<&MultisigAccountState>,
    account_state: &MultisigAccountState,
) -> Result<(), ValidationFail> {
    let account = state_transaction
        .world
        .accounts
        .get_mut(&account_state.account_id)
        .ok_or_else(|| {
            ValidationFail::InstructionFailed(InstructionExecutionError::Find(FindError::Account(
                account_state.account_id.clone(),
            )))
        })?;
    account
        .metadata
        .insert(spec_key(), Json::new(account_state.spec.clone()));
    account.metadata.insert(
        home_domain_key(),
        Json::new(account_state.home_domain.clone()),
    );

    let bytes = norito::to_bytes(account_state).map_err(multisig_state_encode_error)?;
    state_transaction
        .world
        .smart_contract_state
        .insert(multisig_account_state_key(&account_state.account_id), bytes);
    sync_multisig_signatory_index(
        state_transaction,
        previous_account_state,
        Some(account_state),
    )?;
    Ok(())
}

fn multisig_signatory_index_members(account_state: &MultisigAccountState) -> BTreeSet<AccountId> {
    account_state
        .spec
        .signatories
        .keys()
        .map(AccountId::subject_id)
        .collect()
}

fn load_multisig_signatory_memberships(
    state_transaction: &StateTransaction<'_, '_>,
    signatory: &AccountId,
) -> Result<BTreeSet<AccountId>, ValidationFail> {
    let key = multisig_signatory_index_key(signatory);
    let Some(bytes) = state_transaction.world.smart_contract_state.get(&key) else {
        return Ok(BTreeSet::new());
    };
    norito::decode_from_bytes(bytes).map_err(multisig_state_decode_error)
}

fn store_multisig_signatory_memberships(
    state_transaction: &mut StateTransaction<'_, '_>,
    signatory: &AccountId,
    memberships: &BTreeSet<AccountId>,
) -> Result<(), ValidationFail> {
    let key = multisig_signatory_index_key(signatory);
    if memberships.is_empty() {
        state_transaction.world.smart_contract_state.remove(key);
        return Ok(());
    }
    let bytes = norito::to_bytes(memberships).map_err(multisig_state_encode_error)?;
    state_transaction
        .world
        .smart_contract_state
        .insert(key, bytes);
    Ok(())
}

fn sync_multisig_signatory_index(
    state_transaction: &mut StateTransaction<'_, '_>,
    previous_account_state: Option<&MultisigAccountState>,
    next_account_state: Option<&MultisigAccountState>,
) -> Result<(), ValidationFail> {
    let removed_members = previous_account_state
        .map(multisig_signatory_index_members)
        .unwrap_or_default();
    let added_members = next_account_state
        .map(multisig_signatory_index_members)
        .unwrap_or_default();
    let previous_multisig_account_id = previous_account_state.map(|state| state.account_id.clone());
    let next_multisig_account_id = next_account_state.map(|state| state.account_id.clone());

    let member_ids: BTreeSet<_> = removed_members
        .iter()
        .chain(added_members.iter())
        .cloned()
        .collect();

    for signatory in member_ids {
        let mut memberships = load_multisig_signatory_memberships(state_transaction, &signatory)?;
        if let Some(previous_multisig_account_id) = previous_multisig_account_id.as_ref()
            && removed_members.contains(&signatory)
        {
            memberships.remove(previous_multisig_account_id);
        }
        if let Some(next_multisig_account_id) = next_multisig_account_id.as_ref()
            && added_members.contains(&signatory)
        {
            memberships.insert(next_multisig_account_id.clone());
        }
        store_multisig_signatory_memberships(state_transaction, &signatory, &memberships)?;
    }

    Ok(())
}

fn load_multisig_account_state_optional(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
) -> Result<Option<MultisigAccountState>, ValidationFail> {
    let resolved_account = resolve_signatory_account(state_transaction, multisig_account)?;
    let key = multisig_account_state_key(&resolved_account);
    let Some(bytes) = state_transaction.world.smart_contract_state.get(&key) else {
        return Ok(None);
    };
    let state = norito::decode_from_bytes::<MultisigAccountState>(bytes)
        .map_err(multisig_state_decode_error)?;
    if state.account_id != resolved_account {
        return Err(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(
            format!(
                "native multisig account state is bound to `{}`, not `{resolved_account}`",
                state.account_id
            ),
        )));
    }
    ensure_quorum_reachable(&state.spec)?;
    ensure_signatories_are_single(&state.spec)?;
    let expected_account = AccountId::new_multisig(
        multisig_policy_from_spec(&state.spec).map_err(ValidationFail::InstructionFailed)?,
    );
    if expected_account != resolved_account {
        return Err(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(
            format!(
                "native multisig account state policy derives `{expected_account}`, not `{resolved_account}`"
            ),
        )));
    }

    let account = state_transaction
        .world
        .account(&resolved_account)
        .map_err(map_find_error)?;
    if let Some(metadata_spec) = account.metadata().get(&spec_key()).cloned() {
        let metadata_spec = metadata_spec
            .try_into_any_norito::<MultisigSpec>()
            .map_err(|err| {
                ValidationFail::QueryFailed(QueryExecutionFail::Conversion(format!(
                    "invalid multisig/spec metadata for `{resolved_account}`: {err}"
                )))
            })?;
        if metadata_spec != state.spec {
            return Err(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(
                format!(
                    "multisig/spec metadata disagrees with canonical native account state for `{resolved_account}`"
                ),
            )));
        }
    }
    if let Some(metadata_home_domain) = account.metadata().get(&home_domain_key()).cloned() {
        let metadata_home_domain = metadata_home_domain
            .try_into_any_norito::<Option<iroha_data_model::domain::DomainId>>()
            .map_err(|err| {
                ValidationFail::QueryFailed(QueryExecutionFail::Conversion(format!(
                    "invalid multisig home-domain metadata for `{resolved_account}`: {err}"
                )))
            })?;
        if metadata_home_domain != state.home_domain {
            return Err(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(
                format!(
                    "multisig home-domain metadata disagrees with canonical native account state for `{resolved_account}`"
                ),
            )));
        }
    }
    Ok(Some(state))
}

fn load_multisig_account_state(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
) -> Result<MultisigAccountState, ValidationFail> {
    load_multisig_account_state_optional(state_transaction, multisig_account)?
        .ok_or(ValidationFail::QueryFailed(QueryExecutionFail::NotFound))
}

fn store_multisig_proposal_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposal_state: &MultisigProposalState,
) -> Result<(), ValidationFail> {
    let bytes = norito::to_bytes(proposal_state).map_err(multisig_state_encode_error)?;
    state_transaction.world.smart_contract_state.insert(
        multisig_proposal_state_key(
            &proposal_state.multisig_account_id,
            &proposal_state.instructions_hash,
        ),
        bytes,
    );
    Ok(())
}

fn store_multisig_proposal_terminal_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    terminal_state: &MultisigProposalTerminalState,
) -> Result<(), ValidationFail> {
    let bytes = norito::to_bytes(terminal_state).map_err(multisig_state_encode_error)?;
    state_transaction.world.smart_contract_state.insert(
        multisig_proposal_terminal_state_key(
            &terminal_state.multisig_account_id,
            &terminal_state.instructions_hash,
        ),
        bytes,
    );
    Ok(())
}

fn store_multisig_proposal_terminal_execution_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    terminal_state: &MultisigProposalTerminalState,
    entrypoint_account: &AccountId,
) -> Result<(), ValidationFail> {
    let Some(terminal_entrypoint_hash) = state_transaction
        .tx_call_hash
        .as_ref()
        .map(|hash| *hash.as_ref())
    else {
        // Some unit-level execution helpers do not install a transaction call hash. There is no
        // transaction identity to bind immutable evidence to in that context.
        return Ok(());
    };
    let execution_state = MultisigProposalTerminalExecutionStateV1::new(
        terminal_state.clone(),
        entrypoint_account.clone(),
        state_transaction.block_height(),
        terminal_entrypoint_hash,
    );
    let bytes = norito::to_bytes(&execution_state).map_err(multisig_state_encode_error)?;
    let execution_key = multisig_proposal_terminal_execution_state_key(
        terminal_entrypoint_hash,
        entrypoint_account,
        &terminal_state.instructions_hash,
    );
    if let Some(existing) = state_transaction
        .world
        .smart_contract_state
        .get(&execution_key)
    {
        if existing.as_slice() != bytes {
            return Err(ValidationFail::InternalError(format!(
                "conflicting immutable multisig terminal execution state at `{execution_key}`"
            )));
        }
    } else {
        state_transaction
            .world
            .smart_contract_state
            .insert(execution_key, bytes);
    }
    Ok(())
}

fn store_multisig_approval_outcome(
    state_transaction: &mut StateTransaction<'_, '_>,
    entrypoint_account: &AccountId,
    resolved_multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
    status: MultisigApprovalOutcomeStatusV1,
) -> Result<(), ValidationFail> {
    let Some(entrypoint_hash) = state_transaction
        .tx_call_hash
        .as_ref()
        .map(|hash| *hash.as_ref())
    else {
        // Unit-level helpers without a transaction identity cannot emit durable approval evidence.
        return Ok(());
    };
    let outcome = MultisigApprovalOutcomeV1::new(
        entrypoint_account.clone(),
        resolved_multisig_account.clone(),
        *instructions_hash,
        status,
        state_transaction.block_height(),
        entrypoint_hash,
    );
    let bytes = norito::to_bytes(&outcome).map_err(multisig_state_encode_error)?;
    let outcome_key =
        multisig_approval_outcome_state_key(entrypoint_hash, entrypoint_account, instructions_hash);
    if let Some(existing) = state_transaction
        .world
        .smart_contract_state
        .get(&outcome_key)
    {
        if existing.as_slice() != bytes {
            return Err(ValidationFail::InternalError(format!(
                "conflicting immutable multisig approval outcome at `{outcome_key}`"
            )));
        }
    } else {
        state_transaction
            .world
            .smart_contract_state
            .insert(outcome_key, bytes);
    }
    Ok(())
}

fn proposal_state(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> Result<MultisigProposalState, ValidationFail> {
    let resolved_account = resolve_signatory_account(state_transaction, multisig_account)?;
    let key = multisig_proposal_state_key(&resolved_account, instructions_hash);
    let bytes = state_transaction
        .world
        .smart_contract_state
        .get(&key)
        .ok_or(ValidationFail::QueryFailed(QueryExecutionFail::NotFound))?;
    norito::decode_from_bytes::<MultisigProposalState>(bytes).map_err(multisig_state_decode_error)
}

fn proposal_state_value(proposal_state: &MultisigProposalState) -> MultisigProposalValue {
    MultisigProposalValue::new(
        proposal_state.instructions.clone(),
        proposal_state.proposed_at_ms,
        proposal_state.expires_at_ms,
        proposal_state.approvals.clone(),
        proposal_state.is_relayed,
    )
}

fn proposal_is_cancel_wrapper(proposal_state: &MultisigProposalState) -> bool {
    matches!(
        proposal_state.instructions.as_slice(),
        [instruction]
            if matches!(
                MultisigInstructionBox::try_from(instruction),
                Ok(MultisigInstructionBox::Cancel(_))
            )
    )
}

fn maybe_store_terminal_proposal_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposal_state: &MultisigProposalState,
    status: MultisigProposalTerminalStatus,
    entrypoint_account: &AccountId,
) -> Result<(), ValidationFail> {
    if proposal_state.is_relayed.is_some() || proposal_is_cancel_wrapper(proposal_state) {
        return Ok(());
    }
    let terminal_state = MultisigProposalTerminalState::new(
        proposal_state.multisig_account_id.clone(),
        proposal_state.instructions_hash,
        proposal_state_value(proposal_state),
        status,
        now_ms(state_transaction),
    );
    store_multisig_proposal_terminal_execution_state(
        state_transaction,
        &terminal_state,
        entrypoint_account,
    )?;
    store_multisig_proposal_terminal_state(state_transaction, &terminal_state)
}

fn maybe_store_relayed_proposal_execution_state(
    state_transaction: &mut StateTransaction<'_, '_>,
    proposal_state: &MultisigProposalState,
    entrypoint_account: &AccountId,
) -> Result<(), ValidationFail> {
    debug_assert_eq!(proposal_state.is_relayed, Some(true));
    let terminal_state = MultisigProposalTerminalState::new(
        proposal_state.multisig_account_id.clone(),
        proposal_state.instructions_hash,
        proposal_state_value(proposal_state),
        MultisigProposalTerminalStatus::Finalized,
        now_ms(state_transaction),
    );
    store_multisig_proposal_terminal_execution_state(
        state_transaction,
        &terminal_state,
        entrypoint_account,
    )
}

fn move_multisig_proposals(
    state_transaction: &mut StateTransaction<'_, '_>,
    old_account: &AccountId,
    new_account: &AccountId,
) -> Result<(), ValidationFail> {
    let prefix = multisig_proposal_state_prefix(old_account);
    let prefix_literal = prefix.as_ref().to_owned();
    let mut entries = Vec::new();
    for (key, value) in state_transaction
        .world
        .smart_contract_state
        .range(prefix.clone()..)
    {
        if !key.as_ref().starts_with(prefix_literal.as_str()) {
            break;
        }
        let state = norito::decode_from_bytes::<MultisigProposalState>(value)
            .map_err(multisig_state_decode_error)?;
        entries.push((key.clone(), state));
    }

    for (old_key, mut proposal_state) in entries {
        proposal_state.multisig_account_id = new_account.clone();
        store_multisig_proposal_state(state_transaction, &proposal_state)?;
        state_transaction.world.smart_contract_state.remove(old_key);
    }

    let terminal_prefix = multisig_proposal_terminal_state_prefix(old_account);
    let terminal_prefix_literal = terminal_prefix.as_ref().to_owned();
    let mut terminal_entries = Vec::new();
    for (key, value) in state_transaction
        .world
        .smart_contract_state
        .range(terminal_prefix.clone()..)
    {
        if !key.as_ref().starts_with(terminal_prefix_literal.as_str()) {
            break;
        }
        let state = norito::decode_from_bytes::<MultisigProposalTerminalState>(value)
            .map_err(multisig_state_decode_error)?;
        terminal_entries.push((key.clone(), state));
    }

    for (old_key, mut terminal_state) in terminal_entries {
        terminal_state.multisig_account_id = new_account.clone();
        store_multisig_proposal_terminal_state(state_transaction, &terminal_state)?;
        state_transaction.world.smart_contract_state.remove(old_key);
    }

    Ok(())
}

#[cfg(test)]
fn proposal_value(
    state_transaction: &StateTransaction<'_, '_>,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> Result<MultisigProposalValue, ValidationFail> {
    let proposal_state = proposal_state(state_transaction, multisig_account, instructions_hash)?;
    Ok(MultisigProposalValue::new(
        proposal_state.instructions,
        proposal_state.proposed_at_ms,
        proposal_state.expires_at_ms,
        proposal_state.approvals,
        proposal_state.is_relayed,
    ))
}

fn now_ms(state_transaction: &StateTransaction<'_, '_>) -> u64 {
    state_transaction
        ._curr_block
        .creation_time()
        .as_millis()
        .try_into()
        .expect("block creation time must fit into u64")
}

fn multisig_state_encode_error(err: norito::Error) -> ValidationFail {
    ValidationFail::InternalError(format!("failed to encode multisig state:\n{err}"))
}

fn multisig_state_decode_error(err: norito::Error) -> ValidationFail {
    ValidationFail::QueryFailed(QueryExecutionFail::Conversion(format!(
        "multisig state malformed:\n{err}"
    )))
}

fn map_find_error(err: FindError) -> ValidationFail {
    ValidationFail::InstructionFailed(InstructionExecutionError::Find(err))
}

fn map_validation_fail(err: ValidationFail) -> InstructionExecutionError {
    match err {
        ValidationFail::InstructionFailed(err) => err,
        ValidationFail::QueryFailed(QueryExecutionFail::Find(err)) => {
            InstructionExecutionError::Find(err)
        }
        ValidationFail::QueryFailed(QueryExecutionFail::Conversion(msg)) => {
            InstructionExecutionError::Conversion(msg)
        }
        ValidationFail::QueryFailed(err) => InstructionExecutionError::Query(err),
        ValidationFail::NotPermitted(msg) => {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(msg))
        }
        other => InstructionExecutionError::InvariantViolation(other.to_string().into()),
    }
}

#[cfg(test)]
mod tests;
