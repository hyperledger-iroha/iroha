//! Decode the donor's exact event selectors. Project only their controller
//! references, preserving enum indices, optional constraints and event masks.
use super::{Checked, TAIRA_DISCRIMINANT};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::{AssetBalanceScope, AssetDefinitionId, AssetId},
    events::{
        EventFilterBox,
        data::{
            DataEventFilter,
            prelude::{AssetEventFilter, AssetEventSet},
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
    id_matcher: Option<RetiredAsset>,
    asset_definition_matcher: Option<AssetDefinitionId>,
    transfer_source_account_matcher: Option<AccountController>,
    transfer_destination_account_matcher: Option<AccountController>,
    event_set: AssetEventSet,
}

#[derive(Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::events::data::filters::model::DataEventFilter")]
pub(in super::super) enum RetiredData {
    #[codec(index = 0)]
    Any,
    #[codec(index = 4)]
    Asset(RetiredAssetFilter),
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

fn account(old: &AccountController, addresses: &Map) -> Checked<AccountId> {
    let key = predecessor_id_bytes(old).map_err(|_| 900u32)?;
    let literal = retired_literal(&key, TAIRA_DISCRIMINANT).map_err(|_| 900u32)?;
    let address = addresses.get(&literal).ok_or(901u32)?;
    let new = AccountId::parse_encoded(address).map_err(|_| 902u32)?;
    if &new.to_string() != address {
        return Err(902);
    }
    Ok(new)
}

impl RetiredData {
    fn project(self, addresses: &Map) -> Checked<DataEventFilter> {
        let old = match self {
            Self::Any => return Ok(DataEventFilter::Any),
            Self::Asset(old) => old,
        };
        let mut filter = AssetEventFilter::new().for_events(old.event_set);
        if let Some(id) = old.id_matcher {
            filter = filter.for_asset(AssetId::with_scope(
                id.definition,
                account(&id.account, addresses)?,
                id.scope,
            ));
        }
        if let Some(def) = old.asset_definition_matcher {
            filter = filter.for_asset_definition(def);
        }
        if let Some(src) = old.transfer_source_account_matcher {
            filter = filter.for_transfer_source_account(account(&src, addresses)?);
        }
        if let Some(dst) = old.transfer_destination_account_matcher {
            filter = filter.for_transfer_destination_account(account(&dst, addresses)?);
        }
        Ok(DataEventFilter::Asset(filter))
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

fn exact<T>(raw: &str, error: u32) -> Checked<T>
where
    T: for<'a> norito::NoritoDeserialize<'a> + norito::NoritoSerialize,
{
    if raw.len() > 1 << 20 {
        return Err(903);
    }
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

pub(in super::super) fn historical(raw: &str) -> Checked<RetiredBox> {
    exact::<RetiredBox>(raw, 907)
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
mod tests;
