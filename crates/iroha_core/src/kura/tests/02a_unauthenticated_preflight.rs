#[cfg(unix)]
fn copy_regular_test_tree(source: &Path, destination: &Path) {
    let metadata = fs::symlink_metadata(source).expect("source tree metadata");
    assert!(
        metadata.file_type().is_dir() && !metadata.file_type().is_symlink(),
        "test tree root must be a non-symlink directory"
    );
    fs::create_dir(destination).expect("create copied test tree root");
    for entry in fs::read_dir(source).expect("read source test tree") {
        let entry = entry.expect("source test tree entry");
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let metadata = fs::symlink_metadata(&source_path).expect("source entry metadata");
        assert!(
            !metadata.file_type().is_symlink(),
            "identity-swap fixtures must not contain symlinks"
        );
        if metadata.file_type().is_dir() {
            copy_regular_test_tree(&source_path, &destination_path);
        } else {
            assert!(metadata.file_type().is_file(), "fixture entry type");
            fs::copy(&source_path, &destination_path).expect("copy fixture file");
        }
    }
}

#[cfg(unix)]
fn snapshot_regular_test_tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    fn visit(root: &Path, current: &Path, snapshot: &mut BTreeMap<PathBuf, Option<Vec<u8>>>) {
        let relative = current
            .strip_prefix(root)
            .expect("snapshot path below root")
            .to_path_buf();
        let metadata = fs::symlink_metadata(current).expect("snapshot entry metadata");
        assert!(
            !metadata.file_type().is_symlink(),
            "identity-swap fixtures must not contain symlinks"
        );
        if metadata.file_type().is_dir() {
            snapshot.insert(relative, None);
            for entry in fs::read_dir(current).expect("read snapshot directory") {
                visit(root, &entry.expect("snapshot entry").path(), snapshot);
            }
        } else {
            assert!(metadata.file_type().is_file(), "snapshot entry type");
            snapshot.insert(
                relative,
                Some(fs::read(current).expect("read snapshot file")),
            );
        }
    }

    let mut snapshot = BTreeMap::new();
    visit(root, root, &mut snapshot);
    snapshot
}

fn configured_primary_catalog(alias: &str) -> LaneCatalog {
    LaneCatalog::new(
        nonzero!(1_u32),
        vec![ModelLaneConfig {
            alias: alias.to_owned(),
            ..ModelLaneConfig::default()
        }],
    )
    .expect("configured primary-lane catalog")
}

kura_logical_cases!(#[test] sync kura_case_0242, "unauthenticated_new_preflight_rejects_custom_single_lane_without_mutation", "crates/iroha_core/src/kura/tests/02a_unauthenticated_preflight.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f0b8d98b9bc8e4518f6887017cbd321354e6030517d8c368aca1929c4af8007e", "685b5b151f6b6de6e5e2a98dd06f93d5f48fb2f538433fe443c41adb019060fe", "e96bd2cd4a620d4b387726e71575d2f2949e5df030074c957aec7795074a97cb", 2 => { let temp = TempDir::new().expect("temporary parent directory"); let store_root = temp.path().join("custom-kura"); let config = kura_config_for_path(&store_root, BLOCKS_IN_MEMORY); let custom_catalog = configured_primary_catalog("custom-primary-path"); let custom_config = RuntimeLaneConfig::from_catalog(&custom_catalog); let error = Kura::validate_unauthenticated_fresh_store_inputs(&config, &custom_config) .expect_err("custom single-lane geometry requires catalog authentication"); assert!(matches!( error, Error::IO(ref source, ref path) if source.kind() == ErrorKind::InvalidInput && source.to_string().contains("new_with_configured_lane_catalog") && path == &store_root )); assert!( !store_root.exists(), "rejected custom geometry must not create its store root" ); }; #[test] sync kura_case_0243, "unauthenticated_new_preflight_rejects_multilane_without_mutation", "crates/iroha_core/src/kura/tests/02a_unauthenticated_preflight.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "c6771eeef0b2123a47f0d6d88ea425e2f901616549c38b440d849b43993d4496", "7b527a6f3e8a2dc895fdce4d15d38636e40f10114627b02a4ff838d5ca4d491b", "a23feed8321fddcb660875bd766a3455156ebc04f4aa2c02b6df2772756374c5", 2 => { let temp = TempDir::new().expect("temporary parent directory"); let store_root = temp.path().join("multilane-kura"); let config = kura_config_for_path(&store_root, BLOCKS_IN_MEMORY); let lane_zero = ModelLaneConfig::default(); let lane_one = ModelLaneConfig { id: LaneId::new(1), alias: "secondary".to_owned(), ..ModelLaneConfig::default() }; let catalog = LaneCatalog::new(nonzero!(2_u32), vec![lane_zero, lane_one]).expect("two-lane catalog"); let lane_config = RuntimeLaneConfig::from_catalog(&catalog); let error = Kura::validate_unauthenticated_fresh_store_inputs(&config, &lane_config) .expect_err("multilane geometry requires catalog authentication"); assert!(matches!( error, Error::IO(ref source, ref path) if source.kind() == ErrorKind::InvalidInput && source.to_string().contains("new_with_configured_lane_catalog") && path == &store_root )); assert!( !store_root.exists(), "rejected multilane geometry must not create its store root" ); }; #[cfg(unix)] #[test] sync kura_case_0244, "unauthenticated_new_preflight_rejects_symlink_root_without_mutation", "crates/iroha_core/src/kura/tests/02a_unauthenticated_preflight.rs", "sync", "bc17774d4f5837c1ac12aaa855e63fa3467ff1843847a8d639ed8ec2a1aa7c8a", "3a6e52b816827ad338a26bbd10f7bd8618160a1353c6006fd6fad2f17ce2d4d4", "538233050902fb55020f8a39965917cbab8e146da37e2dd4741ccce798371d6f", "104807a3af30934d6db4158677ef047b4977b80b3d6584b924d760f480b56ee8", 3 => { use std::os::unix::fs::symlink; let temp = TempDir::new().expect("temporary parent directory"); let target = temp.path().join("target"); fs::create_dir(&target).expect("create symlink target"); let store_root = temp.path().join("kura-link"); symlink(&target, &store_root).expect("create Kura root symlink"); let config = kura_config_for_path(&store_root, BLOCKS_IN_MEMORY); let error = Kura::validate_unauthenticated_fresh_store_inputs(&config, &RuntimeLaneConfig::default()) .expect_err("a symlink store root must fail closed"); assert!(matches!( error, Error::IO(ref source, ref path) if source.kind() == ErrorKind::InvalidData && source.to_string().contains("non-symlink store root") && path == &store_root )); assert!( fs::read_dir(&target) .expect("read unchanged symlink target") .next() .is_none(), "rejected symlink root must not provision its target" ); assert!( fs::symlink_metadata(&store_root) .expect("symlink remains present") .file_type() .is_symlink(), "rejected root identity must remain unchanged" ); });
