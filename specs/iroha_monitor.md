# Iroha Monitor

Iroha Monitor opens directly on the dashboard with Etenraku playing. Press
`m` to pause or resume, or start with `--no-audio`. With no endpoints it runs
a four-peer simulation marked **DEMO**. Use **LIVE** mode to compare Torii
endpoints on the same network. List each base URL once. Monitor rejects
duplicate endpoints after URL normalization so they cannot inflate peer counts.

```sh
cargo run -p iroha_monitor -- --spawn-lite --peers 4
cargo run -p iroha_monitor -- --attach http://127.0.0.1:8080 http://127.0.0.1:8081 --show-gas-trend
```

The default refresh is 800 ms. Set `--interval` in milliseconds, with a
200 ms minimum. Redirected input or output selects one timestamped text line
per frame. Frame and incident timestamps add monotonic elapsed time to the
startup UTC timestamp before truncating to whole seconds. The first frame
waits for initial polls within a bounded deadline.
Headless output stops after 240 frames by default. Use `--headless-max-frames 1`
for a single observation or `--headless-max-frames 0` for continuous output.
After the peer summaries, each headless frame lists new incidents in observation
order, including separate outage durations for peers that return together.
The monitor retains up to 32 pending events and clears them after a successful
frame write. The interactive dashboard keeps its own rolling incident history.
For a single consensus instance, the headless summary compares signers at
the highest fresh reported round and view. Each peer lists its own round,
the Sumeragi lane count and the progress of each lane. A failed read shows
the reason and leaves other observations intact.

## Reading the dashboard

The dashboard uses a neon 24-bit palette with scan lines, like a 1980s
terminal. Plain borders fade from cyan to magenta. The selected peer's border
shows its health. Large overview screens add an animated scene, and
`--art-theme` selects its `night`, `dawn` or `sakura` colors.

- **1 Overview** shows the highest fresh observed height, peers at that
  height, individual lag, health and the selected peer's measurements.
  Replicas report the same ledger. Each transaction, fee and gas figure
  belongs to one peer. The UTC incident log retains 32 recent events and
  reports outage durations on recovery. While a peer stays **DOWN**, changes
  in the transport error update its diagnostic without repeating the alert.
  The last known height stays separate from the current tip, lag and signer
  comparison.
  `--show-gas-trend` plots the newest selected-peer samples, with gaps for
  missing readings.
- **2 Consensus** compares rounds, leaders, views, committed and applied
  heights. The selected round counts distinct eligible signing keys reporting
  the same configuration, instance, height, view and leader. This observation
  cannot establish votes or a quorum certificate. Set `--committee-size`
  to the actual global validator count (4, 7, …, 31) to compare against
  `n - f`. When the selected round falls short and additional eligible
  keys are visible, the global and lane reports also give the total
  eligible count for that instance. The global threshold stays unknown
  without a configured committee size in live mode. Mixed instances
  disable the common tip and lag comparison.
- **3 Pipeline** shows approved and rejected transactions per second,
  rejection percentage, queue depth, in-flight work, limits and commit times.
  Queue age warnings indicate that the oldest item reached its latency
  budget. Count and byte limits determine capacity saturation separately.
  Rates use per-peer counter changes over up to 60 seconds of uninterrupted
  observations. Catch-up can increase the observed rate. Sample p95 uses one
  commit time per distinct observed height, so skipped blocks are absent.
  Torii measures from block creation to this peer's commit. A peer applying
  an older block after restart can therefore report a large commit time.
  Taller terminals also chart queue depth, approvals between samples and
  commit times by observed height.
- **4 Data spaces** groups each peer's reported routes by data space, then
  lane. It pairs backlog and scheduler usage with the corresponding lane's
  local round, observed signers, certified tip and applied height. Each
  lane uses its own committed committee size and incarnation. **Merged** counts lane
  blocks included by the global chain. **Last merge at global** identifies
  the global block that advanced that frontier. It stays blank (—) until the
  first merge. **Rescued** counts transactions the global chain executed
  directly for that lane since the last advance, including rescues in
  the block that advanced the frontier. A catalog entry alone
  establishes neither an independent data space root nor local participation.

**Running** describes a local lane driver. **Below threshold** means the
fresh observations contain fewer distinct eligible keys for that instance
than required. **Rounds differ** means enough keys are visible across the
instance but too few agree on the displayed round. Neither message proves
that a network has stopped committing. A partial attach list or failed
reads can also limit visibility. Check queued work and changes in the
certified, applied and merged heights. With `--committee-size` set, the tab
bar shows the global comparison for the highest fresh round whenever it
fits beside the active page name and all four navigation keys. Inactive
page names collapse first, even after the signers agree. Narrower screens
retain **Below threshold** or the neutral **Rounds differ** notice.

Lane 0 is the global route. The local instance count covers only reported
Sumeragi lane instances. A fixed lane starts after the peer applies the
global block at `active_from`. Earlier records are pending. At activation
the monitor allows five seconds for the instance to publish its first round
before flagging continued absence. After a peer goes **DOWN**, the first
successful pair of round and lane reads starts a fresh five-second wait
for restored records without local instances. A partial read leaves an
existing timer running. Outside these windows, a missing active instance
needs attention immediately. Telemetry restoration marks the return of
public status. Check lag and lane progress separately for catch-up.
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
windows. A fresh lane read with a local applied height above that lane's
merged height shows `unmerged`. This can happen after a restart because
stored lane frames survive the loss of the in-memory queue. A peer can
advance globally while some lanes still await a merge. The selected
Consensus details show both observations. Peer Mesh counts the peers in
the filtered view reporting unmerged work. Several peers can report the
same frames. Pipeline flags the selected peer's unmerged work separately
from the queue counters, and Data spaces marks each affected lane. Overview
and headless output keep `unmerged` visible alongside lag and metrics
diagnostics.
The gap is local to that peer. Other peers may already have applied the
global block that closes it. A stall requires 15 seconds
of observed queued or in-flight work without a height advance or queue
reduction.

Lane transactions can remain in **Queued** until global execution, even
after lane certification. A queue receipt alone provides no durability
guarantee. During recovery a local transaction lookup can return no match
while a stored lane frame still awaits a global merge. Before retrying,
wait for quorum and check progress on the affected lane. To verify
recovery, look up the original transaction hash and check its execution
result in the reported global block. A direct rescue can execute the
transaction before **Last merge at global** advances and resets the
rescue counter. See [queue retirement](sumeragi_lanes.md#53-retirement-from-the-queue).

`INVALID` identifies malformed or oversized status data. `NO DATA` indicates
a reachable service without usable status. Receiving HTTP headers establishes
reachability even if the response body is interrupted. `DOWN` indicates a
transport failure. **All peers down** appears only when every attached peer
is `DOWN`. The current tip, alignment, quorum and lane reads are then unknown.
The last height remains visible for each previously observed peer. Polling
continues and each returning peer contributes only fresh observations.
Optional `/metrics` access restrictions leave ledger health intact.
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
With fresh public status, a failed signed read raises its own warning even
during brief sync lag. Both signed reads must succeed to report recovery.
Stale or missing public status ends the observation without claiming recovery.
Fresh public heights still contribute to the observed tip. Keep the attach
list on one network because a missing round prevents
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

The score follows the court performance of Etenraku in hyōjō, tuned to
A = 430 Hz. A solo ryūteki opens over the percussion. The ensemble joins at the
first strong taiko stroke, plays A A B B C C A A B B in 16-beat cycles, and
gradually quickens. The drums double their strokes when A returns. A short coda
closes with the biwa and koto alone. One pass lasts about nine minutes, then
repeats after its last notes fade.

On macOS, Windows and default Linux builds, the monitor renders the note events
in `etenraku.rs` directly into a 48 kHz stereo device callback. It needs no
player, soundfont or temporary audio file. `synth.rs` gives each part a 1980s
synthesizer voice:

| Part | Voice |
| --- | --- |
| Shō | Pulse-wave pad that swells with each breath and holds shared pipes across chord changes |
| Hichiriki | Resonant pulse and sawtooth lead that slides between pitches |
| Ryūteki | Square-wave lead with breath noise and an octave flip on fresh attacks |
| Koto | Chip blips with a ping-pong echo |
| Biwa, shōkō | Two-operator FM strings and metal |
| Taiko, kakko | Pitch-swept drum and short beeps |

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
