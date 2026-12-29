//! Synthetic storage tests. No donor, credentials or signed ballot material
//! enters these fixtures. Only the two public proposal payloads are original.

use super::*;
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    account::AccountController,
    governance::{
        GovernanceAnchorV1,
        anonymous_ballot::{
            CredentialCommitmentV1, ParliamentCredentialSourceV1, RegistrationAuthorizationV1,
        },
        types::RiskTierV1,
    },
};
use norito::codec::decode_adaptive;

/// [`close`] without any ordinary attempt and without any ID history.
fn project(
    height: u64,
    stores: [&str; 4],
    due: &str,
    runtime_enactments: Option<&str>,
    revisions: [u64; 4],
) -> Checked<[String; 4]> {
    close(&Cut {
        height,
        stores,
        due,
        runtime_enactments,
        ordinary_attempts: EMPTY,
        histories: EMPTY,
        revisions,
    })
    .map(|closed| closed.stores)
    .map_err(|refusal| refusal.code)
}

#[test]
fn projection_requires_every_guard_at_every_cut() {
    let raw = [EMPTY; 4];
    for h in [EARLIEST, EARLIEST + 79, u64::MAX] {
        assert_eq!(project(h, raw, EMPTY, None, [2; 4]), Err(1153));
        assert_eq!(project(h, raw, "{}", None, [2; 4]), Err(1151));
        assert_eq!(project(h, raw, EMPTY, Some(EMPTY), [2; 4]), Err(1151));
        for i in 0..4 {
            let mut revisions = [2; 4];
            revisions[i] = 1;
            assert_eq!(project(h, raw, EMPTY, None, revisions), Err(1152));
        }
    }
    assert_eq!(project(EARLIEST - 1, raw, EMPTY, None, [2; 4]), Err(1150));
    assert!(rows(EMPTY, 0).unwrap().is_empty());
    assert_eq!(rows(EMPTY, 1), Err(1163));
    assert_eq!(rows(r#"{"blocks":{},"revert":{"key":null}}"#, 0), Err(1163));
    assert_eq!(
        rows(r#"{"blocks":{},"revert":{},"other":{}}"#, 0),
        Err(1163)
    );
}

/// The two public proposal payloads, in the order of [`DECISIONS`].
const ORIGINALS: [&[u8]; 2] = [
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/taira_parliament/effects/proposal-18071.bin"
    )),
    include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/taira_parliament/effects/proposal-21669.bin"
    )),
];

#[test]
fn proposal_metadata_must_describe_the_two_enactments() {
    let mut records = Map::new();
    for wire in ORIGINALS {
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

// ---- further proposals, a changed proposer and undo rows ----

/// A block after both decisions.
const NOW: u64 = 22_600;

/// An account of the old network, as its State names it.
fn literal(seed: u8) -> String {
    let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
    let controller = AccountController::single(key.public_key().clone());
    retired_literal(
        &predecessor_id_bytes(&controller).unwrap(),
        TAIRA_DISCRIMINANT,
    )
    .unwrap()
}

/// A key and the text of its value.
type Row = (String, String);

/// The two decisions as the old release stores them.
fn known(proposer: &str) -> Vec<Row> {
    ORIGINALS
        .iter()
        .zip(&DECISIONS)
        .map(|(wire, d)| {
            let kind: ProposalKind = decode_adaptive(wire).unwrap();
            let kind = json::to_json(&kind).unwrap();
            let created = d.start - 1;
            (
                d.content.to_ascii_uppercase(),
                format!(
                    r#"{{"proposer":"{proposer}","kind":{kind},"created_height":{created},"status":"Enacted"}}"#
                ),
            )
        })
        .collect()
}

/// A proposal of an ordinary account. Its payload names an account in the old form.
fn further(seed: u8, kind: &str, created: u64, status: &str) -> Row {
    let who = literal(7);
    (
        hex::encode_upper([seed; 32]),
        format!(
            r#"{{"proposer":"{who}","kind":{{"kind":"{kind}","payload":{{"owner":"{who}"}}}},"created_height":{created},"status":"{status}"}}"#
        ),
    )
}

fn object(rows: &[Row]) -> String {
    let rows: Vec<_> = rows
        .iter()
        .map(|(key, row)| format!(r#""{key}":{row}"#))
        .collect();
    format!("{{{}}}", rows.join(","))
}

fn table(rows: &[Row], undo: &[Row]) -> String {
    format!(r#"{{"revert":{},"blocks":{}}}"#, object(undo), object(rows))
}

/// The rows with one more, in the order of their keys.
fn with(rows: &[Row], more: impl IntoIterator<Item = Row>) -> Vec<Row> {
    let rows: std::collections::BTreeMap<_, _> = rows.iter().cloned().chain(more).collect();
    rows.into_iter().collect()
}

/// The undo row that `get_mut` leaves in a row that it does not change.
fn untouched((key, row): &Row) -> Row {
    (key.clone(), format!(r#"{{"value":{row}}}"#))
}

fn named(code: u32, seed: u8) -> Refusal {
    Refusal {
        code,
        about: Some(format!("proposal={}", hex::encode([seed; 32]))),
    }
}

/// Any citizen and any owner of a contract can make such a row, and nobody can remove it.
#[test]
fn a_proposal_that_nobody_took_up_is_named_and_left_in_the_archive() {
    let decided = known(&literal(1));
    let pin = sha(&table(&decided, &[]));
    assert_eq!(
        split(&table(&decided, &[]), EMPTY, NOW, &pin),
        Ok((table(&decided, &[]), Vec::new()))
    );
    let more: Vec<_> = KINDS
        .iter()
        .zip(0x11u8..)
        .map(|(kind, seed)| further(seed, kind, NOW, "Proposed"))
        .collect();
    let rows: Vec<_> = more.iter().map(|(id, _)| id.to_ascii_lowercase()).collect();
    assert_eq!(rows.len(), 10);
    let all = table(&with(&decided, more), &[]);
    let (kept, archived) = split(&all, EMPTY, NOW, &pin).unwrap();
    assert_eq!(kept, table(&decided, &[]));
    assert_eq!(archived, rows);
    // The proposal is no account of the new State, so its proposer must not reach the check of
    // the owners.
    assert!(!kept.contains(&literal(7)));
}

#[test]
fn a_further_proposal_that_took_effect_is_refused_by_its_id() {
    let decided = known(&literal(1));
    let pin = sha(&table(&decided, &[]));
    let refused = |row: Row| {
        let quiet = further(0x12, "RuntimeUpgrade", 20_000, "Proposed");
        split(&table(&with(&decided, [quiet, row]), &[]), EMPTY, NOW, &pin).unwrap_err()
    };
    for kind in KINDS {
        assert_eq!(
            refused(further(0x13, kind, NOW, "Enacted")),
            named(1184, 0x13)
        );
    }
    // A decision without an effect ends an attempt, and any account can open one. Before
    // 26 December 2026 each of these refused every later cut.
    for status in ["Rejected", "Superseded", "ExecutionFailed"] {
        let row = further(0x13, "SccpRouteGovernance", NOW, status);
        let all = table(&with(&decided, [row.clone()]), &[]);
        assert_eq!(
            split(&all, EMPTY, NOW, &pin),
            Ok((table(&decided, &[]), vec![row.0.to_ascii_lowercase()]))
        );
    }
    let good = further(0x13, "DeployContract", NOW, "Proposed").1;
    for (from, to) in [
        // An unknown kind, status, member or proposer, and a block that is not there yet.
        ("DeployContract", "Donate"),
        ("Proposed", "Open"),
        (r#""status":"#, r#""other":0,"status":"#),
        (r#""payload":"#, r#""other":0,"payload":"#),
        (r#"{"proposer":"test"#, r#"{"proposer":"other"#),
        (r#""created_height":22600"#, r#""created_height":22601"#),
        (r#""created_height":22600"#, r#""created_height":0"#),
        (r#","status":"Proposed""#, ""),
    ] {
        let bad = good.replacen(from, to, 1);
        assert_ne!(bad, good, "{from}");
        assert_eq!(
            refused((hex::encode_upper([0x13; 32]), bad)),
            named(1183, 0x13),
            "{from}"
        );
    }
    // A key in another spelling, which the old release never writes.
    assert_eq!(
        refused((hex::encode([0xab; 32]), good.clone())),
        Refusal::from(1183)
    );
    assert_eq!(refused(("AB".to_owned(), good)), Refusal::from(1183));
    assert_eq!(
        named(1184, 0x13).to_string(),
        format!("1184 proposal={}", "13".repeat(32))
    );
}

/// The old release opens every proposal when any account changes its key.
#[test]
fn an_undo_row_that_equals_the_current_row_is_no_change() {
    let decided = known(&literal(1));
    let quiet = further(0x12, "ContractEmergencyHold", 20_000, "Proposed");
    let rows = with(&decided, [quiet.clone()]);
    let pin = sha(&table(&decided, &[]));
    let undo: Vec<_> = rows.iter().map(untouched).collect();
    let kept = Ok((table(&decided, &[]), vec![quiet.0.to_ascii_lowercase()]));
    assert_eq!(split(&table(&rows, &[]), EMPTY, NOW, &pin), kept);
    assert_eq!(split(&table(&rows, &undo), EMPTY, NOW, &pin), kept);

    let (key, row) = &decided[0];
    let in_the_last_block = Refusal {
        code: 1185,
        about: Some(format!(
            "undo_row_of=governance_proposals row={}",
            DECISIONS[0].content
        )),
    };
    assert_eq!(key.to_ascii_lowercase(), DECISIONS[0].content);
    for changed in [
        // The decision is new in block A, or it changed there.
        "null".to_owned(),
        format!(r#"{{"value":{}}}"#, row.replace("17891", "17890")),
        format!(r#"{{"value":{}}}"#, row.replace("Enacted", "Proposed")),
        // Another form of the same row.
        format!(r#"{{"value": {row}}}"#).replace("\"kind\"", " \"kind\""),
        format!(r#"{{"value":{row},"other":0}}"#),
        row.clone(),
    ] {
        let undo = with(&undo, [(key.clone(), changed.clone())]);
        assert_eq!(
            split(&table(&rows, &undo), EMPTY, NOW, &pin).unwrap_err(),
            in_the_last_block,
            "{changed}"
        );
    }
    // A row that is gone after block A. The old release removes none.
    let gone = [untouched(&further(0x12, "DeployContract", 1, "Proposed"))];
    assert_eq!(
        split(&table(&decided, &gone), EMPTY, NOW, &pin).unwrap_err(),
        Refusal {
            code: 1185,
            about: Some(format!(
                "undo_row_of=governance_proposals row={}",
                "12".repeat(32)
            )),
        }
    );
}

/// Somebody proposes in block A, or an attempt ends there. The row does not go on in either
/// image, so its change does not matter, and the list names the present row once.
#[test]
fn a_further_proposal_may_change_in_the_last_block() {
    let decided = known(&literal(1));
    let quiet = further(0x12, "SccpRouteGovernance", 20_000, "Rejected");
    let rows = with(&decided, [quiet.clone()]);
    let pin = sha(&table(&decided, &[]));
    let row = &quiet.1;
    for before in [
        "null".to_owned(),
        format!(r#"{{"value":{row}}}"#),
        format!(r#"{{"value":{}}}"#, row.replace("Rejected", "Proposed")),
    ] {
        let undo = [(quiet.0.clone(), before)];
        assert_eq!(
            split(&table(&rows, &undo), EMPTY, NOW, &pin),
            Ok((table(&decided, &[]), vec![quiet.0.to_ascii_lowercase()]))
        );
    }
}

/// One row of `account_rekey_records`.
fn history(alias: &str, now: &str, before: &[(&str, bool)]) -> Row {
    let former: Vec<_> = before.iter().map(|(id, _)| (*id).to_owned()).collect();
    let how: Vec<_> = before
        .iter()
        .map(|(_, same)| {
            if *same {
                AccountRekeyTransitionProvenance::AccountIdRekey
            } else {
                AccountRekeyTransitionProvenance::AliasReassignment
            }
        })
        .collect();
    (
        format!(r#"{{\"label\":\"{alias}\"}}"#),
        format!(
            r#"{{"active_account_id":"{now}","previous_account_ids":{},"transition_provenance":{}}}"#,
            json::to_json(&former).unwrap(),
            json::to_json(&how).unwrap()
        ),
    )
}

/// The account that proposed both decisions may change its key before the cut.
#[test]
fn the_proposer_may_have_another_id_only_with_proof() {
    let [old, middle, new, other] = [1, 2, 3, 4].map(literal);
    let (old, middle, new, other) = (&*old, &*middle, &*new, &*other);
    let pin = sha(&table(&known(old), &[]));
    let now = table(&known(new), &[]);
    let check = |histories: &[Row]| split(&now, &table(histories, &[]), NOW, &pin);
    let kept: Result<(String, Vec<String>), Refusal> = Ok((now.clone(), Vec::new()));

    assert_eq!(check(&[history("a", new, &[(old, true)])]), kept);
    assert_eq!(
        check(&[history("a", new, &[(old, true), (middle, true)])]),
        kept
    );
    // The alias came from somebody else before, which says nothing about later key changes.
    assert_eq!(
        check(&[
            history("a", new, &[(other, false), (old, true)]),
            history("b", other, &[]),
        ]),
        kept
    );

    let refused = Err(Refusal::from(1156));
    for histories in [
        // An account without an alias has no history.
        vec![],
        vec![history("a", new, &[])],
        vec![history("a", new, &[(other, true)])],
        // Another account has the history.
        vec![history("a", other, &[(old, true)])],
        // The alias went from the old account to the new one, which is somebody else.
        vec![history("a", new, &[(old, false)])],
        vec![history("a", new, &[(old, true), (middle, false)])],
    ] {
        assert_eq!(check(&histories), refused, "{histories:?}");
    }
    let (alias, row) = history("a", new, &[(old, true), (middle, true)]);
    let short = row.replacen(&format!(r#""{old}","#), "", 1);
    assert_ne!(short, row);
    assert_eq!(check(&[(alias, short)]), Err(Refusal::from(1187)));

    // The proof covers the ID only. Another decision or two proposers are refused.
    let proof = table(&[history("a", new, &[(old, true)])], &[]);
    let mut rows = known(new);
    rows[1] = known(old).swap_remove(1);
    assert_eq!(split(&table(&rows, &[]), &proof, NOW, &pin), refused);
    for (from, to) in [
        (r#""created_height":17891"#, r#""created_height":17890"#),
        (r#""status":"Enacted""#, r#""status":"Proposed""#),
        (r#""status":"Enacted""#, r#""status":"Enacted","other":0"#),
    ] {
        let changed = now.replacen(from, to, 1);
        assert_ne!(changed, now);
        assert_eq!(split(&changed, &proof, NOW, &pin), refused, "{from}");
    }
    let mut rows = known(old);
    rows.pop();
    assert_eq!(split(&table(&rows, &[]), EMPTY, NOW, &pin), refused);
}

// ---- further attempts ----

/// One attempt in the form of the old release, with the members that this part reads and one
/// that it does not. The last argument lists the seats that somebody took.
fn attempt(seed: u8, status: &str, execution: &str, seats: &[&str]) -> Row {
    let (id, content) = (hex::encode([seed; 32]), hex::encode([seed + 0x40; 32]));
    let seats: Vec<_> = seats.iter().map(|seat| (*seat).to_owned()).collect();
    let seats = json::to_json(&seats).unwrap();
    let row = format!(
        r#"{{"attempt":{{"id":"{id}","proposal_content_id":"{content}","sequence":0,"status":{{"status":"{status}"}}}},"generations":[{{"elections":[{{"accepted":[]}},{{"accepted":{seats}}}]}},{{"elections":[]}}],"execution":{execution},"other":0}}"#
    );
    (id, row)
}

fn outcome(name: &str) -> String {
    format!(r#"{{"at":{{"height":22000}},"outcome":{{"outcome":"{name}"}}}}"#)
}

fn ballot(scope: u8, attempt: &str) -> Row {
    (
        hex::encode([scope; 64]),
        format!(r#"{{"context":{{"body_context":{{"governance_attempt_id":"{attempt}"}}}}}}"#),
    )
}

fn row(key: &str) -> Row {
    (key.to_owned(), format!(r#"{{"commitment":"{key}"}}"#))
}

/// The rows of the two decisions in the first three stores, in the order of their keys.
fn reviewed_rows() -> [Vec<Row>; 3] {
    let ids = DECISIONS.iter().map(|d| d.attempt);
    let attempts = ids
        .clone()
        .map(|id| (id.to_owned(), r#"{"attempt":0}"#.to_owned()));
    [
        with(&[], attempts),
        with(&[], ids.zip(1..).map(|(id, scope)| ballot(scope, id))),
        with(&[], (0..10).map(|n| row(&format!("seat-{n}")))),
    ]
}

/// [`beyond`] for the decisions and `more` rows in each store. The undo images are empty.
fn open_work(more: [&[Row]; 3], due: &[&str]) -> Result<([String; 3], Vec<Archived>), Refusal> {
    let mut stores = reviewed_rows();
    for (store, more) in stores.iter_mut().zip(more) {
        *store = with(store, more.iter().cloned());
    }
    let [attempts, ballots, credentials] = stores.map(|rows| table(&rows, &[]));
    beyond([&attempts, &ballots, &credentials], &index(due))
}

fn index(due: &[&str]) -> String {
    let rows: Vec<_> = due
        .iter()
        .map(|id| ((*id).to_owned(), "[]".to_owned()))
        .collect();
    table(&rows, &[])
}

fn about(code: u32, about: &str) -> Refusal {
    Refusal {
        code,
        about: Some(about.to_owned()),
    }
}

/// Any account can open an attempt for a recorded proposal of the bridge, and nobody can remove
/// one. Before 26 December 2026 the first one refused every later cut.
#[test]
fn an_attempt_that_never_took_effect_stays_in_the_archive_with_everything_that_belongs_to_it() {
    let decided = reviewed_rows().map(|rows| table(&rows, &[]));
    assert_eq!(open_work([&[]; 3], &[]), Ok((decided.clone(), Vec::new())));

    // Two are open, one of them approved, and four have ended.
    let attempts = [
        attempt(0x11, "Active", "null", &["mine", "yours"]),
        attempt(0x12, "Certified", "null", &[]),
        attempt(0x13, "Rejected", "null", &["his"]),
        attempt(0x14, "Superseded", &outcome("Superseded"), &[]),
        attempt(0x15, "ExecutionFailed", &outcome("ExecutionFailed"), &[]),
        // The approval of a Parliament that binds nobody ends an attempt.
        attempt(0x16, "Certified", "null", &[]),
    ];
    let due = [attempts[0].0.as_str(), attempts[1].0.as_str()];
    let ballots = [ballot(0x71, due[0]), ballot(0x72, &attempts[2].0)];
    // "yours" is a seat whose credential is not there.
    let credentials = [row("his"), row("mine")];
    let (stores, rows) = open_work([&attempts, &ballots, &credentials], &due).unwrap();
    // Nothing of the decisions changes, so the pins still decide about them.
    assert_eq!(stores, decided);

    let mut expected = Vec::new();
    let mut add = |table, key: &str, text: &str, why, detail| {
        expected.push(Archived {
            table,
            key: key.to_owned(),
            owner: String::new(),
            why,
            signed: false,
            undo: false,
            sha256: sha(text),
            kept: false,
            detail,
        });
    };
    for ((id, text), seed) in attempts.iter().zip(0x51u8..) {
        let why = if due.contains(&id.as_str()) {
            "an attempt in Parliament that had not ended: it ends with the cut"
        } else {
            "an attempt in Parliament that ended without an effect"
        };
        let detail = format!("proposal={}", hex::encode([seed; 32]));
        add("parliament_anonymous_attempts", id, text, why, detail);
    }
    for (scope, text) in &ballots {
        let why = "a ballot of an attempt in Parliament that never took effect";
        add(
            "parliament_anonymous_boards",
            scope,
            text,
            why,
            String::new(),
        );
    }
    for (seat, text) in &credentials {
        let why = "a credential for an attempt in Parliament that never took effect";
        add(
            "parliament_anonymous_registrations",
            seat,
            text,
            why,
            String::new(),
        );
    }
    assert_eq!(rows, expected);
}

#[test]
fn an_attempt_that_took_effect_or_has_another_form_is_refused_by_its_id() {
    let refused = |row: Row| open_work([&[row], &[], &[]], &[]).unwrap_err();
    let named = |code| about(code, &format!("attempt={}", "11".repeat(32)));
    for (status, execution) in [
        ("Enacted", outcome("Enacted")),
        // Each of the two places alone is enough.
        ("Enacted", "null".to_owned()),
        ("Superseded", outcome("Enacted")),
        ("Certified", outcome("Enacted")),
    ] {
        assert_eq!(refused(attempt(0x11, status, &execution, &[])), named(1188));
    }
    for (status, execution) in [
        ("Paused", "null".to_owned()),
        ("Superseded", "null".to_owned()),
        ("Rejected", outcome("Superseded")),
        ("Superseded", outcome("Other")),
        ("Superseded", "{}".to_owned()),
    ] {
        assert_eq!(refused(attempt(0x11, status, &execution, &[])), named(1186));
    }
    let (id, good) = attempt(0x11, "Rejected", "null", &["mine"]);
    for (from, to) in [
        // Another ID than its key, no proposal, another list of seats.
        (r#""id":"11"#, r#""id":"12"#),
        (
            r#""proposal_content_id":"51"#,
            r#""proposal_content_id":"zz"#,
        ),
        (r#""proposal_content_id":"51"#, r#""proposal_content_id":""#),
        (r#""accepted":["mine"]"#, r#""accepted":[1]"#),
        (r#""accepted":["mine"]"#, r#""accepted":null"#),
        (r#""generations""#, r#""generation""#),
        (r#""execution":null,"#, ""),
    ] {
        let bad = good.replacen(from, to, 1);
        assert_ne!(bad, good, "{from}");
        assert_eq!(refused((id.clone(), bad)), named(1186), "{to}");
    }
    // A second attempt about a decision. The old release refuses to open one.
    let second = good.replacen(&"51".repeat(32), DECISIONS[0].content, 1);
    assert_eq!(refused((id, second)), named(1186));
}

#[test]
fn the_index_must_name_exactly_the_open_attempts() {
    let open = attempt(0x11, "Active", "null", &[]);
    let ended = attempt(0x12, "Rejected", "null", &[]);
    let (first, second) = (open.0.clone(), ended.0.clone());
    let both = [open, ended];
    let check = |due: &[&str]| open_work([&both, &[], &[]], due).map(|(_, rows)| rows.len());
    let wrong = |id: &str| Err(about(1151, &format!("attempt={id}")));
    assert_eq!(check(&[&first]), Ok(2));
    assert_eq!(check(&[]), wrong(&first));
    assert_eq!(check(&[&first, &second]), wrong(&second));
    for other in ["13", DECISIONS[0].attempt] {
        assert_eq!(check(&[&first, other]), wrong(other));
    }

    // An attempt that ends in block A has an index row in the undo image only.
    let [attempts, ballots, credentials] = reviewed_rows();
    let attempts = table(&with(&attempts, both), &[]);
    let (ballots, credentials) = (table(&ballots, &[]), table(&credentials, &[]));
    let check = |due: &str| beyond([&attempts, &ballots, &credentials], due).map(|(_, r)| r.len());
    let now = [(first, "[]".to_owned())];
    let undo = |id: &str| [(id.to_owned(), r#"{"value":[]}"#.to_owned())];
    assert_eq!(check(&table(&now, &undo(&second))), Ok(2));
    assert_eq!(check(&table(&now, &undo("13"))), wrong("13"));
    for bad in ["{}", "[]", r#"{"blocks":{}}"#] {
        assert_eq!(check(bad), Err(Refusal::from(1151)));
    }
}

#[test]
fn a_ballot_or_a_credential_of_no_attempt_is_refused() {
    let known = attempt(0x11, "Rejected", "null", &["mine"]);
    let stray = ballot(0x71, &"12".repeat(32));
    assert_eq!(
        open_work([&[known.clone()], &[stray], &[]], &[]),
        Err(about(1186, &format!("ballot={}", "71".repeat(64))))
    );
    // Nobody can say which attempt a credential belongs to. So it counts as one of a decision,
    // and the digest of those refuses it.
    let decided = reviewed_rows().map(|rows| table(&rows, &[]));
    let (stores, rows) = open_work([&[known], &[], &[row("nobody")]], &[]).unwrap();
    assert_eq!(stores[..2], decided[..2]);
    assert_ne!(stores[2], decided[2]);
    assert_eq!(rows.len(), 1);
    for index in 0..3u32 {
        assert_eq!(
            reviewed(index as usize, &decided[index as usize]),
            Err(1153 + index)
        );
    }
}

/// An attempt can start, go on or end in block A.
#[test]
fn the_undo_row_of_a_further_attempt_does_not_count_and_one_of_a_decision_does() {
    let quiet = attempt(0x11, "Rejected", "null", &["mine"]);
    let changed = quiet.1.replace("Rejected", "Active");
    let [attempts, ballots, credentials] = reviewed_rows();
    let attempts_now = with(&attempts, [quiet.clone()]);
    let ballots_now = with(&ballots, [ballot(0x71, &quiet.0)]);
    let credentials_now = with(&credentials, [row("mine")]);
    let check = |undo: [&[Row]; 3]| {
        beyond(
            [
                &table(&attempts_now, undo[0]),
                &table(&ballots_now, undo[1]),
                &table(&credentials_now, undo[2]),
            ],
            EMPTY,
        )
    };
    let quietly = check([&[]; 3]);
    assert_eq!(quietly.as_ref().unwrap().1.len(), 3);
    let null = |key: &str| (key.to_owned(), "null".to_owned());
    for before in ["null".to_owned(), format!(r#"{{"value":{changed}}}"#)] {
        assert_eq!(
            check([
                &[(quiet.0.clone(), before)],
                &[null(&"71".repeat(64))],
                &[null("mine")],
            ]),
            quietly
        );
    }
    // The old release opens a decision again when an account changes its key.
    assert_eq!(check([&[untouched(&attempts[0])], &[], &[]]), quietly);

    let last = |store: &str, row: &str| Err(about(1185, &format!("undo_row_of={store} row={row}")));
    let id = DECISIONS[0].attempt;
    assert_eq!(check([&[null(id)], &[], &[]]), last(FIELDS[0], id));
    let scope = &ballots[0].0;
    assert_eq!(check([&[], &[null(scope)], &[]]), last(FIELDS[1], scope));
    let seat = "seat-0";
    assert_eq!(check([&[], &[], &[null(seat)]]), last(FIELDS[2], seat));
}

/// The message must name the proposal that a manager took up, because the operator has to act.
#[test]
fn an_ordinary_attempt_is_refused_with_its_proposal() {
    let attempt = |content: &str| {
        let row = format!(r#"{{"attempt":{{"proposal_content_id":"{content}"}}}}"#);
        table(&[("0".to_owned(), row)], &[])
    };
    let refused = |attempts: &str, ordinary: &str, due: &str| {
        close(&Cut {
            height: NOW,
            stores: [attempts, EMPTY, EMPTY, EMPTY],
            due,
            runtime_enactments: None,
            ordinary_attempts: ordinary,
            histories: EMPTY,
            revisions: [2; 4],
        })
        .unwrap_err()
    };
    let open = attempt(&"13".repeat(32));
    assert_eq!(refused(EMPTY, &open, EMPTY), named(1182, 0x13));
    let reviewed = attempt(DECISIONS[0].content);
    for quiet in [reviewed.as_str(), "[]"] {
        assert_eq!(refused(EMPTY, quiet, EMPTY), Refusal::from(1182));
    }
    // The two decisions must be there, and the index must be one.
    assert_eq!(refused(EMPTY, EMPTY, "{}"), Refusal::from(1151));
    assert_eq!(refused(EMPTY, EMPTY, EMPTY), Refusal::from(1153));
}

/// The fixed IDs are the ones that the old release derives.
#[test]
fn each_decision_has_the_id_of_its_first_attempt() {
    for d in &DECISIONS {
        let content = ProposalContentId::new(hex::decode(d.content).unwrap().try_into().unwrap());
        let id = checked_anonymous_governance_attempt_id_v1(content, 0).unwrap();
        assert_eq!(id.to_hex(), d.attempt);
    }
}

/// The four rules on the captured stores of the original network.
#[test]
#[ignore = "needs the snapshot of the original network"]
fn the_captured_stores_close_after_a_key_change_and_a_new_proposal() {
    let folder = std::env::var("TAIRA_CUT_SNAPSHOT").expect("set TAIRA_CUT_SNAPSHOT");
    let height: u64 = std::env::var("TAIRA_CUT_HEIGHT").unwrap().parse().unwrap();
    let text =
        std::fs::read_to_string(std::path::Path::new(&folder).join("snapshot.data")).unwrap();
    let state = super::super::reconstruct::parts(&text).unwrap();
    let world = super::super::reconstruct::parts(&state["world"]).unwrap();
    let get = |name: &str| &*world[name];
    let revisions = super::super::sccp::historical_revisions(&state["sccp"]).unwrap();
    let source = Cut {
        height,
        stores: FIELDS.map(get),
        due: get("parliament_anonymous_due"),
        // The table is there only after such an enactment. `close` refuses one.
        runtime_enactments: world
            .get("parliament_anonymous_runtime_enactments")
            .map(|text| text.as_ref()),
        ordinary_attempts: get("parliament_attempts"),
        histories: get("account_rekey_records"),
        revisions,
    };
    let closed = close(&source).unwrap();
    assert_eq!(closed.stores, [EMPTY; 4]);
    assert!(closed.archived.is_empty());
    let [first, second, third, _] = source.stores;
    let (_, quiet) = beyond([first, second, third], source.due).unwrap();
    assert!(quiet.is_empty(), "{quiet:?}");
    assert_eq!(closed.known, source.stores[3]);
    assert_eq!(
        project(height, source.stores, source.due, None, revisions),
        Ok([EMPTY; 4].map(str::to_owned))
    );

    // Somebody opens an attempt, and somebody takes a seat in it.
    let open = attempt(0x11, "Active", "null", &["mine"]);
    let due = index(&[&open.0]);
    let mut stores = source.stores.map(str::to_owned);
    for (store, (key, row)) in
        stores
            .iter_mut()
            .zip([open.clone(), ballot(0x71, &open.0), row("mine")])
    {
        // The keys of an object may stand in any order, and `divide` sorts them.
        *store = store.replacen(r#""blocks":{"#, &format!(r#""blocks":{{"{key}":{row},"#), 1);
    }
    let taken = Cut {
        stores: stores.each_ref().map(String::as_str),
        due: &due,
        ..source
    };
    assert_eq!(close(&taken), Ok(closed));
    let [first, second, third, _] = taken.stores;
    let (_, named) = beyond([first, second, third], taken.due).unwrap();
    let tables: Vec<_> = named.iter().map(|row| row.table).collect();
    assert_eq!(tables, FIELDS[..3]);
    let stray = Cut {
        stores: [
            source.stores[0],
            source.stores[1],
            &stores[2],
            source.stores[3],
        ],
        ..source
    };
    assert_eq!(close(&stray).unwrap_err(), Refusal::from(1155));

    // Somebody proposes, and the proposer of both decisions changes its key in block A.
    let proposals = source.stores[3];
    let root = fields(proposals, 0..proposals.len()).unwrap();
    let blocks = fields(proposals, member(&root, "blocks").unwrap()).unwrap();
    let rows: Vec<Row> = blocks
        .into_iter()
        .map(|(key, row)| (key, proposals[row].to_owned()))
        .collect();
    let row = fields(&rows[0].1, 0..rows[0].1.len()).unwrap();
    let old: String = json::from_str(&rows[0].1[member(&row, "proposer").unwrap()]).unwrap();
    let new = literal(9);
    let moved: Vec<Row> = rows
        .iter()
        .map(|(key, row)| (key.clone(), row.replacen(&old, &new, 1)))
        .collect();
    let more = further(0x13, "DeployContract", height, "Proposed");
    let histories = table(&[history("a", &new, &[(&old, true)])], &[]);
    // One block after the key change, and in a block with the key change of another account.
    let after = with(&moved, [more]);
    let undo: Vec<Row> = after.iter().map(untouched).collect();
    let quiet: &[Row] = &[];
    for undo in [quiet, undo.as_slice()] {
        let changed = table(&after, undo);
        let mut stores = source.stores;
        stores[3] = &changed;
        let cut = Cut {
            stores,
            histories: &histories,
            ..source
        };
        let closed = close(&cut).unwrap();
        assert_eq!(closed.known, table(&moved, &[]));
        assert_eq!(closed.archived, ["13".repeat(32)]);
        assert!(project(height, stores, source.due, None, revisions).is_err());
        assert_eq!(
            close(&Cut {
                histories: EMPTY,
                ..cut
            })
            .unwrap_err(),
            Refusal::from(1156)
        );
    }
}
