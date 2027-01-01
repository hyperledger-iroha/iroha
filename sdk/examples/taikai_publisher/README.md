<!--
  SPDX-License-Identifier: Apache-2.0
-->

# Taikai publisher example

Publish live video and sound to a stream that you opened with one ordinary paid
transaction, and play it from any operator that holds a copy. The first half of this
page does that. The second half packages single fragments offline.

## Go live

You need the `iroha` and `taikai_viewer` programs, an account that can pay a transaction
fee, and FFmpeg with libx264 and AAC. Nobody has to approve the stream.

```bash
cargo build --release -p iroha_cli --bin iroha
cargo build --release -p sorafs_orchestrator --features cli-orchestrator,dev-tools --bin taikai_viewer
export PATH="$(pwd -P)/target/release:$PATH"
```

The clock of the computer must be right, because every fragment carries the time of its
signature. The watchers compare it with the operators and sign nothing if it is wrong.

Open the stream once. The command shows the quoted fee and the transaction hash that names
the stream from then on, and waits until the transaction is applied. If you stop it earlier,
look up that transaction before you open another stream, because its fee may be paid.

```bash
iroha --config client.toml --fee-payer authority \
  app taikai open-stream --event-id concert --stream-id stage
```

Publish. `OPERATOR_KEY` is the receipt key of the Torii operator in `client.toml`. Get it
from that operator. The script encodes two pictures (720p and 480p) and stereo sound.

```bash
python3 sdk/examples/taikai_publisher/go_live.py --config client.toml \
  --event-id concert --stream-id stage --stream-transaction-hash "$OPENING" \
  --operator-public-key "$OPERATOR_KEY" --out-dir ./concert \
  --input rtmp://0.0.0.0:1935/live/camera --listen --keep 450
```

`--listen` waits for OBS or a camera to send to that address. Set it up there as a custom
RTMP server, `rtmp://this-computer:1935/live` with the stream key `camera`. RTMP is not
encrypted and anybody who can reach the port can send, so use it in a trusted network only.
Without `--listen` the script fetches from an `rtmp://`, `rtmps://` or `srt://` server. SRT
needs an FFmpeg with that protocol.

Use `--test-pattern --live` for a first try without a camera, or `--input FILE --live` for
a recording. Press Ctrl-C to end the stream. Everything encoded up to that moment is still
published, also when the camera disconnects.

`--out-dir` must be below a directory that only you can write. The script creates its files
for your account alone.

Play it with the two values that identify the stream, and open `live/master.m3u8` in an
HLS player. `PUBLISHER_KEY` is the public key of the account in `client.toml`.

```bash
taikai_viewer --operator https://torii.example.org \
  --publisher-key "$PUBLISHER_KEY" --stream-transaction-hash "$OPENING" --hls-out live \
  --exit-after-idle 60
```

`--exit-after-idle` ends the playlists after that many seconds without a new fragment, so
players know that the stream is over. Without it the viewer waits for more until you stop it.

One viewer usually keeps up to 12 connections to an operator, and more for a short time while
it catches up. Torii accepts 64 from one address by default. If many people watch through one
address, run one viewer there and serve its `live` directory to all of them, or raise
`torii.transport.http.max_connections_per_ip`. For the reverse proxies listed in
`trusted_proxy_cidrs` the limit is `max_connections_per_trusted_proxy`, by default three
quarters of all connections.

### Survive the loss of an operator

Add `--mirror "$OTHER_KEY=https://other.example.org"` to store every fragment with a second
operator, up to eight. Viewers list both with `--operator`. They fetch from whichever
answers, check every byte against your signature, and repair missing or damaged shards from
the parity of either copy.

By default each fragment waits until all operators hold it. With `--min-operators 1` a
single copy is enough to go on. An operator that falls about 100 seconds behind the others is
then left out for the rest of the stream, and the watcher says so.

### Continue after an interruption

Run the same `go_live.py` command again with the same `--out-dir`, even after a crash or a
power failure. The journal there holds each signed fragment until its operators have it, and
the same signed bytes are sent again. Nothing is paid for twice.

The script first publishes what the earlier run encoded, for every track up to the same
fragment, and the new recording follows. This keeps sound and picture together. Players
restart decoding where the new run begins. A run with `--input FILE` starts the file from its
beginning again. To publish only what is left, pass `--finish` instead of `--input FILE`.
`--finish` also delivers what an operator beyond `--min-operators` still misses, for example
after it was down at the end of the stream.

Only one `go_live.py` publishes from an `--out-dir` at a time. A second start is refused and
does not disturb the first. To keep a broadcast running after you close the terminal, start
it with `nohup`.

Late media is not lost. An operator keeps each fragment for the full retention period from the
moment it arrives. An operator closes a stream for good after a day without a fragment
(`stream_idle_secs`), and refuses one whose first fragment comes more than a day after its
opening. Open a new stream then, with a new `--out-dir`.

### Long streams

`--keep COUNT` limits the local copies of the media to the newest `COUNT` fragments per
track, and deletes each encoded file once its signed copy is saved. Signatures, manifests and
operator receipts always stay. Without it, a day of this ladder leaves about 200 GB in
`--out-dir`, and the watchers need more and more processor time to list their directories.

Operators keep media for a limited time, one hour by default. Save a complete recording
while it is still available:

```bash
taikai_viewer --recording --operator https://torii.example.org \
  --publisher-key "$PUBLISHER_KEY" --stream-transaction-hash "$OPENING" --hls-out recording
```

The viewer waits up to five minutes for an operator that does not answer. If an operator that
holds more of the stream than the others cannot be read, the command fails and names it.

The recording covers the part of the stream that every track still has, and nothing in it is
missing. If a fragment cannot be recovered from any operator, the command fails and names it.
Add `--allow-gaps` to save everything else and mark the lost fragments as gaps.

### Store a recording with independent providers

An operator's receipt shows that this operator stored a fragment. It orders no copies
elsewhere. To keep a recording, publish the directory to SoraFS. Any account can do that
for the ordinary pin fee:

```bash
cargo build --release -p sorafs_orchestrator --features cli-orchestrator,moderation-grpc --bin sorafs_cli
sorafs_cli deploy --payload=recording --replicas=3 --retention-secs=2592000 \
  --stage-providers=1 --client-deadline-secs=86400 \
  --client-config=client.toml --finality-checkpoint=checkpoint/checkpoint.nrt --out-dir=./concert-archive
```

`checkpoint/checkpoint.nrt` is a finality checkpoint of your network. The command checks the answers of
the network against it and therefore never downloads it. Whoever runs a node can make one from
a copy of its block store. The tool checks every block from the genesis on:

```bash
cargo build --release -p iroha_kagami
kagami advanced kura checkpoint --chain-id "$CHAIN" --network-id "$NETWORK_ID" \
  --height "$HEIGHT" --max-read-bytes 68719476736 --output-dir ./checkpoint PATH_TO_BLOCK_STORE
```

Neither `iroha` nor `sorafs_cli` can fetch a checkpoint. Without a copy of a block store you
need the file from an operator you trust.

The whole upload has to fit in `--client-deadline-secs`, ten minutes by default and a day at
most. An hour of this ladder is about 2.8 GB. With `--stage-providers=1` you upload it once and
the other providers copy it from the first, so they must be able to reach each other. Without
that option you upload it to every provider in turn. One deployment holds at most 4 GiB, about
an hour and a half of this ladder. Split a longer recording.

The command finds the providers through the Torii in `client.toml`. If that node lists none,
name them with `--provider-url`, once for each, and add `--no-peer-discovery`.
`--gateway-base-url` selects the gateway that is read for the final comparison.

The command ends successfully only after the network has assigned three providers, each has
completed its copy on chain, and every file was read back through a gateway and compared.
`--retention-secs` counts from the start of the command and must be at least 172800, two days.
If you repeat an interrupted command, it therefore registers a new pin and pays the fee again.
Its receipt has the content ID and the provider proofs. The recording then plays from the
gateway of each provider at `/sorafs/cid/<cid>/master.m3u8`. The
[node storage specification](../../../specs/sorafs/sorafs_node_storage.md) describes the
checkpoint and the evidence.

### Fragment length

Fragments last 1.6 seconds. That is exactly 48 pictures at 30 fps and 75 AAC frames at
48 kHz, so all tracks change at the same instant. Two seconds is not a whole number of AAC
frames. If you use another encoder, pass its exact fragment length to the watcher in
microseconds. For 29.97 fps and 60 pictures per fragment that is 2002000. The watcher
warns when the media moves away from the signed times.

`encode_cmaf.py` is the encoder part alone. It prints the options that
`iroha app taikai ingest watch` needs for each track.

## Size an operator

`scripts/taikai_capacity.py` computes the storage of a ladder from its average bit rates.
This is the default ladder of `go_live.py`:

```bash
python3 scripts/taikai_capacity.py --kbps 720p=4000 --kbps 480p=2000 --kbps audio=128 \
  --segment-duration-us 1600000
```

It prints the peak of one stream, the peak of all `--streams`, and how many streams fit. Give
`--accounts` if several accounts open them.
For other shard sizes use `--manifest NAME=FILE` with a DA manifest from the watcher summary
(`da_manifest_json`) instead of `--kbps`.
Exit code 1 means that they do not fit, and `exceeded` names the limit: the budget of one stream
(`torii.da_ingest.stream_storage_budget_bytes`), the share of one account, or the part of
`torii.da_ingest.source_storage_budget_bytes` that all streams together may use.

[live_cache.toml](live_cache.toml) shortens the retention to ten minutes for an operator
that only relays live media. Publishers have to sign the same values with
`--da-hot-retention-secs` and `--da-cold-retention-secs`.

All streams of one account share at most three eighths of the operator budget, or one stream
budget if that is more. That is two streams of this ladder with the default budgets. When a
stream or its account has used its budget, Torii answers HTTP 507 until older fragments
expire. Watchers retry for `--retry-secs`.

## Package single fragments offline

`bundle_sample.py` builds a CAR archive, an envelope and its indexes from one fragment. It
needs no network and signs nothing.

The sample lives outside the Cargo workspace to avoid pulling extra crates into
`Cargo.toml`. Tests in `crates/sorafs_car/tests/taikai_car_cli.rs` exercise the
same assets to keep this directory verified during `cargo test`.

It needs Python 3.8 or later and either the `taikai_car` program or `sorafs_cli taikai
bundle` from the SoraFS toolkit.

Build `taikai_car` once:

```bash
cargo build -p sorafs_car --features cli,dev-tools --bin taikai_car
export PATH="$(pwd -P)/target/debug:$PATH"
```

### Bundle the sample segment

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

### Configuration files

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

### Bundle several renditions

Pass several `--config` arguments. The script prints a summary per bundle and can write all
of them to one file with `--summary-json`:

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

### Rebuild the files from a stored CAR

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

### Offline consistency and synthetic telemetry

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

## Verify and repair local files

The viewer also works without any operator, from the files that the watcher keeps. Repeat
`--segment` for every fragment. The initialization segment is part of the signed envelope.

```bash
taikai_viewer \
  --publisher-key "$PUBLISHER_KEY" --stream-transaction-hash "$OPENING" \
  --segment envelope=video.to,car=video.car,backup=mirror.car,manifest=video.manifest.norito,ssm=video.ssm.norito \
  --hls-out artifacts/taikai-playback
```

`backup=` names a second CAR and is optional. If an operator gave you a private copy of its
shard directory, use `shards=/path/to/source` instead. The viewer then rebuilds a missing
or damaged CAR in memory from data and parity shards and checks it against the signed
envelope. It never changes its inputs. The directory and its `manifest.blake3` and
`chunk_XXXXX.bin` files must be accessible to their owner only. The report records
`shards_path`, `parity_shards_read` and a null `car_path` for such a repair.

Every fragment of the recording must be present. The viewer checks all of them before it
writes any output. It packages media for a player and does not decode it. Its checks say
who signed the media, not whether the opening was paid or how many operators hold a copy.

## Tests

The tests need Python with `pytest` and `blake3`, FFmpeg with libx264 and `framehash`, and
the `iroha` and `taikai_viewer` programs on the `PATH`. Without them they are skipped.

```bash
python3 -m pytest -q -rs pytests/scripts/*taikai*test.py
```

`taikai_signed_playback_test.py` signs three tracks offline, damages them in several ways,
repairs them, and compares every decoded picture and sound frame with the encoder output.

For a paid stream with two operators and playback after the first one stops, run the
[four-peer FFmpeg test](../../../specs/taikai_ingest_plan.md#decode-a-mirrored-stream-after-losing-the-first-operator).
