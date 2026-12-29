# Iroha Monitor

Iroha Monitor opens directly on the dashboard with Etenraku playing. Press
`m` to pause or resume, or start with `--no-audio`. With no endpoints it runs
a four-peer simulation marked **DEMO**. Use **LIVE** mode to compare Torii
endpoints on the same network.

```sh
cargo run -p iroha_monitor -- --spawn-lite --peers 4
cargo run -p iroha_monitor -- --attach http://127.0.0.1:8080 http://127.0.0.1:8081 --show-gas-trend
```

The default refresh is 800 ms. Set `--interval` in milliseconds, with a
200 ms minimum. Redirected input or output selects one timestamped text line
per frame. The first frame waits for initial polls within a bounded deadline.
Headless output stops after 240 frames by default. Use `--headless-max-frames 1`
for a single observation or `--headless-max-frames 0` for continuous output.
For a single consensus instance, the headless summary compares signers at
the highest fresh reported round and view. Each peer lists its own round,
the Sumeragi lane count and the progress of each lane. A failed read shows
the reason and leaves other observations intact.

## Reading the dashboard

- **1 Overview** shows the highest fresh observed height, peers at that
  height, individual lag, health and the selected peer's measurements.
  Replicas report the same ledger. Each transaction, fee and gas figure
  belongs to one peer. The UTC incident log retains 32 recent events and
  reports outage durations on recovery. `--show-gas-trend` plots the newest
  selected-peer samples, with gaps for missing readings.
- **2 Consensus** compares rounds, leaders, views, committed and applied
  heights. The selected round counts distinct eligible signing keys reporting
  the same configuration, instance, height, view and leader. This observation
  cannot establish votes or a quorum certificate. Set `--committee-size`
  to the actual global validator count (4, 7, …, 31) to compare against
  `n - f`. The threshold stays unknown without it in live mode. Mixed
  instances disable the common tip and lag comparison.
- **3 Pipeline** shows approved and rejected transactions per second,
  rejection percentage, queue depth, in-flight work, limits and commit times.
  Rates use per-peer counter changes over up to 60 seconds of uninterrupted
  observations. Catch-up can increase the observed rate. Sample p95 uses one
  commit time per distinct observed height, so skipped blocks are absent.
  Torii measures from block creation to this peer's commit. A peer applying
  an older block after restart can therefore report a large commit time.
  Taller terminals also chart queue depth, approvals between samples and
  commit times by observed height.
- **4 Data spaces** groups each peer's reported routes by data space, then
  lane. It pairs backlog and scheduler usage with the corresponding lane's
  local round, certified tip and applied height. **Merged** counts lane
  blocks included by the global chain. **Last merge at global** identifies
  the global block that advanced that frontier. It stays blank (—) until the
  first merge. **Rescued** counts transactions the global chain executed
  directly for that lane since the last advance. A catalog entry alone
  establishes neither an independent data space root nor local participation.

Lane 0 is the global route. The local instance count covers only reported
Sumeragi lane instances. A fixed lane starts after the peer applies the
global block at `active_from`. Earlier records are pending. At activation
the monitor allows five seconds for the instance to publish its first round
before flagging continued absence. An instance already missing when first
observed beyond its activation height needs attention immediately.
When the global round is unavailable the monitor leaves activation unknown.
An observer can run a healthy instance without signing. Closing records
remain visible until retirement. See [the lane lifecycle](sumeragi_lanes.md).

Press Tab to cycle views. Arrow keys or `n` and `p` select peers. Use `s` to
cycle sorts, `f` for issues only, `/` to search and Enter to apply. Use `x` to
clear the search or Esc to cancel editing. Page Up, Page Down and Home
navigate alerts and detail reports. Press `q`, Esc or Ctrl-C to quit.

## Observation contract

The monitor decodes Torii's shared `/status` document, including structured
uptime. Sample age measures local time since the last distinct
`observed_at_ms`. A sample becomes stale after the greater of five seconds
and three refresh periods. Failed polls and counter resets break rate
windows. An empty queue can stay idle indefinitely. A stall requires 15
seconds of observed queued or in-flight work without a height advance or
queue reduction.

`INVALID` identifies malformed or oversized status data. `NO DATA` indicates
a reachable service without usable status. `DOWN` indicates a transport
failure. Optional `/metrics` access restrictions leave ledger health intact.
A dash means unavailable. Fees use the reported decimal scale or display
raw units when scale is unknown. Requests have a two-second deadline.
If public `/status` returns HTTP 503 with a single `status_state_busy`
reject code, the monitor retries once if Torii's `Retry-After` delay in
seconds fits within that deadline. An absent header means a 50 ms delay.
An ambiguous or unsupported delay skips the retry. Other reads wait for
the next scheduled poll.
Each status response is capped at 128 KiB, metrics at 512 KiB and the
unpaginated list of Sumeragi lane records and local rounds at 16 MiB.

Direct Torii access to `/v1/sumeragi/status` and `/v1/sumeragi/lanes` requires
operator authorization. For an authorized operator on the attached network,
supply both `--network-id` (the checked genesis hash literal) and
`--operator-private-key-file` (a private file containing one canonical key).
Only the two Sumeragi GET requests carry fresh operator signatures.
These requests do not follow redirects. Without credentials the monitor can
read an authorized service that already exposes these observations. The
dashboard reports denied access separately and retains public status data.
If either requested signed read fails, the peer needs attention even while
its public status is fresh. Public heights still contribute to the observed
tip. Keep the attach list on one network because a missing round prevents
the monitor from comparing that peer's consensus instance. Torii deployments
that also require an API token need that access arranged separately.

For a running four-peer Kagami localnet using the default API ports, set
`NET` to its generated directory and run this check in Bash or Zsh.

```bash
iroha_monitor --attach http://127.0.0.1:{8080..8083} \
  --committee-size 4 --network-id "$(cat "$NET/genesis.expected_hash")" \
  --operator-private-key-file "$NET/runtime/operator-signer.key" \
  --headless-max-frames 1 </dev/null
```

Once synchronized, expect `Fresh 4/4` and matching committed and applied
heights on each peer. `Sumeragi lanes 0` means the peer returned an empty
list. The Data spaces page can still show the configured default route
from `/status`. Omit both signing arguments to check the access denial.

## Etenraku background music

Interactive dashboards play music by default. The footer shows the current
state on every page. Press `m` to pause and resume from the same point, or to
start playback after launching with `--no-audio`. During search, `m` enters
text. Use `--intro` to add the animated banner. Headless runs and demo snapshots
never open an audio device.

On macOS, Windows and default Linux builds, the monitor renders the MIDI note
events in `etenraku.rs` directly into a 48 kHz stereo device callback. It needs
no player, soundfont or temporary audio file. The ryūteki opens the piece,
the hichiriki slide between pitches, and the shō sustains common pipes across
chord changes. Koto, biwa, kakko, taiko and shōkō complete the arrangement.
The 48-beat score loops with its natural releases until the monitor exits.
If the device cannot start, monitoring continues silently. Press `m` to retry.

Linux builds with `--no-default-features` omit device output. Enable
`linux-builtin-synth` to include it. The explicit `--intro --midi-player <cmd>`
override passes the exported score or a supplied `--midi-file <path>` to that
command. The external player controls its own timbres and playback duration.
With this override, `m` stops or restarts the player.

## Validation and snapshots

```sh
cargo test --locked -p iroha_monitor
cargo build --locked -p iroha_monitor
make monitor-screenshots
make check-iroha-monitor-docs
```

The capture script renders the actual dashboard with a fixed clock, four
simulated peers and a 120 × 48 viewport. It fails on incomplete frames.
Set `MONITOR_BIN` to use a binary outside `target/debug`. The documentation
check compares fresh renders, generator hashes and recorded checksums.

![Monitor overview](images/iroha_monitor_demo/iroha_monitor_demo_overview.svg)
![Monitor pipeline](images/iroha_monitor_demo/iroha_monitor_demo_pipeline.svg)
