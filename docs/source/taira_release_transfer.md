# Prepared Taira transfer

`scripts/taira_release_transfer.py` imports all nine executables from a completed
`taira_release.py prepare` result, its public check/build evidence and the exact signed Git source into fresh,
inactive custody on the OVH x86_64 Linux host that runs all four validators and the edge.
The import operation has no activation or service effects.

The binary receipt follows this exact order.

| Executable | Cargo package |
| --- | --- |
| `iroha3d_taira` | `irohad` |
| `iroha` | `iroha_cli` |
| `sorafs-node` | `sorafs_node` |
| `kagami` | `iroha_kagami` |
| `attachment_sanitizer` | `iroha_torii` |
| `iroha-taira-connect` | `iroha_torii` |
| `taira_bootle_lantern_broker` | `irohad` |
| `sorafs_governance_dag` | `irohad` |
| `sorafs_external_software_signer` | `irohad` |

Use Python 3.11+, Git and the relevant signature verifiers (OpenSSH, GnuPG or both).
Both roles connect directly as `ubuntu@51.161.218.175` with `-T -p 2222`. The
approved known-hosts file contains exactly one newline-terminated line,
`[51.161.218.175]:2222 ssh-ed25519 BASE64_KEY`, with no comments.
The retry controller checks both the file digest and the provisioned host-key
fingerprint. The runtime root on OVH and the local evidence parent must be existing
mode 0700 directories with safe ancestors.

The transfer plan pins two signed commits. The script verifies its own controller
checkout and every module it sends to OVH against the controller commit. It then
verifies the candidate commit independently in the exact checkout used for release
preparation, selected by `--repo-root`. Both checkouts must use `optimizations`.
Only the candidate supplies the Linux executables and imported Git tree.
A controller update cannot change a candidate's embedded CLI or confer reset authority.

For an SSH-signed controller, include `--controller-public-key` with an absolute owner-held
`.pub` file. The controller checks the Git signature in temporary trust scoped to the
Git namespace and compares the full SHA256 fingerprint to the plan. Omit that
option for a GPG-signed controller. The verified source helper authenticates an
SSH-signed candidate using its independently pinned fingerprint. The receiver
verifies the candidate again from the exported public key.

Run the controller from its signed checkout.

```sh
python3 -B scripts/taira_release_transfer.py \
  --repo-root /absolute/prepared-candidate/iroha \
  --controller-public-key /absolute/owner/controller.pub \
  --plan /absolute/private/transfer-plan.json \
  --output-dir /absolute/private/fresh-transfer-evidence
```

The owner-private mode 0600 plan has exactly these fields:

| Field | Required value |
| --- | --- |
| `schema` | `taira.release-transfer.v1` |
| `provider` | `ovh` |
| `preparation` | `{ "path": "/absolute/preparation/result.json", "sha256": "actual SHA256 of that file" }` |
| `controller_commit`, `controller_signer` | Signed transfer controller commit and full signer fingerprint |
| `expected_commit`, `expected_signer` | Signed release candidate commit and full signer fingerprint |
| `runtime_root` | Existing approved private validator runtime directory |
| `guest_ssh` | Single pinned validator route object documented for [Taira retry](taira_retry.md), ending in `/usr/bin/sudo -n -H -u root -- /usr/bin/python3 -I -` |

Commit IDs are 40 lowercase hexadecimal characters. Use a full uppercase OpenPGP
fingerprint or an OpenSSH `SHA256:` fingerprint. Keep the reviewed plan private.
The local evidence directory retains the plan with both signer pins.

Routes require an explicit identity, strict host-key checks, no ambient SSH
configuration, and no agent forwarding. A local agent may authenticate the
selected identity. Aliases and proxy hops are forbidden. For the binary stream
the driver preserves the approved noninteractive sudo invocation, replacing only
Python's stdin script argument with its own fixed bootstrap. SSH handles
authentication. The driver reads no private key, token, password or validator
configuration.

The native deployment descriptor also binds `edge_ssh` to the same SSH arguments
and pins. Its final command is
`/usr/bin/sudo -n -H -u EDGE_USER -- /usr/bin/python3 -I -`. Set `EDGE_USER` to
the approved non-root service account, distinct from `ubuntu`. The nginx check
and publication scripts run as that account and verify the observed owner UID
before touching the native configuration.

Before remote I/O, the command verifies the signed controller sources, the exact
preparation request/result/capture and its actual typed check evidence, the
frozen source snapshot and every captured ELF hash and header.
`result.json` names the SHA-256 of `resolved-features.txt`, the feature list of the nine
programs, in its field `resolved_features_sha256`. The command compares this value with the
file in the preparation directory. The list itself does not travel. So the receiver
requires the field and checks only that its value is a SHA-256. A release for an in-place
upgrade holds five more programs, and the command refuses it and names them. Such a package
travels [as one folder](sumeragi_pq_archive.md#certify-the-native-transition).
The only OVH target is `x86_64-unknown-linux-gnu`. Every capacity, import and native
operation checks the receiver platform and effective UID. The receiver checks all
nine ELF files and the bound preparation target before publishing or reusing an
import. The original mode 0500 captures remain unchanged. Source export covers
only the selected commit and its complete tree and object closure. Parent history,
working-tree changes and gitlink contents stay local.

Current `prepare` always records `native_check_scope: "build-only"` and
`checks.passed: false` because regression checks were not run. Transfer preserves
the actual boolean and request bytes. Retained `basic`, `full` and `build-only`
scopes classify their evidence; neither transfer nor the same-revision
owner-signed dispatcher transition requires regression success as deployment
authority. Neither can convert a failed check into a pass. Native deployment
preflight, finality, readiness, authorization and artifact/source custody remain mandatory.
Write canaries, restart rehearsals and broad public-doctor suites are optional engineering
diagnostics, never signing, transfer or deployment prerequisites.
Authenticated bootstrap transactions still advance the committed heights required by beacon
installation; their actual Applied receipts are protocol state, not diagnostic verdicts.

Source readers retain bounded lookahead across Git headers and adjacent pack
objects. Pack inflation consumes each input byte once before the independent
whole-pack checksum pass; small objects do not trigger repeated large disk
reads. Object lengths, identities, hashes, deadlines and file custody checks
remain mandatory on every verification pass.

The capacity checker probes the actual OVH runtime filesystem and rechecks
it under the private import lock before writing payloads. The plan contains
no backing machine or virtual disk route. Capacity observations cannot reserve
space. Required space
includes retained transport files, materialized source and Git objects, metadata,
filesystem allocation slack and operating headroom; nothing is deleted.

The OVH host creates `release-import-COMMIT-RESULT_SHA256` under `runtime_root`.
Executables are independent, single-link mode 0755 files in `artifacts/bin`.
`source/source` is the verified, clean, shallow signed source artifact. Transport
files remain in mode 0600 `source/source.pack` (the retained-import retirement
contract) and mode 0400 `source/source-capture.json`. The same import carries
mode 0400 `preparation/result.json`, `preparation/request.json`,
`preparation/checks.json` and `preparation/capture.json`; the latter is the exact
completed attempt capture and must match the result bytes. These files retain
the original producer records without rewriting their local build paths. The
closed stream requires all 15 payloads in order, including the nine binaries,
the source pack and its manifest, and all four preparation records.
Their bytes, file entries and parent directory are included in capacity admission.
No separate proof upload is required. No tar
extraction is used. Each stream length and SHA256 is checked before publication.

Only after revalidating every file and the actual Git signature does the receiver
publish `artifacts/verified-manifest.json`, `source/verified-manifest.json` and
`completed.json`. Local `binary-transfer.json`, `source-transfer.json` and
`completed.json` retain the exact returned receipts and remote receipt pins.
`activated` remains false; these are import observations, not deployment success.

Repeating the same plan with a fresh local evidence directory revalidates the
completed OVH import without overwriting it. It still authenticates the
incoming stream. A changed request, corrupted existing file, unexpected entry,
partial import, hardlink, symlink substitution or unsafe mode fails closed.
Partial files and logs remain for diagnosis; this command does not repair or
adopt them. Keep failure evidence and select a separately reviewed destination
only after resolving the cause.

Next use the same-revision OVH `iroha taira public-reset source-manifest` and
native public-input/configuration, supervisor-plan and inventory assembly
commands documented in [Taira release](taira_release.md). Native assembly derives
its own pins from the actual imported files. The native source manifest has
a 16 MiB limit including the final newline. Other reset JSON inputs retain
their existing bounds. The transfer receipts can later be
consumed by the unchanged-artifact retry controller once a matching native
inventory exists; transfer does not construct that inventory or authorize a reset.

## Invoke an imported native tool

The native invocation mode runs through `guest_ssh` as the validator
administrator. It validates both routes, then opens only the root-owned
import. Complete [edge preparation](../../crates/iroha_cli/DISPATCHER_TRANSITION.md)
under the independently admitted nginx owner. That account needs access to
the signed source and an owner-held copy of the same-revision Linux CLI at
`/home/<service>/.local/share/iroha/taira/edge/releases/<commit>/bin/iroha`.
Keep the root import private. On an occupied network, capture the predecessor
and its publication records before preparing the replacement.

Invoke the controller with a dedicated native plan.

```sh
python3 -B scripts/taira_release_transfer.py \
  --repo-root /absolute/prepared-candidate/iroha \
  --controller-public-key /absolute/owner/controller.pub \
  --native-plan /absolute/private/native-invocation.json \
  --output-dir /absolute/private/fresh-native-evidence
```

This selects only the imported `iroha` or `kagami` executable from authenticated
receipts. It provides transport, descriptor custody and process observation;
native commands still own preparation, authorization, reset and recovery. There
is no shell-command field, daemon launcher, service controller or automatic retry.
The normal import `--plan` contract and its inactive result are unchanged.

The mode 0600 plan is a closed JSON object with exactly these fields:

| Field | Value |
| --- | --- |
| `schema`, `provider` | `taira.native-invocation.v1`, `ovh` |
| `invocation_id` | Fresh random 32-character lowercase hexadecimal ID |
| `controller_commit`, `controller_signer` | Signed transfer controller commit and full signer fingerprint |
| `expected_commit`, `expected_signer` | Signed release candidate commit and full signer fingerprint |
| `descriptor` | Path/SHA256 reference to the independently approved mode 0600 `taira.runtime-deployment.v1` descriptor with `provider` set to `ovh` and pinned same-host `guest_ssh` and `edge_ssh` routes |
| `preparation` | Path/SHA256 reference to the completed preparation's `result.json` |
| `import_request`, `import_completed` | Path/SHA256 references to `request.json` and `completed.json` in the successful **local transfer evidence directory** |
| `program` | `iroha` or `kagami`, never an executable path |
| `argv` | Native argument array, without argv[0]; at most 128 entries, 8 KiB each, 64 KiB total; no control characters |
| `files` | Array of `{ "fd": 198, "path": "/private/runtime/taira-public-reset/.../config.toml" }` mappings; at most 16 distinct descriptors in 3–65535 |
| `stdout_file` | `null` for bounded public output, or a fresh absolute host-private output file |
| `timeout_seconds` | Explicit native deadline, 1–86400 seconds |

Each path/SHA256 reference has exactly `path` and `sha256` fields. Binary hashes
and the import root are derived from the receipts, not maintained separately for
each invocation. The controller authenticates its signed source and the bounded
preparation/request/check-evidence/completion records, then rehashes only the selected
host ELF. It does **not** revalidate all other imported payloads or traverse the
source tree on each command. Native source-manifest and assembly retain their own
source checks; an invocation receipt is not renewed whole-import qualification.

Runtime inputs remain on the host. Opened inputs must be read-only, regular,
single-link, owner-controlled mode 0400/0600 files beneath the approved runtime
root, with safe directory ancestry and a mode 0700 immediate parent. The transport
does not read them. Use the corresponding native `--config-fd`,
`--signing-key-fd` or other descriptor argument. Source descriptors and the
verified executable are protected from remapping collisions; the child closes
all unrelated descriptors and executes the held ELF descriptor with a fixed
environment. Neither key bytes nor private configurations belong in the plan.

Select `stdout_file` for any command whose output may be private. The native
child writes stdout directly to that fresh mode 0600 host file and stderr
directly to its private host attempt; Python reads neither stream and returns
neither stream's bytes. For explicitly public commands, null captures at most
256 KiB per stream, returns base64 bytes and reports truncation. These public
bytes are also retained in private host evidence. This mode is suitable for
public native help, manifests and observations; it is not a secret-output mode.

Before SSH, the controller durably creates local `plan.json` and `started.json`.
Before execution, the host exclusively creates
`native-invocations/INVOCATION_ID` and retains the admitted request and start
record. Reusing an invocation ID cannot launch again, even with different
arguments or a fresh local output directory. Use a new ID for an intentional
repeat of a read-only observation. For a mutation, inspect and resume the exact
native operation journal after ambiguity; a fresh transport ID is not permission
to reconstruct or resubmit an attempted mutation.

`result.json` records `process-exited` with the exact native exit code, or
`indeterminate` after a deadline/transport/observation failure. Deadline handling
stops only this invocation's direct controller child; remote work it previously
started may already have taken effect. No validator or service is signalled.
Transport has a 30-second observation allowance beyond the native deadline.
The wrapper exits nonzero for native failure or an indeterminate result. Even
exit zero proves only process completion: require native reset completion or
the exact transaction's verified Applied evidence for the actual operation.

Public-reset preflight, apply and dispatcher transitions run on the OVH validator
host under Linux descriptor custody. The transfer adds no separate Musubi executable.

Offline checks (no SSH or Cargo):

```sh
python3 -B -m unittest discover -s pytests/scripts -p 'test_taira_release_transfer.py'
python3 -B -m unittest discover -s pytests/scripts -p 'test_taira_source_capture.py'
```
