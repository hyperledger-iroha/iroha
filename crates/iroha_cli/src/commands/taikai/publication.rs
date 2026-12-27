//! Sign once per fragment and keep the exact request across both phases of DA admission.
//!
//! Watchers share one exclusive cursor per network, lane and stream epoch. A cursor advances
//! only after publication and durable artifact capture. An interrupted watcher recovers the
//! pending bytes even if the original media file has already been rotated away.

use super::*;
use iroha_crypto::{PublicKey, SignatureOf};
use iroha_data_model::{
    da::{
        ingest::{DaIngestReceipt, DaIngestRequest, DaPinScopeProposalV1, DaPinScopeSignatureV1},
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
use iroha_torii_shared::da::upload::{DA_UPLOAD_MAX_BYTES, DA_UPLOAD_REQUEST_MAX_BYTES};
use norito::codec::{Decode, Encode};
use sorafs_car::{
    taikai::{
        IngestMetadataParams, build_ingest_metadata, bundle_segment_with_envelope,
        encode_segment_envelope,
    },
    taikai_publication::prepare_publication,
};
use std::collections::BTreeMap;
use url::Url;

const CURSOR: &str = "cursor.norito";
const LOCK: &str = "publication.lock";
const MAX_STATE_BYTES: usize = 4 << 20;
const MAX_MIRRORS: usize = 8;
// The next DA sequence, all rendition heads and the exact pending request
// share one durable rename. No recovery decision relies on a second file.
const MAX_CURSOR_BYTES: usize = DA_UPLOAD_MAX_BYTES
    + 2 * DA_UPLOAD_REQUEST_MAX_BYTES
    + MAX_STATE_BYTES
    + (1 + MAX_MIRRORS) * da::DA_INGEST_RESPONSE_MAX_BYTES_V1;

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

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::Pending")]
struct Pending {
    source: String,
    // Presentation only. The media bytes come from the signed request even
    // if the encoder moved or deleted the original input directory.
    source_directory: String,
    rendition: String,
    artifact_root: String,
    request: DaIngestRequest,
    rent: DaRentPolicyV1,
    summary: Option<SummaryPosition>,
    // The request carries only the in-flight operator's pin witness. Retain
    // completed proofs in order without duplicating the media in the cursor.
    completed: Vec<CompletedPin>,
}

/// Lightweight restart information. The full request stays in the journal.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct PendingSource {
    pub(super) source: String,
    pub(super) sequence: u64,
    pub(super) retention: RetentionPolicy,
}

/// Only a verified final response from Torii advances this state. The initial
/// proposal carries a receipt too, but does not acknowledge the pin.
#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::PublishedPin")]
pub(super) struct PublishedPin {
    receipt: DaIngestReceipt,
    scope: DaPinScopeProposalV1,
}

impl PublishedPin {
    // Match Torii's source_quota::Reservation::new. Finalized time governs
    // reclamation, so this deadline alone never asserts current availability.
    fn source_deadline(&self, issued_at: u64) -> Result<u64> {
        let policy = &self.receipt.retention_policy;
        issued_at
            .max(self.receipt.queued_at_unix)
            .checked_add(
                policy
                    .hot_retention_secs
                    .max(policy.cold_retention_secs)
                    .max(1),
            )
            .ok_or_else(|| eyre!("Taikai source retention deadline overflow"))
    }
}

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::CompletedPin")]
struct CompletedPin {
    witness: DaPinScopeSignatureV1,
    pin: PublishedPin,
}

pub(super) trait PublicationSink {
    fn publish(
        &self,
        bytes: &[u8],
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin>;
}

impl PublicationSink for DaPublisher {
    fn publish(
        &self,
        bytes: &[u8],
        before_send: &mut dyn FnMut(&DaIngestRequest) -> Result<()>,
    ) -> Result<PublishedPin> {
        let response = self.publish_with_witness(bytes, before_send)?;
        Ok(PublishedPin {
            receipt: response.receipt,
            scope: response
                .pin_scope
                .ok_or_else(|| eyre!("missing published pin scope"))?,
        })
    }
}

#[derive(Debug, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_cli::taikai::publication::Cursor")]
struct Cursor {
    scope: JournalScope,
    next_da_sequence: u64,
    heads: BTreeMap<String, RenditionHead>,
    pending: Option<Pending>,
}

impl Cursor {
    fn pending(&self) -> Result<&Pending> {
        self.pending
            .as_ref()
            .ok_or_else(|| eyre!("missing pending request"))
    }

    fn pending_mut(&mut self) -> Result<&mut Pending> {
        self.pending
            .as_mut()
            .ok_or_else(|| eyre!("missing pending request"))
    }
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
    rendition: TaikaiRenditionId,
    track: TaikaiTrackMetadata,
    extra: Option<ExtraMetadata>,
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
            event: TaikaiEventId::new(parse_name(&args.event_id, "event-id")?),
            stream: TaikaiStreamId::new(parse_name(&args.stream_id, "stream-id")?),
            rendition: TaikaiRenditionId::new(parse_name(&args.rendition_id, "rendition-id")?),
        })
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
        if let Some(hash) = self.args.stream_transaction_hash {
            metadata.items.push(MetadataEntry::new(
                "taikai.stream_transaction",
                hash.to_string().into_bytes(),
                MetadataVisibility::Public,
            ));
        }
        let mut params = self.da.clone();
        params.sequence = cursor.next_da_sequence;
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
    scope: JournalScope,
    start: u64,
    targets: Vec<(PublicKey, Url)>,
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
        Ok(Self {
            dir,
            scope,
            start: options.da.sequence,
            targets,
        })
    }

    fn locked_cursor(&self) -> Result<(File, Cursor)> {
        let lock = self.dir.open_lock(LOCK)?;
        lock.lock()?;
        self.dir.require_same_lock(LOCK, &lock)?;
        let cursor = match self.dir.read_optional(CURSOR, MAX_CURSOR_BYTES)? {
            Some(bytes) => {
                norito::decode_canonical(&bytes).wrap_err("invalid Taikai publication cursor")?
            }
            None => Cursor {
                scope: self.scope.clone(),
                next_da_sequence: self.start,
                heads: BTreeMap::new(),
                pending: None,
            },
        };
        eyre::ensure!(
            cursor.scope == self.scope,
            "Taikai journal belongs to a different publisher, stream, publication mode or Torii target list"
        );
        Ok((lock, cursor))
    }

    fn save(&self, lock: &File, cursor: &Cursor) -> Result<()> {
        let bytes = norito::to_bytes(cursor)?;
        eyre::ensure!(
            bytes.len() <= MAX_CURSOR_BYTES,
            "Taikai publication cursor exceeds its bound"
        );
        self.dir.require_same_lock(LOCK, lock)?;
        self.dir
            .write_atomic(CURSOR, &bytes, PublishMode::Replace)?;
        Ok(())
    }

    /// A response can be lost on either side of the pin exchange. The first
    /// durable snapshot stores the original signature, the second stores the
    /// exact producer witness and the third stores a final acknowledgement.
    /// Failed local artifact writes can then complete without another upload.
    fn complete_next(
        &self,
        lock: &File,
        cursor: &mut Cursor,
        publisher: &dyn PublicationSink,
        operator: &PublicKey,
        paths: &DaRequestPaths,
    ) -> Result<()> {
        let bytes = norito::to_bytes(&cursor.pending()?.request)?;
        let pin = publisher.publish(&bytes, &mut |authorized| {
            let pending = cursor.pending_mut()?;
            eyre::ensure!(
                pending.request.signing_digest() == authorized.signing_digest()
                    && pending.request.signatures == authorized.signatures
                    && pending.request.pin_scope_signatures.is_empty()
                    && authorized.pin_scope_signatures.len() == 1
                    && authorized.pin_scope_signatures[0].signer
                        == pending.request.signatures[0].signer,
                "pin negotiation changed the original signed publication"
            );
            pending
                .request
                .pin_scope_signatures
                .clone_from(&authorized.pin_scope_signatures);
            let primary = pending.completed.is_empty();
            self.save(lock, cursor)?;
            if primary {
                write_request(paths, authorized)?;
            }
            Ok(())
        })?;
        let pending = cursor.pending_mut()?;
        da::verify_da_pin_receipt(&pending.request, &pin.scope, &pin.receipt, operator)?;
        let witness =
            pending.request.pin_scope_signatures.pop().ok_or_else(|| {
                eyre!("operator acknowledged a pin without a saved producer witness")
            })?;
        pending.completed.push(CompletedPin { witness, pin });
        self.save(lock, cursor)
    }

    /// Recover each completed proof locally. Only the next outstanding
    /// operator receives a request, with its own saved witness if present.
    fn finish_pins(
        &self,
        lock: &File,
        cursor: &mut Cursor,
        publishers: &[&dyn PublicationSink],
        paths: &DaRequestPaths,
        slug: &str,
        issued_at: u64,
    ) -> Result<Vec<Value>> {
        let pending = cursor.pending()?;
        let active = &pending.request.pin_scope_signatures;
        eyre::ensure!(
            pending.completed.len() <= publishers.len()
                && (active.is_empty()
                    || (pending.completed.len() < publishers.len()
                        && active.len() == 1
                        && active[0].signer == pending.request.signatures[0].signer)),
            "invalid pending Taikai pin progress"
        );
        let mut mirrors = Vec::new();
        for (index, (publisher, (operator, _))) in publishers.iter().zip(&self.targets).enumerate()
        {
            let recovering = index < cursor.pending()?.completed.len();
            if !recovering {
                self.complete_next(lock, cursor, *publisher, operator, paths)?;
            }
            let pending = cursor.pending_mut()?;
            let CompletedPin { witness, pin } = &pending.completed[index];
            // Temporarily attach this target's witness to the shared payload.
            // A later target may already have an in-flight witness on restart.
            let request = &mut pending.request;
            let active =
                std::mem::replace(&mut request.pin_scope_signatures, vec![witness.clone()]);
            if recovering {
                eyre::ensure!(
                    witness.signer == request.signatures[0].signer,
                    "pin witness differs from publisher"
                );
                da::verify_da_pin_receipt(request, &pin.scope, &pin.receipt, operator)?;
            }
            if index == 0 {
                if recovering {
                    write_request(paths, request)?;
                }
                write_output(&paths.receipt, &norito::to_bytes(&pin.receipt)?)?;
                write_output(
                    &paths.receipt_json,
                    json::to_json_pretty(&pin.receipt)?.as_bytes(),
                )?;
            } else {
                let dir = policy_output_parent(&paths.receipt);
                let receipt = dir.join(format!("{slug}.m{index}.receipt.norito"));
                let authorization = dir.join(format!("{slug}.m{index}.pin.norito"));
                write_output(&receipt, &norito::to_bytes(&pin.receipt)?)?;
                write_output(
                    &authorization,
                    &norito::to_bytes(&request.pin_scope_authorization(pin.scope.scope()))?,
                )?;
                mirrors.push(Value::Object(Map::from_iter([
                    (
                        "operator_public_key".into(),
                        Value::from(operator.to_string()),
                    ),
                    ("da_receipt".into(), Value::from(path_to_string(&receipt))),
                    (
                        "source_expires_at_unix".into(),
                        Value::from(pin.source_deadline(issued_at)?),
                    ),
                    (
                        "pin_authorization".into(),
                        Value::from(path_to_string(&authorization)),
                    ),
                ])));
            }
            request.pin_scope_signatures = active;
        }
        Ok(mirrors)
    }

    /// Resume strictly after the last acknowledged filename, replaying the pending
    /// request first even when its originating file no longer exists.
    pub(super) fn resume(
        &self,
        options: &PublicationOptions<'_>,
    ) -> Result<(Option<String>, Option<PendingSource>, u64)> {
        let (_lock, cursor) = self.locked_cursor()?;
        let last = cursor.heads.get(&options.args.rendition_id);
        let pending = cursor
            .pending
            .filter(|p| p.rendition == options.args.rendition_id)
            .map(|p| PendingSource {
                source: p.source,
                sequence: p.request.sequence,
                retention: p.request.retention_policy,
            });
        if pending.is_none() {
            options.validate_retention()?;
        }
        Ok((
            last.map(|head| head.source.clone()),
            pending,
            last.map_or(options.args.first_segment_pts, |head| head.pts),
        ))
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(super) fn process(
        &self,
        source: &Path,
        layout: &IngestOutputLayout,
        options: &PublicationOptions<'_>,
        config: &Config,
        publishers: &[&dyn PublicationSink],
        anchors: &DriftAnchors,
        summary_log: Option<&mut IngestSummaryLog>,
    ) -> Result<Option<IngestSummary>> {
        let filename = source
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| eyre!("expected UTF-8 source filename"))?;
        let (lock, mut cursor) = self.locked_cursor()?;
        let args = options.args;
        eyre::ensure!(
            args.publish_da == !publishers.is_empty() && publishers.len() == self.targets.len(),
            "Taikai publisher mode mismatch"
        );
        let previous = cursor.heads.get(&args.rendition_id);
        // A sibling may have lost a response since this batch was scanned.
        // Let its watcher resume the durable request. The caller refreshes
        // its own pending filename and polls again without advancing either head.
        if previous.is_some_and(|head| filename <= head.source.as_str())
            || cursor.pending.as_ref().is_some_and(|pending| {
                pending.rendition != args.rendition_id || pending.source != filename
            })
        {
            return Ok(None);
        }
        let sequence = previous.map_or(args.sequence_start, |head| head.sequence);
        if self
            .scope
            .checkpoint
            .as_ref()
            .is_some_and(|checkpoint| checkpoint.waiting(&cursor, sequence))
        {
            return Ok(None);
        }
        let pts = previous.map_or(args.first_segment_pts, |head| head.pts);
        let next_da = cursor
            .next_da_sequence
            .checked_add(1)
            .ok_or_else(|| eyre!("DA sequence exhausted"))?;
        let next_media = sequence
            .checked_add(1)
            .ok_or_else(|| eyre!("media sequence exhausted"))?;
        let (manifest, envelope) = if let Some(pending) = &cursor.pending {
            eyre::ensure!(
                Path::new(&pending.artifact_root) == layout.root.canonicalize()?,
                "resume the pending publication with its original output root"
            );
            let request = &pending.request;
            eyre::ensure!(
                pending.summary.is_some() == summary_log.is_some(),
                "resume the pending publication with its original --summary-out setting"
            );
            if let (Some(expected), Some(log)) = (&pending.summary, &summary_log) {
                log.require_original(expected)?;
            }
            request
                .verify_signatures()
                .map_err(|error| eyre!("pending Taikai request authorization failed: {error}"))?;
            eyre::ensure!(
                (&request.owner, request.network_id) == (&config.account, config.network_id)
                    && request.lane_id == options.da.lane_id
                    && request.epoch == options.da.epoch
                    && request.sequence == cursor.next_da_sequence
                    && request.signatures.len() == 1
                    && &request.signatures[0].signer == config.key_pair.public_key(),
                "pending Taikai request differs from the journal"
            );
            // Reproduce the signed quote with the original rates even if this
            // process uses a different policy for newly signed segments.
            let manifest = DaManifestV1::decode_canonical(
                request
                    .norito_manifest
                    .as_deref()
                    .ok_or_else(|| eyre!("pending request lacks a manifest"))?,
            )?;
            let (canonical, envelope) =
                prepare_publication(request, manifest.issued_at_unix, &pending.rent)?;
            eyre::ensure!(
                canonical == manifest
                    && (
                        &envelope.event_id,
                        &envelope.stream_id,
                        &envelope.rendition_id
                    ) == (&options.event, &options.stream, &options.rendition)
                    && envelope.segment_sequence == sequence
                    && envelope.segment_start_pts.as_micros() == pts,
                "pending Taikai manifest differs from the journal or recorded rent policy"
            );
            (manifest, envelope)
        } else {
            // A rotating encoder may have already retired a filename discovered
            // in a previous scan. Only initial absence permits a rescan.
            let directory = OwnerDirectory::open(policy_output_parent(source))?;
            let Some(bytes) = directory.read_regular_optional(filename, DA_UPLOAD_MAX_BYTES)?
            else {
                return Ok(None);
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
                segment_sequence: sequence,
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
            // An invalid end timestamp must leave the journal available for
            // a corrected invocation, without reserving an impossible request.
            pts.checked_add(u64::from(media.segment_duration))
                .ok_or_else(|| eyre!("Taikai presentation timestamp exhausted"))?;
            let (request, manifest, envelope) =
                options.prepare(config, payload, &cursor, &media)?;
            cursor.pending = Some(Pending {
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
                summary: summary_log.as_ref().map(|log| log.position()).transpose()?,
                completed: Vec::new(),
            });
            self.save(&lock, &cursor)?;
            (manifest, envelope)
        };
        let request = &cursor
            .pending
            .as_ref()
            .ok_or_else(|| eyre!("missing pending request"))?
            .request;
        let duration = envelope.segment_duration.as_micros();
        let next_pts = pts
            .checked_add(u64::from(duration))
            .ok_or_else(|| eyre!("Taikai presentation timestamp exhausted"))?;
        let outputs = layout.allocate_paths(source, sequence, request.sequence);
        let paths = layout.allocate_da_paths(&outputs.slug);
        let instrument = &envelope.instrumentation;
        let summary = bundle_segment_with_envelope(
            &BundleRequest {
                payload_path: source,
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
                segment_sequence: sequence,
                segment_start_pts: pts,
                segment_duration: duration,
                wallclock_unix_ms: envelope.wallclock_unix_ms,
                ingest_latency_ms: instrument.encoder_to_ingest_latency_ms,
                live_edge_drift_ms: instrument.live_edge_drift_ms,
                ingest_node_id: instrument.ingest_node_id.clone(),
                extra_metadata: Some(envelope.metadata.clone()),
            },
            &envelope,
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
        write_output(&paths.manifest_json, &json::to_vec(&manifest)?)?;
        if args.stream_transaction_hash.is_some() {
            let ssm = request
                .metadata
                .items
                .iter()
                .find(|entry| entry.key == "taikai.ssm")
                .ok_or_else(|| eyre!("paid stream publication requires a signed segment"))?;
            write_output(&paths.ssm, &ssm.value)?;
        }
        let trm = request
            .metadata
            .items
            .iter()
            .find(|entry| entry.key == "taikai.trm");
        if let Some(trm) = trm {
            write_output(&paths.trm, &trm.value)?;
        }
        if cursor.pending()?.completed.is_empty() {
            write_request(&paths, request)?;
        }
        let has_trm = trm.is_some();
        let mirrors = self.finish_pins(
            &lock,
            &mut cursor,
            publishers,
            &paths,
            &outputs.slug,
            manifest.issued_at_unix,
        )?;
        let pending = cursor.pending()?;
        let request = &pending.request;
        let drift = instrument.live_edge_drift_ms.unwrap_or_default();
        let summary = IngestSummary {
            payload_path: Path::new(&pending.source_directory).join(&pending.source),
            bundle: summary,
            drift_ms: i128::from(drift),
            live_edge_drift_ms: drift,
            da_sequence: request.sequence,
            stream_transaction: args.stream_transaction_hash,
            da_request_path: paths.request,
            manifest_path: paths.manifest,
            manifest_json_path: paths.manifest_json,
            ssm_path: args.stream_transaction_hash.map(|_| paths.ssm),
            trm_path: has_trm.then_some(paths.trm),
            da_receipt_path: args.publish_da.then_some(paths.receipt),
            source_expires_at_unix: pending
                .completed
                .first()
                .map(|proof| proof.pin.source_deadline(manifest.issued_at_unix))
                .transpose()?,
            mirrors,
            slug: outputs.slug,
            manifest_hash: envelope.ingest.manifest_hash,
            storage_ticket: envelope.ingest.storage_ticket,
            sequence,
            segment_start_pts: pts,
            segment_duration: duration,
            wallclock_unix_ms: envelope.wallclock_unix_ms,
            ingest_latency_ms: instrument.encoder_to_ingest_latency_ms,
            ingest_node_id: instrument.ingest_node_id.clone(),
        };
        if let (Some(log), Some(position)) = (summary_log, &pending.summary) {
            log.write_entry(&summary, position)?;
        }
        let availability = request.retention_policy.storage_class.into();
        cursor.next_da_sequence = next_da;
        cursor.heads.insert(
            args.rendition_id.clone(),
            RenditionHead {
                source: filename.to_owned(),
                sequence: next_media,
                pts: next_pts,
                last_manifest: envelope.ingest.manifest_hash,
                last_car: envelope.ingest.car.clone(),
                availability,
            },
        );
        cursor.pending = None;
        self.save(&lock, &cursor)?;
        Ok(Some(summary))
    }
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

fn write_request(paths: &DaRequestPaths, request: &DaIngestRequest) -> Result<()> {
    write_output(&paths.request, &norito::to_bytes(request)?)?;
    write_output(&paths.request_json, &json::to_vec(request)?)
}

fn write_output(path: &Path, bytes: &[u8]) -> Result<()> {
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
