//! Genesis-installed list of the accounts that may register triggers
//! (`specs/genesis_bound_node_configuration.md`, "Trigger registration").

use std::sync::LazyLock;

use iroha_primitives::json::Json;
use norito::json;

use super::{CustomParameter, CustomParameterId};
use crate::account::{
    AccountId,
    address::{AccountAddress, map_account_address_json_error},
    reserve_account_literal_json_decode,
};

/// Reserved identifier of the list.
pub const PARAMETER_ID_STR: &str = "trigger_registration_policy_v1";

/// Most accounts one list may name.
pub const MAX_REGISTRARS: usize = 16;

/// The custom-parameter key that holds the JSON array of canonical I105 account literals.
pub fn parameter_id() -> &'static CustomParameterId {
    static ID: LazyLock<CustomParameterId> =
        LazyLock::new(|| PARAMETER_ID_STR.parse().expect("static parameter identity"));
    &ID
}

/// Author the parameter under the manifest's account rendering context.
///
/// # Errors
/// Returns the original checked JSON encoding or allocation error.
pub fn custom_parameter(registrars: &[AccountId]) -> Result<CustomParameter, norito::Error> {
    Ok(CustomParameter::new(
        parameter_id().clone(),
        Json::try_new(registrars.to_vec())?,
    ))
}

/// Read the accounts that may register triggers.
/// Discriminants come from the literals, so replay is independent of local display settings.
///
/// # Errors
/// Rejects a different parameter, anything but an array of canonical account literals, a
/// repeated account and more than [`MAX_REGISTRARS`] accounts.
pub fn registrars(parameter: &CustomParameter) -> Result<Vec<AccountId>, json::Error> {
    let refuse = |reason: &str| json::Error::Message(format!("{PARAMETER_ID_STR} {reason}"));
    if parameter.id() != parameter_id() {
        return Err(refuse("expected"));
    }
    let literals: Vec<String> = json::from_str(parameter.payload().get())?;
    if literals.len() > MAX_REGISTRARS {
        return Err(refuse("names more than 16 accounts"));
    }
    let mut accounts = Vec::with_capacity(literals.len());
    for literal in &literals {
        reserve_account_literal_json_decode(literal)?;
        let account = AccountAddress::parse_precharged_i105(literal, None)
            .and_then(|address| address.to_account_id())
            .map_err(map_account_address_json_error)?;
        if accounts.contains(&account) {
            return Err(refuse("names an account twice"));
        }
        accounts.push(account);
    }
    Ok(accounts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::address::ChainDiscriminantGuard;
    use iroha_crypto::{Algorithm, KeyPair};

    fn account(seed: u8) -> AccountId {
        let key = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap();
        AccountId::new(key.public_key().clone())
    }

    #[test]
    fn lists_roundtrip_across_local_display_contexts() {
        let expected = vec![account(9), account(3)];
        let parameter = {
            let _taira = ChainDiscriminantGuard::enter(369);
            custom_parameter(&expected).unwrap()
        };
        let _other = ChainDiscriminantGuard::enter(753);
        assert_eq!(registrars(&parameter).unwrap(), expected);
        let empty = custom_parameter(&[]).unwrap();
        assert_eq!(empty.payload().get(), "[]");
        assert!(registrars(&empty).unwrap().is_empty());
    }

    #[test]
    fn foreign_malformed_repeated_and_oversized_lists_are_refused() {
        let foreign =
            CustomParameter::new("other".parse().unwrap(), Json::new(Vec::<String>::new()));
        assert!(registrars(&foreign).is_err());
        for invalid in ["null", "42", "{}", r#""""#, "[1]", r#"["merchant@taira"]"#] {
            let parameter =
                CustomParameter::new(parameter_id().clone(), invalid.parse::<Json>().unwrap());
            assert!(registrars(&parameter).is_err(), "{invalid}");
        }
        let twice = custom_parameter(&[account(1), account(1)]).unwrap();
        assert!(registrars(&twice).is_err());
        let limit = u8::try_from(MAX_REGISTRARS).unwrap();
        let full: Vec<_> = (1..=limit).map(account).collect();
        assert_eq!(registrars(&custom_parameter(&full).unwrap()).unwrap(), full);
        let over: Vec<_> = (1..=limit + 1).map(account).collect();
        assert!(registrars(&custom_parameter(&over).unwrap()).is_err());
    }
}
