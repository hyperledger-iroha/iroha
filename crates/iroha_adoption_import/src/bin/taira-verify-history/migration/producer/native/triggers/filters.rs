//! Decode the donor's exact event selectors. Project only their controller
//! references, preserving enum indices, optional constraints and event masks.
//!
//! All 28 kinds of data selectors are read. The definitions of both releases
//! were compared member by member: only the selectors of accounts, assets and
//! escrows name an account, and every other kind has the same bytes in both.
use super::super::identities::unlisted;
use super::{Checked, TAIRA_DISCRIMINANT};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_data_model::{
    account::{AccountController, AccountId, MULTISIG_POLICY_MAX_ENCODED_BYTES_V1},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    bond::BondId,
    escrow::{AssetEscrowStatus, EscrowId},
    events::{
        EventFilterBox,
        data::{
            DataEventFilter,
            prelude::{
                AccountEventFilter, AccountEventSet, AssetDefinitionEventFilter, AssetEventFilter,
                AssetEventSet, BridgeEventFilter, ConfigurationEventFilter, DomainEventFilter,
                EscrowEventFilter, EscrowEventSet, ExecutorEventFilter, GovernanceEventFilter,
                MusubiEventFilter, NftEventFilter, OracleEventFilter, PeerEventFilter,
                ProofEventFilter, RoleEventFilter, RuntimeUpgradeEventFilter, RwaEventFilter,
                SccpEventFilter, SocialEventFilter, SoradnsDirectoryEventFilter,
                SorafsGatewayEventFilter, SpaceDirectoryEventFilter, TriggerEventFilter,
                VerifyingKeyEventFilter,
            },
        },
        execute_trigger::ExecuteTriggerEventFilter,
        pipeline::PipelineEventFilterBox,
        time::TimeEventFilter,
        trigger_completed::TriggerCompletedEventFilter,
    },
    trigger::TriggerId,
};
use norito::{
    codec::{Decode, Encode},
    json,
};
use std::collections::BTreeMap;

type Map = BTreeMap<String, String>;

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::asset::id::model::AssetId")]
pub(in super::super) struct RetiredAsset {
    pub(in super::super) account: AccountController,
    pub(in super::super) definition: AssetDefinitionId,
    pub(in super::super) scope: AssetBalanceScope,
}

#[derive(Encode, Decode)]
pub(in super::super) struct RetiredAssetFilter {
    pub(super) id_matcher: Option<RetiredAsset>,
    pub(super) asset_definition_matcher: Option<AssetDefinitionId>,
    pub(super) transfer_source_account_matcher: Option<AccountController>,
    pub(super) transfer_destination_account_matcher: Option<AccountController>,
    pub(super) event_set: AssetEventSet,
}

#[derive(Encode, Decode)]
pub(in super::super) struct RetiredAccountFilter {
    pub(super) id_matcher: Option<AccountController>,
    pub(super) event_set: AccountEventSet,
}

#[derive(Encode, Decode)]
pub(in super::super) struct RetiredEscrowFilter {
    escrow_matcher: Option<EscrowId>,
    seller_matcher: Option<AccountController>,
    buyer_matcher: Option<AccountController>,
    status_matcher: Option<AssetEscrowStatus>,
    event_set: EscrowEventSet,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::filters::model::DataEventFilter")]
pub(in super::super) enum RetiredData {
    #[codec(index = 0)]
    Any,
    #[codec(index = 1)]
    Peer(PeerEventFilter),
    #[codec(index = 2)]
    Domain(DomainEventFilter),
    #[codec(index = 3)]
    Account(RetiredAccountFilter),
    #[codec(index = 4)]
    Asset(RetiredAssetFilter),
    #[codec(index = 5)]
    AssetDefinition(AssetDefinitionEventFilter),
    #[codec(index = 6)]
    Nft(NftEventFilter),
    #[codec(index = 7)]
    Rwa(RwaEventFilter),
    #[codec(index = 8)]
    Trigger(TriggerEventFilter),
    #[codec(index = 9)]
    Role(RoleEventFilter),
    #[codec(index = 10)]
    Configuration(ConfigurationEventFilter),
    #[codec(index = 11)]
    Executor(ExecutorEventFilter),
    #[codec(index = 12)]
    Proof(ProofEventFilter),
    #[codec(index = 13)]
    VerifyingKey(VerifyingKeyEventFilter),
    #[codec(index = 14)]
    RuntimeUpgrade(RuntimeUpgradeEventFilter),
    #[codec(index = 15)]
    Soradns(SoradnsDirectoryEventFilter),
    #[codec(index = 16)]
    Sorafs(SorafsGatewayEventFilter),
    #[codec(index = 17)]
    Musubi(MusubiEventFilter),
    #[codec(index = 18)]
    SpaceDirectory(SpaceDirectoryEventFilter),
    #[codec(index = 19)]
    Escrow(RetiredEscrowFilter),
    #[codec(index = 20)]
    Oracle(OracleEventFilter),
    #[codec(index = 21)]
    Social(SocialEventFilter),
    #[codec(index = 22)]
    Bridge(BridgeEventFilter),
    #[codec(index = 23)]
    Governance(GovernanceEventFilter),
    #[codec(index = 24)]
    GameSession(Option<iroha_crypto::Hash>),
    #[codec(index = 25)]
    Sccp(SccpEventFilter),
    #[codec(index = 26)]
    KagemushaLoadCommitted(Option<[u8; 32]>),
    #[codec(index = 27)]
    Bond(Option<BondId>),
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::events::execute_trigger::model::ExecuteTriggerEventFilter"
)]
pub(in super::super) struct RetiredCall {
    trigger_id: Option<TriggerId>,
    authority: Option<AccountController>,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::model::EventFilterBox")]
pub(in super::super) enum RetiredBox {
    #[codec(index = 0)]
    Pipeline(PipelineEventFilterBox),
    #[codec(index = 1)]
    Data(RetiredData),
    #[codec(index = 2)]
    Time(TimeEventFilter),
    #[codec(index = 3)]
    ExecuteTrigger(RetiredCall),
    #[codec(index = 4)]
    TriggerCompleted(TriggerCompletedEventFilter),
}

/// The new ID of an account that a stored selector or instruction names.
///
/// The old release does not ask whether that account exists, so any account can store a trigger
/// that names an account nobody registered. Then the published rule gives the ID, as it does for
/// the rows of `owners::named`. A protocol account of the network keeps its kind, also if nobody
/// registered it. A registered account keeps the ID of the account table. The account that a
/// trigger acts for is not converted here: it must exist.
pub(super) fn account(old: &AccountController, addresses: &Map) -> Checked<AccountId> {
    let key = predecessor_id_bytes(old).map_err(|_| 900u32)?;
    let literal = retired_literal(&key, TAIRA_DISCRIMINANT).map_err(|_| 900u32)?;
    let Some(address) = addresses.get(&literal) else {
        return unlisted(&literal).map_err(|_| 901);
    };
    let new = AccountId::parse_encoded(address).map_err(|_| 902u32)?;
    if &new.to_string() != address {
        return Err(902);
    }
    Ok(new)
}

impl RetiredAsset {
    pub(super) fn project(self, addresses: &Map) -> Checked<AssetId> {
        let account = account(&self.account, addresses)?;
        Ok(AssetId::with_scope(self.definition, account, self.scope))
    }
}

impl RetiredAccountFilter {
    fn project(self, addresses: &Map) -> Checked<AccountEventFilter> {
        let mut filter = AccountEventFilter::new().for_events(self.event_set);
        if let Some(id) = self.id_matcher {
            filter = filter.for_account(account(&id, addresses)?);
        }
        Ok(filter)
    }
}

impl RetiredAssetFilter {
    fn project(self, addresses: &Map) -> Checked<AssetEventFilter> {
        let mut filter = AssetEventFilter::new().for_events(self.event_set);
        if let Some(id) = self.id_matcher {
            filter = filter.for_asset(id.project(addresses)?);
        }
        if let Some(def) = self.asset_definition_matcher {
            filter = filter.for_asset_definition(def);
        }
        if let Some(src) = self.transfer_source_account_matcher {
            filter = filter.for_transfer_source_account(account(&src, addresses)?);
        }
        if let Some(dst) = self.transfer_destination_account_matcher {
            filter = filter.for_transfer_destination_account(account(&dst, addresses)?);
        }
        Ok(filter)
    }
}

impl RetiredEscrowFilter {
    fn project(self, addresses: &Map) -> Checked<EscrowEventFilter> {
        let mut filter = EscrowEventFilter::new().for_events(self.event_set);
        if let Some(id) = self.escrow_matcher {
            filter = filter.for_escrow(id);
        }
        if let Some(seller) = self.seller_matcher {
            filter = filter.for_seller(account(&seller, addresses)?);
        }
        if let Some(buyer) = self.buyer_matcher {
            filter = filter.for_buyer(account(&buyer, addresses)?);
        }
        if let Some(status) = self.status_matcher {
            filter = filter.for_status(status);
        }
        Ok(filter)
    }
}

impl RetiredData {
    pub(super) fn project(self, addresses: &Map) -> Checked<DataEventFilter> {
        use DataEventFilter as New;
        Ok(match self {
            Self::Any => New::Any,
            Self::Peer(filter) => New::Peer(filter),
            Self::Domain(filter) => New::Domain(filter),
            Self::Account(filter) => New::Account(filter.project(addresses)?),
            Self::Asset(filter) => New::Asset(filter.project(addresses)?),
            Self::AssetDefinition(filter) => New::AssetDefinition(filter),
            Self::Nft(filter) => New::Nft(filter),
            Self::Rwa(filter) => New::Rwa(filter),
            Self::Trigger(filter) => New::Trigger(filter),
            Self::Role(filter) => New::Role(filter),
            Self::Configuration(filter) => New::Configuration(filter),
            Self::Executor(filter) => New::Executor(filter),
            Self::Proof(filter) => New::Proof(filter),
            Self::VerifyingKey(filter) => New::VerifyingKey(filter),
            Self::RuntimeUpgrade(filter) => New::RuntimeUpgrade(filter),
            Self::Soradns(filter) => New::Soradns(filter),
            Self::Sorafs(filter) => New::Sorafs(filter),
            Self::Musubi(filter) => New::Musubi(filter),
            Self::SpaceDirectory(filter) => New::SpaceDirectory(filter),
            Self::Escrow(filter) => New::Escrow(filter.project(addresses)?),
            Self::Oracle(filter) => New::Oracle(filter),
            Self::Social(filter) => New::Social(filter),
            Self::Bridge(filter) => New::Bridge(filter),
            Self::Governance(filter) => New::Governance(filter),
            Self::GameSession(session) => New::GameSession(session),
            Self::Sccp(filter) => New::Sccp(filter),
            Self::KagemushaLoadCommitted(receipt) => New::KagemushaLoadCommitted(receipt),
            Self::Bond(bond) => New::Bond(bond),
        })
    }
}

impl RetiredCall {
    fn project(self, addresses: &Map) -> Checked<ExecuteTriggerEventFilter> {
        let mut filter = ExecuteTriggerEventFilter::new();
        if let Some(id) = self.trigger_id {
            filter = filter.for_trigger(id);
        }
        if let Some(owner) = self.authority {
            filter = filter.under_authority(account(&owner, addresses)?);
        }
        Ok(filter)
    }
}

/// Read the Base64 text of one canonical frame of a stored trigger.
///
/// A trigger with a longer text goes to the archive, with this code as the reason.
pub(super) fn exact<T>(raw: &str, error: u32) -> Checked<T>
where
    T: for<'a> norito::NoritoDeserialize<'a> + norito::NoritoSerialize,
{
    if raw.len() > 1 << 20 {
        return Err(903);
    }
    whole(raw, error)
}

/// Read the Base64 text of one canonical frame of any size.
fn whole<T>(raw: &str, error: u32) -> Checked<T>
where
    T: for<'a> norito::NoritoDeserialize<'a> + norito::NoritoSerialize,
{
    let s: String = json::from_str(raw).map_err(|_| error)?;
    let bytes = STANDARD.decode(&s).map_err(|_| error)?;
    let decoded: T = norito::decode_canonical(&bytes).map_err(|_| error)?;
    if json::to_json(&s).map_err(|_| 904u32)? != raw {
        return Err(904);
    }
    Ok(decoded)
}

pub(super) fn action(name: &str, raw: &str, addresses: &Map) -> Checked<Option<String>> {
    let text = match name {
        "data_triggers" => json::to_json(&exact::<RetiredData>(raw, 862)?.project(addresses)?),
        "by_call_triggers" => json::to_json(&exact::<RetiredCall>(raw, 865)?.project(addresses)?),
        "pipeline_triggers" | "time_triggers" => return Ok(None),
        _ => return Err(866),
    }
    .map_err(|_| 905u32)?;
    Ok((text != raw).then_some(text))
}

/// The filter of a trigger that a contract declares.
///
/// The old release limits neither the declaration nor a text in it, for example the name of a
/// referendum. A manifest has no archive of its own for one declaration, so no limit stands here.
/// The limit of the complete table holds.
pub(in super::super) fn historical(raw: &str) -> Checked<RetiredBox> {
    whole::<RetiredBox>(raw, 907)
}

/// Whether a declared filter names an account with a policy that this release cannot hold.
///
/// The old release took policies of any encoded size, and this one refuses to read one above its
/// limit. Such a filter is not damaged: its frame has the right type, length and checksum. It is
/// also longer than the largest policy of this release. Every smaller filter must be readable.
pub(in super::super) fn too_large(raw: &str) -> bool {
    let Some(bytes) = json::from_str::<String>(raw)
        .ok()
        .and_then(|text| STANDARD.decode(text).ok())
    else {
        return false;
    };
    let layout = norito::core::default_encode_flags();
    norito::canonical_frame_payload::<RetiredBox>(&bytes, layout)
        .is_ok_and(|payload| payload.len() > MULTISIG_POLICY_MAX_ENCODED_BYTES_V1)
        && historical(raw).is_err()
}

pub(in super::super) fn manifest(raw: &str, addresses: &Map) -> Checked<EventFilterBox> {
    match historical(raw)? {
        RetiredBox::Pipeline(filter) => Ok(EventFilterBox::Pipeline(filter)),
        RetiredBox::Data(data) => Ok(EventFilterBox::Data(data.project(addresses)?)),
        RetiredBox::Time(filter) => Ok(EventFilterBox::Time(filter)),
        RetiredBox::ExecuteTrigger(call) => {
            Ok(EventFilterBox::ExecuteTrigger(call.project(addresses)?))
        }
        RetiredBox::TriggerCompleted(filter) => Ok(EventFilterBox::TriggerCompleted(filter)),
    }
}
#[cfg(test)]
#[path = "filters/tests.rs"]
pub(in super::super) mod tests;
