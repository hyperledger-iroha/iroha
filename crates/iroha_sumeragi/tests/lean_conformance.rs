//! Replay the Sumeragi Lean committee and leader-rotation calculations against the Rust core.
//! The sim feature provides deterministic signatures. Topology and certificate verification
//! use the ordinary protocol implementations.

use iroha_sumeragi::{
    crypto::{CertError, Verifier},
    message::VoteKind,
    testing::{FakeValidators, TEST_EPOCH},
    topology::Topology,
    types::{Hash32, ValidatorIndex},
};
use norito::JsonDeserialize;

#[derive(JsonDeserialize)]
struct SignerSet {
    members: Vec<ValidatorIndex>,
    accepts: bool,
}

#[derive(JsonDeserialize)]
struct Case {
    permutation: Vec<ValidatorIndex>,
    demoted: Vec<ValidatorIndex>,
    height: u64,
    f: usize,
    q: usize,
    views: Vec<u64>,
    leaders: Vec<ValidatorIndex>,
    signers: Vec<SignerSet>,
}

#[derive(JsonDeserialize)]
struct Fixture {
    schema: String,
    cases: Vec<Case>,
}

fn cases() -> Vec<Case> {
    let fixture: Fixture =
        norito::json::from_str(include_str!("../../../formal/lean/sumeragi_vectors.json"))
            .expect("Lean committee and topology cases decode");
    assert_eq!(fixture.schema, "sumeragi.lean.conformance.v1");
    assert!(!fixture.cases.is_empty());
    fixture.cases
}

#[test]
fn leaders_match_lean_rotation() {
    for case in cases() {
        let topology = Topology::from_parts(case.permutation, &case.demoted, case.height)
            .expect("reviewed permutation and demotions");
        assert_eq!(topology.q(), case.q);
        assert_eq!(case.views.len(), case.leaders.len());
        for (view, leader) in case.views.into_iter().zip(case.leaders) {
            assert_eq!(
                topology.leader(view),
                leader,
                "n={}, height={}, demoted={:?}, view={view}",
                topology.n(),
                case.height,
                case.demoted,
            );
        }
    }
}

#[test]
fn signed_certificate_cardinalities_match_lean_quorums() {
    let instance = Hash32([1; 32]);
    let block = Hash32([2; 32]);
    let result = Hash32([3; 32]);
    for case in cases() {
        let n = case.permutation.len();
        let validators = FakeValidators::new(n, 17, None);
        let verifier = Verifier::new(
            &validators.crypto,
            &instance,
            &TEST_EPOCH.id,
            &validators.committee,
        );
        assert_eq!(validators.committee.f(), case.f);
        assert_eq!(validators.committee.q(), case.q);
        for set in case.signers {
            let expected = if set.accepts {
                Ok(())
            } else if set.members.len() < case.q {
                Err(CertError::TooFewSigners)
            } else {
                Err(CertError::TooManySigners)
            };
            for kind in [VoteKind::Prepare, VoteKind::Commit] {
                let qc = validators.qc(
                    kind,
                    &instance,
                    case.height,
                    0,
                    &block,
                    &result,
                    &set.members,
                );
                assert_eq!(
                    verifier.verify_qc(&qc),
                    expected,
                    "n={n}, {kind:?}, signers={:?}",
                    set.members
                );
            }
            let entries: Vec<_> = set.members.iter().map(|member| (*member, None)).collect();
            let tc = validators.tc(&instance, case.height, 0, &entries);
            assert_eq!(
                verifier.verify_tc(&tc),
                expected,
                "n={n}, timeout signers={:?}",
                set.members
            );
        }
    }
}
