import ParliamentUpgrade.BlockStartSource

/-! Inputs and observable control flow at the native State block-start boundary. -/
-- Rust: crates/iroha_core/src/state.rs::fn apply_block_start_world_transitions<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages_with_carrier<
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn creation_time(

namespace ParliamentUpgrade.BlockStart

/-- The wide Duration conversion saturates above the u64 ceiling. A header
created from its stored u64 milliseconds always takes the exact branch. -/
theorem millis_eq_min (ms : Nat) : millis ms = min ms (2^64 - 1) := by
  unfold millis
  split <;> omega

theorem block_fields (height time : UInt64) (peers : List P) (key : P → Nat) (verify) :
    let b := block height time peers key verify
    b.height = height.toNat ∧ b.nowMs = time.toNat ∧ b.committee = peers.map key ∧
      b.verify = verify := by
  have bounded : time.toNat < 2^64 := time.toNat_lt
  simp [block, millis, bounded]

/-- At every Ready-slot index, the verifier sees precisely that peer's public key. -/
theorem committee_at (height time : UInt64) (peers : List P) (key : P → Nat) (verify) (i : Nat) :
    (block height time peers key verify).committee[i]? = peers[i]?.map key := by
  simp [block]

/-- A row that can pass the production readiness guard cannot use the idle branch.
The roster lookup uses the same height as activation, including after rotation. -/
theorem ready_uses_committee (input : Inputs P W E) {r verify committee id nowMs}
    (row : r ∈ input.rows)
    (ready : ActivationRust.ready verify committee id input.height.toNat nowMs r = true) :
    activationPeers input = input.committeeAt input.height := by
  have needed : needsCommittee input.rows input.height = true := by
    simp only [needsCommittee, List.any_eq_true]
    refine ⟨r, row, ?_⟩
    simp only [ActivationRust.ready, Bool.and_eq_true] at ready
    simp only [Bool.and_eq_true]
    exact ready.1.1
  simp [activationPeers, needed]

variable {before : Except (Error S E) (Inputs P W E)} {key : P → Nat}
    {verify} {activate : Upgrade.Block → W → Except S W} {after : W → Except (Error S E) R}

/-- Block start can return a continuation result only after activation on the
original staged World. The suffix receives exactly the World's activation result. -/
theorem run_ok_iff {result} :
    run before key verify activate after = .ok result ↔
      ∃ input peers staged, before = .ok input ∧ activationPeers input = .ok peers ∧
        activate (block input.height input.createdMs peers key verify) input.world = .ok staged ∧
        after staged = .ok result := by
  cases hb : before with
  | error e => simp [run, bind, Except.bind]
  | ok input =>
    cases hp : activationPeers input with
    | error e => simp [run, hp, Except.mapError, bind, Except.bind]
    | ok peers =>
      cases ha : activate (block input.height input.createdMs peers key verify) input.world with
      | error e => simp [run, hp, ha, Except.mapError, bind, Except.bind]
      | ok staged => simp [run, hp, ha, Except.mapError, bind, Except.bind]

/-- Neither activation nor a continuation can turn a required lookup failure
into a completed block. The observed policy or deferral error is preserved. -/
theorem committee_refusal {input err} (prefixOk : before = .ok input)
    (needed : needsCommittee input.rows input.height = true)
    (failed : input.committeeAt input.height = .error err) :
    run before key verify activate after = .error (.other err) := by
  simp [run, prefixOk, activationPeers, needed, failed, Except.mapError, bind, Except.bind]

/-- An activation error escapes through the storage constructor before any
remaining World transition or after-start continuation can supply its result. -/
theorem activation_refusal {input peers err} (prefixOk : before = .ok input)
    (resolved : activationPeers input = .ok peers)
    (failed : activate (block input.height input.createdMs peers key verify) input.world = .error err) :
    run before key verify activate after = .error (.storage err) := by
  simp [run, prefixOk, resolved, failed, Except.mapError, bind, Except.bind]

end ParliamentUpgrade.BlockStart
