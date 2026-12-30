# Independently governed data space roots

In SORA Nexus, an independently signed data space root can select the new
`iroha.runtime.child_admin.v1` service. This source addition preserves the
Universal root's SORA Parliament path and every installed baseline descriptor.
A data space catalog entry or validator key confers no administrator authority.

## Authority and foundation

The addition owns `world.runtime_child_admin_state`, a canonical cell containing
the full child network, parent network, full-width data space and native instance
identity, an explicit administrator policy, and the next certificate nonce.
Ordinary storage installation writes `None` and grants no authority. The selected
service refuses an absent policy, an unselected cell, or a foreign root.

A fresh child genesis can sign one canonical `runtime_child_foundation_v1`
parameter (`ChildRuntimeFoundationV1`). It contains the exact compiled foundation
selection and revision-one policy, without the eventual genesis hash. The fixed
foundation composes the baseline, lifecycle storage and child administration.
Only `AuthenticatedGenesisOutputSource` can select that original recipe. The
pristine genesis installer checks its signed child scope, actual genesis network,
exact source position, empty authority and expected selection before publishing
the initial State. A substituted source, duplicate recipe, Global scope or
different selection is refused. Failed later genesis execution discards the
entire unpublished overlay.

Genesis retains the original source capability through execution and requires
the final recipe, selection and initial authority to remain unchanged. Ordinary
parameter writes and executor data-model reconciliation cannot replace or remove
the founded child's recipe. The immutable recipe anchors the child's activated
selection history. Current policy rotation does not rewrite that anchor.

Snapshot decoding retains the exact current and predecessor administrator cells.
Both cuts validate the retained foundation and policy; the State restoration owner
also compares their network and native instance with the restored root. A baseline
snapshot omits this uninstalled cell and restores it empty. An installed cell is
required, and a local decoder refusal remains retryable without changing either cut.
These structural checks do not replace certified-history authentication.

This foundation applies only to new signed genesis sources. There is no live
initializer, reset-based upgrade or inferred adoption path for existing children.

### Private deployment

`kagami dataspace up ALIAS --network PROFILE --child-admin-policy FILE`
accepts a public `ChildRuntimeAdminPolicyV1` JSON document for a fresh data space.
The caller specifies revision 1, sorted distinct administrator public keys,
threshold, notice and optional provenance policy. Neither the operator nor the
validators become administrators implicitly. The deployment library exposes
the same choice as `PrivateRootSpec.child_admin_policy`. Without a policy,
a new data space keeps the baseline. A managed restart may omit the file or
repeat the original policy. A different policy is refused. Later rotations
use the governed certificate path.

The governed deployment signs the child foundation with the
`iroha.dataspace.fee_custody.v1` guard. It registers a separate empty sponsor
account and refuses ordinary credits to it from the first block. The original
child foundation remains independently identifiable. Its administrators may
adopt the guard by the same governed change process.
Its keyless ID uses the deployment gas custody domain with three framed fields,
`private-fee-sponsor-vault-v1`, the fee sink's account ID bytes, and the
big-endian 64-bit data space ID. The fee sink uses one field. No program or
beneficiary is created. To enable local sponsorship, draft
`iroha ops runtime upgrade draft --addition iroha.dataspace.fee_sponsorship.v1`
with the chosen effective height and qualification digest, then obtain the
child administrator certificate and validator support described below.

## Administrative actions

`AuthorizeChildRuntimeActionV1` carries the complete exact action plan and
threshold certificate. The plan binds every root identity component, policy
digest and revision, next nonce, an inclusive first height, an exclusive expiry
height, and one action: schedule, cancel or rotate the administrator policy.
Administrators and signatures are strictly sorted and unique, bounded at 64.
Every supplied signature must verify; reaching threshold does not excuse an
invalid extra signature. Policy frames are bounded at 64 KiB; action certificates
at 8 MiB. Policy rotations advance the revision exactly once and never reset the
nonce. Exhausted counters refuse further actions.

Policy and plan identities stream their domain and canonical Norito frame into
the hash without retaining an encoded frame. Serializer scratch refusals retain
their original retry cause. Administrative signature preimages reserve their
complete domain and frame in the original allocation scope.

The new instruction must be the sole direct instruction of the original signed
native transaction. That transaction's complete canonical frame is bounded at the
largest action certificate plus 64 KiB, the envelope of every other native
carrier, so each certificate the administrators can validly sign has a carrier,
a service addition's publication among them; the root's committed `max_tx_bytes`
applies first. Any ordinarily admitted payer can relay it; the certificate
owns administrative authority. A private one-use source token binds the exact
outer transaction and instruction. VM effects, callbacks, deferred instructions,
captured obligations, substituted instructions and mixed instruction vectors do
not receive that authority. Local decoding or unavailable-crypto refusals retain
their original unfinished-execution cause.

Scheduling freezes the signed policy’s notice and support window into the change-set record and
checks its block delay, declared provenance policy, projected predecessor,
successor closure, migrations and obligations. Activation still uses the existing
block-start engine, both committed-time notice bounds, and support from every
validator scheduled for the actual activation height. Rotation invalidates unsubmitted old-policy certificates;
already scheduled changes retain their original approval and may be cancelled.
Only a still-scheduled local change can be cancelled.

A founded child also owns its own history instructions. Its committed selection
installs the lifecycle State, so `RaiseRuntimeStartupFloorV1` has a private-root
scope owner there, and `RetireRuntimeDefinitionV1` gains one when the child
activates the retirement addition. Neither names a data space or takes authority
from scope: a floor needs the statement of every current validator of the child
over its own network and committed block, and a receipt needs the child's own
governed exclusion and effective floor. A private root whose selection lacks
that State refuses both, as before.

`AttestChildRuntimeSupportV1` records validator release support through its own
direct source. Administrator approval never substitutes for validator support,
and validator membership never substitutes for administrator approval. The
operator attestation route and CLI preserve the signed root in the instruction
family they draft and relay. Upgrade drafts use the founded child's exact scope.

A founded child can schedule `iroha.runtime.child_retirement.v1` to rebind its startup-floor
and finalization instructions to their child-specific implementations. Both predecessors must
be unrestricted. The new bindings require direct native instructions on the local root.
Raising its floor requires every current validator's signature over the local network and
committed block. Finalization checks the permanent governed exclusion, effective floor and
remaining execution and obligation dependencies.

## Qualification

The [private fee sponsorship run](../nexus_fee_model.md#four-validator-qualification)
verified signed child genesis, threshold scheduling, four validator attestations,
activation and cold restart on the guarded foundation. The wider governance
suite still requires snapshot and undo regressions, the remaining governed
journeys and retirement evidence on every root. Component fixtures that
populate a World exercise those components only.
