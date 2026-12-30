# One-time Taira Time and Ironwood activation

The network owner authorized this exception on 2026-11-08, in two answers relayed by the session
that asked them: a one-time Time and Ironwood activation on Taira, and these terms for it. It applies
only to chain `fc56984b-2be7-431d-840e-21514d1883f0` and its existing genesis-derived network
identity. It is not permission for a reset, a general Parliament, runtime-proposal, executor-upgrade
or role-management grant, a chain parameter change, or a second transition. Implementation is not
deployment qualification, and the timing of the validator roll and of the final signing need the
owner's separate go.

The retained authorization is `owner-authorization-time-ironwood-20261108.json`, SHA-256
`7cc548e3d095b55164866888464a5853ace65cabc6806e1dacbca74582800966`, amended by
`owner-authorization-time-ironwood-20261108-addendum-1.json`, SHA-256
`b6c42a283b1db297994aa1ddabd076aab45fdc8fec4c268dd281ad04f5fd4771`, which names the first digest.
The implementation pins the addendum digest and the exact Taira chain and network identities.

## Why a certificate

Taira selected the SoraFS repair (`specs/sorafs/taira_repair_v1.md`), so its selection `f4f73c12…`
and kernel differ from the baseline. No account holds `CanProposeRuntimeChangeSet`,
`CanManageParliament` or `CanManageRoles`, and the first two cannot be delegated under the Initial
executor, so the governed route has no proposer. The compiled Ironwood constructors also accept only
the baseline kernel.

## Certificate and boundary

`ScheduleTairaTimeIronwoodV1` has the new tolerant wire ID
`iroha.runtime.taira_time_ironwood.schedule.v1`. No selection binds it. Its certificate contains a
canonical `TairaActivationPlanV1` signed independently by every member of the exact four-seat
committee scheduled for the executing height. The plan binds the chain, network, operation identity,
complete change set, frozen notice, committee, expiry, owner authorization, release and source
closure digests, and the exact Ironwood pool. Swapped, repeated or missing signatures fail.

The certificate must be the sole instruction of a direct external signed transaction on the
universal root. A sealed reveal, contract call, batch or nested invocation cannot enter this boundary.
The boundary validates the deployment, roster and expiry, and computes the only allowed change set
from the release catalog. An invalid certificate stays the unbound envelope it is on a release that
kept this payload opaque, so old and new validators commit the same rejection. A valid certificate
requires all four validators to run this release first.

`iroha taira time-ironwood` prepares it offline: `draft-change-set` from the selection that
`GET /v1/runtime/upgrades` returns, `prepare`, `sign` once with each validator's credential, then
`assemble`, which writes one instruction for `iroha tx stdin`. The tool derives the
published definitions from this release and prints their count and digest; the copied-State execution
below reports the same two values from real State, and the boundary refuses any difference.

The certificate takes the place of Parliament's approval and of nothing else. Its handler calls
`change_set::enact`, the path Parliament enactment uses, and retains the complete certificate at
`runtime/taira_time_ironwood/certificate` as the once-only receipt. Normal signed-transaction
admission, resource metering and fees remain mandatory. Scheduling selects nothing.

## Activation

Every current validator then attests with the ordinary `AttestRuntimeSupportV1`. At the start of the
effective height `change_set::activate_due` activates the change set if all four attested, its notice
elapsed and it still applies; otherwise it lapses and never applies.

The universal root's runtime-upgrade lane policy refuses these instructions without a Parliament
module, and Taira's consensus configuration names none on its universal lanes. Naming one would change
that configuration, which this authorization does not cover. The retained certificate takes the
module's place for attestations of its own change set, and nothing else; each attestation is still
verified against the committee at activation. Before a certificate is retained every release refuses
the same way, so mixed validators cannot diverge on this.

A lapse selects nothing, so it leaves the activation open: a new certificate, with a later height and
all four signatures again, may replace the lapsed receipt. Nothing else reopens it. While a change set
is scheduled, activated or cancelled, every other certificate is refused, and once the successor is
selected the exact-predecessor check also refuses. The selection changes at most once. A lapsed
attempt leaves its record and is ignored by the lineage.

The height must leave room for four attestation transactions. They are ordinary transactions, so each
needs a block, and other traffic also advances the height. Under load the measured median block gap
was 13.5 s, so 64 blocks is about 14 minutes. The operator reads `GET /v1/runtime/upgrades` before the
height and checks that the record lists all four attestations. Idle chains create no blocks, so after
the attestations ordinary traffic must carry the chain to the height. A missed attestation costs a
lapse and a re-signing, not a release.

The change set moves the repaired selection to the compiled Time and Ironwood composition and keeps
the repair kernel. It uses the byte-preserving Ironwood identity cutover and rewrites no row. The spent
repair instruction is unbound and deactivated. Its services profile, implementation and storage set
are the compiled composition's, so the world schema equals the existing Ironwood family entry and the
SDK supported pair is unchanged. No new storage, definition kind or kernel is introduced.

`lifecycle_activation::committed_policy` now accepts the retained repair certificate as the provenance
of the one step that has no change-set record. Without this every lineage read on Taira refuses.

## Pool bootstrap

The Ironwood pool needs the successor selected, so it is a second transaction after activation: the
ordinary `iroha.privacy.bootstrap_ironwood_pool.v1` with the plan's exact values. While the certified
change set is activated and its successor selected, the retained certificate stands in for
`CanEnactGovernance` for exactly that pool. Every other check of the instruction stays, and a repeat
refuses as already initialized. Any other pool still needs the permission. The plan's reserve account
must already exist: register it by ordinary transaction before this step.

## Receipts

The two receipts, this certificate and `sorafs/repair/certificate`, carry authority, and only their
native handlers write them. A deployed contract's durable writes are always scoped to its own
`sc/<digest>/` namespace, generic programs are refused the durable-state syscalls by the static
generic profile, a proved artifact needs a snapshot that owns the path, and no instruction carries a
caller-chosen state path.

## Qualification before activation

- Read-only preflights against authenticated exports: `trigger_lifecycle_preflight` and the exact
  change-set construction against the authenticated selection.
- All-four native replay of retained histories on the release that will activate.
- Copied-State execution of the schedule, attestations, activation block and pool bootstrap, without
  consensus voting: `iroha3d --check-replay --rehearse-taira-activation`. It reports the resulting
  kernel, the lineage read, and capture sizing over the complete trigger registry. Production validator
  keys must not sign a divergent rehearsal fork.
- The four-peer campaign `specs/ironwood_activation_runbook.md` requires. A network's identity is its
  genesis header hash, so a local network can never pass the deployment check, and release source has
  no toggle for it. The campaign runs the candidate plus an out-of-tree patch that changes only that
  check, and reaches the repaired selection through the real repair boundary. It exercises consensus
  and readers on a binary one check away from the release; the release binary itself is covered by the
  copied-State execution above and by unit tests.
- The decoder gate in `specs/ironwood_runtime_transition.md`, plus this wire ID: every block and
  snapshot consumer has the new decoders before activation, including application services and the Kotlin and
  Swift SDKs. Base-tree observers stop at the effective height with `UnsupportedRuntime`.

Time and Ironwood go ahead of the SoraFS authority work (`specs/sorafs_authority_governance.md`),
which then needs a further composition, schema-family entry and reader rebuild.
