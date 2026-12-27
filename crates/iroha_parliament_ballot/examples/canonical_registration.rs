//! Public signed registration diagnostic for the candidate row only.
//!
//! `generate DIR` publishes fixed test inputs under a private parent. `admit DIR CASE`
//! checks their framing and signature, without verifying the proof. `verify DIR CASE`
//! runs the same prefix and then the typed registration verifier. Cases are
//! `valid`, `late-invalid`, `wrong-signer`, `wrong-body` and `tampered`.
//!
//! All keys, credentials and tapes here are synthetic public test material. Never
//! supply wallet material. This does not establish ledger eligibility, a one-use
//! execution original, resource containment, timing or production qualification.

use std::{error::Error, ffi::OsString, path::Path, process::ExitCode, time::Duration};

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    block::BlockHeader,
    governance::{
        anonymous_ballot::{
            BallotBodyContextV1, CredentialCommitmentV1, CredentialRegistrationV1,
            RegisterParliamentCredentialV1 as Input, RegistrationAuthorizationV1,
            RegistrationProofBytesV1, digests::authority_binding_v1,
        },
        types::{AssignmentId, BodyElectionAttemptId, GovernanceAttemptId, ParliamentBody},
    },
    prelude::{Algorithm, Hash, HashOf, KeyPair},
    transaction::{Executable, FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_fs::PrivateDirectory;
use iroha_parliament_ballot::{
    PROOF_ROW_V1,
    inputs::{ProofValueV1, body_context_input_v1, proof_profile_v1, registration_context_v1},
    registration::{RegistrationErrorV1, verify_registration_v1},
};
use iroha_parliament_ballot_proof::{
    credential::CredentialSecret,
    profile::{ProofField, Role},
    proving::ProvingTape,
    registration::{self, RegistrationRelation, RegistrationStatement},
};
use iroha_zkp_vole::{
    field::Gf256,
    proof::{self, ProofError},
};
use norito::json::JsonSerialize;

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const CASES: [&str; 5] = [
    "valid",
    "late-invalid",
    "wrong-signer",
    "wrong-body",
    "tampered",
];
// A diagnostic file bound for this single Ed25519 fixture, not the chain's transaction limit.
const SIGNED_LIMIT: usize = 256 * 1024;
const SIGNER: &[u8] = b"PARL/public-registration-fixture/member/v1";

fn body() -> Result<BallotBodyContextV1> {
    let governance_attempt_id = GovernanceAttemptId::new([0x11; 32]);
    let body_role = ParliamentBody::PolicyJury;
    Ok(BallotBodyContextV1 {
        network_id: NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0x5b; 32]),
        )),
        governance_attempt_id,
        election_attempt_id: BodyElectionAttemptId::derive_checked_v1(
            governance_attempt_id,
            body_role,
            0,
        )?,
        body_role,
    })
}

fn builder(network: NetworkId, signer: &AccountId, input: &Input) -> TransactionBuilder {
    let mut tx = TransactionBuilder::new(
        network,
        signer.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([input.clone()]);
    tx.set_creation_time(Duration::from_millis(1_700_000_000_000));
    tx
}

// Only the generator calls the prover or inspects the raw backend verdict.
fn proofs(body: &BallotBodyContextV1, signer: &AccountId) -> Result<(Input, Input)> {
    let profile = proof_profile_v1()?;
    let secret = CredentialSecret::from_bytes(&[0x63; 48]);
    let assignment = AssignmentId::derive_checked_v1(body.election_attempt_id, signer)?;
    let statement = RegistrationStatement::for_secret(
        &profile,
        &secret,
        body_context_input_v1(body)?,
        registration_context_v1(body, &authority_binding_v1(signer)?, &assignment)?,
    )?;
    let mut bytes = registration::prove(
        PROOF_ROW_V1,
        &statement,
        &secret,
        ProvingTape::from_bytes(&[0x39; 112]),
    )?;
    registration::verify(PROOF_ROW_V1, &statement, &bytes)?;
    let input = |proof| -> Result<Input> {
        Ok(Input {
            governance_attempt_id: body.governance_attempt_id,
            election_attempt_id: body.election_attempt_id,
            registration: CredentialRegistrationV1 {
                commitment: CredentialCommitmentV1::from_proof(statement.commitment()),
                authorization: RegistrationAuthorizationV1::from_proof(statement.auth()),
                proof: RegistrationProofBytesV1::new(proof)?,
            },
        })
    };
    let valid = input(bytes.clone())?;
    let coefficient = PROOF_ROW_V1
        .proof_layout(Role::Registration)
        .into_iter()
        .find(|segment| segment.field == ProofField::Coefficients && segment.len > 0)
        .ok_or("missing registration coefficient")?;
    *bytes
        .get_mut(coefficient.offset)
        .ok_or("invalid coefficient offset")? ^= 1;
    let instance = statement.instance(&profile)?;
    if proof::verify::<Gf256, _>(
        &profile.context(Role::Registration)?,
        &RegistrationRelation,
        instance.public(),
        instance.mu(),
        &bytes,
    ) != Err(ProofError::ChallengeMismatch)
    {
        return Err("coefficient mutation did not reach challenge mismatch".into());
    }
    Ok((valid, input(bytes)?))
}

fn generate(path: &Path) -> Result<()> {
    let parent = PrivateDirectory::open(path.parent().ok_or("missing parent")?)?;
    let name = path.file_name().ok_or("missing fixture name")?;
    if parent.open_child_optional(name)?.is_some() {
        return Err("fixture destination already exists".into());
    }
    let body = body()?;
    let key = KeyPair::try_from_seed(SIGNER.to_vec(), Algorithm::Ed25519)?;
    let other = KeyPair::try_from_seed(
        b"PARL/public-registration-fixture/other/v1".to_vec(),
        Algorithm::Ed25519,
    )?;
    let (valid, late) = proofs(&body, &AccountId::new(key.public_key().clone()))?;
    let mut foreign = valid.clone();
    foreign.election_attempt_id = BodyElectionAttemptId::derive_checked_v1(
        body.governance_attempt_id,
        ParliamentBody::ConfirmationJury,
        0,
    )?;
    let mut files = vec![("body.nrt".to_owned(), norito::encode_canonical(&body)?)];
    for case in CASES {
        let input = match case {
            "late-invalid" => &late,
            "wrong-body" => &foreign,
            _ => &valid,
        };
        let key = if case == "wrong-signer" { &other } else { &key };
        let signer = AccountId::new(key.public_key().clone());
        // Re-sign the mutated instruction so its adapter reaches proof verification.
        let tx = builder(body.network_id, &signer, input).try_sign(key.private_key())?;
        tx.verify_signature()?;
        let mut wire = tx.encode_wire_v1()?;
        if case == "tampered" {
            *wire.last_mut().ok_or("empty signed transaction")? ^= 1;
        }
        files.push((
            format!("{case}.instruction.nrt"),
            norito::encode_canonical(input)?,
        ));
        files.push((format!("{case}.signed.nrt"), norito::encode_canonical(&tx)?));
        files.push((format!("{case}.signed.v1"), wire));
    }
    let borrowed: Vec<_> = files
        .iter()
        .map(|(name, data)| (name.as_str(), data.as_slice()))
        .collect();
    parent.publish_private_child(name, &borrowed)?;
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Generated,
    Admitted,
    Accepted,
    Rejected(&'static str),
}

fn evaluate(path: &Path, case: &str, verify: bool) -> Result<Outcome> {
    if !CASES.contains(&case) {
        return Err("unknown registration case".into());
    }
    // The case name selects files only. Every verdict follows from the actual bytes.
    let dir = PrivateDirectory::open(path)?;
    let context: BallotBodyContextV1 = norito::decode_canonical(&dir.read("body.nrt", 4096)?)?;
    if context != body()? {
        return Err("foreign public fixture context".into());
    }
    let frame = dir.read(format!("{case}.signed.nrt"), SIGNED_LIMIT)?;
    let wire = dir.read(format!("{case}.signed.v1"), SIGNED_LIMIT)?;
    let tx: SignedTransaction = norito::decode_canonical(&frame)?;
    if tx.encode_wire_v1()?.as_slice() != wire.as_slice() {
        return Ok(Outcome::Rejected("wire"));
    }
    tx.verify_signature()?;
    let key = KeyPair::try_from_seed(SIGNER.to_vec(), Algorithm::Ed25519)?;
    let signer = tx.authority();
    if signer != &AccountId::new(key.public_key().clone()) {
        return Ok(Outcome::Rejected("signer"));
    }
    let Executable::Instructions(ops) = tx.instructions() else {
        return Err("expected instructions".into());
    };
    let [op] = ops.as_ref() else {
        return Err("expected a single direct instruction".into());
    };
    let input = op
        .as_any()
        .downcast_ref::<Input>()
        .ok_or("wrong instruction")?;
    let bytes = dir.read(format!("{case}.instruction.nrt"), Input::MAX_FRAME_BYTES)?;
    norito::verify_exact_canonical_frame(input, &bytes)?;
    if tx.network_id() != Some(&context.network_id)
        || tx.payload() != builder(context.network_id, signer, input).payload()
    {
        return Err("unexpected signed payload".into());
    }
    if input.governance_attempt_id != context.governance_attempt_id
        || input.election_attempt_id != context.election_attempt_id
    {
        return Ok(Outcome::Rejected("body"));
    }
    let assignment = AssignmentId::derive_checked_v1(context.election_attempt_id, signer)?;
    if !verify {
        return Ok(Outcome::Admitted);
    }
    match verify_registration_v1(&context, signer, &assignment, &input.registration) {
        Ok(()) => Ok(Outcome::Accepted),
        Err(RegistrationErrorV1::Rejected) => Ok(Outcome::Rejected("proof")),
        Err(error) => Err(error.into()),
    }
}

#[derive(JsonSerialize)]
struct Report<'a> {
    schema: &'static str,
    operation: &'a str,
    case: &'a str,
    outcome: &'static str,
    stage: &'static str,
    profile_qualified: bool,
    backend_challenge_mismatch: bool,
}

fn run(args: &[OsString]) -> Result<(String, u8)> {
    let [mode, path, rest @ ..] = args else {
        return Err("missing operation or path".into());
    };
    let operation = mode.to_str().ok_or("invalid operation")?;
    let path = Path::new(path);
    let (case, result) = match (operation, rest) {
        ("generate", []) => {
            generate(path)?;
            ("all", Outcome::Generated)
        }
        ("admit" | "verify", [name]) => {
            let case = name.to_str().ok_or("invalid case")?;
            (case, evaluate(path, case, operation == "verify")?)
        }
        _ => return Err("invalid registration diagnostic arguments".into()),
    };
    let (outcome, stage, code) = match result {
        Outcome::Generated => ("generated", "fixtures", 0),
        Outcome::Admitted => ("admitted", "admission", 0),
        Outcome::Accepted => ("accepted", "complete", 0),
        Outcome::Rejected(stage) => ("rejected", stage, 1),
    };
    let report = Report {
        schema: "parliament-canonical-registration-v1",
        operation,
        case,
        outcome,
        stage,
        profile_qualified: false,
        backend_challenge_mismatch: result == Outcome::Generated,
    };
    Ok((norito::json::to_json(&report)?, code))
}

fn main() -> ExitCode {
    match run(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok((line, code)) => {
            println!("{line}");
            ExitCode::from(code)
        }
        Err(_) => {
            eprintln!("public registration diagnostic input or execution error");
            ExitCode::from(4)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_public_frames_distinguish_the_prefix_and_the_late_verdict() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let parent = PrivateDirectory::open_or_create(temp.path().canonicalize()?.join("owner"))?;
        let path = parent.path().join("public");
        let root = path.as_os_str().to_owned();
        let (line, exit) = run(&["generate".into(), root.clone()])?;
        assert_eq!(exit, 0);
        let receipt: norito::json::Value = norito::json::from_str(&line)?;
        assert_eq!(receipt["backend_challenge_mismatch"].as_bool(), Some(true));
        assert_eq!(receipt["profile_qualified"].as_bool(), Some(false));
        assert!(generate(&path).is_err());
        let files = PrivateDirectory::open(&path)?;
        assert_eq!(files.entries(16)?.len(), 16);
        for (case, expected) in [
            ("valid", Outcome::Accepted),
            ("late-invalid", Outcome::Rejected("proof")),
            ("wrong-signer", Outcome::Rejected("signer")),
            ("wrong-body", Outcome::Rejected("body")),
            ("tampered", Outcome::Rejected("wire")),
        ] {
            let prefix = evaluate(&path, case, false)?;
            if matches!(case, "valid" | "late-invalid") {
                assert_eq!(prefix, Outcome::Admitted);
            } else {
                assert_eq!(prefix, expected);
            }
            assert_eq!(evaluate(&path, case, true)?, expected);
        }
        let good = files.read("valid.instruction.nrt", Input::MAX_FRAME_BYTES)?;
        let late = files.read("late-invalid.instruction.nrt", Input::MAX_FRAME_BYTES)?;
        assert_eq!(good.len(), 160_469);
        assert_eq!(good.len(), late.len());
        let proof_start = good.len() - PROOF_ROW_V1.proof_bytes(Role::Registration);
        let differences: Vec<_> = good
            .iter()
            .zip(late.iter())
            .enumerate()
            .skip(proof_start)
            .filter_map(|(i, (a, b))| (a != b).then_some((i - proof_start, a ^ b)))
            .collect();
        assert_eq!(differences, [(148_848, 1)]);

        let (line, code) = run(&["verify".into(), root.clone(), "late-invalid".into()])?;
        let receipt: norito::json::Value = norito::json::from_str(&line)?;
        assert_eq!(code, 1);
        assert_eq!(receipt["stage"].as_str(), Some("proof"));
        assert_eq!(receipt["backend_challenge_mismatch"].as_bool(), Some(false));
        assert!(run(&["admit".into(), root.clone(), "../valid".into()]).is_err());
        assert!(run(&["generate".into(), root, "valid".into()]).is_err());

        // A proof may only be checked for the credential the signed input carried.
        std::fs::write(path.join("valid.instruction.nrt"), late.as_slice())?;
        assert!(evaluate(&path, "valid", true).is_err());
        std::fs::write(path.join("valid.instruction.nrt"), good.as_slice())?;
        let mut changed = body()?;
        changed.body_role = ParliamentBody::ConfirmationJury;
        std::fs::write(path.join("body.nrt"), norito::encode_canonical(&changed)?)?;
        assert!(evaluate(&path, "valid", false).is_err());
        Ok(())
    }
}
