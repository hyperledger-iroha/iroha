//! Deterministic synthetic source chains for SCCP light-client tests (`specs/sccp.md` §11).
//!
//! Compiled under `cfg(test)` and the `test-fixtures` feature only. Each chain signs with the
//! same cryptography and domains the production verifier checks, so tests prove events from
//! local chains (EDR, synthetic TON epochs) through the real light-client code instead of a
//! mock. [`ton_capture`] decodes recorded TON mainnet liteserver answers.

pub mod bsc;
pub mod ethereum;
pub mod solana;
pub mod ton;
pub mod ton_capture;

/// Canonical codec-3 bytes of a deterministic Ed25519 account shared by the SCCP vectors.
///
/// # Panics
/// Panics if a fixture key or its account address cannot be constructed.
#[must_use]
pub fn taira_account(seed: u8) -> Vec<u8> {
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::account::{AccountAddress, AccountId};

    // The first direction has index zero. Give it a distinct nonzero seed.
    let mut material = vec![seed; 32];
    if seed == 0 {
        material[31] = 1;
    }
    let key = KeyPair::try_from_seed(material, Algorithm::Ed25519).expect("fixture key");
    let account = AccountId::new(key.public_key().clone());
    AccountAddress::from_account_id(&account)
        .and_then(|address| address.canonical_bytes())
        .expect("canonical fixture account")
}

#[cfg(test)]
mod tests {
    use iroha_data_model::account::AccountAddress;

    #[test]
    fn fixture_accounts_are_distinct_canonical_commitments() {
        let accounts = [0, 1, 2, 3, 20].map(super::taira_account);
        for (i, bytes) in accounts.iter().enumerate() {
            assert_eq!(bytes.len(), 50);
            assert!(!accounts[..i].contains(bytes));
            let address = AccountAddress::from_canonical_bytes(bytes).expect("fixture address");
            let account = address.to_account_id().expect("fixture account");
            assert_eq!(
                AccountAddress::from_account_id(&account)
                    .and_then(|address| address.canonical_bytes())
                    .unwrap(),
                *bytes
            );
        }
    }
}
