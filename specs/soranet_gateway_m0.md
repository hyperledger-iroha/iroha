# SoraGlobal Gateway M0 Baseline

The source-controlled files under `configs/soranet/gateway_m0/` retain the
gateway edge baseline used by deployment drills and change packets:

- `gateway_edge_h3.yaml` – H3 listener with TLS/ECH placeholders, two cache
  tiers, SoraFS origin wiring, and observability defaults.
- `gateway_trustless_verifier.toml` – streaming Merkle/KZG skeleton with SDR
  replay bounds and cache binding checks for SN15-M0-6.
- `gateway_waf_policy.yaml` – draft OWASP + rate pack for H3 ingress (SN15-M0-7).

## Canonical baseline

Copy the committed edge, verifier, and WAF files into deployment-specific
configuration, then replace the edge label and vault references for the target
PoP. Validate the verifier configuration with `soranet_trustless_verifier` and
the WAF pack with `ci/check_sorafs_gateway_conformance.sh` before promotion.

## Notes
- The edge config references the trustless verifier + WAF pack via relative
  paths so operators can stage the three files together in CI/k8s pipelines.
- Tweak TLS/ECH vault references and cache sizing per PoP; keep the rest of the
  shape stable so the SN15-M0 dashboards and alerts stay comparable.
- The trustless verifier skeleton’s KZG/SDR paths are placeholders; point them
  at the signed KZG setup and SDR receipt spool used in your environment before
  promotion drills.
- Run `cargo xtask soranet-gateway-billing` with the canonical inputs in
  `configs/soranet/gateway_m0/`; see `specs/soranet_gateway_billing.md` for the
  rating, ledger-projection, and reconciliation workflow.

## Operations pack (SN15-M0-10/11/12)

The retained default operations and chaos pack lives under
`configs/soranet/gateway_m0/observability/`. Current dashboards and alert rules
are maintained under `dashboards/grafana/` and `dashboards/alerts/`.

Outputs:
- `otel_collector.yaml` – OTEL collector profile with Prometheus/OTLP receivers,
  Kafka/PrometheusRemoteWrite/Loki exporters, tail-sampling, and privacy
  scrubbers.
- `grafana_dashboard.json` – dashboard panels for latency, cache hit rate, error
  budget burn, and resolver proof age plus deploy annotations.
- `alert_rules.yml` – Prometheus alerts for scrape loss, cache hit regression,
  stale proofs, BGP flaps, and tail-sampling backpressure.
- `gameday_plan.md` – drill scenario checklist tying alerts to evidence capture.
- `chaos_runbook.md` – SNNet-15F1 runbook with alert budgets/backlog caps per scenario.
- `gameday_schedule.json` – quarterly rotation for the chaos scenarios.
- `chaos_plan.md` – SNNet-15F1 inject/validation/remediation playbook for prefix withdrawal, trustless verifier failure, and resolver brownout.
- `chaos_scenarios.json` – machine-readable scenario list used by the harness/injector.
- `chaos_metrics.json` – PromQL goals to validate post-remediation health.
- `chaos_injector.sh` – wrapper around `cargo xtask soranet-gateway-chaos` (dry-run by default; add `--execute` to run inject steps, `--note` to tag evidence).
- `gar_compliance_outline.md` – receipt schema, distribution channels, and audit
  plan for GAR enforcement.
- `security_baseline.md` – TLS/ECH rotation, sandboxing, SBOM/log-retention,
  PQ guardrails, and incident notes.
- `pq_readiness_checklist.json` – PQ rollout checklist with canary host hints.
- `ops_summary.json` – relative paths to the retained default files and PoP
  identifier.

For multi-PoP rollouts, deploy the canonical dashboards and alert rules per
site, use the relay deployment manifests under `tools/soranet-relay/deploy/`,
and capture rollout evidence with `soranet-rollout-plan` and
`soranet-rollout-capture`.
