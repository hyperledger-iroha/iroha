## Operator Verification Report (Phase T0)

- Operator name: ______________________
- Relay descriptor ID: ______________________
- Submission date (UTC): ___________________
- Contact email / matrix: ___________________

### Checklist Summary

| Item | Completed (Y/N) | Notes |
|------|-----------------|-------|
| Hardware & network validated | | |
| Compliance block applied | | |
| Admission envelope verified | | |
| Guard rotation smoke test | | |
| Telemetry scraped & dashboards live | | |
| Brownout drill executed | | |
| PoW ticket success within target | | |

### Metrics Snapshot

- Average PQ ratio (`sorafs_orchestrator_pq_ratio_sum` / `sorafs_orchestrator_pq_ratio_count`): ________
- Downgrade count last 24h: ________
- Average circuit RTT (p95): ________ ms
- PoW solve time (p95), measured by your client: ________ ms

### Attachments

1. Hash (`sha256`) of the saved relay metrics, log and directory snapshot: __________________________
2. Dashboard screenshots (PQ ratio, circuit outcomes, refused puzzles).
3. Signed drill bundle (`drills-signed.json` + signer public key hex and attachments).
4. SNNet-10 metrics report (`cargo xtask soranet-testnet-metrics --input <snapshot> --out metrics-report.json`).

### Operator Signature

Signature: _________________________  Date: ___________________
