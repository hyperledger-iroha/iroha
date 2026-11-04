//! Exact one-participant authority handling for detached transaction scaffolds.
//!
//! Inspection is a bounded unsigned-plan operation. Only finalization verifies
//! the supplied signature and returns a transaction with the required bundle.
//! No private key enters this module and no controller or payload is replaced.

use super::{BridgeError, BridgeResult};
use iroha_crypto::{Algorithm, PublicKey, Signature, SignatureOf};
use iroha_data_model::{
    account::AccountId,
    transaction::signed::{
        MultisigSignature, MultisigSignatures, SignedTransaction, TransactionBuilder,
    },
};

fn authority_signer(authority: &AccountId) -> BridgeResult<(&PublicKey, bool)> {
    if let Some(key) = authority.try_signatory() {
        if key.try_algorithm().ok() == Some(Algorithm::Ed25519) {
            return Ok((key, false));
        }
        return Err(BridgeError::DetachedTransactionScaffold);
    }
    let policy = authority
        .multisig_policy()
        .ok_or(BridgeError::DetachedTransactionScaffold)?;
    if policy.version() != 1
        || policy.threshold() != 1
        || policy.total_weight() != 1
        || policy.members().len() != 1
        || policy.members()[0].weight() != 1
        || policy.members()[0].public_key().try_algorithm().ok() != Some(Algorithm::Ed25519)
    {
        return Err(BridgeError::DetachedTransactionScaffold);
    }
    Ok((policy.members()[0].public_key(), true))
}

pub(super) fn validate_scaffold(tx: &SignedTransaction) -> BridgeResult<()> {
    let (signer, wallet) = authority_signer(tx.authority())?;
    match (wallet, tx.multisig_signatures()) {
        // A missing wallet bundle is accepted only as an unsigned scaffold.
        // It cannot pass SignedTransaction::verify_signature or leave finalize
        // without a verified native bundle. Direct signers also have no bundle.
        (_, None) => Ok(()),
        (true, Some(bundle)) if bundle.signatures.len() == 1 => {
            let entry = &bundle.signatures[0];
            if &entry.signer == signer && entry.signature.payload() == tx.signature().0.payload() {
                Ok(())
            } else {
                Err(BridgeError::DetachedTransactionScaffold)
            }
        }
        _ => Err(BridgeError::DetachedTransactionScaffold),
    }
}

pub(super) fn finalize(
    tx: &SignedTransaction,
    public_key: &PublicKey,
    signature: Signature,
) -> BridgeResult<SignedTransaction> {
    validate_scaffold(tx)?;
    let (expected, wallet) = authority_signer(tx.authority())?;
    if expected != public_key {
        return Err(BridgeError::DetachedTransactionSignature);
    }
    let payload = norito::codec::encode_adaptive(tx.payload());
    let builder = TransactionBuilder::decode_payload(&payload)
        .map_err(|_| BridgeError::DetachedTransactionScaffold)?;
    let builder = if wallet {
        builder.with_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
            expected.clone(),
            SignatureOf::from_signature(signature.clone()),
        )]))
    } else {
        builder
    };
    let signed = builder.build_with_signature(signature);
    signed
        .verify_signature()
        .map_err(|_| BridgeError::DetachedTransactionSignature)?;
    Ok(signed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        connect_norito_detached_transaction_scaffold_finalize_ed25519_v1, connect_norito_free,
        inspect_detached_transaction_scaffold,
    };
    use iroha_crypto::{Hash, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::{MultisigMember, MultisigPolicy},
        smart_contract::ContractAddress,
        transaction::{Executable, FeePaymentIntent, executable::ContractInvocation},
    };
    use iroha_model_base::topology::DataSpaceId;
    use iroha_version::codec::EncodeVersioned as _;
    use libc::c_ulong;
    use std::{num::NonZeroU64, ptr, slice, time::Duration};

    fn new_key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("deterministic test-only key")
    }
    fn wallet(key: &KeyPair, threshold: u16, weight: u16) -> AccountId {
        AccountId::new_multisig(
            MultisigPolicy::new(
                threshold,
                vec![MultisigMember::new(key.public_key().clone(), weight).unwrap()],
            )
            .unwrap(),
        )
    }
    fn scaffold(authority: AccountId) -> SignedTransaction {
        let network = NetworkId::from_genesis_hash(
            HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(Hash::new(
                b"detached-one-member-native-structural-test",
            )),
        );
        let contract_address =
            ContractAddress::derive(&network, &authority, 7, DataSpaceId::UNIVERSAL).unwrap();
        let mut builder = TransactionBuilder::new(
            network,
            authority,
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(9_000_000)),
        )
        .with_executable(Executable::ContractCall(ContractInvocation {
            contract_address,
            expected_code_hash: Hash::new(b"detached-one-member-test-code"),
            entrypoint: "pay".to_owned(),
            arguments: None,
        }));
        builder.set_creation_time(Duration::from_millis(1_700_000_000_123));
        builder.set_ttl(Duration::from_millis(60_000));
        let payload = builder.into_payload().unwrap();
        let placeholder =
            Signature::try_new(new_key(0xF1).private_key(), HashOf::new(&payload).as_ref())
                .unwrap();
        TransactionBuilder::from_payload(payload)
            .unwrap()
            .build_with_signature(placeholder)
    }
    fn signature(key: &KeyPair, tx: &SignedTransaction) -> Signature {
        Signature::try_new(key.private_key(), HashOf::new(tx.payload()).as_ref()).unwrap()
    }
    fn attach(tx: &mut SignedTransaction, signer: PublicKey, sig: Signature) {
        tx.set_multisig_signatures(MultisigSignatures::new(vec![MultisigSignature::new(
            signer,
            SignatureOf::from_signature(sig),
        )]));
    }

    #[test]
    fn exact_wallet_plan_finalizes_same_payload_and_primary_bundle() {
        let key = new_key(0x71);
        let tx = scaffold(wallet(&key, 1, 1));
        assert!(tx.verify_signature().is_err());
        inspect_detached_transaction_scaffold(&tx.encode_versioned()).unwrap();
        let signature = signature(&key, &tx);
        let signed = finalize(&tx, key.public_key(), signature.clone()).unwrap();
        signed.verify_signature().unwrap();
        assert_eq!(signed.payload(), tx.payload());
        assert_eq!(signed.authority(), tx.authority());
        assert_eq!(signed.signature().0.payload(), signature.payload());
        let bundle = signed.multisig_signatures().unwrap();
        assert_eq!(bundle.signatures.len(), 1);
        assert_eq!(&bundle.signatures[0].signer, key.public_key());
        assert_eq!(
            bundle.signatures[0].signature.payload(),
            signature.payload()
        );
        inspect_detached_transaction_scaffold(&signed.encode_versioned()).unwrap();
        assert_eq!(
            finalize(&signed, key.public_key(), signature)
                .unwrap()
                .encode_versioned(),
            signed.encode_versioned()
        );
    }

    #[test]
    fn direct_signer_output_is_unchanged_and_never_has_bundle() {
        let key = new_key(0x72);
        let tx = scaffold(AccountId::new(key.public_key().clone()));
        let sig = signature(&key, &tx);
        let expected = TransactionBuilder::from_payload(tx.payload().clone())
            .unwrap()
            .build_with_signature(sig.clone());
        let signed = finalize(&tx, key.public_key(), sig).unwrap();
        assert!(signed.multisig_signatures().is_none());
        assert_eq!(signed.encode_versioned(), expected.encode_versioned());
        signed.verify_signature().unwrap();
    }

    #[test]
    fn wrong_key_signature_and_payload_signature_refuse() {
        let key = new_key(0x73);
        let other = new_key(0x74);
        let tx = scaffold(wallet(&key, 1, 1));
        assert!(finalize(&tx, other.public_key(), signature(&other, &tx)).is_err());
        assert!(finalize(&tx, key.public_key(), signature(&other, &tx)).is_err());
        let changed = scaffold(AccountId::new(key.public_key().clone()));
        assert!(finalize(&tx, key.public_key(), signature(&key, &changed)).is_err());
    }

    #[test]
    fn unsupported_policies_and_changed_bundle_refuse_inspection() {
        let key = new_key(0x75);
        for (threshold, weight) in [(1, 2), (2, 2)] {
            let tx = scaffold(wallet(&key, threshold, weight));
            assert!(inspect_detached_transaction_scaffold(&tx.encode_versioned()).is_err());
        }
        let mut tx = scaffold(wallet(&key, 1, 1));
        attach(
            &mut tx,
            key.public_key().clone(),
            Signature::from_bytes(&[0x11; 64]),
        );
        assert!(validate_scaffold(&tx).is_err());
        let mut tx = scaffold(wallet(&key, 1, 1));
        let primary = Signature::from_bytes(tx.signature().0.payload());
        attach(&mut tx, new_key(0x76).public_key().clone(), primary);
        assert!(validate_scaffold(&tx).is_err());
        let mut direct = scaffold(AccountId::new(key.public_key().clone()));
        let primary = Signature::from_bytes(direct.signature().0.payload());
        attach(&mut direct, key.public_key().clone(), primary);
        assert!(validate_scaffold(&direct).is_err());
        let mut empty = scaffold(wallet(&key, 1, 1));
        empty.set_multisig_signatures(MultisigSignatures::new(Vec::new()));
        assert!(validate_scaffold(&empty).is_err());
    }

    #[test]
    fn ffi_wallet_finalizer_uses_native_bundle_and_original_payload() {
        let key = new_key(0x77);
        let tx = scaffold(wallet(&key, 1, 1));
        let bytes = tx.encode_versioned();
        let signature = signature(&key, &tx);
        let raw_key = key.public_key().to_bytes().1;
        let mut signed_ptr = ptr::null_mut();
        let mut signed_len = 0;
        let mut json_ptr = ptr::null_mut();
        let mut json_len = 0;
        let status = unsafe {
            connect_norito_detached_transaction_scaffold_finalize_ed25519_v1(
                bytes.as_ptr(),
                bytes.len() as c_ulong,
                raw_key.as_ptr(),
                raw_key.len() as c_ulong,
                signature.payload().as_ptr(),
                64,
                &mut signed_ptr,
                &mut signed_len,
                &mut json_ptr,
                &mut json_len,
            )
        };
        assert_eq!(status, 0);
        let signed_bytes =
            unsafe { slice::from_raw_parts(signed_ptr, signed_len as usize) }.to_vec();
        let json = unsafe { slice::from_raw_parts(json_ptr, json_len as usize) }.to_vec();
        connect_norito_free(signed_ptr);
        connect_norito_free(json_ptr);
        let signed = crate::decode_signed_transaction(&signed_bytes).unwrap();
        signed.verify_signature().unwrap();
        assert_eq!(signed.payload(), tx.payload());
        assert!(signed.multisig_signatures().is_some());
        assert!(!json.is_empty());
    }
}
