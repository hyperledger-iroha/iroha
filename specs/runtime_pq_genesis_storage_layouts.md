# Storage evidence for a fresh genesis with the PQ beacon

The [37 recorded changes](runtime_pq_genesis_storage_layouts.tsv) apply to
the first release on an empty State. The [original local
capture](runtime_baseline_storage_layouts.tsv) from `f6b3044dd2` stays intact.
The [Core test](../crates/iroha_core/src/state/authority_registry/storage_layout.rs)
pins its SHA-256 and checks the same 460 ordered positions and declared codecs.
423 positions retain their exact structural digests. The changes cover 21
values and the keys of 16 SCCP tables. For each changed position, the test
compares both digests and the complete list of reachable changed Rust types
against the separate evidence file. A changed key must belong to a recorded
`world.sccp_*` table and have `SccpNetworkV1` as its only changed type.

| World position | Change in its recursive schema |
| --- | --- |
| `consensus_schedule` | A ready slot holds the epoch context. Its authorization now admits `BeaconEpochBindingV1::PqV1`. |
| `fee_sponsor_program_revisions` | `FeeSponsorRuleSelector` adds `PrivatePayment` and `BeneficiaryLimit`. Only the revision value changes. Retained revisions require a [separate governed storage definition](runtime_successor_storage_layouts.tsv). |
| `private_dataspaces` | The registration's initial epoch reaches the same beacon binding. |
| `private_settlement_receipts`, `private_settlement_staged_locks` | Prepare and Commit phase certificates carry a quorum signature tagged with the committee's signature suite. |
| `public_lane_stake_shares` | Bonded and pending unbonding principal carry lots keyed by the first liable height. |
| `public_lane_validators` | The status admits `AwaitingReadiness` with the cancelled target epoch. |
| `sumeragi_amx` | A foreign committee tracker stores current and prior epoch contexts. |
| `sumeragi_amx_participant` | The global tracker and retained decision contexts reach the beacon binding. Each escrow leg records the debit owner's reviewed retail fee assessment for the governed payment asset, including a zero fee, or an explicit absence for other assets. |
| `validator_committee_transitions` | The outcome reaches the beacon binding. The transition also stores `pq_readiness`, the signed target seat proofs. |
| `sccp_*` (16 keys, 6 values) | `SccpNetworkV1` admits `TonTestnetKusd`, the Taira KUSD route on TON testnet, `SolanaTestnet`, the Taira XOR route on Solana testnet, and `EthereumSepolia`, the Taira XOR route on the Ethereum testnet Sepolia. The other variants keep their tags. The deployment that a route revision stores admits the family `Solana`. |
| `triggers.data`, `contract_manifests` | Trigger filters and contract manifests reach `SccpNetworkV1`. |
| `governance_proposals` | The shared `ProposalKind` reaches `SccpNetworkV1` and adds `EconomicMandate` at tag 10. The SCCP proposals also reach the Solana deployment. The layout check reconstructs these changes from the installed graph and pins the intermediate digest that has only the KUSD network. Economic mandates belong to qualified anonymous attempts and cannot enter this ordinary proposal table. |
| `soracloud_inrou_replica_runtime` | An observation stores the process and configuration generations it reports. |
| `soracloud_service_deployments` | The service lease status no longer admits `Suspended`. |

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
