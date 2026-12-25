---
title: SoraNet Relay Audit Pipeline
summary: Operating guide for shipping compliance events and tuning guard capacity.
---

## Overview

The relay runtime now emits compliance events whenever a handshake succeeds or
is rejected. Events land in two places:

- `log_path` – an on-disk JSONL file that rotates once it reaches the configured
  size (`compliance.max_log_bytes`, default 64 MiB)
- `pipeline_spool_dir` – per-event JSON blobs ready for downstream shipping

Every correlation identifier (client network, descriptor, circuit, exit-route
IDs, bandwidth measurement, relay, verifier, and adapter destination) is
recorded only as a field-domain-separated keyed BLAKE3 digest. Negotiated
capability labels and bounded stable reason codes remain in clear text.
Compliance logging therefore requires
`compliance.hash_salt_path` to name a direct, owner-private, single-link file
containing exactly 64 lowercase hexadecimal bytes with no newline. The key path
is redacted from debug output. The log and optional spool directories must be
pre-provisioned as owner-owned mode-`0700` directories; files are mode `0600`.

Beyond the handshake lifecycle, the relay also records:

- `circuit_closed` — emitted when a QUIC circuit terminates, including the
  observed lifetime, negotiated padding/KEM set, and the post-close active
  circuit count. Its `reason` is one of `closed_by_client`, `closed_by_relay`,
  `timed_out`, `reset`, `transport_error`, `transport_unavailable`,
  `relay_shutdown`, `task_failed`, `transport_trust_expired` and `cancelled`.
  A client chooses the text of its own close, so that text is not logged.
- `exit_route_opened` — emitted before an exit adapter serves a route,
  capturing keyed hashes of the channel/route/stream/room identifiers, access
  mode, optional padding budget, and keyed hashes of the configured multiaddr
  and adapter target.
- `exit_route_rejected` — emitted when exit routing fails, preserving the
  stream type, keyed channel hash (if known), and stable rejection code so
  operators can correlate policy denials without persisting raw identifiers.
- `exit_route_closed` — emitted when an opened route ends, with a stable reason.
- `bandwidth_proof` — emitted for every authentic measurement, with `accepted`
  and, for one that does not count, the reason (`duplicate_measurement`,
  `foreign_relay`, `epoch_outside_window` or `incentive_capacity`).
- `records_lost` — states how many records are missing before it (`count`).

These events follow the same hashing rules for remote addresses and are written
to both the rotating JSONL log and the audit spool directory.

### What a record guarantees

One thread writes all records and syncs them in batches. The queue in front of it
is bounded:

- `handshake_accepted`, `exit_route_opened` and an accepted `bandwidth_proof` are
  on disk before the relay acts. The relay refuses the circuit, the route or the
  proof when the queue is full, when the disk fails, or when it does not answer
  in time.
- `circuit_closed` and `exit_route_closed` always get a place in the queue. Their
  number is bounded by the circuits and routes that are open.
- Rejections share a small part of the queue, because anyone can cause them.
  Those that do not fit are counted in `records_lost` and in the
  `soranet_compliance_records_lost_total` metric.

A record of the first group states that the relay was about to act, and it can
stand alone: the circuit may end while it waits for the disk, or the disk may
answer after the relay has given up. Do not count `handshake_accepted` against
`circuit_closed`, or `exit_route_opened` against `exit_route_closed`.

A relay that stops completes the log as its last step and warns if the disk does
not confirm the remaining records in time.

## Shipping the spool directory

`scripts/soranet_audit_spool_shipper.py` packs spool files into archives and hands each
archive to a program of yours. The defaults match the systemd sample of the relay:

| Option | Default | Content |
| --- | --- | --- |
| `--spool-dir` | `/var/lib/soranet-relay/audit-spool` | Records that wait, `compliance.pipeline_spool_dir` |
| `--archive-dir` | `/var/lib/soranet-relay/audit-archives` | One JSON Lines file for each batch |
| `--processed-dir` | `/var/lib/soranet-relay/audit-processed` | Shipped records |

All three are distinct directories with mode `0700`, owned by the relay account. Spool and
processed directory must share a file system. The Kubernetes sample keeps its spool in
`/var/spool/soranet/audit` and ships no shipper.

```bash
scripts/soranet_audit_spool_shipper.py \
  --ship-command /usr/bin/scp '{archive}' audit@collector:/srv/audit/inbox
```

The command runs once for each archive, without a shell. It needs an absolute path to a
trusted executable and exactly one `{archive}` argument. `SORANET_AUDIT_ARCHIVE` holds the
same path. The environment is minimal. `--ship-env NAME` before `--ship-command` forwards one
variable, except those that change loaders or language paths. `--dry-run` changes nothing.

### Schedule

The systemd samples `soranet-audit-shipper.service` and `soranet-audit-shipper.timer` in
`tools/soranet-relay/deploy/systemd/` run the shipper every five minutes. Before you enable
the timer, install the script in `/usr/local/bin` and provide
`/usr/local/libexec/soranet-audit-ship`, which sends one archive to your collector. Without
this program every run fails and the records stay in the spool.

```bash
sudo systemctl enable --now soranet-audit-shipper.timer
```

Other deployments must schedule the script themselves. Alert if it fails or does not run: the
relay does not limit the spool, and it refuses circuits when the disk is full. Each record is one
file. Strangers can cause up to 512 refusal records at once and one per second after that, also
while nobody uses the relay. The shipper keeps what it has sent in `audit-processed`, so delete old
files there.

The Kubernetes sample has no shipper. Its claim for the spool, `soranet-relay-audit-spool`, has the
access mode `ReadWriteOncePod`, so another pod, for example of a CronJob, cannot mount it while the
relay runs. Run the shipper as a second container in the pod of the relay, or remove
`pipeline_spool_dir` from the configuration.

### What the shipper guarantees

- **At least once.** A record leaves the spool only after the command has succeeded. If a run
  fails or is killed before that, the next run ships the record again. The collector can
  therefore receive a record twice.
- **Stable names.** The name of an archive follows from its content. The same batch keeps its
  archive and name in every attempt, so a collector can discard a repeated file. A batch that
  was not full can grow between two attempts and then has another name.
- **Interrupted moves.** A shipped record gets a second link in the processed directory before
  its spool name is removed. The next run completes a move that stopped in between.
- **Large backlogs.** One run takes the oldest 100,000 records and says if more are waiting.
  Temporary files of a killed relay do not count.
- **One shipper.** A lock on the spool directory makes a second concurrent run fail.
- **Refusals.** A record that is a link, larger than 256 KiB, not a JSON object or accessible
  to others stops the run with an error that names it. Nothing after it is shipped until you
  have dealt with it.

### Retention

The shipper deletes neither archives nor processed records, because they are evidence. Both
directories grow by about the size of the log. Remove files from them after your retention
period, and only while the timer is stopped. An archive may go once the collector has
confirmed it. Never remove a file from the spool by hand. A killed shipper can leave
`.compliance-archive-*` files, which may be deleted at the same time.

## Tuning congestion limits with metrics

The admin listener serves the metrics. It accepts loopback connections only, and every
request needs the bearer token of `admin_auth_token_path`. Run this on the relay host, as an
account that can read the token:

```bash
token=/etc/soranet/relay/secrets/admin-token
printf 'header = "Authorization: Bearer %s"\n' "$(cat "$token")" |
  curl -fsS --config - http://127.0.0.1:9090/metrics > metrics.txt
scripts/soranet_guard_capacity_report.py \
  metrics.txt \
  --mode entry \
  --max-circuits 12 \
  --handshake-cooldown 250
```

`--config -` keeps the token out of the process list. For remote collection, see the
[deployment guide](../../tools/soranet-relay/deploy/README.md).

The report uses these counters:

- `soranet_handshake_success_total`
- `soranet_handshake_failure_total`
- `soranet_handshake_throttled_cooldown_total`
- `soranet_handshake_throttled_remote_quota_total`
- `soranet_handshake_throttled_emergency_total`
- `soranet_handshake_capacity_reject_total`

It can suggest a higher `max_circuits_per_client` or a shorter cooldown. Keep the first within
`max_active_circuits`. It suggests neither while handshakes meet a quota or the emergency list,
because looser limits would then help an attacker. The report fails if the mode is absent, a counter is missing or a setting is not positive.

These metrics show the cause of a throttled handshake:

- `soranet_handshake_throttled_remote_quota_total`
- `soranet_handshake_throttled_cooldown_total`
- `soranet_handshake_pow_difficulty`
- `soranet_abuse_remote_cooldowns`, the number of cooldowns in effect

A `handshake_rejected` record has an optional `throttle` object with the scope, cooldown,
burst limit and observation window.

## CLI Overrides for Staging

When experimenting in staging environments, the relay binary now exposes knobs
to override JSON configuration values without editing the base files:

- `--max-circuits-per-client`
- `--handshake-cooldown-millis`
- `--compliance-pipeline-spool-dir`
- `--compliance-max-log-bytes`
- `--compliance-max-backup-files`

These flags are applied before the runtime validates the configuration, so the
same invariants (non-zero rotation size, valid paths) still hold.

## Operational Checklist

1. Provision the log parent and optional spool directory with mode `0700`, and
   ensure `/var/log/soranet/relay_compliance.jsonl` rotates and retains the
   expected number of backups (default five).
2. Schedule the audit shipper, alert on its failures and set a retention period for its
   archives and processed records.
3. Monitor `soranet_guard_descriptor_commit` to confirm guard manifests match
   the directory consensus.
4. Review capacity reports weekly and adjust relay flags as traffic scales.
