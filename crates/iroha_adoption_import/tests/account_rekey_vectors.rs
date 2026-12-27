//! Re-keying vectors (`fixtures/account/rekey_vectors.json`,
//! `specs/account_id_commitment.md` sections 9.3.2 and 9.3.5) recomputed with the
//! Rust codecs: the predecessor decoder reads each retired ID, the commitment
//! module gives its new ID, and the derived table pairs each retired protocol ID
//! with its protocol commitment.
//!
//! Deleted with the adoption import after Minamoto's adoption.

use std::path::Path;

use iroha_adoption_import::{
    PredecessorDerivation, commitment_of_controller, decode_retired_literal,
    predecessor::{
        PredecessorAddressError, predecessor_controller, predecessor_id_bytes,
        predecessor_non_signing_key,
    },
    rekey_controller_id, retired_controller, retired_ed25519_id, retired_literal,
};
use iroha_crypto::Algorithm;
use iroha_data_model::account::{
    AccountClass, AccountIdBytes, commitment::commitment_digest, protocol_domains,
};
use norito::json::Value;

const SORA: u16 = 0x02F1;
const TEST: u16 = 0x0171;

fn vectors() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/account/rekey_vectors.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} must read: {error}", path.display()));
    norito::json::from_str(&text).expect("fixture must parse")
}

fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .get(key)
        .unwrap_or_else(|| panic!("fixture entry lacks `{key}`"))
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    field(value, key)
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` is not a string"))
}

fn hex_bytes(value: &Value, key: &str) -> Vec<u8> {
    hex::decode(text(value, key)).unwrap_or_else(|error| panic!("`{key}` is not hex: {error}"))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    field(value, key)
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` is not a list"))
}

/// The claim path's reading of a recipient literal without an `@`
/// (`iroha_core::block::parse_account_literal_with_world` before the cutover):
/// the retired ID bytes and the controller they embed.
fn claim_path(
    literal: &str,
) -> Result<(Vec<u8>, iroha_data_model::account::AccountController), PredecessorAddressError> {
    let retired = decode_retired_literal(literal, SORA)?;
    let controller = retired_controller(&retired)?;
    Ok((retired, controller))
}

#[test]
fn positive_vectors_rekey_with_the_rust_codec() {
    let root = vectors();
    let positives = list(&root, "positive");
    assert_eq!(positives.len(), 30);
    for entry in positives {
        let case_id = text(entry, "case_id");
        let retired = hex_bytes(entry, "retired_id_hex");
        let controller = predecessor_controller(&retired)
            .unwrap_or_else(|error| panic!("{case_id}: retired ID decodes: {error}"));
        assert_eq!(
            predecessor_id_bytes(&controller).unwrap(),
            retired,
            "{case_id}"
        );

        let literal = text(field(entry, "retired_i105"), "sora");
        assert_eq!(
            claim_path(literal).unwrap(),
            (retired.clone(), controller.clone()),
            "{case_id}"
        );

        let new_id = commitment_of_controller(&controller).expect("a decoded controller commits");
        assert_eq!(
            hex::encode(new_id.as_bytes()),
            text(entry, "new_id_hex"),
            "{case_id}"
        );
        assert_eq!(
            new_id.to_i105(SORA),
            text(field(entry, "new_i105"), "sora"),
            "{case_id}"
        );
        assert_eq!(
            new_id.to_i105(TEST),
            text(field(entry, "new_i105"), "test"),
            "{case_id}"
        );
        assert_eq!(
            AccountIdBytes::parse(new_id.as_bytes()),
            Ok(new_id),
            "{case_id}"
        );

        // Section 9.3.2 as written: new header, curve byte, digest of the new
        // header followed by the retired bytes after the header.
        let (header, class) = match retired[0] {
            0x02 => (0x04, AccountClass::SingleKey),
            0x0A => (0x0C, AccountClass::Multisig),
            other => panic!("{case_id}: retired header {other:#04x}"),
        };
        assert_eq!(new_id.class(), class, "{case_id}");
        assert_eq!(
            text(entry, "class"),
            if header == 0x04 { "single" } else { "multisig" }
        );
        let mut preimage = vec![header];
        preimage.extend_from_slice(&retired[1..]);
        let curve = if header == 0x04 { retired[2] } else { 0x00 };
        assert_eq!(new_id.as_bytes()[..2], [header, curve], "{case_id}");
        assert_eq!(
            new_id.as_bytes()[2..],
            commitment_digest(&preimage),
            "{case_id}"
        );
    }
}

#[test]
fn negative_vectors_keep_their_retired_decoder_codes() {
    let root = vectors();
    let negatives = list(&root, "negative");
    assert_eq!(negatives.len(), 23);
    for entry in negatives {
        let case_id = text(entry, "case_id");
        let code = text(entry, "retired_decoder_error");
        if entry.get("input_hex").is_some() {
            let refused =
                predecessor_controller(&hex_bytes(entry, "input_hex")).expect_err(case_id);
            assert_eq!(refused.code_str(), code, "{case_id}: {refused}");
        }
        let refused = claim_path(text(entry, "i105")).expect_err(case_id);
        assert_eq!(refused.code_str(), code, "{case_id}: {refused}");
        if text(entry, "refusal") == "commitment_form_literal" {
            // A version 2 remark reads these literals with the commitment parser.
            AccountIdBytes::from_i105_for_discriminant(text(entry, "i105"), SORA)
                .unwrap_or_else(|error| panic!("{case_id}: commitment literal parses: {error}"));
        }
    }
}

#[test]
fn derived_vectors_pair_the_retired_and_protocol_ids() {
    let root = vectors();
    let derived = list(&root, "derived");
    assert!(derived.len() >= 3);
    for entry in derived {
        let case_id = text(entry, "case_id");
        let domain = *protocol_domains::ALL
            .iter()
            .find(|domain| domain.as_bytes() == text(entry, "domain_ascii").as_bytes())
            .unwrap_or_else(|| panic!("{case_id}: domain is registered"));
        assert_eq!(domain.owner(), text(entry, "owner"), "{case_id}");
        let fields: Vec<Vec<u8>> = list(entry, "fields_hex")
            .iter()
            .map(|value| hex::decode(value.as_str().unwrap()).unwrap())
            .collect();
        let slices: Vec<&[u8]> = fields.iter().map(Vec::as_slice).collect();

        let key = predecessor_non_signing_key(domain.as_bytes(), &slices);
        assert_eq!(
            key.to_vec(),
            hex_bytes(entry, "derived_ed25519_key_hex"),
            "{case_id}"
        );
        // The predecessor's protocol account was the single-key account of the
        // derived key.
        let retired = PredecessorDerivation::NonSigningKey(fields.clone()).retired_id(domain);
        assert_eq!(retired, retired_ed25519_id(&key), "{case_id}");
        assert_eq!(retired, hex_bytes(entry, "retired_id_hex"));
        assert_eq!(
            retired_literal(&retired, SORA).unwrap(),
            text(field(entry, "retired_i105"), "sora"),
            "{case_id}"
        );

        let protocol = AccountIdBytes::protocol(domain, &slices);
        assert_eq!(
            hex::encode(protocol.as_bytes()),
            text(entry, "new_id_hex"),
            "{case_id}"
        );
        assert_eq!(
            protocol.to_i105(SORA),
            text(field(entry, "new_i105"), "sora")
        );
        assert_eq!(
            protocol.to_i105(TEST),
            text(field(entry, "new_i105"), "test")
        );

        // The single-key branch of R gives a different ID: D applies first.
        let wrong = rekey_controller_id(&retired).expect("a single Ed25519 key");
        assert_eq!(
            wrong,
            AccountIdBytes::single_key(Algorithm::Ed25519, &key).unwrap(),
            "{case_id}"
        );
        assert_eq!(
            hex::encode(wrong.as_bytes()),
            text(entry, "single_key_branch_id_hex"),
            "{case_id}"
        );
        assert_ne!(wrong, protocol, "{case_id}");
    }
}
