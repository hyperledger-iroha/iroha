# Native validator config retirement

`iroha taira retire-validator-config --action prepare|install|restore --request-fd FD`
removes the retired `zk.halo2` table and the unused `soracloud_runtime.egress`
table shipped on Taira. The latter must contain exactly `default_allow = false`,
`allowed_hosts = []`, `rate_per_minute = 600` and `max_bytes_per_minute = 104857600`.
Other egress policies require operator review. The node continues to reject
the retired settings.

The updater accepts two exact retained non-provider profiles for expansion.
A new network starts with a 20 GiB profile of its own and needs no expansion.
The Kura limit covers blocks and FASTPQ records together. Exhausting it can
stall an append even on a host with free space.

| Setting | Original | First expansion | Current target |
| --- | ---: | ---: | ---: |
| Nexus local budget in bytes | 4294967296 | 5368709120 | 8589934592 |
| Kura basis points | 2500 | 4000 | 6250 |
| WSV snapshot basis points | 1250 | 1000 | 625 |
| SoraFS basis points | 6250 | 5000 | 3125 |

Migration requires the Taira chain ID and discriminant 369, one complete
input column, 256 MiB WSV memory, an explicitly disabled provider and
a 2.5 GiB SoraFS cap. The target allocates 5 GiB for Kura, 512 MiB for
snapshots and 2.5 GiB for SoraFS. Custom and provider profiles keep their
settings. An explicit lower Kura cap is preserved and prevents target
admission. The launcher requires Strict startup and the exact FASTPQ
policy. Emergency Fast startup skips the physical census and disables
the effective Kura limit, so this profile refuses it. During preparation,
the CLI applies the source-selected Sora defaults and the storage budget
to every projected config. It requires the same effective profile as the
daemon. A preserved provider or custom split cannot pass that check.
The prepared and installed receipts bind each projection by digest.
The retained 3.5 GiB aggregate limit leaves 1.5 GiB of the Kura budget outside
FASTPQ. Canonical history, pending publications and other owners draw
from that space. Measure their actual growth before admitting work.

For a migration the guest charges the maximum 4 GiB increase per seat on the filesystem
holding its canonical journal. On one shared device, these charges and
the 2 GiB filesystem headroom alone require 18 GiB free. Stage, replay,
evidence, configuration and rollback allocations are additional. Every
check measures free space again. A successful check allocates no space
and guarantees no retention horizon. Keep authenticated originals until
recovery and continuity are independently verified. DA availability
alone gives no authority to remove a Kura or FASTPQ record.

On 2536 the completed `ffabf65e9a` release already installed the target on
all four seats. For that exact predecessor, admission verifies five pinned
records, matches the prepared and installed rows in order, and checks each
current file identity against both the installation and post-start records.
The updater repeats these checks before each transfer and during replay.
The proven incremental Kura charge is zero. Per-device headroom, existing
disk use, staging, evidence and isolated replay copies still count. A
mismatched receipt or configuration on that predecessor stops the update.

Every other TOML value survives unchanged. The updater refuses `extends` and
`profile` and validates the result against the current environment-free schema.
If no retirement, expansion or RAM-LFE selection applies, the config keeps its
original bytes, inode and metadata. Use the CLI from the installed release to
verify its private projection before switching versions. The update chain checks
previous public receipts and revalidates private files only for the terminal
release.

## RAM-LFE programs

A validator executes a registered RAM-LFE program only when its config holds
that program's `[[torii.ram_lfe.programs]]` entry. To provision them, write the
whole table to `/data/taira-kusd/srv/taira/ram-lfe-programs.toml` as a root-owned
0600 file on the validator host before an update. The file holds one `programs`
array and nothing else. Each entry has `program_id`, `secret_hex`, `hidden_program_hex`,
an ML-DSA-87 `signer_private_key` matching the policy's resolver key, and
`receipt_ttl_ms` between 1 and 120000. These are private resolver values: keep
them out of Git, logs and command arguments.

The next update installs the same table in all four configs. Keep the file: an
unchanged file is a no-op, a changed file replaces the table, `programs = []`
removes it, and an absent file leaves the current table alone. Preparation keeps
one 0600 copy per validator as `.FILENAME.OPERATION.retirement-ram-lfe`, and
later checks read that copy.

## Custody

The v2 request prevents an older updater with a smaller capacity charge
from initiating this migration. The inherited root-private request has schema
`taira.validator-config-retirement.request.v2` and exactly
`schema`, `operation_directory`, and `owner`. The owner is the existing routine
updater identity: PID, process start time, exact Python argv and exclusive lock
device/inode. Each action checks the live direct parent, the exclusive flock,
the immutable v2 update plan, the compiled candidate identity and retained
config selectors. No client credentials are loaded. Only Native code reads
private config bodies; Python consumes metadata receipts.

Preparation creates fresh 0600 siblings beside each original config:
`.FILENAME.OPERATION.retirement-original` and
`.FILENAME.OPERATION.retirement-next`. Original files, service units, state roots
and selectors remain untouched. The guest checks the candidate against these
staged files before stopping validators. Each input/output is bounded to 1 MiB.

Install requires all four stopped checkpoints and completed stopped-owner
maintenance, observes vacant systemd/cgroups and binds loaded fragments with no
drop-ins. All four configs are admitted before the first replacement. Each
changed config is installed through an atomic sibling rename followed by parent
fsync; source paths and unit config arguments stay unchanged. The original copy
is retained. A crash between renames can leave a mixed stopped cohort; it cannot
be treated as a completed update. The same Native operation can recognize a
renamed staged inode and its exact projected bytes when explicitly reconciled.

Restore is permitted only before any `start-intent.json`; an existing
`failure.json` does not prevent it. Each replacement's inode is recorded in a
durable per-role `config-retirement-restore-ROLE.json` intent before its atomic
rename. A partial restore can therefore recognize already-restored inodes and
continue under the same updater custody. Unbound orphan staging, changed bytes,
unknown inode replacements, incomplete receipts, or owner loss fail closed.
Preparation interrupted before its receipt leaves untouched originals and
unselected private siblings. Completed action receipts are never overwritten.
These actions never start validators or rewrite ledger, keys, genesis, peer
trust, or deployment selection records.

Atomic restoration preserves original bytes but produces fresh file metadata.
A stopped rollback therefore requires explicit maintained reconciliation using
the genuine restored receipt; the old completed deployment's config stamps
cannot be reused as if unchanged. No automatic old-runtime restart is implied.

Native publishes `config-retirement-prepared.json`,
`config-retirement-installed.json`, or `config-retirement-restored.json` before
printing the same JSON plus LF. Their schemas are respectively
`taira.validator-config-retirement.prepared.v1`, `.installed.v1`, `.restored.v1`.
Each contains exactly `schema`, `operation`, `source_commit`, `network_id`, and
four ordered `rows`. Each row contains `role`, `source_path`, `staged_path`,
`original_path`, `changed`, `source_sha256`, `output_sha256`, `before_stamp`, and
`staged_stamp`. Install adds `installed_stamp`; restore adds `restored_stamp`.
Stamps use the updater's nine-field order: device, inode, mode, uid, gid, link
count, byte length, mtime nanoseconds, ctime nanoseconds. Rename may change ctime;
all other prepared inode metadata remains bound.

The runtime-update verifier holds both preparation and installation receipts,
joins the exact old/new stamp transition, and independently reads the retained
original and installed config through Native custody to reproduce the exact
projection. It still requires unchanged state roots, config selectors, unit
arguments other than the daemon path, and original peer config fingerprints.
Absent retirement receipts, the ordinary unchanged-config rule remains strict.
