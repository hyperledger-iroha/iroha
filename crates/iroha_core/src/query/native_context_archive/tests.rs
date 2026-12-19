//! Original archive backing, immutable publication and canonical reader regressions.

use super::*;
use crate::state::NativeExecutionProjectionV1;
use iroha_allocation::AllocationRefusal;
use iroha_crypto::Hash;
use std::fs;

fn hash() -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::new(b"exact original native carrier"))
}
static EMPTY_WRITES: Vec<ExecKv> = Vec::new();
static EMPTY_CASTING: Vec<
    iroha_data_model::parliament_casting::ParliamentTimedOvnCastingContextBindingV1,
> = Vec::new();
fn projection(lanes: &SumeragiLaneState) -> Projection<'_> {
    Projection {
        carrier_height: 2,
        carrier_hash: hash(),
        lanes: LaneStateRef(lanes),
        ordinary_writes: OrdinaryWritesRef(&EMPTY_WRITES),
        casting_bindings: CastingBindingsRef(&EMPTY_CASTING),
        sccp_delta: &[],
    }
}
fn archive(root: &Path, budget: AllocationBudget, maximum: usize) -> NativeContextArchive {
    let (root, directory) = open_directory(root, true).unwrap();
    NativeContextArchive {
        root,
        directory,
        budget,
        maximum: NonZeroUsize::new(maximum).unwrap(),
        writable: true,
        namespace: "native-contexts",
        // This exact context fixture never captures optional FASTPQ tapes; real
        // production open(kura) binds the independent configured source ceiling.
        fastpq_maximum: None,
        fastpq_replay_target: None,
        replay_barrier: ReplayBarrier::default(),
    }
}
fn canonical_path(root: &Path) -> std::path::PathBuf {
    root.join("native-contexts")
        .join(RecordName::new(2, hash(), false).as_str())
}
fn stage_path(root: &Path) -> std::path::PathBuf {
    root.join("native-contexts")
        .join(RecordName::new(2, hash(), true).as_str())
}

fn write_stage_fixture(writer: &NativeContextArchive, root: &Path, bytes: &[u8]) {
    #[cfg(not(windows))]
    {
        let _ = writer;
        fs::write(stage_path(root), bytes).unwrap();
    }
    #[cfg(windows)]
    {
        let _ = root;
        let ArchiveDirectory::Owner(owner) = &writer.directory else {
            panic!("fixture retains original write owner")
        };
        owner
            .write_atomic(
                RecordName::new(2, hash(), true).as_str(),
                bytes,
                iroha_fs::PublishMode::CreateNew,
            )
            .unwrap();
    }
}

#[test]
fn exact_canonical_projection_owns_original_pool_until_last_drop() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState {
        samples: vec![iroha_data_model::sumeragi_lanes::SumeragiLaneSample {
            height: 2,
            time_ms: 2_000,
            transactions: 7,
            lanes: 1,
        }]
        .try_into()
        .unwrap(),
        last_transition: 1,
        incarnations: 3,
        ..SumeragiLaneState::default()
    };
    let writes = vec![
        ExecKv {
            key: vec![0x42],
            value: vec![1, 2],
        },
        ExecKv {
            key: vec![0x42],
            value: vec![3, 4],
        },
    ];
    let mut source = projection(&lanes);
    source.ordinary_writes = OrdinaryWritesRef(&writes);
    let bytes = norito::encode_canonical(&NativeExecutionProjectionV1 {
        carrier_height: 2,
        carrier_hash: hash(),
        lanes: lanes.clone(),
        ordinary_writes: writes.clone(),
        casting_bindings: vec![],
        sccp_delta: vec![],
    })
    .unwrap();
    let budget = AllocationBudget::new(bytes.len() * 2);
    let archive_owner = archive(dir.path(), budget.clone(), bytes.len());
    let original = archive_owner.encode_projection(&source).unwrap();
    assert_eq!(original.canonical_bytes(), bytes);
    assert_eq!(original.height(), 2);
    assert_eq!(original.carrier_hash(), hash());
    assert_eq!(budget.reserved_bytes(), bytes.len());
    archive_owner.publish(&original).unwrap();
    archive_owner.publish(&original).unwrap();
    assert!(!stage_path(dir.path()).exists());
    let reader = NativeContextArchive::open_read_only(
        dir.path(),
        budget.clone(),
        NonZeroUsize::new(bytes.len()).unwrap(),
    )
    .unwrap();
    let acquired = reader.read_exact(2, hash()).unwrap();
    assert_eq!(acquired.as_slice(), bytes);
    assert_eq!(budget.reserved_bytes(), bytes.len() * 2);
    reader.recheck_namespace().unwrap();
    drop(acquired);
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn prepaid_record_matches_stream_at_nested_length_boundaries() {
    let lanes = SumeragiLaneState::default();
    for size in [0, 127, 128, 4095, 4096, 16383, 16384] {
        let writes = vec![ExecKv {
            key: vec![42; 128],
            value: vec![23; size],
        }];
        let mut source = projection(&lanes);
        source.ordinary_writes = OrdinaryWritesRef(&writes);
        let mut expected = Vec::new();
        norito::core::write_canonical_to_writer(&source, &mut expected).unwrap();
        let length = norito::canonical_frame_len(&source).unwrap();
        assert_eq!(expected.len(), length);
        let budget = AllocationBudget::new(length + 1);
        let encode = |capacity| {
            let mut backing = ChargedBuffer::new(capacity, &budget).unwrap();
            let ptr = backing.spare_capacity_mut().as_ptr().cast::<u8>();
            encode_prepaid_record(&source, backing).inspect(|bytes| {
                assert_eq!(ptr, bytes.as_slice().as_ptr());
                assert_eq!(bytes.as_slice(), expected);
                assert_eq!(budget.reserved_bytes(), length);
            })
        };
        drop(encode(length).unwrap());
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            drop(encode(length).unwrap());
        });
        assert!(encode(length - 1).is_err());
        assert!(matches!(
            encode(length + 1),
            Err(NativeContextArchiveError::Codec(
                norito::Error::LengthMismatch
            ))
        ));
        assert_eq!(budget.reserved_bytes(), 0);
    }
}

#[test]
fn occupied_original_pool_refuses_then_retries_exact_projection_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let source = projection(&lanes);
    let length = norito::canonical_frame_len(&source).unwrap();
    let budget = AllocationBudget::new(length);
    let writer = archive(dir.path(), budget.clone(), length);
    let occupied = ChargedBuffer::<u8>::new(1, &budget).unwrap();
    let refusal = match writer.encode_projection(&source) {
        Err(error) => error,
        Ok(_) => panic!("occupied original pool admitted archive"),
    };
    assert!(refusal.is_local_refusal());
    assert!(matches!(
        refusal,
        NativeContextArchiveError::Allocation(ChargedBufferError::Admission(
            AllocationRefusal::Capacity { .. }
        ))
    ));
    assert_eq!(budget.reserved_bytes(), 1);
    assert!(!canonical_path(dir.path()).exists());
    drop(occupied);
    let original = writer.encode_projection(&source).unwrap();
    let identity = original.canonical_bytes().as_ptr();
    writer.publish(&original).unwrap();
    assert!(writer.read_exact(2, hash()).is_err());
    assert_eq!(original.canonical_bytes().as_ptr(), identity);
    assert_eq!(budget.reserved_bytes(), length);
    drop(original);
    let read = writer.read_exact(2, hash()).unwrap();
    assert_eq!(read.as_slice().len(), length);
    drop(read);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn configured_limit_and_foreign_pool_are_never_local_capacity_retries() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let source = projection(&lanes);
    let length = norito::canonical_frame_len(&source).unwrap();
    let budget = AllocationBudget::new(length);
    let small = archive(dir.path(), budget.clone(), length - 1);
    let error = match small.encode_projection(&source) {
        Err(error) => error,
        Ok(_) => panic!("oversized record"),
    };
    assert!(
        matches!(error, NativeContextArchiveError::Limit { maximum, actual } if maximum == length - 1 && actual == length)
    );
    assert!(!error.is_local_refusal());
    assert_eq!(budget.reserved_bytes(), 0);
    let writer = archive(dir.path(), budget.clone(), length);
    let original = writer.encode_projection(&source).unwrap();
    let foreign = archive(dir.path(), AllocationBudget::new(length), length);
    assert!(matches!(
        foreign.publish(&original),
        Err(NativeContextArchiveError::Source(_))
    ));
    assert!(!canonical_path(dir.path()).exists());
    writer.publish(&original).unwrap();
    let reader = NativeContextArchive::open_read_only(
        dir.path(),
        AllocationBudget::new(length),
        NonZeroUsize::new(length).unwrap(),
    )
    .unwrap();
    assert!(matches!(
        reader.publish(&original),
        Err(NativeContextArchiveError::Source(_))
    ));
    assert!(matches!(
        small.read_exact(2, hash()),
        Err(NativeContextArchiveError::Limit { .. })
    ));
}

#[test]
fn changed_canonical_record_fails_without_overwriting_or_losing_original() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    let pointer = original.canonical_bytes().as_ptr();
    writer.publish(&original).unwrap();
    let mut changed = original.canonical_bytes().to_vec();
    changed[0] ^= 1;
    fs::write(canonical_path(dir.path()), &changed).unwrap();
    assert!(writer.publish(&original).is_err());
    assert_eq!(fs::read(canonical_path(dir.path())).unwrap(), changed);
    assert_eq!(original.canonical_bytes().as_ptr(), pointer);
    assert!(!stage_path(dir.path()).exists());
}

#[test]
fn interrupted_unlinked_stage_rewrites_only_from_original_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    write_stage_fixture(&writer, dir.path(), b"interrupted incomplete staging");
    writer.publish(&original).unwrap();
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
    assert!(!stage_path(dir.path()).exists());
}

#[test]
#[cfg(unix)]
fn promotion_preserves_a_target_created_during_staging() {
    // Create the competing name only after the initial absence check.
    struct ConcurrentRecord<'a> {
        target: &'a Path,
        competing: &'a [u8],
    }
    const ORIGINAL: &[u8] = b"original prepared intent";
    impl packed::StoredContent for ConcurrentRecord<'_> {
        fn len(&self) -> usize {
            ORIGINAL.len()
        }
        fn write_to(&self, file: &mut impl Write) -> io::Result<()> {
            file.write_all(ORIGINAL)?;
            fs::write(self.target, self.competing)
        }
        fn verify(&self, _: &mut impl Read) -> io::Result<()> {
            panic!("publication must never replace the competing name")
        }
    }

    for competing in [ORIGINAL, b"different intent".as_slice()] {
        let dir = tempfile::tempdir().unwrap();
        let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
        let target = RecordName::intent(2, hash(), false);
        let stage = RecordName::intent(2, hash(), true);
        let base = dir.path().join("native-contexts");
        let path = base.join(target.as_str());
        let result = publish_stored(
            &writer.directory,
            &target,
            &stage,
            &ConcurrentRecord {
                target: &path,
                competing,
            },
            ORIGINAL,
        );
        assert_eq!(fs::read(path).unwrap(), competing);
        let staged = base.join(stage.as_str());
        if competing == ORIGINAL {
            result.unwrap();
            assert!(!staged.exists());
        } else {
            assert!(result.is_err());
            assert_eq!(fs::read(staged).unwrap(), ORIGINAL);
        }
    }
}

#[test]
#[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
fn exclusive_promotion_retires_stage_before_canonical_readback() {
    use std::os::unix::fs::MetadataExt as _;

    struct Stored<'a>(&'a Path);
    impl packed::StoredContent for Stored<'_> {
        fn len(&self) -> usize {
            1
        }
        fn write_to(&self, file: &mut impl Write) -> io::Result<()> {
            file.write_all(b"x")
        }
        fn verify(&self, file: &mut impl Read) -> io::Result<()> {
            assert!(!self.0.exists());
            verify_stream(file, b"x")
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let target = RecordName::new(2, hash(), false);
    let stage = RecordName::new(2, hash(), true);
    let staged = stage_path(dir.path());
    fs::write(&staged, b"interrupted").unwrap();
    let before = fs::metadata(&staged).unwrap();
    publish_stored(&writer.directory, &target, &stage, &Stored(&staged), b"x").unwrap();
    let after = fs::metadata(canonical_path(dir.path())).unwrap();
    assert_eq!((after.dev(), after.ino()), (before.dev(), before.ino()));
    assert_eq!(after.nlink(), 1);
}

#[test]
fn canonical_retry_preserves_an_inconsistent_private_stage() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    writer.publish(&original).unwrap();
    let changed = b"inconsistent retained stage";
    write_stage_fixture(&writer, dir.path(), changed);
    assert!(writer.publish(&original).is_err());
    assert_eq!(fs::read(stage_path(dir.path())).unwrap(), changed);
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
}

#[test]
#[cfg(unix)]
fn startup_replay_rechecks_published_records_behind_one_final_barrier() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    let owed = || writer.replay_barrier.owed.load(Ordering::Acquire);
    writer.begin_startup_replay();
    // A record replay has to write is published behind its own barriers.
    writer.publish(&original).unwrap();
    assert!(!owed());
    // Once published, replay rechecks it and owes one barrier, however often it does.
    writer.publish(&original).unwrap();
    writer.publish(&original).unwrap();
    assert!(owed());
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
    assert!(!stage_path(dir.path()).exists());
    writer.finish_startup_replay().unwrap();
    assert!(!owed());
    assert!(!writer.replay_barrier.open.load(Ordering::Acquire));
    // Outside the scope the same publication is durable by itself again.
    writer.publish(&original).unwrap();
    assert!(!owed());
    // A scope that rechecked nothing owes nothing.
    writer.begin_startup_replay();
    writer.finish_startup_replay().unwrap();
    assert!(!owed());
}

#[test]
#[cfg(unix)]
fn startup_replay_leaves_changed_records_and_stages_to_ordinary_publication() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    let owed = || writer.replay_barrier.owed.load(Ordering::Acquire);
    writer.publish(&original).unwrap();
    writer.begin_startup_replay();
    // A changed canonical record is refused and never overwritten.
    let mut changed = original.canonical_bytes().to_vec();
    changed[0] ^= 1;
    fs::write(canonical_path(dir.path()), &changed).unwrap();
    assert!(writer.publish(&original).is_err());
    assert_eq!(fs::read(canonical_path(dir.path())).unwrap(), changed);
    assert!(!owed());
    // An identical leftover stage is retired by ordinary publication, behind its barrier.
    fs::remove_file(canonical_path(dir.path())).unwrap();
    fs::write(stage_path(dir.path()), original.canonical_bytes()).unwrap();
    fs::hard_link(stage_path(dir.path()), canonical_path(dir.path())).unwrap();
    writer.publish(&original).unwrap();
    assert!(!stage_path(dir.path()).exists());
    assert!(!owed());
    // An inconsistent stage is preserved and refuses, exactly as outside the scope.
    let inconsistent = b"inconsistent retained stage";
    fs::write(stage_path(dir.path()), inconsistent).unwrap();
    assert!(writer.publish(&original).is_err());
    assert_eq!(fs::read(stage_path(dir.path())).unwrap(), inconsistent);
    assert!(!owed());
    fs::remove_file(stage_path(dir.path())).unwrap();
    writer.publish(&original).unwrap();
    assert!(owed());
    writer.finish_startup_replay().unwrap();
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
}

#[test]
#[cfg(unix)]
fn interruption_after_link_cleans_identical_stage_on_original_retry() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    fs::write(stage_path(dir.path()), original.canonical_bytes()).unwrap();
    fs::hard_link(stage_path(dir.path()), canonical_path(dir.path())).unwrap();
    writer.publish(&original).unwrap();
    assert!(!stage_path(dir.path()).exists());
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
}

#[test]
#[cfg(windows)]
fn interruption_after_native_rename_retries_the_same_single_link_original() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    let ArchiveDirectory::Owner(owner) = &writer.directory else {
        panic!("writer owner")
    };
    let mut stage = owner
        .create_retained_private(RecordName::new(2, hash(), true).as_str(), 4096)
        .unwrap();
    stage.write_all(original.canonical_bytes()).unwrap();
    let stage = stage.finish_private().unwrap();
    let identity = stage.identity().unwrap();
    let mut published = false;
    assert!(
        stage
            .move_no_replace_observed(owner, RecordName::new(2, hash(), false).as_str(), |step| {
                if step == iroha_fs::FileMoveStep::Published {
                    published = true;
                    return Err(io::Error::other("interrupted after exact native rename"));
                }
                Ok(())
            })
            .is_err()
    );
    assert!(published);
    assert!(!stage_path(dir.path()).exists());
    let file = fs::File::open(canonical_path(dir.path())).unwrap();
    let metadata = iroha_fs::FileMetadata::of(&file).unwrap();
    assert_eq!(metadata.identity(), identity);
    assert_eq!(metadata.links(), 1);
    drop(file);
    writer.publish(&original).unwrap();
    assert_eq!(
        fs::read(canonical_path(dir.path())).unwrap(),
        original.canonical_bytes()
    );
    assert!(!stage_path(dir.path()).exists());
}

#[cfg(windows)]
impl NativeContextArchive {
    /// Keep the original directory pinned, but require the next real namespace
    /// check to compare it to a different, independently opened NTFS directory.
    pub(crate) fn expect_substituted_namespace_for_test(&mut self, namespace: &'static str) {
        assert!(!self.writable);
        self.recheck_namespace().unwrap();
        let other = open_archive_directory_named(&self.root, namespace, false).unwrap();
        assert_ne!(
            self.directory.identity().unwrap(),
            other.identity().unwrap()
        );
        self.namespace = namespace;
    }
}

#[test]
#[cfg(windows)]
fn production_open_retains_native_kura_root_and_kernel_excludes_substitution() {
    let kura = Kura::blank_kura_for_testing();
    let budget = AllocationBudget::new(4096);
    let bound =
        NativeContextArchive::open(&kura, budget, kura.native_context_archive_max_bytes()).unwrap();
    let original = kura.native_context_archive_root().unwrap();
    assert_eq!(bound.root.identity().unwrap(), original.identity().unwrap());
    let path = kura.store_root();
    assert!(fs::rename(&path, path.with_extension("retained-original")).is_err());
    assert!(fs::rename(path.join("native-contexts"), path.join("displaced-archive")).is_err());
    bound.recheck_namespace().unwrap();
}

#[test]
fn foreign_staged_hardlink_is_never_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let lanes = SumeragiLaneState::default();
    let writer = archive(dir.path(), AllocationBudget::new(4096), 4096);
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    let external = dir.path().join("foreign");
    fs::write(&external, b"foreign owner").unwrap();
    fs::hard_link(&external, stage_path(dir.path())).unwrap();
    assert!(writer.publish(&original).is_err());
    assert_eq!(fs::read(&external).unwrap(), b"foreign owner");
    assert!(!canonical_path(dir.path()).exists());
}

#[test]
fn readonly_open_and_missing_record_do_not_create_or_synthesize() {
    let dir = tempfile::tempdir().unwrap();
    let budget = AllocationBudget::new(4096);
    assert!(
        NativeContextArchive::open_read_only(
            dir.path(),
            budget.clone(),
            NonZeroUsize::new(4096).unwrap()
        )
        .is_err()
    );
    assert!(!dir.path().join("native-contexts").exists());
    let writer = archive(dir.path(), budget.clone(), 4096);
    assert!(writer.read_exact(2, hash()).is_err());
    assert_eq!(budget.reserved_bytes(), 0);
}

#[cfg(unix)]
#[test]
fn directory_and_record_symlinks_and_namespace_substitution_fail_closed() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let budget = AllocationBudget::new(4096);
    symlink(other.path(), dir.path().join("native-contexts")).unwrap();
    assert!(
        NativeContextArchive::open_read_only(
            dir.path(),
            budget.clone(),
            NonZeroUsize::new(4096).unwrap()
        )
        .is_err()
    );
    fs::remove_file(dir.path().join("native-contexts")).unwrap();
    let writer = archive(dir.path(), budget.clone(), 4096);
    let outside = other.path().join("record");
    fs::write(&outside, b"external").unwrap();
    symlink(&outside, canonical_path(dir.path())).unwrap();
    assert!(writer.read_exact(2, hash()).is_err());
    fs::remove_file(canonical_path(dir.path())).unwrap();
    fs::rename(
        dir.path().join("native-contexts"),
        dir.path().join("retained-original"),
    )
    .unwrap();
    fs::create_dir(dir.path().join("native-contexts")).unwrap();
    assert!(writer.recheck_namespace().is_err());
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn fixed_record_identity_uses_exact_height_and_raw_carrier_bytes() {
    let name = RecordName::new(u64::MAX, hash(), false);
    assert!(name.as_str().starts_with("18446744073709551615-"));
    assert_eq!(name.as_str().len(), 89);
    assert_eq!(
        std::path::Path::new(name.as_str()).extension(),
        Some(std::ffi::OsStr::new("nrt"))
    );
    assert_eq!(
        RecordName::new(u64::MAX, hash(), true).as_str(),
        format!(".{}", name.as_str())
    );
}

#[cfg(all(unix, not(target_os = "espidf")))]
#[test]
fn production_open_retains_exact_kura_root_and_rejects_replaced_path() {
    use std::os::unix::fs::MetadataExt as _;
    let kura = Kura::blank_kura_for_testing();
    let budget = AllocationBudget::new(4096);
    let bound = NativeContextArchive::open(
        &kura,
        budget.clone(),
        kura.native_context_archive_max_bytes(),
    )
    .unwrap();
    let original = kura.native_context_archive_root().unwrap();
    assert_eq!(
        bound.root.metadata().unwrap().dev(),
        original.metadata().unwrap().dev()
    );
    assert_eq!(
        bound.root.metadata().unwrap().ino(),
        original.metadata().unwrap().ino()
    );
    let path = kura.store_root();
    let hidden = path.with_extension("retained-original");
    fs::rename(&path, &hidden).unwrap();
    fs::create_dir(&path).unwrap();
    let refusal =
        NativeContextArchive::open(&kura, budget, kura.native_context_archive_max_bytes());
    let created_in_substitute = path.join("native-contexts").exists();
    fs::remove_dir(&path).unwrap();
    fs::rename(&hidden, &path).unwrap();
    assert!(
        matches!(refusal, Err(NativeContextArchiveError::Io(error)) if error.kind() == io::ErrorKind::InvalidData)
    );
    assert!(
        !created_in_substitute,
        "opening cannot mutate a substitute Kura root"
    );
    bound.recheck_namespace().unwrap();
}

#[test]
fn live_readonly_open_requires_existing_original_archive_and_cannot_publish() {
    let kura = Kura::blank_kura_for_testing();
    let budget = AllocationBudget::new(4096);
    let maximum = kura.native_context_archive_max_bytes();
    let path = kura.store_root().join("native-contexts");
    assert!(!path.exists());
    assert!(matches!(
        NativeContextArchive::open_existing(&kura, budget.clone(), maximum),
        Err(NativeContextArchiveError::Io(error)) if error.kind() == io::ErrorKind::NotFound
    ));
    assert!(
        !path.exists(),
        "a read cannot create missing evidence storage"
    );
    assert_eq!(budget.reserved_bytes(), 0);
    let writer = NativeContextArchive::open(&kura, budget.clone(), maximum).unwrap();
    let lanes = SumeragiLaneState::default();
    let original = writer.encode_projection(&projection(&lanes)).unwrap();
    writer.publish(&original).unwrap();
    let reader = NativeContextArchive::open_existing(&kura, budget.clone(), maximum).unwrap();
    assert!(!reader.writable);
    assert!(matches!(
        reader.publish(&original),
        Err(NativeContextArchiveError::Source(_))
    ));
    let read = reader.read_exact(2, hash()).unwrap();
    assert_eq!(read.as_slice(), original.canonical_bytes());
    reader.recheck_namespace().unwrap();
    drop(read);
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn actual_native_archive_retains_writes_bound_to_the_original_execution_root() {
    use crate::sumeragi::test_chain::{CertifiedTestChain, TestChainConfig};
    use iroha_data_model::sumeragi_finality::NativeLaneStateProof;
    let mut chain =
        CertifiedTestChain::start(TestChainConfig::new(crate::state::World::new(), 1_000)).unwrap();
    chain.commit(Vec::new());
    let committed = chain.committed(2);
    let budget = chain.state().ivm_execution_budget();
    let archive = NativeContextArchive::open_existing(
        chain.kura(),
        budget.clone(),
        chain.kura().native_context_archive_max_bytes(),
    )
    .unwrap();
    let bytes = archive.read_exact(2, committed.block_hash()).unwrap();
    let projection: NativeExecutionProjectionV1 = norito::decode_canonical_with_limits(
        bytes.as_slice(),
        norito::canonical_decode_limits(bytes.as_slice().len()),
    )
    .unwrap();
    assert_eq!(projection.carrier_hash, committed.block_hash());
    let mut witness = ExecWitness {
        writes: projection.ordinary_writes,
        ..ExecWitness::default()
    };
    let expected = &committed.commitment().native_lanes;
    assert_eq!(
        &NativeLaneStateProof::from_witness(&witness, &budget).unwrap(),
        expected
    );
    witness.writes.push(ExecKv {
        key: b"foreign-write".to_vec(),
        value: vec![1],
    });
    let changed = NativeLaneStateProof::from_witness(&witness, &budget).unwrap();
    assert_ne!(
        &changed, expected,
        "adding an unexecuted write changes the authenticated path"
    );
    assert!(!changed.verify(
        chain.network_id(),
        2,
        committed.commitment().execution.ordinary_writes_root
    ));
}

#[test]
fn exact_sccp_delta_capture_is_funded_and_matches_the_original_overlay() {
    use crate::smartcontracts::isi::sccp::{store, test_support};
    let state = test_support::blank_state();
    let mut block = state.block(test_support::header(2));
    {
        let mut transaction = block.transaction();
        store::parameters::set(
            &mut transaction,
            Some(iroha_data_model::sccp::params::SccpParametersV1::taira_default()),
        );
        transaction.apply();
    }
    let expected = block.world.sccp_execution_write_set_bytes();
    assert!(!expected.is_empty());
    let budget = AllocationBudget::new(expected.len());
    let occupied = ChargedBuffer::<u8>::new(1, &budget).unwrap();
    let error = capture_sccp_delta(&block.world, &budget, expected.len())
        .err()
        .expect("original pool occupied");
    assert!(error.is_local_refusal());
    assert_eq!(budget.reserved_bytes(), 1);
    drop(occupied);
    let original = capture_sccp_delta(&block.world, &budget, expected.len()).unwrap();
    assert!(original.belongs_to(&budget));
    assert_eq!(original.as_slice(), expected);
    assert_eq!(budget.reserved_bytes(), expected.len());
    drop(original);
    assert_eq!(budget.reserved_bytes(), 0);
    assert!(matches!(
        capture_sccp_delta(&block.world, &budget, expected.len() - 1),
        Err(NativeContextArchiveError::Limit { .. })
    ));
    assert_eq!(budget.reserved_bytes(), 0);
}
