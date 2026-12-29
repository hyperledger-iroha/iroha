# Taira deployment allocation admission

`scripts/taira_disk_capacity.py` checks a public metadata plan on the machine
that will allocate the files. It has no SSH, configuration-reader, secret,
cleanup, or reservation capability. Exit status zero requires enough available
bytes **and** inodes after summing every allocation on the same actual filesystem.
Use `f_bavail`, not root-reserved `f_bfree`.

The exact input schema is `taira.disk-capacity.plan.v1`, with `allocations` rows
containing `path`, `label`, `bytes`, and `inodes`. Each row describes conservative
**additional allocated** resources at a directory, including simultaneously live
temporary files. Existing copies remain charged by the filesystem observation.
The helper resolves existing path components without following symlinks; missing
destination directories use their nearest existing directory's filesystem.

The native inventory requires an explicit `qualification_scope`. For
`core_testnet`, the fresh topology is **3A + explicit headroom**. The 54 artifact
roles cover thirteen per validator (nine binaries, config, genesis, genesis hash
and service unit) plus two edge roles. Core requires the stage/SF1 inputs to be explicit null, stage lists empty,
and store/runtime path lists empty. It never needs an Inrou preparation.

For `full_inrou` with coordinator and four validators on one guest, the complete
rollout topology is **3A + 2S + 4P + 4R + explicit headroom**:

- A: all four validator artifact sets plus the edge artifact set. The coordinator
  snapshots each role, uploads it, and installs another copy. Shared input paths
  do not deduplicate these role copies.
- S: the complete Inrou stage tree. One coordinator snapshot and one physical-host
  upload remain live together. These include full materialized sparse payloads.
- P: one store containing the bundle, guest, and discovery payloads, plus manifest,
  PoR/index metadata, publication temporaries, directories, and file-block slack.
  Four distinct stores each retain a complete payload set.
- R: one replica's runtime materialization. The daemon streams the immutable
  guest files out of its SoraFS store, then makes a separate writable root disk.
  Include both copies, the full lease and ephemeral storage budgets, app bundle
  cache/extraction/block-device copies, and publication overhead. Four replicas
  have distinct materialization and lease directories even on one physical host.
  The stores remain present while the runtime copies are created.

`cohost_peak_plan()` expresses the full Inrou topology, while `allocation_bound()` bounds
per-file block slack from metadata-only byte/file/directory counts. Callers must
provide four runtime paths and an explicit per-replica runtime footprint; preseed
capacity alone does not admit a complete rollout. Callers must also supply
explicit metadata and filesystem headroom. `max_capacity_bytes` in the
SoraFS configuration limits logical storage use; it is not physical free space.
The bounded current persisted store formats permit 64 MiB index, 64 MiB metadata
per manifest, and 16 MiB manifest files; conservative planning can charge both
old and temporary copies of those limits. This is deliberately different from
estimating serialized metadata size from one small fixture.

The four validators and edge share one OVH x86_64 Linux host. Count each
allocation once on its actual filesystem. The controller rechecks capacity
before preparation and immediately before authorization and apply.
Any concurrent storage writer can invalidate it. A later phase may use a reduced
plan only when its already-allocated postconditions are actually established.

Focused validation: `python3 scripts/tests/taira_disk_capacity_test.py` covers
cohost aggregation, inode exhaustion, changed free space, symlink
rejection, arithmetic bounds, required runtime allocations, exact copy topology,
and metadata-only reads.


## Derive the retained first-release footprint

`derive_capacity` constructs one host allocation plan from the actual
maintained build receipt and the public `taira.public-capacity-inputs.v1` and
`taira.public-runtime-capacity-inputs.v1` observations. The maintained
[`taira_retry.py` command](taira_retry.md) obtains these observations automatically
from the preceding native inventory. Only `full_inrou` needs the runtime
observation and current x86_64 stage. It checks the three
small manifest hashes against native SF1 admission before using the 64 KiB chunk
minimum; it never decodes Norito in Python or rereads large payloads for hashing.

The derivation charges four daemon, four SoraFS, four Kagami and five CLI role
copies using their actual built sizes; each config uses the native 1 MiB output
bound, and all four unit files are charged. File-block slack and inode counts
use the complete validated role census. The edge CLI and config are charged at
the edge service directory for both upload and installation. These charges
come out of the combined role allocation. A separate `/home` mount is checked
independently, and a shared filesystem still carries exactly three copies. Missing, duplicate and unknown roles
fail admission; the retired inventory without Kagami is rejected.
For `full_inrou`, it includes all four guest hydration,
writable root/data leases, ephemeral storage and bundle publication footprints.
Unknown stage or service-artifact layouts reject rather than produce a partial
budget. The plan includes 2 GiB of host headroom and requires fresh filesystem
evaluation before dispatch.

The scope is never inferred from absent files. `inrou` is rejected as an old
spelling, an incomplete `full_inrou` budget fails, and a core budget with supplied
Inrou inputs fails. Both scopes retain the same source/build identity, complete
artifact-role, available-inode and filesystem checks.


## Routine updater binding and admission

Both `taira.runtime-deployment.v1` and `taira.runtime-deployment.v2` require
`provider` set to `ovh`. Staging and installation require v2. Both [SSH routes](taira_retry.md#ovh-ssh-routes)
use the same pinned `ubuntu` login on port 2222. The validator worker runs
as root and the edge worker runs under its approved service account via
noninteractive sudo. The command below binds the edge route to a new record. The source record must already name OVH and the validator route.

```sh
python3 scripts/taira_update.py --bind-edge-route \
  --deployment /owner/source-deployment.json \
  --edge-route /owner/approved-edge-route.json \
  --output /owner/bound-deployment.json
```

The output parent must be owner-private. This command validates both route pins,
contacts no host, preserves the source record byte for byte, and refuses an
existing output, a pre-existing edge binding or any backing storage fields.

Preparation evaluates actual artifact sizes, file-block slack and evidence
budgets under the deployment locks. Each allocating filesystem has one 2 GiB
reserve. Each transfer rechecks the remaining allocation under lock before
writing. Apply repeats admission and rechecks capacity under the operation lock
before creating its attempt and again before pausing services. Existing
artifact copies are already charged by the filesystem. Capacity checks retain
bounded public receipts and never delete or reserve storage.

For a v2 deployment, each check also allows 1 GiB of growth per validator
on the filesystem of its canonical block journal. This covers the [retained
base profile expansion](taira_validator_config_retirement.md). Four seats
on a single filesystem need 4 GiB for growth in addition to working copies,
artifacts, evidence and the shared 2 GiB reserve. The public receipts do
not disclose private profiles. Later v2 checks count the same allowance
against the then available space, even on a provider or an already expanded
seat. No check creates a reservation file.

Offline updater coverage runs with `python3 -B scripts/tests/taira_update_test.py`.
