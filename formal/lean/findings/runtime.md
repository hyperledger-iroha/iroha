# Runtime lifecycle findings

The theorems named here are statements about the models in `Iroha/Isi/Runtime/`. The Rust locations are the guards they correspond to.

## A registered obligation over a retired implementation stops block production

**Pending** on 2026-12-02 at `09fb4c9460`. The earlier investigation did not observe a contrary executor outcome. It needs governance to disable and then retire an implementation that an active one
may still invoke. Release additions do declare invocations (`runtime/catalog/service_addition.rs:168`),
so the precondition is possible, but no certified chain was driven to it. The existing retirement test
`governed_retirement_records_last_use_effective_floor_original_proof_and_permanent_exclusion` is the
place to extend.

`RegisterRuntimeObligationV1` checks restrictions only on the terminal interface and implementation (`CompletionCaptureV1::capture`, `crates/iroha_data_model/src/runtime/obligation.rs:291`). The captured closure may contain any other definition, including one with a permanent retirement receipt. At every block start `record_block` adds the closures of the live obligations to the needed set and returns an error if one of them has a receipt (`crates/iroha_core/src/runtime/retirement/producer.rs:296-307`, reached from `change_set::activate_due`, `crates/iroha_core/src/runtime/change_set.rs:843`). The error is a block-start refusal, so no block at all can be executed while the registration is live, which is up to 30 days.

Triggering state: implementation 21 answers wire 200, governance restricted it to Disabled and kept the binding, its floor has passed and it was finalized with the permissionless `RetireRuntimeDefinitionV1`. Implementation 11 answers the unrestricted wire 100 and declares that it may invoke interface 20 (wire 200). Any account without permissions registers an obligation whose terminal effect is wire 100. Theorems `retire_halt_counterexample` and `register_halt_counterexample` in `RetirementHalt.lean`.

The same closure walk serves the contract registration (`crates/iroha_core/src/runtime/obligations/registry.rs:434`) and the native custody captures, so each of those can introduce the same definition after its retirement. Proposed fix: refuse a new capture whose closure contains a definition that carries a retirement receipt (or is Disabled), in the shared capture helper, so that registration and funding fail instead of the next block. Test a registration after a finalized, still bound implementation.

## Overlapping containments leave a restriction without a lease

Incident 1 closes admission of definition 5 until 150. Incident 2 makes it completion-only until 400 and records the closed admission of incident 1 as the previous restriction. Lease 1 ends first and restores nothing because it no longer holds the definition. Lease 2 then restores the closed admission of lease 1. Both leases have expired, no containment is active, governance never restricted the definition, and it stays closed. Theorem `contain_overlap_counterexample` in `ContainmentOverlap.lean`, over a history of two containments and two expiries. Locations: `crates/iroha_core/src/runtime/containment.rs:320` (previous taken from the selection) and `:513-550` (`expire_due`).

Proposed fix: when a containment expires or is taken over, rewrite the `previous` of every later active record whose `previous` is the restriction this record imposed to this record's own `previous`.

## A disabled consensus key returns

`DisableConsensusKey` disables one record, but liveness is decided per public key over all indexed records (`crates/iroha_core/src/state.rs:16427`, `crates/iroha_core/src/block.rs:4530`).

* `RegisterConsensusKey` and `RotateConsensusKey` check only that the new identifier is unused (`crates/iroha_core/src/smartcontracts/isi/world.rs:11636`, `:11767`). Registering the disabled public key under another name, with its on-chain proof of possession, makes it live again. Theorem `register_returns_counterexample` in `ConsensusKeyReturn.lean`. The three lifecycle instructions do keep the disabled *record* disabled forever (`manager_disabled_forever`).
* `RegisterCommitteePeerWithPop` overwrites a disabled record after `Unregister<Peer>`: the collision check at `world.rs:14708` accepts an existing row with the same public key whatever its status, and `upsert_consensus_key` replaces it. The caller needs only CanManagePeers, so a peer manager without CanManageConsensusKeys undoes a disable and erases the lifecycle history. Theorem `committee_returns_counterexample`. The validator-role registration shares `prepare_peer_identity_with_pop`.

Proposed fix: refuse a public key that has any Disabled record in register, rotate and peer registration, or require CanManageConsensusKeys plus an explicit re-enable instruction.

## Rotation does not bound the old key from above

`enforce_rotation_overlap` (`world.rs:11748`) sets the retirement height only when the old key has no expiry. A later expiry is kept, and `ConsensusKeyRecord::is_live_at` ignores the Retiring status. With overlap 1, a key expiring at 1,000,000 and a replacement active at 15 are both live at height 1000 without any grace. Theorem `rotate_overlap_counterexample` in `ConsensusKeyReturn.lean`; `rotate_old_dies` is the strongest bound that holds. In addition `block.rs` adds the overlap a second time as grace, so the window is `2 * overlap` there.

Proposed fix: set the old expiry to the minimum of its expiry and `activation + overlap`, and apply the window once.

## An executor upgrade replaces parameters that only SetParameter may change

`apply_executor_data_model` drops and protects the names of `is_consensus_owned_custom_parameter` (`crates/iroha_core/src/state.rs:38742`). The list omits `consensus_handshake_meta`, which SetParameter treats as immutable after genesis and which carries the root scope every instruction reads, and the runtime policies `runtime_upgrade_policy_v1`, `runtime_provenance_policy_v1`, `runtime_emergency_panel_v1`, `runtime_checkpoint_policy_v1` and `governance_clock_v1`. A migration whose data model declares one of them writes it without validation, replacing a committed value the old data model did not declare (`prepare_parameters_from_executor`, `state.rs:24698`). Requires CanUpgradeExecutor. Theorem `upgrade_parameter_counterexample` in `UpgradeFacts.lean`; `upgrade_keeps_owned` proves the protection of the listed names.

Proposed fix: add these identities to the list and keep one shared definition with the SetParameter rules.

## Any account can block every executor upgrade

`Executor::migrate` refuses while any registered obligation is live (`crates/iroha_core/src/executor.rs:9701`). Registration is permissionless and renewable, so one account with a never performed terminal effect keeps `Upgrade` refused indefinitely. Theorem `upgrade_blocked_counterexample` in `UpgradeFacts.lean`. Proposed fix: count only obligations whose owner is a contract or custody the new executor must serve, or let a governed upgrade lapse account registrations after a notice.

## MaxBlockBytes is not checked against the signed availability layout

`validate_parameter_change` (`crates/iroha_core/src/sumeragi/schedule.rs:141`) checks the 16 MiB transport limit only. When the signed epoch layout's `max_payload_size_bytes` is below 16 MiB, a larger `MaxBlockBytes` is accepted although `validate_height_parts` rejects every height configuration with it (`crates/iroha_sumeragi/src/pacemaker.rs:207`). With the default layout the two bounds coincide. Theorem `setSumeragi_layout_counterexample` in `ParameterNative.lean`. Proposed fix: compare the candidate against the current epoch's layout.
