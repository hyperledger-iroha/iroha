//! Publication signatures, stream permissions, multi-rendition ordering and crash recovery.

use super::*;
use clap::Parser;

#[derive(Parser)]
struct Watch {
    #[command(flatten)]
    args: IngestWatchArgs,
}

fn tempdir() -> tempfile::TempDir {
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn stream_hash() -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"stream"))
}

fn watch(dir: &Path, rendition: &str, extra: &[&str]) -> Result<IngestWatchArgs, clap::Error> {
    Watch::try_parse_from(
        [
            "watch",
            "--source-dir",
            dir.to_str().unwrap(),
            "--event-id",
            "concert",
            "--stream-id",
            "stage",
            "--rendition-id",
            rendition,
            "--ladder-preset",
            "fhd-1080p-av1",
            "--sequence-start",
            "42",
            "--da-sequence-start",
            "7",
            "--da-chunk-size",
            "1024",
        ]
        .into_iter()
        .chain(extra.iter().copied()),
    )
    .map(|watch| watch.args)
}

fn signed_args(dir: &Path, rendition: &str) -> IngestWatchArgs {
    watch(
        dir,
        rendition,
        &["--stream-transaction-hash", &stream_hash().to_string()],
    )
    .unwrap()
}

fn process(
    journal: &PublisherJournal,
    source: &Path,
    layout: &IngestOutputLayout,
    options: &PublicationOptions<'_>,
    config: &Config,
) -> Result<Option<IngestSummary>> {
    journal.process(
        source,
        layout,
        options,
        config,
        &[],
        &DriftAnchors::new(0)?,
        None,
    )
}

#[test]
fn open_stream_reserves_typed_event_stream_and_lane() {
    assert!(
        OpenStreamArgs::require_paid_intent(&FeePaymentIntent::authority(Vec::new(), None))
            .is_err()
    );
    let mut limit = iroha_data_model::transaction::FeeChargeLimit {
        kind: FeeChargeKind::Nexus,
        asset_definition_id: iroha_data_model::asset::AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("music", "universal").unwrap(),
            "xor".parse().unwrap(),
        ),
        max_amount: 1u32.into(),
    };
    assert!(
        OpenStreamArgs::require_paid_intent(&FeePaymentIntent::authority(
            vec![limit.clone()],
            None
        ))
        .is_ok()
    );
    limit.max_amount = 0u32.into();
    assert!(
        OpenStreamArgs::require_paid_intent(&FeePaymentIntent::authority(vec![limit], None))
            .is_err()
    );
    let args = OpenStreamArgs {
        event_id: "concert".into(),
        stream_id: "stage".into(),
        da_lane: 3,
    };
    let metadata = args.metadata(Metadata::default()).unwrap();
    assert_eq!(
        metadata
            .get("taikai.event_id")
            .unwrap()
            .try_into_any::<String>()
            .unwrap(),
        "concert"
    );
    assert_eq!(
        metadata
            .get("taikai.stream_id")
            .unwrap()
            .try_into_any::<String>()
            .unwrap(),
        "stage"
    );
    assert_eq!(
        metadata
            .get("taikai.lane_id")
            .unwrap()
            .try_into_any::<u32>()
            .unwrap(),
        3
    );
    assert!(args.metadata(metadata).is_err());
    let invalid = OpenStreamArgs {
        stream_id: " ".into(),
        ..args
    };
    assert!(invalid.metadata(Metadata::default()).is_err());
}

#[test]
fn publication_requires_a_single_paid_stream_and_an_operator() {
    let tmp = tempdir();
    let key = crate::fallback_config().key_pair.public_key().to_string();
    let hash = stream_hash().to_string();
    assert!(
        watch(
            tmp.path(),
            "main",
            &["--publish-da", "--operator-public-key", &key]
        )
        .is_err()
    );
    assert!(
        watch(
            tmp.path(),
            "main",
            &["--publish-da", "--stream-transaction-hash", &hash]
        )
        .is_err()
    );
    assert!(
        watch(
            tmp.path(),
            "main",
            &["--stream-transaction-hash", &hash, "--da-epoch", "1"]
        )
        .is_err()
    );
    let args = watch(
        tmp.path(),
        "main",
        &[
            "--publish-da",
            "--operator-public-key",
            &key,
            "--stream-transaction-hash",
            &hash,
        ],
    )
    .unwrap();
    let opts = PublicationOptions::new(&args).unwrap();
    assert_eq!(
        opts.da.epoch,
        TaikaiStreamBindingV1::new(stream_hash()).epoch()
    );
    assert_eq!(opts.da.erasure_profile.parity_shards, 2);
}

#[test]
fn signed_fragments_bind_exact_da_manifest_car_and_envelope_across_renditions() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, vec![0x42; 2048])?;
    let args = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let first = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(
        (first.sequence, first.da_sequence, first.segment_start_pts),
        (42, 7, 0)
    );
    let request: DaIngestRequest = norito::decode_canonical(&fs::read(&first.da_request_path)?)?;
    request.verify_signatures()?;
    assert_eq!(request.sequence, 7);
    assert_eq!(
        request.epoch,
        TaikaiStreamBindingV1::new(stream_hash()).epoch()
    );
    assert_eq!(
        request.norito_manifest,
        Some(fs::read(&first.manifest_path)?)
    );
    let manifest = DaManifestV1::decode_canonical(request.norito_manifest.as_deref().unwrap())?;
    let (canonical, envelope) =
        prepare_publication(&request, manifest.issued_at_unix, &options.rent)?;
    assert_eq!(canonical, manifest);
    let envelope_bytes = fs::read(&first.bundle.envelope_out)?;
    assert_eq!(norito::to_bytes(&envelope)?, envelope_bytes);
    assert_eq!(envelope.ingest.chunk_count, 2);
    let entry = request
        .metadata
        .items
        .iter()
        .find(|item| item.key == "taikai.ssm")
        .unwrap();
    assert_eq!(entry.value, fs::read(first.ssm_path.as_ref().unwrap())?);
    let mut ssm: TaikaiSegmentSigningManifestV1 = norito::decode_canonical(&entry.value)?;
    ssm.signature
        .verify(config.key_pair.public_key(), &ssm.body)?;
    assert_eq!(ssm.body.stream.transaction_hash, stream_hash());
    assert_eq!(ssm.body.publisher_account, config.account);
    assert_eq!(ssm.body.segment_sequence, 42);
    assert_eq!(ssm.body.manifest_hash, first.manifest_hash);
    assert_eq!(ssm.body.car_digest, first.bundle.car_pointer.car_digest);
    assert_eq!(
        ssm.body.segment_envelope_hash,
        BlobDigest::from_hash(blake3::hash(&envelope_bytes))
    );
    ssm.body.segment_sequence += 1;
    assert!(
        ssm.signature
            .verify(config.key_pair.public_key(), &ssm.body)
            .is_err()
    );
    let alt_args = signed_args(tmp.path(), "alt");
    let alt_opts = PublicationOptions::new(&alt_args)?;
    let alt = PublisherJournal::open(&alt_opts, &config, &layout)?;
    let second = process(&alt, &source, &layout, &alt_opts, &config)?.unwrap();
    assert_eq!(
        (
            second.sequence,
            second.da_sequence,
            second.segment_start_pts
        ),
        (42, 8, 0)
    );
    assert_ne!(first.da_request_path, second.da_request_path);
    assert!(process(&journal, &source, &layout, &options, &config)?.is_none());
    let next = tmp.path().join("0002.m4s");
    fs::write(&next, b"new segment")?;
    let third = process(&journal, &next, &layout, &options, &config)?.unwrap();
    assert_eq!(
        (third.sequence, third.da_sequence, third.segment_start_pts),
        (43, 9, 2_000_000)
    );
    Ok(())
}

#[test]
fn invalid_retention_cannot_reserve_a_publication_sequence() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"media")?;
    for (replicas, tag, flag) in [
        (0, "da.taikai.live", "--da-required-replicas"),
        (1, "", "--da-governance-tag"),
        (1, " leading", "--da-governance-tag"),
        (1, "trailing ", "--da-governance-tag"),
        (1, "control\ncharacter", "--da-governance-tag"),
    ] {
        let mut args = signed_args(tmp.path(), "main");
        args.da_required_replicas = replicas;
        args.da_governance_tag = tag.into();
        let options = PublicationOptions::new(&args)?;
        let journal = PublisherJournal::open(&options, &config, &layout)?;
        assert!(
            journal
                .resume(&options)
                .unwrap_err()
                .to_string()
                .contains(flag)
        );
        assert!(process(&journal, &source, &layout, &options, &config).is_err());
        let (_lock, cursor) = journal.locked_cursor()?;
        assert!(cursor.pending.is_none());
        assert_eq!(cursor.next_da_sequence, 7);
    }
    Ok(())
}

#[test]
fn oversized_metadata_leaves_the_shared_sequence_available() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"media")?;
    let args = signed_args(tmp.path(), "main");
    let mut options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    options.extra = Some(ExtraMetadata {
        items: vec![MetadataEntry::new(
            "caption",
            vec![0; 300 * 1024],
            MetadataVisibility::Public,
        )],
    });
    let err = process(&journal, &source, &layout, &options, &config)
        .err()
        .expect("oversized envelope");
    assert!(err.to_string().contains("Taikai envelope exceeds"), "{err}");
    assert!(journal.locked_cursor()?.1.pending.is_none());
    options.extra = None;
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!((summary.sequence, summary.da_sequence), (42, 7));
    Ok(())
}

#[test]
fn interrupted_publish_recovers_exact_signed_bytes_after_source_rotation() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"original media")?;
    let mut args = signed_args(tmp.path(), "main");
    args.da_hot_retention_secs = 20;
    args.da_cold_retention_secs = 60;
    let mut options = PublicationOptions::new(&args)?;
    options.rent.egress_credit_per_gib = "0.004".parse()?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let blocked_car = layout.allocate_paths(&source, 42, 7).car;
    fs::create_dir(&blocked_car)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    let expected = norito::to_bytes(&journal.locked_cursor()?.1.pending.unwrap().request)?;
    drop(journal);
    fs::remove_dir(&blocked_car)?;
    fs::remove_file(&source)?;
    let original_retention = options.da.retention_policy.clone();
    let defaults = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&defaults)?;
    assert_ne!(options.da.retention_policy, original_retention);
    let restart = PublisherJournal::open(&options, &config, &layout)?;
    assert_eq!(
        restart.resume(&options)?,
        (
            None,
            Some(PendingSource {
                source: "0001.m4s".into(),
                sequence: 7,
                retention: original_retention,
            }),
            0
        )
    );
    let alt_args = signed_args(tmp.path(), "alt");
    let alt_opts = PublicationOptions::new(&alt_args)?;
    let sibling = tmp.path().join("0002.m4s");
    fs::write(&sibling, b"waiting for the original fragment")?;
    let saved = restart.dir.read(CURSOR, MAX_CURSOR_BYTES)?;
    for watcher in [&alt_opts, &options] {
        assert!(process(&restart, &sibling, &layout, watcher, &config)?.is_none());
        assert_eq!(restart.dir.read(CURSOR, MAX_CURSOR_BYTES)?, saved);
    }
    let mut unrelated = signed_args(tmp.path(), "main");
    unrelated.event_id = "other".into();
    let other = PublicationOptions::new(&unrelated)?;
    assert!(
        PublisherJournal::open(&other, &config, &layout)?
            .resume(&other)
            .is_err()
    );
    // Even an already open journal must bind the signed request and its envelope.
    let mut wrong_owner = config.clone();
    wrong_owner
        .account
        .clone_from(&iroha_test_samples::ALICE_ID);
    assert!(matches!(
        process(&restart, &source, &layout, &options, &wrong_owner),
        Err(error) if error.to_string().contains("pending Taikai request differs")
    ));
    assert!(matches!(
        process(&restart, &source, &layout, &other, &config),
        Err(error) if error.to_string().contains("pending Taikai manifest differs")
    ));
    let summary = process(&restart, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(fs::read(summary.da_request_path)?, expected);
    assert_eq!(
        restart.resume(&options)?,
        (Some("0001.m4s".into()), None, 2_000_000)
    );
    assert!(restart.locked_cursor()?.1.pending.is_none());
    assert!(process(&restart, &source, &layout, &options, &config)?.is_none());
    let resumed = process(&restart, &sibling, &layout, &alt_opts, &config)?.unwrap();
    assert_eq!(resumed.da_sequence, 8);
    assert_eq!(resumed.sequence, 42);
    Ok(())
}

#[test]
fn offline_drafts_have_no_ssm_and_forbid_reserved_or_private_metadata() -> Result<()> {
    let tmp = tempdir();
    let mut args = watch(tmp.path(), "main", &[])?;
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("one.m4s");
    fs::write(&source, b"draft")?;
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert!(summary.ssm_path.is_none());
    let request: DaIngestRequest = norito::decode_canonical(&fs::read(summary.da_request_path)?)?;
    assert!(
        request
            .metadata
            .items
            .iter()
            .all(|entry| entry.key != "taikai.ssm" && entry.key != "taikai.stream_transaction")
    );
    let metadata = tmp.path().join("metadata.json");
    args.metadata_json = Some(metadata.clone());
    for (key, visibility) in [
        ("taikai.ssm", MetadataVisibility::Public),
        ("provider", MetadataVisibility::GovernanceOnly),
    ] {
        fs::write(
            &metadata,
            json::to_vec(&ExtraMetadata {
                items: vec![MetadataEntry::new(key, vec![0], visibility)],
            })?,
        )?;
        assert!(PublicationOptions::new(&args).is_err());
    }
    Ok(())
}

#[test]
fn summary_reopens_without_duplication_and_repairs_only_a_matching_partial_entry() -> Result<()> {
    let tmp = tempdir();
    let path = tmp.path().join("summary.ndjson");
    let first = b"{\"sequence\":1}\n";
    let second = b"{\"sequence\":2}\n";
    let mut log = IngestSummaryLog::create(&path)?;
    let start = log.position()?;
    log.append_entry(first, &start)?;
    let mut log = IngestSummaryLog::create(&path)?;
    log.append_entry(first, &start)?;
    let next = log.position()?;
    log.file.write_all(&second[..6])?;
    log.append_entry(second, &next)?;
    assert_eq!(
        fs::read(&path)?,
        [first.as_slice(), second.as_slice()].concat()
    );
    let third = log.position()?;
    log.file.write_all(b"foreign")?;
    assert!(log.append_entry(second, &third).is_err());
    assert!(fs::read(&path)?.ends_with(b"foreign"));
    Ok(())
}

#[test]
fn only_last_rendition_signs_checkpoint_and_unblocks_the_next_window() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let hash = stream_hash().to_string();
    let live = [
        "--stream-transaction-hash",
        &hash,
        "--da-hot-retention-secs",
        "20",
        "--da-cold-retention-secs",
        "60",
    ];
    let mut args = watch(tmp.path(), "main", &live)?;
    args.checkpoint_segments = Some(1);
    args.checkpoint_renditions = vec!["main".into(), "alt".into()];
    assert!(
        Checkpoint::from_args(&args).is_err(),
        "a checkpoint lineage starts at zero"
    );
    args.sequence_start = 0;
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let first = tmp.path().join("001.m4s");
    let next = tmp.path().join("002.m4s");
    fs::write(&first, b"frame one")?;
    fs::write(&next, b"frame two")?;
    let main = process(&journal, &first, &layout, &options, &config)?.unwrap();
    assert!(main.trm_path.is_none());
    assert!(process(&journal, &next, &layout, &options, &config)?.is_none());
    let mut other = watch(tmp.path(), "alt", &live)?;
    other.checkpoint_segments = Some(1);
    other.sequence_start = 0;
    other.checkpoint_renditions = vec!["alt".into(), "main".into()];
    let alt_opts = PublicationOptions::new(&other)?;
    let alt_journal = PublisherJournal::open(&alt_opts, &config, &layout)?;
    let alt = process(&alt_journal, &first, &layout, &alt_opts, &config)?.unwrap();
    let live_retention = RetentionPolicy {
        hot_retention_secs: 20,
        cold_retention_secs: 60,
        required_replicas: 5,
        storage_class: parse_storage_class("hot")?,
        governance_tag: GovernanceTag::new("da.taikai.live"),
    };
    for summary in [&main, &alt] {
        let request: DaIngestRequest =
            norito::decode_canonical(&fs::read(&summary.da_request_path)?)?;
        request.verify_signatures()?;
        let manifest = DaManifestV1::decode_canonical(request.norito_manifest.as_deref().unwrap())?;
        assert_eq!(request.retention_policy, live_retention);
        assert_eq!(manifest.retention_policy, live_retention);
        assert_eq!(
            manifest.rent_quote,
            options.rent.quote_media(request.total_size, 60)?
        );
        for (key, expected) in [
            ("taikai.replication.hot_retention_secs", "20"),
            ("taikai.replication.cold_retention_secs", "60"),
            ("taikai.availability_class", "hot"),
        ] {
            let entry = manifest
                .metadata
                .items
                .iter()
                .find(|item| item.key == key)
                .unwrap();
            assert_eq!(entry.value, expected.as_bytes());
        }
    }
    let encoded = fs::read(alt.trm_path.unwrap())?;
    let route: TaikaiRoutingManifestV1 = norito::decode_canonical(&encoded)?;
    route.validate()?;
    assert_eq!(route.segment_window, TaikaiSegmentWindow::new(0, 0));
    assert_eq!(
        route.alias_binding,
        TaikaiStreamBindingV1::new(stream_hash()).alias_binding()
    );
    assert_eq!(route.renditions.len(), 2);
    assert!(
        route
            .renditions
            .iter()
            .all(|r| r.availability_class == TaikaiAvailabilityClass::Hot)
    );
    assert_eq!(route.renditions[0].latest_manifest_hash, alt.manifest_hash);
    assert_eq!(route.renditions[1].latest_manifest_hash, main.manifest_hash);
    assert_eq!(route.renditions[1].latest_car, main.bundle.car_pointer);
    let mut request: DaIngestRequest = norito::decode_canonical(&fs::read(alt.da_request_path)?)?;
    request.verify_signatures()?;
    let entry = request
        .metadata
        .items
        .iter_mut()
        .find(|entry| entry.key == "taikai.trm")
        .unwrap();
    assert_eq!(entry.value, encoded);
    entry.value[0] ^= 1;
    assert!(request.verify_signatures().is_err());
    let continued = process(&journal, &next, &layout, &options, &config)?.unwrap();
    assert_eq!((continued.sequence, continued.da_sequence), (1, 9));
    Ok(())
}

#[test]
fn watcher_discovers_closed_fragments_in_order_and_preserves_the_summary() -> Result<()> {
    let tmp = tempdir();
    let output = tmp.path().join("out");
    let summary = tmp.path().join("summary.ndjson");
    let mut args = watch(tmp.path(), "main", &[])?;
    args.output_root = Some(output.clone());
    args.summary_out = Some(summary.clone());
    args.max_segments = Some(2);
    fs::write(tmp.path().join("002.m4s"), b"second")?;
    fs::write(tmp.path().join("001.m4s"), b"first")?;
    fs::write(tmp.path().join("000.m4s.part"), b"incomplete")?;
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    args.run(&mut context)?;
    let lines = fs::read_to_string(&summary)?;
    let values: Vec<Value> = lines
        .lines()
        .map(json::from_str)
        .collect::<Result<_, _>>()?;
    assert_eq!(values.len(), 2);
    assert!(
        values[0]
            .get("payload")
            .unwrap()
            .as_str()
            .unwrap()
            .ends_with("001.m4s")
    );
    assert_eq!(values[1].get("sequence").and_then(Value::as_u64), Some(43));
    assert_eq!(
        values[1].get("da_sequence").and_then(Value::as_u64),
        Some(8)
    );
    let mut invalid = watch(tmp.path(), "main", &[])?;
    invalid.summary_out = Some(tmp.path().join("001.m4s"));
    invalid.output_root = Some(output);
    invalid.max_segments = Some(0);
    assert!(invalid.run(&mut context).is_err());
    assert_eq!(fs::read(tmp.path().join("001.m4s"))?, b"first");
    Ok(())
}

/// Simulate the Torii protocol at the two uncertain HTTP boundaries, keeping
/// actual receipt verification, PDP commitments and producer signatures.
struct InterruptedPublication<'a> {
    operator: iroha_crypto::KeyPair,
    config: &'a Config,
    attempts: std::cell::Cell<usize>,
    original: std::cell::RefCell<Vec<u8>>,
    witnessed: std::cell::RefCell<Vec<u8>>,
}

impl InterruptedPublication<'_> {
    fn proposal(&self, request: &DaIngestRequest) -> Result<PublishedPin> {
        use iroha_data_model::{
            da::{
                commitment::DaProofScheme,
                ingest::{DaPinScopeV1, DaStripeLayout},
            },
            sorafs::pin_registry::ManifestDigest,
        };
        let bytes = request.norito_manifest.as_deref().unwrap();
        let manifest = DaManifestV1::decode_canonical(bytes)?;
        let manifest_hash = BlobDigest::from_hash(blake3::hash(bytes));
        let (root, pdp) = sorafs_manifest::da::source_commitments(
            &request.payload,
            request.chunk_size,
            *manifest_hash.as_bytes(),
            iroha_torii_shared::da::sampling::compute_sample_window(request.total_size),
            manifest.issued_at_unix,
        )?;
        let mut receipt = DaIngestReceipt {
            client_blob_id: request.client_blob_id,
            lane_id: request.lane_id,
            epoch: request.epoch,
            blob_hash: request.payload_hash,
            chunk_root: BlobDigest::new(root),
            manifest_hash,
            storage_ticket: manifest.storage_ticket,
            pdp_commitment: Some(norito::encode_canonical(&pdp)?),
            retention_policy: request.retention_policy.clone(),
            stripe_layout: DaStripeLayout {
                total_stripes: manifest.total_stripes,
                shards_per_stripe: manifest.shards_per_stripe,
                row_parity_stripes: manifest.erasure_profile.row_parity_stripes,
            },
            queued_at_unix: manifest.issued_at_unix,
            rent_quote: manifest.rent_quote,
            operator_signature: DaIngestReceipt::signature_placeholder(),
        };
        receipt.operator_signature = iroha_crypto::Signature::try_new(
            self.operator.private_key(),
            &receipt.operator_signing_bytes(request.sequence)?,
        )?;
        let scope = DaPinScopeProposalV1::new(
            DaPinScopeV1::new(
                &request.authorization(),
                manifest.storage_ticket,
                ManifestDigest::new(*manifest_hash.as_bytes()),
                None,
            ),
            receipt
                .commitment_record(request.sequence, DaProofScheme::SorafsPorBlake3)
                .pin_scope_digest(),
        );
        Ok(PublishedPin { receipt, scope })
    }
}

impl PublicationSink for InterruptedPublication<'_> {
    fn publish(
        &self,
        bytes: &[u8],
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        let mut request: DaIngestRequest = norito::decode_canonical(bytes)?;
        let proposal = self.proposal(&request)?;
        let attempt = self.attempts.get();
        self.attempts.set(attempt + 1);
        match attempt {
            0 => {
                assert!(request.pin_scope_signatures.is_empty());
                self.original.replace(bytes.to_vec());
                Err(eyre!("first reply lost"))
            }
            1 => {
                assert_eq!(bytes, self.original.borrow().as_slice());
                da::authorize_da_pin_receipt(
                    &mut request,
                    &proposal.scope,
                    &proposal.receipt,
                    self.operator.public_key(),
                    self.config.network_id,
                    &self.config.account,
                    &self.config.key_pair,
                )?;
                before_send(&request)?;
                self.witnessed.replace(norito::to_bytes(&request)?);
                Err(eyre!("final reply lost"))
            }
            2 => {
                assert_eq!(bytes, self.witnessed.borrow().as_slice());
                assert_eq!(request.pin_scope_signatures.len(), 1);
                da::verify_da_pin_receipt(
                    &request,
                    &proposal.scope,
                    &proposal.receipt,
                    self.operator.public_key(),
                )?;
                Ok(proposal)
            }
            _ => panic!("a durable final response must permit local recovery"),
        }
    }
}

#[test]
fn even_a_signed_operator_receipt_cannot_renegotiate_the_taikai_manifest() -> Result<()> {
    use iroha_data_model::da::ingest::{DaIngestSignatureV1, DaPinScopeSignatureV1};

    let tmp = tempdir();
    let config = crate::fallback_config();
    let args = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&args)?;
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let source = tmp.path().join("001.m4s");
    fs::write(&source, b"terms agreed by the publisher")?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    let request: DaIngestRequest = norito::decode_canonical(&fs::read(&summary.da_request_path)?)?;
    let sink = InterruptedPublication {
        operator: iroha_crypto::KeyPair::try_from_seed(
            vec![33; 32],
            iroha_crypto::Algorithm::Ed25519,
        )?,
        config: &config,
        attempts: Default::default(),
        original: Default::default(),
        witnessed: Default::default(),
    };
    let mut pin = sink.proposal(&request)?;
    let mut wrong_key = request.clone();
    assert!(
        wrong_key
            .try_add_pin_scope_signature(&pin.scope, &sink.operator)
            .is_err()
    );
    // Construct the unbound witnesses an external sender could submit even
    // though the signing helpers reject the operator as a publisher.
    wrong_key.pin_scope_signatures.push(DaPinScopeSignatureV1 {
        signer: sink.operator.public_key().clone(),
        signature: iroha_crypto::Signature::try_new(
            sink.operator.private_key(),
            &pin.scope.signing_digest(),
        )?,
    });
    wrong_key
        .pin_scope_authorization(pin.scope.scope())
        .verify_canonical_signatures(&pin.scope.commitment_digest)?;
    assert!(
        da::verify_da_pin_receipt(
            &wrong_key,
            &pin.scope,
            &pin.receipt,
            sink.operator.public_key()
        )
        .is_err()
    );
    let mut other = request.clone();
    other.signatures.clear();
    assert!(other.try_add_signature(&sink.operator).is_err());
    other.signatures.push(DaIngestSignatureV1 {
        signer: sink.operator.public_key().clone(),
        signature: iroha_crypto::Signature::try_new(
            sink.operator.private_key(),
            &other.signing_digest(),
        )?,
    });
    other.verify_signatures()?;
    let unrelated = sink.proposal(&other)?;
    assert!(
        da::verify_da_pin_receipt(
            &other,
            &unrelated.scope,
            &unrelated.receipt,
            sink.operator.public_key()
        )
        .is_err()
    );

    pin.receipt.queued_at_unix = 20;
    pin.receipt.retention_policy.hot_retention_secs = 5;
    pin.receipt.retention_policy.cold_retention_secs = 10;
    assert_eq!(pin.source_deadline(15)?, 30);
    assert_eq!(pin.source_deadline(25)?, 35);
    assert!(pin.source_deadline(u64::MAX).is_err());
    for change in 0..4 {
        let PublishedPin {
            mut receipt,
            mut scope,
        } = sink.proposal(&request)?;
        match change {
            0 => receipt.storage_ticket = StorageTicketId::new([51; 32]),
            1 => receipt.retention_policy.required_replicas += 1,
            2 => receipt.stripe_layout.total_stripes += 1,
            _ => receipt.rent_quote.egress_credit_per_gib = "2".parse()?,
        }
        receipt.operator_signature = iroha_crypto::Signature::try_new(
            sink.operator.private_key(),
            &receipt.operator_signing_bytes(request.sequence)?,
        )?;
        scope.storage_ticket = receipt.storage_ticket;
        scope.commitment_digest = receipt.pin_scope_commitment_digest(request.sequence);
        assert!(receipt.matches_request_and_pin_scope(&request, &scope));
        let mut submission = request.clone();
        let error = da::authorize_da_pin_receipt(
            &mut submission,
            &scope,
            &receipt,
            sink.operator.public_key(),
            config.network_id,
            &config.account,
            &config.key_pair,
        )
        .unwrap_err();
        assert!(error.to_string().contains("pin terms differ"), "{error}");
        assert!(submission.pin_scope_signatures.is_empty());
    }
    Ok(())
}

#[test]
fn mirrors_require_distinct_pinned_operators_and_credential_free_origins() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let primary = config.key_pair.public_key().to_string();
    let key = iroha_crypto::KeyPair::try_from_seed(vec![89; 32], iroha_crypto::Algorithm::Ed25519)?;
    let mirror = key.public_key().to_string();
    let arg = format!("{mirror}=https://backup.example.org");
    assert!(watch(tmp.path(), "main", &["--mirror", &arg]).is_err());
    let mut args = watch(
        tmp.path(),
        "main",
        &[
            "--stream-transaction-hash",
            &stream_hash().to_string(),
            "--publish-da",
            "--operator-public-key",
            &primary,
            "--da-endpoint",
            "https://primary.example.org/v1/da/ingest",
            "--mirror",
            &arg,
        ],
    )?;
    let targets = PublisherJournal::targets(&args, &config)?;
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[1].0, *key.public_key());
    assert_eq!(
        targets[1].1.as_str(),
        "https://backup.example.org/v1/da/ingest"
    );
    for bad in [
        format!("{primary}=https://another.example.org"),
        format!("{mirror}=https://PRIMARY.example.org:443"),
        format!("{mirror}=https://login:password@host.example.org"),
        format!("{mirror}=https://host.example.org/?api_key=example"),
        format!("{mirror}=https://host.example.org/other"),
        format!("{mirror}=file:///tmp/media"),
        "bad-key=https://host.example.org".into(),
    ] {
        args.mirror = vec![bad];
        assert!(PublisherJournal::targets(&args, &config).is_err());
    }
    args.mirror = vec![arg.clone(), arg];
    assert!(PublisherJournal::targets(&args, &config).is_err());
    args.mirror.clear();
    let state = tmp.path().join("state");
    args.da_journal_dir = Some(state.clone());
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    for bad in [
        "file:///tmp/media",
        "https://login:password@primary.example.org/v1/da/ingest",
        "https://primary.example.org/v1/da/ingest#fragment",
    ] {
        args.da_endpoint = Some(bad.into());
        let options = PublicationOptions::new(&args)?;
        assert!(PublisherJournal::open(&options, &config, &layout).is_err());
        assert!(!state.try_exists()?);
    }
    args.da_endpoint = Some("https://primary.example.org/custom/ingest".into());
    let targets = PublisherJournal::targets(&args, &config)?;
    assert_eq!(targets[0].1.path(), "/custom/ingest");
    Ok(())
}

#[test]
fn mirrors_resume_only_the_unfinished_operator_and_preserve_primary_evidence() -> Result<()> {
    use iroha_data_model::da::ingest::DaPinScopeAuthorizationV1;

    let tmp = tempdir();
    let config = crate::fallback_config();
    let make_sink = |seed| InterruptedPublication {
        operator: iroha_crypto::KeyPair::try_from_seed(
            vec![seed; 32],
            iroha_crypto::Algorithm::Ed25519,
        )
        .unwrap(),
        config: &config,
        attempts: Default::default(),
        original: Default::default(),
        witnessed: Default::default(),
    };
    let first = make_sink(21);
    let second = make_sink(22);
    let source = tmp.path().join("001.m4s");
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let outputs = layout.allocate_paths(&source, 42, 7);
    let paths = layout.allocate_da_paths(&outputs.slug);
    let log_path = tmp.path().join("events.ndjson");
    let mut args = signed_args(tmp.path(), "main");
    args.publish_da = true;
    args.operator_public_key = Some(first.operator.public_key().clone());
    args.mirror = vec![format!(
        "{}=https://backup.example.org",
        second.operator.public_key()
    )];
    args.da_journal_dir = Some(tmp.path().join("state"));
    args.summary_out = Some(log_path.clone());
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    assert_eq!(journal.publishers(&config)?.len(), 2);
    let attempt = || -> Result<Option<IngestSummary>> {
        let journal = PublisherJournal::open(&options, &config, &layout)?;
        let mut log = IngestSummaryLog::create(&log_path)?;
        journal.process(
            &source,
            &layout,
            &options,
            &config,
            &[&first, &second],
            &DriftAnchors::new(0)?,
            Some(&mut log),
        )
    };
    fs::write(&source, b"one signed payload")?;
    for (n, expected) in [
        "first reply lost",
        "final reply lost",
        "first reply lost",
        "final reply lost",
    ]
    .into_iter()
    .enumerate()
    {
        assert!(attempt().err().unwrap().to_string().contains(expected));
        if n == 0 {
            fs::remove_file(&source)?;
        }
        assert_eq!(journal.locked_cursor()?.1.next_da_sequence, 7);
        assert!(fs::read(&log_path)?.is_empty());
    }
    assert_eq!(first.attempts.get(), 3);
    assert_eq!(second.attempts.get(), 2);
    assert_eq!(*first.original.borrow(), *second.original.borrow());
    assert_ne!(*first.witnessed.borrow(), *second.witnessed.borrow());
    assert_eq!(fs::read(&paths.request)?, *first.witnessed.borrow());
    // Changing the target list mid-stream must not silently waive custody.
    let mut other = signed_args(tmp.path(), "main");
    other.publish_da = true;
    other.operator_public_key = args.operator_public_key.clone();
    other.da_journal_dir = args.da_journal_dir.clone();
    for mirrors in [
        vec![],
        vec![format!(
            "{}=https://different.example.org",
            second.operator.public_key()
        )],
    ] {
        other.mirror = mirrors;
        let changed = PublicationOptions::new(&other)?;
        assert!(
            PublisherJournal::open(&changed, &config, &layout)?
                .resume(&changed)
                .is_err()
        );
    }
    // Lose the mirror's local evidence write after its durable final reply.
    let blocked = layout
        .da_receipt_dir
        .join(format!("{}.m1.pin.norito", outputs.slug));
    fs::create_dir(&blocked)?;
    assert!(attempt().is_err());
    assert_eq!(journal.locked_cursor()?.1.pending()?.completed.len(), 2);
    assert!(fs::read(&log_path)?.is_empty());
    fs::remove_dir(&blocked)?;
    fs::remove_file(&paths.request)?;
    assert!(attempt()?.is_some());
    assert_eq!(first.attempts.get(), 3);
    assert_eq!(second.attempts.get(), 3);
    assert_eq!(fs::read(&paths.request)?, *first.witnessed.borrow());
    let line: Value = json::from_slice(&fs::read(&log_path)?)?;
    let mirror = &line.get("da_mirrors").unwrap().as_array().unwrap()[0];
    let read = |name: &str| fs::read(mirror.get(name).unwrap().as_str().unwrap());
    assert_eq!(
        mirror.get("operator_public_key").unwrap().as_str().unwrap(),
        second.operator.public_key().to_string()
    );
    let auth: DaPinScopeAuthorizationV1 = norito::decode_canonical(&read("pin_authorization")?)?;
    let receipt: DaIngestReceipt = norito::decode_canonical(&read("da_receipt")?)?;
    for item in [&line, mirror] {
        assert_eq!(
            item.get("source_expires_at_unix").and_then(Value::as_u64),
            Some(receipt.queued_at_unix + receipt.retention_policy.cold_retention_secs)
        );
    }
    let mut request: DaIngestRequest = norito::decode_canonical(&fs::read(&paths.request)?)?;
    request.pin_scope_signatures = auth.signatures;
    assert_eq!(norito::to_bytes(&request)?, *second.witnessed.borrow());
    let proposal = DaPinScopeProposalV1::new(
        auth.scope,
        receipt.pin_scope_commitment_digest(request.sequence),
    );
    da::verify_da_pin_receipt(&request, &proposal, &receipt, second.operator.public_key())?;
    assert!(
        da::verify_da_pin_receipt(&request, &proposal, &receipt, first.operator.public_key())
            .is_err()
    );
    assert_eq!(journal.locked_cursor()?.1.next_da_sequence, 8);
    Ok(())
}

#[test]
fn interrupted_pin_and_output_recovery_reuses_exact_witness_and_one_summary_slot() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let sink = InterruptedPublication {
        operator: iroha_crypto::KeyPair::try_from_seed(
            vec![0x61; 32],
            iroha_crypto::Algorithm::Ed25519,
        )?,
        config: &config,
        attempts: Default::default(),
        original: Default::default(),
        witnessed: Default::default(),
    };
    let source = tmp.path().join("001.m4s");
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let outputs = layout.allocate_paths(&source, 42, 7);
    let paths = layout.allocate_da_paths(&outputs.slug);
    let log_path = tmp.path().join("events.ndjson");
    let mut args = signed_args(tmp.path(), "main");
    args.publish_da = true;
    args.operator_public_key = Some(sink.operator.public_key().clone());
    args.da_journal_dir = Some(tmp.path().join("state"));
    args.summary_out = Some(log_path.clone());
    let options = PublicationOptions::new(&args)?;
    let attempt_at = |source: &Path, layout: &IngestOutputLayout| -> Result<IngestSummary> {
        let journal = PublisherJournal::open(&options, &config, layout)?;
        let mut log = IngestSummaryLog::create(&log_path)?;
        journal
            .process(
                source,
                layout,
                &options,
                &config,
                &[&sink],
                &DriftAnchors::new(0)?,
                Some(&mut log),
            )?
            .ok_or_else(|| eyre!("missing pending entry"))
    };
    let attempt = || attempt_at(&source, &layout);
    fs::write(&source, b"original media")?;
    assert!(
        attempt()
            .err()
            .unwrap()
            .to_string()
            .contains("first reply lost")
    );
    fs::write(&source, b"replacement media with reused filename")?;
    let manifest = fs::read(&paths.manifest)?;
    let car = fs::read(&outputs.car)?;
    assert!(
        attempt()
            .err()
            .unwrap()
            .to_string()
            .contains("final reply lost")
    );
    fs::remove_file(&source)?;
    fs::create_dir(&paths.receipt_json)?;
    assert!(attempt().is_err());
    assert_eq!(sink.attempts.get(), 3);
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let committed = journal.dir.read(CURSOR, MAX_CURSOR_BYTES)?;
    let saved: Cursor = norito::decode_canonical(&committed)?;
    assert_eq!(saved.next_da_sequence, 7);
    let mut pending = saved.pending.unwrap();
    assert_eq!(pending.completed.len(), 1);
    pending
        .request
        .pin_scope_signatures
        .push(pending.completed[0].witness.clone());
    assert_eq!(
        norito::to_bytes(&pending.request)?,
        *sink.witnessed.borrow()
    );
    assert!(fs::read(&log_path)?.is_empty());
    fs::remove_dir(&paths.receipt_json)?;
    fs::write(&outputs.car, b"partial CAR")?;
    fs::write(&paths.manifest_json, b"{}")?;
    fs::remove_file(&paths.manifest)?;
    fs::remove_file(&paths.request)?;
    let result = attempt()?;
    assert_eq!(result.sequence, 42);
    assert_eq!(fs::read(&paths.request)?, *sink.witnessed.borrow());
    assert_eq!(fs::read(&outputs.car)?, car);
    assert_eq!(fs::read(&paths.manifest)?, manifest);
    let view: DaManifestV1 = json::from_slice(&fs::read(&paths.manifest_json)?)?;
    assert_eq!(norito::to_bytes(&view)?, manifest);
    let line = fs::read(&log_path)?;
    assert_eq!(line.last(), Some(&b'\n'));
    let item: Value = json::from_slice(&line)?;
    assert_eq!(
        item.get("status").and_then(Value::as_str),
        Some("published")
    );
    assert_eq!(
        item.get("da_manifest_json").and_then(Value::as_str),
        paths.manifest_json.to_str()
    );
    assert_eq!(item.get("payload").and_then(Value::as_str), source.to_str());
    // A restarted encoder can rotate the entire input directory. The same
    // artifact root may also be spelled differently on a later invocation.
    let rotated = tmp.path().join("rotated").join(source.file_name().unwrap());
    let reopened = IngestOutputLayout::new(Some(tmp.path().join(".").join("out")))?;
    for (end, input, output) in [
        (line.len() - 2, &rotated, &layout),
        (line.len(), &source, &reopened),
        (0, &rotated, &reopened),
    ] {
        journal
            .dir
            .write_atomic(CURSOR, &committed, PublishMode::Replace)?;
        fs::write(&log_path, &line[..end])?;
        let retry = attempt_at(input, output)?;
        assert_eq!(retry.da_sequence, 7);
        assert_eq!(retry.payload_path, source);
        assert_eq!(fs::read(&log_path)?, line);
    }
    assert_eq!(sink.attempts.get(), 3);
    let (_, final_state) = journal.locked_cursor()?;
    assert!(final_state.pending.is_none());
    assert_eq!(final_state.next_da_sequence, 8);
    Ok(())
}

#[test]
fn vanished_discovery_never_consumes_a_nonce_and_missing_source_tree_can_resume() -> Result<()> {
    let tmp = tempdir();
    let source_dir = tmp.path().join("incoming");
    fs::create_dir(&source_dir)?;
    let source = source_dir.join("00001.m4s");
    let mut args = signed_args(&source_dir, "main");
    args.max_segments = Some(1);
    args.output_root = Some(tmp.path().join("out"));
    let layout = IngestOutputLayout::new(args.output_root.clone())?;
    let config = crate::fallback_config();
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    assert!(process(&journal, &source, &layout, &options, &config)?.is_none());
    assert_eq!(journal.locked_cursor()?.1.next_da_sequence, 7);
    let outputs = layout.allocate_paths(&source, 42, 7);
    fs::write(&source, b"immutable")?;
    fs::create_dir(&outputs.envelope)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    fs::remove_dir(&outputs.envelope)?;
    fs::remove_dir_all(&source_dir)?;
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    args.run(&mut context)?;
    assert!(outputs.envelope.is_file());
    assert_eq!(journal.locked_cursor()?.1.next_da_sequence, 8);
    Ok(())
}

#[test]
fn summary_reservation_rejects_replacement_and_truncation_without_writing() -> Result<()> {
    let tmp = tempdir();
    let path = tmp.path().join("summary.ndjson");
    let first = b"{\"sequence\":1}\n";
    let next = b"{\"sequence\":2}\n";
    let mut log = IngestSummaryLog::create(&path)?;
    log.append_entry(first, &log.position()?)?;
    let reserved = log.position()?;
    let original = tmp.path().join("previous.ndjson");
    fs::rename(&path, &original)?;
    fs::write(&path, first)?;
    assert!(log.append_entry(next, &reserved).is_err());
    let mut replacement = IngestSummaryLog::create(&path)?;
    assert!(replacement.append_entry(next, &reserved).is_err());
    assert_eq!(fs::read(&path)?, first);
    assert_eq!(fs::read(&original)?, first);
    drop(replacement);
    fs::remove_file(&path)?;
    fs::rename(&original, &path)?;
    #[cfg(windows)]
    {
        // The publisher's append-only handle cannot truncate on Windows. An
        // independent writer must shorten the exact object we reserved.
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true);
        set_policy_no_follow(&mut options);
        let writer = options.open(&path)?;
        assert_eq!(
            iroha_fs::FileIdentity::of(&writer)?.local_parts(),
            reserved.identity
        );
        writer.set_len(2)?;
    }
    #[cfg(not(windows))]
    log.file.set_len(2)?;
    let error = log.append_entry(next, &reserved).unwrap_err();
    assert!(error.to_string().contains("summary was truncated"));
    assert_eq!(fs::read(&path)?, &first[..2]);
    Ok(())
}

#[test]
fn corrupt_or_misdirected_pending_publication_cannot_restart_the_da_sequence() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"original media")?;
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let mut args = signed_args(tmp.path(), "main");
    args.da_journal_dir = Some(tmp.path().join("journal"));
    args.first_segment_pts = u64::MAX;
    let bad = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&bad, &config, &layout)?;
    assert!(process(&journal, &source, &layout, &bad, &config).is_err());
    assert!(journal.locked_cursor()?.1.pending.is_none());
    args.first_segment_pts = 0;
    let options = PublicationOptions::new(&args)?;
    let blocked = layout.allocate_paths(&source, 42, 7).car;
    fs::create_dir(&blocked)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    let saved = journal.dir.read(CURSOR, MAX_CURSOR_BYTES)?;
    let other = IngestOutputLayout::new(Some(tmp.path().join("other")))?;
    let wrong = PublisherJournal::open(&options, &config, &other)?;
    assert!(process(&wrong, &source, &other, &options, &config).is_err());
    assert!(!other.allocate_paths(&source, 42, 7).car.exists());
    fs::remove_dir(&blocked)?;
    let damaged = &saved[..saved.len() / 2];
    journal
        .dir
        .write_atomic(CURSOR, damaged, PublishMode::Replace)?;
    assert!(journal.resume(&options).is_err());
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    assert_eq!(
        journal.dir.read(CURSOR, MAX_CURSOR_BYTES)?.as_slice(),
        damaged
    );
    journal
        .dir
        .write_atomic(CURSOR, &saved, PublishMode::Replace)?;
    let recovered = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(recovered.da_sequence, 7);
    assert_eq!(journal.locked_cursor()?.1.next_da_sequence, 8);
    Ok(())
}
