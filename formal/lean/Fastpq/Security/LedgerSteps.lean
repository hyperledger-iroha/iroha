import Fastpq.Security.LedgerMasks

/-! The 64 levels across the two public paths each consist of a pair of
512-row hashes. Follow the old child, new child, starting root and
sibling through all intervening rows, including padding. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn smt_row_from_cells<

namespace Fastpq.Security.LedgerRows
open Lean.Grind SmtFixedRows FieldRealization
attribute [local instance] Semiring.natCast
noncomputable section
set_option maxHeartbeats 900000
set_option maxRecDepth 4096

private theorem subZero (x : Extension) : x - 0 = x := by grind
private theorem applyIf {X Y : Type} (p : Prop) [Decidable p] (a b : X → Y) (i : X) :
    (if p then a else b) i = if p then a i else b i := by split <;> rfl

private theorem pass {K : Type} [Field K] (x y d : K) (b : Prop) [Decidable b]
    (eq : x-y + (if b then 1 else 0) * (y-d) = 0) :
    x = if b then d else y := by
  split <;> simp_all <;> grind

variable {s : Statement} {w : Trace} (ok : Run s w)

include ok

theorem leaves (u : Fin 2) :
    old w (u.val*32768) = liftDigest (s.updates u).oldLeaf ∧
    fresh w (u.val*32768) = liftDigest (s.updates u).newLeaf := by
  have leaf : known s (u.val*32768) 29 = 1 := by
    have hv : u.val = 0 ∨ u.val = 1 := by omega
    have masks := first_import_flags s
    change (value s (u.val*32768) 29 : Extension) = 1
    rcases hv with a|a <;> simp only [a,Nat.reduceMul,masks.1,masks.2.2.1,Semiring.natCast_one]
  constructor
  · funext i
    have h := oldImport ok (show u.val*32768 < 65536 by omega) i
    rw [leaf,Semiring.one_mul,AddCommGroup.sub_eq_zero_iff] at h
    have q := (first_import_leaves s u i).1
    exact h.trans (congrArg (fun n : Nat => (n:Extension)) q)
  · funext i
    have h := newImport ok (show u.val*32768 < 65536 by omega) i
    rw [leaf,Semiring.one_mul,AddCommGroup.sub_eq_zero_iff] at h
    have q := (first_import_leaves s u i).2
    exact h.trans (congrArg (fun n : Nat => (n:Extension)) q)

theorem initial : start w 0 = liftDigest s.roots.oldRoot := by
  funext i
  have first : known s 0 32 = 1 := by
    change (value s 0 32 : Extension) = 1
    rw [(first_import_flags s).2.1,Semiring.natCast_one]
  have h := source ok (show 0 < 65536 by decide) i
  rw [first,Semiring.one_mul,AddCommGroup.sub_eq_zero_iff] at h
  exact h

theorem root_step {a : Nat} (ha : a < 65535) :
    start w (a+1) = if a=32767 then fresh w a else start w a := by
  funext i
  have h := startCarry ok (show a < 65536 by omega) i
  rw [ordinary,edge,mask28,if_neg (by omega),mask27] at h
  split
  next yes =>
    rw [if_pos yes] at h
    simpa only [subZero,AddCommGroup.sub_self,Semiring.zero_mul,Semiring.one_mul,
      AddCommGroup.sub_eq_zero_iff] using h
  next no =>
    rw [if_neg no] at h
    simpa only [subZero,Semiring.zero_mul,Semiring.one_mul,
      AddCommGroup.sub_eq_zero_iff] using h

theorem children_step {a : Nat} (ha : a < 65535) (inside : a%1024 ≠ 1023) :
    old w (a+1) = (if a%1024=407 then digest w a else old w a) ∧
    fresh w (a+1) = (if a%1024=919 then digest w a else fresh w a) ∧
    sibling w (a+1) = sibling w a := by
  have h : a<65536 := by omega
  have ord : ordinary s a = 1 := by
    rw [ordinary,edge,mask28,if_neg (by omega),mask27,if_neg (by omega),
      subZero,subZero]
  refine ⟨?_,?_,?_⟩
  · funext i
    have z := oldCarry ok h i
    rw [ord,Semiring.one_mul,mask24] at z
    simpa only [applyIf] using pass _ _ _ _ z
  · funext i
    have z := newCarry ok h i
    rw [ord,Semiring.one_mul,mask25] at z
    simpa only [applyIf] using pass _ _ _ _ z
  · funext i
    have z := siblingCarry ok h i
    rw [mask26,if_neg inside,subZero,Semiring.one_mul,
      AddCommGroup.sub_eq_zero_iff] at z
    exact z

theorem next_pair {a : Nat} (ha : a < 65535) (boundary : a%1024 = 1023)
    (sameUpdate : a ≠ 32767) :
    old w (a+1) = old w a ∧ fresh w (a+1) = fresh w a := by
  have h : a<65536 := by omega
  have ord : ordinary s a = 1 := by
    rw [ordinary,edge,mask28,if_neg (by omega),mask27,if_neg sameUpdate,
      subZero,subZero]
  constructor
  · funext i
    have z := oldCarry ok h i
    rw [ord,Semiring.one_mul,mask24,if_neg (by omega),Semiring.zero_mul,
      Semiring.add_zero,AddCommGroup.sub_eq_zero_iff] at z
    exact z
  · funext i
    have z := newCarry ok h i
    rw [ord,Semiring.one_mul,mask25,if_neg (by omega),Semiring.zero_mul,
      Semiring.add_zero,AddCommGroup.sub_eq_zero_iff] at z
    exact z

theorem prior_root {a : Nat} (last : a = 32767 ∨ a = 65535) :
    old w a = start w a := by
  have active : known s a 30 = 1 := by
    rcases last with rfl|rfl <;> rfl
  funext i
  have h := prior ok (show a < 65536 by omega) i
  rw [active, Semiring.one_mul, AddCommGroup.sub_eq_zero_iff] at h
  exact h

theorem final_root : fresh w 65535 = liftDigest s.roots.newRoot := by
  funext i
  have ex : known s 65535 31 = 0 := by rfl
  have h := target ok (show 65535 < 65536 by decide) i
  rw [ex,mask28,if_pos rfl,Semiring.zero_mul,Semiring.one_mul,AddCommMonoid.zero_add,
    AddCommMonoid.zero_add,Semiring.one_mul,AddCommGroup.sub_eq_zero_iff] at h
  exact h

end
end Fastpq.Security.LedgerRows
