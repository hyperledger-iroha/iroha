import Fastpq.Security.LedgerSlots

/-! Specialize the verifier's polynomial selectors to the physical trace.
The sparse lookup must agree on retained and omitted rows. In particular
an omitted row on the subgroup has zero selectors. Both update
boundaries have explicit entries. -/

-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn new(statement: &PublicStatement)
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn evaluate_fixed<F: PolynomialField>(
-- Rust: crates/fastpq_prover/src/backend/compact_smt_quotient.rs::fn numerators<
-- Rust: crates/fastpq_prover/src/backend/compact_transfer_air.rs::fn evaluate_at<

namespace Fastpq.Security.LedgerRows
open Lean.Grind SmtFixedRows FieldRealization FixedAirInputs FixedColumnGeometry
open SparsePublicTable (Row profileRows traceDomain position)
attribute [local instance] Semiring.natCast
noncomputable section
set_option maxRecDepth 8192
set_option maxHeartbeats 350000

private theorem found {F : Type} [DecidableEq F] (x : F) (rs : List (SparsePublicTable.Row F)) (cells) :
    SparsePublicTable.lookup x rs = some cells → (⟨x,cells⟩ : SparsePublicTable.Row F) ∈ rs := by
  induction rs with
  | nil => simp [SparsePublicTable.lookup]
  | cons r rs ih =>
    rw [SparsePublicTable.lookup]
    split
    next eq =>
      intro h
      cases r
      simp_all
    next => exact fun h => List.mem_cons_of_mem _ (ih h)

private theorem miss {F : Type} [DecidableEq F] (x : F) (rs : List (SparsePublicTable.Row F)) :
    SparsePublicTable.lookup x rs = none → ∀ r ∈ rs, x ≠ r.point := by
  induction rs with
  | nil => simp
  | cons r rs ih =>
    rw [SparsePublicTable.lookup]
    split
    next => simp
    next ne =>
      intro h t mem
      rcases List.mem_cons.mp mem with rfl | ht
      · exact ne
      · exact ih h _ ht

private theorem order (a : Nat) : ((rotation : Base)^a)^65536 = 1 := by
  rw [Algebra.Terminal.swapPowers]
  have h : (rotation : Base)^65536 = 1 := (traceDomain Base).order
  rw [h, Semiring.one_pow]

private theorem position_lt (i : Fin 704) : position i.val < 65536 := by
  have hi := i.isLt
  unfold position
  dsimp only
  repeat' split
  all_goals omega

private theorem unlisted (s : Statement) {a : Nat} (ha : a < 65536)
    (absent : a ∉ addresses) (j : Nat) : value s a j = 0 := by
  have h : (observed s a j).isSome ≠ true :=
    fun ok => absent ((retained_exactly s a j).mp ok)
  have empty : flags s (a/512) (a%512) = [] := by
    apply Classical.byContradiction
    intro present
    rw [observed_value,if_pos ⟨by omega,present⟩] at h
    exact h rfl
  have nz : a ≠ 0 := by
    intro e
    rw [e,flags,if_pos (by decide)] at empty
    contradiction
  have mid : a ≠ 32768 := by
    intro e
    rw [e,flags,if_pos (by decide)] at empty
    contradiction
  simp [value,nz,mid,empty]

private theorem sparse_base (s : Checked) {a : Nat} (ha : a < 65536) (j : Fin 49) :
    SparsePublicTable.table 65536 (profileRows (rows Base s)) ((rotation : Base)^a) j =
      (value s.statement a j.val : Base) := by
  rw [SparsePublicTable.table]
  cases eq : SparsePublicTable.lookup ((rotation : Base)^a) (profileRows (rows Base s)) with
  | some f =>
    have yes := found _ _ _ eq
    unfold profileRows at yes
    obtain ⟨i,hi⟩ := List.mem_ofFn.mp yes
    have p : position i.val = a :=
      (traceDomain Base).distinct _ _ (position_lt i) ha (congrArg SparsePublicTable.Row.point hi)
    have cells : rows Base s i = f := congrArg SparsePublicTable.Row.cell hi
    change f j = _
    rw [← cells,rows,p]
  | none =>
    have absent : a ∉ addresses := by
      intro mem
      rw [generated_positions] at mem
      obtain ⟨i,hi,eqi⟩ := List.mem_map.mp mem
      let r : Fin 704 := ⟨i,List.mem_range.mp hi⟩
      have absent := miss _ _ eq
      unfold profileRows at absent
      have ne := absent _ (List.mem_ofFn.mpr ⟨r,rfl⟩)
      apply ne
      change (rotation : Base)^a = rotation^(position i)
      rw [eqi]
    simp only [order,AddCommGroup.sub_self, true_or, if_true, unlisted _ ha absent,
      Semiring.natCast_zero]

private theorem mapNat (v : Verifier.Profile Base Extension) (n : Nat) :
    v.m.apply (n : Base) = (n : Extension) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero, v.m.zero] <;> rfl
  | succ n ih => simp only [Semiring.natCast_succ,v.m.add,ih,v.m.one]

def fixed (v : Verifier.Profile Base Extension) (s : Statement) (a : Nat) :=
  StatementVerifier.inputs v s (v.m.apply ((rotation : Base)^a))

theorem sparse (v : Verifier.Profile Base Extension) (s : Checked) {a : Nat}
    (ha : a < 65536) (j : Fin 49) :
    (fixed v s.statement a).sparse j = (value s.statement a j.val : Extension) := by
  unfold fixed StatementVerifier.inputs
  rw [StatementVerifier.written]
  obtain ⟨_,roots,unique⟩ := SparsePublicTable.profile_geometry (rows Base s)
  simp only [verifier]
  rw [SparsePublicTable.table_map v.m (n := 65536) (by decide) (traceDomain Base).inverseExists
    _ _ _ roots unique, sparse_base s ha j, mapNat]

theorem phases (v : Verifier.Profile Base Extension) (s : Statement) (a : Nat) (i : Fin 512) :
    (fixed v s a).phases i = if i.val = a%512 then 1 else 0 := by
  unfold fixed StatementVerifier.inputs
  simp only [verifier, ← phase_map, physical_phase a i.val i.isLt]
  split <;> first | exact v.m.zero | exact v.m.one

private theorem last_zero {A : Type} [OfNat A 0]
    {l : Fin 597 → A} {e : Fin 83 → A} {t : Fin 243 → A}
    (zero : ∀ y ∈ AirEvaluator.ordered l e t, y = 0) (i : Fin 243) : t i = 0 :=
  zero _ (List.mem_append_right _ (List.mem_ofFn.mpr ⟨i,rfl⟩))

private theorem at_slot {p : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    {s : AirEvaluator.Statement} {f : AirEvaluator.Inputs Extension}
    {cur next : Fin 301 → Extension}
    (zero : ∀ y ∈ ConcreteAir.evaluate p sheet s f cur next, y = 0) (i : Fin 243) :
    AirEvaluator.interpret f (AirEvaluator.reconstruct cur f.publicCurrent)
      (AirEvaluator.reconstruct next f.publicNext) (AirEvaluator.smtExpr s i) = 0 := by
  unfold ConcreteAir.evaluate at zero
  exact last_zero zero i

private theorem advance {B K : Type} [Field B] [Field K]
    (m : OpeningPrivacy.Map B K) (r : B) (a : Nat) :
    m.apply (r^(a+1)) = m.apply r * m.apply (r^a) := by
  rw [Semiring.pow_succ,m.mul,CommSemiring.mul_comm]

private theorem rotated (v : Verifier.Profile Base Extension) :
    v.m.apply (rotation : Base) = (rotation : Extension) :=
  (OpeningPrivacy.mapPow v.m (Geometry.initialRoot:Base) 128).trans
    (congrArg (fun x : Extension => x^128) (mapNat v Geometry.initialRoot))

private theorem successor (v : Verifier.Profile Base Extension) (s : Statement) (a : Nat) :
    (fixed v s (a+1)).publicCurrent = (fixed v s a).publicNext := by
  unfold fixed StatementVerifier.inputs
  simp only [verifier]
  rw [advance,rotated]

/-- The original 301 columns, before the fixed public columns are inserted. -/
abbrev Columns := Extension → Fin 301 → Extension

def Witness (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n)
    (sheet : ConcreteAir.Sheet) (s : Statement) (r : Columns) : Prop :=
  (∀ x : Base, ∀ i, ∃ b, v.m.apply b = r (v.m.apply x) i) ∧
  ∀ x : Base, x^65536 = 1 →
    ∀ y ∈ ConcreteAir.evaluate p sheet s.roots (StatementVerifier.inputs v s (v.m.apply x))
      (r (v.m.apply x)) (r (v.m.apply (rotation : Base)*v.m.apply x)), y = 0

def project (v : Verifier.Profile Base Extension) (s : Statement) (r : Columns) : Trace :=
  fun a => AirEvaluator.reconstruct (r (v.m.apply ((rotation : Base)^a)))
    (fixed v s a).publicCurrent

theorem witness_iff (v : Verifier.Profile Base Extension) (p : AirEvaluator.Program n)
    (sheet : ConcreteAir.Sheet) (s : Statement) :
    ConcreteAir.Pointwise v p sheet s ↔ ∃ r, Witness v p sheet s r := Iff.rfl

/-- Keep the submitted witness fixed. Every next-row operand is the
projection of this very witness at the next physical position. -/
theorem all_runs {v : Verifier.Profile Base Extension} {s : Checked}
    {p : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet} {r : Columns}
    (h : Witness v p sheet s.statement r) :
    Nonempty (Run s.statement (project v s.statement r)) := by
  refine ⟨⟨fixed v s.statement, fun {_} ha => sparse v s ha, phases v s.statement, ?_⟩⟩
  intro a _ i
  dsimp only [project]
  rw [successor,advance]
  exact at_slot (h.2 _ (order a)) i

theorem physical {v : Verifier.Profile Base Extension} {s : Checked}
    {p : AirEvaluator.Program n} {sheet : ConcreteAir.Sheet}
    (accepted : ConcreteAir.Pointwise v p sheet s.statement) : ∃ w, Nonempty (Run s.statement w) := by
  obtain ⟨r,h⟩ := (witness_iff ..).mp accepted
  exact ⟨_,all_runs (s := s) h⟩

end
end Fastpq.Security.LedgerRows
