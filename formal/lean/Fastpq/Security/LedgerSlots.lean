import Fastpq.Security.ConcreteAir

/-! Read the last 72 sparse-tree slots as constraints on eight-word ports.
The column numbers refer to the reconstructed 342-column physical row.
The five words below are functions on limb indices, not hash abstractions. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/gadgets/compact_trace_columns.rs::fn smt_row_from_cells<
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)

namespace Fastpq.Security.LedgerRows
open Lean.Grind SmtFixedRows FieldRealization
open AirEvaluator (smtExpr interpret)
attribute [local instance] Semiring.natCast
noncomputable section
set_option maxRecDepth 4096
set_option maxHeartbeats 800000

abbrev Trace := Nat → Fin 342 → Extension

structure Run (s : Statement) (w : Trace) where
  fixed : Nat → AirEvaluator.Inputs Extension
  sparse : ∀ {a}, a < 65536 → ∀ j : Fin 49, (fixed a).sparse j = (value s a j.val : Extension)
  phase : ∀ a (i : Fin 512), (fixed a).phases i = if i.val = a%512 then 1 else 0
  slots : ∀ a, a < 65536 → ∀ i : Fin 243,
    interpret (fixed a) (w a) (w (a+1)) (smtExpr s.roots i) = 0

abbrev Words := Fin 8 → Extension

def liftDigest (d : Digest) : Words := fun i => ((d i).toNat : Extension)

def digest (w : Trace) (a : Nat) : Words :=
  fun i => w a ⟨302+i.val, by omega⟩

def old (w : Trace) (a : Nat) : Words :=
  fun i => w a ⟨310+i.val, by omega⟩

def fresh (w : Trace) (a : Nat) : Words :=
  fun i => w a ⟨318+i.val, by omega⟩

def sibling (w : Trace) (a : Nat) : Words :=
  fun i => w a ⟨326+i.val, by omega⟩

def start (w : Trace) (a : Nat) : Words :=
  fun i => w a ⟨334+i.val, by omega⟩

def known (s : Statement) (a : Nat) (j : Fin 49) : Extension :=
  (value s a j.val : Extension)

def edge (s : Statement) (a : Nat) : Extension := 1 - known s a 28
def ordinary (s : Statement) (a : Nat) : Extension := edge s a - known s a 27

variable {s : Statement} {w : Trace}
  (ok : Run s w) {a : Nat} (ha : a < 65536)

include ok ha

theorem oldImport (i : Fin 8) :
    known s a 29 * old w a i - known s a ⟨33+i.val,by omega⟩ = 0 := by
  have h := ok.slots a ha ⟨171+i.val,by omega⟩
  have limb : (171+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha] at h
  exact h

theorem newImport (i : Fin 8) :
    known s a 29 * fresh w a i - known s a ⟨41+i.val,by omega⟩ = 0 := by
  have h := ok.slots a ha ⟨179+i.val,by omega⟩
  have limb : (179+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha] at h
  exact h

theorem source (i : Fin 8) :
    known s a 32 * (start w a i - liftDigest s.roots.oldRoot i) = 0 := by
  have h := ok.slots a ha ⟨187+i.val,by omega⟩
  have limb : (187+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha] at h
  exact h

theorem prior (i : Fin 8) :
    known s a 30 * (old w a i - start w a i) = 0 := by
  have h := ok.slots a ha ⟨195+i.val,by omega⟩
  have limb : (195+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha] at h
  exact h

theorem target (i : Fin 8) :
    known s a 31 * digest w a i + known s a 28 * fresh w a i -
      (known s a 31 + known s a 28) * liftDigest s.roots.newRoot i = 0 := by
  have h := ok.slots a ha ⟨203+i.val,by omega⟩
  have limb : (203+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha] at h
  exact h

theorem startCarry (i : Fin 8) :
    edge s a * start w (a+1) i -
      ordinary s a * start w a i - known s a 27 * fresh w a i = 0 := by
  have h := ok.slots a ha ⟨211+i.val,by omega⟩
  have limb : (211+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha,Semiring.natCast_one] at h
  exact h

theorem oldCarry (i : Fin 8) :
    ordinary s a * (old w (a+1) i - old w a i) +
      known s a 24 * (old w a i - digest w a i) = 0 := by
  have h := ok.slots a ha ⟨219+i.val,by omega⟩
  have limb : (219+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha,Semiring.natCast_one] at h
  exact h

theorem newCarry (i : Fin 8) :
    ordinary s a * (fresh w (a+1) i - fresh w a i) +
      known s a 25 * (fresh w a i - digest w a i) = 0 := by
  have h := ok.slots a ha ⟨227+i.val,by omega⟩
  have limb : (227+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,if_pos,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha,Semiring.natCast_one] at h
  exact h

theorem siblingCarry (i : Fin 8) :
    (1 - known s a 26) * (sibling w (a+1) i - sibling w a i) = 0 := by
  have h := ok.slots a ha ⟨235+i.val,by omega⟩
  have limb : (235+i.val-171)%8 = i.val := by omega
  simp (disch := omega) only [smtExpr,if_neg,dif_neg,limb] at h
  simp only [interpret,ok.sparse ha,Semiring.natCast_one] at h
  exact h

end
end Fastpq.Security.LedgerRows
