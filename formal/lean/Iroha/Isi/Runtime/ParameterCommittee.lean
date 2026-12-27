import Iroha.Isi.Runtime.Common

/-! SetParameter carrying the reserved validator-committee command: a staked owner prepares the
credentials of a frozen committee attempt or admits its own seat. The signed preparing epoch
selects threshold credentials or direct PQ acknowledgements. Neither writes a parameter.
Preparation validation and the transcript and seat proofs in `verify_progress` are parameters. -/

namespace Iroha.Isi.Runtime.Committee

/-- The committee command only distinguishes `PqV1` from the two threshold bindings. -/
inductive Protocol | threshold | pq deriving DecidableEq

structure Authorization where
  first : Nat
  last : Nat
  protocol : Protocol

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
  /-- Ordered threshold readiness proofs and direct PQ acknowledgements. -/
  readiness : List (Nat × Nat)
  pqReadiness : List (Nat × Nat)
  finished : Bool
  deriving DecidableEq

/-- `validate_readiness_policy` checks the original attempt, including an empty proof list. -/
def consistent (protocol : Protocol) (t : Transition) : Bool :=
  match protocol with
  | .threshold => t.pqReadiness.isEmpty
  | .pq => t.credentials.isNone && t.readiness.isEmpty

def proofs (protocol : Protocol) (t : Transition) : List (Nat × Nat) :=
  match protocol with
  | .threshold => t.readiness
  | .pq => t.pqReadiness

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
  /-- Signed epoch from `current_authority`, after reconciliation with the World schedule. -/
  authorization : Option Authorization
  transitions : Nat → Option Transition
  validators : List Validator
  /-- Beacon sessions: activated or retired already. -/
  beacons : Nat → Option Bool

structure Env where
  transitionId : Nat → Option Nat
  /-- `validate_against_preparing_authorization`, including validation of a PQ target. -/
  prepared : Nat → Authorization → Bool
  /-- `verify_progress` of the whole updated attempt against the beacon table. -/
  progress : (Nat → Option Bool) → Transition → Bool

structure Command where
  target : Nat
  transition : Nat

def owns (s : State) (a : AccountId) (peer : Nat) : Bool :=
  s.validators.any fun v => v.keyed && v.lane == 0 && v.owner == a && v.peer == peer && v.held != 0

/-- Check the command against the signed protocol before `pending_committee_transition`. -/
def pending (protocol : Protocol) (e : Env) (c : Command) (s : State) : Guards :=
  [(s.authorization.any (fun x => x.protocol == protocol), .policy),
   ((s.transitions c.target).isSome, .notFound),
   ((s.transitions c.target).all (fun t => s.authorization.any (e.prepared t.preparation)), .policy),
   ((s.transitions c.target).all (consistent protocol), .policy),
   ((s.transitions c.target).all (fun t => e.transitionId t.preparation == some c.transition && !t.finished) &&
     s.authorization.any (fun x => decide (x.first ≤ s.height) && decide (s.height < x.last)), .policy)]

def prepareGuards (e : Env) (a : AccountId) (c : Command) (k : Credentials) (s : State) : Guards :=
  pending .threshold e c s ++
  [((s.transitions c.target).all (fun t => t.credentials.isNone && t.readiness.isEmpty), .alreadyExists),
   (s.authorization.any (fun x => decide (s.height + 1 < x.last)), .policy),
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

def recordSeat (protocol : Protocol) (seat proof : Nat) (t : Transition) : Transition :=
  match protocol with
  | .threshold => { t with readiness := insertSeat (seat, proof) t.readiness }
  | .pq => { t with pqReadiness := insertSeat (seat, proof) t.pqReadiness }

/-- PQ freezes before any honest opening. Rust checks both the addition and the deadline. -/
def beforeFreeze (protocol : Protocol) (s : State) : Bool :=
  match protocol with
  | .threshold => true
  | .pq => decide (s.height + 2 ≤ u64Max) && s.authorization.any (fun x => decide (s.height + 2 ≤ x.last))

def seatGuards (protocol : Protocol) (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) (s : State) : Guards :=
  pending protocol e c s ++
  [((s.transitions c.target).all (fun t => (t.committee[seat]?).isSome), .malformed),
   ((s.transitions c.target).all (fun t => (t.committee[seat]?).any (owns s a)), .unauthorized),
   (beforeFreeze protocol s, .policy),
   ((s.transitions c.target).all (fun t => !(proofs protocol t).any (fun r => r.1 == seat)), .alreadyExists),
   -- Transition validation requires a transcript for each threshold proof.
   ((s.transitions c.target).all (fun t => protocol == .pq || t.credentials.isSome), .verification),
   ((s.transitions c.target).all (fun t =>
      e.progress s.beacons (recordSeat protocol seat proof t)), .verification)]

def seatAfter (protocol : Protocol) (c : Command) (seat proof : Nat) (s : State) : State :=
  { s with
    transitions := put s.transitions c.target
      ((s.transitions c.target).map (recordSeat protocol seat proof)) }

def admit (protocol : Protocol) (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) : Prog State Unit :=
  update (fun w => seatGuards protocol e a c seat proof w.fam) (fun w => seatAfter protocol c seat proof w.fam)

def admitSeat (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) : Prog State Unit :=
  admit .threshold e a c seat proof

def admitPqSeat (e : Env) (a : AccountId) (c : Command) (seat proof : Nat) : Prog State Unit :=
  admit .pq e a c seat proof

theorem prepareCredentials_ok (e a c k) (w w' : World State) : (prepareCredentials e a c k).run w = .ok ((), w') ↔
    (∀ g ∈ prepareGuards e a c k w.fam, g.1 = true) ∧ w' = { w with fam := prepareAfter c k w.fam } := by
  rw [prepareCredentials, update_ok]
theorem admit_ok (mode e a c seat proof) (w w' : World State) : (admit mode e a c seat proof).run w = .ok ((), w') ↔
    (∀ g ∈ seatGuards mode e a c seat proof w.fam, g.1 = true) ∧ w' = { w with fam := seatAfter mode c seat proof w.fam } := by
  rw [admit, update_ok]
theorem admitSeat_ok (e a c seat proof) (w w' : World State) : (admitSeat e a c seat proof).run w = .ok ((), w') ↔
    (∀ g ∈ seatGuards .threshold e a c seat proof w.fam, g.1 = true) ∧
    w' = { w with fam := seatAfter .threshold c seat proof w.fam } := admit_ok ..
theorem admitPqSeat_ok (e a c seat proof) (w w' : World State) : (admitPqSeat e a c seat proof).run w = .ok ((), w') ↔
    (∀ g ∈ seatGuards .pq e a c seat proof w.fam, g.1 = true) ∧
    w' = { w with fam := seatAfter .pq c seat proof w.fam } := admit_ok ..
theorem prepareCredentials_within (e a c k) : (prepareCredentials e a c k).Within Effects.tables := update_within _ _
theorem admitSeat_within (e a c seat proof) : (admitSeat e a c seat proof).Within Effects.tables := update_within _ _
theorem admitPqSeat_within (e a c seat proof) : (admitPqSeat e a c seat proof).Within Effects.tables := update_within _ _

theorem pending_found {mode e c} {s : State} (h : ∀ g ∈ pending mode e c s, g.1 = true) :
    ∃ t, s.transitions c.target = some t ∧ t.finished = false ∧ e.transitionId t.preparation = some c.transition := by
  simp only [pending, List.forall_mem_cons, List.not_mem_nil, false_implies, implies_true, and_true,
    Bool.and_eq_true] at h
  obtain ⟨_, h2, _, _, h4, _⟩ := h
  cases ht : s.transitions c.target with
  | none => simp [ht] at h2
  | some t =>
    simp only [ht, Option.all_some, Bool.and_eq_true, beq_iff_eq, Bool.not_eq_true'] at h4
    exact ⟨t, rfl, h4.2, h4.1⟩

theorem pending_policy {mode e c} {s : State} (h : ∀ g ∈ pending mode e c s, g.1 = true) :
    (∃ auth, s.authorization = some auth ∧ auth.protocol = mode) ∧
    (∀ t, s.transitions c.target = some t → consistent mode t = true) := by
  simp only [pending, List.forall_mem_cons, Option.any_eq_true, Option.all_eq_true, beq_iff_eq] at h
  exact ⟨h.1, h.2.2.2.1⟩

theorem owns_spec {s : State} {a : AccountId} {p : Nat} (h : owns s a p = true) :
    ∃ v ∈ s.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  simp only [owns, List.any_eq_true, Bool.and_eq_true, beq_iff_eq, bne_iff_ne, ne_eq] at h
  obtain ⟨v, hv, ⟨⟨⟨⟨_, h0⟩, h1⟩, h2⟩, h3⟩⟩ := h
  exact ⟨v, hv, h0, h1, h2, h3⟩

/-- The credentials come from a staked owner of some target validator. -/
theorem prepareCredentials_authority {e a c k} {w w' : World State}
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) :
    (∃ auth, w.fam.authorization = some auth ∧ auth.protocol = .threshold) ∧
    ∃ t p, w.fam.transitions c.target = some t ∧ t.pqReadiness = [] ∧ p ∈ t.committee ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  obtain ⟨g, _⟩ := (prepareCredentials_ok ..).1 h
  simp only [prepareGuards, List.forall_mem_append, List.forall_mem_cons] at g
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have o := g.2.2.2.1
  simp only [ht, Option.all_some, List.any_eq_true] at o
  obtain ⟨p, hp, hw⟩ := o
  obtain ⟨auth, policy⟩ := pending_policy g.1
  exact ⟨auth, t, p, ht, by simpa [consistent] using policy t ht, hp, owns_spec hw⟩

/-- The final response block is reserved for seats that observed the published credentials. -/
theorem prepareCredentials_response_block {e a c k} {w w' : World State}
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) :
    ∃ auth, w.fam.authorization = some auth ∧ w.fam.height + 1 < auth.last := by
  obtain ⟨g, _⟩ := (prepareCredentials_ok ..).1 h
  simp only [prepareGuards, List.forall_mem_append, List.forall_mem_cons] at g
  simpa [Option.any_eq_true] using g.2.2.1

/-- Both protocols require the staked owner of exactly that seat's validator. -/
theorem admit_authority {mode e a c seat proof} {w w' : World State}
    (h : (admit mode e a c seat proof).run w = .ok ((), w')) :
    (∃ auth, w.fam.authorization = some auth ∧ auth.protocol = mode) ∧
    ∃ t p, w.fam.transitions c.target = some t ∧ consistent mode t = true ∧ t.committee[seat]? = some p ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  obtain ⟨g, _⟩ := (admit_ok ..).1 h
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have o := g.2.2.1
  simp only [ht, Option.all_some, Option.any_eq_true] at o
  obtain ⟨p, hp, hw⟩ := o
  obtain ⟨auth, policy⟩ := pending_policy g.1
  exact ⟨auth, t, p, ht, policy t ht, hp, owns_spec hw⟩

theorem admitSeat_authority {e a c seat proof} {w w' : World State}
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) :
    (∃ auth, w.fam.authorization = some auth ∧ auth.protocol = .threshold) ∧
    ∃ t p, w.fam.transitions c.target = some t ∧ t.pqReadiness = [] ∧ t.committee[seat]? = some p ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  simpa [consistent] using admit_authority (mode := .threshold) h

theorem admitSeat_prepared {e a c seat proof} {w w' : World State}
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) :
    ∃ t k, w.fam.transitions c.target = some t ∧ t.credentials = some k := by
  obtain ⟨g, _⟩ := (admitSeat_ok ..).1 h
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have hk : t.credentials.isSome := by simpa [ht] using g.2.2.2.2.2.1
  obtain ⟨k, hk⟩ := Option.isSome_iff_exists.mp hk
  exact ⟨t, k, ht, hk⟩

theorem admitPqSeat_authority {e a c seat proof} {w w' : World State}
    (h : (admitPqSeat e a c seat proof).run w = .ok ((), w')) :
    (∃ auth, w.fam.authorization = some auth ∧ auth.protocol = .pq) ∧
    ∃ t p, w.fam.transitions c.target = some t ∧ (t.credentials = none ∧ t.readiness = []) ∧
      t.committee[seat]? = some p ∧
      ∃ v ∈ w.fam.validators, v.lane = 0 ∧ v.owner = a ∧ v.peer = p ∧ v.held ≠ 0 := by
  simpa [consistent] using admit_authority (mode := .pq) h

theorem admitPqSeat_freeze {e a c seat proof} {w w' : World State}
    (h : (admitPqSeat e a c seat proof).run w = .ok ((), w')) :
    w.fam.height + 2 ≤ u64Max ∧
      ∃ auth, w.fam.authorization = some auth ∧ w.fam.height + 2 ≤ auth.last := by
  obtain ⟨g, _⟩ := (admitPqSeat_ok ..).1 h
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g
  simpa [beforeFreeze, Option.any_eq_true] using g.2.2.2.1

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
theorem admit_once {mode e a c seat proof} {w w' : World State}
    (h : (admit mode e a c seat proof).run w = .ok ((), w')) (b : AccountId) (d : Command) (p2 : Nat)
    (same : d.target = c.target) (w2 : World State) : (admit mode e b d seat p2).run w' ≠ .ok ((), w2) := by
  obtain ⟨g, rfl⟩ := (admit_ok ..).1 h
  intro h2
  obtain ⟨g2, _⟩ := (admit_ok ..).1 h2
  simp only [seatGuards, List.forall_mem_append, List.forall_mem_cons] at g g2
  obtain ⟨t, ht, _, _⟩ := pending_found g.1
  have q := g2.2.2.2.2.1
  cases mode <;> simp [seatAfter, same, ht, proofs, recordSeat, insertSeat] at q

theorem admitSeat_once {e a c seat proof} {w w' : World State}
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) (b : AccountId) (d : Command) (p2 : Nat)
    (same : d.target = c.target) (w2 : World State) : (admitSeat e b d seat p2).run w' ≠ .ok ((), w2) :=
  admit_once (mode := .threshold) h b d p2 same w2

theorem admitPqSeat_once {e a c seat proof} {w w' : World State}
    (h : (admitPqSeat e a c seat proof).run w = .ok ((), w')) (b : AccountId) (d : Command) (p2 : Nat)
    (same : d.target = c.target) (w2 : World State) : (admitPqSeat e b d seat p2).run w' ≠ .ok ((), w2) :=
  admit_once (mode := .pq) h b d p2 same w2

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
  | seat {w w' mode a c i p} : (admit mode e a c i p).run w = .ok ((), w') → Step e w w'
  /-- Boundaries freeze new attempts (with no seats) and finish old ones. -/
  | other {w : World State} {t} : (∀ i x, t.transitions i = some x → (∀ mode, proofs mode x = []) ∨
      ∃ y, w.fam.transitions i = some y ∧ ∀ mode, proofs mode x = proofs mode y) → Step e w { w with fam := t }

/-- Seats of every attempt are strictly sorted: each seat is counted once. -/
def Counted (s : State) : Prop := ∀ i t, s.transitions i = some t → ∀ mode, Sorted (proofs mode t)

theorem step_counted {e : Env} {w w' : World State} (u : Counted w.fam) (st : Step e w w') : Counted w'.fam := by
  cases st with
  | @prepare w' a c k h =>
    obtain ⟨_, rfl⟩ := (prepareCredentials_ok ..).1 h
    intro i t ht mode
    have ht' : put w.fam.transitions c.target _ i = some t := ht
    by_cases e1 : i = c.target
    · subst e1
      rw [put_self, Option.map_eq_some_iff] at ht'
      obtain ⟨t0, h0, rfl⟩ := ht'
      have before := u c.target t0 h0 mode
      cases mode <;> exact before
    · rw [put_ne e1] at ht'; exact u _ _ ht' mode
  | @seat w' mode a c j p h =>
    obtain ⟨_, rfl⟩ := (admit_ok ..).1 h
    intro i t ht which
    have ht' : put w.fam.transitions c.target _ i = some t := ht
    by_cases e1 : i = c.target
    · subst e1
      rw [put_self, Option.map_eq_some_iff] at ht'
      obtain ⟨t0, h0, rfl⟩ := ht'
      have before := u _ _ h0 which
      cases mode <;> cases which
      · exact insertSeat_sorted before
      · exact before
      · exact before
      · exact insertSeat_sorted before
    · rw [put_ne e1] at ht'; exact u _ _ ht' which
  | other h =>
    intro i t ht mode
    rcases h i t ht with q | ⟨y, hy, q⟩
    · rw [q mode]; trivial
    · rw [q mode]; exact u _ _ hy mode

theorem reach_counted {e : Env} {w w' : World State} (h : Reach (Step e) w w') (u : Counted w.fam) : Counted w'.fam :=
  h.invariant (P := fun w => Counted w.fam) step_counted u

theorem prepareCredentials_counted {e a c k} {w w' : World State} (u : Counted w.fam)
    (h : (prepareCredentials e a c k).run w = .ok ((), w')) : Counted w'.fam := step_counted u (.prepare h)
theorem admitSeat_counted {e a c seat proof} {w w' : World State} (u : Counted w.fam)
    (h : (admitSeat e a c seat proof).run w = .ok ((), w')) : Counted w'.fam :=
  step_counted (e := e) u (.seat (mode := .threshold) h)
theorem admitPqSeat_counted {e a c seat proof} {w w' : World State} (u : Counted w.fam)
    (h : (admitPqSeat e a c seat proof).run w = .ok ((), w')) : Counted w'.fam :=
  step_counted (e := e) u (.seat (mode := .pq) h)

isi "iroha.set_parameter" / "Custom.ValidatorCommittee.PrepareCredentials" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn apply_validator_committee_operation(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_data_model/src/nexus/committee.rs::pub fn validate_against_preparing_authorization(",
    "crates/iroha_data_model/src/nexus/committee.rs::impl ValidatorCommitteeTransitionV1 {",
    "crates/iroha_core/src/state/validator_committee.rs::fn credential_window_open(",
    "crates/iroha_core/src/state/validator_committee.rs::fn pending_committee_transition(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn validate_readiness_policy(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn verify_progress(",
    "crates/iroha_core/src/state/validator_committee.rs::fn owns_validator("]
  model := prepareCredentials
  characterization := [prepareCredentials_ok]
  effects := [prepareCredentials_within]
  authority := [prepareCredentials_authority]
  invariant := [prepareCredentials_once, prepareCredentials_counted, prepareCredentials_response_block]

isi "iroha.set_parameter" / "Custom.ValidatorCommittee.AdmitSeat" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn apply_validator_committee_operation(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_data_model/src/nexus/committee.rs::pub fn validate_against_preparing_authorization(",
    "crates/iroha_data_model/src/nexus/committee.rs::impl ValidatorCommitteeTransitionV1 {",
    "crates/iroha_core/src/state/validator_committee.rs::fn pending_committee_transition(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn validate_readiness_policy(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn verify_progress(",
    "crates/iroha_core/src/state/validator_committee.rs::fn owns_validator("]
  model := admitSeat
  characterization := [admitSeat_ok]
  effects := [admitSeat_within]
  authority := [admitSeat_authority]
  invariant := [admitSeat_once, admitSeat_counted, admitSeat_prepared]

isi "iroha.set_parameter" / "Custom.ValidatorCommittee.AdmitPqSeat" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for SetParameter {",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn apply_validator_committee_operation(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn current_authority(",
    "crates/iroha_data_model/src/nexus/committee.rs::pub fn validate_against_preparing_authorization(",
    "crates/iroha_data_model/src/nexus/committee.rs::impl ValidatorCommitteeTransitionV1 {",
    "crates/iroha_core/src/state/validator_committee.rs::fn pending_committee_transition(",
    "crates/iroha_core/src/state/validator_committee.rs::pub(crate) fn validate_readiness_policy(",
    "crates/iroha_core/src/state/validator_committee.rs::pub fn verify_progress(",
    "crates/iroha_core/src/state/validator_committee.rs::fn owns_validator("]
  model := admitPqSeat
  characterization := [admitPqSeat_ok]
  effects := [admitPqSeat_within]
  authority := [admitPqSeat_authority]
  invariant := [admitPqSeat_once, admitPqSeat_counted, admitPqSeat_freeze]

end Iroha.Isi.Runtime.Committee
