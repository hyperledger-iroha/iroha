//! Sign each closed fragment once and keep the exact request until every operator holds it.
//!
//! All watchers of one stream share a journal per network, lane and stream epoch. Signing assigns
//! the next DA sequence and stores the request in the outbox before any network traffic, so the
//! encoder may rotate its files at once. [`super::delivery`] sends the outbox to each operator
//! independently. A slow operator delays neither the encoder nor its siblings.

use super::{delivery::Progress, *};
use iroha_crypto::{PublicKey, SignatureOf};
use iroha_data_model::{
    da::{
        ingest::DaIngestRequest,
        manifest::DaManifestV1,
        types::{DaRentPolicyV1, MetadataEncryption, MetadataEntry, MetadataVisibility},
    },
    taikai::{
        TAIKAI_SEGMENT_WINDOW_MAX_SEQUENCES_V1, TaikaiAvailabilityClass, TaikaiCarPointer,
        TaikaiRenditionRouteV1, TaikaiRoutingManifestV1, TaikaiSegmentEnvelopeV1,
        TaikaiSegmentSigningBodyV1, TaikaiSegmentSigningManifestV1, TaikaiSegmentWindow,
    },
};
use iroha_fs::{OwnerDirectory, PrivateDirectory, PublishMode};
use iroha_torii_shared::da::upload::{
    DA_UPLOAD_MAX_BYTES, DA_UPLOAD_REQUEST_MAX_BYTES, DaUploadDescriptor,
};
use norito::codec::{Decode, Encode};
use sorafs_car::{
    taikai::{
        IngestMetadataParams, build_ingest_metadata, bundle_segment_with_envelope,
        encode_segment_envelope,
    },
    taikai_publication::{MAX_INIT_SEGMENT_BYTES, META_TAIKAI_INIT_SEGMENT, prepare_publication},
};
use std::{
    cell::OnceCell,
    collections::{BTreeMap, BTreeSet},
};
use url::Url;

const CURSOR: &str = "cursor.norito";
const STATE_LOCK: &str = "state.lock";
const SIGNING_LOCK: &str = "signing.lock";
const MAX_STATE_BYTES: usize = 4 << 20;
const MAX_MIRRORS: usize = 8;
/// Largest `--max-backlog`. The outbox holds at most this many fragments that too few operators
/// have, and as many again that the slowest operator still lacks.
pub(super) const MAX_BACKLOG: usize = 256;
// The next DA sequence, all rendition heads and the delivery progress share one durable
// rename. The outbox holds only immutable requests named by that state.
const MAX_CURSOR_BYTES: usize = 64 << 20;
const MAX_FRAGMENT_BYTES: usize =
    DA_UPLOAD_MAX_BYTES + DA_UPLOAD_REQUEST_MAX_BYTES + MAX_STATE_BYTES;

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::RenditionHead")]
struct RenditionHead {
    source: String,
    // Sequence and PTS name the next segment. The commitments are for its predecessor.
    sequence: u64,
    pts: u64,
    last_manifest: BlobDigest,
    last_car: TaikaiCarPointer,
    availability: TaikaiAvailabilityClass,
}

/// One immutable outbox entry. Everything needed to finish the publication is here, even if the
/// encoder has deleted the original file and the publisher's defaults have changed.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::Fragment")]
pub(super) struct Fragment {
    source: String,
    // Presentation only. The media bytes come from the signed request.
    source_directory: String,
    pub(super) rendition: String,
    pub(super) artifact_root: String,
    pub(super) request: DaIngestRequest,
    rent: DaRentPolicyV1,
}

impl Fragment {
    pub(super) fn source(&self) -> PathBuf {
        Path::new(&self.source_directory).join(&self.source)
    }

    fn manifest(&self) -> Result<DaManifestV1> {
        Ok(DaManifestV1::decode_canonical(
            self.request
                .norito_manifest
                .as_deref()
                .ok_or_else(|| eyre!("signed fragment lacks its manifest"))?,
        )?)
    }
}

/// A fragment whose signature and derived commitments this process has produced or verified.
pub(super) struct Signed {
    fragment: Fragment,
    manifest: DaManifestV1,
    envelope: TaikaiSegmentEnvelopeV1,
}

impl Signed {
    pub(super) fn retention(&self) -> &RetentionPolicy {
        &self.fragment.request.retention_policy
    }

    pub(super) fn payload(&self) -> &[u8] {
        &self.fragment.request.payload
    }

    pub(super) fn start_pts(&self) -> u64 {
        self.envelope.segment_start_pts.as_micros()
    }
}

/// State shared by every watcher and delivery worker of one stream.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::Cursor")]
pub(super) struct Cursor {
    scope: JournalScope,
    pub(super) next_da_sequence: u64,
    // Heads advance when a fragment is signed. Its delivery may still be in progress.
    heads: BTreeMap<String, RenditionHead>,
    pub(super) backlog: BTreeMap<u64, Progress>,
    // Operators the publisher has given up on for this stream, with the sequence they missed.
    pub(super) detached: BTreeMap<u32, u64>,
}

impl Cursor {
    pub(super) fn progress(&mut self, sequence: u64) -> Result<&mut Progress> {
        self.backlog
            .get_mut(&sequence)
            .ok_or_else(|| eyre!("DA sequence {sequence} is no longer waiting for delivery"))
    }

    /// Forget every fragment that has been recorded and that no attached operator still needs.
    pub(super) fn settle(&mut self, operators: usize) -> Vec<u64> {
        let detached = &self.detached;
        let done: Vec<_> = self
            .backlog
            .iter()
            .filter(|(_, progress)| {
                progress.recorded
                    && (0..).take(operators).all(|index| {
                        detached.contains_key(&index) || progress.captured(index).is_some()
                    })
            })
            .map(|(sequence, _)| *sequence)
            .collect();
        for sequence in &done {
            self.backlog.remove(sequence);
        }
        done
    }

    /// The fragments that fewer than `quorum` operators hold.
    fn undelivered(&self, quorum: usize) -> impl Iterator<Item = &Progress> {
        self.backlog
            .values()
            .filter(move |progress| progress.held().count() < quorum)
    }

    /// Operators that lack `max_backlog` fragments which the stream has published without them,
    /// each with the oldest one. Fragments that nobody accepted yet do not count.
    fn laggards(&self, operators: usize, quorum: usize, max_backlog: usize) -> Vec<(u32, u64)> {
        (0..)
            .take(operators)
            .filter(|index| !self.detached.contains_key(index))
            .filter_map(|index| {
                let mut missed = self
                    .backlog
                    .iter()
                    .filter(|(_, progress)| {
                        progress.captured(index).is_none() && progress.held().count() >= quorum
                    })
                    .map(|(sequence, _)| *sequence);
                let oldest = missed.next()?;
                (missed.count() + 1 >= max_backlog).then_some((index, oldest))
            })
            .collect()
    }
}

/// Where this rendition continues after a restart.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Resume {
    pub(super) last: Option<String>,
    pub(super) pts: u64,
    /// Signed fragments of this rendition whose result has not been recorded.
    pub(super) unrecorded: Vec<u64>,
}

/// Why no fragment was signed. The caller polls again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hold {
    /// The file disappeared between discovery and signing, or its name is already signed.
    Gone,
    /// Another rendition has not finished the current routing window.
    Checkpoint,
    /// Too many signed fragments are still waiting for an operator.
    Backlog,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::JournalScope")]
struct JournalScope {
    coordinates: String,
    publisher: String,
    event: String,
    stream: String,
    transaction: Option<String>,
    // Bind the exact endpoint order without persisting URL credentials.
    operators: Vec<(String, BlobDigest)>,
    checkpoint: Option<Checkpoint>,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::Checkpoint")]
struct Checkpoint {
    width: u64,
    renditions: Vec<String>,
}

impl Checkpoint {
    fn from_args(args: &IngestWatchArgs) -> Result<Option<Self>> {
        let Some(width) = args.checkpoint_segments else {
            return Ok(None);
        };
        eyre::ensure!(
            args.stream_transaction_hash.is_some()
                && args.sequence_start == 0
                && (1..=TAIKAI_SEGMENT_WINDOW_MAX_SEQUENCES_V1).contains(&width),
            "routing checkpoints require a paid stream, --sequence-start 0 and a window of 1 to 120 segments",
        );
        let mut renditions = args.checkpoint_renditions.clone();
        if renditions.is_empty() {
            renditions.push(args.rendition_id.clone());
        }
        renditions.sort();
        eyre::ensure!(
            renditions.len() <= 32
                && renditions.contains(&args.rendition_id)
                && !renditions.windows(2).any(|pair| pair[0] == pair[1]),
            "checkpoint renditions must contain this rendition and at most 32 unique names",
        );
        for id in &renditions {
            parse_name(id, "checkpoint-renditions")?;
        }
        Ok(Some(Self { width, renditions }))
    }

    fn waiting(&self, cursor: &Cursor, sequence: u64) -> bool {
        sequence > 0
            && sequence.is_multiple_of(self.width)
            && self.renditions.iter().any(|id| {
                cursor
                    .heads
                    .get(id)
                    .is_none_or(|head| head.sequence < sequence)
            })
    }

    fn closing_manifest(
        &self,
        cursor: &Cursor,
        envelope: &TaikaiSegmentEnvelopeV1,
        stream: TaikaiStreamBindingV1,
        availability: TaikaiAvailabilityClass,
    ) -> Result<Option<TaikaiRoutingManifestV1>> {
        let end = envelope.segment_sequence;
        let next = end
            .checked_add(1)
            .ok_or_else(|| eyre!("media sequence exhausted"))?;
        if !next.is_multiple_of(self.width) {
            return Ok(None);
        }
        let window = TaikaiSegmentWindow::new(next - self.width, end);
        let mut routes = Vec::with_capacity(self.renditions.len());
        for id in &self.renditions {
            let (latest_manifest_hash, latest_car, availability_class) = if id
                == envelope.rendition_id.as_name().as_ref()
            {
                (
                    envelope.ingest.manifest_hash,
                    envelope.ingest.car.clone(),
                    availability,
                )
            } else {
                // Previously committed heads are frozen here until the last
                // rendition signs this complete window in its DA request.
                let Some(head) = cursor.heads.get(id).filter(|head| head.sequence == next) else {
                    return Ok(None);
                };
                (head.last_manifest, head.last_car.clone(), head.availability)
            };
            routes.push(TaikaiRenditionRouteV1 {
                rendition_id: TaikaiRenditionId::new(parse_name(id, "checkpoint-renditions")?),
                latest_manifest_hash,
                latest_car,
                availability_class,
                ssm_range: window,
            });
        }
        let manifest = TaikaiRoutingManifestV1 {
            version: TaikaiRoutingManifestV1::VERSION,
            event_id: envelope.event_id.clone(),
            stream_id: envelope.stream_id.clone(),
            segment_window: window,
            renditions: routes,
            alias_binding: stream.alias_binding(),
        };
        manifest.validate()?;
        Ok(Some(manifest))
    }
}

pub(super) struct PublicationOptions<'a> {
    args: &'a IngestWatchArgs,
    da: DaIngestOpts,
    rent: DaRentPolicyV1,
    event: TaikaiEventId,
    stream: TaikaiStreamId,
    pub(super) rendition: TaikaiRenditionId,
    track: TaikaiTrackMetadata,
    extra: Option<ExtraMetadata>,
    init: OnceCell<Option<Vec<u8>>>,
}

impl<'a> PublicationOptions<'a> {
    pub(super) fn new(args: &'a IngestWatchArgs) -> Result<Self> {
        eyre::ensure!(
            !args.publish_da || args.stream_transaction_hash.is_some(),
            "--publish-da requires --stream-transaction-hash from a paid taikai open-stream transaction"
        );
        let presets = LadderPresetStore::load(args.ladder_presets.as_deref())?;
        let track = resolve_track_descriptor(args, &presets)?.build_metadata()?;
        let rent: DaRentPolicyV1 = if let Some(path) = &args.da_rent_policy {
            json::from_slice(&iroha_fs::read_regular(path, MAX_STATE_BYTES)?)
                .wrap_err("invalid DA rent policy")?
        } else {
            DaRentPolicyV1::default()
        };
        rent.validate()?;
        let extra: Option<ExtraMetadata> = args
            .metadata_json
            .as_ref()
            .map(|path| -> Result<_> {
                Ok(json::from_slice(&iroha_fs::read_regular(
                    path,
                    DA_UPLOAD_REQUEST_MAX_BYTES,
                )?)?)
            })
            .transpose()?;
        if let Some(extra) = &extra {
            let mut keys = HashSet::new();
            for item in &extra.items {
                eyre::ensure!(
                    item.visibility == MetadataVisibility::Public
                        && item.encryption == MetadataEncryption::None,
                    "live Taikai metadata must be public and unencrypted"
                );
                eyre::ensure!(
                    !item.key.starts_with("taikai.")
                        && !item.key.starts_with("da.")
                        && keys.insert(&item.key),
                    "duplicate or reserved publication metadata key `{}`",
                    item.key
                );
            }
        }
        Ok(Self {
            args,
            da: build_da_ingest_opts(args)?,
            rent,
            track,
            extra,
            init: OnceCell::new(),
            event: TaikaiEventId::new(parse_name(&args.event_id, "event-id")?),
            stream: TaikaiStreamId::new(parse_name(&args.stream_id, "stream-id")?),
            rendition: TaikaiRenditionId::new(parse_name(&args.rendition_id, "rendition-id")?),
        })
    }

    /// The CMAF initialization segment, read once when the first fragment is ready. Encoders
    /// write it before any fragment and a new encoder run needs a new watcher.
    pub(super) fn init_segment(&self) -> Result<Option<&[u8]>> {
        if self.init.get().is_none() {
            let init = self
                .args
                .init_segment
                .as_ref()
                .map(|path| {
                    let bytes = iroha_fs::read_regular(path, MAX_INIT_SEGMENT_BYTES)
                        .wrap_err_with(|| format!("read --init-segment `{}`", path.display()))?;
                    eyre::ensure!(
                        bytes.get(4..8) == Some(b"ftyp".as_slice()),
                        "--init-segment `{}` is not a CMAF initialization segment",
                        path.display()
                    );
                    Ok(bytes.to_vec())
                })
                .transpose()?;
            let _ = self.init.set(init);
        }
        Ok(self.init.get().and_then(Option::as_deref))
    }

    // Match Torii's DaRetentionTemplate validation before reserving a sequence.
    // A retry uses the original signed settings even if CLI defaults have changed.
    fn validate_retention(&self) -> Result<()> {
        let retention = &self.da.retention_policy;
        eyre::ensure!(
            retention.required_replicas > 0,
            "--da-required-replicas must be greater than zero"
        );
        let tag = &retention.governance_tag.0;
        eyre::ensure!(
            !tag.is_empty() && tag.trim() == tag && !tag.chars().any(char::is_control),
            "--da-governance-tag must be non-empty and contain no surrounding whitespace or control characters"
        );
        Ok(())
    }

    fn prepare(
        &self,
        config: &Config,
        payload: Vec<u8>,
        cursor: &Cursor,
        media: &IngestMetadataParams<'_>,
    ) -> Result<(DaIngestRequest, DaManifestV1, TaikaiSegmentEnvelopeV1)> {
        self.validate_retention()?;
        let mut metadata = metadata_map_to_extra(&build_ingest_metadata(media)?)?;
        if let Some(extra) = &self.extra {
            metadata.items.extend_from_slice(&extra.items);
        }
        // Every signed envelope carries the initialization segment, so a player can join at
        // any fragment without an unauthenticated download.
        if let Some(init) = self.init_segment()? {
            metadata.items.push(MetadataEntry::new(
                META_TAIKAI_INIT_SEGMENT,
                init.to_vec(),
                MetadataVisibility::Public,
            ));
        }
        if let Some(hash) = self.args.stream_transaction_hash {
            metadata.items.push(MetadataEntry::new(
                "taikai.stream_transaction",
                hash.to_string().into_bytes(),
                MetadataVisibility::Public,
            ));
        }
        let mut params = self.da.clone();
        params.sequence = cursor.next_da_sequence;
        params.chunk_size = self
            .args
            .da_chunk_size
            .unwrap_or_else(|| shard_bytes(payload.len(), self.da.erasure_profile.data_shards));
        let mut request = da::build_da_request(
            config.network_id,
            config.account.clone(),
            payload,
            &params,
            metadata,
            &config.key_pair,
            None,
        )?;
        let (manifest, envelope) =
            prepare_publication(&request, media.wallclock_unix_ms / 1_000, &self.rent)?;
        let encoded = norito::to_bytes(&manifest)?;
        eyre::ensure!(
            encoded.len() <= DaManifestV1::MAX_ENCODED_BYTES
                && blake3::hash(&encoded).as_bytes() == envelope.ingest.manifest_hash.as_bytes()
                && manifest.storage_ticket == envelope.ingest.storage_ticket,
            "prepared Taikai manifest differs from the envelope"
        );
        request.norito_manifest = Some(encoded);
        // Keep drafts and signed media playable. A permanent size refusal after
        // reservation would strand every rendition behind the same sequence.
        let envelope_bytes = encode_segment_envelope(&envelope)?;
        if let Some(hash) = self.args.stream_transaction_hash {
            let envelope_hash = BlobDigest::from_hash(blake3::hash(&envelope_bytes));
            let body = TaikaiSegmentSigningBodyV1::new(
                envelope_hash,
                envelope.ingest.manifest_hash,
                envelope.ingest.car.car_digest,
                envelope.segment_sequence,
                config.account.clone(),
                config.key_pair.public_key().clone(),
                media.wallclock_unix_ms,
                TaikaiStreamBindingV1::new(hash),
            );
            let signature = SignatureOf::try_new(config.key_pair.private_key(), &body)?;
            let signed = TaikaiSegmentSigningManifestV1::new(body, signature);
            request.metadata.items.push(MetadataEntry::new(
                "taikai.ssm",
                norito::to_bytes(&signed)?,
                MetadataVisibility::Public,
            ));
            if let Some(checkpoint) = &cursor.scope.checkpoint
                && let Some(routing) = checkpoint.closing_manifest(
                    cursor,
                    &envelope,
                    TaikaiStreamBindingV1::new(hash),
                    request.retention_policy.storage_class.into(),
                )?
            {
                request.metadata.items.push(MetadataEntry::new(
                    "taikai.trm",
                    norito::encode_canonical(&routing)?,
                    MetadataVisibility::Public,
                ));
            }
        }
        // The outer signature must include the complete manifest, SSM and metadata.
        request.signatures.clear();
        request.try_add_signature(&config.key_pair)?;
        request
            .verify_signatures()
            .map_err(|error| eyre!("Taikai publisher authorization failed: {error}"))?;
        Ok((request, manifest, envelope))
    }
}

pub(super) struct PublisherJournal {
    dir: PrivateDirectory,
    // All atomic writes stage here under the state lock, so a crash leaves only files that
    // the next writer can identify and remove.
    staging: PrivateDirectory,
    outbox: PrivateDirectory,
    scope: JournalScope,
    start: u64,
    owner: (iroha_data_model::account::AccountId, PublicKey),
    lane: LaneId,
    epoch: u64,
    network: iroha_data_model::NetworkId,
    pub(super) targets: Vec<(PublicKey, Url)>,
}

impl PublisherJournal {
    fn targets(args: &IngestWatchArgs, config: &Config) -> Result<Vec<(PublicKey, Url)>> {
        if !args.publish_da {
            eyre::ensure!(args.mirror.is_empty(), "--mirror requires --publish-da");
            return Ok(Vec::new());
        }
        eyre::ensure!(
            args.mirror.len() <= MAX_MIRRORS,
            "at most {MAX_MIRRORS} Torii mirrors are supported"
        );
        let primary = args
            .operator_public_key
            .clone()
            .ok_or_else(|| eyre!("--publish-da requires --operator-public-key"))?;
        let endpoint = match &args.da_endpoint {
            Some(endpoint) => Url::parse(endpoint)?,
            None => config.torii_api_url.join("v1/da/ingest")?,
        };
        // A target is part of the journal identity. Reject unusable URLs
        // before the first signed request would bind the stream to one.
        let valid_endpoint = |url: &Url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        };
        eyre::ensure!(
            valid_endpoint(&endpoint),
            "Taikai DA endpoint requires an HTTP(S) URL without credentials or fragment"
        );
        let mut targets = vec![(primary, endpoint)];
        for arg in &args.mirror {
            let (key, origin) = arg
                .split_once('=')
                .ok_or_else(|| eyre!("expected --mirror PUBLIC_KEY=ORIGIN"))?;
            let key = key.parse::<PublicKey>()?;
            let origin = Url::parse(origin)?;
            eyre::ensure!(
                valid_endpoint(&origin) && origin.path() == "/" && origin.query().is_none(),
                "--mirror requires an HTTP(S) origin without credentials, path, query or fragment"
            );
            eyre::ensure!(
                targets
                    .iter()
                    .all(|(known, url)| known != &key && url.origin() != origin.origin()),
                "each Torii publication target requires a distinct operator key and origin"
            );
            targets.push((key, origin.join("v1/da/ingest")?));
        }
        Ok(targets)
    }

    pub(super) fn publishers(&self, config: &Config) -> Result<Vec<DaPublisher>> {
        self.targets
            .iter()
            .map(|(operator, endpoint)| DaPublisher::new(config, Some(endpoint.as_str()), operator))
            .collect()
    }

    pub(super) fn open(
        options: &PublicationOptions<'_>,
        config: &Config,
        layout: &IngestOutputLayout,
    ) -> Result<Self> {
        let args = options.args;
        let targets = Self::targets(args, config)?;
        let root = args.da_journal_dir.clone().unwrap_or_else(|| {
            if args.publish_da {
                PathBuf::from("artifacts/taikai/da_journal")
            } else {
                layout.root.join("da_journal")
            }
        });
        let coordinates = format!(
            "{}-{:08x}-{:016x}",
            hex::encode(config.network_id.as_bytes()),
            options.da.lane_id.as_u32(),
            options.da.epoch
        );
        let dir = PrivateDirectory::open_or_create(root.join(&coordinates))?;
        let staging = dir.ensure_child("staging")?;
        let outbox = dir.ensure_child("outbox")?;
        if let Some(path) = &args.summary_out {
            for reserved in [
                dir.path(),
                layout.car_dir.as_path(),
                &layout.envelope_dir,
                &layout.indexes_dir,
                &layout.metadata_dir,
                &layout.da_request_dir,
                &layout.da_receipt_dir,
            ] {
                validate_distinct_artifact_paths(&[
                    ("ingest summary", path),
                    ("publication artifacts", reserved),
                ])?;
            }
            let matcher = ExtensionMatcher::new(&args.match_ext)?;
            if matcher.matches(path)
                && let Ok(parent) = policy_output_parent(path).canonicalize()
                && let Ok(source_dir) = args.source_dir.canonicalize()
            {
                eyre::ensure!(
                    parent != source_dir,
                    "ingest summary must not match the watched media files"
                );
            }
        }
        let scope = JournalScope {
            coordinates,
            publisher: config.account.to_canonical_hex()?,
            event: options.event.to_string(),
            stream: options.stream.to_string(),
            transaction: args.stream_transaction_hash.map(|h| h.to_string()),
            operators: targets
                .iter()
                .map(|(key, url)| {
                    (
                        key.to_string(),
                        BlobDigest::from_hash(blake3::hash(url.as_str().as_bytes())),
                    )
                })
                .collect(),
            checkpoint: Checkpoint::from_args(args)?,
        };
        let journal = Self {
            dir,
            staging,
            outbox,
            scope,
            start: options.da.sequence,
            owner: (config.account.clone(), config.key_pair.public_key().clone()),
            lane: options.da.lane_id,
            epoch: options.da.epoch,
            network: config.network_id,
            targets,
        };
        journal.discard_interrupted_writes()?;
        Ok(journal)
    }

    fn outbox_name(sequence: u64) -> String {
        format!("{sequence:020}.norito")
    }

    /// A crash can leave staged bytes, a fragment that was never assigned its sequence, or one
    /// that was already settled. None of them is named by the cursor.
    fn discard_interrupted_writes(&self) -> Result<()> {
        // Another watcher may be between staging an outbox entry and naming it.
        let signing = self.dir.open_lock(SIGNING_LOCK)?;
        signing.lock()?;
        let (_state, cursor) = self.locked()?;
        self.staging
            .reconcile_atomic_staging(&[STATE_LOCK], 1, 16, MAX_FRAGMENT_BYTES)?;
        let known: BTreeSet<_> = cursor
            .backlog
            .keys()
            .map(|sequence| Self::outbox_name(*sequence))
            .collect();
        // The cursor can name 2 * MAX_BACKLOG fragments. A watcher that was killed while it
        // removed settled ones leaves more, and only this loop can remove them.
        for name in self.outbox.entries(4 * MAX_BACKLOG)? {
            let name = name
                .into_string()
                .map_err(|_| eyre!("unexpected file in the Taikai outbox"))?;
            if !known.contains(&name) {
                self.outbox.remove_private(&name)?;
            }
        }
        Ok(())
    }

    fn locked(&self) -> Result<(File, Cursor)> {
        let lock = self.staging.open_lock(STATE_LOCK)?;
        lock.lock()?;
        self.staging.require_same_lock(STATE_LOCK, &lock)?;
        let cursor = match self.dir.read_optional(CURSOR, MAX_CURSOR_BYTES)? {
            Some(bytes) => {
                norito::decode_canonical(&bytes).wrap_err("invalid Taikai publication cursor")?
            }
            None => Cursor {
                scope: self.scope.clone(),
                next_da_sequence: self.start,
                heads: BTreeMap::new(),
                backlog: BTreeMap::new(),
                detached: BTreeMap::new(),
            },
        };
        eyre::ensure!(
            cursor.scope == self.scope,
            "Taikai journal belongs to a different publisher, stream, publication mode or Torii target list"
        );
        let operators = u32::try_from(self.targets.len())?;
        eyre::ensure!(
            cursor
                .backlog
                .values()
                .all(|progress| progress.valid_pin_indices(operators)),
            "invalid operator indices in Taikai publication cursor"
        );
        Ok((lock, cursor))
    }

    fn save(&self, lock: &File, cursor: &Cursor) -> Result<()> {
        let bytes = norito::to_bytes(cursor)?;
        eyre::ensure!(
            bytes.len() <= MAX_CURSOR_BYTES,
            "Taikai publication cursor exceeds its bound"
        );
        self.staging.require_same_lock(STATE_LOCK, lock)?;
        self.dir
            .write_atomic_from_staging(&self.staging, CURSOR, &bytes, PublishMode::Replace)?;
        Ok(())
    }

    /// Read one consistent state. Delivery and signing in other processes may advance it at once.
    pub(super) fn read<T>(&self, read: impl FnOnce(&Cursor) -> T) -> Result<T> {
        self.locked().map(|(_lock, cursor)| read(&cursor))
    }

    /// Whether this operator has given a signed answer for this stream. It gets every fragment in
    /// order.
    pub(super) fn has_accepted(&self, index: u32) -> Result<bool> {
        self.read(|cursor| {
            let next = cursor
                .backlog
                .iter()
                .find(|(_, progress)| progress.captured(index).is_none());
            next.map_or(
                cursor.next_da_sequence != self.start,
                |(sequence, progress)| *sequence != self.start || progress.answered(index),
            )
        })
    }

    /// Change the shared state durably, then delete the fragments nobody needs any more.
    pub(super) fn update<T>(&self, change: impl FnOnce(&mut Cursor) -> Result<T>) -> Result<T> {
        let (lock, mut cursor) = self.locked()?;
        let value = change(&mut cursor)?;
        let settled = cursor.settle(self.targets.len());
        self.save(&lock, &cursor)?;
        for sequence in settled {
            self.outbox.remove_private(Self::outbox_name(sequence))?;
        }
        Ok(value)
    }

    /// Hold the private lock that makes one process the only sender for an operator.
    pub(super) fn try_operator_lease(&self, index: u32) -> Result<Option<File>> {
        self.try_lease(&format!("operator-{index}.lock"))
    }

    /// Hold the private lock that makes one process the only watcher of a rendition.
    pub(super) fn try_rendition_lease(
        &self,
        rendition: &TaikaiRenditionId,
    ) -> Result<Option<File>> {
        let name = blake3::hash(rendition.to_string().as_bytes()).to_hex();
        self.try_lease(&format!("rendition-{name}.lock"))
    }

    fn try_lease(&self, name: &str) -> Result<Option<File>> {
        let lease = self.dir.open_lock(name)?;
        match lease.try_lock() {
            Ok(()) => {
                self.dir.require_same_lock(name, &lease)?;
                Ok(Some(lease))
            }
            Err(std::fs::TryLockError::WouldBlock) => Ok(None),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    pub(super) fn fragment(&self, sequence: u64) -> Result<Fragment> {
        let bytes = self
            .outbox
            .read(Self::outbox_name(sequence), MAX_FRAGMENT_BYTES)
            .wrap_err_with(|| format!("read signed DA sequence {sequence} from the outbox"))?;
        let fragment: Fragment =
            norito::decode_canonical(&bytes).wrap_err("invalid signed Taikai fragment")?;
        let request = &fragment.request;
        request
            .verify_signatures()
            .map_err(|error| eyre!("signed Taikai fragment authorization failed: {error}"))?;
        eyre::ensure!(
            (&request.owner, request.network_id) == (&self.owner.0, self.network)
                && (request.lane_id, request.epoch, request.sequence)
                    == (self.lane, self.epoch, sequence)
                && request.pin_scope_signatures.is_empty()
                && request.signatures.len() == 1
                && request.signatures[0].signer == self.owner.1,
            "signed Taikai fragment differs from the journal"
        );
        Ok(fragment)
    }

    pub(super) fn resume(&self, options: &PublicationOptions<'_>) -> Result<Resume> {
        let resume = self.read(|cursor| {
            let last = cursor.heads.get(&options.args.rendition_id);
            Resume {
                last: last.map(|head| head.source.clone()),
                pts: last.map_or(options.args.first_segment_pts, |head| head.pts),
                unrecorded: cursor
                    .backlog
                    .iter()
                    .filter(|(_, progress)| {
                        !progress.recorded && progress.rendition == options.args.rendition_id
                    })
                    .map(|(sequence, _)| *sequence)
                    .collect(),
            }
        })?;
        if resume.unrecorded.is_empty() {
            options.validate_retention()?;
        }
        Ok(resume)
    }

    /// Verify one of this rendition's fragments after a restart and reproduce its commitments
    /// from the recorded rates, even if this process signs new segments with other settings.
    pub(super) fn reopen(
        &self,
        options: &PublicationOptions<'_>,
        layout: &IngestOutputLayout,
        sequence: u64,
    ) -> Result<Signed> {
        let fragment = self.fragment(sequence)?;
        eyre::ensure!(
            Path::new(&fragment.artifact_root) == layout.root.canonicalize()?,
            "resume the signed fragments with their original output root `{}`",
            fragment.artifact_root
        );
        let manifest = fragment.manifest()?;
        let (canonical, envelope) =
            prepare_publication(&fragment.request, manifest.issued_at_unix, &fragment.rent)?;
        let media = self.read(|cursor| {
            cursor
                .backlog
                .get(&sequence)
                .map(|progress| progress.media_sequence)
        })?;
        eyre::ensure!(
            canonical == manifest
                && fragment.rendition == options.args.rendition_id
                && (
                    &envelope.event_id,
                    &envelope.stream_id,
                    &envelope.rendition_id
                ) == (&options.event, &options.stream, &options.rendition)
                && media == Some(envelope.segment_sequence),
            "signed Taikai manifest differs from the journal or recorded rent policy"
        );
        Ok(Signed {
            fragment,
            manifest,
            envelope,
        })
    }

    /// Assign the next DA and media sequence to one closed file and store the signed request.
    #[allow(clippy::too_many_lines)]
    pub(super) fn sign(
        &self,
        source: &Path,
        layout: &IngestOutputLayout,
        options: &PublicationOptions<'_>,
        config: &Config,
        anchors: &DriftAnchors,
    ) -> Result<std::result::Result<Signed, Hold>> {
        let filename = source
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| eyre!("expected UTF-8 source filename"))?;
        let args = options.args;
        eyre::ensure!(
            (&config.account, config.key_pair.public_key()) == (&self.owner.0, &self.owner.1),
            "the Taikai journal was opened for a different publisher"
        );
        // One signer at a time. Delivery continues while the media is hashed.
        let signing = self.dir.open_lock(SIGNING_LOCK)?;
        signing.lock()?;
        self.dir.require_same_lock(SIGNING_LOCK, &signing)?;
        let quorum = args.min_operators.unwrap_or(self.targets.len());
        self.detach_laggards(quorum, args.max_backlog)?;
        let (state, cursor) = self.locked()?;
        drop(state);
        let previous = cursor.heads.get(&args.rendition_id);
        if previous.is_some_and(|head| filename <= head.source.as_str()) {
            return Ok(Err(Hold::Gone));
        }
        let media_sequence = previous.map_or(args.sequence_start, |head| head.sequence);
        if self
            .scope
            .checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.waiting(&cursor, media_sequence))
        {
            return Ok(Err(Hold::Checkpoint));
        }
        if cursor.undelivered(quorum).count() >= args.max_backlog
            || cursor.backlog.len() >= 2 * MAX_BACKLOG
        {
            return Ok(Err(Hold::Backlog));
        }
        let pts = previous.map_or(args.first_segment_pts, |head| head.pts);
        let sequence = cursor.next_da_sequence;
        let next_da = sequence
            .checked_add(1)
            .ok_or_else(|| eyre!("DA sequence exhausted"))?;
        let next_media = media_sequence
            .checked_add(1)
            .ok_or_else(|| eyre!("media sequence exhausted"))?;
        // An invalid end timestamp must leave the journal available for
        // a corrected invocation, without reserving an impossible request.
        let next_pts = pts
            .checked_add(u64::from(args.segment_duration))
            .ok_or_else(|| eyre!("Taikai presentation timestamp exhausted"))?;
        // A rotating encoder may have already retired a filename discovered
        // in a previous scan. Only initial absence permits a rescan.
        let directory = OwnerDirectory::open(policy_output_parent(source))?;
        let Some(bytes) = directory.read_regular_optional(filename, DA_UPLOAD_MAX_BYTES)? else {
            return Ok(Err(Hold::Gone));
        };
        let payload = bytes.to_vec();
        drop(bytes);
        let now = SystemTime::now();
        let wallclock = now.duration_since(UNIX_EPOCH)?.as_millis();
        let drift = anchors
            .measure(pts, wallclock)
            .clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32;
        let media = IngestMetadataParams {
            event_id: &options.event,
            stream_id: &options.stream,
            rendition_id: &options.rendition,
            track: &options.track,
            segment_sequence: media_sequence,
            segment_start_pts: pts,
            segment_duration: args.segment_duration,
            wallclock_unix_ms: u64::try_from(wallclock)?,
            ingest_latency_ms: compute_ingest_latency_ms(args.ingest_latency_ms, source, now),
            live_edge_drift_ms: Some(drift),
            ingest_node_id: args
                .ingest_node_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
        };
        let (request, manifest, envelope) = options.prepare(config, payload, &cursor, &media)?;
        let head = RenditionHead {
            source: filename.to_owned(),
            sequence: next_media,
            pts: next_pts,
            last_manifest: envelope.ingest.manifest_hash,
            last_car: envelope.ingest.car.clone(),
            availability: request.retention_policy.storage_class.into(),
        };
        let fragment = Fragment {
            source: filename.to_owned(),
            source_directory: source.parent().map(path_to_string).unwrap_or_default(),
            rendition: args.rendition_id.clone(),
            artifact_root: layout
                .root
                .canonicalize()?
                .into_os_string()
                .into_string()
                .map_err(|_| eyre!("Taikai output root must be valid UTF-8"))?,
            request,
            rent: options.rent.clone(),
        };
        let bytes = norito::to_bytes(&fragment)?;
        eyre::ensure!(
            bytes.len() <= MAX_FRAGMENT_BYTES,
            "signed Taikai fragment exceeds its bound"
        );
        let (state, mut cursor) = self.locked()?;
        eyre::ensure!(
            cursor.next_da_sequence == sequence,
            "another writer advanced the DA sequence without the signing lock"
        );
        // Nobody reads this entry until the cursor names it. A crash before that leaves
        // the sequence free for the next fragment.
        self.outbox.write_atomic_from_staging(
            &self.staging,
            Self::outbox_name(sequence),
            &bytes,
            PublishMode::Replace,
        )?;
        cursor.next_da_sequence = next_da;
        cursor.heads.insert(args.rendition_id.clone(), head);
        cursor.backlog.insert(
            sequence,
            Progress::new(&args.rendition_id, media_sequence, manifest.issued_at_unix),
        );
        self.save(&state, &cursor)?;
        Ok(Ok(Signed {
            fragment,
            manifest,
            envelope,
        }))
    }

    /// Write the CAR, envelope and signed artifacts. Repeating this is harmless.
    pub(super) fn bundle(
        &self,
        signed: &Signed,
        layout: &IngestOutputLayout,
    ) -> Result<IngestSummary> {
        let Signed {
            fragment,
            manifest,
            envelope,
        } = signed;
        let request = &fragment.request;
        let source = fragment.source();
        let outputs = layout.allocate_paths(&source, envelope.segment_sequence, request.sequence);
        let paths = layout.allocate_da_paths(&outputs.slug);
        let instrument = &envelope.instrumentation;
        let start_pts = envelope.segment_start_pts.as_micros();
        let duration = envelope.segment_duration.as_micros();
        let bundle = bundle_segment_with_envelope(
            &BundleRequest {
                payload_path: &source,
                payload_bytes: Some(&request.payload),
                da_chunk_size: request.chunk_size,
                car_out: &outputs.car,
                envelope_out: &outputs.envelope,
                indexes_out: Some(&outputs.indexes),
                ingest_metadata_out: Some(&outputs.metadata),
                manifest_hash: envelope.ingest.manifest_hash,
                storage_ticket: envelope.ingest.storage_ticket,
                event_id: envelope.event_id.clone(),
                stream_id: envelope.stream_id.clone(),
                rendition_id: envelope.rendition_id.clone(),
                track: envelope.track.clone(),
                segment_sequence: envelope.segment_sequence,
                segment_start_pts: start_pts,
                segment_duration: duration,
                wallclock_unix_ms: envelope.wallclock_unix_ms,
                ingest_latency_ms: instrument.encoder_to_ingest_latency_ms,
                live_edge_drift_ms: instrument.live_edge_drift_ms,
                ingest_node_id: instrument.ingest_node_id.clone(),
                extra_metadata: Some(envelope.metadata.clone()),
            },
            envelope,
        )?;
        for path in [
            &outputs.car,
            &outputs.envelope,
            &outputs.indexes,
            &outputs.metadata,
        ] {
            sync_output(path)?;
        }
        write_output(
            &paths.manifest,
            request
                .norito_manifest
                .as_deref()
                .ok_or_else(|| eyre!("Taikai publication requires its DA manifest"))?,
        )?;
        write_output(&paths.manifest_json, &json::to_vec(manifest)?)?;
        let signed_entry = |key: &str| {
            request
                .metadata
                .items
                .iter()
                .find(|entry| entry.key == key)
                .map(|entry| entry.value.as_slice())
        };
        let paid = self.scope.transaction.is_some();
        if paid {
            let ssm = signed_entry("taikai.ssm")
                .ok_or_else(|| eyre!("paid stream publication requires a signed segment"))?;
            write_output(&paths.ssm, ssm)?;
        }
        let trm = signed_entry("taikai.trm");
        if let Some(trm) = trm {
            write_output(&paths.trm, trm)?;
        }
        // The request never changes. Each operator's pin witness is a separate file.
        write_output(&paths.request, &norito::to_bytes(request)?)?;
        let drift = instrument.live_edge_drift_ms.unwrap_or_default();
        Ok(IngestSummary {
            payload_path: source,
            bundle,
            drift_ms: i128::from(drift),
            live_edge_drift_ms: drift,
            da_sequence: request.sequence,
            stream_transaction: paid
                .then(|| DaUploadDescriptor::stream_for_request(request))
                .transpose()
                .map_err(eyre::Report::msg)?
                .flatten(),
            da_request_path: paths.request,
            manifest_path: paths.manifest,
            manifest_json_path: paths.manifest_json,
            ssm_path: paid.then_some(paths.ssm),
            trm_path: trm.is_some().then_some(paths.trm),
            operators: Vec::new(),
            operators_expected: self.targets.len(),
            published_unix_ms: None,
            slug: outputs.slug,
            manifest_hash: envelope.ingest.manifest_hash,
            storage_ticket: envelope.ingest.storage_ticket,
            sequence: envelope.segment_sequence,
            segment_start_pts: start_pts,
            segment_duration: duration,
            wallclock_unix_ms: envelope.wallclock_unix_ms,
            ingest_latency_ms: instrument.encoder_to_ingest_latency_ms,
            ingest_node_id: instrument.ingest_node_id.clone(),
        })
    }

    /// Finish this rendition's oldest fragment once `quorum` operators hold it. The summary line
    /// is reserved in the journal first, so an interrupted append is completed and never repeated.
    pub(super) fn record(
        &self,
        summary: &mut IngestSummary,
        layout: &IngestOutputLayout,
        quorum: usize,
        log: Option<&mut IngestSummaryLog>,
    ) -> Result<bool> {
        let sequence = summary.da_sequence;
        let (lock, mut cursor) = self.locked()?;
        let shared = cursor.backlog.iter().find_map(|(other, progress)| {
            let reserved = progress.summary.as_ref()?;
            (*other != sequence).then(|| (progress.rendition.clone(), reserved.position.file))
        });
        let progress = cursor.progress(sequence)?;
        let held: Vec<_> = progress.held().collect();
        if held.len() < quorum {
            return Ok(false);
        }
        eyre::ensure!(
            progress.summary.is_none() || log.is_some(),
            "resume the signed fragments with their original --summary-out setting"
        );
        // The moment the publication reached its required number of operators.
        let mut times: Vec<_> = held
            .iter()
            .map(|(_, pin)| pin.acknowledged_unix_ms)
            .collect();
        times.sort_unstable();
        summary.published_unix_ms = quorum
            .checked_sub(1)
            .and_then(|last| times.get(last).copied());
        summary.operators = held
            .into_iter()
            .map(|(index, pin)| {
                let (receipt, authorization) = layout.operator_paths(&summary.slug, index);
                OperatorProof {
                    primary: index == 0,
                    public_key: self.targets[index as usize].0.to_string(),
                    receipt,
                    authorization,
                    source_expires_at_unix: pin.source_expires_at_unix,
                    acknowledged_unix_ms: pin.acknowledged_unix_ms,
                }
            })
            .collect();
        if let Some(log) = log {
            let line = match &progress.summary {
                Some(reserved) if log.holds(&reserved.position)? => None,
                // The place of this entry is gone with its file. The new one gets all of it.
                Some(reserved) => Some(reserved.line.clone()),
                None => Some(summary_line(summary)?),
            };
            if let Some(line) = line {
                let position = log.position()?;
                if let Some((rendition, file)) = shared {
                    eyre::ensure!(
                        file != position.file,
                        "rendition `{rendition}` has an unfinished entry in this summary file. Restart its watcher first, or give each watcher its own --summary-out"
                    );
                }
                progress.summary = Some(ReservedSummary { position, line });
                self.save(&lock, &cursor)?;
            }
            let progress = cursor.progress(sequence)?;
            let reserved = progress
                .summary
                .as_ref()
                .ok_or_else(|| eyre!("missing reserved summary entry"))?;
            log.write_entry(&reserved.line, &reserved.position)?;
        }
        let progress = cursor.progress(sequence)?;
        progress.recorded = true;
        progress.summary = None;
        let settled = cursor.settle(self.targets.len());
        self.save(&lock, &cursor)?;
        for sequence in settled {
            self.outbox.remove_private(Self::outbox_name(sequence))?;
        }
        Ok(true)
    }

    /// Delete the oldest media copies in this output directory beyond `keep` fragments.
    /// A fragment that still waits for an operator keeps its copy, and all evidence stays.
    pub(super) fn drop_old_media(&self, layout: &IngestOutputLayout, keep: usize) -> Result<()> {
        let (next, pending) = self.read(|cursor| {
            let pending: BTreeSet<u64> = cursor.backlog.keys().copied().collect();
            (cursor.next_da_sequence, pending)
        })?;
        let mut copies = BTreeMap::new();
        for entry in fs::read_dir(&layout.car_dir)? {
            let name = entry?.file_name();
            let Some(slug) = name.to_str().and_then(|name| name.strip_suffix(".car")) else {
                continue;
            };
            let sequence = slug
                .rsplit_once('_')
                .and_then(|(_, digits)| digits.parse::<u64>().ok());
            if let Some(sequence) = sequence
                && sequence < next
                && !pending.contains(&sequence)
            {
                copies.insert(sequence, slug.to_owned());
            }
        }
        while copies.len() > keep
            && let Some((_, slug)) = copies.pop_first()
        {
            // The CAR goes last. Its name brings an interrupted deletion back here.
            for path in [
                layout.allocate_da_paths(&slug).request,
                layout.car_dir.join(format!("{slug}.car")),
            ] {
                match fs::remove_file(&path) {
                    Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                        return Err(eyre::Report::new(error)
                            .wrap_err(format!("delete the old copy `{}`", path.display())));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Give up on operators that lack a full backlog of fragments the stream already published
    /// without them. DA sequences are contiguous, so such an operator cannot rejoin this stream.
    fn detach_laggards(&self, quorum: usize, max_backlog: usize) -> Result<()> {
        let laggards = |cursor: &Cursor| cursor.laggards(self.targets.len(), quorum, max_backlog);
        if self.read(|cursor| laggards(cursor).is_empty())? {
            return Ok(());
        }
        self.update(|cursor| {
            let laggards = laggards(cursor);
            cursor.detached.extend(laggards);
            Ok(())
        })
    }

    /// Renditions whose fragments keep the backlog full.
    pub(super) fn undelivered_renditions(&self, quorum: usize) -> Result<BTreeSet<String>> {
        self.read(|cursor| {
            cursor
                .undelivered(quorum)
                .map(|progress| progress.rendition.clone())
                .collect()
        })
    }

    /// Renditions that have to sign before `rendition` can pass its next checkpoint.
    pub(super) fn checkpoint_waits_for(&self, rendition: &str) -> Result<Vec<String>> {
        self.read(|cursor| {
            let next = |id: &str| cursor.heads.get(id).map_or(0, |head| head.sequence);
            let own = next(rendition);
            self.scope
                .checkpoint
                .iter()
                .flat_map(|checkpoint| &checkpoint.renditions)
                .filter(|id| next(id) < own)
                .cloned()
                .collect()
        })
    }
}

/// One summary line, reserved before it is appended.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::ReservedSummary")]
pub(super) struct ReservedSummary {
    position: SummaryPosition,
    line: Vec<u8>,
}

// The CAR packer flushes its staging files. Make the four final files and
// their directory entries durable before the cursor can forget the payload.
fn sync_output(path: &Path) -> Result<()> {
    validate_policy_output_target(path, "Taikai bundle artifact")?;
    let mut options = OpenOptions::new();
    options.write(true);
    set_policy_no_follow(&mut options);
    let file = options.open(path)?;
    let parent = OwnerDirectory::open(policy_output_parent(path))?;
    let name = path
        .file_name()
        .ok_or_else(|| eyre!("missing bundle artifact filename"))?;
    parent.require_same_regular_file(name, &file)?;
    iroha_fs::sync_file_ordered(&file)?;
    parent.sync()?;
    Ok(())
}

pub(super) fn write_output(path: &Path, bytes: &[u8]) -> Result<()> {
    let directory = OwnerDirectory::open(policy_output_parent(path))?;
    directory.write_private_atomic(
        path.file_name()
            .ok_or_else(|| eyre!("missing output name"))?,
        bytes,
        PublishMode::Replace,
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "publication_tests.rs"]
mod tests;
