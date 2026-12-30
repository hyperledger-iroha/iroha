import Std

/-! Ordered ordinary complete-effect and AXT quantity bundles, after canonical decode, public
preparation and resource admission. Natural numbers stand for opaque byte identities. The child
verifier is a parameter: this layer can compose its conclusions but cannot establish them. -/
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn compact_statements(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement.rs::fn compact_statements(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn new(
-- Rust: crates/fastpq_prover/src/backend/compact_axt_batch.rs::fn new<V: CompactTransferValue>(
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment(&self, ordinal:
-- Rust: crates/fastpq_prover/src/backend/compact_execution_effect_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/backend/compact_axt_batch.rs::fn segment(&self, ordinal:
-- Rust: crates/fastpq_prover/src/backend/compact_axt_batch.rs::fn segment_context(
-- Rust: crates/fastpq_prover/src/backend/compact_artifact/execution_effect.rs::fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle/execution_effect.rs::fn verify(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn preflight_count_for(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn preflight_wire_parts_for(
-- Rust: crates/fastpq_prover/src/backend/compact_bundle.rs::fn verify_axt_transfer_bundle_with<
-- Rust: crates/fastpq_prover/src/backend/compact_artifact.rs::fn verify_bound_quantity_axt_artifact(
-- Rust: crates/fastpq_prover/src/backend/compact_artifact.rs::fn verify_axt_artifact_for<
-- Rust: crates/fastpq_prover/src/backend/compact_artifact.rs::fn validate_axt_advertisement(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_source_leaf(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_effects_digest(
-- Rust: crates/fastpq_prover/src/gadgets/public_transfer_statement/execution_effect.rs::fn check_context(

namespace Fastpq.Bundle

/-- Role-specific comparisons performed by the two public verifier entry points. -/
inductive Role where
  | ordinary (sourceLeaf effectsDigest : Nat)
  | axt (ordering binding metadata mirrors : Nat) (remoteSpendClaims : Option (List Nat))
  deriving DecidableEq, Repr

/-- The expectation compared with the offer, including the digest of the full statement. -/
structure Claim where
  role : Role
  dsid : Nat
  slot : Nat
  oldRoot : Nat
  newRoot : Nat
  permRoot : Nat
  txSetHash : Nat
  statementDigest : Nat
  deriving DecidableEq, Repr

/-- Batch context retained by every child's relation, including the full canonical statement. -/
structure Context where
  claim : Claim
  statement : Nat
  intermediate : List Nat
  deriving DecidableEq, Repr

structure Request where
  context : Context
  ordinal : Nat
  before : Nat
  afterRoot : Nat
  deriving DecidableEq, Repr

structure Artifact (Frame : Type) where
  context : Context
  /-- Count from the prepared effect or AXT pair table, independently of the carrier frames. -/
  count : Nat
  version : Nat
  frames : List Frame
  deriving DecidableEq, Repr

/-- Ordered child public ports. The previous child's output becomes the next child's input. -/
def ports (ctx : Context) (i first last : Nat) : List Nat → List Request
  | [] => [⟨ctx, i, first, last⟩]
  | root :: rest => ⟨ctx, i, first, root⟩ :: ports ctx (i+1) root last rest

def requests (ctx : Context) :=
  ports ctx 0 ctx.claim.oldRoot ctx.claim.newRoot ctx.intermediate

theorem ports_length (ctx : Context) (i first last : Nat) (middle : List Nat) :
    (ports ctx i first last middle).length = middle.length + 1 := by
  induction middle generalizing i first with
  | nil => rfl
  | cons root rest ih => simp [ports, ih]

/-- No public result exists for a verified prefix, a missing frame or an extra frame. -/
def checkChildren (check : Request → Frame → Option Nat) :
    List Request → List Frame → Option (List Nat)
  | [], [] => some []
  | r :: rs, f :: fs => do
      let rowRoot ← check r f
      let tail ← checkChildren check rs fs
      return rowRoot :: tail
  | _, _ => none

/-- Relational specification expressing a successful check at every ordinal in output order. -/
inductive Checked (check : Request → Frame → Option Nat) :
    List Request → List Frame → List Nat → Prop where
  | nil : Checked check [] [] []
  | cons : check r f = some h → Checked check rs fs hs →
      Checked check (r :: rs) (f :: fs) (h :: hs)

theorem children_iff {check : Request → Frame → Option Nat} {rs fs hs} :
    checkChildren check rs fs = some hs ↔ Checked check rs fs hs := by
  constructor
  · induction rs generalizing fs hs with
    | nil =>
      cases fs <;> simp [checkChildren] at *
      rintro rfl
      exact .nil
    | cons r rs ih =>
      cases fs with
      | nil => simp [checkChildren]
      | cons f fs =>
        cases h : check r f with
        | none => simp [checkChildren, h]
        | some v =>
          cases t : checkChildren check rs fs with
          | none => simp [checkChildren, h, t]
          | some vs =>
            intro eq
            simp [checkChildren, h, t] at eq
            subst hs
            exact .cons h (ih t)
  · intro h
    induction h with
    | nil => rfl
    | cons h _ ih => simp [checkChildren, h, ih]

/-- A projection of the facade after all unmodeled checks succeed. Statement digest, role
fields and public inputs in the offer have been recomputed or checked at preparation. -/
def verify (check : Request → Frame → Option Nat) (expected : Claim) (a : Artifact Frame) :=
  if a.version = 1 ∧ a.context.claim = expected ∧ a.count = a.context.intermediate.length + 1 then
    checkChildren check (requests a.context) a.frames
  else none

theorem verify_iff {check : Request → Frame → Option Nat} {expected a hs} :
    verify check expected a = some hs ↔
      a.version = 1 ∧ a.context.claim = expected ∧
      a.count = a.context.intermediate.length + 1 ∧
      Checked check (requests a.context) a.frames hs := by
  unfold verify
  split <;> rename_i h
  · obtain ⟨v, c, n⟩ := h
    simp [v, c, n, children_iff]
  · constructor
    · simp
    · rintro ⟨v, c, n, _⟩
      exact (h ⟨v, c, n⟩).elim

theorem Checked.lengths {check : Request → Frame → Option Nat} {rs fs hs}
    (h : Checked check rs fs hs) : fs.length = rs.length ∧ hs.length = rs.length := by
  induction h with
  | nil => exact ⟨rfl, rfl⟩
  | cons _ _ ih => simp [ih.1, ih.2]

theorem complete_output {check : Request → Frame → Option Nat} {expected a hs}
    (h : verify check expected a = some hs) :
    a.frames.length = a.count ∧ hs.length = a.count ∧ 0 < a.count := by
  obtain ⟨_, _, count, checked⟩ := verify_iff.mp h
  obtain ⟨frames, roots⟩ := checked.lengths
  simp [requests, ports_length, ← count] at frames roots
  exact ⟨frames, roots, count ▸ Nat.zero_lt_succ _⟩

/-- Exact-length chain of per-ordinal semantic transitions. The same intermediate state
must satisfy both adjacent transitions. -/
inductive Chain (step : Nat → Nat → Nat → Prop) : Nat → Nat → Nat → Nat → Prop where
  | nil : Chain step i root root 0
  | cons : step i a b → Chain step (i+1) b c n → Chain step i a c (n+1)

private theorem chain_of_ports {check : Request → Frame → Option Nat} {ctx : Context}
    {step : Nat → Nat → Nat → Prop}
    (sound : ∀ r f h, r.context = ctx → check r f = some h → step r.ordinal r.before r.afterRoot)
    {i a b : Nat} {middle : List Nat} {fs hs}
    (checked : Checked check (ports ctx i a b middle) fs hs) :
    Chain step i a b (middle.length + 1) := by
  induction middle generalizing i a fs hs with
  | nil =>
    cases checked with
    | cons hh tail =>
      cases tail
      exact .cons (sound _ _ _ rfl hh) .nil
  | cons root rest ih =>
    cases checked with
    | cons hh tail =>
      exact .cons (sound _ _ _ rfl hh) (ih tail)

/-- Lifts soundness for each accepted child's exact context to the entire ordered root
transition. Cryptographic child soundness and validity of the independent source are external. -/
theorem accepted_chain {check : Request → Frame → Option Nat} {expected a hs}
    {step : Nat → Nat → Nat → Prop}
    (sound : ∀ r f h, r.context = a.context → check r f = some h →
      step r.ordinal r.before r.afterRoot)
    (h : verify check expected a = some hs) :
    Chain step 0 expected.oldRoot expected.newRoot a.count := by
  obtain ⟨_, claim, count, checked⟩ := verify_iff.mp h
  rw [← claim, count]
  exact chain_of_ports sound checked

/-- If the finite child prover supplies a frame accepted for each precise request, the
whole model verifier terminates successfully and returns one row root per occurrence. -/
theorem honest_children {check : Request → Frame → Option Nat} (prove : Request → Frame)
    (rs : List Request) (valid : ∀ r ∈ rs, ∃ h, check r (prove r) = some h) :
    ∃ hs, Checked check rs (rs.map prove) hs := by
  induction rs with
  | nil => exact ⟨[], .nil⟩
  | cons r rs ih =>
    obtain ⟨h, hv⟩ := valid r (by simp)
    obtain ⟨hs, htail⟩ := ih (fun s mem => valid s (List.mem_cons_of_mem _ mem))
    exact ⟨h :: hs, .cons hv htail⟩

theorem honest_bundle_completes {check : Request → Frame → Option Nat} (prove : Request → Frame)
    (ctx : Context) (honest : ∀ r, r ∈ requests ctx → ∃ h, check r (prove r) = some h) :
    ∃ hs, verify check ctx.claim
      ⟨ctx, ctx.intermediate.length+1, 1, (requests ctx).map prove⟩ = some hs := by
  obtain ⟨hs, hc⟩ := honest_children prove _ honest
  exact ⟨hs, verify_iff.mpr ⟨rfl, rfl, rfl, hc⟩⟩

end Fastpq.Bundle
