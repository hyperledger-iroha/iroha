//! Exercise the real argument parser, release derivation and immutable output.
use super::*;
use iroha_core::runtime::keyed_state::{StockFounding, genesis_recipe, genesis_recipe_with};
use iroha_data_model::parameter::{CustomParameter, CustomParameters, RuntimeUpgradePolicyV1};
use iroha_data_model::sumeragi_finality::pq_beacon_parameter_v1;

const HEIGHTS: [u64; 2] = [40_000, 80_000];
const QUALIFICATIONS: [[u8; 32]; 2] = [[0xab; 32], [0xcd; 32]];

fn arguments(output: &Path) -> Vec<String> {
    vec![
        "iroha-stock".into(),
        "genesis-plan".into(),
        "--kernel-height".into(),
        HEIGHTS[0].to_string(),
        "--cutover-height".into(),
        HEIGHTS[1].to_string(),
        "--kernel-qualification".into(),
        hex::encode(QUALIFICATIONS[0]),
        "--cutover-qualification".into(),
        hex::encode(QUALIFICATIONS[1]),
        "--output".into(),
        output.display().to_string(),
    ]
}

fn changed(output: &Path, option: &str, value: String) -> Vec<String> {
    let mut args = arguments(output);
    let index = args.iter().position(|s| s == option).unwrap();
    args[index + 1] = value;
    args
}

#[test]
fn emits_the_exact_unsigned_genesis_entry_and_schema() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("plan");
    let write = || -> Result<()> { run(Options::try_parse_from(arguments(&path))?.command) };
    write()?;
    let output = PrivateDirectory::open(&path)?;
    assert_eq!(output.entries(3)?.len(), 3);
    let (expected, schema) = genesis_recipe(HEIGHTS, QUALIFICATIONS).map_err(eyre::Report::msg)?;
    let bytes = output.read("parameter.norito", 4096)?;
    let json = output.read("genesis-custom.json", 4096)?;
    let line = output.read("schema.hex", 65)?;
    assert_eq!(bytes.as_slice(), norito::encode_canonical(&expected)?);
    assert_eq!(decode::<CustomParameter>(&bytes)?, expected);
    assert_eq!(
        line.as_slice(),
        format!("{}\n", hex::encode(schema)).as_bytes()
    );
    let mut custom: CustomParameters = norito::json::from_slice(&json)?;
    assert_eq!(custom.len(), 1);
    assert_eq!(custom.get(expected.id()), Some(&expected));
    let notice = RuntimeUpgradePolicyV1::default().to_custom_parameter()?;
    assert!(custom.try_insert(notice.clone())?.is_none());
    let combined: CustomParameters = norito::json::from_str(&norito::json::to_string(&custom)?)?;
    assert_eq!(combined.get(notice.id()), Some(&notice));
    assert_eq!(combined.get(expected.id()), Some(&expected));

    write()?;
    let conflict = changed(&path, "--cutover-height", "90000".into());
    assert!(run(Options::try_parse_from(conflict)?.command).is_err());
    assert_eq!(
        output.read("parameter.norito", 4096)?.as_slice(),
        bytes.as_slice()
    );
    assert_eq!(
        output.read("genesis-custom.json", 4096)?.as_slice(),
        json.as_slice()
    );
    assert_eq!(output.read("schema.hex", 65)?.as_slice(), line.as_slice());
    Ok(())
}

#[test]
fn pq_plan_adds_one_canonical_beacon_entry_and_binds_its_profile() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("plan");
    let mut args = arguments(&path);
    args.push("--pq-beacon".into());
    run(Options::try_parse_from(args.clone())?.command)?;
    run(Options::try_parse_from(args)?.command)?;
    let output = PrivateDirectory::open(&path)?;
    let (expected, _) = genesis_recipe(HEIGHTS, QUALIFICATIONS).map_err(eyre::Report::msg)?;
    let beacon = pq_beacon_parameter_v1();
    let json = output.read("genesis-custom.json", 4096)?;
    let custom: CustomParameters = norito::json::from_slice(&json)?;
    assert_eq!(custom.len(), 2);
    assert_eq!(custom.get(expected.id()), Some(&expected));
    assert_eq!(custom.get(beacon.id()), Some(&beacon));
    assert_eq!(
        output.read("parameter.norito", 4096)?.as_slice(),
        norito::encode_canonical(&expected)?
    );
    assert!(run(Options::try_parse_from(arguments(&path))?.command).is_err());
    assert_eq!(
        output.read("genesis-custom.json", 4096)?.as_slice(),
        json.as_slice()
    );
    assert!(matches!(
        Options::try_parse_from(["iroha-stock", "taira-policy", "--pq-beacon"]),
        Err(error) if error.kind() == clap::error::ErrorKind::UnknownArgument
    ));
    Ok(())
}

#[test]
fn pq_policy_refuses_mldsa_npos_with_threshold_beacon() -> Result<()> {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(check_threshold_policy)?
        .join()
        .unwrap()
}

fn check_threshold_policy() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = OwnerDirectory::open(tmp.path())?.create_private_child("deployment")?;
    let chain = NativeFinalityFixture::start_mldsa_npos("stock-operator");
    let Err(error) = commission(
        &root,
        chain.genesis().encode_wire()?,
        key(41).public_key(),
        chain.chain_id(),
        SCHEMA,
        chain.genesis_proof(),
        ConsensusMode::Npos,
    ) else {
        panic!("signed ML-DSA validators must not opt a threshold genesis into the PQ beacon");
    };
    assert!(
        error
            .to_string()
            .contains("strict NPoS requires the PQ beacon"),
        "{error:#}"
    );
    assert!(!root.path().join("release").exists());
    Ok(())
}

#[test]
fn rejects_bad_inputs_before_creating_output() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("plan");
    for bad in ["AB".repeat(32), "ab".repeat(31), "zz".repeat(32)] {
        assert!(Options::try_parse_from(changed(&path, "--kernel-qualification", bad)).is_err());
    }
    for (option, value) in [
        ("--kernel-height", "2".into()),
        ("--cutover-height", HEIGHTS[0].to_string()),
        ("--cutover-height", u64::MAX.to_string()),
        ("--kernel-qualification", "00".repeat(32)),
        ("--cutover-qualification", hex::encode(QUALIFICATIONS[0])),
    ] {
        let args = changed(&path, option, value);
        assert!(run(Options::try_parse_from(args)?.command).is_err());
    }
    assert!(!path.exists());
    Ok(())
}

#[test]
fn refuses_conflicting_partial_plan_without_adding_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let output = OwnerDirectory::open(tmp.path())?.create_private_child("plan")?;
    immutable(&output, "schema.hex", b"different\n")?;
    let args = arguments(output.path());
    assert!(run(Options::try_parse_from(args)?.command).is_err());
    assert_eq!(output.entries(1)?.len(), 1);
    assert_eq!(output.read("schema.hex", 65)?.as_slice(), b"different\n");
    Ok(())
}

#[test]
fn stock_plan_needs_both_options_and_exports_the_final_schema() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("plan");
    let stock = StockFounding {
        heights: [90_000, 90_001, 90_002],
        qualifications: [[0x11; 32], [0x12; 32], [0x13; 32]],
    };
    let mut args = arguments(&path);
    args.push("--stock-heights".into());
    args.extend(stock.heights.map(|height| height.to_string()));
    assert!(Options::try_parse_from(args.clone()).is_err());
    args.push("--stock-qualifications".into());
    args.extend(stock.qualifications.map(hex::encode));
    run(Options::try_parse_from(args)?.command)?;
    let output = PrivateDirectory::open(&path)?;
    let (expected, schema) =
        genesis_recipe_with(HEIGHTS, QUALIFICATIONS, Some(stock)).map_err(eyre::Report::msg)?;
    let (_, keyed) = genesis_recipe(HEIGHTS, QUALIFICATIONS).map_err(eyre::Report::msg)?;
    assert_ne!(schema, keyed);
    assert_eq!(
        output.read("parameter.norito", 4096)?.as_slice(),
        norito::encode_canonical(&expected)?
    );
    assert_eq!(
        output.read("schema.hex", 65)?.as_slice(),
        format!("{}\n", hex::encode(schema)).as_bytes()
    );
    Ok(())
}
