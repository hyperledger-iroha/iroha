import Iroha.Isi.Kaigi.Create

/-! `JoinKaigi` and `LeaveKaigi`. Private membership is owned by the original account of the rekey
lineage. Host decisions carry no participant proof and never impersonate a member. -/

namespace Iroha.Isi.Kaigi

/-- `original_participant_v1`. -/
def originalSubject (f : State) (l : Ledger) (r : Record) (who participant : AccountId)
    (joining : Bool) : Option AccountId :=
  if who = participant ∧ f.lineage.graphOk [who] = true ∧
      active f.lineage l who = some (some who) ∧
      (f.lineage.component who).contains who = true ∧
      (f.lineage.component who).contains r.host = false then
    match r.seats.filter fun s => (f.lineage.component who).contains s.account with
    | [] => if joining then some who else none
    | [s] => some s.account
    | _ => none
  else none

def seatOf (r : Record) (a : AccountId) : Option Seat := r.seats.find? fun s => s.account == a

/-- `prepare_join`: the sequence the next join must prove. -/
def joinSequence (r : Record) (a : AccountId) : Option Nat :=
  if seatsValid r.seats = true then
    match seatOf r a with
    | some s => if s.active.isSome ∨ s.sequence = u64Max then none else some s.sequence
    | none => if r.seats.length = maxParticipants then none else some 1
  else none

/-- `prepare_leave`. -/
def leaveSequence (r : Record) (a : AccountId) (c : Nat) : Option Nat :=
  if seatsValid r.seats = true then
    (seatOf r a).bind fun s => if s.active = some c then some s.sequence else none
  else none

def insertSeat (s : Seat) : List Seat → List Seat
  | [] => [s]
  | x :: xs => if s.account.id < x.account.id then s :: x :: xs else x :: insertSeat s xs

/-- `commit_join`. -/
def seatJoined (r : Record) (a : AccountId) (q c : Nat) : List Seat :=
  if (seatOf r a).isSome then r.seats.map fun s => if s.account = a then { s with active := some c } else s
  else insertSeat ⟨a, q, some c⟩ r.seats

/-- `commit_leave`: the sequence is consumed. -/
def seatLeft (r : Record) (a : AccountId) : List Seat :=
  r.seats.map fun s => if s.account = a then { s with sequence := s.sequence + 1, active := none } else s

structure RosterArgs where
  id : CallId
  participant : AccountId
  artifacts : Artifacts
  deriving DecidableEq

/-! ## Join -/

/-- Keys represent the canonical account commitments stored under the host. -/
def admissionSubject (f : State) (r : Record) (a : AccountId) : AccountId :=
  if r.isPrivate then
    ((r.seats.find? fun s => (f.lineage.component a).contains s.account).map (·.account)).getD a
  else
    let inactive := if r.authenticated then a else
      (r.admission.find? fun x => (f.lineage.component a).contains x).getD a
    (r.participants.find? fun x => (f.lineage.component a).contains x).getD inactive

def targetOk (f : State) (l : Ledger) (r : Record) (a : AccountId) : Bool :=
  f.lineage.graphOk [a] && active f.lineage l a == some (some a) &&
  !(f.lineage.component a).contains r.host

def offered (r : Record) (o : AccountId) : Record :=
  { r with admission := if r.authenticated then insertAccount o r.admission else r.admission.erase o }

def joinContext (ctx : Ctx) (r : Record) (subject : AccountId) (q : Nat) : AuthContext :=
  ⟨ctx.network, r.id, r.host, subject, q, .join,
    ctx.pure_.participantRoot ctx.network r.id r.host subject q none⟩

def joinedPublic (r : Record) (a : AccountId) : Record :=
  { r with participants := insertAccount a r.participants, admission := r.admission.erase a }

def joinedPrivate (ctx : Ctx) (r : Record) (a : AccountId) (q c n : Nat) : Record :=
  { r with
    admission := r.admission.erase a
    seats := seatJoined r a q c
    roster := r.roster ++ [c]
    root := ctx.pure_.rosterRoot (r.roster ++ [c])
    nullifiers := r.nullifiers ++ [n] }

def joinPublic (f : State) (l : Ledger) (r : Record) (who : AccountId) (a : RosterArgs) :
    Option Edit := do
  need (f.lineage.graphOk [r.host, a.participant, who])
  let h ← shares f.lineage l r.host a.participant
  need (!h)
  need a.artifacts.empty
  need (decide (who = a.participant))
  need (r.admission.contains (admissionSubject f r a.participant) == r.authenticated)
  let already ← associated f.lineage l r a.participant
  need (!already)
  need (decide (r.participants.length < r.capacity))
  pure ⟨some (joinedPublic r a.participant), false, id⟩

def joinPrivate (ctx : Ctx) (f : State) (l : Ledger) (r : Record) (who : AccountId)
    (a : RosterArgs) : Option Edit := do
  let o ← originalSubject f l r who a.participant true
  need (r.admission.contains o == r.authenticated)
  let q ← joinSequence r o
  let c ← a.artifacts.commitment
  let n ← a.artifacts.nullifier
  need (!r.roster.contains c && !r.nullifiers.contains n)
  need (decide (r.roster.length < r.capacity))
  need (capacityOk r.nullifiers.length r.roster.length .join)
  need (authorized ctx f a.artifacts (joinContext ctx r o q) none)
  need (!(liveCommitments r.seats).contains c)
  pure ⟨some (joinedPrivate ctx r o q c n), true, fun f => charge f a.artifacts⟩

def joinBody (ctx : Ctx) (who : AccountId) (a : RosterArgs) : Body := fun f l r => do
  need (l.account a.participant)
  need (!r.ended)
  need (targetOk f l r a.participant)
  if who ≠ a.participant then
    let o := admissionSubject f r a.participant
    if sharesFresh f.lineage l who r.host = some true ∧ a.artifacts.empty = true ∧
        associated f.lineage l r a.participant = some false ∧
        (r.authenticated || r.admission.contains o) = true then
      some ⟨some (offered r o), false, id⟩
    else none
  else if r.isPrivate then joinPrivate ctx f l r who a else joinPublic f l r who a

def join (ctx : Ctx) (who : AccountId) (a : RosterArgs) : Prog State Unit :=
  edit ctx a.id who (who == a.participant) (joinBody ctx who a)

theorem join_ok {ctx : Ctx} {who : AccountId} {a : RosterArgs} {w w' : World State} {u : Unit} :
    (join ctx who a).run w = .ok (u, w') ↔
      ∃ r s e, Edited ctx a.id who (who == a.participant) (joinBody ctx who a) w w' r s e := edit_ok

theorem join_within (ctx : Ctx) (who : AccountId) (a : RosterArgs) :
    (join ctx who a).Within Effects.tables := edit_within ..

/-- What an accepted join decided. -/
inductive Joins (ctx : Ctx) (f : State) (l : Ledger) (r : Record) (who : AccountId) (a : RosterArgs)
    (e : Edit) : Prop
  | invite (ha : r.ended = false) (hh : sharesFresh f.lineage l who r.host = some true)
      (hn : a.artifacts.empty = true)
      (he : e = ⟨some (offered r (admissionSubject f r a.participant)), false, id⟩)
  | transparent (hp : r.isPrivate = false) (hl : l.account a.participant = true) (ha : r.ended = false)
      (hh : shares f.lineage l r.host a.participant = some false)
      (hi : who = a.participant ∧ (r.admission.contains (admissionSubject f r a.participant) == r.authenticated) = true)
      (hn : associated f.lineage l r a.participant = some false)
      (hc : r.participants.length < r.capacity)
      (he : e = ⟨some (joinedPublic r a.participant), false, id⟩)
  | hidden (o : AccountId) (q c n : Nat) (hp : r.isPrivate = true)
      (hl : l.account a.participant = true) (ha : r.ended = false)
      (ho : originalSubject f l r who a.participant true = some o) (hq : joinSequence r o = some q ∧ (r.admission.contains o == r.authenticated) = true)
      (hc : a.artifacts.commitment = some c) (hn : a.artifacts.nullifier = some n)
      (hf : n ∉ r.nullifiers) (hr : c ∉ r.roster)
      (hv : authorized ctx f a.artifacts (joinContext ctx r o q) none = true)
      (he : e = ⟨some (joinedPrivate ctx r o q c n), true, fun f => charge f a.artifacts⟩)

theorem joinBody_cases {ctx : Ctx} {f : State} {l : Ledger} {r : Record} {who : AccountId}
    {a : RosterArgs} {e : Edit} (h : joinBody ctx who a f l r = some e) :
    Joins ctx f l r who a e := by
  simp only [joinBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq] at h
  obtain ⟨_, hl, _, ha, _, _, h⟩ := h
  have ha : r.ended = false := by simpa using ha
  split at h
  · split at h
    · rename_i hi
      exact .invite ha hi.1 hi.2.1 (Option.some.inj h).symm
    · cases h
  split at h
  · rename_i hp
    simp only [joinPrivate, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
      Bool.not_eq_true', Option.pure_def, Option.some.injEq] at h
    obtain ⟨o, ho, _, hg, q, hq, c, hc, n, hn, _, ⟨h1, h2⟩, _, _, _, _, _, hv, _, _, he⟩ := h
    exact .hidden o q c n hp hl ha ho ⟨hq, hg⟩ hc hn (by simpa using h2) (by simpa using h1) hv he.symm
  · rename_i hp
    simp only [joinPublic, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq,
      Bool.not_eq_true', decide_eq_true_eq, Option.pure_def, Option.some.injEq] at h
    obtain ⟨_, _, b, hb, _, hb', _, _, _, hi, _, hg, m, hm, _, hm', _, hc, he⟩ := h
    subst hb' hm'
    exact .transparent (by simpa using hp) hl ha hb ⟨hi, hg⟩ hm hc he.symm

/-- A participant joins itself, or is invited by the host; a private member proves its membership
with its own active key and a fresh nullifier. -/
theorem join_authority {ctx : Ctx} {who : AccountId} {a : RosterArgs} {w w' : World State}
    (h : (join ctx who a).run w = .ok ((), w')) :
    ∃ r e, stored ctx w.fam a.id = some r ∧ r.ended = false ∧
      Joins ctx w.fam w.ledger r who a e := by
  obtain ⟨r, s, e, h⟩ := join_ok.1 h
  have hj := joinBody_cases h.action
  refine ⟨r, e, h.record, ?_, hj⟩
  cases hj <;> assumption

/-- A private nullifier is consumed once. -/
theorem join_nullifier_fresh {ctx : Ctx} {who : AccountId} {a : RosterArgs} {w w' : World State}
    (h : (join ctx who a).run w = .ok ((), w')) {r : Record}
    (hr : stored ctx w.fam a.id = some r) (hp : r.isPrivate = true) {n : Nat}
    (hn : a.artifacts.nullifier = some n) : n ∉ r.nullifiers := by
  obtain ⟨r', e, hr', _, hj⟩ := join_authority h
  rw [hr] at hr'; cases hr'
  cases hj with
  | invite _ _ he =>
    simp [Artifacts.empty, hn] at he
  | transparent hp' => rw [hp] at hp'; cases hp'
  | hidden o q c n' _ _ _ _ _ _ hn' hf => rw [hn] at hn'; cases hn'; exact hf

isi "iroha.instruction.v1::kaigi::JoinKaigi" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl ExecuteKaigiAuthorized for JoinKaigi",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn process_join",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::fn target",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::fn decision_key",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub fn kaigi_participation_view_v1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::pub(super) fn invite",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::pub(super) fn accept",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn apply_with_record_authorized",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy/authorization_v1.rs::pub fn original_participant_v1",
    "crates/iroha_data_model/src/kaigi/participation.rs::pub fn commit_join"]
  model := join
  characterization := [join_ok]
  effects := [join_within]
  authority := [join_authority]
  invariant := [join_nullifier_fresh]

end Iroha.Isi.Kaigi
