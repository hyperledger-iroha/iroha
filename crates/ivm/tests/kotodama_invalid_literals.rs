//! Tests for invalid Kotodama pointer literals.

use ivm::kotodama::{compiler::Compiler, i18n::Language};

fn english_compiler() -> Compiler {
    Compiler::new_with_language(Language::English)
}

#[test]
fn invalid_asset_definition_literal_reports_error() {
    let src = r#"
        seiyaku InvalidAssetDefinition {
          kotoage fn main() authorize("UnregisterAsset") {
            ledger::asset::unregister(AssetDefinitionId::parse("invalid"));
          }
        }
    "#;

    let err = english_compiler().compile_source(src).unwrap_err();
    assert!(
        err.contains("invalid AssetDefinitionId literal"),
        "expected invalid AssetDefinitionId error, got: {err}"
    );
}

#[test]
fn build_submit_ballot_inline_rejects_runtime_bytes() {
    let src = r#"
        seiyaku RuntimeBallotBytes {
          kotoage fn main(bytes cipher, bytes nullifier, bytes proof, bytes vk)
            authorize("SubmitBallot") {
            ledger::governance::build_submit_ballot(election_id: "election", ciphertext: cipher, nullifier: nullifier, backend: "ipa", proof: proof, verification_key: vk);
          }
        }
    "#;

    let err = english_compiler().compile_source(src).unwrap_err();
    assert!(
        err.contains("build_submit_ballot_inline requires literal ciphertext"),
        "expected literal ciphertext error, got: {err}"
    );
}

#[test]
fn build_submit_ballot_inline_rejects_wrong_nullifier_length() {
    let src = r#"
        seiyaku ShortNullifier {
          kotoage fn main() authorize("SubmitBallot") {
            ledger::governance::build_submit_ballot(election_id: "election", ciphertext: b"ciphertext", nullifier: b"short", backend: "ipa", proof: b"proof", verification_key: b"vk");
          }
        }
    "#;

    let err = english_compiler().compile_source(src).unwrap_err();
    assert!(
        err.contains("build_submit_ballot_inline nullifier must be 32 bytes"),
        "expected nullifier length error, got: {err}"
    );
}

#[test]
fn build_unshield_inline_rejects_wrong_inputs_length() {
    let src = r#"
        seiyaku ShortUnshieldInputs {
          kotoage fn main() authorize("Unshield") {
            crypto::zk::build_unshield(asset_definition: AssetDefinitionId::parse("62Fk4FPcMuLvW5QjDGNF2a4jAmjM"), destination: AccountId::parse("sorauﾛ1PﾉｳﾇmEｴWｵebHﾑ6ﾔﾙｲヰiwuCWErJ7uｽoPGｱﾔnjﾑKﾋTCW2PV"), amount: 1, inputs: b"short", backend: "ipa", proof: b"proof", verification_key: b"vk");
          }
        }
    "#;

    let err = english_compiler().compile_source(src).unwrap_err();
    assert!(
        err.contains("error[K3099]")
            && err.contains("build_unshield_inline inputs must be a multiple of 32 bytes"),
        "expected inputs length error, got: {err}"
    );
}
