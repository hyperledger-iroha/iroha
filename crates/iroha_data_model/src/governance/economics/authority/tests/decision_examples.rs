//! C4 portable tally and certificate-binding examples, also evaluated by Python.

use norito::{json, json::Value};

use crate::governance::{
    anonymous_ballot::{
        AnonymousBallotBindingErrorV1, AnonymousBallotCertificateBindingV1, BallotOutcomeV1,
        BallotTallyErrorV1, ParliamentDecisionRuleV1, test_fixtures,
    },
    types::{ParliamentBody, RiskTierV1},
};

#[test]
fn c4_shared_decision_examples() {
    let cases: Value = json::from_str(include_str!(
        "../../../../../../../fixtures/governance/parliament_decision_examples_v1.json"
    ))
    .unwrap();
    let rows = cases["C4"].as_array().unwrap();
    assert_eq!(rows.len(), 13);
    let snapshot = test_fixtures::attempt_policy();
    for row in rows {
        let body = match row["body"].as_str().unwrap() {
            "policy" => ParliamentBody::PolicyJury,
            "confirmation" => ParliamentBody::ConfirmationJury,
            other => panic!("unexpected body {other}"),
        };
        let tier = match row["tier"].as_str().unwrap() {
            "constitutional" => RiskTierV1::Constitutional,
            "standard" => RiskTierV1::Standard,
            "emergency" => RiskTierV1::Emergency,
            other => panic!("unexpected tier {other}"),
        };
        let seats = u16::try_from(row["seats"].as_u64().unwrap()).unwrap();
        let count = |key: &str| u32::try_from(row[key].as_u64().unwrap()).unwrap();
        let (aye, nay, abstain) = (count("aye"), count("nay"), count("abstain"));
        let decision = ParliamentDecisionRuleV1::V1.decide(body, tier, seats, aye, nay, abstain);
        let (outcome, narrow, confirmation) = match decision {
            Ok(d) => {
                let policy = snapshot.ballot_policy(tier, body).unwrap();
                let mut record = test_fixtures::closure(seats, aye, nay, abstain);
                record.body_role = body;
                record.outcome = d.outcome;
                record.narrow = d.narrow;
                let binding = AnonymousBallotCertificateBindingV1::approve(record, &policy);
                let required = if d.outcome == BallotOutcomeV1::Approved {
                    binding.unwrap().requires_confirmation()
                } else {
                    assert_eq!(
                        binding,
                        Err(AnonymousBallotBindingErrorV1::NotApproved { outcome: d.outcome })
                    );
                    false
                };
                (format!("{:?}", d.outcome), d.narrow, required)
            }
            Err(BallotTallyErrorV1::SeatsOutOfRange { .. }) => {
                ("SeatsOutOfRange".to_owned(), false, false)
            }
            Err(e) => panic!("unexpected tally error {e}"),
        };
        assert_eq!(
            json!({"outcome":outcome, "narrow":narrow, "confirmation":confirmation}),
            row["expect"],
            "{row:?}"
        );
    }
}
