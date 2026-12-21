//! Direct signing of exact transaction payloads by a bound account.

use iroha_crypto::KeyPair;
use iroha_data_model::{
    NetworkId,
    account::{AccountId, SignerKeyError},
    transaction::{SignedTransaction, TransactionBuilder, TransactionDomain, TransactionPayload},
};

use crate::TransactionSigningError;

pub(crate) fn check_transaction_binding(
    network: NetworkId,
    authority: &AccountId,
    key_pair: &KeyPair,
    payload: &TransactionPayload,
) -> crate::Result<()> {
    if payload.domain != TransactionDomain::Network(network) {
        return Err(TransactionSigningError::NetworkMismatch {
            expected: network,
            actual: payload.domain,
        }
        .into());
    }
    if payload.authority() != authority {
        return Err(TransactionSigningError::AuthorityMismatch {
            expected: authority.clone(),
            actual: payload.authority.clone(),
        }
        .into());
    }
    // A canonical account commitment does not disclose a public key. Check
    // the context's actual key against it before using any signing authority.
    authority
        .bind_signer_key(key_pair.public_key())
        .map_err(|error| match error {
            SignerKeyError::NotSingleKey(_) => TransactionSigningError::AuthorityNotDirect {
                authority: authority.clone(),
            },
            _ => TransactionSigningError::KeyMismatch {
                expected: authority.clone(),
                actual: key_pair.public_key().clone(),
            },
        })?;
    Ok(())
}

/// Sign an exact ordinary payload with the single key bound to its authority.
///
/// Only initial preparation supplies defaults. Signing preserves every input
/// field, including the lifetime, nonce and any proof attachments.
///
/// # Errors
/// Returns the original binding, structural or cryptographic signing failure.
pub fn sign_transaction(
    network: NetworkId,
    authority: &AccountId,
    key_pair: &KeyPair,
    payload: TransactionPayload,
) -> crate::Result<SignedTransaction> {
    check_transaction_binding(network, authority, key_pair, &payload)?;
    TransactionBuilder::from_payload(payload)
        .map_err(|source| TransactionSigningError::InvalidPayload { source })?
        .try_sign(key_pair.private_key())
        .map_err(|source| TransactionSigningError::Signature { source })
        .map_err(crate::Error::from)
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, time::Duration};

    use iroha_crypto::{Hash, HashOf};
    use iroha_data_model::transaction::FeePaymentIntent;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};

    use super::*;
    use crate::Error::TransactionSigning;

    #[test]
    fn exact_signing_preserves_defaults_overrides_and_binding_errors() {
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"payment-signing",
        )));
        let mut builder = TransactionBuilder::new(
            network,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        );
        builder
            .set_nonce(NonZeroU32::MIN)
            .set_ttl(Duration::from_secs(41));
        let payload = builder.into_payload().unwrap();
        let sign = |payload| sign_transaction(network, &ALICE_ID, &ALICE_KEYPAIR, payload);
        let signed = sign(payload.clone()).unwrap();
        assert_eq!(signed.payload(), &payload);
        signed.verify_signature().unwrap();

        let mut invalid = payload.clone();
        invalid.domain = TransactionDomain::Genesis;
        assert!(matches!(
            sign(invalid),
            Err(TransactionSigning(
                TransactionSigningError::NetworkMismatch { .. }
            ))
        ));
        assert!(matches!(
            sign_transaction(network, &BOB_ID, &BOB_KEYPAIR, payload.clone()),
            Err(TransactionSigning(
                TransactionSigningError::AuthorityMismatch { .. }
            ))
        ));
        assert!(matches!(
            sign_transaction(network, &ALICE_ID, &BOB_KEYPAIR, payload.clone()),
            Err(TransactionSigning(
                TransactionSigningError::KeyMismatch { .. }
            ))
        ));
        let mut expired = payload;
        expired.time_to_live_ms = None;
        assert!(matches!(
            sign(expired),
            Err(TransactionSigning(
                TransactionSigningError::InvalidPayload { .. }
            ))
        ));
    }
}
