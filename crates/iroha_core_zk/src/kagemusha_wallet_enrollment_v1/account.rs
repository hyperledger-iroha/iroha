//! Exact account controller selection for native enrollment signatures.
//!
//! Selecting a public key authenticates neither current account eligibility nor hardware.
//! The original account, including its policy controller, remains the signed identity.

use iroha_crypto::{Algorithm, PublicKey};
use iroha_data_model::account::AccountId;

/// Select only a direct Ed25519 key or the sole key of an exact first-release 1-of-1 policy.
/// The account original is never normalized into a direct-key account or otherwise rewritten.
pub(super) fn account_signer(account: &AccountId) -> Option<&PublicKey> {
    if let Some(key) = account.try_signatory() {
        return (key.algorithm() == Algorithm::Ed25519).then_some(key);
    }
    let policy = account.multisig_policy()?;
    if policy.version() != 1
        || policy.threshold() != 1
        || policy.total_weight() != 1
        || policy.members().len() != 1
    {
        return None;
    }
    let member = &policy.members()[0];
    (member.weight() == 1 && member.public_key().algorithm() == Algorithm::Ed25519)
        .then_some(member.public_key())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::KeyPair;
    use iroha_data_model::{
        account::{MultisigMember, MultisigPolicy},
        kagemusha::kagemusha_wallet_account_digest_v1,
    };

    fn policy(threshold: u16, members: Vec<(PublicKey, u16)>) -> AccountId {
        AccountId::new_multisig(
            MultisigPolicy::new(
                threshold,
                members
                    .into_iter()
                    .map(|(key, weight)| MultisigMember::new(key, weight).unwrap())
                    .collect(),
            )
            .unwrap(),
        )
    }

    #[test]
    fn direct_and_exact_one_member_keep_distinct_original_account_identities() {
        let key = KeyPair::from_seed(vec![43; 32], Algorithm::Ed25519);
        let direct = AccountId::new(key.public_key().clone());
        let wallet = policy(1, vec![(key.public_key().clone(), 1)]);
        assert_eq!(account_signer(&direct), Some(key.public_key()));
        assert_eq!(account_signer(&wallet), Some(key.public_key()));
        assert!(wallet.try_signatory().is_none());
        let direct_bytes = norito::encode_canonical(&direct).unwrap();
        let wallet_bytes = norito::encode_canonical(&wallet).unwrap();
        assert_ne!(direct_bytes, wallet_bytes);
        assert_ne!(
            kagemusha_wallet_account_digest_v1(&direct).unwrap(),
            kagemusha_wallet_account_digest_v1(&wallet).unwrap()
        );
        let decoded: AccountId = norito::decode_canonical_with_limits(
            &wallet_bytes,
            norito::canonical_decode_limits(4096),
        )
        .unwrap();
        assert_eq!(decoded, wallet);
        assert_eq!(norito::encode_canonical(&decoded).unwrap(), wallet_bytes);
    }

    #[test]
    fn weighted_threshold_multi_member_and_non_ed25519_controllers_are_rejected() {
        let a = KeyPair::from_seed(vec![43; 32], Algorithm::Ed25519);
        let b = KeyPair::from_seed(vec![44; 32], Algorithm::Ed25519);
        let other = KeyPair::from_seed(vec![45; 32], Algorithm::Secp256k1);
        for account in [
            policy(1, vec![(a.public_key().clone(), 2)]),
            policy(2, vec![(a.public_key().clone(), 2)]),
            policy(
                1,
                vec![(a.public_key().clone(), 1), (b.public_key().clone(), 1)],
            ),
            policy(
                2,
                vec![(a.public_key().clone(), 1), (b.public_key().clone(), 1)],
            ),
            policy(1, vec![(other.public_key().clone(), 1)]),
            AccountId::new(other.public_key().clone()),
        ] {
            assert!(account_signer(&account).is_none());
        }
    }
}
