import ParliamentUpgrade.SnapshotHeightSource

/-! The committed height bounds realized facts, including sealed pulse heights, stored
result rows, retained certificate rows and execution. Future pulses of pending elections
are permitted. The height ceiling concerns the block component of governance anchors. -/
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/restore.rs::pub(crate) fn validate_restored_height_v1(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn validate_cut(
-- Rust: crates/iroha_core/src/state/parliament_anonymous_tables.rs::pub(crate) fn latest_sccp_attempts(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/ballot_capacity.rs::pub(crate) fn validated_successor(

namespace ParliamentUpgrade.SnapshotHeight
open RestoreRust (Row)

private theorem opt_any {x : Option α} {f : α → Bool} :
    x.any f = false ↔ ∀ a ∈ x, f a = false := by cases x <;> simp

def ClosureBound (cut : Nat) (c : Closure) : Prop :=
  c.opening ≤ cut ∧ c.clock ≤ cut ∧ c.closed ≤ cut

def RowBound (cut : Nat) (r : Row) : Prop :=
  r.1.requestHeight ≤ cut ∧ r.1.pulseHeight ≤ cut ∧ r.1.height ≤ cut ∧
  match r.2 with
  | .finding .. => True
  | .ballot b => ClosureBound cut (.ofBallot b.record)

def GenerationBound (cut : Nat) (g : Generation) : Prop :=
  g.requested ≤ cut ∧ (∀ a ∈ g.drawnAt, g.slot ≤ cut ∧ a ≤ cut) ∧
    ∀ e ∈ g.elections, e.requested ≤ cut ∧ (g.drawnAt.isSome → e.pulse ≤ cut) ∧
      ∀ a ∈ e.closed, a ≤ cut

def BodyBound (cut : Nat) (b : Body) : Prop :=
  b.sealedAt ≤ cut ∧ b.requested ≤ cut ∧ b.pulse ≤ cut ∧
    (∀ a ∈ b.phases, a ≤ cut) ∧ ∀ a ∈ b.conclusion, a ≤ cut

def RejectionBound (cut : Nat) : Rejection → Prop
  | .ballot c | .confirmationCapacity c => ClosureBound cut c
  | .publicFinding h | .exhausted h | .requestLapsed h => h ≤ cut

structure Bounds (cut : Nat) (facts : Facts) (results : List Row) (certificate : Option (List Row)) : Prop where
  started : ∀ a ∈ facts.qualificationStart, a ≤ cut
  ended : ∀ a ∈ facts.qualificationEnd, a ≤ cut
  generations : ∀ g ∈ facts.generations, GenerationBound cut g
  bodies : ∀ b ∈ facts.bodies, BodyBound cut b
  results : ∀ row ∈ results, RowBound cut row
  rejection : ∀ r ∈ facts.rejection, RejectionBound cut r
  certificate : ∀ rows ∈ certificate, ∀ row ∈ rows, RowBound cut row
  execution : ∀ a ∈ facts.execution, a ≤ cut

private theorem closure_iff (h c) : futureClosure h c = false ↔ ClosureBound h c := by
  simp [futureClosure, future, ClosureBound, Bool.or_eq_false_iff, and_assoc]

private theorem row_iff (h r) : futureBinding h r = false ↔ RowBound h r := by
  rcases r with ⟨s, v⟩
  cases v <;> simp [futureBinding, RowBound, Bool.or_eq_false_iff, closure_iff, and_assoc]

private theorem generation_iff (h g) : futureGeneration h g = false ↔ GenerationBound h g := by
  rcases g with ⟨request, slot, status, es⟩
  cases status <;> simp [futureGeneration, GenerationBound, Generation.drawnAt, future, opt_any,
    List.any_eq_false, Bool.or_eq_false_iff, and_assoc]

private theorem body_iff (h b) : futureBody h b = false ↔ BodyBound h b := by
  simp [futureBody, BodyBound, future, opt_any, List.any_eq_false, Bool.or_eq_false_iff, and_assoc]

private theorem rejection_iff (h r) : futureRejection h r = false ↔ RejectionBound h r := by
  cases r <;> simp [futureRejection, RejectionBound, future, closure_iff]

/-- Complete success/refusal criterion for Core's committed-height check, including
elections whose pulses are booked but have not been consumed. -/
theorem validate_iff (cut facts results cert) :
    validate cut facts results cert = true ↔ Bounds cut facts results cert := by
  simp only [validate, Bool.not_eq_true', Bool.or_eq_false_iff, opt_any, List.any_eq_false, Bool.not_eq_true,
    body_iff, generation_iff, rejection_iff, row_iff, future, decide_eq_false_iff_not, Nat.not_lt]
  constructor
  · rintro ⟨⟨⟨⟨⟨⟨⟨start, stop⟩, gens⟩, bodies⟩, rs⟩, reject⟩, rows⟩, executed⟩
    exact ⟨start, stop, gens, bodies, rs, reject, rows, executed⟩
  · rintro ⟨start, stop, gens, bodies, rs, reject, rows, executed⟩
    exact ⟨⟨⟨⟨⟨⟨⟨start, stop⟩, gens⟩, bodies⟩, rs⟩, reject⟩, rows⟩, executed⟩

theorem certificate_rows {cut facts results rows} (ok : validate cut facts results (some rows) = true) :
    ∀ row ∈ rows, RowBound cut row := ((validate_iff ..).mp ok).certificate rows rfl

theorem result_rows {cut facts results cert} (ok : validate cut facts results cert = true) :
    ∀ row ∈ results, RowBound cut row := ((validate_iff ..).mp ok).results

/-- The World gate compares the map key before it runs the method on every attempt. -/
theorem cut_attempt {cut selected rest entries key a} (pass : validateCut cut selected rest entries = true)
    (mem : (key, a) ∈ entries) :
    key = a.id ∧ validate cut a.facts a.results a.certificate = true := by
  simp only [validateCut, Bool.and_eq_true] at pass
  simpa using List.all_eq_true.mp pass.1.2 _ mem

/-- A future pulse and slot on an undrawn generation can survive a committed cut.
Changing just the draw to a completed draw immediately activates the pulse bound. -/
theorem pending_pulse (cut pulse : Nat) (futurePulse : cut < pulse) :
    let pending : Generation := ⟨cut, pulse, .awaitingPulse, [⟨cut, pulse, none⟩]⟩
    futureGeneration cut pending = false ∧
      futureGeneration cut {pending with status := .drawn cut} = true := by
  simp [futureGeneration, Generation.drawnAt, futurePulse]

/-- A retained eligible count does not turn a pending pulse into a realized
event. Both the general and citizen draws activate exactly the same checks. -/
theorem assent_pulse (cut eligible request slot drawn : Nat) (es : List Election) :
    futureGeneration cut ⟨request, slot, .assentAwaitingPulse eligible, es⟩ =
      futureGeneration cut ⟨request, slot, .awaitingPulse, es⟩ ∧
    futureGeneration cut ⟨request, slot, .assentDrawn eligible drawn, es⟩ =
      futureGeneration cut ⟨request, slot, .drawn drawn, es⟩ := by
  exact ⟨rfl, rfl⟩

/-- All realized pulse heights in a citizen draw are within the restored cut. -/
theorem assent_bounds {cut facts results cert request slot eligible drawn es}
    (pass : validate cut facts results cert = true)
    (mem : ⟨request, slot, .assentDrawn eligible drawn, es⟩ ∈ facts.generations) :
    slot ≤ cut ∧ drawn ≤ cut ∧ ∀ e ∈ es, e.pulse ≤ cut := by
  have bound := ((validate_iff ..).mp pass).generations _ mem
  have draw := bound.2.1 drawn rfl
  exact ⟨draw.1, draw.2, fun e he => (bound.2.2 e he).2.1 rfl⟩

/-- The block recording a missed request is a realized rejection anchor. -/
theorem request_lapse_bound {cut facts results cert h}
    (pass : validate cut facts results cert = true) (lapsed : facts.rejection = some (.requestLapsed h)) :
    h ≤ cut := by
  exact ((validate_iff ..).mp pass).rejection (.requestLapsed h) lapsed

private theorem structural_all (cut network structural) (w : WorldChecks A) (entries) :
    ∀ cached boards, checkWorldAttempts cut network structural w entries cached boards = true →
      ∀ key a, (key, a) ∈ entries → structural network a = true := by
  induction entries with
  | nil => simp
  | cons pair tail ih =>
    obtain ⟨k, s⟩ := pair
    intro cached boards pass key a mem
    simp only [checkWorldAttempts, Bool.and_eq_true] at pass
    rcases List.mem_cons.mp mem with same | later
    · cases same
      exact pass.1
    · cases permit : authorize w network cut s cached with
      | none => simp [permit] at pass
      | some next =>
        have tailOk := pass.2
        simp only [permit, Option.any_some, Bool.and_eq_true] at tailOk
        exact ih _ _ tailOk.2 _ _ later

/-- Both the height check and the structural check ran on this exact attempt
under its World map key, using the network argument of the cut's validation. -/
theorem world_attempt {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts key a}
    (pass : validateWorldCut cut network heights structural w attempts = true)
    (mem : (key, a) ∈ attempts) :
    key = (heights a).id ∧
    validate cut (heights a).facts (heights a).results (heights a).certificate = true ∧
    structural network a = true := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  have checked := List.all_eq_true.mp pass.1.1.1.1.1.1.2 (key, a) mem
  simp only [Bool.and_eq_true, beq_iff_eq] at checked
  have both : (structural network a && w.retry attempts a) = true :=
    structural_all _ _ _ w attempts _ _ pass.2 key a mem
  simp only [Bool.and_eq_true] at both
  exact ⟨checked.1, checked.2, both.1⟩

/-- The due index fits the V1 ceiling and every registration names a distinct
representable input position. Authenticating its original is a history obligation. -/
theorem world_bounds {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts} (pass : validateWorldCut cut network heights structural w attempts = true) :
    w.due.length ≤ 16 ∧ (registrationSources w).Nodup ∧
    ∀ slot ∈ registrationSources w, slot.2 < 2^32 := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  constructor
  · exact of_decide_eq_true pass.1.1.1.1.1.1.1.2
  · simpa only [sourcePositionsAdmitted, Bool.and_eq_true, decide_eq_true_eq, List.all_eq_true]
      using pass.1.1.2

/-- A production row has a G3 owner. While pending, it also requires the
selected service and its handlers on the very cut being restored. -/
theorem world_production_support {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts key a}
    (pass : validateWorldCut cut network heights structural w attempts = true)
    (mem : (key, a) ∈ attempts) (prod : w.production a = true) :
    w.supportedKind a = true ∧ (w.terminal a = true ∨ w.productionSupport = true) := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  have checked := List.all_eq_true.mp pass.1.1.1.1.1.1.1.1.2 (key, a) mem
  simp only [Bool.and_eq_true] at checked
  simpa [prod] using checked.2

/-- The World loop only inserts proposers of nonterminal economic attempts.
A second such attempt by the same account would fail that insertion. -/
theorem world_open_proposers {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts} (pass : validateWorldCut cut network heights structural w attempts = true) :
    (openProposers w attempts).Nodup := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  exact of_decide_eq_true pass.1.1.1.1.1.1.1.1.1.2

/-- A successful cut cannot disregard the retained economic mandate gate. -/
theorem world_economic_admission {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts key a} (pass : validateWorldCut cut network heights structural w attempts = true)
    (mem : (key, a) ∈ attempts) : w.economicAdmission network attempts a = true := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  have checked := List.all_eq_true.mp pass.1.1.1.1.1.1.1.1.2 (key, a) mem
  exact (Bool.and_eq_true _ _ |>.mp checked).1

/-- Successful restoration checks the obligations of the installed family, the SCCP
proposal join and enactment receipts against exactly the attempts admitted at this cut.
Their native predicates are observations outside the height projection. -/
theorem world_owners {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts} (pass : validateWorldCut cut network heights structural w attempts = true) :
    (∀ has, w.installed = some has → has 0 = true → w.capacity attempts w.due = true) ∧
      w.sccpProposals network attempts = true ∧ w.enactments cut attempts w.receipts = true := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  obtain ⟨⟨capacity, proposals⟩, receipts⟩ := pass.1.1.1.1.2
  refine ⟨?_, proposals, receipts⟩
  intro has selected active
  simpa [selected, active] using capacity

/-- Successful restoration runs the retry check against this same cut. The native
lineage predicate itself is an observation outside the height projection. -/
theorem world_retry {A : Type} {cut network heights structural} {w : WorldChecks A}
    {attempts key a}
    (pass : validateWorldCut cut network heights structural w attempts = true)
    (mem : (key, a) ∈ attempts) : w.retry attempts a = true := by
  simp only [validateWorldCut, Bool.and_eq_true] at pass
  have both : (structural network a && w.retry attempts a) = true :=
    structural_all _ _ _ w attempts _ _ pass.2 key a mem
  simp only [Bool.and_eq_true] at both
  exact both.2

end ParliamentUpgrade.SnapshotHeight
