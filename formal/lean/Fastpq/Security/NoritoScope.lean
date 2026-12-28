/-! Norito's cumulative decode budgets on normal synchronous returns.
An event gives the field width or sequence count, the relative depth
of a nested access and the increments of the two cumulative counters.
A refusal stops the decode. No rollback of earlier atomic charges is
assumed. The results characterize successful runs and their final usage. -/

-- Rust: crates/norito/src/core.rs::struct DecodeLimits {
-- Rust: crates/norito/src/core.rs::fn charge_atomic_budget(
-- Rust: crates/norito/src/core.rs::fn checked_decode_depth(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_sequence_length(
-- Rust: crates/norito/src/core.rs::fn enforce_decode_field_length(
-- Rust: crates/norito/src/core.rs::fn reserve_allocation_in(
-- Rust: crates/norito/src/core.rs::fn read_charged_field_len(
-- Rust: crates/norito/src/core.rs::fn check_field_length(
-- Rust: crates/norito/src/core/budget_scope.rs::fn with_active_in<R>(
-- Rust: crates/norito/src/core.rs::fn with_decode_limits<
-- Rust: crates/norito/src/core.rs::const MAX_VALUE_NESTING_DEPTH:
-- Rust: crates/norito/src/lib.rs::fn canonical_decode_limits(
-- Rust: crates/norito/src/lib.rs::const CANONICAL_DECODE_ALLOCATION_EXTRA_MULTIPLIER:
-- Rust: crates/norito/src/lib.rs::const CANONICAL_DECODE_MAX_EXTRA_ALLOCATION_BYTES:
-- Rust: crates/norito/src/lib.rs::const CANONICAL_DECODE_FIXED_ALLOCATION_BYTES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn decode_limits_with_allocation(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_ALLOCATION_CHARGES:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_DECODE_DEPTH:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_SEQUENCE_ELEMENTS:
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::const MAX_TOTAL_ELEMENTS:

namespace Fastpq.Security.NoritoScope

/-- Rust's checked u64 addition and inclusive bound. A zero charge
performs just the relaxed read. -/
def atomic (used delta ceiling : Nat) : Option Nat :=
  if delta = 0 then
    if used ≤ ceiling then some used else none
  else if used + delta < 2^64 then
    if used + delta ≤ ceiling then some (used+delta) else none
  else none

theorem atomic_exact (used delta ceiling : Nat) (fits : ceiling < 2^64) :
    atomic used delta ceiling =
      if used + delta ≤ ceiling then some (used+delta) else none := by
  unfold atomic
  split
  · subst delta; rfl
  split
  · rfl
  · rw [if_neg (by omega)]

/-- The first two limits are per item, the next two are cumulative,
and depth is measured relative to each layer's entry depth. -/
structure Usage where
  sequence : Nat
  field : Nat
  elements : Nat
  bytes : Nat
  depth : Nat
  deriving DecidableEq, Repr

def zero : Usage := ⟨0,0,0,0,0⟩

def join (u v : Usage) : Usage :=
  ⟨max u.sequence v.sequence,max u.field v.field,u.elements + v.elements,
    u.bytes + v.bytes,max u.depth v.depth⟩

def total : List Usage → Usage
  | [] => zero
  | u::us => join u (total us)

def fits (u b : Usage) : Bool :=
  decide (u.sequence ≤ b.sequence ∧ u.field ≤ b.field ∧ u.elements ≤ b.elements ∧
    u.bytes ≤ b.bytes ∧ u.depth ≤ b.depth)

theorem fits_exact (u b : Usage) :
    fits u b = true ↔ u.sequence ≤ b.sequence ∧ u.field ≤ b.field ∧
    u.elements ≤ b.elements ∧ u.bytes ≤ b.bytes ∧ u.depth ≤ b.depth := by
  unfold fits
  exact decide_eq_true_iff

theorem total_append (xs ys : List Usage) :
    total (xs ++ ys) = join (total xs) (total ys) := by
  induction xs with
  | nil => simp [total,join,zero]
  | cons x xs ih =>
    rw [List.cons_append,total,total,ih]
    simp only [join,Nat.add_assoc,Nat.max_assoc]

/-- An active layer represented by the unused portion of both counters.
Depth is a peak, so it is restored after the nested operation. -/
def remaining (b u : Usage) : Usage :=
  { b with elements := b.elements - u.elements, bytes := b.bytes - u.bytes }

def enter (limits : Usage) (usedElements usedBytes depth base : Nat) : Usage :=
  { limits with
    elements := limits.elements - usedElements
    bytes := limits.bytes - usedBytes
    depth := limits.depth - (depth - base) }

theorem remaining_exact (limits u : Usage) (e a level base : Nat)
    (he : e ≤ limits.elements) (ha : a ≤ limits.bytes) (hb : base ≤ level)
    (hd : level - base ≤ limits.depth) :
    fits u (enter limits e a level base) = true ↔
    u.sequence ≤ limits.sequence ∧ u.field ≤ limits.field ∧
    e + u.elements ≤ limits.elements ∧ a + u.bytes ≤ limits.bytes ∧
    level + u.depth - base ≤ limits.depth := by
  simp only [fits_exact,enter]
  omega

/-- The stateless tests precede the cumulative debit. The separate
element and metadata charges of a vector are emitted in Rust order. -/
def step (b u : Usage) : Option Usage :=
  if u.sequence ≤ b.sequence ∧ u.field ≤ b.field ∧ u.depth ≤ b.depth then
    if u.elements ≤ b.elements then
      if u.bytes ≤ b.bytes then some (remaining b u) else none
    else none
  else none

def run (b : Usage) : List Usage → Option Usage
  | [] => some b
  | u::us => (step b u).bind fun after => run after us

theorem run_exact (b : Usage) (us : List Usage) :
    run b us = if fits (total us) b then some (remaining b (total us)) else none := by
  induction us generalizing b with
  | nil => simp [run,total,remaining,zero,fits]
  | cons u us ih =>
    have test : fits (join u (total us)) b =
        (fits u b && fits (total us) (remaining b u)) := by
      apply Bool.eq_iff_iff.mpr
      simp only [Bool.and_eq_true,fits_exact,join,remaining]
      omega
    have next : remaining (remaining b u) (total us) = remaining b (join u (total us)) := by
      simp only [remaining,join,Nat.sub_sub]
    rw [run,total,test]
    by_cases pass : fits u b = true
    · have h := pass
      simp only [fits_exact] at h
      rw [step,if_pos ⟨h.1,h.2.1,h.2.2.2.2⟩,if_pos h.2.2.1,if_pos h.2.2.2.1,
        Option.bind_some,ih,next,pass,Bool.true_and]
    · have bad : step b u = none := by
        simp only [fits_exact] at pass
        unfold step
        split
        · split
          · split
            · exfalso; omega
            · rfl
          · rfl
        · rfl
      simp [bad,pass]

/-- Walk all active scopes. A zero-cost pass through an empty chain is
also defined. Only the successful path is projected onto final counters. -/
def walk (layers : List Usage) (us : List Usage) := layers.mapM (fun b => run b us)

theorem walk_exact (layers us : List Usage) :
    walk layers us =
      if layers.all (fits (total us)) then some (layers.map (fun b => remaining b (total us)))
      else none := by
  induction layers with
  | nil => rfl
  | cons b bs ih =>
    unfold walk at *
    rw [List.mapM_cons,run_exact,List.all_cons,ih]
    cases fits (total us) b <;> cases bs.all (fits (total us)) <;> rfl

def sat (bits n : Nat) := min (2^bits-1) n

def defaults (bits n : Nat) : Usage :=
  let extra := min (sat bits (n*63)) (256*1024*1024)
  ⟨sat bits (n*8),n,sat bits (n*8),sat bits (sat bits (n+extra) + 64*1024),32⟩

def schema (n allocation : Nat) : Usage :=
  ⟨1283,n,6182,min allocation 8388608,16⟩

theorem defaults_exact {bits n : Nat} (width : 32 ≤ bits) (size : n ≤ 500084) :
    defaults bits n = ⟨8*n,n,8*n,64*n+65536,32⟩ := by
  have cap : 2^32 ≤ 2^bits := Nat.pow_le_pow_right (by decide) width
  have a : sat bits (n*63) = n*63 := Nat.min_eq_right (by omega)
  have c : sat bits (n*8) = n*8 := Nat.min_eq_right (by omega)
  have d : min (n*63) (256*1024*1024) = n*63 := Nat.min_eq_left (by omega)
  have f : sat bits (n+n*63) = n+n*63 := Nat.min_eq_right (by omega)
  have g : sat bits (n+n*63+64*1024) = n+n*63+64*1024 := Nat.min_eq_right (by omega)
  simp only [defaults,a,c,d,f,g]
  congr 1 <;> omega

/-- Integer threshold shared by every enclosing layer. This is derived
from the residual counters, including charges for earlier requests. -/
def available (layers : List Usage) (cap : Nat) :=
  layers.foldr (fun b r => min b.bytes r) cap

def structural (u b : Usage) := fits { u with bytes := 0 } b

theorem intersection (layers : List Usage) (u : Usage) (cap : Nat) :
    (layers.all (fits u) = true ∧ u.bytes ≤ cap) ↔
    layers.all (structural u) = true ∧ u.bytes ≤ available layers cap := by
  induction layers with
  | nil => simp [available]
  | cons b bs ih =>
    have split : fits u b = true ↔ structural u b = true ∧ u.bytes ≤ b.bytes := by
      simp only [structural,fits_exact]
      omega
    rw [List.all_cons,List.all_cons,Bool.and_eq_true,Bool.and_eq_true,split,
      show available (b::bs) cap = min b.bytes (available bs cap) from rfl,Nat.le_min]
    constructor
    · rintro ⟨⟨⟨hs,hb⟩,ht⟩,hc⟩
      obtain ⟨hs',ht'⟩ := ih.mp ⟨ht,hc⟩
      exact ⟨⟨hs,hs'⟩,hb,ht'⟩
    · rintro ⟨⟨hs,hs'⟩,hb,ht'⟩
      obtain ⟨ht,hc⟩ := ih.mpr ⟨hs',ht'⟩
      exact ⟨⟨⟨hs,hb⟩,ht⟩,hc⟩

/-- Default and schema scopes are both installed for the typed read.
Schema is popped before the final comparison, which remains subject
to the defaults and any enclosing layer. -/
def nested (layers : List Usage) (bytes allocation : Nat) (us : List Usage) : Bool :=
  (walk (schema bytes allocation :: defaults 64 bytes :: layers) us).isSome

theorem nested_exact (layers : List Usage) (bytes allocation : Nat) (us : List Usage) :
    nested layers bytes allocation us = true ↔
      let u := total us
      let ds := defaults 64 bytes :: layers
      structural u (schema bytes allocation) = true ∧ ds.all (structural u) = true ∧
      u.bytes ≤ min (available ds (2^64-1)) (min allocation 8388608) := by
  simp only [nested,walk_exact,Option.isSome_ite]
  let ls := schema bytes allocation :: defaults 64 bytes :: layers
  have h := intersection ls (total us) (2^64-1)
  have bound : ls.all (fits (total us)) = true → (total us).bytes ≤ 2^64-1 := by
    intro ok
    have head := (Bool.and_eq_true_iff.mp (List.all_cons ▸ ok : (fits (total us) (schema bytes allocation) && (defaults 64 bytes :: layers).all (fits (total us))) = true)).1
    simp only [fits_exact,schema] at head
    omega
  rw [and_iff_left_of_imp bound] at h
  simpa only [ls,List.all_cons,Bool.and_eq_true,available,List.foldr_cons,
    schema,Nat.min_comm, and_assoc] using h

end Fastpq.Security.NoritoScope
