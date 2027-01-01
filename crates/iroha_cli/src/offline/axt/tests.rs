//! Both steps on one genuine certified call, and every refusal before a file is written.

use super::*;
use clap::Parser as _;
use iroha_core::{
    fastpq::{AxtIssuanceAuthorityV1, AxtIssuanceErrorV1, FastpqSourceOpeningBuildLimits},
    runtime::catalog::axt_source_receipts_genesis_parameter_v1,
    state::World,
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, ExposedPrivateKey, Hash, KeyPair};
use iroha_data_model::{
    account::Account,
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    domain::Domain,
    fastpq::FastpqExecutionEffectKindV1,
    isi::{Mint, Register, Transfer},
    nexus::{
        AxtAnchoredSpendPairV1, AxtDescriptor, AxtHandleIssuerContextV1, GroupBinding,
        HandleBudget, UniversalAccountId,
    },
    parameter::Parameter,
    smart_contract::ContractArtifactId,
};
use iroha_model_base::{domain::DomainId, topology::DataSpaceId};
use iroha_test_samples::BOB_ID;

#[derive(clap::Parser)]
struct Cli {
    #[command(subcommand)]
    command: super::super::Command,
}

fn parse(words: &[&str]) -> std::result::Result<super::super::Command, clap::Error> {
    Cli::try_parse_from(["iroha-offline", "axt"].iter().chain(words)).map(|cli| cli.command)
}

fn issuer() -> KeyPair {
    KeyPair::from_seed(vec![0x33; 32], Algorithm::Ed25519)
}

/// One paid call with two equal transfers, exported with a fixture issuing authority.
fn exported() -> AxtIssuanceBundleV1 {
    let domain = DomainId::try_new("wonderland", "universal").unwrap();
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "issued".parse().unwrap());
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_parameters.push(Parameter::Custom(
        axt_source_receipts_genesis_parameter_v1().unwrap(),
    ));
    config.genesis_instructions.extend([
        Register::domain(Domain::new(domain.clone())).into(),
        Register::account(Account::new(BOB_ID.clone())).into(),
        Register::asset_definition(AssetDefinition::numeric(
            definition.clone(),
            "issued",
            AssetBalancePolicy::Global,
            Some(domain),
        ))
        .into(),
    ]);
    let payer = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).expect("start the certified chain");
    let asset = AssetId::new(definition, chain.genesis_account().clone());
    let at = chain.committed(chain.height()).block_time_ms() + 1;
    let payment = chain.sign(
        &payer,
        [
            Mint::asset_quantity(10_u32, asset.clone()).into(),
            Transfer::asset_quantity(asset.clone(), 2_u32, BOB_ID.clone()).into(),
            Transfer::asset_quantity(asset, 2_u32, BOB_ID.clone()).into(),
        ],
        at,
    );
    let call = Hash::from(payment.hash_as_entrypoint());
    assert_eq!(chain.commit(vec![payment]), [true]);
    let source = chain
        .state()
        .axt_transfer_evidence_v1(
            chain.height(),
            0,
            call,
            FastpqSourceOpeningBuildLimits {
                max_ordinary_writes: 1_024,
                max_ordinary_write_bytes: 1 << 20,
                max_executed_entries: 16,
                max_statements: 16,
                manifest_decode: norito::DecodeLimits::new(1_024, 32_768, 65_536, 524_288, 32),
            },
            chain.height(),
            16 * 1024 * 1024,
        )
        .expect("certified source call");
    let incarnation = source
        .evidence
        .effects
        .effects
        .iter()
        .find_map(|effect| match &effect.kind {
            FastpqExecutionEffectKindV1::Transfer(leg) => Some(leg.source.asset.incarnation),
            _ => None,
        })
        .expect("transfer");
    let target = ContractArtifactId::new(DataSpaceId::UNIVERSAL, Hash::new(b"redeeming contract"));
    let authority = AxtIssuanceAuthorityV1 {
        observed_height: chain.height(),
        observed_block: chain.committed(chain.height()).block().hash(),
        observed_slot: 1,
        context: AxtHandleIssuerContextV1 {
            network_id: chain.network_id(),
            asset_dsid: DataSpaceId::UNIVERSAL,
            asset_definition_incarnation: incarnation,
            issuer: UniversalAccountId::from_hash(Hash::new(b"issuer")),
            issuer_manifest_root: [7; 32],
            code_root: target.code_hash.into(),
            abi_version: 1,
            abi_hash: [9; 32],
        },
        issuer_public_key: issuer().public_key().clone(),
        target_lane: source.anchor.lane_id,
        handle_era: 1,
        next_handle_counter: 5,
        source_dataspace: "universal".into(),
        target,
        slot_length_ms: 1_000,
        max_clock_skew_ms: 0,
    };
    AxtIssuanceBundleV1 { source, authority }
}

fn terms() -> AxtIssuanceTermsV1 {
    AxtIssuanceTermsV1 {
        descriptor: AxtDescriptor {
            dsids: vec![DataSpaceId::UNIVERSAL],
            touches: Vec::new(),
        },
        budget: HandleBudget {
            remaining: 10_u64.into(),
            per_use: Some(5_u64.into()),
        },
        group_binding: GroupBinding {
            composability_group_id: b"settlement".to_vec(),
            epoch_id: 1,
        },
        first_handle_counter: None,
        expiry_slot: 99,
        max_clock_skew_ms: None,
    }
}

/// Another test in this process may hold the only producer permit.
fn queued_prove(
    prepared: &PreparedAxtIssuanceV1,
) -> std::result::Result<AxtUnsignedIssuanceV1, AxtIssuanceErrorV1> {
    loop {
        match prepared.prove() {
            Err(AxtIssuanceErrorV1::ProducerBusy) => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

struct Files {
    _root: tempfile::TempDir,
    directory: PrivateDirectory,
}

impl Files {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap().join("private");
        Self {
            _root: root,
            directory: PrivateDirectory::open_or_create(path).unwrap(),
        }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }
    fn put(&self, name: &str, bytes: &[u8]) -> [u8; 32] {
        self.directory
            .write_atomic(name, bytes, PublishMode::CreateNew)
            .unwrap();
        iroha_crypto::sha256(bytes)
    }
    fn prove_args(&self, bundle: &str, sha256: [u8; 32], terms: &str, output: &str) -> ProveArgs {
        ProveArgs {
            bundle: self.path(bundle),
            bundle_sha256: sha256,
            terms: self.path(terms),
            output: self.path(output),
        }
    }
    fn sign_args(&self, issuance: &str, sha256: [u8; 32], key: &str, output: &str) -> SignArgs {
        SignArgs {
            issuance: self.path(issuance),
            issuance_sha256: sha256,
            issuer_key_file: self.path(key),
            output: self.path(output),
        }
    }
}

fn message(result: Result<Report>) -> String {
    format!("{:#}", result.expect_err("must be refused"))
}

#[test]
fn both_steps_need_every_pin_and_no_client_configuration() {
    let pin = "ab".repeat(32);
    let prove = [
        "prove",
        "--bundle",
        "/in",
        "--bundle-sha256",
        &pin,
        "--terms",
        "/terms",
        "--output",
        "/out",
    ];
    let sign = [
        "sign",
        "--issuance",
        "/in",
        "--issuance-sha256",
        &pin,
        "--issuer-key-file",
        "/key",
        "--output",
        "/out",
    ];
    for words in [prove, sign] {
        let command = parse(&words).unwrap();
        assert!(command.allows_fallback_config());
        command.preflight_before_operator_key_load().unwrap();
        for flag in (1..words.len()).step_by(2) {
            let mut missing = words.to_vec();
            missing.drain(flag..flag + 2);
            assert!(parse(&missing).is_err(), "{missing:?}");
        }
        let mut upper = words;
        let loud = pin.to_uppercase();
        upper[4] = &loud;
        assert!(parse(&upper).is_err());
    }
}

#[test]
fn malformed_or_substituted_inputs_are_refused_before_the_key_opens() {
    let files = Files::new();
    let sha256 = files.put("bad.nrt", b"not an issuance");
    files.put("terms.json", b"{}");
    // The key path does not exist, so a different message proves it was never opened.
    for (pin, expected) in [
        ([0xFF; 32], "differs from the pinned value"),
        (sha256, "invalid"),
    ] {
        let prove = files.prove_args("bad.nrt", pin, "terms.json", "out.nrt");
        let error = message(prove.prove(|_| panic!("nothing to prove")));
        assert!(error.contains(expected), "{error}");
        let error = message(files.sign_args("bad.nrt", pin, "no-key", "out.nrt").sign());
        assert!(error.contains(expected), "{error}");
    }
    assert!(!files.path("out.nrt").exists());
}

#[test]
fn outputs_need_a_private_parent_and_an_unused_name() {
    let files = Files::new();
    let output = NewFile::reserve(&files.path("new.nrt")).unwrap();
    output.write(b"first").unwrap();
    assert!(output.write(b"second").is_err());
    assert_eq!(std::fs::read(files.path("new.nrt")).unwrap(), b"first");
    assert!(NewFile::reserve(&files.path("new.nrt")).is_err());
    assert!(NewFile::reserve(&files.path("missing").join("new.nrt")).is_err());
    assert!(NewFile::reserve(Path::new("/")).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let shared = files.path("shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert!(NewFile::reserve(&shared.join("new.nrt")).is_err());
    }
}

#[test]
fn an_exported_call_is_proved_without_a_key_and_signed_into_one_contract_argument() {
    let files = Files::new();
    let bundle = exported();
    let exported = files.put("bundle.nrt", &encode_axt_issuance_v1(&bundle).unwrap());
    files.put(
        "terms.json",
        norito::json::to_json(&terms()).unwrap().as_bytes(),
    );
    let mut expired = terms();
    expired.expiry_slot = 1;
    files.put(
        "expired.json",
        norito::json::to_json(&expired).unwrap().as_bytes(),
    );
    let refused = files.prove_args("bundle.nrt", exported, "expired.json", "unsigned.nrt");
    let error = message(refused.prove(|_| panic!("refused before proving")));
    assert!(error.contains("expiry slot"), "{error}");
    let taken = files.prove_args("bundle.nrt", exported, "terms.json", "terms.json");
    let error = message(taken.prove(|_| panic!("refused before proving")));
    assert!(error.contains("already exists"), "{error}");

    let proved = files
        .prove_args("bundle.nrt", exported, "terms.json", "unsigned.nrt")
        .prove(queued_prove)
        .expect("prove the exported call");
    let unsigned = std::fs::read(files.path("unsigned.nrt")).unwrap();
    let sha256 = iroha_crypto::sha256(&unsigned);
    assert_eq!(proved.sha256, hex::encode(sha256));
    assert_eq!(proved.size, unsigned.len() as u64);
    assert_eq!(
        (proved.first_handle_counter, proved.last_handle_counter),
        (5, 6)
    );
    assert_eq!(proved.expires_at_unix_ms, Some(100_000));
    assert_eq!(proved.redeem_with, "axt::stage_anchored_pair");
    assert_eq!(proved.transfers.len(), 2);
    assert!(
        proved
            .transfers
            .iter()
            .all(|row| row.amount == "2" && row.to == BOB_ID.to_string())
    );

    let secret = ExposedPrivateKey(issuer().private_key().clone()).to_string();
    files.put("issuer.key", secret.as_bytes());
    let other = KeyPair::from_seed(vec![0x44; 32], Algorithm::Ed25519);
    let other = ExposedPrivateKey(other.private_key().clone()).to_string();
    files.put("other.key", other.as_bytes());
    let error = message(
        files
            .sign_args("unsigned.nrt", sha256, "other.key", "pair.nrt")
            .sign(),
    );
    assert!(error.contains("not the exported issuer key"), "{error}");
    assert!(!files.path("pair.nrt").exists());

    let signed = files
        .sign_args("unsigned.nrt", sha256, "issuer.key", "pair.nrt")
        .sign()
        .expect("sign the proved issuance");
    let argument = std::fs::read(files.path("pair.nrt")).unwrap();
    assert_eq!(signed.sha256, hex::encode(iroha_crypto::sha256(&argument)));
    let pair: AxtAnchoredSpendPairV1 = norito::decode_canonical(&argument).unwrap();
    assert_eq!(norito::encode_canonical(&pair).unwrap(), argument);
    let printed = format!(
        "{}{}",
        norito::json::to_json(&signed).unwrap(),
        signed.text()
    );
    assert!(!printed.contains(&secret), "the report holds a key");
    assert!(printed.contains("signed 2 transfer(s)"), "{printed}");
}
