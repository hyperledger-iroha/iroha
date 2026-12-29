//! Bring the converted rows of an open table into the storage form of this release.
//!
//! Any account of the original network can write these tables. The converter gives each account
//! its new ID and puts the rows together without their types. This reader knows the types: a
//! member that still holds an account in its old form does not parse here, so a member that the
//! converter forgot refuses the table instead of passing.

use super::{ColdError, json};
use crate::{
    smartcontracts::isi::identifier::isi::validate_phone_retail_policy,
    state::taira_successor::WorldData,
};
use iroha_data_model::{identifier::IdentifierPolicy, ram_lfe::RamLfeProgramPolicy};
use norito::json::{JsonDeserialize, JsonSerialize, Value};

/// One table may fill the whole snapshot. On the original network everybody who has a domain can
/// register an NFT with 16 MB of metadata for a fixed fee, so a lower limit would let a stranger
/// stop the conversion.
const LIMIT: usize = crate::snapshot::TAIRA_SNAPSHOT_BOUND;

fn encode<T: JsonDeserialize + JsonSerialize>(
    field: &'static str,
    input: &str,
    limit: usize,
    _: fn(&WorldData) -> &T,
) -> Result<String, ColdError> {
    if input.is_empty() || input.len() > limit {
        return Err(ColdError::new(296, field));
    }
    let rows = json::from_str::<T>(input).map_err(|_| ColdError::new(297, field))?;
    let native = json::to_json_bounded(&rows, limit).map_err(|_| ColdError::new(298, field))?;
    if native != input {
        // Only the order may differ. No member may be lost, added or written in another way.
        let parse =
            |text: &str| json::from_str::<Value>(text).map_err(|_| ColdError::new(299, field));
        if parse(input)? != parse(&native)? {
            return Err(ColdError::new(299, field));
        }
    }
    Ok(native)
}

/// Read one table with the types of this release and return its canonical storage text.
///
/// The rules that span several tables stay with [`super::inspect`]. This function changes no
/// value and infers no account.
///
/// # Errors
/// Refuses another table (295), an empty or oversized text (296, 298), a row that does not parse
/// (297) and a text that the types would change (299).
pub fn open_table(name: &str, input: &str) -> Result<String, ColdError> {
    open_table_within(name, input, LIMIT)
}

fn open_table_within(name: &str, input: &str, limit: usize) -> Result<String, ColdError> {
    macro_rules! tables {
        ($($field:ident),+ $(,)?) => {
            match name {
                $(stringify!($field) => encode(stringify!($field), input, limit, |world| &world.$field),)+
                _ => Err(ColdError::new(295, "world")),
            }
        };
    }
    tables!(
        domains,
        asset_escrows,
        bonds,
        bond_entitlements,
        contract_code_uploads,
        contract_code_upload_chunks,
        game_sessions,
        identifier_claims,
        identifier_policies,
        ministry_agenda_proposals,
        musubi_pin_outbox_high_waters,
        nft_custody_records,
        nfts,
        ram_lfe_program_policies,
        repo_agreements,
        rwas,
        settlement_receipts,
        vpn_leases,
    )
}

/// Whether a State with this identifier rule opens in this release.
///
/// `program` is the hidden function that the rule names, if the State has it. The check is the
/// one that the restore of a State makes for every rule, also for an inactive one.
#[must_use]
pub fn opens_with_identifier_policy(
    policy: &IdentifierPolicy,
    program: Option<&RamLfeProgramPolicy>,
) -> bool {
    validate_phone_retail_policy(policy, program).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::{
        NetworkId,
        account::{AccountId, address::ChainDiscriminantGuard, protocol_domains},
        musubi::MusubiPinOutboxHighWaterV1,
    };
    use mv::storage::Storage;
    use std::collections::BTreeMap;

    const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

    #[test]
    fn taira_open_tables_keep_the_native_form_and_refuse_other_tables() {
        for table in [
            "domains",
            "asset_escrows",
            "bonds",
            "bond_entitlements",
            "contract_code_uploads",
            "contract_code_upload_chunks",
            "game_sessions",
            "identifier_claims",
            "identifier_policies",
            "ministry_agenda_proposals",
            "musubi_pin_outbox_high_waters",
            "nft_custody_records",
            "nfts",
            "ram_lfe_program_policies",
            "repo_agreements",
            "rwas",
            "settlement_receipts",
            "vpn_leases",
        ] {
            assert_eq!(open_table(table, EMPTY).unwrap(), EMPTY, "{table}");
            assert_eq!(
                open_table(table, r#"{"blocks":{},"revert":{}}"#).unwrap(),
                EMPTY
            );
            assert_eq!(open_table(table, "").unwrap_err().code(), 296);
            assert_eq!(open_table(table, "{}").unwrap_err().code(), 297);
        }
        let other = open_table("smart_contract_state", EMPTY).unwrap_err();
        assert_eq!((other.code(), other.field()), (295, "world"));
    }

    #[test]
    fn taira_open_table_may_fill_the_whole_snapshot() {
        assert_eq!(LIMIT, crate::snapshot::TAIRA_SNAPSHOT_BOUND);
        let within = |limit| open_table_within("nfts", EMPTY, limit);
        assert_eq!(within(EMPTY.len()).unwrap(), EMPTY);
        assert_eq!(within(EMPTY.len() - 1).unwrap_err().code(), 296);
    }

    #[test]
    fn taira_open_identifier_rules_follow_the_restore_check() {
        use iroha_data_model::identifier::{IdentifierNormalization, IdentifierPolicyId};
        let rule = |kind: &str| IdentifierPolicy {
            id: IdentifierPolicyId::new(kind.parse().unwrap(), "retail".parse().unwrap()),
            owner: AccountId::protocol(protocol_domains::ESCROW_CUSTODY, &[&[1]]),
            normalization: IdentifierNormalization::Exact,
            program_id: "mail".parse().unwrap(),
            phone_retail_attestor_public_key: None,
            active: true,
            note: None,
        };
        assert!(opens_with_identifier_policy(&rule("email"), None));
        // A phone number needs its own form, its own function and an attestor.
        assert!(!opens_with_identifier_policy(&rule("phone"), None));
    }

    #[test]
    fn taira_open_tables_refuse_a_member_that_is_no_account_of_this_release() {
        let _chain = ChainDiscriminantGuard::enter(369);
        let account = AccountId::protocol(protocol_domains::ESCROW_CUSTODY, &[&[1]]);
        let row = MusubiPinOutboxHighWaterV1 {
            version: 1,
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"network",
            ))),
            pin_authority: account.clone(),
            session_id: [1; 32],
            revision: 2,
            inventory_digest: [3; 32],
            recorded_at_height: 4,
            transaction_hash: [5; 32],
        };
        let rows = Storage::from_snapshot_parts(
            BTreeMap::from([(account.clone(), row.clone())]),
            BTreeMap::from([(account.clone(), Some(row))]),
        );
        let text = json::to_json(&rows).unwrap();
        let name = "musubi_pin_outbox_high_waters";
        assert_eq!(open_table(name, &text).unwrap(), text);
        // The converter writes the members in the order of their names. The values are the same.
        let sorted = json::to_json(&json::from_str::<Value>(&text).unwrap()).unwrap();
        assert_ne!(sorted, text);
        assert_eq!(open_table(name, &sorted).unwrap(), text);
        // One address in another form, as a key, in the row or in its undo row.
        let account = account.to_string();
        let places: Vec<_> = text.match_indices(&account).map(|(at, _)| at).collect();
        assert_eq!(places.len(), 4);
        for at in places {
            let mut wrong = text.clone();
            wrong.replace_range(at..at + account.len(), "test1");
            let refused = open_table(name, &wrong).unwrap_err();
            assert_eq!((refused.code(), refused.field()), (297, name));
        }
    }
}
