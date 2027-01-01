<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Taikai Publisher Sample (SN13-F)

This example bootstraps roadmap task **SN13-F — Publisher SDK/CLI** by
demonstrating how to bundle a Taikai segment with the standalone
`taikai_car` binary (or the equivalent `sorafs_cli taikai bundle` command).
It ships a deterministic payload, Norito metadata, and a Python helper that
stitches the CLI arguments together so media teams can
reproduce the workflow without wiring up the full ingest pipeline.

The sample lives outside the Cargo workspace to avoid pulling extra crates into
`Cargo.toml`. Tests in `crates/sorafs_car/tests/taikai_car_cli.rs` exercise the
same assets to keep this directory verified during `cargo test`.

## Prerequisites

- Rust toolchain capable of building `sorafs_car`.
- A Taikai bundler CLI: either the standalone `taikai_car` binary in `PATH`
  (or `TAIKAI_CAR_BIN=/path/to/taikai_car`) or the `sorafs_cli taikai bundle`
  command from the SoraFS toolkit.
- Python 3.8+ for the helper script.

Build the CLI once:

```bash
cargo build -p sorafs_car --features cli,dev-tools --bin taikai_car
export PATH="$(pwd -P)/target/debug:$PATH"
```

## Bundle the sample segment

```bash
cd sdk/examples/taikai_publisher
python3 bundle_sample.py --config sample_config.json --config sample_config_720p.json --print-command
```

Output artefacts land under `artifacts/sample_run/`:

| File | Description |
|------|-------------|
| `sample_segment_0001.car` | Deterministic CARv2 archive containing the mock payload. |
| `sample_segment_0001.norito` | Norito-encoded `TaikaiSegmentEnvelopeV1`. |
| `sample_segment_0001.indexes.json` | JSON time/CID index bundle consumed by anchors. |
| `sample_segment_0001.ingest.json` | Public media descriptors for preparing an ingest request. The fixture has no paid stream or signing manifest. |
| `sample_segment_0001.summary.json` | Bundle summary with separate CAR digest, DA chunk geometry, ingest fields and output paths. |

The sample prints the ingest fields from each completed bundle summary. The
`--summary-json` option aggregates the complete summaries into a JSON array
usable with `--summary-in` and `--summary-entry`. The offline DA source width
defaults to 262144 bytes. Set `ingest.da_chunk_size` in the sample config or
pass `--da-chunk-size` to the bundler for another DA profile. The SF-1 CAR
chunk boundaries are independent of this value.

## Configuration files

- [`sample_config.json`](./sample_config.json) — declarative parameters passed to
  `taikai_car` (event/stream IDs, codec, manifest hash, etc.). Paths are
  relative to this directory so the config remains portable.
- [`fixtures/sample_segment_0001.m4s`](./fixtures/sample_segment_0001.m4s) —
  deterministic placeholder payload.
- [`sample_config_720p.json`](./sample_config_720p.json) — alternate ladder rung
  used to prove multi-config automation in tests.
- [`sample_config_audio.json`](./sample_config_audio.json) — stereo audio config
  that drives the same helper/CLI path while exercising the audio layout
  surfaces (`--track-kind audio --audio-layout stereo`).
- [`fixtures/sample_segment_audio_0001.m4s`](./fixtures/sample_segment_audio_0001.m4s) —
  deterministic payload paired with the audio config.
- [`fixtures/sample_metadata.json`](./fixtures/sample_metadata.json) — optional
  Norito metadata file referenced via `--metadata-json`.

Adjust the JSON config to point at real CMAF fragments or alternate ladder
settings. The helper automatically derives output filenames and keeps the CLI
arguments in sync with the config.

## Automation hook-up

CI/unattended environments can invoke the helper directly:

```bash
python3 bundle_sample.py \
  --config sample_config.json \
  --out-dir artifacts/taikai-run \
  --taikai-car taikai_car
```

Because the integration test imports the same assets, any future change to this
directory must be reflected in the test to keep the roadmap deliverable
deterministic.

## Bundle multiple ladder rungs

To exercise SN13-F’s multi-rendition automation path, pass multiple `--config`
arguments. The script now iterates over every config, prints a per-bundle
summary, and can emit an aggregate manifest via `--summary-json`:

```bash
python3 bundle_sample.py \
  --config sample_config.json \
  --config sample_config_720p.json \
  --config sample_config_audio.json \
  --summary-json artifacts/taikai-run/summary.json \
  --out-dir artifacts/taikai-run \
  --taikai-car taikai_car
```

The repository ships `sample_config.json` (1080p),
`sample_config_720p.json` (720p), and `sample_config_audio.json`
(`audio-stereo`) so publishers can rehearse ladder + audio workflows without
duplicating payload definitions. Each config uses a distinct CMAF fixture so
output filenames remain stable across runs. The helper loads every config and
preflights all input/output paths before invoking the bundler; configurations
whose payload stems would target the same output are rejected instead of
silently overwriting an earlier rung. Aggregate summaries are published
atomically and must not alias an input or bundle artifact.

## Rehydrate from a stored CAR

If the CMAF fragment has been deleted but you still have the CAR archive and
summary output, regenerate the envelope/index/ingest artefacts without
re-bundling the payload:

```bash
taikai_car \
  --car-in artifacts/sample_run/sample_segment_0001.car \
  --car-out artifacts/taikai-regenerated/sample_segment_0001.car \
  --envelope-out artifacts/taikai-regenerated/sample_segment_0001.norito \
  --indexes-out artifacts/taikai-regenerated/sample_segment_0001.indexes.json \
  --ingest-metadata-out artifacts/taikai-regenerated/sample_segment_0001.ingest.json \
  --metadata-json fixtures/sample_metadata.json \
  --summary-in artifacts/sample_run/sample_segment_0001.summary.json
```

When the summary contains multiple entries (arrays or NDJSON), pass
`--summary-entry <index>` to pick the correct bundle record.
Supply the original extra metadata alongside the summary when present.

## Offline consistency and synthetic telemetry

Run this after bundling both video samples. Unpinned mode checks each
envelope against the canonical archive and independently reproduces the DA
root and count. This mode reports `offline_fixture` in the summary. The mock
media and operator-supplied observations are for exercising dashboards.

```bash
cargo build -p sorafs_orchestrator --features cli-orchestrator,dev-tools --bin taikai_viewer
taikai_viewer \
  --segment envelope=artifacts/sample_run/sample_segment_0001.norito,car=artifacts/sample_run/sample_segment_0001.car \
  --segment envelope=artifacts/sample_run/sample_segment_0001_720p.norito,car=artifacts/sample_run/sample_segment_0001_720p.car \
  --cluster demo \
  --lane lane-main \
  --rebuffer-events 1 \
  --pq-health 95 \
  --metrics-out artifacts/taikai_viewer.prom \
  --summary-out artifacts/taikai_viewer_summary.json
```

Use `--cek-receipt PATH` to exercise CEK receipt parsing. The measured local
file read time, optional `--cek-fetch-ms` override, `--pq-health`, `--alert`
and `--rebuffer-events` are fixture inputs.

## Encode a short CMAF ladder

The optional `encode_cmaf.py` smoke test needs FFmpeg with libx264 and the
Python `blake3` package from `scripts/requirements.txt`. Choose a new output
directory for each run. The script defaults to three pairs of two-second
fragments. Set `--segments` between 1 and 300 for other capture lengths.

```bash
python3 encode_cmaf.py --test-pattern --out-dir artifacts/taikai-camera
```

Replace `--test-pattern` with `--input FILE` or an SRT or RTMP source URL
supported by the installed FFmpeg. Use sources appropriate for a visible
process argument. Both video tracks use H.264 High, 30 fps and closed GOPs.
The script stages complete pairs, checks playlist timing, and renames each
closed fragment into its watcher directory in sequence. A short tail is
rejected. It prints a BLAKE3 initialization pin for each track. Retain the
pins separately from the fragment transport.

Run one `iroha app taikai ingest watch` per source with shared event, stream,
opening hash and DA journal directory. Give each rendition its own output
root. Use `--track-kind video --codec avc-high --segment-duration 2000000`,
the default first sequence and PTS, and the following arguments.

| `--source-dir` | `--rendition-id` | `--resolution` | `--bitrate-kbps` |
|---|---|---|---|
| `artifacts/taikai-camera/720p` | `720p` | `1280x720` | `4000` |
| `artifacts/taikai-camera/480p` | `480p` | `854x480` | `2000` |

This sample captures video only. Publishing and Torii receipt verification
remain separate operations.

## Check local Torii retention capacity

From the repository root, give `scripts/taikai_capacity.py` one representative
DA manifest per rendition. Use the watcher summary's `da_manifest_json` paths
with `--manifest 720p=FILE --manifest 480p=FILE`. The planner reads the
retention policy and all ordered data and parity chunk lengths. It assumes
trusted inputs. The example below supplies the same lengths explicitly from
the first two-second pair of an FFmpeg run.

```bash
ladder=(
  --streams 30 --segment-duration-us 2000000
  --chunks 720p=262144,262144,262144,262144,37849,262144,262144
  --chunks 480p=262144,198352,262144,262144
)
python3 scripts/taikai_capacity.py "${ladder[@]}"
python3 scripts/taikai_capacity.py "${ladder[@]}" \
  --hot-retention-secs 20 --cold-retention-secs 60 --finalized-lag-secs 4
python3 scripts/taikai_capacity.py "${ladder[@]}" --duration-secs 600
```

Thirty synchronized streams produce 30 tickets per second. The example
charges 1,925,120 and 1,286,144 bytes per ticket, including block rounding,
directory and marker allowances, and space to stage the largest shard.
The first command exits 1. With 4 GiB and a 4,096-ticket ceiling, the batch
at 66 seconds already exceeds the byte limit. The default 14-day window
would require 36,288,000 tickets and 58,265,174,016,000 bytes in total.
Even one continuous stream exceeds both limits. The planner returns zero
for `max_whole_streams_per_spool` and `null` for `minimum_independent_spools`.

The second command exits 0 for a shorter modeled policy. With four seconds of
finality lag it needs 1,920 tickets and 3,082,813,440 bytes. One spool can
hold up to 31 whole streams of one account under these assumptions. The planner never
changes policy. To sign for those windows, the watcher's
`--da-hot-retention-secs 20 --da-cold-retention-secs 60` must match Torii's
enforced Taikai class and availability policies. For a dedicated live spool,
[live_cache.toml](live_cache.toml) gives the matching Torii entries. The first
entry applies to ordinary segments and the second to Hot checkpoints. Merge
both entries into the existing arrays, preserving any other custom policies.
These settings apply to all new matching fragments on this endpoint. Use
them only when a one-minute local source lease meets the retention promise.
Existing tickets keep their assigned deadlines. The `governance_tag` is a
storage policy label. Opening a stream only requires paying the transaction fee.

When Torii returns HTTP 507 for a full spool, keep the journal and retry
the same pending fragment after capacity returns. The watcher reports the
original signed retention settings and reuses its recorded rent rates even
if restarted with different defaults. A new fragment uses the current flags.

The third command models ten minutes at default retention. Each stream needs
600 tickets and 963,379,200 bytes. Three whole streams fit per spool, so
30 streams need at least ten independent spools. The exit code remains 1
because the full workload exceeds one spool. This calculation keeps every
rendition of a stream together and assumes independent capacity and identical
reservations on each spool. Endpoints sharing storage count once. The planner
does not route traffic or establish replication.

For a bounded event, set `--duration-secs`. Use `--budget-bytes` for
`torii.da_ingest.source_storage_budget_bytes` and account for other traffic
with `--reserved-bytes` and `--reserved-tickets`. Expiry uses the greater
of hot retention, cold retention and one second, starting at the later of
manifest issue and server assignment. Use `--issued-ahead-secs` for clock
lead. Without a progressing finalized clock, pass `--no-finality`. A finite
event then retains every ticket, and no continuous stream can fit indefinitely.
Finalized expiry makes a ticket eligible for removal. Torii attempts to
reclaim at most four expired tickets per submission. Busy or damaged entries
can stay charged. Leave headroom for delayed cleanup and larger segments.

One producer account cannot fill a spool. After its first ticket, Torii lets
it hold at most three times what it leaves free. The planner assumes that one
account publishes the whole workload and reports its share of the bytes and
tickets as `producer_share`. Other producers' traffic belongs in the reserved
values and shrinks that share.
Budget separately for manifests, receipts, replay records and unacknowledged
anchor evidence. These can remain on disk after local source expiry.

## Publisher-authenticated HLS output

For real CMAF fragments, use the envelope, CAR, DA manifest and segment
signing manifest (SSM) from a signed publication. Obtain the publisher public
key, stream transaction hash and BLAKE3 digests of the initialization segments
through a trusted channel. Repeat `--segment` per fragment and `--init` per
rendition. A local backup CAR is optional and undergoes the same checks.

```bash
taikai_viewer \
  --publisher-key "$PUBLISHER_KEY" --stream-transaction-hash "$OPENING_HASH" \
  --segment envelope=video.norito,car=video.car,backup=mirror.car,manifest=video.manifest,ssm=video.ssm \
  --init "1080p=$VIDEO_INIT_BLAKE3=video-init.mp4" \
  --hls-out artifacts/taikai-playback
```

If an operator has provided a private copy of the fragment's Torii source
directory, replace `backup=mirror.car` with `shards=/path/to/source`.
Keep `car=video.car` even when the primary file is missing. The directory
contains `manifest.blake3` and `chunk_XXXXX.bin` files. Keep the directory
and files accessible only to the owner. The viewer checks the signed
manifest, uses verified parity if necessary, rebuilds the CAR in memory
and checks it against the signed envelope. It never overwrites the input.
The segment report records `shards_path`, `parity_shards_read` and a null
`car_path` for this repair. Use a separate single-writer directory for HLS.

Open `artifacts/taikai-playback/master.m3u8` in an HLS player. The viewer verifies
the signed manifest and source bytes before writing CMAF fragments, creates
switchable variants on aligned timestamps, and groups associated audio.
Archived sequences must be contiguous. For a refreshed live playlist, repeat
with `--live-window N` and the current overlapping input set. Each update
selects the latest complete common run of at most N fragments per track,
with a discontinuity after an observed gap. Older media files remain available
to clients still using the previous playlist.

This is a local packager. An external player handles codec support, decoding,
buffering and adaptive bitrate decisions. Verification measures time to the
first verified fragment, backup recoveries and timeline gaps. It does not
establish stream freshness, payment finality, replication or actual viewing.

## Test signed playback and recovery locally

From the repository root, use Python with `pytest` and `blake3`, and an FFmpeg
build with libx264, CMAF/HLS, `-fps_mode` and `framehash` support.

```bash
cargo build -p iroha_cli --bin iroha
cargo build -p sorafs_orchestrator --features cli-orchestrator,dev-tools --bin taikai_viewer
export PATH="$(pwd -P)/target/debug:$PATH"
python3 -m pytest -q -rs pytests/scripts/taikai_signed_playback_test.py
```

The test skips if any of the three tools or libx264 is unavailable. It runs
the encoder and two offline watchers with the sample account in
`defaults/client.toml`, a synthetic opening hash and a shared DA journal.
It checks that the two renditions close one routing checkpoint. No request
is submitted to Torii.

An altered DA manifest, a missing middle segment, an incorrect backup and a
mismatched shard marker must each leave the archive unpublished. A live
window resumes after the gap on both tracks. The test then recovers two
segments from backup CARs and a third from data shards. It decodes both
variants through the HLS master playlist and compares all 180 frame hashes
and timestamps per track with the original six seconds of encoded video.

For a paid opening, two live operators and playback after the first peer
stops, run the [four-peer FFmpeg test](../../../specs/taikai_ingest_plan.md#decode-a-mirrored-stream-after-losing-the-first-operator).
