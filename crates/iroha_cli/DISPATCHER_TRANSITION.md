# Sealed occupied dispatcher transition

Taira runs the four validators and nginx on one OVH Linux x86_64 machine.
Both [SSH routes](../../docs/source/taira_retry.md#ovh-ssh-routes) use the same
host key and login. Non-interactive sudo selects a distinct effective owner
for each role. The root dispatcher advances only
`/usr/local/libexec/iroha-taira-kusd-public-reset-v1` and the four validator
`guard.json` files. The signed host pair separately admits the unprivileged
edge dispatcher, its capture key and its prepared guard.

Stop all four predecessor validators and confirm the epoch supervisor is absent.
The transition leaves state, selectors, configuration, services, trust, leases
and journal history unchanged. The signed edge capture binds the active nginx
master and its publication journal. Readiness checks the four signed loopback
Torii origins against the admitted build. The runtime input must select the
independently reviewed daemon and unit bindings. Capture alone cannot qualify
prior daemon execution.

For first-time OS-owner bootstrap, follow the
[fixed-custodian contract](../../docs/source/taira_release.md) using the actual
same-source Linux release CLI under the edge account.

```sh
"$NATIVE_LINUX_IROHA" taira public-reset initialize-native-edge-custody \
  --expected-executable-sha256 "$INDEPENDENT_NATIVE_IROHA_SHA256" \
  --trusted-public-key "$INDEPENDENT_RELEASE_OWNER_PUBLIC_KEY" \
  --expected-trusted-public-key-sha256 "$INDEPENDENT_PUBLIC_KEY_RECORD_SHA256"
```

Both hashes must be independently selected; the key file contains only the
public `TrustedKeyV1` record. Actual OS-home paths and compiled release source
identity are required, with no path override or overwrite. Matching anchors
replay read-only after normal use, leaving operational state untouched. The
receipt remains `qualified: false`; setup does not qualify a deployment.

The native host-pair input requires an explicit `native_python` capability; the
validator guest requires `native_python: null`. Capture it from the independently
selected Linux Python executable. Use the canonical path that the kernel reports
through `/proc/self/exe`.

```sh
"$NATIVE_LINUX_IROHA" taira public-reset capture-native-python \
  --executable "$PINNED_NATIVE_PYTHON_MAIN_IMAGE" \
  --expected-executable-sha256 "$PINNED_NATIVE_PYTHON_MAIN_IMAGE_SHA256" \
  --output "$FRESH_NATIVE_PYTHON_CAPABILITY_DIRECTORY"
```

The command retains the image while checking its public hash, full native file
identity, kernel-observed executing image and Python 3.11+ version. It publishes
`native-python.json` atomically and prints its exact public file reference. Use
that canonical object as the native host's `native_python` field before signing
or preparing the host pair. Captures, candidate authorizations and phase
checkpoints bind the resulting host-pair digest. The receiver retains and
revalidates that exact interpreter for every supervised helper invocation.

Use the exact `iroha` executable in a successful maintained release import. The
import includes `preparation/{result,request,checks,capture}.json`, all mode0400,
bound into its fifteen-payload request and completed transfer. Preparation,
compiled source identity, all nine transferred binaries, source receipt and
completed transfer must join.

If the incumbent nginx publication predates this owner protocol, adopt it before
preparing the native edge. The independently selected release owner authorizes
the exact pinned request; the fixed native dispatcher then acquires and retains
the authentic host lease and invokes the maintained helper's durable owner
publication. Existing journals remain opaque retained history. Adoption preserves
the installed include and does not reload nginx. It creates a canonical,
explicitly unqualified owner record; it does not decode old journals or qualify a
reset.

```sh
"$NATIVE_LINUX_IROHA" taira public-reset prepare-native-edge-owner \
  --host-pair "$ADMITTED_HOST_PAIR" \
  --expected-host-pair-sha256 "$PINNED_HOST_PAIR_RAW_SHA256" \
  --nginx-plan "$PINNED_NATIVE_CAPTURE_PLAN" \
  --expected-nginx-plan-sha256 "$PINNED_NATIVE_CAPTURE_PLAN_SHA256" \
  --opaque-journal "$ADMITTED_INCUMBENT_JOURNAL_BASENAME" \
  --output "$FRESH_NATIVE_OWNER_INPUT_DIRECTORY"

"$NATIVE_LINUX_IROHA" taira public-reset authorize-native-edge-owner \
  --request "$PINNED_NATIVE_OWNER_REQUEST" \
  --expected-request-sha256 "$PINNED_NATIVE_OWNER_REQUEST_SHA256" \
  --trusted-public-key "$INDEPENDENT_RELEASE_OWNER_PUBLIC_KEY" \
  --signing-key-fd 199 --output "$FRESH_NATIVE_OWNER_AUTHORIZATION"

"$FIXED_NATIVE_EDGE_DISPATCHER" taira public-reset adopt-native-edge-owner \
  --request "$PINNED_NATIVE_OWNER_REQUEST" \
  --expected-request-sha256 "$PINNED_NATIVE_OWNER_REQUEST_SHA256" \
  --trusted-public-key "$INDEPENDENT_RELEASE_OWNER_PUBLIC_KEY" \
  --authorization "$FRESH_NATIVE_OWNER_AUTHORIZATION"
```

Preparation derives `adoption-plan.json` and `request.json` from actual retained
native files and publishes their complete private directory atomically. Repeat
`--opaque-journal` for an independently admitted ordered set of up to 32 journal
basenames. The receipt reports the actual request path, raw SHA-256 and full
native identity; the release owner independently approves that request pin.
Preparation derives the nonce, fifteen-minute admission window and compiled
helper closure. It verifies the unchanged public include and full native context
without decoding any opaque journal, publishing an include or reloading nginx.
The fresh destination must not already exist.

Use the fixed dispatcher admitted by the native host pair and the same-source
Linux command implementation. The signing descriptor belongs to the selected
release owner. These source commands require their native validation gate before
operational use.

Prepare the native predecessor and candidate under the approved edge account
using its same-source Linux CLI before validator capture. The closed request selects
the exact host pair, independently pinned predecessor and source inputs, current
owned nginx inspection request, proposed replacement plan
and completion provenance. Every referenced public input remains under native
custody. The producer verifies actual file identities and public digests, invokes
the maintained nginx owner under its existing lock, and observes only metadata
for the private nginx main configuration. It neither reloads nginx nor changes a
validator or ledger.

```sh
"$NATIVE_LINUX_IROHA" taira public-reset prepare-native-edge \
  --request "$ADMITTED_NATIVE_PREPARE_REQUEST" \
  --expected-request-sha256 "$ADMITTED_NATIVE_PREPARE_REQUEST_SHA256" \
  --native-signing-key-fd 198 --owner-signing-key-fd 199 \
  --output "$FRESH_NATIVE_PUBLIC_INPUT_DIRECTORY"
```

The inherited descriptors contain owner-private signing files and must already
match the independently selected native custody and release-owner public keys.
The fresh mode0700 directory is published with all three mode0600 records:
`native-edge-capture.json`, `native-edge-candidate.json`, and
`native-edge-capability.json`. Existing destinations, including empty directories,
are refused. Publication-only completion records the actual incumbent publisher;
it does not certify a distributed reset. A terminal reset capture additionally
verifies its signed inventory/authorization, three checkpoint signatures and the
immutable progress predecessor joined to the final proof. Canonical native stat
values are JSON integers retained as raw bytes, never passed through JavaScript
numbers. The producer receipt remains explicitly unqualified.

Context assembly and authorization require `--native-edge-capability` alongside
the four validator units. The edge artifacts are its Linux CLI and the public
nginx include. Bind both CLIs to the same signed source and authenticate each
artifact independently.

```sh
"$IMPORTED_IROHA" taira public-reset capture-dispatcher-current-runtime \
  --expected-host-identity-sha256 "$APPROVED_GUEST_HOST_IDENTITY_SHA256" \
  --host-pair "$ADMITTED_HOST_PAIR" \
  --expected-host-pair-sha256 "$ADMITTED_HOST_PAIR_SHA256" \
  --native-edge-capture "$SIGNED_NATIVE_EDGE_CAPTURE" \
  --expected-native-edge-capture-sha256 "$SIGNED_NATIVE_EDGE_CAPTURE_SHA256" \
  --expected-retained-inventory-sha256 "$RETAINED_INVENTORY_SHA256" \
  --expected-authorization-sha256 "$SEALED_AUTHORIZATION_SEMANTIC_SHA256" \
  --authorization-nonce "$SEALED_AUTHORIZATION_NONCE" \
  --next-genesis-hash "$SEALED_NEXT_GENESIS_HASH" \
  --output "$CURRENT_RUNTIME_INPUT"

"$IMPORTED_IROHA" taira public-reset prepare-dispatcher-transition \
  --import-root "$COMPLETED_IMPORT" \
  --expected-result-sha256 "$QUALIFIED_RESULT_SHA256" \
  --source-manifest "$SIGNED_IMPORTED_SOURCE_MANIFEST" \
  --native-edge-candidate "$SIGNED_LINUX_EDGE_CANDIDATE" \
  --expected-native-edge-candidate-sha256 "$SIGNED_LINUX_EDGE_CANDIDATE_SHA256" \
  --native-edge-cli "$RETAINED_LINUX_EDGE_CLI_COPY" \
  --retained-inventory "$RETAINED_INVENTORY" \
  --expected-retained-inventory-sha256 "$RETAINED_INVENTORY_SHA256" \
  --current-runtime "$CURRENT_RUNTIME_INPUT" \
  --expected-current-runtime-sha256 "$CURRENT_RUNTIME_SHA256" \
  --trusted-public-key "$EXISTING_TRUSTED_KEY" \
  --operation-id "$OPERATION_ID_32_HEX" \
  --output "$PRIVATE_PLAN_PATH"

"$IMPORTED_IROHA" taira public-reset dispatcher-transition \
  --plan "$PRIVATE_PLAN_PATH" --expected-plan-sha256 "$PLAN_SHA256" --action check
```

The output parent must already be an owner-private directory. No command opens an
SSH connection or reads client/signing credentials. Invoke through the approved
pinned route as root; authorization for ledger replacement remains the separate
reset coordinator's responsibility.

Run capture on the approved Linux guest after stopping all four validator units
and before starting the replacement deployment. It reads the guest's Ed25519 SSH
host public key, acquires the existing transition locks, checks all four loaded
systemd units are stopped, derives the configuration release
from each `current` symlink and the daemon revision/argv from each installed unit,
hashes all installed artifacts, and records exact stopped state identities. It
refuses changed selectors, units, files, host identity, or unsafe ownership, then
atomically writes a new mode0600 typed record. Its JSON result prints the digest
for `--expected-current-runtime-sha256`; the operator never edits runtime JSON.
It verifies the independently pinned host pair and native edge capture before
publication. The capture signature must match the edge account's custody key and
the sealed predecessor inventory, authorization, nonce and genesis. It also pins
the actual installed guest dispatcher and first validator coordinator guard.
The installed unit source revision is the revision in its exact daemon path, which
must use the current `release-<commit>-update-<operation>` launcher form.

`current-runtime` is a mode0600 closed Norito JSON record with
`schema: "iroha.taira.dispatcher-current-runtime.v1"`, `host_identity_sha256`,
`hosts`, `validators`, and `native_edge`. The four ordered validators are existing current
`ValidatorAdmittedReleaseV1` values (configuration commit/release root, exact argv,
five ordered `OccupiedArtifactV1` records and explicit stopped state device/inode).
The edge is a `SignedNativeEdgeCaptureV1`, containing the native prior release,
owner, dispatcher and guard, metadata-only nginx/main inputs, exact nginx master,
and the owned public publication. Private configuration content
is neither exported nor hashed by this capture contract. These are the same prior-release records used
by current reset input construction. Executable and unit source revisions remain
independent of the configuration release. Select them from retained admitted update
facts plus fresh observations; do not infer the executable from the configuration
selector or substitute inventory artifacts from an earlier deployment. Unknown
schemas and fields fail. The retained inventory is hash-bound as opaque history;
it is not decoded through an older schema or re-admitted as a current candidate.

The predecessor can also be a deployment that was rolled back after it touched all
four validators. The stopped validators must then have exactly the releases,
artifacts and state directories that its signed inventory names, whether that
inventory signed them as running or as stopped. Failed attempts that the terminal
journal retains from a resumed rollback do not refuse the transition.

The trusted reset owner signs the edge candidate separately. Its commit, tree,
Cargo.lock and source closure must match the authenticated imported source.
Its target is exactly `x86_64-unknown-linux-gnu`. The retained public CLI copy
must match its signed path, digest, size and mode. The signed candidate and
native custody capture must agree on the prepared edge dispatcher and guard. Changing a physical SSH route, owner,
custody root or custody key requires a new independently admitted host selection;
a candidate artifact digest cannot authorize such a change.

The producer acquires the existing updater, journal, and host action locks and
retains all input descriptors while deriving a private plan. It derives current
selector/state identities, exact old controller/guards, and the sealed completed
lease/progress/terminal pins. Retained positive terminal counters describe that
exact pinned predecessor proof, independently of the candidate's execution steps.
Installed guards must already bind the supplied trusted public-key bytes. Review
the generated plan and digest before invoking `--action apply` with those same
arguments. No new signing key or trust root is created.

Apply first retains exact old bytes, publishes durable ownership and identity
records, removes the fixed dispatcher, then rejects live references to its inode
through process executables, descriptors and maps. Each guard is published under
that absence barrier; the dispatcher is published last. Locks alone are not a
claim that old pre-admitted requests are gone. Partial operations fail closed and
resume using the same plan and `--action apply`. Exact partial prefixes are
resumed; changed files, inodes, foreign namespace entries and mismatched intents
are refused. Check reports target guard hashes; successful apply reports observed
result hashes for the next reset's public input producer.

Copy staging stays private at mode0600 until its complete bytes match the pinned
source. The held descriptor then receives the exact final mode before exclusive
publication, independently of the inherited umask. A resumed private prefix must
match the source; a staged file already carrying the final mode must be complete
and hash-identical. Other modes, changed inodes and foreign bytes are refused.

Use the same pinned command with `--action rollback` to restore all five exact old
byte sequences. Rollback first revalidates the unchanged lease/progress, current
selectors, state identities, file pins and service states, then uses the same
absence barrier. It refuses after a new deployment starts or protected runtime
changes. Interrupted rollback resumes with that same action. Completed repeats
verify custody without republishing. Retained backups and control history are
never removed by either action. A rolled-back operation cannot be reapplied.

A completed transition leaves the validators stopped. Start all four units again
and capture the host pair and the native edge capability again before you
[replace the network](../../docs/source/taira_release.md): both contain the hashes of the
dispatcher and guards that the transition replaced. A rollback of the transition
also needs all four units stopped.

Include both dispatcher copies and the 2 GiB deployment reserve in the
[capacity check](../../docs/source/taira_disk_capacity.md). Count each allocation
once on its actual filesystem. This transition prepares the controller.
Qualification and ledger reset have separate receipts.
