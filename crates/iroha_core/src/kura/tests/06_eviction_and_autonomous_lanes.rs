kura_logical_cases!(#[test] sync kura_case_0457, "cache_block_body_rejects_same_header_equal_length_wire_substitution_before_write", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8021471229d78801bd030224109d6705b89b7a4632f4893c382a029f845ae11d", "441e7e1df0bbfee4d8f311b85f8416f6917d24a013db6686883069b771ed1c0d", "b9f4db3b2f10e6d58788c042bac7bf1ff518efe16c33f07f5bb8f2ed5ff59b9e", 16 => { let (temp_dir, config) = test_config_unwrap(nonzero!(1_usize)); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let height = nonzero!(2_usize); let canonical = Arc::clone(&blocks[1]); let (_, payload_len) = advertise_required_replicas(&kura, height); assert!( kura.evict_block_bodies(payload_len) .expect("evict canonical block body") >= payload_len ); let da_path = kura.block_store.lock().da_block_path(2); let da_bytes = fs::metadata(&da_path) .expect("evicted canonical DA sidecar metadata") .len(); let total_with_da = kura .refresh_total_disk_usage_bytes() .expect("cache total usage with the evicted DA sidecar"); kura.remove_evicted_block_sidecar_for_testing(height) .expect("make canonical body remote-only"); assert!(!da_path.exists()); assert!(kura.get_block(height).is_none()); let total_without_da = kura .kura_total_disk_usage_bytes() .expect("scan total usage after remote-only test shaping"); assert_eq!(total_without_da, total_with_da.saturating_sub(da_bytes)); assert_eq!( kura.disk_usage_bytes() .expect("read cached total usage after DA-sidecar removal"), total_without_da, "the test hook must publish the exact DA removal delta" ); assert!( kura.remove_evicted_block_sidecar_for_testing(height) .is_err(), "the remote-only test hook must reject an already absent DA sidecar" ); assert_eq!( kura.refresh_total_disk_usage_bytes() .expect("scan total usage after absent-sidecar rejection"), total_without_da ); let mut substituted = canonical.as_ref().clone(); let substitute_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("substitute block key"); let substitute_signature = BlockSignature::new( 0, SignatureOf::try_from_hash(substitute_key.private_key(), substituted.hash()) .expect("sign substituted canonical header"), ); substituted .replace_signatures([substitute_signature].into_iter().collect()) .expect("replace substituted signature"); assert_eq!(substituted.header(), canonical.header()); let canonical_wire = canonical.encode_wire().expect("canonical block wire"); let substituted_wire = substituted.encode_wire().expect("substituted block wire"); assert_eq!(substituted_wire.len(), canonical_wire.len()); assert_ne!(Hash::new(&substituted_wire), Hash::new(&canonical_wire)); let total_before = kura .refresh_total_disk_usage_bytes() .expect("exact total usage before rejected cache"); assert!(matches!( kura.cache_block_body(&substituted), Err(Error::CanonicalBlockWireMismatch { height: 2 }) )); assert!(!da_path.exists(), "rejection must precede the DA write"); assert!(kura.get_block(height).is_none()); assert_eq!( kura.refresh_total_disk_usage_bytes() .expect("exact total usage after rejected cache"), total_before, "rejected wire substitution must not mutate accounting" ); kura.cache_block_body(canonical.as_ref()) .expect("the exact canonical body can be cached"); assert_eq!( std::fs::read(&da_path).expect("read canonical DA sidecar"), canonical_wire ); assert_eq!(kura.get_block(height).as_deref(), Some(canonical.as_ref())); }; #[test] sync kura_case_0458, "live_evicted_read_rejects_same_header_equal_length_da_substitution", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "caa7b87316f81b73cc5b2d63f604ff3e9163a24c850de17d1b9b86cb1a86bb63", "fd1bd8c89e651b4185ac4b7968537c845975d6c1d34ae252f7888f3b38eddc54", "cacaa421df8cc20d973c90ca7e1d5a1dba277a1915736b0f5dabfa1d91f46cfe", 9 => { let (_temp_dir, kura, _) = open_temp_test_kura("create Kura root", nonzero!(1_usize)); let blocks = store_dummy_block_arcs(&kura, 4); let height = nonzero!(2_usize); let canonical = Arc::clone(&blocks[1]); let (_, payload_len) = advertise_required_replicas(&kura, height); assert!( kura.evict_block_bodies(payload_len) .expect("evict finalized canonical body") >= payload_len ); let mut substituted = canonical.as_ref().clone(); let substitute_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("substitute block key"); substituted .replace_signatures( [BlockSignature::new( 0, SignatureOf::try_from_hash(substitute_key.private_key(), substituted.hash()) .expect("sign the unchanged canonical header"), )] .into_iter() .collect(), ) .expect("replace only the signed-block envelope signature"); let canonical_wire = canonical.encode_wire().expect("canonical complete wire"); let substituted_wire = substituted .encode_wire() .expect("substituted complete wire"); assert_eq!(substituted.header(), canonical.header()); assert_eq!(substituted_wire.len(), canonical_wire.len()); assert_ne!(Hash::new(&substituted_wire), Hash::new(&canonical_wire)); let da_path = kura.block_store.lock().da_block_path(2); std::fs::write(&da_path, substituted_wire).expect("substitute the live DA cache"); kura.block_data.lock()[1].1 = None; assert_ne!( kura.block_body_status_by_hash(canonical.hash()), Some(BlockBodyStatus::LocalSidecar), "an equal-length DA substitution must not be reported as authenticated local data" ); assert!( !kura.block_payload_available_by_hash(canonical.hash()), "an equal-length DA substitution must not satisfy local availability" ); assert!( kura.get_block(height).is_none(), "a matching header hash cannot bypass the signed complete-wire binding" ); kura.cache_block_body(canonical.as_ref()) .expect("the exact signed wire repairs the hostile cache"); assert_eq!( std::fs::read(da_path).expect("read repaired DA cache"), canonical_wire ); assert_eq!(kura.get_block(height).as_deref(), Some(canonical.as_ref())); }; #[test] sync kura_case_0459, "reopened_evicted_read_never_enters_memory_cache_or_survives_finality_loss", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "e8609df58557beabc9579545c8712e4be6e188b9cb8667fed7815b6c312e6d31", "686f82bca9fa3f9f67584da6224c3800f8786afe86c7031faa48833f85c9c86e", "a98ea101a3c4175c411b177372784759c9f49fd68c225068177ded1606255809", 16 => { let (temp_dir, small_config) = test_config("create Kura root", nonzero!(1_usize)); let (canonical, finality_bytes) = { let (kura, _) = Kura::new(&small_config, &RuntimeLaneConfig::default()).expect("open small Kura"); let blocks = store_dummy_block_arcs(&kura, 4); let canonical = Arc::clone(&blocks[1]); let height = nonzero!(2_usize); let (_, payload_len) = advertise_required_replicas(&kura, height); kura.block_data.lock()[1].1 = Some(Arc::clone(&canonical)); assert!(kura.block_data.lock()[1].1.is_some()); assert!( kura.evict_block_bodies(payload_len) .expect("evict finalized height two") >= payload_len ); assert!( kura.block_data.lock()[1].1.is_none(), "eviction publication must clear an in-memory copy of the evicted body" ); let finality_bytes = fs::read(kura.v2_finality_artifact_path(2)).expect("read exact finality record"); (canonical, finality_bytes) }; let large_config = kura_config_for_dir(&temp_dir, nonzero!(16_usize)); let (kura, _) = Kura::new(&large_config, &RuntimeLaneConfig::default()).expect("reopen large Kura"); let height = nonzero!(2_usize); assert_eq!( kura.get_block(height).as_deref(), Some(canonical.as_ref()), "the durable finality record authenticates the local DA sidecar" ); assert!( kura.block_data.lock()[1].1.is_none(), "an authenticated evicted read must remain sidecar-backed even inside the new retention window" ); assert_eq!( kura.block_body_status_by_hash(canonical.hash()), Some(BlockBodyStatus::LocalSidecar) ); let finality_path = kura.v2_finality_artifact_path(2); fs::remove_file(&finality_path).expect("delete signed finality after authenticated read"); assert_eq!( kura.block_body_status_by_hash(canonical.hash()), Some(BlockBodyStatus::Missing) ); assert!(!kura.block_payload_available_by_hash(canonical.hash())); assert!(kura.get_block(height).is_none()); assert!(kura.block_data.lock()[1].1.is_none()); fs::write(&finality_path, &finality_bytes).expect("restore exact finality record"); assert_eq!(kura.get_block(height).as_deref(), Some(canonical.as_ref())); assert!(kura.block_data.lock()[1].1.is_none()); let mut tampered_finality = finality_bytes; *tampered_finality .last_mut() .expect("finality record is non-empty") ^= 0x80; fs::write(&finality_path, &tampered_finality).expect("tamper signed finality record"); assert_eq!( kura.block_body_status_by_hash(canonical.hash()), Some(BlockBodyStatus::Missing) ); assert!(!kura.block_payload_available_by_hash(canonical.hash())); assert!(kura.get_block(height).is_none()); assert!(kura.block_data.lock()[1].1.is_none()); }; #[test] sync kura_case_0460, "store_existing_block_rejects_same_header_wire_substitution_without_index_effects", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "61ea6e73953392693e7cb44500a8241c179a0420e1404e32365d6f908085e5c7", "fca5bdaab5d2e7f51cab55d82ddeb04772ee80b6c3c08d1dd5380e6a2b8ee3fa", "fe31cae5f55036d3bbed106e4b58a7b08a4a5677af4773eb13a7e1c2f45edbec", 7 => { let kura = Kura::blank_kura_for_testing(); let canonical = store_dummy_block_arcs(&kura, 1) .pop() .expect("canonical block"); let mut substituted = canonical.as_ref().clone(); let substitute_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("substitute block key"); substituted .replace_signatures( [BlockSignature::new( 0, SignatureOf::try_from_hash(substitute_key.private_key(), substituted.hash()) .expect("sign substituted canonical header"), )] .into_iter() .collect(), ) .expect("replace substituted signature"); assert_eq!(substituted.header(), canonical.header()); assert_ne!( Kura::canonical_block_wire_hash(&substituted).expect("substituted wire hash"), Kura::canonical_block_wire_hash(&canonical).expect("canonical wire hash") ); let index_before = format!("{:?}", *kura.transaction_entrypoint_index.lock()); let merge_len_before = kura.merge_log.lock().total_entries; let total_before = kura .refresh_total_disk_usage_bytes() .expect("exact total usage before existing-body rejection"); assert!(matches!( kura.store_block(Arc::new(substituted)), Err(Error::CanonicalBlockWireMismatch { height: 1 }) )); assert_eq!( kura.get_block(nonzero!(1_usize)).as_deref(), Some(canonical.as_ref()) ); assert_eq!( format!("{:?}", *kura.transaction_entrypoint_index.lock()), index_before ); assert_eq!(kura.merge_log.lock().total_entries, merge_len_before); assert_eq!( kura.refresh_total_disk_usage_bytes() .expect("exact total usage after existing-body rejection"), total_before ); }; #[cfg(unix)] #[test] sync kura_case_0461, "evicted_existing_block_rejects_correlated_retained_wire_substitution_without_effects", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "bc17774d4f5837c1ac12aaa855e63fa3467ff1843847a8d639ed8ec2a1aa7c8a", "fd1b586301e130b33cd4b53a2498da15946180b1920bb7ed66de7c23a9fdffca", "5ae85e3618713000944af3c5862e1a6b6dfda88ebb62555d24c9611960f77d4c", "75eb6a35002da56d117d0ecc0186928736b0e62c1533f2c2f61c27d0aaa7c139", 13 => { let (temp_dir, kura, _) = open_temp_test_kura("create Kura root", nonzero!(1_usize)); let blocks = store_dummy_block_arcs(&kura, 4); let canonical = Arc::clone(&blocks[1]); let height = nonzero!(2_usize); let (_, payload_len) = advertise_required_replicas(&kura, height); assert!( kura.evict_block_bodies(payload_len) .expect("evict finalized canonical body") >= payload_len ); kura.remove_evicted_block_sidecar_for_testing(height) .expect("make finalized body remote-only"); let mut substituted = canonical.as_ref().clone(); let substitute_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("substitute block key"); substituted .replace_signatures( [BlockSignature::new( 0, SignatureOf::try_from_hash(substitute_key.private_key(), substituted.hash()) .expect("sign unchanged canonical header"), )] .into_iter() .collect(), ) .expect("replace only the signed-block envelope signature"); assert_eq!(substituted.header(), canonical.header()); let substituted_wire_hash = Kura::canonical_block_wire_hash(&substituted).expect("substituted wire hash"); assert_ne!( substituted_wire_hash, Kura::canonical_block_wire_hash(canonical.as_ref()).expect("canonical wire hash") ); let retained_path = kura.retained_block_record_path(2); let retained_bytes = fs::read(&retained_path).expect("read retained block record"); let mut retained_input = retained_bytes.as_slice(); let mut retained = KuraRetainedBlockRecord::decode_all(&mut retained_input) .expect("decode retained block record"); retained.executed_block_wire_hash = substituted_wire_hash; fs::write(&retained_path, retained.encode()) .expect("correlate unsigned retained hash with substituted wire"); let enforced_before = kura .refresh_disk_usage_bytes() .expect("refresh enforced usage before rejection"); let total_before = kura .disk_usage_bytes() .expect("read total usage before rejection"); let files_before = snapshot_regular_test_tree(temp_dir.path()); let block_data_before = kura.block_data.lock().clone(); let block_height_index_before = kura.block_height_index.lock().clone(); let transaction_index_before = format!("{:?}", *kura.transaction_entrypoint_index.lock()); let merge_carrier_index_before = format!("{:?}", *kura.merge_carrier_index.lock()); let merge_entries_before = kura.merge_log.lock().total_entries; assert!(matches!( kura.store_block(Arc::new(substituted)), Err(Error::V2FinalityExecutedBlockWireHashMismatch { height: 2 }) )); assert_eq!( kura.block_data.lock().as_slice(), block_data_before.as_slice() ); assert_eq!(&*kura.block_height_index.lock(), &block_height_index_before); assert_eq!( format!("{:?}", *kura.transaction_entrypoint_index.lock()), transaction_index_before ); assert_eq!( format!("{:?}", *kura.merge_carrier_index.lock()), merge_carrier_index_before ); assert_eq!(kura.merge_log.lock().total_entries, merge_entries_before); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), files_before); assert_eq!( kura.kura_disk_usage_bytes() .expect("scan enforced usage after rejection"), enforced_before ); assert_eq!( kura.kura_total_disk_usage_bytes() .expect("scan total usage after rejection"), total_before ); assert_eq!( kura.disk_usage_bytes() .expect("read cached total usage after rejection"), total_before ); }; #[cfg(unix)] #[test] sync kura_case_0462, "evicted_existing_exact_block_requires_finality_without_effects", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "bc17774d4f5837c1ac12aaa855e63fa3467ff1843847a8d639ed8ec2a1aa7c8a", "2aa07caf9ba432d4c5ee46e8e66139412e26d06babb354c9d0d450fd62f432d6", "e4f4dd83f70611f68215b830d5beed5cfbfe5c0aa0d3b70fe8e52ea0bda5a52d", "c321e4f5302f4e12adae95fe0b224ed7844831452db47198cb6bbf5d9135de0d", 12 => { let (temp_dir, kura, _) = open_temp_test_kura("create Kura root", nonzero!(1_usize)); let blocks = store_dummy_block_arcs(&kura, 4); let canonical = Arc::clone(&blocks[1]); let height = nonzero!(2_usize); let (_, payload_len) = advertise_required_replicas(&kura, height); assert!( kura.evict_block_bodies(payload_len) .expect("evict finalized canonical body") >= payload_len ); kura.remove_evicted_block_sidecar_for_testing(height) .expect("make finalized body remote-only"); fs::remove_file(kura.v2_finality_artifact_path(2)) .expect("delete signed finality while retaining the unsigned record"); assert!(kura.retained_block_record_path(2).is_file()); let enforced_before = kura .refresh_disk_usage_bytes() .expect("refresh enforced usage before rejection"); let total_before = kura .disk_usage_bytes() .expect("read total usage before rejection"); let files_before = snapshot_regular_test_tree(temp_dir.path()); let block_data_before = kura.block_data.lock().clone(); let block_height_index_before = kura.block_height_index.lock().clone(); let transaction_index_before = format!("{:?}", *kura.transaction_entrypoint_index.lock()); let merge_carrier_index_before = format!("{:?}", *kura.merge_carrier_index.lock()); let merge_entries_before = kura.merge_log.lock().total_entries; assert!(matches!( kura.store_block(Arc::clone(&canonical)), Err(Error::MissingV2FinalityArtifact { height: 2 }) )); assert_eq!( kura.block_data.lock().as_slice(), block_data_before.as_slice() ); assert_eq!(&*kura.block_height_index.lock(), &block_height_index_before); assert_eq!( format!("{:?}", *kura.transaction_entrypoint_index.lock()), transaction_index_before ); assert_eq!( format!("{:?}", *kura.merge_carrier_index.lock()), merge_carrier_index_before ); assert_eq!(kura.merge_log.lock().total_entries, merge_entries_before); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), files_before); assert_eq!( kura.kura_disk_usage_bytes() .expect("scan enforced usage after rejection"), enforced_before ); assert_eq!( kura.kura_total_disk_usage_bytes() .expect("scan total usage after rejection"), total_before ); assert_eq!( kura.disk_usage_bytes() .expect("read cached total usage after rejection"), total_before ); }; #[cfg(unix)] #[test] sync kura_case_0463, "hash_only_existing_block_rejects_correlated_unsigned_retained_wire_without_effects", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "bc17774d4f5837c1ac12aaa855e63fa3467ff1843847a8d639ed8ec2a1aa7c8a", "cdbba9e60c7752003172ee76cde778907f112a95245c0ad4d385d1127d436499", "29c3cc2f2da9d112cab48367e22919b302498850e8b5065517519b8920026b05", "908fdfbab3ec23de70aa3ccda0a7a2300aa8b9681065c9e77ae6a19139775527", 14 => { let (temp_dir, kura, _) = open_temp_test_kura("create Kura root", nonzero!(1_usize)); let canonical = store_dummy_block_arcs(&kura, 1) .pop() .expect("canonical block"); let height = nonzero!(1_usize); let blocks_dir = kura.active_blocks_dir.lock().clone(); kura.persist_retained_block_record(&blocks_dir, canonical.hash(), canonical.as_ref()) .expect("persist unsigned retained record"); kura.force_hash_only_block_for_testing(height) .expect("convert canonical height to authenticated hash-only shape"); let mut substituted = canonical.as_ref().clone(); let substitute_key = KeyPair::try_random_with_algorithm(Algorithm::Ed25519).expect("substitute block key"); substituted .replace_signatures( [BlockSignature::new( 0, SignatureOf::try_from_hash(substitute_key.private_key(), substituted.hash()) .expect("sign unchanged canonical header"), )] .into_iter() .collect(), ) .expect("replace only the signed-block envelope signature"); assert_eq!(substituted.header(), canonical.header()); let substituted_wire_hash = Kura::canonical_block_wire_hash(&substituted).expect("substituted wire hash"); assert_ne!( substituted_wire_hash, Kura::canonical_block_wire_hash(canonical.as_ref()).expect("canonical wire hash") ); let retained_path = kura.retained_block_record_path(1); let retained_bytes = fs::read(&retained_path).expect("read retained block record"); let mut retained_input = retained_bytes.as_slice(); let mut retained = KuraRetainedBlockRecord::decode_all(&mut retained_input) .expect("decode retained block record"); retained.executed_block_wire_hash = substituted_wire_hash; fs::write(&retained_path, retained.encode()) .expect("correlate unsigned retained hash with substituted wire"); assert!(!kura.v2_finality_artifact_path(1).exists()); let enforced_before = kura .refresh_disk_usage_bytes() .expect("refresh enforced usage before rejection"); let total_before = kura .disk_usage_bytes() .expect("read total usage before rejection"); let files_before = snapshot_regular_test_tree(temp_dir.path()); let block_data_before = kura.block_data.lock().clone(); let block_height_index_before = kura.block_height_index.lock().clone(); let transaction_index_before = format!("{:?}", *kura.transaction_entrypoint_index.lock()); let merge_carrier_index_before = format!("{:?}", *kura.merge_carrier_index.lock()); let merge_entries_before = kura.merge_log.lock().total_entries; let hash_only_prefix_before = kura.hard_fork_hash_only_block_count.load(Ordering::Acquire); assert!(matches!( kura.store_block(Arc::new(substituted)), Err(Error::MissingV2FinalityArtifact { height: 1 }) )); assert_eq!( kura.block_data.lock().as_slice(), block_data_before.as_slice() ); assert_eq!(&*kura.block_height_index.lock(), &block_height_index_before); assert_eq!( format!("{:?}", *kura.transaction_entrypoint_index.lock()), transaction_index_before ); assert_eq!( format!("{:?}", *kura.merge_carrier_index.lock()), merge_carrier_index_before ); assert_eq!(kura.merge_log.lock().total_entries, merge_entries_before); assert_eq!( kura.hard_fork_hash_only_block_count.load(Ordering::Acquire), hash_only_prefix_before ); assert_eq!(snapshot_regular_test_tree(temp_dir.path()), files_before); assert_eq!( kura.kura_disk_usage_bytes() .expect("scan enforced usage after rejection"), enforced_before ); assert_eq!( kura.kura_total_disk_usage_bytes() .expect("scan total usage after rejection"), total_before ); assert_eq!( kura.disk_usage_bytes() .expect("read cached total usage after rejection"), total_before ); }; #[test] sync kura_case_0464, "cache_block_body_rejects_wrong_rehydrated_hash", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "50c3c7eaceaca944b65713e0810260210a63fbf34df24f1a88cdb0b962600a33", "3933c884be9aba0153d1b007fa77cbc90b8c948b7961f1ea748bb4f8024c998c", "00ccaaa6e2a4f78194d00fe6503df87eec13e5a481b122546034c214906e1b8a", 4 => { let temp_dir = TempDir::new().unwrap(); populate_store(&temp_dir, 4); let config = kura_config_for_dir(&temp_dir, NonZeroUsize::new(1).expect("non-zero")); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let height = nonzero!(2_usize); let block_hash = kura .get_block_hash(height) .expect("canonical block hash before eviction"); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); let conflicting: SignedBlock = ValidBlock::new_dummy_and_modify_header(checked_keypair().private_key(), |header| { header.set_height(nonzero!(2_u64)); header.set_view_change_index(header.view_change_index().saturating_add(1)); }) .into(); let conflicting_hash = conflicting.hash(); assert_ne!(block_hash, conflicting_hash); let err = kura .cache_block_body(&conflicting) .expect_err("wrong rehydrated body must be rejected"); assert!(matches!( err, Error::BlockHeightConflict { height: 2, expected, actual, } if expected == block_hash && actual == conflicting_hash )); let da_path = { let store = kura.block_store.lock(); store.da_block_path(2) }; assert!( da_path.exists(), "rejecting a conflicting body must not remove the existing DA sidecar" ); assert!( kura.get_block(height).is_some(), "the canonical sidecar should remain readable after rejecting the wrong body" ); }; #[test] sync kura_case_0465, "cache_block_body_rejects_height_gap_before_sidecar_write", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "54d64cdb26fdd532098f2ae55ebeda5aa2537418d4fcf04da24e533972b61a2c", "7c051e63bfb16fcc99027c486cc847257d4db13c3d5870609805e3e37f75dd0f", "fa703c80cd9316242caa5ede0265e1b1950c714255fbe9151e5883eaea2a41e5", 3 => { let kura = Kura::blank_kura_for_testing(); let block: SignedBlock = ValidBlock::new_dummy(checked_keypair().private_key()).into(); let height = block.header().height().get(); let da_path = { let store = kura.block_store.lock(); store.da_block_path(height) }; let err = kura .cache_block_body(&block) .expect_err("non-durable block body must not be cached"); assert!(matches!( err, Error::BlockHeightGap { expected_next_height: 1, actual_height, } if actual_height == height )); assert!( !da_path.exists(), "height-gap body must not be written into the sidecar cache" ); assert_eq!(kura.blocks_count(), 0); }; #[test] sync kura_case_0466, "cache_block_body_rejects_length_mismatch", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "57a22a3eea6bf05779bfb333b40d00c2d06de94b4ccb1712784aee44162ea745", "3c37d9bad0cafe6307b692fa1c08bad20d7103c5e712cc54718579bbc313f224", "69c55cffc88f24c16f4752aa90fa65cfac04d5152a3ef3e7aa4a3e3614f29b2a", 2 => { let temp_dir = TempDir::new().unwrap(); populate_store(&temp_dir, 4); let config = kura_config_for_dir(&temp_dir, NonZeroUsize::new(1).expect("non-zero")); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let height = nonzero!(2_usize); let block = kura .get_block(height) .expect("inline block before eviction"); advertise_required_replicas(&kura, height); let (evict_len, _) = evict_second_test_block_body(&kura); { let mut store = kura.block_store.lock(); let tampered_len = evict_len.saturating_add(1); store .write_block_index(1, EVICTED_BLOCK_START, tampered_len) .expect("tamper evicted block length"); } let err = kura .cache_block_body(block.as_ref()) .expect_err("length mismatch must be rejected"); assert!(matches!( err, Error::CorruptedBlockRange { start: EVICTED_BLOCK_START, length, data_len, } if length == evict_len && data_len == evict_len.saturating_add(1) )); let da_path = { let store = kura.block_store.lock(); store.da_block_path(2) }; assert!( da_path.exists(), "length-mismatched recache must not remove the existing DA sidecar" ); }; #[test] sync kura_case_0467, "evicted_remote_body_rehydrates_after_restart_and_new_adverts", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "1a229e5e56f9233203af74ac7ca9c6d0cdd1160638fb255fecee5dd7aafb04ae", "f1d6011719f707c7fb55a2288866696e8a3d05600a24529c0f167d14514421a6", "d143c056246973ae681b8add408529ae99743c21406ad4913d00b79ebdd6dddb", 5 => { let (_temp_dir, config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); let height = nonzero!(2_usize); let (block, block_hash) = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let block = Arc::clone(&blocks[1]); let block_hash = block.hash(); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); { let store = kura.block_store.lock(); store .remove_da_block_file(height.get() as u64) .expect("remove sidecar to exercise remote-only restart"); } assert!( kura.get_block(height).is_none(), "evicted remote body should not be readable before rehydrate" ); (block, block_hash) }; let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura reopen"); assert_eq!( kura.get_durable_block_hash(height), Some(block_hash), "durable hash metadata should survive restart" ); assert_eq!( kura.block_body_status_by_hash(block_hash), Some(BlockBodyStatus::Missing), "remote-only body needs fresh replica evidence after restart" ); advertise_required_replicas(&kura, height); assert_eq!( kura.block_body_status_by_hash(block_hash), Some(BlockBodyStatus::RemoteOnly { replicas: EVICTION_REQUIRED_REPLICAS.get() }) ); kura.cache_block_body(block.as_ref()) .expect("cache block after fresh adverts"); let rehydrated = kura.get_block(height).expect("rehydrated block"); assert_eq!(rehydrated.hash(), block_hash); }; #[test] sync kura_case_0468, "fast_init_preserves_remote_only_metadata_after_restart", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "cd43af165db2b6e0d79ea01527cc25ce6ea60d5d65233a406cea4e79e432e9f8", "a7178dc17a96aa2359f8ee67b646b13f0e2c2a01a54ace45e0a60f8a21e8869d", "8c5cdabe5218ba36fe92cffe873bdf1567b336f7a262bda9217cdd6c75396f17", 3 => { let (_temp_dir, mut config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); config.init_mode = InitMode::Fast; let height = nonzero!(2_usize); let block_hash = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let block_hash = blocks[1].hash(); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); { let store = kura.block_store.lock(); store .remove_da_block_file(height.get() as u64) .expect("remove sidecar to preserve remote-only fixture"); } block_hash }; let (kura, block_count) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("fast reopen"); assert_eq!(block_count.0, 4); assert_eq!( kura.get_durable_block_hash(height), Some(block_hash), "fast init should preserve hash metadata for remote-only blocks" ); assert_eq!( kura.block_body_status_by_hash(block_hash), Some(BlockBodyStatus::Missing), "fresh process has no replica evidence for the remote-only body yet" ); }; #[test] sync kura_case_0469, "strict_init_prunes_remote_only_tail_without_hash_metadata", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "786e32fd6066279067fd1c8eb33920a4e413cb3816dc56ed1c309d1d67395b2c", "7d4379774f2e837b4838305b3612ef993ea834ed53899e99bfd47728303d01df", "1b6892278f44ea9a8e79309182788ee1f97d5d21182ce26cb9e1c3ba55047c62", 5 => { let (temp_dir, config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); let height = nonzero!(2_usize); let block_hash = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let block_hash = blocks[1].hash(); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); { let store = kura.block_store.lock(); store .remove_da_block_file(height.get() as u64) .expect("remove sidecar to preserve remote-only fixture"); } assert_eq!(kura.get_durable_block_hash(height), Some(block_hash)); block_hash }; let hashes_path = primary_blocks_dir(&temp_dir).join(HASHES_FILE_NAME); let hashes_file = std::fs::OpenOptions::new() .write(true) .open(&hashes_path) .expect("open hashes file"); hashes_file .set_len(SIZE_OF_BLOCK_HASH) .expect("truncate hashes below index height"); assert!(matches!( Kura::new(&config, &RuntimeLaneConfig::default()), Err(Error::FinalizedV2BlockMutation { rewrite_from_height: 2, finalized_height: 2, }) )); let mut store = BlockStore::new(&primary_blocks_dir(&temp_dir)); assert_eq!( store .read_commit_marker() .expect("read unchanged durable marker") .map(|marker| marker.count), Some(4), "strict startup must not truncate a suffix covered by durable finality" ); assert_eq!( store.read_hashes_count().expect("read truncated fixture"), 1 ); assert!( Kura::v2_finality_artifact_path_for(&primary_blocks_dir(&temp_dir), 2).is_file(), "failed startup must retain the finality evidence that blocked truncation" ); let _ = block_hash; }; #[test] sync kura_case_0470, "malformed_sidecar_status_is_missing_without_fresh_adverts", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "69a33937b18f1a421f8b3cd5a3a281b559babd9fac6162dc861db765a0e4340a", "9dda614d8c68268332d5539eb4978f4209ea00f071ff88176040b1e6820d0ff3", "53bb5c1736e58adaa26f785d5d03fe6ac5aae094c5c93bea5dade5c6655a4b73", 3 => { let (_temp_dir, config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); let height = nonzero!(2_usize); let (block_hash, da_path) = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let block = Arc::clone(&blocks[1]); let block_hash = block.hash(); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); kura.cache_block_body(block.as_ref()) .expect("cache rehydrated block"); let da_path = { let store = kura.block_store.lock(); store.da_block_path(2) }; (block_hash, da_path) }; fs::write(&da_path, b"short").expect("corrupt local sidecar length"); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura reopen"); assert_eq!( kura.get_durable_block_hash(height), Some(block_hash), "corrupted sidecar should not erase durable hash metadata" ); assert_eq!( kura.block_body_status_by_hash(block_hash), Some(BlockBodyStatus::Missing), "bad local sidecar without fresh adverts should be treated as unavailable" ); assert!( !kura.block_payload_available_by_hash(block_hash), "malformed sidecar must not count as local payload availability" ); }; #[test] sync kura_case_0471, "strict_init_removes_malformed_sidecar_with_matching_length", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ade90218ba34f405bf1371bd7b8a20270f04c2a08341842adc5997281a806dd6", "dde749990acf33ae4362e3c973477d1ad2bc192bc42a73c82a82aea3bc2e4956", "299863505d7221aa0e4095651932ff087d3185526fbaae2e660f1721d3b50d1d", 8 => { let (_temp_dir, config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); let height = nonzero!(2_usize); let (block_hash, da_path) = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let block = Arc::clone(&blocks[1]); let block_hash = block.hash(); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); kura.cache_block_body(block.as_ref()) .expect("cache rehydrated block"); let da_path = { let store = kura.block_store.lock(); store.da_block_path(2) }; let mut payload = read_test_file(&da_path, "read local sidecar"); assert!( payload.len() > 1, "stored block frame should include a header" ); let original_len = payload.len(); payload[1] = payload[1].wrapping_add(1); fs::write(&da_path, &payload).expect("corrupt local sidecar"); assert_eq!( file_size(&da_path, "sidecar metadata"), original_len as u64, "test corruption must preserve payload length" ); (block_hash, da_path) }; let (kura, block_count) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("strict reopen"); assert_eq!( block_count.0, 4, "malformed sidecar cache must not truncate canonical hash metadata" ); assert_eq!(kura.get_durable_block_hash(height), Some(block_hash)); assert!( !da_path.exists(), "strict init should remove malformed local sidecar cache files" ); assert_eq!( kura.block_body_status_by_hash(block_hash), Some(BlockBodyStatus::Missing) ); assert!(!kura.block_payload_available_by_hash(block_hash)); assert!( kura.get_block(height).is_none(), "removed malformed sidecar should not be readable until rehydrated" ); }; #[test] sync kura_case_0472, "strict_init_rejects_conflicting_sidecar_hash_without_rewriting_chain", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2c747d69827a332ab8d443484a9232a62e2a1e0de1cc89242a9c1d13981449a5", "3aa8855c364c1c3d399ba04f8e7beb3bb091215ab110330427c630ae52cbd7c7", "1c99fa36191d915c019c5139fe9b2db1c076cf3afb645466401dadc1f9079c66", 7 => { let (temp_dir, config) = test_config_unwrap(NonZeroUsize::new(1).expect("non-zero")); let height = nonzero!(2_usize); let (canonical_hash, conflicting_hash, da_path) = { let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let blocks = store_dummy_block_arcs(&kura, 4); let genesis_hash = blocks[0].hash(); let canonical_hash = blocks[1].hash(); advertise_required_replicas(&kura, height); let evict_len = { let mut store = kura.block_store.lock(); store.read_block_index(1).expect("block index").length }; kura.evict_block_bodies(evict_len) .expect("evict block bodies"); let conflicting: SignedBlock = ValidBlock::new_dummy_and_modify_header(checked_keypair().private_key(), |header| { header.set_height(nonzero!(2_u64)); header.set_prev_block_hash(Some(genesis_hash)); header.set_view_change_index(header.view_change_index().saturating_add(1)); }) .into(); let conflicting_hash = conflicting.hash(); assert_ne!(canonical_hash, conflicting_hash); let (frame, _versioned) = conflicting .canonical_wire() .expect("encode conflicting sidecar") .into_parts(); let da_path = { let store = kura.block_store.lock(); store .write_da_block_bytes(2, &frame) .expect("write conflicting DA sidecar"); store.da_block_path(2) }; assert!(da_path.exists()); (canonical_hash, conflicting_hash, da_path) }; let (kura, block_count) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("strict reopen"); assert_eq!( block_count.0, 4, "conflicting sidecar cache must not truncate the canonical chain" ); assert_eq!(kura.get_durable_block_hash(height), Some(canonical_hash)); assert_ne!(kura.get_durable_block_hash(height), Some(conflicting_hash)); assert!( !da_path.exists(), "strict init should remove local sidecars whose hash conflicts with Kura metadata" ); assert_eq!( kura.block_body_status_by_hash(canonical_hash), Some(BlockBodyStatus::Missing) ); }; #[test] sync kura_case_0473, "block_payload_available_by_hash_requires_local_body_after_eviction", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "aced783a081c57742f8210531de19c3b3e616c181e7026176eafdb67ca1e2800", "802d62bc99f29f25f1be27ed687a23330fc8cc8936e8f0231242b8293195e708", "6363bb74e53644507d92fef403c8eac53a5145076b8d7885268a8e10ddb0b750", 4 => { let temp_dir = TempDir::new().unwrap(); populate_store(&temp_dir, 4); let (kura, _) = open_test_kura(&temp_dir, nonzero!(1_usize)); let height = nonzero!(2_usize); let block = kura .get_block(height) .expect("inline block before eviction"); let (block_hash, _) = advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); let da_path = { let store = kura.block_store.lock(); store.da_block_path(2) }; assert!(da_path.exists(), "eviction should create a DA sidecar"); assert!( kura.block_payload_available_by_hash(block_hash), "DA-sidecar-backed payloads are locally available" ); kura.cache_block_body(block.as_ref()) .expect("cache rehydrated block"); assert!( kura.block_payload_available_by_hash(block_hash), "payload should be available when local sidecar cache exists" ); std::fs::remove_file(&da_path).expect("remove DA payload"); assert!( !kura.block_payload_available_by_hash(block_hash), "payload should be unavailable after DA payload removal" ); }; #[test] sync kura_case_0474, "evicted_blocks_survive_restart", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "ad8d60b6f1d582d1ba8c39fccd0b4b45f8d1aaddf7f7c031ed61a33fac0a69d3", "5fa7fcd3d432dfcf747633eec91e7f52182663715fa3d2be550d082034d1bdf0", "7756dcec8c7a69af0fb47dddb8d41b07536dc969689de7028327695e0adf8d14", 1 => { let temp_dir = TempDir::new().unwrap(); populate_store(&temp_dir, 4); let config = kura_config_for_dir(&temp_dir, nonzero!(1_usize)); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura init"); let height = NonZeroUsize::new(2).expect("non-zero"); let block = kura .get_block(height) .expect("inline block before eviction"); advertise_required_replicas(&kura, height); let _ = evict_second_test_block_body(&kura); kura.cache_block_body(block.as_ref()) .expect("cache rehydrated block"); drop(kura); let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).expect("kura reopen"); let expected_hash = kura.get_block_hash(height).expect("hash available"); let block = kura .get_block(height) .expect("rehydrated block after restart"); assert_eq!(block.hash(), expected_hash); }; #[test] sync kura_case_0475, "deep_history_get_block_uses_cached_bytes", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "d12bc742e62d0e7530142e14a2e1a0d514a39f74789e19270cbd4ce6af676923", "4c1a311e57dc15a927467d3c2039688150d4de5aec169b5a058524ccaa198e74", "d32cf55cf743cbff8bd6668a64311a851897bdd9e0b01d27f6288e26d074d978", 3 => { const BLOCK_COUNT: usize = 192; let temp_dir = TempDir::new().unwrap(); let mut store = new_block_store(&temp_dir); store.create_files_if_they_do_not_exist().unwrap(); let mut blocks = DummyBlocks::new(); let mut expected_hashes = Vec::with_capacity(BLOCK_COUNT); for _ in 0..BLOCK_COUNT { let block = blocks.next(); expected_hashes.push(block.hash()); store.append_block_to_chain(block.as_ref()).unwrap(); } drop(store); let (kura, _) = open_test_kura(&temp_dir, nonzero!(16_usize)); let heights: Vec<_> = (1..=BLOCK_COUNT) .map(|height| NonZeroUsize::new(height).expect("nonzero height")) .collect(); for _ in 0..3 { for (idx, height) in heights.iter().enumerate() { let block = kura .get_block(*height) .unwrap_or_else(|| panic!("block missing at height {height}")); assert_eq!(block.hash(), expected_hashes[idx]); } } let store_guard = kura.block_store.lock(); let mirror = store_guard .data_mmap .as_ref() .expect("expected data mirror to be primed"); assert_eq!( mirror.kind(), MemoryMirrorKind::MemoryMapped, "expected data mirror to use a memory-mapped backend" ); let mapped_len = mirror.len(); assert_eq!( u64::try_from(mapped_len).expect("mirror length fits in u64"), store_guard.data_mmap_len, "data mirror length should match recorded length" ); }; #[test] sync kura_case_0476, "debug_output_new_blocks_writes_jsonl", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "2f507a7014cb58353e322eb1a2514671d13b3d33e7422934aa44fea5d015613e", "d4914d911cc04dabd6c15c30d0ba4b9c31ae318c26a26a319a0bc9319ceda0d1", "981aa96bf8b9ff3eaa12bcf01753f15616e163fb6a29d64087008827ea2f310f", 1 => { let temp_dir = TempDir::new().expect("temp dir"); let rt = tokio::runtime::Runtime::new().expect("runtime"); let mut config = kura_config_for_dir(&temp_dir, BLOCKS_IN_MEMORY); config.debug_output_new_blocks = true; let (kura, _) = Kura::new(&config, &RuntimeLaneConfig::default()).unwrap(); kura.bind_local_peer_id(checked_peer_id()) .expect("bind local peer before Kura start"); let _handle = { let _rt_guard = rt.enter(); Kura::start(kura.clone(), ShutdownSignal::new()) }; let block = DummyBlocks::new().next(); kura.store_block(Arc::clone(&block)).expect("store block"); wait_for_block_hash(&kura, 1, block.hash()); let blocks_dir = RuntimeLaneConfig::default() .primary() .blocks_dir(temp_dir.path()); let dump_path = blocks_dir.join("blocks.jsonl"); let contents = fs::read_to_string(&dump_path).expect("read debug block dump"); let mut lines = contents.lines(); let first = lines.next().expect("first JSON line"); assert!(lines.next().is_none(), "expected one JSON line"); let _: norito::json::Value = norito::json::from_slice(first.as_bytes()).expect("valid JSON line"); });

#[allow(clippy::too_many_lines)]
fn create_blocks(rt: &tokio::runtime::Runtime, temp_dir: &TempDir) -> Vec<CommittedBlock> {
    let mut blocks = Vec::new();

    let (leader_public_key, leader_private_key) =
        checked_keypair_with_algorithm(Algorithm::BlsNormal).into_parts();
    let peer_id = PeerId::new(leader_public_key.clone());
    let topology = Topology::new(vec![peer_id]);
    let topology_entries = vec![GenesisTopologyEntry::new(
        PeerId::new(leader_public_key.clone()),
        bls_normal_pop_prove(&leader_private_key).expect("generate BLS PoP"),
    )];

    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");

    let (genesis_id, genesis_key_pair) = gen_account_in("genesis");
    let genesis_domain_id = DomainId::try_new("genesis", "universal").expect("Valid");
    let genesis_domain = Domain::new(genesis_domain_id.clone()).build(&genesis_id);
    let genesis_account = Account::new(genesis_id.clone()).build(&genesis_id);
    let (account_id, account_keypair) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("Valid");
    let domain = Domain::new(domain_id.clone()).build(&genesis_id);
    let account = Account::new(account_id.clone()).build(&genesis_id);

    let live_query_store = {
        let _rt_guard = rt.enter();
        LiveQueryStore::start_test()
    };

    let (kura, block_count) = open_test_kura(&temp_dir, BLOCKS_IN_MEMORY);
    assert_eq!(block_count.0, 0);

    let state = State::new(
        World::with([domain, genesis_domain], [account, genesis_account], []),
        Arc::clone(&kura),
        live_query_store,
    );
    let genesis_validator = ManifestValidatorBinding {
        validator: genesis_id.clone(),
        peer_id: PeerId::new(genesis_key_pair.public_key().clone()),
        torii_url: None,
    };
    let lane_manifest = LaneManifestStatus {
        lane: LaneId::SINGLE,
        alias: "default".to_owned(),
        dataspace: DataSpaceId::UNIVERSAL,
        visibility: LaneVisibility::Public,
        storage: LaneStorageProfile::FullReplica,
        governance: Some("genesis".to_owned()),
        manifest_path: Some(temp_dir.path().join("lane-0-manifest.json")),
        governance_rules: Some(GovernanceRules {
            validators: vec![genesis_id.clone()],
            validator_bindings: vec![genesis_validator],
            ..GovernanceRules::default()
        }),
        privacy_commitments: Vec::new(),
    };
    state.install_lane_manifests(&Arc::new(LaneManifestRegistry::from_statuses(
        BTreeMap::from([(LaneId::SINGLE, lane_manifest)]),
    )));

    let genesis = GenesisBuilder::new_without_executor(chain_id.clone(), "ivm/libs/not/installed")
        .set_topology(topology_entries)
        .build_and_sign(&genesis_key_pair)
        .expect("genesis block should be built");

    {
        let mut state_block = state.block(genesis.0.header());
        let time_source = TimeSource::new_system();
        let block_genesis = ValidBlock::validate_with_events(
            genesis.0.clone(),
            &topology,
            &genesis_id,
            &time_source,
            &mut state_block,
            |_| {},
        )
        .unpack(|_| {})
        .unwrap()
        .commit_unchecked()
        .unpack(|_| {});
        let _events =
            state_block.apply_without_execution(&block_genesis, topology.as_ref().to_owned());
        state_block.commit().unwrap();
        blocks.push(block_genesis.clone());
        kura.store_block(block_genesis.clone())
            .expect("store genesis block");
        wait_for_block_hash(&kura, 1, block_genesis.as_ref().hash());
    }

    let (max_clock_drift, tx_limits) = {
        let view = state.view();
        let params = view.world.parameters.get();
        (params.sumeragi().max_clock_drift(), params.transaction())
    };
    let tx1 = TransactionBuilder::new(
        *state.network_id_ref(),
        account_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "msg1".to_string())])
    .sign(account_keypair.private_key());

    let tx2 = TransactionBuilder::new(
        *state.network_id_ref(),
        account_id,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "msg2".to_string())])
    .sign(account_keypair.private_key());
    let crypto_cfg = state.crypto();
    let tx1 = AcceptedTransaction::accept(
        tx1,
        state.network_id_ref(),
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .unwrap();
    let tx2 = AcceptedTransaction::accept(
        tx2,
        state.network_id_ref(),
        max_clock_drift,
        tx_limits,
        crypto_cfg.as_ref(),
    )
    .unwrap();

    {
        let unverified_block = BlockBuilder::new(vec![tx1.clone()])
            .chain(0, state.view().latest_block().as_deref())
            .sign(&leader_private_key)
            .unpack(|_| {});

        let mut state_block = state.block(unverified_block.header());
        let block = unverified_block
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .commit_unchecked()
            .unpack(|_| {});
        let _events = state_block.apply_without_execution(&block, topology.as_ref().to_owned());
        state_block.commit().unwrap();
        let block_hash = block.as_ref().hash();
        blocks.push(block.clone());
        kura.store_block(block).expect("store block");
        wait_for_block_hash(&kura, 2, block_hash);
    }

    {
        let unverified_block_soft_fork = BlockBuilder::new(vec![tx1])
            .chain(1, Some(&genesis.0))
            .sign(&leader_private_key)
            .unpack(|_| {});

        let mut state_block = state.block_and_revert(unverified_block_soft_fork.header());
        let block_soft_fork = unverified_block_soft_fork
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .commit_unchecked()
            .unpack(|_| {});
        let _events =
            state_block.apply_without_execution(&block_soft_fork, topology.as_ref().to_owned());
        state_block.commit().unwrap();
        let soft_fork_hash = block_soft_fork.as_ref().hash();
        blocks.push(block_soft_fork.clone());
        kura.replace_top_block(block_soft_fork)
            .expect("replace top block");
        wait_for_block_hash(&kura, 2, soft_fork_hash);
    }

    {
        let unverified_block_next = BlockBuilder::new(vec![tx2])
            .chain(0, state.view().latest_block().as_deref())
            .sign(&leader_private_key)
            .unpack(|_| {});

        let mut state_block = state.block(unverified_block_next.header());
        let block_next = unverified_block_next
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .commit_unchecked()
            .unpack(|_| {});
        let _events =
            state_block.apply_without_execution(&block_next, topology.as_ref().to_owned());
        state_block.commit().unwrap();
        let next_hash = block_next.as_ref().hash();
        blocks.push(block_next.clone());
        kura.store_block(block_next).expect("store block");
        wait_for_block_hash(&kura, 3, next_hash);
    }

    {
        let expected_count = kura.blocks_count() as u64;
        let mut store = kura.block_store.lock();
        store
            .flush_pending_fsync(true)
            .expect("flush pending block data for strict reload");
        let durable = store
            .read_durable_index_count()
            .expect("read durable block count");
        assert_eq!(
            durable, expected_count,
            "durable block count should match in-memory block count before reload"
        );
    }

    blocks
}

struct DummyBlocks {
    blocks: Vec<Arc<SignedBlock>>,
}

impl DummyBlocks {
    fn new() -> Self {
        Self {
            blocks: <_>::default(),
        }
    }

    fn next(&mut self) -> Arc<SignedBlock> {
        let tx = {
            let builder = TransactionBuilder::new(
                test_network_id(b"test"),
                SAMPLE_GENESIS_ACCOUNT_ID.to_owned(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            );

            let tx = if self.blocks.is_empty() {
                builder.with_instructions([Upgrade::new(Executor::new(
                    IvmBytecode::from_compiled(vec![]),
                ))])
            } else {
                builder.with_instructions([Log::new(Level::INFO, "test".to_owned())])
            }
            .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());

            AcceptedTransaction::new_unchecked(Cow::Owned(tx))
        };

        let prev = self.blocks.last().cloned();
        let mut block: SignedBlock = BlockBuilder::new(vec![tx])
            .chain(0, prev.as_ref().map(AsRef::as_ref))
            .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key())
            .unpack(|_| {})
            .into();

        // `DummyBlocks` is the generic canonical-storage fixture.  Retain
        // the fixed-width routing context used by wire-shape tests, but do
        // not reuse the block builder's synthetic lane-height-one evidence
        // across a multi-block chain: the second block would claim a
        // conflicting durable lane artifact.  Tests exercising lane
        // evidence attach their own exact ownership via
        // `block_with_lane_payload_ownership_for_kura`.
        if let Some(external) = block
            .execution_context()
            .map(|context| context.external.clone())
        {
            block.set_execution_context(Some(BlockExecutionContextBundle::new(external)));
        }

        let block = Arc::new(block);
        self.blocks.push(block.clone());
        block
    }

    fn get(&self, i: usize) -> Option<Arc<SignedBlock>> {
        self.blocks.get(i).cloned()
    }
}

fn store_dummy_blocks(kura: &Arc<Kura>, count: usize) -> Vec<HashOf<BlockHeader>> {
    let mut blocks = DummyBlocks::new();
    let mut hashes = Vec::with_capacity(count);
    for _ in 0..count {
        let block = blocks.next();
        let hash = block.hash();
        kura.store_block(block).expect("store block");
        hashes.push(hash);
    }
    hashes
}

fn read_block(store: &mut BlockStore, index: usize) -> eyre::Result<SignedBlock> {
    let BlockIndex { start, length } = store.read_block_index(index as u64)?;
    let len: usize = length.try_into().unwrap();
    let mut buff = vec![0_u8; len];
    store.read_block_data(start, &mut buff)?;
    let block = decode_versioned_signed_block(&buff).map_err(eyre::Report::new)?;
    Ok(block)
}

fn sample_lane_payload_ownership_for_kura(
    block: &SignedBlock,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> SumeragiLanePayloadOwnership {
    let proposal_height = block.header().height().get();
    let proposal_view = block.header().view_change_index();
    let lane_block_view = proposal_view;
    let accepted_candidate_indices = vec![0_u64];
    let accepted_transaction_hash = Kura::block_entrypoint_hash_at(block, 0)
        .expect("dummy block has a first external entrypoint");
    let mut validator_set = vec![checked_peer_id()];
    validator_set.sort();
    let validator_count = u32::try_from(validator_set.len()).expect("validator count fits u32");
    let min_quorum = validator_count;
    let mut ownership = SumeragiLanePayloadOwnership {
        proposal_height,
        proposal_view,
        lane_id,
        dataspace_id,
        lane_incarnation: Hash::new(
            format!(
                "kura-lane-incarnation:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64()
            )
            .as_bytes(),
        ),
        lane_block_height,
        lane_block_view,
        subject_hash: Hash::new(b"kura-lane-subject-placeholder"),
        qc_mode_tag: "kura-lane-artifact-test".to_string(),
        accepted_candidate_indices,
        accepted_transaction_hashes: vec![accepted_transaction_hash],
        previous_lane_block_height: lane_block_height.saturating_sub(1),
        previous_lane_block_descriptor_hash: lane_block_height
            .checked_sub(1)
            .filter(|height| *height > 0)
            .map(|previous| {
                Hash::new(
                    format!(
                        "kura-lane-previous-descriptor:{}:{}:{}",
                        lane_id.as_u32(),
                        dataspace_id.as_u64(),
                        previous
                    )
                    .into_bytes(),
                )
            }),
        lane_block_descriptor_hash: Some(Hash::new(b"kura-lane-descriptor-placeholder")),
        lane_block_descriptor_validator_set: validator_set,
        lane_block_descriptor_validator_count: validator_count,
        lane_block_descriptor_min_quorum: min_quorum,
        payload_ownership_hash: Hash::new(b"kura-lane-payload-placeholder"),
        rbc_instance_hash: Hash::new(b"kura-lane-rbc-placeholder"),
    };
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("kura lane artifact replay hashes compute");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    ownership
}

fn signed_lane_block_vote_for_kura(
    proposal: &LaneBlockProposalV1,
    phase: CertPhase,
    keypair: &KeyPair,
) -> crate::lane_consensus::LaneBlockVoteV1 {
    let body = proposal.vote_body(phase);
    let signature = Signature::try_new(keypair.private_key(), &body.signature_preimage())
        .expect("kura lane block vote signature");
    crate::lane_consensus::LaneBlockVoteV1 {
        body,
        signer: PeerId::new(keypair.public_key().clone()),
        bls_signature: signature.payload().to_vec(),
        payload_availability_vote: None,
    }
}

fn lane_block_proposal_from_ownership(
    ownership: &SumeragiLanePayloadOwnership,
) -> LaneBlockProposalV1 {
    let validator_set = ownership.lane_block_descriptor_validator_set.clone();
    let descriptor = LaneBlockDescriptorV1 {
        lane_id: ownership.lane_id,
        dataspace_id: ownership.dataspace_id,
        lane_incarnation: ownership.lane_incarnation,
        proposal_height: ownership.proposal_height,
        previous_lane_block_height: ownership.previous_lane_block_height,
        previous_lane_block_descriptor_hash: ownership.previous_lane_block_descriptor_hash,
        lane_block_height: ownership.lane_block_height,
        lane_block_view: ownership.lane_block_view,
        subject_hash: ownership.subject_hash,
        payload_ownership_hash: ownership.payload_ownership_hash,
        rbc_instance_hash: ownership.rbc_instance_hash,
        accepted_candidate_indices: ownership.accepted_candidate_indices.clone(),
        accepted_transaction_hashes: ownership.accepted_transaction_hashes.clone(),
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set,
        validator_count: ownership.lane_block_descriptor_validator_count,
        min_quorum: ownership.lane_block_descriptor_min_quorum,
        qc_mode_tag: ownership.qc_mode_tag.clone(),
        descriptor_hash: ownership
            .lane_block_descriptor_hash
            .expect("ownership has descriptor hash"),
    };
    assert_eq!(
        descriptor.descriptor_hash,
        descriptor.computed_descriptor_hash(),
        "fixture ownership descriptor hash must be canonical"
    );
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn lane_payload_ownership(block: &SignedBlock) -> SumeragiLanePayloadOwnership {
    block
        .execution_context()
        .expect("execution context")
        .lane_payload_ownerships
        .first()
        .expect("lane ownership")
        .clone()
}

fn lane_payload_components_for_kura(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> (
    Arc<SignedBlock>,
    SumeragiLanePayloadOwnership,
    LaneBlockProposalV1,
) {
    let block = dummy_block_with_lane_payload_ownership(lane_id, dataspace_id, lane_block_height);
    let ownership = lane_payload_ownership(&block);
    let proposal = lane_block_proposal_from_ownership(&ownership);
    (block, ownership, proposal)
}

fn store_and_recover_lane_payload_for_kura(
    kura: &Kura,
    block: Arc<SignedBlock>,
    proposal: &LaneBlockProposalV1,
) -> RecoveredLaneBlockPayload {
    kura.store_block(block)
        .expect("store block with lane artifact");
    kura.recover_lane_block_payload(proposal)
        .expect("recover executable lane payload")
}

fn persist_and_read_lane_execution_input_for_kura(
    kura: &Kura,
    recovered: &RecoveredLaneBlockPayload,
) -> LaneBlockExecutionInputArtifact {
    kura.persist_lane_block_execution_input(recovered)
        .expect("persist lane execution input");
    let descriptor = &recovered.proposal.descriptor;
    kura.read_lane_block_execution_input(descriptor.lane_id, descriptor.lane_block_height)
        .expect("lane execution input")
}

fn rebind_lane_payload_ownership_for_kura(
    ownership: &mut SumeragiLanePayloadOwnership,
    lane_incarnation: Hash,
    lane_block_height: u64,
) {
    ownership.lane_incarnation = lane_incarnation;
    ownership.lane_block_height = lane_block_height;
    ownership.previous_lane_block_height = lane_block_height.saturating_sub(1);
    ownership.previous_lane_block_descriptor_hash = lane_block_height
        .checked_sub(1)
        .filter(|height| *height > 0)
        .map(|height| Hash::new(format!("rebound-lane-predecessor:{height}").as_bytes()));
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("rebound lane ownership replay hashes compute");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
}

fn sample_committed_lane_block_session_for_kura(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> (
    crate::lane_consensus::CommittedLaneBlockSession,
    BTreeMap<PublicKey, Vec<u8>>,
) {
    sample_committed_lane_block_session_at_proposal_height_for_kura(
        lane_id,
        dataspace_id,
        lane_block_height,
        lane_block_height,
    )
}

fn sample_committed_lane_block_session_at_proposal_height_for_kura(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
    proposal_height: u64,
) -> (
    crate::lane_consensus::CommittedLaneBlockSession,
    BTreeMap<PublicKey, Vec<u8>>,
) {
    let keypair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let signer_pop =
        bls_normal_pop_prove(keypair.private_key()).expect("kura certified lane signer PoP");
    let peer_id = PeerId::new(keypair.public_key().clone());
    let validator_set = vec![peer_id];
    let mut signer_pops = BTreeMap::new();
    signer_pops.insert(keypair.public_key().clone(), signer_pop);
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id,
        dataspace_id,
        lane_incarnation: Hash::new(
            format!(
                "kura-lane-incarnation:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64()
            )
            .as_bytes(),
        ),
        proposal_height,
        previous_lane_block_height: lane_block_height.saturating_sub(1),
        previous_lane_block_descriptor_hash: lane_block_height
            .checked_sub(1)
            .filter(|height| *height > 0)
            .map(|previous| {
                Hash::new(
                    format!(
                        "kura-certified-previous:{}:{}:{}",
                        lane_id.as_u32(),
                        dataspace_id.as_u64(),
                        previous
                    )
                    .into_bytes(),
                )
            }),
        lane_block_height,
        lane_block_view: 2,
        subject_hash: Hash::new(
            format!(
                "kura-certified-subject:{}:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64(),
                lane_block_height
            )
            .into_bytes(),
        ),
        payload_ownership_hash: Hash::new(
            format!(
                "kura-certified-ownership:{}:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64(),
                lane_block_height
            )
            .into_bytes(),
        ),
        rbc_instance_hash: Hash::new(
            format!(
                "kura-certified-rbc:{}:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64(),
                lane_block_height
            )
            .into_bytes(),
        ),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![Hash::new(
            format!(
                "kura-certified-tx:{}:{}:{}",
                lane_id.as_u32(),
                dataspace_id.as_u64(),
                lane_block_height
            )
            .into_bytes(),
        )],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        validator_count: 1,
        min_quorum: 1,
        qc_mode_tag: "permissioned:kura-certified-lane-block".to_string(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();

    let prepare_vote = signed_lane_block_vote_for_kura(&proposal, CertPhase::Prepare, &keypair);
    let prepare_qc = crate::lane_consensus::aggregate_lane_block_votes_to_qc(
        prepare_vote.body.clone(),
        validator_set.clone(),
        std::slice::from_ref(&prepare_vote),
    )
    .expect("kura certified lane prepare QC");
    let commit_vote = signed_lane_block_vote_for_kura(&proposal, CertPhase::Commit, &keypair);
    let commit_qc = crate::lane_consensus::aggregate_lane_block_votes_to_qc(
        commit_vote.body.clone(),
        validator_set,
        std::slice::from_ref(&commit_vote),
    )
    .expect("kura certified lane commit QC");

    (
        crate::lane_consensus::CommittedLaneBlockSession {
            proposal,
            prepare_qc,
            commit_qc,
        },
        signer_pops,
    )
}

fn committed_lane_block_session_for_kura_proposal(
    proposal: &LaneBlockProposalV1,
    signer: &KeyPair,
) -> (
    crate::lane_consensus::CommittedLaneBlockSession,
    BTreeMap<PublicKey, Vec<u8>>,
) {
    let prepare_vote = signed_lane_block_vote_for_kura(proposal, CertPhase::Prepare, signer);
    let prepare_qc = crate::lane_consensus::aggregate_lane_block_votes_to_qc(
        prepare_vote.body.clone(),
        proposal.descriptor.validator_set.clone(),
        std::slice::from_ref(&prepare_vote),
    )
    .expect("proposal prepare QC");
    let commit_vote = signed_lane_block_vote_for_kura(proposal, CertPhase::Commit, signer);
    let commit_qc = crate::lane_consensus::aggregate_lane_block_votes_to_qc(
        commit_vote.body.clone(),
        proposal.descriptor.validator_set.clone(),
        std::slice::from_ref(&commit_vote),
    )
    .expect("proposal commit QC");
    let signer_pops = BTreeMap::from([(
        signer.public_key().clone(),
        bls_normal_pop_prove(signer.private_key()).expect("proposal signer PoP"),
    )]);
    (
        crate::lane_consensus::CommittedLaneBlockSession {
            proposal: proposal.clone(),
            prepare_qc,
            commit_qc,
        },
        signer_pops,
    )
}

fn dummy_block_with_lane_payload_ownership(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> Arc<SignedBlock> {
    let mut generator = DummyBlocks::new();
    dummy_block_with_lane_payload_ownership_from_generator(
        &mut generator,
        lane_id,
        dataspace_id,
        lane_block_height,
    )
}

fn dummy_block_with_lane_payload_ownership_from_generator(
    generator: &mut DummyBlocks,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> Arc<SignedBlock> {
    block_with_lane_payload_ownership_for_kura(
        generator.next().as_ref().clone(),
        lane_id,
        dataspace_id,
        lane_block_height,
    )
}

fn block_with_lane_payload_ownership_for_kura(
    mut block: SignedBlock,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
) -> Arc<SignedBlock> {
    let entrypoint_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"kura-lane-artifact-entrypoint",
    ));
    block.set_execution_context(Some(BlockExecutionContextBundle::new(vec![
        ExternalExecutionContext::new(entrypoint_hash, lane_id, dataspace_id),
    ])));
    let ownership =
        sample_lane_payload_ownership_for_kura(&block, lane_id, dataspace_id, lane_block_height);
    let execution_context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        entrypoint_hash,
        lane_id,
        dataspace_id,
    )])
    .with_lane_payload_ownerships(vec![ownership]);
    block.set_execution_context(Some(execution_context));
    Arc::new(block)
}

fn rebind_kura_lane_payload_predecessor(
    block: &mut SignedBlock,
    previous_lane_block_descriptor_hash: Hash,
) -> SumeragiLanePayloadOwnership {
    let mut ownership = lane_payload_ownership(&block);
    ownership.previous_lane_block_descriptor_hash = Some(previous_lane_block_descriptor_hash);
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("rebinding predecessor keeps replay hashes canonical");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    let entrypoint_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
        b"kura-lane-artifact-entrypoint",
    ));
    let execution_context = BlockExecutionContextBundle::new(vec![ExternalExecutionContext::new(
        entrypoint_hash,
        ownership.lane_id,
        ownership.dataspace_id,
    )])
    .with_lane_payload_ownerships(vec![ownership.clone()]);
    block.set_execution_context(Some(execution_context));
    ownership
}

fn attach_ok_results_to_block(block: &mut SignedBlock) {
    let entrypoint_hashes: Vec<_> = block
        .external_entrypoints_cloned()
        .map(|entrypoint| entrypoint.hash())
        .collect();
    let results = entrypoint_hashes
        .iter()
        .map(|_| TransactionResultInner::Ok(DataTriggerSequence::default()))
        .collect();
    block
        .set_transaction_results(Vec::new(), &entrypoint_hashes, results)
        .expect("attach deterministic transaction results");
}

fn two_lane_runtime_config() -> RuntimeLaneConfig {
    let lane0 = ModelLaneConfig::default();
    let lane1 = ModelLaneConfig {
        id: LaneId::from(1),
        alias: "beta".to_string(),
        ..ModelLaneConfig::default()
    };
    let catalog = LaneCatalog::new(nonzero!(2_u32), vec![lane0, lane1]).expect("catalog");
    RuntimeLaneConfig::from_catalog(&catalog)
}

fn two_lane_test_config() -> (TempDir, Config, RuntimeLaneConfig, LaneId) {
    let (temp_dir, config) = test_config("create temp dir", BLOCKS_IN_MEMORY);
    let lane_config = two_lane_runtime_config();
    let lane_id = LaneId::from(1);
    (temp_dir, config, lane_config, lane_id)
}

fn test_kura_with_default_lane_markers(
    config: &Config,
    lane_config: &RuntimeLaneConfig,
) -> (Arc<Kura>, BlockCount) {
    let (kura, block_count) = Kura::new(config, lane_config).expect("init Kura test fixture");
    for entry in lane_config.entries() {
        let incarnation = Hash::new(
            format!(
                "kura-lane-incarnation:{}:{}",
                entry.lane_id.as_u32(),
                entry.dataspace_id.as_u64()
            )
            .as_bytes(),
        );
        kura.install_lane_incarnation_marker_for_test(entry, incarnation, 0)
            .expect("install explicit Kura test lane marker");
    }
    (kura, block_count)
}

fn autonomous_lane_payload_for_kura(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
    signer: &KeyPair,
) -> (NetworkId, u64, LaneExecutablePayloadV1) {
    let transaction = TransactionBuilder::new(
        test_network_id(b"kura-autonomous-view-checkpoint"),
        (*SAMPLE_GENESIS_ACCOUNT_ID).clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(
        Level::INFO,
        "autonomous checkpoint payload".to_owned(),
    )])
    .sign(SAMPLE_GENESIS_ACCOUNT_KEYPAIR.private_key());
    let entrypoint = TransactionEntrypoint::External(transaction);
    let entrypoint_hash = Hash::from(entrypoint.hash());
    let validator_set = vec![PeerId::new(signer.public_key().clone())];
    let mut descriptor = LaneBlockDescriptorV1 {
        lane_id,
        dataspace_id,
        lane_incarnation: Hash::new(b"kura-autonomous-view-incarnation"),
        proposal_height: 42,
        previous_lane_block_height: lane_block_height.saturating_sub(1),
        previous_lane_block_descriptor_hash: lane_block_height
            .checked_sub(1)
            .filter(|height| *height > 0)
            .map(|height| Hash::new(height.to_le_bytes())),
        lane_block_height,
        lane_block_view: 0,
        subject_hash: Hash::new(b"kura-autonomous-view-subject"),
        payload_ownership_hash: Hash::new(b"kura-autonomous-view-ownership"),
        rbc_instance_hash: Hash::new(b"kura-autonomous-view-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![entrypoint_hash],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_set: validator_set.clone(),
        validator_count: 1,
        min_quorum: 1,
        qc_mode_tag: "permissioned:kura-autonomous-view".to_owned(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: Some(
            iroha_data_model::block::consensus::LaneBlockProposalPayloadHintV1 {
                proposal_height: 42,
                proposal_view: 3,
                proposal_block_hash: HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
                    b"kura-autonomous-view-anchor",
                )),
            },
        ),
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    let network_id = test_network_id(b"kura-autonomous-genesis");
    let epoch = 7;
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entrypoint.clone()));
    let routing_plan = RoutingPlan::single(crate::queue::RoutingDecision::new(
        proposal.descriptor.lane_id,
        proposal.descriptor.dataspace_id,
    ));
    let reservation = LaneQueueReservationKeyV2 {
        version: LaneQueueReservationKeyV2::VERSION,
        signed_transaction_hash: accepted.hash(),
        entrypoint_hash: entrypoint.hash(),
        queue_plan_admission_binding_hash: Hash::new(
            b"kura-autonomous-view-queue-plan-admission-binding",
        ),
        routing_plan_digest: routing_plan.digest(),
        coordinator_leg: routing_plan.coordinator_leg(),
        lane_id: proposal.descriptor.lane_id,
        dataspace_id: proposal.descriptor.dataspace_id,
        lane_incarnation: proposal.descriptor.lane_incarnation,
        proposal_height: proposal.descriptor.proposal_height,
        lane_block_height: proposal.descriptor.lane_block_height,
        lane_block_view: proposal.descriptor.lane_block_view,
        reservation_owner_hash: Hash::new(b"kura-autonomous-view-reservation-owner"),
        proposal_identity_hash: proposal.proposal_hash,
    };
    let payload = LaneExecutablePayloadV1::new_signed_with_reservations(
        network_id,
        epoch,
        proposal,
        vec![entrypoint],
        vec![reservation],
        vec![routing_plan],
        vec![None],
        validator_set[0].clone(),
        signer.private_key(),
    )
    .expect("autonomous payload");
    (network_id, epoch, payload)
}

fn write_autonomous_claim_inventory_fixture(
    store_root: &Path,
    payload: &LaneExecutablePayloadV1,
    entrypoint_hash: Hash,
    staged: bool,
) -> PathBuf {
    let mut claim = AutonomousLaneEntrypointClaimV3::new(payload, entrypoint_hash);
    if !staged {
        claim.state = AutonomousLaneEntrypointClaimStateV3::Released(Hash::new_from_chunks(&[
            b"iroha:kura:test-claim-inventory-retirement:v1\0",
            entrypoint_hash.as_ref(),
        ]));
    }
    let path = claim_path(store_root, &claim.network_id, &claim.entrypoint_hash);
    let path = if staged {
        Kura::autonomous_lane_entrypoint_claim_temp_path(&path)
    } else {
        path
    };
    fs::create_dir_all(path.parent().expect("claim fixture parent"))
        .expect("create claim fixture shard");
    fs::write(
        &path,
        norito::to_bytes(&claim).expect("encode claim fixture"),
    )
    .expect("write claim fixture");
    path
}

fn install_autonomous_lane_marker_for_kura(
    kura: &Kura,
    lane_config: &RuntimeLaneConfig,
    payload: &LaneExecutablePayloadV1,
) {
    let descriptor = &payload.origin_proposal.descriptor;
    let entry = lane_config
        .entry(descriptor.lane_id)
        .expect("autonomous payload lane has configured storage");
    kura.install_lane_incarnation_marker_for_test(entry, descriptor.lane_incarnation, 0)
        .expect("install authoritative autonomous lane marker");
}

fn open_autonomous_kura(
    config: &Config,
    lane_config: &RuntimeLaneConfig,
    payload: &LaneExecutablePayloadV1,
) -> (Arc<Kura>, BlockCount) {
    let (kura, block_count) = Kura::new(config, lane_config).expect("Kura");
    install_autonomous_lane_marker_for_kura(&kura, lane_config, payload);
    (kura, block_count)
}

fn rebind_autonomous_lane_payload_for_kura(
    source: &LaneExecutablePayloadV1,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    lane_block_height: u64,
    incarnation_tag: &[u8],
    signer: &KeyPair,
) -> LaneExecutablePayloadV1 {
    let mut proposal = source.origin_proposal.clone();
    proposal.descriptor.lane_id = lane_id;
    proposal.descriptor.dataspace_id = dataspace_id;
    proposal.descriptor.lane_incarnation = Hash::new(incarnation_tag);
    proposal.descriptor.previous_lane_block_height = lane_block_height.saturating_sub(1);
    proposal.descriptor.previous_lane_block_descriptor_hash = lane_block_height
        .checked_sub(1)
        .filter(|height| *height > 0)
        .map(|height| Hash::new(height.to_le_bytes()));
    proposal.descriptor.lane_block_height = lane_block_height;
    proposal.descriptor.subject_hash =
        Hash::new(format!("claim-subject:{}:{lane_block_height}", lane_id.as_u32()).into_bytes());
    proposal.descriptor.payload_ownership_hash =
        Hash::new(format!("claim-ownership:{}:{lane_block_height}", lane_id.as_u32()).into_bytes());
    proposal.descriptor.rbc_instance_hash =
        Hash::new(format!("claim-rbc:{}:{lane_block_height}", lane_id.as_u32()).into_bytes());
    proposal.descriptor.qc_mode_tag = format!(
        "permissioned:claim:lane:{}:dataspace:{}",
        lane_id.as_u32(),
        dataspace_id.as_u64()
    );
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    let routing_plans: Vec<_> = source
        .entrypoints
        .iter()
        .map(|_| {
            RoutingPlan::single(crate::queue::RoutingDecision::new(
                proposal.descriptor.lane_id,
                proposal.descriptor.dataspace_id,
            ))
        })
        .collect();
    let reservation_keys = source
        .entrypoints
        .iter()
        .zip(&routing_plans)
        .enumerate()
        .map(|(index, (entrypoint, routing_plan))| {
            let accepted =
                AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entrypoint.clone()));
            LaneQueueReservationKeyV2 {
                version: LaneQueueReservationKeyV2::VERSION,
                signed_transaction_hash: accepted.hash(),
                entrypoint_hash: entrypoint.hash(),
                queue_plan_admission_binding_hash: Hash::new_from_chunks(&[
                    b"kura-autonomous-bundle-queue-plan-admission-binding",
                    &u64::try_from(index).unwrap_or(u64::MAX).to_le_bytes(),
                ]),
                routing_plan_digest: routing_plan.digest(),
                coordinator_leg: routing_plan.coordinator_leg(),
                lane_id: proposal.descriptor.lane_id,
                dataspace_id: proposal.descriptor.dataspace_id,
                lane_incarnation: proposal.descriptor.lane_incarnation,
                proposal_height: proposal.descriptor.proposal_height,
                lane_block_height: proposal.descriptor.lane_block_height,
                lane_block_view: proposal.descriptor.lane_block_view,
                reservation_owner_hash: Hash::new_from_chunks(&[
                    b"iroha:kura:test-autonomous-reservation-owner:v1\0",
                    proposal.proposal_hash.as_ref(),
                    entrypoint.hash().as_ref(),
                ]),
                proposal_identity_hash: proposal.proposal_hash,
            }
        })
        .collect();
    let receipt_slots = vec![None; source.entrypoints.len()];
    LaneExecutablePayloadV1::new_signed_with_reservations(
        source.network_id,
        source.epoch,
        proposal,
        source.entrypoints.clone(),
        reservation_keys,
        routing_plans,
        receipt_slots,
        PeerId::new(signer.public_key().clone()),
        signer.private_key(),
    )
    .expect("rebound autonomous payload")
}

fn repropose_autonomous_lane_payload_for_kura(
    source: &LaneExecutablePayloadV1,
    proposal_height: u64,
    signer: &KeyPair,
) -> LaneExecutablePayloadV1 {
    let mut proposal = source.origin_proposal.clone();
    proposal.descriptor.proposal_height = proposal_height;
    proposal.descriptor.subject_hash =
        Hash::new(format!("kura-autonomous-reproposal-subject:{proposal_height}").into_bytes());
    proposal.descriptor.payload_ownership_hash =
        Hash::new(format!("kura-autonomous-reproposal-ownership:{proposal_height}").into_bytes());
    proposal.descriptor.rbc_instance_hash =
        Hash::new(format!("kura-autonomous-reproposal-rbc:{proposal_height}").into_bytes());
    proposal.descriptor.descriptor_hash = proposal.descriptor.computed_descriptor_hash();
    proposal.proposal_hash = proposal.computed_proposal_hash();
    if let Some(hint) = proposal.payload_block_hint.as_mut() {
        hint.proposal_height = proposal_height;
        hint.proposal_view = hint.proposal_view.saturating_add(1);
        hint.proposal_block_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(
            format!("kura-autonomous-reproposal-anchor:{proposal_height}").into_bytes(),
        ));
    }
    let reservation_keys = source
        .reservation_keys
        .iter()
        .zip(&source.entrypoint_hashes)
        .map(|(source_key, entrypoint_hash)| {
            let mut key = *source_key;
            key.proposal_height = proposal_height;
            key.proposal_identity_hash = proposal.proposal_hash;
            key.reservation_owner_hash = Hash::new_from_chunks(&[
                b"iroha:kura:test-autonomous-reproposal-owner:v1\0",
                proposal.proposal_hash.as_ref(),
                entrypoint_hash.as_ref(),
            ]);
            key
        })
        .collect();
    LaneExecutablePayloadV1::new_signed_with_reservations(
        source.network_id,
        source.epoch,
        proposal,
        source.entrypoints.clone(),
        reservation_keys,
        source.routing_plans.clone(),
        source.native_amx_receipts.clone(),
        PeerId::new(signer.public_key().clone()),
        signer.private_key(),
    )
    .expect("reproposed autonomous payload")
}

fn next_durable_lane_view_certificate_for_kura(
    source: &LaneBlockProposalV1,
    payload: &LaneExecutablePayloadV1,
    signer: &KeyPair,
    network_id: iroha_data_model::NetworkId,
    epoch: u64,
) -> DurableLaneBlockNewViewCertificateV1 {
    let target_view = source
        .descriptor
        .lane_block_view
        .checked_add(1)
        .expect("fixture view");
    let body = crate::lane_consensus::LaneBlockNewViewBodyV1::for_transition(
        source,
        payload,
        target_view,
        network_id,
        epoch,
    )
    .expect("NewView body");
    let vote = crate::lane_consensus::LaneBlockNewViewVoteV1::new_signed(
        body.clone(),
        PeerId::new(signer.public_key().clone()),
        signer.private_key(),
    )
    .expect("NewView vote");
    let certificate = crate::lane_consensus::aggregate_lane_block_new_view_votes(
        body,
        payload.origin_proposal.descriptor.validator_set.clone(),
        &[vote],
    )
    .expect("NewView certificate");
    DurableLaneBlockNewViewCertificateV1 {
        certificate,
        signer_pops: BTreeMap::from([(
            signer.public_key().clone(),
            bls_normal_pop_prove(signer.private_key()).expect("signer PoP"),
        )]),
    }
}

fn durable_lane_payload_availability_for_kura(
    payload: &LaneExecutablePayloadV1,
    proposal: &LaneBlockProposalV1,
    signer: &KeyPair,
) -> DurableLanePayloadAvailabilityCertificateV1 {
    let body = proposal.vote_body(Phase::Prepare);
    let signature = Signature::try_new(signer.private_key(), &body.signature_preimage())
        .expect("availability READY signature");
    let validator_set_pops =
        vec![bls_normal_pop_prove(signer.private_key()).expect("availability signer PoP")];
    let availability_body = crate::lane_consensus::lane_payload_availability_body(
        payload,
        proposal,
        payload.network_id,
        payload.epoch,
    )
    .expect("availability body");
    let availability_vote = crate::lane_consensus::LanePayloadAvailabilityVoteV1::new_signed(
        availability_body,
        PeerId::new(signer.public_key().clone()),
        validator_set_pops,
        signer.private_key(),
    )
    .expect("availability READY vote");
    let vote = crate::lane_consensus::LaneBlockVoteV1 {
        body: body.clone(),
        signer: PeerId::new(signer.public_key().clone()),
        bls_signature: signature.payload().to_vec(),
        payload_availability_vote: Some(availability_vote),
    };
    let certificate = crate::lane_consensus::aggregate_lane_block_votes_to_qc(
        body,
        proposal.descriptor.validator_set.clone(),
        &[vote],
    )
    .expect("availability DELIVER QC");
    DurableLanePayloadAvailabilityCertificateV1 { certificate }
}

kura_logical_cases!(#[test] sync kura_case_0477, "prune_poison_rejects_lane_sidecar_writers_before_mutation", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "74e5ef73674c4252d3d7fb9c13440eeab9860e98e92a525b90c769571b5820fa", "edc38c727c900a8efa34d3df755158bbd1b197af2e3638321c3f3a9f002165f9", "1be2713d3f3d5bf0f8e1205fe54667e5981ab57d85567674ea7fcbb5b9044719", 11 => { let (temp_dir, config) = test_config("temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let dataspace_id = lane_config.entry(lane_id).expect("lane entry").dataspace_id; let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal); let (network_id, epoch, payload) = autonomous_lane_payload_for_kura(lane_id, dataspace_id, 1, &signer); let (kura, _) = open_autonomous_kura(&config, &lane_config, &payload); kura.persist_lane_executable_payload(&payload, network_id, epoch) .expect("seed autonomous payload"); let availability = durable_lane_payload_availability_for_kura(&payload, &payload.origin_proposal, &signer); kura.persist_lane_payload_availability_certificate( lane_id, 1, availability.clone(), network_id, epoch, ) .expect("seed availability certificate"); let recovered = kura .recover_autonomous_lane_block_payload(&payload.origin_proposal, network_id, epoch) .expect("recover autonomous input"); kura.persist_lane_block_execution_input(&recovered) .expect("seed execution input"); let input = kura .read_lane_block_execution_input(lane_id, 1) .expect("seeded execution input"); let next_view = next_durable_lane_view_certificate_for_kura( &payload.origin_proposal, &payload, &signer, network_id, epoch, ); let (session, signer_pops) = sample_committed_lane_block_session_for_kura(lane_id, dataspace_id, 1); kura.prune_recovery_required.store(true, Ordering::Release); assert!(matches!( kura.persist_committed_lane_block_session(&session, &signer_pops), Err(Error::PruneRecoveryRequired) )); assert!(matches!( kura.persist_lane_executable_payload(&payload, network_id, epoch), Err(Error::PruneRecoveryRequired) )); assert!(matches!( kura.persist_lane_payload_availability_certificate( lane_id, 1, availability, network_id, epoch, ), Err(Error::PruneRecoveryRequired) )); assert!(matches!( kura.persist_lane_new_view_certificate(lane_id, 1, next_view, network_id, epoch,), Err(Error::PruneRecoveryRequired) )); assert!(matches!( kura.persist_lane_block_execution_input(&recovered), Err(Error::PruneRecoveryRequired) )); assert!(matches!( kura.persist_lane_block_execution_preflight(&input, 0, None, Vec::new()), Err(Error::PruneRecoveryRequired) )); assert!( kura.read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch,) .is_none(), "prune poison must fail closed instead of serving autonomous lane sidecars" ); assert!( kura.read_lane_block_execution_input(lane_id, 1).is_none(), "prune poison must fail closed instead of serving cached lane execution input" ); kura.prune_recovery_required.store(false, Ordering::Release); assert!( kura.read_certified_lane_block_artifact(lane_id, 1) .is_none(), "poisoned certified-session write must leave no sidecar" ); let autonomous = kura .read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch) .expect("original autonomous payload remains readable"); assert!( autonomous.new_view_certificates.is_empty(), "poisoned NewView write must not mutate the durable view chain" ); assert!( kura.read_lane_block_execution_preflight(lane_id, 1) .is_none(), "poisoned preflight write must leave no sidecar" ); }; #[test] sync kura_case_0478, "lane_sidecar_writer_waits_for_geometry_transition_lock", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f7b606a91ea39e6504008dc243311657d61c8f1b6212c5a9384a5910d42ca09c", "865591f37a0e2c97f5b3cf276c7c9d8bd865956a8f8379f28d5b9aefc3032b47", "f4f991db34b9cea4c0c6b616ffbcfd2c0595ea318cfcaf7f114812d2926d9574", 3 => { let (temp_dir, config) = test_config("temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let dataspace_id = lane_config.entry(lane_id).expect("lane entry").dataspace_id; let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal); let (network_id, epoch, payload) = autonomous_lane_payload_for_kura(lane_id, dataspace_id, 1, &signer); let (kura, _) = open_autonomous_kura(&config, &lane_config, &payload); let geometry_guard = kura.lane_geometry_lock.lock(); let (started_tx, started_rx) = std::sync::mpsc::sync_channel(0); let (done_tx, done_rx) = std::sync::mpsc::sync_channel(0); let writer_kura = Arc::clone(&kura); let writer = thread::spawn(move || { started_tx.send(()).expect("announce sidecar writer"); let result = writer_kura.persist_lane_executable_payload(&payload, network_id, epoch); done_tx.send(result).expect("report sidecar writer result"); }); started_rx.recv().expect("sidecar writer started"); let writer_lock_deadline = Instant::now() + Duration::from_secs(5); loop { if kura.prune_lock.try_lock().is_none() { break; } assert!( Instant::now() < writer_lock_deadline, "sidecar writer never reached its prune/geometry critical section" ); thread::yield_now(); } assert!( matches!( done_rx.recv_timeout(Duration::from_millis(50)), Err(std::sync::mpsc::RecvTimeoutError::Timeout) ), "lane sidecar writer must not resolve or recreate a path while geometry is locked" ); drop(geometry_guard); done_rx .recv_timeout(Duration::from_secs(5)) .expect("writer resumes after geometry publication") .expect("writer persists on the current geometry"); writer.join().expect("sidecar writer thread"); assert!( kura.read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch) .is_some(), "writer must publish only after the current geometry becomes available" ); }; #[test] sync kura_case_0479, "autonomous_lane_availability_deliver_is_durable_and_fails_closed", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "8a2fb65e25070a464f6f1ef49e743a1f59d590a72546d479cb99baf48faf2aca", "b78a1f3f76ab5e095329971df607804ae0611913a5eb95c48254d19fba109be5", "56c66d36a7e4c86d72770ea93e8a248b1cdb604776a1e120bfbf5abad0b61695", 12 => { let (temp_dir, config) = test_config("temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane_entry = lane_config.entry(lane_id).expect("lane entry"); let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal); let (network_id, epoch, payload) = autonomous_lane_payload_for_kura(lane_id, lane_entry.dataspace_id, 1, &signer); let (kura, _) = open_autonomous_kura(&config, &lane_config, &payload); kura.persist_lane_executable_payload(&payload, network_id, epoch) .expect("persist payload before READY"); assert!( !kura.autonomous_lane_payload_availability_delivered( &payload.origin_proposal, network_id, epoch, ), "payload bytes alone are not an availability DELIVER certificate" ); let deliver = durable_lane_payload_availability_for_kura(&payload, &payload.origin_proposal, &signer); kura.persist_lane_payload_availability_certificate( lane_id, 1, deliver.clone(), network_id, epoch, ) .expect("persist availability DELIVER"); kura.persist_lane_payload_availability_certificate( lane_id, 1, deliver.clone(), network_id, epoch, ) .expect("exact availability replay is idempotent"); assert!(kura.autonomous_lane_payload_availability_delivered( &payload.origin_proposal, network_id, epoch, )); let new_view = next_durable_lane_view_certificate_for_kura( &payload.origin_proposal, &payload, &signer, network_id, epoch, ); let cursor = match kura .persist_lane_new_view_certificate(lane_id, 1, new_view, network_id, epoch) .expect("persist synthetic NewView cursor") { LaneBlockNewViewPersistenceOutcome::Persisted(cursor) => cursor, LaneBlockNewViewPersistenceOutcome::AlreadyTerminal => { panic!("non-terminal NewView fixture unexpectedly reached a terminal receipt") } }; assert_eq!(cursor.descriptor.lane_block_view, 1); let next_view_deliver = durable_lane_payload_availability_for_kura(&payload, &cursor, &signer); assert!( kura.persist_lane_payload_availability_certificate( lane_id, 1, next_view_deliver, network_id, epoch, ) .is_err(), "a validly signed NewView Prepare QC must not replace the immutable origin READY QC", ); assert!(kura.autonomous_lane_payload_availability_delivered( &payload.origin_proposal, network_id, epoch, )); assert!( !kura.autonomous_lane_payload_availability_delivered(&cursor, network_id, epoch,), "the synthetic cursor is not a second availability subject", ); let (_, recovered_cursor) = kura .current_autonomous_lane_payload(lane_id, 1, network_id, epoch) .expect("recover current NewView cursor"); assert_eq!(recovered_cursor, cursor); let (_, certification_proposal) = kura .autonomous_lane_certification_payload(lane_id, 1, network_id, epoch) .expect("recover immutable certification subject"); assert_eq!(certification_proposal, payload.origin_proposal); let mut conflicting = deliver.clone(); conflicting .certificate .payload_availability_qc .as_mut() .expect("availability QC") .body .executable_payload_hash = Hash::new(b"conflicting-availability-body"); assert!( kura.persist_lane_payload_availability_certificate( lane_id, 1, conflicting, network_id, epoch, ) .is_err(), "a conflicting body must not replace a durable DELIVER certificate" ); drop(kura); let (reopened, _) = Kura::new(&config, &lane_config).expect("reopen Kura"); assert!(reopened.autonomous_lane_payload_availability_delivered( &payload.origin_proposal, network_id, epoch, )); let reopened_artifact = reopened .read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch) .expect("reopen origin-certified autonomous payload"); assert_eq!( reopened_artifact.availability_certificate.as_ref(), Some(&deliver), "failed replacement attempts must leave the first origin READY QC unchanged", ); let view_path = attempt_view_path( lane_entry, &reopened.store_root, 1, payload.origin_proposal.descriptor.proposal_height, ); fs::write(&view_path, [0xFF, 0x00, 0xAA]).expect("corrupt availability state"); assert!( !reopened.autonomous_lane_payload_availability_delivered( &payload.origin_proposal, network_id, epoch, ), "malformed durable availability state must fail closed after restart" ); }; #[test] sync kura_case_0480, "autonomous_lane_slot_retirement_is_terminal_idempotent_and_restart_durable", "crates/iroha_core/src/kura/tests/06_eviction_and_autonomous_lanes.rs", "sync", "fa446a9ff7394384b520fde70a97a552048f4bdb9a7a1b1d763c14ab091d3bd3", "f33230a2bf2356082e302cdbc31b83c43f0b68f99fce002bb7fa515681e8bd38", "2b7714068f6e1077cb3a7610eca90259ac8ded044f4a6333eea7ab0faa8e464d", "959ccac693af163342ac3796a78fecdfaab08490b2ae16a02a1afa81e33a24ac", 13 => { let (temp_dir, config) = test_config("temp dir", BLOCKS_IN_MEMORY); let lane_config = two_lane_runtime_config(); let lane_id = LaneId::new(1); let lane_entry = lane_config.entry(lane_id).expect("lane entry"); let signer = checked_keypair_with_algorithm(Algorithm::BlsNormal); let (network_id, epoch, payload) = autonomous_lane_payload_for_kura(lane_id, lane_entry.dataspace_id, 1, &signer); let (kura, _) = open_autonomous_kura(&config, &lane_config, &payload); kura.persist_lane_executable_payload(&payload, network_id, epoch) .expect("persist autonomous payload"); let availability = durable_lane_payload_availability_for_kura(&payload, &payload.origin_proposal, &signer); kura.persist_lane_payload_availability_certificate(lane_id, 1, availability, network_id, epoch) .expect("persist availability before retirement"); let (session, signer_pops) = committed_lane_block_session_for_kura_proposal(&payload.origin_proposal, &signer); let retirement = AutonomousLaneSlotRetirementV1::from_payload(&payload); assert_eq!( kura.persist_autonomous_lane_slot_retirement(&retirement, network_id, epoch,) .expect("persist terminal slot retirement"), retirement, ); assert_eq!( kura.persist_autonomous_lane_slot_retirement(&retirement, network_id, epoch,) .expect("exact retirement retry is idempotent"), retirement, ); assert_eq!( kura.read_autonomous_lane_slot_retirement(lane_id, 1, network_id, epoch) .expect("read durable retirement"), Some(retirement.clone()), ); assert!( kura.read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch) .is_none(), "retired payload must be hidden from autonomous recovery", ); assert!( kura.latest_autonomous_lane_block_artifacts_snapshot(network_id, 1, |_| epoch) .expect("load bounded route-latest snapshot") .is_empty(), "retired payload must be ineligible for startup merge recovery", ); assert!(matches!( kura.recover_autonomous_lane_block_payload(&payload.origin_proposal, network_id, epoch,), Err(LaneBlockPayloadAvailability::MissingLaneArtifact) )); let reservation_group = autonomous_reservation_reconciliation_group(payload.reservation_keys.clone()); let classified = kura .classify_autonomous_lane_reservation_groups(&[reservation_group], network_id, &[epoch]) .expect("classify tombstoned reservation through the strict grouped predicate"); assert!(matches!( classified.as_slice(), [AutonomousLaneReservationEvidenceV1::ExactRetired { payload: exact_payload, retirement: exact_retirement, .. }] if exact_payload == &payload && exact_retirement == &retirement )); assert_eq!( kura.durable_autonomous_lane_merge_source(lane_id, 1, network_id, epoch), Err("retired autonomous lane slot is not merge eligible"), "a locally supplied delayed QC cannot make a retired slot merge eligible", ); assert!( kura.persist_committed_lane_block_session(&session, &signer_pops) .is_err(), "certification after durable retirement must fail closed", ); assert!( kura.read_certified_lane_block_artifact(lane_id, 1) .is_none(), "rejected delayed certification must leave no certified sidecar", ); assert!( kura.persist_lane_executable_payload(&payload, network_id, epoch) .is_err(), "the same payload cannot reclaim a terminal slot", ); drop(kura); let (reopened, _) = Kura::new(&config, &lane_config).expect("reopen Kura"); assert_eq!( reopened .read_autonomous_lane_slot_retirement(lane_id, 1, network_id, epoch) .expect("revalidate retirement after restart"), Some(retirement), ); assert!( reopened .read_autonomous_lane_block_artifact(lane_id, 1, network_id, epoch) .is_none(), "restart must not resurrect the retired executable payload", ); });
