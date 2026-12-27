//! Genesis-only test-network operator for SCCP governance (§4.14.8).

use std::sync::LazyLock;

use iroha_primitives::json::Json;
use norito::json;

use super::{CustomParameter, CustomParameterId};
use crate::account::{
    AccountId,
    address::{AccountAddress, map_account_address_json_error},
    reserve_account_literal_json_decode,
};

/// Reserved identifier for the optional genesis operator.
pub const PARAMETER_ID_STR: &str = "sccp_test_network_operator";

/// The existing custom-parameter key that holds the operator's JSON account ID.
pub fn parameter_id() -> &'static CustomParameterId {
    static ID: LazyLock<CustomParameterId> =
        LazyLock::new(|| PARAMETER_ID_STR.parse().expect("static parameter identity"));
    &ID
}

/// Author the genesis parameter under the manifest's account rendering context.
///
/// # Errors
/// Returns the original checked JSON encoding or allocation error.
pub fn custom_parameter(account: &AccountId) -> Result<CustomParameter, norito::Error> {
    Ok(CustomParameter::new(
        parameter_id().clone(),
        Json::try_new(account)?,
    ))
}

/// Read the domainless operator identity from its signed canonical I105 literal.
/// The discriminant comes from the literal so replay is independent of local display settings.
///
/// # Errors
/// Rejects a different parameter, malformed JSON or a noncanonical account literal.
pub fn account_id(parameter: &CustomParameter) -> Result<AccountId, json::Error> {
    if parameter.id() != parameter_id() {
        return Err(json::Error::Message(
            "expected sccp_test_network_operator".into(),
        ));
    }
    let literal: String = json::from_str(parameter.payload().get())?;
    reserve_account_literal_json_decode(&literal)?;
    AccountAddress::parse_precharged_i105(&literal, None)
        .and_then(|address| address.to_account_id())
        .map_err(map_account_address_json_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::address::ChainDiscriminantGuard;
    use iroha_crypto::{Algorithm, KeyPair};

    #[test]
    fn genesis_account_roundtrips_across_local_display_contexts() {
        let key = KeyPair::try_from_seed(vec![9; 32], Algorithm::Ed25519).unwrap();
        let account = AccountId::new(key.public_key().clone());
        let parameter = {
            let _taira = ChainDiscriminantGuard::enter(369);
            let parameter = custom_parameter(&account).unwrap();
            assert_eq!(parameter.id().name().as_ref(), PARAMETER_ID_STR);
            assert_eq!(parameter.payload().get(), &json::to_json(&account).unwrap());
            parameter
        };
        let _other = ChainDiscriminantGuard::enter(753);
        assert_eq!(account_id(&parameter).unwrap(), account);
        let foreign = CustomParameter::new("other".parse().unwrap(), parameter.payload().clone());
        assert!(account_id(&foreign).is_err());
        for invalid in ["null", "42", "{}", r#""merchant@taira""#] {
            let parameter =
                CustomParameter::new(parameter_id().clone(), invalid.parse::<Json>().unwrap());
            assert!(account_id(&parameter).is_err(), "{invalid}");
        }
    }
}
