import Iroha.Isi.Runtime.Common

/-! SetParameter carrying the reserved validator-committee command: a staked owner prepares the
credentials of a frozen committee attempt or admits its own seat. It never writes a parameter. The
transcript and seat proofs (`verify_progress`) and preparation identities are parameters. -/

namespace Iroha.Isi.Runtime.Committee

structure Credentials where
  session : Nat
  transcript : Nat
  rest : Nat
  deriving DecidableEq

/-- `ValidatorCommitteeTransitionV1`. -/
structure Transition where
  preparation : Nat
  committee : List Nat
  credentials : Option Credentials
  /-- Admitted seat indices with their readiness proofs, sorted by seat. -/
  readiness : List (Nat × Nat)
  finished : Bool
  deriving DecidableEq

structure Validator where
  /-- The row is stored under its own lane and account. -/
  keyed : Bool
  lane : Nat
  owner : AccountId
  peer : Nat
  /-- Positive custody includes locked pending principal. A missing row projects to zero. -/
  held : Nat

structure State where
  height : Nat
  /-- First and last height of the current epoch authorization, when it is readable. -/
  authorization : Option (Nat × Nat)
  transitions : Nat → Option Transition
  validators : List Validator
  /-- Beacon sessions: activated or retired already. -/
  beacons : Nat → Option Bool

structure Env where
  transitionId : Nat → Option Nat
  /-- `validate_against_preparing_authorization`. -/
  prepared : Nat → Nat × Nat → Bool
  /-- `verify_progress` of the whole updated attempt against the beacon table. -/
  progress : (Nat → Option Bool) → Transition → Bool

structure Command where
  target : Nat
  transition : Nat

def owns (s : State) (a : AccountId) (peer : Nat) : Bool :=
  s.validators.any fun v => v.keyed && v.lane == 0 && v.owner == a && v.peer == peer && v.held != 0

/-- `pending_committee_transition`. -/
def pending (e : Env) (c : Command) (s : State) : Guards :=
  [(s.authorization.isSome, .policy), ((s.transitions c.target).isSome, .notFound),
   ((s.transitions c.target).all (fun t => s.authorization.any (e.prepared t.preparation)), .policy),
   ((s.transitions c.target).all (fun t => e.transitionId t.preparation == some c.transition && !t.finished) &&
     s.authorization.any (fun x => decide (x.1 ≤ s.height) && decide (s.height < x.2)), .policy)]

def prepareGuards (e : Env) (a : AccountId) (c : Command) (k : Credentials) (s : State) : Guards :=
  pending e c s ++
  [((s.transitions c.target).all (fun t => t.credentials.isNone && t.readiness.isEmpty), .alreadyExists),
   (s.authorization.any (fun x => decide (s.height + 1 < x.2)), .policy),
   ((s.transitions c.target).all (fun t => t.committee.any (owns s a)), .unauthorized),
   ((s.beacons k.session).isSome, .notFound), (s.beacons k.session == some false, .policy),
   ((s.transitions c.target).all (fun t => e.progress s.beacons { t with credentials := some k }), .verification)]

def prepareAfter (c : Command) (k : Credentials) (s : State) : State :=
  { s with
    transitions := put s.transitions c.target ((s.transitions c.target).map fun t => { t with credentials := some k }) }

def prepareCredentials (e : Env) (a : AccountId) (c : Command) (k : Credentials) : Prog State Unit :=
  update (fun w => prepareGuards e a c k w.fam) (fun w => prepareAfter c k w.fam)

def insertSeat (x : Nat × Nat) (l : List (Nat × Nat)) : List (Nat × Nat) :=
  l.filter (fun y => decide (y.1 < x.1)) ++ x :: l.filter (fun y => decide (x.1 < y.1))

def seatGuards (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) (s : State) : Guards :=
  pending e c s ++
  [((s.transitions c.target).all (fun t => (t.committee[seat]?).isSome), .malformed),
   ((s.transitions c.target).all (fun t => (t.committee[seat]?).any (owns s a)), .unauthorized),
   ((s.transitions c.target).all (fun t => !t.readiness.any (fun r => r.1 == seat)), .alreadyExists),
   ((s.transitions c.target).all (fun t =>
      e.progress s.beacons { t with readiness := insertSeat (seat, proof) t.readiness }), .verification)]

def seatAfter (c : Command) (seat proof : Nat) (s : State) : State :=
  { s with
    transitions := put s.transitions c.target
      ((s.transitions c.target).map fun t => { t with readiness := insertSeat (seat, proof) t.readiness }) }

def admitSeat (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) : Prog State Unit :=
  update (fun w => seatGuards e a c seat proof w.fam) (fun w => seatAfter c seat proof w.fam)

theorem prepareCredentials_ok (e a c k) (w w' : World State) : (prepareCredentials e a c k).run w = .ok ((), w') ↔
    (∀ g ∈ prepareGuards e a c k w.fam, g.1 = true) ∧ w' = { w with fam := prepareAfter c k w.fam } := by
  rw [prepareCredentials, update_ok]
theorem admitSeat_ok (e a c seat proof) (w w' : World State) : (admitSeat e a c seat proof).run w = .ok ((), w') ↔
    (∀ g ∈ seatGuards e a c seat proof w.fam, g.1 = true) ∧ w' = { w with fam := seatAfter c seat proof w.fam } := by
  rw [admitSeat, update_ok]
theorem prepareCredentials_within (e a c k) : (prepareCredentials e a c k).Within Effects.tables := update_within _ _
theorem admitSeat_within (e a c seat proof) : (admitSeat e a c seat proof).Within Effects.tables := update_within _ _

theorem pending_found {e c} {s : State} (h : ∀ g ∈ pending e c s, g.1 = true) :
    ∃ t, s.transitions c.target = some t ∧ t.finished = false ∧ e.transitionId t.preparation = some c.transition := by
  simp only [pending, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true,
    Bool.and_eq_true] at h
  obtain ⟨_, h2, _, h4, _⟩ := h
  cases ht : s.transitions c.target with
  | none => simp [ht] at h2
  | some t =>
    simp only [ht, Option.all_some, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at h4
    exact ⟨t, rfl, h4.2, h4.1⟩

theorem owns_spec {s : State} {a : AccountId} {p : Nat} (h : owns s a p = true) :
    ∃ v ∈ s.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  simp only [owns, List.any_eq_true, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, ne_eq] at h
  obtain ⟨v, hv, ⟨⟨⟨⟨_, h0⟩, h1⟩, h2⟩, h3⟩⟩ := h
  exact ⟨v, hv, h0, h1, h2, h3⟩

/-- The credentials come from a staked owner of some target validator. -/
theorem prepareCredentials_authority {e a c k} {w w' : World State}
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) :
    ∃ t p, w.fam.transitions c.target = some t ∧ p ∈ t.committee ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  obtain ⟨g, _⟩ := (prepareCredentials_ok ..).1 h
  simp only [prepareGuards, List.forall_mem_append, List.forall_mem_cons] at g
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have o := g.2.2.2.1
  simp only [ht, Option.all_some, List.any_eq_true] at o
  obtain ⟨p, hp, hw⟩ := o
  exact ⟨t, p, ht, hp, owns_spec hw⟩

/-- The final response block is reserved for seats that observed the published credentials. -/
theorem prepareCredentials_response_block {e a c k} {w w' : World State}
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) :
    ∃ heights, w.fam.authorization = some heights ∧ w.fam.height + 1 < heights.2 := by
  obtain ⟨g, _⟩ := (prepareCredentials_ok ..).1 h
  simp only [prepareGuards, List.forall_mem_append, List.forall_mem_cons] at g
  simpa [Option.any_eq_true] using g.2.2.1

/-- A seat is admitted only by the staked owner of exactly that seat's validator. -/
theorem admitSeat_authority {e a c seat proof} {w w' : World State}
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) :
    ∃ t p, w.fam.transitions c.target = some t ∧ t.committee[seat]? = some p ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  obtain ⟨g, _⟩ := (admitSeat_ok ..).1 h
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have o := g.2.2.1
  simp only [ht, Option.all_some, Option.any_eq_true] at o
  obtain ⟨p, hp, hw⟩ := o
  exact ⟨t, p, ht, hp, owns_spec hw⟩

/-- Credentials of an attempt are written once. -/
theorem prepareCredentials_once {e a c k} {w w' : World State}
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) (b : AccountId) (d : Command) (k2 : Credentials)
    (same : d.target = c.target) (w2 : World State) : (prepareCredentials e b d k2).run w' ≠ .ok ((), w2) := by
  obtain ⟨g, rfl⟩ := (prepareCredentials_ok ..).1 h
  intro h2
  obtain ⟨g2, _⟩ := (prepareCredentials_ok ..).1 h2
  simp only [prepareGuards, List.forall_mem_append, List.forall_mem_cons] at g g2
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have q := g2.2.1
  simp [prepareAfter, same, ht] at q

/-- A seat's readiness is recorded once per attempt, so no seat counts twice. -/
theorem admitSeat_once {e a c seat proof} {w w' : World State}
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) (b : AccountId) (d : Command) (p2 : Nat)
    (same : d.target = c.target) (w2 : World State) : (admitSeat e b d seat p2).run w' ≠ .ok ((), w2) := by
  obtain ⟨g, rfl⟩ := (admitSeat_ok ..).1 h
  intro h2
  obtain ⟨g2, _⟩ := (admitSeat_ok ..).1 h2
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g g2
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have q := g2.2.2.2.1
  simp [seatAfter, same, ht, insertSeat] at q

def Sorted : List (Nat × Nat) → Prop
  | [] => True
  | x :: l => (∀ y ∈ l, x.1 < y.1) ∧ Sorted l

theorem sorted_filter {p : Nat × Nat → Bool} {l : List (Nat × Nat)} (h : Sorted l) : Sorted (l.filter p) := by
  induction l with
  | nil => exact trivial
  | cons a l ih =>
    simp only [List.filter_cons]
    split
    · exact ⟨fun b hb => h.1 b (List.mem_filter.1 hb).1, ih h.2⟩
    · exact ih h.2

theorem sorted_append {l m : List (Nat × Nat)} (hl : Sorted l) (hm : Sorted m)
    (lt : ∀ x ∈ l, ∀ y ∈ m, x.1 < y.1) : Sorted (l ++ m) := by
  induction l with
  | nil => exact hm
  | cons a l ih =>
    refine ⟨?_, ih hl.2 (fun x hx => lt x (List.mem_cons_of_mem _ hx))⟩
    intro b hb
    rcases List.mem_append.1 hb with hb | hb
    · exact hl.1 b hb
    · exact lt a List.mem_cons_self b hb

theorem insertSeat_sorted {x : Nat × Nat} {l : List (Nat × Nat)} (h : Sorted l) : Sorted (insertSeat x l) := by
  refine sorted_append (sorted_filter h) ⟨?_, sorted_filter h⟩ ?_
  · intro b hb; simpa using (List.mem_filter.1 hb).2
  · intro a ha y hy
    have ha' : a.1 < x.1 := by simpa using (List.mem_filter.1 ha).2
    rcases List.mem_cons.1 hy with rfl | hy
    · exact ha'
    · have : x.1 < y.1 := by simpa using (List.mem_filter.1 hy).2
      omega

inductive Step (e : Env) : World State → World State → Prop
  | prepare {w w' a c k} : (prepareCredentials e a c k).run w = .ok ((), w') → Step e w w'
  | seat {w w' a c i p} : (admitSeat e a c i p).run w = .ok ((), w') → Step e w w'
  /-- Boundaries freeze new attempts (with no seats) and finish old ones. -/
  | other {w : World State} {t} : (∀ i x, t.transitions i = some x → x.readiness = [] ∨
      ∃ y, w.fam.transitions i = some y ∧ x.readiness = y.readiness) → Step e w { w with fam := t }

/-- Seats of every attempt are strictly sorted: each seat is counted once. -/
def Counted (s : State) : Prop := ∀ i t, s.transitions i = some t → Sorted t.readiness

theorem step_counted {e : Env} {w w' : World State} (u : Counted w.fam) (st : Step e w w') : Counted w'.fam := by
  cases st with
  | @prepare w' a c k h =>
    obtain ⟨_, rfl⟩ := (prepareCredentials_ok ..).1 h
    intro i t ht
    have ht' : put w.fam.transitions c.target _ i = some t := ht
    by_cases e1 : i = c.target
    · subst e1
      rw [put_self, Option.map_eq_some_iff] at ht'
      obtain ⟨t0, h0, rfl⟩ := ht'
      exact (u c.target t0 h0 : Sorted t0.readiness)
    · rw [put_ne e1] at ht'; exact u _ _ ht'
  | @seat w' a c j p h =>
    obtain ⟨_, rfl⟩ := (admitSeat_ok ..).1 h
    intro i t ht
    have ht' : put w.fam.transitions c.target _ i = some t := ht
    by_cases e1 : i = c.target
    · subst e1
      rw [put_self, Option.map_eq_some_iff] at ht'
      obtain ⟨t0, h0, rfl⟩ := ht'
      exact insertSeat_sorted (u _ _ h0)
    · rw [put_ne e1] at ht'; exact u _ _ ht'
  | other h =>
    intro i t ht
    rcases h i t ht with q | ⟨y, hy, q⟩
    · rw [q]; trivial
    · rw [q]; exact u _ _ hy

theorem reach_counted {e : Env} {w w' : World State} (h : Reach (Step e) w w') (u : Counted w.fam) : Counted w'.fam :=
  h.invariant (P := fun w => Counted w.fam) step_counted u

theorem prepareCredentials_counted {e a c k} {w w' : World State} (u : Counted w.fam)
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) : Counted w'.fam := step_counted u (.prepare h)
theorem admitSeat_counted {e a c seat proof} {w w' : World State} (u : Counted w.fam)
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) : Counted w'.fam := step_counted u (.seat h)

isi "iroha.set_parameter" / "Custom.ValidatorCommittee.PrepareCredentials" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn apply_validator_committee_operation(",
    "crates/iroha_core/src/state/validator_committee.rs::fn credential_window_open(",
    "crates/iroha_core/src/state/validator_committee.rs::fn pending_committee_transition(",
    "crates/iroha_core/src/state/validator_committee.rs::fn owns_validator("]
  model := prepareCredentials
  characterization := [prepareCredentials_ok]
  effects := [prepareCredentials_within]
  authority := [prepareCredentials_authority]
  invariant := [prepareCredentials_once, prepareCredentials_counted, prepareCredentials_response_block]

isi "iroha.set_parameter" / "Custom.ValidatorCommittee.AdmitSeat" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn apply_validator_committee_operation(",
    "crates/iroha_core/src/state/validator_committee.rs::fn pending_committee_transition(",
    "crates/iroha_core/src/state/validator_committee.rs::fn owns_validator("]
  model := admitSeat
  characterization := [admitSeat_ok]
  effects := [admitSeat_within]
  authority := [admitSeat_authority]
  invariant := [admitSeat_once, admitSeat_counted]

end Iroha.Isi.Runtime.Committee
