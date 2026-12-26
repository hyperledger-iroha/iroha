<!--
  SPDX-License-Identifier: Apache-2.0
-->

# SoraNet Chaos GameDay (SNNet-15F1)

Quarterly GameDays exercise the CDN control plane by withdrawing a prefix, pausing the
trustless verifier, and throttling the resolver so SRE can validate alerts, drills, and
recovery steps. The automation lives in `cargo xtask soranet-chaos-kit` and records evidence
for each run.

## Generate the kit

```bash
cargo xtask soranet-chaos-kit \
  --out artifacts/soranet/chaos_game_day/$(date +%Y%m%d) \
  --pop soranet-pop-m0 \
  --gateway soranet-gw-m0 \
  --resolver soradns-resolver-m0
```

Outputs:

- `plan.json` and `plan.md` — scenario metadata, targets, and detection/success criteria.
- `chaos_events.ndjson` — shared log for inject/restore/detect/recover events.
- `scripts/` — per-scenario inject/rollback helpers plus `log_event.sh` for manual event
  logging.

Set `--quarter` to pin the report label (default: derived from `--now`/current time).

## Run a drill

1. `cd` into the kit directory with SSH access to the target hosts.
2. Run a scenario script with `APPLY=1` to perform the fault. Without it, the script only
   shows its commands and records nothing:
   - `APPLY=1 CHAOS_HOLD_SECONDS=120 ./scripts/prefix_withdrawal.sh`
   - `APPLY=1 ./scripts/trustless_verifier_failure.sh`
   - `APPLY=1 CHAOS_HOLD_SECONDS=90 ./scripts/resolver_brownout.sh`
   The script records `inject`, ends the fault after the hold time and records `restore`. It
   also ends the fault when it is interrupted or loses its terminal. If the host refuses three
   times, it names the command to run by hand. Only `kill -9` leaves the fault in place.
3. Record the detection when the alert fires, and the recovery when the service is healthy
   again. Nothing else records them, and the report leaves a missing one empty:
   - `./scripts/log_event.sh prefix-withdrawal detect "alerts fired"`
   - `./scripts/log_event.sh prefix-withdrawal recover "routes restored"`
4. Summarise the NDJSON log:

   ```bash
   cargo xtask soranet-chaos-report \
     --log chaos_events.ndjson \
     --out chaos_summary.json
   ```

The summary reports the time from the last `inject` of each scenario to its detection and
recovery, and the maxima across the run. Attach it to the GameDay evidence bundle.

## Scenario expectations

- **Prefix withdrawal** — BGP/route alerts fire, gateway traffic falls back, prefix restored and
  health clears within the drill window.
- **Trustless verifier failure** — Proof-required fetches fall back with clear errors; service
  restart drains backlog and alerts auto-resolve.
- **Resolver brownout** — Resolver latency/timeout alerts trigger, gateway header audits show
  fallback cache behaviour; latency returns under SLO after restart.

Keep the `chaos_events.ndjson` log and the generated summary in `artifacts/soranet/chaos_game_day/`
per run to preserve the quarterly evidence trail.
