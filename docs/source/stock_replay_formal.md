# Stock replay formal review

The governed release adds distinct `CommitStockCheckpointV1` and
`SettleStockSessionV1` instructions. This preserves the two-field certificate
in `CommitGameCheckpointV1` and the installed charge for `SettleGameSessionV1`.
The [play model](../../formal/lean/Iroha/Isi/Game/Play.lean) distinguishes the
wire identity from the root's selection. A new build and catalog check
must include both Stock registrations and both installed instructions.

## Earlier review scope

The earlier focused Lean check covered 14 game instructions and 82 catalog
obligations. It used Lean 4.30.0 at commit
`d024af099ca4bf2c86f649261ebf59565dc8c622`. It covered 51 Rust source
items, including the paid Stock entry guards. The full repository catalog
was outside this check. These numbers predate the separate Stock instructions
and do not qualify the governed release.

The dispute rules changed again after that check. A later joint certificate is
now accepted in both forced phases, clears unresolved controls and may replace a
pending frontier. Repeated commitments and reveals are refused. The Lean
definitions and proofs were edited to match, but they have not been compiled.
The pinned Rust digests were left unchanged, so the catalog check reports drift
until a build with Lean 4.30.0 passes and a reviewer runs `--refresh`.

Settlement changed after that as well. The ledger now keeps the race state that it
computed for each accepted certificate and batch, and `settle_stock_v1` reads that
state. The model still treats the relation as the abstract `verifyStockReplay` over
the complete session. It does not contain `simulation_state`, so it does not prove
that the stored state equals a full replay. The Rust tests check that equality, and
every restart and wallet read recomputes it. The model also still lets a Stock race
settle from the two forced phases. The Rust code requires `AwaitingProof`, which is
stricter.

The following 22 [previously pinned Rust items](../../formal/lean/anchors.json)
changed during the Stock implementation. Each instruction name stands for its
`impl Execute for` item.

| Source | Instruction implementations | Functions |
| --- | --- | --- |
| [game.rs](../../crates/iroha_core/src/smartcontracts/isi/game.rs) | `OpenGameSessionV1`, `JoinGameSessionV1`, `StartGameSessionV1`, `CommitGameCheckpointV1`, `ChallengeGameSessionV1`, `CommitGameInputsV1`, `RevealGameInputsV1`, `AdvanceGameDeadlineV1`, `SettleGameSessionV1`, `ExpireGameSessionV1`, `ClaimGamePayoutV1` | `validate_checkpoint`, `validate_frontier`, `validate_invitation`, `validate_statement`, `verify_joint`, `winner_amounts` |
| [game_items.rs](../../crates/iroha_core/src/smartcontracts/isi/game_items.rs) | `StakeGameItemV1` | `prepare_item_reservation`, `validate_item_admission`, `prepare_item_payouts` |
| [game_resources.rs](../../crates/iroha_core/src/smartcontracts/isi/game_resources.rs) | | `prepare_admission` |

## Model obligations

* [Types](../../formal/lean/Iroha/Isi/Game/Types.lean) and
  [State](../../formal/lean/Iroha/Isi/Game/State.lean) select the signature
  suite by profile. The model requires Stock signatures to have 3,309 bytes
  and a matching ML-DSA-65 gameplay key. It separates spending authority from
  gameplay authority, checks invitations and excludes equipment and NFT wagers.
* [Open](../../formal/lean/Iroha/Isi/Game/OpenSession.lean) and
  [Join](../../formal/lean/Iroha/Isi/Game/Join.lean) check the original fee
  asset for each paid Stock entry. The two additional Rust anchors are
  `check_stock_asset` and `check_stock_admission`. For every successful paid
  Stock entry, `openSession_stock` and `joinSession_stock` prove that the
  selected root asset matches and the payout rule is equal winners or refund.
  The join theorem also establishes the existing liability and prospective
  roster check. Concrete examples admit two funded players with the standalone
  proof flag off and reject missing and different root assets.
* The reachability proof permits a different entry asset at every step.
  `settle_entry_asset`, `expire_entry_asset` and `claim_entry_asset` prove
  that changing only that field leaves each modeled instruction's entire
  result unchanged, including any rejection. These equalities hold with
  the same ledger, transfer controls and asset kernel. Transaction fees
  and network admission are outside those equalities.
* [Play](../../formal/lean/Iroha/Isi/Game/Play.lean) requires every original
  participant to approve the checkpoint. `commitGameCheckpoint_authority`
  excludes Stock. `commitStockCheckpoint_selected` requires the Stock profile,
  a selected release, a bounded nonempty replay, an accepted prefix and a tick
  beyond any outstanding frontier. The [witnesses](../../formal/lean/Iroha/Isi/Witness/GamePlay.lean)
  exercise a six-tick prefix relayed by a nonparticipant, rejection while
  dormant and completion through an admission restriction. A 64-byte signature
  or ineligible relayer fails even when the abstract verifier returns true.
* [Settle](../../formal/lean/Iroha/Isi/Game/Settle.lean) proves in
  `settle_stock` that the relay account satisfies the Stock account predicate,
  no frontier remains and the replay predicate accepts the full selected session.
  [Reachability](../../formal/lean/Iroha/Isi/Game/Reachable.lean) and
  [closed-session](../../formal/lean/Iroha/Isi/Game/Closed.lean) proofs cover
  accounting and immutability under the model's asset-kernel assumptions.

## Limits and reproduction

The [wire commitments](../../crates/iroha_data_model/src/game/stock.rs),
account binding, signatures, [race execution](../../crates/iroha_core_privacy/src/execution_proofs/stock.rs)
and the [shared custody and award functions](../../crates/iroha_data_model/src/game.rs)
are linked to Lean by reviewed Rust source digests. Lean treats the cryptographic
checks and Stock execution relation as abstract functions. The model does not
establish the correctness of the Rust implementation, the simulated physics,
terminal-tick selection, snapshot recovery, network finality or post-quantum
security of a deployed chain.

From `formal/lean`, run the following with the [pinned toolchain](../../formal/lean/lean-toolchain).

```sh
lake build Iroha.Isi.Game.JoinGap Iroha.Isi.Witness.GamePlay
```

The focused report used [Report.lean](../../formal/lean/tools/Report.lean) with
its top-level `import Iroha` replaced in a temporary copy by imports of the two
targets above. Only game entries in the [report](../../formal/lean/report.json)
and their anchors were regenerated. The [catalog checker](../../scripts/formal/isi_catalog.py)
checked coverage, allowed axioms, success witnesses and noncircular
characterizations for the game registrations. For a full catalog check run
`python3.12 scripts/formal/isi_catalog.py --check` from the repository root.
