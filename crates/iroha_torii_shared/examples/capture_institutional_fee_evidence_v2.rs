//! Observe the six actual compiled accounting frame identities and, optionally, exact verified
//! input bytes. This tool does not authenticate the provenance of its separately supplied trust
//! anchor, create certificates, or qualify governance/monetary execution.
use base64::Engine as _;
use iroha_data_model::{fee_evidence::FeeEvidenceTrustAnchorV1, institutional_fee_evidence::*};
use norito::{
    NoritoDeserialize, NoritoSerialize,
    json::{self, Value},
};
use std::{fs::File, io::Read, path::Path};

fn value<T: json::JsonSerialize>(input: &T) -> Value {
    json::to_value(input).unwrap()
}
fn identity<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>() -> Value {
    Value::Object(json::Map::from_iter([
        ("nominal".into(), value(&T::nominal_name())),
        ("root_hint".into(), value(&T::frame_name())),
        (
            "schema_hash".into(),
            value(&hex::encode(norito::schema::identity::frame_hash::<T>())),
        ),
    ]))
}
fn read_bounded(path: &Path, cap: usize) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("capture input paths must be absolute".into());
    }
    let before = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !before.is_file() || before.len() > cap as u64 {
        return Err("capture input is not a bounded regular file".into());
    }
    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let opened = file.metadata().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if before.dev() != opened.dev() || before.ino() != opened.ino() {
            return Err("capture input changed while opening".into());
        }
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take(cap as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > cap {
        return Err("capture input exceeds cap".into());
    }
    Ok(bytes)
}
fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut output = json::Map::from_iter([
        (
            "schema".into(),
            value(&"iroha.institutional_fee.accounting_codec_capture.v2"),
        ),
        (
            "evidence_kind".into(),
            value(&"compiled_frame_identities_only"),
        ),
        (
            "frame_identities".into(),
            Value::Array(vec![
                identity::<InstitutionalFeeEvidenceRecordV1>(),
                identity::<InstitutionalFeeEvidenceSnapshotV1>(),
                identity::<InstitutionalFeeEvidenceWitnessProofV1>(),
                identity::<InstitutionalFeeEvidenceBlockProofV1>(),
                identity::<InstitutionalFeeEvidenceAtCutV1>(),
                identity::<FeeEvidenceWindowProofV2>(),
            ]),
        ),
    ]);
    if args.len() == 1 && args[0] == "--identities-only" {
        // Observed compiled identities confer no finality, original-corpus or monetary authority.
    } else if args.len() == 4 && args[0] == "--proof" && args[2] == "--trust-anchor" {
        let proof_bytes = read_bounded(Path::new(&args[1]), MAX_FEE_EVIDENCE_WINDOW_BYTES_V2)?;
        let anchor_bytes = read_bounded(Path::new(&args[3]), 64 * 1024)?;
        let proof: FeeEvidenceWindowProofV2 = norito::decode_canonical_with_limits(
            &proof_bytes,
            norito::canonical_decode_limits(proof_bytes.len()),
        )
        .map_err(|e| e.to_string())?;
        let anchor: FeeEvidenceTrustAnchorV1 = norito::decode_canonical_with_limits(
            &anchor_bytes,
            norito::canonical_decode_limits(anchor_bytes.len()),
        )
        .map_err(|e| e.to_string())?;
        let verified =
            iroha_torii_shared::institutional_fee_evidence::verify_window(&proof, &anchor)?;
        output.insert(
            "evidence_kind".into(),
            value(&"verified_original_inputs_separate_anchor_provenance_required"),
        );
        output.insert(
            "proof_sha256".into(),
            value(&hex::encode(iroha_crypto::sha256(&proof_bytes))),
        );
        output.insert(
            "trust_anchor_sha256".into(),
            value(&hex::encode(iroha_crypto::sha256(&anchor_bytes))),
        );
        output.insert("proof_bytes".into(), value(&(proof_bytes.len() as u64)));
        output.insert(
            "trust_anchor_bytes".into(),
            value(&(anchor_bytes.len() as u64)),
        );
        output.insert(
            "institutional_flow_records".into(),
            value(&(verified.institutional_records().count() as u64)),
        );
        output.insert("proof_json".into(), value(&proof));
        output.insert(
            "trust_anchor_native_base64".into(),
            value(&base64::engine::general_purpose::STANDARD.encode(&anchor_bytes)),
        );
    } else {
        return Err("usage: capture_institutional_fee_evidence_v2 --identities-only | --proof ABS.nrt --trust-anchor ABS.nrt".into());
    }
    println!(
        "{}",
        json::to_json(&Value::Object(output)).map_err(|e| e.to_string())?
    );
    Ok(())
}
fn main() {
    if let Err(error) = run() {
        eprintln!("accounting capture refused: {error}");
        std::process::exit(1);
    }
}
