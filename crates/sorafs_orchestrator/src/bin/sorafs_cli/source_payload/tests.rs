//! Streamed publication commands match the eager reference archive and refuse changed inputs.

use super::*;

struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    site: PathBuf,
    plan: CarBuildPlan,
    payload: Vec<u8>,
    manifest: ManifestV1,
    car: Vec<u8>,
}

fn fixture() -> Fixture {
    let directory = tempfile::tempdir().expect("fixture directory");
    let root = directory
        .path()
        .canonicalize()
        .expect("canonical fixture root");
    let site = root.join("site");
    fs::create_dir_all(site.join("assets")).expect("site directory");
    fs::write(site.join("index.html"), "<html>streamed</html>").expect("index");
    fs::write(site.join("empty.txt"), []).expect("empty file");
    let script = (0..700_123_u32)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect::<Vec<_>>();
    fs::write(site.join("assets/app.js"), script).expect("script");
    let (plan, payload) = CarBuildPlan::from_directory(&site).expect("reference plan");
    let manifest = deployment_integrity_tests::manifest(&plan, &payload);
    let mut car = Vec::new();
    sorafs_car::CarWriter::new(&plan, &payload)
        .expect("reference writer")
        .write_to(&mut car)
        .expect("reference archive");
    Fixture {
        _directory: directory,
        root,
        site,
        plan,
        payload,
        manifest,
        car,
    }
}

#[test]
fn streamed_source_matches_the_reference_archive_and_commitments() {
    let fixture = fixture();
    let mut input = open(&fixture.site, ChunkProfile::DEFAULT).expect("plan source");
    assert_eq!(input.plan, fixture.plan);
    assert_eq!(kind(&input), "directory");
    assert_eq!(storage_files(&input).expect("inventory").len(), 3);
    assert!(matches!(
        summary(&fixture.site, &input),
        InputSummary::Directory { file_count: 3, .. }
    ));
    assert_eq!(
        por_root(&mut input).expect("PoR root"),
        compute_por_root(&fixture.payload, &fixture.plan).expect("reference PoR root")
    );
    let car_path = fixture.root.join("site.car");
    let stats = write_car(&mut input, &car_path).expect("write CAR");
    assert_eq!(fs::read(&car_path).expect("CAR bytes"), fixture.car);
    assert_eq!(stats.car_size, fixture.car.len() as u64);
    verify(&fixture.manifest, &mut input).expect("manifest commitments");
    let payload_path = fixture.root.join("payload.bin");
    write_payload(&mut input, &payload_path).expect("write payload");
    assert_eq!(
        fs::read(&payload_path).expect("payload bytes"),
        fixture.payload
    );

    let mut file = open(&payload_path, ChunkProfile::DEFAULT).expect("plan file");
    assert_eq!(kind(&file), "file");
    assert!(storage_files(&file).is_none());
    assert!(matches!(
        summary(&payload_path, &file),
        InputSummary::File { bytes, .. } if bytes == fixture.payload.len() as u64
    ));
    let expectations = gateway_expectations(&file);
    assert_eq!(expectations.len(), 1);
    assert_eq!(expectations[0].path, None);
    assert_eq!(
        expectations[0].blake3_hex,
        hex_encode(blake3_hash(&fixture.payload).as_bytes())
    );
    // The same bytes under a different layout do not satisfy the directory manifest.
    assert!(verify(&fixture.manifest, &mut file).is_err());
}

#[test]
fn proof_verify_compares_every_car_byte_with_the_streamed_source() {
    let fixture = fixture();
    let manifest_path = fixture.root.join("manifest.to");
    fs::write(
        &manifest_path,
        fixture.manifest.encode().expect("manifest encoding"),
    )
    .expect("manifest file");
    let car_path = fixture.root.join("site.car");
    fs::write(&car_path, &fixture.car).expect("CAR file");
    let arguments = |summary: &Path| {
        vec![
            format!("--manifest={}", manifest_path.display()),
            format!("--car={}", car_path.display()),
            format!("--payload={}", fixture.site.display()),
            format!("--summary-out={}", summary.display()),
        ]
    };
    let accepted = fixture.root.join("accepted.json");
    proof_verify(arguments(&accepted)).expect("exact archive");
    let summary: Value =
        from_slice(&fs::read(accepted).expect("summary bytes")).expect("summary JSON");
    assert_eq!(
        summary.get("payload_bytes").and_then(Value::as_u64),
        Some(fixture.payload.len() as u64)
    );
    assert_eq!(
        summary.get("car_size").and_then(Value::as_u64),
        Some(fixture.car.len() as u64)
    );
    let mut altered = fixture.car.clone();
    altered[fixture.car.len() / 2] ^= 1;
    let mut trailing = fixture.car.clone();
    trailing.push(0);
    for bytes in [
        altered,
        trailing,
        fixture.car[..fixture.car.len() - 1].to_vec(),
    ] {
        fs::write(&car_path, bytes).expect("changed CAR");
        let rejected = fixture.root.join("rejected.json");
        assert!(proof_verify(arguments(&rejected)).is_err());
        assert!(!rejected.exists());
    }
}

#[test]
fn deploy_artifacts_stream_the_planned_source() {
    let fixture = fixture();
    let out = fixture.root.join("out");
    fs::create_dir(&out).expect("output directory");
    let mut artifacts = build_deploy_artifacts(
        &fixture.site,
        &out.join("site.car"),
        &out.join("plan.json"),
        &out.join("pack.json"),
        &out.join("manifest.to"),
        &out.join("manifest.json"),
        None,
    )
    .expect("deploy artifacts");
    assert_eq!(artifacts.plan, fixture.plan);
    assert_eq!(artifacts.payload_kind, "directory");
    assert_eq!(
        artifacts.payload_digest_hex,
        hex_encode(fixture.plan.payload_digest.as_bytes())
    );
    assert_eq!(
        fs::read(out.join("site.car")).expect("CAR bytes"),
        fixture.car
    );
    let mut payload = Vec::new();
    artifacts
        .payload
        .read_to_end(&mut payload)
        .expect("streamed payload");
    assert_eq!(payload, fixture.payload);
}
