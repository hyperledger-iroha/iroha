import Sumeragi.Signer

/-! Source-level refinement of the §7.4 R4 resume calculation and the S2/S3
timeout fence. Each term supplies its Rust spelling and its interpretation on
u64 views. The source gate compares the rendered methods and guards with the
production bodies. Optional entries project only their own view, so nested
certificates and parent heights cannot contribute to the maximum. -/
namespace Sumeragi.SigningRefinement

abbrev View := Fin (2 ^ 64)

/-- The five optional outer record entries inspected in R4. -/
inductive Field where | proposal | prepare | timeout | lock | highTc
  deriving DecidableEq

structure Views where
  proposal : Option View
  prepare : Option View
  timeout : Option View
  lock : Option View
  highTc : Option View

private def Field.read (r : Views) : Field → Option View
  | .proposal => r.proposal
  | .prepare => r.prepare
  | .timeout => r.timeout
  | .lock => r.lock
  | .highTc => r.highTc

/-- A Rust view field, with an optional saturating successor. -/
private structure Projection where
  field : Field
  advance : Bool

private def maxView : Nat := 2^64 - 1

private def Projection.eval (p : Projection) (r : Views) : Option Nat :=
  (p.field.read r).map fun v => if p.advance then min maxView (v.val + 1) else v.val

private def Projection.rust (p : Projection) : String :=
  let (source, binder) := match p.field with
    | .proposal => ("self.proposal.as_ref()", "p")
    | .prepare => ("self.prepare", "v")
    | .timeout => ("self.timeout.as_ref()", "t")
    | .lock => ("self.lock.as_ref()", "qc")
    | .highTc => ("self.high_tc.as_ref()", "tc")
  let view := binder ++ ".view" ++ (if p.advance then ".saturating_add(1)" else "")
  source ++ ".map(|" ++ binder ++ "| " ++ view ++ ")"

private def timeoutProjection : Projection := ⟨.timeout, false⟩

private structure Maximum where
  inputs : List Projection
  fallback : View

private def resumeRule : Maximum where
  inputs := [⟨.proposal, false⟩, ⟨.prepare, false⟩, timeoutProjection, ⟨.lock, false⟩, ⟨.highTc, true⟩]
  fallback := 0

/-- Rust's flatten/max/unwrap_or(0) on the five optional contributions. -/
def resumeView (r : Views) : Nat :=
  ((resumeRule.inputs.filterMap (fun p => p.eval r)).max?).getD resumeRule.fallback.val

def timeoutView (r : Views) : Option Nat := timeoutProjection.eval r

/-- Full method tokens matched against `SafetyRecord::resume_view`. -/
def resumeViewRust : String :=
  "pub fn resume_view(&self) -> u64 { [" ++ String.intercalate "," (resumeRule.inputs.map Projection.rust) ++
    ",].into_iter().flatten().max().unwrap_or(" ++ toString resumeRule.fallback.val ++ ") }"

/-- Full method tokens matched against `SafetyRecord::timeout_view`. -/
def timeoutViewRust : String :=
  "pub fn timeout_view(&self) -> Option<u64> { " ++ timeoutProjection.rust ++ " }"

private theorem maximum_le (xs : List Nat) (bound : Nat) :
    xs.max?.getD 0 ≤ bound ↔ ∀ v ∈ xs, v ≤ bound := by
  cases h : xs.max? with
  | none => simp [List.max?_eq_none_iff.mp h]
  | some m => exact List.max?_le_iff h

/-- A candidate bounds every retained outer view and the capped successor of
the highest TC. The absence of a field imposes no obligation. -/
def Covers (r : Views) (bound : Nat) : Prop :=
  (∀ v, r.proposal = some v → v.val ≤ bound) ∧
  (∀ v, r.prepare = some v → v.val ≤ bound) ∧
  (∀ v, r.timeout = some v → v.val ≤ bound) ∧
  (∀ v, r.lock = some v → v.val ≤ bound) ∧
  (∀ v, r.highTc = some v → min (2^64 - 1) (v.val + 1) ≤ bound)

/-- The R4 return value is the *least* upper bound, for every combination of
u64 fields, empty records included. Both under- and over-advancement are excluded. -/
theorem resumeView_le_iff (r : Views) (bound : Nat) : resumeView r ≤ bound ↔ Covers r bound := by
  change ((resumeRule.inputs.filterMap (fun p => p.eval r)).max?).getD 0 ≤ bound ↔ _
  rw [maximum_le]
  simp [List.mem_filterMap, resumeRule, Projection.eval, timeoutProjection, Field.read, Covers, maxView]
  grind

theorem resumeView_fits (r : Views) : resumeView r < 2^64 := by
  have capped (v : View) : v.val ≤ 2^64 - 1 := by have := v.isLt; omega
  have h := (resumeView_le_iff r (2^64 - 1)).2
    ⟨fun v _ => capped v, fun v _ => capped v, fun v _ => capped v, fun v _ => capped v,
      fun _ _ => Nat.min_le_left ..⟩
  omega

/-- Strict and inclusive comparisons distinguish the boundary at the recorded
timeout. The normal-build guard uses the inclusive one at both voting sites. -/
private inductive FenceOrder where | strict | inclusive

private def FenceOrder.eval : FenceOrder → Nat → Nat → Bool
  | .strict, t, v => decide (t > v)
  | .inclusive, t, v => decide (t ≥ v)

private def FenceOrder.rust : FenceOrder → String
  | .strict => ">"
  | .inclusive => ">="

private def voteOrder := FenceOrder.inclusive

def voteFenced (recorded : Option Nat) (candidate : Nat) : Bool :=
  recorded.any fun t => voteOrder.eval t candidate

/-- The same early return at the start of both Prepare and Commit signing. -/
def voteFenceRust : String :=
  "#[cfg(not(sumeragi_mutation = \"MS4\"))] if self.timeout_view.is_some_and(|t| t " ++
    voteOrder.rust ++ " view) { return; }"

/-- The Rust guard admits exactly the candidate views admitted by the model's
timeout floor, including a record with no timeout and a timeout at view zero. -/
theorem voteFence_iff_floor (r : Views) (v : View) :
    voteFenced (timeoutView r) v.val = false ↔ Signer.rank (r.timeout.map Fin.val) ≤ v.val := by
  cases h : r.timeout with
  | none => simp [timeoutView, timeoutProjection, Projection.eval, Field.read, h, voteFenced, Signer.rank]
  | some t =>
    simp [timeoutView, timeoutProjection, Projection.eval, Field.read, h, voteFenced,
      voteOrder, FenceOrder.eval, Signer.rank]
    omega

/-- The computed R4 view never goes backwards. Its timeout fence remains closed
precisely when the selected maximum is itself the last timed-out view. -/
theorem resumedFence_iff_timedOut (r : Views) :
    voteFenced (timeoutView r) (resumeView r) = true ↔
      r.timeout.map Fin.val = some (resumeView r) := by
  cases h : r.timeout with
  | none => simp [h, timeoutView, timeoutProjection, Projection.eval, Field.read, voteFenced]
  | some t =>
    have floor := ((resumeView_le_iff r _).mp (Nat.le_refl _)).2.2.1 t h
    simp [h, timeoutView, timeoutProjection, Projection.eval, Field.read,
      voteFenced, voteOrder, FenceOrder.eval]
    omega

/-- The restart projection discharges the timeout part of the shared
`Signer.Allowed` premise for an original Prepare or Commit. The independent
Prepare reservation and Commit lock requirements remain explicit. -/
theorem restoredVoteGuards (r : Views) (s : Signer.Record) (v : View) (x : Value)
    (restored : s.voteFloor = Signer.rank (r.timeout.map Fin.val)) :
    (Signer.Allowed s (.prepare v.val x) ↔
      s.prepareFloor ≤ v.val ∧ voteFenced (timeoutView r) v.val = false) ∧
    (Signer.Allowed s (.commit v.val x) ↔
      voteFenced (timeoutView r) v.val = false ∧ s.lock = some (v.val, x)) := by
  simp [Signer.Allowed, restored, voteFence_iff_floor]

/-- A TC covering the timed-out view makes the computed resume view strictly
later and clears the fence whenever the TC has a representable successor. -/
theorem certifiedResumeOpens (r : Views) {t qc : View} (timeout : r.timeout = some t)
    (tc : r.highTc = some qc) (coversTimeout : t.val ≤ qc.val) (room : qc.val + 1 < 2^64) :
    voteFenced (timeoutView r) (resumeView r) = false := by
  have upper := ((resumeView_le_iff r _).mp (Nat.le_refl _)).2.2.2.2 qc tc
  have fits : qc.val + 1 ≤ 2^64 - 1 := by omega
  rw [Nat.min_eq_right fits] at upper
  simp [timeoutView, timeoutProjection, Projection.eval, Field.read, timeout, voteFenced,
    voteOrder, FenceOrder.eval]
  omega

/-- Saturation at the type boundary cannot wrap the fence and re-enable voting. -/
theorem maxTimeoutStaysFenced (r : Views) {t : View} (timeout : r.timeout = some t)
    (terminal : t.val = 2^64 - 1) (candidate : View) :
    voteFenced (timeoutView r) candidate.val = true := by
  have := candidate.isLt
  simp [timeoutView, timeoutProjection, Projection.eval, Field.read, timeout, voteFenced,
    voteOrder, FenceOrder.eval]
  omega

/-- At an equal view the strict variant would reopen the fence; the selected
production relation closes it. With no timeout even view zero can pass. -/
example : FenceOrder.strict.eval 0 0 = false ∧ voteFenced (some 0) 0 = true ∧
    voteFenced none 0 = false := by decide

/-- An empty record and a TC at the largest view exercise both ends of R4. -/
example : resumeView ⟨none, none, none, none, none⟩ = 0 ∧
    resumeView ⟨none, none, none, none, some ⟨2^64 - 1, by decide⟩⟩ = 2^64 - 1 := by decide

end Sumeragi.SigningRefinement
