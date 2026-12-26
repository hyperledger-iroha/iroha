# Brownout / Downgrade Response Playbook

1. **Detect** — an alert fires for downgrades or brownouts. Confirm it in the log of the relay.
2. **Stabilise** — clients with `soranet-strict` stop and must stay stopped. Other clients may set
   `transport_policy` to `direct-only` until the incident is over; their requests are then visible
   to the gateway. Record the hash of the compliance block in use.
3. **Diagnose** — save `GET /metrics` of the relay, its log and the current directory snapshot. Look
   at refused puzzles, throttles, the number of guards with post-quantum support, and overrides of
   the compliance block. `GET /privacy/events` empties its buffer, so leave it to the collector.
4. **Escalate** — notify the governance bridge and open an incident ticket with the hashes of the
   saved files.
5. **Recover** — remove the `direct-only` setting once the metrics have been stable for 30 minutes.
6. **Postmortem** — submit a report within 48 hours and update the runbooks if needed.
