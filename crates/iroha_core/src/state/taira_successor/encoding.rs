//! Encode only explicitly rekeyed tables in the native storage writer's order.
//!
//! The predecessor can order account keys differently. A JSON value also
//! loses structure member order. Re-encoding must preserve every normalized
//! value, including the complete rollback image, before a cold restore.
use super::WorldData;
use iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1;
use norito::json::{self, JsonDeserialize, JsonSerialize, Value};
use std::collections::BTreeMap;

const LIMIT: usize = 64 << 20;

/// Check a complete, ordered ledger using the node's reserve, spent-claim,
/// ordinal and credential checks. No row is inserted into a running ledger.
///
/// # Errors
/// Refuses a partial, inconsistent or noncanonical generation.
pub fn wallet_generation(
    rows: &BTreeMap<KagemushaWalletLedgerKeyV1, Vec<u8>>,
) -> Result<(), &'static str> {
    crate::kagemusha_wallet_v1::validate_snapshot(rows.iter(), |key| {
        rows.get(key).map(Vec::as_slice)
    })
    .map_err(|_| "wallet generation refused")
}

fn encode<T: JsonDeserialize + JsonSerialize>(
    input: &str,
    _: fn(&WorldData) -> &T,
) -> Result<String, &'static str> {
    if input.is_empty() || input.len() > LIMIT {
        return Err("invalid owner table length");
    }
    let rows = json::from_str::<T>(input).map_err(|_| "owner table rejected")?;
    let canonical = json::to_json_bounded(&rows, LIMIT).map_err(|_| "owner table overflow")?;
    if canonical != input {
        let parse = |s: &str| json::from_str::<Value>(s).map_err(|_| "invalid owner table");
        if parse(input)? != parse(&canonical)? {
            return Err("owner table changed during native encoding");
        }
    }
    Ok(canonical)
}

/// Turn a table of already converted current identities into a canonical
/// serialized native storage field. No source identity is inferred here.
///
/// # Errors
/// Rejects unsupported stores, unparseable keys, an excessive length or
/// a mismatch between the converted input and its native representation.
pub fn owner_table(name: &str, input: &str) -> Result<String, &'static str> {
    macro_rules! owners {
        ($($field:ident),+ $(,)?) => {
            match name {
                $(stringify!($field) => encode(input, |world| &world.$field),)+
                _ => Err("not a rekeyed owner table"),
            }
        };
    }
    owners!(
        accounts,
        account_controllers,
        account_aliases,
        account_rekey_records,
        account_recovery_policies,
        account_recovery_requests,
        contract_subject_bindings,
        asset_definitions,
        assets,
        asset_metadata,
        tx_sequences,
        domains,
        roles,
        account_roles,
        account_permissions,
        citizens,
        governance_proposals,
        fee_sponsor_programs,
        fee_sponsor_program_revisions,
        fee_sponsor_enrollments,
        fee_sponsor_vaults,
        fee_sponsor_budget_counters,
        provider_owners,
        provider_ingest_completion_authorities,
        pin_manifests,
        replication_orders,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taira_native_wallet_generation_refuses_broken_records() {
        let key = KagemushaWalletLedgerKeyV1::from_parts(1, [1; 32], [2; 32], [0; 32]);
        assert!(wallet_generation(&BTreeMap::from([(key, vec![0])])).is_err());
    }

    #[test]
    fn taira_native_owner_order_matches_storage_and_refuses_changed_schema() {
        for table in [
            "accounts",
            "account_controllers",
            "assets",
            "account_permissions",
            "tx_sequences",
        ] {
            let bytes = owner_table(table, r#"{"blocks":{},"revert":{}}"#).unwrap();
            assert_eq!(bytes, r#"{"revert":{},"blocks":{}}"#);
            assert_eq!(owner_table(table, &bytes).unwrap(), bytes);
            for bad in [
                "",
                "{}",
                r#"{"blocks":{},"revert":{},"extra":true}"#,
                r#"{"blocks":{},"revert":{"invalid":null}}"#,
            ] {
                assert!(owner_table(table, bad).is_err());
            }
        }
        assert!(owner_table("smart_contract_state", r#"{"blocks":{},"revert":{}}"#).is_err());
    }
}
