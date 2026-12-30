//! Genesis commands must preserve the account prefix declared by the source template.
use std::{fs, path::Path, process::Command};

use iroha_data_model::sccp::escrow::SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1;
use norito::json::{self, Value};

#[test]
fn materialize_and_normalize_keep_taira_registration_literals() {
    let template = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../configs/soranexus/taira/genesis.template.json");
    let registrations = |bytes: &[u8]| {
        let document: Value = json::from_slice(bytes).expect("genesis JSON");
        assert_eq!(document["chain_discriminant"].as_u64(), Some(369));
        document["transactions"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|tx| tx["instructions"].as_array().unwrap())
            .filter_map(|instruction| instruction.get("Register")?.get("Account"))
            .map(|account| account["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let expected = registrations(&fs::read(&template).unwrap());
    assert!(!expected.is_empty());
    assert!(expected.iter().all(|literal| literal.starts_with("test")));

    let materialized = Command::new(env!("CARGO_BIN_EXE_kagami"))
        .args(["genesis", "materialize"])
        .arg(&template)
        .args([
            "--xor-asset-definition-id",
            SCCP_TAIRA_XOR_ASSET_DEFINITION_ID_V1,
        ])
        .output()
        .unwrap();
    assert!(materialized.status.success(), "{materialized:?}");
    assert_eq!(registrations(&materialized.stdout), expected);

    let dir = tempfile::tempdir().unwrap();
    let manifest = dir.path().join("genesis.json");
    fs::write(&manifest, &materialized.stdout).unwrap();
    let normalized = Command::new(env!("CARGO_BIN_EXE_kagami"))
        .args(["genesis", "normalize"])
        .arg(manifest)
        .output()
        .unwrap();
    assert!(normalized.status.success(), "{normalized:?}");
    assert_eq!(registrations(&normalized.stdout), expected);
}
