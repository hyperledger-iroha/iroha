#[test]
fn filesystem_publisher_writes_reputation_snapshot_files() {
    let temp = tempdir().expect("tempdir");
    let publisher =
        FilesystemGovernancePublisher::try_new(temp.path().to_path_buf()).expect("publisher");
    let (snapshot, encoded) = sample_reputation_snapshot();

    publisher
        .publish_reputation_snapshot(&snapshot, &encoded)
        .expect("publish reputation snapshot");

    let snapshot_hex = hex::encode(snapshot.snapshot.snapshot_id);
    let dir = temp
        .path()
        .join("reputation")
        .join("snapshots")
        .join(&snapshot_hex);
    let entries = fs::read_dir(&dir)
        .expect("snapshot directory exists")
        .map(|entry| entry.expect("dir entry").path())
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 4, "expected encoded + json + digests");

    let latest_to = temp.path().join("reputation").join("latest.to");
    assert_eq!(
        fs::read(&latest_to).expect("read latest reputation snapshot"),
        encoded,
        "latest pointer must contain canonical Norito bytes"
    );

    let latest_json = temp.path().join("reputation").join("latest.json");
    let json_bytes = fs::read(latest_json).expect("read latest reputation json");
    let value: JsonValue = norito::json::from_slice(&json_bytes).expect("json should parse");
    let metadata = value
        .get("metadata")
        .and_then(JsonValue::as_object)
        .expect("metadata");
    assert_eq!(
        metadata.get("snapshot_id_hex").and_then(JsonValue::as_str),
        Some(snapshot_hex.as_str())
    );
    assert_eq!(
        metadata.get("provider_count").and_then(JsonValue::as_u64),
        Some(snapshot.snapshot.providers.len() as u64)
    );
}
