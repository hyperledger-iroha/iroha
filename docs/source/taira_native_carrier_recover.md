# Native carrier postcheck recovery contract

`scripts/taira_native_carrier_recover.py` handles the narrowly identified Cargo
library/bin name collision after a genuine successful two-carrier build. It
never calls Cargo, repairs fingerprints, recreates the fixed source capture,
changes a checkout, or overwrites the failed attempt. It uses the maintained
source-only build custody helpers and existing Cargo/source/attempt flocks.

The canonical owner-only plan schema is
`taira.native-carrier-postcheck-recovery.plan.v1`. `plan-only --plan <path>`
validates its exact bytes. `recover` additionally requires `--signature`,
`--expected-plan-sha256`, and `--expected-owner-signer`: the last two are the
independently approved full plan digest and full signing-key fingerprint.
Native GPG classifies the exported public key before Python reads it, then
verifies both the retained recovery plan and original build plan signatures.
This operation does not sign anything.

The closed fields are defined and checked by `validate_plan`:

- `owner`: full `signer` and `public_key` reference (`path`, `sha256`, `size`).
  The original build and new controller use that owner-pinned signer/export.
- `built_source` and `controller_source`: separate `repo_root`, signed `commit`,
  `tree`, full `signer`, `cargo_lock_sha256`, `public_key`. Both remain clean on
  `optimizations`. Original source verification records its own old signed module
  hashes; it never substitutes the new controller's executed bytes.
- `controller_modules`: exact SHA256 map for this recovery script and all five
  source-loaded native carrier build modules. The new controller independently
  verifies their Git-object/loaded-file join before and after capture.
- `build_dir`, `launch_dir`, `frozen_source_root`, `frozen_snapshot_sha256`:
  preserved original attempt, real process observer, and fixed immutable source.
- `original_files`: exactly `ORIGINAL_NAMES` in source. Each is a `path`, SHA256,
  `size` reference to the original owner plan/signature, retained plan copy,
  Cargo request/start/exit/streams, producer request/start/exit/streams, original
  failure, and original before/after source-signature exits/stderr. Build/launch
  roles must have their exact maintained filenames beneath their retained roots.
  The worker retains descriptors and copies their exact bytes into `originals`.
  Only the original `build_signature` may retain mode 0644: its original path
  must remain beneath the shared original build/source runtime, with every
  ancestor from that runtime to its parent held as owner-only 0700. The reader
  holds the original regular file without following links and rechecks its
  owner, single link, exact metadata, named path and signed hash/size, plus all
  held ancestor metadata and paths, before accepting the copy. Other originals
  and the new recovery signature retain their owner-only file requirement.
- `locks`: `lane_role`, `lane_session`, `source_session`, `attempt_session`.
  Each reference additionally supplies the independently observed nine-element
  `taira_release.file_identity` list: device, inode, mode, link count, UID, GID,
  size, mtime ns, ctime ns. Existing direct owner-private paths and role bytes
  must match before helpers are entered. Held flock descriptors must match the
  pinned named inodes. An empty-file lease handles real empty session locks;
  ordinary release artifact rules remain unchanged.
- `native_outputs`: `iroha3d_taira` and `iroha`, each with independently observed
  SHA256/size. Corrected Cargo JSON selection requires exact `[bin]` kind before
  name matching, exact package/manifest/profile/executable paths, no duplicates,
  one successful build-finished record, and the actual colliding `iroha` library.
- `output_dir`, `process_output_dir`: distinct fresh roots outside all preserved
  sources, attempts, warm target and Cargo home, below existing owner-private
  parents. Existence rejects replay; no directory is reclaimed or reset.
- `issued_at_unix_ms`, `expires_at_unix_ms`, `operation_id`: a positive validity
  interval of at most one hour and a fresh 32-hex operation ID. The signed
  deadline is checked at admission and publication; it is a replay bound.

Original request/environment/tools must equal the original signed build plan.
Current tool bytes, invocation resolutions and identities must equal the real
build's admitted observations. Native source signatures, checkout snapshots,
Cargo.lock, frozen bytes and the authorized AArch64 ELF outputs are rechecked.
Capture preserves ordinary Cargo aliases and writes fresh readonly copies. All
held original descriptors revalidate before `custody.json` is published.

`recover` runs an independently checking `worker` with pinned Python, a clean
public launch environment, separate exact streams and inherited observer lock.
The coordinator waits for the child's natural exit and records `worker.exit.json`.
Only actual exit 0 and a matching custody record allow `recovery-result.json`
with schema `taira.native-carrier-postcheck-recovery.result.v1`; the worker's
intermediate schema is `taira.native-carrier-postcheck-recovery.custody.v1`.
An interrupted observer never signals the child or invents its exit.

The result retains `original_cargo_exit=0`, `original_producer_exit=1`,
`original_failure_preserved=true`, `cargo_rerun=false`, and separate original
built/new controller provenance. It unconditionally records `profile=dev`,
`checks_run=false`, `native_release_qualified=false`, `application_ready=false`,
`current_core_compatible=false`, and `deployed=false`. This distinct recovery
record does not rewrite the original producer outcome or confer rollout
authority. The original 809 carrier remains predecessor evidence and lacks the
current Core attestation's mandatory signed `observed_at_unix_ms`.
