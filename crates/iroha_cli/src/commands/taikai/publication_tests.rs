//! Publication signatures, stream permissions, multi-rendition ordering and crash recovery.

use super::{
    super::delivery::{
        Bell, Notice, PublicationSink, PublishedPin, Step, explain_early, run_worker,
    },
    *,
};
use crate::commands::da_common::DaIngestFailure;
use clap::Parser;
use iroha_data_model::da::ingest::{
    DaIngestReceipt, DaPinScopeAuthorizationV1, DaPinScopeProposalV1, DaPinScopeSignatureV1,
};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::channel,
    },
    time::Instant,
};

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

/// Drive one fragment through every stage on the calling thread. A watcher runs the delivery
/// stage in one worker per operator.
fn publish(
    journal: &PublisherJournal,
    source: &Path,
    layout: &IngestOutputLayout,
    options: &PublicationOptions<'_>,
    config: &Config,
    sinks: &[&dyn PublicationSink],
    log: Option<&mut IngestSummaryLog>,
) -> Result<Option<IngestSummary>> {
    let signed = match journal.resume(options)?.unrecorded.first() {
        Some(sequence) => journal.reopen(options, layout, *sequence)?,
        None => match journal.sign(source, layout, options, config, &DriftAnchors::new(0)?)? {
            Ok(signed) => signed,
            Err(_) => return Ok(None),
        },
    };
    let mut summary = journal.bundle(&signed, layout)?;
    for (index, sink) in (0..).zip(sinks) {
        while let Step::Delivered(_) = journal.deliver_next(index, *sink)? {}
    }
    eyre::ensure!(
        journal.record(&mut summary, layout, sinks.len(), log)?,
        "an operator does not hold the fragment"
    );
    Ok(Some(summary))
}

fn process(
    journal: &PublisherJournal,
    source: &Path,
    layout: &IngestOutputLayout,
    options: &PublicationOptions<'_>,
    config: &Config,
) -> Result<Option<IngestSummary>> {
    publish(journal, source, layout, options, config, &[], None)
}

fn next_sequence(journal: &PublisherJournal) -> u64 {
    journal.read(|cursor| cursor.next_da_sequence).unwrap()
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
    let notice = OpenStreamArgs::submission_notice(&stream_hash());
    assert!(notice.contains(&stream_hash().to_string()), "{notice}");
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
fn old_media_copies_go_but_their_evidence_and_pending_fragments_stay() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let args = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let mut published = Vec::new();
    for index in 0..3 {
        let source = tmp.path().join(format!("{index}.m4s"));
        fs::write(&source, format!("media {index}"))?;
        published.push(process(&journal, &source, &layout, &options, &config)?.unwrap());
    }
    // Signed and bundled, but not recorded yet.
    let source = tmp.path().join("3.m4s");
    fs::write(&source, b"media 3")?;
    let signed = journal
        .sign(&source, &layout, &options, &config, &DriftAnchors::new(0)?)?
        .unwrap();
    let pending = journal.bundle(&signed, &layout)?;
    fs::write(layout.car_dir.join("notes.car"), b"not a fragment")?;

    journal.drop_old_media(&layout, 1)?;
    let copies = |summary: &IngestSummary| {
        [&summary.bundle.car_out, &summary.da_request_path].map(|path| path.exists())
    };
    assert_eq!(copies(&published[0]), [false, false]);
    assert_eq!(copies(&published[1]), [false, false]);
    assert_eq!(copies(&published[2]), [true, true]);
    assert_eq!(copies(&pending), [true, true]);
    assert!(layout.car_dir.join("notes.car").exists());
    for summary in &published {
        assert!(summary.manifest_path.exists() && summary.bundle.envelope_out.exists());
        assert!(summary.ssm_path.as_ref().is_some_and(|path| path.exists()));
    }
    // A request that outlived its CAR's deletion pass is removed with it.
    journal.drop_old_media(&layout, 0)?;
    assert_eq!(copies(&published[2]), [false, false]);
    assert_eq!(copies(&pending), [true, true]);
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
        assert!(journal.read(|cursor| cursor.backlog.is_empty())?);
        assert_eq!(next_sequence(&journal), 7);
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
    assert!(journal.read(|cursor| cursor.backlog.is_empty())?);
    options.extra = None;
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!((summary.sequence, summary.da_sequence), (42, 7));
    Ok(())
}

#[test]
fn a_signed_fragment_survives_source_rotation_and_never_blocks_a_sibling() -> Result<()> {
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
    let expected = norito::to_bytes(&journal.fragment(7)?.request)?;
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
        Resume {
            last: Some("0001.m4s".into()),
            pts: 2_000_000,
            unrecorded: vec![7],
        }
    );
    // A sibling with its own output root signs the next DA sequence meanwhile.
    let alt_args = signed_args(tmp.path(), "alt");
    let alt_opts = PublicationOptions::new(&alt_args)?;
    let sibling = tmp.path().join("0002.m4s");
    fs::write(&sibling, b"another rendition")?;
    let other = process(&restart, &sibling, &layout, &alt_opts, &config)?.unwrap();
    assert_eq!((other.sequence, other.da_sequence), (42, 8));

    let mut unrelated = signed_args(tmp.path(), "main");
    unrelated.event_id = "other".into();
    let wrong_event = PublicationOptions::new(&unrelated)?;
    assert!(PublisherJournal::open(&wrong_event, &config, &layout).is_err());
    // Even an already open journal must bind the signed request and its envelope.
    assert!(
        restart
            .reopen(&wrong_event, &layout, 7)
            .err()
            .unwrap()
            .to_string()
            .contains("signed Taikai manifest differs")
    );
    let mut wrong_owner = config.clone();
    wrong_owner
        .account
        .clone_from(&iroha_test_samples::ALICE_ID);
    let refused = restart.sign(
        &sibling,
        &layout,
        &options,
        &wrong_owner,
        &DriftAnchors::new(0)?,
    );
    assert!(
        refused
            .err()
            .unwrap()
            .to_string()
            .contains("different publisher")
    );
    let signed = restart.reopen(&options, &layout, 7)?;
    assert_eq!(*signed.retention(), original_retention);
    let summary = process(&restart, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(summary.da_sequence, 7);
    assert_eq!(fs::read(summary.da_request_path)?, expected);
    assert!(restart.read(|cursor| cursor.backlog.is_empty())?);
    assert!(restart.outbox.entries(8)?.is_empty());
    assert!(restart.fragment(7).is_err());
    assert!(process(&restart, &source, &layout, &options, &config)?.is_none());
    let next = process(&restart, &sibling, &layout, &options, &config)?.unwrap();
    assert_eq!(
        (next.sequence, next.da_sequence, next.segment_start_pts),
        (43, 9, 2_000_000)
    );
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
    // Without a limit, the end file stops the watcher after the last fragment.
    fs::write(tmp.path().join("003.m4s"), b"third")?;
    let end = tmp.path().join("end");
    fs::write(&end, b"")?;
    let mut args = watch(tmp.path(), "main", &["--end-file", end.to_str().unwrap()])?;
    args.output_root = Some(output.clone());
    args.summary_out = Some(summary.clone());
    args.run(&mut context)?;
    assert_eq!(fs::read_to_string(&summary)?.lines().count(), 3);
    // A signed source is deleted, even if an earlier run stopped just before deleting it.
    fs::write(tmp.path().join("004.m4s"), b"fourth")?;
    let mut args = watch(
        tmp.path(),
        "main",
        &["--end-file", end.to_str().unwrap(), "--delete-source"],
    )?;
    args.output_root = Some(output.clone());
    args.summary_out = Some(summary.clone());
    args.run(&mut context)?;
    assert_eq!(fs::read_to_string(&summary)?.lines().count(), 4);
    let left = |name: &str| tmp.path().join(name).exists();
    assert!(left("002.m4s") && !left("003.m4s") && !left("004.m4s"));
    let output_text = String::from_utf8_lossy(&context.err_write);
    assert!(!output_text.contains("sorts before"), "{output_text}");
    let mut invalid = watch(tmp.path(), "main", &[])?;
    invalid.summary_out = Some(tmp.path().join("001.m4s"));
    invalid.output_root = Some(output);
    invalid.max_segments = Some(0);
    assert!(invalid.run(&mut context).is_err());
    assert_eq!(fs::read(tmp.path().join("001.m4s"))?, b"first");
    Ok(())
}

#[test]
fn a_source_that_sorts_below_the_last_signed_name_is_reported() -> Result<()> {
    let tmp = tempdir();
    let end = tmp.path().join("end");
    let first = tmp.path().join("seg9.m4s");
    fs::write(&first, b"ninth")?;
    let mut args = watch(
        tmp.path(),
        "main",
        &["--end-file", end.to_str().unwrap(), "--delete-source"],
    )?;
    args.output_root = Some(tmp.path().join("out"));
    args.summary_out = Some(tmp.path().join("summary.ndjson"));
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    thread::scope(|scope| {
        let watcher = scope.spawn(|| args.run(&mut context));
        // The watcher deletes a source after it signed the fragment.
        while first.exists() && !watcher.is_finished() {
            thread::sleep(Duration::from_millis(5));
        }
        for name in ["seg10.m4s", "seg11.m4s"] {
            fs::write(tmp.path().join(name), b"later")?;
        }
        fs::write(&end, b"")?;
        watcher.join().unwrap()
    })?;
    let output = String::from_utf8_lossy(&context.err_write);
    assert_eq!(output.matches("sorts before").count(), 1, "{output}");
    assert!(output.contains("`seg9.m4s`"), "{output}");
    assert_eq!(
        fs::read_to_string(tmp.path().join("summary.ndjson"))?
            .lines()
            .count(),
        1
    );
    Ok(())
}

#[test]
fn a_watcher_gives_up_on_a_rendition_that_ends_before_a_checkpoint() -> Result<()> {
    let tmp = tempdir();
    let end = tmp.path().join("end");
    fs::write(&end, b"")?;
    let hash = stream_hash().to_string();
    let args = |rendition: &str| -> Result<IngestWatchArgs> {
        let source = tmp.path().join(rendition);
        fs::create_dir_all(&source)?;
        let mut args = watch(
            &source,
            rendition,
            &[
                "--stream-transaction-hash",
                &hash,
                "--checkpoint-segments",
                "2",
                "--checkpoint-renditions",
                "main,low",
                "--retry-secs",
                "1",
                "--end-file",
                end.to_str().unwrap(),
            ],
        )?;
        args.sequence_start = 0;
        args.output_root = Some(tmp.path().join("out"));
        args.summary_out = Some(tmp.path().join(format!("{rendition}.ndjson")));
        Ok(args)
    };
    let published = |rendition: &str| -> Result<usize> {
        let summary = fs::read_to_string(tmp.path().join(format!("{rendition}.ndjson")))?;
        Ok(summary.lines().count())
    };
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    let main = args("main")?;
    let low = args("low")?;
    for name in ["000.m4s", "001.m4s", "002.m4s"] {
        fs::write(tmp.path().join("main").join(name), name)?;
    }
    fs::write(tmp.path().join("low/000.m4s"), b"only")?;
    low.run(&mut context)?;
    // The end file is there and everything signed is recorded, but the third fragment waits.
    let error = main.run(&mut context).unwrap_err().to_string();
    assert!(error.contains("rendition low"), "{error}");
    assert_eq!((published("main")?, published("low")?), (2, 1));
    // Both continue when the missing fragment arrives.
    fs::write(tmp.path().join("low/001.m4s"), b"late")?;
    args("low")?.run(&mut context)?;
    args("main")?.run(&mut context)?;
    assert_eq!((published("main")?, published("low")?), (3, 2));
    Ok(())
}

/// Simulate the Torii protocol at the two uncertain HTTP boundaries, keeping
/// actual receipt verification, PDP commitments and producer signatures.
struct InterruptedPublication<'a> {
    operator: iroha_crypto::KeyPair,
    config: &'a Config,
    attempts: AtomicUsize,
    original: Mutex<Vec<u8>>,
    witnessed: Mutex<Vec<u8>>,
}

impl<'a> InterruptedPublication<'a> {
    fn new(seed: u8, config: &'a Config) -> Self {
        Self {
            operator: iroha_crypto::KeyPair::try_from_seed(
                vec![seed; 32],
                iroha_crypto::Algorithm::Ed25519,
            )
            .unwrap(),
            config,
            attempts: AtomicUsize::new(0),
            original: Mutex::default(),
            witnessed: Mutex::default(),
        }
    }

    fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    fn original(&self) -> Vec<u8> {
        self.original.lock().unwrap().clone()
    }

    fn witnessed(&self) -> Vec<u8> {
        self.witnessed.lock().unwrap().clone()
    }

    /// Answer both phases of one exchange like a healthy operator.
    fn answer(
        &self,
        mut request: DaIngestRequest,
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        let proposal = self.proposal(&request)?;
        if request.pin_scope_signatures.is_empty() {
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
        }
        Ok(proposal)
    }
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
        mut request: DaIngestRequest,
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        let bytes = norito::to_bytes(&request)?;
        let proposal = self.proposal(&request)?;
        match self.attempts.fetch_add(1, Ordering::SeqCst) {
            0 => {
                assert!(request.pin_scope_signatures.is_empty());
                *self.original.lock().unwrap() = bytes;
                Err(eyre!("first reply lost"))
            }
            1 => {
                assert_eq!(bytes, self.original());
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
                *self.witnessed.lock().unwrap() = norito::to_bytes(&request)?;
                Err(eyre!("final reply lost"))
            }
            2 => {
                assert_eq!(bytes, self.witnessed());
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

/// An operator that answers every request, except while it is unreachable.
struct Operator<'a> {
    inner: InterruptedPublication<'a>,
    down: AtomicBool,
    delivered: Mutex<Vec<u64>>,
}

impl<'a> Operator<'a> {
    fn new(seed: u8, config: &'a Config) -> Self {
        Self {
            inner: InterruptedPublication::new(seed, config),
            down: AtomicBool::new(false),
            delivered: Mutex::default(),
        }
    }

    fn set_down(&self, down: bool) {
        self.down.store(down, Ordering::SeqCst);
    }

    fn delivered(&self) -> Vec<u64> {
        self.delivered.lock().unwrap().clone()
    }
}

impl PublicationSink for Operator<'_> {
    fn publish(
        &self,
        request: DaIngestRequest,
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        self.inner.attempts.fetch_add(1, Ordering::SeqCst);
        if self.down.load(Ordering::SeqCst) {
            return Err(DaIngestFailure::Transport {
                origin: "https://operator.example.org".into(),
                reason: "connection refused".into(),
            }
            .into());
        }
        let sequence = request.sequence;
        let pin = self.inner.answer(request, before_send)?;
        self.delivered.lock().unwrap().push(sequence);
        Ok(pin)
    }
}

/// Watcher arguments for a stream published to `primary` and `mirror`.
fn mirrored_args(
    dir: &Path,
    rendition: &str,
    primary: &InterruptedPublication<'_>,
    mirror: &InterruptedPublication<'_>,
) -> IngestWatchArgs {
    let mut args = signed_args(dir, rendition);
    args.publish_da = true;
    args.operator_public_key = Some(primary.operator.public_key().clone());
    args.mirror = vec![format!(
        "{}=https://backup.example.org",
        mirror.operator.public_key()
    )];
    args.da_journal_dir = Some(dir.join("state"));
    args
}

#[test]
fn even_a_signed_operator_receipt_cannot_renegotiate_the_taikai_manifest() -> Result<()> {
    use iroha_data_model::da::ingest::DaIngestSignatureV1;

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
    let sink = InterruptedPublication::new(33, &config);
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
fn each_operator_resumes_its_own_exchange_and_keeps_its_own_evidence() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let first = InterruptedPublication::new(21, &config);
    let second = InterruptedPublication::new(22, &config);
    let source = tmp.path().join("001.m4s");
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let outputs = layout.allocate_paths(&source, 42, 7);
    let paths = layout.allocate_da_paths(&outputs.slug);
    let log_path = tmp.path().join("events.ndjson");
    let args = mirrored_args(tmp.path(), "main", &first, &second);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    assert_eq!(journal.publishers(&config)?.len(), 2);
    let attempt = || -> Result<Option<IngestSummary>> {
        let journal = PublisherJournal::open(&options, &config, &layout)?;
        let mut log = IngestSummaryLog::create(&log_path)?;
        let sinks: [&dyn PublicationSink; 2] = [&first, &second];
        publish(
            &journal,
            &source,
            &layout,
            &options,
            &config,
            &sinks,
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
        assert_eq!(next_sequence(&journal), 8);
        assert_eq!(journal.resume(&options)?.unrecorded, [7]);
        assert!(fs::read(&log_path)?.is_empty());
    }
    assert_eq!((first.attempts(), second.attempts()), (3, 2));
    assert_eq!(first.original(), second.original());
    assert_ne!(first.witnessed(), second.witnessed());
    // The saved request is the one every operator received. Witnesses are separate files.
    assert_eq!(fs::read(&paths.request)?, first.original());
    // Changing the target list mid-stream must not silently waive custody.
    let mut other = mirrored_args(tmp.path(), "main", &first, &second);
    for mirrors in [
        vec![],
        vec![format!(
            "{}=https://different.example.org",
            second.operator.public_key()
        )],
    ] {
        other.mirror = mirrors;
        let changed = PublicationOptions::new(&other)?;
        assert!(PublisherJournal::open(&changed, &config, &layout).is_err());
    }
    // Lose the mirror's local evidence write after its durable final reply.
    let (_, blocked) = layout.operator_paths(&outputs.slug, 1);
    fs::create_dir(&blocked)?;
    assert!(attempt().is_err());
    assert!(journal.read(|cursor| {
        let progress = &cursor.backlog[&7];
        progress.captured(0).is_some() && progress.captured(1).is_none() && !progress.recorded
    })?);
    assert!(fs::read(&log_path)?.is_empty());
    fs::remove_dir(&blocked)?;
    fs::remove_file(&paths.request)?;
    let summary = attempt()?.unwrap();
    assert_eq!((first.attempts(), second.attempts()), (3, 3));
    assert_eq!(summary.operators.len(), 2);
    let line: Value = json::from_slice(&fs::read(&log_path)?)?;
    let operators = line.get("operators").unwrap().as_array().unwrap();
    assert_eq!(operators.len(), 2);
    for (index, (item, sink)) in operators.iter().zip([&first, &second]).enumerate() {
        let read = |name: &str| fs::read(item.get(name).unwrap().as_str().unwrap());
        assert_eq!(
            item.get("operator_public_key").unwrap().as_str().unwrap(),
            sink.operator.public_key().to_string()
        );
        assert_eq!(
            item.get("primary").and_then(Value::as_bool),
            Some(index == 0)
        );
        let auth: DaPinScopeAuthorizationV1 =
            norito::decode_canonical(&read("pin_authorization")?)?;
        let receipt: DaIngestReceipt = norito::decode_canonical(&read("da_receipt")?)?;
        assert_eq!(
            item.get("source_expires_at_unix").and_then(Value::as_u64),
            Some(receipt.queued_at_unix + receipt.retention_policy.cold_retention_secs)
        );
        let mut request: DaIngestRequest = norito::decode_canonical(&fs::read(&paths.request)?)?;
        request.pin_scope_signatures = auth.signatures;
        assert_eq!(norito::to_bytes(&request)?, sink.witnessed());
        let proposal = DaPinScopeProposalV1::new(
            auth.scope,
            receipt.pin_scope_commitment_digest(request.sequence),
        );
        for other in [&first, &second] {
            let verdict = da::verify_da_pin_receipt(
                &request,
                &proposal,
                &receipt,
                other.operator.public_key(),
            );
            assert_eq!(verdict.is_ok(), std::ptr::eq(other, sink));
        }
    }
    assert!(journal.read(|cursor| cursor.backlog.is_empty())?);
    Ok(())
}

#[test]
fn a_lagging_mirror_delays_nobody_and_catches_up_in_order() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [31, 32].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    mirror.set_down(true);
    let sources: Vec<_> = (0..4)
        .map(|n| tmp.path().join(format!("{n:03}.m4s")))
        .collect();
    let mut waiting = Vec::new();
    for source in &sources[..3] {
        fs::write(source, source.as_os_str().as_encoded_bytes())?;
        let signed = journal
            .sign(source, &layout, &options, &config, &DriftAnchors::new(0)?)?
            .ok()
            .unwrap();
        waiting.push(journal.bundle(&signed, &layout)?);
        assert_eq!(
            journal.deliver_next(0, &primary)?,
            Step::Delivered(waiting.last().unwrap().da_sequence)
        );
        let error = journal.deliver_next(1, &mirror).unwrap_err();
        assert!(DaIngestFailure::may_retry(&error));
    }
    assert_eq!(primary.delivered(), [7, 8, 9]);
    // Both operators are required by default. One is enough only if the publisher says so.
    assert!(!journal.record(&mut waiting[0], &layout, 2, None)?);
    for summary in &mut waiting {
        assert!(journal.record(summary, &layout, 1, None)?);
        assert_eq!(summary.operators.len(), 1);
        assert_eq!(summary.operators_expected, 2);
        assert!(summary.published_unix_ms >= Some(summary.wallclock_unix_ms));
    }
    assert!(journal.resume(&options)?.unrecorded.is_empty());
    assert_eq!(
        journal.outbox.entries(8)?.len(),
        3,
        "the mirror still needs them"
    );
    mirror.set_down(false);
    for sequence in 7..10 {
        assert_eq!(journal.deliver_next(1, &mirror)?, Step::Delivered(sequence));
    }
    assert_eq!(journal.deliver_next(1, &mirror)?, Step::Idle);
    assert_eq!(mirror.delivered(), [7, 8, 9]);
    assert!(journal.outbox.entries(8)?.is_empty());
    for summary in &waiting {
        let (receipt, pin) = layout.operator_paths(&summary.slug, 1);
        assert!(receipt.is_file() && pin.is_file());
    }
    Ok(())
}

#[test]
fn a_watcher_with_a_successor_does_not_wait_for_an_operator_that_hangs() -> Result<()> {
    let tmp = tempdir();
    let mut config = crate::fallback_config();
    config.torii_api_url = nobody_listens()?;
    let [primary, mirror] = [31, 32].map(|seed| Operator::new(seed, &config));
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let mut args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    args.mirror = vec![format!(
        "{}=http://{}",
        mirror.inner.operator.public_key(),
        listener.local_addr()?
    )];
    args.min_operators = Some(1);
    args.more_follows = true;
    args.output_root = Some(tmp.path().join("out"));
    let end = tmp.path().join("end");
    args.end_file = Some(end.clone());
    {
        // The first operator holds the only fragment, and the second one still misses it.
        let layout = IngestOutputLayout::new(args.output_root.clone())?;
        let options = PublicationOptions::new(&args)?;
        let journal = PublisherJournal::open(&options, &config, &layout)?;
        let source = tmp.path().join("000.m4s");
        fs::write(&source, b"media")?;
        let signed = journal
            .sign(&source, &layout, &options, &config, &DriftAnchors::new(0)?)?
            .ok()
            .unwrap();
        let mut summary = journal.bundle(&signed, &layout)?;
        assert_eq!(journal.deliver_next(0, &primary)?, Step::Delivered(7));
        assert!(journal.record(&mut summary, &layout, 1, None)?);
    }
    // The second operator does not tell its time. It takes the delivery, never answers, and
    // the source ends.
    let operator = thread::spawn(move || -> Result<_> {
        drop(listener.accept()?);
        let (connection, _) = listener.accept()?;
        fs::write(&end, b"")?;
        Ok((listener, connection, Instant::now()))
    });
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    context.config = config.clone();
    args.run(&mut context)?;
    let (listener, connection, asked) = operator.join().unwrap()?;
    let waited = asked.elapsed();
    assert!(
        waited < config.torii_request_timeout / 2,
        "waited {waited:?} for the operator"
    );
    drop((listener, connection));
    Ok(())
}

/// The address of an operator that is down.
fn nobody_listens() -> Result<url::Url> {
    let address = std::net::TcpListener::bind("127.0.0.1:0")?.local_addr()?;
    Ok(format!("http://{address}/").parse()?)
}

#[test]
fn nothing_is_signed_while_the_clock_of_this_computer_is_wrong() -> Result<()> {
    use std::io::{Read as _, Write as _};

    let tmp = tempdir();
    let mut config = crate::fallback_config();
    config.torii_api_url = nobody_listens()?;
    let [primary, mirror] = [33, 34].map(|seed| Operator::new(seed, &config));
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let mut args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    args.mirror = vec![format!(
        "{}=http://{}",
        mirror.inner.operator.public_key(),
        listener.local_addr()?
    )];
    args.output_root = Some(tmp.path().join("out"));
    fs::write(tmp.path().join("001.m4s"), b"media")?;
    // The only operator that answers lives in another year.
    let operator = thread::spawn(move || -> Result<()> {
        let (mut connection, _) = listener.accept()?;
        let mut request = [0; 1024];
        let _ = connection.read(&mut request)?;
        connection.write_all(
            b"HTTP/1.1 200 OK\r\nDate: Tue, 01 Jan 2019 00:00:00 GMT\r\nContent-Length: 0\r\n\r\n",
        )?;
        Ok(())
    });
    let journal = {
        let layout = IngestOutputLayout::new(args.output_root.clone())?;
        PublisherJournal::open(&PublicationOptions::new(&args)?, &config, &layout)?
    };
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    context.config = config.clone();
    let error = args.run(&mut context).unwrap_err().to_string();
    operator.join().unwrap()?;
    for expected in [
        "s ahead of the clocks of the operators that answered".to_owned(),
        format!(
            "No answer came from {}.",
            config.torii_api_url.origin().ascii_serialization()
        ),
    ] {
        assert!(error.contains(&expected), "{error}");
    }
    assert_eq!(next_sequence(&journal), 7);
    assert!(tmp.path().join("001.m4s").exists());
    Ok(())
}

#[test]
fn a_fragment_signed_ahead_of_time_says_how_long_it_waits() {
    let refused = |status| {
        eyre::Report::new(DaIngestFailure::Refused {
            origin: "https://operator.example.org".into(),
            status,
            reason: "issued 4000 s in the future".into(),
        })
    };
    let early = reqwest::StatusCode::TOO_EARLY;
    let error = explain_early(refused(early), 14_000, 10_000);
    assert!(DaIngestFailure::may_retry(&error));
    let text = format!("{error:#}");
    assert!(
        text.contains("accept it in 3700 s") && text.contains("4000 s in the future"),
        "{text}"
    );
    // The opening transaction may simply not be committed yet.
    let text = format!("{:#}", explain_early(refused(early), 10_300, 10_000));
    assert!(!text.contains("clock of this computer"), "{text}");
    let other = reqwest::StatusCode::SERVICE_UNAVAILABLE;
    let text = format!("{:#}", explain_early(refused(other), 14_000, 10_000));
    assert!(!text.contains("clock of this computer"), "{text}");
}

#[test]
fn a_reason_with_a_new_number_is_not_repeated_at_every_attempt() -> Result<()> {
    struct Full(AtomicUsize);
    impl PublicationSink for Full {
        fn publish(
            &self,
            _: DaIngestRequest,
            _: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
        ) -> Result<PublishedPin> {
            let attempt = self.0.fetch_add(1, Ordering::SeqCst);
            let origin = || "https://operator.example.org".to_owned();
            let refused = |status| DaIngestFailure::Refused {
                origin: origin(),
                status,
                reason: format!("{attempt} bytes are in use"),
            };
            Err(match attempt {
                0 | 1 => refused(reqwest::StatusCode::INSUFFICIENT_STORAGE),
                2 => refused(reqwest::StatusCode::SERVICE_UNAVAILABLE),
                3 => DaIngestFailure::Transport {
                    origin: origin(),
                    reason: "connection refused".into(),
                },
                _ => DaIngestFailure::Clock {
                    origin: origin(),
                    difference: format!("{attempt} s behind"),
                },
            }
            .into())
        }
    }
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [53, 54].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let source = tmp.path().join("001.m4s");
    fs::write(&source, b"live media")?;
    let signed = journal.sign(&source, &layout, &options, &config, &DriftAnchors::new(0)?)?;
    assert!(signed.is_ok());
    let bell = Bell::default();
    let (sender, inbox) = channel();
    let sink = Full(AtomicUsize::new(0));
    thread::scope(|scope| -> Result<()> {
        let worker = scope.spawn(|| {
            run_worker(
                &journal,
                0,
                &sink,
                Duration::from_millis(10),
                &bell,
                &sender,
            );
        });
        // Every attempt but the second one has a new kind of reason.
        let heard = [(); 4].map(|()| inbox.recv_timeout(Duration::from_secs(30)));
        bell.stop();
        worker.join().unwrap();
        let expected = ["0 bytes", "2 bytes", "connection refused", "4 s behind"];
        for (notice, expected) in heard.into_iter().zip(expected) {
            match notice? {
                Notice::Retrying(0, reason) => assert!(reason.contains(expected), "{reason}"),
                other => panic!("unexpected notice {other:?}"),
            }
        }
        Ok(())
    })
}

#[test]
fn a_full_backlog_holds_media_and_detaches_only_operators_the_stream_can_lose() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [41, 42].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let mut args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    args.max_backlog = 2;
    args.min_operators = Some(1);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let anchors = DriftAnchors::new(0)?;
    let sources: Vec<_> = (0..4)
        .map(|n| tmp.path().join(format!("{n:03}.m4s")))
        .collect();
    let mut waiting = Vec::new();
    for source in &sources {
        fs::write(source, source.as_os_str().as_encoded_bytes())?;
    }
    for source in &sources[..2] {
        let signed = journal
            .sign(source, &layout, &options, &config, &anchors)?
            .ok()
            .unwrap();
        waiting.push(journal.bundle(&signed, &layout)?);
    }
    // An outage of every operator only holds the media. Nobody is behind the others.
    let sign = |index: usize| journal.sign(&sources[index], &layout, &options, &config, &anchors);
    assert_eq!(sign(2)?.err(), Some(Hold::Backlog));
    assert_eq!(
        journal.undelivered_renditions(1)?,
        BTreeSet::from(["main".to_owned()])
    );
    // The first operator returns one fragment ahead of the mirror, which stays attached.
    assert_eq!(journal.deliver_next(0, &primary)?, Step::Delivered(7));
    assert!(journal.record(&mut waiting[0], &layout, 1, None)?);
    assert!(sign(2)?.is_ok());
    assert!(journal.read(|cursor| cursor.detached.is_empty())?);
    // Now it misses a full backlog that the stream has published without it.
    assert_eq!(journal.deliver_next(0, &primary)?, Step::Delivered(8));
    assert!(sign(3)?.is_ok());
    assert_eq!(
        journal.read(|cursor| cursor.detached.clone())?,
        [(1, 7)].into()
    );
    assert_eq!(journal.deliver_next(1, &mirror)?, Step::Detached(7));
    assert_eq!(mirror.inner.attempts(), 0);
    assert_eq!(next_sequence(&journal), 11);
    assert_eq!(journal.deliver_next(0, &primary)?, Step::Delivered(9));
    assert_eq!(
        journal.outbox.entries(8)?.len(),
        3,
        "unrecorded media stays"
    );
    Ok(())
}

#[test]
fn only_one_watcher_publishes_a_rendition() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let other = signed_args(tmp.path(), "other");
    let other = PublicationOptions::new(&other)?;
    let lease = journal.try_rendition_lease(&options.rendition)?;
    assert!(lease.is_some());
    assert!(journal.try_rendition_lease(&options.rendition)?.is_none());
    assert!(journal.try_rendition_lease(&other.rendition)?.is_some());
    drop(lease);
    assert!(journal.try_rendition_lease(&options.rendition)?.is_some());
    Ok(())
}

/// While Torii restarts, a proxy can answer 404 or send a page with a success status. A wrong
/// address does the same, so this costs a publisher that never reached the operator no time.
#[test]
fn an_operator_that_has_accepted_media_may_be_away_behind_its_proxy() -> Result<()> {
    struct Proxied<'a> {
        operator: &'a Operator<'a>,
        away: std::ops::Range<usize>,
        /// It goes away after its answer to the first request of a fragment.
        halfway: bool,
        requests: AtomicUsize,
    }
    impl PublicationSink for Proxied<'_> {
        fn publish(
            &self,
            request: DaIngestRequest,
            before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
        ) -> Result<PublishedPin> {
            let number = self.requests.fetch_add(1, Ordering::SeqCst);
            if !self.away.contains(&number) {
                return self.operator.publish(request, before_send);
            }
            if self.halfway {
                self.operator.inner.answer(request, before_send)?;
            }
            let origin = "https://operator.example.org".to_owned();
            Err(if number % 2 == 0 {
                DaIngestFailure::Refused {
                    origin,
                    status: reqwest::StatusCode::NOT_FOUND,
                    reason: "no route".into(),
                }
            } else {
                DaIngestFailure::Foreign {
                    origin,
                    reason: "Back soon".into(),
                }
            }
            .into())
        }
    }
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [55, 56].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let anchors = DriftAnchors::new(0)?;
    let sign = |name: &str| -> Result<()> {
        let source = tmp.path().join(name);
        fs::write(&source, name)?;
        let signed = journal.sign(&source, &layout, &options, &config, &anchors)?;
        assert!(signed.is_ok());
        Ok(())
    };
    // Run one worker, as one start of the publisher does, until it has sent `count` notices.
    let notices = |index, operator, away, halfway, count: usize| -> Result<Vec<Notice>> {
        let sink = Proxied {
            operator,
            away,
            halfway,
            requests: AtomicUsize::new(0),
        };
        let bell = Bell::default();
        let (sender, inbox) = channel();
        let poll = Duration::from_millis(10);
        let heard: Vec<_> = thread::scope(|scope| {
            scope.spawn(|| run_worker(&journal, index, &sink, poll, &bell, &sender));
            let heard = (0..count)
                .map(|_| inbox.recv_timeout(Duration::from_secs(30)))
                .collect();
            bell.stop();
            heard
        });
        heard.into_iter().map(|notice| Ok(notice?)).collect()
    };
    sign("001.m4s")?;
    sign("002.m4s")?;
    let heard = notices(0, &primary, 1..3, false, 3)?;
    let [
        Notice::Retrying(0, page),
        Notice::Retrying(0, status),
        Notice::Recovered(0, _),
    ] = heard.as_slice()
    else {
        panic!("unexpected notices {heard:?}");
    };
    assert!(page.contains("Back soon") && status.contains("404"));
    // The journal knows after a restart that this operator has accepted media.
    sign("003.m4s")?;
    let heard = notices(0, &primary, 0..1, false, 2)?;
    assert!(
        matches!(
            heard.as_slice(),
            [Notice::Retrying(0, _), Notice::Recovered(0, _)]
        ),
        "{heard:?}"
    );
    assert_eq!(primary.delivered(), [7, 8, 9]);
    let heard = notices(1, &mirror, 0..1, false, 1)?;
    assert!(
        matches!(heard.as_slice(), [Notice::Stopped(1, _)]),
        "{heard:?}"
    );
    assert_eq!(mirror.inner.attempts(), 0);
    // A signed answer to its first request proves the address as well.
    let heard = notices(1, &mirror, 0..1, true, 2)?;
    assert!(
        matches!(
            heard.as_slice(),
            [Notice::Retrying(1, _), Notice::Recovered(1, _)]
        ),
        "{heard:?}"
    );
    Ok(())
}

#[test]
fn a_full_local_disk_is_not_blamed_on_the_operator() -> Result<()> {
    struct FullDisk;
    impl PublicationSink for FullDisk {
        fn publish(
            &self,
            _: DaIngestRequest,
            _: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
        ) -> Result<PublishedPin> {
            Err(eyre::Report::new(std::io::Error::from(
                std::io::ErrorKind::StorageFull,
            )))
        }
    }
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [61, 62].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let source = tmp.path().join("001.m4s");
    fs::write(&source, b"live media")?;
    let anchors = DriftAnchors::new(0)?;
    assert!(
        journal
            .sign(&source, &layout, &options, &config, &anchors)?
            .is_ok()
    );
    let (sender, inbox) = channel();
    let bell = Bell::default();
    run_worker(
        &journal,
        0,
        &FullDisk,
        Duration::from_millis(1),
        &bell,
        &sender,
    );
    assert!(matches!(inbox.try_recv()?, Notice::Local(_)));
    Ok(())
}

#[test]
fn a_worker_outlasts_an_outage_and_stops_after_a_refusal() -> Result<()> {
    struct Refusing;
    impl PublicationSink for Refusing {
        fn publish(
            &self,
            _: DaIngestRequest,
            _: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
        ) -> Result<PublishedPin> {
            Err(DaIngestFailure::Refused {
                origin: "https://operator.example.org".into(),
                status: reqwest::StatusCode::CONFLICT,
                reason: "the source retention has expired".into(),
            }
            .into())
        }
    }
    let tmp = tempdir();
    let config = crate::fallback_config();
    let [primary, mirror] = [51, 52].map(|seed| Operator::new(seed, &config));
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let args = mirrored_args(tmp.path(), "main", &primary.inner, &mirror.inner);
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let source = tmp.path().join("001.m4s");
    fs::write(&source, b"live media")?;
    assert!(
        journal
            .sign(&source, &layout, &options, &config, &DriftAnchors::new(0)?)?
            .is_ok()
    );
    primary.set_down(true);
    let bell = Bell::default();
    let (sender, inbox) = channel();
    let poll = Duration::from_millis(10);
    let limit = Duration::from_secs(30);
    thread::scope(|scope| -> Result<()> {
        // The worker threads end with the bell even if an assertion fails first.
        struct Stop<'a>(&'a Bell);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.stop();
            }
        }
        let _stop = Stop(&bell);
        let sinks: [&dyn PublicationSink; 2] = [&primary, &Refusing];
        for (index, sink) in (0..).zip(sinks) {
            let (journal, bell, sender) = (&journal, &bell, sender.clone());
            scope.spawn(move || run_worker(journal, index, sink, poll, bell, &sender));
        }
        let mut stopped = None;
        let mut retrying = false;
        while stopped.is_none() || !retrying {
            match inbox.recv_timeout(limit)? {
                Notice::Retrying(0, reason) => {
                    assert!(reason.contains("connection refused"));
                    retrying = true;
                }
                Notice::Stopped(1, report) => stopped = Some(format!("{report:#}")),
                other => panic!("unexpected notice {other:?}"),
            }
        }
        assert!(stopped.unwrap().contains("retention has expired"));
        primary.set_down(false);
        assert!(matches!(
            inbox.recv_timeout(limit)?,
            Notice::Recovered(0, _)
        ));
        Ok(())
    })?;
    assert_eq!(primary.delivered(), [7]);
    assert!(primary.inner.attempts() >= 2);
    assert!(journal.read(|cursor| {
        let progress = &cursor.backlog[&7];
        progress.captured(0).is_some() && progress.captured(1).is_none()
    })?);
    Ok(())
}

#[test]
fn every_envelope_signs_the_initialization_segment() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"media")?;
    let init = tmp.path().join("init.mp4");
    let mut args = signed_args(tmp.path(), "main");
    args.init_segment = Some(init.clone());
    // The encoder may start after the watcher, but the first fragment needs the segment.
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    fs::write(&init, b"not a movie header")?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    assert_eq!(next_sequence(&journal), 7);
    let bytes = b"\0\0\0\x10ftypcmfc\0\0\0\0";
    fs::write(&init, bytes)?;
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    let envelope: TaikaiSegmentEnvelopeV1 =
        norito::decode_canonical(&fs::read(&summary.bundle.envelope_out)?)?;
    let entry = envelope
        .metadata
        .items
        .iter()
        .find(|item| item.key == META_TAIKAI_INIT_SEGMENT)
        .unwrap();
    assert_eq!(entry.value, bytes);
    Ok(())
}

#[test]
fn a_crash_between_the_outbox_and_the_cursor_leaves_the_sequence_free() -> Result<()> {
    let tmp = tempdir();
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let config = crate::fallback_config();
    let source = tmp.path().join("0001.m4s");
    fs::write(&source, b"media")?;
    let args = signed_args(tmp.path(), "main");
    let options = PublicationOptions::new(&args)?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    // An unnamed outbox entry and the largest leftovers a killed writer can leave.
    let orphan = PublisherJournal::outbox_name(7);
    journal
        .outbox
        .write_atomic(&orphan, b"never assigned", PublishMode::CreateNew)?;
    #[cfg(unix)]
    for number in 0..16 {
        use std::{io::Write as _, os::unix::fs::OpenOptionsExt as _};
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(
                journal
                    .staging
                    .path()
                    .join(format!(".iroha-fs-1-{number}.tmp")),
            )?
            .write_all(b"partial")?;
    }
    drop(journal);
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    assert!(journal.outbox.entries(8)?.is_empty());
    assert_eq!(journal.staging.entries(17)?, [STATE_LOCK]);
    assert_eq!(next_sequence(&journal), 7);
    let summary = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(summary.da_sequence, 7);
    Ok(())
}

#[test]
fn interrupted_pin_and_output_recovery_reuses_exact_witness_and_one_summary_slot() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let sink = InterruptedPublication::new(0x61, &config);
    let source = tmp.path().join("001.m4s");
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let outputs = layout.allocate_paths(&source, 42, 7);
    let paths = layout.allocate_da_paths(&outputs.slug);
    let log_path = tmp.path().join("events.ndjson");
    let mut args = signed_args(tmp.path(), "main");
    args.publish_da = true;
    args.operator_public_key = Some(sink.operator.public_key().clone());
    args.da_journal_dir = Some(tmp.path().join("state"));
    let options = PublicationOptions::new(&args)?;
    let attempt_at = |source: &Path, layout: &IngestOutputLayout| -> Result<IngestSummary> {
        let journal = PublisherJournal::open(&options, &config, layout)?;
        let mut log = IngestSummaryLog::create(&log_path)?;
        publish(
            &journal,
            source,
            layout,
            &options,
            &config,
            &[&sink],
            Some(&mut log),
        )?
        .ok_or_else(|| eyre!("missing signed fragment"))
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
    let (receipt, _) = layout.operator_paths(&outputs.slug, 0);
    fs::create_dir(&receipt)?;
    assert!(attempt().is_err());
    assert_eq!(sink.attempts(), 3);
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let committed = journal.dir.read(CURSOR, MAX_CURSOR_BYTES)?;
    let entry = journal
        .outbox
        .read(PublisherJournal::outbox_name(7), MAX_FRAGMENT_BYTES)?;
    assert_eq!(next_sequence(&journal), 8);
    assert!(fs::read(&log_path)?.is_empty());
    fs::remove_dir(&receipt)?;
    fs::write(&outputs.car, b"partial CAR")?;
    fs::write(&paths.manifest_json, b"{}")?;
    fs::remove_file(&paths.manifest)?;
    fs::remove_file(&paths.request)?;
    let result = attempt()?;
    assert_eq!(result.sequence, 42);
    assert_eq!(
        sink.attempts(),
        3,
        "a saved acknowledgement needs no request"
    );
    let mut request: DaIngestRequest = norito::decode_canonical(&fs::read(&paths.request)?)?;
    let [proof] = result.operators.as_slice() else {
        panic!("expected one operator");
    };
    let pin: DaPinScopeAuthorizationV1 =
        norito::decode_canonical(&fs::read(&proof.authorization)?)?;
    request.pin_scope_signatures = pin.signatures;
    assert_eq!(norito::to_bytes(&request)?, sink.witnessed());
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
    // Stop at every point of the summary append. The reserved line is completed as it was,
    // also when a restarted encoder rotated the input directory or the same artifact root is
    // spelled differently.
    let rotated = tmp.path().join("rotated").join(source.file_name().unwrap());
    let reopened = IngestOutputLayout::new(Some(tmp.path().join(".").join("out")))?;
    let interrupted = |before: &[u8]| -> Result<()> {
        fs::write(&log_path, before)?;
        let mut cursor: Cursor = norito::decode_canonical(&committed)?;
        cursor.progress(7)?.summary = Some(ReservedSummary {
            position: IngestSummaryLog::create(&log_path)?.position()?,
            line: line.clone(),
        });
        journal
            .dir
            .write_atomic(CURSOR, &norito::to_bytes(&cursor)?, PublishMode::Replace)?;
        journal.outbox.write_atomic(
            PublisherJournal::outbox_name(7),
            &entry,
            PublishMode::Replace,
        )?;
        Ok(())
    };
    for (end, input, output) in [
        (line.len() - 2, &rotated, &layout),
        (line.len(), &source, &reopened),
        (0, &rotated, &reopened),
    ] {
        interrupted(b"")?;
        fs::write(&log_path, &line[..end])?;
        let journal = PublisherJournal::open(&options, &config, output)?;
        assert!(
            publish(&journal, input, output, &options, &config, &[&sink], None)
                .err()
                .unwrap()
                .to_string()
                .contains("--summary-out")
        );
        let retry = attempt_at(input, output)?;
        assert_eq!(retry.da_sequence, 7);
        assert_eq!(retry.payload_path, source);
        assert_eq!(fs::read(&log_path)?, line);
    }
    // The file with the reserved entry is gone. A new one gets the whole entry, also if it has
    // the number of the old one, as an emptied file does.
    for renamed in [true, false] {
        interrupted(b"{}\n")?;
        if renamed {
            fs::rename(&log_path, tmp.path().join("removed.ndjson"))?;
        } else {
            fs::write(&log_path, b"")?;
        }
        assert_eq!(attempt_at(&source, &layout)?.da_sequence, 7);
        assert_eq!(fs::read(&log_path)?, line);
    }
    assert_eq!(sink.attempts(), 3);
    assert!(journal.read(|cursor| cursor.backlog.is_empty())?);
    assert_eq!(next_sequence(&journal), 8);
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
    assert_eq!(next_sequence(&journal), 7);
    let outputs = layout.allocate_paths(&source, 42, 7);
    fs::write(&source, b"immutable")?;
    fs::create_dir(&outputs.envelope)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    fs::remove_dir(&outputs.envelope)?;
    fs::remove_dir_all(&source_dir)?;
    let mut context = crate::tests::test_context(CliOutputFormat::Json);
    args.run(&mut context)?;
    assert!(outputs.envelope.is_file());
    assert_eq!(next_sequence(&journal), 8);
    assert!(journal.read(|cursor| cursor.backlog.is_empty())?);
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
        let (kind, _, number) = iroha_fs::FileIdentity::of(&writer)?.local_parts();
        assert_eq!((kind, number), reserved.file);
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
fn a_cursor_with_a_long_backlog_can_be_read_again() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let mut args = signed_args(tmp.path(), "main");
    args.da_journal_dir = Some(tmp.path().join("journal"));
    args.publish_da = true;
    args.operator_public_key = Some(config.key_pair.public_key().clone());
    for index in 0..MAX_MIRRORS {
        let mirror = InterruptedPublication::new(u8::try_from(21 + index)?, &config);
        args.mirror.push(format!(
            "{}=https://backup-{index}.example.org",
            mirror.operator.public_key()
        ));
    }
    let options = PublicationOptions::new(&args)?;
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    // One operator lags behind one other or behind the largest possible number of others.
    let (backlog, operators) = (u64::try_from(2 * MAX_BACKLOG)?, u32::try_from(MAX_MIRRORS)?);
    for (waiting, operators) in [(1, 1), (32, 1), (backlog, 1), (backlog, operators)] {
        let (lock, mut cursor) = journal.locked()?;
        cursor.backlog = (0..waiting)
            .map(|sequence| {
                (
                    sequence,
                    Progress::new("main", sequence, 1).held_by(0..operators),
                )
            })
            .collect();
        journal.save(&lock, &cursor)?;
        drop(lock);
        let complete = journal.read(|saved| {
            let entries = saved.backlog.values();
            let all =
                |progress: &&Progress| progress.held().map(|(index, _)| index).eq(0..operators);
            entries.filter(all).count()
        })?;
        assert_eq!(u64::try_from(complete)?, waiting);
    }
    Ok(())
}

#[test]
fn stored_pins_require_distinct_ordered_operators_in_the_journal_scope() -> Result<()> {
    let tmp = tempdir();
    let config = crate::fallback_config();
    let primary = InterruptedPublication::new(21, &config);
    let mirror = InterruptedPublication::new(22, &config);
    let args = mirrored_args(tmp.path(), "main", &primary, &mirror);
    let options = PublicationOptions::new(&args)?;
    let layout = IngestOutputLayout::new(Some(tmp.path().join("out")))?;
    let journal = PublisherJournal::open(&options, &config, &layout)?;
    let (lock, mut cursor) = journal.locked()?;
    cursor
        .backlog
        .insert(7, Progress::new("main", 0, 1).held_by(0..2));
    cursor.next_da_sequence = 8;
    journal.save(&lock, &cursor)?;
    drop(lock);
    assert_eq!(journal.read(|saved| saved.backlog[&7].held().count())?, 2);

    // Recovery must reject the cursor before reconciling any unreferenced outbox entries.
    let orphan = PublisherJournal::outbox_name(8);
    journal
        .outbox
        .write_atomic(&orphan, b"pending", PublishMode::CreateNew)?;
    for indices in [[0, 0], [1, 0], [0, 2]] {
        cursor.progress(7)?.overwrite_stored_indices(&indices);
        let bytes = norito::to_bytes(&cursor)?;
        journal
            .dir
            .write_atomic(CURSOR, &bytes, PublishMode::Replace)?;
        let Err(error) = PublisherJournal::open(&options, &config, &layout) else {
            panic!("invalid operator indices {indices:?} must prevent recovery");
        };
        assert!(
            error.to_string().contains("operator indices"),
            "{indices:?}: {error}"
        );
        assert_eq!(
            journal.dir.read(CURSOR, MAX_CURSOR_BYTES)?.as_slice(),
            bytes
        );
        assert_eq!(journal.outbox.read(&orphan, 7)?.as_slice(), b"pending");
    }
    Ok(())
}

#[test]
fn corrupt_or_misdirected_publication_state_cannot_restart_the_da_sequence() -> Result<()> {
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
    assert_eq!(next_sequence(&journal), 7);
    args.first_segment_pts = 0;
    let options = PublicationOptions::new(&args)?;
    let blocked = layout.allocate_paths(&source, 42, 7).car;
    fs::create_dir(&blocked)?;
    assert!(process(&journal, &source, &layout, &options, &config).is_err());
    let other = IngestOutputLayout::new(Some(tmp.path().join("other")))?;
    let wrong = PublisherJournal::open(&options, &config, &other)?;
    assert!(process(&wrong, &source, &other, &options, &config).is_err());
    assert!(!other.allocate_paths(&source, 42, 7).car.exists());
    fs::remove_dir(&blocked)?;
    // Neither the shared state nor a signed fragment is ever rebuilt from guesses.
    let entry = PublisherJournal::outbox_name(7);
    for (dir, name, limit) in [
        (&journal.dir, CURSOR, MAX_CURSOR_BYTES),
        (&journal.outbox, entry.as_str(), MAX_FRAGMENT_BYTES),
    ] {
        let saved = dir.read(name, limit)?;
        let damaged = &saved[..saved.len() / 2];
        dir.write_atomic(name, damaged, PublishMode::Replace)?;
        assert!(process(&journal, &source, &layout, &options, &config).is_err());
        assert_eq!(dir.read(name, limit)?.as_slice(), damaged);
        dir.write_atomic(name, &saved, PublishMode::Replace)?;
    }
    let recovered = process(&journal, &source, &layout, &options, &config)?.unwrap();
    assert_eq!(recovered.da_sequence, 7);
    assert_eq!(next_sequence(&journal), 8);
    Ok(())
}

#[test]
fn small_fragments_get_small_shards() {
    for (payload, expected) in [
        (0, 16 * 1024),
        (26_112, 16 * 1024),
        (10 * 16 * 1024, 16 * 1024),
        (10 * 16 * 1024 + 1, 32 * 1024),
        (816_000, 128 * 1024),
        (64 << 20, 256 * 1024),
    ] {
        assert_eq!(shard_bytes(payload, 10), expected, "{payload}");
    }
    let dir = tempfile::tempdir().unwrap();
    let mut args = signed_args(dir.path(), "video");
    assert_eq!(args.da_chunk_size, Some(1024));
    args.da_chunk_size = None;
    assert_eq!(build_da_ingest_opts(&args).unwrap().chunk_size, 256 * 1024);
}
