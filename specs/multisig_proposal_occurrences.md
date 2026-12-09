# Native multisig proposal occurrences

This first-release contract separates an intentional proposal from its instruction
commitment. It applies to SORA Nexus native multisig execution, Torii, SDKs and
applications. There is no instruction-hash selector or compatibility decoder.

## Identity and signed instructions

`MultisigProposalNonce` is a required, nonzero 32-byte caller nonce. Its JSON and CLI
representation is exactly 64 lowercase hexadecimal digits. The caller persists the
nonce before preparing or submitting a proposal. Retry and restart reuse it.

`MultisigProposalId::derive` is the canonical native owner. It hashes the Norito
`ProposalIdentity` struct containing, in order:

1. Domain string `iroha.multisig.proposal-occurrence.v1`.
2. Native `NetworkId`.
3. Original concrete multisig `AccountId`.
4. `MultisigProposalNonce`.

The helper uses `HashOf::new` over this typed struct. Its result is a distinct native
32-byte type with the same strict lowercase hex representation. SDKs call the native
helper; browser applications retain and bind the inspected native result.

The instruction vector does not enter occurrence derivation. Reusing a nonce with
changed instructions addresses the same reserved slot and rejects. `instructions_hash`
continues to mean `HashOf<Vec<InstructionBox>>` and never identifies an occurrence.

| Native instruction | Required fields |
| --- | --- |
| `MultisigPropose` | `account`, `proposal_nonce`, `instructions`, `transaction_ttl_ms` |
| `MultisigApprove` | `account`, `proposal_id`, `instructions_hash` |
| `MultisigCancel` | `account`, `proposal_id`, `instructions_hash` |

Propose execution derives the occurrence from the installed native network and original
concrete account. Approve and Cancel match the occurrence and instruction commitment.
The enclosing transaction independently binds network, signer, fees and exact executable.

## Lifecycle and controller policy

An occurrence retains its original network, account, nonce, ID, full instructions,
instruction hash, signed TTL choice, first committed proposal time and fixed expiry.
Approvals may change only the approvals set. Duplicate proposals never renew expiry or
execute again. Terminal finalized, canceled and expired occurrences remain reserved.
A new intentional payment can use the same contents with a fresh nonce.

Cancellation is a separate occurrence whose instructions contain
`MultisigCancel(target_account, target_proposal_id, target_instructions_hash)`.
The wrapper and target retain separate terminal records and authenticated outcomes.
Later signers approve the explicit wrapper occurrence and content commitment. There is
no automatic lookup by equal cancellation contents or participation-mode switching.
A cancellation wrapper cannot itself be the target of cancellation.

All controller-changing paths require outstanding-proposal invalidation before changing
signatories, quorum or controller. Old terminal history remains under the original
account; approvals do not migrate into a different authority policy. Nested multisig
signatories remain unsupported, and unreachable automatic relay state is removed.

## Authority

Membership and authority come from the multisig's own specification. Only the multisig account
itself and a signatory named in its specification may propose or approve. Registration,
`AddSignatory`, `RemoveSignatory`, re-registration and controller replacement write no role on
the multisig, its signatories or the owner of its home domain. Registration still requires the
home domain owner and every signatory to resolve, and materializes missing signatories.

Earlier releases wrote a `MULTISIG_SIGNATORY/<domain|domainless>/<suffix>` marker role on the
role owner, the multisig and each signatory, and accepted a holder of that role, or an account
whose role the multisig held, as a proposer or approver. Every account named as a signatory paid
one of its 64 role assignments (`specs/role_state_bounds.md`) without consenting, so any account
could exhaust another's role capacity by registering multisigs that name it. Three authorities
that followed from the marker roles are removed on purpose:

1. The owner of the home domain may no longer propose on, or approve (and so nudge to execution),
   a multisig homed in its domain. The home domain affects routing only. A domain owner's control
   over a domain's accounts never extended to spending a multisig's funds.
2. A holder of the multisig's marker role, to whom the role owner granted it, gains nothing. The
   role owner could otherwise let arbitrary accounts, outside the signatories the specification
   commits to, open proposals and submit the approval that executes a proposal whose signatory
   weight already meets the quorum.
3. A parent multisig gains no authority over a signatory that later became a multisig through
   controller replacement. The parent held the child's role only as a side effect of the rekey
   moving role assignments; nested multisig signatories are otherwise unsupported.

A World written by an earlier release may still hold marker roles. They stay as ordinary roles
with no permissions in the reserved namespace. Nothing reads them for authority. The executor
refuses to register a role in the namespace and refuses to grant an existing one, so nobody can
create or grant more. Each assignment still counts toward its holder's 64 roles until it is
revoked; the holder may revoke its own assignment. No migration is needed.

## Deferred runtime consent

Not built. A pending occurrence executes through the current executor and bindings when its
quorum is reached (`specs/live_runtime_upgrades.md` §8.2). Capturing the resolved closure at
proposal admission would change what the baseline's proposal and approval write and decide, so it
ships as a release addition that rebinds those interfaces, never inside the baseline (TODO, §14).
Native multisig state under `multisig/` stays out of reach of contract durable-state artifacts.

## Transport and durable application custody

`/v1/multisig/propose` requires `proposal_nonce`. `/approve` requires both `proposal_id`
and `instructions_hash`. Resolve requires only `proposal_id` as its proposal selector;
responses contain separate ID and content-hash fields. Lists and pagination key by
occurrence, retaining equal-content proposals independently.

`/cancel` requires a new wrapper `proposal_nonce`, `target_proposal_id` and
`target_instructions_hash`. It always prepares or submits creation of that wrapper.
Its response names `cancel_proposal_id`, `cancel_instructions_hash` and both target
fields. Further signers use ordinary `/approve` with the wrapper ID and hash.

Application `action_id` identifies one staff participation and is separate from the
shared occurrence. Durable custody binds network, original account, nonce, reviewed
intent, exact request/prepare/signed bytes and the original action deadline. An atomic
occurrence reservation rejects conflicting intent while permitting distinct signers'
participations. Ambiguous submission or expiry never silently generates a new nonce.

## Authenticated completion

Approval outcomes, terminal execution state and native evidence bind both occurrence ID
and content hash. The execution-evidence route selects:

```text
/v1/multisig/execution-evidence/{account}/{entrypoint_hash}/{proposal_id}/{instructions_hash}
```

A lookup result is an untrusted candidate. Completion requires checkpoint-rooted native
verification of the successful entrypoint, the exact retained terminal execution and
World membership, with matching network, account, occurrence and content. Proof for
occurrence A cannot complete identical-content occurrence B. Cancellation wrapper
execution and target cancellation are independently authenticated facts.

Controller changes can cancel an outstanding subject without executing a cancellation
wrapper. This terminal state requires the exact retained cancellation original in a
checkpoint-rooted World snapshot. It does not prove that a staff participation committed
or that a monetary effect executed. Applications stop retrying the canceled occurrence
and display its terminal state; they never infer a successful payment from cancellation.

## Acceptance

- Identical instructions with different nonces remain independently pending and execute once each.
- Conflicting nonce reuse, changed TTL and replay after every terminal status fail without mutation.
- Approval, cancellation, fee routing and rooted evidence cannot substitute equal-content occurrences.
- Canceling A leaves equal-content B untouched; wrapper and target histories remain readable.
- Every controller-change route refuses active approval migration and preserves immutable history.
- Restart preserves nonce, exact originals, terminal reservations and non-sliding deadlines.
- SDK, CLI and portal history preserve distinct occurrences and reject missing, duplicate, unknown or hash-only selector fields.

This is a source-level first-release protocol change. Matching validator, service and SDK
artifacts must be validated and installed together. Existing encoded proposal state is
not decoded through a legacy alias; deployment must explicitly account for the actual
retained state before selecting its rollout procedure.
