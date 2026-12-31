//! C5 and C6 portable examples exercise each production guard independently.

use norito::{json, json::Value};

use super::*;

fn cases() -> Value {
    json::from_str(include_str!(
        "../../../../../../fixtures/governance/parliament_decision_examples_v1.json"
    ))
    .unwrap()
}

fn status(result: Result<(), RefusalV1>) -> String {
    result.map_or_else(|reason| format!("{reason:?}"), |()| "Ok".to_owned())
}

fn head(version: u64, head_root: [u8; 32]) -> GovernanceExpectedHeadV1 {
    let subject_id = [20; 32];
    if version == 0 {
        GovernanceExpectedHeadV1::Absent(GovernanceExpectedHeadAbsentV1 { subject_id })
    } else {
        GovernanceExpectedHeadV1::Present(GovernanceExpectedHeadPresentV1 {
            subject_id,
            version,
            head_root,
        })
    }
}

fn stage(name: &str) -> EconomicStageV1 {
    match name {
        "first" => EconomicStageV1::FirstAssembly,
        "second" => EconomicStageV1::SecondAssembly(GovernanceAttemptId::new([1; 32])),
        "assent" => EconomicStageV1::CitizenAssent(GovernanceAttemptId::new([2; 32])),
        other => panic!("unexpected stage {other}"),
    }
}

#[test]
fn c5_shared_decision_examples() {
    let case = &cases()["C5"];
    let world = crate::state::World::default();
    let mut m = sample_mandate();
    let prior = m.id().unwrap();
    m.predecessor = Some(prior);
    m.sequence = 2;
    let mut motion = example().motion;
    motion.action = EconomicActionV1::Terminate;
    motion.mandate = norito::encode_canonical(&m).unwrap();
    let terms = motion.constitution.as_mut().unwrap();
    terms.interval_ms = case["interval_ms"].as_u64().unwrap();
    terms.notice_ms = case["notice_ms"].as_u64().unwrap();
    // The data model checks the sizes of the rolls. Core owns the clocks of a motion.
    let openings = case["openings"].as_array().unwrap();
    assert_eq!(openings.len(), 6);
    for row in openings {
        let created = 1_000 + row["after_ms"].as_u64().unwrap();
        let result = match row["kind"].as_str().unwrap() {
            "retry_first" => lineage::retry_in_time(1_000, created),
            "later_stage" => lineage::later_stage_in_time(1_000, created),
            "next_round" => lineage::round_in_time(1_000, created),
            other => panic!("unexpected opening {other}"),
        };
        assert_eq!(status(result), row["expect"].as_str().unwrap(), "{row:?}");
    }
    let links = case["links"].as_array().unwrap();
    assert_eq!(links.len(), 9);
    for row in links {
        let mut current = EconomicProposalV1 {
            stage: stage(row["to"].as_str().unwrap()),
            motion: motion.clone(),
        };
        if row["changed_annex"].as_bool().unwrap() {
            current.motion.mandate = norito::encode_canonical(&MandateV1 {
                annex: [85; 32],
                ..m.clone()
            })
            .unwrap();
        }
        current.checked_mandate().unwrap();
        let created = row["created_ms"].as_u64().unwrap();
        let result = match row["from"].as_str().unwrap() {
            "none" => predecessor(&world.view(), &current, head(1, prior), created).map(|_| ()),
            name => {
                let previous = EconomicProposalV1 {
                    stage: stage(name),
                    motion: motion.clone(),
                };
                previous_stage(
                    &current,
                    &previous,
                    row["receipt_ms"].as_u64().unwrap(),
                    created,
                )
            }
        };
        let final_link = result.is_ok() && current.stage.final_stage();
        let link = status(result);
        assert_eq!(
            json!({"link":link, "final":final_link}),
            row["expect"],
            "{row:?}"
        );
    }
}

#[test]
fn c6_shared_decision_examples() {
    use ChangeSetStatusV1 as S;

    let case = &cases()["C6"];
    qualification::validate_release().unwrap();
    assert!(case["qualified_record"].is_null() && qualification::qualified_record().is_none());
    let purposes = case["purposes"].as_array().unwrap();
    assert_eq!(purposes.len(), 3);
    for row in purposes {
        let purpose = match row["purpose"].as_str().unwrap() {
            "candidate" => ParliamentBallotPurposeV1::CandidateTesting(
                ParliamentCandidateTestingPolicyV1::CANDIDATE_V1,
            ),
            "bootstrap" => ParliamentBallotPurposeV1::NetworkBootstrap(
                ParliamentNetworkBootstrapV1::taira_v1([4; 32]),
            ),
            "qualified" => ParliamentBallotPurposeV1::Qualified(Digest512::new([9; 64])),
            other => panic!("unexpected purpose {other}"),
        };
        assert_eq!(qualified(&purpose), row["expect"].as_bool().unwrap());
    }
    let mut m = sample_mandate();
    let prior = m.id().unwrap();
    let heads = case["heads"].as_array().unwrap();
    assert_eq!(heads.len(), 5);
    for row in heads {
        m.sequence = row["sequence"].as_u64().unwrap();
        m.predecessor = match row["predecessor"].as_str().unwrap() {
            "current" => Some(prior),
            "stale" => Some([71; 32]),
            "absent" => None,
            other => panic!("unexpected predecessor {other}"),
        };
        let current = head(row["version"].as_u64().unwrap(), prior);
        assert_eq!(head_matches(current, &m), row["expect"].as_bool().unwrap());
    }
    let height = case["receipt_height"].as_u64().unwrap();
    let upgrades = case["upgrades"].as_array().unwrap();
    assert_eq!(upgrades.len(), 7);
    for row in upgrades {
        let at = row["at"].as_u64().unwrap();
        let upgrade = match row["status"].as_str().unwrap() {
            "missing" => None,
            "scheduled" => Some(S::Scheduled),
            "activated" => Some(S::Activated(at)),
            "lapsed" => Some(S::Lapsed(at)),
            "cancelled" => Some(S::Cancelled(at)),
            other => panic!("unexpected status {other}"),
        };
        assert_eq!(
            status(require_activation(upgrade, height)),
            row["expect"].as_str().unwrap()
        );
    }
}
