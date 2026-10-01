# Current-state Taira adoption producer

[`scripts/taira_adoption.py`](../../scripts/taira_adoption.py) creates a new
`taira.ledger-adoption.baseline.v1` for an already running four-validator ledger.
It does not replay public reset, stop validators, restore a snapshot, switch
selectors, submit transactions, sign with runtime keys, or qualify a release.
The serving development profile remains explicitly unqualified.

The three actions are separate:

- `plan-only --plan <draft> --output <new-file>` validates and canonicalizes a
  closed local intent without inspecting files or contacting hosts. Sign those
  exact bytes through the approved owner signing procedure.
- `inspect --plan <signed-plan> --signature <detached-signature> --owner-key
  <public-export> --owner-fingerprint <independent-fingerprint>` verifies the
  exact plan signature and public source/build/byte closure without contacting
  nodes. This is public-input admission, not a live observation.
- `apply` takes the same four authorization arguments and runs directly on the
  approved AArch64 Linux guest as root. The signed boot ID and existing native
  deployment locks must match. Use the approved pinned MacStadium SSH route to
  execute the signed controller; this script discovers no route or credential.

All control files must be canonical absolute, owner-owned, unlinked regular
files in safe directories. Caller-selected plan/signature/public-key controls
are mode `0600`. An exported key containing private packets is rejected. The
owner fingerprint comes independently from the caller, never from the plan or
the node response. Only a five-minute authorization interval is admitted; this
is replay/freshness protection for this observation, not a deployment soak.

The closed plan pins the source and controller commits/trees/full GPG signers,
public key exports, and the complete five-module executed source closure. The
loader executes source bytes rather than adjacent cached Python bytecode.
The installed build uses the existing exact carrier manifest and original
build-result digest. Daemon and CLI hashes/sizes must join that actual dev
manifest. Owner authorization binds this source/binary selection independently;
an offline finality helper does not authenticate that mapping.

Every role pins its distinct C2 release selector, executable and CLI, generated
unit and literal process argv, config and beacon files, serving signed genesis,
BLS node identity, and native node/build/effective-config fingerprints. Role
ports are exactly `8080`, `8081`, `8082`, `8083`. The shared genesis also pins the
canonical network/chain identity, original signing public key, independently
selected genesis context, ordered validator roster and operation anchor. An
optional original native checkpoint has its own digest/height/context; proof
prefixes are bounded by the helper's 128 successors.

The helper descriptor pins the actual binary, independently GPG-authenticated
source, exact helper source blob and a `taira.adoption-helper-build.v1` public
observation. That observation has `source_commit`, `source_tree`, `target`,
`build_exit_code`, `artifact_sha256`, `artifact_size`, `command_receipt` (an exact
public `{path, sha256, size}` whose actual `exit_code` is zero), and
`native_release_qualified: false`. Guest execution requires an AArch64 Linux
helper. A separately built Linux x64 consumer verifier is a different artifact.

Apply seals originals under `.routine-update.lock` and the existing native
`.deployment.lock`. A retained reset owner is permitted only through the
explicit read-only lease: the owner-signed `reset_owner` descriptor binds the
exact fixed marker path, opaque SHA256 and size. Its sealed descriptor and
metadata are checked before/after; its body never enters Python. The marker is
never cleared, rewritten or reclaimed. A held deployment flock still refuses
the operation. Mutating updater/storage callers retain their unconditional
reset-owner refusal. Native hashing receives
private config descriptors directly. Config validation sends native diagnostics
directly to private files. Python reads no config, key, ledger or safety body.
Daemon/CLI bytes are hashed at admission and completion; intermediate GETs check
the exact retained file/process/selector/store metadata without repeatedly
hashing gigabyte binaries.

Each node gets a distinct freshly generated challenge. The maintained bounded
direct-loopback HTTP observer retains exact status, attestation and per-height
proof response bytes. The new prefix envelope embeds the validated original
proof JSON slices. Status responses are bounded to 1 MiB, attestations and each
proof to 8 MiB, and the complete proof chain to 64 MiB. The pinned native
`taira_finality_verify` verifies node signatures, signed genesis and the entire
selected prefix through the observed tip. The original native report retains
its false owner-authority/source-mapping/mutation claims. It is never relabeled
as deployment acceptance. Native verified tip hashes must also match each
retained canonical Kura journal.

Only after four equal verified tips, fresh readiness, unchanged process,
selector/config/genesis/store metadata, and final held-descriptor checks pass
does the operation publish `baseline.json`. It retains the original signed
intent, detached signature, public key and native HTTP/helper originals. Failed
directories remain evidence; an operation name is never reused. These advisory
locks do not claim a continuous fence against unrelated root actors or normal
future consensus activity.

The baseline is a new present-state observation. It contains no fabricated
`after.json`, `checkpoint-stopped.json`, `checkpoint-restored.json`, or completed
update result. Ordinary completed-update inputs still refuse adoption schemas.
The canonical updater now has a separate `taira.first-activation.plan.v1`
planning variant. Its deployment `current` has the adoption commit/operation,
plan and baseline schema, and exact local plan/baseline paths and SHA256s; it has
no fabricated shared predecessor daemon.

`scripts/taira_update.py --first-activation --plan-only` additionally requires
`--carrier-plan`, `--unit-originals`, and an independently supplied
`--owner-fingerprint`, with the ordinary deployment/prepared-result/operation/
output arguments. Unit originals use the closed
`taira.first-activation.unit-originals.v1` record with four ordered `units`, each
containing `role`, base64 `bytes`, and `sha256`. They must match the adoption
plan's actual unit hashes/sizes and literal argv. The replacement changes only
the executable in that original unit; config versus beacon arguments remain
exact. The activation plan binds the original adoption plan, baseline,
authorization references, and each role's daemon, CLI, selector, config, beacon,
genesis, unit, store metadata, InvocationID, and native observed tip.

This variant admits the maintained `taira.native-carrier-build.result.v1`
two-bin development manifest against its exact canonical build plan, signed
source/tree/full signer/Cargo.lock/controller pins, unchanged source and tool
observations, native Cargo argv/emissions, and daemon/CLI artifact hashes/sizes.
Its dev, unchecked, unqualified, undeployed classifications remain explicit.
It does not infer an unexecuted Kagami or SoraFS artifact or a release build.
Plan construction is static input binding, not signature authentication or
deployment authority. A fresh exact-plan owner authorization must be integrated
at admission; the five-minute plan interval is authorization freshness.

The first-stop/replay helpers capture actual inactive systemd observations and
preserve the canonical Kura journal identity, genesis hash, adopted prefix,
stopped tip and snapshot metadata. They require the genuine new-InvocationID
`Sumeragi rebuilt the state from genesis and Kura` completion event with height
at least the stopped tip, and reject restarted processes, changed journal
identity and rewritten retained hashes. The event's `Hash32` Debug value exposes
only four bytes plus `..`; it is retained as `instance_debug`, never as a full
cryptographic commitment. Complete native replay reexecutes signed genesis and
each certified Kura block and verifies resulting state commitments. A positive
snapshot does not authorize complete native state; this recovery path requires
fresh native signed committed/applied-tip validation after replay.

First activation is **not runnable yet**. `require_first_activation_native_boundary`
refuses before SSH, deployment locks, transfer, stop, installation or recovery.
The native operator owns the missing genuine serving-C2 native verification invocation and
receipt contract. C2's signed attestation body has no `observed_at_unix_ms`; the
new helper's mandatory signed-clock body cannot authenticate it through a
synthetic clock, decoder fallback or caller-provided success flag. Admission must
reauthenticate the original detached owner signature and held C2 native
originals, then integrate real first-stop intent/checkpoint records and fresh
candidate native verification into the existing locked containment state
machine. A failed first start needs its own complete actual stopped ancestry;
the plan refuses the completed-update `failed_start` contract rather than
inventing historical completion. Existing completed-update/recovery custody
requirements remain intact, including reset-owner refusal.

Focused controls: `python3 -m pytest -q pytests/scripts/test_taira_adoption.py
pytests/scripts/test_taira_first_activation.py`.
No full regression or fixed 24-hour test is a prerequisite for this producer.
