//! Only committed owners of direct account references may be rewritten.
//! Rates, balances, identities of roles, routing priority, consensus handshake,
//! nonce, activation and owner-generation records remain source-owned.

use super::{Addresses, Checked, TAIRA_DISCRIMINANT, fields, member, replace, write};
use iroha_adoption_import::{decode_retired_literal, retired_controller};
use iroha_data_model::{
    account::AccountId,
    alias_setup::{AccountAliasName, AliasDataspaceBootstrapGrantV1},
    block::consensus::{PublicLaneStakingPolicy, RootFeePolicy, SumeragiRootScope},
    crypto_admission_policy::CryptoAdmissionPolicyV1,
    nexus::DataSpaceRetirementsV1,
    parameter::{
        CustomParameter, Parameters,
        system::{ConsensusHandshakeMetadata, SumeragiConsensusMode, SumeragiNposParameters},
    },
    private_dataspace::PrivateDataspaceAdmissionPolicy,
    sumeragi_lanes::SumeragiLanePolicy,
};
use iroha_primitives::json::Json;
use norito::json::{self, Value};
use std::collections::BTreeSet;

const GAS: &str = "ivm_gas_tech_account_id";

fn at<'a>(data: &'a mut Value, field: &str) -> Checked<&'a mut Value> {
    let Value::Object(map) = data else {
        return Err(1040);
    };
    map.get_mut(field).ok_or(1041)
}

fn array<'a>(data: &'a mut Value, field: &str) -> Checked<&'a mut Vec<Value>> {
    let Value::Array(rows) = at(data, field)? else {
        return Err(1042);
    };
    Ok(rows)
}

fn resolve(old: &str, addresses: &Addresses, code: u32) -> Checked<AccountId> {
    let new = addresses.get(old).ok_or(code)?;
    let account = AccountId::parse_encoded(new).map_err(|_| 1043u32)?;
    if &account.to_string() != new {
        return Err(1044);
    }
    Ok(account)
}

fn bind(value: &mut Value, addresses: &Addresses, code: u32) -> Checked<()> {
    let id = resolve(value.as_str().ok_or(1045u32)?, addresses, code)?;
    *value = json::to_value(&id).map_err(|_| 1046u32)?;
    Ok(())
}

// A predecessor AccountId ordered itself by controller. Check that order
// before reindexing under commitment IDs. Never collapse two authorities.
fn exemptions(rows: &mut Vec<Value>, addresses: &Addresses) -> Checked<()> {
    let mut previous = None;
    let mut targets = BTreeSet::new();
    for row in rows.iter() {
        let old = row.as_str().ok_or(1047u32)?;
        let raw = decode_retired_literal(old, TAIRA_DISCRIMINANT).map_err(|_| 1048u32)?;
        let controller = retired_controller(&raw).map_err(|_| 1048u32)?;
        if previous.as_ref().is_some_and(|p| p >= &controller)
            || !targets.insert(resolve(old, addresses, 1049)?)
        {
            return Err(1050);
        }
        previous = Some(controller);
    }
    *rows = targets
        .iter()
        .map(|id| json::to_value(id).map_err(|_| 1046u32))
        .collect::<Checked<_>>()?;
    Ok(())
}

// The router interprets an alias and a wildcard scope at transaction time.
// Converting either into a fixed owner would quietly change the policy.
fn matcher(value: &mut Value, addresses: &Addresses) -> Checked<()> {
    match value {
        Value::Null => Ok(()),
        Value::String(pattern) if pattern.contains('@') => {
            let canonical = pattern
                .strip_prefix("*@")
                .map(|scope| format!("match@{scope}"));
            let check = canonical.as_deref().unwrap_or(pattern);
            let alias: AccountAliasName = check.parse().map_err(|_| 1051u32)?;
            if alias.to_string() != check {
                return Err(1051);
            }
            Ok(())
        }
        _ => bind(value, addresses, 1052),
    }
}

fn record(key: &str, value: &Value) -> Checked<CustomParameter> {
    let id = key.parse().map_err(|_| 1053u32)?;
    let payload = Json::try_new(value).map_err(|_| 1054u32)?;
    Ok(CustomParameter::new(id, payload))
}

// Use the native constructors for canonical payload comparison. In particular,
// no omitted field, numeric normalization or silently ignored key can survive.
fn checked_payload(key: &str, value: &Value) -> Checked<CustomParameter> {
    let custom = record(key, value)?;
    let actual = match key {
        RootFeePolicy::PARAMETER_ID_STR => {
            let policy = RootFeePolicy::from_custom_parameter(&custom).map_err(|_| 1055u32)?;
            policy
                .validate_for_scope(&SumeragiRootScope::Global)
                .map_err(|_| 1056u32)?;
            policy.into_custom_parameter().map_err(|_| 1057u32)?
        }
        PublicLaneStakingPolicy::PARAMETER_ID_STR => {
            let policy =
                PublicLaneStakingPolicy::from_custom_parameter(&custom).map_err(|_| 1058u32)?;
            policy.into_custom_parameter().map_err(|_| 1059u32)?
        }
        SumeragiLanePolicy::PARAMETER_ID_STR => {
            let policy = SumeragiLanePolicy::from_custom_parameter(&custom)
                .ok_or(1060u32)?
                .map_err(|_| 1060u32)?;
            CustomParameter::new(
                custom.id().clone(),
                Json::try_new(policy).map_err(|_| 1061u32)?,
            )
        }
        DataSpaceRetirementsV1::PARAMETER_ID_STR => {
            let policy = DataSpaceRetirementsV1::from_custom_parameter(&custom)
                .map_err(|_| 1062u32)?
                .ok_or(1062u32)?;
            policy.into_custom_parameter().map_err(|_| 1063u32)?
        }
        GAS => {
            let account: AccountId = json::from_value(value.clone()).map_err(|_| 1064u32)?;
            CustomParameter::new(
                custom.id().clone(),
                Json::try_new(account).map_err(|_| 1064u32)?,
            )
        }
        _ => {
            let grant = AliasDataspaceBootstrapGrantV1::from_custom_parameter(&custom)
                .map_err(|_| 1065u32)?
                .ok_or(1065u32)?;
            CustomParameter::new(
                custom.id().clone(),
                Json::try_new(grant).map_err(|_| 1066u32)?,
            )
        }
    };
    if actual != custom {
        return Err(1067);
    }
    Ok(custom)
}

fn rekey(original: &CustomParameter, addresses: &Addresses) -> Checked<Option<CustomParameter>> {
    let key = original.id().name().as_ref();
    if !matches!(
        key,
        GAS | RootFeePolicy::PARAMETER_ID_STR
            | PublicLaneStakingPolicy::PARAMETER_ID_STR
            | SumeragiLanePolicy::PARAMETER_ID_STR
            | DataSpaceRetirementsV1::PARAMETER_ID_STR
    ) && !AliasDataspaceBootstrapGrantV1::is_parameter_id(original.id())
    {
        return Ok(None);
    }
    let mut payload: Value = json::from_str(original.payload().get()).map_err(|_| 1068u32)?;
    if record(key, &payload)? != *original {
        return Err(1069);
    }
    match key {
        GAS => bind(&mut payload, addresses, 1070)?,
        RootFeePolicy::PARAMETER_ID_STR => {
            bind(at(&mut payload, "fee_sink_account_id")?, addresses, 1071)?;
            bind(
                at(&mut payload, "sponsor_vault_custody_account_id")?,
                addresses,
                1072,
            )?;
            exemptions(
                array(&mut payload, "successful_claim_fee_exempt_authorities")?,
                addresses,
            )?;
        }
        PublicLaneStakingPolicy::PARAMETER_ID_STR => {
            bind(
                at(&mut payload, "stake_escrow_account_id")?,
                addresses,
                1073,
            )?;
            bind(at(&mut payload, "slash_sink_account_id")?, addresses, 1074)?;
        }
        SumeragiLanePolicy::PARAMETER_ID_STR => {
            for row in array(&mut payload, "routes")? {
                matcher(at(row, "account")?, addresses)?;
            }
        }
        DataSpaceRetirementsV1::PARAMETER_ID_STR => {
            for row in array(&mut payload, "retired")? {
                bind(at(row, "owner")?, addresses, 1075)?;
            }
        }
        _ => bind(at(&mut payload, "owner")?, addresses, 1076)?,
    }
    checked_payload(key, &payload).map(Some)
}

fn validate_npos(parameters: &Parameters) -> Checked<()> {
    let custom = parameters.custom();
    let npos = custom
        .get(&SumeragiNposParameters::parameter_id())
        .ok_or(1077u32)?;
    SumeragiNposParameters::from_custom_parameter(npos)
        .map_err(|_| 1078u32)?
        .ok_or(1078u32)?;
    let signed = custom
        .get_by_name("consensus_handshake_meta")
        .ok_or(1079u32)?;
    let meta: ConsensusHandshakeMetadata =
        json::from_str(signed.payload().get()).map_err(|_| 1080u32)?;
    meta.validate().map_err(|_| 1081u32)?;
    if meta.mode != SumeragiConsensusMode::Npos
        || meta.sumeragi_context.root_scope != SumeragiRootScope::Global
        || meta.block_cadence_ms != parameters.sumeragi().block_cadence_ms()
    {
        return Err(1082);
    }
    parameters
        .sumeragi()
        .validate_clock_policy()
        .map_err(|_| 1083u32)?;
    let crypto = custom
        .get_by_name(CryptoAdmissionPolicyV1::PARAMETER_ID_STR)
        .ok_or(1084u32)?;
    CryptoAdmissionPolicyV1::from_payload(crypto.payload()).map_err(|_| 1085u32)?;
    if let Some(private) = custom.get(&PrivateDataspaceAdmissionPolicy::parameter_id()) {
        PrivateDataspaceAdmissionPolicy::from_custom_parameter(private).map_err(|_| 1086u32)?;
    }
    Ok(())
}

fn map_custom(raw: &str, parameters: &Parameters, addresses: &Addresses) -> Checked<String> {
    let table = fields(raw)?;
    if table.len() != parameters.custom().len() {
        return Err(1087);
    }
    let mut edits = Vec::new();
    for original in parameters.custom().values() {
        let id = original.id().name().as_ref();
        let span = table.get(id).ok_or(1088u32)?;
        if let Some(projected) = rekey(original, addresses)? {
            edits.push((span.clone(), write(&projected)?));
        }
    }
    replace(raw, edits)
}

pub(super) fn project(raw: &str, addresses: &Addresses) -> Checked<String> {
    let source: Parameters = json::from_str(raw).map_err(|_| 1089u32)?;
    if write(&source)? != raw {
        return Err(1090);
    }
    validate_npos(&source)?;
    let root = fields(raw)?;
    let before = member(raw, &root, "custom")?;
    let after = map_custom(before, &source, addresses)?;
    let result = replace(raw, vec![(root["custom"].clone(), after)])?;
    let current: Parameters = json::from_str(&result).map_err(|_| 1091u32)?;
    if write(&current)? != result {
        return Err(1092);
    }
    validate_npos(&current)?;
    Ok(result)
}
