# SoraNet Gateway Chaos & GameDay (SNNet-15F1)

The committed SoraGlobal gateway operations pack bundles a chaos harness plus quarterly GameDay runbooks so SRE can rehearse the prefix withdrawal, trustless verifier stall, and resolver brownout drills with consistent evidence.

## Commands
- Use the retained plan, runbook, schedule, metrics, and injector under `configs/soranet/gateway_m0/observability/` as the default drill pack.
- Run the chaos harness (dry-run by default; add `--execute` to run the scripted commands): `cargo xtask soranet-gateway-chaos --pop <pop> --config chaos_scenarios.json --out artifacts/soranet/gateway_chaos --scenario <id>[,<id>...] [--note <text>]`.
- The convenience script `configs/soranet/gateway_m0/observability/chaos_injector.sh` wraps the harness and defaults to the bundled scenario pack.

## Outputs
- `chaos_scenarios.json` – scenario pack (inject/verify/remediate steps + alert budgets) and `gameday_schedule.json` – quarterly rotation.
- `chaos_runbook.md` and `chaos_plan.md` – operator notes and step-by-step plan per scenario.
- `chaos_metrics.json` – PromQL checks to staple to each drill; `chaos_injector.sh` – harness wrapper.
- Harness runs emit `run_<timestamp-pop>/chaos_plan.json`, `chaos_report.json`, and `chaos_report.md` under the chosen `--out` directory.

## Default scenarios (M0)
- **prefix-withdrawal** (`BgpSessionFlap`, 300s alert / 900s recovery, backlog cap 10%): withdraw one upstream prefix, watch cache hit/backlog gauges and scrape health, then restore the prefix and capture alert recovery.
- **trustless-verifier-failure** (`GatewayVerifierStall`, 240s alert / 600s recovery, backlog cap 5%): pause the verifier, send probes, validate cache-binding/quarantine alerts, and resume the verifier while confirming backlog drains.
- **resolver-brownout** (`ResolverProofStale`, 300s alert / 600s recovery, backlog cap 8%): throttle RAD sync, watch proof age/alerts plus GAR enforcement pause, then restore sync and re-arm enforcement.

## Evidence cadence
- Store Alertmanager exports and Grafana screenshots (cache hit rate, resolver proof age, backlog/burn-rate panels) with each drill invite.
- Keep the harness JSON/Markdown exports alongside manual notes in `artifacts/soranet/gateway_chaos/run_*` and annotate `chaos_metrics.json` queries with pass/fail.
