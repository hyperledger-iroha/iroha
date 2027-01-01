//! Signatures of Taira's committee over a [`statement`](super::statement) (`specs/sccp.md`
//! §4.13.6).
//!
//! The keys come from a committee generation, whose members proved possession of their keys when
//! Taira admitted them. Only the current generation counts: an earlier one may have taken back
//! its stake.

use core::fmt;

use iroha_crypto::{
    Algorithm, PublicKey, Signature, bls_normal_aggregate_signatures,
    bls_normal_verify_committed_same_message,
};

use crate::v1::committee::{KEY_LEN, SIGNATURE_LEN, is_canonical_order, quorum, signer_indices};

/// The committee whose signatures count, from Taira's State.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SolanaCommitteeV1<'a> {
    /// Its generation.
    pub generation: u64,
    /// Its keys in canonical order.
    pub keys: &'a [[u8; KEY_LEN]],
}

/// Why an attestation or a share does not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaAttestationError {
    /// The committee has an impossible size or order, or its generation is zero.
    BadCommittee,
    /// Another generation than the current one signed.
    OtherGeneration {
        /// The current generation.
        current: u64,
        /// The generation of the attestation.
        found: u64,
    },
    /// The signers are not exactly `n − f` members.
    BadSigners,
    /// The key of a share is no member's.
    NotMember,
    /// The signature does not verify.
    BadSignature,
}

impl fmt::Display for SolanaAttestationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadCommittee => formatter.write_str("the attesting committee is malformed"),
            Self::OtherGeneration { current, found } => write!(
                formatter,
                "generation {found} attested, but the current one is {current}"
            ),
            Self::BadSigners => {
                formatter.write_str("the attestation does not have exactly n − f signers")
            }
            Self::NotMember => formatter.write_str("the signer is no member of the committee"),
            Self::BadSignature => formatter.write_str("the committee signature does not verify"),
        }
    }
}

impl std::error::Error for SolanaAttestationError {}

/// One aggregate signature of exactly `n − f` members over the same statement.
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
#[norito_schema(name = "iroha_sccp::solana::attestation::SolanaAttestationV1")]
pub struct SolanaAttestationV1 {
    /// Generation of the committee.
    #[norito(with = "crate::json_utils::u64_string")]
    pub generation: u64,
    /// Bit `i` names the member with the canonical index `i`.
    pub signers: u32,
    /// Compressed aggregate signature in G2.
    #[norito(with = "signature_hex")]
    pub signature: [u8; SIGNATURE_LEN],
}

mod signature_hex {
    use norito::json::{Error, Parser};

    use super::SIGNATURE_LEN;
    use crate::json_utils::bytes_hex;

    pub fn serialize(value: &[u8; SIGNATURE_LEN], out: &mut String) {
        bytes_hex::serialize(value, out);
    }

    pub fn deserialize(parser: &mut Parser<'_>) -> Result<[u8; SIGNATURE_LEN], Error> {
        bytes_hex::deserialize(parser)?
            .try_into()
            .map_err(|_| Error::Message("expected a 96-byte signature".into()))
    }
}

impl SolanaCommitteeV1<'_> {
    /// The number of signers that an attestation of this committee has.
    fn required(&self) -> Result<usize, SolanaAttestationError> {
        quorum(self.keys.len())
            .filter(|_| self.generation != 0 && is_canonical_order(self.keys))
            .ok_or(SolanaAttestationError::BadCommittee)
    }
}

impl SolanaAttestationV1 {
    /// Check that exactly `n − f` members of `committee`, the current one, signed `statement`.
    ///
    /// # Errors
    ///
    /// The first violated rule. The signature is checked last, once.
    pub fn verify(
        &self,
        committee: &SolanaCommitteeV1<'_>,
        statement: &[u8],
    ) -> Result<(), SolanaAttestationError> {
        let required = committee.required()?;
        if self.generation != committee.generation {
            return Err(SolanaAttestationError::OtherGeneration {
                current: committee.generation,
                found: self.generation,
            });
        }
        let signers = signer_indices(self.signers, committee.keys.len())
            .filter(|signers| signers.len() == required)
            .ok_or(SolanaAttestationError::BadSigners)?;
        let keys: Vec<&[u8]> = signers
            .into_iter()
            .map(|index| committee.keys[index].as_slice())
            .collect();
        bls_normal_verify_committed_same_message(statement, &self.signature, &keys)
            .map_err(|_| SolanaAttestationError::BadSignature)
    }
}

/// Collects shares over one statement until they make an attestation.
///
/// Every share is checked alone, so a member that sends a bad one cannot spoil the aggregate.
#[derive(Clone, Debug)]
pub struct SolanaSharesV1<'a> {
    committee: SolanaCommitteeV1<'a>,
    statement: &'a [u8],
    required: usize,
    shares: Vec<(usize, [u8; SIGNATURE_LEN])>,
}

impl<'a> SolanaSharesV1<'a> {
    /// Start collecting for `statement`.
    ///
    /// # Errors
    ///
    /// [`SolanaAttestationError::BadCommittee`] for an impossible committee.
    pub fn new(
        committee: SolanaCommitteeV1<'a>,
        statement: &'a [u8],
    ) -> Result<Self, SolanaAttestationError> {
        let required = committee.required()?;
        Ok(Self {
            committee,
            statement,
            required,
            shares: Vec::with_capacity(required),
        })
    }

    /// Whether another share is needed.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.shares.len() < self.required
    }

    /// The number of good shares so far.
    #[must_use]
    pub fn signed(&self) -> usize {
        self.shares.len()
    }

    /// The number of shares that an attestation needs.
    #[must_use]
    pub const fn needed(&self) -> usize {
        self.required
    }

    /// Check and keep the share of the member with `key`. A repeated share and one after the
    /// last needed one change nothing.
    ///
    /// # Errors
    ///
    /// Refuses a key outside the committee and a signature that does not verify.
    pub fn add(
        &mut self,
        key: &[u8; KEY_LEN],
        signature: &[u8; SIGNATURE_LEN],
    ) -> Result<(), SolanaAttestationError> {
        let index = self
            .committee
            .keys
            .binary_search(key)
            .map_err(|_| SolanaAttestationError::NotMember)?;
        if !self.is_open() || self.shares.iter().any(|(known, _)| *known == index) {
            return Ok(());
        }
        let key = PublicKey::from_bytes(Algorithm::BlsNormal, key)
            .map_err(|_| SolanaAttestationError::BadCommittee)?;
        Signature::from_bytes(signature)
            .verify(&key, self.statement)
            .map_err(|_| SolanaAttestationError::BadSignature)?;
        self.shares.push((index, *signature));
        Ok(())
    }

    /// The attestation, once enough members signed.
    #[must_use]
    pub fn finish(&self) -> Option<SolanaAttestationV1> {
        if self.is_open() {
            return None;
        }
        let shares: Vec<&[u8]> = self
            .shares
            .iter()
            .map(|(_, signature)| signature.as_slice())
            .collect();
        Some(SolanaAttestationV1 {
            generation: self.committee.generation,
            signers: self
                .shares
                .iter()
                .fold(0, |signers, (index, _)| signers | (1_u32 << index)),
            signature: bls_normal_aggregate_signatures(&shares)
                .ok()?
                .try_into()
                .ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use iroha_crypto::{KeyPair, PrivateKey, bls::consensus};

    use super::*;
    use crate::solana::statement::SolanaStatementContextV1;

    const STATEMENT: &[u8] = b"SCCP/SOLANA/RECORD/V1 and what follows";

    struct Members {
        keys: Vec<[u8; KEY_LEN]>,
        secrets: Vec<PrivateKey>,
    }

    impl Members {
        fn new(count: u8) -> Self {
            let mut members: Vec<([u8; KEY_LEN], PrivateKey)> = (0..count)
                .map(|index| {
                    let seed = [b"solana".as_slice(), &[index]].concat();
                    let (public, secret) =
                        KeyPair::from_seed(seed, Algorithm::BlsNormal).into_parts();
                    let key = public.to_bytes().1.try_into().expect("a 48-byte key");
                    (key, secret)
                })
                .collect();
            members.sort_by_key(|member| member.0);
            let (keys, secrets) = members.into_iter().unzip();
            Self { keys, secrets }
        }

        fn committee(&self) -> SolanaCommitteeV1<'_> {
            SolanaCommitteeV1 {
                generation: 7,
                keys: &self.keys,
            }
        }

        fn share(&self, index: usize, statement: &[u8]) -> [u8; SIGNATURE_LEN] {
            Signature::new(&self.secrets[index], statement)
                .payload()
                .try_into()
                .expect("a 96-byte signature")
        }

        fn attest(&self, signers: impl IntoIterator<Item = usize>) -> SolanaAttestationV1 {
            let mut shares = SolanaSharesV1::new(self.committee(), STATEMENT).expect("a committee");
            for index in signers {
                shares
                    .add(&self.keys[index], &self.share(index, STATEMENT))
                    .expect("a good share");
            }
            shares.finish().expect("enough shares")
        }
    }

    #[test]
    fn exactly_a_quorum_attests() {
        for (count, required) in [(4_u8, 3_usize), (7, 5), (31, 21)] {
            let members = Members::new(count);
            let attestation = members.attest(0..required);
            assert_eq!(attestation.signers.count_ones() as usize, required);
            assert_eq!(attestation.verify(&members.committee(), STATEMENT), Ok(()));
        }
        // Members beyond the quorum are not added, so the mask never grows.
        let members = Members::new(4);
        assert_eq!(members.attest(0..4), members.attest(0..3));
        assert_eq!(
            members
                .attest([3, 1, 0])
                .verify(&members.committee(), STATEMENT),
            Ok(())
        );
    }

    #[test]
    fn other_signer_counts_and_bits_are_refused() {
        let members = Members::new(4);
        let good = members.attest(0..3);
        // The aggregate of all four members is valid for its keys and still refused.
        let all: Vec<_> = (0..4)
            .map(|index| members.share(index, STATEMENT))
            .collect();
        let all: Vec<&[u8]> = all.iter().map(<[u8; SIGNATURE_LEN]>::as_slice).collect();
        let superset = SolanaAttestationV1 {
            signers: 0b1111,
            signature: bls_normal_aggregate_signatures(&all)
                .expect("an aggregate")
                .try_into()
                .expect("a 96-byte signature"),
            ..good.clone()
        };
        assert_eq!(
            superset.verify(&members.committee(), STATEMENT),
            Err(SolanaAttestationError::BadSigners)
        );
        for signers in [0, 0b0011, 0b1_0011, u32::MAX] {
            let other = SolanaAttestationV1 {
                signers,
                ..good.clone()
            };
            assert_eq!(
                other.verify(&members.committee(), STATEMENT),
                Err(SolanaAttestationError::BadSigners),
                "{signers:b}"
            );
        }
        let moved = SolanaAttestationV1 {
            signers: 0b1011,
            ..good
        };
        assert_eq!(
            moved.verify(&members.committee(), STATEMENT),
            Err(SolanaAttestationError::BadSignature)
        );
    }

    #[test]
    fn only_the_current_generation_counts() {
        let members = Members::new(4);
        let attestation = members.attest(0..3);
        for generation in [6, 8] {
            let committee = SolanaCommitteeV1 {
                generation,
                ..members.committee()
            };
            assert_eq!(
                attestation.verify(&committee, STATEMENT),
                Err(SolanaAttestationError::OtherGeneration {
                    current: generation,
                    found: 7,
                })
            );
        }
    }

    #[test]
    fn impossible_committees_are_refused() {
        let members = Members::new(5);
        let attestation = Members::new(4).attest(0..3);
        let mut reversed = members.keys[..4].to_vec();
        reversed.reverse();
        let committee = |generation, keys| SolanaCommitteeV1 { generation, keys };
        for committee in [
            committee(7, &members.keys),
            committee(7, &[]),
            committee(7, &reversed),
            committee(0, &members.keys[..4]),
        ] {
            assert_eq!(
                attestation.verify(&committee, STATEMENT),
                Err(SolanaAttestationError::BadCommittee)
            );
            assert!(SolanaSharesV1::new(committee, STATEMENT).is_err());
        }
    }

    #[test]
    fn a_bad_share_leaves_the_others_usable() {
        let members = Members::new(4);
        let mut shares = SolanaSharesV1::new(members.committee(), STATEMENT).expect("a committee");
        assert_eq!(
            shares.add(&members.keys[0], &members.share(0, b"another statement")),
            Err(SolanaAttestationError::BadSignature)
        );
        assert_eq!(
            shares.add(&members.keys[0], &members.share(1, STATEMENT)),
            Err(SolanaAttestationError::BadSignature)
        );
        assert_eq!(
            shares.add(&[1; KEY_LEN], &members.share(1, STATEMENT)),
            Err(SolanaAttestationError::NotMember)
        );
        for index in [1, 1, 2] {
            assert_eq!(
                shares.add(&members.keys[index], &members.share(index, STATEMENT)),
                Ok(())
            );
            assert_eq!(shares.finish(), None);
        }
        assert_eq!(
            shares.add(&members.keys[3], &members.share(3, STATEMENT)),
            Ok(())
        );
        let attestation = shares.finish().expect("three shares");
        assert_eq!(attestation.signers, 0b1110);
        assert_eq!(attestation.verify(&members.committee(), STATEMENT), Ok(()));
    }

    #[test]
    fn votes_and_statements_never_stand_in_for_each_other() {
        // An `Echo` preimage, the shortest that consensus signs.
        let echo = [b"sumeragi/sig\x05".as_slice(), &[0; 88]].concat();
        let members = Members::new(4);
        let vote = consensus::sign_preimage(&members.secrets[0], &echo).expect("a vote");
        let mut shares = SolanaSharesV1::new(members.committee(), &echo).expect("a committee");
        assert_eq!(
            shares.add(&members.keys[0], &vote),
            Err(SolanaAttestationError::BadSignature)
        );
        let digest = consensus::ConsensusDigest::from_preimage(&echo).expect("a vote digest");
        assert!(!consensus::verify_public_key(
            &members.keys[0],
            &digest,
            &members.share(0, &echo)
        ));
        // Consensus signs neither statement.
        let context = SolanaStatementContextV1 {
            network_id: [1; 32],
            instance: [2; 32],
            genesis_hash: [3; 32],
        };
        for data in 0..256 {
            let record = context.record(&[4; 32], &vec![0; data]);
            assert!(consensus::ConsensusDigest::from_preimage(&record).is_none());
        }
        let clock = context.clock(600).expect("a clock statement");
        assert!(consensus::ConsensusDigest::from_preimage(&clock).is_none());
    }

    #[test]
    fn both_encodings_round_trip() {
        let attestation = Members::new(4).attest(0..3);
        let bytes = norito::encode_canonical(&attestation).expect("an encoding");
        assert_eq!(
            norito::decode_canonical::<SolanaAttestationV1>(&bytes).expect("the same value"),
            attestation
        );
        let json = norito::json::to_json(&attestation).expect("JSON");
        assert_eq!(
            norito::json::from_json::<SolanaAttestationV1>(&json).expect("the same value"),
            attestation
        );
        let short = json.replacen("0x", "0x00", 1);
        assert!(norito::json::from_json::<SolanaAttestationV1>(&short).is_err());
    }
}
