/-! Segment policy and the sealed relation before proof decoding. The
caller supplies both immutable AIR views and the applicable resource
ceilings. Saturation cannot affect the verdict after the shape check. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn preflight(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_limits(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const fn verification_payload_bytes(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::const VERIFICATION_WORK_UNITS:
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn preflight_relation(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn check_envelope(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn encode_statement_context(
-- Rust: crates/fastpq_prover/src/backend/air.rs::const fn trace_cells(
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_FRAME_BYTES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_ALLOCATION_CHARGES:

namespace Fastpq.Security.VerifierPolicy

structure Schema where
  rows : Nat
  width : Nat
  constraints : Nat
  deriving DecidableEq

structure Relation where
  outer : Schema
  inner : Schema
  identity : List UInt8
  statement : List UInt8
  reference : List UInt8

structure Limits where
  proof : Nat
  statement : Nat
  layers : Nat
  queries : Nat
  chunks : Nat
  path : Nat
  arity : Nat
  row : Nat
  traceRows : Nat
  cells : Nat
  constraints : Nat
  payload : Nat
  work : Nat
  allocation : Nat

def work := 923 + 2*342 + 2*301 + 2 + 77*(301 + 3 + [16,16,8,8,4].sum) + 128

def envelope (r : Relation) : Bool :=
  decide (r.outer = ⟨65536,342,923⟩ ∧ r.inner = r.outer ∧ r.statement = r.reference ∧
    0 < r.identity.length ∧ r.identity.length ≤ 256 ∧
    0 < r.statement.length ∧ r.statement.length ≤ 240*1024)

def check : List (Nat × Nat) → Bool
  | [] => true
  | (actual,limit)::xs => if actual > limit then false else check xs

theorem check_all (xs : List (Nat × Nat)) :
    check xs = true ↔ ∀ p ∈ xs, p.1 ≤ p.2 := by
  induction xs with
  | nil => simp [check]
  | cons p xs ih =>
    obtain ⟨x,y⟩ := p
    by_cases h : x > y
    · simp [check,h,Nat.not_le.mpr h]
    · simp [check,h,ih,Nat.le_of_not_gt h]

def geometry (r : Relation) (l : Limits) (n : Nat) :=
  [(n,min l.proof 500084),(r.statement.length,l.statement),(6,l.layers),(77,l.queries),
    (2,l.chunks),(23,l.path),(16,l.arity),(301,l.row)]

def costs (bits : Nat) (r : Relation) (l : Limits) (n : Nat) :=
  [(r.outer.rows,l.traceRows),(min (2^bits-1) (r.outer.rows * r.outer.width),l.cells),
    (r.outer.constraints,l.constraints),(min (2^bits-1) (n + min l.allocation 8388608),l.payload),
    (work,l.work)]

def preflight (bits : Nat) (r : Relation) (l : Limits) (n : Nat) :=
  check (geometry r l n) && envelope r && check (costs bits r l n)

/-- On both 32- and 64-bit hosts the two saturating operations are exact. -/
theorem admission {bits : Nat} (hb : 32 ≤ bits) (r : Relation) (l : Limits) (n : Nat) :
    preflight bits r l n = true ↔
      (∀ p ∈ geometry r l n, p.1 ≤ p.2) ∧ envelope r = true ∧
      65536 ≤ l.traceRows ∧ 22413312 ≤ l.cells ∧ 923 ≤ l.constraints ∧
      n + min l.allocation 8388608 ≤ l.payload ∧ 29751 ≤ l.work := by
  have cap : 2^32 ≤ 2^bits := Nat.pow_le_pow_right (by decide) hb
  simp only [preflight,Bool.and_eq_true,check_all]
  by_cases h : (∀ p ∈ geometry r l n, p.1 ≤ p.2) ∧ envelope r = true
  · have size : n ≤ min l.proof 500084 := h.1 (n,min l.proof 500084) (by simp [geometry])
    have sch := (of_decide_eq_true h.2).1
    have cells : min (2^bits - 1) (65536 * 342) = 22413312 := by omega
    have payload : min (2^bits - 1) (n + min l.allocation 8388608) =
        n + min l.allocation 8388608 := by omega
    simp [costs,sch,cells,payload,show work = 29751 by decide,h.2]
  · exact iff_of_false (fun g => h g.1) (fun g => h ⟨g.1,g.2.1⟩)

theorem portable (r : Relation) (l : Limits) (n : Nat) :
    preflight 32 r l n = preflight 64 r l n :=
  Bool.eq_iff_iff.mpr ((admission (by decide : 32 ≤ 32) r l n).trans
    (admission (by decide : 32 ≤ 64) r l n).symm)

end Fastpq.Security.VerifierPolicy
