//! Exact object-key owners for the separately installed institutional tables.
//! Tuple ordering and borrowed tuple lookup are preserved. These new definitions do
//! not alter any baseline key codec or accept alternate JSON snapshot spellings.

use std::{borrow::Borrow, ops::Deref};

use iroha_crypto::Hash;
use iroha_data_model::account::AccountId;
use norito::json::{self, JsonKeyCodec, JsonObjectKeyOwned};

macro_rules! key_type {
    ($name:ident, $tail:ty, $schema:literal, $docs:literal) => {
        #[doc = $docs]
        #[derive(
            Debug,
            Clone,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            norito::NoritoSerialize,
            norito::NoritoDeserialize,
            norito::NoritoSchema,
        )]
        #[norito_schema(name = $schema)]
        pub struct $name {
            components: (AccountId, $tail),
        }
        impl $name {
            /// Construct a typed key; the retained record owner validates its semantic join.
            pub fn new(account: AccountId, occurrence: $tail) -> Self {
                Self {
                    components: (account, occurrence),
                }
            }
            /// Borrow the exact original tuple in native account/occurrence order.
            pub fn as_tuple(&self) -> &(AccountId, $tail) {
                &self.components
            }
        }
        impl From<(AccountId, $tail)> for $name {
            fn from(components: (AccountId, $tail)) -> Self {
                Self { components }
            }
        }
        impl Borrow<(AccountId, $tail)> for $name {
            fn borrow(&self) -> &(AccountId, $tail) {
                self.as_tuple()
            }
        }
        impl Deref for $name {
            type Target = (AccountId, $tail);
            fn deref(&self) -> &Self::Target {
                self.as_tuple()
            }
        }
    };
}
key_type!(
    InstitutionalProposalKeyV1,
    [u8; 32],
    "iroha_core::institutional_fee::InstitutionalProposalKeyV1",
    "Canonical payer and exact proposal identity for retained institutional consent."
);
key_type!(
    InstitutionalReceiptKeyV1,
    u64,
    "iroha_core::institutional_fee::InstitutionalReceiptKeyV1",
    "Canonical payer and positive receipt sequence for institutional fee history."
);

fn account_and_tail(encoded: &str) -> Result<(AccountId, &str), json::Error> {
    let (account, tail) = encoded.rsplit_once('|').ok_or_else(|| {
        json::Error::Message("institutional key requires canonical-account|occurrence".into())
    })?;
    // Keep native resource-limit refusal intact. Display equality additionally excludes
    // alternate network prefixes accepted by the general human account-literal reader.
    let parsed = AccountId::from_json_key_text(account)?;
    if parsed.to_string() != account {
        return Err(json::Error::Message(
            "noncanonical institutional account key".into(),
        ));
    }
    Ok((parsed, tail))
}

impl JsonKeyCodec for InstitutionalProposalKeyV1 {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&format!("{}|{}", self.0, hex::encode(self.1)), out);
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (account, tail) = account_and_tail(encoded)?;
        if tail.len() != 64
            || !tail
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(json::Error::Message(
                "institutional proposal key requires lowercase 32-byte hash".into(),
            ));
        }
        let hash: [u8; 32] = hex::decode(tail)
            .map_err(|_| json::Error::Message("invalid proposal key hash".into()))?
            .try_into()
            .map_err(|_| json::Error::Message("invalid proposal key hash length".into()))?;
        if Hash::from_marked_bytes(hash).is_none() {
            return Err(json::Error::Message(
                "institutional proposal key hash lacks native marker".into(),
            ));
        }
        Ok(Self::new(account, hash))
    }
}
impl JsonKeyCodec for InstitutionalReceiptKeyV1 {
    fn encode_json_key(&self, out: &mut String) {
        json::write_json_string(&format!("{}|{}", self.0, self.1), out);
    }
    fn decode_json_key(encoded: &str) -> Result<Self, json::Error> {
        let (account, tail) = account_and_tail(encoded)?;
        let sequence = tail
            .parse::<u64>()
            .map_err(|_| json::Error::Message("invalid institutional receipt sequence".into()))?;
        if sequence == 0 || sequence.to_string() != tail {
            return Err(json::Error::Message(
                "institutional receipt sequence must be canonical positive decimal".into(),
            ));
        }
        Ok(Self::new(account, sequence))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use mv::storage::{Storage, StorageReadOnly};
    use std::collections::BTreeMap;

    fn payer() -> AccountId {
        AccountId::new(
            KeyPair::from_seed(vec![61; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        )
    }
    #[test]
    fn institutional_snapshot_keys_roundtrip_current_and_undo_with_strict_spelling() {
        let account = payer();
        let proposal = InstitutionalProposalKeyV1::new(
            account.clone(),
            *Hash::new(b"original occurrence").as_ref(),
        );
        let receipt = InstitutionalReceiptKeyV1::new(account.clone(), 1);
        let proposals = Storage::from_snapshot_parts(
            BTreeMap::from([(proposal.clone(), 2_u64)]),
            BTreeMap::from([(proposal.clone(), Some(1_u64))]),
        );
        let receipts = Storage::from_snapshot_parts(
            BTreeMap::from([(receipt.clone(), 4_u64)]),
            BTreeMap::from([(receipt.clone(), Some(3_u64))]),
        );
        let encoded = json::to_json(&proposals).unwrap();
        let restored: Storage<InstitutionalProposalKeyV1, u64> = json::from_json(&encoded).unwrap();
        assert_eq!(restored.view().get(proposal.as_tuple()), Some(&2));
        assert_eq!(
            restored.block_and_revert().get(proposal.as_tuple()),
            Some(&1)
        );
        let encoded_receipts = json::to_json(&receipts).unwrap();
        let restored: Storage<InstitutionalReceiptKeyV1, u64> =
            json::from_json(&encoded_receipts).unwrap();
        assert_eq!(restored.view().get(receipt.as_tuple()), Some(&4));
        assert_eq!(
            restored.block_and_revert().get(receipt.as_tuple()),
            Some(&3)
        );
        for tail in ["0", "01", "+1", " 1", "1 ", "18446744073709551616", "1|1"] {
            let malformed =
                encoded_receipts.replace(&format!("{account}|1"), &format!("{account}|{tail}"));
            assert!(
                json::from_json::<Storage<InstitutionalReceiptKeyV1, u64>>(&malformed).is_err(),
                "{tail}"
            );
        }
        let exact = hex::encode(proposal.1);
        for tail in [exact.to_uppercase(), "00".repeat(32), format!("{exact}00")] {
            let malformed = encoded.replace(&exact, &tail);
            assert!(
                json::from_json::<Storage<InstitutionalProposalKeyV1, u64>>(&malformed).is_err()
            );
        }
        let key = format!("{account}|1");
        let duplicate = encoded_receipts.replacen(
            &format!("\"{key}\":4"),
            &format!("\"{key}\":4,\"{key}\":4"),
            1,
        );
        assert_ne!(duplicate, encoded_receipts);
        assert!(json::from_json::<Storage<InstitutionalReceiptKeyV1, u64>>(&duplicate).is_err());
    }
}
