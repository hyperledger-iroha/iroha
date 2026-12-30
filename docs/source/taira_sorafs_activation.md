# Taira SoraFS activation status

The [repair contract](../../specs/sorafs/taira_repair_v1.md) distinguishes the two
authorized networks. The 30 December 2026 authorization for public Taira 2536
covers only the `e29912b9…` selection. Validate its exact ID on all four seats
and require an empty upgrade schedule before collecting parent-bound signatures.
Use the Taira account discriminant 369. The earlier 4978 network, its provider
records and its SORA Cars gateway cannot stand in for 2536.

Taira 2536 runs Inrou on its four validators. Keep their operator-preseed stores
separate from the three nonvoting storage observers. Verify the genesis at each
provider endpoint before admitting it. Confirm the new pin and every assigned
replica on 2536 before enabling the CID route. A certificate, CORS preflight or
successful package proof alone does not establish availability.

The repair publishes a new immutable kernel, interface and implementation and
selects that exact successor in the same transaction that initializes SoraFS.
It does not extend the existing threshold-key lifecycle or grant general governance
powers. The original lifecycle carrier was rejected and removed.

Implementation and local
checks alone do not establish deployment: the signed release must replay the
retained Taira history, preserve application state, pass native client proof verification,
and ingest and retrieve the published content through all three providers.

Operator tooling lives under `iroha sorafs toolkit repair`: draft the exact change
set, prepare its parent-bound plan, sign separately with each of the four scheduled
validators, and assemble the certificate. Kagami checkpoint evidence supplies the
native parent core/result hashes. Retain exact source, release, authorization,
qualification, payload, signature and finalized transaction evidence together.

Ordinary authenticated transactions then configure reserve, provider credit and
capacity. `sorafs_cli deploy` consumes the verified prepared package. Only a finalized
publication with verified public browser retrieval establishes a working gateway URL.

Publication uploads one assigned provider at a time, waiting for that provider's
exact order/revision completion before sending the next source. Progress is
refreshed before each upload, so a provider that completed in the background, for
example by native replication from a provider that already completed, is not
uploaded again. When the assignment refuses a header or chunk (403 or 409), the
publisher rereads that provider's progress for up to a minute, because a provider
can be a block ahead of `--torii-url`, and fails only if its completion does not
appear. Progress reads retry a short run of lost connections and gateway timeouts;
Torii's own refusals stay final. These reads are scheduling signals; the final
challenged native proof still must authenticate completion of all replicas. The
publisher needs only the providers' public source endpoints, never access to their
storage.

The client deadline, from registration through the challenged completion proof,
defaults to 600 s. Raise it with `--client-deadline-secs=N` (60 to 86400) for
multi-gigabyte packages: staging a 3 GB, 24,259-chunk package to three providers in
turn at about 15 chunks/s takes well over an hour, so allow several hours. A pending
order's on-chain ingest deadline still ends the wait.

With `--stage-providers=N` the publisher stops staging once N assigned providers have
completed, wherever they fall in assignment order; each remaining assignment then
replicates natively from a completed provider while the publisher waits for its
authenticated completion. Native replication can be slower than staging, so allow a
correspondingly longer client deadline.
