//! Proofs of Solana events and of Solana's clock (`specs/sccp.md` §4.13.6).
//!
//! The light client of Solana keeps no validator set. Its head is the highest clock that Taira's
//! committee attested. Events and the head are ordered by the same clock, in seconds.

use core::fmt;

use iroha_data_model::sccp::light_client::SccpLcPointV1;

use super::{
    attestation::{SolanaAttestationError, SolanaAttestationV1, SolanaCommitteeV1},
    record::{SolanaRecordError, SolanaRecordV1},
    statement::SolanaStatementContextV1,
};
use crate::{light_client::profile::MAX_SOURCE_FUTURE_MS, v1::hashes::keccak256};

/// First bytes of the hash that stands for a second of Solana's clock.
const POINT_DOMAIN: &[u8; 20] = b"SCCP/SOLANA/POINT/V1";

/// A record of the Solana program and the signatures over it.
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
#[norito_schema(name = "iroha_sccp::solana::proof::SolanaSourceProofV1")]
pub struct SolanaSourceProofV1 {
    /// The program that owns the record.
    #[norito(with = "crate::json_utils::hex32")]
    pub program: [u8; 32],
    /// The whole data of the record's account.
    #[norito(with = "crate::json_utils::bytes_hex")]
    pub record: Vec<u8>,
    /// The committee's signatures.
    pub attestation: SolanaAttestationV1,
}

/// A later finalized clock and the signatures over it.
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
#[norito_schema(name = "iroha_sccp::solana::proof::SolanaLcAdvanceV1")]
pub struct SolanaLcAdvanceV1 {
    /// The clock in seconds.
    #[norito(with = "crate::json_utils::u64_string")]
    pub seconds: u64,
    /// The committee's signatures.
    pub attestation: SolanaAttestationV1,
}

/// Why a proof or an advance is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolanaProofError {
    /// The account data is no event record.
    Record(SolanaRecordError),
    /// The signatures do not count.
    Attestation(SolanaAttestationError),
    /// The clock is no positive multiple of ten minutes.
    BadClock,
    /// The record proves nothing that Taira acts on: a checkpoint that installed no successor.
    NoEvent,
    /// The proof or the bootstrap is for another Solana cluster than the profile.
    OtherCluster,
    /// The source time is outside the time that the profile supports.
    UnsupportedTime {
        /// Source time (ms).
        source_ms: u64,
    },
    /// The source time is ahead of Taira's block time.
    InFuture {
        /// Source time (ms).
        source_ms: u64,
        /// Taira block time (ms).
        taira_now_ms: u64,
    },
}

impl fmt::Display for SolanaProofError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Record(error) => error.fmt(formatter),
            Self::Attestation(error) => error.fmt(formatter),
            Self::BadClock => formatter.write_str("the attested clock is no whole step"),
            Self::NoEvent => formatter.write_str("the checkpoint installed no successor"),
            Self::OtherCluster => formatter.write_str("another Solana cluster is named"),
            Self::UnsupportedTime { source_ms } => write!(
                formatter,
                "source time {source_ms} ms is outside the supported time"
            ),
            Self::InFuture {
                source_ms,
                taira_now_ms,
            } => write!(
                formatter,
                "source time {source_ms} ms is ahead of Taira's {taira_now_ms} ms"
            ),
        }
    }
}

impl std::error::Error for SolanaProofError {}

impl From<SolanaRecordError> for SolanaProofError {
    fn from(error: SolanaRecordError) -> Self {
        Self::Record(error)
    }
}

impl From<SolanaAttestationError> for SolanaProofError {
    fn from(error: SolanaAttestationError) -> Self {
        Self::Attestation(error)
    }
}

/// What Taira's State says when it checks a proof.
#[derive(Clone, Copy, Debug)]
pub struct SolanaVerifierV1<'a> {
    /// The networks that the statements bind.
    pub context: SolanaStatementContextV1,
    /// The current committee.
    pub committee: SolanaCommitteeV1<'a>,
    /// Taira's block time (ms).
    pub taira_now_ms: u64,
}

impl SolanaVerifierV1<'_> {
    /// Check a source proof and return its record. The caller compares program and route with the
    /// revision's deployment.
    ///
    /// # Errors
    ///
    /// The first violated rule. The signature is checked last, once.
    pub fn open<'p>(
        &self,
        proof: &'p SolanaSourceProofV1,
    ) -> Result<SolanaRecordV1<'p>, SolanaProofError> {
        let record = SolanaRecordV1::parse(&proof.record)?;
        self.check_time(record.time_ms)?;
        proof.attestation.verify(
            &self.committee,
            &self.context.record(&proof.program, &proof.record),
        )?;
        Ok(record)
    }

    /// Check an advance from the head at `head_seconds`. Returns the new head, or `None` when the
    /// head has already reached the attested clock, so that repeating an advance changes nothing.
    ///
    /// # Errors
    ///
    /// The first violated rule. The signature is checked last, once.
    pub fn advance(
        &self,
        head_seconds: u64,
        advance: &SolanaLcAdvanceV1,
    ) -> Result<Option<SccpLcPointV1>, SolanaProofError> {
        let statement = self
            .context
            .clock(advance.seconds)
            .ok_or(SolanaProofError::BadClock)?;
        let next = self.point(advance.seconds)?;
        self.check_time(next.source_time_ms)?;
        advance.attestation.verify(&self.committee, &statement)?;
        Ok((advance.seconds > head_seconds).then_some(next))
    }

    /// The [`clock_point`] of `seconds` on the verifier's cluster.
    ///
    /// # Errors
    ///
    /// [`SolanaProofError::BadClock`] when the time does not fit milliseconds.
    pub fn point(&self, seconds: u64) -> Result<SccpLcPointV1, SolanaProofError> {
        clock_point(&self.context.genesis_hash, seconds)
    }

    fn check_time(&self, source_ms: u64) -> Result<(), SolanaProofError> {
        if source_ms > self.taira_now_ms.saturating_add(MAX_SOURCE_FUTURE_MS) {
            return Err(SolanaProofError::InFuture {
                source_ms,
                taira_now_ms: self.taira_now_ms,
            });
        }
        Ok(())
    }
}

/// The point that stands for `seconds` of a cluster's clock, for events and for the head. Equal
/// seconds always have equal points.
///
/// # Errors
///
/// [`SolanaProofError::BadClock`] when the time does not fit milliseconds.
pub fn clock_point(
    genesis_hash: &[u8; 32],
    seconds: u64,
) -> Result<SccpLcPointV1, SolanaProofError> {
    let source_time_ms = seconds
        .checked_mul(1_000)
        .ok_or(SolanaProofError::BadClock)?;
    Ok(SccpLcPointV1 {
        source_height: seconds,
        block_hash: keccak256(&[POINT_DOMAIN, genesis_hash, &seconds.to_be_bytes()]),
        source_time_ms,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use iroha_crypto::{Algorithm, KeyPair, PrivateKey, Signature};

    use super::*;
    use crate::{
        solana::{
            attestation::SolanaSharesV1,
            record::{MINT_MAGIC, SolanaEventV1},
        },
        v1::committee::KEY_LEN,
    };

    pub(crate) const NOW_SECONDS: u64 = 1_798_700_400;
    const CONTEXT: SolanaStatementContextV1 = SolanaStatementContextV1 {
        network_id: [1; 32],
        instance: [2; 32],
        genesis_hash: [3; 32],
    };
    pub(crate) const PROGRAM: [u8; 32] = [4; 32];
    pub(crate) const ROUTE: [u8; 32] = [5; 32];

    pub(crate) struct Taira {
        keys: Vec<[u8; KEY_LEN]>,
        secrets: Vec<PrivateKey>,
    }

    impl Taira {
        pub(crate) fn new() -> Self {
            let mut members: Vec<([u8; KEY_LEN], PrivateKey)> = (0_u8..4)
                .map(|index| {
                    let (public, secret) =
                        KeyPair::from_seed(vec![b'p', index], Algorithm::BlsNormal).into_parts();
                    let key = public.to_bytes().1.try_into().expect("a 48-byte key");
                    (key, secret)
                })
                .collect();
            members.sort_by_key(|member| member.0);
            let (keys, secrets) = members.into_iter().unzip();
            Self { keys, secrets }
        }

        pub(crate) fn verifier(&self) -> SolanaVerifierV1<'_> {
            SolanaVerifierV1 {
                context: CONTEXT,
                committee: SolanaCommitteeV1 {
                    generation: 3,
                    keys: &self.keys,
                },
                taira_now_ms: NOW_SECONDS * 1_000,
            }
        }

        fn attest(&self, statement: &[u8]) -> SolanaAttestationV1 {
            let mut shares =
                SolanaSharesV1::new(self.verifier().committee, statement).expect("a committee");
            for (key, secret) in self.keys.iter().zip(&self.secrets).take(3) {
                let signature = Signature::new(secret, statement);
                let signature = signature.payload().try_into().expect("96 bytes");
                shares.add(key, &signature).expect("a good share");
            }
            shares.finish().expect("three shares")
        }

        pub(crate) fn proof(&self, record: Vec<u8>) -> SolanaSourceProofV1 {
            SolanaSourceProofV1 {
                program: PROGRAM,
                attestation: self.attest(&CONTEXT.record(&PROGRAM, &record)),
                record,
            }
        }

        pub(crate) fn clock(&self, seconds: u64) -> SolanaLcAdvanceV1 {
            SolanaLcAdvanceV1 {
                seconds,
                attestation: self.attest(&CONTEXT.clock(seconds).expect("a whole step")),
            }
        }
    }

    fn mint(seconds: u64) -> Vec<u8> {
        let time = (seconds * 1_000).to_be_bytes();
        let fields: [&[u8]; 5] = [
            MINT_MAGIC,
            &ROUTE,
            &time,
            &[0, 0, 0, 0, 0, 0, 0, 9],
            &[6; 32],
        ];
        fields.concat()
    }

    #[test]
    fn an_attested_record_opens() {
        let taira = Taira::new();
        let proof = taira.proof(mint(NOW_SECONDS));
        let record = taira.verifier().open(&proof).expect("a good proof");
        assert_eq!(record.route, ROUTE);
        assert_eq!(record.time_ms, NOW_SECONDS * 1_000);
        assert_eq!(
            record.event,
            SolanaEventV1::Mint {
                nonce: 9,
                message_id: [6; 32],
            }
        );
    }

    #[test]
    fn a_changed_binding_breaks_a_proof() {
        let taira = Taira::new();
        let good = taira.proof(mint(NOW_SECONDS));
        let refused = Err(SolanaProofError::Attestation(
            SolanaAttestationError::BadSignature,
        ));
        let verifier = taira.verifier();
        for context in [
            SolanaStatementContextV1 {
                network_id: [9; 32],
                ..CONTEXT
            },
            SolanaStatementContextV1 {
                instance: [9; 32],
                ..CONTEXT
            },
            SolanaStatementContextV1 {
                genesis_hash: [9; 32],
                ..CONTEXT
            },
        ] {
            assert_eq!(
                SolanaVerifierV1 {
                    context,
                    ..verifier
                }
                .open(&good),
                refused
            );
        }
        let mut program = good.clone();
        program.program = [9; 32];
        let mut record = good.clone();
        record.record[87] ^= 1;
        for proof in [program, record] {
            assert_eq!(verifier.open(&proof), refused);
        }
        let mut longer = good;
        longer.record.push(0);
        assert_eq!(
            verifier.open(&longer),
            Err(SolanaProofError::Record(SolanaRecordError::BadLength))
        );
    }

    #[test]
    fn the_head_only_moves_forward() {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let seconds = NOW_SECONDS / 600 * 600;
        let advance = taira.clock(seconds);
        let point = verifier.point(seconds).expect("a time");
        assert_eq!(
            verifier.advance(seconds - 600, &advance),
            Ok(Some(point)),
            "a later clock"
        );
        for head in [seconds, seconds + 600] {
            assert_eq!(verifier.advance(head, &advance), Ok(None));
        }
        let moved = SolanaLcAdvanceV1 {
            seconds: seconds - 600,
            ..advance
        };
        assert_eq!(
            verifier.advance(0, &moved),
            Err(SolanaProofError::Attestation(
                SolanaAttestationError::BadSignature
            ))
        );
        for seconds in [0, seconds + 1, u64::MAX] {
            let odd = SolanaLcAdvanceV1 { seconds, ..advance };
            assert_eq!(verifier.advance(0, &odd), Err(SolanaProofError::BadClock));
        }
    }

    #[test]
    fn times_ahead_of_taira_are_refused() {
        let taira = Taira::new();
        let verifier = taira.verifier();
        assert!(verifier.open(&taira.proof(mint(NOW_SECONDS + 60))).is_ok());
        let ahead = NOW_SECONDS + 61;
        assert_eq!(
            verifier.open(&taira.proof(mint(ahead))),
            Err(SolanaProofError::InFuture {
                source_ms: ahead * 1_000,
                taira_now_ms: NOW_SECONDS * 1_000,
            })
        );
        let next = (NOW_SECONDS / 600 + 2) * 600;
        assert!(matches!(
            verifier.advance(0, &taira.clock(next)),
            Err(SolanaProofError::InFuture { .. })
        ));
    }

    #[test]
    fn a_record_never_stands_in_for_a_clock() {
        let taira = Taira::new();
        let advance = SolanaLcAdvanceV1 {
            seconds: 600,
            attestation: taira.proof(mint(600)).attestation,
        };
        assert_eq!(
            taira.verifier().advance(0, &advance),
            Err(SolanaProofError::Attestation(
                SolanaAttestationError::BadSignature
            ))
        );
    }

    #[test]
    fn points_depend_on_the_second_and_the_cluster() {
        let taira = Taira::new();
        let verifier = taira.verifier();
        let point = verifier.point(600).expect("a time");
        assert_eq!((point.source_height, point.source_time_ms), (600, 600_000));
        assert_eq!(verifier.point(600), Ok(point));
        assert_ne!(verifier.point(601).expect("a time"), point);
        let other = SolanaVerifierV1 {
            context: SolanaStatementContextV1 {
                genesis_hash: [9; 32],
                ..CONTEXT
            },
            ..verifier
        };
        assert_ne!(other.point(600).expect("a time"), point);
        assert_eq!(verifier.point(u64::MAX), Err(SolanaProofError::BadClock));
    }

    #[test]
    fn both_encodings_round_trip() {
        let taira = Taira::new();
        let proof = taira.proof(mint(NOW_SECONDS));
        let bytes = norito::encode_canonical(&proof).expect("an encoding");
        assert_eq!(
            norito::decode_canonical::<SolanaSourceProofV1>(&bytes).expect("the same value"),
            proof
        );
        let json = norito::json::to_json(&proof).expect("JSON");
        assert_eq!(
            norito::json::from_json::<SolanaSourceProofV1>(&json).expect("the same value"),
            proof
        );
        let advance = taira.clock(600);
        let bytes = norito::encode_canonical(&advance).expect("an encoding");
        assert_eq!(
            norito::decode_canonical::<SolanaLcAdvanceV1>(&bytes).expect("the same value"),
            advance
        );
    }
}
