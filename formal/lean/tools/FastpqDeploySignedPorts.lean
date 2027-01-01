import FastpqDeploySignedDeltas

/-! Match the submitted debit and credit transition bytes to the original
301 witness columns at the start of each fixed update. Each group of
eight cells holds a leaf digest computed from the key and a quantity
frame. The two occurrences stay separate even for a self-transfer. -/
namespace Fastpq.Security.DeploySignedPorts
open FieldRealization FixedColumnGeometry
open DeploySignedDeltas (Change Posted Matched)
open DeployLedgerExecution (Result)
open IteratorExecution (Request)
open AuthenticatedExecution (Evidence)
open LedgerRows (Columns Witness liftDigest)
set_option maxHeartbeats 500000
set_option maxRecDepth 8192

/-- Physical trace row at the start of the selected update. -/
def row (leg : Fin 2) := leg.val * 32768

def preColumn (j : Fin 8) : Fin 301 := ⟨269+j.val,by omega⟩
def postColumn (j : Fin 8) : Fin 301 := ⟨277+j.val,by omega⟩

private theorem offset (i : Fin 301) (h : 261 ≤ i.val) :
    (PublicColumns.committedIndex i).val = i.val + 41 := by
  have a : ¬ i.val < 32 := by omega
  have b : ¬ i.val < 49 := by omega
  have c : ¬ i.val < 261 := by omega
  simp only [PublicColumns.committedIndex,a,b,c,↓reduceIte]

/-- Scattering the 41 public cells places the two groups at full indices
310–317 and 318–325. This holds for arbitrary public and committed values. -/
theorem original {A : Type} (r : Fin 301 → A) (p : Fin 41 → A) (j : Fin 8) :
    AirEvaluator.reconstruct r p ⟨310+j.val,by omega⟩ = r (preColumn j) ∧
    AirEvaluator.reconstruct r p ⟨318+j.val,by omega⟩ = r (postColumn j) := by
  have a : PublicColumns.committedIndex (preColumn j) =
      (⟨310+j.val,by omega⟩ : Fin 342) := by
    apply Fin.ext
    rw [offset _ (by simp only [preColumn]; omega)]
    simp only [preColumn]
    omega
  have b : PublicColumns.committedIndex (postColumn j) =
      (⟨318+j.val,by omega⟩ : Fin 342) := by
    apply Fin.ext
    rw [offset _ (by simp only [postColumn]; omega)]
    simp only [postColumn]
    omega
  rw [← a,← b]
  simp only [AirEvaluator.reconstruct,PublicColumns.reconstruct,PublicColumns.committed_slot]
  exact ⟨rfl,rfl⟩

noncomputable def point (v : Verifier.Profile Base Extension) (leg : Fin 2) :=
  v.m.apply ((rotation : Base)^(row leg))

theorem point_injective (v : Verifier.Profile Base Extension) {a b : Fin 2}
    (same : point v a = point v b) : a = b := by
  have lt (i : Fin 2) : row i < 65536 := by unfold row; omega
  have h : row a = row b := (SparsePublicTable.traceDomain Base).distinct _ _
    (lt a) (lt b) (v.m.injective same)
  unfold row at h
  omega

/-- The original committed cells for one leg of the signed transfer. -/
structure Port (v : Verifier.Profile Base Extension) (cols : Columns)
    (leg : Fin 2) (x : Change) : Prop where
  separate : ∀ other, point v leg = point v other → leg = other
  words : ∀ j : Fin 8,
    cols (point v leg) (preColumn j) =
      liftDigest (TransitionRows.leaf x.row.key x.row.pre) j ∧
    cols (point v leg) (postColumn j) =
      liftDigest (TransitionRows.leaf x.row.key x.row.post) j

variable {v : Verifier.Profile Base Extension} {n : Nat} {p : AirEvaluator.Program n}
    {sheet : ConcreteAir.Sheet} {q : Request} {z : Result} {d : Evidence} {cols : Columns}

theorem port {leg : Fin 2} {x : Change} (posted : Posted q z leg x)
    (air : Witness v p sheet q.candidate.source.fixed.statement cols) : Port v cols leg x := by
  refine ⟨fun _ => point_injective v,?_⟩
  obtain ⟨run⟩ := LedgerRows.all_runs (s := q.candidate.source.fixed) air
  obtain ⟨prior,next⟩ := LedgerRows.leaves run leg
  rw [← posted.update] at prior next
  intro j
  let pub := (LedgerRows.fixed v q.candidate.source.fixed.statement (row leg)).publicCurrent
  obtain ⟨pre,post⟩ := original (cols (point v leg)) pub j
  exact ⟨pre.symm.trans (congrFun prior j),post.symm.trans (congrFun next j)⟩

def Bound (v : Verifier.Profile Base Extension) (q : Request) (z : Result)
    (d : Evidence) (cols : Columns) : Prop :=
  ∃ x, DeploySignedDeltas.read q.signedBytes (EffectFrame.payload q.data) q.ctx.ordinal.toNat =
    some x ∧ Matched q z d x ∧ Port v cols 0 x.debit ∧ Port v cols 1 x.credit

/-- Keep the very same decoded transaction, statement and witness for
both legs, including the intermediate balance of a self-transfer. -/
theorem bound (deltas : DeploySignedDeltas.Bound q z d)
    (air : Witness v p sheet q.candidate.source.fixed.statement cols) : Bound v q z d cols := by
  obtain ⟨x,read,matched⟩ := deltas
  exact ⟨x,read,matched,port matched.first air,port matched.second air⟩

#print axioms original
#print axioms point_injective
#print axioms port
#print axioms bound
end Fastpq.Security.DeploySignedPorts
