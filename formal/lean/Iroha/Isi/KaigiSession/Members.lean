import Iroha.Isi.KaigiSession.RosterOk

/-! Admission and departure in typed calls: `JoinKaigi` in both of its uses, `LeaveKaigi` signed by a
member or by the host, and `EndKaigi`. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Artifacts AuthContext Action ProofBytes Lineage
  need need_eq RosterArgs EndArgs)

variable {A : Type}

/-! ## Shared checks -/

/-- `open_call`: active, and before the 24-hour cutoff. -/
def openAt (now : Nat) (c : Call) : Bool := !c.ended && decide (now < c.expires)

/-- `authorize`: a complete proof in a private call, no artifacts in a transparent one. -/
def proven (ctx : Ctx A) (f : Kaigi.State) (c : Call) (x : Artifacts) (subject : AccountId)
    (sequence : Nat) (action : Action) (root : Nat) (expected : Option Nat) : Bool :=
  if c.isPrivate then
    Kaigi.authorized ctx.base f x ⟨ctx.base.network, c.id, c.host, subject, sequence, action, root⟩ expected
  else x.empty

/-- The verified proof counts against the block's proof budget. -/
def chargeProof (c : Call) (x : Artifacts) : Kaigi.State → Kaigi.State :=
  fun f => if c.isPrivate then Kaigi.charge f x else f

def standing (ctx : Ctx A) (c : Call) (subject : AccountId) (sequence : Nat) (live : Option Nat) : Nat :=
  ctx.base.pure_.participantRoot ctx.base.network c.id c.host subject sequence live

/-- `policy_admits`. -/
def admits (authenticated : Bool) (d : Admission) : Bool :=
  if authenticated then d == .invited else d != .banned

/-- `owner_of_new_seat`: the first ID of the lineage with an open deposit, else the given one.
Deposit rows are in account order, as the lineage set is. -/
def newOwner (r : Room) (lin : List AccountId) (a : AccountId) : AccountId :=
  (r.deposits.find? fun d => lin.contains d.1).elim a (·.1)

/-- The row that decides about a lineage, or the new row it would get. -/
def decisive (r : Room) (lin : List AccountId) (a : AccountId) (xs : Rows Seat) : AccountId × Seat :=
  xs.head?.getD (newOwner r lin a, {})

theorem proven_commitment {ctx : Ctx A} {f : Kaigi.State} {c : Call} {x : Artifacts} {s : AccountId}
    {q : Nat} {t : Action} {root : Nat} {e : Option Nat} (h : proven ctx f c x s q t root e = true) :
    (if c.isPrivate then x.commitment else none).isSome = c.isPrivate := by
  unfold proven at h
  cases hp : c.isPrivate
  · rfl
  · rw [if_pos hp] at h
    unfold Kaigi.authorized at h
    split at h
    · rename_i hc _ _ _; simp [hc]
    · cases h

/-! ## Join -/

/-- `join` by the participant. -/
def enterBody (ctx : Ctx A) (who : AccountId) (x : Artifacts) : Body A := fun w r => do
  need (w.ledger.account who)
  let lin ← currentLineage w.fam.base.lineage w.ledger who
  need (!lin.contains r.call.host)
  let xs ← seatsInLineage r.seats lin
  let d := decisive r lin who xs
  need d.2.page.isNone
  need (admits r.call.authenticated d.2.admission)
  need (decide (r.call.live < r.call.limit))
  let q ← r.retain xs.isEmpty
  need (proven ctx w.fam.base r.call x d.1 d.2.sequence .join (standing ctx r.call d.1 d.2.sequence none) none)
  let n ← q.enter d.1 d.2 xs.tail (if r.call.isPrivate then x.commitment else none) ctx.now
  pure ⟨some n, [d.1], chargeProof r.call x⟩

/-- `invite`: one admission to an authenticated room, or the end of a ban from a public one. -/
def inviteBody (a : AccountId) : Body A := fun w r => do
  need (w.ledger.account a)
  let lin ← currentLineage w.fam.base.lineage w.ledger a
  need (!lin.contains r.call.host)
  let xs ← seatsInLineage r.seats lin
  if r.call.authenticated then do
    let d := decisive r lin a xs
    need d.2.page.isNone
    match d.2.admission with
    | .invited => pure {}
    | .banned => none
    | .undecided => do
      let q ← r.retain xs.isEmpty
      let n ← q.keep d.1 { d.2 with admission := .invited }
      pure { room := some n }
  else do
    need (xs.all (·.2.page.isNone))
    need (xs.any (·.2.admission == .banned))
    let n ← clearAll .banned xs r
    pure { room := some n }

/-- `join`. A signer who names another account must be the host and may bring no artifacts. -/
def joinBody (ctx : Ctx A) (who : AccountId) (a : RosterArgs) : Body A := fun w r => do
  need (openAt ctx.now r.call)
  if who = a.participant then enterBody ctx who a.artifacts w r
  else do
    need (isHost w who r.call.host && a.artifacts.empty)
    inviteBody a.participant w r

/-- Everything that an accepted entry checked. -/
structure Enters (ctx : Ctx A) (w : World (State A)) (r : Room) (who : AccountId) (x : Artifacts)
    (lin : List AccountId) (xs : Rows Seat) (n : Room) : Prop where
  registered : w.ledger.account who = true
  lineage : currentLineage w.fam.base.lineage w.ledger who = some lin
  guest : lin.contains r.call.host = false
  rows : seatsInLineage r.seats lin = some xs
  absent : (decisive r lin who xs).2.page = none
  admitted : admits r.call.authenticated (decisive r lin who xs).2.admission = true
  space : r.call.live < r.call.limit
  proof : proven ctx w.fam.base r.call x (decisive r lin who xs).1 (decisive r lin who xs).2.sequence .join
    (standing ctx r.call (decisive r lin who xs).1 (decisive r lin who xs).2.sequence none) none = true
  result : ((r.retain xs.isEmpty).bind fun q => q.enter (decisive r lin who xs).1 (decisive r lin who xs).2
    xs.tail (if r.call.isPrivate then x.commitment else none) ctx.now) = some n

theorem enterBody_eq {ctx : Ctx A} {who : AccountId} {x : Artifacts} {w : World (State A)} {r : Room}
    {e : Edit} : enterBody ctx who x w r = some e ↔
      ∃ lin xs n, Enters ctx w r who x lin xs n ∧
        e = ⟨some n, [(decisive r lin who xs).1], chargeProof r.call x⟩ := by
  simp only [enterBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Option.pure_def,
    Option.some.injEq, Bool.not_eq_true', Option.isNone_iff_eq_none, decide_eq_true_eq]
  constructor
  · rintro ⟨_, h1, lin, h2, _, h3, xs, h4, _, h5, _, h6, _, h7, q, h8, _, h9, n, h10, rfl⟩
    exact ⟨lin, xs, n, ⟨h1, h2, h3, h4, h5, h6, h7, h9, by rw [h8]; exact h10⟩, rfl⟩
  · rintro ⟨lin, xs, n, ⟨h1, h2, h3, h4, h5, h6, h7, h9, h10⟩, rfl⟩
    obtain ⟨q, h8, h10⟩ := Option.bind_eq_some_iff.1 h10
    exact ⟨(), h1, lin, h2, (), h3, xs, h4, (), h5, (), h6, (), h7, q, h8, (), h9, n, h10, rfl⟩

/-- Everything that an accepted invitation checked, by room policy. -/
inductive Invites (w : World (State A)) (r : Room) (a : AccountId) (lin : List AccountId)
    (xs : Rows Seat) (e : Edit) : Prop
  | again (hr : r.call.authenticated = true) (hp : (decisive r lin a xs).2.page = none)
      (hd : (decisive r lin a xs).2.admission = .invited) (he : e = {})
  | invite (n : Room) (hr : r.call.authenticated = true) (hp : (decisive r lin a xs).2.page = none)
      (hd : (decisive r lin a xs).2.admission = .undecided)
      (hn : ((r.retain xs.isEmpty).bind fun q => q.keep (decisive r lin a xs).1
        { (decisive r lin a xs).2 with admission := .invited }) = some n)
      (he : e = { room := some n })
  | lift (n : Room) (hr : r.call.authenticated = false) (hp : ∀ x ∈ xs, x.2.page = none)
      (hb : ∃ x ∈ xs, x.2.admission = .banned) (hn : clearAll .banned xs r = some n)
      (he : e = { room := some n })

/-- The target of an invitation. -/
structure Invitee (w : World (State A)) (r : Room) (a : AccountId) (lin : List AccountId)
    (xs : Rows Seat) : Prop where
  registered : w.ledger.account a = true
  lineage : currentLineage w.fam.base.lineage w.ledger a = some lin
  guest : lin.contains r.call.host = false
  rows : seatsInLineage r.seats lin = some xs

theorem inviteBody_eq {a : AccountId} {w : World (State A)} {r : Room} {e : Edit} :
    inviteBody a w r = some e ↔ ∃ lin xs, Invitee w r a lin xs ∧ Invites w r a lin xs e := by
  simp only [inviteBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.not_eq_true']
  constructor
  · rintro ⟨_, h1, lin, h2, _, h3, xs, h4, h⟩
    refine ⟨lin, xs, ⟨h1, h2, h3, h4⟩, ?_⟩
    split at h
    · rename_i hr
      simp only [Option.bind_eq_some_iff, need_eq, Option.isNone_iff_eq_none] at h
      obtain ⟨_, hp, h⟩ := h
      split at h
      · rename_i hd; cases h; exact .again hr hp hd rfl
      · cases h
      · rename_i hd
        simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
        obtain ⟨q, hq, n, hn, rfl⟩ := h
        exact .invite n hr hp hd (by rw [hq]; exact hn) rfl
    · rename_i hr
      simp only [Option.bind_eq_some_iff, need_eq, List.all_eq_true, List.any_eq_true,
        Option.isNone_iff_eq_none, beq_iff_eq, Option.pure_def, Option.some.injEq] at h
      obtain ⟨_, hp, _, hb, n, hn, rfl⟩ := h
      exact .lift n (by simpa using hr) hp hb hn rfl
  · rintro ⟨lin, xs, ⟨h1, h2, h3, h4⟩, h⟩
    refine ⟨(), h1, lin, h2, (), h3, xs, h4, ?_⟩
    cases h with
    | again hr hp hd he =>
      rw [if_pos hr]
      simp only [Option.bind_eq_some_iff, need_eq, Option.isNone_iff_eq_none]
      exact ⟨(), hp, by rw [hd]; exact congrArg some he.symm⟩
    | invite n hr hp hd hn he =>
      rw [if_pos hr]
      simp only [Option.bind_eq_some_iff, need_eq, Option.isNone_iff_eq_none]
      refine ⟨(), hp, ?_⟩
      rw [hd]
      obtain ⟨q, hq, hn⟩ := Option.bind_eq_some_iff.1 hn
      simp only [Option.bind_eq_some_iff]
      exact ⟨q, hq, n, hn, congrArg some he.symm⟩
    | lift n hr hp hb hn he =>
      rw [if_neg (by simp [hr])]
      simp only [Option.bind_eq_some_iff, need_eq, List.all_eq_true, List.any_eq_true,
        Option.isNone_iff_eq_none, beq_iff_eq]
      exact ⟨(), hp, (), hb, n, hn, congrArg some he.symm⟩

/-- The two uses of `JoinKaigi`. -/
inductive Joins (ctx : Ctx A) (w : World (State A)) (r : Room) (who : AccountId) (a : RosterArgs)
    (e : Edit) : Prop
  | enter (lin : List AccountId) (xs : Rows Seat) (n : Room) (hs : who = a.participant)
      (h : Enters ctx w r who a.artifacts lin xs n)
      (he : e = ⟨some n, [(decisive r lin who xs).1], chargeProof r.call a.artifacts⟩)
  | invite (lin : List AccountId) (xs : Rows Seat) (hs : who ≠ a.participant)
      (hh : isHost w who r.call.host = true) (hn : a.artifacts.empty = true)
      (hi : Invitee w r a.participant lin xs) (h : Invites w r a.participant lin xs e)

theorem joinBody_eq {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {e : Edit} : joinBody ctx who a w r = some e ↔
      openAt ctx.now r.call = true ∧ Joins ctx w r who a e := by
  simp only [joinBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq]
  constructor
  · rintro ⟨_, ho, h⟩
    refine ⟨ho, ?_⟩
    split at h
    · rename_i hs
      obtain ⟨lin, xs, n, h, he⟩ := enterBody_eq.1 h
      exact .enter lin xs n hs h he
    · rename_i hs
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true] at h
      obtain ⟨_, hh, h⟩ := h
      obtain ⟨lin, xs, hi, h⟩ := inviteBody_eq.1 h
      exact .invite lin xs hs hh.1 hh.2 hi h
  · rintro ⟨ho, h⟩
    refine ⟨(), ho, ?_⟩
    cases h with
    | enter lin xs n hs h he => rw [if_pos hs]; exact enterBody_eq.2 ⟨lin, xs, n, h, he⟩
    | invite lin xs hs hh hn hi h =>
      rw [if_neg hs]
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true]
      exact ⟨(), ⟨hh, hn⟩, inviteBody_eq.2 ⟨lin, xs, hi, h⟩⟩

/-! ## Leave -/

/-- `leave` by the member. The proof must open the commitment that the roster holds. -/
def departBody (ctx : Ctx A) (who : AccountId) (a : RosterArgs) : Body A := fun w r => do
  let lin ← currentLineage w.fam.base.lineage w.ledger who
  need (lin.contains a.participant && !lin.contains r.call.host)
  let xs ← seatsInLineage r.seats lin
  let d ← liveRow xs
  let p ← d.2.page
  let e ← (Rows.get (r.pages p) d.1).filter (·.sequence == d.2.sequence)
  need (e.commitment.isSome == r.call.isPrivate)
  need (proven ctx w.fam.base r.call a.artifacts d.1 d.2.sequence .leave
    (standing ctx r.call d.1 d.2.sequence e.commitment) e.commitment)
  let n ← r.vacate d.1 d.2 .undecided ctx.now
  pure ⟨some n, [d.1], chargeProof r.call a.artifacts⟩

/-- The IDs that a host's removal covers. A history that cannot be followed leaves the named one. -/
def evictionLineage (g : Lineage) (a : AccountId) : List AccountId :=
  if g.graphOk [a] = true then component g a else [a]

/-- The row that a ban of an absent account writes. Only an account that could join gets a new one. -/
def banTarget (w : World (State A)) (r : Room) (a : AccountId) (lin : List AccountId) (xs : Rows Seat) :
    Option (AccountId × Seat) :=
  match xs.head? with
  | some x => some x
  | none => (currentAccount w.fam w.ledger a).map fun b => (newOwner r lin b, {})

/-- `ban_absent`. -/
def banBody (a : AccountId) (lin : List AccountId) (xs : Rows Seat) : Body A := fun w r => do
  let d ← banTarget w r a lin xs
  if d.2.admission = .banned then pure {}
  else do
    let q ← r.retain xs.isEmpty
    let n ← q.keep d.1 { d.2 with admission := .banned }
    pure { room := some n }

/-- `revoke`. -/
def evictBody (ctx : Ctx A) (a : AccountId) : Body A := fun w r => do
  let lin := evictionLineage w.fam.base.lineage a
  need (!lin.contains r.call.host)
  let xs ← seatsInLineage r.seats lin
  if xs.any (fun x => x.2.page.isSome || x.2.admission == .invited) = true then do
    let q ← clearAll .invited xs r
    match xs.find? (·.2.page.isSome) with
    | some d => do
      let n ← q.vacate d.1 d.2 (if r.call.authenticated then .undecided else .banned) ctx.now
      pure { room := some n, touched := [d.1] }
    | none => pure { room := some q }
  else if r.call.authenticated then none
  else banBody a lin xs w r

/-- `leave`. A signer who names another account and is the host removes it. -/
def leaveBody (ctx : Ctx A) (who : AccountId) (a : RosterArgs) : Body A := fun w r => do
  need (openAt ctx.now r.call)
  let lin ← currentLineage w.fam.base.lineage w.ledger who
  if who ≠ a.participant ∧ lin.contains r.call.host = true then do
    need a.artifacts.empty
    evictBody ctx a.participant w r
  else departBody ctx who a w r

/-- Everything that a member's own departure checked. -/
structure Departs (ctx : Ctx A) (w : World (State A)) (r : Room) (who : AccountId) (a : RosterArgs)
    (lin : List AccountId) (xs : Rows Seat) (o : AccountId) (s : Seat) (p : Nat) (e : Presence)
    (n : Room) : Prop where
  lineage : currentLineage w.fam.base.lineage w.ledger who = some lin
  named : lin.contains a.participant = true
  guest : lin.contains r.call.host = false
  rows : seatsInLineage r.seats lin = some xs
  live : liveRow xs = some (o, s)
  page : s.page = some p
  entry : Rows.get (r.pages p) o = some e ∧ e.sequence = s.sequence
  mode : e.commitment.isSome = r.call.isPrivate
  proof : proven ctx w.fam.base r.call a.artifacts o s.sequence .leave
    (standing ctx r.call o s.sequence e.commitment) e.commitment = true
  result : r.vacate o s .undecided ctx.now = some n

theorem departBody_eq {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {x : Edit} : departBody ctx who a w r = some x ↔
      ∃ lin xs o s p e n, Departs ctx w r who a lin xs o s p e n ∧
        x = ⟨some n, [o], chargeProof r.call a.artifacts⟩ := by
  simp only [departBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.and_eq_true,
    Bool.not_eq_true', beq_iff_eq, Option.filter_eq_some_iff, Option.pure_def, Option.some.injEq]
  constructor
  · rintro ⟨lin, h1, _, ⟨h2, h3⟩, xs, h4, ⟨o, s⟩, h5, p, h6, e, h7, _, h8, _, h9, n, h10, rfl⟩
    exact ⟨lin, xs, o, s, p, e, n, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩, rfl⟩
  · rintro ⟨lin, xs, o, s, p, e, n, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩, rfl⟩
    exact ⟨lin, h1, (), ⟨h2, h3⟩, xs, h4, (o, s), h5, p, h6, e, h7, (), h8, (), h9, n, h10, rfl⟩

/-- The decision that the host's removal leaves on a member's row. -/
def evictDecision (r : Room) : Admission := if r.call.authenticated then .undecided else .banned

theorem evictDecision_ne (r : Room) : evictDecision r ≠ .invited := by
  unfold evictDecision; split <;> simp

theorem evictDecision_banned {r : Room} (h : evictDecision r = .banned) : r.call.authenticated = false := by
  cases ha : r.call.authenticated
  · rfl
  · simp [evictDecision, ha] at h

/-- What a host's removal does. -/
inductive Evicts (ctx : Ctx A) (w : World (State A)) (r : Room) (a : AccountId) (lin : List AccountId)
    (xs : Rows Seat) (x : Edit) : Prop
  | member (o : AccountId) (s : Seat) (q n : Room) (hl : liveRow xs = some (o, s))
      (hq : clearAll .invited xs r = some q) (hn : q.vacate o s (evictDecision r) ctx.now = some n)
      (he : x = { room := some n, touched := [o] })
  | invitation (q : Room) (hl : ∀ y ∈ xs, y.2.page = none) (hi : ∃ y ∈ xs, y.2.admission = .invited)
      (hq : clearAll .invited xs r = some q) (he : x = { room := some q })
  | banned (hr : r.call.authenticated = false) (hl : ∀ y ∈ xs, y.2.page = none ∧ y.2.admission ≠ .invited)
      (d : AccountId × Seat) (hd : xs.head? = some d) (hb : d.2.admission = .banned) (he : x = {})
  | ban (hr : r.call.authenticated = false) (hl : ∀ y ∈ xs, y.2.page = none ∧ y.2.admission ≠ .invited)
      (d : AccountId × Seat) (hd : xs.head? = some d ∨ xs = [] ∧
        ∃ b, currentAccount w.fam w.ledger a = some b ∧ d = (newOwner r lin b, {}))
      (hb : d.2.admission ≠ .banned) (n : Room)
      (hn : ((r.retain xs.isEmpty).bind fun q => q.keep d.1 { d.2 with admission := .banned }) = some n)
      (he : x = { room := some n })

/-- In decisive order the first live row is the first row. -/
theorem find_live {xs : Rows Seat} (h : xs.Pairwise fun a b => a.2.rank ≤ b.2.rank) :
    xs.find? (·.2.page.isSome) = liveRow xs := by
  cases xs with
  | nil => rfl
  | cons x xs =>
    unfold liveRow
    simp only [List.head?_cons, List.find?_cons, Option.filter_some]
    split
    · rename_i hp; simp [hp]
    · rename_i hp
      simp only [hp, Bool.false_eq_true, if_false, List.find?_eq_none]
      intro y hy hy'
      have h1 := (List.pairwise_cons.1 h).1 y hy
      rw [Seat.rank_zero.2 hy'] at h1
      exact absurd (Seat.rank_zero.1 (Nat.le_zero.1 h1)) (by simp [hp])

theorem evictBody_eq {ctx : Ctx A} {a : AccountId} {w : World (State A)} {r : Room} {x : Edit}
    (hs : Rows.Sorted r.seats) : evictBody ctx a w r = some x ↔
      (evictionLineage w.fam.base.lineage a).contains r.call.host = false ∧
      ∃ xs, seatsInLineage r.seats (evictionLineage w.fam.base.lineage a) = some xs ∧
        Evicts ctx w r a (evictionLineage w.fam.base.lineage a) xs x := by
  unfold evictBody
  generalize evictionLineage w.fam.base.lineage a = lin
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.not_eq_true']
  constructor
  · rintro ⟨_, h1, xs, h2, h⟩
    refine ⟨h1, xs, h2, ?_⟩
    have ho := (seatsInLineage_ranked hs h2).order
    split at h
    · rename_i hc
      simp only [Option.bind_eq_some_iff] at h
      obtain ⟨q, hq, h⟩ := h
      rw [find_live ho] at h
      split at h
      · rename_i d hd
        obtain ⟨o, s⟩ := d
        simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
        obtain ⟨n, hn, rfl⟩ := h
        exact .member o s q n hd hq hn rfl
      · rename_i hd
        cases h
        rw [← find_live ho] at hd
        have hd : ∀ y ∈ xs, y.2.page = none := by simpa [List.find?_eq_none] using hd
        refine .invitation q hd ?_ hq rfl
        simp only [List.any_eq_true, Bool.or_eq_true, beq_iff_eq] at hc
        obtain ⟨y, hy, hc⟩ := hc
        exact ⟨y, hy, hc.resolve_left (by simp [hd y hy])⟩
    · rename_i hc
      have hc : ∀ y ∈ xs, y.2.page = none ∧ y.2.admission ≠ .invited := by simpa using hc
      split at h
      · cases h
      · rename_i hr
        have hr : r.call.authenticated = false := by simpa using hr
        simp only [banBody, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
        obtain ⟨d, hd, h⟩ := h
        unfold banTarget at hd
        split at h
        · rename_i hb
          cases h
          split at hd
          · rename_i y hy; cases hd; exact .banned hr hc _ hy hb rfl
          · obtain ⟨b, _, rfl⟩ := Option.map_eq_some_iff.1 hd; cases hb
        · rename_i hb
          simp only [Option.bind_eq_some_iff, Option.pure_def, Option.some.injEq] at h
          obtain ⟨q, hq, n, hn, rfl⟩ := h
          refine .ban hr hc d ?_ hb n (by rw [hq]; exact hn) rfl
          split at hd
          · rename_i y hy; cases hd; exact .inl hy
          · rename_i hy
            obtain ⟨b, hb', rfl⟩ := Option.map_eq_some_iff.1 hd
            exact .inr ⟨List.head?_eq_none_iff.1 hy, b, hb', rfl⟩
  · rintro ⟨h1, xs, h2, h⟩
    refine ⟨(), h1, xs, h2, ?_⟩
    have ho := (seatsInLineage_ranked hs h2).order
    cases h with
    | member o s q n hl hq hn he =>
      have hm : (o, s) ∈ xs ∧ s.page.isSome = true := by
        simp only [liveRow, Option.filter_eq_some_iff] at hl
        exact ⟨List.mem_of_mem_head? hl.1, hl.2⟩
      rw [if_pos (List.any_eq_true.2 ⟨_, hm.1, by simp [hm.2]⟩)]
      simp only [Option.bind_eq_some_iff]
      refine ⟨q, hq, ?_⟩
      rw [find_live ho, hl]
      simp only [Option.bind_eq_some_iff]
      exact ⟨n, hn, congrArg some he.symm⟩
    | invitation q hl hi hq he =>
      obtain ⟨y, hy, hi⟩ := hi
      rw [if_pos (List.any_eq_true.2 ⟨_, hy, by simp [hi]⟩)]
      simp only [Option.bind_eq_some_iff]
      refine ⟨q, hq, ?_⟩
      have : xs.find? (·.2.page.isSome) = none := by simpa [List.find?_eq_none] using hl
      rw [this]
      exact congrArg some he.symm
    | banned hr hl d hd hb he =>
      rw [if_neg (by simpa using hl), if_neg (by simp [hr])]
      simp only [banBody, Option.bind_eq_bind, Option.bind_eq_some_iff]
      exact ⟨d, by rw [banTarget, hd], by rw [if_pos hb]; exact congrArg some he.symm⟩
    | ban hr hl d hd hb n hn he =>
      rw [if_neg (by simpa using hl), if_neg (by simp [hr])]
      simp only [banBody, Option.bind_eq_bind, Option.bind_eq_some_iff]
      refine ⟨d, ?_, ?_⟩
      · rcases hd with hd | ⟨hd, b, hb', rfl⟩
        · rw [banTarget, hd]
        · simp [banTarget, hd, hb']
      · rw [if_neg hb]
        obtain ⟨q, hq, hn⟩ := Option.bind_eq_some_iff.1 hn
        simp only [Option.bind_eq_some_iff]
        exact ⟨q, hq, n, hn, congrArg some he.symm⟩

/-- The two uses of `LeaveKaigi`. -/
inductive Leaves (ctx : Ctx A) (w : World (State A)) (r : Room) (who : AccountId) (a : RosterArgs)
    (x : Edit) : Prop
  | depart (lin : List AccountId) (xs : Rows Seat) (o : AccountId) (s : Seat) (p : Nat) (e : Presence)
      (n : Room) (h : Departs ctx w r who a lin xs o s p e n)
      (hx : x = ⟨some n, [o], chargeProof r.call a.artifacts⟩)
  | evict (hs : who ≠ a.participant) (hh : isHost w who r.call.host = true) (hn : a.artifacts.empty = true)
      (hx : evictBody ctx a.participant w r = some x)

theorem isHost_iff {w : World (State A)} {who host : AccountId} : isHost w who host = true ↔
    ∃ lin, currentLineage w.fam.base.lineage w.ledger who = some lin ∧ lin.contains host = true := by
  unfold isHost; rw [Option.any_eq_true]

theorem leaveBody_eq {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {r : Room}
    {x : Edit} : leaveBody ctx who a w r = some x ↔
      openAt ctx.now r.call = true ∧ Leaves ctx w r who a x := by
  simp only [leaveBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq]
  constructor
  · rintro ⟨_, ho, lin, hl, h⟩
    refine ⟨ho, ?_⟩
    split at h
    · rename_i ht
      simp only [Option.bind_eq_some_iff, need_eq] at h
      obtain ⟨_, hn, h⟩ := h
      exact .evict ht.1 (isHost_iff.2 ⟨lin, hl, ht.2⟩) hn h
    · obtain ⟨lin, xs, o, s, p, e, n, h, hx⟩ := departBody_eq.1 h
      exact .depart lin xs o s p e n h hx
  · rintro ⟨ho, h⟩
    refine ⟨(), ho, ?_⟩
    cases h with
    | depart lin xs o s p e n h hx =>
      refine ⟨lin, h.lineage, ?_⟩
      rw [if_neg (by rw [h.guest]; exact fun x => Bool.false_ne_true x.2)]
      exact departBody_eq.2 ⟨lin, xs, o, s, p, e, n, h, hx⟩
    | evict hs hh hn hx =>
      obtain ⟨lin, hl, hh⟩ := isHost_iff.1 hh
      refine ⟨lin, hl, ?_⟩
      rw [if_pos ⟨hs, hh⟩]
      simp only [Option.bind_eq_some_iff, need_eq]
      exact ⟨(), hn, hx⟩

/-! ## End -/

/-- Accounts whose index entry the end of a call can change. -/
def Room.parties (r : Room) : List AccountId :=
  r.call.host :: ((List.range r.call.pages.length).flatMap fun p => (r.pages p).map (·.1)) ++
    r.call.route.elim [] fun m => m.hops.map (·.relay)

/-- `end`. From the cutoff on anyone registered can close the call with only its name. -/
def endBody (ctx : Ctx A) (who : AccountId) (a : EndArgs) : Body A := fun w r => do
  need (!r.call.ended)
  if r.call.expires ≤ ctx.now then do
    need (a.endedAt.isNone && a.artifacts.empty && w.ledger.account who)
    let n ← r.close r.call.expires
    pure ⟨some n, r.parties, id⟩
  else do
    need (isHost w who r.call.host && a.endedAt.all (· == ctx.now))
    need (proven ctx w.fam.base r.call a.artifacts r.call.host 0 .finish r.call.inst r.call.hostCommitment)
    let n ← r.close ctx.now
    pure ⟨some n, r.parties, chargeProof r.call a.artifacts⟩

inductive Ends (ctx : Ctx A) (w : World (State A)) (r : Room) (who : AccountId) (a : EndArgs)
    (x : Edit) : Prop
  | expired (n : Room) (ht : r.call.expires ≤ ctx.now) (hr : w.ledger.account who = true)
      (he : a.endedAt = none) (ha : a.artifacts.empty = true) (hn : r.close r.call.expires = some n)
      (hx : x = ⟨some n, r.parties, id⟩)
  | host (n : Room) (ht : ctx.now < r.call.expires) (hh : isHost w who r.call.host = true)
      (he : ∀ t, a.endedAt = some t → t = ctx.now)
      (hp : proven ctx w.fam.base r.call a.artifacts r.call.host 0 .finish r.call.inst
        r.call.hostCommitment = true)
      (hn : r.close ctx.now = some n) (hx : x = ⟨some n, r.parties, chargeProof r.call a.artifacts⟩)

theorem endBody_eq {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w : World (State A)} {r : Room}
    {x : Edit} : endBody ctx who a w r = some x ↔
      r.call.ended = false ∧ Ends ctx w r who a x := by
  simp only [endBody, Option.bind_eq_bind, Option.bind_eq_some_iff, need_eq, Bool.not_eq_true']
  constructor
  · rintro ⟨_, ho, h⟩
    refine ⟨ho, ?_⟩
    split at h
    · rename_i ht
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true, Option.isNone_iff_eq_none,
        Option.pure_def, Option.some.injEq] at h
      obtain ⟨_, ⟨⟨h1, h2⟩, h3⟩, n, hn, rfl⟩ := h
      exact .expired n ht h3 h1 h2 hn rfl
    · rename_i ht
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true, Option.all_eq_true, beq_iff_eq,
        Option.pure_def, Option.some.injEq] at h
      obtain ⟨_, ⟨h1, h2⟩, _, h3, n, hn, rfl⟩ := h
      exact .host n (Nat.lt_of_not_le ht) h1 h2 h3 hn rfl
  · rintro ⟨ho, h⟩
    refine ⟨(), ho, ?_⟩
    cases h with
    | expired n ht hr he ha hn hx =>
      rw [if_pos ht]
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true, Option.isNone_iff_eq_none]
      exact ⟨(), ⟨⟨he, ha⟩, hr⟩, n, hn, congrArg some hx.symm⟩
    | host n ht hh he hp hn hx =>
      rw [if_neg (Nat.not_le.2 ht)]
      simp only [Option.bind_eq_some_iff, need_eq, Bool.and_eq_true, Option.all_eq_true, beq_iff_eq]
      exact ⟨(), ⟨hh, he⟩, (), hp, n, hn, congrArg some hx.symm⟩

end Iroha.Isi.KaigiSession
