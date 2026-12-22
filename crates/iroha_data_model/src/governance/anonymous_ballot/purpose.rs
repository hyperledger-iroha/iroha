//! Why an anonymous-ballot attempt may exist (design §12.3).
//!
//! Every attempt of the anonymous definition family records its purpose at creation, and
//! the purpose travels into its boards and its certificate. A candidate-testing attempt
//! runs the real protocol on a network whose original signed genesis selected the
//! candidate; a qualified attempt runs under the owner's recorded qualification; a testnet
//! attempt runs under the honestly labelled testnet ballot profile on the one testnet whose
//! owner-authorized activation certificate installed the family. Production enactment and
//! the binding-ballot availability read by SCCP accept only the two binding purposes,
//! [`ParliamentBallotPurposeV1::Qualified`] and [`ParliamentBallotPurposeV1::TairaTestnet`].
//!
//! A purpose is a recorded fact, not authority by itself. Core derives it from committed
//! State and this release ([`ParliamentBallotPurposeV1::select_v1`]); no instruction
//! payload carries a caller-chosen purpose. In particular the testnet purpose is selected
//! only from a testnet authority Core reads from the retained activation certificate of that
//! exact network; on every other network, mainnet included, the purpose stays candidate
//! testing or nothing while the release is unqualified.

use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use super::{Digest512, PARLIAMENT_BALLOT_QUALIFICATION_V1, ParliamentCandidateTestingPolicyV1};
use crate::{DeriveJsonDeserialize, DeriveJsonSerialize};

/// SHA-256 of the canonical Taira testnet ballot profile record,
/// `docs/validation/parliament_ballot_b6/taira_testnet_profile.json`, written by
/// `scripts/check_parliament_ballot_testnet_profile.py --json`.
///
/// The profile is not a qualification: it evaluates the strict ledger's written bounds at
/// the testnet usage ceilings (`T = q = 2^40`, every listed known term below `2^-64`) and
/// records each of the 17 open reduction, review, owner and resource obligations with its
/// kind and testnet disposition. It authorizes nothing by itself and names no network.
pub const TAIRA_TESTNET_BALLOT_PROFILE_V1: [u8; 32] = [
    0xec, 0x5b, 0x17, 0x40, 0xb1, 0x72, 0xdc, 0xbc, 0x58, 0x02, 0x9e, 0x47, 0xfc, 0x15, 0xc1, 0x27,
    0x84, 0x02, 0x30, 0xbc, 0x6c, 0x60, 0x64, 0x96, 0x25, 0x4c, 0x3e, 0xb4, 0x36, 0x46, 0xda, 0x3f,
];

/// Why a purpose is not one this release may record.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParliamentBallotPurposeErrorV1 {
    /// The candidate policy is not the supported V1 candidate selection.
    #[error("the candidate-testing policy is not the supported V1 candidate")]
    UnsupportedCandidate,
    /// The qualification digest is not the record this release names, or it names none.
    #[error("the qualification is not the record this release names")]
    Unqualified,
    /// A candidate-testing purpose was offered where binding authority is required.
    #[error("a candidate-testing attempt carries no binding authority")]
    CandidateTesting,
    /// The testnet authority names another ballot profile than this release's.
    #[error("the testnet authority names another ballot profile than this release's")]
    UnknownTestnetProfile,
}

/// The binding authority of the Taira testnet: the testnet ballot profile, and the retained
/// owner-authorized certificate whose change set activated the anonymous family on that one
/// network.
///
/// Core derives it from committed State on the exact Taira deployment only, and re-derives
/// it before every enactment; a recorded value grants nothing elsewhere.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(deny_unknown_fields)]
#[norito_schema(
    name = "iroha_data_model::governance::anonymous_ballot::TairaTestnetBallotAuthorityV1"
)]
pub struct TairaTestnetBallotAuthorityV1 {
    /// [`TAIRA_TESTNET_BALLOT_PROFILE_V1`].
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub profile: [u8; 32],
    /// Content identity of the retained Parliament activation plan.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub activation_plan: [u8; 32],
    /// Digest of the owner authorization that plan exercised.
    #[norito(json = "crate::json_helpers::fixed_bytes")]
    pub owner_authorization: [u8; 32],
}

/// Why an anonymous-ballot attempt, its boards and its certificate exist.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
    norito::NoritoSchema,
)]
#[norito(
    tag = "kind",
    content = "detail",
    rename_all = "snake_case",
    deny_unknown_fields
)]
#[norito_schema(name = "iroha_data_model::governance::anonymous_ballot::ParliamentBallotPurposeV1")]
pub enum ParliamentBallotPurposeV1 {
    /// Candidate testing under the policy the network's original signed genesis selected.
    /// It grants no qualification, SCCP or enactment authority.
    #[codec(index = 0)]
    CandidateTesting(ParliamentCandidateTestingPolicyV1),
    /// Production under the owner's qualification record with this digest.
    #[codec(index = 1)]
    Qualified(Digest512),
    /// Binding testnet use under the Taira testnet ballot profile. It is not a
    /// qualification: the profile's open obligations are recorded, not discharged.
    #[codec(index = 2)]
    TairaTestnet(TairaTestnetBallotAuthorityV1),
}

impl ParliamentBallotPurposeV1 {
    /// The purpose of an attempt created now, from the release's qualification, the testnet
    /// authority Core derived for this network, and the network's committed
    /// candidate-testing policy.
    ///
    /// A qualified release creates qualified attempts whatever the network selected. An
    /// unqualified release creates testnet attempts where Core derived a testnet authority,
    /// candidate attempts where genesis selected the candidate, and otherwise none: `None`
    /// means no anonymous attempt may be created.
    #[must_use]
    pub fn select_v1(
        testnet: Option<TairaTestnetBallotAuthorityV1>,
        candidate: Option<&ParliamentCandidateTestingPolicyV1>,
    ) -> Option<Self> {
        Self::select_with(PARLIAMENT_BALLOT_QUALIFICATION_V1, testnet, candidate)
    }

    /// [`Self::select_v1`] for an explicit qualification, so the rule is testable while
    /// the release names none.
    fn select_with(
        qualification: Option<Digest512>,
        testnet: Option<TairaTestnetBallotAuthorityV1>,
        candidate: Option<&ParliamentCandidateTestingPolicyV1>,
    ) -> Option<Self> {
        match (qualification, testnet, candidate) {
            (Some(qualification), _, _) => Some(Self::Qualified(qualification)),
            (None, Some(testnet), _) if testnet.profile == TAIRA_TESTNET_BALLOT_PROFILE_V1 => {
                Some(Self::TairaTestnet(testnet))
            }
            (None, None, Some(policy)) if policy.validate().is_ok() => {
                Some(Self::CandidateTesting(*policy))
            }
            (None, _, _) => None,
        }
    }

    /// Whether this purpose carries binding authority: the only purposes enactment and the
    /// binding-ballot availability accept.
    #[must_use]
    pub const fn is_binding(&self) -> bool {
        matches!(self, Self::Qualified(_) | Self::TairaTestnet(_))
    }

    /// Require binding authority: the one context-free gate of enactment and of the
    /// binding-ballot availability SCCP reads. A candidate certificate never passes it,
    /// whatever its ballots decided. Core additionally requires a testnet purpose to name
    /// the authority it derives from State at that moment.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1::CandidateTesting`] for a candidate purpose,
    /// [`ParliamentBallotPurposeErrorV1::Unqualified`] for a qualification this release
    /// does not name, or [`ParliamentBallotPurposeErrorV1::UnknownTestnetProfile`].
    pub fn require_binding(&self) -> Result<(), ParliamentBallotPurposeErrorV1> {
        self.require_binding_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)
    }

    fn require_binding_with(
        &self,
        qualification: Option<Digest512>,
    ) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match self {
            Self::CandidateTesting(_) => Err(ParliamentBallotPurposeErrorV1::CandidateTesting),
            Self::Qualified(_) | Self::TairaTestnet(_) => self.validate_with(qualification),
        }
    }

    /// Check a recorded purpose against this release: the supported candidate, exactly the
    /// qualification record the release names, or exactly the release's testnet profile.
    ///
    /// # Errors
    /// [`ParliamentBallotPurposeErrorV1`] for another candidate, qualification or profile.
    pub fn validate(&self) -> Result<(), ParliamentBallotPurposeErrorV1> {
        self.validate_with(PARLIAMENT_BALLOT_QUALIFICATION_V1)
    }

    fn validate_with(
        &self,
        qualification: Option<Digest512>,
    ) -> Result<(), ParliamentBallotPurposeErrorV1> {
        match self {
            Self::CandidateTesting(policy) => policy
                .validate()
                .map_err(|_| ParliamentBallotPurposeErrorV1::UnsupportedCandidate),
            Self::Qualified(digest) if qualification == Some(*digest) => Ok(()),
            Self::Qualified(_) => Err(ParliamentBallotPurposeErrorV1::Unqualified),
            Self::TairaTestnet(authority)
                if authority.profile == TAIRA_TESTNET_BALLOT_PROFILE_V1 =>
            {
                Ok(())
            }
            Self::TairaTestnet(_) => Err(ParliamentBallotPurposeErrorV1::UnknownTestnetProfile),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::governance::anonymous_ballot::ProofProfileIdV1;

    const CANDIDATE: ParliamentCandidateTestingPolicyV1 =
        ParliamentCandidateTestingPolicyV1::CANDIDATE_V1;

    fn qualification(tag: u8) -> Digest512 {
        Digest512::new([tag; 64])
    }

    #[test]
    fn this_release_creates_candidate_attempts_only_where_genesis_selected_them() {
        // The release names no qualification record.
        assert_eq!(PARLIAMENT_BALLOT_QUALIFICATION_V1, None);
        assert_eq!(ParliamentBallotPurposeV1::select_v1(None, None), None);
        let selected = ParliamentBallotPurposeV1::select_v1(None, Some(&CANDIDATE))
            .expect("genesis selected the candidate");
        assert_eq!(
            selected,
            ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE)
        );
        assert!(!selected.is_binding());
        assert_eq!(selected.validate(), Ok(()));

        // A policy this release does not support selects nothing.
        let unsupported = ParliamentCandidateTestingPolicyV1 {
            version: 2,
            ..CANDIDATE
        };
        assert_eq!(
            ParliamentBallotPurposeV1::select_v1(None, Some(&unsupported)),
            None
        );
        assert_eq!(
            ParliamentBallotPurposeV1::CandidateTesting(unsupported).validate(),
            Err(ParliamentBallotPurposeErrorV1::UnsupportedCandidate)
        );
        let another_profile = ParliamentCandidateTestingPolicyV1 {
            profile: ProofProfileIdV1::new([0x55; ProofProfileIdV1::LENGTH]),
            ..CANDIDATE
        };
        assert_eq!(
            ParliamentBallotPurposeV1::select_v1(None, Some(&another_profile)),
            None
        );
    }

    #[test]
    fn a_qualified_release_creates_only_qualified_attempts() {
        let record = qualification(0x71);
        for candidate in [None, Some(&CANDIDATE)] {
            let selected = ParliamentBallotPurposeV1::select_with(Some(record), None, candidate)
                .expect("a qualified release always selects");
            assert_eq!(selected, ParliamentBallotPurposeV1::Qualified(record));
            assert!(selected.is_binding());
            assert_eq!(selected.validate_with(Some(record)), Ok(()));
        }
    }

    #[test]
    fn a_qualified_purpose_needs_exactly_the_release_record() {
        let purpose = ParliamentBallotPurposeV1::Qualified(qualification(0x71));
        // This release names no record, so no recorded qualification is valid in it.
        assert_eq!(
            purpose.validate(),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        assert_eq!(
            purpose.validate_with(Some(qualification(0x72))),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        // A candidate purpose stays a candidate under a qualified release: it is valid
        // history and never production.
        let candidate = ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE);
        assert_eq!(candidate.validate_with(Some(qualification(0x71))), Ok(()));
        assert!(!candidate.is_binding());
    }

    #[test]
    fn only_the_release_qualification_or_testnet_profile_is_binding() {
        let record = qualification(0x71);
        let candidate = ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE);
        let qualified = ParliamentBallotPurposeV1::Qualified(record);
        // A candidate is refused whether or not the release is qualified.
        for release in [None, Some(record)] {
            assert_eq!(
                candidate.require_binding_with(release),
                Err(ParliamentBallotPurposeErrorV1::CandidateTesting)
            );
        }
        assert_eq!(qualified.require_binding_with(Some(record)), Ok(()));
        assert_eq!(
            qualified.require_binding_with(Some(qualification(0x72))),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
        // This release names no record: nothing has production authority in it.
        assert_eq!(
            candidate.require_binding(),
            Err(ParliamentBallotPurposeErrorV1::CandidateTesting)
        );
        assert_eq!(
            qualified.require_binding(),
            Err(ParliamentBallotPurposeErrorV1::Unqualified)
        );
    }

    fn taira(profile: [u8; 32]) -> TairaTestnetBallotAuthorityV1 {
        TairaTestnetBallotAuthorityV1 {
            profile,
            activation_plan: [0x31; 32],
            owner_authorization: [0x32; 32],
        }
    }

    #[test]
    fn without_a_testnet_authority_nothing_unqualified_is_binding() {
        // The strict rule every network but the one authorized testnet keeps: an
        // unqualified release creates candidate attempts or none, and neither binds.
        for candidate in [None, Some(&CANDIDATE)] {
            let selected = ParliamentBallotPurposeV1::select_v1(None, candidate);
            assert!(selected.is_none_or(|purpose| !purpose.is_binding()));
            if let Some(purpose) = selected {
                assert_eq!(
                    purpose.require_binding(),
                    Err(ParliamentBallotPurposeErrorV1::CandidateTesting)
                );
            }
        }
    }

    #[test]
    fn a_testnet_authority_selects_the_binding_testnet_purpose() {
        let authority = taira(TAIRA_TESTNET_BALLOT_PROFILE_V1);
        for candidate in [None, Some(&CANDIDATE)] {
            let selected = ParliamentBallotPurposeV1::select_v1(Some(authority), candidate)
                .expect("the testnet authority selects");
            assert_eq!(selected, ParliamentBallotPurposeV1::TairaTestnet(authority));
            assert!(selected.is_binding());
            assert_eq!(selected.validate(), Ok(()));
            assert_eq!(selected.require_binding(), Ok(()));
        }
        // An authority naming another profile selects nothing, and never falls back to the
        // candidate.
        let other = taira([0x44; 32]);
        assert_eq!(
            ParliamentBallotPurposeV1::select_v1(Some(other), Some(&CANDIDATE)),
            None
        );
        assert_eq!(
            ParliamentBallotPurposeV1::TairaTestnet(other).require_binding(),
            Err(ParliamentBallotPurposeErrorV1::UnknownTestnetProfile)
        );
        // A qualified release ignores the testnet authority.
        let record = qualification(0x71);
        assert_eq!(
            ParliamentBallotPurposeV1::select_with(Some(record), Some(authority), None),
            Some(ParliamentBallotPurposeV1::Qualified(record))
        );
    }

    #[test]
    fn the_testnet_profile_digest_pins_the_canonical_record() {
        use sha2::Digest as _;
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/validation/parliament_ballot_b6/taira_testnet_profile.json");
        let record = std::fs::read(&path).expect("the canonical testnet profile record");
        let digest: [u8; 32] = sha2::Sha256::digest(&record).into();
        assert_eq!(digest, TAIRA_TESTNET_BALLOT_PROFILE_V1);
        let text = String::from_utf8(record).expect("utf-8");
        assert!(text.contains("\"production_qualification\": false"));
        assert!(text.contains("\"checks_pass\": true"));
    }

    #[test]
    fn purposes_roundtrip_with_distinct_canonical_encodings() {
        let purposes = [
            ParliamentBallotPurposeV1::CandidateTesting(CANDIDATE),
            ParliamentBallotPurposeV1::Qualified(qualification(0x71)),
            ParliamentBallotPurposeV1::TairaTestnet(taira(TAIRA_TESTNET_BALLOT_PROFILE_V1)),
        ];
        let mut encodings = Vec::new();
        for purpose in purposes {
            let bytes = norito::encode_canonical(&purpose).expect("encode");
            assert_eq!(
                norito::decode_canonical::<ParliamentBallotPurposeV1>(&bytes).expect("decode"),
                purpose
            );
            let json = norito::json::to_json(&purpose).expect("json");
            assert_eq!(
                norito::json::from_str::<ParliamentBallotPurposeV1>(&json).expect("from json"),
                purpose
            );
            encodings.push(bytes);
        }
        assert_ne!(encodings[0], encodings[1]);
        assert_ne!(encodings[1], encodings[2]);
        assert_ne!(encodings[0], encodings[2]);
    }
}
