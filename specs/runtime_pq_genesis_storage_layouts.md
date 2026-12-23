# Storage evidence for a fresh genesis with the PQ beacon and the KUSD route

The [32 recorded changes](runtime_pq_genesis_storage_layouts.tsv) apply to
the first release on an empty State. The [original local
capture](runtime_baseline_storage_layouts.tsv) from `f6b3044dd2` stays intact.
The [Core test](../crates/iroha_core/src/state/authority_registry/storage_layout.rs)
pins its SHA-256 and checks the same 460 ordered positions and declared codecs.
428 of the 460 positions retain their exact structural digests. A key may
change only through `SccpNetworkV1`. For each changed position, the test
compares both digests and the complete list of reachable changed Rust types
against the separate evidence file.

| World value | Change in its recursive schema |
| --- | --- |
| `consensus_schedule` | A ready slot holds the epoch context. Its authorization now admits `BeaconEpochBindingV1::PqV1`. |
| `private_dataspaces` | The registration's initial epoch reaches the same beacon binding. |
| `public_lane_stake_shares` | Bonded and pending unbonding principal carry lots keyed by the first liable height. |
| `public_lane_validators` | The status admits `AwaitingReadiness` with the cancelled target epoch. |
| `sumeragi_amx` | A foreign committee tracker stores current and prior epoch contexts. |
| `sumeragi_amx_participant` | The global tracker and retained decision contexts reach the beacon binding. |
| `validator_committee_transitions` | The outcome reaches the beacon binding. The transition also stores `pq_readiness`, the signed target seat proofs. |

The other 25 positions, 16 keys and nine values, change only because they reach
`SccpNetworkV1`, which admits `TonTestnetKusd`:

- `triggers.data`, `contract_manifests` and `governance_proposals` reach it
  through event filters and proposals.
- The rest are `sccp_*` tables.

The new network has its own tag, 70, after every earlier one. Existing keys and
values therefore keep their bytes, and existing keys keep their order. A binary
without the network cannot decode a KUSD record.

The installed `game_sessions` layout retains the original two-field
`SignedGameCheckpointV1`. The [Stock release addition](runtime_upgrades.md#release-additions)
uses its own instruction and successor table. A fresh genesis has no exception
for the replay field.

`print_baseline_storage_layouts` prints the ordered capture and
`print_baseline_storage_layout_types` shows the reachable types. These ignored tests print evidence with `--ignored --nocapture`.
The ordinary `baseline_storage_layouts_stay_frozen` test checks the exact
differences, including changes below an already reviewed type.

The evidence is local to the release tests. It grants no upgrade authority,
does not change definition IDs or commitments, and cannot establish whether
an earlier snapshot decodes safely. A network retaining State must preserve
the original codecs or adopt a governed successor and migration under the
[runtime upgrade rules](runtime_upgrades.md).
