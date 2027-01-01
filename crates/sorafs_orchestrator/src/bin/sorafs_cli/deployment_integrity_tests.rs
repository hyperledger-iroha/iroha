//! Native publisher payload-binding and bounded HTTP-read regression tests.
use super::*;

#[test]
fn car_pack_directory_emits_exact_archive_plan_and_summary() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let site = root.join("site");
    fs::create_dir_all(site.join("assets")).expect("site directory");
    let entries = vec![
        sorafs_car::FileEntry {
            path: vec!["index.html".into()],
            data: b"<html>directory publisher</html>".to_vec(),
        },
        sorafs_car::FileEntry {
            path: vec!["assets".into(), "app.js".into()],
            data: b"console.log('directory');".to_vec(),
        },
        sorafs_car::FileEntry {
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
    let mut archive = Vec::new();
    sorafs_car::CarWriter::new(&plan, &payload)
        .expect("reference writer")
        .write_to(&mut archive)
        .expect("reference archive");
    let car_path = root.join("site.car");
    let plan_path = root.join("plan.json");
    let summary_path = root.join("summary.json");
    car_pack(vec![
        format!("--input={}", site.display()),
        format!("--car-out={}", car_path.display()),
        format!("--plan-out={}", plan_path.display()),
        format!("--summary-out={}", summary_path.display()),
    ])
    .expect("directory pack command");
    assert_eq!(fs::read(car_path).expect("archive bytes"), archive);
    let emitted_plan: Value =
        norito::json::from_slice(&fs::read(plan_path).expect("plan bytes")).expect("plan JSON");
    let parsed = sorafs_car::fetch_plan::chunk_fetch_plan_from_json(&emitted_plan)
        .expect("canonical emitted fetch plan");
    assert_eq!(parsed.payload_digest, *plan.payload_digest.as_bytes());
    assert_eq!(
        parsed.chunk_fetch_specs,
        plan.try_chunk_fetch_specs().expect("reference specs")
    );
    let summary: Value = norito::json::from_slice(&fs::read(summary_path).expect("summary bytes"))
        .expect("summary JSON");
    assert_eq!(
        summary.get("input_kind").and_then(Value::as_str),
        Some("directory")
    );
    assert_eq!(summary.get("file_count").and_then(Value::as_u64), Some(3));
    assert_eq!(
        summary.get("payload_bytes").and_then(Value::as_u64),
        Some(payload.len() as u64)
    );
    for (name, expected) in [
        (
            "car_digest_hex",
            hex_encode(blake3::hash(&archive).as_bytes()),
        ),
        (
            "chunk_digest_sha3_256_hex",
            hex_encode(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks)),
        ),
        (
            "por_root_hex",
            hex_encode(compute_por_root(&payload, &plan).expect("reference PoR")),
        ),
    ] {
        assert_eq!(
            summary.get(name).and_then(Value::as_str),
            Some(expected.as_str())
        );
    }
}

/// The payload bytes, the file entries of a directory source, and the source kind.
pub(super) type PreparedStoragePayload =
    (Vec<u8>, Option<Vec<StorageFileEntryOwned>>, &'static str);

/// Read a source that matches the manifest, as `storage prepare` admits it.
pub(super) fn load_prepared_storage_payload(
    input: &Path,
    manifest: &ManifestV1,
) -> Result<PreparedStoragePayload, String> {
    let mut source = source_payload::open_for_manifest(input, manifest)?;
    let mut payload = Vec::new();
    source
        .payload
        .read_to_end(&mut payload)
        .map_err(|error| error.to_string())?;
    let files = source_payload::storage_files(&source);
    Ok((payload, files, source_payload::kind(&source)))
}

fn site_fixture(root: &Path) -> (PathBuf, CarBuildPlan, Vec<u8>, ManifestV1) {
    let site = root.join("site");
    fs::create_dir_all(site.join("assets")).expect("create site");
    fs::write(
        site.join("index.html"),
        "<!doctype html><html lang=\"ja\">空</html>",
    )
    .expect("index");
    fs::write(site.join("assets/app.js"), "console.log('SORA CARS');").expect("script");
    let (plan, payload) = CarBuildPlan::from_directory_with_profile(&site, ChunkProfile::DEFAULT)
        .expect("directory plan");
    let manifest = manifest(&plan, &payload);
    (site, plan, payload, manifest)
}

/// Build a canonical manifest for exactly the supplied test plan and payload.
pub(super) fn manifest(plan: &CarBuildPlan, payload: &[u8]) -> ManifestV1 {
    let mut reader = payload;
    let stats = CarStreamingWriter::new(plan)
        .write_from_reader(&mut reader, &mut io::sink())
        .expect("canonical CAR stats");
    ManifestBuilder::new()
        .root_cid(stats.root_cids[0].clone())
        .dag_codec(DagCodecId(stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_descriptor(
            manifest_chunker_registry::lookup_by_handle(DEFAULT_CHUNKER_HANDLE)
                .expect("registered profile"),
        ))
        .chunk_digest_sha3_256(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(compute_por_root(payload, plan).expect("PoR root"))
        .content_length(plan.content_length)
        .car_digest(*stats.car_archive_digest.as_bytes())
        .car_size(stats.car_size)
        .pin_policy(PinPolicy::default())
        .build()
        .expect("native manifest")
}

#[test]
fn prepared_payload_matches_the_exact_native_directory_and_file_manifest() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, payload, manifest) = site_fixture(&root);
    let (prepared, files, kind) =
        load_prepared_storage_payload(&site, &manifest).expect("exact directory");
    assert_eq!(prepared, payload);
    assert_eq!(files.expect("file inventory").len(), 2);
    assert_eq!(kind, "directory");
    let blob = root.join("blob.bin");
    fs::write(&blob, &payload).expect("blob");
    let plan = CarBuildPlan::single_file(&payload).expect("blob plan");
    let manifest = self::manifest(&plan, &payload);
    let (prepared, files, kind) =
        load_prepared_storage_payload(&blob, &manifest).expect("exact blob");
    assert_eq!(prepared, payload);
    assert!(files.is_none());
    assert_eq!(kind, "file");
}

#[test]
fn preparation_rejects_each_changed_manifest_commitment() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, _, manifest) = site_fixture(&root);
    let mut variants = Vec::new();
    let mut wrong = manifest.clone();
    wrong.content_length += 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.chunk_digest_sha3_256[0] ^= 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.por_root[0] ^= 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.root_cid[4] ^= 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.car_digest[0] ^= 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.car_size += 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.dag_codec.0 ^= 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.chunking.target_size += 1;
    variants.push(wrong);
    let mut wrong = manifest.clone();
    wrong.content_length = sorafs_car::streaming_input::MAX_STREAMING_INPUT_BYTES + 1;
    variants.push(wrong);
    for (index, wrong) in variants.iter().enumerate() {
        assert!(
            load_prepared_storage_payload(&site, wrong).is_err(),
            "manifest mutation {index}"
        );
    }
}

#[test]
fn preparation_rejects_same_length_source_changes_and_renamed_paths() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, _, manifest) = site_fixture(&root);
    let script = site.join("assets/app.js");
    let original = fs::read(&script).expect("script");
    let mut changed = original.clone();
    changed[0] ^= 1;
    fs::write(&script, changed).expect("mutate script");
    assert!(load_prepared_storage_payload(&site, &manifest).is_err());
    fs::write(&script, original).expect("restore script");
    fs::rename(&script, site.join("assets/renamed.js")).expect("rename script");
    assert!(load_prepared_storage_payload(&site, &manifest).is_err());
}

#[test]
fn preparation_rejects_bad_manifest_and_payload_before_output_creation() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, _, manifest) = site_fixture(&root);
    let manifest_path = root.join("manifest.to");
    let payload_out = root.join("payload.bin");
    let files_out = root.join("files.json");
    let args = || {
        vec![
            format!("--manifest={}", manifest_path.display()),
            format!("--payload={}", site.display()),
            format!("--payload-out={}", payload_out.display()),
            format!("--files-out={}", files_out.display()),
        ]
    };
    let mut invalid = manifest.encode().expect("manifest encoding");
    invalid.push(0);
    fs::write(&manifest_path, invalid).expect("trailing manifest");
    assert!(storage_prepare(args()).is_err());
    assert!(!payload_out.exists() && !files_out.exists());
    fs::write(
        &manifest_path,
        manifest.encode().expect("manifest encoding"),
    )
    .expect("canonical manifest");
    fs::write(site.join("index.html"), "substituted site").expect("changed payload");
    assert!(storage_prepare(args()).is_err());
    assert!(!payload_out.exists() && !files_out.exists());
    File::create(&manifest_path)
        .expect("manifest file")
        .set_len(MAX_MANIFEST_ENCODED_BYTES as u64 + 1)
        .expect("oversize manifest");
    assert!(storage_prepare(args()).is_err());
    assert!(!payload_out.exists() && !files_out.exists());
}

#[test]
fn gateway_expectations_cover_every_asset_above_thirty_two_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, _, _) = site_fixture(&root);
    for index in 0..40 {
        fs::write(site.join(format!("assets/{index:02}.bin")), [index as u8]).expect("asset");
    }
    let (plan, payload) = CarBuildPlan::from_directory(&site).expect("large file inventory");
    let manifest = manifest(&plan, &payload);
    let source = source_payload::open_for_manifest(&site, &manifest).expect("exact inventory");
    let checks = source_payload::gateway_expectations(&source);
    assert_eq!(
        checks.len(),
        43,
        "all 42 files plus index navigation must be checked"
    );
    let index = fs::read(site.join("index.html")).expect("index");
    assert_eq!(checks[0].path, None);
    assert_eq!(checks[0].bytes, index.len() as u64);
    assert_eq!(
        checks[0].blake3_hex,
        hex_encode(blake3_hash(&index).as_bytes())
    );
    for (check, file) in checks[1..].iter().zip(&plan.files) {
        let path = file
            .path
            .iter()
            .fold(site.clone(), |path, part| path.join(part));
        let bytes = fs::read(path).expect("asset");
        assert_eq!(check.path.as_ref(), Some(&file.path));
        assert_eq!(check.bytes, bytes.len() as u64);
        assert_eq!(check.blake3_hex, hex_encode(blake3_hash(&bytes).as_bytes()));
    }
}

fn response(headers: &str, body: Vec<u8>) -> (reqwest::blocking::Response, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
    let address = listener.local_addr().expect("listener address");
    let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n{headers}\r\n");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("loopback accept");
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .expect("bounded server write");
        let mut request = [0; 4096];
        let _ = stream.read(&mut request);
        if stream.write_all(head.as_bytes()).is_ok() {
            let _ = stream.write_all(&body);
        }
    });
    let client = HttpClient::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .expect("bounded test client");
    let response = client
        .get(format!("http://{address}/"))
        .send()
        .expect("loopback response");
    (response, server)
}

#[test]
fn gateway_hashing_rejects_oversize_and_hashes_exact_bytes_without_whole_body_allocation() {
    let body = b"SORA CARS".to_vec();
    let (reply, server) = response("Content-Length: 9\r\n", body.clone());
    let (length, hash) = hash_gateway_response_bounded(reply, 9).expect("exact response");
    assert_eq!(length, 9);
    assert_eq!(hash, blake3_hash(&body).to_hex().to_string());
    server.join().unwrap();
    let (reply, server) = response("Content-Length: 1000000000\r\n", Vec::new());
    assert!(hash_gateway_response_bounded(reply, 9).is_err());
    server.join().unwrap();
    let (reply, server) = response("", vec![0x41; 10]);
    assert!(hash_gateway_response_bounded(reply, 9).is_err());
    server.join().unwrap();
}

#[test]
fn gateway_check_repeats_temporary_faults_and_stops_at_a_wrong_file() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener");
    let base = format!(
        "http://{}/",
        listener.local_addr().expect("listener address")
    );
    // One connection for each entry. `None` drops it without an answer.
    let serve = |answers: Vec<Option<(u16, &'static str)>>| {
        let listener = listener.try_clone().expect("listener handle");
        thread::spawn(move || {
            let mut paths = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().expect("loopback accept");
                let mut request = [0; 4096];
                let length = stream.read(&mut request).expect("request");
                let head = String::from_utf8_lossy(&request[..length]);
                let path = head.split(' ').nth(1).expect("path");
                paths.push(path.rsplit('/').next().expect("name").to_owned());
                if let Some((status, body)) = answer {
                    let length = body.len();
                    write!(
                        stream,
                        "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {length}\r\n\r\n{body}"
                    )
                    .expect("answer");
                }
            }
            paths
        })
    };
    let files = |names: &[&str]| -> Vec<GatewayExpectation> {
        names
            .iter()
            .map(|name| GatewayExpectation {
                path: Some(vec![(*name).to_owned()]),
                bytes: name.len() as u64,
                blake3_hex: blake3_hash(name.as_bytes()).to_hex().to_string(),
            })
            .collect()
    };
    let client = HttpClient::builder()
        .timeout(Duration::from_secs(10))
        .retry(reqwest::retry::never())
        .build()
        .expect("bounded test client");
    let field = |result: &Value, name: &str| result.get(name).cloned().expect("field");

    let server = serve(vec![
        Some((200, "one")),
        None,
        Some((503, "")),
        Some((429, "later")),
        Some((200, "two")),
    ]);
    let result = verify_gateway_deploy(&client, &base, "cid", &files(&["one", "two"]));
    assert_eq!(
        field(&result, "success").as_bool(),
        Some(true),
        "{result:?}"
    );
    assert_eq!(field(&result, "unchecked_files").as_u64(), Some(0));
    assert_eq!(server.join().unwrap(), ["one", "two", "two", "two", "two"]);

    // Wrong bytes and a missing file stay wrong, so they are asked for once.
    for answer in [
        (200, "twO"),
        (200, "another file"),
        (404, ""),
        (404, "an error page"),
    ] {
        let server = serve(vec![Some((200, "one")), Some(answer)]);
        let names = ["one", "two", "three", "four"];
        let result = verify_gateway_deploy(&client, &base, "cid", &files(&names));
        assert_eq!(field(&result, "success").as_bool(), Some(false));
        assert_eq!(field(&result, "unchecked_files").as_u64(), Some(2));
        assert_eq!(field(&result, "checks").as_array().map(Vec::len), Some(2));
        assert_eq!(server.join().unwrap(), ["one", "two"]);
    }

    // A gateway that stays away is not asked for ever.
    let server = serve(vec![Some((503, "")); GATEWAY_ATTEMPTS as usize]);
    let result = verify_gateway_deploy(&client, &base, "cid", &files(&["one", "two"]));
    assert_eq!(field(&result, "success").as_bool(), Some(false));
    assert_eq!(field(&result, "unchecked_files").as_u64(), Some(1));
    assert_eq!(server.join().unwrap(), ["one"; GATEWAY_ATTEMPTS as usize]);
}

#[test]
fn publish_metadata_response_is_bounded_with_or_without_content_length() {
    let (reply, server) = response("Content-Length: 1000000000\r\n", Vec::new());
    assert!(read_publish_response_bounded(reply, "test").is_err());
    server.join().unwrap();
    let (reply, server) = response("", vec![0; PUBLISH_RESPONSE_MAX_BYTES as usize + 1]);
    assert!(read_publish_response_bounded(reply, "test").is_err());
    server.join().unwrap();
    let (reply, server) = response("", b"{}".to_vec());
    assert_eq!(
        read_publish_response_bounded(reply, "test").expect("small metadata"),
        b"{}"
    );
    server.join().unwrap();
}

#[cfg(unix)]
#[test]
fn gateway_expectations_keep_planned_digests_and_changed_sources_are_refused() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().canonicalize().expect("canonical root");
    let (site, _, _, manifest) = site_fixture(&root);
    let mut source =
        source_payload::open_for_manifest(&site, &manifest).expect("exact prepared payload");
    let before = source_payload::gateway_expectations(&source);
    fs::write(site.join("index.html"), "changed after verification").expect("source changed");
    let after = source_payload::gateway_expectations(&source);
    assert_eq!(before.len(), after.len());
    for (left, right) in before.iter().zip(after.iter()) {
        assert_eq!(left.path, right.path);
        assert_eq!(left.bytes, right.bytes);
        assert_eq!(left.blake3_hex, right.blake3_hex);
    }
    assert!(source_payload::verify(&manifest, &mut source).is_err());
    assert!(source_payload::write_payload(&mut source, &root.join("payload.bin")).is_err());
}

#[test]
fn deploy_artifacts_encode_the_checked_default_retention() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().expect("canonical root");
    let payload = root.join("payload.txt");
    fs::write(&payload, b"native deploy retention").unwrap();
    let manifest_path = root.join("manifest.to");
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let artifacts = build_deploy_artifacts(
        &payload,
        &root.join("payload.car"),
        &root.join("plan.json"),
        &root.join("pack.json"),
        &manifest_path,
        &root.join("manifest.json"),
        None,
    )
    .unwrap();
    let after = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let encoded = decode_manifest_v1_canonical(&fs::read(manifest_path).unwrap()).unwrap();
    assert_eq!(encoded, artifacts.manifest);
    assert!(
        encoded.pin_policy.retention_epoch
            >= deploy_publication::default_deploy_retention_epoch(before).unwrap()
    );
    assert!(
        encoded.pin_policy.retention_epoch
            <= deploy_publication::default_deploy_retention_epoch(after).unwrap()
    );
}

#[test]
fn a_payload_can_ask_for_more_replicas_and_a_longer_retention() {
    let day = 24 * 60 * 60;
    let policy = deploy_publication::payload_pin_policy(Some(3), Some(30 * day)).unwrap();
    let default = deploy_publication::payload_pin_policy(None, None).unwrap();
    assert_eq!((policy.min_replicas, default.min_replicas), (3, 1));
    assert!(policy.retention_epoch >= default.retention_epoch + 27 * day);
    for secs in [0, day, u64::MAX] {
        let error = deploy_publication::payload_pin_policy(None, Some(secs)).unwrap_err();
        assert!(error.contains("--retention-secs"), "{error}");
    }
    let error = deploy(vec![
        "--da-source=ticket".to_owned(),
        "--replicas=3".to_owned(),
    ])
    .unwrap_err();
    assert!(error.contains("apply to --payload only"), "{error}");
}
