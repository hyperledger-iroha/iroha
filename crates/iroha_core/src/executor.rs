// Detached executor note: Keep this handler minimal and side‑effect free; only record
// deltas. Prefer performing complex checks during merge in `StateBlock::merge_into`.
// Extend cautiously when adding new ISIs (Peer, Parameters, ExecuteTrigger, etc.).
//! Structures and impls related to processing Iroha Virtual Machine (IVM)
//! runtime executors.

use core::{
    convert::TryFrom,
    ops::{Deref, DerefMut},
    str::FromStr,
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, Mutex},
};

use base64::Engine as _;
use derive_more::Debug;
use iroha_config::parameters::actual::{GasLiquidity, GasVolatility, NexusFees, Pipeline};
#[cfg(test)]
use iroha_data_model::prelude::Domain;
use iroha_data_model::{
    Identifiable as _, ValidationFail,
    account::{AccountId, address::AccountAddress},
    asset::{
        AssetBalancePolicy, AssetDefinition,
        id::{AssetBalanceScope, AssetDefinitionId, AssetId},
        value::Asset,
    },
    block::{BlockHeader, consensus::NexusFeeScheduleInputs},
    executor::{self as data_model_executor, ExecutorDataModel},
    isi::{
        CustomInstruction, Grant, GrantBox, InstructionBox, InstructionBox as DMInstructionBox,
        RemoveKeyValueBox, Revoke, RevokeBox, SetKeyValueBox, TransferBox, UnregisterBox,
        error::InstructionExecutionError,
        mint_burn::MintBox,
        register::RegisterBox,
        smart_contract_code::{RegisterSmartContractCode, UploadSmartContractCodeChunk},
    },
    metadata::Metadata,
    nexus::{
        DataSpaceId, FeeDebitSource, FeeRejectionCode, FeeSponsorBeneficiaryEpochBudgetWindow,
        FeeSponsorBlockBudgetWindow, FeeSponsorBudgetCounter, FeeSponsorBudgetCounterKey,
        FeeSponsorBudgetWindow, FeeSponsorEligibility, FeeSponsorEnrollmentKey,
        FeeSponsorMultisigOperation, FeeSponsorProgramEpochBudgetWindow, FeeSponsorProgramId,
        FeeSponsorProgramLifecycle, FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey,
        FeeSponsorRuleEffect, FeeSponsorRuleSelector, FeeSponsorVaultKey,
        VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX, VerifiedFeeSponsorVaultAllocation,
    },
    parameter::CustomParameterId,
    permission::Permission,
    prelude::{Account, Burn, DomainId, Mint, Register, Transfer, Trigger, Unregister},
    query::{
        self as data_model_query, AnyQueryBox, QueryItemKind, QueryRequest, QueryWithParams,
        SingularQueryBox,
    },
    role::{Role, RoleId},
    smart_contract::payloads::{ExecutorContext, Validate as ValidatePayload},
    state_path::StatePath,
    transaction::{
        Executable, ExecutableBatchItem, FeeChargeKind, FeeChargeLimit, FeePaymentIntent,
        SignedTransaction, executable::ContractInvocation, signed::TransactionPayload,
    },
    trigger::TriggerId,
};
use iroha_executor_data_model::{
    isi::multisig::MultisigInstructionBox, permission as executor_permission,
};
use iroha_logger::{debug, trace, warn};
use iroha_primitives::{
    json::Json,
    numeric::{Numeric, Quantity},
};
use ivm::runtime::IvmConfig;
use ivm::{IVM, Memory, RuntimeTemplate, VMError};
use mv::storage::StorageReadOnly;
use norito::{
    codec::{Decode, Encode},
    json::{self, JsonDeserialize as JsonDeserializeTrait, JsonSerialize as JsonSerializeTrait},
    to_bytes,
};
use settlement_router::haircut::LiquidityProfile;

#[cfg(feature = "zk-preverify")]
use crate::zk::PreverifyResult;
use crate::{
    gas as isi_gas,
    settlement::{PendingNexusFeeReceipt, PendingSettlement, VolatilityBucket},
    smartcontracts::{
        Execute as _, code,
        ivm::cache::{ExecutableProgramSummary, IvmCache, ProgramSummary},
    },
    state::{
        StateReadOnly, StateTransaction, WorldReadOnly, fee_sponsor_revision_safe_activation_height,
    },
    sumeragi::status::{self as sumeragi_status, NexusFeeEvent, NexusFeePayer},
};
// NoritoDecode alias is unused; keep Decode via norito::codec where needed inline

const EXECUTOR_LENGTH_PREFIX_BYTES: usize = 8;
const EXECUTOR_LENGTH_PREFIX_BYTES_U64: u64 = 8;
/// Maximum accepted size of one framed executor result, including its prefix.
///
/// Executor results conventionally share the VM's one-MiB heap window with
/// their input. Keeping the host-side limit at that deterministic region size
/// prevents a guest-controlled length prefix from requesting an unbounded host
/// allocation, while retaining the entire addressable result envelope.
const MAX_EXECUTOR_OUTPUT_BYTES: u64 = Memory::HEAP_MAX_SIZE;

#[derive(Debug, Clone, PartialEq, Eq)]
enum NativeQueryAccess {
    /// Control-plane or public-definition data available to any registered account.
    Registered,
    /// Private data for one exact account.
    Account(AccountId),
    /// Ledger-wide state requiring the genesis-issued read root.
    AllLedger,
}

fn decode_native_iterable_payload_exact<Q>(payload: &[u8]) -> Option<Q>
where
    Q: Decode + Encode,
{
    let mut input = payload;
    let query = Q::decode(&mut input).ok()?;
    (query.encode() == payload).then_some(query)
}

#[allow(clippy::too_many_lines)]
fn native_singular_query_access(query: &SingularQueryBox) -> NativeQueryAccess {
    match query {
        SingularQueryBox::FindAccountById(query) => {
            NativeQueryAccess::Account(query.account_id().clone())
        }
        SingularQueryBox::FindAliasesByAccountId(query) => {
            NativeQueryAccess::Account(query.account_id().clone())
        }
        SingularQueryBox::FindAssetById(query) => {
            NativeQueryAccess::Account(query.asset_id().account().clone())
        }
        SingularQueryBox::FindFeeSponsorProgramById(query) => {
            NativeQueryAccess::Account(query.id().sponsor.clone())
        }

        // Runtime/control-plane definitions and explicitly routed subsystem state do not expose
        // the general account roster, balances, or transaction history. Alias reads still pass
        // through their separate exact-scope gate below, and protected SoraFS records pass
        // through the subsystem-specific gates.
        SingularQueryBox::FindExecutorDataModel(_)
        | SingularQueryBox::FindParameters(_)
        | SingularQueryBox::FindAccountRecoveryPolicyByAlias(_)
        | SingularQueryBox::FindAccountRecoveryRequestByAlias(_)
        | SingularQueryBox::FindContractManifestByCodeHash(_)
        | SingularQueryBox::FindAbiVersion(_)
        | SingularQueryBox::FindAssetDefinitionById(_)
        | SingularQueryBox::FindOracleFeedById(_)
        | SingularQueryBox::FindDomainEndorsementPolicy(_)
        | SingularQueryBox::FindDomainCommittee(_)
        | SingularQueryBox::FindSorafsProviderOwner(_)
        | SingularQueryBox::FindSorafsPinManifest(_)
        | SingularQueryBox::FindSorafsOrderbookPolicy(_)
        | SingularQueryBox::FindSorafsOrderbookOrderById(_)
        | SingularQueryBox::FindSorafsOrderbookCancellationByOrderId(_)
        | SingularQueryBox::FindSorafsOrderbookReceiptById(_)
        | SingularQueryBox::FindSorafsOrderbookTradeById(_)
        | SingularQueryBox::FindSorafsOrderbookChannelById(_)
        | SingularQueryBox::FindSorafsOrderbookStatus(_)
        | SingularQueryBox::FindSorafsOrderbookOrders(_)
        | SingularQueryBox::FindSorafsOrderbookReceipts(_)
        | SingularQueryBox::FindSorafsOrderbookTrades(_)
        | SingularQueryBox::FindSorafsOrderbookChannels(_)
        | SingularQueryBox::FindSorafsOrderbookEvents(_)
        | SingularQueryBox::FindSorafsReservePolicy(_)
        | SingularQueryBox::FindSorafsReserveProviderById(_)
        | SingularQueryBox::FindSorafsReserveMovementById(_)
        | SingularQueryBox::FindSorafsReserveAppealById(_)
        | SingularQueryBox::FindSorafsReserveProviders(_)
        | SingularQueryBox::FindSorafsReserveMovements(_)
        | SingularQueryBox::FindSorafsReserveAppeals(_)
        | SingularQueryBox::FindSorafsReserveEvents(_)
        | SingularQueryBox::FindSorafsPopIssuerPolicy(_)
        | SingularQueryBox::FindSorafsPopCredentialCommitmentByDigest(_)
        | SingularQueryBox::FindSorafsPopCommitmentRootByVersion(_)
        | SingularQueryBox::FindSorafsPopRevocationPublicationByVersion(_)
        | SingularQueryBox::FindSorafsPopRevocationByNonceCommitment(_)
        | SingularQueryBox::FindSorafsPopAuditDigestBySequence(_)
        | SingularQueryBox::FindSorafsPopRegistryStatus(_)
        | SingularQueryBox::FindSorafsRepairTask(_)
        | SingularQueryBox::FindSorafsRepairTasks(_)
        | SingularQueryBox::FindSorafsRepairStatus(_)
        | SingularQueryBox::FindSorafsRepairEvents(_)
        | SingularQueryBox::FindSorafsProofOutcome(_)
        | SingularQueryBox::FindSorafsProofOutcomeEvents(_)
        | SingularQueryBox::FindSorafsReputationJournalAuthorityPolicy(_)
        | SingularQueryBox::FindSorafsReputationJournalEventBySourceId(_)
        | SingularQueryBox::FindSorafsReputationJournalEvents(_)
        | SingularQueryBox::FindSorafsModerationPolicy(_)
        | SingularQueryBox::FindSorafsModerationAppeal(_)
        | SingularQueryBox::FindSorafsModerationJurorEligibility(_)
        | SingularQueryBox::FindSorafsModerationCase(_)
        | SingularQueryBox::FindSorafsModerationCommit(_)
        | SingularQueryBox::FindSorafsModerationReveal(_)
        | SingularQueryBox::FindSorafsModerationChallenge(_)
        | SingularQueryBox::FindSorafsModerationOutcome(_)
        | SingularQueryBox::FindSorafsModerationNoShow(_)
        | SingularQueryBox::FindSorafsModerationStatus(_)
        | SingularQueryBox::FindSorafsModerationSnapshot(_)
        | SingularQueryBox::FindSorafsModerationEvents(_)
        | SingularQueryBox::FindDataspaceNameOwnerById(_)
        | SingularQueryBox::FindMusubiReleaseByRef(_)
        | SingularQueryBox::FindMusubiPackageVersions(_)
        | SingularQueryBox::FindMusubiPackageReleases(_)
        | SingularQueryBox::SearchMusubiPackages(_)
        | SingularQueryBox::FindMusubiShortAliasByName(_)
        | SingularQueryBox::FindAccountByAlias(_)
        | SingularQueryBox::FindDomainById(_) => NativeQueryAccess::Registered,

        SingularQueryBox::FindProofRecordById(_)
        | SingularQueryBox::FindAssetEscrowById(_)
        | SingularQueryBox::FindAnonymousAssetEscrowById(_)
        | SingularQueryBox::FindTriggerById(_)
        | SingularQueryBox::FindTwitterBindingByHash(_)
        | SingularQueryBox::FindOracleDisputeById(_)
        | SingularQueryBox::FindOracleChangeById(_)
        | SingularQueryBox::FindOracleProviderStatsByKey(_)
        | SingularQueryBox::FindLatestDefiOracleAttestation(_)
        | SingularQueryBox::FindDomainEndorsements(_)
        | SingularQueryBox::FindDaPinIntentByTicket(_)
        | SingularQueryBox::FindDaPinIntentByManifest(_)
        | SingularQueryBox::FindDaPinIntentByAlias(_)
        | SingularQueryBox::FindDaPinIntentByLaneEpochSequence(_)
        | SingularQueryBox::FindLaneRelayEnvelopeByRef(_)
        | SingularQueryBox::FindFxCorridorPolicyRegistry(_)
        | SingularQueryBox::FindFxCorridorPolicyById(_)
        | SingularQueryBox::FindNftById(_) => NativeQueryAccess::AllLedger,
    }
}

#[allow(clippy::too_many_lines)]
fn native_iterable_query_access(
    query: &QueryWithParams,
) -> Result<NativeQueryAccess, ValidationFail> {
    macro_rules! payload_for {
        ($item:ty, $kind:ident) => {{
            if let Some(query_box) = query.query_box() {
                data_model_query::iter_query_inner::<$item>(query_box)
                    .map(|erased| erased.payload())
            } else {
                query.fast_dsl_parts().and_then(|(kind, _, _, payload)| {
                    (kind == QueryItemKind::$kind).then_some(payload)
                })
            }
        }};
    }
    macro_rules! any_exact {
        ($payload:expr; $($query_ty:path),+ $(,)?) => {
            false $(|| decode_native_iterable_payload_exact::<$query_ty>($payload).is_some())+
        };
    }

    if let Some(payload) = payload_for!(iroha_data_model::role::Role, Role) {
        if any_exact!(payload; data_model_query::role::prelude::FindRoles) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(RoleId, RoleId) {
        if any_exact!(payload; data_model_query::role::prelude::FindRoleIds) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::role::prelude::FindRolesByAccountId,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.account_id().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(Permission, Permission) {
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::permission::prelude::FindPermissionsByAccountId,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.account_id().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(Account, Account) {
        if any_exact!(
            payload;
            data_model_query::account::prelude::FindAccounts,
            data_model_query::account::prelude::FindAccountsWithAsset,
        ) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(AccountId, AccountId) {
        if any_exact!(payload; data_model_query::account::prelude::FindAccountIds) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::asset::value::Asset, Asset) {
        if any_exact!(payload; data_model_query::asset::prelude::FindAssets) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::asset::prelude::FindAssetsByAccountId,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.account_id().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::asset::definition::AssetDefinition,
        AssetDefinition
    ) {
        if any_exact!(payload; data_model_query::asset::prelude::FindAssetsDefinitions) {
            return Ok(NativeQueryAccess::Registered);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::repo::RepoAgreement, RepoAgreement) {
        if any_exact!(payload; data_model_query::repo::FindRepoAgreements) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::nft::Nft, Nft) {
        if any_exact!(payload; data_model_query::nft::prelude::FindNfts) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::nft::prelude::FindNftsByAccountId,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.account_id().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::rwa::Rwa, Rwa) {
        if any_exact!(payload; data_model_query::rwa::prelude::FindRwas) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::domain::Domain, Domain) {
        if any_exact!(payload; data_model_query::domain::prelude::FindDomains) {
            return Ok(NativeQueryAccess::Registered);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::domain::prelude::FindDomainsByAccountId,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.account_id().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::peer::PeerId, PeerId) {
        if any_exact!(payload; data_model_query::peer::prelude::FindPeers) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(TriggerId, TriggerId) {
        if any_exact!(payload; data_model_query::trigger::prelude::FindActiveTriggerIds) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(Trigger, Trigger) {
        if any_exact!(payload; data_model_query::trigger::prelude::FindTriggers) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) =
        payload_for!(data_model_query::CommittedTransaction, CommittedTransaction)
    {
        if any_exact!(payload; data_model_query::transaction::prelude::FindTransactions) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::block::SignedBlock, SignedBlock) {
        if any_exact!(payload; data_model_query::block::prelude::FindBlocks) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(BlockHeader, BlockHeader) {
        if any_exact!(payload; data_model_query::block::prelude::FindBlockHeaders) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::proof::ProofRecord, ProofRecord) {
        if any_exact!(
            payload;
            data_model_query::proof::prelude::FindProofRecords,
            data_model_query::proof::prelude::FindProofRecordsByBackend,
            data_model_query::proof::prelude::FindProofRecordsByStatus,
        ) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::nexus::FeeSponsorProgram,
        FeeSponsorProgram
    ) {
        if any_exact!(payload; data_model_query::nexus::prelude::FindFeeSponsorPrograms) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::nexus::prelude::FindFeeSponsorProgramsBySponsor,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.sponsor().clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::nexus::FeeSponsorProgramId,
        FeeSponsorProgramId
    ) {
        if any_exact!(payload; data_model_query::nexus::prelude::FindFeeSponsorProgramIds) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::oracle::FeedConfig, OracleFeedConfig) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindOracleFeeds) {
            return Ok(NativeQueryAccess::Registered);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::events::data::oracle::FeedEventRecord,
        OracleFeedEventRecord
    ) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindOracleHistoryByFeedId) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::oracle::OracleProviderStatsRecord,
        OracleProviderStatsRecord
    ) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindOracleProviderStatsByFeedId) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(iroha_data_model::oracle::OracleDispute, OracleDispute) {
        if any_exact!(
            payload;
            data_model_query::oracle::prelude::FindOracleDisputes,
            data_model_query::oracle::prelude::FindOracleDisputesByFeedId,
        ) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::oracle::OracleChangeProposal,
        OracleChangeProposal
    ) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindOracleChanges) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::oracle::TwitterBindingRecord,
        TwitterBindingRecord
    ) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindTwitterBindingsByUaid) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::oracle::DefiOracleAttestation,
        DefiOracleAttestation
    ) {
        if any_exact!(payload; data_model_query::oracle::prelude::FindDefiOracleAttestationsByKey) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::escrow::AssetEscrowRecord,
        AssetEscrowRecord
    ) {
        if any_exact!(
            payload;
            data_model_query::escrow::prelude::FindAssetEscrows,
            data_model_query::escrow::prelude::FindAssetEscrowsByStatus,
        ) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::escrow::prelude::FindAssetEscrowsBySeller,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.seller.clone()));
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::escrow::prelude::FindAssetEscrowsByBuyer,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.buyer.clone()));
        }
        return Err(invalid_native_iterable_query());
    }
    if let Some(payload) = payload_for!(
        iroha_data_model::escrow::AnonymousAssetEscrowRecord,
        AnonymousAssetEscrowRecord
    ) {
        if any_exact!(
            payload;
            data_model_query::escrow::prelude::FindAnonymousAssetEscrows,
            data_model_query::escrow::prelude::FindAnonymousAssetEscrowsByStatus,
        ) {
            return Ok(NativeQueryAccess::AllLedger);
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::escrow::prelude::FindAnonymousAssetEscrowsBySeller,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.seller.clone()));
        }
        if let Some(query) = decode_native_iterable_payload_exact::<
            data_model_query::escrow::prelude::FindAnonymousAssetEscrowsByBuyer,
        >(payload)
        {
            return Ok(NativeQueryAccess::Account(query.buyer.clone()));
        }
        return Err(invalid_native_iterable_query());
    }

    Err(invalid_native_iterable_query())
}

fn invalid_native_iterable_query() -> ValidationFail {
    ValidationFail::NotPermitted(
        "iterable query is malformed or is not part of the native authorization matrix".to_owned(),
    )
}

fn validate_builtin_native_query_permission(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    query: &QueryRequest,
) -> Result<(), ValidationFail> {
    world.account(authority).map_err(|_| {
        ValidationFail::NotPermitted(format!(
            "query authority `{authority}` is not a registered account"
        ))
    })?;

    let access = match query {
        QueryRequest::Singular(query) => native_singular_query_access(query),
        QueryRequest::Start(query) => native_iterable_query_access(query)?,
        // The store-aware continuation corridor revalidates the archived Start request before
        // validating and advancing this cursor. Raw public validation cannot construct Continue.
        QueryRequest::Continue(_) => return Ok(()),
    };

    let global_permission: Permission = executor_permission::query::CanReadAllLedgerData.into();
    let has_global = || authority_has_permission(world, authority, &global_permission);
    match access {
        NativeQueryAccess::Registered => Ok(()),
        NativeQueryAccess::AllLedger => has_global()?.then_some(()).ok_or_else(|| {
            ValidationFail::NotPermitted(
                "CanReadAllLedgerData permission is required for this query".to_owned(),
            )
        }),
        NativeQueryAccess::Account(account) => {
            if account == *authority || has_global()? {
                return Ok(());
            }
            let permission: Permission = executor_permission::query::CanReadAccountData {
                account: account.clone(),
            }
            .into();
            authority_has_permission(world, authority, &permission)?
                .then_some(())
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "exact CanReadAccountData permission is required to read account `{account}`"
                    ))
                })
        }
    }
}

fn validate_builtin_account_alias_query_permission(
    world: &impl WorldReadOnly,
    latest_block: Option<&BlockHeader>,
    authority: &AccountId,
    query: &QueryRequest,
) -> Result<(), ValidationFail> {
    let deny = || {
        ValidationFail::NotPermitted(
            "exact CanResolveAccountAlias permission is required for this alias query".to_owned(),
        )
    };
    let require_alias = |alias: &iroha_data_model::account::rekey::AccountAlias| {
        crate::alias::authority_can_resolve_account_alias(world, authority, alias)
            .then_some(())
            .ok_or_else(|| deny())
    };
    let QueryRequest::Singular(query) = query else {
        return Ok(());
    };

    match query {
        SingularQueryBox::FindAccountByAlias(query) => require_alias(query.alias()),
        SingularQueryBox::FindAccountRecoveryPolicyByAlias(query) => require_alias(query.alias()),
        SingularQueryBox::FindAccountRecoveryRequestByAlias(query) => require_alias(query.alias()),
        SingularQueryBox::FindAliasesByAccountId(query) => {
            let catalog = world.dataspace_catalog();
            let dataspace_filter = query
                .dataspace()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|dataspace| {
                    catalog
                        .by_alias(dataspace)
                        .map(|entry| entry.id)
                        .ok_or_else(|| deny())
                })
                .transpose()?;
            let domain_filter = query
                .domain()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|domain| {
                    domain
                        .parse::<iroha_data_model::account::rekey::AccountAliasDomain>()
                        .map_err(|_| deny())
                })
                .transpose()?;

            if domain_filter.is_some() && dataspace_filter.is_none() {
                return Err(deny());
            }
            if let Some(dataspace) = dataspace_filter {
                let probe = iroha_data_model::account::rekey::AccountAlias::new(
                    "lookup".parse().expect("static alias label"),
                    domain_filter.clone(),
                    dataspace,
                );
                require_alias(&probe)?;
            }

            let now_ms = latest_block.map_or(0, |header| {
                u64::try_from(header.creation_time().as_millis()).unwrap_or(u64::MAX)
            });
            let labels = world
                .account_aliases_by_account()
                .get(query.account_id())
                .cloned()
                .unwrap_or_default();
            for alias in labels {
                if dataspace_filter.is_some_and(|dataspace| alias.dataspace != dataspace)
                    || domain_filter
                        .as_ref()
                        .is_some_and(|domain| alias.domain.as_ref() != Some(domain))
                    || crate::sns::resolve_active_account_alias(world, catalog, &alias, now_ms)
                        .as_ref()
                        != Some(query.account_id())
                {
                    continue;
                }
                require_alias(&alias)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_builtin_subsystem_query_permission(
    world: &impl WorldReadOnly,
    latest_block: Option<&BlockHeader>,
    authority: &AccountId,
    query: &QueryRequest,
) -> Result<(), ValidationFail> {
    // Preserve the stricter SoraFS confidentiality gates independently of the
    // mandatory native account/global read policy and the pluggable executor.
    if latest_block.is_none_or(BlockHeader::is_genesis) {
        return Ok(());
    }
    let QueryRequest::Singular(query) = query else {
        return Ok(());
    };

    match query {
        SingularQueryBox::FindSorafsOrderbookPolicy(_)
        | SingularQueryBox::FindSorafsOrderbookOrderById(_)
        | SingularQueryBox::FindSorafsOrderbookCancellationByOrderId(_)
        | SingularQueryBox::FindSorafsOrderbookReceiptById(_)
        | SingularQueryBox::FindSorafsOrderbookTradeById(_)
        | SingularQueryBox::FindSorafsOrderbookChannelById(_)
        | SingularQueryBox::FindSorafsOrderbookStatus(_)
        | SingularQueryBox::FindSorafsOrderbookOrders(_)
        | SingularQueryBox::FindSorafsOrderbookReceipts(_)
        | SingularQueryBox::FindSorafsOrderbookTrades(_)
        | SingularQueryBox::FindSorafsOrderbookChannels(_)
        | SingularQueryBox::FindSorafsOrderbookEvents(_) => {
            let can_set_pricing: Permission =
                executor_permission::sorafs::CanSetSorafsPricing.into();
            let can_complete_orders: Permission =
                executor_permission::sorafs::CanCompleteSorafsReplicationOrder.into();
            if authority_has_permission(world, authority, &can_set_pricing)?
                || authority_has_permission(world, authority, &can_complete_orders)?
            {
                Ok(())
            } else {
                Err(ValidationFail::NotPermitted(
                    "Can't read authoritative SoraFS orderbook state".to_owned(),
                ))
            }
        }
        SingularQueryBox::FindSorafsReservePolicy(_)
        | SingularQueryBox::FindSorafsReserveProviderById(_)
        | SingularQueryBox::FindSorafsReserveMovementById(_)
        | SingularQueryBox::FindSorafsReserveAppealById(_)
        | SingularQueryBox::FindSorafsReserveProviders(_)
        | SingularQueryBox::FindSorafsReserveMovements(_)
        | SingularQueryBox::FindSorafsReserveAppeals(_)
        | SingularQueryBox::FindSorafsReserveEvents(_) => {
            let can_set_reserve_policy: Permission =
                executor_permission::sorafs::CanSetSorafsReservePolicy.into();
            if authority_has_permission(world, authority, &can_set_reserve_policy)? {
                Ok(())
            } else {
                Err(ValidationFail::NotPermitted(
                    "Can't read authoritative SoraFS reserve state".to_owned(),
                ))
            }
        }
        SingularQueryBox::FindSorafsReputationJournalAuthorityPolicy(_) => {
            let can_manage_reputation_policy: Permission =
                executor_permission::sorafs::CanManageSorafsReputationJournalPolicy.into();
            let can_record_reputation: Permission =
                executor_permission::sorafs::CanRecordSorafsReputationJournal.into();
            let can_resolve_dispute: Permission =
                executor_permission::sorafs::CanResolveSorafsCapacityDispute.into();
            if authority_has_permission(world, authority, &can_manage_reputation_policy)?
                || authority_has_permission(world, authority, &can_record_reputation)?
                || authority_has_permission(world, authority, &can_resolve_dispute)?
            {
                Ok(())
            } else {
                Err(ValidationFail::NotPermitted(
                    "Can't read the active authoritative SoraFS reputation-journal authority policy"
                        .to_owned(),
                ))
            }
        }
        SingularQueryBox::FindSorafsModerationJurorEligibility(query) => {
            let can_manage_moderation: Permission =
                executor_permission::sorafs::CanManageSorafsModeration.into();
            if authority == &query.juror
                || authority_has_permission(world, authority, &can_manage_moderation)?
            {
                Ok(())
            } else {
                Err(ValidationFail::NotPermitted(
                    "Can't read another juror's moderation PoP eligibility record".to_owned(),
                ))
            }
        }
        SingularQueryBox::FindSorafsModerationSnapshot(_) => {
            let can_manage_moderation: Permission =
                executor_permission::sorafs::CanManageSorafsModeration.into();
            if authority_has_permission(world, authority, &can_manage_moderation)? {
                Ok(())
            } else {
                Err(ValidationFail::NotPermitted(
                    "Can't read the complete authoritative SoraFS moderation snapshot".to_owned(),
                ))
            }
        }
        _ => Ok(()),
    }
}

fn encode_executor_input<T: Encode>(payload: &T) -> Result<Vec<u8>, ValidationFail> {
    let payload_bytes = payload.encode();
    let total_len = EXECUTOR_LENGTH_PREFIX_BYTES
        .checked_add(payload_bytes.len())
        .and_then(|len| u64::try_from(len).ok())
        .ok_or_else(|| {
            ValidationFail::InternalError(
                "executor input length exceeds the fixed u64 framing domain".to_owned(),
            )
        })?;
    let mut bytes = Vec::with_capacity(
        usize::try_from(total_len).expect("executor input length originated as usize"),
    );
    bytes.extend_from_slice(&total_len.to_le_bytes());
    bytes.extend_from_slice(&payload_bytes);
    Ok(bytes)
}

fn executor_output_payload<'ivm>(
    ivm: &'ivm IVM,
    ret_ptr: u64,
    output_kind: &str,
) -> Result<&'ivm [u8], ValidationFail> {
    let returned_len = ivm.memory.load_u64(ret_ptr).map_err(|error| {
        ValidationFail::InternalError(format!(
            "executor {output_kind} length prefix is not readable: {error}"
        ))
    })?;
    if returned_len < EXECUTOR_LENGTH_PREFIX_BYTES_U64 {
        return Err(ValidationFail::InternalError(format!(
            "executor {output_kind} is shorter than its fixed u64 length prefix"
        )));
    }
    if returned_len > MAX_EXECUTOR_OUTPUT_BYTES {
        return Err(ValidationFail::InternalError(format!(
            "executor {output_kind} length exceeds the {MAX_EXECUTOR_OUTPUT_BYTES}-byte limit"
        )));
    }

    let framed = ivm
        .memory
        .load_region(ret_ptr, returned_len)
        .map_err(|error| {
            ValidationFail::InternalError(format!(
                "executor {output_kind} is not fully readable: {error}"
            ))
        })?;
    Ok(&framed[EXECUTOR_LENGTH_PREFIX_BYTES..])
}

#[cfg(test)]
pub(crate) fn build_program_from_encoded_result(result_bytes: &[u8]) -> Vec<u8> {
    ivm::prebuilt_fixtures::build_encoded_result_program(result_bytes)
}

#[cfg(test)]
mod encoded_result_program_tests {
    use super::*;

    #[test]
    fn encoded_result_program_is_admitted_and_copies_exact_bytes() {
        let result = [0xde, 0xad, 0xbe, 0xef, 0x42];
        let program = build_program_from_encoded_result(&result);
        let parsed = ivm::ProgramMetadata::parse(&program).expect("program metadata parses");
        assert!(
            parsed
                .literal_section
                .is_some_and(|literals| literals.count > 0),
            "encoded bytes must live in authenticated typed literals"
        );

        let mut vm = ivm::IVM::new(1_000_000);
        vm.load_program(&program)
            .expect("encoded-result program passes strict admission");
        vm.set_register(10, ivm::Memory::OUTPUT_START);
        vm.run().expect("encoded-result program runs");

        let output = vm.read_output_used();
        assert_eq!(
            u64::from_le_bytes(output[..8].try_into().expect("fixed u64 prefix")),
            8 + u64::try_from(result.len()).expect("bounded result length")
        );
        assert_eq!(&output[8..8 + result.len()], result);
    }

    #[test]
    fn executor_input_framing_uses_a_fixed_u64_prefix() {
        let payload = 42_u64;
        let payload_bytes = payload.encode();
        let framed = encode_executor_input(&payload).expect("frame executor input");
        assert_eq!(EXECUTOR_LENGTH_PREFIX_BYTES, 8);
        assert_eq!(
            u64::from_le_bytes(framed[..8].try_into().expect("fixed u64 prefix")),
            u64::try_from(8 + payload_bytes.len()).expect("bounded framed length")
        );
        assert_eq!(&framed[8..], payload_bytes);
    }
}

#[cfg(test)]
fn generate_verdict_program(verdict: &Result<(), ValidationFail>) -> Vec<u8> {
    let verdict_bytes = verdict.encode();
    build_program_from_encoded_result(&verdict_bytes)
}

/// Build a user executor that rejects every validation request with a stable message.
#[cfg(test)]
pub(crate) fn denying_executor_for_testing(message: &str) -> Executor {
    let verdict = Err(ValidationFail::NotPermitted(message.to_owned()));
    let bytecode = generate_verdict_program(&verdict);
    let raw = data_model_executor::Executor::new(
        iroha_data_model::transaction::executable::IvmBytecode::from_compiled(bytecode),
    );
    Executor::UserProvided(LoadedExecutor::load(raw).expect("load deny-all test executor"))
}

const SORA_V2_CLAIM_TX_HASH_METADATA_KEY: &str = "sora_v2_claim_tx_hash";
const SORA_NEXUS_CLAIM_RECIPIENT_METADATA_KEY: &str = "sora_nexus_claim_recipient";
/// Execute a single instruction in a detached overlay, recording only the state deltas.
///
/// This helper is used by the parallel validator to pre-apply side-effect-free
/// instructions without borrowing a live `StateBlock`. Unsupported instructions
/// return `ValidationFail::InternalError` so the caller can conservatively fall back
/// to sequential execution.
#[allow(clippy::too_many_lines)]
pub(crate) fn execute_instruction_detached(
    authority: &AccountId,
    instruction: &iroha_data_model::isi::InstructionBox,
    delta: &mut crate::state::DetachedStateTransactionDelta,
) -> Result<(), ValidationFail> {
    use iroha_data_model::isi::{
        BurnBox, GrantBox, MintBox, RegisterBox, RemoveKeyValueBox, RevokeBox, SetKeyValueBox,
        TransferBox, UnregisterBox,
    };

    if mutates_contract_deployment_permission(instruction) {
        return Err(ValidationFail::InternalError(
            "detached: CanRegisterSmartContractCode permission mutation requires the sequential consensus gate"
                .to_owned(),
        ));
    }

    let any = instruction.as_any();

    // These mutations all depend on live ownership, permission, reserved-key, or
    // trigger state. A detached delta has no authoritative world view, so recording
    // them here would bypass the Initial executor's consensus authorization. Force
    // the caller onto the sequential path instead.
    if any.downcast_ref::<SetKeyValueBox>().is_some()
        || any.downcast_ref::<RemoveKeyValueBox>().is_some()
        || any.downcast_ref::<MintBox>().is_some()
        || any.downcast_ref::<BurnBox>().is_some()
        || any
            .downcast_ref::<iroha_data_model::isi::SetParameter>()
            .is_some()
        || any
            .downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
            .is_some()
    {
        return Err(ValidationFail::InternalError(
            "detached: live authorization requires sequential execution".to_owned(),
        ));
    }

    // Transfers
    if let Some(tb) = any.downcast_ref::<TransferBox>() {
        match tb {
            TransferBox::Asset(t) => {
                if t.source.account() != authority {
                    return Err(ValidationFail::InternalError(
                        "detached: delegated asset transfer requires sequential authorization"
                            .to_owned(),
                    ));
                }
                let src = t.source.clone();
                let qty = t.object.clone();
                delta.transfer_asset(src, t.destination.clone(), qty);
            }
            TransferBox::Domain(_) | TransferBox::AssetDefinition(_) | TransferBox::Nft(_) => {
                return Err(ValidationFail::InternalError(
                    "detached: ownership transfer requires sequential authorization".to_owned(),
                ));
            }
        }
        return Ok(());
    }

    // Registration and removal depend on live ownership and permission state.
    if let Some(rb) = any.downcast_ref::<RegisterBox>() {
        match rb {
            RegisterBox::Peer(_) => {}
            RegisterBox::Domain(_)
            | RegisterBox::Account(_)
            | RegisterBox::AssetDefinition(_)
            | RegisterBox::Nft(_)
            | RegisterBox::Role(_)
            | RegisterBox::Trigger(_) => {}
        }
        return Err(ValidationFail::InternalError(
            "detached: registration requires sequential authorization".to_owned(),
        ));
    }
    if let Some(ub) = any.downcast_ref::<UnregisterBox>() {
        match ub {
            UnregisterBox::Peer(_) => {}
            UnregisterBox::Domain(_)
            | UnregisterBox::Account(_)
            | UnregisterBox::AssetDefinition(_)
            | UnregisterBox::Nft(_)
            | UnregisterBox::Role(_)
            | UnregisterBox::Trigger(_) => {}
        }
        return Err(ValidationFail::InternalError(
            "detached: removal requires sequential authorization".to_owned(),
        ));
    }

    // Permission and role mutation depends on live authority, ownership, and role state.
    // Never pre-apply it to a detached delta: force the sequential executor path so the
    // same consensus authorization is evaluated for every scheduling profile.
    if any.downcast_ref::<GrantBox>().is_some() || any.downcast_ref::<RevokeBox>().is_some() {
        return Err(ValidationFail::InternalError(
            "detached: permission and role mutation requires sequential authorization".to_owned(),
        ));
    }

    // Unknown instruction kind – signal fallback
    Err(ValidationFail::InternalError(
        "detached: unsupported instruction".to_owned(),
    ))
}

/// Executor that verifies that operation is valid and executes it.
///
/// Executing is done in order to verify dependent instructions in transaction.
/// Can be upgraded with [`Upgrade`](iroha_data_model::isi::Upgrade) instruction.
#[derive(Debug, Default, Clone)]
pub enum Executor {
    /// Initial executor with minimal built-in permission checks for critical instructions.
    #[default]
    Initial,
    /// User-provided executor with arbitrary logic.
    UserProvided(LoadedExecutor),
}

/// Execution profile applied when running native ISIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstructionExecutionProfile {
    /// Full runtime behaviour (logging, telemetry, and policy hooks).
    #[default]
    Runtime,
    /// Lightweight execution for benchmarks/tests lacking a global logger.
    Bench,
}

impl JsonSerializeTrait for Executor {
    fn json_serialize(&self, out: &mut String) {
        let bytes =
            executor_norito::to_bytes(self).unwrap_or_else(|e| panic!("norito encode failed: {e}"));
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        out.push('{');
        json::write_json_string("norito", out);
        out.push(':');
        json::write_json_string(&encoded, out);
        out.push('}');
    }
}

impl JsonDeserializeTrait for Executor {
    fn json_deserialize(parser: &mut json::Parser<'_>) -> Result<Self, json::Error> {
        let value = json::Value::json_deserialize(parser)?;
        parse_executor_value(value)
    }
}

fn parse_executor_value(value: json::Value) -> Result<Executor, json::Error> {
    match value {
        json::Value::Object(mut map) => {
            if let Some(inner) = map.remove("norito").or_else(|| map.remove("bytes")) {
                let bytes = decode_executor_bytes(inner, "norito")?;
                return executor_norito::from_bytes(&bytes).map_err(json::Error::Message);
            }

            if !map.is_empty() {
                for key in map.keys() {
                    trace!(target: "executor::deserialize", field = %key, "ignoring unknown executor field");
                }
            }
            Err(json::Error::Message(
                "invalid executor object: expected {\"norito\": ...}".into(),
            ))
        }
        json::Value::String(s) => {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(s)
                .map_err(|e| json::Error::Message(e.to_string()))?;
            executor_norito::from_bytes(&bytes).map_err(json::Error::Message)
        }
        other => Err(json::Error::Message(format!(
            "invalid executor JSON: expected object or string, got {other:?}"
        ))),
    }
}

fn decode_executor_bytes(value: json::Value, context: &str) -> Result<Vec<u8>, json::Error> {
    match value {
        json::Value::String(s) => {
            base64::engine::general_purpose::STANDARD
                .decode(s)
                .map_err(|e| json::Error::InvalidField {
                    field: context.into(),
                    message: e.to_string(),
                })
        }
        json::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let byte = v
                    .as_u64()
                    .and_then(|byte| u8::try_from(byte).ok())
                    .ok_or_else(|| json::Error::InvalidField {
                        field: context.into(),
                        message: "expected byte in range 0..=255".into(),
                    })?;
                out.push(byte);
            }
            Ok(out)
        }
        other => Err(json::Error::InvalidField {
            field: context.into(),
            message: format!("expected base64 string or byte array, got {other:?}"),
        }),
    }
}

fn convert_volatility_bucket(volatility: GasVolatility) -> VolatilityBucket {
    match volatility {
        GasVolatility::Stable => VolatilityBucket::Stable,
        GasVolatility::Elevated => VolatilityBucket::Elevated,
        GasVolatility::Dislocated => VolatilityBucket::Dislocated,
    }
}

fn execute_system_fee_instruction(
    instr: DMInstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    let previous_tx_dataspace_id = state_transaction.current_dataspace_id;
    let previous_world_dataspace_id = state_transaction.world.current_dataspace_id;
    state_transaction.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    state_transaction.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    let result = instr.execute(authority, state_transaction);
    state_transaction.current_dataspace_id = previous_tx_dataspace_id;
    state_transaction.world.current_dataspace_id = previous_world_dataspace_id;
    result
}

fn execute_gas_fee_transfer_instruction(
    definition: &AssetDefinition,
    instr: DMInstructionBox,
    authority: &AccountId,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<(), InstructionExecutionError> {
    if definition.balance_scope_policy() == AssetBalancePolicy::Global {
        execute_system_fee_instruction(instr, authority, state_transaction)
    } else {
        instr.execute(authority, state_transaction)
    }
}

fn metadata_string(metadata: &Metadata, key: &str) -> Option<String> {
    metadata
        .get(key)
        .and_then(|raw| raw.try_into_any_norito::<String>().ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn should_charge_pipeline_gas_asset(
    skip_nexus_fee: bool,
    nexus_enabled: bool,
    nexus_fees: &NexusFees,
    gas_asset_opt: &Option<String>,
) -> bool {
    !skip_nexus_fee
        && gas_asset_opt.is_some()
        && (!nexus_enabled || nexus_fees.per_gas_unit_fee.is_zero())
}

fn is_sora_v2_tx_hash_literal(value: &str) -> bool {
    let hex = value.strip_prefix("0x").unwrap_or(value);
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn account_literal_matches(
    world: &impl WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    literal: &str,
    expected: &AccountId,
    now_ms: u64,
) -> bool {
    if let Ok(canonical) = AccountId::canonicalize(literal)
        && expected
            .canonical_i105()
            .ok()
            .as_deref()
            .is_some_and(|expected| expected == canonical)
    {
        return true;
    }

    crate::block::parse_account_literal_with_world(world, dataspace_catalog, literal, now_ms)
        .as_ref()
        .is_some_and(|account| account == expected)
}

fn successful_claim_fee_authority_allowed(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    authority: &AccountId,
    now_ms: u64,
) -> bool {
    nexus
        .fees
        .successful_claim_fee_exempt_authorities
        .iter()
        .map(String::as_str)
        .map(str::trim)
        .filter(|literal| !literal.is_empty())
        .any(|literal| {
            account_literal_matches(world, world.dataspace_catalog(), literal, authority, now_ms)
        })
}

fn successful_claim_fee_exempt_instructions(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    authority: &AccountId,
    metadata: &Metadata,
    instructions: &[InstructionBox],
    observation_time_ms: u64,
) -> bool {
    if !successful_claim_fee_authority_allowed(world, nexus, authority, observation_time_ms) {
        return false;
    }

    let Some(claim_tx_hash) = metadata_string(metadata, SORA_V2_CLAIM_TX_HASH_METADATA_KEY) else {
        return false;
    };
    if !is_sora_v2_tx_hash_literal(&claim_tx_hash) {
        return false;
    }

    let Some(recipient) = metadata_string(metadata, SORA_NEXUS_CLAIM_RECIPIENT_METADATA_KEY)
        .and_then(|literal| {
            parse_account_id_literal(
                world,
                world.dataspace_catalog(),
                &literal,
                observation_time_ms,
            )
        })
    else {
        return false;
    };

    let Some(asset_def) = crate::block::parse_asset_definition_literal_with_world(
        world,
        &nexus.fees.fee_asset_id,
        observation_time_ms,
    ) else {
        return false;
    };

    let [instruction] = instructions else {
        return false;
    };

    let Some(mint) = instruction.as_any().downcast_ref::<MintBox>() else {
        return false;
    };

    match mint {
        MintBox::Asset(mint) => {
            mint.destination.account() == &recipient
                && mint.destination.definition() == &asset_def
                && !mint.object.is_zero()
        }
        MintBox::TriggerRepetitions(_) => false,
    }
}

fn successful_claim_fee_exempt_transaction(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    transaction: &SignedTransaction,
    observation_time_ms: u64,
) -> bool {
    successful_claim_fee_exempt_payload(world, nexus, transaction.payload(), observation_time_ms)
}

fn successful_claim_fee_exempt_payload(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    payload: &TransactionPayload,
    observation_time_ms: u64,
) -> bool {
    let Executable::Instructions(instructions) = &payload.instructions else {
        return false;
    };
    successful_claim_fee_exempt_instructions(
        world,
        nexus,
        &payload.authority,
        &payload.metadata,
        instructions.as_ref(),
        observation_time_ms,
    )
}

fn nexus_protocol_fee_exempt_instruction(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    any.downcast_ref::<iroha_data_model::isi::nexus::RegisterVerifiedLaneRelay>()
        .is_some()
        || any
            .downcast_ref::<
                iroha_data_model::isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
            >()
            .is_some()
}

fn nexus_fee_exempt_instruction(instruction: &InstructionBox) -> bool {
    nexus_protocol_fee_exempt_instruction(instruction)
}

fn nexus_fee_exempt_instructions(instructions: &[InstructionBox]) -> bool {
    !instructions.is_empty() && instructions.iter().all(nexus_fee_exempt_instruction)
}

fn nexus_fee_exempt_transaction(transaction: &SignedTransaction) -> bool {
    nexus_fee_exempt_payload(transaction.payload())
}

fn nexus_fee_exempt_payload(payload: &TransactionPayload) -> bool {
    let Executable::Instructions(instructions) = &payload.instructions else {
        return false;
    };
    nexus_fee_exempt_instructions(instructions.as_ref())
}

fn fee_exempt_payload(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    payload: &TransactionPayload,
    observation_time_ms: u64,
) -> bool {
    nexus_fee_exempt_payload(payload)
        || successful_claim_fee_exempt_payload(world, nexus, payload, observation_time_ms)
}

fn fee_exempt_transaction(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    transaction: &SignedTransaction,
    observation_time_ms: u64,
) -> bool {
    nexus_fee_exempt_transaction(transaction)
        || successful_claim_fee_exempt_transaction(world, nexus, transaction, observation_time_ms)
}

/// Transaction-scoped authorization for the sole deployment self-bootstrap exception.
///
/// The private fields bind the authorization to the exact signed instruction sequence and
/// authority that were checked against the pre-transaction world. Callers must validate the
/// complete sequence before executing index zero; the indexed predicate below then confines the
/// bypass to the canonical grant at index one.
#[derive(Debug)]
pub(crate) struct ContractDeploymentSelfBootstrapAuthorization {
    authority: AccountId,
    instructions: Box<[InstructionBox]>,
}

impl ContractDeploymentSelfBootstrapAuthorization {
    /// Derive an authorization from an exact signed plain transaction and pre-transaction world.
    pub(crate) fn derive(
        world: &impl WorldReadOnly,
        authority: &AccountId,
        transaction: &SignedTransaction,
    ) -> Option<Self> {
        if transaction.authority() != authority {
            return None;
        }
        let Executable::Instructions(instructions) = transaction.instructions() else {
            return None;
        };
        if world.account(authority).is_ok() {
            return None;
        }
        if instructions.iter().any(|instruction| {
            instruction
                .as_any()
                .is::<iroha_data_model::isi::smart_contract_code::CommitContractDeployment>()
        }) {
            // Atomic deployment consumes a nonce owned by an account that existed before the
            // transaction. Never extend the upload-only bootstrap exception to this instruction.
            return None;
        }

        let Some([register, grant, deployment]) = instructions.get(..3) else {
            return None;
        };
        let Some(RegisterBox::Account(register)) = register.as_any().downcast_ref::<RegisterBox>()
        else {
            return None;
        };
        let account = register.object();
        if account.id() != authority
            || !account.metadata.is_empty()
            || account.label.is_some()
            || account.uaid.is_some()
            || !account.opaque_ids.is_empty()
        {
            return None;
        }

        if !is_exact_contract_deployment_self_grant(authority, grant) {
            return None;
        }

        let deployment_is_allowed = deployment
            .as_any()
            .downcast_ref::<UploadSmartContractCodeChunk>()
            .is_some_and(|upload| *upload.chunk_index() == 0)
            || deployment.as_any().is::<RegisterSmartContractCode>();
        if !deployment_is_allowed {
            return None;
        }

        Some(Self {
            authority: authority.clone(),
            instructions: instructions.iter().cloned().collect(),
        })
    }

    /// Verify that the executable about to run is the exact signed sequence that was authorized.
    pub(crate) fn validate_instruction_sequence(
        &self,
        authority: &AccountId,
        instructions: &[InstructionBox],
    ) -> Result<(), ValidationFail> {
        if authority != &self.authority || instructions != self.instructions.as_ref() {
            return Err(ValidationFail::InternalError(
                "contract deployment bootstrap executable diverged from its signed authorization"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    fn allows_indexed_grant(
        &self,
        authority: &AccountId,
        instruction_index: usize,
        instruction: &InstructionBox,
    ) -> bool {
        instruction_index == 1
            && authority == &self.authority
            && self.instructions.get(instruction_index) == Some(instruction)
            && is_exact_contract_deployment_self_grant(authority, instruction)
    }
}

/// Recognize the sole plain-transaction prefix that may bootstrap deployment authority.
///
/// The account lookup is deliberately performed before the first instruction executes. This
/// keeps the exception unavailable to existing accounts and to IVM-produced instruction
/// overlays, while allowing Torii to atomically create a previously unknown transaction
/// authority and stage the first native code-upload chunk.
#[cfg(test)]
fn allows_contract_deployment_self_bootstrap(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transaction: &SignedTransaction,
) -> bool {
    ContractDeploymentSelfBootstrapAuthorization::derive(world, authority, transaction).is_some()
}

fn is_exact_contract_deployment_self_grant(
    authority: &AccountId,
    instruction: &InstructionBox,
) -> bool {
    let expected_permission: Permission =
        executor_permission::smart_contract::CanRegisterSmartContractCode.into();
    matches!(
        extract_permission_or_role_mutation(instruction),
        Some(PermissionOrRoleMutation::AccountPermission {
            permission,
            destination,
            is_revoke: false,
        }) if destination == authority && permission == &expected_permission
    )
}

#[derive(Clone, Copy)]
enum PermissionOrRoleMutation<'a> {
    AccountPermission {
        permission: &'a Permission,
        destination: &'a AccountId,
        is_revoke: bool,
    },
    AccountRole {
        role: &'a RoleId,
    },
    RolePermission {
        permission: &'a Permission,
        role: &'a RoleId,
    },
}

fn extract_permission_or_role_mutation(
    instruction: &InstructionBox,
) -> Option<PermissionOrRoleMutation<'_>> {
    fn from_grant(grant: &GrantBox) -> PermissionOrRoleMutation<'_> {
        match grant {
            GrantBox::Permission(grant) => PermissionOrRoleMutation::AccountPermission {
                permission: grant.object(),
                destination: grant.destination(),
                is_revoke: false,
            },
            GrantBox::Role(grant) => PermissionOrRoleMutation::AccountRole {
                role: grant.object(),
            },
            GrantBox::RolePermission(grant) => PermissionOrRoleMutation::RolePermission {
                permission: grant.object(),
                role: grant.destination(),
            },
        }
    }

    fn from_revoke(revoke: &RevokeBox) -> PermissionOrRoleMutation<'_> {
        match revoke {
            RevokeBox::Permission(revoke) => PermissionOrRoleMutation::AccountPermission {
                permission: revoke.object(),
                destination: revoke.destination(),
                is_revoke: true,
            },
            RevokeBox::Role(revoke) => PermissionOrRoleMutation::AccountRole {
                role: revoke.object(),
            },
            RevokeBox::RolePermission(revoke) => PermissionOrRoleMutation::RolePermission {
                permission: revoke.object(),
                role: revoke.destination(),
            },
        }
    }

    let any = instruction.as_any();
    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return Some(from_grant(grant));
    }
    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return Some(from_revoke(revoke));
    }
    if let Some(grant) = any.downcast_ref::<Grant<Permission, Account>>() {
        return Some(PermissionOrRoleMutation::AccountPermission {
            permission: grant.object(),
            destination: grant.destination(),
            is_revoke: false,
        });
    }
    if let Some(revoke) = any.downcast_ref::<Revoke<Permission, Account>>() {
        return Some(PermissionOrRoleMutation::AccountPermission {
            permission: revoke.object(),
            destination: revoke.destination(),
            is_revoke: true,
        });
    }
    if let Some(grant) = any.downcast_ref::<Grant<RoleId, Account>>() {
        return Some(PermissionOrRoleMutation::AccountRole {
            role: grant.object(),
        });
    }
    if let Some(revoke) = any.downcast_ref::<Revoke<RoleId, Account>>() {
        return Some(PermissionOrRoleMutation::AccountRole {
            role: revoke.object(),
        });
    }
    if let Some(grant) = any.downcast_ref::<Grant<Permission, Role>>() {
        return Some(PermissionOrRoleMutation::RolePermission {
            permission: grant.object(),
            role: grant.destination(),
        });
    }
    any.downcast_ref::<Revoke<Permission, Role>>()
        .map(|revoke| PermissionOrRoleMutation::RolePermission {
            permission: revoke.object(),
            role: revoke.destination(),
        })
}

fn mutates_contract_deployment_permission(instruction: &InstructionBox) -> bool {
    matches!(
        extract_permission_or_role_mutation(instruction),
        Some(
            PermissionOrRoleMutation::AccountPermission { permission, .. }
                | PermissionOrRoleMutation::RolePermission { permission, .. }
        ) if permission.name() == "CanRegisterSmartContractCode"
    )
}

fn ensure_contract_deployment_permission_mutation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    instruction: &InstructionBox,
) -> Result<(), ValidationFail> {
    let is_genesis =
        state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty();
    if !is_genesis && mutates_contract_deployment_permission(instruction) {
        return Err(ValidationFail::NotPermitted(
            "granting or revoking CanRegisterSmartContractCode is only allowed inside the genesis block or the exact missing-authority deployment bootstrap"
                .to_owned(),
        ));
    }
    Ok(())
}

fn ensure_contract_runtime_permission_mutation_allowed(
    authority: &AccountId,
    instruction: &InstructionBox,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> Result<(), ValidationFail> {
    let Some(context) = contract_runtime_context else {
        return Ok(());
    };

    let mutation = extract_permission_or_role_mutation(instruction);
    let mutates_role = extract_register_role(instruction).is_some()
        || extract_unregister_role(instruction).is_some()
        || matches!(
            mutation,
            Some(
                PermissionOrRoleMutation::AccountRole { .. }
                    | PermissionOrRoleMutation::RolePermission { .. }
            )
        );
    if mutates_role {
        return Err(ValidationFail::NotPermitted(
            "deployed contracts may not register, unregister, or mutate role membership or role permissions"
                .to_owned(),
        ));
    }

    let Some(PermissionOrRoleMutation::AccountPermission { permission, .. }) = mutation else {
        return Ok(());
    };

    let scoped =
        executor_permission::smart_contract::CanInvokeContractEntrypoint::try_from(permission)
            .map_err(|_| {
                ValidationFail::NotPermitted(
            "deployed contracts may grant or revoke only exact CanInvokeContractEntrypoint tokens"
                .to_owned(),
        )
            })?;
    if authority != &context.contract_subject
        || scoped.contract != context.contract_address
        || scoped.contract.subject_id() != *authority
        || context.contract_address.subject_id() != context.contract_subject
        || scoped.entrypoint.is_empty()
        || scoped.entrypoint.trim() != scoped.entrypoint
    {
        return Err(ValidationFail::NotPermitted(
            "deployed contract permission mutation must be bound to its immutable subject, address, and a canonical selector"
                .to_owned(),
        ));
    }

    Ok(())
}

fn execute_contract_deployment_self_bootstrap_grant(
    authorization: &ContractDeploymentSelfBootstrapAuthorization,
    instruction_index: usize,
    authority: &AccountId,
    instruction: &InstructionBox,
    state_transaction: &mut StateTransaction<'_, '_>,
) -> Result<bool, ValidationFail> {
    if !authorization.allows_indexed_grant(authority, instruction_index, instruction) {
        return Ok(false);
    }

    crate::smartcontracts::isi::execute_borrowed_instruction(
        instruction,
        authority,
        state_transaction,
    )
    .map_err(ValidationFail::from)?;
    Ok(true)
}

fn parse_account_id_literal(
    world: &impl WorldReadOnly,
    dataspace_catalog: &iroha_data_model::nexus::DataSpaceCatalog,
    literal: &str,
    now_ms: u64,
) -> Option<AccountId> {
    crate::block::parse_account_literal_with_world(world, dataspace_catalog, literal, now_ms)
}

/// Deterministic reason a Nexus fee quote or admission check failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NexusFeeAdmissionError {
    /// The selected fee payer cannot satisfy deterministic admission.
    Rejected {
        /// Stable machine-readable rejection code.
        code: FeeRejectionCode,
        /// Human-readable diagnostic detail.
        reason: String,
    },
    /// Node or persisted fee configuration is invalid.
    ConfigInvalid(String),
}

impl NexusFeeAdmissionError {
    fn rejected(code: FeeRejectionCode, reason: impl Into<String>) -> Self {
        Self::Rejected {
            code,
            reason: reason.into(),
        }
    }

    fn sponsor(code: FeeRejectionCode, reason: impl Into<String>) -> Self {
        Self::rejected(code, reason)
    }

    /// Stable fee-admission denial code.
    pub const fn code(&self) -> FeeRejectionCode {
        match self {
            Self::Rejected { code, .. } => *code,
            Self::ConfigInvalid(_) => FeeRejectionCode::InvalidProgramConfiguration,
        }
    }

    /// Human-readable detail suitable for authorized diagnostics.
    pub fn reason(&self) -> &str {
        match self {
            Self::Rejected { reason, .. } | Self::ConfigInvalid(reason) => reason,
        }
    }
}

fn smart_contract_state_name(
    raw: String,
    context: &'static str,
) -> Result<StatePath, NexusFeeAdmissionError> {
    StatePath::from_str(&raw).map_err(|_| {
        NexusFeeAdmissionError::ConfigInvalid(format!(
            "invalid smart-contract state key: {context}"
        ))
    })
}

fn decode_verified_fee_sponsor_vault_allocation_state(
    payload: &[u8],
) -> Result<VerifiedFeeSponsorVaultAllocation, NexusFeeAdmissionError> {
    let json: Json = norito::decode_from_bytes(payload).map_err(|err| {
        NexusFeeAdmissionError::ConfigInvalid(format!(
            "verified fee sponsor vault allocation state decode failed: {err}"
        ))
    })?;
    norito::json::from_slice(json.get().as_bytes()).map_err(|err| {
        NexusFeeAdmissionError::ConfigInvalid(format!(
            "verified fee sponsor vault allocation JSON decode failed: {err}"
        ))
    })
}

fn fee_sponsor_vault_allocation_usage_state_key(
    lease_id: &iroha_crypto::Hash,
) -> Result<StatePath, NexusFeeAdmissionError> {
    smart_contract_state_name(
        VerifiedFeeSponsorVaultAllocation::usage_state_key_for(lease_id),
        "verified fee sponsor vault allocation usage",
    )
}

fn fee_sponsor_vault_allocation_settled_usage_state_key(
    lease_id: &iroha_crypto::Hash,
) -> Result<StatePath, NexusFeeAdmissionError> {
    smart_contract_state_name(
        VerifiedFeeSponsorVaultAllocation::settled_usage_state_key_for(lease_id),
        "settled verified fee sponsor vault allocation usage",
    )
}

fn fee_sponsor_vault_allocation_quantity_at(
    world: &impl WorldReadOnly,
    key: &StatePath,
) -> Result<Quantity, NexusFeeAdmissionError> {
    world.smart_contract_state().get(key).map_or_else(
        || Ok(Quantity::zero()),
        |payload| {
            norito::decode_from_bytes(payload).map_err(|err| {
                NexusFeeAdmissionError::ConfigInvalid(format!(
                    "verified fee sponsor vault allocation usage decode failed: {err}"
                ))
            })
        },
    )
}

fn fee_sponsor_vault_allocation_spent(
    world: &impl WorldReadOnly,
    lease_id: &iroha_crypto::Hash,
) -> Result<Quantity, NexusFeeAdmissionError> {
    let executed_key = fee_sponsor_vault_allocation_usage_state_key(lease_id)?;
    let settled_key = fee_sponsor_vault_allocation_settled_usage_state_key(lease_id)?;
    let executed = fee_sponsor_vault_allocation_quantity_at(world, &executed_key)?;
    let settled = fee_sponsor_vault_allocation_quantity_at(world, &settled_key)?;
    Ok(core::cmp::max(executed, settled))
}

fn select_fee_sponsor_relay_lease(
    world: &impl WorldReadOnly,
    program_id: &FeeSponsorProgramId,
    program_revision: u64,
    asset_definition_id: &AssetDefinitionId,
    route_dataspace_id: Option<DataSpaceId>,
    admission_height: u64,
    required: &Quantity,
) -> Result<(VerifiedFeeSponsorVaultAllocation, Quantity), NexusFeeAdmissionError> {
    let source_dataspace_id = route_dataspace_id.unwrap_or(DataSpaceId::UNIVERSAL);
    let mut candidates = Vec::new();
    for (key, payload) in world.smart_contract_state().iter() {
        if !key
            .to_string()
            .starts_with(VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX)
        {
            continue;
        }
        let record = decode_verified_fee_sponsor_vault_allocation_state(payload)?;
        let canonical_key = VerifiedFeeSponsorVaultAllocation::state_key_for(
            &record.program_id,
            &record.asset_definition_id,
            &record.lease_id,
        );
        if key.to_string() != canonical_key {
            return Err(NexusFeeAdmissionError::ConfigInvalid(format!(
                "verified fee sponsor vault allocation `{}` is stored under a non-canonical key",
                record.lease_id
            )));
        }
        if &record.program_id != program_id
            || record.program_revision != program_revision
            || &record.asset_definition_id != asset_definition_id
            || record.source_dataspace_id != source_dataspace_id
            || record.source_height > admission_height
            || record.verified_at_height > admission_height
            || record.expires_at_height < admission_height
        {
            continue;
        }
        let spent = fee_sponsor_vault_allocation_spent(world, &record.lease_id)?;
        let remaining = record
            .verified_allocation
            .checked_sub(&spent)
            .map_err(|_| {
                NexusFeeAdmissionError::ConfigInvalid(format!(
                    "verified fee sponsor vault allocation `{}` is overspent",
                    record.lease_id
                ))
            })?;
        if remaining >= *required {
            candidates.push((record, remaining));
        }
    }
    candidates.sort_by(|(left, _), (right, _)| left.lease_id.as_ref().cmp(right.lease_id.as_ref()));
    candidates.into_iter().next().ok_or_else(|| {
        NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::RelayCapacityUnavailable,
            format!(
                "no unexpired verified spend lease covers sponsor program `{program_id}` revision {program_revision}, route dataspace {}, asset `{asset_definition_id}`, and charge {required}",
                source_dataspace_id.as_u64(),
            ),
        )
    })
}

fn select_fee_sponsor_relay_leases(
    world: &impl WorldReadOnly,
    program_id: &FeeSponsorProgramId,
    program_revision: u64,
    route_dataspace_id: Option<DataSpaceId>,
    admission_height: u64,
    charges: &[FeeChargeBound],
) -> Result<BTreeMap<AssetDefinitionId, FeeSponsorRelayLeaseCapacity>, NexusFeeAdmissionError> {
    let mut required_by_asset = BTreeMap::<AssetDefinitionId, Quantity>::new();
    for charge in charges {
        let current = required_by_asset
            .get(&charge.asset_definition_id)
            .cloned()
            .unwrap_or_else(Quantity::zero);
        required_by_asset.insert(
            charge.asset_definition_id.clone(),
            checked_quantity_add(&current, &charge.max_bound, "relay spend-lease charge")?,
        );
    }

    let mut selections = BTreeMap::new();
    for (asset_definition_id, required) in required_by_asset {
        let (record, remaining) = select_fee_sponsor_relay_lease(
            world,
            program_id,
            program_revision,
            &asset_definition_id,
            route_dataspace_id,
            admission_height,
            &required,
        )?;
        selections.insert(
            asset_definition_id,
            FeeSponsorRelayLeaseCapacity {
                lease_id: record.lease_id,
                remaining,
            },
        );
    }
    Ok(selections)
}

/// Reject account-paid receipt settlement until authority balances have an
/// authenticated source-lock protocol equivalent to sponsor spend leases.
///
/// TODO: Enable authority-paid receipt settlement only after introducing a
/// proof-bound authority spend lease that admission, reservations, execution,
/// and merge settlement all consume atomically.
fn reject_authority_lane_relay_burn_fee(payer: &AccountId) -> Result<(), NexusFeeAdmissionError> {
    Err(NexusFeeAdmissionError::rejected(
        FeeRejectionCode::RelayCapacityUnavailable,
        format!(
            "receipt-settled Nexus fees cannot charge authority payer `{payer}` without an authenticated authority spend lease; select one exact active fee sponsor program and sign its exact active revision"
        ),
    ))
}

fn validation_fail_to_nexus_fee_admission_error(err: ValidationFail) -> NexusFeeAdmissionError {
    match err {
        ValidationFail::InternalError(reason) => NexusFeeAdmissionError::ConfigInvalid(reason),
        other => {
            NexusFeeAdmissionError::rejected(FeeRejectionCode::InvalidFeeIntent, other.to_string())
        }
    }
}

fn nexus_fee_admission_error_to_validation_fail(err: NexusFeeAdmissionError) -> ValidationFail {
    match err {
        NexusFeeAdmissionError::Rejected { reason, .. } => ValidationFail::NotPermitted(reason),
        NexusFeeAdmissionError::ConfigInvalid(reason) => ValidationFail::InternalError(reason),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FeeSponsorOperation {
    NativeInstruction {
        wire_id: String,
        asset_definition_id: Option<AssetDefinitionId>,
    },
    Multisig {
        operation: FeeSponsorMultisigOperation,
        account_id: AccountId,
    },
    ContractCall {
        contract_address: iroha_data_model::smart_contract::ContractAddress,
        code_hash: iroha_crypto::Hash,
        entrypoint: String,
    },
    Ivm {
        code_hash: iroha_crypto::Hash,
        proved: bool,
    },
}

/// One deterministic fee component quoted by Core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeeChargeBound {
    /// Fee component represented by this bound.
    pub kind: FeeChargeKind,
    /// Canonical asset in which the component is charged.
    pub asset_definition_id: AssetDefinitionId,
    /// Deterministic maximum charge for the supplied payload and state.
    pub max_bound: Quantity,
}

/// Remaining capacity for one program asset at the observed state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeeSponsorCapacity {
    /// Current isolated program-vault balance.
    pub vault_balance: Quantity,
    /// Balance that must remain after the charge.
    pub reserve_floor: Quantity,
    /// Capacity remaining in the observed block window before this quote.
    pub block_remaining: Quantity,
    /// Capacity remaining in the observed program epoch before this quote.
    pub program_epoch_remaining: Quantity,
    /// Capacity remaining for this beneficiary epoch before this quote.
    pub beneficiary_epoch_remaining: Quantity,
}

/// Exact proof-bound spend lease selected for one sponsored fee asset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeeSponsorRelayLeaseCapacity {
    /// Canonical lease selected for the program revision, asset, and route.
    pub lease_id: iroha_crypto::Hash,
    /// Remaining verified allocation on the lease before this quote.
    pub remaining: Quantity,
}

/// Read-only deterministic fee quote shared by queue admission and Torii.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeeAdmissionQuote {
    /// Deterministic charge bounds, canonically ordered by component.
    pub charges: Vec<FeeChargeBound>,
    /// Exact account or isolated program vault selected by the payload.
    pub debit_source: FeeDebitSource,
    /// Active immutable sponsor revision, when sponsored.
    pub program_revision: Option<u64>,
    /// Canonically selected proof-bound spend lease for each sponsored fee asset.
    ///
    /// This map is populated only for receipt-lane settlement. All charge
    /// components using the same asset share one selection and consume its
    /// aggregate maximum.
    pub relay_leases: BTreeMap<AssetDefinitionId, FeeSponsorRelayLeaseCapacity>,
    /// Per-asset sponsor capacity snapshot, empty for authority payment.
    pub capacities: BTreeMap<AssetDefinitionId, FeeSponsorCapacity>,
    /// Exact authority balance buckets observed for account-paid charges.
    ///
    /// Keys include global versus dataspace-restricted scope so queue
    /// reservations cannot overbook two components against the same bucket.
    pub authority_balances: BTreeMap<AssetId, Quantity>,
    /// Exact authority balance bucket selected for each charge component.
    pub authority_charge_assets: BTreeMap<FeeChargeKind, AssetId>,
}

/// Unsigned quote result with the exact fee intent that should be signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeeAdmissionDraftQuote {
    /// Admission result for the returned signature-bound intent.
    pub quote: FeeAdmissionQuote,
    /// Exact payer selection, revision, gas limit, assets, and charge maxima to sign.
    pub recommended_intent: FeePaymentIntent,
}

#[derive(Clone, Debug)]
struct ResolvedSponsorProgram {
    id: FeeSponsorProgramId,
    revision: FeeSponsorProgramRevision,
}

fn fee_sponsor_asset_transfer_definition_id(
    instruction: &InstructionBox,
) -> Option<AssetDefinitionId> {
    let any = instruction.as_any();
    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        return match transfer {
            TransferBox::Asset(transfer) => Some(transfer.source.definition().clone()),
            TransferBox::Domain(_) | TransferBox::AssetDefinition(_) | TransferBox::Nft(_) => None,
        };
    }
    any.downcast_ref::<Transfer<Asset, Quantity, Account>>()
        .map(|transfer| transfer.source.definition().clone())
}

fn fee_sponsor_instruction_operation(
    instruction: &InstructionBox,
) -> Result<FeeSponsorOperation, NexusFeeAdmissionError> {
    if let Ok(multisig) = MultisigInstructionBox::try_from(instruction) {
        let (operation, account_id) = match multisig {
            MultisigInstructionBox::Propose(propose) => {
                (FeeSponsorMultisigOperation::Propose, propose.account)
            }
            MultisigInstructionBox::Approve(approve) => {
                (FeeSponsorMultisigOperation::Approve, approve.account)
            }
            MultisigInstructionBox::Cancel(cancel) => {
                (FeeSponsorMultisigOperation::Cancel, cancel.account)
            }
            MultisigInstructionBox::Register(register) => {
                (FeeSponsorMultisigOperation::Register, register.account)
            }
        };
        return Ok(FeeSponsorOperation::Multisig {
            operation,
            account_id,
        });
    }

    let wire_id = iroha_data_model::isi::instruction_wire_id(instruction)
        .ok_or_else(|| {
            NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::InvalidProgramConfiguration,
                "fee sponsor program could not resolve native instruction wire id",
            )
        })?
        .to_owned();
    Ok(FeeSponsorOperation::NativeInstruction {
        wire_id,
        asset_definition_id: fee_sponsor_asset_transfer_definition_id(instruction),
    })
}

fn fee_sponsor_operations(
    executable: &Executable,
) -> Result<Vec<FeeSponsorOperation>, NexusFeeAdmissionError> {
    match executable {
        Executable::Instructions(instructions) => instructions
            .iter()
            .map(fee_sponsor_instruction_operation)
            .collect(),
        Executable::ContractCall(invocation) => Ok(vec![FeeSponsorOperation::ContractCall {
            contract_address: invocation.contract_address.clone(),
            code_hash: invocation.expected_code_hash,
            entrypoint: invocation.entrypoint.clone(),
        }]),
        Executable::Batch(items) => items
            .iter()
            .map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => {
                    fee_sponsor_instruction_operation(instruction)
                }
                ExecutableBatchItem::ContractCall(invocation) => {
                    Ok(FeeSponsorOperation::ContractCall {
                        contract_address: invocation.contract_address.clone(),
                        code_hash: invocation.expected_code_hash,
                        entrypoint: invocation.entrypoint.clone(),
                    })
                }
            })
            .collect(),
        Executable::Ivm(bytecode) => Ok(vec![FeeSponsorOperation::Ivm {
            code_hash: iroha_crypto::Hash::new(bytecode.as_ref()),
            proved: false,
        }]),
        Executable::IvmProved(proved) => Ok(vec![FeeSponsorOperation::Ivm {
            code_hash: iroha_crypto::Hash::new(proved.bytecode.as_ref()),
            proved: true,
        }]),
    }
}

fn fee_sponsor_selector_matches_operation(
    selector: &FeeSponsorRuleSelector,
    operation: &FeeSponsorOperation,
) -> bool {
    match (selector, operation) {
        (
            FeeSponsorRuleSelector::NativeInstruction(selector),
            FeeSponsorOperation::NativeInstruction {
                wire_id,
                asset_definition_id,
            },
        ) => {
            selector.wire_id == *wire_id
                && selector
                    .asset_definition_id
                    .as_ref()
                    .is_none_or(|selected| asset_definition_id.as_ref() == Some(selected))
        }
        (
            FeeSponsorRuleSelector::Multisig(selector),
            FeeSponsorOperation::Multisig {
                operation,
                account_id,
            },
        ) => {
            selector.operations.binary_search(operation).is_ok()
                && selector.account_ids.binary_search(account_id).is_ok()
        }
        (
            FeeSponsorRuleSelector::ContractCall(selector),
            FeeSponsorOperation::ContractCall {
                contract_address,
                code_hash,
                entrypoint,
            },
        ) => {
            selector.contract_address == *contract_address
                && selector.code_hash == *code_hash
                && (selector.entrypoints.is_empty() || selector.entrypoints.contains(entrypoint))
        }
        (
            FeeSponsorRuleSelector::Ivm(selector),
            FeeSponsorOperation::Ivm {
                code_hash,
                proved: false,
            },
        )
        | (
            FeeSponsorRuleSelector::IvmProved(selector),
            FeeSponsorOperation::Ivm {
                code_hash,
                proved: true,
            },
        ) => selector.code_hash == *code_hash,
        _ => false,
    }
}

fn validate_fee_sponsor_rules(
    revision: &FeeSponsorProgramRevision,
    executable: &Executable,
) -> Result<(), NexusFeeAdmissionError> {
    let operations = fee_sponsor_operations(executable)?;
    if operations.is_empty() {
        return Err(NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::OperationNotAllowed,
            "fee sponsor program cannot authorize an empty executable",
        ));
    }

    for operation in &operations {
        if revision.rules.iter().any(|rule| {
            rule.effect == FeeSponsorRuleEffect::Deny
                && rule
                    .selectors
                    .iter()
                    .any(|selector| fee_sponsor_selector_matches_operation(selector, operation))
        }) {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::OperationDenied,
                "signed operation matches an explicit fee sponsor deny rule",
            ));
        }
        let allowed = revision.rules.iter().any(|rule| {
            rule.effect == FeeSponsorRuleEffect::Allow
                && rule
                    .selectors
                    .iter()
                    .any(|selector| fee_sponsor_selector_matches_operation(selector, operation))
        });
        if !allowed {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::OperationNotAllowed,
                "signed operation is not covered by a fee sponsor allow rule",
            ));
        }
    }
    Ok(())
}

fn resolve_fee_sponsor_program(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    program_id: &FeeSponsorProgramId,
    signed_revision: u64,
    beneficiary: &AccountId,
    payload: &TransactionPayload,
    route_dataspace_id: Option<DataSpaceId>,
    block_height: u64,
) -> Result<ResolvedSponsorProgram, NexusFeeAdmissionError> {
    let program = world
        .fee_sponsor_programs()
        .get(program_id)
        .ok_or_else(|| {
            NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::ProgramNotFound,
                format!("fee sponsor program `{program_id}` does not exist"),
            )
        })?;
    let due_revision = program
        .scheduled_activation
        .filter(|activation| activation.activate_at_height <= block_height)
        .map(|activation| {
            fee_sponsor_revision_safe_activation_height(
                world,
                program_id,
                activation.revision,
                block_height,
                block_height,
            )
            .map(|safe_height| (safe_height == block_height).then_some(activation.revision))
            .map_err(NexusFeeAdmissionError::ConfigInvalid)
        })
        .transpose()?
        .flatten();
    let effective_revision = due_revision.or(program.active_revision);
    let lifecycle_accepts = program.lifecycle == FeeSponsorProgramLifecycle::Active
        || (due_revision.is_some()
            && !matches!(
                program.lifecycle,
                FeeSponsorProgramLifecycle::Closing | FeeSponsorProgramLifecycle::Closed
            ));
    if !lifecycle_accepts {
        return Err(NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::ProgramNotActive,
            format!(
                "fee sponsor program `{program_id}` is {:?}",
                program.lifecycle
            ),
        ));
    }
    if effective_revision != Some(signed_revision) {
        return Err(NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::RevisionNotActive,
            format!(
                "fee sponsor program `{program_id}` active revision is {:?}; transaction selected {signed_revision}",
                effective_revision
            ),
        ));
    }
    let revision = world
        .fee_sponsor_program_revisions()
        .get(&FeeSponsorProgramRevisionKey::new(
            program_id.clone(),
            signed_revision,
        ))
        .cloned()
        .ok_or_else(|| {
            NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::RevisionNotFound,
                format!("fee sponsor program `{program_id}` revision {signed_revision} is missing"),
            )
        })?;
    if revision.program_id != *program_id {
        return Err(NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::InvalidProgramConfiguration,
            "fee sponsor revision key does not match its embedded program id",
        ));
    }

    let enrollment_key = FeeSponsorEnrollmentKey {
        program_id: program_id.clone(),
        beneficiary: beneficiary.clone(),
    };
    let enrolled = world
        .fee_sponsor_enrollments()
        .get(&enrollment_key)
        .is_some();
    let exact_route_default = route_dataspace_id.is_some_and(|dataspace| {
        nexus.dataspace_fee_sponsor_program_ids.get(&dataspace) == Some(program_id)
    });
    let eligible = enrolled
        || (revision.eligibility == FeeSponsorEligibility::EnrolledOrRouteDefault
            && exact_route_default);
    if !eligible {
        return Err(NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::BeneficiaryNotEligible,
            format!(
                "beneficiary `{beneficiary}` is not enrolled and `{program_id}` is not the eligible exact route default"
            ),
        ));
    }
    validate_fee_sponsor_rules(&revision, &payload.instructions)?;
    Ok(ResolvedSponsorProgram {
        id: program_id.clone(),
        revision,
    })
}

fn checked_quantity_add(
    lhs: &Quantity,
    rhs: &Quantity,
    context: &'static str,
) -> Result<Quantity, NexusFeeAdmissionError> {
    lhs.checked_add(rhs).map_err(|_| {
        NexusFeeAdmissionError::sponsor(
            FeeRejectionCode::InvalidProgramConfiguration,
            format!("fee sponsor {context} arithmetic overflow"),
        )
    })
}

fn counter_spent(world: &impl WorldReadOnly, key: &FeeSponsorBudgetCounterKey) -> Quantity {
    world
        .fee_sponsor_budget_counters()
        .get(key)
        .map_or_else(Quantity::zero, |counter| counter.spent.clone())
}

fn remaining_capacity(limit: &Quantity, spent: &Quantity) -> Quantity {
    limit
        .checked_sub(spent)
        .unwrap_or_else(|_| Quantity::zero())
}

fn evaluate_fee_sponsor_capacity(
    world: &impl WorldReadOnly,
    resolved: &ResolvedSponsorProgram,
    beneficiary: &AccountId,
    block_height: u64,
    charges: &[FeeChargeBound],
) -> Result<BTreeMap<AssetDefinitionId, FeeSponsorCapacity>, NexusFeeAdmissionError> {
    let mut totals = BTreeMap::<AssetDefinitionId, Quantity>::new();
    for charge in charges {
        let total = totals
            .get(&charge.asset_definition_id)
            .cloned()
            .unwrap_or_else(Quantity::zero);
        totals.insert(
            charge.asset_definition_id.clone(),
            checked_quantity_add(&total, &charge.max_bound, "per-transaction charge")?,
        );
    }

    let mut capacities = BTreeMap::new();
    for (asset_definition_id, amount) in totals {
        let definition = world.asset_definition(&asset_definition_id).map_err(|_| {
            NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::InvalidProgramConfiguration,
                format!("fee sponsor asset `{asset_definition_id}` is not registered"),
            )
        })?;
        if definition.balance_scope_policy() != AssetBalancePolicy::Global {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::InvalidProgramConfiguration,
                format!("fee sponsor asset `{asset_definition_id}` must use Global balance scope"),
            ));
        }
        let budget = resolved
            .revision
            .asset_budgets
            .iter()
            .find(|budget| budget.asset_definition_id == asset_definition_id)
            .ok_or_else(|| {
                NexusFeeAdmissionError::sponsor(
                    FeeRejectionCode::FeeAssetNotCovered,
                    format!(
                        "fee sponsor revision {} does not cover asset `{asset_definition_id}`",
                        resolved.revision.revision
                    ),
                )
            })?;
        if amount > budget.per_transaction {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::ProgramTransactionLimitExceeded,
                format!(
                    "fee sponsor per-transaction budget for `{asset_definition_id}` is {}; requires {amount}",
                    budget.per_transaction
                ),
            ));
        }
        let epoch = block_height.saturating_sub(1) / budget.epoch_length_blocks.get();
        let block_key = FeeSponsorBudgetCounterKey {
            program_id: resolved.id.clone(),
            asset_definition_id: asset_definition_id.clone(),
            window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow {
                height: block_height,
            }),
        };
        let program_epoch_key = FeeSponsorBudgetCounterKey {
            program_id: resolved.id.clone(),
            asset_definition_id: asset_definition_id.clone(),
            window: FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow {
                epoch,
            }),
        };
        let beneficiary_epoch_key = FeeSponsorBudgetCounterKey {
            program_id: resolved.id.clone(),
            asset_definition_id: asset_definition_id.clone(),
            window: FeeSponsorBudgetWindow::BeneficiaryEpoch(
                FeeSponsorBeneficiaryEpochBudgetWindow {
                    epoch,
                    beneficiary: beneficiary.clone(),
                },
            ),
        };
        let block_spent = counter_spent(world, &block_key);
        let program_spent = counter_spent(world, &program_epoch_key);
        let beneficiary_spent = counter_spent(world, &beneficiary_epoch_key);
        let block_after = checked_quantity_add(&block_spent, &amount, "block budget")?;
        if block_after > budget.per_block {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::ProgramBlockBudgetExhausted,
                format!("fee sponsor block budget for `{asset_definition_id}` is exhausted"),
            ));
        }
        let program_after = checked_quantity_add(&program_spent, &amount, "program epoch budget")?;
        if program_after > budget.per_program_epoch {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::ProgramEpochBudgetExhausted,
                format!(
                    "fee sponsor program epoch budget for `{asset_definition_id}` is exhausted"
                ),
            ));
        }
        let beneficiary_after =
            checked_quantity_add(&beneficiary_spent, &amount, "beneficiary epoch budget")?;
        if beneficiary_after > budget.per_beneficiary_epoch {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::BeneficiaryEpochBudgetExhausted,
                format!(
                    "fee sponsor beneficiary epoch budget for `{asset_definition_id}` is exhausted"
                ),
            ));
        }
        let vault_key = FeeSponsorVaultKey {
            program_id: resolved.id.clone(),
            asset_definition_id: asset_definition_id.clone(),
        };
        let vault_balance = world
            .fee_sponsor_vaults()
            .get(&vault_key)
            .map_or_else(Quantity::zero, |vault| vault.balance.clone());
        let required = checked_quantity_add(&amount, &budget.reserve_floor, "vault reserve")?;
        if vault_balance < required {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::VaultInsufficient,
                format!(
                    "fee sponsor vault for `{asset_definition_id}` requires {required}; available {vault_balance}"
                ),
            ));
        }
        capacities.insert(
            asset_definition_id,
            FeeSponsorCapacity {
                vault_balance,
                reserve_floor: budget.reserve_floor.clone(),
                block_remaining: remaining_capacity(&budget.per_block, &block_spent),
                program_epoch_remaining: remaining_capacity(
                    &budget.per_program_epoch,
                    &program_spent,
                ),
                beneficiary_epoch_remaining: remaining_capacity(
                    &budget.per_beneficiary_epoch,
                    &beneficiary_spent,
                ),
            },
        );
    }
    Ok(capacities)
}

fn validate_signed_charge_limits(
    intent: &FeePaymentIntent,
    charges: &[FeeChargeBound],
) -> Result<(), NexusFeeAdmissionError> {
    for charge in charges {
        let limit = intent
            .charge_limits()
            .iter()
            .find(|limit| limit.kind == charge.kind)
            .ok_or_else(|| {
                NexusFeeAdmissionError::sponsor(
                    FeeRejectionCode::InvalidFeeIntent,
                    format!(
                        "signed fee intent is missing {:?} charge limit",
                        charge.kind
                    ),
                )
            })?;
        if limit.asset_definition_id != charge.asset_definition_id {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::FeeAssetNotCovered,
                format!(
                    "signed {:?} fee asset `{}` does not match required `{}`",
                    charge.kind, limit.asset_definition_id, charge.asset_definition_id
                ),
            ));
        }
        if limit.max_amount < charge.max_bound {
            return Err(NexusFeeAdmissionError::sponsor(
                FeeRejectionCode::SignedLimitExceeded,
                format!(
                    "computed {:?} fee {} exceeds signed maximum {}",
                    charge.kind, charge.max_bound, limit.max_amount
                ),
            ));
        }
    }
    Ok(())
}

/// Return the explicit signature-bound executable gas limit.
pub(crate) fn transaction_gas_limit(transaction: &SignedTransaction) -> Option<u64> {
    transaction
        .fee_payment_intent()
        .gas_limit()
        .map(core::num::NonZeroU64::get)
}

fn overlay_build_error_to_validation_fail(
    error: crate::pipeline::overlay::OverlayBuildError,
) -> ValidationFail {
    match error {
        crate::pipeline::overlay::OverlayBuildError::HeaderPolicy(error) => {
            ValidationFail::IvmAdmission(error)
        }
        crate::pipeline::overlay::OverlayBuildError::AxtReject(context) => {
            ValidationFail::AxtReject(context)
        }
        crate::pipeline::overlay::OverlayBuildError::InvalidAxtPolicySnapshot(error) => {
            ValidationFail::InternalError(format!("invalid AXT policy snapshot: {error}"))
        }
        other => ValidationFail::NotPermitted(other.to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreparedIvmZkAvailability {
    RequireLocalBackend,
    GovernedProof,
}

fn validate_prepared_ivm_execution_policy_with_availability<R: StateReadOnly>(
    state: &R,
    metadata: &ivm::ProgramMetadata,
    zk_availability: PreparedIvmZkAvailability,
) -> Result<std::num::NonZeroU64, ValidationFail> {
    crate::pipeline::overlay::validate_header_policy(metadata)
        .map_err(ValidationFail::IvmAdmission)?;
    if zk_availability == PreparedIvmZkAvailability::RequireLocalBackend
        && metadata.mode & ivm::ivm_mode::ZK != 0
        && !(state.zk().halo2.enabled || state.zk().stark.enabled)
    {
        return Err(ValidationFail::IvmAdmission(
            iroha_data_model::executor::IvmAdmissionError::UnsupportedFeatureBits(
                ivm::ivm_mode::ZK,
            ),
        ));
    }
    let effective_cycles = crate::smartcontracts::ivm::validate_cycle_limits(
        metadata,
        state.pipeline().ivm_max_cycles_upper_bound,
        state.world().parameters().smart_contract().fuel(),
    )
    .map_err(ValidationFail::IvmAdmission)?;
    crate::pipeline::overlay::enforce_pre_execution_policy(
        state.pipeline().ivm_max_cycles_upper_bound,
        metadata,
    )
    .map_err(overlay_build_error_to_validation_fail)?;
    Ok(effective_cycles)
}

/// Apply the canonical first-release IVM admission policy to an already prepared program.
///
/// Preparation authenticates and predecodes the image, while this check binds local execution to
/// the node/governance limits and requires a locally enabled backend for ZK-mode execution. The
/// metadata-only interface prevents warm dispatch from rewalking authenticated opcode bytes.
pub(crate) fn validate_prepared_ivm_execution_policy<R: StateReadOnly>(
    state: &R,
    metadata: &ivm::ProgramMetadata,
) -> Result<std::num::NonZeroU64, ValidationFail> {
    validate_prepared_ivm_execution_policy_with_availability(
        state,
        metadata,
        PreparedIvmZkAvailability::RequireLocalBackend,
    )
}

// Proof-carrying execution uses the same deterministic header/resource limits, while native
// verification is selected by the governed on-chain verifier record rather than local proving
// availability toggles. `verify_ivm_proved_execution` performs that governed verification.
fn validate_governed_ivm_proved_execution_policy<R: StateReadOnly>(
    state: &R,
    metadata: &ivm::ProgramMetadata,
) -> Result<std::num::NonZeroU64, ValidationFail> {
    validate_prepared_ivm_execution_policy_with_availability(
        state,
        metadata,
        PreparedIvmZkAvailability::GovernedProof,
    )
}

#[derive(Clone, Debug)]
pub(crate) struct ContractRuntimeExecutionContext {
    #[allow(dead_code)]
    pub(crate) contract_address: iroha_data_model::smart_contract::ContractAddress,
    pub(crate) contract_subject: AccountId,
    // Retained as canonical provenance for queued/nested calls. Authorization must never branch
    // on this value; caller metadata is canonicalized against WSV before this context is built.
    #[allow(dead_code)]
    pub(crate) contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    pub(crate) entrypoint: String,
}

/// Immutable authorization selected before a contract invocation is decoded or executed.
///
/// This snapshot deliberately carries the permission name chosen from the validated artifact.
/// Apply paths must validate this exact value and must not derive a replacement from mutable
/// world state after the VM has queued effects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContractEntrypointAuthorizationSnapshot {
    pub(crate) authority: AccountId,
    pub(crate) entrypoint: String,
    pub(crate) permission: Option<String>,
    pub(crate) contract_address: iroha_data_model::smart_contract::ContractAddress,
    pub(crate) contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    pub(crate) contract_alias_binding: Option<crate::state::ContractAliasBindingRecord>,
    pub(crate) code_hash: iroha_crypto::Hash,
    parent: Option<Box<ContractEntrypointAuthorizationSnapshot>>,
}

impl ContractEntrypointAuthorizationSnapshot {
    /// Capture the exact live identity and selected artifact permission at dispatch time.
    pub(crate) fn new(
        authority: AccountId,
        entrypoint: String,
        permission: Option<String>,
        identity: &code::BoundContractIdentity,
    ) -> Self {
        Self {
            authority,
            entrypoint,
            permission,
            contract_address: identity.contract_address.clone(),
            contract_alias: identity.contract_alias.clone(),
            contract_alias_binding: identity.contract_alias_binding.clone(),
            code_hash: identity.code_hash,
            parent: None,
        }
    }

    /// Attach the complete caller authorization chain for a nested invocation.
    #[must_use]
    pub(crate) fn with_parent(
        mut self,
        parent: Option<ContractEntrypointAuthorizationSnapshot>,
    ) -> Self {
        self.parent = parent.map(Box::new);
        self
    }

    /// Return whether this snapshot is the root or retains it in its caller chain.
    pub(crate) fn descends_from(&self, root: &Self) -> bool {
        self == root
            || self
                .parent
                .as_deref()
                .is_some_and(|parent| parent.descends_from(root))
    }

    /// Return whether this snapshot represents a top-level invocation.
    pub(crate) fn is_root(&self) -> bool {
        self.parent.is_none()
    }

    /// Return whether `path` is owned by the exact contract instance captured by this snapshot.
    ///
    /// Durable contract state is namespaced by the immutable contract address rather than by a
    /// movable alias. Lifecycle markers use the same address digest in their reserved namespace.
    /// Keeping this check on the snapshot prevents a valid permission for one contract from being
    /// attached to a durable write targeting another contract's namespace.
    pub(crate) fn owns_durable_state_path(&self, path: &StatePath) -> bool {
        let address = self.contract_address.to_string();
        let digest = hex::encode(iroha_crypto::Hash::new(address.as_bytes()).as_ref());
        let path: &str = path.as_ref();
        path.strip_prefix("sc/")
            .and_then(|suffix| suffix.strip_prefix(&digest))
            .is_some_and(|suffix| suffix.starts_with('/'))
            || path == code::contract_lifecycle_state_key(&self.contract_address).as_ref()
    }

    /// Validate the immutable caller relationship between every adjacent invocation.
    ///
    /// A nested contract executes as the subject account derived from its immediate caller's
    /// address. Merely retaining an arbitrary ancestor is insufficient: without this adjacency
    /// check a forged leaf could borrow an unrelated caller's permission while still embedding a
    /// valid root snapshot somewhere in its chain.
    pub(crate) fn validate_chain_structure(
        &self,
        world: &impl WorldReadOnly,
    ) -> Result<(), ValidationFail> {
        let Some(parent) = self.parent.as_deref() else {
            return Ok(());
        };
        parent.validate_chain_structure(world)?;
        let parent_subject = world
            .contract_subject_bindings()
            .get(&parent.contract_address)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "parent contract instance `{}` has no subject binding",
                    parent.contract_address
                ))
            })?;
        parent_subject
            .validate_for(&parent.contract_address)
            .map_err(ValidationFail::NotPermitted)?;
        if self.authority != parent_subject.subject {
            return Err(ValidationFail::NotPermitted(
                "nested contract authorization caller does not match its immediate parent contract"
                    .to_owned(),
            ));
        }
        Ok(())
    }

    /// Revalidate the captured caller permission and the exact forward/reverse live binding.
    pub(crate) fn validate(&self, world: &impl WorldReadOnly) -> Result<(), ValidationFail> {
        self.validate_chain_structure(world)?;
        self.validate_live(world)
    }

    fn validate_live(&self, world: &impl WorldReadOnly) -> Result<(), ValidationFail> {
        if let Some(parent) = self.parent.as_deref() {
            parent.validate_live(world)?;
        }
        let live_code_hash = world
            .contract_instances()
            .get(&self.contract_address)
            .copied()
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "contract instance `{}` is no longer active",
                    self.contract_address
                ))
            })?;
        if live_code_hash != self.code_hash {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{}` changed code binding while its call was prepared: captured `{}`, live `{}`",
                self.contract_address, self.code_hash, live_code_hash
            )));
        }

        let live_alias_binding = world
            .contract_alias_bindings()
            .get(&self.contract_address)
            .cloned();
        if live_alias_binding != self.contract_alias_binding {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{}` changed alias binding while its call was prepared",
                self.contract_address
            )));
        }
        let reverse_alias = live_alias_binding
            .as_ref()
            .map(|binding| binding.alias.clone());
        if reverse_alias != self.contract_alias {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{}` has inconsistent captured alias binding metadata",
                self.contract_address
            )));
        }
        if let Some(alias) = self.contract_alias.as_ref()
            && world.contract_aliases().get(alias) != Some(&self.contract_address)
        {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{}` has an inconsistent live alias binding",
                self.contract_address
            )));
        }
        if world.contract_aliases().iter().any(|(alias, address)| {
            address == &self.contract_address && Some(alias) != self.contract_alias.as_ref()
        }) {
            return Err(ValidationFail::NotPermitted(format!(
                "contract instance `{}` has a non-canonical forward alias binding",
                self.contract_address
            )));
        }

        enforce_named_contract_entrypoint_permission(
            world,
            &self.authority,
            &self.contract_address,
            &self.entrypoint,
            self.permission.as_deref(),
        )
    }

    /// Validate the snapshot and require the apply-time caller to be the captured caller.
    pub(crate) fn validate_for_authority(
        &self,
        world: &impl WorldReadOnly,
        authority: &AccountId,
    ) -> Result<(), ValidationFail> {
        if authority != &self.authority {
            return Err(ValidationFail::NotPermitted(
                "prepared contract authorization caller changed before apply".to_owned(),
            ));
        }
        self.validate(world)
    }
}

/// Reject binding mutations emitted from a lifecycle hook before executor dispatch.
///
/// This guard runs ahead of both initial and user-provided executors and is shared by owned and
/// borrowed overlay paths. Without it, a hook could deactivate/reactivate its address and let the
/// completion tombstone erase the newly staged lifecycle record.
pub(crate) fn ensure_lifecycle_hook_cannot_mutate_contract_binding(
    context: Option<&ContractRuntimeExecutionContext>,
    instruction: &InstructionBox,
) -> Result<(), ValidationFail> {
    let Some(context) = context else {
        return Ok(());
    };
    if !matches!(
        context.entrypoint.as_str(),
        "hajimari" | "始まり" | "kaizen" | "改善"
    ) {
        return Ok(());
    }
    let instruction = instruction.as_any();
    if instruction
        .downcast_ref::<iroha_data_model::isi::smart_contract_code::ActivateContractInstance>()
        .is_none()
        && instruction
            .downcast_ref::<iroha_data_model::isi::smart_contract_code::CommitContractDeployment>()
            .is_none()
        && instruction
            .downcast_ref::<iroha_data_model::isi::smart_contract_code::DeactivateContractInstance>(
            )
            .is_none()
    {
        return Ok(());
    }

    Err(ValidationFail::NotPermitted(format!(
        "lifecycle entrypoint `{}` cannot activate or deactivate contract bindings",
        context.entrypoint
    )))
}

#[derive(Clone, Debug)]
/// Parsed contract dispatch metadata used to configure IVM execution.
pub struct ContractCallExecutionContext {
    pub(crate) contract_address: Option<iroha_data_model::smart_contract::ContractAddress>,
    pub(crate) contract_subject: Option<AccountId>,
    pub(crate) contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    pub(crate) entrypoint: Option<String>,
    pub(crate) entrypoint_pc: Option<u64>,
    pub(crate) entrypoint_permission: Option<String>,
    pub(crate) args: Json,
    pub(crate) argument_record: Option<ivm::PreparedArgumentRecord>,
}

/// Cache-independent inputs resolved for one deployed-contract invocation.
///
/// Keeping the prepared summary owned lets trigger execution release the outer IVM cache mutex
/// before guest-emitted instructions are applied and potentially invoke another VM-backed trigger.
#[derive(Debug)]
pub(crate) struct ResolvedContractInvocation {
    identity: code::BoundContractIdentity,
    contract_subject: AccountId,
    summary: ProgramSummary,
}

/// Effects and metering information returned by one deployed-contract invocation.
#[derive(Debug)]
pub(crate) struct ContractInvocationOutcome {
    /// Gas consumed by the VM, including execution that ended in a later artifact error.
    pub(crate) gas_used: u64,
    /// Guest-emitted instructions that were successfully applied.
    pub(crate) executed_instructions: Vec<InstructionBox>,
    /// Trigger-local NFT sequence after successful guest execution.
    pub(crate) next_nft_sequence: Option<u64>,
}

impl ContractCallExecutionContext {
    pub(crate) fn runtime_context(&self) -> Option<ContractRuntimeExecutionContext> {
        let contract_address = self.contract_address.clone()?;
        let contract_subject = self.contract_subject.clone()?;
        Some(ContractRuntimeExecutionContext {
            contract_subject,
            contract_address,
            contract_alias: self.contract_alias.clone(),
            entrypoint: self.entrypoint.clone()?,
        })
    }

    pub(crate) fn bind_runtime_identity(
        &mut self,
        identity: code::BoundContractIdentity,
        contract_subject: AccountId,
    ) {
        self.contract_address = Some(identity.contract_address);
        self.contract_subject = Some(contract_subject);
        self.contract_alias = identity.contract_alias;
    }

    pub(crate) fn entrypoint_pc(&self) -> Option<u64> {
        self.entrypoint_pc
    }

    pub(crate) fn entrypoint_permission(&self) -> Option<&str> {
        self.entrypoint_permission.as_deref()
    }

    pub(crate) fn args(&self) -> &Json {
        &self.args
    }

    #[cfg(test)]
    pub(crate) fn argument_record(&self) -> Option<&[u8]> {
        self.argument_record
            .as_ref()
            .map(ivm::PreparedArgumentRecord::canonical_bytes)
    }

    pub(crate) fn prepared_argument_record(&self) -> Option<&ivm::PreparedArgumentRecord> {
        self.argument_record.as_ref()
    }
}

pub(crate) fn encode_contract_argument_record(
    schema: Option<&ivm::EntrypointArgumentSchemaV1>,
    payload: Option<&Json>,
) -> Result<Option<Vec<u8>>, ValidationFail> {
    match (schema, payload) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(ValidationFail::NotPermitted(
            "zero-parameter entrypoint must not receive a payload".to_owned(),
        )),
        (Some(_), None) => Err(ValidationFail::NotPermitted(
            "parameterized entrypoint requires a payload".to_owned(),
        )),
        (Some(schema), Some(payload)) => ivm::encode_argument_record_from_json(schema, payload)
            .map(Some)
            .map_err(|error| {
                ValidationFail::NotPermitted(format!(
                    "contract payload does not match the entrypoint argument schema: {error}"
                ))
            }),
    }
}

fn prepare_contract_argument_record_from_json(
    schema: Option<&ivm::EntrypointArgumentSchemaV1>,
    payload: Option<&Json>,
    gas_limit: u64,
) -> Result<Option<ivm::PreparedArgumentRecord>, ValidationFail> {
    let canonical = encode_contract_argument_record(schema, payload)?;
    match (schema, canonical) {
        (None, None) => Ok(None),
        (Some(schema), Some(canonical)) => {
            ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(canonical), gas_limit)
                .map(Some)
                .map_err(|error| {
                    ValidationFail::NotPermitted(format!(
                        "failed to prepare canonical contract arguments: {error}"
                    ))
                })
        }
        _ => Err(ValidationFail::InternalError(
            "contract argument schema and canonical record diverged".to_owned(),
        )),
    }
}

fn prepare_validated_contract_argument_record(
    schema: Option<&ivm::EntrypointArgumentSchemaV1>,
    arguments: Option<&[u8]>,
    gas_limit: u64,
) -> Result<Option<ivm::PreparedArgumentRecord>, ValidationFail> {
    match (schema, arguments) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(ValidationFail::NotPermitted(
            "zero-parameter entrypoint must not carry an argument record".to_owned(),
        )),
        (Some(_), None) => Err(ValidationFail::NotPermitted(
            "parameterized entrypoint requires an argument record".to_owned(),
        )),
        (Some(schema), Some(arguments)) => ivm::prepare_argument_record_with_gas_limit(
            schema,
            Arc::<[u8]>::from(arguments),
            gas_limit,
        )
        .map(Some)
        .map_err(|error| {
            ValidationFail::NotPermitted(format!("invalid contract argument record: {error}"))
        }),
    }
}

type ResolvedContractEntrypoint = (u64, Option<String>, Option<ivm::EntrypointArgumentSchemaV1>);

#[cfg(test)]
fn resolve_callable_contract_entrypoint(
    bytecode: &[u8],
    selector: &str,
    interface_required_message: &'static str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    let parsed = ivm::ProgramMetadata::parse(bytecode).map_err(|err| {
        ValidationFail::NotPermitted(format!(
            "invalid contract artifact for contract call dispatch: {err}"
        ))
    })?;
    let prefix_len = parsed.prefix_len() as u64;
    let contract_interface = parsed
        .contract_interface
        .as_ref()
        .ok_or_else(|| ValidationFail::NotPermitted(interface_required_message.to_owned()))?;
    let descriptor = contract_interface
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == selector)
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
        })?;
    let permission = callable_contract_entrypoint_permission(descriptor, selector)?;
    Ok((
        prefix_len + descriptor.entry_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn resolve_raw_contract_entrypoint(
    bytecode: &[u8],
    selector: &str,
    interface_required_message: &'static str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    let parsed = ivm::ProgramMetadata::parse(bytecode).map_err(|err| {
        ValidationFail::NotPermitted(format!(
            "invalid contract artifact for contract call dispatch: {err}"
        ))
    })?;
    let prefix_len = parsed.prefix_len() as u64;
    let contract_interface = parsed
        .contract_interface
        .as_ref()
        .ok_or_else(|| ValidationFail::NotPermitted(interface_required_message.to_owned()))?;
    let descriptor = contract_interface
        .entrypoints
        .iter()
        .find(|candidate| candidate.name == selector)
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
        })?;
    let permission = raw_contract_entrypoint_permission(descriptor, selector)?;
    Ok((
        prefix_len + descriptor.entry_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn resolve_prepared_contract_entrypoint(
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    let (entrypoint_pc, descriptor) = prepared_entrypoint_descriptor(contract, selector)?;
    let permission = callable_contract_entrypoint_permission(descriptor, selector)?;
    Ok((
        entrypoint_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn resolve_prepared_nested_contract_entrypoint(
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    let (entrypoint_pc, descriptor) = prepared_entrypoint_descriptor(contract, selector)?;
    let permission = nested_contract_entrypoint_permission(descriptor, selector)?;
    Ok((
        entrypoint_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn resolve_prepared_contract_view_entrypoint(
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;
    let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
        ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
    })?;
    if descriptor.kind != EntryPointKind::View {
        return Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{selector}` is not a read-only view"
        )));
    }
    let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
        ValidationFail::NotPermitted(format!(
            "contract entrypoint `{selector}` has no validated program counter"
        ))
    })?;
    reject_unavailable_private_input_entrypoint(contract, selector)?;
    Ok((
        entrypoint_pc,
        descriptor.permission.clone(),
        descriptor.argument_schema.clone(),
    ))
}

fn resolve_prepared_raw_contract_entrypoint(
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<ResolvedContractEntrypoint, ValidationFail> {
    let (entrypoint_pc, descriptor) = prepared_entrypoint_descriptor(contract, selector)?;
    let permission = raw_contract_entrypoint_permission(descriptor, selector)?;
    Ok((
        entrypoint_pc,
        permission,
        descriptor.argument_schema.clone(),
    ))
}

fn prepared_entrypoint_descriptor<'a>(
    contract: &'a ivm::PreparedContract,
    selector: &str,
) -> Result<(u64, &'a ivm::EmbeddedEntrypointDescriptor), ValidationFail> {
    let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
        ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
    })?;
    let entrypoint_pc = contract.entrypoint_pc(selector).ok_or_else(|| {
        ValidationFail::NotPermitted(format!(
            "contract entrypoint `{selector}` has no validated program counter"
        ))
    })?;
    reject_unavailable_private_input_entrypoint(contract, selector)?;
    Ok((entrypoint_pc, descriptor))
}

fn reject_unavailable_private_input_entrypoint(
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<(), ValidationFail> {
    // ABI V1 deliberately has no consensus transport for private witnesses.
    // Any future proof-carrying invocation ABI must bind the seiyaku address
    // and code hash, selector, public arguments, authority and chain, state
    // root and exact read/write sets, outputs and events, gas schedule and
    // ceiling, and circuit and verifier-key versions. Raw private witnesses
    // must never enter signed transport or deterministic validator replay.
    match contract.entrypoint_requires_private_inputs(selector) {
        Some(false) => Ok(()),
        Some(true) => Err(ValidationFail::NotPermitted(format!(
            "seiyaku declaration `{selector}` reads Secret<T> private witnesses; ABI V1 consensus execution rejects raw witness transport until a complete proof-carrying invocation statement replaces deterministic replay"
        ))),
        None => Err(ValidationFail::InternalError(format!(
            "validated seiyaku selector `{selector}` is missing its bytecode-derived private-input policy"
        ))),
    }
}

/// Resolve authorization for a top-level deployed-contract transaction entrypoint.
pub(crate) fn callable_contract_entrypoint_permission(
    descriptor: &ivm::EmbeddedEntrypointDescriptor,
    selector: &str,
) -> Result<Option<String>, ValidationFail> {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;
    match descriptor.kind {
        EntryPointKind::Kotoage => Ok(descriptor.permission.clone()),
        EntryPointKind::View => Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{selector}` is read-only and cannot be invoked as a transaction"
        ))),
        EntryPointKind::Hajimari => Ok(Some(
            iroha_data_model::smart_contract::CONTRACT_HAJIMARI_PERMISSION_NAME.to_owned(),
        )),
        EntryPointKind::Kaizen => Ok(Some(
            iroha_data_model::smart_contract::CONTRACT_KAIZEN_PERMISSION_NAME.to_owned(),
        )),
    }
}

/// Resolve authorization for raw-IVM source dispatch.
///
/// Lifecycle hooks require a consensus-bound deployed-instance transition and therefore can only
/// be selected through `Executable::ContractCall`.
pub(crate) fn raw_contract_entrypoint_permission(
    descriptor: &ivm::EmbeddedEntrypointDescriptor,
    selector: &str,
) -> Result<Option<String>, ValidationFail> {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;
    match descriptor.kind {
        EntryPointKind::Kotoage => Ok(descriptor.permission.clone()),
        EntryPointKind::View => Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{selector}` is read-only and cannot be invoked as a transaction"
        ))),
        EntryPointKind::Hajimari | EntryPointKind::Kaizen => {
            Err(ValidationFail::NotPermitted(format!(
                "`{selector}` is a hajimari/始まり or kaizen/改善 entrypoint and requires a top-level deployed ContractCall"
            )))
        }
    }
}

/// Resolve authorization for an ordinary nested contract call.
///
/// Nested calls may invoke `kotoage`/`言挙げ` and `view` entrypoints, but lifecycle
/// hooks remain reserved for the deployment and `kaizen`/`改善` state machine.
pub(crate) fn nested_contract_entrypoint_permission(
    descriptor: &ivm::EmbeddedEntrypointDescriptor,
    selector: &str,
) -> Result<Option<String>, ValidationFail> {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;
    match descriptor.kind {
        EntryPointKind::Kotoage | EntryPointKind::View => Ok(descriptor.permission.clone()),
        EntryPointKind::Hajimari | EntryPointKind::Kaizen => {
            Err(ValidationFail::NotPermitted(format!(
                "`{selector}` is a hajimari/始まり or kaizen/改善 entrypoint and cannot be invoked by a nested call"
            )))
        }
    }
}

fn is_self_describing_contract(bytecode: &[u8]) -> bool {
    ivm::ProgramMetadata::parse(bytecode)
        .ok()
        .and_then(|parsed| parsed.contract_interface)
        .is_some()
}

enum ContractDispatchSource<'a> {
    Bytecode(&'a [u8]),
    Prepared(&'a ivm::PreparedContract),
}

impl ContractDispatchSource<'_> {
    fn resolve(
        &self,
        selector: &str,
        interface_required_message: &'static str,
    ) -> Result<ResolvedContractEntrypoint, ValidationFail> {
        match self {
            Self::Bytecode(bytecode) => {
                resolve_raw_contract_entrypoint(bytecode, selector, interface_required_message)
            }
            Self::Prepared(contract) => {
                resolve_prepared_raw_contract_entrypoint(contract, selector)
            }
        }
    }

    fn is_self_describing(&self) -> bool {
        match self {
            Self::Bytecode(bytecode) => is_self_describing_contract(bytecode),
            Self::Prepared(_) => true,
        }
    }
}

#[cfg(test)]
pub(crate) fn parse_contract_call_execution_context(
    metadata: &Metadata,
    bytecode: &[u8],
) -> Result<Option<ContractCallExecutionContext>, ValidationFail> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Bytecode(bytecode),
        ContractArgumentSource::Metadata,
        u64::MAX,
    )
}

pub(crate) fn parse_prepared_contract_call_execution_context(
    metadata: &Metadata,
    contract: &ivm::PreparedContract,
    gas_limit: u64,
) -> Result<Option<ContractCallExecutionContext>, ValidationFail> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Prepared(contract),
        ContractArgumentSource::Metadata,
        gas_limit,
    )
}

/// Read and normalize the explicitly selected contract entrypoint.
///
/// Callers use this cheap metadata-only step to authorize a selector before
/// argument records are decoded or materialized.
pub(crate) fn requested_contract_entrypoint(
    metadata: &Metadata,
) -> Result<Option<String>, ValidationFail> {
    let entrypoint = metadata
        .get("contract_entrypoint")
        .map(|raw| {
            raw.try_into_any_norito::<String>().map_err(|err| {
                ValidationFail::NotPermitted(format!("invalid contract_entrypoint metadata: {err}"))
            })
        })
        .transpose()?
        .map(|value| value.trim().to_owned());
    if entrypoint.as_deref().is_some_and(str::is_empty) {
        return Err(ValidationFail::NotPermitted(
            "contract_entrypoint must not be empty".to_owned(),
        ));
    }
    Ok(entrypoint)
}

/// Require a by-reference invocation to match the exact live code binding
/// authorized by its signer.
pub(crate) fn ensure_contract_invocation_code_hash(
    invocation: &ContractInvocation,
    actual_code_hash: iroha_crypto::Hash,
) -> Result<(), ValidationFail> {
    if invocation.expected_code_hash != actual_code_hash {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{}` is bound to code `{actual_code_hash}`, not signed expected code `{}`",
            invocation.contract_address, invocation.expected_code_hash
        )));
    }
    Ok(())
}

fn requested_contract_address(
    metadata: &Metadata,
) -> Result<Option<iroha_data_model::smart_contract::ContractAddress>, ValidationFail> {
    metadata
        .get("contract_address")
        .map(|raw| {
            raw.try_into_any_norito::<String>().map_err(|err| {
                ValidationFail::NotPermitted(format!("invalid contract_address metadata: {err}"))
            })
        })
        .transpose()?
        .map(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(ValidationFail::NotPermitted(
                    "contract_address must not be empty".to_owned(),
                ));
            }
            trimmed.parse().map_err(|err| {
                ValidationFail::NotPermitted(format!(
                    "invalid contract_address metadata literal `{trimmed}`: {err}"
                ))
            })
        })
        .transpose()
}

fn requested_contract_alias(
    metadata: &Metadata,
) -> Result<Option<iroha_data_model::smart_contract::ContractAlias>, ValidationFail> {
    metadata
        .get("contract_alias")
        .map(|raw| {
            raw.try_into_any_norito::<String>().map_err(|err| {
                ValidationFail::NotPermitted(format!("invalid contract_alias metadata: {err}"))
            })
        })
        .transpose()?
        .map(|value| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(ValidationFail::NotPermitted(
                    "contract_alias must not be empty".to_owned(),
                ));
            }
            trimmed.parse().map_err(|err| {
                ValidationFail::NotPermitted(format!(
                    "invalid contract_alias metadata literal `{trimmed}`: {err}"
                ))
            })
        })
        .transpose()
}

/// Resolve raw-IVM identity metadata exclusively through live world-state bindings.
///
/// User metadata selects an identity; it never supplies the trusted alias or
/// contract subject used by runtime authorization exceptions and state scope.
pub(crate) fn resolve_raw_contract_runtime_identity(
    world: &impl WorldReadOnly,
    code_hash: iroha_crypto::Hash,
    metadata: &Metadata,
) -> Result<Option<code::BoundContractIdentity>, ValidationFail> {
    let requested_address = requested_contract_address(metadata)?;
    let requested_alias = requested_contract_alias(metadata)?;
    let alias_address = requested_alias
        .as_ref()
        .map(|alias| {
            world.contract_aliases().get(alias).cloned().ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "contract alias `{alias}` is not bound in live state"
                ))
            })
        })
        .transpose()?;
    if let (Some(requested), Some(resolved)) = (&requested_address, &alias_address)
        && requested != resolved
    {
        return Err(ValidationFail::NotPermitted(format!(
            "contract alias metadata resolves to `{resolved}`, not requested address `{requested}`"
        )));
    }
    let Some(contract_address) = requested_address.or(alias_address) else {
        return Ok(None);
    };
    let bound_code_hash = world
        .contract_instances()
        .get(&contract_address)
        .copied()
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!(
                "contract instance `{contract_address}` not found in live state"
            ))
        })?;
    if bound_code_hash != code_hash {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{contract_address}` is bound to code `{bound_code_hash}`, not executing code `{code_hash}`"
        )));
    }
    let live_alias_binding = world
        .contract_alias_bindings()
        .get(&contract_address)
        .cloned();
    let live_alias = live_alias_binding
        .as_ref()
        .map(|binding| binding.alias.clone());
    if let Some(alias) = live_alias.as_ref()
        && world.contract_aliases().get(alias) != Some(&contract_address)
    {
        return Err(ValidationFail::NotPermitted(format!(
            "contract instance `{contract_address}` has an inconsistent live alias binding"
        )));
    }
    if requested_alias.as_ref().is_some_and(|requested| {
        live_alias.as_ref() != Some(requested)
            || world.contract_aliases().get(requested) != Some(&contract_address)
    }) {
        return Err(ValidationFail::NotPermitted(format!(
            "contract alias metadata does not match the live alias for `{contract_address}`"
        )));
    }
    Ok(Some(code::BoundContractIdentity {
        contract_address,
        contract_alias: live_alias,
        contract_alias_binding: live_alias_binding,
        code_hash,
    }))
}

/// Resolve the mandatory live identity for a selected raw-IVM contract entrypoint.
///
/// A selected entrypoint is contract dispatch, even when its descriptor has no named
/// permission. It therefore cannot execute with an anonymous/state-free runtime identity.
pub(crate) fn require_raw_contract_runtime_identity(
    world: &impl WorldReadOnly,
    code_hash: iroha_crypto::Hash,
    metadata: &Metadata,
) -> Result<code::BoundContractIdentity, ValidationFail> {
    resolve_raw_contract_runtime_identity(world, code_hash, metadata)?.ok_or_else(|| {
        ValidationFail::NotPermitted(
            "raw-IVM contract entrypoint dispatch requires a live contract_address or contract_alias binding"
                .to_owned(),
        )
    })
}

#[derive(Clone, Copy)]
enum ContractArgumentSource<'a> {
    Metadata,
    TriggerEvent(&'a Json),
    SchemaOnly,
}

/// Resolve a self-describing IVM trigger callback and bind the current event
/// arguments to its compiler-emitted schema.
///
/// Trigger actions select the callback with `contract_entrypoint` metadata, but
/// their payload is supplied by the event that fired the trigger. The payload
/// is converted here, once, into the same schema-bound canonical Norito record
/// used by ordinary contract calls. A fixed `contract_payload` in trigger
/// metadata is rejected so it cannot shadow the signed event arguments.
pub(crate) fn parse_prepared_trigger_call_execution_context(
    metadata: &Metadata,
    contract: &ivm::PreparedContract,
    event_args: &Json,
    gas_limit: u64,
) -> Result<ContractCallExecutionContext, ValidationFail> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Prepared(contract),
        ContractArgumentSource::TriggerEvent(event_args),
        gas_limit,
    )?
    .ok_or_else(|| {
        ValidationFail::NotPermitted(
            "self-describing IVM trigger action did not resolve a callback".to_owned(),
        )
    })
}

/// Validate trigger callback selection at registration without fabricating an
/// event payload for a parameterized callback.
pub(crate) fn validate_trigger_call_execution_context(
    metadata: &Metadata,
    bytecode: &[u8],
) -> Result<(), ValidationFail> {
    parse_contract_call_execution_context_from_source(
        metadata,
        ContractDispatchSource::Bytecode(bytecode),
        ContractArgumentSource::SchemaOnly,
        u64::MAX,
    )?
    .ok_or_else(|| {
        ValidationFail::NotPermitted(
            "self-describing IVM trigger action did not resolve a callback".to_owned(),
        )
    })?;
    Ok(())
}

fn parse_contract_call_execution_context_from_source(
    metadata: &Metadata,
    source: ContractDispatchSource<'_>,
    argument_source: ContractArgumentSource<'_>,
    gas_limit: u64,
) -> Result<Option<ContractCallExecutionContext>, ValidationFail> {
    let contract_address = requested_contract_address(metadata)?;
    let contract_alias = requested_contract_alias(metadata)?;

    let entrypoint = requested_contract_entrypoint(metadata)?;

    let metadata_payload = metadata.get("contract_payload").cloned();
    if !matches!(argument_source, ContractArgumentSource::Metadata) && metadata_payload.is_some() {
        return Err(ValidationFail::NotPermitted(
            "IVM trigger actions must take arguments from the triggering event, not contract_payload metadata"
                .to_owned(),
        ));
    }
    let (entrypoint, entrypoint_pc, entrypoint_permission, argument_schema) =
        if let Some(selector) = entrypoint.as_deref() {
            let (entrypoint_pc, entrypoint_permission, argument_schema) = source.resolve(
                selector,
                "contract call entrypoint metadata requires a self-describing contract artifact",
            )?;
            (
                Some(selector.to_owned()),
                Some(entrypoint_pc),
                entrypoint_permission,
                argument_schema,
            )
        } else if source.is_self_describing() {
            return Err(ValidationFail::NotPermitted(
                "self-describing contract calls require explicit contract_entrypoint metadata"
                    .to_owned(),
            ));
        } else if metadata_payload.is_none() {
            return Ok(None);
        } else {
            (None, None, None, None)
        };

    let payload = match argument_source {
        ContractArgumentSource::Metadata => metadata_payload,
        ContractArgumentSource::TriggerEvent(event_args) => {
            argument_schema.as_ref().map(|_| event_args.clone())
        }
        ContractArgumentSource::SchemaOnly => None,
    };
    let argument_record = if matches!(argument_source, ContractArgumentSource::SchemaOnly) {
        None
    } else {
        prepare_contract_argument_record_from_json(
            argument_schema.as_ref(),
            payload.as_ref(),
            gas_limit,
        )?
    };
    let args = match argument_source {
        ContractArgumentSource::TriggerEvent(event_args) => event_args.clone(),
        ContractArgumentSource::Metadata | ContractArgumentSource::SchemaOnly => {
            payload.unwrap_or_default()
        }
    };

    Ok(Some(ContractCallExecutionContext {
        contract_address,
        contract_subject: None,
        contract_alias,
        entrypoint,
        entrypoint_pc,
        entrypoint_permission,
        args,
        argument_record,
    }))
}

#[cfg(test)]
pub(crate) fn parse_contract_invocation_execution_context(
    invocation: &ContractInvocation,
    bytecode: &[u8],
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    contract_subject: AccountId,
) -> Result<ContractCallExecutionContext, ValidationFail> {
    let selector = invocation.entrypoint.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        ));
    }

    let (entrypoint_pc, entrypoint_permission, argument_schema) =
        resolve_callable_contract_entrypoint(
            bytecode,
            selector,
            "contract call requires a self-describing contract artifact",
        )?;
    let args = Json::default();
    let argument_record = prepare_validated_contract_argument_record(
        argument_schema.as_ref(),
        invocation.arguments.as_deref(),
        u64::MAX,
    )?;

    Ok(ContractCallExecutionContext {
        contract_address: Some(invocation.contract_address.clone()),
        contract_subject: Some(contract_subject),
        contract_alias,
        entrypoint: Some(selector.to_owned()),
        entrypoint_pc: Some(entrypoint_pc),
        entrypoint_permission,
        args,
        argument_record,
    })
}

pub(crate) fn parse_prepared_contract_invocation_execution_context(
    invocation: &ContractInvocation,
    contract: &ivm::PreparedContract,
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    contract_subject: AccountId,
    gas_limit: u64,
) -> Result<ContractCallExecutionContext, ValidationFail> {
    parse_prepared_contract_invocation_execution_context_with_resolver(
        invocation,
        contract,
        contract_alias,
        contract_subject,
        gas_limit,
        resolve_prepared_contract_entrypoint,
    )
}

/// Resolve a prepared ordinary nested call using the nested entrypoint policy.
///
/// Unlike top-level transaction dispatch, nested calls may enter read-only
/// views. Lifecycle entrypoints remain reserved for their dedicated state
/// transition machinery.
pub(crate) fn parse_prepared_nested_contract_invocation_execution_context(
    invocation: &ContractInvocation,
    contract: &ivm::PreparedContract,
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    contract_subject: AccountId,
    gas_limit: u64,
) -> Result<ContractCallExecutionContext, ValidationFail> {
    parse_prepared_contract_invocation_execution_context_with_resolver(
        invocation,
        contract,
        contract_alias,
        contract_subject,
        gas_limit,
        resolve_prepared_nested_contract_entrypoint,
    )
}

fn parse_prepared_contract_invocation_execution_context_with_resolver(
    invocation: &ContractInvocation,
    contract: &ivm::PreparedContract,
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
    contract_subject: AccountId,
    gas_limit: u64,
    resolve_entrypoint: fn(
        &ivm::PreparedContract,
        &str,
    ) -> Result<ResolvedContractEntrypoint, ValidationFail>,
) -> Result<ContractCallExecutionContext, ValidationFail> {
    let selector = invocation.entrypoint.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        ));
    }

    let (entrypoint_pc, entrypoint_permission, argument_schema) =
        resolve_entrypoint(contract, selector)?;
    let args = Json::default();
    let argument_record = prepare_validated_contract_argument_record(
        argument_schema.as_ref(),
        invocation.arguments.as_deref(),
        gas_limit,
    )?;
    Ok(ContractCallExecutionContext {
        contract_address: Some(invocation.contract_address.clone()),
        contract_subject: Some(contract_subject),
        contract_alias,
        entrypoint: Some(selector.to_owned()),
        entrypoint_pc: Some(entrypoint_pc),
        entrypoint_permission,
        args,
        argument_record,
    })
}

/// Validate a top-level deployed entrypoint against the instance lifecycle state.
pub(crate) fn validate_prepared_contract_lifecycle_call(
    world: &impl WorldReadOnly,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    code_hash: iroha_crypto::Hash,
    contract: &ivm::PreparedContract,
    selector: &str,
) -> Result<Option<code::PendingContractLifecycle>, ValidationFail> {
    let descriptor = contract.entrypoint_descriptor(selector).ok_or_else(|| {
        ValidationFail::NotPermitted(format!("unknown contract entrypoint `{selector}`"))
    })?;
    code::validate_contract_lifecycle_call(world, contract_address, code_hash, descriptor.kind)
}

pub(crate) fn compute_nexus_fee_amount(
    cfg: &iroha_config::parameters::actual::NexusFees,
    tx_bytes_len: usize,
    instruction_count: usize,
    gas_used: u64,
) -> Result<Quantity, ValidationFail> {
    let tx_bytes_u64 = u64::try_from(tx_bytes_len).map_err(|_| {
        ValidationFail::InternalError("transaction too large for fee accounting".to_owned())
    })?;
    let instr_u64 = u64::try_from(instruction_count).map_err(|_| {
        ValidationFail::InternalError("instruction count too large for fee accounting".to_owned())
    })?;
    let mut fee = cfg.base_fee.clone();
    for (unit, count) in [
        (&cfg.per_byte_fee, tx_bytes_u64),
        (&cfg.per_instruction_fee, instr_u64),
        (&cfg.per_gas_unit_fee, gas_used),
    ] {
        let delta = unit.try_mul_decimal(&Numeric::from(count)).map_err(|_| {
            ValidationFail::NotPermitted("fee amount exceeds supported numeric bounds".to_owned())
        })?;
        fee = fee.checked_add(&delta).map_err(|_| {
            ValidationFail::NotPermitted("fee amount exceeds supported numeric bounds".to_owned())
        })?;
    }
    Ok(fee)
}

fn fee_bound_for_admission_payload(
    payload: &TransactionPayload,
) -> Result<(usize, usize, u64), NexusFeeAdmissionError> {
    let tx_bytes_len = to_bytes(payload).map(|bytes| bytes.len()).map_err(|err| {
        NexusFeeAdmissionError::ConfigInvalid(format!(
            "failed to encode transaction for fee metering: {err}"
        ))
    })?;

    let (instruction_count, gas_used) = match &payload.instructions {
        Executable::Instructions(instructions) => (
            instructions.len(),
            isi_gas::meter_instructions(instructions.as_ref()),
        ),
        Executable::ContractCall(_) | Executable::Ivm(_) => {
            let gas_limit = payload
                .fee_payment
                .gas_limit()
                .map(core::num::NonZeroU64::get)
                .ok_or_else(|| {
                    NexusFeeAdmissionError::rejected(
                        FeeRejectionCode::InvalidGasLimit,
                        "missing gas limit in fee payment intent",
                    )
                })?;
            (0, gas_limit)
        }
        Executable::IvmProved(proved) => {
            let gas_limit = payload
                .fee_payment
                .gas_limit()
                .map(core::num::NonZeroU64::get)
                .ok_or_else(|| {
                    NexusFeeAdmissionError::rejected(
                        FeeRejectionCode::InvalidGasLimit,
                        "missing gas limit in fee payment intent",
                    )
                })?;
            (proved.overlay.len(), gas_limit)
        }
        Executable::Batch(items) => {
            let instructions: Vec<_> = items
                .iter()
                .filter_map(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                    ExecutableBatchItem::ContractCall(_) => None,
                })
                .collect();
            let contains_contract_call = items
                .iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)));
            let gas_used = if contains_contract_call {
                payload
                    .fee_payment
                    .gas_limit()
                    .map(core::num::NonZeroU64::get)
                    .ok_or_else(|| {
                        NexusFeeAdmissionError::rejected(
                            FeeRejectionCode::InvalidGasLimit,
                            "missing gas limit in fee payment intent",
                        )
                    })?
            } else {
                isi_gas::meter_instructions(&instructions)
            };
            (instructions.len(), gas_used)
        }
    };

    Ok((tx_bytes_len, instruction_count, gas_used))
}

fn fee_bound_for_admission(
    transaction: &SignedTransaction,
) -> Result<(usize, usize, u64), NexusFeeAdmissionError> {
    fee_bound_for_admission_payload(transaction.payload())
}

fn pipeline_gas_component_enabled(
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
) -> bool {
    !pipeline.gas.accepted_assets.is_empty()
        && (!nexus.enabled || nexus.fees.per_gas_unit_fee.is_zero())
}

fn resolve_pipeline_gas_quote_asset(
    world: &impl WorldReadOnly,
    pipeline: &Pipeline,
    payload: &TransactionPayload,
    validate_charge_limits: bool,
) -> Result<(AssetDefinitionId, AssetDefinition, u64), NexusFeeAdmissionError> {
    let requested = payload
        .fee_payment
        .charge_limits()
        .iter()
        .find(|limit| limit.kind == FeeChargeKind::PipelineGas)
        .map(|limit| limit.asset_definition_id.canonical_address());
    let requested_is_accepted = requested.as_ref().is_some_and(|requested| {
        pipeline
            .gas
            .accepted_assets
            .iter()
            .any(|accepted| accepted == requested)
    });
    let sponsor_revision =
        payload
            .fee_payment
            .sponsor_program()
            .and_then(|(program_id, revision)| {
                world
                    .fee_sponsor_program_revisions()
                    .get(&FeeSponsorProgramRevisionKey::new(
                        program_id.clone(),
                        revision,
                    ))
            });
    let sponsor_covers = |asset: &str| {
        sponsor_revision.is_none_or(|revision| {
            revision
                .asset_budgets
                .iter()
                .any(|budget| budget.asset_definition_id.canonical_address() == asset)
        })
    };
    let selected = if validate_charge_limits {
        let requested = requested.ok_or_else(|| {
            NexusFeeAdmissionError::rejected(
                FeeRejectionCode::InvalidFeeIntent,
                "signed fee intent is missing PipelineGas charge limit",
            )
        })?;
        if !requested_is_accepted {
            return Err(NexusFeeAdmissionError::rejected(
                FeeRejectionCode::FeeAssetNotCovered,
                format!("pipeline gas asset `{requested}` is not accepted by node policy"),
            ));
        }
        requested
    } else if requested_is_accepted
        && requested
            .as_deref()
            .is_some_and(|asset| sponsor_covers(asset))
    {
        requested.expect("accepted requested pipeline gas asset exists")
    } else {
        pipeline
            .gas
            .accepted_assets
            .iter()
            .find(|asset| sponsor_covers(asset))
            .cloned()
            .ok_or_else(|| {
                NexusFeeAdmissionError::ConfigInvalid(
                    "pipeline gas is enabled without an accepted asset".to_owned(),
                )
            })?
    };

    let rate = pipeline
        .gas
        .units_per_gas
        .iter()
        .find(|rate| rate.asset == selected)
        .ok_or_else(|| {
            NexusFeeAdmissionError::ConfigInvalid(format!(
                "missing pipeline gas units_per_gas mapping for `{selected}`"
            ))
        })?;
    if rate.units_per_gas == 0 {
        return Err(NexusFeeAdmissionError::ConfigInvalid(format!(
            "pipeline gas units_per_gas mapping for `{selected}` must be positive"
        )));
    }

    let parsed = AssetDefinitionId::parse_address_literal(&selected).map_err(|_| {
        NexusFeeAdmissionError::ConfigInvalid(format!(
            "invalid pipeline gas asset `{selected}`; expected a canonical asset definition address"
        ))
    })?;
    let (asset_definition_id, definition) = if let Ok(definition) = world.asset_definition(&parsed)
    {
        (definition.id().clone(), definition)
    } else {
        world
            .asset_definitions()
            .iter()
            .find(|(id, _)| id.canonical_address() == selected)
            .map(|(id, definition)| (id.clone(), definition.clone()))
            .ok_or_else(|| {
                NexusFeeAdmissionError::ConfigInvalid(format!(
                    "pipeline gas asset `{selected}` is not registered"
                ))
            })?
    };
    Ok((asset_definition_id, definition, rate.units_per_gas))
}

fn authority_fee_asset_id(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    route_dataspace_id: Option<DataSpaceId>,
    charge: &FeeChargeBound,
) -> Result<AssetId, NexusFeeAdmissionError> {
    if charge.kind == FeeChargeKind::Nexus {
        return Ok(AssetId::new(
            charge.asset_definition_id.clone(),
            authority.clone(),
        ));
    }
    let definition = world
        .asset_definition(&charge.asset_definition_id)
        .map_err(|_| {
            NexusFeeAdmissionError::ConfigInvalid(format!(
                "quoted fee asset `{}` disappeared before authority balance evaluation",
                charge.asset_definition_id
            ))
        })?;
    let scope = match definition.balance_scope_policy() {
        AssetBalancePolicy::Global => AssetBalanceScope::Global,
        AssetBalancePolicy::DataspaceRestricted => {
            AssetBalanceScope::Dataspace(route_dataspace_id.unwrap_or(DataSpaceId::UNIVERSAL))
        }
    };
    Ok(AssetId::with_scope(
        charge.asset_definition_id.clone(),
        authority.clone(),
        scope,
    ))
}

fn evaluate_nexus_fee_admission_payload(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    payload: &TransactionPayload,
    observation_time_ms: u64,
    next_block_height: u64,
    route_dataspace_id: Option<DataSpaceId>,
    validate_charge_limits: bool,
) -> Result<FeeAdmissionQuote, NexusFeeAdmissionError> {
    let (tx_bytes_len, instruction_count, gas_used) = fee_bound_for_admission_payload(payload)?;
    let mut charges = Vec::with_capacity(2);
    if nexus.enabled {
        let fee = compute_nexus_fee_amount(&nexus.fees, tx_bytes_len, instruction_count, gas_used)
            .map_err(validation_fail_to_nexus_fee_admission_error)?;
        if !fee.is_zero()
            && nexus.fees.settlement_mode
                == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn
            && payload.fee_payment.sponsor_program().is_none()
        {
            reject_authority_lane_relay_burn_fee(&payload.authority)?;
        }
        let asset_definition_id = crate::block::parse_asset_definition_literal_with_world(
            world,
            &nexus.fees.fee_asset_id,
            observation_time_ms,
        )
        .ok_or_else(|| {
            NexusFeeAdmissionError::ConfigInvalid(
                "invalid Nexus fee asset; expected a registered canonical asset definition"
                    .to_owned(),
            )
        })?;
        if !fee.is_zero() {
            charges.push(FeeChargeBound {
                kind: FeeChargeKind::Nexus,
                asset_definition_id,
                max_bound: fee,
            });
        }
    }
    if pipeline_gas_component_enabled(nexus, pipeline) && gas_used > 0 {
        let (asset_definition_id, _definition, units_per_gas) =
            resolve_pipeline_gas_quote_asset(world, pipeline, payload, validate_charge_limits)?;
        let max_bound = Quantity::from(u128::from(gas_used) * u128::from(units_per_gas));
        if !max_bound.is_zero() {
            charges.push(FeeChargeBound {
                kind: FeeChargeKind::PipelineGas,
                asset_definition_id,
                max_bound,
            });
        }
    }
    charges.sort_by_key(|charge| charge.kind);
    let intent = &payload.fee_payment;
    if validate_charge_limits {
        validate_signed_charge_limits(intent, &charges)?;
    }

    match intent.sponsor_program() {
        None => {
            let mut required_by_asset = BTreeMap::<AssetId, Quantity>::new();
            let mut authority_charge_assets = BTreeMap::new();
            for charge in &charges {
                let payer_asset =
                    authority_fee_asset_id(world, &payload.authority, route_dataspace_id, charge)?;
                authority_charge_assets.insert(charge.kind, payer_asset.clone());
                let current = required_by_asset
                    .get(&payer_asset)
                    .cloned()
                    .unwrap_or_else(Quantity::zero);
                required_by_asset.insert(
                    payer_asset,
                    checked_quantity_add(&current, &charge.max_bound, "authority charge")?,
                );
            }
            let mut authority_balances = BTreeMap::new();
            for (payer_asset, required) in required_by_asset {
                let available = world
                    .assets()
                    .get(&payer_asset)
                    .map_or_else(Quantity::zero, |balance| balance.as_ref().clone());
                if available < required {
                    return Err(NexusFeeAdmissionError::rejected(
                        FeeRejectionCode::AuthorityPayerInsufficient,
                        format!(
                            "fee balance `{payer_asset}` for authority `{}` is insufficient: requires {required}, available {available}",
                            payload.authority
                        ),
                    ));
                }
                authority_balances.insert(payer_asset, available);
            }
            Ok(FeeAdmissionQuote {
                charges,
                debit_source: FeeDebitSource::Account(payload.authority.clone()),
                program_revision: None,
                relay_leases: BTreeMap::new(),
                capacities: BTreeMap::new(),
                authority_balances,
                authority_charge_assets,
            })
        }
        Some((program_id, program_revision)) => {
            let resolved = resolve_fee_sponsor_program(
                world,
                nexus,
                program_id,
                program_revision,
                &payload.authority,
                payload,
                route_dataspace_id,
                next_block_height,
            )?;
            let capacities = evaluate_fee_sponsor_capacity(
                world,
                &resolved,
                &payload.authority,
                next_block_height,
                &charges,
            )?;
            let relay_leases = if nexus.fees.settlement_mode
                == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn
            {
                select_fee_sponsor_relay_leases(
                    world,
                    program_id,
                    program_revision,
                    route_dataspace_id,
                    next_block_height,
                    &charges,
                )?
            } else {
                BTreeMap::new()
            };
            Ok(FeeAdmissionQuote {
                charges,
                debit_source: FeeDebitSource::SponsorProgram(program_id.clone()),
                program_revision: Some(program_revision),
                relay_leases,
                capacities,
                authority_balances: BTreeMap::new(),
                authority_charge_assets: BTreeMap::new(),
            })
        }
    }
}

/// Quote and validate the exact fee funding source for a canonical unsigned draft.
///
/// The fee byte component is measured over the canonical [`TransactionPayload`]
/// encoding, so this result remains identical after the payload is signed. The
/// supplied intent must already contain adequate signature-bound charge limits.
/// Protocol and successful-claim exemptions return an accepted zero-component
/// quote because execution skips the same exact signed payloads.
pub fn quote_nexus_fee_admission_payload(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    payload: &TransactionPayload,
    observation_time_ms: u64,
    next_block_height: u64,
    route_dataspace_id: Option<DataSpaceId>,
) -> Result<FeeAdmissionQuote, NexusFeeAdmissionError> {
    if fee_exempt_payload(world, nexus, payload, observation_time_ms) {
        return Ok(fee_exempt_admission_quote(payload));
    }
    evaluate_nexus_fee_admission_payload(
        world,
        nexus,
        pipeline,
        payload,
        observation_time_ms,
        next_block_height,
        route_dataspace_id,
        true,
    )
}

fn fee_intent_with_exact_bounds(
    template: &FeePaymentIntent,
    charges: &[FeeChargeBound],
) -> FeePaymentIntent {
    let limits = charges
        .iter()
        .map(|charge| {
            FeeChargeLimit::new(
                charge.kind,
                charge.asset_definition_id.clone(),
                charge.max_bound.clone(),
            )
        })
        .collect();
    match template {
        FeePaymentIntent::Authority(payment) => {
            FeePaymentIntent::authority(limits, payment.gas_limit)
        }
        FeePaymentIntent::Sponsor(payment) => FeePaymentIntent::sponsor(
            payment.program_id.clone(),
            payment.program_revision,
            limits,
            payment.gas_limit,
        ),
    }
}

fn fee_exempt_admission_quote(payload: &TransactionPayload) -> FeeAdmissionQuote {
    let (debit_source, program_revision) = payload.fee_payment.sponsor_program().map_or_else(
        || (FeeDebitSource::Account(payload.authority.clone()), None),
        |(program_id, revision)| {
            (
                FeeDebitSource::SponsorProgram(program_id.clone()),
                Some(revision),
            )
        },
    );
    FeeAdmissionQuote {
        charges: Vec::new(),
        debit_source,
        program_revision,
        relay_leases: BTreeMap::new(),
        capacities: BTreeMap::new(),
        authority_balances: BTreeMap::new(),
        authority_charge_assets: BTreeMap::new(),
    }
}

/// Discover the exact charge limits for an unsigned transaction draft.
///
/// Callers may supply empty or stale limits. Core deterministically reaches a
/// fixed point because the limits themselves contribute to the canonical byte
/// fee, then returns the exact [`FeePaymentIntent`] to place in the payload
/// before signing. Exempt payloads canonicalize directly to empty charge limits.
/// Queue admission intentionally uses the strict quote API.
pub fn quote_nexus_fee_admission_draft(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    payload: &TransactionPayload,
    observation_time_ms: u64,
    next_block_height: u64,
    route_dataspace_id: Option<DataSpaceId>,
) -> Result<FeeAdmissionDraftQuote, NexusFeeAdmissionError> {
    if fee_exempt_payload(world, nexus, payload, observation_time_ms) {
        return Ok(FeeAdmissionDraftQuote {
            quote: fee_exempt_admission_quote(payload),
            recommended_intent: fee_intent_with_exact_bounds(&payload.fee_payment, &[]),
        });
    }
    let mut candidate = payload.clone();
    // Canonical numeric and sequence encodings settle after only a few boundary
    // crossings. Keep a hard deterministic guard against malformed schedules.
    for _ in 0..32 {
        let quote = evaluate_nexus_fee_admission_payload(
            world,
            nexus,
            pipeline,
            &candidate,
            observation_time_ms,
            next_block_height,
            route_dataspace_id,
            false,
        )?;
        let recommended_intent =
            fee_intent_with_exact_bounds(&candidate.fee_payment, &quote.charges);
        if candidate.fee_payment == recommended_intent {
            let quote = evaluate_nexus_fee_admission_payload(
                world,
                nexus,
                pipeline,
                &candidate,
                observation_time_ms,
                next_block_height,
                route_dataspace_id,
                true,
            )?;
            return Ok(FeeAdmissionDraftQuote {
                quote,
                recommended_intent,
            });
        }
        candidate.fee_payment = recommended_intent;
    }
    Err(NexusFeeAdmissionError::ConfigInvalid(
        "fee quote did not converge to a canonical charge-limit fixed point".to_owned(),
    ))
}

/// Quote and validate the fee funding source selected by a signed transaction.
///
/// This is the queue/admission wrapper around
/// [`quote_nexus_fee_admission_payload`]; signatures do not affect fee bytes.
pub fn quote_nexus_fee_admission(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    transaction: &SignedTransaction,
    observation_time_ms: u64,
    next_block_height: u64,
    route_dataspace_id: Option<DataSpaceId>,
) -> Result<FeeAdmissionQuote, NexusFeeAdmissionError> {
    quote_nexus_fee_admission_payload(
        world,
        nexus,
        pipeline,
        transaction.payload(),
        observation_time_ms,
        next_block_height,
        route_dataspace_id,
    )
}

/// Return whether fee processing is running inside the chain's initial genesis block.
///
/// The empty committed-block history keeps a genesis-shaped header replayed against live state
/// subject to ordinary signed fee limits.
fn is_initial_genesis_context(state_transaction: &StateTransaction<'_, '_>) -> bool {
    state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty()
}

pub(crate) fn quote_external_nexus_fee_admission(
    world: &impl WorldReadOnly,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    transaction: &SignedTransaction,
    observation_time_ms: u64,
    next_block_height: u64,
    route_dataspace_id: Option<DataSpaceId>,
) -> Result<Option<FeeAdmissionQuote>, NexusFeeAdmissionError> {
    if fee_exempt_transaction(world, nexus, transaction, observation_time_ms) {
        return Ok(None);
    }

    quote_nexus_fee_admission(
        world,
        nexus,
        pipeline,
        transaction,
        observation_time_ms,
        next_block_height,
        route_dataspace_id,
    )
    .map(|quote| (!quote.charges.is_empty()).then_some(quote))
}

/// Revalidate the exact signed fee intent against the state used for block execution.
///
/// Queue reservations are an availability optimization, not consensus
/// authority. Except for the authentic initial genesis bootstrap, every
/// execution path, including overlay application, must run this check before
/// applying business effects so a block producer cannot bypass signed maxima,
/// sponsor rules, budgets, or payer balance checks.
pub(crate) fn validate_transaction_fee_admission(
    state_transaction: &mut StateTransaction<'_, '_>,
    transaction: &SignedTransaction,
) -> Result<(), ValidationFail> {
    if is_initial_genesis_context(state_transaction)
        || fee_exempt_transaction(
            &state_transaction.world,
            &state_transaction.nexus,
            transaction,
            state_transaction.block_unix_timestamp_ms(),
        )
    {
        return Ok(());
    }

    Executor::refresh_gas_from_parameters(state_transaction)?;
    if state_transaction.nexus.enabled
        || pipeline_gas_component_enabled(&state_transaction.nexus, &state_transaction.pipeline)
    {
        quote_nexus_fee_admission(
            &state_transaction.world,
            &state_transaction.nexus,
            &state_transaction.pipeline,
            transaction,
            state_transaction.block_unix_timestamp_ms(),
            state_transaction.block_height(),
            state_transaction.current_dataspace_id,
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
    }
    Ok(())
}

/// Charge gas and Nexus fees for a transaction that was applied via overlay execution paths.
///
/// Overlay execution bypasses `Executor::execute_transaction`, so this helper mirrors the
/// fee-accounting behavior that `execute_transaction` performs for each committed transaction.
#[allow(dead_code)]
pub(crate) fn charge_fees_for_applied_overlay(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    transaction: &SignedTransaction,
    overlay: &crate::pipeline::overlay::TxOverlay,
) -> Result<(), ValidationFail> {
    let tx_bytes_len = to_bytes(transaction.payload())
        .map(|bytes| bytes.len())
        .map_err(|err| {
            ValidationFail::InternalError(format!(
                "failed to encode transaction for fee metering: {err}"
            ))
        })?;
    charge_fees_for_applied_overlay_with_encoded_len(
        state_transaction,
        authority,
        transaction,
        overlay,
        tx_bytes_len,
    )
}

/// Charge gas and Nexus fees for an overlay-applied transaction using trusted local metadata.
///
/// The supplied encoded length is retained for call-site compatibility, but
/// canonical fee metering is derived locally from the unsigned payload so a
/// pre-signing quote and committed execution cannot diverge.
pub(crate) fn charge_fees_for_applied_overlay_with_encoded_len(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    transaction: &SignedTransaction,
    overlay: &crate::pipeline::overlay::TxOverlay,
    _tx_bytes_len: usize,
) -> Result<(), ValidationFail> {
    // Genesis transactions are bootstrap operations and must remain fee-free.
    if is_initial_genesis_context(state_transaction) {
        return Ok(());
    }
    let tx_bytes_len = to_bytes(transaction.payload())
        .map(|bytes| bytes.len())
        .map_err(|err| {
            ValidationFail::InternalError(format!(
                "failed to encode transaction payload for fee metering: {err}"
            ))
        })?;

    let fee_sponsor = transaction
        .fee_payment_intent()
        .sponsor_program()
        .map(|(program_id, _)| program_id.clone());
    let skip_nexus_fee = fee_exempt_transaction(
        &state_transaction.world,
        &state_transaction.nexus,
        transaction,
        state_transaction.block_unix_timestamp_ms(),
    );

    // Admission captured the governed gas policy before business effects were applied.
    // Keep that immutable snapshot for settlement so this transaction cannot alter its
    // own fee asset, rate, or destination account through the overlay.

    let gas_asset_opt = transaction
        .fee_payment_intent()
        .charge_limits()
        .iter()
        .find(|limit| limit.kind == FeeChargeKind::PipelineGas)
        .map(|limit| limit.asset_definition_id.canonical_address());
    let gas_limit_md = transaction_gas_limit(transaction);
    let pipeline_gas = &state_transaction.pipeline.gas;
    let pipeline_gas_bound = fee_bound_for_admission(transaction)
        .map_err(nexus_fee_admission_error_to_validation_fail)?
        .2;
    if !skip_nexus_fee
        && pipeline_gas_component_enabled(&state_transaction.nexus, &state_transaction.pipeline)
        && pipeline_gas_bound > 0
    {
        let Some(ref gas_asset_id_str) = gas_asset_opt else {
            return Err(ValidationFail::NotPermitted(
                "missing pipeline gas charge limit in fee payment intent".to_owned(),
            ));
        };
        if !pipeline_gas
            .accepted_assets
            .iter()
            .any(|a| a == gas_asset_id_str)
        {
            return Err(ValidationFail::NotPermitted(format!(
                "gas asset `{gas_asset_id_str}` is not accepted by node policy"
            )));
        }
    }

    let (gas_used, instruction_count, require_gas_limit) = match transaction.instructions() {
        Executable::ContractCall(_) | Executable::Ivm(_) => (
            overlay.ivm_gas_used().ok_or_else(|| {
                ValidationFail::InternalError(
                    "missing IVM gas usage metadata for overlay-applied transaction".to_owned(),
                )
            })?,
            0,
            true,
        ),
        Executable::Instructions(_) => (
            isi_gas::meter_instructions(overlay.instruction_slice()),
            overlay.instruction_count(),
            false,
        ),
        Executable::IvmProved(_) => (
            overlay.ivm_gas_used().ok_or_else(|| {
                ValidationFail::InternalError(
                    "missing replayed IVM gas usage metadata for proved overlay transaction"
                        .to_owned(),
                )
            })?,
            overlay.instruction_count(),
            true,
        ),
        Executable::Batch(_) => {
            return Err(ValidationFail::InternalError(
                "mixed batch reached overlay fee settlement".to_owned(),
            ));
        }
    };

    if require_gas_limit && gas_limit_md.is_none() {
        return Err(ValidationFail::NotPermitted(
            "missing gas limit in fee payment intent".to_owned(),
        ));
    }
    if let Some(limit) = gas_limit_md
        && gas_used > limit
    {
        return Err(ValidationFail::NotPermitted(format!(
            "out of gas: used {gas_used} > limit {limit}"
        )));
    }

    let confidential_delta = overlay
        .instruction_slice()
        .iter()
        .map(crate::gas::confidential_gas_cost)
        .sum::<u64>();
    if confidential_delta > 0 {
        state_transaction.record_confidential_gas_delta(confidential_delta);
    }
    state_transaction.last_tx_gas_used = gas_used;
    Executor::enforce_transaction_gas_fits_block(state_transaction, gas_used)?;

    let tx_hash = transaction.hash();
    let settlement_source_id = {
        let mut bytes = [0u8; iroha_crypto::Hash::LENGTH];
        bytes.copy_from_slice(tx_hash.as_ref());
        bytes
    };

    if should_charge_pipeline_gas_asset(
        skip_nexus_fee,
        state_transaction.nexus.enabled,
        &state_transaction.nexus.fees,
        &gas_asset_opt,
    ) && let Some(gas_asset_id_str) = gas_asset_opt
    {
        Executor::charge_pipeline_gas_asset_fee(
            state_transaction,
            authority,
            transaction,
            tx_hash,
            settlement_source_id,
            &gas_asset_id_str,
            gas_used,
            fee_sponsor.as_ref(),
        )?;
    }

    if !skip_nexus_fee {
        Executor::charge_nexus_fees(
            state_transaction,
            authority,
            transaction,
            tx_hash,
            fee_sponsor,
            tx_bytes_len,
            instruction_count,
            gas_used,
        )?;
    }

    Ok(())
}

/// Charge fees for a rejected mixed batch after its staged business effects were discarded.
///
/// Mixed batches execute directly against a live [`StateTransaction`] instead of producing a
/// [`crate::pipeline::overlay::TxOverlay`]. The caller must therefore pass the gas captured before
/// dropping that failed transaction and invoke this helper on a fresh fee-only transaction.
pub(crate) fn charge_fees_for_rejected_live_batch(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    transaction: &SignedTransaction,
    gas_used: u64,
) -> Result<(), ValidationFail> {
    if is_initial_genesis_context(state_transaction) {
        return Ok(());
    }

    let instruction_count = match transaction.instructions() {
        Executable::Batch(items) => items
            .iter()
            .filter(|item| matches!(item, ExecutableBatchItem::Instruction(_)))
            .count(),
        _ => {
            return Err(ValidationFail::InternalError(
                "non-batch transaction reached rejected live-batch fee settlement".to_owned(),
            ));
        }
    };
    let tx_bytes_len = to_bytes(transaction.payload())
        .map(|bytes| bytes.len())
        .map_err(|err| {
            ValidationFail::InternalError(format!(
                "failed to encode transaction payload for fee metering: {err}"
            ))
        })?;
    let fee_sponsor = transaction
        .fee_payment_intent()
        .sponsor_program()
        .map(|(program_id, _)| program_id.clone());
    let skip_nexus_fee = fee_exempt_transaction(
        &state_transaction.world,
        &state_transaction.nexus,
        transaction,
        state_transaction.block_unix_timestamp_ms(),
    );
    let gas_asset_opt = transaction
        .fee_payment_intent()
        .charge_limits()
        .iter()
        .find(|limit| limit.kind == FeeChargeKind::PipelineGas)
        .map(|limit| limit.asset_definition_id.canonical_address());
    let tx_hash = transaction.hash();
    let settlement_source_id = {
        let mut bytes = [0_u8; iroha_crypto::Hash::LENGTH];
        bytes.copy_from_slice(tx_hash.as_ref());
        bytes
    };

    Executor::settle_live_transaction_fees(
        state_transaction,
        authority,
        transaction,
        tx_hash,
        settlement_source_id,
        gas_used,
        instruction_count,
        tx_bytes_len,
        gas_asset_opt,
        fee_sponsor,
        skip_nexus_fee,
    )
}

fn live_batch_overlay_byte_size(instructions: &[InstructionBox]) -> u64 {
    instructions.iter().fold(0_u64, |total, instruction| {
        total.saturating_add(u64::try_from(instruction.encode().len()).unwrap_or(u64::MAX))
    })
}

fn enforce_live_batch_overlay_limits(
    max_instructions: usize,
    max_bytes: u64,
    instruction_count: usize,
    byte_size: u64,
) -> Result<(), ValidationFail> {
    if max_instructions > 0 && instruction_count > max_instructions {
        return Err(ValidationFail::NotPermitted(format!(
            "overlay exceeds max instructions: {instruction_count} > {max_instructions}"
        )));
    }
    if max_bytes > 0 && byte_size > max_bytes {
        return Err(ValidationFail::NotPermitted(format!(
            "overlay exceeds max bytes: {byte_size} > {max_bytes}"
        )));
    }
    Ok(())
}

impl Executor {
    fn resolve_pipeline_gas_asset_definition(
        state_transaction: &StateTransaction<'_, '_>,
        gas_asset_id_str: &str,
    ) -> Result<(AssetDefinitionId, AssetDefinition), ValidationFail> {
        let parsed = AssetDefinitionId::parse_address_literal(gas_asset_id_str).map_err(|_| {
            ValidationFail::NotPermitted(
                "invalid gas_asset_id; expected an unprefixed Base58 asset definition id"
                    .to_owned(),
            )
        })?;

        if let Ok(definition) = state_transaction.world.asset_definition(&parsed) {
            return Ok((definition.id().clone(), definition));
        }

        state_transaction
            .world
            .asset_definitions()
            .iter()
            .find(|(id, _)| id.canonical_address() == gas_asset_id_str)
            .map(|(id, definition)| (id.clone(), definition.clone()))
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "gas asset `{gas_asset_id_str}` is not registered"
                ))
            })
    }

    fn enforce_transaction_gas_fits_block(
        state_transaction: &StateTransaction<'_, '_>,
        gas_used: u64,
    ) -> Result<(), ValidationFail> {
        if gas_used == 0 || state_transaction.gas_limit_per_block == 0 {
            return Ok(());
        }
        let total = state_transaction
            .gas_used_in_block_so_far
            .saturating_add(gas_used);
        if total > state_transaction.gas_limit_per_block {
            return Err(ValidationFail::NotPermitted(format!(
                "block gas limit exceeded: {total} > {}",
                state_transaction.gas_limit_per_block
            )));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn record_pipeline_gas_settlement_receipt(
        state_transaction: &mut StateTransaction<'_, '_>,
        tx_hash: iroha_crypto::HashOf<SignedTransaction>,
        source_id: [u8; iroha_crypto::Hash::LENGTH],
        asset_definition_id: AssetDefinitionId,
        local_amount: Quantity,
        twap_local_per_xor: Numeric,
        liquidity_profile: LiquidityProfile,
        volatility_bucket: VolatilityBucket,
    ) -> Result<(), ValidationFail> {
        let block_timestamp_ms_u128 = state_transaction._curr_block.creation_time().as_millis();
        let block_timestamp_ms = u64::try_from(block_timestamp_ms_u128).unwrap_or(u64::MAX);
        let quote = state_transaction
            .settlement_engine()
            .quote(
                source_id,
                local_amount,
                twap_local_per_xor.clone(),
                liquidity_profile,
                volatility_bucket,
                block_timestamp_ms,
            )
            .map_err(|err| {
                ValidationFail::NotPermitted(format!("gas settlement quote failed: {err}"))
            })?;
        let config_snapshot = state_transaction.settlement_engine().config();
        let twap_window_seconds = config_snapshot.twap_window.whole_seconds().max(0);
        let twap_window_seconds = u32::try_from(twap_window_seconds).unwrap_or(u32::MAX);
        let xor_due = quote.xor_due.into_quantity();
        let xor_after_haircut = quote.xor_after_haircut.into_quantity();
        let xor_variance = xor_due.checked_sub(&xor_after_haircut).map_err(|err| {
            ValidationFail::NotPermitted(format!(
                "settlement haircut exceeds XOR due or cannot be represented: {err}"
            ))
        })?;
        let pending = PendingSettlement {
            source_id,
            asset_definition_id,
            local_amount: quote.receipt.local_amount,
            xor_due,
            xor_after_haircut,
            xor_variance,
            timestamp_ms: block_timestamp_ms,
            liquidity_profile,
            volatility_bucket,
            twap_local_per_xor,
            epsilon_bps: quote.effective_epsilon_bps,
            twap_window_seconds,
            oracle_timestamp_ms: block_timestamp_ms,
        };
        state_transaction.record_settlement_receipt(tx_hash, pending);
        Ok(())
    }

    fn consume_fee_sponsor_relay_lease(
        state_transaction: &mut StateTransaction<'_, '_>,
        program_id: &FeeSponsorProgramId,
        program_revision: u64,
        asset_definition_id: &AssetDefinitionId,
        amount: &Quantity,
        directly_settled: bool,
    ) -> Result<iroha_crypto::Hash, ValidationFail> {
        let (record, _) = select_fee_sponsor_relay_lease(
            &state_transaction.world,
            program_id,
            program_revision,
            asset_definition_id,
            state_transaction.current_dataspace_id,
            state_transaction.block_height(),
            amount,
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let executed_key = fee_sponsor_vault_allocation_usage_state_key(&record.lease_id)
            .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let settled_key = fee_sponsor_vault_allocation_settled_usage_state_key(&record.lease_id)
            .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let executed =
            fee_sponsor_vault_allocation_quantity_at(&state_transaction.world, &executed_key)
                .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let settled =
            fee_sponsor_vault_allocation_quantity_at(&state_transaction.world, &settled_key)
                .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let spent = core::cmp::max(executed, settled.clone());
        let updated_executed = spent.checked_add(amount).map_err(|_| {
            ValidationFail::InternalError(
                "verified fee sponsor vault allocation usage overflow".to_owned(),
            )
        })?;
        if updated_executed > record.verified_allocation {
            return Err(ValidationFail::NotPermitted(format!(
                "verified fee sponsor spend lease `{}` is insufficient",
                record.lease_id
            )));
        }
        let encoded = norito::to_bytes(&updated_executed).map_err(|err| {
            ValidationFail::InternalError(format!(
                "failed to encode verified fee sponsor vault allocation usage: {err}"
            ))
        })?;
        state_transaction
            .world
            .smart_contract_state
            .insert(executed_key, encoded);
        if directly_settled {
            let updated_settled = settled.checked_add(amount).map_err(|_| {
                ValidationFail::InternalError(
                    "settled verified fee sponsor vault allocation usage overflow".to_owned(),
                )
            })?;
            let settled_encoded = norito::to_bytes(&updated_settled).map_err(|err| {
                ValidationFail::InternalError(format!(
                    "failed to encode settled verified fee sponsor vault allocation usage: {err}"
                ))
            })?;
            state_transaction
                .world
                .smart_contract_state
                .insert(settled_key, settled_encoded);
        }
        Ok(record.lease_id)
    }

    fn increment_fee_sponsor_counter(
        state_transaction: &mut StateTransaction<'_, '_>,
        key: FeeSponsorBudgetCounterKey,
        amount: &Quantity,
    ) -> Result<(), ValidationFail> {
        let spent = state_transaction
            .world
            .fee_sponsor_budget_counters
            .get(&key)
            .map_or_else(Quantity::zero, |counter| counter.spent.clone())
            .checked_add(amount)
            .map_err(|_| {
                ValidationFail::InternalError(
                    "fee sponsor budget counter arithmetic overflow".to_owned(),
                )
            })?;
        state_transaction
            .world
            .fee_sponsor_budget_counters
            .insert(key.clone(), FeeSponsorBudgetCounter { key, spent });
        Ok(())
    }

    fn debit_fee_sponsor_program(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: &SignedTransaction,
        program_id: &FeeSponsorProgramId,
        kind: FeeChargeKind,
        asset_definition_id: &AssetDefinitionId,
        amount: &Quantity,
    ) -> Result<(), ValidationFail> {
        let Some((selected_program, program_revision)) =
            transaction.fee_payment_intent().sponsor_program()
        else {
            return Err(ValidationFail::InternalError(
                "sponsor-program debit requested for an authority-paid transaction".to_owned(),
            ));
        };
        if selected_program != program_id {
            return Err(ValidationFail::InternalError(
                "sponsor-program debit does not match the signed fee intent".to_owned(),
            ));
        }
        let resolved = resolve_fee_sponsor_program(
            &state_transaction.world,
            &state_transaction.nexus,
            program_id,
            program_revision,
            authority,
            transaction.payload(),
            state_transaction.current_dataspace_id,
            state_transaction.block_height(),
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let charge = FeeChargeBound {
            kind,
            asset_definition_id: asset_definition_id.clone(),
            max_bound: amount.clone(),
        };
        validate_signed_charge_limits(
            transaction.fee_payment_intent(),
            core::slice::from_ref(&charge),
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
        evaluate_fee_sponsor_capacity(
            &state_transaction.world,
            &resolved,
            authority,
            state_transaction.block_height(),
            core::slice::from_ref(&charge),
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;

        let budget = resolved
            .revision
            .asset_budgets
            .iter()
            .find(|budget| &budget.asset_definition_id == asset_definition_id)
            .ok_or_else(|| {
                ValidationFail::InternalError(
                    "validated fee sponsor budget disappeared before debit".to_owned(),
                )
            })?;
        let vault_key = FeeSponsorVaultKey {
            program_id: program_id.clone(),
            asset_definition_id: asset_definition_id.clone(),
        };
        let mut vault = state_transaction
            .world
            .fee_sponsor_vaults
            .get(&vault_key)
            .cloned()
            .ok_or_else(|| {
                ValidationFail::InternalError(
                    "validated fee sponsor vault disappeared before debit".to_owned(),
                )
            })?;
        vault.balance = vault.balance.checked_sub(amount).map_err(|_| {
            ValidationFail::InternalError(
                "validated fee sponsor vault became insufficient before debit".to_owned(),
            )
        })?;
        state_transaction
            .world
            .fee_sponsor_vaults
            .insert(vault_key, vault);

        let epoch =
            state_transaction.block_height().saturating_sub(1) / budget.epoch_length_blocks.get();
        for window in [
            FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow {
                height: state_transaction.block_height(),
            }),
            FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow { epoch }),
            FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
                epoch,
                beneficiary: authority.clone(),
            }),
        ] {
            Self::increment_fee_sponsor_counter(
                state_transaction,
                FeeSponsorBudgetCounterKey {
                    program_id: program_id.clone(),
                    asset_definition_id: asset_definition_id.clone(),
                    window,
                },
                amount,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn charge_pipeline_gas_asset_fee(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: &SignedTransaction,
        tx_hash: iroha_crypto::HashOf<SignedTransaction>,
        settlement_source_id: [u8; iroha_crypto::Hash::LENGTH],
        gas_asset_id_str: &str,
        gas_used: u64,
        fee_sponsor: Option<&FeeSponsorProgramId>,
    ) -> Result<(), ValidationFail> {
        let gas_rate = state_transaction
            .pipeline
            .gas
            .units_per_gas
            .iter()
            .find(|rate| rate.asset == gas_asset_id_str)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "missing units_per_gas mapping for `{gas_asset_id_str}`"
                ))
            })?;
        let units_per_gas = gas_rate.units_per_gas;
        let twap_local_per_xor = gas_rate.twap_local_per_xor.clone();
        let volatility_bucket = convert_volatility_bucket(gas_rate.volatility);
        let liquidity_profile = match gas_rate.liquidity {
            GasLiquidity::Tier1 => LiquidityProfile::Tier1,
            GasLiquidity::Tier2 => LiquidityProfile::Tier2,
            GasLiquidity::Tier3 => LiquidityProfile::Tier3,
        };

        if gas_used == 0 || units_per_gas == 0 {
            return Ok(());
        }

        let tech_account: AccountId = parse_account_id_literal(
            &state_transaction.world,
            &state_transaction.nexus.dataspace_catalog,
            &state_transaction.pipeline.gas.tech_account_id,
            state_transaction.block_unix_timestamp_ms(),
        )
        .ok_or_else(|| {
            ValidationFail::InternalError(
                "invalid pipeline.gas.tech_account_id; expected canonical I105 account id or on-chain alias"
                    .to_owned(),
            )
        })?;
        let (asset_definition_id, definition) =
            Self::resolve_pipeline_gas_asset_definition(state_transaction, gas_asset_id_str)?;

        // The product of two `u64` values is always exactly representable in
        // `u128`; keep fee consensus arithmetic exact instead of silently
        // selecting a saturation policy that can never be reached here.
        let fee_u128 = u128::from(gas_used) * u128::from(units_per_gas);
        if fee_u128 == 0 {
            return Ok(());
        }
        let qty = Quantity::from(fee_u128);
        let actual_charge = FeeChargeBound {
            kind: FeeChargeKind::PipelineGas,
            asset_definition_id: asset_definition_id.clone(),
            max_bound: qty.clone(),
        };
        validate_signed_charge_limits(
            transaction.fee_payment_intent(),
            core::slice::from_ref(&actual_charge),
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let payer = if let Some(program_id) = fee_sponsor {
            let relay_program_revision = (state_transaction.nexus.fees.settlement_mode
                == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn)
                .then(|| {
                    transaction
                        .fee_payment_intent()
                        .sponsor_program()
                        .map(|(_, revision)| revision)
                        .ok_or_else(|| {
                            ValidationFail::InternalError(
                                "sponsored PipelineGas charge is missing its signed program revision"
                                    .to_owned(),
                            )
                        })
                })
                .transpose()?;
            if let Some(program_revision) = relay_program_revision {
                select_fee_sponsor_relay_lease(
                    &state_transaction.world,
                    program_id,
                    program_revision,
                    &asset_definition_id,
                    state_transaction.current_dataspace_id,
                    state_transaction.block_height(),
                    &qty,
                )
                .map_err(nexus_fee_admission_error_to_validation_fail)?;
            }
            Self::debit_fee_sponsor_program(
                state_transaction,
                authority,
                transaction,
                program_id,
                FeeChargeKind::PipelineGas,
                &asset_definition_id,
                &qty,
            )?;
            if let Some(program_revision) = relay_program_revision {
                Self::consume_fee_sponsor_relay_lease(
                    state_transaction,
                    program_id,
                    program_revision,
                    &asset_definition_id,
                    &qty,
                    true,
                )?;
            }
            state_transaction
                .nexus
                .fees
                .sponsor_vault_custody_account_id
                .clone()
        } else {
            authority.clone()
        };
        let payer_scope = match definition.balance_scope_policy() {
            AssetBalancePolicy::Global => AssetBalanceScope::Global,
            AssetBalancePolicy::DataspaceRestricted => AssetBalanceScope::Dataspace(
                state_transaction
                    .current_dataspace_id
                    .unwrap_or(DataSpaceId::UNIVERSAL),
            ),
        };
        let payer_asset = AssetId::with_scope(asset_definition_id.clone(), payer, payer_scope);
        let transfer_result = if fee_sponsor.is_some() {
            crate::smartcontracts::isi::asset::isi::execute_fee_sponsor_custody_transfer(
                state_transaction,
                authority,
                payer_asset,
                tech_account,
                qty.clone(),
            )
        } else {
            let transfer = iroha_data_model::isi::Transfer::<
                Asset,
                Quantity,
                iroha_data_model::account::Account,
            >::asset_quantity(payer_asset, qty.clone(), tech_account);
            let instr: DMInstructionBox = transfer.into();
            execute_gas_fee_transfer_instruction(&definition, instr, authority, state_transaction)
        };
        transfer_result.map_err(|err| {
            iroha_logger::debug!(
                ?err,
                authority = %authority,
                "gas fee transfer failed to apply"
            );
            ValidationFail::from(err)
        })?;
        #[cfg(feature = "telemetry")]
        {
            let delta = u64::try_from(fee_u128.min(u128::from(u64::MAX))).unwrap_or(u64::MAX);
            state_transaction.stage_block_fee_amount(Quantity::from(delta));
        }

        Self::record_pipeline_gas_settlement_receipt(
            state_transaction,
            tx_hash,
            settlement_source_id,
            asset_definition_id,
            qty,
            twap_local_per_xor,
            liquidity_profile,
            volatility_bucket,
        )
    }

    #[allow(clippy::too_many_lines)]
    fn charge_nexus_fees(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: &SignedTransaction,
        tx_hash: iroha_crypto::HashOf<SignedTransaction>,
        sponsor: Option<FeeSponsorProgramId>,
        tx_bytes_len: usize,
        instruction_count: usize,
        gas_used: u64,
    ) -> Result<(), ValidationFail> {
        if !state_transaction.nexus.enabled {
            return Ok(());
        }
        let cfg = state_transaction.nexus.fees.clone();
        let fee = compute_nexus_fee_amount(&cfg, tx_bytes_len, instruction_count, gas_used)?;

        if fee.is_zero() {
            return Ok(());
        }
        if cfg.settlement_mode
            == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn
            && sponsor.is_none()
        {
            reject_authority_lane_relay_burn_fee(authority)
                .map_err(nexus_fee_admission_error_to_validation_fail)?;
        }
        let payer_kind = if sponsor.is_some() {
            NexusFeePayer::Sponsor
        } else {
            NexusFeePayer::Payer
        };
        let asset_def = crate::block::parse_asset_definition_literal_with_world(
            &state_transaction.world,
            &cfg.fee_asset_id,
            state_transaction.block_unix_timestamp_ms(),
        )
        .ok_or_else(|| {
            let reason =
                "invalid nexus fee asset id; expected canonical Base58 asset definition id or active asset alias"
                    .to_owned();
            sumeragi_status::record_nexus_fee_event(NexusFeeEvent::ConfigInvalid {
                reason: reason.clone(),
            });
            warn!(target: "economics", "nexus fee rejected: {reason}");
            ValidationFail::NotPermitted(reason)
        })?;
        let actual_charge = FeeChargeBound {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: asset_def.clone(),
            max_bound: fee.clone(),
        };
        validate_signed_charge_limits(
            transaction.fee_payment_intent(),
            core::slice::from_ref(&actual_charge),
        )
        .map_err(nexus_fee_admission_error_to_validation_fail)?;
        let (payer, payer_id, program_revision, relay_lease_id) =
            if let Some(program_id) = sponsor.as_ref() {
                let program_revision = transaction
                    .fee_payment_intent()
                    .sponsor_program()
                    .map(|(_, revision)| revision)
                    .ok_or_else(|| {
                        ValidationFail::InternalError(
                            "sponsored Nexus fee is missing its signed program revision".to_owned(),
                        )
                    })?;
                Self::debit_fee_sponsor_program(
                    state_transaction,
                    authority,
                    transaction,
                    program_id,
                    FeeChargeKind::Nexus,
                    &asset_def,
                    &fee,
                )?;
                let relay_lease_id = (cfg.settlement_mode
                    == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn)
                    .then(|| {
                        Self::consume_fee_sponsor_relay_lease(
                            state_transaction,
                            program_id,
                            program_revision,
                            &asset_def,
                            &fee,
                            false,
                        )
                    })
                    .transpose()?;
                (
                    state_transaction
                        .nexus
                        .fees
                        .sponsor_vault_custody_account_id
                        .clone(),
                    program_id.to_string(),
                    Some(program_revision),
                    relay_lease_id,
                )
            } else {
                (authority.clone(), authority.to_string(), None, None)
            };

        let payer_kind_label = match payer_kind {
            NexusFeePayer::Payer => "payer",
            NexusFeePayer::Sponsor => "sponsor",
        };
        if cfg.settlement_mode
            == iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn
        {
            let asset_label = cfg.fee_asset_id.clone();
            let sponsor_program_id = sponsor.clone().ok_or_else(|| {
                ValidationFail::InternalError(
                    "receipt-settled Nexus fee passed the sponsor-only execution guard".to_owned(),
                )
            })?;
            debug_assert!(
                relay_lease_id.is_some(),
                "sponsored receipt-lane charge must consume an exact verified spend lease"
            );
            let mut source_id = [0u8; iroha_crypto::Hash::LENGTH];
            source_id.copy_from_slice(tx_hash.as_ref());
            let tx_bytes_len = u64::try_from(tx_bytes_len).unwrap_or(u64::MAX);
            let instruction_count = u64::try_from(instruction_count).unwrap_or(u64::MAX);
            state_transaction.record_nexus_fee_receipt(
                tx_hash,
                PendingNexusFeeReceipt {
                    source_id,
                    debit_source: FeeDebitSource::SponsorProgram(sponsor_program_id),
                    fee_asset_id: asset_def,
                    program_revision,
                    lease_id: relay_lease_id,
                    fee_amount: fee.clone(),
                    schedule: NexusFeeScheduleInputs {
                        tx_bytes_len,
                        instruction_count,
                        gas_used,
                        base_fee: cfg.base_fee.clone(),
                        per_byte_fee: cfg.per_byte_fee.clone(),
                        per_instruction_fee: cfg.per_instruction_fee.clone(),
                        per_gas_unit_fee: cfg.per_gas_unit_fee.clone(),
                    },
                },
            );
            state_transaction.stage_nexus_fee_event(NexusFeeEvent::Charged {
                payer_kind,
                payer_id,
                amount: fee,
                asset_id: asset_label,
            });
            return Ok(());
        }
        let payer_asset = AssetId::new(asset_def, payer.clone());
        let asset_label = payer_asset.definition().to_string();

        let previous_tx_dataspace_id = state_transaction.current_dataspace_id;
        let previous_world_dataspace_id = state_transaction.world.current_dataspace_id;
        state_transaction.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        state_transaction.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        let fee_burn_result = if matches!(payer_kind, NexusFeePayer::Sponsor) {
            crate::smartcontracts::isi::asset::isi::execute_fee_sponsor_custody_burn(
                state_transaction,
                payer_asset,
                fee.clone(),
            )
        } else {
            let burn = Burn::asset_quantity(fee.clone(), payer_asset);
            let instr: DMInstructionBox = burn.into();
            instr.execute(authority, state_transaction)
        };
        state_transaction.current_dataspace_id = previous_tx_dataspace_id;
        state_transaction.world.current_dataspace_id = previous_world_dataspace_id;
        fee_burn_result.map_err(|err| {
            let reason = format!("nexus fee burn failed to apply: {err}");
            sumeragi_status::record_nexus_fee_event(NexusFeeEvent::TransferFailed {
                payer_kind,
                payer_id: payer_id.clone(),
                amount: fee.clone(),
                asset_id: asset_label.clone(),
                reason: reason.clone(),
            });
            warn!(
                target: "economics",
                ?err,
                payer = %payer_id,
                payer_kind = payer_kind_label,
                fee_amount = %fee,
                asset = %asset_label,
                "nexus fee burn failed"
            );
            ValidationFail::from(err)
        })?;

        // Stage the charged event so rejected transactions don't report successful debits.
        state_transaction.stage_nexus_fee_event(NexusFeeEvent::Charged {
            payer_kind,
            payer_id,
            amount: fee,
            asset_id: asset_label,
        });
        Ok(())
    }

    /// Refresh pipeline.gas snapshot from on-chain custom parameters (genesis/governance updatable).
    fn refresh_gas_from_parameters(
        state_transaction: &mut StateTransaction<'_, '_>,
    ) -> Result<(), ValidationFail> {
        #[derive(crate::json_macros::JsonDeserialize)]
        struct GasRateSerde {
            asset: String,
            units_per_gas: u64,
            twap_local_per_xor: Option<String>,
            liquidity_profile: Option<String>,
            volatility_class: Option<String>,
        }

        let params = state_transaction.world.parameters.get();
        // Decode the complete governed snapshot before replacing any live value. A malformed
        // parameter must fail closed without leaving a partially refreshed fee policy behind.
        let mut tech_account_id = state_transaction.pipeline.gas.tech_account_id.clone();
        if let Ok(name) = core::str::FromStr::from_str("ivm_gas_tech_account_id")
            && let Some(custom) = params.custom().get(&CustomParameterId(name))
        {
            tech_account_id =
                custom
                    .payload()
                    .try_into_any_norito::<String>()
                    .map_err(|error| {
                        ValidationFail::InternalError(format!(
                            "invalid governed ivm_gas_tech_account_id payload: {error}"
                        ))
                    })?;
        }

        let mut accepted_assets = state_transaction.pipeline.gas.accepted_assets.clone();
        if let Ok(name) = core::str::FromStr::from_str("ivm_gas_accepted_assets")
            && let Some(custom) = params.custom().get(&CustomParameterId(name))
        {
            accepted_assets = custom
                .payload()
                .try_into_any_norito::<Vec<String>>()
                .map_err(|error| {
                    ValidationFail::InternalError(format!(
                        "invalid governed ivm_gas_accepted_assets payload: {error}"
                    ))
                })?;
        }

        let mut units_per_gas = state_transaction.pipeline.gas.units_per_gas.clone();
        if let Ok(name) = core::str::FromStr::from_str("ivm_gas_units_per_gas")
            && let Some(custom) = params.custom().get(&CustomParameterId(name))
        {
            let governed_rates = custom
                .payload()
                .try_into_any_norito::<Vec<GasRateSerde>>()
                .map_err(|error| {
                    ValidationFail::InternalError(format!(
                        "invalid governed ivm_gas_units_per_gas payload: {error}"
                    ))
                })?;
            units_per_gas = governed_rates
                .into_iter()
                .map(|r| -> Result<iroha_config::parameters::actual::GasRate, ValidationFail> {
                    let asset = r.asset;
                    let twap = match r.twap_local_per_xor.as_deref() {
                        Some(value) => {
                            let parsed = Numeric::from_str(value).map_err(|error| {
                                ValidationFail::InternalError(format!(
                                    "invalid governed ivm_gas_units_per_gas twap `{value}` for asset `{asset}`: {error}"
                                ))
                            })?;
                            if parsed <= Numeric::zero() {
                                return Err(ValidationFail::InternalError(format!(
                                    "invalid governed ivm_gas_units_per_gas twap `{value}` for asset `{asset}`: value must be positive"
                                )));
                            }
                            parsed
                        }
                        None => Numeric::one(),
                    };
                    let liquidity = match r.liquidity_profile.as_deref() {
                        Some(value) => GasLiquidity::from_str(value).map_err(|()| {
                            ValidationFail::InternalError(format!(
                                "invalid governed ivm_gas_units_per_gas liquidity `{value}` for asset `{asset}`"
                            ))
                        })?,
                        None => GasLiquidity::default(),
                    };
                    let volatility = match r.volatility_class.as_deref() {
                        Some(value) => GasVolatility::from_str(value).map_err(|()| {
                            ValidationFail::InternalError(format!(
                                "invalid governed ivm_gas_units_per_gas volatility `{value}` for asset `{asset}`"
                            ))
                        })?,
                        None => GasVolatility::default(),
                    };
                    Ok(iroha_config::parameters::actual::GasRate {
                        asset,
                        units_per_gas: r.units_per_gas,
                        twap_local_per_xor: twap,
                        liquidity,
                        volatility,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
        }

        state_transaction.pipeline.gas.tech_account_id = tech_account_id;
        state_transaction.pipeline.gas.accepted_assets = accepted_assets;
        state_transaction.pipeline.gas.units_per_gas = units_per_gas;
        Ok(())
    }

    #[allow(clippy::too_many_lines)]
    fn execute_metered_instructions(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: &SignedTransaction,
        instructions: Vec<InstructionBox>,
        ivm_proved_replay: Option<crate::pipeline::overlay::IvmProvedReplay>,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
        entrypoint_authorization: Option<&ContractEntrypointAuthorizationSnapshot>,
        tx_bytes_len: usize,
        settlement_source_id: [u8; iroha_crypto::Hash::LENGTH],
        tx_hash: iroha_crypto::HashOf<SignedTransaction>,
        gas_limit_md: Option<u64>,
        require_gas_limit: bool,
        sccp_ivm_proved_execution_binding: Option<crate::state::SccpIvmProvedExecutionBindingV1>,
        gas_asset_opt: Option<String>,
        fee_sponsor: Option<FeeSponsorProgramId>,
        skip_nexus_fee: bool,
    ) -> Result<(), ValidationFail> {
        if require_gas_limit && gas_limit_md.is_none() {
            return Err(ValidationFail::NotPermitted(
                "missing gas limit in fee payment intent".to_owned(),
            ));
        }
        if let Some(replay) = ivm_proved_replay.as_ref() {
            crate::validation_fee::enforce_ivm_proved_completed_axt_admission(
                replay.completed_axt.len(),
                state_transaction,
            )?;
        }

        // Capture this against the pre-instruction world. The executable-shape check inside the
        // helper also keeps the exception unavailable to proved IVM and contract overlays.
        let contract_deployment_self_bootstrap = (ivm_proved_replay.is_none()
            && contract_runtime_context.is_none()
            && entrypoint_authorization.is_none())
        .then(|| {
            ContractDeploymentSelfBootstrapAuthorization::derive(
                &state_transaction.world,
                authority,
                transaction,
            )
        })
        .flatten();
        if let Some(authorization) = contract_deployment_self_bootstrap.as_ref() {
            authorization.validate_instruction_sequence(authority, &instructions)?;
        }

        // 1) Deterministically meter the instruction batch. Proved IVM transactions retain the
        // verified replay gas because the plain overlay does not account for VM execution cost.
        let used = ivm_proved_replay.as_ref().map_or_else(
            || isi_gas::meter_instructions(&instructions),
            |replay| replay.gas_used,
        );

        // 2) Enforce optional payer-provided gas limit (caps fee exposure).
        if let Some(limit) = gas_limit_md
            && used > limit
        {
            return Err(ValidationFail::NotPermitted(format!(
                "out of gas: used {used} > limit {limit}"
            )));
        }
        Self::enforce_transaction_gas_fits_block(state_transaction, used)?;

        match (contract_runtime_context, entrypoint_authorization) {
            (Some(context), Some(authorization)) => {
                if !authorization.is_root() {
                    return Err(ValidationFail::NotPermitted(
                        "proved overlay root authorization contains a parent invocation".to_owned(),
                    ));
                }
                let live_subject = code::fetch_bound_contract_subject(
                    state_transaction,
                    &context.contract_address,
                )
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no valid subject binding",
                        context.contract_address
                    ))
                })?;
                if context.contract_subject != live_subject
                    || context.contract_address != authorization.contract_address
                    || context.contract_alias != authorization.contract_alias
                    || context.entrypoint != authorization.entrypoint
                {
                    return Err(ValidationFail::NotPermitted(
                        "proved overlay runtime context does not match its immutable authorization snapshot"
                            .to_owned(),
                    ));
                }
                authorization.validate_for_authority(&state_transaction.world, authority)?;
            }
            (Some(_), None) => {
                return Err(ValidationFail::NotPermitted(
                    "proved contract overlay is missing its immutable authorization snapshot"
                        .to_owned(),
                ));
            }
            (None, Some(_)) => {
                return Err(ValidationFail::InternalError(
                    "proved entrypoint authorization has no contract runtime context".to_owned(),
                ));
            }
            (None, None) => {}
        }
        if let Some(replay) = ivm_proved_replay.as_ref()
            && !replay.durable_state_overlay.is_empty()
        {
            let root = entrypoint_authorization.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "proved durable-state replay is missing its root authorization snapshot"
                        .to_owned(),
                )
            })?;
            crate::pipeline::overlay::validate_ivm_proved_durable_authorizations(
                &state_transaction.world,
                &replay.durable_state_overlay,
                &replay.durable_state_authorizations,
                root,
            )?;
        }

        let instruction_count = instructions.len();
        let confidential_delta = instructions
            .iter()
            .map(crate::gas::confidential_gas_cost)
            .sum::<u64>();

        // 3) Execute ISIs in order.
        let prior_sccp_ivm_proved_execution_binding =
            state_transaction.sccp_ivm_proved_execution_binding.clone();
        state_transaction.sccp_ivm_proved_execution_binding = sccp_ivm_proved_execution_binding;
        let execution_result = (|| -> Result<(), ValidationFail> {
            if let Some(replay) = ivm_proved_replay {
                for queued in replay.queued {
                    match (
                        queued.contract_runtime_context.as_ref(),
                        queued.entrypoint_authorization.as_ref(),
                    ) {
                        (Some(context), Some(authorization)) => {
                            if let Some(root) = entrypoint_authorization
                                && !authorization.descends_from(root)
                            {
                                return Err(ValidationFail::NotPermitted(
                                    "proved overlay effect authorization does not descend from its root invocation"
                                        .to_owned(),
                                ));
                            }
                            let live_subject = code::fetch_bound_contract_subject(
                                state_transaction,
                                &context.contract_address,
                            )
                            .ok_or_else(|| {
                                ValidationFail::NotPermitted(format!(
                                    "contract instance `{}` has no valid subject binding",
                                    context.contract_address
                                ))
                            })?;
                            if context.contract_subject != live_subject
                                || context.contract_address != authorization.contract_address
                                || context.contract_alias != authorization.contract_alias
                                || context.entrypoint != authorization.entrypoint
                                || queued.authority != context.contract_subject
                            {
                                return Err(ValidationFail::NotPermitted(
                                    "proved overlay effect runtime context does not match its immutable authorization snapshot"
                                        .to_owned(),
                                ));
                            }
                            authorization.validate(&state_transaction.world)?;
                        }
                        (Some(_), None) => {
                            return Err(ValidationFail::NotPermitted(
                                "proved contract effect is missing its immutable authorization snapshot"
                                    .to_owned(),
                            ));
                        }
                        (None, Some(_)) => {
                            return Err(ValidationFail::InternalError(
                                "proved effect authorization has no contract runtime context"
                                    .to_owned(),
                            ));
                        }
                        (None, None) => {}
                    }
                    self.execute_instruction_with_contract_runtime_context(
                        state_transaction,
                        &queued.authority,
                        queued.instruction,
                        queued.contract_runtime_context.as_ref(),
                    )?;
                    if let Some(authorization) = queued.entrypoint_authorization.as_ref() {
                        authorization.validate(&state_transaction.world)?;
                    }
                }
                if !replay.durable_state_overlay.is_empty() {
                    let root = entrypoint_authorization.ok_or_else(|| {
                        ValidationFail::NotPermitted(
                            "proved durable-state replay is missing its root authorization snapshot"
                                .to_owned(),
                        )
                    })?;
                    root.validate_for_authority(&state_transaction.world, authority)?;
                    // A queued instruction can revoke the selected permission or replace a live
                    // contract binding. Validate the complete set before recording any replay
                    // artifact or writing the first durable key, so rejection remains atomic.
                    crate::pipeline::overlay::validate_ivm_proved_durable_authorizations(
                        &state_transaction.world,
                        &replay.durable_state_overlay,
                        &replay.durable_state_authorizations,
                        root,
                    )?;
                }
                crate::smartcontracts::ivm::host::HostExecutionArtifacts::record_completed_axt_states(
                    state_transaction,
                    replay.completed_axt,
                );
                for (path, value) in replay.durable_state_overlay {
                    let authorization = replay
                        .durable_state_authorizations
                        .get(&path)
                        .and_then(Option::as_ref)
                        .ok_or_else(|| {
                            ValidationFail::InternalError(format!(
                                "proved durable state path `{path}` lost its authorization snapshot before apply"
                            ))
                        })?;
                    authorization.validate(&state_transaction.world)?;
                    if !authorization.owns_durable_state_path(&path) {
                        return Err(ValidationFail::NotPermitted(format!(
                            "proved durable state path `{path}` does not belong to its contract authorization snapshot"
                        )));
                    }
                    if let Some(stored) = value {
                        state_transaction
                            .world
                            .smart_contract_state
                            .insert(path, stored);
                    } else {
                        state_transaction.world.smart_contract_state.remove(path);
                    }
                }
            } else {
                for (index, isi) in instructions.into_iter().enumerate() {
                    if let Some(authorization) = entrypoint_authorization {
                        authorization
                            .validate_for_authority(&state_transaction.world, authority)?;
                    }
                    let executed_bootstrap_grant =
                        if let Some(authorization) = contract_deployment_self_bootstrap.as_ref() {
                            // The authorization is bound to the complete signed sequence and the
                            // pre-transaction world. Metering still covers the grant because the whole
                            // batch was metered before execution.
                            execute_contract_deployment_self_bootstrap_grant(
                                authorization,
                                index,
                                authority,
                                &isi,
                                state_transaction,
                            )?
                        } else {
                            false
                        };
                    if !executed_bootstrap_grant {
                        self.execute_instruction_with_contract_runtime_context(
                            state_transaction,
                            authority,
                            isi,
                            contract_runtime_context,
                        )?;
                    }
                    if let Some(authorization) = entrypoint_authorization {
                        authorization
                            .validate_for_authority(&state_transaction.world, authority)?;
                    }
                }
            }
            if let Some(authorization) = entrypoint_authorization {
                authorization.validate_for_authority(&state_transaction.world, authority)?;
            }
            Ok(())
        })();
        state_transaction.sccp_ivm_proved_execution_binding =
            prior_sccp_ivm_proved_execution_binding;
        execution_result?;

        // Track confidential gas after successful execution.
        if confidential_delta > 0 {
            state_transaction.record_confidential_gas_delta(confidential_delta);
        }

        // 4) Record gas used for block-level budget enforcement.
        state_transaction.last_tx_gas_used = used;

        // 5) Charge gas fees when configured and the transaction specified a gas asset.
        if should_charge_pipeline_gas_asset(
            skip_nexus_fee,
            state_transaction.nexus.enabled,
            &state_transaction.nexus.fees,
            &gas_asset_opt,
        ) && let Some(gas_asset_id_str) = gas_asset_opt
        {
            Self::charge_pipeline_gas_asset_fee(
                state_transaction,
                authority,
                transaction,
                tx_hash,
                settlement_source_id,
                &gas_asset_id_str,
                used,
                fee_sponsor.as_ref(),
            )?;
        }

        if !skip_nexus_fee {
            Self::charge_nexus_fees(
                state_transaction,
                authority,
                &transaction,
                tx_hash,
                fee_sponsor,
                tx_bytes_len,
                instruction_count,
                used,
            )?;
        }

        Ok(())
    }

    /// Resolve the cache-bound inputs for one deployed-contract invocation.
    ///
    /// The returned value owns its prepared-program handle and can therefore be executed after
    /// the caller releases any mutex guard used to access `ivm_cache`.
    pub(crate) fn resolve_contract_invocation(
        &self,
        state_transaction: &StateTransaction<'_, '_>,
        call: &ContractInvocation,
        ivm_cache: &mut IvmCache,
    ) -> Result<ResolvedContractInvocation, ValidationFail> {
        let identity =
            code::fetch_bound_contract_identity(state_transaction, &call.contract_address)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
        ensure_contract_invocation_code_hash(call, identity.code_hash)?;
        let contract_subject =
            code::fetch_bound_contract_subject(state_transaction, &identity.contract_address)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no valid subject binding",
                        identity.contract_address
                    ))
                })?;
        let code_bytes = state_transaction
            .world
            .contract_code()
            .get(&identity.code_hash)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "contract bytecode `{}` not found in WSV",
                    identity.code_hash
                ))
            })?;
        let summary = if let Some(summary) = ivm_cache
            .cached_program_summary(identity.code_hash)
            .map_err(|error| ValidationFail::InternalError(error.to_string()))?
        {
            summary
        } else {
            ivm_cache
                .summarize_program_with_hash(identity.code_hash, code_bytes.as_ref())
                .map_err(|error| ValidationFail::InternalError(error.to_string()))?
        };
        if summary.prepared_contract().artifact() != code_bytes.as_slice() {
            return Err(ValidationFail::NotPermitted(format!(
                "cached contract bytecode `{}` does not match live WSV",
                identity.code_hash
            )));
        }
        Ok(ResolvedContractInvocation {
            identity,
            contract_subject,
            summary,
        })
    }

    /// Execute one deployed-contract invocation against the current transaction view.
    ///
    /// Fee settlement and block-gas accounting deliberately remain with the enclosing
    /// executable. This lets a mixed batch invoke this helper multiple times while sharing one
    /// signed gas limit and settling exactly once.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn execute_contract_invocation(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        call: &ContractInvocation,
        ivm_cache: &mut IvmCache,
        effective_limit: u64,
        logical_time_ms: u64,
        trigger_context: Option<(&TriggerId, u64)>,
    ) -> Result<ContractInvocationOutcome, ValidationFail> {
        let resolved = self.resolve_contract_invocation(state_transaction, call, ivm_cache)?;
        self.execute_resolved_contract_invocation(
            state_transaction,
            authority,
            call,
            resolved,
            effective_limit,
            logical_time_ms,
            trigger_context,
        )
    }

    /// Execute a previously resolved deployed-contract invocation without accessing `IvmCache`.
    #[allow(clippy::too_many_lines)]
    pub(crate) fn execute_resolved_contract_invocation(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        call: &ContractInvocation,
        resolved: ResolvedContractInvocation,
        effective_limit: u64,
        logical_time_ms: u64,
        trigger_context: Option<(&TriggerId, u64)>,
    ) -> Result<ContractInvocationOutcome, ValidationFail> {
        use crate::smartcontracts::ivm::host::CoreHostImpl as CoreCoreHost;
        let ResolvedContractInvocation {
            identity,
            contract_subject,
            summary,
        } = resolved;
        let effective_cycles =
            validate_prepared_ivm_execution_policy(state_transaction, &summary.metadata)?;
        let effective_limit = effective_limit.min(
            crate::smartcontracts::ivm::gas_limit_for_cycles(effective_cycles),
        );
        let manifest = state_transaction
            .world
            .contract_manifests()
            .get(&identity.code_hash)
            .ok_or_else(|| {
                ValidationFail::NotPermitted(format!(
                    "contract instance `{}` has no manifest",
                    identity.contract_address
                ))
            })?;
        crate::smartcontracts::ivm::validate_manifest_hashes(
            manifest,
            summary.code_hash,
            summary.abi_hash,
        )
        .map_err(ValidationFail::IvmAdmission)?;
        let lifecycle_transition = validate_prepared_contract_lifecycle_call(
            &state_transaction.world,
            &call.contract_address,
            identity.code_hash,
            summary.prepared_contract(),
            &call.entrypoint,
        )?;
        let entrypoint_authorization = authorize_prepared_contract_selector(
            &state_transaction.world,
            authority,
            summary.prepared_contract(),
            &call.entrypoint,
            &identity,
        )?;
        let contract_call_context = parse_prepared_contract_invocation_execution_context(
            call,
            summary.prepared_contract(),
            identity.contract_alias.clone(),
            contract_subject,
            effective_limit,
        )?;
        let heap_limit = state_transaction
            .world
            .parameters
            .get()
            .smart_contract()
            .memory()
            .get();
        let mut runtime = summary
            .checkout_runtime(effective_limit, heap_limit)
            .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
        runtime.set_max_cycles(effective_cycles.get());
        runtime.set_gas_limit(effective_limit);
        if let Some(argument_record) = contract_call_context.argument_record.as_ref() {
            argument_record
                .precharge_vm(&mut runtime)
                .map_err(|error| ValidationFail::NotPermitted(error.to_string()))?;
        }
        if let Some(entrypoint_pc) = contract_call_context.entrypoint_pc {
            let code_len = runtime.memory.code_len();
            runtime.set_register(1, code_len);
            runtime.set_program_counter(entrypoint_pc).map_err(|err| {
                let selector = contract_call_context
                    .entrypoint
                    .as_deref()
                    .unwrap_or("main");
                ValidationFail::NotPermitted(format!(
                    "contract entrypoint `{selector}` resolved to invalid pc: {err}"
                ))
            })?;
        }
        let contract_runtime_context = contract_call_context.runtime_context();
        let accounts = state_transaction.accounts_snapshot();
        let mut host = CoreCoreHost::with_accounts_and_argument_record(
            authority.clone(),
            Arc::clone(&accounts),
            contract_call_context.argument_record,
        );
        host.set_output_limits_from_parameters(
            state_transaction.world.parameters.get().smart_contract(),
        );
        host.set_prepared_contract_cache(summary.prepared_contract_cache());
        host.hydrate_axt_state(state_transaction).map_err(|error| {
            ValidationFail::InternalError(format!("invalid AXT policy snapshot: {error}"))
        })?;
        // User contract calls execute before the enclosing block has a finalized creation
        // timestamp, so their caller supplies the deterministic logical time. Trigger callers
        // additionally bind the trigger id and deterministic NFT sequence base.
        host.set_block_time_ms(logical_time_ms);
        if let Some((trigger_id, nft_seq_base)) = trigger_context {
            host.set_trigger_id(trigger_id.clone());
            host.set_nft_seq_base(nft_seq_base);
        }
        host.set_crypto_config(Arc::clone(&state_transaction.crypto));
        host.set_zk_config(&state_transaction.zk);
        host.set_public_inputs_from_parameters(state_transaction.world.parameters.get());
        host.set_vrf_epoch_seeds_from_world(&state_transaction.world);
        host.set_query_state(state_transaction);
        host.set_contract_runtime_context(contract_runtime_context.clone());
        host.set_contract_entrypoint_authorization(Some(entrypoint_authorization));
        if let Some(pending) = lifecycle_transition {
            host.set_contract_lifecycle_transition(&call.contract_address, pending);
        }
        host.set_chain_id(&state_transaction.chain_id);
        #[cfg(feature = "telemetry")]
        host.set_telemetry(state_transaction.telemetry.clone());
        host.set_zk_snapshots_from_world(&state_transaction.world, &state_transaction.zk)
            .map_err(|err| {
                ValidationFail::InternalError(format!("invalid ZK snapshot state: {err}"))
            })?;
        let run_result = runtime.run_with_host(&mut host);
        let gas_used = effective_limit.saturating_sub(runtime.remaining_gas());
        if let Err(err) = run_result {
            let error =
                crate::smartcontracts::ivm::map_vm_error_with_context_to_validation(&runtime, &err);
            drop(host);
            // Retain attempted VM work even when the guest traps. Live-batch rejection discards
            // business state but uses this counter for block budgeting and rejected fees.
            state_transaction.last_tx_gas_used =
                state_transaction.last_tx_gas_used.saturating_add(gas_used);
            return Err(error);
        }
        let next_nft_sequence = trigger_context.map(|_| host.next_nft_sequence());
        let runtime_origin = contract_runtime_context.as_ref().map(|context| {
            crate::validation_fee::OpaqueDeferredRuntimeOrigin::new(
                context,
                summary.prepared_contract().artifact(),
            )
        });
        let artifacts = host.into_execution_artifacts(contract_runtime_context.clone());
        // Retain completed VM work even when artifact validation or application later fails.
        state_transaction.last_tx_gas_used =
            state_transaction.last_tx_gas_used.saturating_add(gas_used);
        let artifacts = artifacts?;
        let validation_outcome = crate::validation_fee::enforce_opaque_deferred_instruction_groups(
            &artifacts.queued_instructions_by_authority(),
            &artifacts.queued_instructions_with_authority(),
            state_transaction,
            runtime_origin,
        )
        .map_err(|rejection| match rejection {
            crate::tx::TransactionRejectionReason::Validation(fail) => fail,
            other => ValidationFail::NotPermitted(format!(
                "validation-fee policy resolution failed during deployed contract execution: {other:?}"
            )),
        })?;
        if validation_outcome == crate::validation_fee::OpaqueDeferredValidationOutcome::NoOp {
            return Ok(ContractInvocationOutcome {
                gas_used,
                executed_instructions: Vec::new(),
                next_nft_sequence,
            });
        }
        if let Some(pending) = lifecycle_transition {
            code::validate_contract_lifecycle_completion(
                &state_transaction.world,
                &call.contract_address,
                pending,
            )?;
        }
        let executed = artifacts.apply_to_transaction_with_lifecycle(
            state_transaction,
            authority,
            lifecycle_transition.map(|pending| (&call.contract_address, pending)),
        )?;
        Ok(ContractInvocationOutcome {
            gas_used,
            executed_instructions: executed,
            next_nft_sequence,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn settle_live_transaction_fees(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: &SignedTransaction,
        tx_hash: iroha_crypto::HashOf<SignedTransaction>,
        settlement_source_id: [u8; iroha_crypto::Hash::LENGTH],
        gas_used: u64,
        instruction_count: usize,
        tx_bytes_len: usize,
        gas_asset_opt: Option<String>,
        fee_sponsor: Option<FeeSponsorProgramId>,
        skip_nexus_fee: bool,
    ) -> Result<(), ValidationFail> {
        state_transaction.last_tx_gas_used = gas_used;
        Self::enforce_transaction_gas_fits_block(state_transaction, gas_used)?;

        if should_charge_pipeline_gas_asset(
            skip_nexus_fee,
            state_transaction.nexus.enabled,
            &state_transaction.nexus.fees,
            &gas_asset_opt,
        ) && let Some(gas_asset_id_str) = gas_asset_opt
        {
            Self::charge_pipeline_gas_asset_fee(
                state_transaction,
                authority,
                transaction,
                tx_hash.clone(),
                settlement_source_id,
                &gas_asset_id_str,
                gas_used,
                fee_sponsor.as_ref(),
            )?;
        }

        if !skip_nexus_fee {
            Self::charge_nexus_fees(
                state_transaction,
                authority,
                transaction,
                tx_hash,
                fee_sponsor,
                tx_bytes_len,
                instruction_count,
                gas_used,
            )?;
        }
        Ok(())
    }

    /// Execute [`SignedTransaction`].
    ///
    /// # Errors
    ///
    /// - Failed to prepare the IVM runtime;
    /// - Failed to execute the entrypoint of the IVM bytecode;
    /// - Executor denied the operation.
    #[allow(clippy::too_many_lines)]
    pub fn execute_transaction(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        transaction: SignedTransaction,
        ivm_cache: &mut IvmCache,
    ) -> Result<(), ValidationFail> {
        if transaction.authority() != authority {
            return Err(ValidationFail::InternalError(
                "executor authority argument does not match signed transaction authority"
                    .to_owned(),
            ));
        }
        trace!("Running transaction execution");
        state_transaction.bind_privacy_transaction_intent_v1(None);
        let privacy_intent_binding =
            crate::privacy::signed_privacy_transaction_intent_binding_v1(&transaction)?;
        state_transaction.bind_privacy_transaction_intent_v1(privacy_intent_binding);
        let tx_bytes_len = to_bytes(transaction.payload())
            .map(|bytes| bytes.len())
            .map_err(|err| {
                ValidationFail::InternalError(format!(
                    "failed to encode transaction for fee metering: {err}"
                ))
            })?;
        let fee_sponsor = transaction
            .fee_payment_intent()
            .sponsor_program()
            .map(|(program_id, _)| program_id.clone());
        let skip_nexus_fee = is_initial_genesis_context(state_transaction)
            || fee_exempt_transaction(
                &state_transaction.world,
                &state_transaction.nexus,
                &transaction,
                state_transaction.block_unix_timestamp_ms(),
            );
        // Quote against the exact governed gas snapshot execution will charge.
        Self::refresh_gas_from_parameters(state_transaction)?;
        if !skip_nexus_fee
            && (state_transaction.nexus.enabled
                || pipeline_gas_component_enabled(
                    &state_transaction.nexus,
                    &state_transaction.pipeline,
                ))
        {
            quote_nexus_fee_admission(
                &state_transaction.world,
                &state_transaction.nexus,
                &state_transaction.pipeline,
                &transaction,
                state_transaction.block_unix_timestamp_ms(),
                state_transaction.block_height(),
                state_transaction.current_dataspace_id,
            )
            .map_err(nexus_fee_admission_error_to_validation_fail)?;
        }
        // Bind the transaction call_hash for ISI event emitters to use in audit fields
        let call_hash = transaction.hash_as_entrypoint();
        state_transaction.tx_call_hash = Some(iroha_crypto::Hash::from(call_hash));
        let tx_hash = transaction.hash();
        state_transaction.current_tx_hash = Some(tx_hash.clone());
        let settlement_source_id = {
            let mut bytes = [0u8; iroha_crypto::Hash::LENGTH];
            bytes.copy_from_slice(tx_hash.as_ref());
            bytes
        };
        // Disallow direct signing with multisig accounts; only explicit multisig
        // proposal/approval envelopes with bundled multisig signatures are allowed.
        {
            if let Ok(account) = state_transaction.world.account(authority) {
                if account.id().controller().multisig_policy().is_some() {
                    let only_custom_instruction_envelopes = matches!(
                        transaction.instructions(),
                        Executable::Instructions(items)
                            if !items.is_empty()
                                && items.iter().all(|instruction| {
                                    instruction
                                        .as_any()
                                        .downcast_ref::<CustomInstruction>()
                                        .is_some()
                                })
                    );
                    if only_custom_instruction_envelopes {
                        // Allowed: custom instruction envelopes are validated by their respective
                        // runtime handlers (including multisig propose/approve/register paths).
                    } else {
                        #[cfg(feature = "telemetry")]
                        crate::telemetry::record_social_rejection(
                            state_transaction.telemetry,
                            "multisig_direct_sign",
                        );
                        return Err(ValidationFail::NotPermitted(
                            "direct signing with multisig accounts is forbidden; use multisig propose/approve"
                                .to_owned(),
                        ));
                    }
                }
            }
        }
        // Gas asset and limit are explicit signature-bound fee intent fields.
        let md = transaction.metadata().clone();
        let gas_asset_opt = transaction
            .fee_payment_intent()
            .charge_limits()
            .iter()
            .find(|limit| limit.kind == FeeChargeKind::PipelineGas)
            .map(|limit| limit.asset_definition_id.canonical_address());
        let gas_limit_md = transaction_gas_limit(&transaction);
        let pipeline_gas = &state_transaction.pipeline.gas;
        let pipeline_gas_bound = fee_bound_for_admission(&transaction)
            .map_err(nexus_fee_admission_error_to_validation_fail)?
            .2;
        if !skip_nexus_fee
            && pipeline_gas_component_enabled(&state_transaction.nexus, &state_transaction.pipeline)
            && pipeline_gas_bound > 0
        {
            let Some(ref gas_asset_id_str) = gas_asset_opt else {
                return Err(ValidationFail::NotPermitted(
                    "missing pipeline gas charge limit in fee payment intent".to_owned(),
                ));
            };
            if !pipeline_gas
                .accepted_assets
                .iter()
                .any(|a| a == gas_asset_id_str)
            {
                return Err(ValidationFail::NotPermitted(format!(
                    "gas asset `{gas_asset_id_str}` is not accepted by node policy"
                )));
            }
        }
        enforce_transaction_contract_permission_before_proof_verification(
            state_transaction,
            authority,
            &transaction,
            ivm_cache,
        )?;
        #[cfg(feature = "zk-preverify")]
        {
            use iroha_data_model::proof::ProofAttachment;
            let namespace_hint = md
                .get("contract_alias")
                .and_then(|value| value.try_into_any_norito::<String>().ok())
                .and_then(|raw| {
                    raw.trim()
                        .parse::<iroha_data_model::smart_contract::ContractAlias>()
                        .ok()
                })
                .map(|alias| alias.dataspace_segment().to_owned())
                .or_else(|| {
                    md.get("contract_address")
                        .and_then(|value| value.try_into_any_norito::<String>().ok())
                        .and_then(|raw| {
                            raw.trim()
                                .parse::<iroha_data_model::smart_contract::ContractAddress>()
                                .ok()
                        })
                        .and_then(|contract_address| contract_address.dataspace_id().ok())
                        .and_then(|dataspace_id| {
                            state_transaction
                                .nexus
                                .dataspace_catalog
                                .by_id(dataspace_id)
                                .map(|entry| entry.alias.clone())
                        })
                });

            // Process ZK attachments embedded in V2 transactions.
            if let Some(attachments) = transaction.attachments() {
                // Canonicalize verification order for determinism
                let mut list_sorted = attachments.as_slice().to_vec();
                list_sorted.sort_by(|a, b| {
                    let ah = crate::zk::hash_proof(&a.proof);
                    let bh = crate::zk::hash_proof(&b.proof);
                    (a.backend.as_str(), ah).cmp(&(b.backend.as_str(), bh))
                });
                for attachment in list_sorted.into_iter() {
                    if let Some((field, message)) = attachment.structural_error() {
                        return Err(ValidationFail::NotPermitted(format!(
                            "malformed proof attachment: {field} {message}"
                        )));
                    }
                    let ProofAttachment {
                        backend,
                        proof,
                        vk_ref,
                        vk_commitment,
                        ..
                    } = attachment;
                    // Sanity: proof.backend should match attachment backend
                    if proof.backend != backend {
                        return Err(ValidationFail::NotPermitted(
                            "proof backend mismatch".to_owned(),
                        ));
                    }
                    if vk_ref.backend != backend {
                        return Err(ValidationFail::NotPermitted(
                            "verifying key backend mismatch".to_owned(),
                        ));
                    }
                    if crate::zk::is_verifier_readiness_claim_label(backend.as_str()) {
                        return Err(ValidationFail::NotPermitted(
                            "readiness-claim proof backends are not supported".to_owned(),
                        ));
                    }
                    if crate::zk::is_trusted_setup_backend_label(backend.as_str()) {
                        return Err(ValidationFail::NotPermitted(
                            "trusted-setup proof backends are not supported".to_owned(),
                        ));
                    }
                    if crate::zk::is_developer_only_backend_label(backend.as_str()) {
                        return Err(ValidationFail::NotPermitted(
                            "developer-only proof backends are not supported".to_owned(),
                        ));
                    }
                    if !crate::zk::is_verifier_backend_registry_label_v1(backend.as_str()) {
                        return Err(ValidationFail::NotPermitted(
                            "unsupported proof backends are not supported".to_owned(),
                        ));
                    }

                    // If a VK reference is provided without a commitment, check existence in
                    // WSV. If a commitment is provided, skip the lookup to keep pre-verify
                    // stateless and cheap.
                    if vk_commitment.is_none()
                        && state_transaction
                            .world
                            .verifying_keys
                            .get(&vk_ref)
                            .is_none()
                    {
                        return Err(ValidationFail::NotPermitted(format!(
                            "referenced verifying key missing: {}::{}",
                            vk_ref.backend, vk_ref.name
                        )));
                    }

                    // Perform lightweight pre-verify (dedup + tag sanity).
                    let block_height = state_transaction.block_height();
                    let (expected_commitment, vk_active) =
                        if let Some(rec) = state_transaction.world.verifying_keys.get(&vk_ref) {
                            if let Some(ns_hint) = namespace_hint.as_deref() {
                                if !rec.namespace.is_empty() && rec.namespace != ns_hint {
                                    return Err(ValidationFail::NotPermitted(
                                        "verifying key namespace/manifest mismatch".to_owned(),
                                    ));
                                }
                            }
                            (Some(rec.commitment), rec.is_active_at(block_height))
                        } else {
                            (vk_commitment, false)
                        };
                    let res = state_transaction.preverify_proof(
                        &proof,
                        None,
                        state_transaction.zk.preverify_budget_bytes,
                        vk_commitment,
                        expected_commitment,
                        vk_active,
                    );
                    match res {
                        PreverifyResult::Accepted => {}
                        PreverifyResult::Duplicate => {
                            return Err(ValidationFail::NotPermitted(
                                "duplicate proof in block".to_owned(),
                            ));
                        }
                        PreverifyResult::UnsupportedBackend => {
                            return Err(ValidationFail::NotPermitted(
                                "unsupported proof backend".to_owned(),
                            ));
                        }
                        PreverifyResult::CurveNotAllowed => {
                            return Err(ValidationFail::NotPermitted(
                                "curve not allowed".to_owned(),
                            ));
                        }
                        PreverifyResult::ProofTooBig => {
                            return Err(ValidationFail::NotPermitted("proof too big".to_owned()));
                        }
                        PreverifyResult::MalformedProof => {
                            return Err(ValidationFail::NotPermitted("malformed proof".to_owned()));
                        }
                        PreverifyResult::PreverifyBudgetExceeded => {
                            return Err(ValidationFail::NotPermitted(
                                "pre-verify budget exceeded".to_owned(),
                            ));
                        }
                        PreverifyResult::VerifyingKeyMissing => {
                            return Err(ValidationFail::NotPermitted(
                                "verifying key missing".to_owned(),
                            ));
                        }
                        PreverifyResult::VerifyingKeyMismatch => {
                            return Err(ValidationFail::NotPermitted(
                                "verifying key mismatch".to_owned(),
                            ));
                        }
                        PreverifyResult::NamespaceMismatch => {
                            return Err(ValidationFail::NotPermitted(
                                "verifying key namespace/manifest mismatch".to_owned(),
                            ));
                        }
                        PreverifyResult::VerifyingKeyInactive => {
                            return Err(ValidationFail::NotPermitted(
                                "verifying key inactive".to_owned(),
                            ));
                        }
                    }
                }
            }
        }

        let mut proved_contract_runtime_context = None;
        let mut proved_entrypoint_authorization = None;
        let mut sccp_ivm_proved_execution_binding = None;

        // Full verification for proof-carrying IVM executables must run before we move the
        // transaction payload out of `SignedTransaction`.
        let ivm_proved_replay = if let Executable::IvmProved(proved) = transaction.instructions() {
            if gas_limit_md.is_none() {
                return Err(ValidationFail::NotPermitted(
                    "missing gas limit in fee payment intent".to_owned(),
                ));
            }

            let summary = ivm_cache
                .summarize_program(proved.bytecode.as_ref())
                .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
            let meta = summary.metadata.clone();
            validate_governed_ivm_proved_execution_policy(state_transaction, &meta)?;

            crate::pipeline::overlay::validate_contract_binding(
                state_transaction,
                &transaction,
                &summary,
            )
            .map_err(overlay_build_error_to_validation_fail)?;

            let selector = requested_contract_entrypoint(transaction.metadata())?.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                )
            })?;
            let identity = require_raw_contract_runtime_identity(
                &state_transaction.world,
                summary.code_hash,
                transaction.metadata(),
            )?;
            let authorization = authorize_prepared_raw_contract_selector(
                &state_transaction.world,
                authority,
                summary.prepared_contract(),
                &selector,
                &identity,
            )?;
            let contract_subject =
                code::fetch_bound_contract_subject(state_transaction, &identity.contract_address)
                    .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no valid subject binding",
                        identity.contract_address
                    ))
                })?;
            proved_contract_runtime_context = Some(ContractRuntimeExecutionContext {
                contract_subject,
                contract_address: identity.contract_address,
                contract_alias: identity.contract_alias,
                entrypoint: selector,
            });
            proved_entrypoint_authorization = Some(authorization);

            crate::pipeline::overlay::enforce_manifest_is_pre_registered(
                state_transaction,
                &transaction,
                summary.code_hash,
            )
            .map_err(overlay_build_error_to_validation_fail)?;

            let replay = crate::pipeline::overlay::verify_ivm_proved_execution(
                state_transaction,
                &transaction,
                proved,
                &summary,
            )
            .map_err(overlay_build_error_to_validation_fail)?;
            sccp_ivm_proved_execution_binding = Some(
                crate::pipeline::overlay::sccp_ivm_proved_execution_binding(
                    state_transaction,
                    &transaction,
                    proved,
                    replay.gas_used,
                )
                .map_err(overlay_build_error_to_validation_fail)?,
            );
            Some(replay)
        } else {
            None
        };

        let tx_creation_time_ms =
            u64::try_from(transaction.creation_time().as_millis()).unwrap_or(u64::MAX);
        let transaction_for_fee = transaction.clone();
        let (tx_authority, executable) = transaction.into();
        debug_assert_eq!(&tx_authority, authority, "authority mismatch");

        match (self, executable) {
            (Self::Initial | Self::UserProvided(_), Executable::Instructions(instructions)) => self
                .execute_metered_instructions(
                    state_transaction,
                    authority,
                    &transaction_for_fee,
                    instructions.into_vec(),
                    None,
                    None,
                    None,
                    tx_bytes_len,
                    settlement_source_id,
                    tx_hash,
                    gas_limit_md,
                    false,
                    None,
                    gas_asset_opt,
                    fee_sponsor,
                    skip_nexus_fee,
                ),
            (Self::Initial | Self::UserProvided(_), Executable::IvmProved(_)) => {
                let replay = ivm_proved_replay
                    .expect("proved execution must retain the deterministic replay verified above");
                let instructions = replay
                    .queued
                    .iter()
                    .map(|queued| queued.instruction.clone())
                    .collect();
                self.execute_metered_instructions(
                    state_transaction,
                    authority,
                    &transaction_for_fee,
                    instructions,
                    Some(replay),
                    proved_contract_runtime_context.as_ref(),
                    proved_entrypoint_authorization.as_ref(),
                    tx_bytes_len,
                    settlement_source_id,
                    tx_hash,
                    gas_limit_md,
                    true,
                    sccp_ivm_proved_execution_binding,
                    gas_asset_opt,
                    fee_sponsor,
                    false,
                )
            }
            (Self::Initial | Self::UserProvided(_), Executable::ContractCall(call)) => {
                let gas_limit = gas_limit_md.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "missing gas limit in fee payment intent".to_owned(),
                    )
                })?;
                let block_remaining = if state_transaction.gas_limit_per_block == 0 {
                    u64::MAX
                } else {
                    state_transaction
                        .gas_limit_per_block
                        .saturating_sub(state_transaction.gas_used_in_block_so_far)
                };
                let effective_limit = gas_limit.min(block_remaining);
                let outcome = self.execute_contract_invocation(
                    state_transaction,
                    authority,
                    &call,
                    ivm_cache,
                    effective_limit,
                    tx_creation_time_ms,
                    None,
                )?;
                Self::settle_live_transaction_fees(
                    state_transaction,
                    authority,
                    &transaction_for_fee,
                    tx_hash,
                    settlement_source_id,
                    outcome.gas_used,
                    0,
                    tx_bytes_len,
                    gas_asset_opt,
                    fee_sponsor,
                    skip_nexus_fee,
                )
            }
            (Self::Initial | Self::UserProvided(_), Executable::Batch(items)) => {
                if items.is_empty() {
                    return Err(ValidationFail::NotPermitted(
                        "executable batch must not be empty".to_owned(),
                    ));
                }

                let items = items.into_vec();
                let contains_contract_call = items
                    .iter()
                    .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)));
                let gas_limit = if contains_contract_call {
                    Some(gas_limit_md.ok_or_else(|| {
                        ValidationFail::NotPermitted(
                            "missing gas limit in fee payment intent".to_owned(),
                        )
                    })?)
                } else {
                    gas_limit_md
                };
                let explicit_instructions: Vec<_> = items
                    .iter()
                    .filter_map(|item| match item {
                        ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                        ExecutableBatchItem::ContractCall(_) => None,
                    })
                    .collect();
                let explicit_gas = isi_gas::meter_instructions(&explicit_instructions);
                if let Some(limit) = gas_limit
                    && explicit_gas > limit
                {
                    return Err(ValidationFail::NotPermitted(format!(
                        "out of gas: used {explicit_gas} > limit {limit}"
                    )));
                }

                let block_remaining = if state_transaction.gas_limit_per_block == 0 {
                    u64::MAX
                } else {
                    state_transaction
                        .gas_limit_per_block
                        .saturating_sub(state_transaction.gas_used_in_block_so_far)
                };
                if explicit_gas > block_remaining {
                    return Err(ValidationFail::NotPermitted(format!(
                        "block gas limit exceeded: {} > {}",
                        state_transaction
                            .gas_used_in_block_so_far
                            .saturating_add(explicit_gas),
                        state_transaction.gas_limit_per_block
                    )));
                }
                let available_total = gas_limit.unwrap_or(u64::MAX).min(block_remaining);
                let mut gas_used = explicit_gas;
                let max_overlay_instructions = state_transaction.pipeline.overlay_max_instructions;
                let max_overlay_bytes = state_transaction.pipeline.overlay_max_bytes;
                let mut overlay_instruction_count = explicit_instructions.len();
                let mut overlay_byte_size = live_batch_overlay_byte_size(&explicit_instructions);
                enforce_live_batch_overlay_limits(
                    max_overlay_instructions,
                    max_overlay_bytes,
                    overlay_instruction_count,
                    overlay_byte_size,
                )?;
                // Native ISIs are metered as one authored set, matching the existing
                // `Executable::Instructions` rejected-business fee behavior.
                state_transaction.last_tx_gas_used = explicit_gas;

                for item in items {
                    match item {
                        ExecutableBatchItem::Instruction(instruction) => {
                            // Mixed batches intentionally do not inherit the pure-ISI
                            // deployment self-bootstrap exception.
                            self.execute_instruction(state_transaction, authority, instruction)?;
                        }
                        ExecutableBatchItem::ContractCall(call) => {
                            let remaining = available_total.saturating_sub(gas_used);
                            let outcome = self.execute_contract_invocation(
                                state_transaction,
                                authority,
                                &call,
                                ivm_cache,
                                remaining,
                                tx_creation_time_ms,
                                None,
                            )?;
                            gas_used = gas_used.saturating_add(outcome.gas_used);
                            overlay_instruction_count = overlay_instruction_count
                                .saturating_add(outcome.executed_instructions.len());
                            overlay_byte_size = overlay_byte_size.saturating_add(
                                live_batch_overlay_byte_size(&outcome.executed_instructions),
                            );
                            if let Err(error) = enforce_live_batch_overlay_limits(
                                max_overlay_instructions,
                                max_overlay_bytes,
                                overlay_instruction_count,
                                overlay_byte_size,
                            ) {
                                // Overlay caps are preparation limits for ordinary executables.
                                // Preserve that no-fee rejection behavior even though live batches
                                // discover contract-emitted instructions during execution.
                                state_transaction.last_tx_gas_used = 0;
                                return Err(error);
                            }
                        }
                    }
                }

                let confidential_delta = explicit_instructions
                    .iter()
                    .map(crate::gas::confidential_gas_cost)
                    .sum::<u64>();
                if confidential_delta > 0 {
                    state_transaction.record_confidential_gas_delta(confidential_delta);
                }
                Self::settle_live_transaction_fees(
                    state_transaction,
                    authority,
                    &transaction_for_fee,
                    tx_hash,
                    settlement_source_id,
                    gas_used,
                    explicit_instructions.len(),
                    tx_bytes_len,
                    gas_asset_opt,
                    fee_sponsor,
                    skip_nexus_fee,
                )
            }
            (Self::Initial | Self::UserProvided(_), Executable::Ivm(bytes)) => {
                // IVM path: run the bytecode through the VM with CoreHost, enqueueing ISIs,
                // then apply them via the standard executor logic.
                use crate::smartcontracts::ivm::host::CoreHostImpl as CoreCoreHost;
                // Set gas limit per transaction (payer-provided), clamped to remaining block budget.
                // Read the signature-bound payer cap captured before moving the transaction.
                let gas_limit_md = gas_limit_md.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "missing gas limit in fee payment intent".to_owned(),
                    )
                })?;
                let block_remaining = if state_transaction.gas_limit_per_block == 0 {
                    u64::MAX
                } else {
                    state_transaction
                        .gas_limit_per_block
                        .saturating_sub(state_transaction.gas_used_in_block_so_far)
                };
                let effective_limit = gas_limit_md.min(block_remaining);
                let admitted = ivm_cache
                    .summarize_executable(bytes.as_ref())
                    .map_err(crate::smartcontracts::ivm::program_admission_error)?;
                let summary = match admitted {
                    ExecutableProgramSummary::Contract(summary) => summary,
                    ExecutableProgramSummary::Generic(summary) => {
                        crate::smartcontracts::ivm::validate_generic_execution_context(
                            &state_transaction.world,
                            &md,
                            summary.code_hash,
                        )?;
                        let effective_cycles = validate_prepared_ivm_execution_policy(
                            state_transaction,
                            &summary.metadata,
                        )?;

                        let prepared_contract_cache = ivm_cache.prepared_contract_cache();
                        let amx_analysis =
                            ivm_cache
                                .analyze_generic_program(&summary)
                                .map_err(|error| {
                                    ValidationFail::InternalError(format!(
                                        "invalid admitted generic-program analysis: {error}"
                                    ))
                                })?;
                        let streaming_metadata =
                            crate::pipeline::overlay::resolve_streaming_metadata(
                                state_transaction,
                                authority,
                            );
                        let bound_contract_records =
                            code::snapshot_bound_contract_records_by_subject(state_transaction);
                        let heap_limit = state_transaction
                            .world
                            .parameters
                            .get()
                            .smart_contract()
                            .memory()
                            .get();
                        let mut runtime = ivm_cache
                            .checkout_generic_runtime(&summary, effective_limit, heap_limit)
                            .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
                        runtime.set_max_cycles(effective_cycles.get());
                        runtime.set_gas_limit(effective_limit);
                        let accounts = state_transaction.accounts_snapshot();
                        let mut host =
                            CoreCoreHost::with_accounts(authority.clone(), Arc::clone(&accounts));
                        host.set_output_limits_from_parameters(
                            state_transaction.world.parameters.get().smart_contract(),
                        );
                        host.set_generic_execution();
                        host.set_prepared_contract_cache(prepared_contract_cache);
                        host.set_amx_analysis(amx_analysis);
                        host.set_amx_limits(
                            crate::smartcontracts::ivm::host::CoreHost::amx_limits_from_config(
                                state_transaction.pipeline(),
                            ),
                        );
                        host.hydrate_axt_state(state_transaction).map_err(|error| {
                            ValidationFail::InternalError(format!(
                                "invalid AXT policy snapshot: {error}"
                            ))
                        })?;
                        host.set_crypto_config(Arc::clone(&state_transaction.crypto));
                        host.set_zk_config(&state_transaction.zk);
                        host.set_public_inputs_from_parameters(
                            state_transaction.world.parameters.get(),
                        );
                        host.set_vrf_epoch_seeds_from_world(&state_transaction.world);
                        host.set_query_state(state_transaction);
                        host.set_bound_contract_records_by_subject_snapshot(bound_contract_records);
                        crate::pipeline::overlay::apply_streaming_metadata(
                            &mut host,
                            streaming_metadata,
                        );
                        host.set_chain_id(&state_transaction.chain_id);
                        #[cfg(feature = "telemetry")]
                        host.set_telemetry(state_transaction.telemetry.clone());
                        host.set_zk_snapshots_from_world(
                            &state_transaction.world,
                            &state_transaction.zk,
                        )
                        .map_err(|err| {
                            ValidationFail::InternalError(format!(
                                "invalid ZK snapshot state: {err}"
                            ))
                        })?;
                        if let Err(err) = runtime.run_with_host(&mut host) {
                            return Err(
                                crate::smartcontracts::ivm::map_vm_error_with_context_to_validation(
                                    &runtime, &err,
                                ),
                            );
                        }
                        let gas_used = effective_limit.saturating_sub(runtime.remaining_gas());
                        let artifacts = host.into_execution_artifacts(None)?;
                        let _executed =
                            artifacts.apply_to_transaction(state_transaction, authority)?;
                        state_transaction.last_tx_gas_used = gas_used;
                        Self::enforce_transaction_gas_fits_block(state_transaction, gas_used)?;

                        if should_charge_pipeline_gas_asset(
                            skip_nexus_fee,
                            state_transaction.nexus.enabled,
                            &state_transaction.nexus.fees,
                            &gas_asset_opt,
                        ) && let Some(gas_asset_id_str) = gas_asset_opt
                        {
                            Self::charge_pipeline_gas_asset_fee(
                                state_transaction,
                                authority,
                                &transaction_for_fee,
                                tx_hash,
                                settlement_source_id,
                                &gas_asset_id_str,
                                gas_used,
                                fee_sponsor.as_ref(),
                            )?;
                        }
                        if !skip_nexus_fee {
                            Self::charge_nexus_fees(
                                state_transaction,
                                authority,
                                &transaction_for_fee,
                                tx_hash,
                                fee_sponsor,
                                tx_bytes_len,
                                0,
                                gas_used,
                            )?;
                        }
                        return Ok(());
                    }
                };
                let effective_cycles =
                    validate_prepared_ivm_execution_policy(state_transaction, &summary.metadata)?;
                crate::pipeline::overlay::validate_contract_binding(
                    state_transaction,
                    &transaction_for_fee,
                    &summary,
                )
                .map_err(overlay_build_error_to_validation_fail)?;
                let selector = requested_contract_entrypoint(&md)?.ok_or_else(|| {
                    ValidationFail::NotPermitted(
                        "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                            .to_owned(),
                    )
                })?;
                let runtime_identity = require_raw_contract_runtime_identity(
                    &state_transaction.world,
                    summary.code_hash,
                    &md,
                )?;
                let entrypoint_authorization = authorize_prepared_raw_contract_selector(
                    &state_transaction.world,
                    authority,
                    summary.prepared_contract(),
                    &selector,
                    &runtime_identity,
                )?;
                let contract_subject = code::fetch_bound_contract_subject(
                    state_transaction,
                    &runtime_identity.contract_address,
                )
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no valid subject binding",
                        runtime_identity.contract_address
                    ))
                })?;
                let transition = validate_prepared_contract_lifecycle_call(
                    &state_transaction.world,
                    &runtime_identity.contract_address,
                    runtime_identity.code_hash,
                    summary.prepared_contract(),
                    &selector,
                )?;
                debug_assert!(
                    transition.is_none(),
                    "raw lifecycle selectors are rejected before state validation"
                );
                let mut contract_call_context = parse_prepared_contract_call_execution_context(
                    &md,
                    summary.prepared_contract(),
                    effective_limit,
                )?;
                if let Some(context) = contract_call_context.as_mut() {
                    context.bind_runtime_identity(runtime_identity, contract_subject);
                }
                if let Some(context) = contract_call_context.as_ref() {
                    enforce_contract_entrypoint_permission(
                        &state_transaction.world,
                        authority,
                        context,
                    )?;
                }
                let heap_limit = state_transaction
                    .world
                    .parameters
                    .get()
                    .smart_contract()
                    .memory()
                    .get();
                let mut runtime = summary
                    .checkout_runtime(effective_limit, heap_limit)
                    .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
                runtime.set_max_cycles(effective_cycles.get());
                runtime.set_gas_limit(effective_limit);
                if let Some(argument_record) = contract_call_context
                    .as_ref()
                    .and_then(ContractCallExecutionContext::prepared_argument_record)
                {
                    argument_record
                        .precharge_vm(&mut runtime)
                        .map_err(|error| ValidationFail::NotPermitted(error.to_string()))?;
                }
                if let Some(context) = contract_call_context.as_ref() {
                    if let Some(entrypoint_pc) = context.entrypoint_pc {
                        let code_len = runtime.memory.code_len();
                        runtime.set_register(1, code_len);
                        runtime.set_program_counter(entrypoint_pc).map_err(|err| {
                            let selector = context.entrypoint.as_deref().unwrap_or("main");
                            ValidationFail::NotPermitted(format!(
                                "contract entrypoint `{selector}` resolved to invalid pc: {err}"
                            ))
                        })?;
                    }
                }
                let contract_runtime_context = contract_call_context
                    .as_ref()
                    .and_then(ContractCallExecutionContext::runtime_context);
                // Attach host with a snapshot of known accounts for vendor helpers when present.
                let accounts = state_transaction.accounts_snapshot();
                let mut host = if let Some(context) = contract_call_context {
                    CoreCoreHost::with_accounts_and_argument_record(
                        authority.clone(),
                        Arc::clone(&accounts),
                        context.argument_record,
                    )
                } else {
                    CoreCoreHost::with_accounts(authority.clone(), Arc::clone(&accounts))
                };
                host.set_output_limits_from_parameters(
                    state_transaction.world.parameters.get().smart_contract(),
                );
                host.set_prepared_contract_cache(summary.prepared_contract_cache());
                host.hydrate_axt_state(state_transaction).map_err(|error| {
                    ValidationFail::InternalError(format!("invalid AXT policy snapshot: {error}"))
                })?;
                host.set_crypto_config(Arc::clone(&state_transaction.crypto));
                host.set_zk_config(&state_transaction.zk);
                host.set_public_inputs_from_parameters(state_transaction.world.parameters.get());
                host.set_vrf_epoch_seeds_from_world(&state_transaction.world);
                host.set_query_state(state_transaction);
                host.set_contract_runtime_context(contract_runtime_context.clone());
                host.set_contract_entrypoint_authorization(Some(entrypoint_authorization));
                // Thread chain_id from StateTransaction into the IVM host for VRF binding
                host.set_chain_id(&state_transaction.chain_id);
                #[cfg(feature = "telemetry")]
                host.set_telemetry(state_transaction.telemetry.clone());
                // Thread ZK snapshots (roots, elections, verifying keys) for read/verify syscalls.
                host.set_zk_snapshots_from_world(&state_transaction.world, &state_transaction.zk)
                    .map_err(|err| {
                        ValidationFail::InternalError(format!("invalid ZK snapshot state: {err}"))
                    })?;
                if let Err(err) = runtime.run_with_host(&mut host) {
                    return Err(
                        crate::smartcontracts::ivm::map_vm_error_with_context_to_validation(
                            &runtime, &err,
                        ),
                    );
                }
                let gas_used = effective_limit.saturating_sub(runtime.remaining_gas());

                // Drain and apply queued ISIs deterministically via executor.
                let artifacts = host.into_execution_artifacts(contract_runtime_context)?;
                let _executed = artifacts.apply_to_transaction(state_transaction, authority)?;
                state_transaction.last_tx_gas_used = gas_used;
                Self::enforce_transaction_gas_fits_block(state_transaction, gas_used)?;

                // Charge gas fees: if a gas asset was provided and accepted by policy.
                if should_charge_pipeline_gas_asset(
                    skip_nexus_fee,
                    state_transaction.nexus.enabled,
                    &state_transaction.nexus.fees,
                    &gas_asset_opt,
                ) && let Some(gas_asset_id_str) = gas_asset_opt
                {
                    Self::charge_pipeline_gas_asset_fee(
                        state_transaction,
                        authority,
                        &transaction_for_fee,
                        tx_hash,
                        settlement_source_id,
                        &gas_asset_id_str,
                        gas_used,
                        fee_sponsor.as_ref(),
                    )?;
                }
                if !skip_nexus_fee {
                    Self::charge_nexus_fees(
                        state_transaction,
                        authority,
                        &transaction_for_fee,
                        tx_hash,
                        fee_sponsor,
                        tx_bytes_len,
                        0,
                        gas_used,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Execute [`InstructionBox`].
    ///
    /// # Errors
    ///
    /// - Failed to prepare the IVM runtime;
    /// - Failed to execute the entrypoint of the IVM bytecode;
    /// - Executor denied the operation.
    pub fn execute_instruction(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: InstructionBox,
    ) -> Result<(), ValidationFail> {
        self.execute_instruction_with_profile_and_contract_runtime_context(
            state_transaction,
            authority,
            instruction,
            InstructionExecutionProfile::Runtime,
            None,
        )
    }

    /// Execute one instruction from an exact signed deployment-bootstrap transaction.
    pub(crate) fn execute_transaction_instruction(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: InstructionBox,
        instruction_index: usize,
        bootstrap_authorization: Option<&ContractDeploymentSelfBootstrapAuthorization>,
    ) -> Result<(), ValidationFail> {
        if let Some(authorization) = bootstrap_authorization
            && execute_contract_deployment_self_bootstrap_grant(
                authorization,
                instruction_index,
                authority,
                &instruction,
                state_transaction,
            )?
        {
            return Ok(());
        }
        self.execute_instruction(state_transaction, authority, instruction)
    }

    /// Execute [`InstructionBox`] using the runtime profile and an optional
    /// contract execution context for nested contract-originated instructions.
    pub(crate) fn execute_instruction_with_contract_runtime_context(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: InstructionBox,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<(), ValidationFail> {
        self.execute_instruction_with_profile_and_contract_runtime_context(
            state_transaction,
            authority,
            instruction,
            InstructionExecutionProfile::Runtime,
            contract_runtime_context,
        )
    }

    /// Execute a borrowed overlay instruction using the runtime profile.
    ///
    /// The public executor API remains owned-instruction based. Overlay apply
    /// calls this crate-private adapter so built-in executor borrowing can be
    /// extended without changing custom executor or wire/API behaviour.
    pub(crate) fn execute_borrowed_overlay_instruction(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: &InstructionBox,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<(), ValidationFail> {
        match self {
            Self::Initial => self
                .execute_borrowed_instruction_with_profile_and_contract_runtime_context(
                    state_transaction,
                    authority,
                    instruction,
                    InstructionExecutionProfile::Runtime,
                    contract_runtime_context,
                ),
            Self::UserProvided(_) => {
                iroha_logger::trace!(
                    instr = %instruction.id(),
                    "using owned overlay instruction fallback for user-provided executor"
                );
                self.execute_instruction_with_profile_and_contract_runtime_context(
                    state_transaction,
                    authority,
                    instruction.clone(),
                    InstructionExecutionProfile::Runtime,
                    contract_runtime_context,
                )
            }
        }
    }

    /// Execute one borrowed overlay instruction with an exact signed-bootstrap authorization.
    pub(crate) fn execute_borrowed_transaction_overlay_instruction(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: &InstructionBox,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
        instruction_index: usize,
        bootstrap_authorization: Option<&ContractDeploymentSelfBootstrapAuthorization>,
    ) -> Result<(), ValidationFail> {
        if contract_runtime_context.is_none()
            && let Some(authorization) = bootstrap_authorization
            && execute_contract_deployment_self_bootstrap_grant(
                authorization,
                instruction_index,
                authority,
                instruction,
                state_transaction,
            )?
        {
            return Ok(());
        }
        self.execute_borrowed_overlay_instruction(
            state_transaction,
            authority,
            instruction,
            contract_runtime_context,
        )
    }

    /// Execute [`InstructionBox`] using a specific execution profile.
    ///
    /// `InstructionExecutionProfile::Runtime` mirrors production behaviour.
    /// `InstructionExecutionProfile::Bench` disables logging so benchmarks/tests
    /// can run without installing the global logger while still enforcing policy checks.
    ///
    /// # Errors
    ///
    /// Returns [`ValidationFail`] when the delegated executor rejects the instruction,
    /// or if preparing or running the IVM bytecode fails.
    pub fn execute_instruction_with_profile(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: InstructionBox,
        profile: InstructionExecutionProfile,
    ) -> Result<(), ValidationFail> {
        self.execute_instruction_with_profile_and_contract_runtime_context(
            state_transaction,
            authority,
            instruction,
            profile,
            None,
        )
    }

    fn execute_instruction_with_profile_and_contract_runtime_context(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: InstructionBox,
        profile: InstructionExecutionProfile,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<(), ValidationFail> {
        ensure_contract_deployment_permission_mutation_allowed(state_transaction, &instruction)?;
        ensure_lifecycle_hook_cannot_mutate_contract_binding(
            contract_runtime_context,
            &instruction,
        )?;
        ensure_contract_runtime_permission_mutation_allowed(
            authority,
            &instruction,
            contract_runtime_context,
        )?;
        trace!("Running instruction execution");
        let instr_id = instruction.id();

        let result = match self {
            Self::Initial => Self::execute_initial_instruction(
                state_transaction,
                authority,
                &instruction,
                profile,
                contract_runtime_context,
            ),
            Self::UserProvided(loaded_executor) => dispatch_instruction_with_ivm(
                loaded_executor,
                state_transaction,
                authority,
                instruction,
            ),
        };
        if let Err(err) = &result {
            iroha_logger::error!(
                ?profile,
                instr = %instr_id,
                ?err,
                "instruction execution failed"
            );
        }
        result
    }

    fn execute_borrowed_instruction_with_profile_and_contract_runtime_context(
        &self,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: &InstructionBox,
        profile: InstructionExecutionProfile,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<(), ValidationFail> {
        ensure_contract_deployment_permission_mutation_allowed(state_transaction, instruction)?;
        ensure_lifecycle_hook_cannot_mutate_contract_binding(
            contract_runtime_context,
            instruction,
        )?;
        ensure_contract_runtime_permission_mutation_allowed(
            authority,
            instruction,
            contract_runtime_context,
        )?;
        trace!("Running borrowed instruction execution");
        let instr_id = instruction.id();

        let result = match self {
            Self::Initial => Self::execute_initial_instruction(
                state_transaction,
                authority,
                instruction,
                profile,
                contract_runtime_context,
            ),
            Self::UserProvided(_) => self
                .execute_instruction_with_profile_and_contract_runtime_context(
                    state_transaction,
                    authority,
                    instruction.clone(),
                    profile,
                    contract_runtime_context,
                ),
        };
        if let Err(err) = &result {
            iroha_logger::error!(
                ?profile,
                instr = %instr_id,
                ?err,
                "borrowed instruction execution failed"
            );
        }
        result
    }

    fn multisig_account_from(role_id: &RoleId) -> Result<Option<AccountId>, ValidationFail> {
        const MULTISIG_SIGNATORY: &str = "MULTISIG_SIGNATORY";
        const DELIMITER: char = '/';

        let Some(tail) = role_id.name().as_ref().strip_prefix(MULTISIG_SIGNATORY) else {
            return Ok(None);
        };
        let Some((init, last)) = tail.rsplit_once(DELIMITER) else {
            return Err(ValidationFail::NotPermitted(
                "violates multisig role name format".to_owned(),
            ));
        };

        let domain_hint = init.trim_matches(DELIMITER);
        let domain = DomainId::parse_fully_qualified(domain_hint).map_err(|_| {
            ValidationFail::NotPermitted("violates multisig role name format".to_owned())
        })?;
        let prefix = iroha_data_model::account::address::chain_discriminant();
        let address = AccountAddress::parse_encoded(last, Some(prefix)).map_err(|_| {
            ValidationFail::NotPermitted("violates multisig role name format".to_owned())
        })?;
        address
            .ensure_domain_matches(&domain)
            .and_then(|_| address.to_account_id())
            .map(Some)
            .map_err(|_| {
                ValidationFail::NotPermitted("violates multisig role name format".to_owned())
            })
    }

    #[allow(clippy::too_many_lines, clippy::items_after_statements)]
    fn execute_initial_instruction(
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
        instruction: &InstructionBox,
        profile: InstructionExecutionProfile,
        contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    ) -> Result<(), ValidationFail> {
        if matches!(profile, InstructionExecutionProfile::Runtime) {
            iroha_logger::trace!(
                instr = %instruction.id(),
                "executing instruction (Initial executor)"
            );
        }

        match MultisigInstructionBox::try_from(instruction) {
            Ok(multisig) => {
                return crate::smartcontracts::isi::multisig::execute_multisig_instruction(
                    state_transaction,
                    authority,
                    multisig,
                );
            }
            Err(err) => {
                if let Some(custom) = instruction.as_any().downcast_ref::<CustomInstruction>() {
                    iroha_logger::error!(
                        ?err,
                        instr = %instruction.id(),
                        payload = %custom.payload(),
                        "failed to decode multisig custom instruction"
                    );
                }
            }
        }

        if instruction
            .as_any()
            .downcast_ref::<CustomInstruction>()
            .is_some()
        {
            return Err(ValidationFail::NotPermitted(
                "custom instructions require an executor upgrade".to_owned(),
            ));
        }

        let is_genesis =
            state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty();

        validate_initial_permission_or_role_mutation(
            state_transaction,
            authority,
            instruction,
            is_genesis,
            contract_runtime_context,
        )?;
        validate_initial_native_instruction_authority(
            state_transaction,
            authority,
            instruction,
            is_genesis,
        )?;

        if let Some(register_role) = extract_register_role(instruction) {
            if let Some(multisig_account) =
                Self::multisig_account_from(register_role.object().id())?
            {
                let _ = multisig_account;
                return Err(ValidationFail::NotPermitted(
                    "reserved multisig role names may not be registered".to_owned(),
                ));
            }

            let role = register_role.object();
            let mut normalized_role = Role::new(role.id().clone(), role.grant_to().clone());
            for permission in role.inner().permissions() {
                let normalized =
                    normalize_role_permission_for_initial_executor(state_transaction, permission)?;
                if !is_genesis
                    && !initial_permission_delegation_allowed(
                        state_transaction,
                        authority,
                        &normalized,
                        contract_runtime_context,
                    )?
                {
                    return Err(ValidationFail::NotPermitted(format!(
                        "Can't seed role with permission `{}`",
                        normalized.name()
                    )));
                }
                normalized_role = normalized_role.add_permission(normalized);
            }

            if !is_genesis {
                let can_manage_roles: Permission = executor_permission::role::CanManageRoles.into();
                let has_manage_roles = authority_has_permission(
                    &state_transaction.world,
                    authority,
                    &can_manage_roles,
                )?;
                if !has_manage_roles {
                    return Err(ValidationFail::NotPermitted(
                        "Can't register role".to_owned(),
                    ));
                }
            }

            Register::role(normalized_role)
                .execute(authority, state_transaction)
                .map_err(ValidationFail::from)?;
            return Ok(());
        }

        if extract_unregister_role(instruction).is_some() && !is_genesis {
            let can_manage_roles: Permission = executor_permission::role::CanManageRoles.into();
            if !authority_has_permission(&state_transaction.world, authority, &can_manage_roles)? {
                return Err(ValidationFail::NotPermitted(
                    "Can't unregister role".to_owned(),
                ));
            }
        }

        // Native fail-safe authorization remains active until an on-chain executor is
        // installed. Keep the specialized validation below for registration invariants
        // and CBDC-specific authority relationships that go beyond the generic gates.
        // Only attempt to decode as Register<Trigger> when the dynamic type matches.
        // Guard against panics in Norito deserialization for mismatched schemas.
        let is_reg_trigger = instruction
            .id()
            .starts_with(core::any::type_name::<Register<Trigger>>());
        let reg_trg = if is_reg_trigger {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                Register::<Trigger>::decode(&mut &instruction.dyn_encode()[..])
            }))
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        if let Some(reg_trg) = reg_trg {
            // Allow in genesis, or if tx authority owns any domain linked to trigger owner,
            // or if tx authority has explicit CanRegisterTrigger { authority: <owner> }.
            let trg_owner = reg_trg.object().action().authority().clone();
            let is_domain_owner = authority_owns_any_alias_domain(
                &state_transaction.world,
                authority,
                &trg_owner,
                state_transaction.block_unix_timestamp_ms(),
            )?;

            // Prefer cached permission check; parse once per tx/account.
            let has_permission =
                (!is_genesis) && state_transaction.can_register_trigger_for(authority, &trg_owner);

            if !(is_genesis || is_domain_owner || has_permission) {
                return Err(ValidationFail::NotPermitted(
                    "Can't register trigger owned by another account".to_owned(),
                ));
            }
        }

        if let Some(reg_asset_definition) = extract_register_asset_definition(instruction) {
            ensure_asset_definition_registration_allowed(
                state_transaction,
                authority,
                &reg_asset_definition,
            )?;
        }

        if !is_genesis
            && let Some(mint) = extract_mint_asset(instruction)
            && !can_mint_asset(&state_transaction.world, authority, mint.destination())?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't mint an asset without owning its definition or an exact mint permission"
                    .to_owned(),
            ));
        }

        if !is_genesis
            && let Some(asset_definition_id) = extract_asset_definition_metadata_target(instruction)
            && !can_modify_asset_definition_metadata(
                &state_transaction.world,
                authority,
                &asset_definition_id,
            )?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't modify asset-definition metadata without ownership or an exact permission"
                    .to_owned(),
            ));
        }

        if let Some(account_id) = extract_account_metadata_target(instruction) {
            if !is_genesis
                && !can_modify_account_metadata(&state_transaction.world, authority, &account_id)?
            {
                return Err(ValidationFail::NotPermitted(
                    "Can't set value to the metadata of another account".to_owned(),
                ));
            }
        }

        fn has_modify_nft_metadata_permission(
            state_transaction: &mut StateTransaction<'_, '_>,
            authority: &AccountId,
            nft_id: &iroha_data_model::nft::NftId,
        ) -> Result<bool, ValidationFail> {
            let is_target_permission = |permission: &Permission| -> bool {
                permission
                    .payload()
                    .try_into_any_norito::<executor_permission::nft::CanModifyNftMetadata>()
                    .is_ok_and(|token| token.nft == *nft_id)
            };

            {
                let permissions = state_transaction
                    .world
                    .account_permissions_iter(authority)
                    .map_err(|err| {
                        ValidationFail::InstructionFailed(InstructionExecutionError::Find(err))
                    })?;
                if permissions.into_iter().any(is_target_permission) {
                    return Ok(true);
                }
            }

            for role_id in state_transaction.world.account_roles_iter(authority) {
                if let Some(role) = state_transaction.world.roles.get(role_id) {
                    if role.permissions.iter().any(is_target_permission) {
                        return Ok(true);
                    }
                }
            }

            Ok(false)
        }

        if let Some(nft_id) = instruction
            .as_any()
            .downcast_ref::<SetKeyValueBox>()
            .and_then(|kv| match kv {
                SetKeyValueBox::Nft(set) => Some(set.object.clone()),
                _ => None,
            })
            .or_else(|| {
                instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::SetKeyValue<iroha_data_model::nft::Nft>>()
                    .map(|set| set.object.clone())
            })
            .or_else(|| {
                instruction
                    .as_any()
                    .downcast_ref::<RemoveKeyValueBox>()
                    .and_then(|rm| match rm {
                        RemoveKeyValueBox::Nft(rm) => Some(rm.object.clone()),
                        _ => None,
                    })
            })
            .or_else(|| {
                instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::RemoveKeyValue<iroha_data_model::nft::Nft>>()
                    .map(|rm| rm.object.clone())
            })
        {
            if !(state_transaction._curr_block.is_genesis()
                && state_transaction.block_hashes.is_empty())
            {
                let domain_owner = state_transaction
                    .world
                    .domain(nft_id.domain())
                    .map(|domain| domain.owned_by().clone())
                    .map_err(|err| {
                        ValidationFail::InstructionFailed(InstructionExecutionError::Find(err))
                    })?;

                if &domain_owner != authority
                    && !has_modify_nft_metadata_permission(state_transaction, authority, &nft_id)?
                {
                    return Err(ValidationFail::NotPermitted(
                        "Can't modify NFT from domain owned by another account".to_owned(),
                    ));
                }
            }
        }

        if let Some(transfer_domain) = extract_transfer_domain(instruction)
            && !can_transfer_domain(
                &state_transaction.world,
                authority,
                &transfer_domain,
                state_transaction.block_unix_timestamp_ms(),
            )?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't transfer domain of another account".to_owned(),
            ));
        }
        if let Some(transfer_asset_definition) = extract_transfer_asset_definition(instruction)
            && !can_transfer_asset_definition(
                &state_transaction.world,
                authority,
                &transfer_asset_definition,
            )?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't transfer asset definition of another account".to_owned(),
            ));
        }
        if let Some(transfer_nft) = extract_transfer_nft(instruction)
            && !can_transfer_nft(&state_transaction.world, authority, &transfer_nft)?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't transfer NFT of another account".to_owned(),
            ));
        }

        if !is_genesis
            && let Some(transfer_asset) = extract_transfer_asset(instruction)
            && !can_transfer_asset(
                &state_transaction.world,
                authority,
                contract_runtime_context,
                &transfer_asset,
            )?
        {
            return Err(ValidationFail::NotPermitted(
                "Can't transfer asset: source asset owner must sign the transaction".to_owned(),
            ));
        }

        let instruction_id = instruction.id();
        crate::smartcontracts::isi::execute_borrowed_instruction(
            instruction,
            authority,
            state_transaction,
        )
        .map_err(|err| {
            if matches!(profile, InstructionExecutionProfile::Runtime) {
                iroha_logger::debug!(
                    ?err,
                    %instruction_id,
                    authority = %authority,
                    "initial executor rejected instruction during application"
                );
            }
            ValidationFail::from(err)
        })
    }

    /// Validate [`QueryRequest`].
    ///
    /// # Errors
    ///
    /// - Failed to prepare the IVM runtime;
    /// - Failed to execute the entrypoint of the IVM bytecode;
    /// - Executor denied the operation.
    pub(crate) fn validate_query<S: StateReadOnly>(
        &self,
        state_ro: &S,
        authority: &AccountId,
        query: &QueryRequest,
    ) -> Result<(), ValidationFail> {
        let latest_block = state_ro.latest_block().map(|block| block.header());
        self.validate_query_with_world_parts(state_ro.world(), latest_block, authority, query)
    }

    /// Validate [`QueryRequest`] using world-state and latest committed block header.
    ///
    /// This variant avoids requiring a full [`StateReadOnly`] snapshot in callers that
    /// already have a world view and can cheaply resolve the latest block header.
    ///
    /// # Errors
    ///
    /// - Failed to prepare the IVM runtime;
    /// - Failed to execute the entrypoint of the IVM bytecode;
    /// - Executor denied the operation.
    pub(crate) fn validate_query_with_world_parts(
        &self,
        world_ro: &impl WorldReadOnly,
        latest_block: Option<BlockHeader>,
        authority: &AccountId,
        query: &QueryRequest,
    ) -> Result<(), ValidationFail> {
        trace!("Running query validation");

        // This native boundary is mandatory for Initial and user-provided executors alike.
        // A custom executor may further restrict a query, but can never widen these grants.
        validate_builtin_native_query_permission(world_ro, authority, query)?;

        let query_box = match query {
            QueryRequest::Singular(singular) => AnyQueryBox::Singular(singular.clone()),
            QueryRequest::Start(iterable) => AnyQueryBox::Iterable(iterable.clone()),
            QueryRequest::Continue(_) => {
                // The iterable query was validated when it started. Execution still
                // binds the cursor to this request's authority in LiveQueryStore
                // before advancing any stored state.
                return Ok(());
            }
        };

        // Alias reads carry privacy and routing authority independent of the pluggable executor.
        // Enforce the exact built-in dataspace/domain grants first so neither the permissive
        // initial executor nor an incomplete user executor visitor can bypass them.
        validate_builtin_account_alias_query_permission(
            world_ro,
            latest_block.as_ref(),
            authority,
            query,
        )?;

        validate_builtin_subsystem_query_permission(
            world_ro,
            latest_block.as_ref(),
            authority,
            query,
        )?;

        match self {
            Self::Initial => Ok(()),
            Self::UserProvided(loaded_executor) => {
                let curr_block = latest_block.map_or_else(
                    || BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 0, 0),
                    core::convert::identity,
                );

                let context = ExecutorContext {
                    authority: authority.clone(),
                    curr_block,
                };

                let payload = ValidatePayload {
                    context,
                    target: query_box,
                };

                let query_label = match query {
                    QueryRequest::Singular(_) => "query::singular",
                    QueryRequest::Start(_) => "query::start",
                    QueryRequest::Continue(_) => unreachable!("continue queries return early"),
                };

                let executor_parameters = world_ro.parameters().executor();
                let gas_limit = executor_parameters.fuel().get();
                let heap_limit = executor_parameters.memory().get();
                let report = run_executor_validation(
                    loaded_executor,
                    &payload,
                    query_label,
                    gas_limit,
                    heap_limit,
                )?;
                match report.verdict {
                    Ok(()) => Ok(()),
                    Err(err) => {
                        iroha_logger::debug!(
                            ?err,
                            authority = %authority,
                            query = %query_label,
                            "executor validation rejected query"
                        );
                        Err(err)
                    }
                }
            }
        }
    }

    /// Migrate executor to a new user-provided one.
    ///
    /// Execute `migrate()` entrypoint of the `raw_executor` and set `self` to
    /// [`UserProvided`](Executor::UserProvided) with `raw_executor`.
    ///
    /// # Errors
    ///
    /// - Failed to load `raw_executor`;
    /// - Failed to prepare the IVM runtime;
    /// - Failed to execute the entrypoint of the IVM bytecode.
    pub fn migrate(
        &mut self,
        raw_executor: data_model_executor::Executor,
        state_transaction: &mut StateTransaction<'_, '_>,
        authority: &AccountId,
    ) -> Result<(), VMError> {
        trace!("Running executor migration");

        // Load new executor bytecode
        let loaded_executor = LoadedExecutor::load(raw_executor)?;

        let curr_block = state_transaction._curr_block;
        let context = ExecutorContext {
            authority: authority.clone(),
            curr_block,
        };

        let executor_parameters = state_transaction.world.parameters.get().executor();
        let gas_limit = executor_parameters.fuel().get();
        let heap_limit = executor_parameters.memory().get();
        let maybe_data_model =
            run_executor_migration(&loaded_executor, &context, gas_limit, heap_limit)
                .map_err(map_migration_fail_to_vm_error)?;
        if let Some(data_model) = maybe_data_model {
            debug!("executor migrate entrypoint supplied a new data model");
            state_transaction
                .world
                .apply_executor_data_model(data_model);
        }
        purge_legacy_escalation_permissions(state_transaction);

        *self = Self::UserProvided(loaded_executor);
        Ok(())
    }
}

struct ExecutorValidationReport {
    verdict: Result<(), ValidationFail>,
    gas_used: u64,
}

fn initial_executor_permission_names() -> BTreeSet<String> {
    INITIAL_EXECUTOR_PERMISSION_NAMES
        .iter()
        .map(|permission| (*permission).to_owned())
        .collect()
}

pub(crate) fn initial_executor_data_model_fallback() -> ExecutorDataModel {
    ExecutorDataModel::new(
        BTreeMap::new(),
        BTreeSet::new(),
        initial_executor_permission_names(),
        Json::new(()),
    )
}

/// Permission payloads issued under pre-release rules that admitted authorities which did not
/// control the effective capability.
///
/// Ledger permissions do not retain grant provenance, so a migration cannot distinguish a
/// legitimate token from one planted through an old escalation rule. The first-release migration
/// therefore resets these narrow capability families and requires their legitimate roots to issue
/// fresh grants under the corrected policy.
const LEGACY_ESCALATION_PERMISSION_NAMES: &[&str] = &[
    "CanMintAsset",
    "CanInvokeContractEntrypoint",
    "CanPublishSpaceDirectoryManifest",
    "CanPublishSpaceDirectoryManifestForUaid",
    "CanPublishSpaceDirectoryManifestForAccountDomain",
];

fn purge_legacy_escalation_permissions(state_transaction: &mut StateTransaction<'_, '_>) {
    let account_ids: Vec<_> = state_transaction
        .world
        .account_permissions
        .iter()
        .map(|(account_id, _)| account_id.clone())
        .collect();
    for account_id in account_ids {
        let remove_entry = state_transaction
            .world
            .account_permissions
            .get_mut(&account_id)
            .is_some_and(|permissions| {
                permissions.retain(|permission| {
                    !LEGACY_ESCALATION_PERMISSION_NAMES.contains(&permission.name().as_ref())
                });
                permissions.is_empty()
            });
        if remove_entry {
            state_transaction
                .world
                .account_permissions
                .remove(account_id);
        }
    }

    let role_ids: Vec<_> = state_transaction
        .world
        .roles
        .iter()
        .map(|(role_id, _)| role_id.clone())
        .collect();
    for role_id in role_ids {
        if let Some(role) = state_transaction.world.roles.get_mut(&role_id) {
            role.permissions.retain(|permission| {
                !LEGACY_ESCALATION_PERMISSION_NAMES.contains(&permission.name().as_ref())
            });
            role.permission_epochs.retain(|permission, _| {
                !LEGACY_ESCALATION_PERMISSION_NAMES.contains(&permission.name().as_ref())
            });
        }
    }
}

fn run_executor_validation<T>(
    executor: &LoadedExecutor,
    payload: &ValidatePayload<T>,
    verdict_context: &str,
    gas_limit: u64,
    heap_limit: u64,
) -> Result<ExecutorValidationReport, ValidationFail>
where
    ValidatePayload<T>: Encode,
{
    let mut ivm = executor
        .checkout_runtime_for_gas_limit(gas_limit, heap_limit)
        .map_err(|err| ValidationFail::InternalError(err.to_string()))?;
    ivm.set_host(ivm::host::DefaultHost::default());

    let bytes = encode_executor_input(payload)?;

    let ptr = Memory::HEAP_START;
    ivm.store_bytes(ptr, &bytes)
        .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
    ivm.set_register(10, ptr);
    ivm.set_gas_limit(gas_limit);

    let run_result = ivm.run();
    let gas_used = gas_limit.saturating_sub(ivm.remaining_gas());
    if let Err(err) = run_result {
        if matches!(err, VMError::ExceededMaxCycles | VMError::OutOfGas) {
            return Ok(ExecutorValidationReport {
                verdict: Err(ValidationFail::TooComplex),
                gas_used,
            });
        }
        return Err(ValidationFail::InternalError(err.to_string()));
    }

    let ret_ptr = ivm.register(10);
    let mut slice = executor_output_payload(&ivm, ret_ptr, "validation verdict")?;
    let verdict: Result<(), ValidationFail> = Decode::decode(&mut slice).map_err(|err| {
        ValidationFail::InternalError(format!(
            "executor returned undecodable verdict: {verdict_context}: {err}"
        ))
    })?;
    if !slice.is_empty() {
        return Err(ValidationFail::InternalError(format!(
            "executor returned a verdict with trailing bytes: {verdict_context}"
        )));
    }

    Ok(ExecutorValidationReport { verdict, gas_used })
}

#[derive(Debug, Decode, Encode)]
enum MigrationResultPayload {
    Ok(ExecutorDataModel),
    Err(ValidationFail),
}

#[derive(Debug, Decode, Encode)]
enum MigrationUnitPayload {
    Ok(()),
    Err(ValidationFail),
}

fn run_executor_migration(
    executor: &LoadedExecutor,
    context: &ExecutorContext,
    gas_limit: u64,
    heap_limit: u64,
) -> Result<Option<ExecutorDataModel>, ValidationFail> {
    let mut ivm = executor
        .checkout_runtime_for_gas_limit(gas_limit, heap_limit)
        .map_err(|err| ValidationFail::InternalError(err.to_string()))?;
    ivm.set_host(ivm::host::DefaultHost::default());

    let bytes = encode_executor_input(context)?;

    let ptr = Memory::HEAP_START;
    ivm.store_bytes(ptr, &bytes)
        .map_err(|e| ValidationFail::InternalError(e.to_string()))?;
    ivm.set_register(10, ptr);
    ivm.set_gas_limit(gas_limit);

    ivm.run()
        .map_err(|e| ValidationFail::InternalError(e.to_string()))?;

    let ret_ptr = ivm.register(10);
    let payload = executor_output_payload(&ivm, ret_ptr, "migration result")?;

    let mut slice = payload;
    if let Ok(verdict) = MigrationResultPayload::decode(&mut slice)
        && slice.is_empty()
    {
        return match verdict {
            MigrationResultPayload::Ok(model) => Ok(Some(model)),
            MigrationResultPayload::Err(fail) => Err(fail),
        };
    }

    let mut slice_unit = payload;
    if let Ok(verdict) = MigrationUnitPayload::decode(&mut slice_unit)
        && slice_unit.is_empty()
    {
        return match verdict {
            MigrationUnitPayload::Ok(()) => Ok(None),
            MigrationUnitPayload::Err(fail) => Err(fail),
        };
    }

    Err(ValidationFail::InternalError(
        "executor migrate entrypoint returned an undecodable or non-canonical result".to_owned(),
    ))
}

fn map_migration_fail_to_vm_error(fail: ValidationFail) -> VMError {
    match fail {
        ValidationFail::NotPermitted(reason) => {
            debug!(
                reason = %reason,
                "executor migrate entrypoint rejected migration"
            );
            VMError::PermissionDenied
        }
        ValidationFail::TooComplex => VMError::ExceededMaxCycles,
        ValidationFail::IvmAdmission(info) => {
            debug!(
                info = ?info,
                "executor migrate entrypoint failed admission checks"
            );
            VMError::DecodeError
        }
        ValidationFail::InstructionFailed(err) => {
            debug!(
                err = ?err,
                "executor migrate entrypoint instruction failure"
            );
            VMError::DecodeError
        }
        ValidationFail::ContractRejected(rejection) => {
            debug!(
                ?rejection,
                "executor migrate entrypoint returned a declared contract rejection"
            );
            VMError::PermissionDenied
        }
        ValidationFail::QueryFailed(err) => {
            debug!(
                err = ?err,
                "executor migrate entrypoint query failure"
            );
            VMError::DecodeError
        }
        ValidationFail::InternalError(message) => {
            debug!(
                message = %message,
                "executor migrate entrypoint reported internal error"
            );
            VMError::DecodeError
        }
        ValidationFail::AxtReject(ctx) => {
            debug!(?ctx, "executor migrate entrypoint rejected AXT payload");
            VMError::PermissionDenied
        }
    }
}

fn dispatch_instruction_with_ivm(
    executor: &LoadedExecutor,
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: InstructionBox,
) -> Result<(), ValidationFail> {
    let curr_block = state_transaction.latest_block().map_or_else(
        || BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 0, 0),
        |b| b.header(),
    );

    let context = ExecutorContext {
        authority: authority.clone(),
        curr_block,
    };

    let payload = ValidatePayload {
        context,
        target: instruction.clone(),
    };
    let instruction_id = instruction.id();

    let gas_limit = state_transaction.executor_fuel_remaining;
    let heap_limit = state_transaction
        .world
        .parameters
        .get()
        .executor()
        .memory()
        .get();
    let report =
        run_executor_validation(executor, &payload, instruction_id, gas_limit, heap_limit)?;
    state_transaction.executor_fuel_remaining = state_transaction
        .executor_fuel_remaining
        .saturating_sub(report.gas_used);

    match report.verdict {
        Ok(()) => {
            if execute_multisig_custom_instruction_if_present(
                state_transaction,
                authority,
                &instruction,
            )? {
                return Ok(());
            }

            instruction
                .execute(authority, state_transaction)
                .map_err(|err| {
                    iroha_logger::debug!(
                        ?err,
                        %instruction_id,
                        authority = %authority,
                        "state application of executor-approved instruction failed"
                    );
                    ValidationFail::from(err)
                })
        }
        Err(e) => {
            iroha_logger::debug!(
                ?e,
                %instruction_id,
                authority = %authority,
                "executor validation rejected instruction"
            );
            Err(e)
        }
    }
}

fn execute_multisig_custom_instruction_if_present(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
) -> Result<bool, ValidationFail> {
    if instruction
        .as_any()
        .downcast_ref::<CustomInstruction>()
        .is_none()
    {
        return Ok(false);
    }

    let Ok(multisig) = MultisigInstructionBox::try_from(instruction) else {
        return Ok(false);
    };

    crate::smartcontracts::isi::multisig::execute_multisig_instruction(
        state_transaction,
        authority,
        multisig,
    )?;

    Ok(true)
}

fn extract_register_role(instruction: &InstructionBox) -> Option<Register<Role>> {
    let instr_any = instruction.as_any();
    if let Some(reg) = instr_any.downcast_ref::<Register<Role>>() {
        return Some(reg.clone());
    }
    if let Some(reg_box) = instr_any.downcast_ref::<RegisterBox>() {
        return match reg_box {
            RegisterBox::Role(reg) => Some(reg.clone()),
            _ => None,
        };
    }
    None
}

fn extract_unregister_role(instruction: &InstructionBox) -> Option<Unregister<Role>> {
    let instr_any = instruction.as_any();
    if let Some(unregister) = instr_any.downcast_ref::<Unregister<Role>>() {
        return Some(unregister.clone());
    }
    if let Some(unregister_box) = instr_any.downcast_ref::<UnregisterBox>() {
        return match unregister_box {
            UnregisterBox::Role(unregister) => Some(unregister.clone()),
            _ => None,
        };
    }
    None
}

fn extract_account_metadata_target(instruction: &InstructionBox) -> Option<AccountId> {
    instruction
        .as_any()
        .downcast_ref::<SetKeyValueBox>()
        .and_then(|set| match set {
            SetKeyValueBox::Account(set) => Some(set.object.clone()),
            _ => None,
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::SetKeyValue<iroha_data_model::account::Account>>()
                .map(|set| set.object.clone())
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<RemoveKeyValueBox>()
                .and_then(|rm| match rm {
                    RemoveKeyValueBox::Account(rm) => Some(rm.object.clone()),
                    _ => None,
                })
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<iroha_data_model::isi::RemoveKeyValue<iroha_data_model::account::Account>>()
                .map(|rm| rm.object.clone())
        })
}

fn extract_asset_definition_metadata_target(
    instruction: &InstructionBox,
) -> Option<AssetDefinitionId> {
    instruction
        .as_any()
        .downcast_ref::<SetKeyValueBox>()
        .and_then(|set| match set {
            SetKeyValueBox::AssetDefinition(set) => Some(set.object.clone()),
            _ => None,
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<
                    iroha_data_model::isi::SetKeyValue<
                        iroha_data_model::asset::AssetDefinition,
                    >,
                >()
                .map(|set| set.object.clone())
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<RemoveKeyValueBox>()
                .and_then(|remove| match remove {
                    RemoveKeyValueBox::AssetDefinition(remove) => Some(remove.object.clone()),
                    _ => None,
                })
        })
        .or_else(|| {
            instruction
                .as_any()
                .downcast_ref::<
                    iroha_data_model::isi::RemoveKeyValue<
                        iroha_data_model::asset::AssetDefinition,
                    >,
                >()
                .map(|remove| remove.object.clone())
        })
}

fn extract_mint_asset(instruction: &InstructionBox) -> Option<Mint<Quantity, Asset>> {
    let any = instruction.as_any();
    if let Some(mint) = any.downcast_ref::<Mint<Quantity, Asset>>() {
        return Some(mint.clone());
    }
    if let Some(mint) = any.downcast_ref::<MintBox>() {
        return match mint {
            MintBox::Asset(mint) => Some(mint.clone()),
            MintBox::TriggerRepetitions(_) => None,
        };
    }
    if !instruction_has_concrete_type::<Mint<Quantity, Asset>>(instruction) {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| Mint::<Quantity, Asset>::decode(&mut bytes.as_slice()).ok())
        .ok()
        .flatten()
}

fn extract_transfer_asset(
    instruction: &InstructionBox,
) -> Option<Transfer<Asset, Quantity, Account>> {
    let instr_any = instruction.as_any();
    if let Some(transfer) = instr_any.downcast_ref::<Transfer<Asset, Quantity, Account>>() {
        return Some(transfer.clone());
    }
    if let Some(transfer_box) = instr_any.downcast_ref::<TransferBox>() {
        return match transfer_box {
            TransferBox::Asset(transfer) => Some(transfer.clone()),
            _ => None,
        };
    }
    if !instruction_has_concrete_type::<Transfer<Asset, Quantity, Account>>(instruction) {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| {
        let mut slice = &bytes[..];
        Transfer::<Asset, Quantity, Account>::decode(&mut slice).ok()
    })
    .ok()
    .flatten()
}

fn extract_transfer_domain(
    instruction: &InstructionBox,
) -> Option<Transfer<Account, DomainId, Account>> {
    let instr_any = instruction.as_any();
    if let Some(transfer) = instr_any.downcast_ref::<Transfer<Account, DomainId, Account>>() {
        return Some(transfer.clone());
    }
    if let Some(transfer_box) = instr_any.downcast_ref::<TransferBox>() {
        return match transfer_box {
            TransferBox::Domain(transfer) => Some(transfer.clone()),
            _ => None,
        };
    }
    if !instruction_has_concrete_type::<Transfer<Account, DomainId, Account>>(instruction) {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| {
        let mut slice = &bytes[..];
        Transfer::<Account, DomainId, Account>::decode(&mut slice).ok()
    })
    .ok()
    .flatten()
}

fn extract_transfer_asset_definition(
    instruction: &InstructionBox,
) -> Option<Transfer<Account, AssetDefinitionId, Account>> {
    let instr_any = instruction.as_any();
    if let Some(transfer) =
        instr_any.downcast_ref::<Transfer<Account, AssetDefinitionId, Account>>()
    {
        return Some(transfer.clone());
    }
    if let Some(transfer_box) = instr_any.downcast_ref::<TransferBox>() {
        return match transfer_box {
            TransferBox::AssetDefinition(transfer) => Some(transfer.clone()),
            _ => None,
        };
    }
    if !instruction_has_concrete_type::<Transfer<Account, AssetDefinitionId, Account>>(instruction)
    {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| {
        let mut slice = &bytes[..];
        Transfer::<Account, AssetDefinitionId, Account>::decode(&mut slice).ok()
    })
    .ok()
    .flatten()
}

fn extract_transfer_nft(
    instruction: &InstructionBox,
) -> Option<Transfer<Account, iroha_data_model::NftId, Account>> {
    let instr_any = instruction.as_any();
    if let Some(transfer) =
        instr_any.downcast_ref::<Transfer<Account, iroha_data_model::NftId, Account>>()
    {
        return Some(transfer.clone());
    }
    if let Some(transfer_box) = instr_any.downcast_ref::<TransferBox>() {
        return match transfer_box {
            TransferBox::Nft(transfer) => Some(transfer.clone()),
            _ => None,
        };
    }
    if !instruction_has_concrete_type::<Transfer<Account, iroha_data_model::NftId, Account>>(
        instruction,
    ) {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| {
        let mut slice = &bytes[..];
        Transfer::<Account, iroha_data_model::NftId, Account>::decode(&mut slice).ok()
    })
    .ok()
    .flatten()
}

fn authority_has_permission(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    target: &Permission,
) -> Result<bool, ValidationFail> {
    let permissions = world
        .account_permissions_iter(authority)
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    if permissions
        .into_iter()
        .any(|permission| permission == target)
    {
        return Ok(true);
    }

    for role_id in world.account_roles_iter(authority) {
        if let Some(role) = world.roles().get(role_id)
            && role.permissions.contains(target)
        {
            return Ok(true);
        }
    }

    Ok(false)
}

fn authority_has_role(world: &impl WorldReadOnly, authority: &AccountId, role_id: &RoleId) -> bool {
    world
        .account_roles_iter(authority)
        .any(|assigned| assigned == role_id)
}

const INITIAL_GENESIS_ONLY_PERMISSION_NAMES: &[&str] = &[
    "CanManagePeers",
    "CanManageLaneRelayEmergency",
    "CanRegisterDomain",
    "CanManageRoles",
    "CanUpgradeExecutor",
    "CanRegisterSmartContractCode",
    "CanReadAllLedgerData",
    "CanReadRestrictedDataspace",
    "CanManageFxCorridors",
    "CanManageOfflineEscrow",
    "CanActivateKagemushaRecursiveReleaseV4",
    "CanManageOfflineDeviceAttestationPolicy",
];

fn initial_permission_is_genesis_only(permission: &Permission) -> bool {
    INITIAL_GENESIS_ONLY_PERMISSION_NAMES.contains(&permission.name().as_ref())
}

fn invalid_initial_permission_payload(
    permission: &Permission,
    error: impl core::fmt::Debug,
) -> ValidationFail {
    ValidationFail::NotPermitted(format!(
        "{permission:?}: Invalid permission payload ({error:?})"
    ))
}

fn initial_alias_scope_owned_by(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    scope: &executor_permission::account::AccountAliasPermissionScope,
) -> Result<bool, ValidationFail> {
    match scope {
        executor_permission::account::AccountAliasPermissionScope::Domain(domain) => {
            authority_owns_domain(&state_transaction.world, authority, domain)
        }
        executor_permission::account::AccountAliasPermissionScope::Dataspace(dataspace) => {
            let now_ms = state_transaction.block_unix_timestamp_ms();
            Ok(crate::sns::active_dataspace_owner_by_id(
                &state_transaction.world,
                state_transaction.world.dataspace_catalog(),
                *dataspace,
                now_ms,
            )
            .as_ref()
                == Some(authority))
        }
        executor_permission::account::AccountAliasPermissionScope::Alias(alias) => {
            Ok(state_transaction
                .world
                .account_aliases()
                .get(&alias.account_alias())
                .is_some_and(|owner| owner == authority))
        }
    }
}

fn initial_nft_transfer_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft_id: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    let owner = state_transaction
        .world
        .nft(nft_id)
        .map(|nft| nft.owned_by.clone())
        .map_err(|error| {
            ValidationFail::InstructionFailed(InstructionExecutionError::Find(error))
        })?;
    Ok(owner == *authority
        || authority_owns_domain(&state_transaction.world, authority, nft_id.domain())?)
}

fn initial_trigger_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger_id: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    use crate::smartcontracts::isi::triggers::set::SetReadOnly as _;
    state_transaction
        .world
        .triggers()
        .inspect_by_id(trigger_id, |action| action.authority() == authority)
        .ok_or_else(|| {
            ValidationFail::NotPermitted(format!(
                "permission references unknown trigger `{trigger_id}`"
            ))
        })
}

#[allow(clippy::too_many_lines)]
/// Return whether `authority` is a legitimate non-token root for delegating `permission`.
///
/// The root must already control the same effective capability at use time, or hold an
/// explicitly wider parent capability. Merely owning an adjacent component of a compound
/// permission scope is not a delegation root. Exact holders are handled separately by
/// [`initial_permission_delegation_allowed`].
fn initial_permission_capability_root_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> Result<Option<bool>, ValidationFail> {
    macro_rules! decode {
        ($permission_ty:path) => {
            <$permission_ty>::try_from(permission)
                .map_err(|error| invalid_initial_permission_payload(permission, error))?
        };
    }

    let result = match permission.name().as_ref() {
        "CanUnregisterDomain" => {
            let token = decode!(executor_permission::domain::CanUnregisterDomain);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanModifyDomainMetadata" => {
            let token = decode!(executor_permission::domain::CanModifyDomainMetadata);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanRegisterAccount" => {
            let token = decode!(executor_permission::account::CanRegisterAccount);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanUnregisterAccount" => {
            let token = decode!(executor_permission::account::CanUnregisterAccount);
            token.account == *authority
        }
        "CanModifyAccountMetadata" => {
            let token = decode!(executor_permission::account::CanModifyAccountMetadata);
            token.account == *authority
        }
        "CanReplaceAccountController" => {
            let token = decode!(executor_permission::account::CanReplaceAccountController);
            token.account == *authority
        }
        "CanReadAccountData" => {
            let token = decode!(executor_permission::query::CanReadAccountData);
            token.account == *authority
        }
        "CanResolveAccountAlias" => {
            let token = decode!(executor_permission::account::CanResolveAccountAlias);
            let delegation: Permission =
                executor_permission::account::CanDelegateAccountAliasResolution {
                    scope: token.scope.clone(),
                }
                .into();
            authority_has_permission(&state_transaction.world, authority, &delegation)?
                || initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanDelegateAccountAliasResolution" => {
            let token = decode!(executor_permission::account::CanDelegateAccountAliasResolution);
            initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanManageAccountAlias" => {
            let token = decode!(executor_permission::account::CanManageAccountAlias);
            initial_alias_scope_owned_by(state_transaction, authority, &token.scope)?
        }
        "CanUnregisterAssetDefinition" => {
            let token =
                decode!(executor_permission::asset_definition::CanUnregisterAssetDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanModifyAssetDefinitionMetadata" => {
            let token =
                decode!(executor_permission::asset_definition::CanModifyAssetDefinitionMetadata);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanMintAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanMintAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanBurnAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanBurnAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanTransferAssetWithDefinition" => {
            let token = decode!(executor_permission::asset::CanTransferAssetWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanModifyAssetMetadataWithDefinition" => {
            let token = decode!(executor_permission::asset::CanModifyAssetMetadataWithDefinition);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetTransferAvailability" => {
            let token = decode!(executor_permission::asset::CanSetAssetTransferAvailability);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetTransferDailyLimit" => {
            let token = decode!(executor_permission::asset::CanSetAssetTransferDailyLimit);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanSetAssetHoldingLimit" => {
            let token = decode!(executor_permission::asset::CanSetAssetHoldingLimit);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                &token.asset_definition,
            )?
        }
        "CanMintAsset" => {
            let token = decode!(executor_permission::asset::CanMintAsset);
            authority_owns_asset_definition(
                &state_transaction.world,
                authority,
                token.asset.definition(),
            )?
        }
        "CanBurnAsset" => {
            let token = decode!(executor_permission::asset::CanBurnAsset);
            token.asset.account() == authority
                || authority_owns_asset_definition(
                    &state_transaction.world,
                    authority,
                    token.asset.definition(),
                )?
        }
        "CanTransferAsset" => {
            let token = decode!(executor_permission::asset::CanTransferAsset);
            token.asset.account() == authority
        }
        "CanModifyAssetMetadata" => {
            let token = decode!(executor_permission::asset::CanModifyAssetMetadata);
            token.asset.account() == authority
                || authority_owns_asset_definition(
                    &state_transaction.world,
                    authority,
                    token.asset.definition(),
                )?
        }
        "CanRegisterNft" => {
            let token = decode!(executor_permission::nft::CanRegisterNft);
            authority_owns_domain(&state_transaction.world, authority, &token.domain)?
        }
        "CanUnregisterNft" => {
            let token = decode!(executor_permission::nft::CanUnregisterNft);
            authority_owns_domain(&state_transaction.world, authority, token.nft.domain())?
        }
        "CanTransferNft" => {
            let token = decode!(executor_permission::nft::CanTransferNft);
            initial_nft_transfer_authority(state_transaction, authority, &token.nft)?
        }
        "CanModifyNftMetadata" => {
            let token = decode!(executor_permission::nft::CanModifyNftMetadata);
            authority_owns_domain(&state_transaction.world, authority, token.nft.domain())?
        }
        "CanRegisterTrigger" => {
            let token = decode!(executor_permission::trigger::CanRegisterTrigger);
            token.authority == *authority
        }
        "CanUnregisterTrigger" => {
            let token = decode!(executor_permission::trigger::CanUnregisterTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanModifyTrigger" => {
            let token = decode!(executor_permission::trigger::CanModifyTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanExecuteTrigger" => {
            let token = decode!(executor_permission::trigger::CanExecuteTrigger);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanModifyTriggerMetadata" => {
            let token = decode!(executor_permission::trigger::CanModifyTriggerMetadata);
            initial_trigger_authority(state_transaction, authority, &token.trigger)?
        }
        "CanInvokeContractEntrypoint" => {
            let token = decode!(executor_permission::smart_contract::CanInvokeContractEntrypoint);
            if token.entrypoint.is_empty() || token.entrypoint.trim() != token.entrypoint {
                return Err(ValidationFail::NotPermitted(
                    "contract entrypoint permission must use a non-empty canonical selector"
                        .to_owned(),
                ));
            }
            let registrar: Permission =
                executor_permission::smart_contract::CanRegisterSmartContractCode.into();
            let _ = contract_runtime_context;
            authority_has_permission(&state_transaction.world, authority, &registrar)?
        }
        "CanExecuteSettlement" => {
            let token = decode!(executor_permission::settlement::CanExecuteSettlement);
            token.debited_asset.account() == authority
        }
        "CanSetFxCorridorPolicy" | "CanSettleFxCorridor" => {
            if permission.name() == "CanSetFxCorridorPolicy" {
                let _ = decode!(executor_permission::settlement::CanSetFxCorridorPolicy);
            } else {
                let _ = decode!(executor_permission::settlement::CanSettleFxCorridor);
            }
            let manager: Permission = executor_permission::settlement::CanManageFxCorridors.into();
            authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanPublishSpaceDirectoryManifest" => {
            let _ = decode!(executor_permission::nexus::CanPublishSpaceDirectoryManifest);
            false
        }
        "CanPublishSpaceDirectoryManifestForUaid" => {
            let token =
                decode!(executor_permission::nexus::CanPublishSpaceDirectoryManifestForUaid);
            let wide: Permission = executor_permission::nexus::CanPublishSpaceDirectoryManifest {
                dataspace: token.dataspace,
            }
            .into();
            authority_has_permission(&state_transaction.world, authority, &wide)?
        }
        "CanPublishSpaceDirectoryManifestForAccountDomain" => {
            let token = decode!(
                executor_permission::nexus::CanPublishSpaceDirectoryManifestForAccountDomain
            );
            let wide: Permission = executor_permission::nexus::CanPublishSpaceDirectoryManifest {
                dataspace: token.dataspace,
            }
            .into();
            authority_has_permission(&state_transaction.world, authority, &wide)?
        }
        "CanManageFeeSponsorProgram" => {
            let token = decode!(executor_permission::nexus::CanManageFeeSponsorProgram);
            token.sponsor == *authority
        }
        "CanEnrollFeeSponsorProgram" => {
            let token = decode!(executor_permission::nexus::CanEnrollFeeSponsorProgram);
            let manager: Permission = executor_permission::nexus::CanManageFeeSponsorProgram {
                sponsor: token.program_id.sponsor.clone(),
            }
            .into();
            token.program_id.sponsor == *authority
                || authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanWithdrawFeeSponsorProgram" => {
            let token = decode!(executor_permission::nexus::CanWithdrawFeeSponsorProgram);
            let manager: Permission = executor_permission::nexus::CanManageFeeSponsorProgram {
                sponsor: token.program_id.sponsor.clone(),
            }
            .into();
            token.program_id.sponsor == *authority
                || authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        "CanProposeSccpRouteGovernance" => {
            let _ = decode!(executor_permission::sccp::CanProposeSccpRouteGovernance);
            let manager: Permission = executor_permission::sccp::CanManageSccpGovernance.into();
            authority_has_permission(&state_transaction.world, authority, &manager)?
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

fn initial_permission_delegation_allowed(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: &Permission,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> Result<bool, ValidationFail> {
    if initial_permission_is_genesis_only(permission) {
        return Ok(false);
    }
    // Resolve and validate known payloads before consulting stored state. Otherwise a malformed
    // built-in token already present in state could be copied without ever decoding its scope.
    let capability_root = initial_permission_capability_root_authority(
        state_transaction,
        authority,
        permission,
        contract_runtime_context,
    )?;
    if permission.name() != "CanReadAccountData"
        && authority_has_permission(&state_transaction.world, authority, permission)?
    {
        return Ok(true);
    }
    Ok(capability_root.unwrap_or(false))
}

fn validate_initial_account_permission_destination(
    _state_transaction: &StateTransaction<'_, '_>,
    _permission: &Permission,
    _destination: &AccountId,
    _is_genesis: bool,
    _is_revoke: bool,
) -> Result<(), ValidationFail> {
    Ok(())
}

fn validate_initial_permission_or_role_mutation(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
    is_genesis: bool,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
) -> Result<(), ValidationFail> {
    let mutation = extract_permission_or_role_mutation(instruction);
    let Some(mutation) = mutation else {
        return Ok(());
    };

    match mutation {
        PermissionOrRoleMutation::AccountPermission {
            permission,
            destination,
            is_revoke,
        } => {
            validate_initial_account_permission_destination(
                state_transaction,
                permission,
                destination,
                is_genesis,
                is_revoke,
            )?;
            if is_genesis
                || initial_permission_delegation_allowed(
                    state_transaction,
                    authority,
                    permission,
                    contract_runtime_context,
                )?
            {
                return Ok(());
            }
            Err(ValidationFail::NotPermitted(format!(
                "authority cannot grant or revoke permission `{}`",
                permission.name()
            )))
        }
        PermissionOrRoleMutation::AccountRole { role: role_id } => {
            if is_genesis {
                return Ok(());
            }
            if !authority_has_role(&state_transaction.world, authority, role_id) {
                return Err(ValidationFail::NotPermitted(
                    "authority cannot grant or revoke a role it does not hold".to_owned(),
                ));
            }
            let role = state_transaction
                .world
                .roles()
                .get(role_id)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted("cannot delegate an unknown role".to_owned())
                })?;
            for permission in role.permissions() {
                let normalized =
                    normalize_role_permission_for_initial_executor(state_transaction, permission)?;
                if !initial_permission_delegation_allowed(
                    state_transaction,
                    authority,
                    &normalized,
                    contract_runtime_context,
                )? {
                    return Err(ValidationFail::NotPermitted(format!(
                        "authority cannot grant or revoke role `{role_id}` because it cannot delegate contained permission `{}`",
                        normalized.name()
                    )));
                }
            }
            Ok(())
        }
        PermissionOrRoleMutation::RolePermission { permission, role } => {
            let normalized =
                normalize_role_permission_for_initial_executor(state_transaction, permission)?;
            if is_genesis {
                return Ok(());
            }
            if !authority_has_role(&state_transaction.world, authority, role) {
                return Err(ValidationFail::NotPermitted(
                    "authority cannot modify a role it does not hold".to_owned(),
                ));
            }
            if !initial_permission_delegation_allowed(
                state_transaction,
                authority,
                &normalized,
                contract_runtime_context,
            )? {
                return Err(ValidationFail::NotPermitted(format!(
                    "authority cannot grant or revoke role permission `{}`",
                    normalized.name()
                )));
            }
            Ok(())
        }
    }
}

fn initial_authority_has_exact_permission(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    permission: Permission,
) -> Result<bool, ValidationFail> {
    authority_has_permission(&state_transaction.world, authority, &permission)
}

fn can_unregister_domain_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::domain::CanUnregisterDomain {
            domain: domain.clone(),
        }
        .into(),
    )
}

fn can_modify_domain_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::domain::CanModifyDomainMetadata {
            domain: domain.clone(),
        }
        .into(),
    )
}

fn can_unregister_account_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    account: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::account::CanUnregisterAccount {
            account: account.clone(),
        }
        .into(),
    )
}

fn can_replace_account_controller_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    account: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::account::CanReplaceAccountController {
            account: account.clone(),
        }
        .into(),
    )
}

fn initial_accounts_share_active_lineage(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    target: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == target {
        return Ok(true);
    }
    let now_ms = state_transaction.block_unix_timestamp_ms();
    let Some(authority) = crate::sns::resolve_active_account_id_rekey_lineage(
        &state_transaction.world,
        state_transaction.world.dataspace_catalog(),
        authority,
        now_ms,
    ) else {
        return Ok(false);
    };
    let Some(target) = crate::sns::resolve_active_account_id_rekey_lineage(
        &state_transaction.world,
        state_transaction.world.dataspace_catalog(),
        target,
        now_ms,
    ) else {
        return Ok(false);
    };
    Ok(authority == target)
}

fn can_unregister_asset_definition_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset_definition: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(&state_transaction.world, authority, asset_definition)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::asset_definition::CanUnregisterAssetDefinition {
            asset_definition: asset_definition.clone(),
        }
        .into(),
    )
}

fn can_register_nft_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, domain)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::nft::CanRegisterNft {
            domain: domain.clone(),
        }
        .into(),
    )
}

fn can_unregister_nft_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, nft.domain())? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::nft::CanUnregisterNft { nft: nft.clone() }.into(),
    )
}

fn can_modify_nft_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    nft: &iroha_data_model::nft::NftId,
) -> Result<bool, ValidationFail> {
    if authority_owns_domain(&state_transaction.world, authority, nft.domain())? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::nft::CanModifyNftMetadata { nft: nft.clone() }.into(),
    )
}

fn can_modify_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::trigger::CanModifyTrigger {
            trigger: trigger.clone(),
        }
        .into(),
    )
}

fn can_unregister_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::trigger::CanUnregisterTrigger {
            trigger: trigger.clone(),
        }
        .into(),
    )
}

fn can_execute_trigger_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::trigger::CanExecuteTrigger {
            trigger: trigger.clone(),
        }
        .into(),
    )
}

fn can_modify_trigger_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    trigger: &iroha_data_model::trigger::TriggerId,
) -> Result<bool, ValidationFail> {
    if initial_trigger_authority(state_transaction, authority, trigger)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::trigger::CanModifyTriggerMetadata {
            trigger: trigger.clone(),
        }
        .into(),
    )
}

fn can_burn_asset_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset: &AssetId,
) -> Result<bool, ValidationFail> {
    if asset.account() == authority
        || authority_owns_asset_definition(&state_transaction.world, authority, asset.definition())?
    {
        return Ok(true);
    }
    let exact: Permission = executor_permission::asset::CanBurnAsset {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(&state_transaction.world, authority, &exact)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::asset::CanBurnAssetWithDefinition {
            asset_definition: asset.definition().clone(),
        }
        .into(),
    )
}

fn can_modify_asset_metadata_initial(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    asset: &AssetId,
) -> Result<bool, ValidationFail> {
    if asset.account() == authority
        || authority_owns_asset_definition(&state_transaction.world, authority, asset.definition())?
    {
        return Ok(true);
    }
    let exact: Permission = executor_permission::asset::CanModifyAssetMetadata {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(&state_transaction.world, authority, &exact)? {
        return Ok(true);
    }
    initial_authority_has_exact_permission(
        state_transaction,
        authority,
        executor_permission::asset::CanModifyAssetMetadataWithDefinition {
            asset_definition: asset.definition().clone(),
        }
        .into(),
    )
}

fn initial_native_instruction_is_explicitly_admitted(instruction: &InstructionBox) -> bool {
    use iroha_data_model::isi::{BurnBox, MintBox, RegisterBox, UnregisterBox};
    let any = instruction.as_any();
    macro_rules! is_any {
        ($($ty:ty),+ $(,)?) => {
            false $(|| any.downcast_ref::<$ty>().is_some())+
        };
    }

    // Standard ISIs are authorized by the native parity gates above.
    if is_any!(
        iroha_data_model::isi::SetParameter,
        iroha_data_model::isi::Log,
        iroha_data_model::isi::ExecuteTrigger,
        BurnBox,
        GrantBox,
        MintBox,
        RegisterBox,
        RemoveKeyValueBox,
        RevokeBox,
        SetKeyValueBox,
        TransferBox,
        UnregisterBox,
        iroha_data_model::isi::Upgrade,
        iroha_data_model::isi::register::RegisterPeerWithPop,
    ) {
        return true;
    }

    // CBDC account control, native multisig/consensus-key rotation, and alias lifecycle.
    if is_any!(
        iroha_data_model::isi::AddSignatory,
        iroha_data_model::isi::RemoveSignatory,
        iroha_data_model::isi::SetAccountQuorum,
        iroha_data_model::isi::ReplaceAccountController,
        iroha_data_model::isi::SetAccountRecoveryPolicy,
        iroha_data_model::isi::ClearAccountRecoveryPolicy,
        iroha_data_model::isi::ProposeAccountRecovery,
        iroha_data_model::isi::ApproveAccountRecovery,
        iroha_data_model::isi::CancelAccountRecovery,
        iroha_data_model::isi::FinalizeAccountRecovery,
        iroha_data_model::isi::alias_setup::EnsureAlias,
        iroha_data_model::isi::alias_setup::RenewAliasLease,
        iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew,
        iroha_data_model::isi::alias_setup::RebindAccountAlias,
        iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias,
        iroha_data_model::isi::consensus_keys::RegisterConsensusKey,
        iroha_data_model::isi::consensus_keys::RotateConsensusKey,
        iroha_data_model::isi::consensus_keys::DisableConsensusKey,
    ) {
        return true;
    }

    // Asset controls and CBDC policy records have Core owner/scope checks.
    if is_any!(
        iroha_data_model::isi::SetAssetKeyValue,
        iroha_data_model::isi::RemoveAssetKeyValue,
        iroha_data_model::isi::SetAssetTransferAvailability,
        iroha_data_model::isi::SetAssetTransferControl,
        iroha_data_model::isi::SetAssetHoldingLimit,
        iroha_data_model::isi::SetAssetTransferBlacklist,
        iroha_data_model::isi::asset_alias::SetAssetDefinitionAlias,
        iroha_data_model::isi::asset_alias::SetAssetDefinitionBalancePolicy,
        iroha_data_model::isi::nexus::CreateFeeSponsorProgram,
        iroha_data_model::isi::nexus::StageFeeSponsorProgramRevision,
        iroha_data_model::isi::nexus::ActivateFeeSponsorProgramRevision,
        iroha_data_model::isi::nexus::PauseFeeSponsorProgram,
        iroha_data_model::isi::nexus::BeginCloseFeeSponsorProgram,
        iroha_data_model::isi::nexus::CloseFeeSponsorProgram,
        iroha_data_model::isi::nexus::EnrollFeeSponsorBeneficiary,
        iroha_data_model::isi::nexus::UnenrollFeeSponsorBeneficiary,
        iroha_data_model::isi::nexus::FundFeeSponsorProgram,
        iroha_data_model::isi::nexus::WithdrawFeeSponsorProgram,
    ) {
        return true;
    }

    // Smart-contract deployment and instance lifecycle enforce immutable subject,
    // code, nonce, and deployment permissions inside Core.
    if is_any!(
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode,
        iroha_data_model::isi::smart_contract_code::DeactivateContractInstance,
        iroha_data_model::isi::smart_contract_code::ActivateContractInstance,
        iroha_data_model::isi::smart_contract_code::CommitContractDeployment,
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes,
        iroha_data_model::isi::smart_contract_code::UploadSmartContractCodeChunk,
        iroha_data_model::isi::smart_contract_code::FinalizeSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload,
        iroha_data_model::isi::smart_contract_code::RemoveSmartContractBytes,
        iroha_data_model::isi::contract_alias::SetContractAlias,
    ) {
        return true;
    }

    // Offline/Kagemusha execution is guarded by the native escrow, activation,
    // release, and device-attestation policy checks in Core.
    if is_any!(
        iroha_data_model::isi::offline::TopUpKagemushaRecursiveV4,
        iroha_data_model::isi::offline::RedeemKagemushaRecursiveV4,
        iroha_data_model::isi::offline::ActivateKagemushaRecursiveReleaseV4,
        iroha_data_model::isi::offline::RegisterOfflineDeviceAttestation,
        iroha_data_model::isi::offline::SetOfflineDeviceAttestationPolicy,
    ) {
        return true;
    }

    // Cross-border settlement and relays either require an exact governance
    // permission or consume a cryptographically verified, replay-protected proof.
    if is_any!(
        iroha_data_model::isi::settlement::SettlementInstructionBox,
        iroha_data_model::isi::bridge::SubmitBridgeProof,
        iroha_data_model::isi::bridge::RecordBridgeReceipt,
        iroha_data_model::isi::bridge::ApplySccpRouteGovernance,
        iroha_data_model::isi::bridge::RecordSccpMessage,
        iroha_data_model::isi::governance::ProposeSccpRouteGovernance,
        iroha_data_model::isi::governance::ProposeValidationFeePayoutLifecycle,
        iroha_data_model::isi::governance::ProposeValidationFeePolicy,
        iroha_data_model::isi::governance::ApproveGovernanceProposal,
        iroha_data_model::isi::governance::CastParliamentBallot,
        iroha_data_model::isi::governance::CastPlainBallot,
        iroha_data_model::isi::governance::FinalizeReferendum,
        iroha_data_model::isi::governance::EnactReferendum,
        iroha_data_model::isi::nexus::RegisterVerifiedLaneRelay,
        iroha_data_model::isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
        iroha_data_model::isi::nexus::SetLaneRelayEmergencyValidators,
    ) {
        return true;
    }

    // Retail identifier policies and claims are bound to their signed policy and
    // RAM-LFE proof state by Core.
    if is_any!(
        iroha_data_model::isi::identifier::RegisterIdentifierPolicy,
        iroha_data_model::isi::identifier::ActivateIdentifierPolicy,
        iroha_data_model::isi::identifier::ClaimIdentifier,
        iroha_data_model::isi::identifier::RevokeIdentifier,
        iroha_data_model::isi::ram_lfe::RegisterRamLfeProgramPolicy,
        iroha_data_model::isi::ram_lfe::ActivateRamLfeProgramPolicy,
        iroha_data_model::isi::ram_lfe::DeactivateRamLfeProgramPolicy,
    ) {
        return true;
    }

    // Public-validator mutations have the explicit CanManagePeers gate above.
    if is_any!(
        iroha_data_model::isi::staking::RegisterPublicLaneValidator,
        iroha_data_model::isi::staking::ActivatePublicLaneValidator,
        iroha_data_model::isi::staking::ExitPublicLaneValidator,
    ) {
        return true;
    }

    // The Initial executor is a deliberately narrow CBDC bootstrap profile.
    // Proof-bound social, endorsement, ZK, and Musubi operations are not part of
    // the PK release surface and remain closed until an installed executor
    // explicitly admits them.
    false
}

fn initial_genesis_instruction_is_explicitly_admitted(instruction: &InstructionBox) -> bool {
    let any = instruction.as_any();
    macro_rules! is_any {
        ($($ty:ty),+ $(,)?) => {
            false $(|| any.downcast_ref::<$ty>().is_some())+
        };
    }

    // Genesis has a small, explicit bootstrap-only surface in addition to the
    // ordinary Initial-executor surface. Never treat "genesis" as permission to
    // execute an otherwise unclassified native instruction: several instruction
    // families consult process-local policy and would make the signed bootstrap
    // state depend on the node which happened to execute it.
    is_any!(
        iroha_data_model::isi::verifying_keys::RegisterVerifyingKey,
        iroha_data_model::isi::verifying_keys::UpdateVerifyingKey,
        iroha_data_model::isi::governance::RegisterCitizen,
        iroha_data_model::isi::soradns::PublishDirectory,
        iroha_data_model::isi::soradns::RevokeResolver,
        iroha_data_model::isi::soradns::UnrevokeResolver,
        iroha_data_model::isi::soradns::AddReleaseSigner,
        iroha_data_model::isi::soradns::RemoveReleaseSigner,
        iroha_data_model::isi::soradns::SetDirectoryRotationPolicy,
        iroha_data_model::isi::content::PublishContentBundle,
        iroha_data_model::isi::content::RetireContentBundle,
        iroha_data_model::isi::zk::RegisterZkAsset,
        iroha_data_model::isi::zk::ScheduleConfidentialPolicyTransition,
        iroha_data_model::isi::zk::CancelConfidentialPolicyTransition,
        iroha_data_model::isi::staking::SlashPublicLaneValidator,
        iroha_data_model::isi::staking::CancelConsensusEvidencePenalty,
        iroha_data_model::isi::staking::RecordPublicLaneRewards,
    )
}

#[allow(clippy::too_many_lines)]
fn validate_initial_native_instruction_authority(
    state_transaction: &StateTransaction<'_, '_>,
    authority: &AccountId,
    instruction: &InstructionBox,
    is_genesis: bool,
) -> Result<(), ValidationFail> {
    use iroha_data_model::isi::{BurnBox, MintBox, RegisterBox, UnregisterBox};
    let any = instruction.as_any();
    let deny = |message: &'static str| Err(ValidationFail::NotPermitted(message.to_owned()));

    // Direct multisig mutations are accepted only from the account being changed
    // (including its active rekey lineage), or from an exact controller delegate.
    // The transaction layer still applies the native multisig proposal/quorum flow
    // before the instruction reaches this gate.
    let direct_multisig_target = any
        .downcast_ref::<iroha_data_model::isi::AddSignatory>()
        .map(|instruction| &instruction.account)
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::RemoveSignatory>()
                .map(|instruction| &instruction.account)
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::SetAccountQuorum>()
                .map(|instruction| &instruction.account)
        });
    if let Some(target) = direct_multisig_target
        && !is_genesis
        && !initial_accounts_share_active_lineage(state_transaction, authority, target)?
        && !can_replace_account_controller_initial(state_transaction, authority, target)?
    {
        return deny("authority cannot mutate another account's multisig controller");
    }

    if let Some(set_parameter) = any.downcast_ref::<iroha_data_model::isi::SetParameter>() {
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if iroha_data_model::validation_fee::is_reserved_validation_fee_parameter_id(
                    parameter.id()
                )
        ) {
            return deny(
                "validation-fee governance parameters can only be changed by an enacted SORA Parliament proposal",
            );
        }
        if matches!(
            set_parameter.inner(),
            iroha_data_model::parameter::Parameter::Custom(parameter)
                if parameter.id().name().as_ref() == "sccp_registry_v1"
        ) {
            return deny(
                "the reserved SCCP registry cannot be changed through SetParameter; use route governance",
            );
        }
        if is_genesis
            || initial_authority_has_exact_permission(
                state_transaction,
                authority,
                executor_permission::parameter::CanSetParameters.into(),
            )?
        {
            return Ok(());
        }
        return deny("Can't set network parameters without CanSetParameters");
    }

    if any
        .downcast_ref::<iroha_data_model::isi::Upgrade>()
        .is_some()
    {
        if is_genesis
            || initial_authority_has_exact_permission(
                state_transaction,
                authority,
                executor_permission::executor::CanUpgradeExecutor.into(),
            )?
        {
            return Ok(());
        }
        return deny("Can't upgrade executor without CanUpgradeExecutor");
    }

    // The default executor does not admit these authority-free administrative
    // instructions. Genesis may seed their state, but post-genesis callers must use
    // the corresponding governed lifecycle instead of falling through Core Execute.
    let default_denied_administrative_instruction =
        initial_genesis_instruction_is_explicitly_admitted(instruction);
    if !is_genesis && default_denied_administrative_instruction {
        return deny("administrative instruction requires an explicit governed lifecycle");
    }

    let mutates_public_validator_lifecycle = any
        .downcast_ref::<iroha_data_model::isi::staking::RegisterPublicLaneValidator>()
        .is_some()
        || any
            .downcast_ref::<iroha_data_model::isi::staking::ActivatePublicLaneValidator>()
            .is_some()
        || any
            .downcast_ref::<iroha_data_model::isi::staking::ExitPublicLaneValidator>()
            .is_some();
    if mutates_public_validator_lifecycle
        && !is_genesis
        && !initial_authority_has_exact_permission(
            state_transaction,
            authority,
            executor_permission::peer::CanManagePeers.into(),
        )?
    {
        return deny("public validator lifecycle requires CanManagePeers");
    }

    if any
        .downcast_ref::<iroha_data_model::isi::register::RegisterPeerWithPop>()
        .is_some()
        && !is_genesis
        && !initial_authority_has_exact_permission(
            state_transaction,
            authority,
            executor_permission::peer::CanManagePeers.into(),
        )?
    {
        return deny("peer registration requires CanManagePeers");
    }

    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        if matches!(register, RegisterBox::Domain(_)) && !is_genesis {
            return deny("raw domain registration is reserved for genesis; use EnsureAlias");
        }
        let allowed = match register {
            RegisterBox::Peer(_) => {
                is_genesis
                    || initial_authority_has_exact_permission(
                        state_transaction,
                        authority,
                        executor_permission::peer::CanManagePeers.into(),
                    )?
            }
            RegisterBox::Domain(_) => true,
            RegisterBox::Nft(register) => can_register_nft_initial(
                state_transaction,
                authority,
                register.object().id().domain(),
            )?,
            RegisterBox::Account(_)
            | RegisterBox::AssetDefinition(_)
            | RegisterBox::Role(_)
            | RegisterBox::Trigger(_) => true,
        };
        if !allowed {
            return deny("authority cannot register this resource");
        }
    }

    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        let allowed = match unregister {
            UnregisterBox::Peer(_) => {
                is_genesis
                    || initial_authority_has_exact_permission(
                        state_transaction,
                        authority,
                        executor_permission::peer::CanManagePeers.into(),
                    )?
            }
            UnregisterBox::Domain(unregister) => {
                is_genesis
                    || can_unregister_domain_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Account(unregister) => {
                is_genesis
                    || can_unregister_account_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::AssetDefinition(unregister) => {
                is_genesis
                    || can_unregister_asset_definition_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Nft(unregister) => {
                is_genesis
                    || can_unregister_nft_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Trigger(unregister) => {
                is_genesis
                    || can_unregister_trigger_initial(
                        state_transaction,
                        authority,
                        unregister.object(),
                    )?
            }
            UnregisterBox::Role(_) => true,
        };
        if !allowed {
            return deny("authority cannot remove this resource");
        }
    }

    if let Some(mint) = any.downcast_ref::<MintBox>()
        && let MintBox::TriggerRepetitions(mint) = mint
        && !is_genesis
        && !can_modify_trigger_initial(state_transaction, authority, mint.destination())?
    {
        return deny("authority cannot modify trigger repetitions");
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        let allowed = match burn {
            BurnBox::Asset(burn) => {
                is_genesis
                    || can_burn_asset_initial(state_transaction, authority, burn.destination())?
            }
            BurnBox::TriggerRepetitions(burn) => {
                is_genesis
                    || can_modify_trigger_initial(state_transaction, authority, burn.destination())?
            }
        };
        if !allowed {
            return deny("authority cannot burn this resource");
        }
    }

    if let Some(execute) = any.downcast_ref::<iroha_data_model::isi::ExecuteTrigger>()
        && !is_genesis
        && !can_execute_trigger_initial(state_transaction, authority, execute.trigger())?
    {
        return deny("authority cannot execute this trigger");
    }

    if let Some(set) = any.downcast_ref::<SetKeyValueBox>() {
        let allowed = match set {
            SetKeyValueBox::Domain(set) => {
                is_genesis
                    || can_modify_domain_metadata_initial(
                        state_transaction,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::Account(set) => {
                if crate::smartcontracts::isi::multisig::is_reserved_multisig_metadata_key(
                    set.key(),
                ) {
                    return deny("native multisig metadata keys cannot be changed directly");
                }
                is_genesis
                    || can_modify_account_metadata(
                        &state_transaction.world,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::AssetDefinition(set) => {
                is_genesis
                    || can_modify_asset_definition_metadata(
                        &state_transaction.world,
                        authority,
                        set.object(),
                    )?
            }
            SetKeyValueBox::Nft(set) => {
                is_genesis
                    || can_modify_nft_metadata_initial(state_transaction, authority, set.object())?
            }
            SetKeyValueBox::Trigger(set) => {
                is_genesis
                    || can_modify_trigger_metadata_initial(
                        state_transaction,
                        authority,
                        set.object(),
                    )?
            }
        };
        if !allowed {
            return deny("authority cannot modify this metadata");
        }
    }

    if let Some(remove) = any.downcast_ref::<RemoveKeyValueBox>() {
        let allowed = match remove {
            RemoveKeyValueBox::Domain(remove) => {
                is_genesis
                    || can_modify_domain_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Account(remove) => {
                if crate::smartcontracts::isi::multisig::is_reserved_multisig_metadata_key(
                    remove.key(),
                ) {
                    return deny("native multisig metadata keys cannot be changed directly");
                }
                is_genesis
                    || can_modify_account_metadata(
                        &state_transaction.world,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::AssetDefinition(remove) => {
                is_genesis
                    || can_modify_asset_definition_metadata(
                        &state_transaction.world,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Nft(remove) => {
                is_genesis
                    || can_modify_nft_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
            RemoveKeyValueBox::Trigger(remove) => {
                is_genesis
                    || can_modify_trigger_metadata_initial(
                        state_transaction,
                        authority,
                        remove.object(),
                    )?
            }
        };
        if !allowed {
            return deny("authority cannot remove this metadata");
        }
    }

    if let Some(set) = any.downcast_ref::<iroha_data_model::isi::SetAssetKeyValue>()
        && !is_genesis
        && !can_modify_asset_metadata_initial(state_transaction, authority, set.asset())?
    {
        return deny("authority cannot modify this asset metadata");
    }
    if let Some(remove) = any.downcast_ref::<iroha_data_model::isi::RemoveAssetKeyValue>()
        && !is_genesis
        && !can_modify_asset_metadata_initial(state_transaction, authority, remove.asset())?
    {
        return deny("authority cannot remove this asset metadata");
    }

    let recovery_account = any
        .downcast_ref::<iroha_data_model::isi::ReplaceAccountController>()
        .map(|instruction| instruction.account())
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::SetAccountRecoveryPolicy>()
                .map(|instruction| instruction.account())
        })
        .or_else(|| {
            any.downcast_ref::<iroha_data_model::isi::ClearAccountRecoveryPolicy>()
                .map(|instruction| instruction.account())
        });
    if let Some(account) = recovery_account
        && !is_genesis
        && !can_replace_account_controller_initial(state_transaction, authority, account)?
    {
        return deny("authority cannot replace another account's controller or recovery policy");
    }

    if let Some(set_alias) =
        any.downcast_ref::<iroha_data_model::isi::asset_alias::SetAssetDefinitionAlias>()
        && !is_genesis
        && !authority_owns_asset_definition(
            &state_transaction.world,
            authority,
            &set_alias.asset_definition_id,
        )?
    {
        return deny("only the asset-definition owner may change its alias");
    }
    if let Some(set_policy) =
        any.downcast_ref::<iroha_data_model::isi::asset_alias::SetAssetDefinitionBalancePolicy>()
        && !is_genesis
        && !authority_owns_asset_definition(
            &state_transaction.world,
            authority,
            &set_policy.asset_definition_id,
        )?
    {
        return deny("only the asset-definition owner may change its balance policy");
    }

    if !initial_native_instruction_is_explicitly_admitted(instruction)
        && !(is_genesis && initial_genesis_instruction_is_explicitly_admitted(instruction))
    {
        return Err(ValidationFail::NotPermitted(format!(
            "Initial executor does not admit unclassified native instruction `{}`",
            instruction.id()
        )));
    }

    Ok(())
}

fn authority_owns_asset_definition(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_definition_id: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    world
        .asset_definition(asset_definition_id)
        .map(|definition| definition.owned_by() == authority)
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))
}

fn can_mint_asset(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_id: &AssetId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(world, authority, asset_id.definition())? {
        return Ok(true);
    }
    let by_definition: Permission = executor_permission::asset::CanMintAssetWithDefinition {
        asset_definition: asset_id.definition().clone(),
    }
    .into();
    if authority_has_permission(world, authority, &by_definition)? {
        return Ok(true);
    }
    let exact_asset: Permission = executor_permission::asset::CanMintAsset {
        asset: asset_id.clone(),
    }
    .into();
    authority_has_permission(world, authority, &exact_asset)
}

fn can_modify_asset_definition_metadata(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    asset_definition_id: &AssetDefinitionId,
) -> Result<bool, ValidationFail> {
    if authority_owns_asset_definition(world, authority, asset_definition_id)? {
        return Ok(true);
    }
    let required: Permission =
        executor_permission::asset_definition::CanModifyAssetDefinitionMetadata {
            asset_definition: asset_definition_id.clone(),
        }
        .into();
    authority_has_permission(world, authority, &required)
}

fn canonical_contract_selector(selector: &str) -> Result<&str, ValidationFail> {
    let selector = selector.trim();
    if selector.is_empty() {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint must not be empty".to_owned(),
        ));
    }
    Ok(selector)
}

fn validate_contract_entrypoint_authorization(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    selector: &str,
    permission: Option<String>,
    identity: &code::BoundContractIdentity,
) -> Result<ContractEntrypointAuthorizationSnapshot, ValidationFail> {
    let snapshot = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        selector.to_owned(),
        permission,
        identity,
    );
    snapshot.validate(world)?;
    Ok(snapshot)
}

pub(crate) fn enforce_contract_entrypoint_permission(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    context: &ContractCallExecutionContext,
) -> Result<(), ValidationFail> {
    let permission = context.entrypoint_permission();
    if permission.is_none() {
        return Ok(());
    }
    let contract_address = context.contract_address.as_ref().ok_or_else(|| {
        ValidationFail::NotPermitted(
            "permissioned contract entrypoint is missing its immutable contract address".to_owned(),
        )
    })?;
    enforce_named_contract_entrypoint_permission(
        world,
        authority,
        contract_address,
        context.entrypoint.as_deref().unwrap_or("main"),
        permission,
    )
}

/// Authorize a prepared deployed-contract selector and capture its immutable apply snapshot.
pub(crate) fn authorize_prepared_contract_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<ContractEntrypointAuthorizationSnapshot, ValidationFail> {
    let selector = canonical_contract_selector(selector)?;
    let (_, permission, _) = resolve_prepared_contract_entrypoint(contract, selector)?;
    validate_contract_entrypoint_authorization(world, authority, selector, permission, identity)
}

/// Authorize a prepared deployed-contract read-only selector and capture its immutable snapshot.
pub(crate) fn authorize_prepared_contract_view_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<ContractEntrypointAuthorizationSnapshot, ValidationFail> {
    let selector = canonical_contract_selector(selector)?;
    let (_, permission, _) = resolve_prepared_contract_view_entrypoint(contract, selector)?;
    validate_contract_entrypoint_authorization(world, authority, selector, permission, identity)
}

/// Authorize a prepared raw-IVM selector and capture its immutable apply snapshot.
pub(crate) fn authorize_prepared_raw_contract_selector(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract: &ivm::PreparedContract,
    selector: &str,
    identity: &code::BoundContractIdentity,
) -> Result<ContractEntrypointAuthorizationSnapshot, ValidationFail> {
    let selector = canonical_contract_selector(selector)?;
    let (_, permission, _) = resolve_prepared_raw_contract_entrypoint(contract, selector)?;
    validate_contract_entrypoint_authorization(world, authority, selector, permission, identity)
}

/// Enforce the compiler-verified permission attached to a named public entrypoint.
///
/// Overlay preparation, live overlay application, direct execution, triggers,
/// and nested calls all use this helper so none of those paths can drift into a
/// weaker authorization policy.
pub(crate) fn enforce_named_contract_entrypoint_permission(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    entrypoint: &str,
    permission_name: Option<&str>,
) -> Result<(), ValidationFail> {
    let Some(permission_name) = permission_name else {
        return Ok(());
    };
    const SCOPED_PERMISSION_NAME: &str = "CanInvokeContractEntrypoint";
    if permission_name.is_empty()
        || permission_name.trim() != permission_name
        || entrypoint.is_empty()
        || entrypoint.trim() != entrypoint
    {
        return Err(ValidationFail::NotPermitted(
            "contract entrypoint and permission must use non-empty canonical spellings".to_owned(),
        ));
    }

    let target: Permission = if permission_name == SCOPED_PERMISSION_NAME {
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: entrypoint.to_owned(),
        }
        .into()
    } else {
        // The artifact carries only a permission name for custom authorization
        // classes, so its one canonical token is that name with an empty
        // payload. Matching by name alone would let a differently scoped token
        // with the same name authorize this entrypoint.
        Permission::new(permission_name.to_owned(), Json::new(()))
    };
    if authority_has_permission(world, authority, &target)? {
        return Ok(());
    }

    if permission_name == SCOPED_PERMISSION_NAME {
        Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{entrypoint}` on `{contract_address}` requires an exact `{SCOPED_PERMISSION_NAME}` grant"
        )))
    } else {
        Err(ValidationFail::NotPermitted(format!(
            "contract entrypoint `{entrypoint}` requires permission `{permission_name}` with the canonical empty payload"
        )))
    }
}

fn enforce_transaction_contract_permission_before_proof_verification<R>(
    state: &R,
    authority: &AccountId,
    transaction: &SignedTransaction,
    ivm_cache: &mut IvmCache,
) -> Result<(), ValidationFail>
where
    R: StateReadOnly,
{
    match transaction.instructions() {
        // Batch calls are authorized immediately before each ordered invocation. A preceding
        // item may legitimately install or update the binding which a later call observes, so
        // validating every call against the pre-batch world would break atomic state visibility.
        Executable::Instructions(_) | Executable::Batch(_) => Ok(()),
        Executable::ContractCall(call) => {
            let identity = code::fetch_bound_contract_identity(state, &call.contract_address)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` not found in WSV",
                        call.contract_address
                    ))
                })?;
            ensure_contract_invocation_code_hash(call, identity.code_hash)?;
            let code_bytes = state
                .world()
                .contract_code()
                .get(&identity.code_hash)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract bytecode `{}` not found in WSV",
                        identity.code_hash
                    ))
                })?;
            let summary = if let Some(summary) = ivm_cache
                .cached_program_summary(identity.code_hash)
                .map_err(|error| ValidationFail::InternalError(error.to_string()))?
            {
                summary
            } else {
                ivm_cache
                    .summarize_program_with_hash(identity.code_hash, code_bytes.as_ref())
                    .map_err(|error| ValidationFail::InternalError(error.to_string()))?
            };
            if summary.prepared_contract().artifact() != code_bytes.as_slice() {
                return Err(ValidationFail::NotPermitted(format!(
                    "cached contract bytecode `{}` does not match live WSV",
                    identity.code_hash
                )));
            }
            authorize_prepared_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &call.entrypoint,
                &identity,
            )
            .map(drop)?;
            validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
            let manifest = state
                .world()
                .contract_manifests()
                .get(&identity.code_hash)
                .ok_or_else(|| {
                    ValidationFail::NotPermitted(format!(
                        "contract instance `{}` has no manifest",
                        identity.contract_address
                    ))
                })?;
            crate::smartcontracts::ivm::validate_manifest_hashes(
                manifest,
                summary.code_hash,
                summary.abi_hash,
            )
            .map_err(ValidationFail::IvmAdmission)
        }
        Executable::Ivm(bytecode) => {
            let admitted = ivm_cache
                .summarize_executable(bytecode.as_ref())
                .map_err(crate::smartcontracts::ivm::program_admission_error)?;
            let summary = match admitted {
                ExecutableProgramSummary::Generic(summary) => {
                    crate::smartcontracts::ivm::validate_generic_execution_context(
                        state.world(),
                        transaction.metadata(),
                        summary.code_hash,
                    )?;
                    validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
                    return Ok(());
                }
                ExecutableProgramSummary::Contract(summary) => summary,
            };
            let selector = requested_contract_entrypoint(transaction.metadata())?.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "self-describing raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                )
            })?;
            let identity = require_raw_contract_runtime_identity(
                state.world(),
                summary.code_hash,
                transaction.metadata(),
            )?;
            authorize_prepared_raw_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &selector,
                &identity,
            )?;
            validate_prepared_ivm_execution_policy(state, &summary.metadata)?;
            crate::pipeline::overlay::validate_contract_binding(state, transaction, &summary)
                .map_err(overlay_build_error_to_validation_fail)?;
            Ok(())
        }
        Executable::IvmProved(proved) => {
            let summary = ivm_cache
                .summarize_program(proved.bytecode.as_ref())
                .map_err(|error| ValidationFail::InternalError(error.to_string()))?;
            let selector = requested_contract_entrypoint(transaction.metadata())?.ok_or_else(|| {
                ValidationFail::NotPermitted(
                    "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                )
            })?;
            let identity = require_raw_contract_runtime_identity(
                state.world(),
                summary.code_hash,
                transaction.metadata(),
            )?;
            authorize_prepared_raw_contract_selector(
                state.world(),
                authority,
                summary.prepared_contract(),
                &selector,
                &identity,
            )?;
            validate_governed_ivm_proved_execution_policy(state, &summary.metadata)?;
            crate::pipeline::overlay::validate_contract_binding(state, transaction, &summary)
                .map_err(overlay_build_error_to_validation_fail)?;
            Ok(())
        }
    }
}

fn can_modify_account_metadata(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    account_id: &AccountId,
) -> Result<bool, ValidationFail> {
    if authority == account_id {
        return Ok(true);
    }

    let required: Permission = executor_permission::account::CanModifyAccountMetadata {
        account: account_id.clone(),
    }
    .into();
    authority_has_permission(world, authority, &required)
}

fn authority_owns_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    domain_id: &DomainId,
) -> Result<bool, ValidationFail> {
    let owner = world
        .domain(domain_id)
        .map(|domain| domain.owned_by().clone())
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    Ok(&owner == authority)
}

fn authority_owns_any_alias_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    subject: &AccountId,
    now_ms: u64,
) -> Result<bool, ValidationFail> {
    for alias in world.bound_account_aliases(subject) {
        if crate::sns::resolve_active_account_alias(
            world,
            world.dataspace_catalog(),
            &alias,
            now_ms,
        )
        .as_ref()
            != Some(subject)
        {
            continue;
        }
        let Some(domain_id) = alias.domain_id(world.dataspace_catalog()).map_err(|err| {
            ValidationFail::InstructionFailed(InstructionExecutionError::InvariantViolation(
                err.to_string().into(),
            ))
        })?
        else {
            continue;
        };
        if authority_owns_domain(world, authority, &domain_id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn can_transfer_domain(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, DomainId, Account>,
    now_ms: u64,
) -> Result<bool, ValidationFail> {
    if transfer.source() == authority {
        return Ok(true);
    }

    if authority_owns_any_alias_domain(world, authority, transfer.source(), now_ms)? {
        return Ok(true);
    }

    authority_owns_domain(world, authority, transfer.object())
}

fn can_transfer_asset_definition(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, AssetDefinitionId, Account>,
) -> Result<bool, ValidationFail> {
    if transfer.source() == authority {
        return Ok(true);
    }

    let owner = world
        .asset_definition(transfer.object())
        .map(|definition| definition.owned_by().clone())
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    Ok(&owner == authority)
}

fn can_transfer_nft(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    transfer: &Transfer<Account, iroha_data_model::NftId, Account>,
) -> Result<bool, ValidationFail> {
    if transfer.source() == authority {
        return Ok(true);
    }

    if authority_owns_domain(world, authority, transfer.object().domain())? {
        return Ok(true);
    }

    let required: Permission = executor_permission::nft::CanTransferNft {
        nft: transfer.object().clone(),
    }
    .into();
    authority_has_permission(world, authority, &required)
}

fn can_transfer_asset(
    world: &impl WorldReadOnly,
    authority: &AccountId,
    contract_runtime_context: Option<&ContractRuntimeExecutionContext>,
    transfer: &Transfer<Asset, Quantity, Account>,
) -> Result<bool, ValidationFail> {
    if let Some(context) = contract_runtime_context {
        let live_subject =
            code::bound_contract_subject_from_world(world, &context.contract_address);
        if context.contract_subject != *authority
            || context.contract_address.subject_id() != context.contract_subject
            || live_subject.as_ref() != Some(authority)
            || world.contract_subject_addresses().get(authority) != Some(&context.contract_address)
        {
            return Ok(false);
        }
    }

    if transfer.source().account() == authority {
        return Ok(true);
    }

    let asset = transfer.source().clone();
    let specific: Permission = executor_permission::asset::CanTransferAsset {
        asset: asset.clone(),
    }
    .into();
    if authority_has_permission(world, authority, &specific)? {
        return Ok(true);
    }

    let by_definition: Permission = executor_permission::asset::CanTransferAssetWithDefinition {
        asset_definition: asset.definition().clone(),
    }
    .into();
    authority_has_permission(world, authority, &by_definition)
}

fn normalize_role_permission_for_initial_executor(
    state_transaction: &StateTransaction<'_, '_>,
    permission: &Permission,
) -> Result<Permission, ValidationFail> {
    let known_permission = state_transaction
        .world
        .executor_data_model
        .get()
        .permissions()
        .iter()
        .any(|known| known.as_str() == permission.name())
        || is_builtin_initial_permission_name(permission.name());
    if !known_permission {
        return Err(ValidationFail::NotPermitted(format!(
            "{permission:?}: Unknown permission"
        )));
    }

    if permission.name() == "CanTransferAsset" {
        let normalized = executor_permission::asset::CanTransferAsset::try_from(permission)
            .map_err(|err| {
                ValidationFail::NotPermitted(format!(
                    "{permission:?}: Invalid permission payload ({err:?})"
                ))
            })?;
        return Ok(normalized.into());
    }

    Ok(permission.clone())
}

fn instruction_has_concrete_type<T: 'static>(instruction: &InstructionBox) -> bool {
    instruction.id() == core::any::type_name::<T>()
}

const INITIAL_EXECUTOR_PERMISSION_NAMES: &[&str] = &[
    "CanManagePeers",
    "CanManageLaneRelayEmergency",
    "CanRegisterDomain",
    "CanUnregisterDomain",
    "CanModifyDomainMetadata",
    "CanUnregisterAssetDefinition",
    "CanModifyAssetDefinitionMetadata",
    "CanRegisterAccount",
    "CanUnregisterAccount",
    "CanModifyAccountMetadata",
    "CanReplaceAccountController",
    "CanManageAccountAlias",
    "CanDelegateAccountAliasResolution",
    "CanResolveAccountAlias",
    "CanReadAllLedgerData",
    "CanReadAccountData",
    "CanReadRestrictedDataspace",
    "CanMintAssetWithDefinition",
    "CanBurnAssetWithDefinition",
    "CanTransferAssetWithDefinition",
    "CanMintAsset",
    "CanBurnAsset",
    "CanTransferAsset",
    "CanModifyAssetMetadataWithDefinition",
    "CanModifyAssetMetadata",
    "CanSetAssetTransferAvailability",
    "CanSetAssetTransferDailyLimit",
    "CanSetAssetHoldingLimit",
    "CanRegisterNft",
    "CanUnregisterNft",
    "CanTransferNft",
    "CanModifyNftMetadata",
    "CanRegisterTrigger",
    "CanUnregisterTrigger",
    "CanModifyTrigger",
    "CanExecuteTrigger",
    "CanModifyTriggerMetadata",
    "CanSetParameters",
    "CanManageVerifyingKeys",
    "CanManageSccpGovernance",
    "CanProposeSccpRouteGovernance",
    "CanManageOfflineEscrow",
    "CanActivateKagemushaRecursiveReleaseV4",
    "CanManageOfflineDeviceAttestationPolicy",
    "CanManageRoles",
    "CanUpgradeExecutor",
    "CanRegisterSmartContractCode",
    "CanInvokeContractEntrypoint",
    "CanExecuteSettlement",
    "CanManageFxCorridors",
    "CanSetFxCorridorPolicy",
    "CanSettleFxCorridor",
    "CanPublishSpaceDirectoryManifest",
    "CanPublishSpaceDirectoryManifestForUaid",
    "CanPublishSpaceDirectoryManifestForAccountDomain",
    "CanManageFeeSponsorProgram",
    "CanEnrollFeeSponsorProgram",
    "CanWithdrawFeeSponsorProgram",
    "CanProposeContractDeployment",
    "CanSubmitGovernanceBallot",
    "CanEnactGovernance",
    "CanManageParliament",
    "CanRecordCitizenService",
    "CanSlashGovernanceLock",
    "CanRestituteGovernanceLock",
    "CanRegisterSorafsPin",
    "CanApproveSorafsPin",
    "CanRetireSorafsPin",
    "CanBindSorafsAlias",
    "CanDeclareSorafsCapacity",
    "CanSubmitSorafsTelemetry",
    "CanFileSorafsCapacityDispute",
    "CanIssueSorafsReplicationOrder",
    "CanCompleteSorafsReplicationOrder",
    "CanSetSorafsPricing",
    "CanSetSorafsReservePolicy",
    "CanManageSorafsModeration",
    "CanManageSorafsPopRegistry",
    "CanOperateSorafsPopIssuer",
    "CanUpsertSorafsProviderCredit",
    "CanOperateSorafsRepair",
    "CanManageSorafsProofOutcomePolicy",
    "CanRecordSorafsProofOutcome",
    "CanManageSorafsReputationJournalPolicy",
    "CanRecordSorafsReputationJournal",
    "CanResolveSorafsCapacityDispute",
    "CanRegisterSorafsProviderOwner",
    "CanUnregisterSorafsProviderOwner",
    "CanSetMusubiShortAlias",
    "CanIngestSoranetPrivacy",
    "CanRegisterOracleFeed",
    "CanProposeOracleChange",
    "CanVoteOracleChangeStage",
    "CanRollbackOracleChange",
    "CanResolveOracleDispute",
    "CanManageTwitterBindings",
    "CanResolveEscrowDispute",
];

fn is_builtin_initial_permission_name(permission_name: &str) -> bool {
    INITIAL_EXECUTOR_PERMISSION_NAMES.contains(&permission_name)
}

/// Parse the WAT-like template used in integration tests to embed a sequence
/// of Norito-encoded ISIs into linear memory, then execute each instruction.
pub(crate) fn extract_register_asset_definition(
    instruction: &InstructionBox,
) -> Option<Register<AssetDefinition>> {
    let instr_any = instruction.as_any();
    if let Some(reg) = instr_any.downcast_ref::<Register<AssetDefinition>>() {
        return Some(reg.clone());
    }
    if let Some(reg_box) = instr_any.downcast_ref::<RegisterBox>() {
        return match reg_box {
            RegisterBox::AssetDefinition(reg) => Some(reg.clone()),
            _ => None,
        };
    }
    if !instruction_has_concrete_type::<Register<AssetDefinition>>(instruction) {
        return None;
    }
    let bytes = instruction.dyn_encode();
    std::panic::catch_unwind(|| {
        let mut slice = &bytes[..];
        Register::<AssetDefinition>::decode(&mut slice).ok()
    })
    .ok()
    .flatten()
}

pub(crate) fn ensure_asset_definition_registration_allowed(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    reg_asset_definition: &Register<AssetDefinition>,
) -> Result<(), ValidationFail> {
    let is_genesis_context = state_transaction._curr_block.is_genesis()
        && state_transaction.block_hashes.is_empty()
        && state_transaction
            .world
            .domain(&iroha_genesis::GENESIS_DOMAIN_ID)
            .is_ok();
    if is_genesis_context {
        return Ok(());
    }

    let Some(domain_id) = reg_asset_definition.object().id().try_domain() else {
        return Err(ValidationFail::NotPermitted(
            "domainless asset definitions may only be registered in genesis".to_owned(),
        ));
    };

    let domain_owner = state_transaction
        .world
        .domain(domain_id)
        .map(|domain| domain.owned_by().clone())
        .map_err(|err| ValidationFail::InstructionFailed(InstructionExecutionError::Find(err)))?;
    if &domain_owner == authority {
        return Ok(());
    }

    Err(ValidationFail::NotPermitted(
        "Can't register asset definition".to_owned(),
    ))
}

#[allow(dead_code)]
fn execute_wat_embedded_instructions(
    state_tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    wat_bytes: &[u8],
) -> Result<(), String> {
    let Ok(wat_str) = core::str::from_utf8(wat_bytes) else {
        return Err("contract is not valid UTF-8".to_owned());
    };

    // 1) Extract the memory data blob inside: (data (i32.const 0) "...")
    let needle = "(data (i32.const 0) \"";
    let start = wat_str
        .find(needle)
        .ok_or_else(|| "no memory data segment found".to_owned())?
        + needle.len();
    let rest = &wat_str[start..];
    let end = rest
        .find('\"')
        .ok_or_else(|| "unterminated data segment".to_owned())?;
    let hex_esc = &rest[..end];

    // Decode sequences like \ab into bytes
    let mut mem_blob: Vec<u8> = Vec::with_capacity(hex_esc.len() / 3 + 1);
    let chars: Vec<char> = hex_esc.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' {
            if i + 2 >= chars.len() {
                return Err("incomplete hex escape in data segment".to_owned());
            }
            let hi = chars[i + 1];
            let lo = chars[i + 2];
            let hex = [hi, lo].iter().collect::<String>();
            let byte = u8::from_str_radix(&hex, 16)
                .map_err(|_| "invalid hex escape in data segment".to_owned())?;
            mem_blob.push(byte);
            i += 3;
        } else {
            // Ignore formatting characters (e.g., whitespace) inside string
            i += 1;
        }
    }

    // 2) Extract all call sites: (call $exec_isi (i32.const <ptr>) (i32.const <len>))
    let mut cursor = wat_str;
    let mut slices: Vec<(usize, usize)> = Vec::new();
    let pat = "(call $exec_isi (i32.const ";
    while let Some(p) = cursor.find(pat) {
        let after = &cursor[p + pat.len()..];
        // parse ptr (decimal)
        let mut j = 0;
        while j < after.len() && after.as_bytes()[j].is_ascii_digit() {
            j += 1;
        }
        if j == 0 {
            return Err("missing ptr literal".to_owned());
        }
        let ptr: usize = after[..j].parse().map_err(|_| "bad ptr".to_owned())?;
        let after_ptr = &after[j..];
        // expect ) (i32.const
        let next_pat = ") (i32.const ";
        let np = after_ptr
            .find(next_pat)
            .ok_or_else(|| "bad call syntax".to_owned())?;
        let after_len = &after_ptr[np + next_pat.len()..];
        let mut k = 0;
        while k < after_len.len() && after_len.as_bytes()[k].is_ascii_digit() {
            k += 1;
        }
        if k == 0 {
            return Err("missing len literal".to_owned());
        }
        let len: usize = after_len[..k].parse().map_err(|_| "bad len".to_owned())?;
        slices.push((ptr, len));
        cursor = &after_len[k..];
    }

    if slices.is_empty() {
        return Err("no exec_isi calls found".to_owned());
    }

    // 3) Decode each instruction from the memory blob and execute it.
    for (ptr, len) in slices {
        let end = ptr
            .checked_add(len)
            .ok_or_else(|| "ptr overflow".to_owned())?;
        if end > mem_blob.len() {
            return Err("slice out of bounds".to_owned());
        }
        let mut slice = &mem_blob[ptr..end];
        let isi: DMInstructionBox = DMInstructionBox::decode(&mut slice)
            .map_err(|_| "failed to decode instruction".to_owned())?;
        state_tx
            .world
            .executor
            .clone()
            .execute_instruction(state_tx, authority, isi)
            .map_err(|e| format!("execution failed: {e}"))?;
    }

    Ok(())
}

/// [`Executor`] with cached [`IVM`] for execution.
#[derive(Debug, Clone)]
#[debug("LoadedExecutor {{ runtime: <IVM> }}")]
pub struct LoadedExecutor {
    runtime_pool: Arc<Mutex<ExecutorRuntimePool>>,
    /// Arc is needed so cloning of executor will be fast.
    /// See [`crate::tx::TransactionExecutor::validate_with_runtime_executor`].
    raw_executor: Arc<data_model_executor::Executor>,
}

// Stack sizing and the governed heap ceiling define distinct VM memory
// authorities. Keep a small bounded LRU so adversarial governance/gas
// variation cannot retain an unbounded number of complete memory images and
// Merkle baselines.
const EXECUTOR_RUNTIME_VARIANT_CAPACITY: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ExecutorRuntimeKey {
    stack_limit: u64,
    heap_limit: u64,
}

impl ExecutorRuntimeKey {
    fn for_limits(gas_limit: u64, heap_limit: u64) -> Self {
        // The exact gas limit is replenished on every checkout. Keying by it
        // would create distinct variants with identical memory layouts.
        Self {
            stack_limit: stack_limit_for_gas(gas_limit),
            heap_limit,
        }
    }
}

struct ExecutorRuntimeVariant {
    baseline: Arc<RuntimeTemplate>,
    available: Option<IVM>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ExecutorRuntimePoolStats {
    hits: u64,
    misses: u64,
    program_loads: u64,
    template_builds: u64,
    dirty_resets: u64,
    evictions: u64,
}

#[derive(Clone, Copy)]
enum ExecutorRuntimePoolEvent {
    Hit,
    Miss,
    ProgramLoad,
    TemplateBuild,
    DirtyReset,
    Eviction,
}

struct ExecutorRuntimePool {
    variants: BTreeMap<ExecutorRuntimeKey, ExecutorRuntimeVariant>,
    order: VecDeque<ExecutorRuntimeKey>,
    capacity: usize,
    #[cfg(test)]
    stats: ExecutorRuntimePoolStats,
}

impl ExecutorRuntimePool {
    fn new(
        key: ExecutorRuntimeKey,
        baseline: Arc<RuntimeTemplate>,
        vm: IVM,
        capacity: usize,
    ) -> Self {
        let capacity = capacity.max(1);
        let mut variants = BTreeMap::new();
        variants.insert(
            key,
            ExecutorRuntimeVariant {
                baseline,
                available: Some(vm),
            },
        );
        Self {
            variants,
            order: VecDeque::from([key]),
            capacity,
            #[cfg(test)]
            stats: ExecutorRuntimePoolStats {
                program_loads: 1,
                template_builds: 1,
                ..ExecutorRuntimePoolStats::default()
            },
        }
    }

    fn record(&mut self, event: ExecutorRuntimePoolEvent) {
        #[cfg(test)]
        match event {
            ExecutorRuntimePoolEvent::Hit => {
                self.stats.hits = self.stats.hits.saturating_add(1);
            }
            ExecutorRuntimePoolEvent::Miss => {
                self.stats.misses = self.stats.misses.saturating_add(1);
            }
            ExecutorRuntimePoolEvent::ProgramLoad => {
                self.stats.program_loads = self.stats.program_loads.saturating_add(1);
            }
            ExecutorRuntimePoolEvent::TemplateBuild => {
                self.stats.template_builds = self.stats.template_builds.saturating_add(1);
            }
            ExecutorRuntimePoolEvent::DirtyReset => {
                self.stats.dirty_resets = self.stats.dirty_resets.saturating_add(1);
            }
            ExecutorRuntimePoolEvent::Eviction => {
                self.stats.evictions = self.stats.evictions.saturating_add(1);
            }
        }
        #[cfg(not(test))]
        let _ = event;
    }

    fn touch(&mut self, key: ExecutorRuntimeKey) {
        if let Some(position) = self.order.iter().position(|candidate| *candidate == key) {
            self.order.remove(position);
        }
        self.order.push_back(key);
    }

    fn insert_variant(&mut self, key: ExecutorRuntimeKey, baseline: Arc<RuntimeTemplate>) {
        while self.variants.len() >= self.capacity {
            let Some(evicted) = self.order.pop_front() else {
                break;
            };
            if self.variants.remove(&evicted).is_some() {
                self.record(ExecutorRuntimePoolEvent::Eviction);
            }
        }
        self.variants.insert(
            key,
            ExecutorRuntimeVariant {
                baseline,
                available: None,
            },
        );
        self.touch(key);
    }
}

struct ExecutorRuntimeLease {
    pool: Arc<Mutex<ExecutorRuntimePool>>,
    key: ExecutorRuntimeKey,
    baseline: Arc<RuntimeTemplate>,
    vm: Option<IVM>,
}

impl Deref for ExecutorRuntimeLease {
    type Target = IVM;

    fn deref(&self) -> &Self::Target {
        self.vm
            .as_ref()
            .expect("executor runtime lease always owns a VM")
    }
}

impl DerefMut for ExecutorRuntimeLease {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.vm
            .as_mut()
            .expect("executor runtime lease always owns a VM")
    }
}

impl Drop for ExecutorRuntimeLease {
    fn drop(&mut self) {
        let Some(mut vm) = self.vm.take() else {
            return;
        };

        let can_return = {
            let pool = self.pool.lock().unwrap_or_else(|error| error.into_inner());
            pool.variants.get(&self.key).is_some_and(|variant| {
                Arc::ptr_eq(&variant.baseline, &self.baseline) && variant.available.is_none()
            })
        };
        if !can_return {
            return;
        }

        if vm.reset_from_runtime_template(&self.baseline).is_err() {
            return;
        }
        let mut pool = self.pool.lock().unwrap_or_else(|error| error.into_inner());
        let stored = pool.variants.get_mut(&self.key).is_some_and(|variant| {
            if !Arc::ptr_eq(&variant.baseline, &self.baseline) || variant.available.is_some() {
                return false;
            }
            variant.available = Some(vm);
            true
        });
        if stored {
            pool.record(ExecutorRuntimePoolEvent::DirtyReset);
            pool.touch(self.key);
        }
    }
}

fn stack_limit_for_gas(gas_limit: u64) -> u64 {
    IvmConfig::new(gas_limit).stack_limit_for_gas()
}

impl LoadedExecutor {
    pub(crate) fn load(raw_executor: data_model_executor::Executor) -> Result<Self, VMError> {
        let default_parameters = iroha_data_model::parameter::SmartContractParameters::default();
        let gas_limit = default_parameters.fuel().get();
        let heap_limit = default_parameters.memory().get();
        let key = ExecutorRuntimeKey::for_limits(gas_limit, heap_limit);
        let raw_executor = Arc::new(raw_executor);
        let ivm = Self::load_runtime(raw_executor.as_ref(), gas_limit, heap_limit)?;
        let baseline = Arc::new(ivm.runtime_template());
        Ok(Self {
            runtime_pool: Arc::new(Mutex::new(ExecutorRuntimePool::new(
                key,
                baseline,
                ivm,
                EXECUTOR_RUNTIME_VARIANT_CAPACITY,
            ))),
            raw_executor,
        })
    }

    fn load_runtime(
        raw_executor: &data_model_executor::Executor,
        gas_limit: u64,
        heap_limit: u64,
    ) -> Result<IVM, VMError> {
        let mut vm = IVM::new(gas_limit);
        vm.memory.set_heap_max_limit(heap_limit)?;
        vm.load_program(raw_executor.bytecode().as_ref())?;
        vm.set_gas_limit(gas_limit);
        Ok(vm)
    }

    fn checkout_runtime_for_gas_limit(
        &self,
        gas_limit: u64,
        heap_limit: u64,
    ) -> Result<ExecutorRuntimeLease, VMError> {
        let key = ExecutorRuntimeKey::for_limits(gas_limit, heap_limit);
        let (baseline, vm) = {
            let mut pool = self
                .runtime_pool
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if pool.variants.contains_key(&key) {
                let (baseline, vm) = {
                    let variant = pool
                        .variants
                        .get_mut(&key)
                        .expect("checked executor runtime variant exists");
                    (Arc::clone(&variant.baseline), variant.available.take())
                };
                if vm.is_some() {
                    pool.record(ExecutorRuntimePoolEvent::Hit);
                } else {
                    pool.record(ExecutorRuntimePoolEvent::Miss);
                }
                pool.touch(key);
                (baseline, vm)
            } else {
                pool.record(ExecutorRuntimePoolEvent::Miss);
                let vm = Self::load_runtime(self.raw_executor.as_ref(), gas_limit, heap_limit)?;
                let baseline = Arc::new(vm.runtime_template());
                pool.record(ExecutorRuntimePoolEvent::ProgramLoad);
                pool.record(ExecutorRuntimePoolEvent::TemplateBuild);
                pool.insert_variant(key, Arc::clone(&baseline));
                (baseline, Some(vm))
            }
        };

        let mut vm = if let Some(vm) = vm {
            vm
        } else {
            let vm = Self::load_runtime(self.raw_executor.as_ref(), gas_limit, heap_limit)?;
            let mut pool = self
                .runtime_pool
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            pool.record(ExecutorRuntimePoolEvent::ProgramLoad);
            vm
        };
        vm.set_gas_limit(gas_limit);
        Ok(ExecutorRuntimeLease {
            pool: Arc::clone(&self.runtime_pool),
            key,
            baseline,
            vm: Some(vm),
        })
    }

    #[cfg(test)]
    fn runtime_pool_snapshot(&self) -> (ExecutorRuntimePoolStats, usize) {
        let pool = self
            .runtime_pool
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        (pool.stats, pool.variants.len())
    }

    #[cfg(test)]
    fn runtime_variant_capacity(&self) -> usize {
        self.runtime_pool
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .capacity
    }
}

/// Norito encode/decode helpers for the runtime `Executor`.
///
/// These helpers serialize the core `Executor` enum into a compact Norito
/// payload using a local DTO and provide a materialization path that loads a
/// `LoadedExecutor` when required.
pub mod executor_norito {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    /// Local DTO used for Norito encoding of `Executor`.
    #[derive(Encode, Decode)]
    enum ExecutorDto {
        Initial,
        UserProvided(iroha_data_model::executor::Executor),
    }

    /// Serialize the given `Executor` to Norito bytes.
    /// Serialize an [`Executor`] into Norito-encoded bytes.
    ///
    /// # Errors
    /// Returns an error if Norito encoding fails for the provided executor variant.
    pub fn to_bytes(executor: &Executor) -> Result<Vec<u8>, norito::core::Error> {
        let dto = match executor {
            Executor::Initial => ExecutorDto::Initial,
            Executor::UserProvided(le) => {
                // Serialize the raw executor (data_model)
                ExecutorDto::UserProvided((*le.raw_executor).clone())
            }
        };
        norito::to_bytes(&dto)
    }

    /// Deserialize Norito bytes into a materialized `Executor`.
    ///
    /// For `UserProvided` DTO, loads the IVM program to construct a `LoadedExecutor`.
    /// Deserialize an [`Executor`] from Norito-encoded bytes.
    ///
    /// # Errors
    /// Returns an error if the byte slice does not represent a valid executor value.
    pub fn from_bytes(bytes: &[u8]) -> Result<Executor, String> {
        let decoded = catch_unwind(AssertUnwindSafe(|| norito::decode_from_bytes(bytes)))
            .map_err(|_| "executor decode failed: panic during Norito decode".to_owned())?;
        let dto: ExecutorDto = decoded.map_err(|e| format!("executor decode failed: {e}"))?;
        match dto {
            ExecutorDto::Initial => Ok(Executor::Initial),
            ExecutorDto::UserProvided(raw) => LoadedExecutor::load(raw)
                .map(Executor::UserProvided)
                .map_err(|e| format!("executor load failed: {e}")),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn initial_roundtrip() {
            let exec = Executor::Initial;
            let bytes = to_bytes(&exec).expect("encode");
            let dec = from_bytes(&bytes).expect("decode");
            match dec {
                Executor::Initial => {}
                _ => panic!("expected Initial variant"),
            }
        }

        #[test]
        fn userprovided_encodes_but_load_may_fail() {
            // Construct a dummy data-model executor with some bytecode; loading may fail,
            // but encoding itself should succeed.
            let raw = iroha_data_model::executor::Executor::new(
                iroha_data_model::transaction::IvmBytecode::from_compiled(vec![0x00, 0x01, 0x02]),
            );
            let bytes = norito::to_bytes(&ExecutorDto::UserProvided(raw)).expect("encode dto");
            // Decoding to materialized `Executor` may fail due to invalid bytecode; assert the error is surfaced.
            let res = from_bytes(&bytes);
            assert!(res.is_err());
        }
    }
}

#[cfg(test)]
mod tests;
