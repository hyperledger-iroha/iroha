import Iroha.Isi.Kaigi.Roster

/-! `LeaveKaigi`, `EndKaigi` and `RecordKaigiUsage`. -/

namespace Iroha.Isi.Kaigi

/-! ## Leave -/

def leaveContext (ctx : Ctx) (r : Record) (subject : AccountId) (q c : Nat) : AuthContext :=
  ⟨ctx.network, r.id, r.host, subject, q, .leave,
    ctx.pure_.participantRoot ctx.network r.id r.host subject q (some c)⟩

def leftPublic (r : Record) (x : AccountId) : Record :=
  { r with participants := r.participants.filter (· != x), noted := r.noted.filter (· != x) }

def leftPrivate (ctx : Ctx) (r : Record) (a : AccountId) (c n : Nat) : Record :=
  { r with
    seats := seatLeft r a
    roster := r.roster.filter (· != c)
    root := ctx.pure_.rosterRoot (r.roster.filter (· != c))
    nullifiers := r.nullifiers ++ [n] }

/-- The participant's lineage, or the host's. -/
def removerOk (f : State) (l : Ledger) (r : Record) (who participant : AccountId) : Option Bool :=
  (shares f.lineage l who participant).bind fun x =>
    if x then some true else shares f.lineage l who r.host

def leavePublic (f : State) (l : Ledger) (r : Record) (who : AccountId) (a : RosterArgs) :
    Option Edit := do
  need (f.lineage.graphOk [r.host, a.participant, who])
  need a.artifacts.empty
  let ok ← removerOk f l r who a.participant
  need ok
  let h ← shares f.lineage l r.host a.participant
  need (!h)
  let m ← memberIn f.lineage l r a.participant
  let x ← m
  pure ⟨some (leftPublic r x), false, id⟩

def leavePrivate (ctx : Ctx) (f : State) (l : Ledger) (r : Record) (who : AccountId)
    (a : RosterArgs) : Option Edit := do
  let o ← originalSubject f l r who a.participant false
  let c ← a.artifacts.commitment
  let n ← a.artifacts.nullifier
  let q ← leaveSequence r o c
  need (r.roster.contains c && !r.nullifiers.contains n)
  need (capacityOk r.nullifiers.length r.roster.length .leave)
  need (authorized ctx f a.artifacts (leaveContext ctx r o q c) (some c))
  need (decide (q + 1 ≤ u64Max))
  pure ⟨some (leftPrivate ctx r o c n), true, fun f => charge f a.artifacts⟩

/-- A host may cancel an outstanding grant or remove a live participant.
A private eviction consumes the sequence without making a participant nullifier. -/
def revoked (ctx : Ctx) (r : Record) (o : AccountId) (live : Bool) : Record :=
  let c := (seatOf r o).bind (·.active)
  let roster := r.roster.filter (fun x => some x != c)
  { r with
    admission := if r.authenticated then r.admission.erase o else insertAccount o r.admission
    participants := r.participants.erase o
    noted := r.noted.erase o
    seats := if live && r.isPrivate then seatLeft r o else r.seats
    roster := roster
    root := ctx.pure_.rosterRoot roster }

/-- A pending grant has no dependency on its target's continued registration. -/
def cancelled (r : Record) (a : AccountId) : Record :=
  { r with admission := r.admission.erase a }

def leaveBody (ctx : Ctx) (who : AccountId) (a : RosterArgs) : Body := fun f l r => do
  need (!r.ended)
  if who ≠ a.participant ∧ sharesFresh f.lineage l who r.host = some true then
    if r.authenticated = true ∧ r.admission.contains a.participant = true ∧ a.artifacts.empty = true then
      return ⟨some (cancelled r a.participant), false, id⟩
    let o := admissionSubject f r a.participant
    let live ← associated f.lineage l r a.participant
    if a.artifacts.empty = true ∧ targetOk f l r a.participant = true ∧
        (live || (r.authenticated && r.admission.contains o)) = true then
      some ⟨some (revoked ctx r o live), false, id⟩
    else none
  else if r.isPrivate then leavePrivate ctx f l r who a else leavePublic f l r who a

def leave (ctx : Ctx) (who : AccountId) (a : RosterArgs) : Prog State Unit :=
  edit ctx a.id who false (leaveBody ctx who a)

theorem leave_ok {ctx : Ctx} {who : AccountId} {a : RosterArgs} {w w' : World State} {u : Unit} :
    (leave ctx who a).run w = .ok (u, w') ↔
      ∃ r s e, Edited ctx a.id who false (leaveBody ctx who a) w w' r s e := edit_ok

theorem leave_within (ctx : Ctx) (who : AccountId) (a : RosterArgs) :
    (leave ctx who a).Within Effects.tables := edit_within ..

inductive Leaves (ctx : Ctx) (f : State) (l : Ledger) (r : Record) (who : AccountId) (a : RosterArgs)
    (e : Edit) : Prop
  | cancel (hh : sharesFresh f.lineage l who r.host = some true)
      (hn : a.artifacts.empty = true)
      (he : e = ⟨some (cancelled r a.participant), false, id⟩)
  | revoke (live : Bool) (hh : sharesFresh f.lineage l who r.host = some true)
      (hn : a.artifacts.empty = true)
      (he : e = ⟨some (revoked ctx r (admissionSubject f r a.participant) live), false, id⟩)
  | transparent (x : AccountId) (hp : r.isPrivate = false)
      (hi : removerOk f l r who a.participant = some true)
      (hh : shares f.lineage l r.host a.participant = some false)
      (hm : memberIn f.lineage l r a.participant = some (some x))
      (he : e = ⟨some (leftPublic r x), false, id⟩)
  | hidden (o : AccountId) (q c n : Nat) (hp : r.isPrivate = true)
      (ho : originalSubject f l r who a.participant false = some o)
      (hq : leaveSequence r o c = some q) (hn : n ∉ r.nullifiers)
      (hv : authorized ctx f a.artifacts (leaveContext ctx r o q c) (some c) = true)
      (he : e = ⟨some (leftPrivate ctx r o c n), true, fun f => charge f a.artifacts⟩)

theorem leaveBody_cases {ctx : Ctx} {f : State} {l : Ledger} {r : Record} {who : AccountId}
    {a : RosterArgs} {e : Edit} (h : leaveBody ctx who a f l r = some e) :
    r.ended = false ∧ Leaves ctx f l r who a e := by
  simp only [leaveBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq] at h
  obtain ⟨_, ha, h⟩ := h
  refine ⟨by simpa using ha, ?_⟩
  split at h
  · rename_i hh
    split at h
    · rename_i hi
      exact .cancel hh.2 hi.2.2 (Option.some.inj h).symm
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨_, _, live, _, h⟩ := h
    split at h
    · rename_i hi
      exact .revoke live hh.2 hi.1 (Option.some.inj h).symm
    · cases h
  split at h
  · rename_i hp
    simp only [leavePrivate, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
      Bool.not_eq_true', Option.pure_def, Option.some.injEq] at h
    obtain ⟨o, ho, c, hc, n, hn, q, hq, _, ⟨h1, h2⟩, _, _, _, hv, _, _, he⟩ := h
    exact .hidden o q c n hp ho hq (by simpa using h2) hv he.symm
  · rename_i hp
    simp only [leavePublic, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq,
      Bool.not_eq_true', Option.pure_def, Option.some.injEq] at h
    obtain ⟨_, _, _, _, b, hb, _, hb', i, hi, _, hi', m, hm, x, hx, he⟩ := h
    subst hb' hi'
    rw [hx] at hm
    exact .transparent x (by simpa using hp) hb hi hm he.symm

/-- A member leaves by itself or is removed by the host; a voluntary private leave proves the opening, and
the host never leaves its own call. -/
theorem leave_authority {ctx : Ctx} {who : AccountId} {a : RosterArgs} {w w' : World State}
    (h : (leave ctx who a).run w = .ok ((), w')) :
    ∃ r e, stored ctx w.fam a.id = some r ∧ r.ended = false ∧
      Leaves ctx w.fam w.ledger r who a e := by
  obtain ⟨r, s, e, h⟩ := leave_ok.1 h
  have hj := leaveBody_cases h.action
  exact ⟨r, e, h.record, hj.1, hj.2⟩

/-- A private departure consumes a fresh nullifier and one participation sequence. -/
theorem leave_sequence {ctx : Ctx} {r : Record} {o : AccountId} {c n : Nat} :
    (leftPrivate ctx r o c n).nullifiers = r.nullifiers ++ [n] ∧
    ∀ s ∈ (leftPrivate ctx r o c n).seats, s.account = o → s.active = none ∧
      ∃ t ∈ r.seats, t.account = o ∧ s.sequence = t.sequence + 1 := by
  refine ⟨rfl, fun s hs he => ?_⟩
  simp only [leftPrivate, seatLeft, List.mem_map] at hs
  obtain ⟨t, ht, rfl⟩ := hs
  by_cases hto : t.account = o
  · rw [if_pos hto]; exact ⟨rfl, t, ht, hto, rfl⟩
  · rw [if_neg hto] at he; exact absurd he hto

isi "iroha.instruction.v1::kaigi::LeaveKaigi" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for LeaveKaigi",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn process_leave",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::pub(super) fn revoke",
    "crates/iroha_data_model/src/kaigi/participation.rs::pub fn commit_leave"]
  model := leave
  characterization := [leave_ok]
  effects := [leave_within]
  authority := [leave_authority]

/-! ## End -/

structure EndArgs where
  id : CallId
  endedAt : Option Nat
  artifacts : Artifacts
  deriving DecidableEq

def endTime (ctx : Ctx) (a : EndArgs) : Nat := a.endedAt.getD ctx.now

def endContext (ctx : Ctx) (r : Record) : AuthContext :=
  ⟨ctx.network, r.id, r.host, r.host, 0, .finish, r.root⟩

def endedRecord (ctx : Ctx) (r : Record) (a : EndArgs) : Record :=
  { r with
    ended := true
    endedAt := some (min ctx.now (callExpiry r))
    nullifiers := if r.isPrivate then r.nullifiers ++ a.artifacts.nullifier.toList else r.nullifiers }

/-- Privacy conditions of the end. -/
def endPrivacy (ctx : Ctx) (f : State) (r : Record) (a : EndArgs) : Bool :=
  if r.isPrivate then
    r.hostCommitment.isSome && a.artifacts.nullifier.any (fun n => !r.nullifiers.contains n) &&
      capacityOk r.nullifiers.length r.roster.length .finish &&
      authorized ctx f a.artifacts (endContext ctx r) r.hostCommitment
  else a.artifacts.empty

def endEdit (ctx : Ctx) (r : Record) (a : EndArgs) : Edit :=
  ⟨some (endedRecord ctx r a), r.isPrivate || decide (callExpiry r ≤ ctx.now),
    fun f => if r.isPrivate && decide (ctx.now < callExpiry r) then charge f a.artifacts else f⟩

/-- Before expiry the host must authenticate without backdating. From the
deadline any registered signer may finalize with just the call identifier. -/
abbrev EndAuthorized (ctx : Ctx) (f : State) (l : Ledger) (r : Record) (who : AccountId)
    (a : EndArgs) : Prop :=
  (ctx.now < callExpiry r ∧ sharesFresh f.lineage l who r.host = some true ∧
    r.createdAt ≤ endTime ctx a ∧ endTime ctx a = ctx.now ∧ endPrivacy ctx f r a = true) ∨
  (callExpiry r ≤ ctx.now ∧ l.account who = true ∧ a.endedAt = none ∧ a.artifacts.empty = true)

def endBody (ctx : Ctx) (who : AccountId) (a : EndArgs) : Body := fun f l r =>
  if r.ended = false ∧ EndAuthorized ctx f l r who a then
    some (endEdit ctx r a) else none

def endCall (ctx : Ctx) (who : AccountId) (a : EndArgs) : Prog State Unit :=
  edit ctx a.id who false (endBody ctx who a)

theorem endCall_ok {ctx : Ctx} {who : AccountId} {a : EndArgs} {w w' : World State} {u : Unit} :
    (endCall ctx who a).run w = .ok (u, w') ↔
      ∃ r s e, Edited ctx a.id who false (endBody ctx who a) w w' r s e := edit_ok

theorem endCall_within (ctx : Ctx) (who : AccountId) (a : EndArgs) :
    (endCall ctx who a).Within Effects.tables := edit_within ..

theorem endBody_cases {ctx : Ctx} {f : State} {l : Ledger} {r : Record} {who : AccountId}
    {a : EndArgs} {e : Edit} (h : endBody ctx who a f l r = some e) :
    r.ended = false ∧ EndAuthorized ctx f l r who a ∧ e = endEdit ctx r a := by
  unfold endBody at h
  split at h
  · rename_i hc
    cases h
    exact ⟨hc.1, hc.2, rfl⟩
  · cases h

/-- An early end authenticates the host. A late end can only finalize the
fixed deadline. Neither path can choose a date before retained feedback. -/
theorem endCall_authority {ctx : Ctx} {who : AccountId} {a : EndArgs} {w w' : World State}
    (h : (endCall ctx who a).run w = .ok ((), w')) :
    ∃ r, stored ctx w.fam a.id = some r ∧ r.ended = false ∧
      EndAuthorized ctx w.fam w.ledger r who a ∧
      w'.fam.calls r.id = some (endedRecord ctx r a) := by
  obtain ⟨r, s, e, h⟩ := endCall_ok.1 h
  obtain ⟨h1, h2, rfl⟩ := endBody_cases h.action
  refine ⟨r, h.record, h1, h2, ?_⟩
  rcases h.result with ⟨h0, _⟩ | ⟨r', h0, _, rfl⟩
  · cases h0
  · cases h0
    simp [withRecord, endedRecord]

isi "iroha.instruction.v1::kaigi::EndKaigi" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl ExecuteKaigiAuthorized for EndKaigi"]
  model := endCall
  characterization := [endCall_ok]
  effects := [endCall_within]
  authority := [endCall_authority]

end Iroha.Isi.Kaigi
