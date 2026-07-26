//! Experimental explorer DTOs used for future Torii app API endpoints.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64_STANDARD};
use hex;
use iroha_core::state::WorldReadOnly;
use iroha_crypto::HashOf;
use iroha_data_model::{
    HasMetadata, Identifiable, ValidationFail,
    account::{AccountEntry, AccountId},
    asset::{AssetDefinition, AssetDefinitionId, AssetEntry, AssetId, Mintable},
    block::{BlockHeader, SignedBlock},
    domain::{Domain, DomainId},
    isi::{
        self, CustomInstruction, ExecuteTrigger, GrantBox, Instruction as IsiInstruction,
        InstructionBox, Log, MintBox, RegisterBox, RemoveAssetKeyValue, RemoveKeyValueBox,
        RevokeBox, SetAssetKeyValue, SetKeyValueBox, SetParameter, TransferAssetBatch, TransferBox,
        UnregisterBox, Upgrade,
        mint_burn::BurnBox,
        offline::{RedeemKagemushaRecursiveV4, TopUpKagemushaRecursiveV4},
        runtime_upgrade::{ActivateRuntimeUpgrade, CancelRuntimeUpgrade, ProposeRuntimeUpgrade},
        zk::{Shield, Unshield, ZkTransfer},
    },
    metadata::Metadata,
    nft::{NftEntry, NftId},
    peer::Peer,
    rwa::RwaEntry,
    transaction::{
        error::TransactionRejectionReason,
        executable::Executable,
        signed::{SignedTransaction, TransactionEntrypoint, TransactionResult},
    },
};
use iroha_primitives::numeric::{Numeric, Quantity};
use iroha_torii_shared::qr::{EcLevel, QrCode, QrError};
use mv::storage::StorageReadOnly;
use norito::{
    codec::Encode,
    json::{self, Map, Value},
};
use sha2::{Digest as _, Sha256};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use crate::{
    account_literal,
    json_macros::{JsonDeserialize, JsonSerialize},
};

const ACCOUNT_QR_DIMENSION_PX: u32 = 192;
const ACCOUNT_QR_ERROR_CORRECTION: EcLevel = EcLevel::M;
const ACCOUNT_QR_ERROR_CORRECTION_LABEL: &str = "M";

#[derive(Debug, Clone, Default)]
pub(crate) struct ExplorerAggregates {
    account_counters: BTreeMap<AccountId, AccountCounters>,
    account_domains: BTreeMap<AccountId, BTreeSet<DomainId>>,
    domain_counters: BTreeMap<DomainId, DomainCounters>,
    definition_instances: BTreeMap<AssetDefinitionId, u32>,
    definition_holders: BTreeMap<AssetDefinitionId, BTreeSet<AccountId>>,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AccountCounters {
    domains: u32,
    assets: u32,
    nfts: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct DomainCounters {
    accounts: u32,
    assets: u32,
    nfts: u32,
}

impl ExplorerAggregates {
    pub(crate) fn build(world: &impl WorldReadOnly) -> Self {
        let mut agg = Self::default();

        for account in world.accounts_iter() {
            let account_id = account.id().clone();
            agg.account_counters.entry(account_id.clone()).or_default();
            let account_domains = agg.account_domains.entry(account_id).or_default();
            let linked_domains = world
                .bound_account_aliases(account.id())
                .into_iter()
                .filter_map(|alias| alias.domain_id(world.dataspace_catalog()).ok().flatten())
                .collect::<BTreeSet<_>>();
            for domain_id in linked_domains {
                account_domains.insert(domain_id.clone());
                let entry = agg.domain_counters.entry(domain_id).or_default();
                entry.accounts = entry.accounts.saturating_add(1);
            }
        }

        for domain in world.domains_iter() {
            let entry = agg
                .account_counters
                .entry(domain.owned_by().clone())
                .or_default();
            entry.domains = entry.domains.saturating_add(1);
            agg.domain_counters.entry(domain.id().clone()).or_default();
        }

        for asset in world.assets_iter() {
            let account_id = asset.id().account().clone();
            let definition_id = asset.id().definition().clone();

            let account_entry = agg.account_counters.entry(account_id.clone()).or_default();
            account_entry.assets = account_entry.assets.saturating_add(1);

            if !definition_id.is_opaque_canonical() {
                let domain_entry = agg
                    .domain_counters
                    .entry(definition_id.domain().clone())
                    .or_default();
                domain_entry.assets = domain_entry.assets.saturating_add(1);
            }

            *agg.definition_instances
                .entry(definition_id.clone())
                .or_default() += 1;
            agg.definition_holders
                .entry(definition_id)
                .or_default()
                .insert(account_id);
        }

        for (nft_id, nft) in world.nfts().iter() {
            let owner_entry = agg
                .account_counters
                .entry(nft.owned_by.clone())
                .or_default();
            owner_entry.nfts = owner_entry.nfts.saturating_add(1);

            let domain_entry = agg
                .domain_counters
                .entry(nft_id.domain().clone())
                .or_default();
            domain_entry.nfts = domain_entry.nfts.saturating_add(1);
        }

        agg
    }

    pub(crate) fn account_counters(&self, id: &AccountId) -> AccountCounters {
        self.account_counters.get(id).copied().unwrap_or_default()
    }

    pub(crate) fn domain_counters(&self, id: &DomainId) -> DomainCounters {
        self.domain_counters.get(id).copied().unwrap_or_default()
    }

    pub(crate) fn definition_instance_count(&self, id: &AssetDefinitionId) -> u32 {
        self.definition_instances.get(id).copied().unwrap_or(0)
    }

    pub(crate) fn account_linked_to_domain(&self, account: &AccountId, domain: &DomainId) -> bool {
        self.account_domains
            .get(account)
            .is_some_and(|domains| domains.contains(domain))
    }

    pub(crate) fn account_holds_definition(
        &self,
        definition: &AssetDefinitionId,
        account: &AccountId,
    ) -> bool {
        self.definition_holders
            .get(definition)
            .map_or(false, |holders| holders.contains(account))
    }
}

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
pub(crate) struct ExplorerPaginationQuery {
    #[norito(default = "default_page")]
    pub page: u64,
    #[norito(default = "default_per_page")]
    pub per_page: u64,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerPaginationMeta {
    pub page: u64,
    pub per_page: u64,
    pub total_pages: u64,
    pub total_items: u64,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAccountDto {
    pub id: String,
    pub network_prefix: u16,
    pub metadata: Value,
    pub owned_domains: u32,
    pub owned_assets: u32,
    pub owned_nfts: u32,
}

impl ExplorerAccountDto {
    pub(crate) fn from_entry(entry: AccountEntry<'_>, counts: AccountCounters) -> Self {
        Self {
            id: entry.id().to_string(),
            network_prefix: iroha_data_model::account::address::chain_discriminant(),
            metadata: metadata_to_json(entry.value().metadata()),
            owned_domains: counts.domains,
            owned_assets: counts.assets,
            owned_nfts: counts.nfts,
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAccountsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerAccountDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAccountQrDto {
    pub canonical_id: String,
    pub literal: String,
    pub network_prefix: u16,
    pub error_correction: &'static str,
    pub modules: u32,
    pub qr_version: u8,
    pub svg: String,
}

impl ExplorerAccountQrDto {
    pub(crate) fn build(account_id: &AccountId) -> Result<Self, QrError> {
        let network_prefix = iroha_data_model::account::address::chain_discriminant();
        let literal = account_id.to_string();
        let (svg, qr_version) = render_account_qr_svg(&literal)?;
        Ok(Self {
            canonical_id: account_id.to_string(),
            literal,
            network_prefix,
            error_correction: ACCOUNT_QR_ERROR_CORRECTION_LABEL,
            modules: ACCOUNT_QR_DIMENSION_PX,
            qr_version,
            svg,
        })
    }
}

fn render_account_qr_svg(input: &str) -> Result<(String, u8), QrError> {
    let code = QrCode::with_error_correction_level(input.as_bytes(), ACCOUNT_QR_ERROR_CORRECTION)?;
    let version = code.version();
    let svg = code.to_svg(ACCOUNT_QR_DIMENSION_PX, "#000000", "#FFFFFF");
    Ok((svg, version))
}

pub(crate) fn paginate<T>(
    mut items: Vec<T>,
    page: u64,
    per_page: u64,
) -> (Vec<T>, ExplorerPaginationMeta) {
    let per_page = per_page.max(1);
    let total_items = items.len() as u64;
    let total_pages = total_items.div_ceil(per_page);
    let start = (page.saturating_sub(1))
        .saturating_mul(per_page)
        .min(total_items) as usize;
    if start > 0 {
        items.drain(0..start);
    }
    if items.len() > per_page as usize {
        items.truncate(per_page as usize);
    }
    (
        items,
        ExplorerPaginationMeta {
            page,
            per_page,
            total_pages,
            total_items,
        },
    )
}

pub(crate) fn metadata_to_json(metadata: &Metadata) -> Value {
    norito::json::to_value(metadata).unwrap_or_else(|_| Value::Object(Map::new()))
}

const fn default_page() -> u64 {
    1
}

const fn default_per_page() -> u64 {
    10
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerDomainDto {
    pub id: String,
    pub logo: Option<String>,
    pub metadata: Value,
    pub owned_by: String,
    pub accounts: u32,
    pub assets: u32,
    pub nfts: u32,
}

impl ExplorerDomainDto {
    pub(crate) fn from_domain(domain: &Domain, counts: DomainCounters) -> Self {
        Self {
            id: domain.id().to_string(),
            logo: domain.logo().as_ref().map(ToString::to_string),
            metadata: metadata_to_json(domain.metadata()),
            owned_by: domain.owned_by().to_string(),
            accounts: counts.accounts,
            assets: counts.assets,
            nfts: counts.nfts,
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerDomainsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerDomainDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetDefinitionDto {
    pub id: String,
    pub mintable: String,
    pub logo: Option<String>,
    pub metadata: Value,
    pub owned_by: String,
    pub assets: u32,
    pub total_quantity: Quantity,
    pub locked_quantity: Option<Quantity>,
    pub circulating_quantity: Option<Quantity>,
}

impl ExplorerAssetDefinitionDto {
    pub(crate) fn from_definition_with_asset_count(
        definition: &AssetDefinition,
        assets: u32,
    ) -> Self {
        Self {
            id: definition.id().to_string(),
            mintable: mintable_label(definition.mintable()),
            logo: definition.logo().as_ref().map(ToString::to_string),
            metadata: metadata_to_json(definition.metadata()),
            owned_by: definition.owned_by().to_string(),
            assets,
            total_quantity: definition.total_quantity().clone(),
            locked_quantity: None,
            circulating_quantity: None,
        }
    }

    pub(crate) fn from_definition(
        definition: &AssetDefinition,
        aggregates: &ExplorerAggregates,
    ) -> Self {
        Self::from_definition_with_asset_count(
            definition,
            aggregates.definition_instance_count(definition.id()),
        )
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetDefinitionsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerAssetDefinitionDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsVelocityWindowDto {
    pub key: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub transfers: u64,
    pub unique_senders: u64,
    pub unique_receivers: u64,
    pub amount: Quantity,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsIssuanceWindowDto {
    pub key: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub mint_count: u64,
    pub burn_count: u64,
    pub minted: Quantity,
    pub burned: Quantity,
    pub net: Numeric,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsIssuanceSeriesPointDto {
    pub bucket_start_ms: u64,
    pub minted: Quantity,
    pub burned: Quantity,
    pub net: Numeric,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetDefinitionEconometricsDto {
    pub definition_id: String,
    pub computed_at_ms: u64,
    pub velocity_windows: Vec<ExplorerEconometricsVelocityWindowDto>,
    pub issuance_windows: Vec<ExplorerEconometricsIssuanceWindowDto>,
    pub issuance_series: Vec<ExplorerEconometricsIssuanceSeriesPointDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsLorenzPointDto {
    pub population: f64,
    pub share: f64,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsDistributionSnapshotDto {
    pub gini: f64,
    pub hhi: f64,
    pub theil: f64,
    pub entropy: f64,
    pub entropy_normalized: f64,
    pub nakamoto_33: u64,
    pub nakamoto_51: u64,
    pub nakamoto_67: u64,
    pub top1: f64,
    pub top5: f64,
    pub top10: f64,
    pub median: Option<Quantity>,
    pub p90: Option<Quantity>,
    pub p99: Option<Quantity>,
    pub lorenz: Vec<ExplorerEconometricsLorenzPointDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerEconometricsTopHolderDto {
    pub account_id: String,
    pub balance: Quantity,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetDefinitionSnapshotDto {
    pub definition_id: String,
    pub computed_at_ms: u64,
    pub holders_total: u64,
    pub total_supply: Quantity,
    pub top_holders: Vec<ExplorerEconometricsTopHolderDto>,
    pub distribution: ExplorerEconometricsDistributionSnapshotDto,
}

fn mintable_label(mintable: Mintable) -> String {
    match mintable {
        Mintable::Infinitely => "Infinitely".to_string(),
        Mintable::Once => "Once".to_string(),
        Mintable::Not => "Not".to_string(),
        Mintable::Limited(tokens) => format!("Limited({})", tokens.value()),
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetDto {
    pub id: String,
    pub definition_id: String,
    pub account_id: String,
    pub value: Quantity,
}

impl ExplorerAssetDto {
    pub(crate) fn from_entry(entry: AssetEntry<'_>) -> Self {
        Self {
            id: entry.id().to_string(),
            definition_id: entry.id().definition().to_string(),
            account_id: entry.id().account().to_string(),
            value: entry.value().as_ref().clone(),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerAssetsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerAssetDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerNftDto {
    pub id: String,
    pub owned_by: String,
    pub metadata: Value,
}

impl ExplorerNftDto {
    pub(crate) fn from_entry(entry: NftEntry<'_>) -> Self {
        Self {
            id: entry.id().to_string(),
            owned_by: entry.value().owned_by.to_string(),
            metadata: metadata_to_json(&entry.value().content),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerNftsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerNftDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerRwaParentDto {
    pub rwa: String,
    pub quantity: String,
}

impl ExplorerRwaParentDto {
    fn from_parent(parent: &iroha_data_model::rwa::RwaParentRef) -> Self {
        Self {
            rwa: parent.rwa().to_string(),
            quantity: parent.quantity().to_string(),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerRwaDto {
    pub id: String,
    pub owned_by: String,
    pub quantity: String,
    pub held_quantity: String,
    pub primary_reference: String,
    pub status: Option<String>,
    pub is_frozen: bool,
    pub metadata: Value,
    pub parents: Vec<ExplorerRwaParentDto>,
}

impl ExplorerRwaDto {
    pub(crate) fn from_entry(entry: RwaEntry<'_>) -> Self {
        let value = entry.value();
        Self {
            id: entry.id().to_string(),
            owned_by: value.owned_by.to_string(),
            quantity: value.quantity.to_string(),
            held_quantity: value.held_quantity.to_string(),
            primary_reference: value.primary_reference.clone(),
            status: value.status.as_ref().map(ToString::to_string),
            is_frozen: value.is_frozen,
            metadata: metadata_to_json(&value.metadata),
            parents: value
                .parents
                .iter()
                .map(ExplorerRwaParentDto::from_parent)
                .collect(),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerRwasPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerRwaDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerBlockDto {
    pub hash: String,
    pub height: u64,
    pub created_at: String,
    pub prev_block_hash: Option<String>,
    pub transactions_hash: Option<String>,
    pub transactions_rejected: u32,
    pub transactions_total: u32,
}

impl ExplorerBlockDto {
    pub(crate) fn from_block(block: &SignedBlock) -> Self {
        let header = block.header();
        let external_total = block.external_entrypoint_count();
        Self {
            hash: block.hash().to_string(),
            height: header.height().get(),
            created_at: block_created_at(header.creation_time()),
            prev_block_hash: header.prev_block_hash().map(|hash| hash.to_string()),
            transactions_hash: header.merkle_root().map(|hash| hash.to_string()),
            transactions_rejected: count_rejected_transactions(block, external_total),
            transactions_total: saturating_usize_to_u32(external_total),
        }
    }

    pub(crate) fn from_hash_only(
        height: u64,
        hash: HashOf<BlockHeader>,
        prev_block_hash: Option<HashOf<BlockHeader>>,
    ) -> Self {
        Self {
            hash: hash.to_string(),
            height,
            created_at: String::new(),
            prev_block_hash: prev_block_hash.map(|hash| hash.to_string()),
            transactions_hash: None,
            transactions_rejected: 0,
            transactions_total: 0,
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerBlocksPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerBlockDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerNetworkMetricsDto {
    pub peers: u64,
    pub domains: u64,
    pub accounts: u64,
    pub assets: u64,
    pub transactions_accepted: u64,
    pub transactions_rejected: u64,
    pub block: u64,
    pub block_created_at: Option<String>,
    pub finalized_block: u64,
    pub avg_commit_time: Option<ExplorerDurationDto>,
    pub avg_block_time: Option<ExplorerDurationDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerTransactionDto {
    pub authority: String,
    pub hash: String,
    pub block: u64,
    pub created_at: String,
    pub executable: String,
    pub status: String,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerTransactionDetailDto {
    pub authority: String,
    pub hash: String,
    pub block: u64,
    pub created_at: String,
    pub executable: String,
    pub status: String,
    pub rejection_reason: Option<ExplorerTransactionRejectionDto>,
    pub executable_payload: Value,
    pub metadata: Value,
    pub nonce: Option<u64>,
    pub signature: String,
    pub time_to_live: Option<ExplorerDurationDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerTransactionRejectionDto {
    pub encoded: String,
    pub json: Value,
    pub message: String,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerDurationDto {
    pub ms: u64,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerTransactionsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerTransactionDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerLatestTransactionsResponse {
    pub sampled_at: String,
    pub items: Vec<ExplorerTransactionDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExplorerInstructionKind {
    Register,
    Unregister,
    Mint,
    Burn,
    Transfer,
    SetKeyValue,
    RemoveKeyValue,
    Grant,
    Revoke,
    ExecuteTrigger,
    SetParameter,
    Upgrade,
    Log,
    Shield,
    ZkTransfer,
    Unshield,
    KagemushaTopUp,
    KagemushaRedeem,
    Custom,
}

impl ExplorerInstructionKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Register => "Register",
            Self::Unregister => "Unregister",
            Self::Mint => "Mint",
            Self::Burn => "Burn",
            Self::Transfer => "Transfer",
            Self::SetKeyValue => "SetKeyValue",
            Self::RemoveKeyValue => "RemoveKeyValue",
            Self::Grant => "Grant",
            Self::Revoke => "Revoke",
            Self::ExecuteTrigger => "ExecuteTrigger",
            Self::SetParameter => "SetParameter",
            Self::Upgrade => "Upgrade",
            Self::Log => "Log",
            Self::Shield => "Shield",
            Self::ZkTransfer => "ZkTransfer",
            Self::Unshield => "Unshield",
            Self::KagemushaTopUp => "KagemushaTopUp",
            Self::KagemushaRedeem => "KagemushaRedeem",
            Self::Custom => "Custom",
        }
    }
}

impl std::str::FromStr for ExplorerInstructionKind {
    type Err = ();

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "register" => Ok(Self::Register),
            "unregister" => Ok(Self::Unregister),
            "mint" => Ok(Self::Mint),
            "burn" => Ok(Self::Burn),
            "transfer" => Ok(Self::Transfer),
            "setkeyvalue" | "set_key_value" => Ok(Self::SetKeyValue),
            "removekeyvalue" | "remove_key_value" => Ok(Self::RemoveKeyValue),
            "grant" => Ok(Self::Grant),
            "revoke" => Ok(Self::Revoke),
            "executetrigger" | "execute_trigger" => Ok(Self::ExecuteTrigger),
            "setparameter" | "set_parameter" => Ok(Self::SetParameter),
            "upgrade" => Ok(Self::Upgrade),
            "log" => Ok(Self::Log),
            "shield" => Ok(Self::Shield),
            "zktransfer" | "zk_transfer" => Ok(Self::ZkTransfer),
            "unshield" => Ok(Self::Unshield),
            "kagemushatopup" | "kagemusha_top_up" => Ok(Self::KagemushaTopUp),
            "kagemusharedeem" | "kagemusha_redeem" => Ok(Self::KagemushaRedeem),
            "custom" => Ok(Self::Custom),
            _ => Err(()),
        }
    }
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerInstructionBoxDto {
    pub encoded: String,
    pub framed_sha256: String,
    pub json: Value,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerInstructionDto {
    pub authority: String,
    pub created_at: String,
    pub kind: String,
    pub r#box: ExplorerInstructionBoxDto,
    pub transaction_hash: String,
    pub transaction_status: String,
    pub block: u64,
    pub index: u32,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerInstructionsPage {
    pub pagination: ExplorerPaginationMeta,
    pub items: Vec<ExplorerInstructionDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerLatestInstructionsResponse {
    pub sampled_at: String,
    pub items: Vec<ExplorerInstructionDto>,
}

#[derive(Clone, Debug, JsonSerialize)]
pub(crate) struct ExplorerHealthDto {
    pub head_height: u64,
    pub head_created_at: Option<String>,
    pub sampled_at: String,
}

pub(crate) fn instruction_kind(instruction: &InstructionBox) -> ExplorerInstructionKind {
    let wire_id = instruction_wire_id(instruction);
    match wire_id {
        id if id == RegisterBox::WIRE_ID => ExplorerInstructionKind::Register,
        id if id == UnregisterBox::WIRE_ID => ExplorerInstructionKind::Unregister,
        id if id == MintBox::WIRE_ID => ExplorerInstructionKind::Mint,
        id if id == BurnBox::WIRE_ID => ExplorerInstructionKind::Burn,
        id if id == TransferBox::WIRE_ID || id == TransferAssetBatch::WIRE_ID => {
            ExplorerInstructionKind::Transfer
        }
        id if id == SetKeyValueBox::WIRE_ID => ExplorerInstructionKind::SetKeyValue,
        id if id == RemoveKeyValueBox::WIRE_ID => ExplorerInstructionKind::RemoveKeyValue,
        id if id == GrantBox::WIRE_ID => ExplorerInstructionKind::Grant,
        id if id == RevokeBox::WIRE_ID => ExplorerInstructionKind::Revoke,
        id if id == ExecuteTrigger::WIRE_ID => ExplorerInstructionKind::ExecuteTrigger,
        id if id == SetParameter::WIRE_ID => ExplorerInstructionKind::SetParameter,
        id if id == Upgrade::WIRE_ID
            || id == ProposeRuntimeUpgrade::WIRE_ID
            || id == ActivateRuntimeUpgrade::WIRE_ID
            || id == CancelRuntimeUpgrade::WIRE_ID =>
        {
            ExplorerInstructionKind::Upgrade
        }
        id if id == Log::WIRE_ID => ExplorerInstructionKind::Log,
        id if id == CustomInstruction::WIRE_ID => ExplorerInstructionKind::Custom,
        _ => {
            let any = (**instruction).as_any();
            if any.downcast_ref::<RegisterBox>().is_some() {
                ExplorerInstructionKind::Register
            } else if any.downcast_ref::<UnregisterBox>().is_some() {
                ExplorerInstructionKind::Unregister
            } else if any.downcast_ref::<MintBox>().is_some() {
                ExplorerInstructionKind::Mint
            } else if any.downcast_ref::<BurnBox>().is_some() {
                ExplorerInstructionKind::Burn
            } else if any.downcast_ref::<TransferBox>().is_some()
                || any.downcast_ref::<TransferAssetBatch>().is_some()
            {
                ExplorerInstructionKind::Transfer
            } else if any.downcast_ref::<SetKeyValueBox>().is_some()
                || any.downcast_ref::<SetAssetKeyValue>().is_some()
            {
                ExplorerInstructionKind::SetKeyValue
            } else if any.downcast_ref::<RemoveKeyValueBox>().is_some()
                || any.downcast_ref::<RemoveAssetKeyValue>().is_some()
            {
                ExplorerInstructionKind::RemoveKeyValue
            } else if any.downcast_ref::<GrantBox>().is_some() {
                ExplorerInstructionKind::Grant
            } else if any.downcast_ref::<RevokeBox>().is_some() {
                ExplorerInstructionKind::Revoke
            } else if any.downcast_ref::<ExecuteTrigger>().is_some() {
                ExplorerInstructionKind::ExecuteTrigger
            } else if any.downcast_ref::<SetParameter>().is_some() {
                ExplorerInstructionKind::SetParameter
            } else if any.downcast_ref::<Upgrade>().is_some()
                || any.downcast_ref::<ProposeRuntimeUpgrade>().is_some()
                || any.downcast_ref::<ActivateRuntimeUpgrade>().is_some()
                || any.downcast_ref::<CancelRuntimeUpgrade>().is_some()
            {
                ExplorerInstructionKind::Upgrade
            } else if any.downcast_ref::<Log>().is_some() {
                ExplorerInstructionKind::Log
            } else if any.downcast_ref::<Shield>().is_some() {
                ExplorerInstructionKind::Shield
            } else if any.downcast_ref::<ZkTransfer>().is_some() {
                ExplorerInstructionKind::ZkTransfer
            } else if any.downcast_ref::<Unshield>().is_some() {
                ExplorerInstructionKind::Unshield
            } else if any.downcast_ref::<TopUpKagemushaRecursiveV4>().is_some() {
                ExplorerInstructionKind::KagemushaTopUp
            } else if any.downcast_ref::<RedeemKagemushaRecursiveV4>().is_some() {
                ExplorerInstructionKind::KagemushaRedeem
            } else {
                ExplorerInstructionKind::Custom
            }
        }
    }
}

fn instruction_wire_id(instruction: &InstructionBox) -> &str {
    iroha_data_model::isi::instruction_wire_id(instruction)
        .unwrap_or_else(|| IsiInstruction::id(&**instruction))
}

fn instruction_variant_from_wire_id(wire_id: &str) -> &str {
    wire_id.rsplit("::").next().unwrap_or(wire_id)
}

fn instruction_display_kind(instruction: &InstructionBox, kind: ExplorerInstructionKind) -> String {
    if kind != ExplorerInstructionKind::Custom {
        return kind.as_str().to_string();
    }
    let variant = instruction_variant_from_wire_id(instruction_wire_id(instruction));
    if variant.eq_ignore_ascii_case("CustomInstruction") || variant.trim().is_empty() {
        return ExplorerInstructionKind::Custom.as_str().to_string();
    }
    variant.to_string()
}

pub(crate) fn instruction_dto_with_kind(
    tx: &SignedTransaction,
    block_height: u64,
    result: &TransactionResult,
    instruction: &InstructionBox,
    kind: ExplorerInstructionKind,
    index: u32,
) -> ExplorerInstructionDto {
    instruction_dto_with_kind_and_hash(
        tx,
        tx.hash_as_entrypoint(),
        block_height,
        result,
        instruction,
        kind,
        index,
    )
}

pub(crate) fn instruction_dto_with_kind_and_hash(
    tx: &SignedTransaction,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    block_height: u64,
    result: &TransactionResult,
    instruction: &InstructionBox,
    kind: ExplorerInstructionKind,
    index: u32,
) -> ExplorerInstructionDto {
    ExplorerInstructionDto {
        authority: account_literal::display_literal(tx.authority()),
        created_at: duration_to_rfc3339(tx.creation_time()),
        kind: instruction_display_kind(instruction, kind),
        r#box: instruction_box_dto(instruction, kind),
        transaction_hash: entrypoint_hash.to_string(),
        transaction_status: transaction_status_label(result).to_string(),
        block: block_height,
        index,
    }
}

fn instruction_box_dto(
    instruction: &InstructionBox,
    kind: ExplorerInstructionKind,
) -> ExplorerInstructionBoxDto {
    ExplorerInstructionBoxDto {
        encoded: instruction_encoded_hex(instruction),
        framed_sha256: instruction_framed_sha256(instruction),
        json: instruction_json_payload(instruction, kind),
    }
}

fn instruction_encoded_hex(instruction: &InstructionBox) -> String {
    let bytes = instruction.dyn_encode();
    format!("0x{}", hex::encode(bytes))
}

fn instruction_framed_sha256(instruction: &InstructionBox) -> String {
    let (_, framed) = iroha_data_model::isi::framed_instruction_payload(instruction)
        .expect("registered explorer instruction must use canonical Norito framing");
    format!("0x{}", hex::encode(Sha256::digest(framed)))
}

fn instruction_json_payload(instruction: &InstructionBox, kind: ExplorerInstructionKind) -> Value {
    let mut map = Map::new();
    map.insert("kind".to_string(), Value::String(kind.as_str().to_string()));
    map.insert(
        "payload".to_string(),
        structured_instruction_payload(instruction, kind),
    );
    map.insert(
        "wire_id".to_string(),
        Value::String(instruction_wire_id(instruction).to_string()),
    );
    map.insert(
        "encoded".to_string(),
        Value::String(hex::encode(instruction.dyn_encode())),
    );
    Value::Object(map)
}

fn structured_instruction_payload(
    instruction: &InstructionBox,
    kind: ExplorerInstructionKind,
) -> Value {
    if let Some(payload) = claim_identifier_payload(instruction) {
        return payload;
    }
    if let Some(payload) = propose_sccp_route_governance_payload(instruction) {
        return payload;
    }
    if let Some(payload) = contract_asset_transfer_mandate_payload(instruction) {
        return payload;
    }
    match kind {
        ExplorerInstructionKind::Register => register_payload(instruction),
        ExplorerInstructionKind::Unregister => unregister_payload(instruction),
        ExplorerInstructionKind::Mint => mint_payload(instruction),
        ExplorerInstructionKind::Burn => burn_payload(instruction),
        ExplorerInstructionKind::Transfer => transfer_payload(instruction),
        ExplorerInstructionKind::SetKeyValue => set_key_value_payload(instruction),
        ExplorerInstructionKind::RemoveKeyValue => remove_key_value_payload(instruction),
        ExplorerInstructionKind::Grant => grant_payload(instruction),
        ExplorerInstructionKind::Revoke => revoke_payload(instruction),
        ExplorerInstructionKind::ExecuteTrigger => execute_trigger_payload(instruction),
        ExplorerInstructionKind::SetParameter => set_parameter_payload(instruction),
        ExplorerInstructionKind::Upgrade => upgrade_payload(instruction),
        ExplorerInstructionKind::Log => log_payload(instruction),
        ExplorerInstructionKind::Shield => zk_payload(instruction, "Shield"),
        ExplorerInstructionKind::ZkTransfer => zk_payload(instruction, "ZkTransfer"),
        ExplorerInstructionKind::Unshield => zk_payload(instruction, "Unshield"),
        ExplorerInstructionKind::KagemushaTopUp => kagemusha_top_up_payload(instruction),
        ExplorerInstructionKind::KagemushaRedeem => kagemusha_redeem_payload(instruction),
        ExplorerInstructionKind::Custom => custom_payload(instruction),
    }
    .unwrap_or_else(|| fallback_structured_payload(instruction))
}

fn contract_asset_transfer_mandate_payload(instruction: &InstructionBox) -> Option<Value> {
    use iroha_data_model::isi::{
        ExecuteContractAssetTransferMandateV1, RegisterContractAssetTransferMandateV1,
        RevokeContractAssetTransferMandateV1,
    };

    let (variant, value) =
        if let Some(register) = instruction
            .as_any()
            .downcast_ref::<RegisterContractAssetTransferMandateV1>()
        {
            (
                "RegisterContractAssetTransferMandateV1",
                json::to_value(register).ok()?,
            )
        } else if let Some(revoke) = instruction
            .as_any()
            .downcast_ref::<RevokeContractAssetTransferMandateV1>()
        {
            (
                "RevokeContractAssetTransferMandateV1",
                json::to_value(revoke).ok()?,
            )
        } else {
            let execute = instruction
                .as_any()
                .downcast_ref::<ExecuteContractAssetTransferMandateV1>()?;
            (
                "ExecuteContractAssetTransferMandateV1",
                json::to_value(execute).ok()?,
            )
        };
    Some(instruction_variant_value(variant, value))
}

fn claim_identifier_payload(instruction: &InstructionBox) -> Option<Value> {
    let claim = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::identifier::ClaimIdentifier>()?;
    let mut value = Map::new();
    value.insert(
        "account".to_owned(),
        Value::String(account_literal::display_literal(&claim.account)),
    );
    value.insert("receipt".to_owned(), json::to_value(&claim.receipt).ok()?);
    Some(instruction_variant_value(
        "ClaimIdentifier",
        Value::Object(value),
    ))
}

fn propose_sccp_route_governance_payload(instruction: &InstructionBox) -> Option<Value> {
    let proposal = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::governance::ProposeSccpRouteGovernance>(
    )?;
    let mut value = Map::new();
    value.insert("action".to_owned(), json::to_value(&proposal.action).ok()?);
    value.insert("window".to_owned(), json::to_value(&proposal.window).ok()?);
    value.insert("mode".to_owned(), json::to_value(&proposal.mode).ok()?);
    Some(instruction_variant_value(
        "ProposeSccpRouteGovernance",
        Value::Object(value),
    ))
}

fn fallback_instruction_payload(instruction: &InstructionBox) -> Value {
    let mut object = Map::new();
    object.insert(
        "wire_id".to_string(),
        Value::String(instruction_wire_id(instruction).to_string()),
    );
    object.insert(
        "encoded".to_string(),
        Value::String(hex::encode(instruction.dyn_encode())),
    );
    Value::Object(object)
}

fn fallback_structured_payload(instruction: &InstructionBox) -> Value {
    instruction_variant_value(
        instruction_variant_from_wire_id(instruction_wire_id(instruction)),
        fallback_instruction_payload(instruction),
    )
}

fn register_payload(instruction: &InstructionBox) -> Option<Value> {
    let register = instruction.as_any().downcast_ref::<RegisterBox>()?;
    let (variant, value) = match register {
        RegisterBox::Peer(inner) => ("Peer", json::to_value(inner).ok()?),
        RegisterBox::Domain(inner) => ("Domain", json::to_value(inner).ok()?),
        RegisterBox::Account(inner) => ("Account", json::to_value(inner).ok()?),
        RegisterBox::AssetDefinition(inner) => ("AssetDefinition", json::to_value(inner).ok()?),
        RegisterBox::Nft(inner) => ("Nft", json::to_value(inner).ok()?),
        RegisterBox::Role(inner) => ("Role", json::to_value(inner).ok()?),
        RegisterBox::Trigger(inner) => ("Trigger", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn unregister_payload(instruction: &InstructionBox) -> Option<Value> {
    let unregister = instruction.as_any().downcast_ref::<UnregisterBox>()?;
    let (variant, value) = match unregister {
        UnregisterBox::Peer(inner) => ("Peer", json::to_value(inner).ok()?),
        UnregisterBox::Domain(inner) => ("Domain", json::to_value(inner).ok()?),
        UnregisterBox::Account(inner) => ("Account", json::to_value(inner).ok()?),
        UnregisterBox::AssetDefinition(inner) => ("AssetDefinition", json::to_value(inner).ok()?),
        UnregisterBox::Nft(inner) => ("Nft", json::to_value(inner).ok()?),
        UnregisterBox::Role(inner) => ("Role", json::to_value(inner).ok()?),
        UnregisterBox::Trigger(inner) => ("Trigger", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn mint_payload(instruction: &InstructionBox) -> Option<Value> {
    let mint = instruction.as_any().downcast_ref::<MintBox>()?;
    let (variant, value) = match mint {
        MintBox::Asset(inner) => ("Asset", json::to_value(inner).ok()?),
        MintBox::TriggerRepetitions(inner) => ("TriggerRepetitions", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn burn_payload(instruction: &InstructionBox) -> Option<Value> {
    let burn = instruction.as_any().downcast_ref::<BurnBox>()?;
    let (variant, value) = match burn {
        BurnBox::Asset(inner) => ("Asset", json::to_value(inner).ok()?),
        BurnBox::TriggerRepetitions(inner) => ("TriggerRepetitions", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn transfer_payload(instruction: &InstructionBox) -> Option<Value> {
    if let Some(batch) = instruction.as_any().downcast_ref::<TransferAssetBatch>() {
        let value = json::to_value(batch).ok()?;
        return Some(instruction_variant_value("AssetBatch", value));
    }
    let transfer = instruction.as_any().downcast_ref::<TransferBox>()?;
    let (variant, value) = match transfer {
        TransferBox::Domain(inner) => ("Domain", json::to_value(inner).ok()?),
        TransferBox::AssetDefinition(inner) => ("AssetDefinition", json::to_value(inner).ok()?),
        TransferBox::Asset(inner) => ("Asset", json::to_value(inner).ok()?),
        TransferBox::Nft(inner) => ("Nft", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn set_key_value_payload(instruction: &InstructionBox) -> Option<Value> {
    if let Some(asset) = instruction.as_any().downcast_ref::<SetAssetKeyValue>() {
        let value = json::to_value(asset).ok()?;
        return Some(instruction_variant_value("Asset", value));
    }
    let setter = instruction.as_any().downcast_ref::<SetKeyValueBox>()?;
    let (variant, value) = match setter {
        SetKeyValueBox::Domain(inner) => ("Domain", json::to_value(inner).ok()?),
        SetKeyValueBox::Account(inner) => ("Account", json::to_value(inner).ok()?),
        SetKeyValueBox::AssetDefinition(inner) => ("AssetDefinition", json::to_value(inner).ok()?),
        SetKeyValueBox::Nft(inner) => ("Nft", json::to_value(inner).ok()?),
        SetKeyValueBox::Trigger(inner) => ("Trigger", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn remove_key_value_payload(instruction: &InstructionBox) -> Option<Value> {
    if let Some(asset) = instruction.as_any().downcast_ref::<RemoveAssetKeyValue>() {
        let value = json::to_value(asset).ok()?;
        return Some(instruction_variant_value("Asset", value));
    }
    let remover = instruction.as_any().downcast_ref::<RemoveKeyValueBox>()?;
    let (variant, value) = match remover {
        RemoveKeyValueBox::Domain(inner) => ("Domain", json::to_value(inner).ok()?),
        RemoveKeyValueBox::Account(inner) => ("Account", json::to_value(inner).ok()?),
        RemoveKeyValueBox::AssetDefinition(inner) => {
            ("AssetDefinition", json::to_value(inner).ok()?)
        }
        RemoveKeyValueBox::Nft(inner) => ("Nft", json::to_value(inner).ok()?),
        RemoveKeyValueBox::Trigger(inner) => ("Trigger", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn grant_payload(instruction: &InstructionBox) -> Option<Value> {
    let grant = instruction.as_any().downcast_ref::<GrantBox>()?;
    let (variant, value) = match grant {
        GrantBox::Permission(inner) => ("PermissionToAccount", json::to_value(inner).ok()?),
        GrantBox::Role(inner) => ("RoleToAccount", json::to_value(inner).ok()?),
        GrantBox::RolePermission(inner) => ("PermissionToRole", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn revoke_payload(instruction: &InstructionBox) -> Option<Value> {
    let revoke = instruction.as_any().downcast_ref::<RevokeBox>()?;
    let (variant, value) = match revoke {
        RevokeBox::Permission(inner) => ("PermissionFromAccount", json::to_value(inner).ok()?),
        RevokeBox::Role(inner) => ("RoleFromAccount", json::to_value(inner).ok()?),
        RevokeBox::RolePermission(inner) => ("PermissionFromRole", json::to_value(inner).ok()?),
    };
    Some(instruction_variant_value(variant, value))
}

fn execute_trigger_payload(instruction: &InstructionBox) -> Option<Value> {
    let exec = instruction.as_any().downcast_ref::<ExecuteTrigger>()?;
    let value = json::to_value(exec).ok()?;
    Some(instruction_variant_value("ExecuteTrigger", value))
}

fn set_parameter_payload(instruction: &InstructionBox) -> Option<Value> {
    let parameter = instruction.as_any().downcast_ref::<SetParameter>()?;
    let value = json::to_value(parameter).ok()?;
    Some(instruction_variant_value("SetParameter", value))
}

fn upgrade_payload(instruction: &InstructionBox) -> Option<Value> {
    if let Some(propose) = instruction.as_any().downcast_ref::<ProposeRuntimeUpgrade>() {
        let value = json::to_value(propose).ok()?;
        return Some(instruction_variant_value("ProposeRuntimeUpgrade", value));
    }
    if let Some(activate) = instruction
        .as_any()
        .downcast_ref::<ActivateRuntimeUpgrade>()
    {
        let value = json::to_value(activate).ok()?;
        return Some(instruction_variant_value("ActivateRuntimeUpgrade", value));
    }
    if let Some(cancel) = instruction.as_any().downcast_ref::<CancelRuntimeUpgrade>() {
        let value = json::to_value(cancel).ok()?;
        return Some(instruction_variant_value("CancelRuntimeUpgrade", value));
    }
    let upgrade = instruction.as_any().downcast_ref::<Upgrade>()?;
    let value = json::to_value(upgrade).ok()?;
    Some(instruction_variant_value("Upgrade", value))
}

fn log_payload(instruction: &InstructionBox) -> Option<Value> {
    let log = instruction.as_any().downcast_ref::<Log>()?;
    let value = json::to_value(log).ok()?;
    Some(instruction_variant_value("Log", value))
}

fn kagemusha_top_up_payload(instruction: &InstructionBox) -> Option<Value> {
    let isi = instruction
        .as_any()
        .downcast_ref::<TopUpKagemushaRecursiveV4>()?;
    let request = &isi.request;
    let mut value = Map::new();
    value.insert(
        "asset".to_string(),
        json::to_value(&request.asset).unwrap_or(Value::Null),
    );
    value.insert(
        "amount_atomic_units".to_string(),
        Value::String(request.amount.atomic_units.to_string()),
    );
    value.insert(
        "asset_scale".to_string(),
        Value::Number(u64::from(request.amount.scale).into()),
    );
    value.insert(
        "note_commitment".to_string(),
        Value::String(hex::encode(request.current_note.note_commitment)),
    );
    value.insert(
        "operation_id".to_string(),
        Value::String(hex::encode(request.operation_id)),
    );
    Some(instruction_variant_value(
        "KagemushaTopUp",
        Value::Object(value),
    ))
}

fn kagemusha_redeem_payload(instruction: &InstructionBox) -> Option<Value> {
    let isi = instruction
        .as_any()
        .downcast_ref::<RedeemKagemushaRecursiveV4>()?;
    let request = &isi.request;
    let mut value = Map::new();
    value.insert(
        "note_commitment".to_string(),
        Value::String(hex::encode(
            request.bundle.statement.current_note.note_commitment,
        )),
    );
    value.insert(
        "recipient".to_string(),
        Value::String(request.recipient.to_string()),
    );
    value.insert(
        "asset".to_string(),
        json::to_value(&request.bundle.statement.asset).unwrap_or(Value::Null),
    );
    value.insert(
        "amount_atomic_units".to_string(),
        Value::String(request.amount.atomic_units.to_string()),
    );
    value.insert(
        "asset_scale".to_string(),
        Value::Number(u64::from(request.amount.scale).into()),
    );
    value.insert(
        "operation_id".to_string(),
        Value::String(hex::encode(request.operation_id)),
    );
    Some(instruction_variant_value(
        "KagemushaRedeem",
        Value::Object(value),
    ))
}

fn custom_payload(instruction: &InstructionBox) -> Option<Value> {
    let custom = instruction.as_any().downcast_ref::<CustomInstruction>()?;
    let parsed = json::parse_value(custom.payload.get())
        .unwrap_or_else(|_| Value::String(custom.payload.get().clone()));
    Some(instruction_variant_value("Custom", parsed))
}

fn zk_payload(instruction: &InstructionBox, variant: &'static str) -> Option<Value> {
    match variant {
        "Shield" => {
            let shield = instruction.as_any().downcast_ref::<Shield>()?;
            Some(instruction_variant_value(
                "Shield",
                json::to_value(shield).ok()?,
            ))
        }
        "ZkTransfer" => {
            let transfer = instruction.as_any().downcast_ref::<ZkTransfer>()?;
            Some(instruction_variant_value(
                "ZkTransfer",
                json::to_value(transfer).ok()?,
            ))
        }
        "Unshield" => {
            let unshield = instruction.as_any().downcast_ref::<Unshield>()?;
            Some(instruction_variant_value(
                "Unshield",
                json::to_value(unshield).ok()?,
            ))
        }
        _ => None,
    }
}

fn instruction_variant_value(variant: &str, value: Value) -> Value {
    let mut map = Map::new();
    map.insert("variant".to_string(), Value::String(variant.to_string()));
    map.insert("value".to_string(), value);
    Value::Object(map)
}

fn encode_norito_hex_prefixed<T: Encode>(value: &T) -> String {
    let bytes = Encode::encode(value);
    format!("0x{}", hex::encode(bytes))
}

fn executable_label(executable: &Executable) -> &'static str {
    match executable {
        Executable::Instructions(_) => "Instructions",
        Executable::ContractCall(_) => "ContractCall",
        Executable::Ivm(_) => "Ivm",
        Executable::IvmProved(_) => "IvmProved",
        Executable::Batch(_) => "Batch",
    }
}

fn usize_to_value(value: usize) -> Value {
    Value::Number(u64::try_from(value).unwrap_or(u64::MAX).into())
}

fn executable_batch_item_payload(
    item: &iroha_data_model::transaction::ExecutableBatchItem,
) -> Value {
    use iroha_data_model::transaction::ExecutableBatchItem;

    let mut map = Map::new();
    match item {
        ExecutableBatchItem::Instruction(instruction) => {
            map.insert(
                "kind".to_owned(),
                Value::String("Instruction".to_owned()),
            );
            map.insert(
                "wire_id".to_owned(),
                Value::String(instruction_wire_id(instruction).to_owned()),
            );
            map.insert(
                "encoded".to_owned(),
                Value::String(hex::encode(instruction.dyn_encode())),
            );
        }
        ExecutableBatchItem::ContractCall(invocation) => {
            map.insert(
                "kind".to_owned(),
                Value::String("ContractCall".to_owned()),
            );
            map.insert(
                "contract_address".to_owned(),
                Value::String(invocation.contract_address.as_ref().to_owned()),
            );
            map.insert(
                "expected_code_hash".to_owned(),
                json::to_value(&invocation.expected_code_hash)
                    .expect("contract code hash must have canonical JSON"),
            );
            map.insert(
                "entrypoint".to_owned(),
                Value::String(invocation.entrypoint.clone()),
            );
            map.insert(
                "arguments".to_owned(),
                invocation.arguments.as_ref().map_or(Value::Null, |arguments| {
                    Value::Array(
                        arguments
                            .as_bytes()
                            .iter()
                            .copied()
                            .map(|byte| Value::Number(u64::from(byte).into()))
                            .collect(),
                    )
                }),
            );
        }
    }
    Value::Object(map)
}

fn executable_payload(executable: &Executable) -> Value {
    match executable {
        Executable::Instructions(instructions) => {
            let mut map = Map::new();
            map.insert(
                "instruction_count".to_string(),
                usize_to_value(instructions.len()),
            );
            Value::Object(map)
        }
        Executable::ContractCall(invocation) => {
            norito::json::to_value(invocation).unwrap_or(Value::Null)
        }
        Executable::Ivm(bytecode) => {
            let mut map = Map::new();
            map.insert(
                "bytecode_len".to_string(),
                usize_to_value(bytecode.size_bytes()),
            );
            Value::Object(map)
        }
        Executable::IvmProved(proved) => {
            let mut map = Map::new();
            map.insert(
                "bytecode_len".to_string(),
                usize_to_value(proved.bytecode.size_bytes()),
            );
            map.insert(
                "overlay_count".to_string(),
                usize_to_value(proved.overlay.len()),
            );
            map.insert(
                "events_commitment".to_string(),
                Value::String(proved.events_commitment.to_string()),
            );
            map.insert(
                "gas_policy_commitment".to_string(),
                Value::String(proved.gas_policy_commitment.to_string()),
            );
            Value::Object(map)
        }
        Executable::Batch(items) => {
            let mut map = Map::new();
            map.insert("item_count".to_string(), usize_to_value(items.len()));
            map.insert(
                "instruction_count".to_string(),
                usize_to_value(
                    items
                        .iter()
                        .filter(|item| {
                            matches!(
                                item,
                                iroha_data_model::transaction::ExecutableBatchItem::Instruction(_)
                            )
                        })
                        .count(),
                ),
            );
            map.insert(
                "contract_call_count".to_string(),
                usize_to_value(
                    items
                        .iter()
                        .filter(|item| {
                            matches!(
                                item,
                                iroha_data_model::transaction::ExecutableBatchItem::ContractCall(_)
                            )
                        })
                        .count(),
                ),
            );
            map.insert(
                "items".to_owned(),
                Value::Array(items.iter().map(executable_batch_item_payload).collect()),
            );
            Value::Object(map)
        }
    }
}

fn transaction_status_label(result: &TransactionResult) -> &'static str {
    if result.as_ref().is_ok() {
        "Committed"
    } else {
        "Rejected"
    }
}

fn duration_to_rfc3339(duration: Duration) -> String {
    const FALLBACK: &str = "1970-01-01T00:00:00Z";
    let nanos = i128::from(duration.as_secs())
        .saturating_mul(1_000_000_000)
        .saturating_add(i128::from(duration.subsec_nanos()));
    OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .format(&Rfc3339)
        .unwrap_or_else(|_| FALLBACK.to_string())
}

pub(crate) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

fn duration_ms(duration: Duration) -> u64 {
    duration.as_millis().try_into().unwrap_or(u64::MAX)
}

fn ttl_to_dto(ttl: Option<Duration>) -> Option<ExplorerDurationDto> {
    ttl.map(|value| ExplorerDurationDto {
        ms: duration_ms(value),
    })
}

pub(crate) fn transaction_summary_dto(
    tx: &SignedTransaction,
    block_height: u64,
    result: &TransactionResult,
) -> ExplorerTransactionDto {
    transaction_summary_dto_with_hash(tx, tx.hash_as_entrypoint(), block_height, result)
}

pub(crate) fn transaction_summary_dto_with_hash(
    tx: &SignedTransaction,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    block_height: u64,
    result: &TransactionResult,
) -> ExplorerTransactionDto {
    ExplorerTransactionDto {
        authority: account_literal::display_literal(tx.authority()),
        hash: entrypoint_hash.to_string(),
        block: block_height,
        created_at: duration_to_rfc3339(tx.creation_time()),
        executable: executable_label(tx.instructions()).to_string(),
        status: transaction_status_label(result).to_string(),
    }
}

pub(crate) fn transaction_detail_dto(
    tx: &SignedTransaction,
    block_height: u64,
    result: &TransactionResult,
) -> ExplorerTransactionDetailDto {
    transaction_detail_dto_with_hash(tx, tx.hash_as_entrypoint(), block_height, result)
}

pub(crate) fn transaction_detail_dto_with_hash(
    tx: &SignedTransaction,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    block_height: u64,
    result: &TransactionResult,
) -> ExplorerTransactionDetailDto {
    ExplorerTransactionDetailDto {
        authority: account_literal::display_literal(tx.authority()),
        hash: entrypoint_hash.to_string(),
        block: block_height,
        created_at: duration_to_rfc3339(tx.creation_time()),
        executable: executable_label(tx.instructions()).to_string(),
        status: transaction_status_label(result).to_string(),
        rejection_reason: result
            .as_ref()
            .err()
            .map(|reason| ExplorerTransactionRejectionDto {
                encoded: encode_norito_hex_prefixed(reason),
                json: norito::json::to_value(reason).unwrap_or(Value::Null),
                message: format_rejection_reason_message(reason),
            }),
        executable_payload: executable_payload(tx.instructions()),
        metadata: metadata_to_json(tx.metadata()),
        nonce: tx.nonce().map(|nonce| nonce.get().into()),
        signature: hex::encode(tx.signature().payload().payload()),
        time_to_live: ttl_to_dto(tx.time_to_live()),
    }
}

fn format_error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();

    while let Some(next) = source {
        let piece = next.to_string();
        if !piece.is_empty() {
            if !message.is_empty() {
                message.push_str(": ");
            }
            message.push_str(&piece);
        }
        source = next.source();
    }

    message
}

fn format_validation_fail_message(fail: &ValidationFail) -> String {
    match fail {
        ValidationFail::InstructionFailed(error) => {
            format!(
                "Instruction execution failed: {}",
                format_instruction_execution_error_message(error)
            )
        }
        _ => fail.to_string(),
    }
}

fn format_instruction_execution_error_message(
    error: &isi::error::InstructionExecutionError,
) -> String {
    match error {
        isi::error::InstructionExecutionError::Find(find_error) => find_error.to_string(),
        isi::error::InstructionExecutionError::Repetition(repetition_error) => {
            repetition_error.to_string()
        }
        _ => error.to_string(),
    }
}

fn format_rejection_reason_message(reason: &TransactionRejectionReason) -> String {
    match reason {
        TransactionRejectionReason::Validation(fail) => {
            format!(
                "Validation failed: {}",
                format_validation_fail_message(fail)
            )
        }
        _ => format_error_chain(reason),
    }
}

pub(crate) fn accounts_page<'world, I>(
    accounts: I,
    aggregates: &ExplorerAggregates,
    domain_filter: Option<&DomainId>,
    definition_filter: Option<&AssetDefinitionId>,
    page: u64,
    per_page: u64,
) -> ExplorerAccountsPage
where
    I: IntoIterator<Item = AccountEntry<'world>>,
{
    let mut items = Vec::new();
    for entry in accounts {
        if let Some(domain) = domain_filter {
            if !aggregates.account_linked_to_domain(entry.id(), domain) {
                continue;
            }
        }
        if let Some(definition) = definition_filter {
            if !aggregates.account_holds_definition(definition, entry.id()) {
                continue;
            }
        }
        let counts = aggregates.account_counters(entry.id());
        items.push(ExplorerAccountDto::from_entry(entry, counts));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerAccountsPage { pagination, items }
}

pub(crate) fn account_counters_from_world(
    world: &impl WorldReadOnly,
    id: &AccountId,
) -> AccountCounters {
    AccountCounters {
        domains: world
            .domains_by_owner()
            .get(id)
            .map_or(0, |domains| saturating_usize_to_u32(domains.len())),
        assets: saturating_usize_to_u32(world.assets_in_account_iter(id).count()),
        nfts: world
            .nfts_by_owner()
            .get(id)
            .map_or(0, |nfts| saturating_usize_to_u32(nfts.len())),
    }
}

pub(crate) fn domain_counters_from_world(
    world: &impl WorldReadOnly,
    id: &DomainId,
) -> DomainCounters {
    let assets = world.domain_asset_definitions().get(id).map_or(0, |defs| {
        saturating_usize_to_u32(
            defs.iter()
                .map(|definition_id| {
                    world
                        .asset_definition_assets()
                        .get(definition_id)
                        .map_or(0, BTreeSet::len)
                })
                .sum::<usize>(),
        )
    });
    DomainCounters {
        accounts: saturating_usize_to_u32(world.accounts_in_domain_iter(id).count()),
        assets,
        nfts: saturating_usize_to_u32(world.nfts_in_domain_iter(id).count()),
    }
}

pub(crate) fn definition_instance_count_from_world(
    world: &impl WorldReadOnly,
    id: &AssetDefinitionId,
) -> u32 {
    world
        .asset_definition_assets()
        .get(id)
        .map_or(0, |assets| saturating_usize_to_u32(assets.len()))
}

fn account_holds_definition_from_world(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> bool {
    world
        .asset_definition_holders()
        .get(definition)
        .map_or(false, |holders| holders.contains(account))
}

pub(crate) fn accounts_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    domain_filter: Option<&'world DomainId>,
    definition_filter: Option<&'world AssetDefinitionId>,
    page: u64,
    per_page: u64,
) -> ExplorerAccountsPage {
    let accounts: Box<dyn Iterator<Item = AccountEntry<'world>> + 'world> =
        if let Some(definition) = definition_filter {
            Box::new(world.asset_definition_holders_iter(definition).filter_map(
                move |account_id| {
                    world
                        .accounts()
                        .get_key_value(account_id)
                        .map(|(id, value)| AccountEntry::new(id, value))
                },
            ))
        } else if let Some(domain) = domain_filter {
            Box::new(world.accounts_in_domain_iter(domain))
        } else {
            Box::new(world.accounts_iter())
        };

    let mut items = Vec::new();
    for entry in accounts {
        if let Some(domain) = domain_filter
            && !world.account_has_alias_domain(entry.id(), domain)
        {
            continue;
        }
        if let Some(definition) = definition_filter
            && !account_holds_definition_from_world(world, definition, entry.id())
        {
            continue;
        }
        let counts = account_counters_from_world(world, entry.id());
        items.push(ExplorerAccountDto::from_entry(entry, counts));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerAccountsPage { pagination, items }
}

pub(crate) fn domains_page<'world, I>(
    domains: I,
    aggregates: &ExplorerAggregates,
    owned_by: Option<&AccountId>,
    page: u64,
    per_page: u64,
) -> ExplorerDomainsPage
where
    I: IntoIterator<Item = &'world Domain>,
{
    let mut items = Vec::new();
    for domain in domains {
        if let Some(owner) = owned_by {
            if domain.owned_by() != owner {
                continue;
            }
        }
        let counts = aggregates.domain_counters(domain.id());
        items.push(ExplorerDomainDto::from_domain(domain, counts));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerDomainsPage { pagination, items }
}

pub(crate) fn domains_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    owned_by: Option<&'world AccountId>,
    page: u64,
    per_page: u64,
) -> ExplorerDomainsPage {
    let domains: Box<dyn Iterator<Item = &'world Domain> + 'world> = if let Some(owner) = owned_by {
        Box::new(world.domains_owned_by_iter(owner))
    } else {
        Box::new(world.domains_iter())
    };

    let mut items = Vec::new();
    for domain in domains {
        if let Some(owner) = owned_by
            && domain.owned_by() != owner
        {
            continue;
        }
        let counts = domain_counters_from_world(world, domain.id());
        items.push(ExplorerDomainDto::from_domain(domain, counts));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerDomainsPage { pagination, items }
}

pub(crate) fn asset_definitions_page<'world, I>(
    definitions: I,
    aggregates: &ExplorerAggregates,
    domain_filter: Option<&DomainId>,
    owner_filter: Option<&AccountId>,
    page: u64,
    per_page: u64,
) -> ExplorerAssetDefinitionsPage
where
    I: IntoIterator<Item = &'world AssetDefinition>,
{
    let mut items = Vec::new();
    for definition in definitions {
        if let Some(domain) = domain_filter
            && definition.id().try_domain() != Some(domain)
        {
            continue;
        }
        if let Some(owner) = owner_filter {
            if definition.owned_by() != owner {
                continue;
            }
        }
        items.push(ExplorerAssetDefinitionDto::from_definition(
            definition, aggregates,
        ));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerAssetDefinitionsPage { pagination, items }
}

pub(crate) fn asset_definitions_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    domain_filter: Option<&'world DomainId>,
    owner_filter: Option<&'world AccountId>,
    page: u64,
    per_page: u64,
) -> ExplorerAssetDefinitionsPage {
    let definitions: Box<dyn Iterator<Item = &'world AssetDefinition> + 'world> =
        if let Some(owner) = owner_filter {
            Box::new(world.asset_definitions_owned_by_iter(owner))
        } else if let Some(domain) = domain_filter {
            Box::new(world.asset_definitions_in_domain_iter(domain))
        } else {
            Box::new(world.asset_definitions_iter())
        };

    let mut items = Vec::new();
    for definition in definitions {
        if let Some(domain) = domain_filter
            && definition.id().try_domain() != Some(domain)
        {
            continue;
        }
        if let Some(owner) = owner_filter
            && definition.owned_by() != owner
        {
            continue;
        }
        items.push(
            ExplorerAssetDefinitionDto::from_definition_with_asset_count(
                definition,
                definition_instance_count_from_world(world, definition.id()),
            ),
        );
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerAssetDefinitionsPage { pagination, items }
}

pub(crate) fn assets_page<'world, I>(
    assets: I,
    owned_by: Option<&AccountId>,
    definition_filter: Option<&AssetDefinitionId>,
    asset_filter: Option<&AssetId>,
    page: u64,
    per_page: u64,
) -> ExplorerAssetsPage
where
    I: IntoIterator<Item = AssetEntry<'world>>,
{
    let mut items = Vec::new();
    for asset in assets {
        if let Some(expected) = asset_filter {
            if asset.id() != expected {
                continue;
            }
        }
        if let Some(account_id) = owned_by {
            if asset.id().account() != account_id {
                continue;
            }
        }
        if let Some(definition_id) = definition_filter {
            if asset.id().definition() != definition_id {
                continue;
            }
        }
        items.push(ExplorerAssetDto::from_entry(asset));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerAssetsPage { pagination, items }
}

pub(crate) fn assets_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    owned_by: Option<&'world AccountId>,
    definition_filter: Option<&'world AssetDefinitionId>,
    asset_filter: Option<&'world AssetId>,
    page: u64,
    per_page: u64,
) -> ExplorerAssetsPage {
    let assets: Box<dyn Iterator<Item = AssetEntry<'world>> + 'world> =
        if let Some(asset_id) = asset_filter {
            Box::new(world.asset(asset_id).ok().into_iter())
        } else if let Some(owner) = owned_by {
            if let Some(definition) = definition_filter {
                Box::new(world.assets_in_account_by_definition_iter(owner, definition))
            } else {
                Box::new(world.assets_in_account_iter(owner))
            }
        } else if let Some(definition) = definition_filter {
            Box::new(world.asset_entries_by_definition_iter(definition))
        } else {
            Box::new(world.assets_iter())
        };
    assets_page(
        assets,
        owned_by,
        definition_filter,
        asset_filter,
        page,
        per_page,
    )
}

pub(crate) fn nfts_page<'world, I>(
    nfts: I,
    owned_by: Option<&AccountId>,
    domain_filter: Option<&DomainId>,
    page: u64,
    per_page: u64,
) -> ExplorerNftsPage
where
    I: IntoIterator<Item = NftEntry<'world>>,
{
    let mut items = Vec::new();
    for nft in nfts {
        if let Some(owner) = owned_by {
            if nft.value().owned_by != *owner {
                continue;
            }
        }
        if let Some(domain) = domain_filter {
            if nft.id().domain() != domain {
                continue;
            }
        }
        items.push(ExplorerNftDto::from_entry(nft));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerNftsPage { pagination, items }
}

pub(crate) fn nfts_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    owned_by: Option<&'world AccountId>,
    domain_filter: Option<&'world DomainId>,
    page: u64,
    per_page: u64,
) -> ExplorerNftsPage {
    let nfts: Box<dyn Iterator<Item = NftEntry<'world>> + 'world> = if let Some(owner) = owned_by {
        Box::new(world.nfts_in_account_iter(owner))
    } else if let Some(domain) = domain_filter {
        Box::new(world.nfts_in_domain_iter(domain))
    } else {
        Box::new(world.nfts_iter())
    };
    nfts_page(nfts, owned_by, domain_filter, page, per_page)
}

pub(crate) fn rwas_page<'world, I>(
    rwas: I,
    owned_by: Option<&AccountId>,
    domain_filter: Option<&DomainId>,
    page: u64,
    per_page: u64,
) -> ExplorerRwasPage
where
    I: IntoIterator<Item = RwaEntry<'world>>,
{
    let mut items = Vec::new();
    for rwa in rwas {
        if let Some(owner) = owned_by {
            if rwa.value().owned_by != *owner {
                continue;
            }
        }
        if let Some(domain) = domain_filter {
            if rwa.id().domain() != domain {
                continue;
            }
        }
        items.push(ExplorerRwaDto::from_entry(rwa));
    }
    items.sort_by(|lhs, rhs| lhs.id.cmp(&rhs.id));
    let (items, pagination) = paginate(items, page, per_page);
    ExplorerRwasPage { pagination, items }
}

pub(crate) fn rwas_page_for_filters<'world>(
    world: &'world impl WorldReadOnly,
    owned_by: Option<&'world AccountId>,
    domain_filter: Option<&'world DomainId>,
    page: u64,
    per_page: u64,
) -> ExplorerRwasPage {
    let rwas: Box<dyn Iterator<Item = RwaEntry<'world>> + 'world> = if let Some(owner) = owned_by {
        Box::new(world.rwas_in_account_iter(owner))
    } else if let Some(domain) = domain_filter {
        Box::new(world.rwas_in_domain_iter(domain))
    } else {
        Box::new(world.rwas_iter())
    };
    rwas_page(rwas, owned_by, domain_filter, page, per_page)
}

pub(crate) fn block_created_at(duration: Duration) -> String {
    duration_to_rfc3339(duration)
}

fn count_rejected_transactions(block: &SignedBlock, external_total: usize) -> u32 {
    if external_total == 0 || !block.has_results() {
        return 0;
    }
    let rejected = block
        .results()
        .take(external_total)
        .filter(|result| result.as_ref().is_err())
        .count();
    saturating_usize_to_u32(rejected)
}

fn saturating_usize_to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeSet, iter, num::NonZeroU32, str::FromStr, time::Duration as StdDuration,
    };

    use iroha_crypto::{Hash, RamLfeBackend, RamLfeVerificationMode, Signature, SignatureOf};
    use iroha_data_model::{
        ChainId, Registrable, ValidationFail,
        account::{AccountDetails, OpaqueAccountId},
        asset::{AssetDefinitionId, AssetId, definition::MintabilityTokens},
        block::{BlockHeader, builder::BlockBuilder},
        common::{Owned, Ref},
        domain::DomainId,
        identifier::{
            IdentifierPolicyId, IdentifierResolutionReceipt, IdentifierResolutionReceiptPayload,
        },
        isi::{Register, Transfer, identifier::ClaimIdentifier},
        metadata::Metadata,
        nexus::{DataSpaceId, UniversalAccountId},
        nft::{NftData, NftId},
        ram_lfe::{
            RamLfeExecutionReceiptPayload, RamLfeOutputOpening, RamLfeOutputOpeningPayload,
            RamLfeProgramId, RamLfeReceiptAttestation,
        },
        rwa::{RwaControlPolicy, RwaData, RwaId, RwaParentRef},
        smart_contract::ContractAddress,
        transaction::{
            error::TransactionRejectionReason,
            executable::{ContractInvocation, Executable},
            signed::{TransactionBuilder, TransactionResultInner},
        },
        trigger::DataTriggerSequence,
    };
    use iroha_primitives::numeric::Quantity;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
    use nonzero_ext::nonzero;

    use super::*;

    fn claim_identifier_receipt() -> IdentifierResolutionReceipt {
        let program_id: RamLfeProgramId = "fi_alias_directory".parse().expect("RAM-LFE program id");
        let opening_payload = RamLfeOutputOpeningPayload {
            program_id: program_id.clone(),
            input_ciphertext_hash: Hash::new(b"claim-input-ciphertext"),
            output_ciphertext_hash: Hash::new(b"claim-output-ciphertext"),
            parameter_digest: Hash::new(b"claim-parameters"),
            evaluation_key_digest: Hash::new(b"claim-evaluation-keys"),
            opened_output_hash: Hash::new(b"claim-opened-output"),
            opened_at_ms: 1_777_777_777_001,
            expires_at_ms: Some(1_777_777_877_000),
        };
        let opening_signature = SignatureOf::try_new(ALICE_KEYPAIR.private_key(), &opening_payload)
            .expect("sign output-opening fixture");
        let payload = IdentifierResolutionReceiptPayload {
            policy_id: "phone#fi_directory"
                .parse::<IdentifierPolicyId>()
                .expect("identifier policy id"),
            execution: RamLfeExecutionReceiptPayload {
                program_id,
                program_digest: Hash::new(b"claim-program"),
                backend: RamLfeBackend::BfvProgrammedSha3_256V1,
                verification_mode: RamLfeVerificationMode::Signed,
                input_ciphertext_hash: Hash::new(b"claim-input-ciphertext"),
                output_ciphertext_hash: Hash::new(b"claim-output-ciphertext"),
                parameter_digest: Hash::new(b"claim-parameters"),
                evaluation_key_digest: Hash::new(b"claim-evaluation-keys"),
                output_hash: Hash::new(b"claim-output"),
                associated_data_hash: Hash::new(b"claim-associated-data"),
                executed_at_ms: 1_777_777_777_000,
                expires_at_ms: Some(1_777_777_877_000),
            },
            opening: RamLfeOutputOpening {
                payload: opening_payload,
                signature: Signature::try_from_bytes(opening_signature.payload())
                    .expect("checked output-opening signature"),
            },
            opaque_id: OpaqueAccountId::from_hash(Hash::new(b"claim-opaque-id")),
            receipt_hash: Hash::new(b"claim-receipt"),
            uaid: UniversalAccountId::from_hash(Hash::new(b"claim-uaid")),
            account_id: BOB_ID.clone(),
        };
        let receipt_signature = SignatureOf::try_new(ALICE_KEYPAIR.private_key(), &payload)
            .expect("sign identifier receipt fixture");
        IdentifierResolutionReceipt {
            payload,
            attestation: RamLfeReceiptAttestation::Signed(
                Signature::try_from_bytes(receipt_signature.payload())
                    .expect("checked receipt signature"),
            ),
        }
    }

    #[test]
    fn instruction_kind_filter_accepts_kagemusha_camelcase_and_snake_case() {
        assert_eq!(
            "KagemushaTopUp"
                .parse::<ExplorerInstructionKind>()
                .expect("Kagemusha top-up kind"),
            ExplorerInstructionKind::KagemushaTopUp
        );
        assert_eq!(
            "kagemusha_top_up"
                .parse::<ExplorerInstructionKind>()
                .expect("Kagemusha top-up kind"),
            ExplorerInstructionKind::KagemushaTopUp
        );
        assert_eq!(
            "KagemushaRedeem"
                .parse::<ExplorerInstructionKind>()
                .expect("Kagemusha redeem kind"),
            ExplorerInstructionKind::KagemushaRedeem
        );
        assert_eq!(
            "kagemusha_redeem"
                .parse::<ExplorerInstructionKind>()
                .expect("Kagemusha redeem kind"),
            ExplorerInstructionKind::KagemushaRedeem
        );
    }

    #[test]
    fn paginate_truncates_correctly() {
        let items = vec![1, 2, 3, 4, 5];
        let (page, meta) = paginate(items, 2, 2);
        assert_eq!(page, vec![3, 4]);
        assert_eq!(meta.page, 2);
        assert_eq!(meta.per_page, 2);
        assert_eq!(meta.total_items, 5);
        assert_eq!(meta.total_pages, 3);
    }

    #[test]
    fn metadata_conversion_handles_entries() {
        let mut metadata = Metadata::default();
        let previous = metadata.insert("key".parse().unwrap(), json::Value::String("value".into()));
        assert!(previous.is_none(), "test metadata should start empty");
        let cloned = metadata_to_json(&metadata);
        match cloned {
            Value::Object(map) => {
                let value = map
                    .get("key")
                    .expect("metadata should contain inserted key");
                assert_eq!(value.as_str(), Some("value"));
            }
            _ => panic!("metadata should serialize into object"),
        }
    }

    #[test]
    fn mintable_label_matches_variants() {
        assert_eq!(mintable_label(Mintable::Infinitely), "Infinitely");
        assert_eq!(mintable_label(Mintable::Once), "Once");
        assert_eq!(mintable_label(Mintable::Not), "Not");
        let tokens = MintabilityTokens::try_new(3).expect("non-zero tokens");
        assert_eq!(mintable_label(Mintable::Limited(tokens)), "Limited(3)");
    }

    #[test]
    fn domain_dto_reflects_counts() {
        let mut domain = iroha_data_model::domain::Domain::new(
            DomainId::try_new("test", "universal").expect("domain name"),
        )
        .build(&ALICE_ID);
        domain.metadata_mut().insert(
            "label".parse().unwrap(),
            json::Value::String("value".into()),
        );
        let counts = DomainCounters {
            accounts: 2,
            assets: 3,
            nfts: 4,
        };
        let dto = ExplorerDomainDto::from_domain(&domain, counts);
        assert_eq!(dto.accounts, 2);
        assert_eq!(dto.assets, 3);
        assert_eq!(dto.nfts, 4);
        assert_eq!(dto.owned_by, ALICE_ID.to_string());
    }

    #[test]
    fn account_dto_omits_redundant_i105_address_field() {
        let details = Owned::new(AccountDetails::new(
            Metadata::default(),
            None,
            None,
            Vec::new(),
        ));
        let account_id = ALICE_ID.clone();
        let entry = Ref::new(&account_id, &details);
        let dto = ExplorerAccountDto::from_entry(
            entry,
            AccountCounters {
                domains: 1,
                assets: 2,
                nfts: 3,
            },
        );
        let expected_id = account_id.to_string();

        assert_eq!(dto.id, expected_id);
        assert_eq!(
            dto.network_prefix,
            iroha_data_model::account::address::chain_discriminant()
        );
        assert_eq!(dto.owned_domains, 1);
        assert_eq!(dto.owned_assets, 2);
        assert_eq!(dto.owned_nfts, 3);

        let payload = norito::json::to_value(&dto).expect("dto json");
        let object = payload
            .as_object()
            .expect("dto should serialize as an object");
        assert_eq!(
            object.get("id").and_then(Value::as_str),
            Some(expected_id.as_str())
        );
        assert!(
            !object.contains_key("i105_address"),
            "explorer account detail should not emit redundant i105_address"
        );
    }

    #[test]
    fn asset_definition_dto_contains_metadata() {
        let def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let mut definition = {
            let __asset_definition_id = def_id.clone();
            iroha_data_model::asset::definition::AssetDefinition::numeric(
                __asset_definition_id.clone(),
            )
            .with_name(__asset_definition_id.name().to_string())
        }
        .build(&ALICE_ID);
        definition.set_mintable(Mintable::Once);
        definition.total_quantity = Quantity::from(100u32);
        definition.metadata_mut().insert(
            "ticker".parse().unwrap(),
            json::Value::String("ROSE".into()),
        );
        let mut aggregates = ExplorerAggregates::default();
        aggregates.definition_instances.insert(def_id.clone(), 7);
        let dto = ExplorerAssetDefinitionDto::from_definition(&definition, &aggregates);
        assert_eq!(dto.mintable, "Once");
        assert_eq!(dto.assets, 7);
        assert_eq!(dto.total_quantity, Quantity::from(100_u32));
        assert!(dto.locked_quantity.is_none());
        assert!(dto.circulating_quantity.is_none());
        assert_eq!(dto.owned_by, ALICE_ID.to_string());
    }

    #[test]
    fn asset_dto_formats_value() {
        let def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let asset_id = AssetId::new(def_id, ALICE_ID.clone());
        let value = Owned::new(Quantity::from(42u32));
        let entry = Ref::new(&asset_id, &value);
        let dto = ExplorerAssetDto::from_entry(entry);
        assert_eq!(dto.id, asset_id.to_string());
        assert_eq!(dto.value, Quantity::from(42_u32));
        assert_eq!(dto.account_id, ALICE_ID.to_string());
    }

    #[test]
    fn nft_dto_includes_metadata() {
        let nft_id: NftId = "rose$wonderland.universal".parse().expect("nft id");
        let mut data = NftData {
            content: Metadata::default(),
            owned_by: ALICE_ID.clone(),
        };
        data.content.insert(
            "artist".parse().unwrap(),
            json::Value::String("Alice".into()),
        );
        let value = Owned::new(data);
        let entry = Ref::new(&nft_id, &value);
        let dto = ExplorerNftDto::from_entry(entry);
        assert_eq!(dto.id, nft_id.to_string());
        assert_eq!(dto.owned_by, ALICE_ID.to_string());
        match dto.metadata {
            Value::Object(map) => {
                assert_eq!(map.get("artist").and_then(Value::as_str), Some("Alice"));
            }
            _ => panic!("metadata should be object"),
        }
    }

    #[test]
    fn block_dto_counts_rejections() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(iter::empty::<iroha_data_model::isi::InstructionBox>())
        .sign(ALICE_KEYPAIR.private_key());
        let header = BlockHeader::new(nonzero!(3_u64), None, None, None, 1_700_000_000_000, 0);
        let mut builder = BlockBuilder::new(header);
        builder.push_transaction(tx);
        builder.push_result(TransactionResultInner::Err(
            TransactionRejectionReason::Validation(ValidationFail::InternalError(
                "boom".to_string(),
            )),
        ));
        let block = builder.build_with_signature(0, ALICE_KEYPAIR.private_key());

        let dto = ExplorerBlockDto::from_block(&block);
        assert_eq!(dto.height, 3);
        assert_eq!(dto.transactions_total, 1);
        assert_eq!(dto.transactions_rejected, 1);
        assert_eq!(dto.created_at, "2023-11-14T22:13:20Z");
        assert!(dto.transactions_hash.is_some());
    }

    #[test]
    fn block_dto_from_hash_only_reports_verified_hash_fields() {
        let prev_hash = HashOf::<BlockHeader>::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([0x11; iroha_crypto::Hash::LENGTH]),
        );
        let hash = HashOf::<BlockHeader>::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
            [0x22; iroha_crypto::Hash::LENGTH],
        ));

        let dto = ExplorerBlockDto::from_hash_only(2, hash, Some(prev_hash));

        assert_eq!(dto.height, 2);
        assert_eq!(dto.hash, hash.to_string());
        assert_eq!(dto.prev_block_hash, Some(prev_hash.to_string()));
        assert_eq!(dto.created_at, "");
        assert_eq!(dto.transactions_hash, None);
        assert_eq!(dto.transactions_rejected, 0);
        assert_eq!(dto.transactions_total, 0);
    }

    #[test]
    fn block_dto_counts_sealed_commitment_entrypoints() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let tx = TransactionBuilder::new(
            chain.clone(),
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .sign(ALICE_KEYPAIR.private_key());
        let reveal_deadline_height = 5;
        let commitment =
            iroha_data_model::transaction::signed::compute_sealed_transaction_commitment(
                &chain,
                &tx,
                [0x41; 32],
                reveal_deadline_height,
            );
        let payload = iroha_data_model::transaction::signed::SealedTransactionCommitmentPayload {
            chain_id: chain,
            authority: ALICE_ID.clone(),
            commitment,
            reveal_after_height: 2,
            reveal_deadline_height,
            nonce: None,
        };
        let sealed_commitment =
            iroha_data_model::transaction::signed::SignedSealedTransactionCommitment::sign(
                payload,
                ALICE_KEYPAIR.private_key(),
            );
        let header = BlockHeader::new(nonzero!(4_u64), None, None, None, 1_700_000_001_000, 0);
        let mut builder = BlockBuilder::new(header);
        builder.push_sealed_transaction_commitment(sealed_commitment);
        builder.push_result(TransactionResultInner::Err(
            TransactionRejectionReason::Validation(ValidationFail::InternalError(
                "boom".to_string(),
            )),
        ));
        let block = builder.build_with_signature(0, ALICE_KEYPAIR.private_key());

        let dto = ExplorerBlockDto::from_block(&block);
        assert_eq!(dto.height, 4);
        assert_eq!(dto.transactions_total, 1);
        assert_eq!(dto.transactions_rejected, 1);
        assert!(dto.transactions_hash.is_some());
    }

    #[test]
    fn timestamp_format_handles_epoch() {
        let formatted = block_created_at(Duration::from_millis(0));
        assert_eq!(formatted, "1970-01-01T00:00:00Z");
    }

    #[test]
    fn network_metrics_json_serializes_valid_timestamp_once() {
        let timestamp = "2026-02-16T17:14:37.843Z";
        let dto = ExplorerNetworkMetricsDto {
            peers: 4,
            domains: 8,
            accounts: 258,
            assets: 17,
            transactions_accepted: 405,
            transactions_rejected: 61,
            block: 422,
            block_created_at: Some(timestamp.to_string()),
            finalized_block: 422,
            avg_commit_time: Some(ExplorerDurationDto { ms: 302 }),
            avg_block_time: Some(ExplorerDurationDto { ms: 877_364 }),
        };

        let bytes = norito::json::to_vec(&dto).expect("metrics dto should serialize");
        let encoded = String::from_utf8(bytes).expect("metrics payload should be utf-8");
        assert!(
            norito::json::from_str::<Value>(&encoded).is_ok(),
            "serialized metrics json must be parseable"
        );
        assert_eq!(
            encoded.matches(timestamp).count(),
            1,
            "timestamp should appear exactly once in serialized payload"
        );
    }

    #[test]
    fn transaction_summary_reflects_status() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(iter::empty::<iroha_data_model::isi::InstructionBox>())
        .sign(ALICE_KEYPAIR.private_key());
        let result = TransactionResult(Ok(DataTriggerSequence::default()));
        let dto = transaction_summary_dto(&tx, 5, &result);
        assert_eq!(dto.block, 5);
        assert_eq!(dto.authority, ALICE_ID.to_string());
        assert_eq!(dto.status, "Committed");
    }

    #[test]
    fn transaction_detail_includes_rejection_reason() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let mut metadata = Metadata::default();
        metadata.insert(
            "purpose".parse().unwrap(),
            json::Value::String("test".into()),
        );
        let mut builder = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(iter::empty::<iroha_data_model::isi::InstructionBox>())
        .with_metadata(metadata);
        builder.set_creation_time(StdDuration::from_millis(1_700_000_000));
        builder
            .set_ttl(StdDuration::from_secs(30))
            .set_nonce(NonZeroU32::new(7).expect("nonce"));
        let tx = builder.sign(ALICE_KEYPAIR.private_key());
        let rejection = TransactionRejectionReason::Validation(ValidationFail::TooComplex);
        let result = TransactionResult(Err(rejection));
        let dto = transaction_detail_dto(&tx, 12, &result);
        assert_eq!(dto.block, 12);
        assert_eq!(dto.status, "Rejected");
        assert_eq!(dto.authority, ALICE_ID.to_string());
        assert_eq!(dto.nonce, Some(7));
        assert!(dto.time_to_live.is_some());
        assert_eq!(
            dto.metadata.get("purpose").and_then(Value::as_str),
            Some("test")
        );
        assert!(dto.rejection_reason.is_some());

        let serialized = json::to_value(dto.rejection_reason.as_ref().expect("rejection reason"))
            .expect("rejection reason dto should serialize");
        match serialized {
            Value::Object(map) => {
                assert!(map.contains_key("encoded"));
                assert!(map.contains_key("message"));
                assert!(!map.contains_key("scale"));
                let message = map
                    .get("message")
                    .and_then(Value::as_str)
                    .expect("message should be serialized as string");
                assert!(
                    message.contains("Validation failed"),
                    "message should include the root rejection reason"
                );
                assert!(
                    message.contains("Operation is too complex"),
                    "message should include the nested validation detail"
                );
            }
            _ => panic!("rejection reason should serialize into object"),
        }
    }

    #[test]
    fn transaction_detail_includes_repetition_error_context_in_message() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(iter::empty::<iroha_data_model::isi::InstructionBox>())
        .sign(ALICE_KEYPAIR.private_key());
        let rejection = TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            isi::error::InstructionExecutionError::Repetition(isi::error::RepetitionError {
                instruction: isi::InstructionType::Register,
                id: iroha_data_model::IdBox::DomainId(
                    DomainId::try_new("acme", "universal").expect("domain id"),
                ),
            }),
        ));
        let result = TransactionResult(Err(rejection));
        let dto = transaction_detail_dto(&tx, 21, &result);

        let message = dto
            .rejection_reason
            .as_ref()
            .map(|reason| reason.message.as_str())
            .expect("rejection message should be present");
        assert!(
            message.contains("Validation failed: Instruction execution failed"),
            "message should preserve validation and instruction context"
        );
        assert!(
            message.contains("acme"),
            "message should include repeated identifier details"
        );
    }

    #[test]
    fn transaction_detail_includes_contract_call_argument_record() {
        let chain: ChainId = "test-chain".parse().expect("valid chain id");
        let contract_address = ContractAddress::derive(0, &ALICE_ID, 1, DataSpaceId::UNIVERSAL)
            .expect("contract address");
        let arguments = vec![0x4b, 0x4f, 0x54, 0x4f];
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::ContractCall(ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: iroha_crypto::Hash::prehashed([0_u8; 32]),
            entrypoint: "contribute".to_string(),
            arguments: Some(
                iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(
                    arguments.clone(),
                )
                .expect("bounded argument fixture"),
            ),
        }))
        .sign(ALICE_KEYPAIR.private_key());
        let result = TransactionResult(Ok(DataTriggerSequence::default()));
        let dto = transaction_detail_dto(&tx, 9, &result);

        assert_eq!(dto.executable, "ContractCall");
        match dto.executable_payload {
            Value::Object(map) => {
                assert_eq!(
                    map.get("contract_address").and_then(Value::as_str),
                    Some(contract_address.as_ref())
                );
                assert_eq!(
                    map.get("entrypoint").and_then(Value::as_str),
                    Some("contribute")
                );
                let encoded = map
                    .get("arguments")
                    .and_then(Value::as_array)
                    .expect("contract argument record should be serialized as bytes");
                let actual = encoded
                    .iter()
                    .map(|value| value.as_u64().expect("argument byte") as u8)
                    .collect::<Vec<_>>();
                assert_eq!(actual, arguments);
            }
            other => panic!("unexpected executable payload: {other:?}"),
        }
    }

    #[test]
    fn batch_executable_payload_preserves_order_and_exact_signed_items() {
        use iroha_data_model::transaction::{
            ExecutableBatchItem, executable::ContractArgumentRecord,
        };

        let instruction: InstructionBox = Register::domain(iroha_data_model::domain::Domain::new(
            DomainId::try_new("batch", "universal").expect("domain id"),
        ))
        .into();
        let instruction_wire_id = instruction_wire_id(&instruction).to_owned();
        let instruction_encoded = hex::encode(instruction.dyn_encode());
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &ALICE_ID,
            9,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let expected_code_hash = Hash::new(b"batch-explorer-code");
        let arguments = vec![0_u8, 127, 255];
        let invocation = ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash,
            entrypoint: "execute_order".to_owned(),
            arguments: Some(
                ContractArgumentRecord::try_new(arguments.clone()).expect("bounded arguments"),
            ),
        };
        let executable = Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(instruction.clone()),
                ExecutableBatchItem::ContractCall(invocation.clone()),
            ]
            .into(),
        );
        let payload = executable_payload(&executable);
        let root = payload.as_object().expect("batch payload");
        assert_eq!(
            root.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "contract_call_count".to_owned(),
                "instruction_count".to_owned(),
                "item_count".to_owned(),
                "items".to_owned(),
            ])
        );
        assert_eq!(root.get("item_count").and_then(Value::as_u64), Some(2));
        assert_eq!(
            root.get("instruction_count").and_then(Value::as_u64),
            Some(1)
        );
        assert_eq!(
            root.get("contract_call_count").and_then(Value::as_u64),
            Some(1)
        );
        let items = root
            .get("items")
            .and_then(Value::as_array)
            .expect("ordered items");
        let native = items[0].as_object().expect("instruction item");
        assert_eq!(
            native.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "encoded".to_owned(),
                "kind".to_owned(),
                "wire_id".to_owned(),
            ])
        );
        assert_eq!(
            native.get("kind").and_then(Value::as_str),
            Some("Instruction")
        );
        assert_eq!(
            native.get("wire_id").and_then(Value::as_str),
            Some(instruction_wire_id.as_str())
        );
        assert_eq!(
            native.get("encoded").and_then(Value::as_str),
            Some(instruction_encoded.as_str())
        );

        let call = items[1].as_object().expect("contract call item");
        assert_eq!(
            call.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from([
                "arguments".to_owned(),
                "contract_address".to_owned(),
                "entrypoint".to_owned(),
                "expected_code_hash".to_owned(),
                "kind".to_owned(),
            ])
        );
        assert_eq!(
            call.get("kind").and_then(Value::as_str),
            Some("ContractCall")
        );
        assert_eq!(
            call.get("contract_address").and_then(Value::as_str),
            Some(contract_address.as_ref())
        );
        assert_eq!(
            call.get("expected_code_hash"),
            Some(&json::to_value(&expected_code_hash).expect("hash json"))
        );
        assert_eq!(
            call.get("entrypoint").and_then(Value::as_str),
            Some("execute_order")
        );
        let actual_arguments = call
            .get("arguments")
            .and_then(Value::as_array)
            .expect("public canonical argument bytes")
            .iter()
            .map(|value| u8::try_from(value.as_u64().expect("byte")).expect("u8"))
            .collect::<Vec<_>>();
        assert_eq!(actual_arguments, arguments);

        let reversed = Executable::Batch(
            vec![
                ExecutableBatchItem::ContractCall(invocation.clone()),
                ExecutableBatchItem::Instruction(instruction),
            ]
            .into(),
        );
        assert_ne!(
            executable_payload(&executable),
            executable_payload(&reversed),
            "reordering signed batch items must change the projection"
        );

        let substituted = Executable::Batch(
            vec![ExecutableBatchItem::ContractCall(ContractInvocation {
                contract_address,
                expected_code_hash: Hash::new(b"substituted-code"),
                entrypoint: "other_entrypoint".to_owned(),
                arguments: Some(
                    ContractArgumentRecord::try_new(vec![255, 127, 0])
                        .expect("bounded substituted arguments"),
                ),
            })]
            .into(),
        );
        assert_ne!(
            executable_payload(&Executable::Batch(
                vec![ExecutableBatchItem::ContractCall(invocation)].into()
            )),
            executable_payload(&substituted),
            "code, entrypoint, or argument substitution must change the projection"
        );
    }

    #[test]
    fn accounts_page_filters_by_domain_and_definition() {
        let def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let mut aggregates = ExplorerAggregates::default();
        aggregates.account_counters.insert(
            ALICE_ID.clone(),
            AccountCounters {
                domains: 1,
                assets: 2,
                nfts: 0,
            },
        );
        aggregates.account_counters.insert(
            BOB_ID.clone(),
            AccountCounters {
                domains: 0,
                assets: 1,
                nfts: 0,
            },
        );
        let mut holders = BTreeSet::new();
        holders.insert(ALICE_ID.clone());
        aggregates
            .definition_holders
            .insert(def_id.clone(), holders);

        let alice_details = Owned::new(AccountDetails::new(
            Metadata::default(),
            None,
            None,
            Vec::new(),
        ));
        let bob_details = Owned::new(AccountDetails::new(
            Metadata::default(),
            None,
            None,
            Vec::new(),
        ));
        let alice_id = ALICE_ID.clone();
        let bob_id = BOB_ID.clone();
        let domain_filter: DomainId =
            DomainId::try_new("wonderland", "universal").expect("domain id");
        aggregates
            .account_domains
            .entry(alice_id.clone())
            .or_default()
            .insert(domain_filter.clone());
        let accounts = vec![
            Ref::new(&alice_id, &alice_details),
            Ref::new(&bob_id, &bob_details),
        ];

        let page = accounts_page(
            accounts,
            &aggregates,
            Some(&domain_filter),
            Some(&def_id),
            1,
            10,
        );
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, alice_id.to_string());
        assert_eq!(page.items[0].owned_assets, 2);
        assert_eq!(page.pagination.total_items, 1);
    }

    #[test]
    fn assets_page_filters_by_owner_and_definition() {
        let rose_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let lily_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "lily".parse().unwrap(),
        );
        let alice_asset_id = AssetId::new(rose_def.clone(), ALICE_ID.clone());
        let bob_asset_id = AssetId::new(lily_def.clone(), BOB_ID.clone());
        let alice_value = Owned::new(Quantity::from(10u32));
        let bob_value = Owned::new(Quantity::from(5u32));

        let owned_page = assets_page(
            vec![
                Ref::new(&alice_asset_id, &alice_value),
                Ref::new(&bob_asset_id, &bob_value),
            ],
            Some(&*ALICE_ID),
            None,
            None,
            1,
            10,
        );
        assert_eq!(owned_page.items.len(), 1);
        assert_eq!(owned_page.items[0].id, alice_asset_id.to_string());

        let definition_page = assets_page(
            vec![
                Ref::new(&alice_asset_id, &alice_value),
                Ref::new(&bob_asset_id, &bob_value),
            ],
            None,
            Some(&lily_def),
            None,
            1,
            10,
        );
        assert_eq!(definition_page.items.len(), 1);
        assert_eq!(definition_page.items[0].id, bob_asset_id.to_string());
    }

    #[test]
    fn assets_page_filters_by_asset_id() {
        let rose_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let alice_asset_id = AssetId::new(rose_def.clone(), ALICE_ID.clone());
        let bob_asset_id = AssetId::new(rose_def, BOB_ID.clone());
        let alice_value = Owned::new(Quantity::from(10u32));
        let bob_value = Owned::new(Quantity::from(5u32));

        let page = assets_page(
            vec![
                Ref::new(&alice_asset_id, &alice_value),
                Ref::new(&bob_asset_id, &bob_value),
            ],
            None,
            None,
            Some(&alice_asset_id),
            1,
            10,
        );
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, alice_asset_id.to_string());
    }

    #[test]
    fn nfts_page_filters_by_owner_and_domain() {
        let nft_alpha: NftId = "alpha$wonderland.universal".parse().expect("nft id");
        let nft_beta: NftId = "beta$garden_of_live_flowers.universal"
            .parse()
            .expect("nft id");
        let mut alpha_data = NftData {
            content: Metadata::default(),
            owned_by: ALICE_ID.clone(),
        };
        alpha_data.content.insert(
            "series".parse().unwrap(),
            json::Value::String("alpha".into()),
        );
        let alpha_value = Owned::new(alpha_data);
        let beta_value = Owned::new(NftData {
            content: Metadata::default(),
            owned_by: BOB_ID.clone(),
        });

        let owner_page = nfts_page(
            vec![
                Ref::new(&nft_alpha, &alpha_value),
                Ref::new(&nft_beta, &beta_value),
            ],
            Some(&*ALICE_ID),
            None,
            1,
            10,
        );
        assert_eq!(owner_page.items.len(), 1);
        assert_eq!(owner_page.items[0].id, nft_alpha.to_string());

        let domain_filter = nft_beta.domain().clone();
        let domain_page = nfts_page(
            vec![
                Ref::new(&nft_alpha, &alpha_value),
                Ref::new(&nft_beta, &beta_value),
            ],
            None,
            Some(&domain_filter),
            1,
            10,
        );
        assert_eq!(domain_page.items.len(), 1);
        assert_eq!(domain_page.items[0].id, nft_beta.to_string());
    }

    #[test]
    fn rwas_page_filters_by_owner_and_domain() {
        let rwa_alpha: RwaId = format!(
            "{}$wonderland.universal",
            iroha_crypto::Hash::prehashed([7; iroha_crypto::Hash::LENGTH])
        )
        .parse()
        .expect("rwa id");
        let rwa_alpha_parent: RwaId = format!(
            "{}$wonderland.universal",
            iroha_crypto::Hash::prehashed([9; iroha_crypto::Hash::LENGTH])
        )
        .parse()
        .expect("rwa parent id");
        let rwa_beta: RwaId = format!(
            "{}$garden_of_live_flowers.universal",
            iroha_crypto::Hash::prehashed([8; iroha_crypto::Hash::LENGTH])
        )
        .parse()
        .expect("rwa id");

        let mut alpha_data = RwaData {
            quantity: "10".parse().unwrap(),
            spec: iroha_primitives::numeric::NumericSpec::integer(),
            primary_reference: "https://example.test/rwa/alpha".to_owned(),
            status: Some("vaulted".parse().unwrap()),
            metadata: Metadata::default(),
            parents: vec![RwaParentRef::new(
                rwa_alpha_parent.clone(),
                Quantity::from(4_u32),
            )],
            controls: RwaControlPolicy::default(),
            owned_by: ALICE_ID.clone(),
            is_frozen: false,
            held_quantity: Quantity::zero(),
        };
        alpha_data.metadata.insert(
            "series".parse().unwrap(),
            json::Value::String("alpha".into()),
        );
        let alpha_value = Owned::new(alpha_data);
        let beta_value = Owned::new(RwaData {
            quantity: "6".parse().unwrap(),
            spec: iroha_primitives::numeric::NumericSpec::integer(),
            primary_reference: "https://example.test/rwa/beta".to_owned(),
            status: None,
            metadata: Metadata::default(),
            parents: Vec::new(),
            controls: RwaControlPolicy::default(),
            owned_by: BOB_ID.clone(),
            is_frozen: true,
            held_quantity: "2".parse().unwrap(),
        });

        let owner_page = rwas_page(
            vec![
                Ref::new(&rwa_alpha, &alpha_value),
                Ref::new(&rwa_beta, &beta_value),
            ],
            Some(&*ALICE_ID),
            None,
            1,
            10,
        );
        assert_eq!(owner_page.items.len(), 1);
        assert_eq!(owner_page.items[0].id, rwa_alpha.to_string());
        assert_eq!(owner_page.items[0].parents.len(), 1);
        assert_eq!(
            owner_page.items[0].parents[0].rwa,
            rwa_alpha_parent.to_string()
        );
        assert_eq!(owner_page.items[0].parents[0].quantity, "4");

        let domain_filter = rwa_beta.domain().clone();
        let domain_page = rwas_page(
            vec![
                Ref::new(&rwa_alpha, &alpha_value),
                Ref::new(&rwa_beta, &beta_value),
            ],
            None,
            Some(&domain_filter),
            1,
            10,
        );
        assert_eq!(domain_page.items.len(), 1);
        assert_eq!(domain_page.items[0].id, rwa_beta.to_string());
        assert_eq!(domain_page.items[0].held_quantity, "2");
        assert!(domain_page.items[0].is_frozen);
    }

    #[test]
    fn instruction_kind_classifies_register_and_transfer() {
        let register = Register::domain(iroha_data_model::domain::Domain::new(
            DomainId::try_new("test", "universal").expect("domain id"),
        ));
        let register_box: InstructionBox = register.into();
        assert_eq!(
            instruction_kind(&register_box),
            ExplorerInstructionKind::Register
        );

        let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        let asset_id = AssetId::new(asset_def.clone(), ALICE_ID.clone());
        let transfer = Transfer::asset_quantity(asset_id, 1u32, BOB_ID.clone());
        let transfer_box: InstructionBox = transfer.into();
        assert_eq!(
            instruction_kind(&transfer_box),
            ExplorerInstructionKind::Transfer
        );
    }

    #[test]
    fn fallback_structured_payload_uses_wire_variant_for_unmapped_isi() {
        let instruction: InstructionBox = iroha_data_model::isi::AddSignatory::new(
            ALICE_ID.clone(),
            ALICE_KEYPAIR.public_key().clone(),
        )
        .into();
        let kind = instruction_kind(&instruction);
        assert_eq!(kind, ExplorerInstructionKind::Custom);

        let dto = instruction_box_dto(&instruction, kind);
        match dto.json {
            Value::Object(mut map) => {
                let payload = map.remove("payload").expect("payload");
                assert_eq!(
                    payload
                        .get("variant")
                        .and_then(Value::as_str)
                        .expect("variant"),
                    "AddSignatory"
                );
                assert!(
                    payload
                        .get("value")
                        .and_then(|value| value.get("wire_id"))
                        .and_then(Value::as_str)
                        .expect("wire_id")
                        .contains("AddSignatory")
                );
            }
            _ => panic!("instruction payload should be a structured object"),
        }
    }

    #[test]
    fn contract_asset_transfer_mandate_payload_is_exact_and_structured() {
        use iroha_data_model::{
            contract_asset_transfer_mandate::ContractAssetTransferMandateIntentV1,
            isi::{
                ExecuteContractAssetTransferMandateV1, RegisterContractAssetTransferMandateV1,
            },
            smart_contract::ContractEntrypointScopeV1,
        };

        let definition = AssetDefinitionId::new(
            DomainId::try_new("cbdc", "universal").expect("domain"),
            "ils".parse().expect("name"),
        );
        let source = AssetId::new(definition, ALICE_ID.clone());
        let contract_address = ContractAddress::derive(
            iroha_data_model::account::address::chain_discriminant(),
            &ALICE_ID,
            1,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let intent = ContractAssetTransferMandateIntentV1 {
            grantor: ALICE_ID.clone(),
            source: source.clone(),
            contract_scope: ContractEntrypointScopeV1 {
                contract_address,
                code_hash: Hash::new(b"explorer-mandate-code"),
                entrypoint: "execute_order".to_owned(),
            },
            allowed_destinations: BTreeSet::from([BOB_ID.clone()]),
            per_use_limit: Quantity::from(6_u32),
            aggregate_limit: Quantity::from(10_u32),
            initial_uses: 3,
            valid_from_ms: 50,
            expires_at_ms: 1_000,
            authorization_digest: Hash::new(b"explorer-owner-authorization"),
            nonce: 17,
        };
        let register = RegisterContractAssetTransferMandateV1::new(intent);
        let mandate_id = register.mandate_id;
        let instruction: InstructionBox = register.into();
        let kind = instruction_kind(&instruction);
        assert_eq!(kind, ExplorerInstructionKind::Custom);
        let dto = instruction_box_dto(&instruction, kind);
        let root = dto.json.as_object().expect("explorer root");
        assert_eq!(root.get("kind").and_then(Value::as_str), Some("Custom"));
        assert_eq!(
            root.get("wire_id").and_then(Value::as_str),
            Some("iroha.contract_asset_transfer_mandate.register.v1")
        );
        let payload = root
            .get("payload")
            .and_then(Value::as_object)
            .expect("typed payload");
        assert_eq!(
            payload.get("variant").and_then(Value::as_str),
            Some("RegisterContractAssetTransferMandateV1")
        );
        let value = payload
            .get("value")
            .and_then(Value::as_object)
            .expect("registration value");
        assert_eq!(
            value.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from(["intent".to_owned(), "mandate_id".to_owned()])
        );
        assert_eq!(
            value.get("mandate_id"),
            Some(&json::to_value(&mandate_id).expect("id json"))
        );
        let intent = value
            .get("intent")
            .and_then(Value::as_object)
            .expect("intent object");
        assert_eq!(
            intent.get("per_use_limit").and_then(Value::as_str),
            Some("6")
        );
        assert_eq!(
            intent.get("aggregate_limit").and_then(Value::as_str),
            Some("10")
        );
        assert_eq!(
            intent
                .get("contract_scope")
                .and_then(Value::as_object)
                .and_then(|scope| scope.get("entrypoint"))
                .and_then(Value::as_str),
            Some("execute_order")
        );

        let evidence_digest = Hash::new(b"explorer-court-order");
        let execute = ExecuteContractAssetTransferMandateV1::new(
            mandate_id,
            source,
            BOB_ID.clone(),
            Quantity::from(4_u32),
            evidence_digest,
            2,
        );
        let instruction: InstructionBox = execute.into();
        let dto = instruction_box_dto(&instruction, instruction_kind(&instruction));
        let value = dto
            .json
            .get("payload")
            .and_then(|payload| payload.get("value"))
            .and_then(Value::as_object)
            .expect("execution value");
        assert_eq!(
            dto.json
                .get("payload")
                .and_then(|payload| payload.get("variant"))
                .and_then(Value::as_str),
            Some("ExecuteContractAssetTransferMandateV1")
        );
        assert_eq!(value.get("amount").and_then(Value::as_str), Some("4"));
        assert_eq!(
            value.get("expected_revision").and_then(Value::as_u64),
            Some(2)
        );
        assert_eq!(
            value.get("evidence_digest"),
            Some(&json::to_value(&evidence_digest).expect("evidence json"))
        );
    }

    #[test]
    fn instruction_dto_uses_wire_variant_for_unmapped_isi_kind() {
        let instruction: InstructionBox = iroha_data_model::isi::AddSignatory::new(
            ALICE_ID.clone(),
            ALICE_KEYPAIR.public_key().clone(),
        )
        .into();
        let kind = instruction_kind(&instruction);
        assert_eq!(kind, ExplorerInstructionKind::Custom);

        let chain: ChainId = "test-chain".parse().expect("chain id");
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(core::iter::once(instruction.clone()))
        .sign(ALICE_KEYPAIR.private_key());
        let result = TransactionResult(Ok(DataTriggerSequence::default()));
        let dto = instruction_dto_with_kind(&tx, 7, &result, &instruction, kind, 0);
        assert_eq!(dto.kind, "AddSignatory");
    }

    #[test]
    fn instruction_box_dto_wraps_payload_and_encoded() {
        let register = Register::domain(iroha_data_model::domain::Domain::new(
            DomainId::try_new("payload", "universal").expect("domain id"),
        ));
        let instruction: InstructionBox = register.into();
        let dto = instruction_box_dto(&instruction, ExplorerInstructionKind::Register);
        assert!(dto.encoded.starts_with("0x"));
        let wire_id = IsiInstruction::id(&*instruction);
        let framed =
            iroha_data_model::isi::frame_instruction_payload(wire_id, &instruction.dyn_encode())
                .expect("registered instruction should frame");
        assert_eq!(
            dto.framed_sha256,
            format!("0x{}", hex::encode(Sha256::digest(framed)))
        );

        let serialized = json::to_value(&dto).expect("instruction box dto should serialize");
        match serialized {
            Value::Object(map) => {
                assert!(map.contains_key("encoded"));
                assert!(map.contains_key("framed_sha256"));
                assert!(!map.contains_key("scale"));
            }
            _ => panic!("instruction box dto should serialize into object"),
        }

        match dto.json {
            Value::Object(map) => {
                assert_eq!(
                    map.get("kind")
                        .and_then(Value::as_str)
                        .expect("kind string"),
                    "Register"
                );
                assert!(map.contains_key("payload"));
                assert!(map.contains_key("wire_id"));
                assert!(map.contains_key("encoded"));
            }
            _ => panic!("instruction payload should serialize into object"),
        }
    }

    #[test]
    fn custom_instruction_payload_preserves_json_body() {
        let mut args = Map::new();
        args.insert("foo".to_string(), Value::from(1_u64));
        let mut root = Map::new();
        root.insert("kind".to_string(), Value::String("Demo".to_string()));
        root.insert("args".to_string(), Value::Object(args));
        let payload = iroha_primitives::json::Json::new(Value::Object(root));
        let custom = CustomInstruction::new(payload);
        let instruction: InstructionBox = custom.into();
        let dto = instruction_box_dto(&instruction, ExplorerInstructionKind::Custom);
        match dto.json {
            Value::Object(mut map) => {
                let kind_value = map.remove("kind").expect("kind string");
                assert_eq!(kind_value.as_str().expect("kind string"), "Custom");
                let payload = map
                    .remove("payload")
                    .expect("payload")
                    .get("value")
                    .cloned()
                    .expect("value key");
                assert!(payload.get("args").is_some());
            }
            _ => panic!("custom payload should be a structured object"),
        }
    }

    #[test]
    fn claim_identifier_projection_exposes_exact_full_typed_receipt() {
        let receipt = claim_identifier_receipt();
        let expected_receipt =
            json::to_value(&receipt).expect("identifier receipt should serialize");
        let instruction: InstructionBox = ClaimIdentifier {
            account: BOB_ID.clone(),
            receipt,
        }
        .into();
        let kind = instruction_kind(&instruction);
        assert_eq!(kind, ExplorerInstructionKind::Custom);

        let dto = instruction_box_dto(&instruction, kind);
        let Value::Object(root) = dto.json else {
            panic!("instruction JSON should be an object");
        };
        assert_eq!(
            root.get("wire_id").and_then(Value::as_str),
            Some("identity::ClaimIdentifier")
        );
        let payload = root
            .get("payload")
            .and_then(Value::as_object)
            .expect("typed ClaimIdentifier payload");
        assert_eq!(
            payload.get("variant").and_then(Value::as_str),
            Some("ClaimIdentifier")
        );
        let value = payload
            .get("value")
            .and_then(Value::as_object)
            .expect("typed ClaimIdentifier value");
        assert_eq!(
            value.keys().cloned().collect::<BTreeSet<_>>(),
            BTreeSet::from(["account".to_owned(), "receipt".to_owned()])
        );
        let expected_account = account_literal::display_literal(&BOB_ID);
        assert_eq!(
            value.get("account").and_then(Value::as_str),
            Some(expected_account.as_str())
        );
        assert_eq!(value.get("receipt"), Some(&expected_receipt));
        assert!(
            !value.contains_key("wire_id") && !value.contains_key("encoded"),
            "the typed value must never degrade to the opaque fallback"
        );
        let receipt_payload = value
            .get("receipt")
            .and_then(|receipt| receipt.get("payload"))
            .and_then(Value::as_object)
            .expect("full receipt payload");
        for field in [
            "policy_id",
            "execution",
            "opening",
            "opaque_id",
            "receipt_hash",
            "uaid",
            "account_id",
        ] {
            assert!(
                receipt_payload.contains_key(field),
                "typed receipt is missing {field}"
            );
        }
    }

    #[test]
    fn sccp_governance_instruction_payload_exposes_exact_typed_action() {
        let action = iroha_data_model::isi::bridge::SccpRouteGovernanceActionV1::Remove(
            iroha_data_model::bridge::SccpRouteKeyV1 {
                lane_id: iroha_data_model::bridge::SccpLaneIdV1 {
                    source: iroha_data_model::bridge::SccpNetworkV1::SolanaTestnet,
                    target: iroha_data_model::bridge::SccpNetworkV1::SoraTaira,
                },
                route_id: "taira_sol_xor".to_owned(),
                asset_key: "xor".to_owned(),
                revision: 1,
            },
        );
        let proposal = iroha_data_model::isi::governance::ProposeSccpRouteGovernance {
            action,
            window: None,
            mode: Some(iroha_data_model::isi::governance::VotingMode::Zk),
        };
        let mut expected = Map::new();
        expected.insert(
            "action".to_owned(),
            json::to_value(&proposal.action).expect("action should serialize"),
        );
        expected.insert(
            "window".to_owned(),
            json::to_value(&proposal.window).expect("window should serialize"),
        );
        expected.insert(
            "mode".to_owned(),
            json::to_value(&proposal.mode).expect("mode should serialize"),
        );
        let instruction: InstructionBox = proposal.into();
        let dto = instruction_box_dto(&instruction, ExplorerInstructionKind::Custom);
        let Value::Object(root) = dto.json else {
            panic!("instruction JSON should be an object");
        };
        assert_eq!(root.get("kind").and_then(Value::as_str), Some("Custom"));
        assert_eq!(
            root.get("wire_id").and_then(Value::as_str),
            Some("iroha_data_model::isi::governance::ProposeSccpRouteGovernance")
        );
        let payload = root
            .get("payload")
            .and_then(Value::as_object)
            .expect("typed payload object");
        assert_eq!(
            payload.get("variant").and_then(Value::as_str),
            Some("ProposeSccpRouteGovernance")
        );
        assert_eq!(payload.get("value"), Some(&Value::Object(expected)));
        let serialized = json::to_json(&root).expect("explorer JSON should serialize");
        assert!(!serialized.contains("private_key"));
        assert!(!serialized.contains("secret"));
        assert!(!serialized.contains("mnemonic"));
    }

    #[test]
    fn instruction_dto_carries_index() {
        let register = Register::domain(iroha_data_model::domain::Domain::new(
            DomainId::try_new("index_test", "universal").expect("domain id"),
        ));
        let instruction = InstructionBox::from(register);
        let chain: ChainId = "test-chain".parse().expect("chain id");
        let tx = TransactionBuilder::new(
            chain,
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(core::iter::once(instruction.clone()))
        .sign(ALICE_KEYPAIR.private_key());
        let result = TransactionResult(Ok(DataTriggerSequence::default()));
        let dto = instruction_dto_with_kind(
            &tx,
            5,
            &result,
            &instruction,
            ExplorerInstructionKind::Register,
            7,
        );
        assert_eq!(dto.index, 7);
    }
}
