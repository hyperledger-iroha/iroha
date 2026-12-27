#[cfg(windows)]
mod native_mutation_directory_barriers {
    //! Native progress barriers retain original directories through failures and retries.

    use super::*;

    fn with_namespace(test: impl FnOnce(&Kura, BoundProgressNamespace)) {
        let (_temporary, config) =
            kura_storage_fixture("native mutation directory barriers", BLOCKS_IN_MEMORY);
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("open native Kura");
        let parent = kura
            .store_root()
            .join("blocks")
            .join("lane")
            .join("barriers");
        fs::create_dir_all(&parent).expect("create native namespace");
        let data = parent.join("progress.data");
        let index = parent.join("progress.index");
        fs::write(&data, b"unchanged payload").unwrap();
        fs::write(&index, b"unchanged index").unwrap();
        let namespace = kura
            .open_bound_progress_namespace(&data, &index)
            .expect("retain complete native namespace");
        assert_eq!(namespace.directories.len(), 4);
        test(&kura, namespace);
        assert_eq!(fs::read(data).unwrap(), b"unchanged payload");
        assert_eq!(fs::read(index).unwrap(), b"unchanged index");
    }

    #[test]
    fn native_evidence_publication_syncs_and_never_replaces_existing_bytes() {
        with_namespace(|kura, namespace| {
            let parent = &namespace.directories[0].expected_path;
            let path = parent.join("evidence.bin");
            let temporary = parent.join(".evidence.tmp");
            assert!(
                kura.publish_bound_noclobber_file_locked(
                    &namespace,
                    &path,
                    &temporary,
                    b"original evidence",
                    "native evidence test",
                )
                .unwrap()
            );
            assert!(!temporary.exists());
            assert_eq!(fs::read(&path).unwrap(), b"original evidence");
            assert!(
                !kura
                    .publish_bound_noclobber_file_locked(
                        &namespace,
                        &path,
                        &temporary,
                        b"different evidence",
                        "native evidence test",
                    )
                    .unwrap()
            );
            assert_eq!(fs::read(&path).unwrap(), b"original evidence");
            assert!(!temporary.exists());
        });
    }

    #[test]
    fn native_mutation_barriers_sync_original_directories_and_release_ancestry() {
        with_namespace(|kura, namespace| {
            let original_ids: Vec<_> = namespace
                .directories
                .iter()
                .map(|directory| directory.native_owner.identity().unwrap())
                .collect();
            let leaf = namespace.directories[0].expected_path.clone();
            let moved = leaf.with_extension("moved");
            assert!(fs::rename(&leaf, &moved).is_err());
            assert!(Kura::sync_bound_progress_mutation_directories(
                &namespace,
                "native mutation barriers",
            ));
            assert!(kura.bound_progress_namespace_unchanged(&namespace));
            let after_ids: Vec<_> = namespace
                .directories
                .iter()
                .map(|directory| directory.native_owner.identity().unwrap())
                .collect();
            assert_eq!(after_ids, original_ids);
            drop(namespace);
            fs::rename(&leaf, &moved).expect("release original leaf after namespace drops");
            fs::rename(&moved, &leaf).unwrap();
        });
    }

    #[test]
    fn native_mutation_barriers_keep_immediate_and_ancestor_failure_order_on_retry() {
        struct ResetFaults;
        impl Drop for ResetFaults {
            fn drop(&mut self) {
                FAIL_NEXT_INDEXED_SIDECAR_DIR_SYNC.with(|flag| flag.set(false));
                FAIL_PROGRESS_SIDECAR_ANCESTOR_SYNC_AT.with(|slot| slot.set(None));
            }
        }
        let _reset = ResetFaults;
        with_namespace(|_, namespace| {
            for ancestor in 0..namespace.directories.len() - 1 {
                fail_next_indexed_sidecar_dir_sync_for_tests();
                fail_progress_sidecar_ancestor_sync_at_for_tests(ancestor);
                assert!(!Kura::sync_bound_progress_mutation_directories(
                    &namespace,
                    "immediate failure",
                ));
                assert!(!FAIL_NEXT_INDEXED_SIDECAR_DIR_SYNC.with(std::cell::Cell::get));
                assert_eq!(
                    FAIL_PROGRESS_SIDECAR_ANCESTOR_SYNC_AT
                        .with(|slot| slot.get().map(|fault| fault.remaining_to_target)),
                    Some(ancestor),
                    "an immediate failure must not consume a later ancestor barrier",
                );
                assert!(!Kura::sync_bound_progress_mutation_directories(
                    &namespace,
                    "ancestor failure",
                ));
                assert!(FAIL_PROGRESS_SIDECAR_ANCESTOR_SYNC_AT.with(|slot| slot.get().is_none()));
                assert!(Kura::sync_bound_progress_mutation_directories(
                    &namespace,
                    "retry every original directory",
                ));
            }
        });
    }

    #[test]
    fn native_mutation_barriers_refuse_late_ancestor_acl_changes() {
        for changed in 0..4 {
            with_namespace(|_, namespace| {
                assert!(Kura::sync_bound_progress_mutation_directories(
                    &namespace,
                    "initial native custody",
                ));
                let path = &namespace.directories[changed].expected_path;
                let status = std::process::Command::new("icacls")
                    .arg(path)
                    .args(["/grant", "*S-1-1-0:(W)"])
                    .status()
                    .expect("apply actual native directory ACL mutation");
                assert!(status.success());
                assert!(!Kura::sync_bound_progress_mutation_directories(
                    &namespace,
                    "changed native custody",
                ));
                assert!(fs::rename(path, path.with_extension("moved")).is_err());
            });
        }
    }
}

#[derive(Debug, Encode, Decode, PartialEq, Eq, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::kura::tests::DummySidecar")]
struct DummySidecar {
    height: u64,
}
#[derive(Clone, Copy, Debug)]
enum ProgressSidecarBarrierFailure {
    Data,
    Index,
    ImmediateDirectory,
    AncestorDirectory(usize),
}
impl ProgressSidecarBarrierFailure {
    fn inject(self) {
        match self {
            Self::Data => fail_next_indexed_sidecar_data_sync_for_tests(),
            Self::Index => fail_next_indexed_sidecar_index_sync_for_tests(),
            Self::ImmediateDirectory => fail_next_indexed_sidecar_dir_sync_for_tests(),
            Self::AncestorDirectory(index) => {
                fail_progress_sidecar_ancestor_sync_at_for_tests(index);
            }
        }
    }
}
fn strict_progress_sidecar_failure_modes() -> [(&'static str, ProgressSidecarBarrierFailure); 6] {
    [
        ("data", ProgressSidecarBarrierFailure::Data),
        ("index", ProgressSidecarBarrierFailure::Index),
        (
            "immediate-directory",
            ProgressSidecarBarrierFailure::ImmediateDirectory,
        ),
        (
            "lane-segment-directory",
            ProgressSidecarBarrierFailure::AncestorDirectory(0),
        ),
        (
            "blocks-directory",
            ProgressSidecarBarrierFailure::AncestorDirectory(1),
        ),
        (
            "store-root-directory",
            ProgressSidecarBarrierFailure::AncestorDirectory(2),
        ),
    ]
}
fn strict_indexed_sidecar_failure_modes() -> [(&'static str, fn()); 3] {
    [
        ("data", fail_next_indexed_sidecar_data_sync_for_tests),
        ("index", fail_next_indexed_sidecar_index_sync_for_tests),
        ("directory", fail_next_indexed_sidecar_dir_sync_for_tests),
    ]
}
fn strict_sidecar_retry_reissues_barriers_for_exact_existing_payload() {
    for (label, inject_failure) in strict_indexed_sidecar_failure_modes() {
        let temp_dir = sidecar_test_directory();
        let mut sidecars = IndexedSidecarSession::default();
        let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
        let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
        let payload = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode dummy sidecar");
        inject_failure();
        assert!(
            !sidecars.append_indexed_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "indexed sidecar",
                FsyncMode::Always,
                None,
            ),
            "injected {label} barrier failure must reject the new strict write"
        );
        let readable = Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
            1,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "indexed sidecar",
        )
        .expect("failed barrier leaves an exact page-cache payload readable");
        assert_eq!(readable.height, 1);
        let first_data_len = fs::metadata(&data_path).expect("data metadata").len();
        inject_failure();
        assert!(
            !sidecars.append_indexed_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "indexed sidecar",
                FsyncMode::Always,
                None,
            ),
            "exact-existing retry must reissue and observe the {label} barrier failure"
        );
        assert!(
            sidecars.append_indexed_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "indexed sidecar",
                FsyncMode::Always,
                None,
            ),
            "retry must succeed once every strict barrier succeeds"
        );
        assert_eq!(
            fs::metadata(&data_path).expect("data metadata").len(),
            first_data_len,
            "exact retries must not append duplicate payload bytes"
        );
    }
}
fn initial_preindex_data_sync_failure_rolls_back_payload_before_retry() {
    for overwrite_placeholder in [false, true] {
        let temp_dir = sidecar_test_directory();
        let mut sidecars = IndexedSidecarSession::default();
        let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
        let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
        let payload =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode height-one dummy sidecar");
        let baseline_len = if overwrite_placeholder {
            let height_two = norito::to_bytes(&DummySidecar { height: 2 })
                .expect("encode height-two dummy sidecar");
            assert!(
                sidecars.append_indexed_sidecar(
                    &data_path,
                    &index_path,
                    2,
                    &height_two,
                    "initial-sync rollback sidecar",
                    FsyncMode::Always,
                    None,
                ),
                "prepare a height-one index placeholder"
            );
            fs::metadata(&data_path)
                .expect("baseline data metadata")
                .len()
        } else {
            0
        };
        fail_next_indexed_sidecar_initial_data_sync_for_tests();
        assert!(
            !sidecars.append_indexed_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "initial-sync rollback sidecar",
                FsyncMode::Always,
                None,
            ),
            "an initial pre-index data barrier failure must reject the write"
        );
        assert_eq!(
            fs::metadata(&data_path)
                .expect("rolled-back data metadata")
                .len(),
            baseline_len,
            "the unpublished payload must be truncated and synchronized before retry"
        );
        assert!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                1,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "initial-sync rollback sidecar",
            )
            .is_none(),
            "the failed pre-index write must not publish a readable height-one entry"
        );
        assert!(
            sidecars.append_indexed_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "initial-sync rollback sidecar",
                FsyncMode::Always,
                None,
            ),
            "retry must publish the payload exactly once"
        );
        assert_eq!(
            fs::metadata(&data_path)
                .expect("retried data metadata")
                .len(),
            baseline_len + u64::try_from(payload.len()).expect("payload length fits u64"),
            "retry must not retain or duplicate unpublished payload bytes"
        );
        assert_eq!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                1,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "initial-sync rollback sidecar",
            ),
            Some(DummySidecar { height: 1 })
        );
    }
}
fn unindexed_crash_suffix_is_repaired_before_retry_or_append() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first payload");
    let replacement =
        norito::to_bytes(&DummySidecar { height: 11 }).expect("encode replacement payload");
    let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second payload");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        1,
        &first,
        "crash-tail repair sidecar",
        FsyncMode::Always,
        None,
    ));
    let append_residue = |bytes: &[u8]| {
        let mut data = std::fs::OpenOptions::new()
            .append(true)
            .open(&data_path)
            .expect("open data for crash residue");
        data.write_all(bytes).expect("append crash residue");
        data.sync_data().expect("persist crash residue fixture");
    };
    append_residue(b"unpublished-exact-retry");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        1,
        &first,
        "crash-tail repair sidecar",
        FsyncMode::Always,
        None,
    ));
    assert_eq!(
        fs::metadata(&data_path).expect("repaired data").len(),
        u64::try_from(first.len()).expect("first length fits u64"),
        "an exact-existing retry must trim a crash suffix before returning"
    );
    append_residue(b"unpublished-replacement");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        1,
        &replacement,
        "crash-tail repair sidecar",
        FsyncMode::Always,
        None,
    ));
    let after_replacement =
        u64::try_from(first.len() + replacement.len()).expect("replacement length fits u64");
    assert_eq!(
        fs::metadata(&data_path).expect("replacement data").len(),
        after_replacement,
        "replacement retry must retain one old payload and one replacement only"
    );
    append_residue(b"unpublished-new-height");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        2,
        &second,
        "crash-tail repair sidecar",
        FsyncMode::Always,
        None,
    ));
    assert_eq!(
        fs::metadata(&data_path).expect("height-two data").len(),
        after_replacement + u64::try_from(second.len()).expect("second length fits u64"),
        "new-height retry must append exactly once after trimming crash residue"
    );
    assert_eq!(
        Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
            1,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "crash-tail repair sidecar",
        ),
        Some(DummySidecar { height: 11 })
    );
    assert_eq!(
        Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
            2,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "crash-tail repair sidecar",
        ),
        Some(DummySidecar { height: 2 })
    );
}
#[cfg(unix)]
fn progress_sidecar_mutation_rejects_symlinks_without_external_writes() {
    use std::os::unix::fs::symlink;
    for substitution in ["data", "index", "directory"] {
        let (_temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("init Kura");
        let root = kura.store_root();
        let sidecar_dir = root.join(format!("progress-{substitution}"));
        fs::create_dir_all(&sidecar_dir).expect("create progress namespace");
        let data_path = sidecar_dir.join("progress.data");
        let index_path = sidecar_dir.join("progress.index");
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind progress namespace before substitution");
        let external_dir = root.join(format!("external-{substitution}"));
        fs::create_dir_all(&external_dir).expect("create external target directory");
        let external_data = external_dir.join("progress.data");
        let external_index = external_dir.join("progress.index");
        let data_sentinel = b"external-data-sentinel";
        let index_sentinel = b"external-index-sentinel";
        fs::write(&external_data, data_sentinel).expect("write external data sentinel");
        fs::write(&external_index, index_sentinel).expect("write external index sentinel");
        match substitution {
            "data" => symlink(&external_data, &data_path).expect("substitute data symlink"),
            "index" => symlink(&external_index, &index_path).expect("substitute index symlink"),
            "directory" => {
                let displaced = root.join("displaced-progress");
                fs::rename(&sidecar_dir, &displaced).expect("displace bound directory");
                symlink(&external_dir, &sidecar_dir).expect("substitute namespace symlink");
            }
            _ => unreachable!("fixed substitution matrix"),
        }
        let payload = norito::to_bytes(&DummySidecar { height: 1 })
            .expect("encode progress mutation payload");
        assert!(
            !Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "symlink progress sidecar",
                None,
                &namespace,
            ),
            "{substitution} substitution must reject the progress write"
        );
        assert_eq!(
            fs::read(&external_data).expect("read external data sentinel"),
            data_sentinel,
            "{substitution} substitution must not mutate external data"
        );
        assert_eq!(
            fs::read(&external_index).expect("read external index sentinel"),
            index_sentinel,
            "{substitution} substitution must not mutate external index"
        );
    }
}
#[cfg(unix)]
fn bound_progress_directory_binding_allows_child_mutation_but_rejects_replacement() {
    use std::os::unix::fs::symlink;
    let (_temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("init Kura");
    let sidecar_dir = kura.store_root().join("progress-directory-binding");
    fs::create_dir_all(&sidecar_dir).expect("create progress namespace");
    let data_path = sidecar_dir.join("progress.data");
    let index_path = sidecar_dir.join("progress.index");
    let namespace = kura
        .open_bound_progress_namespace(&data_path, &index_path)
        .expect("bind progress namespace");
    let bound_metadata = namespace.directories[0].metadata.clone();
    fs::write(sidecar_dir.join("concurrent-child"), b"published")
        .expect("publish an unrelated child in the bound directory");
    let after_child = fs::symlink_metadata(&sidecar_dir).expect("stat mutated directory");
    assert!(
        Kura::sidecar_directory_binding_unchanged(&bound_metadata, &after_child),
        "a child publication must not change the bound directory object"
    );
    assert!(
        kura.bound_progress_namespace_unchanged(&namespace),
        "ordinary child publication must keep the descriptor-bound namespace valid"
    );
    let displaced = kura.store_root().join("displaced-progress-directory");
    fs::rename(&sidecar_dir, &displaced).expect("displace the bound directory");
    fs::create_dir(&sidecar_dir).expect("install a different directory at the bound path");
    let replacement = fs::symlink_metadata(&sidecar_dir).expect("stat replacement directory");
    assert!(
        !Kura::sidecar_directory_binding_unchanged(&bound_metadata, &replacement),
        "a replacement directory must have a different filesystem identity"
    );
    assert!(
        !kura.bound_progress_namespace_unchanged(&namespace),
        "an inode substitution must invalidate the descriptor-bound namespace"
    );
    fs::remove_dir(&sidecar_dir).expect("remove replacement directory");
    symlink(&displaced, &sidecar_dir).expect("install namespace symlink");
    assert!(
        !kura.bound_progress_namespace_unchanged(&namespace),
        "a symlink substitution must invalidate the descriptor-bound namespace"
    );
    assert!(
        Kura::open_bound_progress_directory(&kura.store_root(), &sidecar_dir).is_err(),
        "a new binding must reject a symlinked progress directory"
    );
}
#[cfg(unix)]
fn bound_progress_directory_chain_rejects_replaced_or_symlinked_ancestors() {
    use std::os::unix::fs::symlink;
    for component in ["root", "ancestor", "leaf"] {
        let temp = TempDir::new().expect("create namespace parent");
        let root = temp.path().join("store");
        let config = kura_config_for_path(&root, BLOCKS_IN_MEMORY);
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("init Kura");
        // Kura canonicalizes the configured path, including macOS /var aliases.
        let root = kura.store_root();
        let ancestor = root.join("ancestor");
        let leaf = ancestor.join("leaf");
        fs::create_dir_all(&leaf).expect("create nested namespace");
        let namespace = kura
            .open_bound_progress_namespace(
                &leaf.join("progress.data"),
                &leaf.join("progress.index"),
            )
            .expect("bind nested namespace");
        assert!(kura.bound_progress_namespace_unchanged(&namespace));
        let replaced = match component {
            "root" => &root,
            "ancestor" => &ancestor,
            "leaf" => &leaf,
            _ => unreachable!(),
        };
        let displaced = replaced.with_extension("displaced");
        fs::rename(replaced, &displaced).expect("displace bound directory");
        fs::create_dir(replaced).expect("replace bound directory");
        assert!(
            !kura.bound_progress_namespace_unchanged(&namespace),
            "replacement of {component} must invalidate the entire chain"
        );
        fs::remove_dir(replaced).expect("remove replacement");
        symlink(&displaced, replaced).expect("substitute symlink to the original directory");
        assert!(
            !kura.bound_progress_namespace_unchanged(&namespace),
            "symlink substitution of {component} must fail even when it resolves to the same inode"
        );
        fs::remove_file(replaced).expect("remove symlink");
        fs::rename(&displaced, replaced).expect("restore original directory");
        assert!(
            kura.bound_progress_namespace_unchanged(&namespace),
            "restoring the exact directory links must restore the binding"
        );
    }
}
#[cfg(unix)]
fn bound_progress_directory_chain_rejects_inconsistent_child_paths() {
    let (_temp, config) = kura_storage_fixture("create path-binding fixture", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("init Kura");
    let leaf = kura.store_root().join("ancestor").join("leaf");
    fs::create_dir_all(&leaf).expect("create nested namespace");
    for altered in ["expected_path", "canonical_path", "entry_name"] {
        let mut namespace = kura
            .open_bound_progress_namespace(
                &leaf.join("progress.data"),
                &leaf.join("progress.index"),
            )
            .expect("bind nested namespace");
        let child = &mut namespace.directories[0];
        match altered {
            "expected_path" => child.expected_path = kura.store_root().join("leaf"),
            "canonical_path" => child.canonical_path = child.canonical_path.with_extension("other"),
            "entry_name" => child.entry_name = Some("other".into()),
            _ => unreachable!(),
        }
        assert!(
            !kura.bound_progress_namespace_unchanged(&namespace),
            "an altered {altered} must not reuse the bound descriptor identity"
        );
    }
}
fn absent_progress_namespace_requires_every_directory_barrier() {
    for (label, failure) in strict_progress_sidecar_failure_modes().into_iter().skip(2) {
        let (_temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("init Kura");
        let sidecar_dir = kura
            .store_root()
            .join("blocks")
            .join("lane")
            .join(PIPELINE_DIR_NAME);
        fs::create_dir_all(&sidecar_dir).expect("create absent progress namespace");
        let data_path = sidecar_dir.join("absent.data");
        let index_path = sidecar_dir.join("absent.index");
        let pair = kura
            .open_bound_progress_pair(&data_path, &index_path)
            .expect("bind absent progress pair");
        let BoundProgressPair::Absent(namespace) = pair else {
            panic!("fresh progress pair must be absent");
        };
        failure.inject();
        assert!(
            !kura.sync_bound_progress_absence(&namespace, "absent progress test"),
            "absent namespace must fail closed at the {label} barrier"
        );
    }
    let (_temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("init Kura");
    let sidecar_dir = kura
        .store_root()
        .join("blocks")
        .join("lane")
        .join(PIPELINE_DIR_NAME);
    fs::create_dir_all(&sidecar_dir).expect("create absent progress namespace");
    let data_path = sidecar_dir.join("absent.data");
    let index_path = sidecar_dir.join("absent.index");
    let pair = kura
        .open_bound_progress_pair(&data_path, &index_path)
        .expect("bind absent progress pair");
    let BoundProgressPair::Absent(namespace) = pair else {
        panic!("fresh progress pair must be absent");
    };
    fs::write(&data_path, b"appeared after absence scan").expect("publish conflicting data");
    assert!(
        !kura.sync_bound_progress_absence(&namespace, "appeared progress test"),
        "a sidecar appearing after the absence scan must invalidate the witness"
    );
}
#[cfg(unix)]
fn progress_prepend_directory_failure_retries_without_corruption() {
    for (label, failure) in strict_progress_sidecar_failure_modes().into_iter().skip(2) {
        let (_temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
        let lane_config = RuntimeLaneConfig::default();
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(&config, &lane_config)
            .expect("init Kura");
        let sidecar_dir = kura
            .store_root()
            .join("blocks")
            .join("lane")
            .join(PIPELINE_DIR_NAME);
        fs::create_dir_all(&sidecar_dir).expect("create progress namespace");
        let data_path = sidecar_dir.join("prepend.data");
        let index_path = sidecar_dir.join("prepend.index");
        let height_two = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode height two");
        let height_one = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode height one");
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind initial progress namespace");
        assert!(
            Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                2,
                &height_two,
                "progress prepend test",
                None,
                &namespace,
            ),
            "prepare height two for the {label} failure"
        );
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("rebind progress namespace before prepend");
        failure.inject();
        assert!(
            !Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                1,
                &height_one,
                "progress prepend test",
                None,
                &namespace,
            ),
            "the {label} barrier failure must reject the prepend acknowledgement"
        );
        assert_eq!(
            fs::metadata(&data_path)
                .expect("failed prepend data metadata")
                .len(),
            u64::try_from(height_two.len() + height_one.len()).expect("fixture length fits u64"),
            "a post-publication {label} failure must not truncate indexed payload bytes"
        );
        drop(kura);
        let (reopened, _) = Kura::open_test_kura_with_configured_lane_config(&config, &lane_config)
            .expect("reopen Kura after failed prepend");
        assert!(reopened.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "progress prepend test"
        ));
        let namespace = reopened
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind reopened progress namespace");
        assert!(
            Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                1,
                &height_one,
                "progress prepend test",
                None,
                &namespace,
            ),
            "an exact retry after the {label} failure must reissue every barrier"
        );
        assert_eq!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                1,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "progress prepend test",
            ),
            Some(DummySidecar { height: 1 })
        );
        assert_eq!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                2,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "progress prepend test",
            ),
            Some(DummySidecar { height: 2 })
        );
        assert_eq!(
            fs::metadata(&data_path)
                .expect("retried prepend data metadata")
                .len(),
            u64::try_from(height_two.len() + height_one.len()).expect("fixture length fits u64"),
            "retry must preserve exactly one payload for each indexed height"
        );
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(clippy::too_many_lines)]
fn bound_progress_recovery_handles_crash_phases_without_path_escape() {
    use std::fs::{File, OpenOptions};
    use std::os::unix::fs::{MetadataExt as _, symlink};
    assert_eq!(
        BoundProgressRecoveryFailure::from_io(&std::io::Error::new(
            ErrorKind::WouldBlock,
            "transient recovery fixture",
        )),
        BoundProgressRecoveryFailure::RetryableIo,
    );
    assert_eq!(
        BoundProgressRecoveryFailure::from_io(&std::io::Error::new(
            ErrorKind::InvalidData,
            "structural recovery fixture",
        )),
        BoundProgressRecoveryFailure::InvalidData,
    );
    let fixture = || {
        let (temp_dir, config) = kura_storage_fixture("create temp dir", BLOCKS_IN_MEMORY);
        let (kura, _) = Kura::open_test_kura_with_configured_lane_config(
            &config,
            &RuntimeLaneConfig::default(),
        )
        .expect("init bound recovery Kura");
        let sidecar_dir = kura
            .store_root()
            .join("blocks")
            .join("lane")
            .join(PIPELINE_DIR_NAME);
        fs::create_dir_all(&sidecar_dir).expect("create bound recovery namespace");
        let data_path = sidecar_dir.join("bound-recovery.norito");
        let index_path = sidecar_dir.join("bound-recovery.index");
        (temp_dir, kura, data_path, index_path)
    };
    let persist =
        |kura: &Kura, data_path: &Path, index_path: &Path, height: u64, payload: &[u8]| {
            let namespace = kura
                .open_bound_progress_namespace(data_path, index_path)
                .expect("bind progress fixture namespace");
            assert!(Kura::append_indexed_progress_sidecar(
                data_path,
                index_path,
                height,
                payload,
                "bound recovery test",
                None,
                &namespace,
            ));
        };
    let read = |data_path: &Path, index_path: &Path, height: u64| {
        Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
            height,
            data_path,
            index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "bound recovery test",
        )
    };
    let append_intent = |kura: &Kura,
                         data_path: &Path,
                         index_path: &Path,
                         height: u64,
                         pair_was_present: bool,
                         old_data_len: u64,
                         old_index_len: u64,
                         index_write_offset: u64,
                         old_index_bytes: Vec<u8>,
                         new_index_bytes: Vec<u8>,
                         payload: &[u8]| {
        let namespace = kura
            .open_bound_progress_namespace(data_path, index_path)
            .expect("bind progress intent namespace");
        let new_index_bytes = if !pair_was_present
            && old_index_len == 0
            && new_index_bytes.len() == PIPELINE_INDEX_ENTRY_SIZE
        {
            let mut canonical = SidecarIndexLayout::base_header(height).to_vec();
            canonical.extend_from_slice(&new_index_bytes);
            canonical
        } else {
            new_index_bytes
        };
        BoundProgressAppendIntentV1 {
            version: BOUND_PROGRESS_APPEND_INTENT_VERSION,
            namespace_components: namespace
                .stable_relative_components(data_path, index_path)
                .expect("derive progress intent namespace"),
            data_file: data_path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .expect("UTF-8 data file name")
                .to_owned(),
            index_file: index_path
                .file_name()
                .and_then(std::ffi::OsStr::to_str)
                .expect("UTF-8 index file name")
                .to_owned(),
            height,
            pair_was_present,
            old_data_len,
            new_data_len: old_data_len + u64::try_from(payload.len()).expect("payload length"),
            payload_hash: BoundProgressAppendIntentV1::payload_digest(payload),
            old_index_len,
            new_index_len: if index_write_offset == old_index_len {
                old_index_len + u64::try_from(new_index_bytes.len()).expect("index window length")
            } else {
                old_index_len
            },
            index_write_offset,
            old_index_bytes,
            new_index_bytes,
            integrity_hash: Hash::prehashed([0; Hash::LENGTH]),
        }
        .seal()
    };
    let stage_intent = |index_path: &Path, intent: &BoundProgressAppendIntentV1| {
        fs::write(
            Kura::bound_progress_append_intent_path(index_path),
            norito::to_bytes(intent).expect("encode progress append intent"),
        )
        .expect("stage progress append intent");
    };
    // Exercise the production writer at every journal-specific file seam.
    // Each failed acknowledgement is recovered before one exact retry.
    let journal_faults: [(&str, fn()); 3] = [
        (
            "intent-file",
            fail_next_bound_progress_intent_file_sync_for_tests,
        ),
        (
            "payload-file",
            fail_next_bound_progress_append_data_sync_for_tests,
        ),
        (
            "index-file",
            fail_next_bound_progress_append_index_sync_for_tests,
        ),
    ];
    for (label, inject) in journal_faults {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let payload =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode journal fault payload");
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind journal fault namespace");
        inject();
        assert!(
            !Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "bound recovery journal fault test",
                None,
                &namespace,
            ),
            "the {label} barrier must reject the acknowledgement"
        );
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery journal fault test",
        ));
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("rebind recovered journal fault namespace");
        assert!(Kura::append_indexed_progress_sidecar(
            &data_path,
            &index_path,
            1,
            &payload,
            "bound recovery journal fault test",
            None,
            &namespace,
        ));
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
    }
    // Publication and cleanup each bind the immediate directory and every
    // ancestor through the Kura root. Fail every depth in both phases.
    for calls_before_failure in [0, 1] {
        let phase = if calls_before_failure == 0 {
            "publication"
        } else {
            "cleanup"
        };
        let (_probe, probe_kura, probe_data, probe_index) = fixture();
        let probe_namespace = probe_kura
            .open_bound_progress_namespace(&probe_data, &probe_index)
            .expect("bind intent directory probe");
        let directory_count = probe_namespace.directories.len();
        drop(probe_namespace);
        drop(probe_kura);
        for target_index in 0..directory_count {
            let (_temp_dir, kura, data_path, index_path) = fixture();
            let payload = norito::to_bytes(&DummySidecar { height: 1 })
                .expect("encode directory fault payload");
            let namespace = kura
                .open_bound_progress_namespace(&data_path, &index_path)
                .expect("bind directory fault namespace");
            fail_bound_progress_intent_directory_sync_for_tests(calls_before_failure, target_index);
            assert!(
                !Kura::append_indexed_progress_sidecar(
                    &data_path,
                    &index_path,
                    1,
                    &payload,
                    "bound recovery intent directory fault test",
                    None,
                    &namespace,
                ),
                "intent {phase} directory barrier {target_index} must fail"
            );
            assert!(kura.recover_bound_progress_sidecar_artifacts(
                &data_path,
                &index_path,
                "bound recovery intent directory fault test",
            ));
            let namespace = kura
                .open_bound_progress_namespace(&data_path, &index_path)
                .expect("rebind directory fault namespace");
            assert!(Kura::append_indexed_progress_sidecar(
                &data_path,
                &index_path,
                1,
                &payload,
                "bound recovery intent directory fault test",
                None,
                &namespace,
            ));
        }
    }
    // A build name is not authoritative: main mutation cannot start until
    // the atomic no-replace promotion publishes the final intent name.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let build_path = Kura::bound_progress_append_build_path(&index_path);
        fs::write(&build_path, b"partial unpublished intent").expect("stage intent build");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!build_path.exists());
        assert!(!data_path.exists() && !index_path.exists());
    }
    // A sealed intent that proposes a headerless initial index is not V1
    // authority and cannot create either main file.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let payload = norito::to_bytes(&DummySidecar { height: 1 }).unwrap();
        let headerless_entry = SidecarIndexEntry {
            offset: 0,
            len: u64::try_from(payload.len()).unwrap(),
        }
        .to_bytes()
        .to_vec();
        let mut intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            false,
            0,
            0,
            0,
            Vec::new(),
            headerless_entry.clone(),
            &payload,
        );
        intent.new_index_len = PIPELINE_INDEX_ENTRY_SIZE_U64;
        intent.new_index_bytes = headerless_entry;
        let intent = intent.seal();
        stage_intent(&index_path, &intent);
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery headerless intent test",
        ));
        assert!(!data_path.exists() && !index_path.exists());
        assert!(Kura::bound_progress_append_intent_path(&index_path).exists());
    }
    // A partial first-write payload/index under a valid intent rolls back
    // to true pair absence, after which the durable source can retry once.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let payload =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode partial first write");
        let entry = SidecarIndexEntry {
            offset: 0,
            len: u64::try_from(payload.len()).expect("payload length"),
        }
        .to_bytes()
        .to_vec();
        let intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            false,
            0,
            0,
            0,
            Vec::new(),
            entry.clone(),
            &payload,
        );
        stage_intent(&index_path, &intent);
        fs::write(&data_path, &payload[..payload.len() - 1]).expect("stage partial data");
        fs::write(&index_path, &intent.new_index_bytes[..8]).expect("stage torn V1 header");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!data_path.exists() && !index_path.exists());
        assert!(!Kura::bound_progress_append_intent_path(&index_path).exists());
        persist(&kura, &data_path, &index_path, 1, &payload);
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
    }
    // Once the exact payload suffix is complete, recovery rolls a torn
    // index forward from the bounded postimage and clears the marker.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let payload =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode complete first write");
        let entry = SidecarIndexEntry {
            offset: 0,
            len: u64::try_from(payload.len()).expect("payload length"),
        }
        .to_bytes()
        .to_vec();
        let intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            false,
            0,
            0,
            0,
            Vec::new(),
            entry.clone(),
            &payload,
        );
        stage_intent(&index_path, &intent);
        fs::write(&data_path, &payload).expect("stage complete data");
        fs::write(&index_path, &intent.new_index_bytes[..8]).expect("stage torn V1 header");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
        assert!(!Kura::bound_progress_append_intent_path(&index_path).exists());
    }
    // A full-length suffix with the wrong digest is not a committed
    // postimage. Recovery restores the exact old pair and a later retry
    // appends the intended payload once.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let first =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode wrong-hash predecessor");
        let intended =
            norito::to_bytes(&DummySidecar { height: 2 }).expect("encode intended suffix");
        let wrong =
            norito::to_bytes(&DummySidecar { height: 3 }).expect("encode wrong-hash suffix");
        assert_eq!(intended.len(), wrong.len());
        persist(&kura, &data_path, &index_path, 1, &first);
        let old_data_len = fs::metadata(&data_path).expect("old data metadata").len();
        let old_index_len = fs::metadata(&index_path).expect("old index metadata").len();
        let new_entry = SidecarIndexEntry {
            offset: old_data_len,
            len: u64::try_from(intended.len()).expect("intended suffix length"),
        }
        .to_bytes()
        .to_vec();
        let intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            2,
            true,
            old_data_len,
            old_index_len,
            old_index_len,
            Vec::new(),
            new_entry,
            &intended,
        );
        stage_intent(&index_path, &intent);
        OpenOptions::new()
            .append(true)
            .open(&data_path)
            .expect("open data for wrong-hash suffix")
            .write_all(&wrong)
            .expect("stage wrong-hash suffix");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery wrong-hash test",
        ));
        assert_eq!(
            fs::metadata(&data_path).expect("rolled-back data").len(),
            old_data_len
        );
        assert_eq!(
            fs::metadata(&index_path).expect("rolled-back index").len(),
            old_index_len
        );
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
        assert_eq!(read(&data_path, &index_path, 2), None);
        assert!(!Kura::bound_progress_append_intent_path(&index_path).exists());
        persist(&kura, &data_path, &index_path, 2, &intended);
        assert_eq!(
            read(&data_path, &index_path, 2),
            Some(DummySidecar { height: 2 })
        );
        assert_eq!(
            fs::metadata(&data_path).expect("retried data").len(),
            old_data_len + u64::try_from(intended.len()).expect("intended suffix length")
        );
    }
    // A complete payload followed by a crash before an existing entry is
    // replaced is rolled forward without disturbing unrelated data bytes.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let original =
            norito::to_bytes(&DummySidecar { height: 1 }).expect("encode original payload");
        let replacement =
            norito::to_bytes(&DummySidecar { height: 9 }).expect("encode replacement payload");
        let unrelated =
            norito::to_bytes(&DummySidecar { height: 2 }).expect("encode unrelated payload");
        persist(&kura, &data_path, &index_path, 1, &original);
        persist(&kura, &data_path, &index_path, 2, &unrelated);
        let old_data_len = fs::metadata(&data_path).expect("old data metadata").len();
        let old_index_len = fs::metadata(&index_path).expect("old index metadata").len();
        let old_index = fs::read(&index_path).expect("old index bytes");
        let new_entry = SidecarIndexEntry {
            offset: old_data_len,
            len: u64::try_from(replacement.len()).expect("replacement length"),
        }
        .to_bytes()
        .to_vec();
        let intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            true,
            old_data_len,
            old_index_len,
            INDEXED_SIDECAR_BASE_HEADER_SIZE_U64,
            old_index[INDEXED_SIDECAR_BASE_HEADER_SIZE
                ..INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE]
                .to_vec(),
            new_entry,
            &replacement,
        );
        stage_intent(&index_path, &intent);
        OpenOptions::new()
            .append(true)
            .open(&data_path)
            .expect("open data for replacement suffix")
            .write_all(&replacement)
            .expect("stage replacement suffix");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 9 })
        );
        assert_eq!(
            read(&data_path, &index_path, 2),
            Some(DummySidecar { height: 2 })
        );
        assert_eq!(
            &fs::read(&index_path).expect("recovered index")[INDEXED_SIDECAR_BASE_HEADER_SIZE
                + PIPELINE_INDEX_ENTRY_SIZE
                ..INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE * 2],
            &old_index[INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE
                ..INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE * 2],
            "replacement recovery must preserve the later unrelated entry byte-for-byte"
        );
        assert_eq!(
            fs::metadata(&data_path)
                .expect("recovered data metadata")
                .len(),
            old_data_len + u64::try_from(replacement.len()).expect("replacement length")
        );
    }
    // Headerless and partial pre-release bytes are not a recovery protocol.
    // They remain untouched so an operator cannot mistake them for V1 state.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        fs::write(&index_path, []).expect("stage empty orphan index");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery headerless bootstrap test",
        ));
        assert!(index_path.exists());
        fs::remove_file(&index_path).expect("clear empty orphan index");
        let based_payload =
            norito::to_bytes(&DummySidecar { height: 2 }).expect("encode partial-header payload");
        let based_header = SidecarIndexLayout::base_header(2);
        fs::write(&data_path, &based_payload).expect("stage partial-header data");
        fs::write(&index_path, &based_header[..24]).expect("stage incomplete based-index header");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery partial base-header test",
        ));
        assert_eq!(fs::read(&data_path).unwrap(), based_payload);
        assert_eq!(fs::read(&index_path).unwrap(), based_header[..24]);
        fs::remove_file(&data_path).expect("clear partial-header data");
        fs::remove_file(&index_path).expect("clear partial-header index");
        let malformed_data = b"must not be truncated";
        let mut malformed_header = SidecarIndexLayout::base_header(2);
        malformed_header[8..16].copy_from_slice(&0_u64.to_le_bytes());
        fs::write(&data_path, malformed_data).expect("stage malformed-header data");
        fs::write(&index_path, malformed_header).expect("stage malformed full header");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery malformed full base-header test",
        ));
        assert_eq!(
            fs::read(&data_path).expect("malformed-header data retained"),
            malformed_data
        );
        assert_eq!(
            fs::read(&index_path).expect("malformed header retained"),
            malformed_header
        );
        fs::remove_file(&data_path).expect("clear malformed-header data fixture");
        fs::remove_file(&index_path).expect("clear malformed-header index fixture");
        let payload = norito::to_bytes(&DummySidecar { height: 1 })
            .expect("encode headerless partial append");
        let entry = SidecarIndexEntry {
            offset: 0,
            len: u64::try_from(payload.len()).expect("payload length"),
        }
        .to_bytes();
        fs::write(&data_path, &payload).expect("stage headerless full data");
        fs::write(&index_path, &entry[..8]).expect("stage headerless partial index");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery headerless append test",
        ));
        assert_eq!(fs::read(&data_path).unwrap(), payload);
        assert_eq!(fs::read(&index_path).unwrap(), entry[..8]);
    }
    // A lone data temp precedes the index commit marker and is discarded.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let temp_data_path = data_path.with_extension("norito.tmp");
        fs::write(&temp_data_path, b"uncommitted rewrite data").expect("stage data temp");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_data_path.exists());
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
    }
    // When both pre-publication temps are incomplete, cleanup removes the
    // index commit marker first and preserves the authoritative main pair.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let temp_data_path = data_path.with_extension("norito.tmp");
        let temp_index_path = index_path.with_extension("index.tmp");
        fs::write(&temp_data_path, b"incomplete rewrite data").expect("stage data temp");
        fs::write(&temp_index_path, [0_u8; 3]).expect("stage incomplete index temp");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_data_path.exists());
        assert!(!temp_index_path.exists());
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
    }
    // A complete rewrite pair is published data-first and remains exact.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let replacement =
            norito::to_bytes(&DummySidecar { height: 7 }).expect("encode replacement");
        let temp_data_path = data_path.with_extension("norito.tmp");
        let temp_index_path = index_path.with_extension("index.tmp");
        fs::write(&temp_data_path, &replacement).expect("stage complete data temp");
        let mut replacement_index = SidecarIndexLayout::base_header(1).to_vec();
        replacement_index.extend_from_slice(
            &SidecarIndexEntry {
                offset: 0,
                len: u64::try_from(replacement.len()).expect("replacement length"),
            }
            .to_bytes(),
        );
        fs::write(&temp_index_path, replacement_index).expect("stage complete index temp");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_data_path.exists());
        assert!(!temp_index_path.exists());
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 7 })
        );
    }
    // An index-only recovery marker represents data that already reached
    // its main name. It is validated against that exact payload and promoted.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let replacement =
            norito::to_bytes(&DummySidecar { height: 8 }).expect("encode replacement");
        assert_eq!(main.len(), replacement.len());
        fs::write(&data_path, &replacement).expect("model promoted rewrite data");
        let temp_index_path = index_path.with_extension("index.tmp");
        let mut replacement_index = SidecarIndexLayout::base_header(1).to_vec();
        replacement_index.extend_from_slice(
            &SidecarIndexEntry {
                offset: 0,
                len: u64::try_from(replacement.len()).expect("replacement length"),
            }
            .to_bytes(),
        );
        fs::write(&temp_index_path, replacement_index).expect("stage index-only recovery marker");
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_index_path.exists());
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 8 })
        );
    }
    let stage_prepend = |complete_payload: bool| {
        let (temp_dir, kura, data_path, index_path) = fixture();
        let height_two = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode height two");
        let height_one = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode height one");
        persist(&kura, &data_path, &index_path, 2, &height_two);
        let original_len = fs::metadata(&data_path).expect("main data metadata").len();
        let mut source_index = File::open(&index_path).expect("open main index");
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .unwrap();
        let intent = BoundProgressAppendIntentV1::for_prepend(
            &namespace,
            &data_path,
            &index_path,
            1,
            original_len,
            &height_one,
            &mut source_index,
        )
        .unwrap();
        let temp_index_path = Kura::bound_progress_append_intent_path(&index_path);
        stage_intent(&index_path, &intent);
        let suffix_len = if complete_payload {
            height_one.len()
        } else {
            height_one.len().saturating_sub(1)
        };
        OpenOptions::new()
            .append(true)
            .open(&data_path)
            .expect("open main data for prepend suffix")
            .write_all(&height_one[..suffix_len])
            .expect("stage prepend payload suffix");
        let mut torn = fs::read(&index_path).unwrap();
        torn[..8].fill(0x5a);
        fs::write(&index_path, torn).unwrap();
        (
            temp_dir,
            kura,
            data_path,
            index_path,
            temp_index_path,
            original_len,
        )
    };
    // A complete prepend suffix is recovered by publishing its exact index.
    {
        let (_temp_dir, kura, data_path, index_path, temp_index_path, _) = stage_prepend(true);
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_index_path.exists());
        assert_eq!(
            read(&data_path, &index_path, 1),
            Some(DummySidecar { height: 1 })
        );
        assert_eq!(
            read(&data_path, &index_path, 2),
            Some(DummySidecar { height: 2 })
        );
    }
    // A partial prepend suffix was never published. Recovery keeps the
    // main index authoritative and truncates the incomplete payload.
    {
        let (_temp_dir, kura, data_path, index_path, temp_index_path, original_len) =
            stage_prepend(false);
        assert!(kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery test",
        ));
        assert!(!temp_index_path.exists());
        assert_eq!(
            fs::metadata(&data_path)
                .expect("rolled-back data metadata")
                .len(),
            original_len
        );
        assert_eq!(read(&data_path, &index_path, 1), None);
        assert_eq!(
            read(&data_path, &index_path, 2),
            Some(DummySidecar { height: 2 })
        );
    }
    // Absence is only meaningful in the directory hierarchy that was
    // bound. Replacing that hierarchy after binding must not turn a
    // missing recovery artifact into a successful absence observation.
    {
        let (temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind progress namespace before replacement");
        let sidecar_dir = data_path.parent().expect("sidecar parent").to_path_buf();
        let displaced_dir = temp_dir.path().join("displaced-lane-artifacts");
        fs::rename(&sidecar_dir, &displaced_dir).expect("displace bound namespace");
        fs::create_dir(&sidecar_dir).expect("install replacement namespace");
        let missing_temp = data_path.with_extension("norito.tmp");
        assert!(
            kura.open_optional_bound_progress_file(&namespace, &missing_temp)
                .is_err(),
            "a missing artifact in a replacement namespace must fail closed"
        );
        assert_eq!(
            fs::read(displaced_dir.join(data_path.file_name().expect("data file name")))
                .expect("displaced main data retained"),
            main
        );
        assert!(
            !data_path.exists() && !index_path.exists(),
            "the replacement namespace must remain untouched"
        );
    }
    // Unlike a build, a malformed published intent is an ambiguous
    // durable mutation authority and must fail closed without touching the
    // otherwise valid main pair.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let intent_path = Kura::bound_progress_append_intent_path(&index_path);
        fs::write(&intent_path, b"malformed published intent").expect("stage malformed intent");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery malformed intent test",
        ));
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
        assert!(
            intent_path.exists(),
            "malformed authority must remain for diagnosis"
        );
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind malformed-intent namespace");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &namespace,
                &data_path,
                &index_path,
                "bound recovery malformed intent classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
    }
    // The pre-release V1 record had the same positional fields except for
    // the relative namespace identity. Even when that old layout is
    // canonically encoded and sealed under the intent digest domain, it is
    // not first-release authority: rejection precedes both rollback and
    // roll-forward mutation and retains the marker for diagnosis.
    {
        #[derive(norito::NoritoSchema)]
        #[norito_schema(
            name = "iroha_core::kura::tests::bound_progress_recovery_handles_crash_phases_without_path_escape::PreNamespaceBoundProgressAppendIntentV1"
        )]
        #[derive(Encode)]
        struct PreNamespaceBoundProgressAppendIntentV1 {
            version: u16,
            data_file: String,
            index_file: String,
            height: u64,
            pair_was_present: bool,
            old_data_len: u64,
            new_data_len: u64,
            payload_hash: Hash,
            old_index_len: u64,
            new_index_len: u64,
            index_write_offset: u64,
            old_index_bytes: Vec<u8>,
            new_index_bytes: Vec<u8>,
            integrity_hash: Hash,
        }
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first");
        let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second");
        persist(&kura, &data_path, &index_path, 1, &first);
        let old_data_len = fs::metadata(&data_path)
            .expect("pre-namespace data metadata")
            .len();
        let old_index_len = fs::metadata(&index_path)
            .expect("pre-namespace index metadata")
            .len();
        let current = append_intent(
            &kura,
            &data_path,
            &index_path,
            2,
            true,
            old_data_len,
            old_index_len,
            old_index_len,
            Vec::new(),
            SidecarIndexEntry {
                offset: old_data_len,
                len: u64::try_from(second.len()).expect("second payload length"),
            }
            .to_bytes()
            .to_vec(),
            &second,
        );
        let mut pre_release = PreNamespaceBoundProgressAppendIntentV1 {
            version: current.version,
            data_file: current.data_file.clone(),
            index_file: current.index_file.clone(),
            height: current.height,
            pair_was_present: current.pair_was_present,
            old_data_len: current.old_data_len,
            new_data_len: current.new_data_len,
            payload_hash: current.payload_hash,
            old_index_len: current.old_index_len,
            new_index_len: current.new_index_len,
            index_write_offset: current.index_write_offset,
            old_index_bytes: current.old_index_bytes.clone(),
            new_index_bytes: current.new_index_bytes.clone(),
            integrity_hash: Hash::prehashed([0; Hash::LENGTH]),
        };
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind current progress intent namespace");
        current
            .validate_for(&namespace, &data_path, &index_path)
            .expect("current progress intent validates its namespace and integrity");
        crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1(
            &current,
            "iroha_core::kura::BoundProgressAppendIntentV1",
        );
        let encode_with_current_schema = |intent: &PreNamespaceBoundProgressAppendIntentV1| {
            frame_kura_test_payload(&current, intent)
        };
        // Seal the unsupported payload under the actual current owner so the
        // regression reaches positional decoding and integrity validation.
        let pre_release_preimage = encode_with_current_schema(&pre_release);
        pre_release.integrity_hash = Hash::new_from_chunks(&[
            BOUND_PROGRESS_APPEND_INTENT_DIGEST_DOMAIN,
            &pre_release_preimage,
        ]);
        let pre_release_bytes = encode_with_current_schema(&pre_release);
        assert_kura_test_payload_rejected::<BoundProgressAppendIntentV1>(&pre_release_bytes);
        let intent_path = Kura::bound_progress_append_intent_path(&index_path);
        fs::write(&intent_path, pre_release_bytes).expect("stage pre-namespace intent");
        OpenOptions::new()
            .append(true)
            .open(&data_path)
            .expect("open data for pre-namespace suffix")
            .write_all(&second)
            .expect("stage exact pre-namespace suffix");
        let data_before = fs::read(&data_path).expect("staged pre-namespace data");
        let index_before = fs::read(&index_path).expect("pre-namespace index bytes");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery pre-namespace intent test",
        ));
        assert_eq!(
            fs::read(&data_path).expect("pre-namespace data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("pre-namespace index retained"),
            index_before
        );
        assert!(
            intent_path.exists(),
            "rejected pre-namespace authority must remain for diagnosis"
        );
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind pre-namespace intent namespace");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &namespace,
                &data_path,
                &index_path,
                "bound recovery pre-namespace intent classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
    }
    // A canonical Norito record is still invalid authority when its index
    // postimage does not encode the journaled payload at the target
    // height. Classification must be terminal and recovery must not first
    // corrupt the valid preimage.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        let replacement =
            norito::to_bytes(&DummySidecar { height: 9 }).expect("encode replacement");
        persist(&kura, &data_path, &index_path, 1, &main);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            true,
            u64::try_from(data_before.len()).expect("main data length"),
            u64::try_from(index_before.len()).expect("main index length"),
            INDEXED_SIDECAR_BASE_HEADER_SIZE_U64,
            index_before[INDEXED_SIDECAR_BASE_HEADER_SIZE
                ..INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE]
                .to_vec(),
            SidecarIndexEntry {
                offset: u64::try_from(data_before.len())
                    .expect("main data length")
                    .checked_add(1)
                    .expect("wrong offset fixture"),
                len: u64::try_from(replacement.len()).expect("replacement length"),
            }
            .to_bytes()
            .to_vec(),
            &replacement,
        );
        stage_intent(&index_path, &intent);
        let intent_path = Kura::bound_progress_append_intent_path(&index_path);
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery semantic intent test",
        ));
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
        assert!(intent_path.exists(), "invalid authority must remain");
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind semantic-intent namespace");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &namespace,
                &data_path,
                &index_path,
                "bound recovery semantic intent classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
    }
    // Canonical encoding alone cannot make a corrupted undo window safe.
    // The record hash is verified before rollback is allowed to rewrite
    // an existing index entry.
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first");
        let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second");
        let replacement =
            norito::to_bytes(&DummySidecar { height: 9 }).expect("encode replacement");
        persist(&kura, &data_path, &index_path, 1, &first);
        persist(&kura, &data_path, &index_path, 2, &second);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let mut intent = append_intent(
            &kura,
            &data_path,
            &index_path,
            1,
            true,
            u64::try_from(data_before.len()).expect("main data length"),
            u64::try_from(index_before.len()).expect("main index length"),
            INDEXED_SIDECAR_BASE_HEADER_SIZE_U64,
            index_before[INDEXED_SIDECAR_BASE_HEADER_SIZE
                ..INDEXED_SIDECAR_BASE_HEADER_SIZE + PIPELINE_INDEX_ENTRY_SIZE]
                .to_vec(),
            SidecarIndexEntry {
                offset: u64::try_from(data_before.len()).expect("main data length"),
                len: u64::try_from(replacement.len()).expect("replacement length"),
            }
            .to_bytes()
            .to_vec(),
            &replacement,
        );
        intent.old_index_bytes.fill(0);
        stage_intent(&index_path, &intent);
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery corrupted undo test",
        ));
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
        let namespace = kura
            .open_bound_progress_namespace(&data_path, &index_path)
            .expect("bind corrupted-undo namespace");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &namespace,
                &data_path,
                &index_path,
                "bound recovery corrupted undo classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
    }
    // An intact, correctly sealed intent cannot be transplanted between
    // sibling lane directories even when the main pairs have identical
    // basenames, lengths, layouts, contents, and an exact roll-forward
    // payload suffix.
    {
        let (_temp_dir, kura, _data_path, _index_path) = fixture();
        let lane_root = kura.store_root().join("blocks").join("lane");
        let source_dir = lane_root.join("lane_001").join(PIPELINE_DIR_NAME);
        let target_dir = lane_root.join("lane_001_copy").join(PIPELINE_DIR_NAME);
        fs::create_dir_all(&source_dir).expect("create source lane directory");
        fs::create_dir_all(&target_dir).expect("create target lane directory");
        let source_data = source_dir.join("matching-progress.norito");
        let source_index = source_dir.join("matching-progress.index");
        let target_data = target_dir.join("matching-progress.norito");
        let target_index = target_dir.join("matching-progress.index");
        let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first");
        let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second");
        persist(&kura, &source_data, &source_index, 1, &first);
        persist(&kura, &target_data, &target_index, 1, &first);
        let source_namespace = kura
            .open_bound_progress_namespace(&source_data, &source_index)
            .expect("bind source lane namespace");
        let target_namespace = kura
            .open_bound_progress_namespace(&target_data, &target_index)
            .expect("bind target lane namespace");
        let source_identity = source_namespace
            .stable_relative_components(&source_data, &source_index)
            .expect("source relative identity");
        let target_identity = target_namespace
            .stable_relative_components(&target_data, &target_index)
            .expect("target relative identity");
        assert_ne!(
            source_identity, target_identity,
            "sibling-prefix lane directories must have distinct identities"
        );
        let old_data_len = fs::metadata(&source_data)
            .expect("source data metadata")
            .len();
        let old_index_len = fs::metadata(&source_index)
            .expect("source index metadata")
            .len();
        assert_eq!(
            fs::metadata(&target_data)
                .expect("target data metadata")
                .len(),
            old_data_len
        );
        assert_eq!(
            fs::metadata(&target_index)
                .expect("target index metadata")
                .len(),
            old_index_len
        );
        let intent = append_intent(
            &kura,
            &source_data,
            &source_index,
            2,
            true,
            old_data_len,
            old_index_len,
            old_index_len,
            Vec::new(),
            SidecarIndexEntry {
                offset: old_data_len,
                len: u64::try_from(second.len()).expect("second payload length"),
            }
            .to_bytes()
            .to_vec(),
            &second,
        );
        assert_eq!(
            intent.validate_for(&source_namespace, &source_data, &source_index),
            Ok(()),
            "the source intent must be canonical and valid in its bound namespace"
        );
        assert_eq!(
            intent.validate_for(&target_namespace, &target_data, &target_index),
            Err("bound progress append intent names the wrong relative namespace"),
            "the intact source intent must fail only at the target namespace binding"
        );
        let mut tampered = intent.clone();
        tampered.namespace_components = target_identity.clone();
        assert_eq!(
            tampered.validate_for(&target_namespace, &target_data, &target_index),
            Err("bound progress append intent integrity hash is invalid"),
            "the integrity digest must cover the relative namespace identity"
        );
        for wrong_identity in [
            Vec::new(),
            vec![".".to_owned()],
            vec!["..".to_owned()],
            vec!["/absolute".to_owned()],
            vec!["lane_001/lane-artifacts".to_owned()],
            source_identity.clone(),
        ] {
            let mut forged = intent.clone();
            forged.namespace_components = wrong_identity;
            let forged = forged.seal();
            assert_eq!(
                forged.validate_for(&target_namespace, &target_data, &target_index),
                Err("bound progress append intent names the wrong relative namespace"),
                "a resealed non-matching structured identity must still be rejected"
            );
        }
        stage_intent(&target_index, &intent);
        OpenOptions::new()
            .append(true)
            .open(&target_data)
            .expect("open target data for transplanted suffix")
            .write_all(&second)
            .expect("stage exact transplanted suffix");
        let staged_data = fs::read(&target_data).expect("staged target data");
        let index_before = fs::read(&target_index).expect("target index before recovery");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &target_data,
            &target_index,
            "bound recovery cross-namespace transplant test",
        ));
        assert_eq!(
            fs::read(&target_data).expect("transplant target data retained"),
            staged_data,
            "rejection must precede rollback or roll-forward data mutation"
        );
        assert_eq!(
            fs::read(&target_index).expect("transplant target index retained"),
            index_before,
            "rejection must precede index mutation"
        );
        assert_eq!(read(&target_data, &target_index, 2), None);
        let intent_path = Kura::bound_progress_append_intent_path(&target_index);
        assert!(intent_path.exists(), "transplanted authority must remain");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &target_namespace,
                &target_data,
                &target_index,
                "bound recovery cross-namespace transplant classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
    }
    // Active and retired geometry namespaces are equally non-
    // interchangeable. This covers a deeper archive path rather than
    // relying only on sibling-name separation.
    {
        let (_temp_dir, kura, _data_path, _index_path) = fixture();
        let active_dir = kura
            .store_root()
            .join("blocks")
            .join("lane")
            .join("lane_0000000001")
            .join(PIPELINE_DIR_NAME);
        let archive_dir = kura
            .store_root()
            .join("retired")
            .join("lane_geometry")
            .join("transition_fixture")
            .join("lane_0000000001")
            .join(PIPELINE_DIR_NAME);
        fs::create_dir_all(&active_dir).expect("create active lane directory");
        fs::create_dir_all(&archive_dir).expect("create retired lane archive directory");
        let active_data = active_dir.join("matching-progress.norito");
        let active_index = active_dir.join("matching-progress.index");
        let archive_data = archive_dir.join("matching-progress.norito");
        let archive_index = archive_dir.join("matching-progress.index");
        let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first");
        let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second");
        persist(&kura, &active_data, &active_index, 1, &first);
        persist(&kura, &archive_data, &archive_index, 1, &first);
        let old_data_len = fs::metadata(&active_data)
            .expect("active data metadata")
            .len();
        let old_index_len = fs::metadata(&active_index)
            .expect("active index metadata")
            .len();
        let intent = append_intent(
            &kura,
            &active_data,
            &active_index,
            2,
            true,
            old_data_len,
            old_index_len,
            old_index_len,
            Vec::new(),
            SidecarIndexEntry {
                offset: old_data_len,
                len: u64::try_from(second.len()).expect("second payload length"),
            }
            .to_bytes()
            .to_vec(),
            &second,
        );
        stage_intent(&archive_index, &intent);
        OpenOptions::new()
            .append(true)
            .open(&archive_data)
            .expect("open archive data for transplanted suffix")
            .write_all(&second)
            .expect("stage exact archive suffix");
        let data_before = fs::read(&archive_data).expect("staged archive data");
        let index_before = fs::read(&archive_index).expect("archive index before recovery");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &archive_data,
            &archive_index,
            "bound recovery active/archive transplant test",
        ));
        assert_eq!(
            fs::read(&archive_data).expect("archive data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&archive_index).expect("archive index retained"),
            index_before
        );
        assert_eq!(read(&archive_data, &archive_index, 2), None);
        let archive_namespace = kura
            .open_bound_progress_namespace(&archive_data, &archive_index)
            .expect("bind archive transplant namespace");
        assert_eq!(
            kura.recover_bound_progress_sidecar_artifacts_in_namespace_classified(
                &archive_namespace,
                &archive_data,
                &archive_index,
                "bound recovery active/archive transplant classification test",
            ),
            Err(BoundProgressRecoveryFailure::InvalidData)
        );
        assert!(
            Kura::bound_progress_append_intent_path(&archive_index).exists(),
            "rejected archive authority must remain for diagnosis"
        );
    }
    // The identity deliberately excludes the absolute Kura root. Stop the
    // owner, rename the actual root directory (including the intent and
    // main pair), and reopen it at the new location: the same directory
    // object must retain its relative authority. This relative identity
    // assumes the Kura directory is trusted; without a persisted store ID,
    // an independently copied root with the same relative tree is
    // intentionally indistinguishable from this relocation.
    {
        let relocation_parent = TempDir::new().expect("create relocation parent");
        let relocation_parent_path =
            fs::canonicalize(relocation_parent.path()).expect("canonicalize relocation parent");
        let source_root_path = relocation_parent_path.join("source-kura");
        let relocated_root_path = relocation_parent_path.join("relocated-kura");
        let source_config = kura_config_for_path(&source_root_path, BLOCKS_IN_MEMORY);
        let lane_config = RuntimeLaneConfig::default();
        let (source_kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&source_config, &lane_config)
                .expect("create source Kura for root relocation");
        let source_root = source_kura.store_root();
        let relative_sidecar_dir = PathBuf::from("blocks").join("lane").join(PIPELINE_DIR_NAME);
        let source_sidecar_dir = source_root.join(&relative_sidecar_dir);
        fs::create_dir_all(&source_sidecar_dir).expect("create relocated sidecar directory");
        let source_data = source_sidecar_dir.join("relocated-progress.norito");
        let source_index = source_sidecar_dir.join("relocated-progress.index");
        let first = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first");
        let second = norito::to_bytes(&DummySidecar { height: 2 }).expect("encode second");
        persist(&source_kura, &source_data, &source_index, 1, &first);
        let source_namespace = source_kura
            .open_bound_progress_namespace(&source_data, &source_index)
            .expect("bind source relocated namespace");
        let source_identity = source_namespace
            .stable_relative_components(&source_data, &source_index)
            .expect("source relocated identity");
        let old_data_len = fs::metadata(&source_data)
            .expect("source data metadata")
            .len();
        let old_index_len = fs::metadata(&source_index)
            .expect("source index metadata")
            .len();
        let intent = append_intent(
            &source_kura,
            &source_data,
            &source_index,
            2,
            true,
            old_data_len,
            old_index_len,
            old_index_len,
            Vec::new(),
            SidecarIndexEntry {
                offset: old_data_len,
                len: u64::try_from(second.len()).expect("second payload length"),
            }
            .to_bytes()
            .to_vec(),
            &second,
        );
        stage_intent(&source_index, &intent);
        OpenOptions::new()
            .append(true)
            .open(&source_data)
            .expect("open pre-relocation data")
            .write_all(&second)
            .expect("stage pre-relocation suffix");
        let source_root_metadata = fs::metadata(&source_root).expect("source root metadata");
        drop(source_namespace);
        drop(source_kura);
        fs::rename(&source_root, &relocated_root_path).expect("relocate whole Kura root");
        assert!(!source_root.exists(), "the old root path must be absent");
        let relocated_root_metadata =
            fs::metadata(&relocated_root_path).expect("relocated root metadata");
        assert_eq!(
            (source_root_metadata.dev(), source_root_metadata.ino(),),
            (relocated_root_metadata.dev(), relocated_root_metadata.ino(),),
            "root relocation must preserve the directory object"
        );
        let relocated_config = kura_config_for_path(&relocated_root_path, BLOCKS_IN_MEMORY);
        let (relocated_kura, _) =
            Kura::open_test_kura_with_configured_lane_config(&relocated_config, &lane_config)
                .expect("reopen relocated Kura root");
        let relocated_root = relocated_kura.store_root();
        let relocated_sidecar_dir = relocated_root.join(&relative_sidecar_dir);
        let relocated_data = relocated_sidecar_dir.join("relocated-progress.norito");
        let relocated_index = relocated_sidecar_dir.join("relocated-progress.index");
        assert!(
            Kura::bound_progress_append_intent_path(&relocated_index).is_file(),
            "the published intent must move with the Kura root"
        );
        let relocated_namespace = relocated_kura
            .open_bound_progress_namespace(&relocated_data, &relocated_index)
            .expect("bind relocated namespace");
        assert_eq!(
            relocated_namespace
                .stable_relative_components(&relocated_data, &relocated_index)
                .expect("relocated identity"),
            source_identity
        );
        assert!(
            relocated_kura.recover_bound_progress_sidecar_artifacts_in_namespace(
                &relocated_namespace,
                &relocated_data,
                &relocated_index,
                "bound recovery relocated-root intent test",
            )
        );
        assert_eq!(
            read(&relocated_data, &relocated_index, 2),
            Some(DummySidecar { height: 2 })
        );
        let root_data = relocated_root.join("root-progress.norito");
        let root_index = relocated_root.join("root-progress.index");
        let root_namespace = relocated_kura
            .open_bound_progress_namespace(&root_data, &root_index)
            .expect("bind root-level progress namespace");
        assert!(
            root_namespace
                .stable_relative_components(&root_data, &root_index)
                .expect("root-level relative identity")
                .is_empty(),
            "a root-level pair has an unambiguous empty parent identity"
        );
    }
    // Every predictable recovery name rejects a symlink without changing
    // either the main pair or the external target.
    for extension in [
        "norito.tmp",
        "index.tmp",
        "index.prepend.tmp",
        "index.append.build.tmp",
        "index.append.intent.tmp",
    ] {
        let (temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let data_identity = fs::metadata(&data_path).expect("main data identity");
        let index_identity = fs::metadata(&index_path).expect("main index identity");
        let sentinel = temp_dir.path().join(format!("outside-{extension}"));
        fs::write(&sentinel, b"external sentinel").expect("write external sentinel");
        let recovery_path = if extension == "norito.tmp" {
            data_path.with_extension(extension)
        } else {
            index_path.with_extension(extension)
        };
        symlink(&sentinel, &recovery_path).expect("install recovery symlink");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery symlink test",
        ));
        assert_eq!(
            fs::read(&sentinel).expect("external sentinel retained"),
            b"external sentinel"
        );
        assert!(
            fs::symlink_metadata(&recovery_path)
                .expect("recovery symlink retained")
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
        let data_after = fs::metadata(&data_path).expect("main data after recovery rejection");
        let index_after = fs::metadata(&index_path).expect("main index after recovery rejection");
        assert_eq!(
            (data_after.dev(), data_after.ino()),
            (data_identity.dev(), data_identity.ino())
        );
        assert_eq!(
            (index_after.dev(), index_after.ino()),
            (index_identity.dev(), index_identity.ino())
        );
    }
    // The two new predictable names also reject multi-link and
    // non-regular substitutions, not just symlinks.
    {
        let (temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let sentinel = temp_dir.path().join("append-build-hard-link-sentinel");
        fs::write(&sentinel, b"hard-link sentinel").expect("write hard-link sentinel");
        let build_path = Kura::bound_progress_append_build_path(&index_path);
        fs::hard_link(&sentinel, &build_path).expect("install append-build hard link");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery append-build hard-link test",
        ));
        assert_eq!(
            fs::read(&sentinel).expect("hard-link sentinel retained"),
            b"hard-link sentinel"
        );
        assert_eq!(
            fs::metadata(&sentinel).expect("hard-link metadata").nlink(),
            2
        );
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
    }
    {
        let (_temp_dir, kura, data_path, index_path) = fixture();
        let main = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode main");
        persist(&kura, &data_path, &index_path, 1, &main);
        let data_before = fs::read(&data_path).expect("main data bytes");
        let index_before = fs::read(&index_path).expect("main index bytes");
        let intent_path = Kura::bound_progress_append_intent_path(&index_path);
        fs::create_dir(&intent_path).expect("install append-intent directory");
        assert!(!kura.recover_bound_progress_sidecar_artifacts(
            &data_path,
            &index_path,
            "bound recovery append-intent directory test",
        ));
        assert!(intent_path.is_dir());
        assert_eq!(
            fs::read(&data_path).expect("main data retained"),
            data_before
        );
        assert_eq!(
            fs::read(&index_path).expect("main index retained"),
            index_before
        );
    }
}
/// Run a focused metadata check against one actual indexed Norito sidecar pair.
#[cfg(unix)]
fn with_bound_progress_pair_fixture(check: impl FnOnce(&Kura, BoundProgressSidecar)) {
    let (_temp, config) = kura_storage_fixture("create bound-pair fixture", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .expect("init Kura");
    let directory = kura.store_root().join("pair-ancestor").join("pair-leaf");
    fs::create_dir_all(&directory).expect("create pair namespace");
    let data = directory.join("progress.data");
    let index = directory.join("progress.index");
    let payload = norito::to_bytes(&DummySidecar { height: 1 }).expect("encode sidecar");
    assert!(Kura::append_indexed_sidecar(
        &data,
        &index,
        1,
        &payload,
        "bound-pair fixture",
        FsyncMode::Always,
        None,
    ));
    let bound = kura
        .open_bound_progress_sidecar(&data, &index)
        .expect("bind pair");
    check(&kura, bound);
}

/// Count canonical directory resolutions only on this test's thread.
#[cfg(unix)]
struct BoundPairCanonicalProbe;
#[cfg(unix)]
impl BoundPairCanonicalProbe {
    fn start() -> Self {
        SIDECAR_DIRECTORY_CANONICALIZATIONS.with(|count| {
            assert_eq!(count.replace(Some(0)), None, "resolution probe cannot nest");
        });
        Self
    }
    #[expect(
        clippy::unused_self,
        reason = "Borrowing the observation guard retains the active thread-local probe until counting completes."
    )]
    fn count(&self) -> usize {
        SIDECAR_DIRECTORY_CANONICALIZATIONS
            .with(|count| count.get().expect("active resolution probe"))
    }
}
#[cfg(unix)]
impl Drop for BoundPairCanonicalProbe {
    fn drop(&mut self) {
        SIDECAR_DIRECTORY_CANONICALIZATIONS.with(|count| count.set(None));
    }
}

#[cfg(unix)]
fn bound_progress_pair_revalidation_reuses_authenticated_directory_handles() {
    with_bound_progress_pair_fixture(|kura, bound| {
        let directory = bound.namespace.data_path.parent().expect("pair parent");
        let original = fs::read(&bound.namespace.data_path).expect("original payload");
        let old_probe = BoundPairCanonicalProbe::start();
        for (path, expected) in [
            (&bound.namespace.data_path, &bound.data_metadata),
            (&bound.namespace.index_path, &bound.index_metadata),
        ] {
            let current = Kura::regular_sidecar_metadata_for(&kura.store_root(), path, directory)
                .expect("path metadata")
                .expect("existing file");
            assert!(Kura::stable_sidecar_metadata_unchanged(expected, &current));
        }
        assert!(kura.bound_progress_namespace_unchanged(&bound.namespace));
        let path_resolutions = old_probe.count();
        drop(old_probe);
        let probe = BoundPairCanonicalProbe::start();
        assert!(kura.bound_progress_sidecar_unchanged(&bound));
        let bound_resolutions = probe.count();
        drop(probe);
        assert!(
            bound_resolutions > 0,
            "root path authentication must remain"
        );
        assert!(
            bound_resolutions < path_resolutions,
            "bound={bound_resolutions}, path={path_resolutions}"
        );
        assert_eq!(
            fs::read(&bound.namespace.data_path).expect("retained payload"),
            original
        );
        assert_eq!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                1,
                &bound.namespace.data_path,
                &bound.namespace.index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "bound-pair fixture",
            ),
            Some(DummySidecar { height: 1 }),
        );
    });
}

#[cfg(unix)]
fn bound_progress_pair_retains_directory_timestamps_before_and_after_file_checks() {
    for point in [None, Some(0), Some(1)] {
        with_bound_progress_pair_fixture(|kura, bound| {
            let directory = bound
                .namespace
                .directories
                .first()
                .expect("bound directory");
            let publish_sibling = || {
                fs::write(directory.expected_path.join("sibling"), b"published")
                    .expect("publish sibling");
                let changed = bound
                    .data_metadata
                    .directory
                    .modified()
                    .expect("original time")
                    + std::time::Duration::from_secs(60);
                directory
                    .file
                    .set_times(std::fs::FileTimes::new().set_modified(changed))
                    .expect("set an observably different directory timestamp");
                assert!(!Kura::sidecar_directory_metadata_unchanged(
                    &bound.data_metadata.directory,
                    &secure_file_metadata::from_file(&directory.file).expect("current directory"),
                ));
            };
            if point.is_none() {
                publish_sibling();
                assert!(kura.bound_progress_namespace_unchanged(&bound.namespace));
            }
            assert!(
                !kura.bound_progress_sidecar_unchanged_with_observer(&bound, |ordinal| {
                    if point == Some(ordinal) {
                        publish_sibling();
                    }
                })
            );
        });
    }
}

#[cfg(unix)]
fn bound_progress_pair_uses_each_file_directory_snapshot() {
    for stale in ["namespace", "data", "index"] {
        with_bound_progress_pair_fixture(|kura, bound| {
            let old = bound.data_metadata.directory.clone();
            let directory = &bound.namespace.directories[0];
            let changed =
                old.modified().expect("old directory time") + std::time::Duration::from_secs(60);
            directory
                .file
                .set_times(std::fs::FileTimes::new().set_modified(changed))
                .expect("advance directory timestamp");
            let mut rebound = kura
                .open_bound_progress_sidecar(
                    &bound.namespace.data_path,
                    &bound.namespace.index_path,
                )
                .expect("bind files after directory timestamp change");
            assert!(!Kura::sidecar_directory_metadata_unchanged(
                &old,
                &rebound.data_metadata.directory,
            ));
            match stale {
                "namespace" => rebound.namespace.directories[0].metadata = old,
                "data" => rebound.data_metadata.directory = old,
                "index" => rebound.index_metadata.directory = old,
                _ => unreachable!("fixed snapshot owner matrix"),
            }
            assert_eq!(
                kura.bound_progress_sidecar_unchanged(&rebound),
                stale == "namespace",
                "snapshot owner {stale}",
            );
        });
    }
}

#[cfg(unix)]
fn bound_progress_file_revalidation_rejects_substitution_and_mutation() {
    use std::os::unix::fs::symlink;
    for selected in [0, 1] {
        for mutation in [
            "replacement",
            "symlink",
            "hardlink",
            "fifo",
            "missing",
            "growth",
            "truncation",
            "rewrite",
            "timestamp",
            "canonical_path",
            "lexical_parent",
        ] {
            with_bound_progress_pair_fixture(|kura, mut bound| {
                let directory = &bound.namespace.directories[0];
                let (path, expected, file) = if selected == 0 {
                    (
                        &bound.namespace.data_path,
                        &mut bound.data_metadata,
                        &bound.data,
                    )
                } else {
                    (
                        &bound.namespace.index_path,
                        &mut bound.index_metadata,
                        &bound.index,
                    )
                };
                let original = fs::read(path).expect("original file");
                let displaced = path.with_extension("displaced");
                let mut checked_path = path.clone();
                match mutation {
                    "replacement" => {
                        fs::rename(path, &displaced).expect("displace file");
                        fs::write(path, &original).expect("same-byte replacement");
                    }
                    "symlink" => {
                        fs::rename(path, &displaced).expect("displace file");
                        symlink(&displaced, path).expect("symlink back to held inode");
                        // Isolate no-follow path admission from rename's ctime change.
                        expected.file = secure_file_metadata::from_file(file).expect("held inode");
                    }
                    "hardlink" => fs::hard_link(path, &displaced).expect("extra hardlink"),
                    "fifo" => {
                        fs::rename(path, &displaced).expect("displace file");
                        assert!(
                            std::process::Command::new("mkfifo")
                                .arg(path)
                                .status()
                                .expect("create FIFO")
                                .success()
                        );
                    }
                    "missing" => fs::remove_file(path).expect("remove file"),
                    "growth" => fs::OpenOptions::new()
                        .append(true)
                        .open(path)
                        .expect("open for growth")
                        .write_all(b"growth")
                        .expect("grow file"),
                    "truncation" => fs::OpenOptions::new()
                        .write(true)
                        .open(path)
                        .expect("open for truncation")
                        .set_len(0)
                        .expect("truncate file"),
                    "rewrite" | "timestamp" => {
                        if mutation == "rewrite" {
                            fs::write(path, vec![0x5a; original.len()])
                                .expect("same-length rewrite");
                        }
                        let changed = expected.file.modified().expect("original time")
                            + std::time::Duration::from_secs(60);
                        file.set_times(std::fs::FileTimes::new().set_modified(changed))
                            .expect("set different file timestamp");
                    }
                    "canonical_path" => {
                        expected.canonical_path = expected.canonical_path.with_extension("other");
                    }
                    "lexical_parent" => {
                        checked_path = kura.store_root().join(path.file_name().expect("name"));
                    }
                    _ => unreachable!("fixed mutation matrix"),
                }
                assert!(
                    !Kura::bound_progress_file_unchanged(
                        directory,
                        &checked_path,
                        expected,
                        file,
                        || {},
                    ),
                    "{selected}/{mutation} must reject",
                );
            });
        }
    }
}

#[cfg(unix)]
fn bound_progress_file_resamples_descriptor_after_child_lookup() {
    with_bound_progress_pair_fixture(|_, bound| {
        let directory = &bound.namespace.directories[0];
        let path = &bound.namespace.data_path;
        let expected = &bound.data_metadata;
        assert!(!Kura::bound_progress_file_unchanged(
            directory,
            path,
            expected,
            &bound.data,
            || {
                fs::OpenOptions::new()
                    .append(true)
                    .open(path)
                    .expect("open admitted file")
                    .write_all(b"after-lookup")
                    .expect("grow after child lookup");
            },
        ));
    });
}

#[cfg(unix)]
fn bound_progress_pair_revalidation_rejects_replaced_ancestors() {
    use std::os::unix::fs::symlink;
    for ordinal in 0..3 {
        for point in [None, Some(0), Some(1)] {
            for substitution in ["directory", "symlink"] {
                with_bound_progress_pair_fixture(|kura, bound| {
                    let path = bound.namespace.directories[ordinal].expected_path.clone();
                    let displaced = path.with_extension("displaced");
                    let mut was_replaced = false;
                    let mut replace = || {
                        assert!(!was_replaced, "replace only at the selected point");
                        fs::rename(&path, &displaced).expect("displace bound ancestor");
                        if substitution == "directory" {
                            fs::create_dir(&path).expect("install different ancestor");
                        } else {
                            symlink(&displaced, &path).expect("symlink to original ancestor");
                        }
                        was_replaced = true;
                    };
                    if point.is_none() {
                        replace();
                    }
                    assert!(
                        !kura.bound_progress_sidecar_unchanged_with_observer(&bound, |observed| {
                            if point == Some(observed) {
                                replace();
                            }
                        },),
                        "ancestor {ordinal}, point {point:?}, substitution {substitution}"
                    );
                    assert!(was_replaced, "the selected observation point must execute");
                    if substitution == "directory" {
                        fs::remove_dir(&path).expect("remove replacement");
                    } else {
                        fs::remove_file(&path).expect("remove symlink");
                    }
                    fs::rename(&displaced, &path).expect("restore original ancestor for cleanup");
                });
            }
        }
    }
}

#[cfg(unix)]
fn bound_progress_recovery_absence_batch_reuses_namespace() {
    with_bound_progress_pair_fixture(|kura, bound| {
        let data = &bound.namespace.data_path;
        let index = &bound.namespace.index_path;
        let original_data = fs::read(data).unwrap();
        let original_index = fs::read(index).unwrap();
        let paths = [
            data.with_extension("norito.tmp"),
            index.with_extension("index.tmp"),
            index.with_extension("index.prepend.tmp"),
            Kura::bound_progress_append_build_path(index),
            Kura::bound_progress_append_intent_path(index),
        ];
        let old_probe = BoundPairCanonicalProbe::start();
        for path in paths {
            assert!(
                kura.open_optional_bound_progress_file(&bound.namespace, &path)
                    .unwrap()
                    .is_none()
            );
        }
        let old_count = old_probe.count();
        drop(old_probe);
        let probe = BoundPairCanonicalProbe::start();
        kura.ensure_bound_progress_pair_has_no_recovery_artifacts_locked(
            &bound.namespace,
            data,
            index,
            "absence test",
        )
        .unwrap();
        assert_eq!(
            probe.count(),
            2,
            "authenticate the complete namespace before and after the batch"
        );
        assert!(probe.count() < old_count);
        drop(probe);
        assert_eq!(fs::read(data).unwrap(), original_data);
        assert_eq!(fs::read(index).unwrap(), original_index);
    });
}

#[cfg(unix)]
fn bound_progress_recovery_absence_batch_rejects_every_present_kind() {
    use std::os::unix::fs::symlink;
    for ordinal in 0..5 {
        for kind in ["regular", "directory", "symlink", "hardlink"] {
            with_bound_progress_pair_fixture(|kura, bound| {
                let data = &bound.namespace.data_path;
                let index = &bound.namespace.index_path;
                let path = [
                    data.with_extension("norito.tmp"),
                    index.with_extension("index.tmp"),
                    index.with_extension("index.prepend.tmp"),
                    Kura::bound_progress_append_build_path(index),
                    Kura::bound_progress_append_intent_path(index),
                ][ordinal]
                    .clone();
                match kind {
                    "regular" => fs::write(&path, b"unresolved").unwrap(),
                    "directory" => fs::create_dir(&path).unwrap(),
                    "symlink" => symlink(data, &path).unwrap(),
                    "hardlink" => fs::hard_link(data, &path).unwrap(),
                    _ => unreachable!(),
                }
                assert!(
                    kura.ensure_bound_progress_pair_has_no_recovery_artifacts_locked(
                        &bound.namespace,
                        data,
                        index,
                        "presence test"
                    )
                    .is_err(),
                    "ordinal={ordinal}, kind={kind}"
                );
                if kind == "directory" {
                    fs::remove_dir(&path).unwrap();
                } else {
                    fs::remove_file(&path).unwrap();
                }
            });
        }
    }
}

#[cfg(unix)]
fn bound_progress_recovery_absence_batch_rejects_midscan_creation() {
    for ordinal in 0..5 {
        with_bound_progress_pair_fixture(|kura, bound| {
            let data = &bound.namespace.data_path;
            let index = &bound.namespace.index_path;
            let path = [
                data.with_extension("norito.tmp"),
                index.with_extension("index.tmp"),
                index.with_extension("index.prepend.tmp"),
                Kura::bound_progress_append_build_path(index),
                Kura::bound_progress_append_intent_path(index),
            ][ordinal]
                .clone();
            let mut injected = false;
            assert!(
                kura.ensure_bound_progress_recovery_absent_with_observer(
                    &bound.namespace,
                    data,
                    index,
                    "creation test",
                    |point| {
                        if point == ordinal {
                            fs::write(&path, b"arrived after its absent lookup").unwrap();
                            injected = true;
                        }
                    }
                )
                .is_err(),
                "creation after lookup {ordinal} must invalidate the whole batch"
            );
            assert!(injected);
            assert_eq!(fs::read(&path).unwrap(), b"arrived after its absent lookup");
        });
    }
}

#[cfg(unix)]
fn bound_progress_recovery_absence_batch_rejects_replaced_ancestors() {
    use std::os::unix::fs::symlink;
    for ordinal in 0..3 {
        for point in [0, 4] {
            for symlink_replacement in [false, true] {
                with_bound_progress_pair_fixture(|kura, bound| {
                    let path = bound.namespace.directories[ordinal].expected_path.clone();
                    let displaced = path.with_extension("displaced");
                    let mut injected = false;
                    assert!(
                        kura.ensure_bound_progress_recovery_absent_with_observer(
                            &bound.namespace,
                            &bound.namespace.data_path,
                            &bound.namespace.index_path,
                            "ancestor test",
                            |observed| {
                                if observed == point {
                                    fs::rename(&path, &displaced).unwrap();
                                    if symlink_replacement {
                                        symlink(&displaced, &path).unwrap();
                                    } else {
                                        fs::create_dir(&path).unwrap();
                                    }
                                    injected = true;
                                }
                            }
                        )
                        .is_err()
                    );
                    assert!(injected);
                    if symlink_replacement {
                        fs::remove_file(&path).unwrap();
                    } else {
                        fs::remove_dir(&path).unwrap();
                    }
                    fs::rename(&displaced, &path).unwrap();
                });
            }
        }
    }
}

#[cfg(unix)]
fn bound_progress_pair_open_consumes_existing_namespace() {
    with_bound_progress_pair_fixture(|kura, bound| {
        let data = bound.namespace.data_path.clone();
        let index = bound.namespace.index_path.clone();
        let old_probe = BoundPairCanonicalProbe::start();
        let old_pair = kura.open_bound_progress_pair(&data, &index).unwrap();
        let old_count = old_probe.count();
        drop(old_probe);
        let probe = BoundPairCanonicalProbe::start();
        let pair = kura
            .open_bound_progress_pair_in_namespace(bound.namespace)
            .unwrap();
        assert!(
            probe.count() > 0 && probe.count() < old_count,
            "reuse must retain fresh namespace checks and avoid opening the chain again"
        );
        drop(probe);
        assert!(matches!(old_pair, BoundProgressPair::Present(_)));
        assert!(matches!(pair, BoundProgressPair::Present(_)));
        let namespace = Kura::bound_progress_pair_namespace(&pair);
        assert_eq!(namespace.data_path, data);
        assert_eq!(namespace.index_path, index);
    });
    with_bound_progress_pair_fixture(|kura, bound| {
        let path = bound.namespace.directories[0].expected_path.clone();
        let displaced = path.with_extension("displaced");
        fs::rename(&path, &displaced).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(
            kura.open_bound_progress_pair_in_namespace(bound.namespace)
                .is_err()
        );
        fs::remove_dir(&path).unwrap();
        fs::rename(&displaced, &path).unwrap();
    });
}

mod progress_witness_durability {
    #[cfg(unix)]
    #[test]
    fn bound_progress_recovery_absence_batch_reuses_namespace() {
        super::bound_progress_recovery_absence_batch_reuses_namespace();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_recovery_absence_batch_rejects_every_present_kind() {
        super::bound_progress_recovery_absence_batch_rejects_every_present_kind();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_recovery_absence_batch_rejects_midscan_creation() {
        super::bound_progress_recovery_absence_batch_rejects_midscan_creation();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_recovery_absence_batch_rejects_replaced_ancestors() {
        super::bound_progress_recovery_absence_batch_rejects_replaced_ancestors();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_pair_open_consumes_existing_namespace() {
        super::bound_progress_pair_open_consumes_existing_namespace();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_pair_revalidation_reuses_authenticated_directory_handles() {
        super::bound_progress_pair_revalidation_reuses_authenticated_directory_handles();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_pair_retains_directory_timestamps_before_and_after_file_checks() {
        super::bound_progress_pair_retains_directory_timestamps_before_and_after_file_checks();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_pair_uses_each_file_directory_snapshot() {
        super::bound_progress_pair_uses_each_file_directory_snapshot();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_file_revalidation_rejects_substitution_and_mutation() {
        super::bound_progress_file_revalidation_rejects_substitution_and_mutation();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_file_resamples_descriptor_after_child_lookup() {
        super::bound_progress_file_resamples_descriptor_after_child_lookup();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_pair_revalidation_rejects_replaced_ancestors() {
        super::bound_progress_pair_revalidation_rejects_replaced_ancestors();
    }
    #[test]
    fn absent_progress_namespace_requires_every_directory_barrier() {
        super::absent_progress_namespace_requires_every_directory_barrier();
    }
    #[test]
    fn initial_preindex_data_sync_failure_rolls_back_payload_before_retry() {
        super::initial_preindex_data_sync_failure_rolls_back_payload_before_retry();
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn bound_progress_recovery_handles_crash_phases_without_path_escape() {
        super::bound_progress_recovery_handles_crash_phases_without_path_escape();
    }
    #[cfg(unix)]
    #[test]
    fn progress_sidecar_mutation_rejects_symlinks_without_external_writes() {
        super::progress_sidecar_mutation_rejects_symlinks_without_external_writes();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_directory_binding_allows_child_mutation_but_rejects_replacement() {
        super::bound_progress_directory_binding_allows_child_mutation_but_rejects_replacement();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_directory_chain_rejects_replaced_or_symlinked_ancestors() {
        super::bound_progress_directory_chain_rejects_replaced_or_symlinked_ancestors();
    }
    #[cfg(unix)]
    #[test]
    fn bound_progress_directory_chain_rejects_inconsistent_child_paths() {
        super::bound_progress_directory_chain_rejects_inconsistent_child_paths();
    }
    #[cfg(unix)]
    #[test]
    fn progress_prepend_directory_failure_retries_without_corruption() {
        super::progress_prepend_directory_failure_retries_without_corruption();
    }
    #[test]
    fn strict_sidecar_retry_reissues_barriers_for_exact_existing_payload() {
        super::strict_sidecar_retry_reissues_barriers_for_exact_existing_payload();
    }
    #[test]
    fn unindexed_crash_suffix_is_repaired_before_retry_or_append() {
        super::unindexed_crash_suffix_is_repaired_before_retry_or_append();
    }
}
#[test]
fn sidecar_append_rejects_zero_height() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let payload = norito::to_bytes(&DummySidecar { height: 0 }).expect("encode sidecar");
    assert!(
        !sidecars.append_indexed_sidecar(
            &data_path,
            &index_path,
            0,
            &payload,
            "dummy sidecar",
            FsyncMode::Batched,
            None,
        ),
        "height 0 should be rejected"
    );
    assert!(!data_path.exists(), "data file should not be created");
    assert!(!index_path.exists(), "index file should not be created");
}
#[test]
fn based_sidecar_index_handles_high_initial_height_and_sparse_recovery() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let high_height = MAX_INDEXED_SIDECAR_GAP_ENTRIES * 1_000 + 37;
    let payload = norito::to_bytes(&DummySidecar {
        height: high_height,
    })
    .expect("encode high sidecar");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        high_height,
        &payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    assert_eq!(
        fs::metadata(&index_path).expect("index metadata").len(),
        INDEXED_SIDECAR_BASE_HEADER_SIZE_U64 + PIPELINE_INDEX_ENTRY_SIZE_U64,
        "a high first height must not allocate entries from height one"
    );
    let mut index = std::fs::File::open(&index_path).expect("open based index");
    let index_len = index.metadata().expect("index metadata").len();
    let layout =
        SidecarIndexLayout::read_from(&mut index, index_len).expect("decode based index layout");
    assert_eq!(layout.base_height, high_height);
    assert_eq!(layout.height_range(), Some(high_height..=high_height));
    let temp_index_path = index_path.with_extension("index.tmp");
    fs::rename(&index_path, &temp_index_path).expect("stage index as recovery temp");
    #[cfg(windows)]
    assert!(
        sidecars.recover_indexed_sidecar_artifacts(&data_path, &index_path, "dummy lane sidecar"),
        "retained native session must recover before the observational read"
    );
    let recovered = Kura::read_indexed_sidecar_from_paths(
        high_height,
        &data_path,
        &index_path,
        norito::decode_from_bytes::<DummySidecar>,
        "dummy lane sidecar",
    )
    .expect("recover based sidecar after reopening files");
    assert_eq!(recovered.height, high_height);
    assert!(
        index_path.exists(),
        "recovery should promote the temp index"
    );
    assert!(
        !temp_index_path.exists(),
        "promoted temp index should be gone"
    );
    let preceding_height = high_height - 1;
    let preceding_payload = norito::to_bytes(&DummySidecar {
        height: preceding_height,
    })
    .expect("encode preceding sidecar");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        preceding_height,
        &preceding_payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    for expected_height in [preceding_height, high_height] {
        let recovered = Kura::read_indexed_sidecar_from_paths(
            expected_height,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "dummy lane sidecar",
        )
        .expect("read sidecar after bounded backward prepend");
        assert_eq!(recovered.height, expected_height);
    }
    let sparse_height = high_height + 2;
    let sparse_payload = norito::to_bytes(&DummySidecar {
        height: sparse_height,
    })
    .expect("encode sparse sidecar");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        sparse_height,
        &sparse_payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    assert!(
        Kura::read_indexed_sidecar_from_paths(
            high_height + 1,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "dummy lane sidecar",
        )
        .is_none(),
        "the normal sparse gap should remain empty"
    );
    let recovered_sparse = Kura::read_indexed_sidecar_from_paths(
        sparse_height,
        &data_path,
        &index_path,
        norito::decode_from_bytes::<DummySidecar>,
        "dummy lane sidecar",
    )
    .expect("read sparse based sidecar");
    assert_eq!(recovered_sparse.height, sparse_height);
    assert_eq!(
        Kura::indexed_sidecar_height_range(&index_path, "dummy lane sidecar"),
        Some(preceding_height..=sparse_height)
    );
    assert_eq!(
        fs::metadata(&index_path).expect("index metadata").len(),
        INDEXED_SIDECAR_BASE_HEADER_SIZE_U64 + 4 * PIPELINE_INDEX_ENTRY_SIZE_U64
    );
}
#[test]
fn based_sidecar_index_pruning_preserves_base_height() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let base_height = MAX_INDEXED_SIDECAR_GAP_ENTRIES * 2 + 11;
    let retention = NonZeroUsize::new(2).expect("non-zero retention");
    for height in base_height..=base_height + 2 {
        let payload = norito::to_bytes(&DummySidecar { height }).expect("encode based sidecar");
        assert!(sidecars.append_indexed_sidecar(
            &data_path,
            &index_path,
            height,
            &payload,
            "dummy lane sidecar",
            FsyncMode::Batched,
            Some(retention),
        ));
    }
    assert!(
        Kura::read_indexed_sidecar_from_paths(
            base_height,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "dummy lane sidecar",
        )
        .is_none(),
        "pruning should clear the oldest based entry"
    );
    for height in base_height + 1..=base_height + 2 {
        let sidecar = Kura::read_indexed_sidecar_from_paths(
            height,
            &data_path,
            &index_path,
            norito::decode_from_bytes::<DummySidecar>,
            "dummy lane sidecar",
        )
        .expect("retained based sidecar");
        assert_eq!(sidecar.height, height);
    }
    let mut index = std::fs::File::open(&index_path).expect("open pruned based index");
    let index_len = index.metadata().expect("index metadata").len();
    let layout =
        SidecarIndexLayout::read_from(&mut index, index_len).expect("decode pruned based layout");
    assert_eq!(layout.base_height, base_height);
    assert_eq!(layout.entry_count, 3);
    assert!(Kura::sidecar_index_sane_with_label(
        &index_path,
        fs::metadata(&data_path).expect("data metadata").len(),
        "dummy lane sidecar",
        "main",
    ));
}
#[test]
fn sparse_height_gaps_match_dense_index_bytes_through_reopen_and_backfill() {
    let directory = sidecar_test_directory();
    let data = directory.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index = directory.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let base = MAX_INDEXED_SIDECAR_GAP_ENTRIES + 1;
    let last = 2 * base;
    let append = |session: &mut IndexedSidecarSession, height, bytes: &[u8]| {
        assert!(session.append_indexed_sidecar(
            &data,
            &index,
            height,
            bytes,
            "sparse sidecar",
            FsyncMode::Batched,
            None,
        ));
    };
    {
        let mut session = IndexedSidecarSession::default();
        append(&mut session, base, b"middle");
        append(&mut session, last, b"last");
        append(&mut session, 1, b"first");
    }
    append(&mut IndexedSidecarSession::default(), base + 1, b"filled");

    let mut expected = SidecarIndexLayout::base_header(1).to_vec();
    for height in 1..=last {
        let (offset, len) = match height {
            1 => (10, 5),
            h if h == base => (0, 6),
            h if h == last => (6, 4),
            h if h == base + 1 => (15, 6),
            _ => (0, 0),
        };
        expected.extend_from_slice(&SidecarIndexEntry { offset, len }.to_bytes());
    }
    assert_eq!(fs::read(&index).unwrap(), expected);
    assert_eq!(fs::read(data).unwrap(), b"middlelastfirstfilled");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;

        let dense = directory.path().join("dense-reference.index");
        fs::write(&dense, &expected).unwrap();
        let allocated = fs::metadata(index).unwrap().blocks() * 512;
        let reference = fs::metadata(dense).unwrap().blocks() * 512;
        if reference >= expected.len() as u64
            && sidecar_index_extents::volume_supports_small_holes(directory.path()).unwrap()
        {
            assert!(
                allocated < reference,
                "sparse index allocated {allocated} bytes"
            );
        }
        eprintln!(
            "sidecar index: {} logical bytes, {allocated} allocated bytes (dense reference: {reference})",
            expected.len(),
        );
    }
}

#[test]
fn canonical_v1_sidecar_index_keeps_sparse_gaps_readable_from_base_one() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    for height in [1_u64, 4] {
        let payload = norito::to_bytes(&DummySidecar { height }).expect("encode V1 sidecar");
        assert!(sidecars.append_indexed_sidecar(
            &data_path,
            &index_path,
            height,
            &payload,
            "dummy sidecar",
            FsyncMode::Batched,
            None,
        ));
    }
    assert_eq!(
        fs::metadata(&index_path).expect("index metadata").len(),
        INDEXED_SIDECAR_BASE_HEADER_SIZE_U64 + 4 * PIPELINE_INDEX_ENTRY_SIZE_U64,
        "base-one indexes must carry the canonical V1 header"
    );
    let mut index = std::fs::File::open(&index_path).expect("open V1 index");
    let layout = SidecarIndexLayout::read_from(
        &mut index,
        fs::metadata(&index_path).expect("index metadata").len(),
    )
    .expect("decode base-one V1 index");
    assert_eq!(layout.base_height, 1);
    assert_eq!(layout.entries_offset, INDEXED_SIDECAR_BASE_HEADER_SIZE_U64);
    for missing_height in [2_u64, 3] {
        assert!(
            Kura::read_indexed_sidecar_from_paths(
                missing_height,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "dummy sidecar",
            )
            .is_none()
        );
    }
    let sidecar = Kura::read_indexed_sidecar_from_paths(
        4,
        &data_path,
        &index_path,
        norito::decode_from_bytes::<DummySidecar>,
        "dummy sidecar",
    )
    .expect("read V1 sparse sidecar");
    assert_eq!(sidecar.height, 4);
}
#[test]
fn headerless_main_and_temp_indexes_fail_closed_without_mutation() {
    for staged_as_temp in [false, true] {
        let temp_dir = TempDir::new().unwrap();
        let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
        let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
        let payload = norito::to_bytes(&DummySidecar { height: 1 }).unwrap();
        let entry = SidecarIndexEntry {
            offset: 0,
            len: u64::try_from(payload.len()).unwrap(),
        }
        .to_bytes();
        let staged_data = if staged_as_temp {
            data_path.with_extension("norito.tmp")
        } else {
            data_path.clone()
        };
        let staged_index = if staged_as_temp {
            index_path.with_extension("index.tmp")
        } else {
            index_path.clone()
        };
        fs::write(&staged_data, &payload).unwrap();
        fs::write(&staged_index, entry).unwrap();
        assert!(
            Kura::read_indexed_sidecar_from_paths::<DummySidecar, _>(
                1,
                &data_path,
                &index_path,
                norito::decode_from_bytes::<DummySidecar>,
                "headerless sidecar",
            )
            .is_none()
        );
        assert_eq!(fs::read(&staged_data).unwrap(), payload);
        assert_eq!(fs::read(&staged_index).unwrap(), entry);
    }
}
#[test]
fn sidecar_append_rejects_oversized_gap_without_file_growth() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let first_payload =
        norito::to_bytes(&DummySidecar { height: 1 }).expect("encode first sidecar");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        1,
        &first_payload,
        "dummy sidecar",
        FsyncMode::Batched,
        None,
    ));
    let data_before = fs::read(&data_path).expect("read sidecar data");
    let index_before = fs::read(&index_path).expect("read sidecar index");
    let hostile_height = 2 + MAX_INDEXED_SIDECAR_GAP_ENTRIES + 1;
    let hostile_payload = norito::to_bytes(&DummySidecar {
        height: hostile_height,
    })
    .expect("encode hostile sidecar");
    assert!(!sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        hostile_height,
        &hostile_payload,
        "dummy sidecar",
        FsyncMode::Batched,
        None,
    ));
    assert_eq!(
        fs::read(&data_path).expect("read sidecar data"),
        data_before
    );
    assert_eq!(
        fs::read(&index_path).expect("read sidecar index"),
        index_before
    );
}
#[test]
fn based_sidecar_append_rejects_oversized_backward_gap_without_file_growth() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let first_height = MAX_INDEXED_SIDECAR_GAP_ENTRIES * 3 + 17;
    let first_payload = norito::to_bytes(&DummySidecar {
        height: first_height,
    })
    .expect("encode first based sidecar");
    assert!(sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        first_height,
        &first_payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    let data_before = fs::read(&data_path).expect("read based sidecar data");
    let index_before = fs::read(&index_path).expect("read based sidecar index");
    let hostile_height = first_height - MAX_INDEXED_SIDECAR_GAP_ENTRIES - 1;
    let hostile_payload = norito::to_bytes(&DummySidecar {
        height: hostile_height,
    })
    .expect("encode hostile preceding sidecar");
    assert!(!sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        hostile_height,
        &hostile_payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    assert_eq!(
        fs::read(&data_path).expect("read based sidecar data"),
        data_before
    );
    assert_eq!(
        fs::read(&index_path).expect("read based sidecar index"),
        index_before
    );
}
#[test]
fn sidecar_append_rejects_max_height_before_creating_files() {
    let temp_dir = sidecar_test_directory();
    let mut sidecars = IndexedSidecarSession::default();
    let data_path = temp_dir.path().join(PIPELINE_SIDECARS_DATA_FILE);
    let index_path = temp_dir.path().join(PIPELINE_SIDECARS_INDEX_FILE);
    let payload = norito::to_bytes(&DummySidecar { height: u64::MAX }).expect("encode max sidecar");
    assert!(!sidecars.append_indexed_sidecar(
        &data_path,
        &index_path,
        u64::MAX,
        &payload,
        "dummy lane sidecar",
        FsyncMode::Batched,
        None,
    ));
    assert!(!data_path.exists());
    assert!(!index_path.exists());
}

#[test]
fn sidecar_layout_uses_identical_parser_for_disk_and_authenticated_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("layout.index");
    for base in [0, 1, 17, u64::MAX - 1, u64::MAX] {
        for length in [0, 16, 24, 32, 33, 48, 64] {
            for corrupt in [false, true] {
                let mut bytes = SidecarIndexLayout::base_header(base).to_vec();
                bytes.resize(length, 0);
                if corrupt && bytes.len() >= 32 {
                    bytes[24] ^= 1;
                }
                fs::write(&path, &bytes).unwrap();
                let mut disk = std::fs::File::open(&path).unwrap();
                let mut captured = std::io::Cursor::new(&bytes);
                // The parser owns positioning; a prior read must not alter the
                // interpretation of either the live index or its owned image.
                disk.seek(std::io::SeekFrom::Start(7)).unwrap();
                captured.set_position(7);
                let disk_layout = SidecarIndexLayout::read_from(&mut disk, length as u64);
                let captured_layout = SidecarIndexLayout::read_from(&mut captured, length as u64);
                assert_eq!(
                    disk_layout, captured_layout,
                    "base={base}, length={length}, corrupt={corrupt}"
                );
                if base == 17 && length == 48 && !corrupt {
                    let layout = captured_layout.unwrap();
                    assert_eq!(layout.base_height, 17);
                    assert_eq!(layout.entry_count, 1);
                }
                if corrupt && length >= 32 {
                    assert_eq!(
                        captured_layout,
                        Err("sidecar base-height checksum mismatch")
                    );
                }
            }
        }
    }
}

#[test]
fn bound_prepend_intent_sizes_match_canonical_frames_at_the_full_window_bound() {
    let (_temp, config) = kura_storage_fixture("prepend size fixture", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .unwrap();
    let parent = kura
        .store_root()
        .join("blocks")
        .join("sizing")
        .join(PIPELINE_DIR_NAME);
    fs::create_dir_all(&parent).unwrap();
    let data = parent.join("window.data");
    let index = parent.join("window.index");
    let payload = norito::to_bytes(&DummySidecar { height: 1 }).unwrap();
    sidecar_physical_stage_file(&data, &payload);
    // Subsequent in-place window rewrites preserve the admitted file's private ACL.
    sidecar_physical_stage_file(&index, &[]);
    for count in [1_u64, 4_095, 65_535] {
        let len = INDEXED_SIDECAR_BASE_HEADER_SIZE_U64 + count * PIPELINE_INDEX_ENTRY_SIZE_U64;
        let mut bytes = SidecarIndexLayout::base_header(2).to_vec();
        bytes.resize(usize::try_from(len).unwrap(), 0);
        let last = bytes.len() - PIPELINE_INDEX_ENTRY_SIZE;
        bytes[last..].copy_from_slice(
            &SidecarIndexEntry {
                offset: 0,
                len: payload.len() as u64,
            }
            .to_bytes(),
        );
        fs::write(&index, bytes).unwrap();
        let namespace = kura.open_bound_progress_namespace(&data, &index).unwrap();
        let mut file = std::fs::File::open(&index).unwrap();
        let old = SidecarIndexLayout::read_from(&mut file, len).unwrap();
        let intent = BoundProgressAppendIntentV1::for_prepend(
            &namespace,
            &data,
            &index,
            1,
            payload.len() as u64,
            &payload,
            &mut file,
        )
        .unwrap();
        let encoded = norito::encode_canonical(&intent).unwrap();
        assert_eq!(
            BoundProgressAppendIntentV1::prepend_encoded_len(
                &namespace,
                &data,
                &index,
                1,
                old,
                payload.len() as u64,
                payload.len() as u64
            )
            .unwrap(),
            encoded.len()
        );
        assert_eq!(
            kura.bound_progress_publication_peak_locked(&namespace, 1, payload.len() as u64)
                .unwrap(),
            payload.len() as u64 + PIPELINE_INDEX_ENTRY_SIZE_U64 + encoded.len() as u64,
            "physical admission charges both exact intent windows plus only actual index growth"
        );
        assert_eq!(intent.old_index_bytes.len() as u64, len);
        assert_eq!(
            intent.new_index_bytes.len() as u64,
            len + PIPELINE_INDEX_ENTRY_SIZE_U64
        );
        assert_eq!(
            norito::decode_canonical::<BoundProgressAppendIntentV1>(&encoded).unwrap(),
            intent
        );
        let journal = Kura::bound_progress_append_intent_path(&index);
        sidecar_physical_stage_file(&journal, &encoded);
        let mut file = std::fs::File::open(&journal).unwrap();
        assert_eq!(
            Kura::decode_bound_progress_append_intent(
                &mut file,
                &journal,
                &namespace,
                &data,
                &index,
                "max window decode"
            )
            .unwrap(),
            intent
        );
        fs::remove_file(&journal).unwrap();
        assert!(encoded.len() <= BOUND_PROGRESS_APPEND_INTENT_DECODE_MAX_BYTES);
        if count == 65_535 {
            assert!(encoded.len() > BOUND_PROGRESS_APPEND_INTENT_MAX_BYTES);
        }
    }
    // Sparse over-bound input is rejected from its header/length before the
    // constructor allocates either complete old/new image.
    let over_len = BOUND_PROGRESS_PREPEND_INDEX_MAX_BYTES as u64;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .read(true)
        .open(&index)
        .unwrap();
    file.set_len(over_len).unwrap();
    let namespace = kura.open_bound_progress_namespace(&data, &index).unwrap();
    let before = fs::read(&index).unwrap();
    assert!(
        BoundProgressAppendIntentV1::for_prepend(
            &namespace,
            &data,
            &index,
            1,
            payload.len() as u64,
            &payload,
            &mut file
        )
        .unwrap_err()
        .contains("hard entry limit")
    );
    assert_eq!(fs::read(&index).unwrap(), before);
    assert!(!Kura::bound_progress_append_intent_path(&index).exists());
}

#[test]
#[cfg(not(windows))]
fn bound_prepend_rejects_unjournaled_replacement_marker_without_mutation() {
    let (_temp, config) = kura_storage_fixture("prepend marker fixture", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .unwrap();
    let parent = kura
        .store_root()
        .join("blocks")
        .join("marker")
        .join(PIPELINE_DIR_NAME);
    fs::create_dir_all(&parent).unwrap();
    let data = parent.join("window.data");
    let index = parent.join("window.index");
    let namespace = kura.open_bound_progress_namespace(&data, &index).unwrap();
    let payload = norito::to_bytes(&DummySidecar { height: 2 }).unwrap();
    assert!(Kura::append_indexed_progress_sidecar(
        &data,
        &index,
        2,
        &payload,
        "marker test",
        None,
        &namespace
    ));
    fs::copy(&index, index.with_extension("index.prepend.tmp")).unwrap();
    let before = snapshot_regular_test_tree(&kura.store_root());
    assert!(!kura.recover_bound_progress_sidecar_artifacts(&data, &index, "marker test"));
    assert_eq!(snapshot_regular_test_tree(&kura.store_root()), before);
}

#[test]
#[cfg(windows)]
fn bound_prepend_rejects_unjournaled_replacement_marker_without_mutation() {
    use super::native_bound_progress_transaction::NativeBoundProgressTransaction;

    let (_temp, config) = kura_storage_fixture("prepend marker fixture", BLOCKS_IN_MEMORY);
    let (kura, _) =
        Kura::open_test_kura_with_configured_lane_config(&config, &RuntimeLaneConfig::default())
            .unwrap();
    let root = iroha_fs::OwnerDirectory::open(kura.store_root()).unwrap();
    let blocks = root.open_child("blocks").unwrap();
    let marker = blocks.create_child("marker").unwrap();
    let parent = marker.create_child(PIPELINE_DIR_NAME).unwrap();
    let data = parent.path().join("window.data");
    let index = parent.path().join("window.index");
    let payload = norito::to_bytes(&DummySidecar { height: 2 }).unwrap();
    let mut transaction = None;
    NativeBoundProgressTransaction::prepare_into(&mut transaction, &kura, &data, &index).unwrap();
    assert!(
        transaction
            .as_mut()
            .unwrap()
            .append(2, 2, &payload, "marker test")
            .is_ok()
    );
    // The initial append is acknowledged before releasing its original owner.
    drop(transaction.take());
    let index_bytes = fs::read(&index).unwrap();
    let marker_path = index.with_extension("index.prepend.tmp");
    let mut original = None;
    parent
        .create_private_journal_into(marker_path.file_name().unwrap(), &mut original)
        .unwrap();
    let mut marker_file = original.as_ref().unwrap();
    marker_file.write_all(&index_bytes).unwrap();
    marker_file.sync_all().unwrap();
    drop(original);
    parent.sync().unwrap();
    NativeBoundProgressTransaction::prepare_into(&mut transaction, &kura, &data, &index).unwrap();
    let before = snapshot_regular_test_tree(&kura.store_root());
    assert!(
        transaction
            .as_mut()
            .unwrap()
            .recover("marker test")
            .is_err()
    );
    assert_eq!(snapshot_regular_test_tree(&kura.store_root()), before);
}
