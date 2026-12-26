import Fastpq.Security.RawLayouts

/-! Appendix C.5. A classical record in a purified state. Every supported
coordinate carries the same reported history or the failure symbol.
Workspace coordinates can retain different amplitudes. Their squares sum
to one, so every Boolean test reads the classical record exactly. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawOperations
open Std Lean.Grind Hybrid RawExperiment RawExecution AdaptiveReplies QuerySampler
noncomputable section
variable {R H Ω S Y C : Type} [CommRing R] {ys : List Y} {f : Frame R C ys}
  {head n tail : Nat} {i : Fin n} {c : C} {a : Basis S f}

/-- The six local gate conditions before selecting a decision predicate. -/
structure Path (a : Basis S f) (p : Stream Ω S) (head : Nat) (i : Fin n)
    (tail : Nat) (u : Ω) (c : C) : Prop where
  initial : a.pre 0 (p.initial u) = f.front.prepare.gate.run (fun _ => 1)
  earlier : ∀ j, j < head → ∀ s,
    a.pre (j+1) (p.first.gate j true u s) =
      (f.front.earlier j).gate.run (a.pre j s)
  before : ∀ j, j < i.val → ∀ s,
    a.pre (head+(j+1)) (p.body.gate j true u s) =
      (f.front.localGate j).gate.run (a.pre (head+j) s)
  edit : ∀ b s, a.post (i.val+1) (p.body.gate i b u s) =
    f.action b c (a.pre (head+i.val) s)
  after : ∀ j, i.val < j → j < n → ∀ s,
    a.post (j+1) (p.body.gate j false u s) =
      (f.back.localGate c j).gate.run (a.post j s)
  later : ∀ j, j < tail → ∀ s,
    a.post (n+(j+1)) (p.last.gate j false u s) =
      (f.back.later c j).gate.run (a.post (n+j) s)

/-- A classical outcome is definite in each sample. The register may
remain in superposition over unobserved coordinates of that outcome. -/
structure Projector (a : Basis S f) (n tail : Nat) (c : C)
    (label : Y → Option H) (reported : S → Option H) : Prop where
  unit : ∀ s, mass f.output (a.post (n+tail) s) = 1
  support : ∀ s, ∀ y ∈ ys, a.read n tail c s y ≠ 0 → label y = reported s

variable {label : Y → Option H} {reported : S → Option H}

/-- The last matrix need only have zero entries between different
classical records. State normalization is inherited from preparation
at a unit coordinate. No equation on a measured probability is assumed. -/
theorem Projector.ofColumns (prepare : S → Matrix R [()] f.output)
    (state : ∀ s, a.post (n+tail) s = (prepare s).gate.run (fun _ => 1))
    (record : f.After → Option H)
    (valid : ∀ s, ∀ x ∈ f.output, a.post (n+tail) s x ≠ 0 → record x = reported s)
    (copy : ∀ y ∈ ys, ∀ x ∈ f.output,
      (f.back.finish c).entries y x ≠ 0 → label y = record x) :
    Projector a n tail c label reported where
  unit s := by
    rw [state,Evolution.norm]
    simp only [mass,total]
    grind only
  support s y hy live := by
    apply Classical.byContradiction
    intro diff
    apply live
    change total f.output (fun x =>
      (f.back.finish c).entries y x * a.post (n+tail) s x) = 0
    have zero (xs : List f.After) : total xs (fun _ => (0:R)) = 0 := by
      induction xs <;> simp only [total, *,AddCommMonoid.zero_add]
    apply Eq.trans _ (zero f.output)
    apply Workspace.sum_equal
    intro x hx
    by_cases hz : a.post (n+tail) s x = 0
    · rw [hz,Semiring.mul_zero]
    have entry : (f.back.finish c).entries y x = 0 := Classical.byContradiction fun ne =>
      diff ((copy y hy x hx ne).trans (valid s x hx hz))
    rw [entry,Semiring.zero_mul]

/-- The test can accept or reject failure. Distinct workspace amplitudes
with the same classical record are added as squared magnitudes. -/
theorem Projector.measure (ok : Projector a n tail c label reported)
    (test : Option H → Bool) (s : S) :
    mark R (test (reported s)) = prob ys (fun y => test (label y)) (a.read n tail c s) := by
  have unit : mass ys (a.read n tail c s) = 1 := by
    rw [Basis.read,Evolution.norm,ok.unit]
  calc
    _ = mark R (test (reported s)) * mass ys (a.read n tail c s) := by
      rw [unit,Semiring.mul_one]
    _ = _ := by
      rw [mass,← total_mul,prob]
      apply Workspace.sum_equal
      intro y hy
      by_cases live : a.read n tail c s y = 0
      · rw [live]
        split <;> grind only
      rw [ok.support s y hy live]
      unfold mark
      split <;> grind only

variable {J B K : Type} [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K]
  (p : Public B K R H) (z : Run p.Index J S K) (u : Sample p.Index J)

/-- Failure stays distinct from every public history. The one-sided
experiment in SuccessTests ignores it on the real side. -/
def outcome (s : S) : Option H :=
  (z.report u s).2.map (p.respond u.1.1 (z.report u s).1)

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem Projector.observe (ok : Projector a n tail c label (outcome p z u))
    (test : H → Bool) (s : S) :
    RawExecution.observe (successEvent p test) z u s =
      prob ys (fun y => (label y).elim false test) (a.read n tail c s) := by
  rw [← ok.measure (fun x => x.elim false test)]
  change MaskLawEndpoint.success (successEvent p test) u.1.1 (z.report u s) +
    (if failed u.1 then (0:R) else 0) = _
  rw [ite_self,Semiring.add_zero]
  unfold MaskLawEndpoint.success outcome
  cases (z.report u s).2 <;> rfl

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem Projector.steps {stream : Stream (Sample p.Index J) S}
    (ok : Projector a n tail c label (outcome p z u))
    (path : Path a stream head i tail u c) (test : H → Bool) :
    Steps a stream (RawExecution.observe (successEvent p test) z)
      (fun y => (label y).elim false test) head i tail u c :=
  ⟨path.initial,path.earlier,path.before,path.edit,path.after,path.later,
    ok.observe p z u test⟩

variable {p z u} {d : Law R (Sample p.Index J)} {stream : Stream (Sample p.Index J) S}
  {comparison : Comparison R}
  {frames : ∀ y, Frame R (comparison.edit y).Coin (comparison.edit y).ys}

/-- A single output labelling can be checked independently of the event
tested by an adaptive continuation. -/
structure Recorded (p : Public B K R H) (z : Run p.Index J S K)
    (d : Law R (Sample p.Index J)) (stream : Stream (Sample p.Index J) S)
    (head : Nat) (i : Fin n) (tail : Nat) (comparison : Comparison R)
    (frames : ∀ y, Frame R (comparison.edit y).Coin (comparison.edit y).ys) where
  layout : Layout d comparison
  basis : ∀ y, Sample p.Index J → Basis S (frames y)
  label : ∀ y, (comparison.edit y).Out → Option H
  path : ∀ y j, ∀ k ∈ (layout.rest y j).atoms,
    let v := layout.pack y j k
    Path (basis y v) stream head i tail v j
  projection : ∀ y j, ∀ k ∈ (layout.rest y j).atoms,
    let v := layout.pack y j k
    Projector (basis y v) n tail j (label y) (outcome p z v)

def Recorded.packed (r : Recorded p z d stream head i tail comparison frames)
    (test : H → Bool)
    (accept : ∀ y x, (comparison.edit y).accept x = (r.label y x).elim false test) :
    Packed d stream (RawExecution.observe (successEvent p test) z) head i tail comparison frames where
  layout := r.layout
  basis := r.basis
  steps y j k hk := by
    rw [funext (accept y)]
    exact (r.projection y j k hk).steps p z _ (r.path y j k hk) test

variable (e : HybridExample.Embedding R) (p : Public B K R H)
  (w : ∀ i, FixedAirInputs.Witness p.m (p.statement i))
  (extra : Law R J) (z : Run p.Index J S K) {q : Nat}

/-- One complete set of gates and outcome labels for a public history.
The false test in the types only selects the public parameters and
initial storage. Neither the sample law nor storage uses the test. -/
structure RecordedCircuit (q : Nat) where
  batches : Fin batchCount → BatchPlan R p.m q
  reads : Fin q → ReadPlan R B K
  swaps : ∀ i, Recorded p z (population e (successEvent p (fun _ => false)) extra)
    (first z) 0 i q (((batches i).batch i).comparison e p.sizes p.distinct)
    (fun y => ((batches i).operation y).frame)
  queries : ∀ i, Recorded p z (population e (successEvent p (fun _ => false)) extra)
    (last z) batchCount i 0 (((reads i).read i).reads.comparison e p.sizes)
    (fun y => ((reads i).operation y.1 y.2).frame y.2)
  storage : Storage (successEvent p (fun _ => false)) w z q

variable {e p w extra z}

set_option maxRecDepth 7000 in
/-- Relabel the final accepting coordinates. The layout, history,
matrix entries, and the prepared state remain unchanged. -/
def RecordedCircuit.layout (ok : RecordedCircuit e p w extra z q) (test : H → Bool) :
    LayoutCircuit e (successEvent p test) w extra z q where
  batches i := { ok.batches i with
    operation := fun y => { (ok.batches i).operation y with
      accept := fun x => ((ok.swaps i).label y x).elim false test } }
  reads i := { ok.reads i with
    operation := fun y t => { (ok.reads i).operation y t with
      accept := fun x => ((ok.queries i).label (y,t) x).elim false test } }
  swaps i :=
    let r := ok.swaps i
    let l := r.layout
    { layout := ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
      basis := r.basis
      steps := fun y j k hk => (r.projection y j k hk).steps p z _ (r.path y j k hk) test }
  queries i :=
    let r := ok.queries i
    let l := r.layout
    { layout := ⟨l.Noise,l.rest,l.pack,l.decode,l.inverse,l.cover,l.point⟩
      basis := r.basis
      steps := fun y j k hk => (r.projection y j k hk).steps p z _ (r.path y j k hk) test }
  storage := ⟨ok.storage.load,ok.storage.project,ok.storage.initialized,ok.storage.restore,
    ok.storage.swap,ok.storage.read,ok.storage.finish⟩

variable (e : HybridExample.Embedding R)

def RecordedTests (plans : H → Public B K R H) (runs : ∀ h, Producer (plans h) q) : Prop :=
  ∀ h, ∃ witness : ∀ i, FixedAirInputs.Witness (plans h).m ((plans h).statement i),
    Nonempty (RecordedCircuit e (plans h) witness (runs h).extra (runs h).run q)

theorem RecordedTests.layoutTests {plans : H → Public B K R H} {runs : ∀ h, Producer (plans h) q}
    (ok : RecordedTests e plans runs) : LayoutTests e plans runs := by
  intro h
  obtain ⟨witness,⟨circuit⟩⟩ := ok h
  exact ⟨witness,fun test => ⟨circuit.layout test⟩⟩

end
end Fastpq.Security.RawOperations
