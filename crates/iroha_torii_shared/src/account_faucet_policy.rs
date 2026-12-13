//! Public faucet identity and issuance policy, discovered separately from prepared transactions.

use iroha_crypto::PublicKey;
use iroha_data_model::{
    NetworkId,
    account::{AccountId, SignerKeyError},
    asset::AssetDefinitionId,
};
use iroha_primitives::numeric::Quantity;
use norito::derive::{JsonDeserialize, JsonSerialize};

/// Maximum canonical public faucet policy response body.
///
/// It admits `authority_public_key`, whose JSON form reaches about 16.5 KB for
/// the SM2 ceiling (`specs/account_id_commitment.md`, caps table).
pub const ACCOUNT_FAUCET_POLICY_MAX_BYTES: usize = 24 * 1024;

/// Operator-configured faucet policy bound to one exact genesis and address profile.
///
/// Clients obtain this through their trusted network endpoint before preparing a claim. They
/// retain the policy independently and require the prepared envelope to match it exactly.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct AccountFaucetAdvertisement {
    /// First-release policy schema.
    pub schema_version: u16,
    /// Exact genesis-derived signing identity.
    pub network_id: NetworkId,
    /// Canonical account address discriminant.
    pub network_prefix: u16,
    /// Account whose funds and signature authorize each claim, including its transaction fees.
    pub authority: AccountId,
    /// Key of `authority`. It is not signed: clients retain the advertisement,
    /// pin `authority`, and require `AccountId::new(authority_public_key) ==
    /// authority` before a prepared claim envelope verifies under it
    /// (`specs/account_id_commitment.md` section 6.2).
    pub authority_public_key: PublicKey,
    /// Resolved canonical asset definition issued by this faucet.
    pub asset_definition_id: AssetDefinitionId,
    /// Exact positive quantity transferred by each claim.
    pub amount: Quantity,
}

impl AccountFaucetAdvertisement {
    /// [`Self::authority_public_key`], once `AccountId::new` of it is
    /// [`Self::authority`] (`specs/account_id_commitment.md` section 6.2).
    ///
    /// # Errors
    /// [`SignerKeyError`] when the authority is not a single-key account or the
    /// carried key is not its key.
    pub fn bound_authority_public_key(&self) -> Result<&PublicKey, SignerKeyError> {
        self.authority.bind_signer_key(&self.authority_public_key)
    }
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};

    use super::*;

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("deterministic key")
    }

    fn advertisement(authority: &KeyPair, carried: &KeyPair) -> AccountFaucetAdvertisement {
        AccountFaucetAdvertisement {
            schema_version: 1,
            network_id: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                b"faucet-advertisement",
            ))),
            network_prefix: 369,
            authority: AccountId::new(authority.public_key().clone()),
            authority_public_key: carried.public_key().clone(),
            asset_definition_id: "4rPeAP6jAjiLVZThZYwwPRBuQagt"
                .parse()
                .expect("canonical asset definition"),
            amount: "5".parse().expect("positive amount"),
        }
    }

    #[test]
    fn authority_key_binds_its_authority() {
        let authority = key(0x61);
        let policy = advertisement(&authority, &authority);
        assert_eq!(
            policy.bound_authority_public_key(),
            Ok(authority.public_key())
        );
    }

    #[test]
    fn forged_authority_key_is_refused_by_its_binding() {
        let policy = advertisement(&key(0x61), &key(0x7f));
        assert_eq!(
            policy.bound_authority_public_key(),
            Err(SignerKeyError::KeyMismatch)
        );
    }

    #[test]
    fn faucet_advertisement_fits_the_sm2_key_ceiling() {
        let distid = "x".repeat(usize::from(u16::MAX) / 8);
        let private = iroha_crypto::Sm2PrivateKey::from_seed(&distid, b"faucet-sm2")
            .expect("maximum SM2 distinguishing identifier");
        let payload = iroha_crypto::sm::encode_sm2_public_key_payload(
            &distid,
            &private.public_key().to_sec1_bytes(false),
        )
        .expect("SM2 payload");
        assert_eq!(payload.len(), iroha_crypto::MAX_PUBLIC_KEY_PAYLOAD_BYTES);
        let public = PublicKey::from_bytes(Algorithm::Sm2, &payload).expect("SM2 faucet key");
        let other = key(0x61);
        let policy = AccountFaucetAdvertisement {
            authority: AccountId::new(public.clone()),
            authority_public_key: public,
            ..advertisement(&other, &other)
        };
        let text = norito::json::to_json(&policy).expect("encode faucet advertisement");
        println!("SM2 faucet advertisement: {} UTF-8 bytes", text.len());
        assert!(text.len() <= ACCOUNT_FAUCET_POLICY_MAX_BYTES);
        let decoded: AccountFaucetAdvertisement =
            norito::json::from_str(&text).expect("decode faucet advertisement");
        assert_eq!(decoded, policy);
        assert_eq!(
            decoded.bound_authority_public_key(),
            Ok(&policy.authority_public_key)
        );
    }

    #[test]
    fn json_carries_the_authority_key_after_the_authority() {
        let authority = key(0x61);
        let policy = advertisement(&authority, &authority);
        let text = norito::json::to_json(&policy).expect("encode advertisement");
        let authority_at = text.find("\"authority\":").expect("authority field");
        let key_at = text
            .find("\"authority_public_key\":")
            .expect("authority key field");
        let asset_at = text
            .find("\"asset_definition_id\":")
            .expect("asset definition field");
        assert!(authority_at < key_at && key_at < asset_at);
        assert!(text.len() <= ACCOUNT_FAUCET_POLICY_MAX_BYTES);
        let decoded: AccountFaucetAdvertisement =
            norito::json::from_str(&text).expect("decode advertisement");
        assert_eq!(decoded, policy);
        let key_json = norito::json::to_json(&policy.authority_public_key).expect("key JSON");
        let without_key = text.replace(&format!(",\"authority_public_key\":{key_json}"), "");
        assert_ne!(without_key, text);
        assert!(norito::json::from_str::<AccountFaucetAdvertisement>(&without_key).is_err());
    }
}
