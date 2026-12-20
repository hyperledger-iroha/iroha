// CID selection semantics, transactional publication, restart, and logarithmic lookup bounds.

#[test]
fn cid_index_site_variants_fall_back_after_eviction_and_rebuild_after_restart() {
    let temporary = tempfile::tempdir().unwrap();
    let config = temp_config(&temporary);
    let backend = StorageBackend::new(config.clone()).unwrap();
    let (site_plan, payload) = CarBuildPlan::from_files_with_profile(
        vec![FileEntry {
            path: vec!["index.html".to_owned()],
            data: b"<!doctype html><title>indexed site</title>".to_vec(),
        }],
        ChunkProfile::DEFAULT,
    )
    .unwrap();
    let mut variants = (0x71..=0x73)
        .map(|id| test_manifest(&payload, &site_plan, id))
        .collect::<Vec<_>>();
    variants.sort_by_key(|manifest| *manifest.digest().unwrap().as_bytes());
    let cid = variants[0].root_cid.clone();
    // The site layout is authenticated by its CAR root. A blob made from identical bytes has a
    // different CID; distinct manifest metadata can share the exact authenticated site layout.
    let blob_plan = single_file_plan(&payload).unwrap();
    let blob_manifest = test_manifest(&payload, &blob_plan, 0x74);
    assert_ne!(blob_manifest.root_cid, cid);
    let blob_id = backend
        .ingest_manifest(&blob_manifest, &blob_plan, &mut payload.as_slice())
        .unwrap();
    let mut ids = Vec::new();
    for manifest in variants.iter().rev() {
        assert_eq!(manifest.root_cid, cid);
        ids.push(
            backend
                .ingest_manifest(manifest, &site_plan, &mut payload.as_slice())
                .unwrap(),
        );
    }
    let cid_hex = hex::encode(&cid);
    assert_eq!(
        backend.resolve_manifest_reference(&cid_hex),
        Some(ids[2].clone())
    );
    let selected = backend.manifest_by_cid_prefer_site(&cid).unwrap();
    assert_eq!(selected.manifest_id(), ids[0]);
    assert_eq!(selected.files()[0].path, ["index.html"]);
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&blob_manifest.root_cid)
            .unwrap()
            .manifest_id(),
        blob_id
    );
    backend.evict_manifest(&ids[0]).unwrap();
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_id(),
        ids[1]
    );
    drop(backend);
    let backend = StorageBackend::new(config.clone()).unwrap();
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_id(),
        ids[1]
    );
    assert_eq!(
        backend
            .read_payload_range(&ids[1], 0, payload.len())
            .unwrap(),
        payload
    );
    assert_eq!(
        backend.resolve_manifest_reference(&cid_hex),
        Some(ids[2].clone())
    );
    backend.evict_manifest(&ids[2]).unwrap();
    assert_eq!(
        backend.resolve_manifest_reference(&cid_hex),
        Some(ids[1].clone())
    );
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_id(),
        ids[1]
    );
    backend.evict_manifest(&ids[1]).unwrap();
    assert_eq!(backend.resolve_manifest_reference(&cid_hex), None);
    assert!(backend.manifest_by_cid_prefer_site(&cid).is_none());
    assert!(
        backend
            .manifest_by_cid_prefer_site(&blob_manifest.root_cid)
            .is_some()
    );
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    assert!(backend.manifest_by_cid_prefer_site(&cid).is_none());
    assert_eq!(
        backend
            .read_payload_range(&blob_id, 0, payload.len())
            .unwrap(),
        payload
    );
}

#[test]
fn cid_index_refused_publication_does_not_replace_a_live_candidate() {
    let temporary = tempfile::tempdir().unwrap();
    let config = temp_config(&temporary);
    let backend = StorageBackend::new(config.clone()).unwrap();
    let payload = b"shared content retained after authority refusal";
    let plan = single_file_plan(payload).unwrap();
    let mut variants = [
        test_manifest(payload, &plan, 0x75),
        test_manifest(payload, &plan, 0x76),
    ];
    variants.sort_by_key(|manifest| *manifest.digest().unwrap().as_bytes());
    let cid = variants[0].root_cid.clone();
    let id = backend
        .ingest_manifest(&variants[0], &plan, &mut payload.as_slice())
        .unwrap();
    let before = fs::read(&backend.index_path).unwrap();
    let result = backend.ingest_manifest_guarded(
        &variants[1],
        &plan,
        &mut payload.as_slice(),
        (None, None),
        &mut |_| {
            Err(StorageError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "authority refused",
            )))
        },
    );
    assert!(
        matches!(result, Err(StorageError::Io(error)) if error.kind() == io::ErrorKind::PermissionDenied)
    );
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_id(),
        id
    );
    assert_eq!(fs::read(&backend.index_path).unwrap(), before);
    assert_eq!(backend.manifest_count(), 1);
    assert_staging_empty(&backend);
    drop(backend);
    let backend = StorageBackend::new(config).unwrap();
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_id(),
        id
    );
    backend
        .ingest_manifest(&variants[1], &plan, &mut payload.as_slice())
        .unwrap();
    assert_eq!(
        backend
            .manifest_by_cid_prefer_site(&cid)
            .unwrap()
            .manifest_digest(),
        variants[1].digest().unwrap().as_bytes()
    );
}

fn cid_selection_fixture(
    cid: ManifestCid,
    site: bool,
    files: usize,
    digest: u8,
) -> ManifestCidCandidate {
    ManifestCidCandidate {
        cid,
        has_root_index: site,
        file_count: files,
        manifest_digest: [digest; 32],
    }
}

#[test]
fn cid_index_preference_preserves_site_file_count_and_digest_priority() {
    // Isolate the selection contract; these ranks are not admitted manifests. Real file layouts
    // are root-bound, as the storage/restart test above verifies.
    let mut index = ManifestCidIndex::default();
    let cid = [0x77; sorafs_manifest::MAX_MANIFEST_ROOT_CID_BYTES];
    index.ranked = vec![
        cid_selection_fixture(cid, false, 100, 0xff),
        cid_selection_fixture(cid, true, 1, 0xff),
        cid_selection_fixture(cid, true, 2, 0x10),
        cid_selection_fixture(cid, true, 2, 0x20),
    ];
    index.ranked.sort_unstable();
    for expected_digest in [0x20, 0x10, 0xff, 0xff] {
        assert_eq!(index.preferred_digest(&cid), Some(&[expected_digest; 32]));
        index.ranked.pop();
    }
    assert!(index.preferred_digest(&cid).is_none());
}

#[test]
fn cid_index_missing_and_present_lookup_probe_only_logarithmic_metadata() {
    let mut index = ManifestCidIndex::default();
    let key_cid = |key: u32| {
        let mut cid = [0; sorafs_manifest::MAX_MANIFEST_ROOT_CID_BYTES];
        cid[..4].copy_from_slice(&key.to_be_bytes());
        cid
    };
    for ordinal in 1_u32..=4096 {
        index
            .ranked
            .push(cid_selection_fixture(key_cid(ordinal * 2), true, 1, 0x77));
    }
    for (key, present) in [
        (0, false),
        (1, false),
        (4096, true),
        (4097, false),
        (8192, true),
        (8193, false),
    ] {
        assert_eq!(index.preferred_digest(&key_cid(key)).is_some(), present);
        assert!(
            index.lookup_comparisons.load(Ordering::Relaxed) <= 14,
            "a CID miss or hit must not inspect the 4096-manifest inventory"
        );
    }
}
