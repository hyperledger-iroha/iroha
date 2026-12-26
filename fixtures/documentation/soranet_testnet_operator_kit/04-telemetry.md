# Telemetry Requirements

## Prometheus Targets

```yaml
- job_name: "soranet-relay"
  authorization:
    credentials_file: "/etc/prometheus/soranet-admin-token"
  static_configs:
    - targets: ["127.0.0.1:9090"]
      labels:
        region: "testnet-t0"
        role: "relay"
- job_name: "sorafs-orchestrator"
  static_configs:
    - targets: ["orchestrator-host:9797"]
      labels:
        region: "testnet-t0"
        role: "orchestrator"
```

The relay serves its metrics only on the loopback address `admin_listen` and only with the
token of `admin_auth_token_path`. Scrape it from an agent on the same host. The second target
is the metrics address of the program that runs the orchestrator.

## Required Dashboards

1. Import `dashboard_templates/soranet_testnet_overview.json` and bind the `Prometheus` data source.
2. Import `dashboards/grafana/soranet_privacy_metrics.json` (SNNet-8 asset).

## Alerts

Check `alert_templates/soranet_testnet_rules.yml` with `promtool check rules` and name it in
`rule_files` of Prometheus. Alertmanager needs these receivers:

- `severity: critical` → governance on-call bridge.
- `severity: warning` → testnet coordination channel.

Validate the configuration of Alertmanager with `amtool check-config` before enabling production forwarding.

## Metrics Evaluation

Aggregate a 14-day snapshot and feed it to the SNNet-10 validator:

```
cargo xtask soranet-testnet-metrics --input 07-metrics-sample.json --out metrics-report.json
```

- Replace the sample file with your exported snapshot when running against live data.
- The relay cannot see how long a client solves a puzzle. Measure `pow.p95_seconds` with your own client.
- A `status = fail` result blocks promotion; resolve the highlighted check(s) before retrying.
