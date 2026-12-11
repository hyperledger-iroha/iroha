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

theorem block_fields (height time : UInt64) (peers : List P) (key : P → Nat) (digest verify) :
    let b := block height time peers key digest verify
    b.height = height.toNat ∧ b.nowMs = time.toNat ∧ b.committee = peers.map key ∧
      b.digest = digest (peers.map key) ∧ b.verify = verify := by
  have bounded : time.toNat < 2^64 := time.toNat_lt
  simp [block, millis, bounded]

/-- At every topology index, the verifier sees precisely that peer's public key. -/
theorem committee_at (height time : UInt64) (peers : List P) (key : P → Nat) (digest verify) (i : Nat) :
    (block height time peers key digest verify).committee[i]? = peers[i]?.map key := by
  simp [block]

variable {before : Except (Error S E) (Inputs P W)} {key : P → Nat} {digest : List Nat → Option Nat}
    {verify} {activate : Upgrade.Block → W → Except S W} {after : W → Except (Error S E) R}

/-- Block start can return a continuation result only after activation on the
original staged World. The suffix receives exactly the World's activation result. -/
theorem run_ok_iff {result} :
    run before key digest verify activate after = .ok result ↔
      ∃ input staged, before = .ok input ∧
        activate (block input.height input.createdMs input.peers key digest verify) input.world = .ok staged ∧
        after staged = .ok result := by
  cases hb : before with
  | error e => simp [run, bind, Except.bind]
  | ok input =>
    cases ha : activate (block input.height input.createdMs input.peers key digest verify) input.world with
    | error e => simp [run, ha, Except.mapError, bind, Except.bind]
    | ok staged => simp [run, ha, Except.mapError, bind, Except.bind]

/-- An activation error escapes through the storage constructor before any
remaining World transition or after-start continuation can supply its result. -/
theorem activation_refusal {input err} (prefixOk : before = .ok input)
    (failed : activate (block input.height input.createdMs input.peers key digest verify) input.world = .error err) :
    run before key digest verify activate after = .error (.storage err) := by
  simp [run, prefixOk, failed, Except.mapError, bind, Except.bind]

end ParliamentUpgrade.BlockStart
