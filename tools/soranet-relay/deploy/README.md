# SoraNet Relay Deployment Manifests

This directory provides opinionated deployment artefacts for the reference
`soranet-relay` daemon. The manifests are intended as starting points for
operators and integrators; review and harden them for your own environment
before production use.

The relay opens no QUIC listener yet, so these manifests cannot serve traffic.
[Transport qualification](../../../specs/soranet/transport_qualification.md)
states why and which evidence would change that.

The samples cover two common targets:

1. `systemd` units for bare-metal or VM deployments.
2. A Kubernetes `Deployment` with accompanying `ConfigMap`, `Secret`, and
   dedicated persistent-volume resources.

All manifests consume the same Norito JSON configuration file and rely on the
`RelayDescriptorManifestV1` secret format documented in
`specs/soranet_handshake.md`.

The first-release loader admits relay configuration JSON up to 1 MiB, with at
most 8,192 entries in one collection, 32 levels of nesting, and 128 KiB in one
decoded string. It
admits descriptor-manifest JSON up to 16 KiB, with at most 8 entries in one
collection, 16 entries overall, 4 levels of nesting, 8 KiB in one decoded
string, and 12 KiB of decoded strings in total. SRCv2 certificate bundles use
their protocol-defined 64 KiB maximum, while authenticated guard-directory
snapshots can be up to 5 MiB. All four inputs must be direct regular files:
symbolic links/reparse points and files
replaced or changed during a read are rejected. Publish rotations by writing a
complete bounded file and atomically renaming it into place before restarting
the relay; do not mutate a configured file in place while startup is reading
it.

## Directory Layout

- `config/relay.entry.json` – sample relay configuration suitable for entry
  nodes. Edit the listen addresses, capability policy, proof-of-work settings,
  descriptor commitment, certificate bundle and issuer keys, congestion limits,
  and compliance logging target before use. The exact-length repeated-byte
  issuer values are deliberately non-production placeholders. The
  `guard_directory` block points at the current
  `GuardDirectorySnapshotV2` emitted by the directory publisher; update the
  `snapshot_path` and `expected_snapshot_digest_hex` whenever a new consensus
  bundle is promoted so the relay can fail fast if its pinned descriptor
  diverges from the published directory.
- `config/relay-descriptor-manifest.sample.json` – companion manifest that
  supplies only the Ed25519 identity seed and raw ML-DSA-65 signing key. Its
  placeholders are intentionally invalid; replace both and inject the real
  manifest only as a runtime secret. Static ML-KEM fields are not part of this
  schema because the handshake encapsulates only to client-provided ephemeral
  KEM shares.
- `systemd/` – unit files and environment examples for Linux hosts.
- `kubernetes/soranet-relay.yaml` – namespace-scoped resources that mount the
  configuration and manifest into the container filesystem.

## Using the systemd unit

1. Create the dedicated `soranet` user and group, then install the
   `soranet-relay` binary (for example under `/usr/local/bin/`). The unit does
   not use `DynamicUser` because the replay ledgers, compliance records, and
   guard-pinning evidence must retain one stable owner across restarts.
2. Copy `config/relay.entry.json` to `/etc/soranet/relay/relay.json` and edit
   the policy values:
   - Set `listen` to the desired public bind address. `admin_listen` must stay
     on a loopback address. Set `admin_auth_token_path` to a file with
     32–256 random printable ASCII bytes. The relay account must own it, with mode
     `0400` or `0600`; the relay rejects any group or other permissions. Export admin telemetry through a
     separately authenticated and encrypted local proxy when remote scraping is
     required.
   - Configure durable TLS certificate/private-key files for every relay.
     Production has no self-signed transport path. The dual-signed relay
     certificate and authenticated guard-directory entry must select an exact
     endpoint whose TLS server name and leaf SPKI SHA-256 match the served leaf;
     startup fails closed on any absence or mismatch. VPN exits additionally
     require the signed exit role and VPN endpoint tag.
   - Update the `descriptor_commit_hex` to match the directory-issued descriptor
     and point `descriptor_manifest_path` at the location of the private
     manifest. Inline identity secrets are rejected. Give the manifest and TLS
     private key mode `0600`; symbolic links and group/other permissions fail
     startup. The sample assumes `/etc/soranet/relay/secrets/`.
   - Set `handshake.certificate.bundle_path` to the direct regular SRCv2 bundle
     issued for this relay. Replace the sample's repeated-byte issuer values
     with the bundle issuer's exact Ed25519 public key (64 lowercase hex
     characters) and ML-DSA-65 public key (3904 lowercase hex characters).
     Both issuer fields and both certificate signatures are mandatory; the
     configured keys must verify the same bundle that is embedded in the
     authenticated guard-directory entry.
   - Provision the descriptor manifest as exactly version 1 with both mandatory
     fields: `identity.ed25519_private_key_hex` (64 lowercase hex characters)
     and `identity.mldsa65_private_key_hex` (8064 lowercase hex characters).
     The signing keys must derive the Ed25519 and ML-DSA-65 identities in the
     relay's dual-signed certificate. Every field is mandatory and aliases or
     static ML-KEM fields are rejected as unknown. Relay-side KEM encapsulation
     uses the public shares supplied in each client handshake and requires no
     persistent relay KEM key pair.
     Inject this manifest at runtime from an owner-private secret store; never
     place private keys in the public relay configuration, an image, or a
     committed deployment file.
   - Place the latest guard directory snapshot (for example under
     `/etc/soranet/relay/guards/current_snapshot.norito`) and set the
     `guard_directory` block so the runtime can verify that the descriptor
     commitment and authenticated certificate bundle published by the directory
     match the local configuration. First-release snapshots and relay
     certificate configuration require both Ed25519 and ML-DSA-65 signatures. Use the
     required `expected_snapshot_digest_hex` field to pin the domain-separated
     BLAKE3 digest printed by `soranet-directory build`. Distribute that digest
     over an independent governance channel; the snapshot's embedded
     `directory_hash` does not authenticate its issuer set. A configured
     directory always requires an exact relay entry whose identity, descriptor
     commitment, and certificate match the local relay; startup fails if
     membership is missing or stale.
   - Configure `guard_directory.pinning_proof_path` to a writable location
     (the sample uses
     `/var/lib/soranet-relay/guard-pinning-proofs/relay.json`). After every
     successful validation the relay rewrites this JSON proof with the relay id,
     descriptor commit, directory hash, issuer fingerprint, validity window,
     and relay weights advertised in the snapshot so directory publishers and
     auditors can ingest deterministic guard pinning evidence. This evidence is
     sourced from the authenticated snapshot rather than the private manifest.
     A configured proof path is mandatory persistence: failure to create or
     atomically replace the proof makes relay startup fail closed.
     Publishers can point `soranet-directory collect-proofs` at the directory
     containing these files (for example,
     `soranet-directory collect-proofs --snapshot snapshots/current.norito --proofs-dir /var/lib/soranet-relay/guard-pinning-proofs --out guard_pinning_summaries.json --overwrite`)
     to verify every submission against the committee-issued snapshot and export
     a JSON summary bundle for governance evidence packets. Directory publishers
     can also add `guard_pinning_proofs_dir` to the build configuration (or pass
     `--guard-proofs-dir` to `soranet-directory build`) so the snapshot compiler
     automatically collects and staples the verified proofs into the metadata
     without editing the JSON by hand.
  - Review the `congestion` block (`max_circuits_per_client`,
    `max_active_circuits`, `handshake_cooldown_millis`) and tune it for your
    operator policy.
  - Keep `pow.revocation_store_path` on durable storage writable only by the
    relay account. The sample systemd unit creates `/var/lib/soranet-relay`
    automatically. Startup fails closed if this replay ledger cannot be read or
    parsed; do not delete it while unexpired tickets exist. V1 admits at most
    65,536 active records. Reads require a stable direct regular file and use
    explicit Norito allocation/depth limits; writes use a unique, bounded
    temporary file and atomically replace the durable snapshot.
  - The sample enables `pow.token` with a placeholder key, and the relay refuses to
    start with it. Set `pow.token.issuer_public_key_hex` to the ML-DSA-44 public key
    of your token issuer (2,624 lowercase hex characters), or remove the
    `pow.token` block if you issue no tokens.
  - When `pow.token.enabled` is true, keep
    `pow.token.replay_store_path` on the same class of durable storage. Active
    token records are never evicted; exhausted capacity rejects new token
    admissions, and malformed/over-capacity snapshots fail startup. The v1
    capacity ceiling is 65,536; the snapshot reader and atomic writer apply the
    same stable-file, decoder, and encoded-byte bounds as the ticket ledger.
    If `pow.token.revocation_list_path` is configured, the file must exist before
    the relay starts, and the relay account must be able to read it. Create it once:

    ```sh
    echo '[]' | sudo install -o root -g soranet -m 0640 /dev/stdin \
      /etc/soranet/relay/token_revocations.json
    ```

    The relay reads it again every `pow.token.revocation_refresh_secs` (default 30). While the file
    is missing or invalid, the relay refuses all admission tokens, logs the cause
    and counts the attempts as `store_error` in `soranet_token_verify_total`.
    The Norito JSON document must be a flat array of at most 8,192 unique 32-byte token IDs written as
    64 decoded hex characters each. The loader admits at most 4 MiB of raw JSON,
    512 KiB of aggregate decoded string data, and opens only a stable direct
    regular file (not a symbolic link or reparse point). The
    `soranet_admission_token revoke` command writes the same sorted, lowercase
    canonical form and refuses to grow a list beyond the entry cap.
  - For VPN exits, set `vpn.helper_ticket_issuer_public_key_path` to a direct,
    single-link, owner-private file containing exactly the VPN operator's
    Ed25519 public key as 64 lowercase hexadecimal characters, with no prefix,
    whitespace, or newline. This must be the public half of the Torii operator
    key that signs quotes and helper tickets; startup fails closed if the file
    is absent, mutable by another user, replaced during its bounded read, or
    not a canonical Ed25519 key. Provision that same public key at the local
    helper's fixed root-custodied trust-anchor path documented in
    `specs/soranet_vpn.md`.
  - Place `vpn.helper_ticket_replay_store_path` on that same
    operator-protected durable volume and size
    `vpn.helper_ticket_replay_store_capacity` for the maximum number of
    simultaneously unexpired leases. Helper-ticket redemption is not accepted
    until this ledger is fsynced; corruption, write failure, lock contention,
    or capacity exhaustion fails closed. V1 caps it at 65,536 active entries
    and uses stable direct-file reads, explicit decode limits, and unique
    bounded atomic replacement. The ledger's persisted clock
    high-water mark also prevents a wall-clock regression from reopening an
    expired redemption. Do not delete or roll back the ledger while any
    recorded helper ticket remains valid.
  - The VPN defaults suit most exits. These settings are worth a look:
    - `vpn.egress_rate_bytes_per_sec` (default 12,500,000) and
      `vpn.egress_burst_bytes` (default 65,536) limit the cells that each circuit
      may send. Choose them by the capacity of the host. The default carries about
      62.5 Mbit/s of full packets.
    - `vpn.usage_voucher_credit_window_bytes` (default 1 MiB, 256 KiB to 16 MiB) is
      how far a client pays ahead. Raise it for clients with long round trips.
    - `vpn.usage_voucher_max_age_ms` (default 15,000, 2,000 to 30,000) is the paid
      time ahead, and how long a client may stall before its circuit ends.
    - `vpn.usage_voucher_setup_timeout_ms` (default 30,000, at most 120,000) limits
      the wait for the first voucher. It must not be below the previous value.
    - `vpn.clock_skew_allowance_ms` (default 5,000, at most 30,000) is the accepted
      difference to a client clock. Keep the relay clock synchronized.

    [Vouchers and billing](../../../specs/soranet_vpn.md#vouchers-and-billing)
    explains the rules behind them.
   - Set the `compliance` block to match your log retention requirements.
     Compliance logging is disabled by the Rust configuration default and has
     no default log or spool path. The deployment sample explicitly enables
     JSON Lines output at `/var/log/soranet/relay_compliance.jsonl`, rotates at
     64 MiB with seven backups, and mirrors each event into
     `/var/lib/soranet-relay/audit-spool`. If `max_backup_files` is omitted, the
     code default is five. Remote hashes are salted so auditors can correlate
     events without exposing client identities.
     [Shipping the spool](../../../specs/soranet/relay_audit_pipeline.md#shipping-the-spool-directory)
     explains `systemd/soranet-audit-shipper.timer`. Nothing else empties the spool.
3. Place the descriptor manifest (for example copied from
   `config/relay-descriptor-manifest.sample.json`) at
   `/etc/soranet/relay/secrets/relay-descriptor-manifest.json` with
   permissions `0400` or `0600` and ownership restricted to the relay operator.
   Replace both deliberately invalid sample placeholders; the loader
   rejects missing, extra, aliased, nested, uppercase, or all-zero identity
   material, including any static ML-KEM field, or either signing identity that
   differs from the authenticated relay certificate.
   Create `/etc/soranet/relay/secrets/admin-token` with at least 32 random
   printable ASCII bytes and permissions `0400` or `0600`; do not place this bearer token in the JSON
   configuration or an environment variable.
4. Optionally create `/etc/soranet/relay/relay.env` using
   `systemd/relay.env.example` to set `RUST_LOG` or other environment variables.
5. Copy `systemd/soranet-relay.service` to `/etc/systemd/system/` and adjust the
   user/group if using a different stable dedicated account. At service start,
   systemd creates `/var/lib/soranet-relay` and `/var/log/soranet` with mode
   `0700`; `ExecStartPre` creates the `audit-spool` and
   `guard-pinning-proofs` leaves under the state directory with the same mode.
   The unit's `UMask=0077` keeps newly created files owner-private. Do not move
   compliance or proof paths outside these managed directories without
   pre-creating their complete canonical parent chain with the relay user as
   owner and mode `0700` on each writable leaf.
   The unit confines the relay: it has no capabilities, sees no home directories and
   can write only to these two directories. A path elsewhere, for example
   `/var/spool/soranet` for `vpn.receipt_spool_dir`, needs a line `ReadWritePaths=` in a
   drop-in (`systemctl edit soranet-relay`). A listener on a port below 1024 needs the
   matching capability there, or a lower `net.ipv4.ip_unprivileged_port_start`.
6. Give the relay's receive buffer room. The kernel drops packets of all circuits while the
   receive buffer is full, and the default of Linux holds about 5 ms of 100 strict
   circuits. The relay requests 8 MiB and logs a warning if the kernel grants less:
   ```
   echo net.core.rmem_max=8388608 | sudo tee /etc/sysctl.d/60-soranet-relay.conf
   sudo sysctl --system
   ```
   `UdpRcvbufErrors` of `nstat -az` counts the dropped packets of the host.
7. Reload the systemd daemon, enable the unit, and start the service:
   ```
   sudo systemctl daemon-reload
   sudo systemctl enable soranet-relay
   sudo systemctl start soranet-relay
   ```
8. Confirm the QUIC listener is reachable, query the loopback admin endpoint
   with its bearer token, and monitor logs via
   `journalctl -u soranet-relay`.

The unit intentionally has no reload action because the relay does not support
SIGHUP configuration reload. Use `systemctl restart soranet-relay` after an
atomic configuration replacement. A normal stop/restart sends SIGTERM, which
the relay handles like Ctrl-C:

1. It refuses new connections and gives open circuits `shutdown.drain_timeout_millis`
   (default 10,000; at most 600,000) to complete the streams that they serve.
   Idle circuits and VPN tunnels end at once.
2. It closes the circuits that are left and completes their records.
3. It records its uptime and completes the compliance log. The admin listener
   ends last.

A clean stop with the default takes less than 60 seconds even if every step
reaches its limit. The systemd unit and the Kubernetes manifest wait that long
before they kill the process. Raise `TimeoutStopSec` and
`terminationGracePeriodSeconds` by the same amount as the drain timeout, or a
kill cuts off the last records. The last lines of the log show how a stop went:
how many circuits needed more than the drain timeout, and how many did not
complete their records. Nobody reads the metrics of a relay that has stopped.

The relay does not start if it cannot open its admin listener. After the start,
an accept error does not end the listener: the relay counts it in
`soranet_admin_accept_errors_total` and tries again within a second.

The relay requires `SNR1` protected records on every post-handshake application
stream. There is no plaintext-stream compatibility mode: clients must retain
the hybrid handshake session key and derive the direction- and stream-specific
ChaCha20-Poly1305 record keys. The shipped Sora VPN helper implements this
protocol. Relay QUIC endpoints reject TLS 0-RTT and the helper does not offer
it, so application traffic cannot precede authenticated hybrid key derivation.
The relay preloads its TLS identity and authenticated transport trust at
startup. VPN helper tickets that outlive the authenticated directory snapshot
are rejected, so rotate the snapshot, certificate, and TLS identity together
and restart the relay before the current trust interval expires. An exit has to
[let its leases end](#rotate-the-trust-of-a-vpn-exit) first.

### After a wrong clock

The replay stores remember the latest time that they have seen, and refuse
everything that expires before it. If the clock of the host was ahead and is
then corrected, the relay would refuse honest clients until the old time is
reached. It therefore does not start when a store is more than 30 seconds ahead,
and names the store. Order the unit after a working time service: enable
`systemd-time-wait-sync.service`, or the equivalent of your time daemon, so that
`time-sync.target` means that the clock is correct.

If the clock is correct now and the lead is too long to wait for:

1. Stop the relay.
2. Wait for the longest lifetime of the credentials in the named store:
   `pow.max_future_skew_secs` for the ticket store, `pow.token.max_ttl_secs` plus
   `pow.token.clock_skew_secs` for the token store, `vpn.lease_secs` for the VPN
   helper-ticket ledger, two minutes for both Kaigi stores, 15 minutes for the
   private-read ticket ledger. After that, no credential that was made with the right
   clock can be used a second time.
3. Move the store and its `.lock` file away, and start the relay. It creates an
   empty store. For the private-read ticket ledger, move everything in
   `private_read.state_path` away, because the relay enrolls only in an empty folder.

A credential that was made while the clock was wrong becomes valid when that time comes.
The new store does not know it, so whoever kept it can use it once more. If you cannot
accept this, wait until the old time is reached, or replace what the credentials are bound
to: the issuer key for tokens, the identity of the relay for tickets.

Do not do this with `vpn.receipt_spool_dir`. It holds money: the relay continues
or settles the open VPN sessions from these files, and the operator is paid with
them. While the relay is stopped, no session is settled, so start it again well
before the settlement grace is over (see [Submit a settlement](#submit-a-settlement)).

### Backups of the replay stores

The relay checks before each use that a store is still its own file. A hard
link, `chown`, `chmod` or a security relabel of a store or its `.lock` file makes
that check fail, and the relay then refuses all clients until a restart. Exclude
the stores from hard-link backups. `soranet_admission_faults_total` counts the
refused clients, `soranet_private_read_ledger_faults_total` those of the private-read
service, and `dashboards/alerts/soranet_relay_rules.yml` has an alert for each.
A restored old copy of a store would allow replays, so a backup has no use.

## Using the Kubernetes manifests

The sample manifest targets the `soranet` namespace and runs one relay identity
behind a ClusterIP service. A dedicated `ReadWriteOncePod` claim supplies the
authenticated guard snapshot without subjecting its valid 5 MiB payload to the
1 MiB Kubernetes Secret limit. Replay state, compliance logs, and audit spool
use separate `ReadWriteOncePod` claims. This access mode prevents a second pod
anywhere in the cluster from mounting one identity's custody volume; the
selected CSI driver and cluster must support it. The claims survive pod
replacement and rollouts; retention after PVC deletion remains the selected
StorageClass's policy. A relay identity must have exactly one
authoritative ledger: scale out by deploying separate relay identities and
descriptors, not by cloning one identity across pods with independent replay
state. The sample uses the `Recreate` update strategy so a rollout cannot
overlap two processes using the same identity; the relay also takes an
exclusive process-lifetime sidecar lock on each replay ledger and fails startup
if another owner is active. Before applying it:

1. Replace the inline configuration under `ConfigMap.data["relay.json"]` with
   policy values produced by your directory tooling. In particular, replace
   both exact-length repeated-byte `handshake.certificate` issuer placeholders
   with the Ed25519 and ML-DSA-65 issuer public keys for the mounted SRCv2
   bundle. ConfigMap projections are symbolic links, so the init container
   copies `relay.json` into a memory-backed volume as an owner-readable direct
   regular file. Changes become active only after the pod is recreated.
2. Replace the descriptor manifest under
   `Secret.stringData["relay-descriptor-manifest.json"]` with the exact
   Ed25519 seed and raw ML-DSA-65 private key issued for the relay. Replace both
   deliberately invalid placeholders together; the relay accepts no aliases,
   extra metadata, or static ML-KEM fields. Both derived signing identities
   must match the authenticated relay certificate. Inject the completed value
   through a runtime Secret or external secret provider; never commit real keys
   to this manifest.
   - Replace `Secret.data["relay-certificate.cbor"]` with the base64 encoding
     of the exact binary bundle. `stringData` is used only for textual secrets;
     do not coerce binary CBOR bytes through UTF-8. The guard snapshot is not a
     Secret value and must be provisioned through its dedicated claim.
   - Replace `Secret.stringData["admin-token"]` with at least 32 random
     printable ASCII bytes. Because Kubernetes Secret projections are symlinks,
     the sample init container copies the `0400` projection into a fresh
     memory-backed `emptyDir`, changes ownership to the relay UID, and leaves
     direct `0400` files for the relay to read.
3. Populate the root of the `soranet-relay-guard-snapshot` claim with an exact
   binary file named `current_snapshot.norito`; do not put it in a Secret or
   ConfigMap. On first provisioning, create/bind the named claim from the PVC
   document before applying the remaining resources; the later full apply is
   idempotent for that claim. For first provisioning and every replacement:
   - Scale `deployment/soranet-relay` to zero and wait for its pod to terminate,
     then mount the claim read-write in one short-lived operator pod whose image
     is pinned by a verified `sha256` digest.
   - Copy the new snapshot to a temporary name on that volume, reject it if it
     exceeds 5,242,880 bytes, verify its domain-separated BLAKE3 digest against
     the value distributed through the independent governance channel, set
     mode `0400`, atomically rename it to `/current_snapshot.norito`, and run
     `sync` before unmounting the claim.
     Never overwrite the live inode in place.
   - Remove the writer pod, update
     `ConfigMap.data["relay.json"].guard_directory.expected_snapshot_digest_hex`
     to that verified digest, and scale the relay back to one. The init
     container rejects a missing, symbolic-link, or oversized source and copies
     the accepted bytes into the memory-backed direct-file volume before
     startup.
   This makes kube-managed relays refuse to start if the pinned descriptor or
   authenticated certificate bundle diverges from the directory publisher's
   artefacts. The sample writes `guard_directory.pinning_proof_path` to
   `/var/lib/soranet-relay/guard-pinning-proofs/relay.json` on the persistent
   state claim, so the evidence survives pod replacement.
   Aggregating these artefacts no longer requires bespoke scripts—run
   `soranet-directory collect-proofs --snapshot <path> --proofs-dir <mounted-volume>`
   inside your build/publisher environment to verify every submission and emit
   the JSON summaries that governance expects.
4. Adjust the congestion/compliance blocks in the inline configuration to match
   your policy (limits propagate directly to the runtime guard counters and
   compliance logger). The init container sets the compliance log and spool
   mount roots to relay-owned mode `0700`; startup fails closed if the storage
   backend cannot preserve Unix ownership and modes. Both are persistent in
   this sample. Size them for the configured log rotation and shipper backlog,
   and configure the StorageClass reclaim/backup policy explicitly.
5. Bind `soranet-relay-guard-snapshot`, `soranet-relay-state`,
   `soranet-relay-audit-spool`, and `soranet-relay-compliance-logs` to storage
   appropriate for the cluster. Persistent state backends must support fsync,
   atomic same-directory rename, single-link regular files, and stable Unix
   ownership/modes. The relay refuses startup if a persisted spent-ticket,
   consumed-token, or consumed VPN helper-ticket snapshot is unreadable or
   malformed. The pod deliberately has no `fsGroup`: its root init container
   sets the writable custody roots to UID/GID 65532 and mode `0700`, while the
   copied configuration/private leaves are mode `0400` beneath root-owned mode
   `0755` directories. Do not add a pod-level group policy that recursively
   widens persistent `0600` files during replacement. The init container drops
   every Linux capability, then adds only `CHOWN`, `FOWNER`, and `DAC_OVERRIDE`:
   these are required to repair ownership/modes and traverse custody volumes
   left owner-private by a previous relay pod. Do not expand this set; a storage
   backend that cannot be initialized under it is incompatible with the sample.
   Keep the relay's process-lifetime advisory locks even with
   `ReadWriteOncePod`, because storage access mode is not a substitute for
   fail-closed application ownership.
6. Replace both all-zero image digest placeholders with immutable, audited
   digests for the relay and init-container images; the unmodified manifest is
   deliberately non-deployable. Adjust resource requests and security context
   as needed. The sample deliberately does not publish or probe the
   admin listener through the pod IP. For remote Prometheus collection, add a
   co-located scraper/proxy that reads the bearer token, talks to
   `127.0.0.1:9090`, and exposes metrics over an authenticated encrypted
   transport.
7. Set `net.core.rmem_max` to 8,388,608 on the nodes that run the relay, as described
   for the systemd unit. A pod cannot set it. Then apply the manifest:
   ```
   kubectl apply -f kubernetes/soranet-relay.yaml
   ```
8. Expose the QUIC service externally using your preferred ingress mechanism
   (for example, a LoadBalancer Service or MetalLB) and map UDP port 4433.
   The path must keep the client's source address, so set
   `externalTrafficPolicy: Local` on the Service. Without it Kubernetes may
   replace the address with that of a node. The relay would then count all
   clients as one, and a few of them would use up every per-client limit.

Both deployment paths expect deterministic configuration management. Whenever
you rotate keys, tweak capability policy, or change proof-of-work difficulty,
replace the configuration/manifest files and restart the daemon to ensure the
relay advertises the updated settings. Use the `--max-circuits-per-client` and
`--handshake-cooldown-millis` CLI flags for rapid congestion tuning, and the
`--compliance-pipeline-spool-dir`/`--compliance-max-log-bytes` overrides when
experimenting in staging without editing the base JSON. Pair these with
`scripts/soranet_guard_capacity_report.py` and
`scripts/soranet_audit_spool_shipper.py` to analyse metrics and ship compliance
archives.

The metrics endpoint (`/metrics`) now exposes the guard descriptor commitment via
`soranet_guard_descriptor_commit{mode="…",commit="…"} 1`, making it easy to
validate that the pinning material served to clients matches the directory
consensus.

When compliance logging is enabled, `compliance.hash_salt_path` is mandatory and
must name an owner-private, direct, single-link file containing exactly 64
lowercase hexadecimal characters with no newline. The relay uses those 32 bytes
as the keyed BLAKE3 key for endpoint pseudonyms; never place the key inline in
the public relay configuration.

## VPN exit

A relay with an enabled `vpn` section sells tunnel sessions. The relay checks the
tickets, meters the traffic and keeps the settlement records. A second process,
`sora-vpn-backend`, owns the tunnel interfaces, the firewall and address
translation. It needs Linux and more privileges than the relay, so run it as a
service of its own on the same host. Without VPN traffic, leave `vpn` disabled.

### Connect the relay and the backend

Both sides check each other before the first session byte:

| Relay setting | Backend setting | Value |
|---|---|---|
| `vpn.backend_endpoint` | `SORANET_VPN_BACKEND_ENDPOINT` | `unix:` and the absolute socket path; the default of both is `unix:/run/sora-vpn-backend.sock` |
| `vpn.backend_bootstrap_secret_path` | `SORANET_VPN_BACKEND_BOOTSTRAP_SECRET_PATH` | File with the same 64 lowercase hexadecimal characters and nothing else |
| `vpn.backend_expected_uid`, `vpn.backend_expected_gid` | `SORANET_VPN_BACKEND_ALLOWED_UID`, `SORANET_VPN_BACKEND_ALLOWED_GID` | Each side names the user and group of the other |

Each secret file belongs to the account that reads it, has one link and no
permissions for group or others. Every parent directory of the files and of the
socket belongs to that account or to root, and neither group nor others can write
to it.

The backend creates the socket with its own user and group and mode `0660`. The
relay account must therefore be a member of the backend's group, or the backend
must run with a group of which the relay account is a member, as the unit below does.
Otherwise the relay cannot open the socket, and every session ends with an
unavailable backend. The two `allowed` and `expected` settings compare
the primary group of the other process; they give no access to the socket.

### Install the backend

`systemd/sora-vpn-backend.service` runs the backend as root, but only with the rights
that the network needs. Prepare the host as described below, then install:

```bash
sudo install -m 0755 sora-vpn-backend /usr/local/bin/
sudo install -m 0644 systemd/sora-vpn-backend.service /etc/systemd/system/
sudo install -d -m 0755 /etc/soranet/vpn-backend
sudo install -m 0600 systemd/vpn-backend.env.example /etc/soranet/vpn-backend/backend.env
openssl rand -hex 32 | tr -d '\n' | sudo install -m 0600 /dev/stdin /etc/soranet/vpn-backend/bootstrap.secret
sudo install -o soranet -g soranet -m 0400 /etc/soranet/vpn-backend/bootstrap.secret /etc/soranet/relay/secrets/vpn-bootstrap.secret
```

Write the numbers of the relay account into `backend.env`. In the relay configuration,
set `vpn.backend_endpoint` to `unix:/run/sora-vpn-backend.sock`,
`vpn.backend_bootstrap_secret_path` to the second secret file,
`vpn.backend_expected_uid` to 0 and `vpn.backend_expected_gid` to the result of
`id -g soranet`. Also set `vpn.receipt_spool_dir` and
`vpn.helper_ticket_replay_store_path` as described under
[Keep the settlement records](#keep-the-settlement-records). The default of the second
one is a relative path, which the relay cannot create under systemd. Then start the
backend and restart the relay:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now sora-vpn-backend
sudo systemctl restart soranet-relay
```

### Prepare the backend host

- The backend runs `ip`, `iptables`, `ip6tables`, `sysctl` and `conntrack` from
  `/usr/sbin`, `/sbin`, `/usr/bin` or `/bin`. It searches nowhere else.
- IPv4 and IPv6 are both served by default. A host without an IPv6 default route
  must start the backend with `--ipv6-forward=false`. The kernel needs IPv6 in any
  case, because every tunnel has an IPv6 address; `ipv6.disable=1` does not work.
- The kernel needs the iptables matches `conntrack`, `limit` and `connlimit` (module
  `xt_connlimit`). Without them the backend refuses to start or to serve a session.
- Set `net.netfilter.nf_conntrack_max` to at least 1,048,576 and
  `net.netfilter.nf_conntrack_buckets` to at least 262,144. Each client address may
  have 512 connections open at a time and open 512 at once and 16 per second after
  that. The kernel keeps a closed connection for two minutes, so 128 sessions with IPv4
  and IPv6 fill at most three quarters of that table. With a smaller table, a few
  clients can keep everybody else, also other services of the host, from opening
  connections. The same follows if you raise
  `net.netfilter.nf_conntrack_tcp_timeout_time_wait` above 120. The backend searches
  the table at the start and end of each session. With too few buckets a full table
  makes that take longer than the 10 seconds that a command has.
- If the host learns its IPv6 default route from router advertisements, set
  `accept_ra=2` for that interface. Otherwise the kernel drops the route as soon
  as forwarding is on, so the backend refuses to start.
- The backend's rules cannot overrule another firewall. If the host also uses
  `firewalld` or an own `nftables` ruleset, let it forward traffic between the
  tunnel interfaces and the exit interface.
- `SORANET_VPN_BACKEND_REPLAY_DIRECTORY` (default
  `/run/sora-vpn-backend-replay`) holds the used authentication values and the
  original forwarding settings. Only one backend can use it at a time.
- `SORANET_VPN_BACKEND_INTERFACE` (default `svpn`) is the name prefix of every
  interface and firewall chain of the backend. Use it for nothing else.

The exit serves the public Internet only. Clients cannot reach the host itself or
any private, shared, link-local or reserved address range, even when the host has
a route to it. The ledger gives every lease its own tunnel addresses, so several
exits can share one ledger without conflicts.

### Watch and recover the backend

The backend checks every minute that its firewall chains, the forwarding settings and the
default interfaces are still those of its start. A reload of the firewall
(`systemctl restart nftables`) or a new uplink changes them. The backend then ends with an
error that names the change, and systemd starts it again, which sets everything up. Until
then clients stay connected but reach nothing, so restart the backend yourself after such
a change.

A stopped backend restores the forwarding settings and removes its firewall
chains. After a crash, the next start does the same before it accepts a session.
Until then the leftover chains keep refusing tunnel traffic. When the backend
restarts, clients reconnect and keep their sessions.

The restored forwarding settings are those from before the backend started. This includes
`net.ipv4.conf.all.accept_redirects`, which the kernel changes together with forwarding. If other
software on the host needs forwarding, for example for containers, enable it in
`/etc/sysctl.d` before the backend starts. Otherwise a stop of the backend also ends
the forwarding of that software.

The backend serves at most 128 sessions at once. It closes further connections and
logs `session capacity reached`. Those clients learn that the exit is unavailable
and try again.

The backend never lets its clock go back, because an old authentication message
could then be used again. If the host clock was ahead for a while, the log says
that bootstraps stay stale until the clock catches up. To recover sooner, correct
the clock and stop the relay and the backend. Give both a new shared secret,
which makes every old message worthless. Then empty the replay directory, but
keep the file `.host-forwarding` if it is there, and start both again.

### Rotate the trust of a VPN exit

A ticket names the directory snapshot, the certificate and the TLS key of the relay.
A client cannot continue its session after a restart of the relay with another value
of any of them. Its traffic stays blocked until the ticket expires. Therefore:

1. Stop the offer: set `network.soranet_vpn.enabled = false` on every Torii node that
   sells this exit, and restart it. Open sessions go on. A client that has paid but
   has no ticket yet gets the whole fee back after the grace time.
2. Wait `network.soranet_vpn.lease_secs`, 10 minutes by default. Every lease ends by
   then, because its time counts from the quote. When `vpn.receipt_spool_dir` has no
   `.vpn-settlement-live-*.wal` file any more, the relay has settled all sessions. If one
   stays, look in the log for `a paid VPN session has no valid receipt`: the relay cannot
   settle that session and keeps its record for you.
3. Rotate the snapshot, the certificate and the TLS identity on the relay, and the
   guard directory of the Torii nodes. Restart both and enable the offer again.

A restart with the same trust needs none of this.

### Keep the settlement records

Create a private directory with mode `0700` for `vpn.receipt_spool_dir`, for
example `/var/spool/soranet/vpn-receipts`. A relay with VPN service does not start
without it. With the systemd unit, also allow the relay to write there
(`ReadWritePaths=/var/spool/soranet`). Keep it and `vpn.helper_ticket_replay_store_path` on storage that
survives restarts, and never restore either of them from a backup.

- **During a session** the directory holds one `.vpn-settlement-live-*.wal` file
  per session, with the newest client voucher and the usage so far. The relay
  updates it every 10 seconds. After a crash the client can continue the same
  session, and the operator loses at most the usage since the last update.
- **After a session** the relay writes `vpn-settlement-<lease>.json` and removes
  the live file. A session ends when the client closes it or when its ticket
  expires, not when a connection breaks. A session without an accepted voucher
  produces no settlement file, because nothing can be claimed for it.
- **A failed write** stops all VPN service of the relay, since the state on disk
  is then uncertain. Free the disk and restart the relay. It recovers every
  session from the files.
- **The limit** is 8,192 files. The relay does not submit or delete settlement
  files. Submit each one, then archive or remove it. At the limit the relay
  refuses new sessions.

The usage in a receipt is what the relay delivered. It never exceeds what the
client signed for in advance, and cover traffic is not charged. The duration
comes from a clock that ignores changes of the system time.

### Submit a settlement

The ledger pays the operator only until some time after the lease has expired. That
time is `network.soranet_vpn.settlement_grace_secs` in the node configuration, 15
minutes by default. Afterwards anyone can refund the whole fee to the client. Settle
every few minutes, for example from a timer. A client cannot open its next lease
before the current one is settled or refunded.

`soranet_vpn_settlement` verifies a settlement file and prints its `SettleVpnLease`
instruction. It needs no key and no network. Build it with
`cargo build -p soranet-relay --features dev-tools --bin soranet_vpn_settlement`.
The `iroha` command signs the
instruction with the operator account and keeps it in a private directory, so that
a crash or a lost answer cannot hide the outcome:

```bash
soranet_vpn_settlement --artifact "$SPOOL/vpn-settlement-$LEASE.json" \
  | iroha --config "$OPERATOR_CONFIG" --fee-payer authority \
      tx prepare --journal "$SETTLEMENTS/$LEASE"
```

```bash
iroha --config "$OPERATOR_CONFIG" tx submit --journal "$SETTLEMENTS/$LEASE"
```

- The tool refuses with `try again in N s` and prints nothing until the newest time
  in the file is 60 seconds old. Before that, the ledger could refuse the evidence
  because the time of a block may lag behind. Let the timer try again later.
- The state `Applied` means that the fee is paid. Archive or remove the settlement
  file only then.
- If the result is unclear, repeat `iroha tx resume` with the same directory. It
  only reads.
- If the transaction expired without being applied, prepare a new one in a new
  directory. The ledger settles a lease only once, so a second attempt cannot be
  paid twice.
- A rejection with `vpn lease is not active` means that the lease was already
  settled or refunded.

Run the first command as the relay user, because the settlement file must stay
private to it. The operator key belongs to the user who runs `iroha`; the relay
never needs it.

## Private reads

The section `private_read` of the relay configuration adds the service for
private reads. It is off without that section. A relay with the section does not
start until the QUIC transport is qualified, like the general listener.
[Private reads](../../../specs/soranet/private_reads.md#relay-service) lists every
setting and its default. A deployment provides:

1. **An address of its own.** `listen` is a second UDP address. The relay
   certificate names the public endpoint under the tag `private-read` and pins
   the TLS key of `tls_certificate_path`. Do not reuse the certificate of the
   general listener.
2. **The relay directory.** `iroha app sorafs private-read update` verifies each
   approved publication and keeps the archive at `directory_path`. Run it under the
   account of the relay, from a timer that is much shorter than the lifetime of a
   directory. The relay looks for a new directory every `poll_secs`. After the
   current directory expires, it refuses every circuit.
3. **State that survives restarts.** `state_path` holds the spent tickets. Never
   restore it from a backup, never empty it, and never share it between two
   processes. The relay refuses to start when the ledger is missing from a used
   directory. After a loss, keep the relay stopped for the ticket lifetime of the
   approved directory, then start with an empty state directory. If the log reports
   a directory profile without a checkpoint, remove only `state_path/directory`
   while the relay is stopped.
4. **Memory.** Plan for `max_circuits` × 4 MiB on an exit, `max_pin_mib` for
   pinned objects, and `max_verifications` × the approved puzzle memory. The
   defaults are 256 MiB for circuits, 256 MiB for pins, and two verifications.
5. **Pinned objects, on an exit only.** The operator stores each public object in
   `pins_path` under its manifest digest. Removing the directory withdraws it.

`network_id` must equal `incentives.network_id` when both sections exist. Every
path is absolute, and the directories belong to the relay account with mode
`0700`. The systemd unit already creates `/var/lib/soranet-relay` that way, so
`/var/lib/soranet-relay/private-read/` is a suitable parent.

Watch `soranet_private_read_{refused,completed,failed}_total`. The service never
logs a peer, a route or a content name. `refused` counts circuits above
`max_circuits`, `max_pending` or `max_pending_per_source`. `failed` counts every
other circuit without a complete exchange. When nearly all of them fail, check the
expiry of the current directory and the clock first.

## Runtime endpoints and persistence

The relay exposes an authenticated admin HTTP listener at `admin_listen` for
operational telemetry and policy signals. The listener is accepted only on a
loopback address, and every route (including `GET /healthz`) requires
`Authorization: Bearer <token>` using the secret loaded from
`admin_auth_token_path`. Body framing headers, folded/malformed fields, and
duplicate authorization fields are rejected rather than interpreted:

- `GET /metrics` returns Prometheus metrics for handshakes, constant-rate lanes,
  privacy counters, and incentive summaries.
- `GET /privacy/events` returns NDJSON privacy events and drains the buffer on
  read.
- `GET /policy/proxy-toggle` returns NDJSON downgrade/proxy-remediation events
  for downstream policy feeds.

First-release privacy telemetry admits at most 16,384 events per in-memory
queue, 256 simultaneously open or completed buckets, 256 GAR category hashes
per bucket, and 256 bytes of detail per event. Configuration above those
ceilings is rejected; bounded JSON/Prometheus rendering drains or fails closed
without cloning the full retained queues.

The admission quota tracker retains at most 65,536 client networks: single IPv4
addresses and IPv6 /64 networks. Higher base or per-hop `max_entries` settings are
rejected at startup. While the tracker is full, unknown networks are admitted
without a quota and counted in `soranet_handshake_untracked_remote_total`. They
still have to solve the puzzle, and the limits on pending handshakes and circuits
still apply.
Attacker-influenced downgrade and token-outcome metric labels inspect at most
512 bytes, retain at most 64 bytes per label, and keep 256 distinct series per
family; excess cardinality is accumulated in one deterministic `other` series.
The congestion controller defaults to 4,096 globally active circuits and has a
first-release hard ceiling of 65,536. Global capacity is checked before a new
remote is retained; releasing a circuit atomically returns both its global slot
and its per-client tracking state. The circuit registry independently enforces
the same configured ceiling and uses fallible allocation before retaining a
negotiated circuit.

Persistence surfaces to wire into your ops pipelines:

- Compliance logs are written to the configured JSONL path and mirrored into
  `compliance.pipeline_spool_dir` for shipper automation. The relay refuses a
  circuit, an exit route or a bandwidth proof whose record is not on disk in
  time, so a full or failed disk stops new work. Alert on
  `soranet_compliance_records_lost_total`. Of refusals, which strangers can cause
  without limit, the log takes 512 at once and then one per second. The others are in
  that counter, and the log states how many are missing.
- Incentive snapshots can be enabled via `incentives.enable` and are written
  as Norito `.to` payloads under `incentives.spool_dir`. **Set this path**, for
  example to `/var/lib/soranet-relay/incentives`. The default `artifacts/incentives`
  is relative to the working directory. The systemd unit starts in `/`, where the
  relay cannot create it and refuses to start.
  An enabled relay needs `incentives.network_id` (the
  `hash:...` identity of its network) and at least one account in
  `incentives.trusted_verifier_ids`, and refuses to start without them. It accepts
  only measurements signed for that network. The accumulator defaults to 16 active epochs and
  4,096 measurement IDs per epoch, with hard ceilings of 256 epochs and 65,536
  IDs in aggregate; configuration whose product exceeds the aggregate ceiling
  is rejected. Snapshot encoding is capped at 4 MiB, the digest cache retains
  only the configured newest epoch window, and Prometheus rendering uses a
  fallibly reserved response corridor. After a restart, the counters of the
  current epoch start again, so the newest file of that epoch can hold less than
  an earlier one. Look at all files of an epoch, not only at the newest.
  The relay writes one file per epoch and one for each accepted measurement, and
  never deletes any. Remove old files yourself after you have compared them.
  While the disk refuses a snapshot, the relay keeps the epoch in memory and tries
  again every minute until the epoch leaves the window. A restart loses it. Alert
  on `soranet_relay_incentive_snapshots_unwritten`, and see
  `soranet_relay_incentive_snapshot_failures_total` for the failed attempts. At
  startup the relay removes unfinished `.iroha-incentive-snapshot-*` files if no
  other relay writes to the directory.
