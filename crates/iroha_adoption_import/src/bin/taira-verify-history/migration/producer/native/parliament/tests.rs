//! Synthetic storage tests. No donor, credentials or signed ballot material
//! enters these fixtures. Only the two public proposal payloads are original.

use super::*;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::governance::{
    GovernanceAnchorV1,
    anonymous_ballot::{
        CredentialCommitmentV1, ParliamentCredentialSourceV1, RegistrationAuthorizationV1,
    },
    types::RiskTierV1,
};
use norito::codec::decode_adaptive;

#[test]
fn projection_requires_every_guard_on_both_cuts() {
    let raw = [EMPTY; 4];
    for h in [22_429, 22_436] {
        assert_eq!(project(h, raw, EMPTY, None, [2; 4]), Err(1153));
        assert_eq!(project(h, raw, "{}", None, [2; 4]), Err(1151));
        assert_eq!(project(h, raw, EMPTY, Some(EMPTY), [2; 4]), Err(1151));
        for i in 0..4 {
            let mut revisions = [2; 4];
            revisions[i] = 1;
            assert_eq!(project(h, raw, EMPTY, None, revisions), Err(1152));
        }
    }
    assert_eq!(project(22_437, raw, EMPTY, None, [2; 4]), Err(1150));
    assert!(rows(EMPTY, 0).unwrap().is_empty());
    assert_eq!(rows(EMPTY, 1), Err(1163));
    assert_eq!(rows(r#"{"blocks":{},"revert":{"key":null}}"#, 0), Err(1163));
    assert_eq!(
        rows(r#"{"blocks":{},"revert":{},"other":{}}"#, 0),
        Err(1163)
    );
}

#[test]
fn proposal_metadata_must_describe_the_two_enactments() {
    let originals: [&[u8]; 2] = [
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/taira_parliament/effects/proposal-18071.bin"
        )),
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src/taira_parliament/effects/proposal-21669.bin"
        )),
    ];
    let mut records = Map::new();
    for wire in originals {
        let kind: ProposalKind = decode_adaptive(wire).unwrap();
        let mut key = String::new();
        kind.checked_fingerprint_v1()
            .unwrap()
            .encode_json_key(&mut key);
        let name: String = json::from_str(&key).unwrap();
        let row = Value::Object(Map::from([
            ("kind".into(), json::to_value(&kind).unwrap()),
            ("status".into(), Value::String("Enacted".into())),
        ]));
        records.insert(name, row);
    }
    assert_eq!(proposals(records.clone()), Ok(()));
    let Value::Object(row) = records.values_mut().next().unwrap() else {
        unreachable!()
    };
    row.insert("status".into(), Value::String("Proposed".into()));
    assert_eq!(proposals(records), Err(1172));
}

fn binding() -> Value {
    let field = |s: &str| {
        Value::Array(
            hex::decode(s)
                .unwrap()
                .into_iter()
                .map(|n| json::to_value(&n).unwrap())
                .collect(),
        )
    };
    let details = Map::from([
        (
            "profile".into(),
            field("ec5b1740b172dcbc58029e47fc15c127840230bc6c606496254c3eb43646da3f"),
        ),
        (
            "activation_plan".into(),
            field("8a586796b843895ea8f843f620a54543888e2f64e30481a0fbb1b5968f592a9d"),
        ),
        (
            "owner_authorization".into(),
            field("1bd60c510ecfc029ad5b6d8dcbbc737323af5911f9c294923fb1ab925776a2a2"),
        ),
    ]);
    Value::Object(Map::from([
        ("kind".into(), Value::String("taira_testnet".into())),
        ("detail".into(), Value::Object(details)),
    ]))
}

#[test]
fn current_bootstrap_and_pending_ballots_never_qualify() {
    let Value::Object(mut current) = binding() else {
        unreachable!()
    };
    current.insert("kind".into(), Value::String("network_bootstrap".into()));
    assert_eq!(purpose(&Value::Object(current)), Err(1166));
    for d in DECISIONS {
        let content = ProposalContentId::new(hex::decode(d.content).unwrap().try_into().unwrap());
        let mut attempt =
            AnonymousGovernanceAttemptV1::try_new_v1(content, 0, RiskTierV1::Standard).unwrap();
        attempt.stage = GovernanceStageV1::Enactment;
        attempt.status = GovernanceAttemptStatusV1::Enacted;
        let key = attempt.id.to_hex();
        let execution = AnonymousExecutionV1 {
            at: GovernanceAnchorV1 {
                height: d.enacted,
                position: 1,
                timestamp_ms: 1,
            },
            outcome: AnonymousExecutionOutcomeV1::Enacted,
        };
        let content = Value::String(d.content.into());
        let cert = Value::Object(Map::from([
            ("purpose".into(), binding()),
            ("proposal_content_id".into(), content.clone()),
            ("governance_attempt_id".into(), Value::String(key.clone())),
            ("body_bindings".into(), Value::Array(vec![Value::Null; 8])),
        ]));
        let mut state = Map::from([
            ("attempt".into(), json::to_value(&attempt).unwrap()),
            ("purpose".into(), binding()),
            ("execution".into(), json::to_value(&execution).unwrap()),
            ("certificate".into(), cert),
        ]);
        assert_eq!(
            attempts(Map::from([(key.clone(), Value::Object(state.clone()))])),
            Ok(())
        );
        attempt.status = GovernanceAttemptStatusV1::Certified;
        state.insert("attempt".into(), json::to_value(&attempt).unwrap());
        assert_eq!(
            attempts(Map::from([(key.clone(), Value::Object(state))])),
            Err(1174)
        );

        let body = Map::from([("governance_attempt_id".into(), Value::String(key))]);
        let context = Map::from([("body_context".into(), Value::Object(body))]);
        let mut board = Map::from([
            ("purpose".into(), binding()),
            ("proposal_content_id".into(), content),
            ("context".into(), Value::Object(context)),
            ("closure".into(), Value::Object(Map::new())),
        ]);
        assert_eq!(
            boards(Map::from([("scope".into(), Value::Object(board.clone()))])),
            Ok(())
        );
        board.insert("closure".into(), Value::Null);
        assert_eq!(
            boards(Map::from([("scope".into(), Value::Object(board))])),
            Err(1176)
        );
    }
}

#[test]
fn duplicate_registration_source_and_substituted_values_are_refused() {
    let mut records = Map::new();
    for d in DECISIONS {
        for index in 0..5 {
            let row = ParliamentCredentialRecordV1 {
                commitment: CredentialCommitmentV1::new([0x43; 128]),
                authorization: RegistrationAuthorizationV1::new([0x44; 64]),
                source: ParliamentCredentialSourceV1 {
                    height: d.start + 1,
                    input_index: index,
                    instruction_index: 0,
                    entrypoint_hash: HashOf::from_untyped_unchecked(Hash::new(b"fixture")),
                },
            };
            records.insert(
                format!("{}-{index}", d.start),
                json::to_value(&row).unwrap(),
            );
        }
    }
    assert_eq!(credentials(records.clone()), Err(1181));
    records.insert("duplicate".into(), records.values().next().unwrap().clone());
    assert_eq!(credentials(records), Err(1178));
}
