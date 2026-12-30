//! Generate the private Kaigi fixture shared by every SDK, and check SDK proofs.
//!
//! `cargo run -p iroha_core_zk --example kaigi_sdk_fixtures -- generate <fixture.json>`
//! writes one valid case per action and every negative variant with its stable code.
//! Proofs are randomized, so each run writes different, equally valid proof bytes.
//!
//! `… -- verify <fixture.json> <directory>` reads the `<sdk>-<case>.norito`
//! `InstructionBox` frames that SDK tests wrote and verifies each contained proof.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use iroha_core_zk::kaigi_client_v1::{
    KaigiAuthorizationWitnessV1, KaigiStatementActionV1 as Action, KaigiStatementArtifactsV1,
    KaigiStatementOutputsV1, KaigiStatementV1, derive_kaigi_statement_v1,
    kaigi_verifying_key_hashes_v1, prove_kaigi_statement_v1, take_kaigi_blinding_v1,
    verify_kaigi_artifacts_bytes_v1, verify_kaigi_statement_v1,
};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::{
        InstructionBox,
        kaigi::{CreateKaigi, EndKaigi, JoinKaigi, LeaveKaigi, RecordKaigiUsage},
    },
    kaigi::{
        KAIGI_STALE_ROSTER_ROOT_ERROR_V1, KAIGI_STALE_USAGE_CONTEXT_ERROR_V1, KaigiId,
        KaigiParticipantCommitment, KaigiParticipantNullifier, KaigiPrivacyMode, KaigiRecord,
        KaigiRoomPolicy, NewKaigi, scalar::KaigiAuthorizationScalarV1,
    },
};
use norito::{json, json::Value};
use std::{error::Error, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const CHAIN_DISCRIMINANT: u16 = 753;
const DOMAIN: &str = "kaigi.universal";
const CALL: &str = "private-room";
const SEQUENCE: u64 = 1;
const SEGMENT: u32 = 3;
const DURATION_MS: u64 = 60_000;
const BILLED_GAS: u64 = 345;
const ENDED_AT_MS: u64 = 1_800_000_000_000;
// Public disposable openings of this fixture, never wallet credentials.
const HOST_BLINDING: [u8; 32] = [0x11; 32];
const PARTICIPANT_BLINDING: [u8; 32] = [0x22; 32];
const WRONG_BLINDING: [u8; 32] = [0x33; 32];
const REJECTED: i32 = -704;

struct Case {
    name: &'static str,
    statement: KaigiStatementV1,
    artifacts: KaigiStatementArtifactsV1,
    key_hash: [u8; 32],
}

/// One altered input of a valid case. Absent parts keep the case's own value.
#[derive(Default)]
struct Change {
    statement: Option<Vec<u8>>,
    outputs: Option<Vec<u8>>,
    proof: Option<Vec<u8>>,
    key_hash: Option<Vec<u8>>,
}

fn account(seed: u8) -> AccountId {
    let key = PrivateKey::from_bytes(Algorithm::Ed25519, &[seed; 32]).expect("fixture key");
    AccountId::new(
        KeyPair::from_private_key(key)
            .expect("fixture key pair")
            .public_key()
            .clone(),
    )
}

fn network(seed: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([seed; 32])))
}

fn call(name: &str) -> KaigiId {
    json::from_value(json!({ "domain_id": DOMAIN, "call_name": name })).expect("fixture call")
}

fn witness(mut blinding: [u8; 32]) -> KaigiAuthorizationWitnessV1 {
    take_kaigi_blinding_v1(&mut blinding).expect("fixture blinding")
}

fn literal(account: &AccountId) -> String {
    account
        .to_i105_for_discriminant(CHAIN_DISCRIMINANT)
        .expect("fixture account literal")
}

fn blinding(name: &str) -> [u8; 32] {
    match name {
        "join" | "leave" => PARTICIPANT_BLINDING,
        _ => HOST_BLINDING,
    }
}

fn cases() -> Result<Vec<Case>> {
    let [authorization, usage] = kaigi_verifying_key_hashes_v1()?;
    let statement = |action| KaigiStatementV1 {
        network_id: network(7),
        call_id: call(CALL),
        host_id: account(1),
        action,
    };
    let prove = |name, action, key_hash| -> Result<Case> {
        let statement = statement(action);
        let artifacts = prove_kaigi_statement_v1(&statement, witness(blinding(name)))?;
        Ok(Case {
            name,
            statement,
            artifacts,
            key_hash,
        })
    };
    let create = prove("create", Action::HostCreate, authorization)?;
    let join = prove(
        "join",
        Action::Join {
            subject_id: account(2),
            participation_sequence: SEQUENCE,
        },
        authorization,
    )?;
    let host_commitment = create.artifacts.outputs.commitment;
    let active_commitment = join.artifacts.outputs.commitment;
    let authorization_root = KaigiRecord::compute_roster_root(&[KaigiParticipantCommitment {
        commitment: active_commitment,
    }]);
    Ok(vec![
        create,
        join,
        prove(
            "leave",
            Action::Leave {
                subject_id: account(2),
                participation_sequence: SEQUENCE,
                active_commitment,
            },
            authorization,
        )?,
        prove(
            "end",
            Action::HostEnd {
                authorization_root,
                host_commitment,
            },
            authorization,
        )?,
        prove(
            "usage",
            Action::Usage {
                authorization_root,
                segment_index: SEGMENT,
                duration_ms: DURATION_MS,
                billed_gas: BILLED_GAS,
                host_commitment,
            },
            usage,
        )?,
    ])
}

/// The instruction every SDK builder must encode for this case. Leaving signs with
/// the account's rekey successor while the proof keeps the original identity.
fn instruction(name: &str, artifacts: &KaigiStatementArtifactsV1) -> InstructionBox {
    let KaigiStatementOutputsV1 {
        commitment,
        nullifier,
        pre_roster_root,
    } = artifacts.outputs;
    let proof = Some(artifacts.proof.clone());
    let opening = Some(KaigiParticipantCommitment { commitment });
    let digest = Some(KaigiParticipantNullifier { digest: nullifier });
    let root = Some(pre_roster_root);
    match name {
        "create" => {
            let mut room = NewKaigi::with_defaults(call(CALL), account(1));
            room.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
            room.room_policy = KaigiRoomPolicy::Authenticated;
            CreateKaigi {
                call: room,
                commitment: opening,
                nullifier: digest,
                roster_root: root,
                proof,
            }
            .into()
        }
        "join" => JoinKaigi {
            call_id: call(CALL),
            participant: account(2),
            commitment: opening,
            nullifier: digest,
            roster_root: root,
            proof,
        }
        .into(),
        "leave" => LeaveKaigi {
            call_id: call(CALL),
            participant: account(3),
            commitment: opening,
            nullifier: digest,
            roster_root: root,
            proof,
        }
        .into(),
        "end" => EndKaigi {
            call_id: call(CALL),
            ended_at_ms: Some(ENDED_AT_MS),
            commitment: opening,
            nullifier: digest,
            roster_root: root,
            proof,
        }
        .into(),
        _ => RecordKaigiUsage {
            call_id: call(CALL),
            duration_ms: DURATION_MS,
            billed_gas: BILLED_GAS,
            usage_commitment: Some(nullifier),
            proof,
        }
        .into(),
    }
}

/// Read back the artifacts an instruction carries. A usage instruction names only
/// its own commitment; the other two outputs are call state from the statement.
fn carried(
    instruction: &InstructionBox,
    statement: &KaigiStatementV1,
) -> Result<KaigiStatementArtifactsV1> {
    let any = instruction.as_any();
    let (commitment, nullifier, root, proof) =
        if let Some(create) = any.downcast_ref::<CreateKaigi>() {
            (
                create.commitment,
                create.nullifier,
                create.roster_root,
                &create.proof,
            )
        } else if let Some(join) = any.downcast_ref::<JoinKaigi>() {
            (
                join.commitment,
                join.nullifier,
                join.roster_root,
                &join.proof,
            )
        } else if let Some(leave) = any.downcast_ref::<LeaveKaigi>() {
            (
                leave.commitment,
                leave.nullifier,
                leave.roster_root,
                &leave.proof,
            )
        } else if let Some(end) = any.downcast_ref::<EndKaigi>() {
            (end.commitment, end.nullifier, end.roster_root, &end.proof)
        } else if let (
            Some(usage),
            Action::Usage {
                authorization_root,
                host_commitment,
                ..
            },
        ) = (any.downcast_ref::<RecordKaigiUsage>(), &statement.action)
        {
            (
                Some(KaigiParticipantCommitment {
                    commitment: *host_commitment,
                }),
                usage
                    .usage_commitment
                    .map(|digest| KaigiParticipantNullifier { digest }),
                Some(*authorization_root),
                &usage.proof,
            )
        } else {
            return Err("frame is not a private Kaigi instruction".into());
        };
    let (Some(commitment), Some(nullifier), Some(pre_roster_root), Some(proof)) =
        (commitment, nullifier, root, proof.clone())
    else {
        return Err("instruction lacks a private artifact".into());
    };
    Ok(KaigiStatementArtifactsV1 {
        outputs: KaigiStatementOutputsV1 {
            commitment: commitment.commitment,
            nullifier: nullifier.digest,
            pre_roster_root,
        },
        proof,
    })
}

/// Alter the public statement and give the artifacts the altered pre-state digest,
/// so only the proof itself can refuse it.
fn restated(case: &Case, alter: impl FnOnce(&mut KaigiStatementV1)) -> Result<Change> {
    let mut statement = case.statement.clone();
    alter(&mut statement);
    let original = case.artifacts.outputs;
    let root = match &statement.action {
        Action::HostEnd {
            authorization_root, ..
        }
        | Action::Usage {
            authorization_root, ..
        } => *authorization_root,
        // An opening that no longer fits its stored commitment has no digest to restate.
        _ => derive_kaigi_statement_v1(&statement, &witness(blinding(case.name)))
            .map_or(original.pre_roster_root, |outputs| outputs.pre_roster_root),
    };
    let outputs = KaigiStatementOutputsV1 {
        pre_roster_root: root,
        ..original
    };
    Ok(Change {
        statement: Some(statement.to_frame()?),
        outputs: Some(outputs.to_bytes().to_vec()),
        ..Change::default()
    })
}

fn negatives(cases: &[Case]) -> Result<Vec<(&'static str, &'static str, i32, Change)>> {
    let [create, join, leave, end, usage] = cases else {
        return Err("five cases expected".into());
    };
    let mut all = Vec::new();
    let other_scalar = KaigiAuthorizationScalarV1::from_le_bytes([5; 32]).expect("canonical");
    let outputs =
        |case: &Case, alter: fn(&mut KaigiStatementOutputsV1, KaigiAuthorizationScalarV1)| {
            let mut outputs = case.artifacts.outputs;
            alter(&mut outputs, other_scalar);
            Change {
                outputs: Some(outputs.to_bytes().to_vec()),
                ..Change::default()
            }
        };
    for (name, case) in [
        ("create", create),
        ("join", join),
        ("end", end),
        ("usage", usage),
    ] {
        all.push((
            name,
            "changed_network",
            REJECTED,
            restated(case, |statement| {
                statement.network_id = network(8);
            })?,
        ));
        all.push((
            name,
            "changed_call",
            REJECTED,
            restated(case, |statement| {
                statement.call_id = call("other-room");
            })?,
        ));
        all.push((
            name,
            "changed_host",
            REJECTED,
            restated(case, |statement| {
                statement.host_id = account(4);
            })?,
        ));
    }
    all.push((
        "join",
        "changed_account",
        REJECTED,
        restated(join, |statement| {
            statement.action = Action::Join {
                subject_id: account(4),
                participation_sequence: SEQUENCE,
            };
        })?,
    ));
    all.push((
        "join",
        "changed_sequence",
        REJECTED,
        restated(join, |statement| {
            statement.action = Action::Join {
                subject_id: account(2),
                participation_sequence: SEQUENCE + 1,
            };
        })?,
    ));
    all.push((
        "join",
        "changed_action",
        REJECTED,
        restated(join, |statement| {
            statement.action = leave.statement.action.clone();
        })?,
    ));
    all.push((
        "leave",
        "changed_action",
        REJECTED,
        restated(leave, |statement| {
            statement.action = join.statement.action.clone();
        })?,
    ));
    all.push((
        "create",
        "changed_action",
        REJECTED,
        restated(create, |statement| {
            statement.action = end.statement.action.clone();
        })?,
    ));
    all.push((
        "leave",
        "changed_sequence",
        REJECTED,
        restated(leave, |statement| {
            if let Action::Leave {
                participation_sequence,
                ..
            } = &mut statement.action
            {
                *participation_sequence += 1;
            }
        })?,
    ));
    all.push((
        "leave",
        "changed_account",
        REJECTED,
        Change {
            statement: Some(
                KaigiStatementV1 {
                    action: Action::Leave {
                        subject_id: account(4),
                        participation_sequence: SEQUENCE,
                        active_commitment: join.artifacts.outputs.commitment,
                    },
                    ..leave.statement.clone()
                }
                .to_frame()?,
            ),
            ..Change::default()
        },
    ));
    all.push((
        "leave",
        "changed_stored_commitment",
        REJECTED,
        Change {
            statement: Some(
                KaigiStatementV1 {
                    action: Action::Leave {
                        subject_id: account(2),
                        participation_sequence: SEQUENCE,
                        active_commitment: other_scalar,
                    },
                    ..leave.statement.clone()
                }
                .to_frame()?,
            ),
            ..Change::default()
        },
    ));
    let empty_root = create.artifacts.outputs.pre_roster_root;
    all.push((
        "end",
        "changed_authorization_root",
        REJECTED,
        restated(end, |statement| {
            if let Action::HostEnd {
                authorization_root, ..
            } = &mut statement.action
            {
                *authorization_root = empty_root;
            }
        })?,
    ));
    let billed = |alter: fn(&mut u32, &mut u64, &mut u64)| {
        restated(usage, move |statement| {
            if let Action::Usage {
                segment_index,
                duration_ms,
                billed_gas,
                ..
            } = &mut statement.action
            {
                alter(segment_index, duration_ms, billed_gas);
            }
        })
    };
    all.push((
        "usage",
        "changed_segment",
        REJECTED,
        billed(|segment, _, _| *segment += 1)?,
    ));
    all.push((
        "usage",
        "changed_duration",
        REJECTED,
        billed(|_, duration, _| *duration += 1)?,
    ));
    all.push((
        "usage",
        "changed_billed_gas",
        REJECTED,
        billed(|_, _, gas| *gas += 1)?,
    ));
    all.push((
        "usage",
        "changed_authorization_root",
        REJECTED,
        restated(usage, |statement| {
            if let Action::Usage {
                authorization_root, ..
            } = &mut statement.action
            {
                *authorization_root = empty_root;
            }
        })?,
    ));
    for (name, case) in [("join", join), ("usage", usage)] {
        all.push((
            name,
            "changed_digest",
            REJECTED,
            outputs(case, |outputs, _| {
                outputs.pre_roster_root = Hash::new(b"another pre-state");
            }),
        ));
        all.push((
            name,
            "changed_commitment",
            REJECTED,
            outputs(case, |outputs, other| {
                outputs.commitment = other;
            }),
        ));
        all.push((
            name,
            "changed_nullifier",
            REJECTED,
            outputs(case, |outputs, other| {
                outputs.nullifier = other;
            }),
        ));
    }
    let key = |bytes: Vec<u8>| Change {
        key_hash: Some(bytes),
        ..Change::default()
    };
    let (authorization_key, usage_key) = (join.key_hash.to_vec(), usage.key_hash.to_vec());
    all.push(("join", "foreign_key", -705, key(vec![0x5b; 32])));
    all.push(("join", "usage_key", -705, key(usage_key)));
    all.push(("usage", "authorization_key", -705, key(authorization_key)));
    all.push(("join", "short_key_hash", -701, key(vec![0x5b; 31])));
    let proof = |bytes: Vec<u8>| Change {
        proof: Some(bytes),
        ..Change::default()
    };
    let envelope = &join.artifacts.proof;
    all.push((
        "join",
        "truncated_proof",
        REJECTED,
        proof(envelope[..envelope.len() - 1].to_vec()),
    ));
    all.push((
        "join",
        "trailing_proof",
        REJECTED,
        proof([envelope.as_slice(), &[0]].concat()),
    ));
    let mut corrupted = envelope.clone();
    let last = corrupted.len() - 40;
    corrupted[last] ^= 1;
    all.push(("join", "corrupted_proof", REJECTED, proof(corrupted)));
    all.push(("join", "missing_proof", REJECTED, proof(Vec::new())));
    all.push((
        "join",
        "other_proof",
        REJECTED,
        proof(leave.artifacts.proof.clone()),
    ));
    all.push((
        "usage",
        "authorization_proof",
        REJECTED,
        proof(envelope.clone()),
    ));
    let raw = join.artifacts.outputs.to_bytes();
    all.push((
        "join",
        "truncated_outputs",
        REJECTED,
        Change {
            outputs: Some(raw[..95].to_vec()),
            proof: Some(Vec::new()),
            ..Change::default()
        },
    ));
    all.push((
        "join",
        "non_canonical_scalar",
        REJECTED,
        Change {
            outputs: Some([&[0xff; 32][..], &raw[32..]].concat()),
            ..Change::default()
        },
    ));
    let frame = |bytes: Vec<u8>| Change {
        statement: Some(bytes),
        ..Change::default()
    };
    let valid = join.statement.to_frame()?;
    all.push((
        "join",
        "truncated_statement",
        -702,
        frame(valid[..valid.len() - 1].to_vec()),
    ));
    all.push((
        "join",
        "trailing_statement",
        -702,
        frame([valid.as_slice(), &[0]].concat()),
    ));
    for (label, subject_id, participation_sequence) in [
        ("sequence_zero", account(2), 0),
        ("host_joins", account(1), SEQUENCE),
    ] {
        let statement = KaigiStatementV1 {
            action: Action::Join {
                subject_id,
                participation_sequence,
            },
            ..join.statement.clone()
        };
        all.push(("join", label, -702, frame(statement.to_frame()?)));
    }
    let mut empty = usage.statement.clone();
    if let Action::Usage { duration_ms, .. } = &mut empty.action {
        *duration_ms = 0;
    }
    all.push(("usage", "zero_duration", -702, frame(empty.to_frame()?)));
    Ok(all)
}

/// Render one negative after checking that this build refuses it with its code.
fn negative(
    cases: &[Case],
    (name, label, code, change): (&str, &str, i32, Change),
) -> Result<Value> {
    let case = cases
        .iter()
        .find(|case| case.name == name)
        .ok_or("unknown case")?;
    let mut rendered = json::Map::new();
    for (key, value) in [
        ("case", json!(name)),
        ("name", json!(label)),
        ("code", json!(code)),
    ] {
        rendered.insert(key.to_owned(), value);
    }
    let mut part = |key: &str, bytes: &Option<Vec<u8>>, original: Vec<u8>| match bytes {
        Some(bytes) => {
            rendered.insert(key.to_owned(), json!(BASE64.encode(bytes)));
            bytes.clone()
        }
        None => original,
    };
    let statement = part("statement", &change.statement, case.statement.to_frame()?);
    let outputs = part(
        "outputs",
        &change.outputs,
        case.artifacts.outputs.to_bytes().to_vec(),
    );
    let proof = part("proof", &change.proof, case.artifacts.proof.clone());
    let key_hash = part("key_hash", &change.key_hash, case.key_hash.to_vec());
    match verify_kaigi_artifacts_bytes_v1(&statement, &[outputs, proof].concat(), &key_hash) {
        Err(error) if error.code() as i32 == code => Ok(Value::Object(rendered)),
        other => Err(format!("{name}/{label} expected {code}, found {other:?}").into()),
    }
}

fn fixture() -> Result<Value> {
    let cases = cases()?;
    let mut rendered = Vec::new();
    for case in &cases {
        verify_kaigi_statement_v1(&case.statement, &case.artifacts, &case.key_hash)?;
        let outputs = case.artifacts.outputs;
        let instruction = instruction(case.name, &case.artifacts);
        rendered.push(json!({
            "name": (case.name),
            "statement": (BASE64.encode(case.statement.to_frame()?)),
            "commitment": (hex::encode(outputs.commitment.as_bytes())),
            "nullifier": (hex::encode(outputs.nullifier.as_bytes())),
            "pre_roster_root": (hex::encode(outputs.pre_roster_root.as_ref())),
            "proof": (BASE64.encode(&case.artifacts.proof)),
            "instruction": (BASE64.encode(norito::to_bytes(&instruction)?)),
        }));
    }
    let negatives = negatives(&cases)?
        .into_iter()
        .map(|change| negative(&cases, change))
        .collect::<Result<Vec<_>>>()?;
    let [authorization, usage] = kaigi_verifying_key_hashes_v1()?;
    Ok(json!({
        "format": "iroha-kaigi-private-proofs-v1",
        "chain_discriminant": CHAIN_DISCRIMINANT,
        "network_id": (hex::encode(network(7).as_bytes())),
        "domain_id": DOMAIN,
        "call_name": CALL,
        "host_id": (literal(&account(1))),
        "participant_id": (literal(&account(2))),
        "successor_id": (literal(&account(3))),
        "host_blinding": (hex::encode(HOST_BLINDING)),
        "participant_blinding": (hex::encode(PARTICIPANT_BLINDING)),
        "wrong_blinding": (hex::encode(WRONG_BLINDING)),
        "participation_sequence": SEQUENCE,
        "segment_index": SEGMENT,
        "duration_ms": DURATION_MS,
        "billed_gas": BILLED_GAS,
        "ended_at_ms": ENDED_AT_MS,
        "authorization_key_hash": (hex::encode(authorization)),
        "usage_key_hash": (hex::encode(usage)),
        "stale_roster_root_error": KAIGI_STALE_ROSTER_ROOT_ERROR_V1,
        "stale_usage_context_error": KAIGI_STALE_USAGE_CONTEXT_ERROR_V1,
        "cases": rendered,
        "negatives": negatives
    }))
}

/// Verify every SDK-built instruction against the fixture's statement for its case.
fn verify(fixture: &Path, directory: &Path) -> Result<usize> {
    let fixture: Value = json::from_slice(&fs::read(fixture)?)?;
    let [authorization, usage] = kaigi_verifying_key_hashes_v1()?;
    let cases = fixture["cases"].as_array().ok_or("fixture has no cases")?;
    let mut verified = 0;
    let mut entries = fs::read_dir(directory)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|extension| extension != "norito")
        {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or("invalid file name")?;
        let (sdk, name) = stem.split_once('-').ok_or("expected <sdk>-<case>.norito")?;
        let case = cases
            .iter()
            .find(|case| case["name"].as_str() == Some(name))
            .ok_or_else(|| format!("{stem}: unknown case"))?;
        let statement = KaigiStatementV1::from_frame(
            &BASE64.decode(case["statement"].as_str().ok_or("missing statement")?)?,
        )?;
        let decoded: InstructionBox = norito::decode_from_bytes(&fs::read(&path)?)?;
        let artifacts = carried(&decoded, &statement)?;
        if decoded != instruction(name, &artifacts) {
            return Err(format!("{stem}: instruction fields differ from the fixture").into());
        }
        let key_hash = if name == "usage" {
            usage
        } else {
            authorization
        };
        verify_kaigi_statement_v1(&statement, &artifacts, &key_hash)
            .map_err(|error| format!("{stem}: {error}"))?;
        println!("verified {name} proof built by {sdk}");
        verified += 1;
    }
    if verified == 0 {
        return Err("no SDK instruction found".into());
    }
    Ok(verified)
}

fn main() -> Result<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["generate", output] => {
            fs::write(output, json::to_string_pretty(&fixture()?)? + "\n")?;
        }
        ["verify", fixture, directory] => {
            println!(
                "{} SDK proofs verified",
                verify(fixture.as_ref(), directory.as_ref())?
            );
        }
        _ => {
            return Err(
                "usage: generate <fixture.json> | verify <fixture.json> <directory>".into(),
            );
        }
    }
    Ok(())
}
