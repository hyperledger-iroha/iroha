# Enable AXT spending on public Taira

Updated 2026-12-31. **Every step marked "Owner OK" touches a validator or the live ledger and
needs the owner's explicit approval at that moment.** An approval of this document, or of an
earlier step, does not count. [Deploy Taira](taira_release.md) describes the deployment command.

This covers the network `2536F596…` and keeps its ledger. The rules of each service are in
[live runtime upgrades](../../specs/live_runtime_upgrades.md#51-complete-state-selected-by-history)
and [AMX](../../specs/amx.md#remote-spend-availability).

## Where the network stands

One signed operator read on 2026-12-31 returned the selection
`e29912b914a80f6ae1f9bd12824e1ddf63398198c6956621b3ca9ca1a12f45bf` on release `c1fa3a7faf`.
Three change sets were active:

| Module | Active from height |
| --- | --- |
| `iroha.governance.parliament.anonymous.v1` | 2,291 |
| `iroha.account.signing_key.v1` | 3,720 |
| `iroha.governance.referenda.keyless.v1` | 19,000 |

State still uses the LtHash commitment. Runtime lifecycle, native AMX capture, AXT source receipts
and paired AXT spending are not selected. The committed policy asks for one block and 30 minutes
of notice, and each change has a support window of 3,600 blocks. **Read the selection again before
drafting.** Any other governed change moves it and makes a retained draft invalid.

The Core test `public_taira_enables_every_axt_service_through_its_own_parliament` replays these
three activations at their real heights, requires the same selection, and then applies the six
changes below in order.

## The six changes

Each one needs its own draft, Parliament approval and support from all four validators. Wait until
one is active before drafting the next.

| # | `--addition` | Effect |
| --- | --- | --- |
| 1 | `iroha.keyed-state.radix-blake3.v1` | selects the kernel that names every State storage owner |
| 2 | `iroha.keyed-state.radix-blake3.v1` | installs those owners and selects the keyed commitment |
| 3 | `iroha.runtime.lifecycle.v1` | registered obligations and storage migration |
| 4 | `iroha.runtime.native_amx_capture.v1` | keeps the original rules of each open AMX transaction |
| 5 | `iroha.runtime.axt.source_receipts.v1` | records a receipt for every successful source transfer |
| 6 | `iroha.ivm.axt_pair.v1` | two spends in one signed contract call |

Change 5 cannot create receipts for older transactions. Only transfers from its activation height
onward can be redeemed.

## Before the first change

1. **The new release must be installed first.** It changes how expired AXT budgets are removed, and
   that rule is part of the definition of `iroha.runtime.axt.source_receipts.v1`. Once a network
   selects the service, its definition can no longer change.
2. **Owner OK.** Install the release on all four validators with
   `make deploy-taira TAIRA_PRESERVE_LEDGER=1`. Check that all four report it.
3. **Owner OK.** Rehearse changes 1 and 2 on a copy of each validator's stopped store, with that
   validator's own configuration:

   ```sh
   iroha3d --config COPY/config.toml --check-replay --rehearse-taira-keyed-state
   ```

   Require `"route": "parliament"`, both steps `activated`, `second_capture_matches`, and the same
   `keyed_state_root` from all four. The peak in `execution_pool` must leave room below
   `pipeline.ivm_execution_max_bytes`. See
   [the cutover block](../../specs/runtime/taira_keyed_state_v1.md#the-cutover-block).

Change 2 carries the main risk. Every validator captures the complete State twice in one block. A
validator without enough memory withholds its vote, and two such validators stop the network until
they get more.

## For each change

1. Draft it. `HEIGHT` must leave room for the vote, the notice and four attestations. The approvals
   of 28 and 29 December took 1.9 and 3.3 hours. An idle network creates no blocks, so it needs
   transactions to reach `HEIGHT`:

   ```sh
   iroha --config CLIENT.toml ops runtime upgrade draft \
     --addition MODULE --effective-height HEIGHT --qualification HEX > change_set.json
   ```

2. Compare the drafts of all four validators. They must be identical.
3. **Owner OK.** Run the Parliament attempt with
   `iroha gov anonymous-parliament runtime-upgrade`. Seated citizens vote for themselves.
4. **Owner OK, on each validator.** Attest with `iroha … ops runtime upgrade attest --id ID`.
5. Read `iroha … ops runtime upgrade list` until the change is `Activated`. A change that lapses
   alters nothing. Draft it again.

Before changes 4 and 5, let open AMX transactions finish. An open one makes the change lapse.

Before its height a change can be withdrawn with `ops runtime upgrade cancel --id ID`, which needs
its own approval. Afterwards only another governed change can restrict it. A validator whose release
lacks a selected definition stops at the activation block, so never return one to an older release.

## Prove that it works

A selected service is not yet a working one. After change 6, **Owner OK, because it writes to the
live ledger**: issue and redeem one small spend, then one paired spend, as described in
[issuing spends](../../specs/amx.md#issuing-spends). Require that:

- all four validators report the same State root at the redemption height;
- the recipient's balance grew by the exact amount;
- redeeming the same spend again is refused.

Spending across independent roots stays refused. A source payment locks nothing, so two roots could
count it twice.
