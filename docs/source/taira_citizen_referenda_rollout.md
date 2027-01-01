# Bring citizen referenda and court disputes to Taira

Updated 2026-12-27. **Every step marked "Owner OK"
touches a validator or a live ledger and needs the owner's explicit approval
at that moment.** An approval of this document, or of an earlier step, does not
count. [Deploy Taira](taira_release.md) describes the deployment command itself.

## What each feature needs

| Feature | New release on the validators | Activation of a citizen referendum module | Something else |
| --- | --- | --- | --- |
| The six signed reads ([API](../../specs/governance_api.md)) | yes | no | |
| Become a citizen, leave, release the bond | only for the reads | no | the bond |
| Open an escrow and raise a dispute | only for the reads | no | |
| Decide a dispute | only for the reads | no | an account with `CanResolveEscrowDispute` |
| Create a referendum | yes | yes | citizenship, a voting asset with a fixed decimal scale |
| Vote in it | yes, on every validator | yes | citizenship, a safe ballot escrow, a free ballot place |

A network that runs the release without the activation answers the referenda read
with `creation.refusal: "FEATURE_NOT_ACTIVE"`.

## Preserve the public 2536 ledger

As of 2026-12-27 the official endpoint serves the 2536 genesis. Compare both account
capabilities and block one with the [owner decision](../../specs/runtime/owner-authorization-parliament-bootstrap-2536-20261228.json).
At height 2164 the four validators agreed on the predecessor in that decision. An
operator check of the installed configurations found the citizenship escrow explicitly
set and both ballot roles omitted on every validator. Their shared default has a
published signing key. Treat the original citizen ballot addition as unsafe on this root.

At height 2165 signed reads confirmed the sample escrow and a voting asset of
`5PgFjEiWr1iqE2a7Wp1R2gB4eVEB`. It was absent from the complete public definition
list on each validator. All four returned 404 for its detail and 200 for the
citizenship asset `6TEAJqbb8oEPmLncoNiMRbLEK6tw` (test XOR, scale 9).
Verify both the asset and the custody choice when reviewing the proposal.

Use **path A with `iroha.governance.referenda.keyless.v1`**. This candidate changes the
selected implementation, leaving the committed governance configuration and previous
referendum records intact. It denominates new citizen ballots in the existing citizenship asset and creates
distinct protocol accounts for ballot escrow and slashing.
It cannot recover stakes deposited under an earlier policy. Check the installed
implementation, the selected roles and any outstanding obligations before opening voting.
The wallet obtains both roles of an existing ballot from its frozen policy. The governance
capabilities route returns only the escrow for new citizen ballots.

1. Confirm the retained history and upgrade policy. Qualify the release, reproduce the
   immutable definition closure and authenticated draft, and verify support on all four peers.
   Keep a reviewed recovery plan that preserves the retained tip. Never use a genesis reset.
2. Follow the [2536 bootstrap](../../specs/runtime/taira_parliament_bootstrap_v1.md). It
   installs anonymous Parliament alone. Obtain independent signatures from all four scheduled
   validators for one reviewed plan. The first committed schedule spends the authorization
   even on lapse. Check the fresh plan expiry, one-block and 30-minute notice, zero approval cushion,
   support attestations and the single effective height. Require the activated receipt.
3. Re-read the selection and policy. The block-1860 proposer can open the separate
   anonymous runtime-upgrade attempt. Parliament must approve the keyless module.
   Confirm the enacted result, attestations and activation before reporting referenda live.
   A release, an unsigned draft and a scheduled change each fall short of activation.

## Historical observations before the endpoint moved

Public, unsigned reads on 2026-12-25, except where a line says signed. Repeat them
before any decision.

| | `https://taira.sora.org` | `https://reset.sorafs.taira.sora.org` |
| --- | --- | --- |
| Network (`/v1/accounts/capabilities`) | original, `4978D0BD…` | founded 2026-12-22, `2536F596…` |
| Data model (`/v1/node/capabilities`) | 4 | 5 |
| Six new reads (`/openapi.json`) | none | none |
| Blocks and citizens (`/status`) | 22,572 and 22 | 1,495 and 16 |
| Faucet claim (`/v1/accounts/faucet/policy`) | 25,000 XOR | 25,000 XOR |

- The current SDK needs data model 5. A current wallet cannot sign for
  `taira.sora.org` until that name serves a current network, whichever path is chosen.
- Citizenship costs 1,000,000 XOR (`citizenship_bond_amount`), which is 40 faucet
  claims. The gap is [deliberate](../../configs/soranexus/taira/README.md#residual-sybil-risk).
  A new user cannot become a citizen from the faucet in one sitting.
- The hosts report the builds `5434cdcc41` (official) and `47440dc074` (reset). Neither
  commit is in this repository, so their exact source is unknown.
- Signed reads were tried on `reset.sorafs.taira.sora.org` only, with a fresh key whose
  account is not on the ledger. The six new reads answer 404 `route_not_found`.
  `/v1/gov/capabilities` answers 403 `query_validation_failed`, "canonical request account
  is not registered". This release answers the same case with
  `canonical_account_not_registered`. The older builds do not have that code.
- The live ballot escrow, slash receiver, voting asset, bond and window settings are
  still unread. Reading them needs a registered account.
  TODO(live values): add them from the check with the one approved test account.

## Settle first

Every path has to answer these points. Point 3 is about the court only.

1. **All validators need the ballot update fix before any citizen can vote.** In the
   commit that this release starts from, one signed `UpdatePlainConviction` stops every
   validator at the block that carries it. This release contains the fix. Whether
   `5434cdcc41` and `47440dc074` have the fault is unknown. **Never test it against
   them.** Activate referenda only after all four validators report the fixed release,
   and never roll one of them back to an older build afterwards.
2. **Ballot stakes need a safe escrow.** A vote moves its stake to
   `gov.bond_escrow_account`, and a slash moves a part on to `gov.slash_receiver_account`.
   Kagami's default for both is an account whose private key is published in
   `defaults/client.toml`. On a network with the default, anyone can take the stakes of
   all voters. Read `bond_escrow_account` from the signed `GET /v1/gov/capabilities`. Do
   not activate referenda while it names a published key.
   - A new network: `--citizen-referenda` gives it two fresh accounts whose keys are
     discarded, and the reset tooling refuses a referenda genesis without them.
   - On an existing network without citizen referenda, select the governed keyless
     implementation. Changing `[gov]` would change the execution policy digest.
3. **The first court member must be in genesis.** Only an account that already holds
   `CanResolveEscrowDispute` can grant it. No Parliament proposal grants it. A running
   network without a holder can never get one by transaction. It needs a new runtime
   rule, which does not exist, or a new genesis. Whether a live network has a holder was
   not checked. `--escrow-court-public-key` seats one in a new genesis.
   A holder adds another member with:

   ```sh
   echo '{"name":"CanResolveEscrowDispute","payload":null}' |
     iroha --config COURT_CLIENT.toml account permission grant --id NEW_MEMBER
   ```

4. **The voting asset needs a fixed decimal scale.** Otherwise every attempt to create a
   referendum is refused, although the read says that creation is available. An asset gets
   its scale when it is registered. `--citizen-referenda` refuses to seat such a network. On a
   running network, verify the selected asset from signed capabilities. Before
   proposing keyless activation, verify the registered citizenship asset and scale.
5. **Voting windows and ballot places.** See [the next section](#ballot-places).
6. **Local proof.** The [four-validator lifecycle test](../../integration_tests/README.md#citizens-referenda-and-the-escrow-court)
   must pass on the exact release commit.
   TODO: name the commit and its evidence.

## Ballot places

**Owner decision: which window length, and is 64 enough?**

The ledger retains at most 64 public ballots at once, over all referenda and all voters
(`fastpq_source.mandatory.max_retained_obligations`). The number is fixed at genesis.

- A ballot in block `h` with a lock of `d` blocks holds its place through block `h + d`.
  The start of block `h + d + 1` frees it. Closing the referendum does not. The lock always
  reaches the end of the referendum.
- **One referendum can therefore never have more than 64 voters,** whatever its window.
  Sixteen citizens who all vote in four open referenda fill the ledger. The 65th ballot
  is refused with `BALLOT_CAPACITY_REACHED`. Locks of ZK ballots share the places.
- Changing an existing ballot needs no new place.
- The network produces no empty blocks. A quiet network frees nothing, so real times are
  longer than the ones below.

How long one ballot can hold its place. The voter chooses a lock of at least one
conviction step (100 blocks) that reaches the end of the referendum. The longest lock is
the same in every block of a referendum. It is the larger of 500 blocks, which give the
highest conviction ((6 − 1) × 100), and the distance from the first voting block to the
last. An update starts a new lock, so the longest hold is a vote in the first block and an
update with the longest lock in the last block.

| `gov.window_span` | Shortest lock in the first block | Longest lock | Longest hold | At 1,000 ms per block |
| --- | --- | --- | --- | --- |
| 3,600 (canonical) | 3,599 blocks | 3,599 blocks | 7,198 blocks | 2 hours |
| 500 | 499 blocks | 500 blocks | 999 blocks | 17 minutes |
| 100 (Kagami's default) | 100 blocks | 500 blocks | 599 blocks | 10 minutes |

The table assumes a referendum that uses the whole span, the canonical conviction rules,
the cadence of a generated network and traffic in every block.

Choices:

- **Keep 3,600 and 64.** Enough for a test network with sixteen citizens and up to four
  open referenda. Eight citizens who each open one referendum and vote in all eight fill
  every place, for up to 7,198 blocks.
- **Shorten `gov.window_span`**, for example to 500, in
  [the profile](../../configs/soranexus/taira/config.toml) before seating. Places return
  sooner and votes are shorter. The limit of 64 voters stays.
- **Raise the number.** It is part of the bootstrap policy of every new network and sizes
  the block's proof source pool. It needs a measured sizing and a release of its own.

## Choose a path

| | A. Parliament approves | B. Owner certificate | C. New genesis |
| --- | --- | --- | --- |
| Keeps the ledger | yes | yes | no |
| Gives a court member | no | no | yes, with the seating option |
| Fixes the ballot escrow | yes, for new citizen ballots with the keyless module | no | yes, with the seating option |
| Missing today | qualified release, certified bootstrap and binding decision on 2536 | certificate, authorization, CLI, campaign | the deployment command cannot pass the seating options, amended owner exception |
| Main risk | opens binding ballots before their security review ends | a one-time power outside Parliament | all accounts, balances and citizens of the replaced network are lost |

Only path C can deliver every feature of the first table with the rules that exist.
Paths A and B deliver referenda, and only after points 1 to 5 are solved separately.

The original network has one more obstacle for A and B. This release cannot restart its
history without a governed transition ([status](../../status.md),
[finality archive](sumeragi_pq_archive.md)), so neither path starts there today.

## Install the release (paths A and B)

1. Run `python3 scripts/deploy_taira.py --plan-only`. It contacts no host.
2. **Owner OK.** Run `make deploy-taira TAIRA_PRESERVE_LEDGER=1`. The command replays
   private copies of all four ledgers before it stops a service. It stops on an
   incompatible ledger. Whether `2536F596…` accepts this release is not known until then.
3. Check that **all four** validators report the release
   ([point 1](#settle-first)), and run the
   [checks](#check-the-result) for the reads. `FEATURE_NOT_ACTIVE` is the correct answer now.

Rollback: until the activation the ledger holds no new table. The normal update rollback
of the deployment command applies.

## Path A: Parliament approves the addition

The activated 2536 certificate authorizes anonymous runtime-upgrade attempts only.
It binds the authorization, plan and proposer to the committed selection. The global
`PARLIAMENT_BALLOT_QUALIFICATION_V1` remains `None`. Other binding ballot purposes
remain unavailable. The following general qualification process applies outside
the certificate's narrow scope.

**What only the owner can do.** A new protocol release sets three values together: the
record digest in
[the data model](../../crates/iroha_data_model/src/governance/anonymous_ballot/qualification.rs),
and the owner key and the signed artifacts in
[Core](../../crates/iroha_core/src/governance/parliament_anonymous/qualification.rs). The
artifacts are the schemas, implementation, evidence and security review. A partial set
is refused. Signing it states that the ballot's security review is complete.

On 2536 the committed upgrade policy and the activated certificate are required.
On other networks verify the installed anonymous family, policy and
`CanProposeRuntimeChangeSet` before proceeding. Operator reads need the dedicated
operator signer. The following draft assumes a root without citizen referenda.

1. Draft the change. HEIGHT must leave room for the approval, the notice and four
   attestations:

   ```sh
   iroha --config CLIENT.toml ops runtime upgrade draft \
     --addition iroha.governance.referenda.keyless.v1 \
     --effective-height HEIGHT --qualification HEX > change_set.json
   ```

2. Verify the exact change against the selected root and all four validator drafts.
   On 2536 the certificate authorizes the named proposer only through the anonymous
   attempt. It grants no direct proposal permission.
3. **Owner OK.** Run the Parliament attempt with
   `iroha gov anonymous-parliament runtime-upgrade`. Seated citizens act for themselves.
4. **Owner OK, on each validator.** `iroha … ops runtime upgrade attest --id ID`.
5. Read `iroha … ops runtime upgrade list` until the change is activated. A missed
   attestation lets it lapse: nothing changes, and the process starts again.

Rollback: before the effective height, `ops runtime upgrade cancel --id ID`, which needs
its own approval. Afterwards only another governed change can restrict the instruction.

## Path B: an owner certificate for this one addition

The release contains four such certificates, for example for
[Time and Ironwood](../../specs/runtime/taira_time_ironwood_v1.md): each is
valid once and signed by all four scheduled validators. **None exists for referenda.** To
create one:

1. The owner writes and confirms an authorization for exactly
   `iroha.governance.referenda.v1` on exactly one network.
2. A release adds the certificate type, its handler, its `prepare`, `sign` and `assemble`
   commands, a specification and tests, and pins the digest of the authorization. The
   Parliament bootstrap needed about 1,100 lines without tests.
   The existing certificates are compiled for the original network. `2536F596…` needs its
   own compiled identity.
3. Rehearse on copied State and on four disposable validators.
4. **Owner OK.** Install that release on all four validators.
5. **Owner OK, on each validator.** Sign the plan with the validator key.
6. **Owner OK.** Submit the certificate with `iroha tx stdin`. The four validators attest
   as in path A, step 4.

Rollback is the same as in path A. A certificate that lapses changes nothing. Whether it
can be repeated depends on the authorization that the owner writes.

## Path C: a new genesis

A genesis accepts one founding recipe. The seating command selects it:

| `--sccp-operator-public-key` | `--citizen-referenda` | Recipe |
| --- | --- | --- |
| no | no | none |
| yes | no | `runtime_sccp_solana_foundation_v1` |
| no | yes | `runtime_citizen_referenda_foundation_v1` |
| yes | yes | `runtime_sccp_solana_citizen_referenda_foundation_v1` |

`--citizen-referenda` also registers the two fresh custody accounts of
[point 2](#settle-first) and copies the voting rules of
[the profile](../../configs/soranexus/taira/config.toml) to every validator: voting asset,
minimum stake, window span, minimum turnout and plain voting. Without the option the
output is the same as before.
`--escrow-court-public-key` registers one court account without funds and grants it
`CanResolveEscrowDispute`. A key that is published in this repository is refused.

**Owner decisions before any work on a host.**

- The [exception of 2026-12-23](../../specs/account_id_commitment.md#92-owner-decision-and-taira)
  allows one replacement of `2536F596…`, with an SCCP operator. It does not mention
  referenda, a court member or other escrows, and it can be used once. Amend it first
  ([proposed text](#changes-that-path-c-still-needs)).
- Name the court account and who holds its key.
- Slashed stakes go to an account without a key, so they are locked for good. Decide
  whether a named receiver should get them instead. The option does not offer one.
- Decide the [window length](#ballot-places).
- Decide whether genesis commits `runtime_upgrade_policy_v1` and names a runtime
  proposer. Without both, the new network can never adopt another governed addition.
- Decide when `https://taira.sora.org` moves. The replacement keeps that name on the
  original network and publishes the new one at `https://reset.sorafs.taira.sora.org`.
  Wallets that use the official name stay without signing until a separate move.

**Steps.**

1. Seat a disposable local network with the same options and prove all features:

   ```sh
   iroha --config NETWORK/client.toml taira seat-parliament --localnet-dir NETWORK \
     --sccp-operator-public-key ed0120… \
     --citizen-referenda --escrow-court-public-key ed0120…
   ```

   Then re-sign genesis as in the
   [seating example](../../configs/soranexus/taira/README.md#genesis-citizens).
2. Check the command's report: `founding_recipe` is
   `runtime_sccp_solana_citizen_referenda_foundation_v1`, `escrow_court` is the intended account,
   and `bond_escrow_account`, `slash_receiver_account` and `citizenship_escrow_account` are
   three different new accounts. `prepare-public-inputs` checks the signed network again.
3. Prepare the host as described in
   [Replace the one approved network](taira_release.md#replace-the-one-approved-network).
   **Owner OK** for each change on the host, also for the dispatcher transition, which
   stops the validators.
4. **Owner OK for the cutover itself.** The exception demands a separate go-ahead.

   ```sh
   python3 scripts/deploy_taira.py --replace-network NETWORK_ID \
     --sccp-operator-public-key ed0120…
   ```

   **This command cannot pass the new options yet.** Do not run it for this purpose before
   it can. It would use up the exception on a network without referenda.
5. Run the [checks](#check-the-result). Hand the citizen keys to distinct participants.
6. The operator and court accounts start without funds. Claim their fees from the faucet.

Rollback: up to the edge check the command restores the predecessor. See
[Resume a rollback](taira_release.md#resume-a-rollback). Once the edge check has
passed, the new network stays. The old ledger remains only as an archive.

### Changes that path C still needs

Described here, not made. Both need the owner first.

**Deployment options.** Three scripts carry the operator key as one of three fields, with
the FHE governor as an optional fourth. Each needs the two new values:

| File | Change |
| --- | --- |
| `scripts/deploy_taira.py` | `parser` and `approved_replacement`: accept `--citizen-referenda` and `--escrow-court-public-key` only with `--replace-network`, check the key as the operator key is checked, add both to the replacement record, and name both in the `--plan-only` text |
| `scripts/taira_deploy_host.py` | `initialize`: the field set also accepts both values, checked again on the host, and both go to `prepare_genesis`. The signed decision and the later comparison copy the whole record, so they follow |
| `scripts/taira_deploy_genesis.py` | `prepare_genesis` and `_generate`: pass the options to `iroha … taira seat-parliament`, and compare the `founding_recipe` and `escrow_court` of its report with the request before signing |
| `scripts/tests/deploy_taira_test.py`, `scripts/tests/taira_deploy_genesis_test.py` | the three-field records, and one refused combination for each new option |

A replacement that an older controller recorded has three fields and must stay readable.

**Owner exception.** Proposed addition to
[section 9.2](../../specs/account_id_commitment.md#92-owner-decision-and-taira), to be
written and dated by the owner:

> The replacement also founds citizen referenda with
> `runtime_sccp_solana_citizen_referenda_foundation_v1`, appoints ACCOUNT as the first member of
> the escrow court, and gives ballot stakes and slashed stakes fresh accounts without a
> key. The single use, the archive, the running original network and the separate
> go-ahead for the cutover are unchanged.

## Check the result

Without a signature:

- `/v1/accounts/capabilities` names the expected network on all origins, and
  `/v1/node/capabilities` reports data model 5.
- `/openapi.json` lists `/v1/gov/referenda`, `/v1/gov/parliament/attempts`,
  `/v1/gov/citizenship/release`, `/v1/gov/escrows`, `/v1/gov/escrows/{escrow_id}` and
  `/v1/gov/court/disputes`.
- `iroha taira doctor --parliament --public-root ORIGIN --json` passes.

With a registered account, reading only:

- `GET /v1/gov/capabilities` lists the six routes, and its `bond_escrow_account` is not a
  published account. The same request from an account that is not on the ledger answers
  403 `canonical_account_not_registered`. An older build answers `query_validation_failed`.
- `GET /v1/gov/referenda` answers a citizen with `creation.refusal: null`, and any other
  account with a refusal that is not `FEATURE_NOT_ACTIVE`.
- `GET /v1/gov/court/disputes` answers the court account, and refuses any other account
  with `court_permission_required`.
- The wallet's read-only live check passes against the origin.

**Owner OK, because it writes to the live ledger.** One small referendum from creation to
the released ballot bond, and one small escrow from dispute to ruling. The voter must be a
citizen, so use a genesis citizen or fund the bond another way.

## Risks

- **A validator without the ballot update fix.** One ballot update can stop the network.
  The builds that the hosts run today are not in this repository, so nobody knows whether
  they have the fault. Do not find out on them. See point 1 of
  [Settle first](#settle-first).
- **Published ballot escrow.** Anyone can take the stakes of all voters. See point 2.
- **Full ballot places.** A few citizens can fill all 64 for the length of a window. See
  [Ballot places](#ballot-places).
- **Referenda decide nothing by themselves.** A result is a public record and executes no
  instruction. Say so wherever results appear.
- **One judge.** A single court key decides every dispute on the network.
- **Genesis citizens.** The reset operator creates all sixteen keys and controls every
  vote until they are handed over.
- **SoraFS authority services.** This release compiles none for a network that has selected
  the SCCP accounting, which path C does. Such a network needs a later release for them.
  Referenda alone do not have this limit.
