import Iroha.Isi.Governance.Closed

/-!
# Generic bridge proofs and receipts, and the ministry agenda

Both bridge payload kinds (ICS and transparent ZK) have no on-chain verifier:
`reject_unverifiable_bridge_payload` refuses every proof after the admission checks, and
`derive_bridge_receipt_projection` refuses every receipt. Nothing behind those gates is reachable.
-/

namespace Iroha.Isi.Governance.Bridge

/-- A recorded bridge proof as the receipt lookup reads it. -/
structure Record where
  /-- `status == Verified`, the row is stored under its own identifier, and carries a bridge
  record whose commitment and backend label match. -/
  verified : Bool

structure State where
  height : Nat
  maxRange : Nat
  pastWindow : Nat
  futureWindow : Nat
  maxBytes : Nat
  /-- Keyed by the content-derived `(backend, hash)` identifier. -/
  proofs : Nat → Option Record
  /-- `current_lane_id`, and whether Nexus maps it to an active data space. -/
  lane : Option Nat
  activeLane : Nat → Bool

structure Proof where
  id : Nat
  start : Nat
  stop : Nat
  /-- The payload binding is not all zeros. -/
  bound : Bool
  /-- Encoded length, `none` when encoding fails. -/
  size : Option Nat

namespace SubmitBridgeProof

/-- `validate_bridge_proof_height_window`; both payload kinds use it. -/
def windowOk (s : State) (p : Proof) : Bool :=
  (s.pastWindow == 0 || decide (s.height - s.pastWindow ≤ p.stop)) &&
  (s.futureWindow == 0 || decide (p.stop ≤ min (s.height + s.futureWindow) u64Max))

def checks (p : Proof) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [(decide (p.start ≤ p.stop), .malformed), (p.bound, .malformed),
   (s.maxRange == 0 || decide (min (p.stop - p.start + 1) u64Max ≤ s.maxRange), .malformed),
   (windowOk s p, .policy), (p.size.isSome, .malformed),
   (p.size.all (fun n => decide (n ≤ u32Max)), .malformed),
   (s.maxBytes == 0 || p.size.all (fun n => decide (n ≤ s.maxBytes)), .malformed),
   ((s.proofs p.id).isNone, .alreadyExists)]

def exec (p : Proof) : Prog State Unit := closedAfter (checks p)

theorem refused (p : Proof) (w : World State) :
    (exec p).run w = .error ((verdict (checks p w)).getD .closed) := closedAfter_refuses _ _

theorem within (p : Proof) : (exec p).Within Effects.none := closedAfter_within _

/-- No unverified payload is ever recorded as a verified bridge proof. -/
theorem never (p : Proof) (w w' : World State) : (exec p).run w ≠ .ok ((), w') := by
  rw [refused]; simp

isi "iroha.instruction.v1::bridge::SubmitBridgeProof" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for bridge::SubmitBridgeProof", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn encode_and_validate_bridge_proof(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn reject_unverifiable_bridge_payload(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_bridge_proof_height_window("]
  model := exec
  refusal := [refused]
  effects := [within]
  invariant := [never]

end SubmitBridgeProof

namespace RecordBridgeReceipt

def checks (lane hash : Nat) (w : World State) : List (Bool × Err) :=
  let s := w.fam
  [(s.lane.isSome, .policy), (s.lane.all s.activeLane, .policy), (s.lane == some lane, .policy),
   ((s.proofs hash).any Record.verified, .notFound)]

def exec (lane hash : Nat) : Prog State Unit := closedAfter (checks lane hash)

theorem refused (lane hash : Nat) (w : World State) :
    (exec lane hash).run w = .error ((verdict (checks lane hash w)).getD .closed) :=
  closedAfter_refuses _ _

theorem within (lane hash : Nat) : (exec lane hash).Within Effects.none := closedAfter_within _

/-- No receipt is ever emitted from a proof without an authenticated projection. -/
theorem never (lane hash : Nat) (w w' : World State) : (exec lane hash).run w ≠ .ok ((), w') := by
  rw [refused]; simp

isi "iroha.instruction.v1::bridge::RecordBridgeReceipt" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for bridge::RecordBridgeReceipt", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn consume_bridge_receipt_proof(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn derive_bridge_receipt_projection(", "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_bridge_receipt_lane_matches_transaction("]
  model := exec
  refusal := [refused]
  effects := [within]
  invariant := [never]

end RecordBridgeReceipt
end Iroha.Isi.Governance.Bridge

/-! ## Ministry agenda -/

namespace Iroha.Isi.Governance.Ministry

/-- `AgendaProposalRecordV1`. -/
structure Row where
  content : Nat
  authority : AccountId
  txHash : Nat
  height : Nat
  deriving DecidableEq

structure State where
  height : Nat
  /-- `current_tx_hash`. -/
  txHash : Option Nat
  agenda : Nat → Option Row

namespace SubmitAgendaProposal

/-- `valid` is `AgendaProposalV1::validate`, a pure check of the submitted proposal. -/
def checks (id : Nat) (valid : Bool) (w : World State) : List (Bool × Err) :=
  [(valid, .malformed), ((w.fam.agenda id).isNone, .alreadyExists), (w.fam.txHash.isSome, .policy)]

def after (a : AccountId) (id content : Nat) (s : State) : State :=
  let r : Row := ⟨content, a, s.txHash.getD 0, s.height⟩
  { s with agenda := put s.agenda id (some r) }

def exec (a : AccountId) (id content : Nat) (valid : Bool) : Prog State Unit :=
  writes (checks id valid) (fun w => after a id content w.fam)

theorem ok_iff (a : AccountId) (id content : Nat) (valid : Bool) (w w' : World State) :
    (exec a id content valid).run w = .ok ((), w') ↔
      (∀ g ∈ checks id valid w, g.1 = true) ∧ w' = { w with fam := after a id content w.fam } :=
  writes_ok ..

theorem within (a : AccountId) (id content : Nat) (valid : Bool) :
    (exec a id content valid).Within Effects.tables := writes_within _ _

/-- Anybody may put a valid proposal on the agenda: no permission or bond is consulted. -/
theorem submit_permissionless (a : AccountId) (id content tx : Nat) (w : World State)
    (hn : w.fam.agenda id = none) (ht : w.fam.txHash = some tx) :
    (exec a id content true).run w = .ok ((), { w with fam := after a id content w.fam }) := by
  refine (ok_iff ..).2 ⟨fun g hg => ?_, rfl⟩
  simp only [checks, List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl | rfl <;> simp [hn, ht]

/-- A record is written once, names its signer, and no other record changes. -/
theorem once {a id content valid w w'} (h : (exec a id content valid).run w = .ok ((), w')) :
    w.fam.agenda id = none ∧ (∃ r, w'.fam.agenda id = some r ∧ r.authority = a ∧
      r.height = w.fam.height ∧ w.fam.txHash = some r.txHash) ∧
    ∀ x, x ≠ id → w'.fam.agenda x = w.fam.agenda x := by
  obtain ⟨hc, rfl⟩ := (ok_iff ..).1 h
  have h₁ := hc ((w.fam.agenda id).isNone, .alreadyExists) (by simp [checks])
  have h₂ := hc (w.fam.txHash.isSome, .policy) (by simp [checks])
  obtain ⟨t, ht⟩ := Option.isSome_iff_exists.1 h₂
  refine ⟨by simpa using h₁, ⟨_, by simp only [after, put_same]; rfl, rfl, rfl, by simp [ht]⟩, fun x hx => ?_⟩
  simp only [after, put_ne _ _ hx]

inductive Reachable (start : World State) : World State → Prop
  | start : Reachable start start
  | step {a : AccountId} {i content : Nat} {valid : Bool} : Reachable start w → (exec a i content valid).run w = .ok ((), w') → Reachable start w'
  | block : Reachable start w → Reachable start { w with fam := { w.fam with height := h, txHash := t } }

/-- No agenda record is ever replaced or removed. -/
theorem reachable_append_only {start w : World State} (h : Reachable start w) (id : Nat) (r : Row)
    (hr : start.fam.agenda id = some r) : w.fam.agenda id = some r := by
  induction h with
  | start => exact hr
  | block _ ih => exact ih
  | step _ hs ih =>
    obtain ⟨hn, _, hk⟩ := once hs
    rw [hk id (fun e => by rw [e, hn] at ih; cases ih)]; exact ih

isi "iroha.instruction.v1::ministry::SubmitAgendaProposal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/ministry.rs::impl Execute for iroha_data_model::isi::ministry::SubmitAgendaProposal"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [submit_permissionless]
  invariant := [once]

end SubmitAgendaProposal
end Iroha.Isi.Governance.Ministry
