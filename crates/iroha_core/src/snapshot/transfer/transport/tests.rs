//! Original exported bytes cross the bounded transport, then pass the unchanged native startup.

use super::*;
use std::{cell::Cell, io::ErrorKind, sync::Arc, time::Duration};

fn limits() -> TransferLimits {
    TransferLimits {
        max_artifacts: NonZeroUsize::new(128).unwrap(),
        max_total_bytes: NonZeroU64::new(512 * 1024 * 1024).unwrap(),
        max_artifact_bytes: NonZeroU64::new(256 * 1024 * 1024).unwrap(),
        chunk_bytes: NonZeroUsize::new(16 * 1024).unwrap(),
    }
}
fn run(operation: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(operation)
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}
fn provider(
    fixture: &crate::snapshot::tests::TransferredCheckpointFixture,
    budget: &AllocationBudget,
) -> ExportedCheckpoint {
    ExportedCheckpoint::open(
        &fixture.directory.path().join("transfer"),
        fixture.source.state().chain_id_ref(),
        *fixture.source.state().network_id_ref(),
        limits(),
        budget,
    )
    .unwrap()
}

#[test]
fn portable_transfer_transport_restores_complete_state_and_replays_real_successor() {
    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut source = provider(&fixture, &budget);
        let descriptor = source.descriptor().unwrap();
        let encoded = norito::encode_canonical(&descriptor).unwrap();
        assert_eq!(
            norito::decode_canonical::<PackageDescriptorV1>(&encoded).unwrap(),
            descriptor
        );
        let first = source.artifact(0).unwrap();
        assert_eq!(
            norito::decode_canonical::<ArtifactV1>(&norito::encode_canonical(&first).unwrap())
                .unwrap(),
            first
        );
        let output = fixture.directory.path().join("received");
        let received = receive_checkpoint(
            &mut source,
            &descriptor,
            fixture.source.state().chain_id_ref(),
            *fixture.source.state().network_id_ref(),
            limits(),
            &budget,
            &output,
        )
        .unwrap();
        assert_eq!(
            received.manifest().block_hash,
            fixture.source.committed(2).block_hash()
        );
        assert_eq!(
            std::fs::read(output.join(TRANSFER_MARKER)).unwrap(),
            std::fs::read(
                fixture
                    .directory
                    .path()
                    .join("transfer")
                    .join(TRANSFER_MARKER)
            )
            .unwrap()
        );
        assert!(
            receive_checkpoint(
                &mut source,
                &descriptor,
                fixture.source.state().chain_id_ref(),
                *fixture.source.state().network_id_ref(),
                limits(),
                &budget,
                &output,
            )
            .is_err()
        );
        let mut kura_config = fixture.kura_config.clone();
        kura_config.store_dir = iroha_config_base::WithOrigin::inline(output.join("kura"));
        let (kura, _) = crate::kura::Kura::open_test_kura_with_configured_lane_config(
            &kura_config,
            &iroha_config::parameters::actual::LaneConfig::default(),
        )
        .unwrap();
        assert_eq!(kura.checkpoint_prefix_height(), Some(2));
        assert!(
            kura.native_frame_read(2, fixture.source.committed(2).block_hash())
                .unwrap()
                .is_none()
        );
        let mut restored = crate::snapshot::tests::strict_snapshot_read_for_custody_test(
            &output.join("snapshots"),
            fixture.source.state(),
            &kura,
            &fixture.key,
            &crate::snapshot::tests::snapshot_read_budget_for_testing(),
            &|_| Ok(()),
        )
        .unwrap();
        crate::snapshot::tests::authenticate_native_snapshot(fixture.source.state(), &mut restored);
        assert_eq!(restored.committed_height(), 2);
        let restored: Arc<crate::state::State> = Arc::from(restored);
        let _prepared = crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
            state: restored.clone(),
            events: tokio::sync::broadcast::channel(64).0,
            genesis: None,
            genesis_account: fixture.source.genesis_account().clone(),
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        })
        .unwrap();
        assert_eq!(restored.committed_height(), 3);
        assert_eq!(
            crate::snapshot::canonical_state_snapshot_hash(&restored).unwrap(),
            crate::snapshot::canonical_state_snapshot_hash(fixture.source.state()).unwrap()
        );
    });
}

#[test]
fn portable_transfer_replays_a_fresh_stopped_received_store_on_a_strict_copy() {
    use crate::{
        kura::{BlockCount, Kura},
        snapshot::{TryReadError, canonical_state_snapshot_hash, try_read_snapshot_with_limits},
        state::{State, StateReadOnly as _},
        sumeragi::{
            certified_chain::CertifiedChain,
            node::{NodeError, replay_check},
        },
    };
    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let state = fixture.source.state();
        let chain = state.chain_id_ref().clone();
        let network = fixture.source.network_id();
        let genesis_account = fixture.source.genesis_account().clone();
        let genesis_key = fixture.source.validated_genesis().public_key().clone();
        let snapshot_key = fixture.key.public_key().clone();
        let consensus_mode = fixture
            .source
            .validated_genesis()
            .consensus_metadata()
            .mode
            .into();
        let nexus = state.nexus_snapshot();
        let manifests = state.lane_manifests.read().clone();
        let gov = state.gov.clone();
        let pipeline = state.installed_pipeline().clone();
        let zk = state.installed_zk().clone();
        let snapshot = fixture.snapshot_config.clone();
        let mut config = fixture.kura_config.clone();
        let expected_tip = state.view().native_execution_tip().unwrap();
        let expected_result = fixture.source.committed(3).certified_result().clone();
        let expected_state = canonical_state_snapshot_hash(state).unwrap();

        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("received");
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut provider = provider(&fixture, &budget);
        let descriptor = provider.descriptor().unwrap();
        let received = receive_checkpoint(
            &mut provider,
            &descriptor,
            &chain,
            network,
            limits(),
            &budget,
            &output,
        )
        .unwrap();
        drop(provider);
        let received = received.manifest();
        assert_eq!(received.snapshot_verification_key, snapshot_key);
        drop(fixture); // No executing node, source State or earlier bodies remain.
        let mut inventory =
            ExportedCheckpoint::open(&output, &chain, network, limits(), &budget).unwrap();
        assert_eq!(inventory.descriptor().unwrap(), descriptor);

        // Follow the daemon's first open. A Strict open here would create a missing
        // lock and conceal a package that --check-replay cannot copy read-only.
        config.store_dir = iroha_config_base::WithOrigin::inline(output.join("kura"));
        config.init_mode = iroha_config::kura::InitMode::Fast;
        let (stopped, _) = Kura::new_with_configured_lane_catalog(
            &config,
            &nexus.lane_config,
            &nexus.configured_lane_catalog,
        )
        .unwrap();
        assert!(stopped.is_locked_read_only_source());
        let execution = AllocationBudget::new(pipeline.ivm_execution_max_bytes);
        let substitute =
            iroha_crypto::KeyPair::from_seed(vec![0x42; 32], iroha_crypto::Algorithm::Ed25519);
        {
            // The delivered file signer cannot choose the root's genesis authority.
            let stored = stopped
                .get_block(NonZeroUsize::MIN, &execution)
                .unwrap()
                .unwrap();
            let genesis: &iroha_data_model::block::SignedBlock = stored.as_ref();
            assert_eq!(NetworkId::from_genesis_hash(genesis.hash()), network);
            let authority = genesis.external_transactions().next().unwrap().authority();
            assert_eq!(authority, &genesis_account);
            authority.bind_signer_key(&genesis_key).unwrap();
            assert!(authority.bind_signer_key(substitute.public_key()).is_err());
        }
        let copy = replay_check::copy_store(
            &stopped,
            &config,
            &nexus.lane_config,
            &nexus.configured_lane_catalog,
            &mut |_| {},
        )
        .unwrap();
        assert_ne!(copy.store_root(), stopped.store_root());
        drop(stopped);
        assert_eq!(copy.checkpoint_prefix_height(), Some(2));
        assert!(
            copy.native_frame_read(2, received.block_hash)
                .unwrap()
                .is_none()
        );
        let count = copy.exact_durable_blocks_count().unwrap();
        assert_eq!(count, 3);
        let buffers = AllocationBudget::new(snapshot.max_read_buffer_bytes.get());
        let restore = |key: &iroha_crypto::PublicKey| {
            try_read_snapshot_with_limits(
                &execution,
                output.join("snapshots"),
                &copy,
                &manifests,
                &nexus,
                crate::query::store::LiveQueryStore::start_test,
                BlockCount(count),
                snapshot.merkle_chunk_size_bytes,
                snapshot.max_payload_bytes,
                snapshot.resources,
                key,
                &chain,
                &network,
                &zk,
                #[cfg(feature = "telemetry")]
                crate::telemetry::StateTelemetry::default(),
                &buffers,
            )
        };
        assert!(matches!(
            restore(substitute.public_key()),
            Err(TryReadError::NotFound)
        ));
        let read_claim = || -> Arc<State> {
            let mut restored = restore(&snapshot_key).unwrap();
            restored.set_gov(gov.clone());
            restored.set_pipeline(pipeline.clone());
            assert_eq!(restored.latest_block_hash_fast(), Some(received.block_hash));
            Arc::from(restored)
        };
        let inputs = |state| replay_check::ReplayCheckInputs {
            state,
            source_lanes: copy.store_root().join("lanes"),
            genesis_account: genesis_account.clone(),
            consensus_mode,
        };
        // A separate inspection can authenticate this checkpoint, but its
        // published State cannot stand in for a fresh snapshot on another run.
        let inspected = read_claim();
        assert!(inspected.authenticate_restored_keyed_state().unwrap());
        assert!(matches!(
            replay_check::check_replay(inputs(inspected), &mut |_, _| {
                panic!("a consumed claim must not start successor replay")
            }),
            Err(replay_check::ReplayCheckError::Start(error))
                if matches!(error.as_ref(), NodeError::Input(reason)
                    if reason.contains("fresh authenticated snapshot claim"))
        ));
        // As in the stopped daemon, let preparation authenticate the claim itself.
        let restored = read_claim();
        let mut progress = Vec::new();
        let report =
            replay_check::check_replay(inputs(Arc::clone(&restored)), &mut |height, tip| {
                progress.push((height, tip))
            })
            .unwrap();
        assert_eq!(report.start, replay_check::ReplayCheckStart::Snapshot(2));
        assert_eq!(report.outcome, replay_check::ReplayCheckOutcome::Matched);
        assert_eq!(report.replayed_to, 3);
        assert_eq!(progress, [(3, 3)]);
        assert_eq!(
            canonical_state_snapshot_hash(&restored).unwrap(),
            expected_state
        );
        let view = restored.view();
        assert_eq!(view.native_execution_tip(), Some(expected_tip));
        let history = CertifiedChain::new(&view).unwrap();
        let successor = history.certified(3).unwrap();
        assert_eq!(successor.committed().certified_result(), &expected_result);
        assert_eq!(
            successor
                .committed()
                .commitment()
                .execution
                .parent_world_state_root,
            received.published_state_root
        );
        inventory
            .finish(&descriptor)
            .expect("received files unchanged by replay");
        eprintln!(
            "N14_RECOVERY network={network} checkpoint={} replayed_to={} tip={expected_tip:?} state={expected_state:?} parent={:?}",
            received.height, report.replayed_to, received.published_state_root
        );
    });
}

#[test]
fn portable_transfer_checks_declared_leaf_count_before_rebuilding_the_tree() {
    use crate::snapshot::{SnapshotMerkleError, SnapshotMerkleMetadata};

    let payload = [42; 1024];
    let mut metadata =
        SnapshotMerkleMetadata::from_bytes(&payload, NonZeroUsize::new(1024).unwrap());
    assert!(matches!(
        metadata.verify_against_bytes(&[43; 1024], NonZeroUsize::new(1024).unwrap()),
        Err(SnapshotMerkleError::RootMismatch { .. })
    ));
    metadata.chunk_size_bytes = 1;
    assert!(matches!(
        metadata.verify_against_bytes(&payload, NonZeroUsize::MIN),
        Err(SnapshotMerkleError::LeafCountMismatch {
            expected: 1024,
            actual: 1
        })
    ));
}

#[test]
fn portable_transfer_installs_receiver_generation_only_after_exact_successor_replay() {
    use crate::{
        governance::manifest::LaneManifestRegistry,
        kura::{BlockCount, Kura},
        query::store::LiveQueryStore,
        snapshot::{self, checkpoints::SnapshotCheckpoints, transfer::install_received_snapshot},
        state::{State, World},
        sumeragi::node::{self, replay_check},
    };
    use iroha_config::{
        kura::InitMode,
        parameters::actual::{Nexus, Pipeline},
    };
    use iroha_crypto::{Algorithm, KeyPair};

    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let network = fixture.source.network_id();
        let chain = fixture.source.state().chain_id_ref().clone();
        let authority = fixture.source.genesis_account().clone();
        let expected = snapshot::canonical_state_snapshot_hash(fixture.source.state()).unwrap();
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut sender = provider(&fixture, &budget);
        let descriptor = sender.descriptor().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let output = directory.path().join("receiver");
        let mut received = receive_checkpoint(
            &mut sender,
            &descriptor,
            &chain,
            network,
            limits(),
            &budget,
            &output,
        )
        .unwrap();
        drop(sender);
        let mut config = fixture.kura_config.clone();
        let mut snapshot = fixture.snapshot_config.clone();
        drop(fixture);
        let donor_key = received.manifest().snapshot_verification_key.clone();
        snapshot.store_dir = iroha_config_base::WithOrigin::inline(output.join("snapshots"));
        snapshot.merkle_chunk_size_bytes = received.snapshot_chunk_size().unwrap();
        let recipient = KeyPair::from_seed(vec![0x81; 32], Algorithm::Ed25519);
        assert_ne!(recipient.public_key(), &donor_key);
        let chunk = NonZeroUsize::new(4096).unwrap();
        assert_ne!(snapshot.merkle_chunk_size_bytes, chunk);
        let nexus = Nexus::default();
        let manifests =
            Arc::new(LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance));
        let pipeline = Pipeline::default();
        let execution = AllocationBudget::new(pipeline.ivm_execution_max_bytes);
        let buffers = AllocationBudget::new(snapshot.max_read_buffer_bytes.get());
        config.store_dir = iroha_config_base::WithOrigin::inline(output.join("kura"));
        config.init_mode = InitMode::Fast;
        let replay = || {
            let (stopped, _) = Kura::new_with_configured_lane_catalog(
                &config,
                &nexus.lane_config,
                &nexus.configured_lane_catalog,
            )
            .unwrap();
            let copy = replay_check::copy_store(
                &stopped,
                &config,
                &nexus.lane_config,
                &nexus.configured_lane_catalog,
                &mut |_| {},
            )
            .unwrap();
            assert!(
                State::preflight_configured_primary_geometry_replay(
                    &copy,
                    &network,
                    &nexus.configured_lane_catalog,
                )
                .unwrap_err()
                .to_string()
                .contains("portable Kura")
            );
            let world = World::try_with_execution_budget([], [], [], &execution).unwrap();
            let mut template = State::try_new_with_chain_and_network_id(
                execution.clone(),
                world,
                copy,
                LiveQueryStore::start_test(),
                chain.clone(),
                network,
                #[cfg(feature = "telemetry")]
                crate::telemetry::StateTelemetry::default(),
            )
            .unwrap();
            // Independent network policy, with no source State or operator key accessible.
            let mut gov = template.gov.clone();
            gov.citizenship_bond_amount = 0_u64.into();
            gov.debug_trace_pipeline = !gov.debug_trace_pipeline;
            template.set_gov(gov);
            template.set_pipeline(pipeline.clone());
            let checkpoints =
                SnapshotCheckpoints::from_config(&snapshot, donor_key.clone(), buffers.clone());
            let restored = checkpoints
                .restore_exact_for_floor(
                    2,
                    stopped,
                    &template,
                    &nexus,
                    &manifests,
                    None,
                    snapshot.resources,
                )
                .unwrap();
            drop(template);
            let mut progress = Vec::new();
            let result = restored
                .replay(&mut |h, tip| progress.push((h, tip)))
                .unwrap();
            assert_eq!(progress, [(3, 3)]);
            result
        };
        let original = received.manifest.published_state_root;
        received.manifest.published_state_root.0[0] ^= 1;
        assert!(install_received_snapshot(replay(), &received, &recipient, chunk).is_err());
        assert!(
            !output
                .join("snapshots")
                .join(snapshot::SNAPSHOT_GENERATIONS_DIR_NAME)
                .exists()
        );
        received.manifest.published_state_root = original;
        let matched = replay();
        let held = buffers.try_reserve_bytes(buffers.limit_bytes()).unwrap();
        assert!(matches!(
            install_received_snapshot(matched, &received, &recipient, chunk),
            Err(snapshot::transfer::TransferError::Snapshot(
                snapshot::TryReadError::PayloadAllocation(_)
            ))
        ));
        drop(held);
        install_received_snapshot(replay(), &received, &recipient, chunk).unwrap();
        received.revalidate().unwrap();
        assert_eq!(buffers.reserved_bytes(), 0);
        // If the installer stopped after publication but before its final restart check,
        // retry must rebind the exact existing generation and preserve its original files.
        let generations = output
            .join("snapshots")
            .join(snapshot::SNAPSHOT_GENERATIONS_DIR_NAME);
        let published = std::fs::read_dir(&generations)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let original =
            RetainedFile::open_regular(published.join(snapshot::SNAPSHOT_SIGNATURE_FILE_NAME))
                .unwrap();
        let original_identity = original.snapshot().unwrap();
        install_received_snapshot(replay(), &received, &recipient, chunk).unwrap();
        original.revalidate().unwrap();
        assert_eq!(original.snapshot().unwrap(), original_identity);
        assert_eq!(std::fs::read_dir(generations).unwrap().count(), 1);
        let mut local_config = config.clone();
        local_config.init_mode = InitMode::Strict;
        let (kura, _) = Kura::new_with_configured_lane_catalog(
            &local_config,
            &nexus.lane_config,
            &nexus.configured_lane_catalog,
        )
        .unwrap();
        let mut restored = snapshot::try_read_snapshot(
            &execution,
            output.join("snapshots"),
            &kura,
            &manifests,
            &nexus,
            LiveQueryStore::start_test,
            BlockCount(3),
            chunk,
            recipient.public_key(),
            &chain,
            &network,
            &crate::state::default_zk_config(),
            #[cfg(feature = "telemetry")]
            crate::telemetry::StateTelemetry::default(),
            &buffers,
        )
        .unwrap();
        let mut gov = restored.gov.clone();
        gov.citizenship_bond_amount = 0_u64.into();
        restored.set_gov(gov);
        restored.set_pipeline(pipeline);
        assert_eq!(restored.committed_height(), 2);
        let local: Arc<State> = Arc::from(restored);
        let _prepared = node::prepare(node::PrepareInputs {
            state: Arc::clone(&local),
            events: tokio::sync::broadcast::channel(64).0,
            genesis: None,
            genesis_account: authority,
            consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
        })
        .unwrap();
        assert_eq!(local.committed_height(), 3);
        assert_eq!(
            snapshot::canonical_state_snapshot_hash(&local).unwrap(),
            expected
        );
        received.revalidate().unwrap();
    });
}

#[derive(Clone, Copy)]
enum Fault<'a> {
    CorruptChunk,
    WrongIndex,
    Truncated,
    Finish,
    ReplaceSealedArtifact,
    Expired,
    LateDescriptor(&'a Cell<Instant>),
    LateArtifact(&'a Cell<Instant>),
    LateRange(&'a Cell<Instant>),
    LateFinish(&'a Cell<Instant>),
    #[cfg(unix)]
    ReplaceLocalLock,
}
struct Changed<'a> {
    source: &'a mut ExportedCheckpoint,
    destination: &'a Path,
    fault: Fault<'a>,
}

struct ChangedDestination<'a> {
    source: &'a mut ExportedCheckpoint,
    destination: PathBuf,
    first_length: u64,
    append: bool,
    #[cfg(windows)]
    writer_excluded: bool,
    mutated: bool,
}

impl ChangedDestination<'_> {
    fn open_writer(&self) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.destination)
    }

    // Only alter the destination. The transport's original digest must still match.
    fn mutate(&mut self) -> Attempt<()> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mut file = self.open_writer().map_err(io)?;
        if self.append {
            file.seek(SeekFrom::Start(self.first_length)).map_err(io)?;
            file.write_all(b"unexpected appended bytes").map_err(io)?;
        } else {
            let mut byte = [0];
            file.read_exact(&mut byte).map_err(io)?;
            byte[0] ^= 1;
            file.seek(SeekFrom::Start(0)).map_err(io)?;
            file.write_all(&byte).map_err(io)?;
        }
        file.sync_all().map_err(io)?;
        self.mutated = true;
        Ok(())
    }
}

impl CheckpointTransport for ChangedDestination<'_> {
    fn deadline(&self) -> Option<Instant> {
        self.source.deadline()
    }
    fn descriptor(&mut self) -> Attempt<PackageDescriptorV1> {
        self.source.descriptor()
    }
    fn artifact(&mut self, index: u64) -> Attempt<ArtifactV1> {
        #[cfg(windows)]
        if index == 1 {
            // The first file is now sealed and closed. Exercise real modification
            // at the first possible point, before verification of the package.
            assert!(self.writer_excluded);
            self.mutate()?;
        }
        self.source.artifact(index)
    }
    fn read_range(&mut self, index: u64, offset: u64, output: &mut [u8]) -> Attempt<()> {
        self.source.read_range(index, offset, output)?;
        if index == 0 && offset > 0 && offset + output.len() as u64 == self.first_length {
            // The receiver has written earlier chunks but has not sealed this file yet.
            #[cfg(windows)]
            {
                let error = self
                    .open_writer()
                    .expect_err("partial artifact excludes writers");
                assert_eq!(error.raw_os_error(), Some(32), "expected sharing violation");
                assert_eq!(std::fs::metadata(&self.destination).unwrap().len(), offset);
                self.writer_excluded = true;
            }
            #[cfg(not(windows))]
            self.mutate()?;
        }
        Ok(())
    }
    fn finish(&mut self, expected: &PackageDescriptorV1) -> Attempt<()> {
        self.source.finish(expected)
    }
}

#[test]
fn portable_transfer_transport_rejects_destination_changes_before_first_sealed_snapshot() {
    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut source = provider(&fixture, &budget);
        let descriptor = source.descriptor().unwrap();
        let first_length = source.artifact(0).unwrap().length;
        let mut policy = limits();
        policy.chunk_bytes = NonZeroUsize::new(1024).unwrap();
        assert!(first_length > policy.chunk_bytes.get() as u64);
        for append in [false, true] {
            let output = fixture
                .directory
                .path()
                .join(format!("destination-changed-{append}"));
            let mut changed = ChangedDestination {
                source: &mut source,
                destination: output.join(relative(&descriptor, 0).unwrap()),
                first_length,
                append,
                #[cfg(windows)]
                writer_excluded: false,
                mutated: false,
            };
            let result = receive_checkpoint(
                &mut changed,
                &descriptor,
                fixture.source.state().chain_id_ref(),
                *fixture.source.state().network_id_ref(),
                policy,
                &budget,
                &output,
            );
            assert!(
                changed.mutated,
                "fixture must alter the destination before package verification"
            );
            assert!(matches!(
                result,
                Err(ExecutionAttemptError::Rejected(Error::Invalid(_)))
            ));
            assert!(!output.join(TRANSFER_MARKER).exists());
        }
    });
}
impl CheckpointTransport for Changed<'_> {
    fn deadline(&self) -> Option<Instant> {
        match self.fault {
            Fault::Expired => Some(Instant::now()),
            // Sampling again after the response would incorrectly extend the deadline.
            Fault::LateDescriptor(clock)
            | Fault::LateArtifact(clock)
            | Fault::LateRange(clock)
            | Fault::LateFinish(clock) => Some(clock.get() + Duration::from_secs(1)),
            _ => None,
        }
    }
    fn descriptor(&mut self) -> Attempt<PackageDescriptorV1> {
        assert!(!matches!(self.fault, Fault::Expired));
        let descriptor = self.source.descriptor()?;
        if let Fault::LateDescriptor(clock) = self.fault {
            clock.set(clock.get() + Duration::from_secs(1));
        }
        Ok(descriptor)
    }
    fn artifact(&mut self, index: u64) -> Attempt<ArtifactV1> {
        let mut value = self.source.artifact(index)?;
        if let Fault::LateArtifact(clock) = self.fault {
            assert_eq!(index, 0);
            clock.set(clock.get() + Duration::from_secs(1));
        }
        if matches!(self.fault, Fault::WrongIndex) {
            value.index += 1;
        }
        Ok(value)
    }
    fn read_range(&mut self, index: u64, offset: u64, output: &mut [u8]) -> Attempt<()> {
        self.source.read_range(index, offset, output)?;
        match self.fault {
            Fault::LateRange(clock) => {
                assert_eq!((index, offset), (0, 0));
                clock.set(clock.get() + Duration::from_secs(1));
            }
            Fault::CorruptChunk => output[0] ^= 1,
            Fault::Truncated => {
                return Err(io(std::io::Error::new(
                    ErrorKind::UnexpectedEof,
                    "original range ended",
                )));
            }
            _ => {}
        }
        Ok(())
    }
    fn finish(&mut self, expected: &PackageDescriptorV1) -> Attempt<()> {
        self.source.finish(expected)?;
        if let Fault::LateFinish(clock) = self.fault {
            clock.set(clock.get() + Duration::from_secs(1));
        }
        let root = self.destination.join("kura");
        assert!(
            crate::kura::Kura::acquire_store_root_lock(&root, false).is_err(),
            "a concurrent Kura open must not succeed during delivery"
        );
        if matches!(self.fault, Fault::ReplaceSealedArtifact) {
            // Keep the bytes identical. The original signed artifact must still be present.
            let path = self.destination.join(relative(expected, 2)?);
            let original = self.destination.join("original-signature");
            std::fs::rename(&path, &original).unwrap();
            std::fs::copy(&original, &path).unwrap();
        }
        #[cfg(unix)]
        if matches!(self.fault, Fault::ReplaceLocalLock) {
            let path = root.join(crate::kura::STORE_ROOT_LOCK_FILE_NAME);
            std::fs::rename(&path, root.join("original-lock")).unwrap();
            RetainedFile::create_new_private(path)
                .unwrap()
                .seal()
                .unwrap();
        }
        if matches!(self.fault, Fault::Finish) {
            return Err(io(std::io::Error::new(
                ErrorKind::WouldBlock,
                "original source busy",
            )));
        }
        Ok(())
    }
}

#[test]
fn portable_transfer_rejects_late_responses_before_writing_or_publishing() {
    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut source = provider(&fixture, &budget);
        let descriptor = source.descriptor().unwrap();
        let start = Instant::now();
        let clock = Cell::new(start);
        for (index, fault) in [
            Fault::LateDescriptor(&clock),
            Fault::LateArtifact(&clock),
            Fault::LateRange(&clock),
            Fault::LateFinish(&clock),
        ]
        .into_iter()
        .enumerate()
        {
            clock.set(start);
            let output = fixture.directory.path().join(format!("late-{index}"));
            let result = receive_checkpoint_with_clock(
                &mut Changed {
                    source: &mut source,
                    destination: &output,
                    fault,
                },
                &descriptor,
                fixture.source.state().chain_id_ref(),
                *fixture.source.state().network_id_ref(),
                limits(),
                &budget,
                &output,
                || clock.get(),
            );
            assert!(matches!(
                result,
                Err(ExecutionAttemptError::Rejected(Error::Io(ref original)))
                    if original.kind() == ErrorKind::TimedOut
            ));
            assert_eq!(clock.get(), start + Duration::from_secs(1));
            assert!(!output.join(TRANSFER_MARKER).exists());
            let first = output.join(relative(&descriptor, 0).unwrap());
            match fault {
                Fault::LateDescriptor(_) => assert!(!output.exists()),
                Fault::LateArtifact(_) => assert!(!first.exists()),
                Fault::LateRange(_) => assert_eq!(std::fs::metadata(first).unwrap().len(), 0),
                Fault::LateFinish(_) => assert!(first.exists()),
                _ => unreachable!(),
            }
        }
    });
}

#[test]
fn portable_transfer_transport_rejects_partial_corrupt_foreign_and_changed_sources() {
    run(|| {
        let fixture = crate::snapshot::tests::transferred_checkpoint_fixture();
        let budget = AllocationBudget::new(32 * 1024 * 1024);
        let mut source = provider(&fixture, &budget);
        let descriptor = source.descriptor().unwrap();
        let chain = fixture.source.state().chain_id_ref();
        let network = *fixture.source.state().network_id_ref();
        for (index, fault) in [
            Fault::CorruptChunk,
            Fault::WrongIndex,
            Fault::Truncated,
            Fault::Finish,
            Fault::ReplaceSealedArtifact,
            Fault::Expired,
            #[cfg(unix)]
            Fault::ReplaceLocalLock,
        ]
        .into_iter()
        .enumerate()
        {
            let output = fixture.directory.path().join(format!("refused-{index}"));
            let result = receive_checkpoint(
                &mut Changed {
                    source: &mut source,
                    destination: &output,
                    fault,
                },
                &descriptor,
                chain,
                network,
                limits(),
                &budget,
                &output,
            );
            assert!(result.is_err());
            if matches!(fault, Fault::ReplaceSealedArtifact) {
                assert!(output.join("original-signature").exists());
                assert!(matches!(
                    result,
                    Err(ExecutionAttemptError::Rejected(Error::Invalid(
                        "original package artifact changed"
                    )))
                ));
            }
            if matches!(fault, Fault::Expired) {
                assert!(!output.exists());
                assert!(matches!(
                    result,
                    Err(ExecutionAttemptError::Rejected(Error::Io(ref original)))
                        if original.kind() == ErrorKind::TimedOut
                ));
            }
            #[cfg(unix)]
            if matches!(fault, Fault::ReplaceLocalLock) {
                assert!(output.join("kura/original-lock").exists());
                assert!(matches!(
                    result,
                    Err(ExecutionAttemptError::Rejected(Error::Io(_)))
                ));
            }
            if matches!(fault, Fault::Truncated | Fault::Finish) {
                assert!(
                    matches!(result, Err(ExecutionAttemptError::Rejected(Error::Io(ref original)))
                    if original.kind() == if matches!(fault, Fault::Truncated) { ErrorKind::UnexpectedEof } else { ErrorKind::WouldBlock })
                );
            }
            assert!(
                !output.join(TRANSFER_MARKER).exists(),
                "failed transfer cannot publish completion"
            );
        }
        let output = fixture.directory.path().join("foreign");
        assert!(
            receive_checkpoint(
                &mut source,
                &descriptor,
                &ChainId::from("foreign"),
                network,
                limits(),
                &budget,
                &output
            )
            .is_err()
        );
        assert!(!output.exists());
        let mut too_many = limits();
        too_many.max_artifacts = NonZeroUsize::new(1).unwrap();
        assert!(
            receive_checkpoint(
                &mut source,
                &descriptor,
                chain,
                network,
                too_many,
                &budget,
                &output
            )
            .is_err()
        );
        let mut too_large = limits();
        too_large.max_total_bytes = NonZeroU64::new(1).unwrap();
        assert!(
            receive_checkpoint(
                &mut source,
                &descriptor,
                chain,
                network,
                too_large,
                &budget,
                &output
            )
            .is_err()
        );
        assert!(!output.exists());
        let original_budget = AllocationBudget::new(1);
        let refused = receive_checkpoint(
            &mut source,
            &descriptor,
            chain,
            network,
            limits(),
            &original_budget,
            &output,
        );
        assert!(matches!(refused, Err(ExecutionAttemptError::Deferred(_))));
        assert!(
            !output.exists(),
            "original resource refusal precedes fresh directory creation"
        );
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        let refused = receive_checkpoint(
            &mut source,
            &descriptor,
            chain,
            network,
            limits(),
            &budget,
            &output,
        );
        assert!(
            matches!(refused, Err(ExecutionAttemptError::Deferred(ref original))
            if matches!(original.allocation_refusal(), Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) if budget.is_source_of(release)))
        );
        assert!(!output.exists());
        drop(held);
        let mut received = receive_checkpoint(
            &mut source,
            &descriptor,
            chain,
            network,
            limits(),
            &budget,
            &output,
        )
        .unwrap();
        assert!(output.join(TRANSFER_MARKER).exists());
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
            .unwrap();
        assert!(matches!(
            received.snapshot_chunk_size(),
            Err(ExecutionAttemptError::Deferred(_))
        ));
        assert!(matches!(
            received.merkle_output_buffer(1024),
            Err(ExecutionAttemptError::Deferred(ref original))
            if matches!(original.allocation_refusal(), Some(iroha_allocation::AllocationRefusal::Capacity { release, .. }) if budget.is_source_of(release))
        ));
        drop(held);
        let payload_len = received.originals.as_slice()[0].artifact.length;
        received.originals.as_mut_slice()[0].artifact.length = u64::MAX;
        assert!(matches!(
            received.snapshot_chunk_size(),
            Err(ExecutionAttemptError::Rejected(Error::Invalid(
                "Merkle sidecar cannot describe the received snapshot"
            )))
        ));
        received.originals.as_mut_slice()[0].artifact.length = payload_len;
        let chunk = received.snapshot_chunk_size().unwrap();
        assert_eq!(chunk, fixture.snapshot_config.merkle_chunk_size_bytes);
        let limit = crate::snapshot::snapshot_merkle_max_bytes(payload_len, chunk);
        let before = budget.reserved_bytes();
        let sidecar = received.merkle_output_buffer(limit).unwrap();
        assert_eq!(budget.reserved_bytes() - before, limit as usize);
        drop(sidecar);
        assert_eq!(budget.reserved_bytes(), before);
        received.revalidate().unwrap();
        std::fs::write(output.join(TRANSFER_MARKER), b"changed").unwrap();
        assert!(received.revalidate().is_err());
        assert!(source.artifact(u64::MAX).is_err());
        assert!(source.read_range(0, u64::MAX, &mut [0; 1]).is_err());
        assert!(source.read_range(0, 0, &mut []).is_err());
        let marker_index = descriptor.height + FIXED_ARTIFACTS - 1;
        let path = fixture
            .directory
            .path()
            .join("transfer")
            .join(TRANSFER_MARKER);
        let mut changed = std::fs::read(&path).unwrap();
        changed.push(b' ');
        std::fs::write(&path, changed).unwrap();
        assert!(source.read_range(marker_index, 0, &mut [0; 1]).is_err());
        assert!(source.finish(&descriptor).is_err());
    });
}
