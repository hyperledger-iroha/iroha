//! What wallets and keepers ask the committee to sign, and what one member answers.
//!
//! Whoever receives a complete answer checks it like Core does.

use super::proof::{SolanaLcAdvanceV1, SolanaSourceProofV1};
use crate::v1::committee::{KEY_LEN, SIGNATURE_LEN};

/// A request for signatures. It never names an endpoint.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "kind", content = "detail", rename_all = "snake_case")]
#[norito_schema(name = "iroha_sccp::solana::request::SolanaAttestationRequestV1")]
pub enum SolanaAttestationRequestV1 {
    /// Sign the event record at an address.
    Record {
        /// Address of the record's account.
        #[norito(with = "address_text")]
        address: [u8; 32],
    },
    /// Sign that the finalized clock has reached a time.
    Clock {
        /// A positive multiple of ten minutes, in seconds.
        #[norito(with = "crate::json_utils::u64_string")]
        seconds: u64,
    },
}

/// A complete answer to a [`SolanaAttestationRequestV1`], ready for a transaction.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::derive::JsonSerialize,
    norito::derive::JsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(tag = "kind", content = "detail", rename_all = "snake_case")]
#[norito_schema(name = "iroha_sccp::solana::request::SolanaAttestedV1")]
pub enum SolanaAttestedV1 {
    /// The proof of a record.
    Record(SolanaSourceProofV1),
    /// The advance to a clock.
    Clock(SolanaLcAdvanceV1),
}

/// One member's signature over the requested statement.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    norito::derive::NoritoSerialize,
    norito::derive::NoritoDeserialize,
    norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_sccp::solana::request::SolanaShareV1")]
pub struct SolanaShareV1 {
    /// Consensus key of the member.
    pub key: [u8; KEY_LEN],
    /// Its signature over the whole statement.
    pub signature: [u8; SIGNATURE_LEN],
}

mod address_text {
    use norito::json::{Error, Parser, write_json_string};

    use crate::solana::{address, attestation::SolanaAttestationV1};

    pub fn serialize(value: &[u8; 32], out: &mut String) {
        write_json_string(&address::encode(value), out);
    }

    pub fn deserialize(parser: &mut Parser<'_>) -> Result<[u8; 32], Error> {
        address::decode(&parser.parse_string()?)
            .ok_or_else(|| Error::Message("expected a base58 Solana address".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::solana::address;

    #[test]
    fn requests_round_trip_in_both_encodings() {
        let record = SolanaAttestationRequestV1::Record { address: [7; 32] };
        let clock = SolanaAttestationRequestV1::Clock { seconds: 600 };
        for request in [record, clock] {
            let bytes = norito::encode_canonical(&request).expect("an encoding");
            assert_eq!(
                norito::decode_canonical::<SolanaAttestationRequestV1>(&bytes)
                    .expect("the same value"),
                request
            );
            let json = norito::json::to_json(&request).expect("JSON");
            assert_eq!(
                norito::json::from_json::<SolanaAttestationRequestV1>(&json)
                    .expect("the same value"),
                request
            );
        }
        let json = norito::json::to_json(&record).expect("JSON");
        assert!(json.contains(&address::encode(&[7; 32])), "{json}");
        let broken = json.replace(&address::encode(&[7; 32]), "0OIl");
        assert!(norito::json::from_json::<SolanaAttestationRequestV1>(&broken).is_err());
    }

    #[test]
    fn answers_round_trip_in_both_encodings() {
        let attestation = SolanaAttestationV1 {
            generation: 3,
            signers: 7,
            signature: [2; SIGNATURE_LEN],
        };
        let record = SolanaAttestedV1::Record(SolanaSourceProofV1 {
            program: [4; 32],
            record: vec![1, 2, 3],
            attestation: attestation.clone(),
        });
        let clock = SolanaAttestedV1::Clock(SolanaLcAdvanceV1 {
            seconds: 600,
            attestation,
        });
        for answer in [record, clock] {
            let bytes = norito::encode_canonical(&answer).expect("an encoding");
            assert_eq!(
                norito::decode_canonical::<SolanaAttestedV1>(&bytes).expect("the same value"),
                answer
            );
            let json = norito::json::to_json(&answer).expect("JSON");
            assert_eq!(
                norito::json::from_json::<SolanaAttestedV1>(&json).expect("the same value"),
                answer
            );
        }
    }

    #[test]
    fn shares_round_trip() {
        let share = SolanaShareV1 {
            key: [1; KEY_LEN],
            signature: [2; SIGNATURE_LEN],
        };
        let bytes = norito::encode_canonical(&share).expect("an encoding");
        assert_eq!(
            norito::decode_canonical::<SolanaShareV1>(&bytes).expect("the same value"),
            share
        );
    }
}
