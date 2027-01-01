# Taikai Segment Envelope V1

_Implementation contract for live publication, signed media and window checkpoints._
Related roadmap item: **SNNet-13 Taikai mass-broadcast platform**

The Taikai Segment Envelope (TSE) is the canonical metadata record that binds a
live broadcast segment to its deterministic data availability artefacts and
playback descriptors. Publishers prepare one envelope per CMAF fragment per
rendition and sign its digest before submission. Torii reconstructs the
envelope and verifies the signed commitments before accepting the fragment.
Downstream consumers (gateways, SDKs,
analytics) rely on the envelope to stitch manifests, CAR archives, and
instrumentation without re-deriving ingest metadata.

The V1 envelope is implemented in `iroha_data_model::taikai` as
`TaikaiSegmentEnvelopeV1`, with supporting types exposed for event identifiers,
track metadata, codecs, and CAR pointers. All fields are encoded via Norito and
carry schema metadata for deterministic decoding across Rust, Swift, and JS
tooling.

## Field Breakdown

| Field | Type | Description |
| --- | --- | --- |
| `version` | `u16` | Envelope format version. V1 hard-codes this to `1`. |
| `event_id` | `TaikaiEventId` | Stable identifier for the broadcast (conference, launch, etc.). Uses the canonical `Name` syntax within the publisher’s stream. |
| `stream_id` | `TaikaiStreamId` | Logical feed within the event (e.g., `stage-a`, `backstage`, `sign-language`). |
| `rendition_id` | `TaikaiRenditionId` | CMAF ladder rung; one envelope is emitted for every rendition of the segment. |
| `track` | `TaikaiTrackMetadata` | Codec + bitrate metadata. `TaikaiCodec` enumerates supported codecs (`AvcHigh`, `HevcMain10`, `Av1Main`, `AacLc`, `Opus`) with a `Custom(String)` escape hatch. Optional resolution (`TaikaiResolution`) and channel layout (`TaikaiAudioLayout`) fields capture video and audio specifics. |
| `segment_sequence` | `u64` | Monotonic counter per rendition. Used for CAR index ordering and loss detection. |
| `segment_start_pts` | `SegmentTimestamp` | Presentation timestamp offset (microseconds since stream origin). Drives time-based indexes and player seeking. |
| `segment_duration` | `SegmentDuration` | Presentation duration (microseconds). Ensures manifests and CMAF chunk boundaries align. |
| `wallclock_unix_ms` | `u64` | Unix timestamp (milliseconds) when the segment left the encoder, establishing cross-region ordering for analytics. |
| `ingest` | `TaikaiIngestPointer` | Links to deterministic ingest artefacts: manifest hash (`BlobDigest`), storage ticket (`StorageTicketId`), chunk Merkle root (`BlobDigest`), chunk count, and the CAR pointer (`TaikaiCarPointer`). |
| `instrumentation` | `TaikaiInstrumentation` | Optional telemetry hints for latency, live-edge drift and ingest node identity. |
| `metadata` | `ExtraMetadata` | Further public entries of the ingest request, copied verbatim and therefore signed. |

### CAR Pointer

`TaikaiCarPointer` records the multibase DAG-CBOR CID (`cid_multibase`), the
canonical CARv2 file digest (`car_digest`, BLAKE3-256), and the concatenated
archive length in bytes (`car_size_bytes`). The ingest pipeline writes these
values once the manifest is sealed, ensuring every consumer derives identical
CAR commitments even when byte-streaming the archive.

### Instrumentation

`TaikaiInstrumentation` carries three optional hints.

- `encoder_to_ingest_latency_ms`: duration between encoder output and Torii
  ingest acceptance.
- `live_edge_drift_ms`: signed drift at ingest. Negative values indicate
  that the fragment is ahead of the live edge.
- `ingest_node_id`: identifier for the ingest worker that sealed the segment.

## Indices and Determinism

The ingest service derives two canonical keys from the envelope.

1. **Time index** — keyed by `(event_id, stream_id, rendition_id,
   segment_start_pts)` to drive fast range scans when a player resumes at `t`.
2. **CID index** — keyed by `(event_id, stream_id, rendition_id,
   ingest.car.cid_multibase)` for deterministic CAR lookups and provenance
   auditing.

The keys are local to the stream. Consumers that index multiple streams must
also scope lookups by the signed opening transaction hash, since publishers
can reuse event, stream and rendition names.

Helper types in `iroha_data_model::taikai` capture these keys explicitly:

- `TaikaiTimeIndexKey` stores the time-ordered tuple.
- `TaikaiCidIndexKey` stores the CAR lookup tuple.
- `TaikaiEnvelopeIndexes` bundles both keys.

`TaikaiSegmentEnvelopeV1::indexes()` returns the bundle so ingest code can
persist the indices without reassembling tuples manually.

### Required Ingest Metadata

For live publication, `/v1/da/ingest` requires the caller's canonical
`DaManifestV1` bytes in `norito_manifest`. Entries in `ExtraMetadata` use
UTF-8 strings except for the initialization segment and the two manifests
below. Add the manifests after preparing the DA manifest and before signing
the outer request.

| Key | Value | Notes |
| --- | --- | --- |
| `taikai.stream_transaction` | Canonical signed transaction hash from stream opening | Required for live ingest |
| `taikai.ssm` | Norito bytes of `TaikaiSegmentSigningManifestV1` | Required for every segment |
| `taikai.trm` | Norito bytes of `TaikaiRoutingManifestV1` | Only on the segment that closes a routing window |
| `taikai.event_id` | Event name (`Name` rules apply) | Required |
| `taikai.stream_id` | Stream identifier (`Name`) | Required |
| `taikai.rendition_id` | Rendition identifier (`Name`) | Required |
| `taikai.track.kind` | `video`, `audio`, or `data` | Required |
| `taikai.track.codec` | `avc-high`, `hevc-main10`, `av1-main`, `aac-lc`, `opus`, or `custom:<name>` | Required |
| `taikai.track.bitrate_kbps` | Average bitrate in kilobits per second | Required |
| `taikai.track.resolution` | `WIDTHxHEIGHT` (video only) | Required for video |
| `taikai.track.audio_layout` | `mono`, `stereo`, `5.1`, `7.1`, or `custom:<channels>` (audio only) | Required for audio |
| `taikai.segment.sequence` | Monotonic segment index (per rendition) | Required |
| `taikai.segment.start_pts` | Start PTS in microseconds | Required |
| `taikai.segment.duration` | Duration in microseconds | Required |
| `taikai.wallclock_unix_ms` | Finalisation wall-clock (Unix ms) | Required |
| `taikai.init_segment` | CMAF initialization segment, at most 64 KiB | Optional, needed to play the stream from an operator |
| `taikai.instrumentation.ingest_latency_ms` | Encoder→ingest latency (ms) | Optional |
| `taikai.instrumentation.live_edge_drift_ms` | Live-edge drift vs ingest arrival (ms; negative = ahead) | Optional |
| `taikai.instrumentation.ingest_node_id` | Ingest worker identifier | Optional |

`taikai.segment.sequence` and `DaIngestRequest.sequence` are intentionally
independent. The former orders one rendition; the latter is the replay nonce
for the whole `(lane_id, epoch)` request stream. Publishers must not force the
two counters to match, particularly when interleaving multiple renditions.

The CLI bundler emits the segment fields via `--ingest-metadata-out`.
The publishing watcher adds the opening reference and signs the media.

Prometheus exports `taikai_ingest_live_edge_drift_signed_ms` to retain the signed
drift reported in these fields. The histogram `taikai_ingest_live_edge_drift_ms`
continues to track absolute magnitudes for latency bucketing.

## Encoding Rules

- Norito encoding is mandatory (`application/norito+v1`). JSON helpers are
  provided for SDKs as part of the mandatory aggregate protocol model but must not be used for on-wire
  payloads.
- Persisted and on-wire envelopes use the canonical `norito::to_bytes` framing,
  including the Norito header that advertises decode flags. The complete
  framed envelope must fit in 256 KiB. The publisher checks this bound
  before reserving a shared DA sequence or replacing a bundle. Bare
  `Encode::encode` payload bytes are not a Taikai envelope artefact.
- `SegmentTimestamp` and `SegmentDuration` are microseconds. Tooling must avoid
  floating-point conversions to preserve determinism.
- `TaikaiTrackMetadata::average_bitrate_kbps` records the encoder target rate;
  rate-control telemetry belongs in the instrumentation struct.
- The `metadata` field reuses the DA `ExtraMetadata` container. A live
  fragment accepts public entries only.

## Opening and publishing a stream

Anyone can open a stream. The publisher signs one ordinary transaction with
`taikai.event_id` and `taikai.stream_id` as JSON strings and `taikai.lane_id`
as an unsigned JSON integer. The CLI uses a log instruction. Torii verifies
the successful execution and positive Nexus fee receipt against the signed
transaction and committed height. A rejected call, a zero fee or a hash
without authenticated history grants no rights. The ordinary signed fee
intent determines who settles the charge, including sponsored payment.

The full transaction hash identifies the stream. Event and stream names can
repeat across publishers. Opening needs no producer roster, council signature,
GAR or SoraNS registration. A publisher cannot use this path to claim a
global registry alias. The transaction authority, signed request owner, HTTP
principal and signing manifest publisher must agree.

1. Prepare the canonical manifest, ticket and envelope with
   `sorafs_car::taikai_publication::prepare_publication`. Fixed-width DA chunks
   determine the PoR root and chunk count. The SF-1 CAR has its own boundaries.
2. Sign the SSM over the stream reference and exact commitments. Sign the DA
   request after inserting the SSM and any closing TRM. Multipart uploads
   carry the same transaction hash on each part and again on completion.
3. Authenticate the operator receipt and sign the returned pin scope and
   commitment digest. Resubmit the same content with these witnesses.
   `published` confirms the local pin. Independent custody requires separate
   replication and readback evidence.

Send the first fragment to an operator within `stream_idle_secs` (one day by default)
after opening the stream, and do not leave longer pauses than that. The operator closes
an idle stream and answers HTTP 410 from then on. A new opening starts a new stream.

The per-stream DA sequence begins at zero. The replay epoch uses the low
56 bits of the first eight hash bytes interpreted little-endian and a high
byte of `0xfa`. Torii reserves this range for stream cursors. The prefix
confers no authority. Every request verifies the full hash. Keep the same
journal across restarts and all renditions of a stream.

## Bundler CLI

`iroha_cli` now ships a deterministic bundler for Taikai segments:

```shell
iroha app taikai bundle \
  --payload segment_0042.m4s \
  --car-out segment_0042.car \
  --envelope-out segment_0042.to \
  --indexes-out segment_0042.indexes.json \
  --ingest-metadata-out segment_0042.da.json \
  --event-id "global-keynote" \
  --stream-id "stage-a" \
  --rendition-id "1080p" \
  --track-kind video \
  --codec av1-main \
  --bitrate-kbps 8000 \
  --resolution 1920x1080 \
  --segment-sequence 42 \
  --segment-start-pts 3600000 \
  --segment-duration 2000000 \
  --wallclock-unix-ms 1702560000000 \
  --manifest-hash <64-hex> \
  --storage-ticket <64-hex>
```

The command:

- Plans and writes a CARv2 archive (pragma, header, payload, index).
- Computes the CAR digest/CID and fills a `TaikaiCarPointer`.
- Derives chunk count and PoR chunk root from the payload before populating
  `TaikaiIngestPointer`.
- Emits a Norito-encoded envelope to `--envelope-out`.
- Optionally renders the JSON `TaikaiEnvelopeIndexes` bundle to `--indexes-out`.
- Optionally renders the ingest metadata map to `--ingest-metadata-out`, matching
  the keys documented above so the `/v1/da/ingest` request can reuse it.
- When using the standalone `taikai_car` binary you can also pass
  `--summary-out <path>` to capture a JSON summary (ingest fields, track
  metadata, CAR/Chunk digests, time/CID indexes, and output paths) for
  automation bundles.
- Use `--car-in <path>` in place of `--payload` to rehydrate metadata from an
  existing CAR archive without re-emitting the payload. Pair it with
  `--summary-in <summary.json>` (a `--summary-out` file, an array entry, or an
  NDJSON line from the ingest watcher) to seed ingest/track fields; `--summary-entry`
  selects the array or NDJSON index when multiple rows are present.

Instrumentation knobs (`--ingest-latency-ms`, `--ingest-node-id`) and the
`--metadata-json` flag let publishers attach telemetry or metadata without
recompiling the payload.

The `sorafs_cli` packaging helper mirrors the bundler so operators that already
depend on the SoraFS toolkit can reuse the same arguments without installing
`iroha_cli`:

```shell
sorafs_cli taikai bundle \
  --payload segment_0042.m4s \
  --car-out segment_0042.car \
  --envelope-out segment_0042.to \
  --indexes-out segment_0042.indexes.json \
  --ingest-metadata-out segment_0042.da.json \
  --summary-out segment_0042.summary.json \
  --event-id "global-keynote" \
  --stream-id "stage-a" \
  --rendition-id "1080p" \
  --track-kind video \
  --codec av1-main \
  --bitrate-kbps 8000 \
  --resolution 1920x1080 \
  --segment-sequence 42 \
  --segment-start-pts 3600000 \
  --segment-duration 2000000 \
  --wallclock-unix-ms 1702560000000 \
  --manifest-hash <64-hex> \
  --storage-ticket <64-hex>
```

This command emits the same CAR/envelope/index/ingest bundles and supports the
optional `--summary-out` JSON for automation evidence.

For build systems that do not want to pull in the full `iroha_cli` toolchain,
the `sorafs_car` crate now exposes a standalone `taikai_car` binary that wraps
the same bundling logic:

```shell
taikai_car \
  --payload segment_0042.m4s \
  --car-out segment_0042.car \
  --envelope-out segment_0042.to \
  --indexes-out segment_0042.indexes.json \
  --ingest-metadata-out segment_0042.da.json \
  --summary-out segment_0042.summary.json \
  --event-id "global-keynote" \
  --stream-id "stage-a" \
  --rendition-id "1080p" \
  --track-kind video \
  --codec av1-main \
  --bitrate-kbps 8000 \
  --resolution 1920x1080 \
  --segment-sequence 42 \
  --segment-start-pts 3600000 \
  --segment-duration 2000000 \
  --wallclock-unix-ms 1702560000000 \
  --manifest-hash <64-hex> \
  --storage-ticket <64-hex>
```

Rehydrating from a stored CAR (no CMAF fragment required):

```shell
taikai_car \
  --car-in segment_0042.car \
  --car-out ./rehydrated/segment_0042.car \
  --envelope-out ./rehydrated/segment_0042.to \
  --indexes-out ./rehydrated/segment_0042.indexes.json \
  --ingest-metadata-out ./rehydrated/segment_0042.ingest.json \
  --summary-in ./artifacts/segment_0042.summary.json
```

In the rehydration path `--summary-in` carries all ingest/track fields, so only
the CAR and output paths are required on the command line.

Both commands emit identical CAR archives, envelopes, and metadata bundles, so
publishers can pick whichever binary aligns with their deployment environment.

### Torii Integration

When `blob_class = TaikaiSegment`, Torii builds the segment envelope and index
bundle again during ingest and compares them with the signed commitments. The artefacts are spooled under
`config.da_ingest.manifest_store_dir/taikai/` using filenames of the form

```
taikai-envelope-<lane>-<epoch>-<sequence>-<storage_ticket>-<fingerprint>.norito
taikai-indexes-<lane>-<epoch>-<sequence>-<storage_ticket>-<fingerprint>.json
taikai-ssm-<lane>-<epoch>-<sequence>-<storage_ticket>-<fingerprint>.norito
taikai-trm-<lane>-<epoch>-<sequence>-<storage_ticket>-<fingerprint>.norito
```

These files mirror the manifest/PDP spool and provide the inputs required by
the SoraNS anchor service; the SSM file contains the Norito-encoded
`TaikaiSegmentSigningManifestV1` (including the opening transaction reference) that was verified
during admission, and the optional TRM file persists the
`TaikaiRoutingManifestV1` window when publishers provide `taikai.trm`
metadata. Configure Torii with `torii.da_ingest.taikai_anchor` (`endpoint`,
optional `api_token`, pinned Ed25519 `receipt_public_key`,
`poll_interval_secs`, and non-zero `request_timeout_secs`) to enable the
background uploader that periodically scans the spool and POSTs Taikai payloads
to the anchor endpoint. Production endpoints must use HTTPS; plain HTTP is
accepted only for loopback hosts. The worker does not follow redirects and the
request timeout covers both upload and receipt download.

#### Anchor request and delivery order

Torii sends a JSON object with `base_id`, `envelope_base64`, `indexes` and
`ssm_base64`. A checkpoint also carries `trm_base64`, `lineage_hint` and
`window_seal` together. Binary fields use padded standard Base64 of the exact
framed Norito bytes. The maximum encoded request is 16 MiB. `base_id` is the
spool identifier encoded in lowercase hexadecimal with hyphens separating
the DA lane (8 digits), epoch (16), DA sequence (16), storage ticket (64)
and replay fingerprint (64). The receiver reads this identifier directly from
the POST body. Media sequence numbers have a separate scope.

The durable `taikai-ready-<base_id>.ok` marker contains exactly
`fragment-v1\n` or `window-v1\n` (one final LF). A checkpoint missing its
TRM or lineage hint stays pending even if both files disappear. Before
posting, the worker verifies the signed envelope and checks that the
matching pin recovery pointer has been durably cleared. This keeps
acknowledgement cleanup from retiring files still needed for recovery.

At each poll the worker selects ready envelopes in ascending `base_id` order
up to the highest identifier observed on the first scan. It selects up to
1,024 filenames per scan and processes pages of 16. Up to eight bodies
can be prepared while eight are in delivery. Only one checkpoint POST may
be in flight. Independent fragments may complete out of order. Failed
candidates remain eligible for the next poll while later pages continue.
Responses outside HTTP 2xx fail delivery, including redirects.

#### Signed anchor acknowledgement contract

An HTTP success status is transport evidence only. The anchor must return a
bounded JSON `TaikaiAnchorReceiptV1` whose signed body contains:

| Field | Required value |
| --- | --- |
| `schema` | Exact `iroha.taikai.anchor-receipt.v1`. |
| `version` | `1`. |
| `base_id` | The canonical five-field spool identifier from the upload. |
| `request_digest` | BLAKE3 digest of the exact JSON request bytes received. |
| `acknowledged_unix_secs` | Non-zero time at which durable acceptance completed. |
| `signature` | Ed25519 signature over the complete receipt body, verifiable with the configured `receipt_public_key`. |

The receiver must durably commit both the exact request identity and the anchor
state it represents before signing or returning the receipt. Retries for the
same `(base_id, request_digest)` must return the original, byte-identical
canonical receipt, including the original acknowledgement time. Reusing a
`base_id` with a different request digest is a conflict and must fail without a
success receipt. This makes retries idempotent and prevents a successful HTTP
response from acknowledging content that was not durably accepted.

Torii captures the exact request as
`taikai-anchor-request-<base_id>.json`, verifies every returned field and the
pinned signature, then durably creates the no-clobber
`taikai-anchor-<base_id>.ok` receipt before retiring the source envelope and
companions. Restart and retention scans repeat the same verification against
the request capture. Empty bodies, status-only replies, legacy timestamp
markers, mismatched IDs or digests, wrong signers, and malformed receipts never
count as delivery. The worker quarantines invalid, readable markers as
`taikai-anchor-<filename_digest>.invalid-<marker_digest>` using lowercase
BLAKE3 digests of the complete file name and contents. The source upload
remains pending and the scan continues with other entries. For retired
uploads Torii retains the newest 64 verified receipt and request pairs by
`(acknowledged_unix_secs, base_id)`.

## Consumer Expectations

- Canonically verify the CAR container and require its digest, size, CID, chunk
  root, and chunk count to match the envelope before promoting a segment to
  viewers. Also require `ingest.manifest_hash` to match the advertised manifest.
- Use `segment_sequence` and timestamp fields to detect gaps. Missing sequence
  numbers MUST trigger repair logic before continuing playback.
- Leverage `instrumentation` for observability dashboards (latency, ingest
  saturation). Missing instrumentation should not block playback.

## Manifest Extensions: TRM & SSM

The segment envelope captures a single CMAF fragment. Operators and SoraNS need
a higher-level manifest describing how those fragments are routed, replicated,
and cryptographically attested. Two Norito structures extend the envelope
surface:

1. **TRM — Taikai Routing Manifest V1**
2. **SSM — Taikai Segment Signing Manifest V1**

TRM describes how a stream/rendition window is anchored inside SoraNS, while SSM
turns each envelope into a signed attestation that Torii admission and gateways
can verify before delivering segments.

### Taikai Routing Manifest (TRM)

| Field | Type | Description |
| --- | --- | --- |
| `version` | `u16` | TRM format version (`1`). |
| `event_id` | `TaikaiEventId` | Matches the segment envelope event. |
| `stream_id` | `TaikaiStreamId` | Logical stream (`stage-a`, `sign-language`, etc.). |
| `segment_window` | `SegmentWindow` (`first` \| `last`) | Inclusive sequence range covered by this manifest. |
| `renditions` | `Vec<TaikaiRenditionRouteV1>` | Per-rendition routing records (see below). |
| `alias_binding` | `TaikaiAliasBinding` | Stream-local routing identity derived from the opening transaction. |

`TaikaiRenditionRouteV1` entries carry:

| Field | Type | Description |
| --- | --- | --- |
| `rendition_id` | `TaikaiRenditionId` | Ladder rung identifier. |
| `latest_manifest_hash` | `BlobDigest` | Hash from the most recent `DaManifestV1`. |
| `latest_car` | `TaikaiCarPointer` | CAR digest/CID stamp for the active segment window. |
| `availability_class` | `TaikaiAvailabilityClass` | `Hot`, `Warm`, or `Cold` replication policy. |
| `ssm_range` | `RangeInclusive<u64>` | Segment sequences for which SSMs must be available. |

`TaikaiStreamBindingV1::alias_binding()` sets the namespace to `taikai`,
the name to the lowercase hex transaction hash, and the proof bytes to the
raw hash. These fields scope the lineage and media slots. The fee receipt
comes from committed execution history.

#### Validation rules

Before Torii admits a TRM, the data-model enforces the following invariants:

- The manifest `segment_window` must be well-ordered (`start <= end`).
- A `segment_window` must cover at most 120 sequence numbers, inclusive, and
  `end_sequence` must be less than `u64::MAX`. The terminal value is reserved
  so every accepted window has a possible successor; neither a terminal nor an
  oversized window can monopolise an alias lineage indefinitely.
- Every rendition’s `ssm_range` must also be well-ordered **and** lie within
  the manifest window. A rendition that advertises `ssm_range` slices outside
  of the manifest window fails validation and is rejected before any alias or
  CAR state mutates.
- Rendition identifiers must be unique inside a manifest; duplicate
  `rendition_id` entries are treated as programmer errors so operators cannot
  accidentally override routes.

These checks run via `TaikaiSegmentWindow::validate()` and
`TaikaiRoutingManifestV1::validate()`, giving CLI/SDK tooling the same safety
rails as the runtime. When manifests fail validation, the CLI surfaces
actionable errors and Torii logs the offending rendition/window pair so
publishers can correct their automation before retrying.

#### Sealed routing windows

Torii records one immutable, pin-authorized media slot at
`taikai/window-slots/<position>/<slot>.json`. Both digests use lowercase
hexadecimal. Each position groups up to 32 renditions of one media sequence.
Writers stage files separately in `taikai/window-staging/<stripe>`, keyed
by the first byte of the slot digest. An interrupted write can leave one
temporary file per stripe. The next writer reconciles it under the stripe
lock before publishing. An exact replay succeeds. A different envelope for the same slot
fails even if the DA replay coordinates changed. Each record is bounded to
1 KiB. A committed checkpoint closes all media sequences through its
inclusive end for that stream, including across restarts and changes in
rendition names. The replay boundary lives in the durable lineage record.

After validating the signed checkpoint acknowledgement against the exact
captured request, Torii checks the local lineage and retires only slots
matching records in the acknowledged seal. Torii then removes the empty
position directories. Interrupted removal can resume with missing slots or
positions. A fragment acknowledgement alone never retires a slot.
Streams without checkpoints retain individual slot evidence.

Each confirmed pin also has a 32-byte digest under
`taikai-published/<storage_ticket>`. It commits to the exact Norito pin
scope and the BLAKE3 digests of the SSM and any TRM, using BLAKE3
derive-key context `iroha.taikai.published-pin.v1`. A verified retry
can recover the result after checkpoint cleanup without recreating a
slot. The storage charge of the fragment covers this record. Reclamation
removes it only after finalized chain time reaches the lease deadline and
no reader or writer holds the source.

A closing TRM must contain 1–32 distinct renditions. Torii requires one
slot for every sequence in every advertised `ssm_range`. The union of the
ranges must cover the manifest window. Every slot already published at a
position in the window must appear in the corresponding rendition's range.
Torii repeats this check under the stream lock before closing the window.
A pending proposal alone does not occupy a slot. Each route's last slot must match
both `latest_manifest_hash` and `latest_car`. The submitting segment ends
its route and the manifest window. During admission Torii may use that
segment in memory for its own slot. Missing predecessors prevent lineage
advancement and the publisher can retry once they are pinned. The anchor
worker reconstructs the window exclusively from durable slots, including
the closing segment, before posting.

Torii checks coverage and installs the publisher's signed pin intent under
the same stream lock. A late signature for a closed window returns HTTP 409
without installing the intent. Before installation Torii writes one recovery
pointer at `taikai/pending-pins/<opening-hash>`. The filename uses the full
lowercase transaction hash. The file holds the 172 ASCII bytes of the
artifact base ID. Torii removes it after writing the anchor readiness marker.

At startup and before processing the next authenticated ingest on the stream,
Torii checks the pointer against the signed operator assignment, receipt and
full opening hash. If installation never wrote the intent, Torii drops the
pointer and leaves the proposal unconfirmed. Otherwise Torii verifies the
publisher's request and pin signatures, rechecks retained shards and resumes
publication. Damaged evidence stops recovery. After finalized retirement,
recovery can finish historical routing and anchor delivery without restoring
shards or the local pin confirmation.

`window_seal` contains `version` (1), `trm_hash`, `root`, and `records`.
Each array element contains a `digest` and a `record` object with `slot`,
`rendition`, `sequence`, `envelope_hash`, `manifest_hash`, and `car`
(`TaikaiCarPointer`). Digest fields use the Norito JSON encoding of
`BlobDigest`. The hashes of the TRM and envelope are BLAKE3 over their
canonical framed Norito bytes. To reproduce the commitments, concatenate
the following binary inputs in order, using raw 32-byte digests, unsigned
64-bit little-endian integers and BLAKE3 derive-key mode with the indicated
context strings.

| Commitment | Context | Input |
| --- | --- | --- |
| Local position | `iroha.taikai.media-position.v1` | Alias namespace, alias name, event and stream, each a byte length followed by UTF-8 bytes, then media sequence. |
| `slot` | `iroha.taikai.media-slot.v1` | Alias namespace, alias name, event, stream and rendition, each a byte length followed by UTF-8 bytes, then media sequence. |
| `digest` | `iroha.taikai.media-record.v1` | Slot, envelope hash, manifest hash, CAR digest, CAR size in bytes and the UTF-8 multibase CID. |
| `root` | `iroha.taikai.window-seal.v1` | TRM hash followed by record digests in ascending rendition identifier order and then ascending media sequence order. |

The receiver can recompute the slot identities, coverage, heads and root
from the TRM and seal. The signed acknowledgement binds the exact POST
bytes, including this index. Playback still requires independent retrieval
and verification of the referenced media.

### Alias rotation telemetry

Every accepted TRM updates telemetry, so operators can follow the windows of a
stream without reading the spool:

- `taikai_trm_alias_rotations_total{cluster,event,stream,alias_namespace,alias_name}`
  increments whenever `/v1/da/ingest` accepts a routing manifest.
- The Torii `/status` payload has a `taikai_alias_rotations` array
  containing `{cluster,event,stream,alias_namespace,alias_name,
  window_start_sequence,window_end_sequence,manifest_digest_hex,rotations_total,
  last_updated_unix}` entries keyed by (cluster,event,stream).

### Lineage hints & duplicate guarding

Torii persists a lineage ledger for every alias under
`config.da_ingest.manifest_store_dir/taikai/` using files named
`taikai-trm-state-<alias_slug>.json`. Each record captures the alias namespace,
alias name, last `segment_window`, manifest digest, and the time the manifest
was accepted. When `/v1/da/ingest` receives a TRM for a given alias it loads the
cached record. The first window starts at zero. Every new window must begin
one sequence after the previous end. A previously accepted digest cannot
advance the lineage a second time.

Each queued checkpoint includes a lineage hint stored at
`taikai-lineage-<lane>-<epoch>-<sequence>-<storage_ticket>-<fingerprint>.json`.
The anchor worker reads this file and adds a `lineage_hint` object to the POST
payload alongside the routing manifest and window seal.
The hint has the shape:

```json
{
  "version": 1,
  "alias_namespace": "taikai",
  "alias_name": "73146e3619ea586c24b5ce715debb09342d3fd31267e14534ffd03886620dd89",
  "previous_manifest_digest_hex": "cafebabe...",
  "previous_window_start_sequence": 1201,
  "previous_window_end_sequence": 1320,
  "previous_updated_unix": 1735168000
}
```

When an alias has no prior TRM the `previous_*` fields are `null`. Anchors and
monitoring tools can use this hint to confirm that windows are rolling forward
and to reconcile the routing manifest history without re-reading the lineage
ledger.

The hint and the ledger belong to the retained evidence of a fragment. Torii removes
them with the fragment, or with the stream. A deployment that has to keep them longer
configures an anchor, which receives both and acknowledges them.

#### Dashboards

`dashboards/grafana/taikai_viewer.json` has an **Alias rotations (last 5m)** panel with
`event` and `alias` variables. It plots `increase(taikai_trm_alias_rotations_total[5m])`.
A stream with checkpoints that shows no rotation for longer than one window has a
rendition that is behind.

### Segment Signing Manifest (SSM)

| Field | Type | Description |
| --- | --- | --- |
| `version` | `u16` | SSM format version (`1`). |
| `segment_envelope_hash` | `BlobDigest` | BLAKE3 digest of the Norito-encoded envelope payload. |
| `manifest_hash` | `BlobDigest` | Canonical `DaManifestV1` hash referenced by the envelope. |
| `car_digest` | `BlobDigest` | CAR digest derived from `TaikaiCarPointer`. |
| `publisher_account` | `AccountId` | Account responsible for this broadcast window. |
| `publisher_key` | `PublicKey` | Key used to sign the SSM. |
| `signature` | `SignatureOf<TaikaiSegmentSigningBodyV1>` | Detached signature covering the fields above. |
| `signed_unix_ms` | `u64` | Non-zero millisecond timestamp when the signature was produced. |
| `segment_sequence` | `u64` | Per-rendition sequence authenticated by the signature. |
| `stream` | `TaikaiStreamBindingV1` | Full signed transaction hash of the paid stream opening. |

The signature covers every body field. The publisher supplies the exact
Norito-encoded manifest, including a positive issuance time. Torii rebuilds
its commitments and verifies the publisher and envelope before assigning
a replay identity. The outer request also authenticates the optional TRM.
Only the producer can close a window. Torii checks coverage before accepting
the request and persists a media slot only after pin authorization.

### Live publication and storage

The local media quote is the configured GiB-month rate multiplied by actual
bytes and the greater of hot and cold retention seconds, divided by
`2^30 × 30 × 86400`. Round upward once to the smallest XOR unit. The quote
describes storage cost. It creates no extra stream opening fee. Generic DA
keeps its own rent and producer admission rules. Live media never enters the
generic block proposal queue through this endpoint.

The same opening authorizes the same producer to present identical signed
fragments to multiple Torii operators. Before signing a pin, the producer
checks the trusted receipt key and reproduces the payload commitments. The
ticket, stripe layout, rent and retention in the receipt must agree with the
canonical manifest in the signed request. Each operator's signature enters
its commitment digest, so each pin requires its own producer witness. A
mirror receipt acknowledges local custody at that endpoint. It does not
prove external provider replication.

Torii stamps additional DA metadata during ingest so downstream DA and proof
pipelines can react deterministically:

- `taikai.availability_class` — `hot`/`warm`/`cold` derived from the TRM (or the enforced storage class when no TRM is present) so retention overrides remain explicit in the manifest.
- `da.proof.tier` — PDP/PoTR tier bound to the enforced storage class, letting proof schedulers and dashboards classify Taikai blobs correctly.

Torii rejects Taikai submissions whose `da.proof.tier` no longer matches the
enforced retention class, ensuring PDP/PoTR schedulers consume authenticated
metadata only.

### Readback

Torii lists and serves the published fragments that it still retains. Both routes are
public, bounded by the ordinary application rate limits, and return Norito bytes. The
types are in `iroha_torii_shared::da::taikai`.

| Request | Response |
| --- | --- |
| `GET /v1/taikai/streams/{transaction}/fragments?from=N&limit=K` | `TaikaiFragmentPageV1` with the first retained DA sequence, the `head` after the last one, the sequence to ask for `next`, and up to 64 fragments. Each has its DA manifest, envelope and SSM. |
| `GET /v1/taikai/streams/{transaction}/fragments/{sequence}/shards/{index}` | One data or parity shard. |

A page is a hint and carries no authority of its own. A viewer that asks an operator for
a stream it does not have gets an empty page.

## Verification boundaries

`taikai_viewer` checks a signed presentation against a pinned publisher key and stream
transaction hash. It takes the media from Torii operators or from local files.

With `--operator`, it follows the fragment lists of all given operators. It accepts a
fragment only with a valid SSM of the pinned publisher over the exact manifest, envelope
and stream, and every shard only if it matches its commitment in that manifest. It asks
the operator that has answered best first, and a second one when a shard is late or
wrong. Any mix of data and parity shards that is large enough restores the fragment. An
operator can withhold media, but it cannot alter or add any.

With `--segment`, it verifies each manifest, envelope, signature and CAR, including any
supplied replacement CAR, before publishing HLS output. With `shards=DIR`, a missing or
invalid CAR triggers recovery from a private Torii source copy. The 32-byte
`manifest.blake3` marker must equal the authenticated manifest digest. The viewer reads
only bounded shard names from that inventory. It verifies or reconstructs the data
against the chunk commitments, payload hash and PoR root, then checks the rebuilt CAR
against the signed envelope. Recovery never modifies the source or the primary CAR.

The initialization segment comes from the signed envelope. `--init` can pin it
separately. A track whose initialization segment or clock changes continues after an HLS
discontinuity. In live playback all tracks list the same fragments, and a missing one is
an explicit gap. A recording must be complete unless `--allow-gaps` accepts missing
fragments, which it then lists as gaps.

None of this establishes that the opening was paid, that it is final, or that copies are
independent of each other. Every fragment must belong to the one event and stream of the
pinned opening. The viewer checks staged bytes and file identity before publication. A
failed batch restores earlier outputs only while they still match the published files.
Use a dedicated output directory with a single writer.
