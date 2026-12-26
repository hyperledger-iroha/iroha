# Sumeragi NPoS committee selection

The epoch boundary in [`epoch_election.rs`](../crates/iroha_core/src/sumeragi/epoch_election.rs)
and the governed upgrade rehearsal use the election rule selected at the
authenticated eligibility cut. Each elected validator has one Sumeragi vote.

## Selection and activation

The baseline ranks eligible candidates by ascending `validator_seat_rank`,
breaking ties by canonical peer ID. The rank binds the network, selection
epoch, target epoch, election seed and peer. Stake gates eligibility. The
selector retains only the best candidates up to the signed ceiling, takes
the largest valid committee from that prefix and orders it by peer ID.
Increasing the ceiling from four to seven leaves this rule in force.

The [`iroha.npos.election.v1` addition](../crates/iroha_core/src/runtime/catalog/additions.rs)
rebinds `iroha.staking.register_public_lane_candidate` to the implementation
that selects [sequential Phragmén](../crates/iroha_core/src/sumeragi/epoch_election/phragmen.rs).
The candidate encoding and custody requirements stay unchanged. An existing
root activates the addition through a governed change set. A fresh root can
select it in signed genesis with `runtime_npos_election_foundation_v1`.
The authenticated selection determines which rule runs even when there are
no nominations. A later activation cannot rerank an existing preparation or
change a certified roster.

## Algorithm review on 26 December 2026

The design goal is to represent distinct sources of backing while respecting
every signed, validator-specific XOR deposit. The
[Polkadot election overview](https://developers.polkadot.com/wiki/learn/learn-phragmen/)
and [SDK algorithms](https://paritytech.github.io/polkadot-sdk/master/sp_npos_elections/index.html)
describe the tradeoffs for pooled approval ballots.

| Rule | Benefit | Fit for this ledger |
| --- | --- | --- |
| Top total backing | Simple to replay and maximizes the lowest raw total among the selected seats | Ignores correlated support from a shared nominator |
| Sequential Phragmén | Shares the cost of each elected seat across approving voters, with a single pass over approvals per round | Chosen for bounded execution and replay over fixed deposits |
| Maximin support (MMS) | Prioritizes the least supported winner after reassigning voter budgets | Requires repeated support optimization. With fixed deposits there is no free reassignment |
| PhragMMS | Combines proportional justified representation and a constant-factor maximin approximation for the paper's approval model | Prefer this if the protocol later authorizes pooled, reallocatable nominations and requires a minimum-support guarantee |

[Cevallos and Stewart](https://arxiv.org/abs/2004.12990) give the security and
verification guarantees for their model. Standard sequential Phragmén has
proportional justified representation under its usual assumptions and lacks
the constant-factor maximin guarantee. Neither theorem establishes a guarantee
about beneficial owners or slashable principal under the following mapping.
The [Polkadot election study by Boehmer et al.](https://wrap.warwick.ac.uk/id/eprint/183802/7/WRAP-Approval-based-committee-voting-in-pratice-polkadot-blockchain-24.pdf)
examines overrepresentation and committee size using actual approval data.
For Taira, the useful follow-up is to replay candidate graphs at both sizes
and measure how often related operators exceed one of four or two of seven
seats, including with deliberately split nominations.

## Common eligibility and weighted ballots

Use the authenticated eligibility cut for E, which precedes the boundary
transactions. For the installed BLS beacon this is the B−1 prestate. For
PqV1 the B−2 cut precedes the opening. Reconcile reserves,
registered validator and staker identities, signed delegation terms, escrow,
keys, proof of possession, tenure and any one-election deferrals. Apply the
existing suite and self-bond filters first. Only the primary lane participates.
Let K be the largest valid `3f+1` up to the eligible count and signed ceiling.
There is no preparation below four. The target starts in E+2.

Only the weighted election constructs approval ballots.

* A validator's own bond is a separate ballot approving itself alone.
* For each third-party position sum its bonded lots effective by the first
  target height. Ignore a position below the frozen nomination floor.
  Pending withdrawals, even if still slashable, and later lots give no weight.
* Group the remaining positions by canonical staker account. For every distinct
  positive amount a in ascending order, the interval from the preceding amount
  (initially zero) through a is a ballot of that width. It approves each
  candidate with a position of at least a. Thus 10 XOR on A and 6 on B
  produces 6 approving A and B and 4 approving only A.

Each candidate's initial support equals its actual eligible backing. The
voting weight represented by one nominator across its approvals is its
**largest** eligible position. Its escrow liability remains the **sum** of
the positions. Splitting deposits across accounts can avoid the shared load.
The election measures account overlap, and cannot establish common ownership.
A validator can also make separate third-party nominations. An operator
concentration analysis must account for these choices before live adoption.
No reward, commission, withdrawal or slash is reassigned by the election.

## Deterministic Phragmén election

Measure weight in integer XOR minor units (10⁻⁹ XOR). Start every ballot load
L at zero. For each of K rounds choose the remaining candidate with minimum

```text
score(c) = ceil((2^1152 + sum(weight(b) * L(b))) / sum(weight(b)))
```

Both sums range over ballots approving c. Break equal integer scores by the
existing network, epoch, seed and peer bound `validator_seat_rank`, then by
canonical peer ID. Set the load of each approving ballot to the winning score.
Publish the final seats sorted by peer ID with their original possession proofs.

The ceiling division is part of the protocol. It can turn extremely close
later-round scores into ties. Each 511-bit positive mantissa scaled by at most
10⁹ fits in 576 bits. Reconciled support is bounded by the validator's total.
A positive denominator bounds each round's increase in peak load by 2^1152.
For K ≤ 31 the numerator fits in 2,048 bits. No floating point is used.

For C candidates and M nominations, sorting and lookup cost
O((C + M) log(C + M)). Sorted amounts give a prefix sum of weighted loads
per owner. Each round costs O(C + M) at fixed precision. The execution pool
funds O(C + M) scratch space. A refusal follows the existing boundary retry
path. It cannot select a smaller committee.

## Eight-candidate transition

The [in-process test](../crates/iroha_core/src/sumeragi/epoch_election/tests/nominations.rs)
feeds reconciled custody, two signed BLS pulses and seven attempt-bound seat
proofs through the native boundary computation. It checks the incumbent quorum
of three, the precise frozen seven and activation with a quorum of five.
Another test compares the compact solver against explicit unit ballots.

The [real-peer test](../integration_tests/tests/sumeragi_npos_committee_transition.rs)
uses four founders with 3,000 XOR each and four late observers. Two accounts
sign three additional 100 XOR bonds. The second nominator is D's operator,
whose own self-bond is an independent ballot.

| Newcomer | Self XOR | Nominator | Support before the draw | Result |
| --- | ---: | --- | ---: | --- |
| A | 2,000 | Alice | 2,100 | Elected |
| B | 1,510 | Alice | 1,610 | Excluded |
| C | 1,500 | D | 1,600 | Elected |
| D | 1,550 | None | 1,550 | Elected |

The founders win first. A then loads Alice's shared ballot. B's cost becomes
(1 + 100/2100)/1610, above both 1/1600 and 1/1550. Ranking only self-bonds
would drop C. Ranking totals would drop D. The fixture checks the precise
roster at height 64, seven readiness proofs, the four-seat authority through
height 128 with exactly three signers and the paid successor at 129 with
exactly five signers from the elected seven. The eighth candidate has no vote.

The disposable fixture exercises the weighted election from genesis.
An in-place rollout also requires replay against the deployed selection
history. The [selection regression](../crates/iroha_core/src/sumeragi/epoch_election/tests/nominations.rs)
checks the same eight candidates and seed on both sides of activation.
Only the weighted selection lets a large nomination change the seventh seat.
