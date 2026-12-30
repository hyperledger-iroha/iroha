//! CLI regression tests for the SoraFS manifest builder.
#![cfg(feature = "cli")]
use assert_cmd::cargo::cargo_bin_cmd;
use ed25519_dalek::SigningKey;
use std::{env, fs, path::PathBuf};
use tempfile::{Builder, TempDir};
fn canonical_temp_base() -> PathBuf {
    env::temp_dir()
        .canonicalize()
        .expect("canonical system temp dir")
}
/// A temporary directory that only its owner can enter or write, whatever the process umask is:
/// on Unix the builder reads a council key only below directories that no other account can
/// write.
fn tempdir() -> Result<TempDir, std::io::Error> {
    let directory = Builder::new()
        .prefix("sorafs-manifest-builder-cli-")
        .tempdir_in(canonical_temp_base())?;
    #[cfg(unix)]
    fs::set_permissions(
        directory.path(),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )?;
    Ok(directory)
}
/// Create `name` under `dir` as an owner-only file that holds one raw 32-byte council seed.
fn council_seed_file(dir: &std::path::Path, name: &str, seed: [u8; 32]) -> PathBuf {
    use std::io::Write as _;

    let path = dir.join(name);
    let mut file =
        iroha_fs::RetainedFile::create_new_private(&path).expect("create council seed file");
    file.file_mut()
        .write_all(&seed)
        .expect("write council seed file");
    file.file().sync_all().expect("flush council seed file");
    file.revalidate().expect("retain council seed file");
    path
}
/// A raw 32-byte council signing seed in an owner-only file, as the builder requires before it
/// signs a completed manifest.
fn council_signing_key_file(dir: &std::path::Path) -> PathBuf {
    #[cfg(not(windows))]
    {
        council_seed_file(dir, "council.seed", [0x5c; 32])
    }
    // The Windows reader is unchanged, and so is the file this test has always given it.
    #[cfg(windows)]
    {
        use std::io::Write as _;

        let path = dir.join("council.seed");
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .expect("create council signing key")
            .write_all(&[0x5c; 32])
            .expect("write council signing key");
        path
    }
}
/// A raw 32-byte council seed in an owner-only file under `dir`, the only form in which
/// `provider-admission sign` and `revoke` accept a council signing key.
fn council_secret_key_file(dir: &std::path::Path, seed: [u8; 32]) -> PathBuf {
    council_seed_file(dir, "admission-council.seed", seed)
}
#[test]
fn manifest_builder_directory_outputs_match_explicit_file_commitments() {
    use norito::{decode_from_bytes, json::Value};
    use sorafs_car::{CarBuildPlan, CarWriter, FileEntry};
    use sorafs_manifest::ManifestV1;

    let temp = tempdir().expect("tempdir");
    let site = temp.path().join("site");
    fs::create_dir_all(site.join("assets")).expect("nested site");
    let entries = vec![
        FileEntry {
            path: vec!["index.html".into()],
            data: b"<html>directory package</html>".to_vec(),
        },
        FileEntry {
            path: vec!["assets".into(), "\u{10000}.txt".into()],
            data: b"supplementary plane".to_vec(),
        },
        FileEntry {
            path: vec!["assets".into(), "\u{e000}.txt".into()],
            data: b"private use".to_vec(),
        },
        FileEntry {
            path: vec!["empty.txt".into()],
            data: Vec::new(),
        },
    ];
    for entry in &entries {
        let path = entry
            .path
            .iter()
            .fold(site.clone(), |path, part| path.join(part));
        fs::write(path, &entry.data).expect("fixture file");
    }
    let (plan, payload) = CarBuildPlan::from_files(entries).expect("explicit reference plan");
    let council_key = council_signing_key_file(temp.path());
    let mut expected_archive = Vec::new();
    let stats = CarWriter::new(&plan, &payload)
        .expect("reference writer")
        .write_to(&mut expected_archive)
        .expect("reference archive");

    // Exercise both the reopened directory stream and the in-memory output path.
    for archive_output in [false, true] {
        let manifest_path = temp.path().join(format!("manifest-{archive_output}.to"));
        let report_path = temp.path().join(format!("report-{archive_output}.json"));
        let car_path = temp.path().join(format!("archive-{archive_output}.car"));
        let mut command = cargo_bin_cmd!("sorafs_manifest_builder");
        command
            .arg(&site)
            .arg("--retention-epoch=1")
            .arg(format!(
                "--council-signing-key-file={}",
                council_key.display()
            ))
            .arg(format!("--manifest-out={}", manifest_path.display()))
            .arg(format!("--json-out={}", report_path.display()));
        if archive_output {
            command.arg(format!("--car-out={}", car_path.display()));
        }
        let output = command.output().expect("run directory manifest builder");
        assert!(
            output.status.success(),
            "directory manifest builder failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let manifest: ManifestV1 =
            decode_from_bytes(&fs::read(manifest_path).expect("manifest bytes"))
                .expect("canonical manifest");
        assert_eq!(manifest.content_length, payload.len() as u64);
        assert_eq!(manifest.root_cid, stats.root_cids[0]);
        assert_eq!(manifest.car_size, expected_archive.len() as u64);
        assert_eq!(
            manifest.car_digest,
            *blake3::hash(&expected_archive).as_bytes()
        );
        assert_eq!(
            manifest.chunk_digest_sha3_256,
            sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks)
        );
        assert_eq!(
            manifest.por_root,
            sorafs_car::compute_por_root(&payload, &plan).expect("reference PoR")
        );
        let report: Value = norito::json::from_slice(&fs::read(report_path).expect("report bytes"))
            .expect("report");
        for (name, expected) in [
            ("car_archive_digest_hex", hex::encode(manifest.car_digest)),
            (
                "payload_digest_hex",
                hex::encode(plan.payload_digest.as_bytes()),
            ),
            ("car_root_hex", hex::encode(&manifest.root_cid)),
            (
                "manifest_digest_hex",
                hex::encode(manifest.digest().expect("manifest digest").as_bytes()),
            ),
        ] {
            assert_eq!(
                report.get(name).and_then(Value::as_str),
                Some(expected.as_str())
            );
        }
        if archive_output {
            assert_eq!(fs::read(car_path).expect("archive bytes"), expected_archive);
        } else {
            assert!(!car_path.exists());
        }
    }
}
#[test]
fn manifest_builder_rejects_noncanonical_operator_inputs() {
    let temp = tempdir().expect("tempdir");
    let payload_path = temp.path().join("payload.bin");
    fs::write(&payload_path, b"manifest-builder parser boundary").expect("write payload");
    for (arg, expected) in [
        ("--dag-codec=0X71", "canonical unsigned"),
        ("--car-size=000", "canonical unsigned"),
        ("--chunker-profile-id=01", "canonical unsigned"),
        ("--chunker-profile= sorafs.sf1@1.0.0", "whitespace"),
        ("--min-replicas=03", "canonical unsigned"),
        ("--retention-epoch=01", "canonical unsigned"),
        ("--por-sample=0", "greater than zero"),
        ("--por-sample=03", "canonical unsigned"),
        ("--por-sample-seed=0x01", "canonical unsigned"),
        ("--por-proof=01:0:0", "canonical unsigned"),
    ] {
        let output = cargo_bin_cmd!("sorafs_manifest_builder")
            .arg(&payload_path)
            .arg(arg)
            .output()
            .expect("run manifest builder");
        assert!(!output.status.success(), "{arg} should fail");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "expected {expected:?} for {arg}, got {stderr}"
        );
    }
}
#[test]
fn manifest_builder_requires_one_positive_retention_epoch() {
    let temp = tempdir().expect("tempdir");
    let payload_path = temp.path().join("payload.bin");
    fs::write(&payload_path, b"manifest retention policy").expect("write payload");
    for (args, expected) in [
        (Vec::new(), "missing required option --retention-epoch"),
        (
            vec!["--retention-epoch=0"],
            "--retention-epoch must be greater than zero",
        ),
        (
            vec!["--retention-epoch=1", "--retention-epoch=2"],
            "--retention-epoch may only be specified once",
        ),
    ] {
        let output = cargo_bin_cmd!("sorafs_manifest_builder")
            .arg(&payload_path)
            .args(args)
            .output()
            .expect("run manifest builder");
        assert!(
            !output.status.success(),
            "invalid retention policy should fail"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "expected {expected:?}, got {stderr}"
        );
    }
}
#[test]
fn provider_admission_proposal_rejects_noncanonical_operator_inputs() {
    for (arg, expected) in [
        ("--chunker-profile= sorafs.sf1@1.0.0", "whitespace"),
        ("--chunker-profile=sorafs/sf1@1.0.0", "not canonical"),
        ("--jurisdiction=US", "unknown option"),
        ("--jurisdiction-code=us", "uppercase"),
        ("--capability= range:64", "ASCII whitespace"),
        ("--capability=range:064", "use --range-capability"),
        ("--capability=torii-gateway", "unknown capability"),
        ("--capability=soranet:guard", "use --soranet-pq"),
        ("--soranet-pq=stage-a", "expected exactly"),
        (
            "--range-capability=max_chunk_span=64,min_granularity=4",
            "unknown range-capability field",
        ),
        (
            "--stream-budget=max_in_flight=02,max_bytes_per_sec=1024",
            "canonical unsigned",
        ),
        (
            "--stream-budget=max_in_flight=2, max_bytes_per_sec=1024",
            "ASCII whitespace",
        ),
        (
            "--stream-budget=max-in-flight=2,max_bytes_per_sec=1024",
            "unknown stream-budget field",
        ),
        ("--transport-hint=torii:01", "canonical unsigned"),
        ("--transport-hint= torii:1", "ASCII whitespace"),
        (
            "--transport-hint=torii_http:1",
            "unknown transport protocol",
        ),
        (
            "--endpoint=noritorpc:storage.example",
            "unknown endpoint kind",
        ),
        ("--endpoint-kind=mtls", "unknown option"),
        ("--endpoint-attested-at=1", "unknown option"),
        ("--endpoint-expires-at=2", "unknown option"),
        ("--endpoint-leaf=leaf.der", "unknown option"),
        ("--endpoint-leaf-hex=11", "unknown option"),
        ("--endpoint-alpn=h2", "unknown option"),
        ("--endpoint-report=report.bin", "unknown option"),
        ("--endpoint-report-hex=11", "unknown option"),
        ("--endpoint-intermediate=chain.der", "unknown option"),
        ("--endpoint-intermediate-hex=11", "unknown option"),
    ] {
        let output = cargo_bin_cmd!("sorafs_manifest_builder")
            .arg("provider-admission")
            .arg("proposal")
            .arg(arg)
            .output()
            .expect("run provider-admission proposal");
        assert!(!output.status.success(), "{arg} should fail");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "expected {expected:?} for {arg}, got {stderr}"
        );
    }
}

#[test]
fn provider_admission_sign_and_verify_require_exact_network() {
    let temp = tempdir().expect("tempdir");
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/sorafs_manifest/provider_admission");
    let fixture_envelope: sorafs_manifest::ProviderAdmissionEnvelopeV1 =
        norito::decode_from_bytes(&fs::read(fixtures.join("envelope_v1.to")).expect("fixture"))
            .expect("decode fixture envelope");
    let envelope_out = temp.path().join("signed-envelope.to");
    let sign_args = vec![
        "provider-admission".to_string(),
        "sign".to_string(),
        format!("--proposal={}", fixtures.join("proposal_v1.to").display()),
        format!("--advert={}", fixtures.join("advert_v1.to").display()),
        format!("--issued-at={}", fixture_envelope.issued_at),
        format!("--retention-epoch={}", fixture_envelope.retention_epoch),
        format!("--policy-id={}", hex::encode(fixture_envelope.policy_id)),
        format!("--policy-revision={}", fixture_envelope.policy_revision),
        format!(
            "--policy-digest={}",
            hex::encode(fixture_envelope.policy_digest)
        ),
        format!(
            "--admission-revision={}",
            fixture_envelope.admission_revision
        ),
        format!(
            "--council-secret-key-file={}",
            council_secret_key_file(temp.path(), [0x45; 32]).display()
        ),
        format!("--envelope-out={}", envelope_out.display()),
    ];
    let missing_sign = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&sign_args)
        .output()
        .expect("sign without network");
    assert!(!missing_sign.status.success());
    assert!(String::from_utf8_lossy(&missing_sign.stderr).contains("missing option --network-id"));
    assert!(!envelope_out.exists());

    let mut foreign_sign_args = sign_args.clone();
    foreign_sign_args.push(format!("--network-id={}", "b2".repeat(32)));
    let foreign_sign = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&foreign_sign_args)
        .output()
        .expect("sign against foreign network");
    assert!(!foreign_sign.status.success());
    assert!(String::from_utf8_lossy(&foreign_sign.stderr).contains("advert network id differs"));
    assert!(!envelope_out.exists());

    let mut missing_policy_sign_args = sign_args.clone();
    missing_policy_sign_args.push(format!("--network-id={}", "a1".repeat(32)));
    missing_policy_sign_args.retain(|arg| !arg.starts_with("--policy-digest="));
    let missing_policy_sign = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&missing_policy_sign_args)
        .output()
        .expect("sign without policy digest");
    assert!(!missing_policy_sign.status.success());
    assert!(
        String::from_utf8_lossy(&missing_policy_sign.stderr)
            .contains("missing option --policy-digest")
    );
    assert!(!envelope_out.exists());

    let mut local_sign_args = sign_args;
    local_sign_args.push(format!("--network-id={}", "a1".repeat(32)));
    let local_sign = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&local_sign_args)
        .output()
        .expect("sign local admission");
    assert!(
        local_sign.status.success(),
        "{}",
        String::from_utf8_lossy(&local_sign.stderr)
    );
    assert!(envelope_out.exists());

    let council_key = SigningKey::from_bytes(&[0x45; 32]);
    let verify_args = vec![
        "provider-admission".to_string(),
        "verify".to_string(),
        format!("--envelope={}", envelope_out.display()),
        format!(
            "--trusted-council-key={}",
            hex::encode(council_key.verifying_key().to_bytes())
        ),
        "--signature-threshold=1".to_string(),
    ];
    let missing_verify = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&verify_args)
        .output()
        .expect("verify without network");
    assert!(!missing_verify.status.success());
    assert!(
        String::from_utf8_lossy(&missing_verify.stderr).contains("missing option --network-id")
    );
    let mut foreign_verify_args = verify_args.clone();
    foreign_verify_args.push(format!("--network-id={}", "b2".repeat(32)));
    let foreign_verify = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&foreign_verify_args)
        .output()
        .expect("verify against foreign network");
    assert!(!foreign_verify.status.success());
    assert!(String::from_utf8_lossy(&foreign_verify.stderr).contains("network id differs"));
    let mut local_verify_args = verify_args;
    local_verify_args.push(format!("--network-id={}", "a1".repeat(32)));
    let local_verify = cargo_bin_cmd!("sorafs_manifest_builder")
        .args(&local_verify_args)
        .output()
        .expect("verify local admission");
    assert!(
        local_verify.status.success(),
        "{}",
        String::from_utf8_lossy(&local_verify.stderr)
    );
}
