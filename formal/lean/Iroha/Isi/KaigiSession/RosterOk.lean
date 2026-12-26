import Iroha.Isi.KaigiSession.Roster

/-! Every roster change keeps the structure of the call, and a departure, an eviction and the end of a
call always find room for what they write. -/

namespace Iroha.Isi.KaigiSession

theorem vacant_of_page {s : Seat} {b : Bool} {p : Nat} (h : s.page = some p) : s.vacant b = false := by
  simp [Seat.vacant, h]

theorem cleared_live {b : Bool} {d : Admission} {s : Seat} {p : Nat} (h : s.page = some p) :
    cleared b d s = some s := by simp [cleared, h]

/-! ## Decisions about absent rows -/

/-- `r` after the listed absent rows lost the decision `d`. -/
def withdrawn (r : Room) (d : Admission) (xs : Rows Seat) : Room :=
  { r with
    seats := clearRows r.call.isPrivate d xs r.seats
    call := { r.call with retained := (clearRows r.call.isPrivate d xs r.seats).length } }

/-- A list of current rows with distinct owners. -/
structure Current (seats xs : Rows Seat) : Prop where
  distinct : (xs.map (·.1)).Nodup
  mem : ∀ a s, (a, s) ∈ xs → Rows.get seats a = some s

theorem Ranked.current {seats : Rows Seat} {lin : List AccountId} {xs : Rows Seat}
    (h : Ranked seats lin xs) : Current seats xs :=
  ⟨h.distinct, fun a s hm => ((h.mem a s).1 hm).1⟩

theorem Current.tail {seats xs : Rows Seat} {x : AccountId × Seat} (h : Current seats (x :: xs)) :
    Current seats xs :=
  ⟨(List.nodup_cons.1 h.distinct).2, fun a s hm => h.mem a s (List.mem_cons_of_mem _ hm)⟩

theorem get_clearRows {b : Bool} {d : Admission} {seats xs : Rows Seat} (hs : Rows.Sorted seats)
    (hx : Current seats xs) (a : AccountId) :
    Rows.get (clearRows b d xs seats) a =
      if a ∈ xs.map (·.1) then (Rows.get seats a).bind (cleared b d) else Rows.get seats a :=
  (clearRows_facts hs hx.distinct hx.mem).2.2.2 a

/-- A row after decisions were withdrawn comes from the same row before. -/
theorem get_clearRows_some {b : Bool} {d : Admission} {seats xs : Rows Seat} (hs : Rows.Sorted seats)
    (hx : Current seats xs) {a : AccountId} {t : Seat} (h : Rows.get (clearRows b d xs seats) a = some t) :
    ∃ s, Rows.get seats a = some s ∧ (t = s ∨ cleared b d s = some t) := by
  rw [get_clearRows hs hx] at h
  split at h
  · obtain ⟨s, h1, h2⟩ := Option.bind_eq_some_iff.1 h; exact ⟨s, h1, .inr h2⟩
  · exact ⟨t, h, .inl rfl⟩

theorem get_clearRows_live {b : Bool} {d : Admission} {seats xs : Rows Seat} (hs : Rows.Sorted seats)
    (hx : Current seats xs) {a : AccountId} {s : Seat} {p : Nat} (h : Rows.get seats a = some s)
    (hp : s.page = some p) : Rows.get (clearRows b d xs seats) a = some s := by
  rw [get_clearRows hs hx]
  split
  · simp [h, cleared_live hp]
  · exact h

theorem SeatOk.cleared {r : Room} {a : AccountId} {s t : Seat} {d : Admission} (h : SeatOk r a s)
    (hc : cleared r.call.isPrivate d s = some t) : SeatOk r a t := by
  obtain ⟨h1, h2, ⟨rfl, _⟩ | ⟨h3, _, h5, h6⟩⟩ := cleared_some hc
  · exact h
  · exact ⟨h1 ▸ h.sequence, h.member, h6, fun e => by simp [h5] at e, fun e => by simp [h5] at e,
      fun p hp => by rw [h2, h3] at hp; cases hp⟩

theorem withdrawn_ok {r : Room} (h : r.Ok) (ho : r.call.ended = false) {d : Admission} {xs : Rows Seat}
    (hx : Current r.seats xs) : (withdrawn r d xs).Ok := by
  obtain ⟨f1, f2, _, _⟩ := clearRows_facts (p := r.call.isPrivate) (d := d) h.seatsSorted hx.distinct hx.mem
  refine ⟨f1, h.pagesSorted, h.depositsSorted, rfl, h.opened, h.counts, fun p a e hg => ?_, fun _ => ?_,
    fun _ a t hg => ?_, fun _ p a e hg => ?_⟩
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  · exact f2.trans (h.live ho)
  · obtain ⟨s, hs, ht⟩ := get_clearRows_some h.seatsSorted hx hg
    have := h.seat ho a s hs
    have k : SeatOk r a t := by
      rcases ht with rfl | ht
      · exact this
      · exact this.cleared ht
    exact ⟨k.sequence, k.member, k.useful, k.invited, k.banned, k.live⟩
  · obtain ⟨s, hs, hp⟩ := h.owned ho p a e hg
    exact ⟨s, get_clearRows_live h.seatsSorted hx hs hp, hp⟩

/-! ## Entering -/

/-- The row with which an account enters: its decisive retained row, or a new one. -/
inductive Arrival (r : Room) (owner : AccountId) (s : Seat) (others : Rows Seat) : Bool → Prop
  | again (h : Rows.get r.seats owner = some s) (hc : Current r.seats ((owner, s) :: others)) :
      Arrival r owner s others false
  | first (h : Rows.get r.seats owner = none) (hs : s = {}) (hx : others = []) :
      Arrival r owner s others true

def enteredSeats (r : Room) (owner : AccountId) (s : Seat) (others : Rows Seat) : Rows Seat :=
  Rows.set (clearRows r.call.isPrivate .invited others r.seats) owner
    { s with page := some (firstRoom r.call.pages), admission := .undecided }

def entered (r : Room) (owner : AccountId) (s : Seat) (others : Rows Seat) (commitment : Option Nat)
    (now : Nat) : Room where
  call := { r.call with
    epoch := r.call.epoch + 1
    pages := setPage r.call.pages (firstRoom r.call.pages)
      ((r.pages (firstRoom r.call.pages)).length + 1)
    retained := (enteredSeats r owner s others).length }
  pages := put r.pages (firstRoom r.call.pages) (Rows.set (r.pages (firstRoom r.call.pages)) owner
    ⟨none, commitment, s.sequence, r.call.epoch + 1⟩)
  seats := enteredSeats r owner s others
  deposits := Rows.modify r.deposits owner (·.resume now)

/-- The exact result of entering, and the only ways in which it is refused. -/
theorem enter_iff {r r' : Room} (h : r.Ok) {owner : AccountId} {s : Seat} {others : Rows Seat}
    {fresh : Bool} (ha : Arrival r owner s others fresh) {commitment : Option Nat} {now : Nat} :
    ((r.retain fresh).bind fun q => q.enter owner s others commitment now) = some r' ↔
      (fresh = true → r.call.retained < maxRetained) ∧ r.call.epoch < u64Max ∧
      (firstRoom r.call.pages = r.call.pages.length → firstRoom r.call.pages < maxPages) ∧
      (r.pages (firstRoom r.call.pages)).length < pageSeats ∧
      Rows.get (r.pages (firstRoom r.call.pages)) owner = none ∧
      r' = entered r owner s others commitment now := by
  cases ha with
  | again hg hc =>
    have hc' := hc.tail
    have hno : owner ∉ others.map (·.1) := (List.nodup_cons.1 hc.distinct).1
    simp only [Room.retain, Bool.false_eq_true, if_false, Option.bind_some, Room.enter]
    rw [clearAll_eq h.seatsSorted h.retained hc'.distinct hc'.mem, Option.bind_some]
    dsimp only
    have hl : (enteredSeats r owner s others).length =
        (clearRows r.call.isPrivate .invited others r.seats).length := by
      unfold enteredSeats
      rw [Rows.length_set (clearRows_facts h.seatsSorted hc'.distinct hc'.mem).1,
        get_clearRows h.seatsSorted hc', if_neg hno, hg]
      rfl
    split
    · rename_i hcond
      obtain ⟨h1, h2, h3, h4⟩ := hcond
      simp only [Option.some.injEq]
      have e : (Rows.set (r.pages (firstRoom r.call.pages)) owner
          (⟨none, commitment, s.sequence, r.call.epoch + 1⟩ : Presence)).length =
          (r.pages (firstRoom r.call.pages)).length + 1 := by
        rw [Rows.length_set (h.pagesSorted _), h4]; rfl
      rw [e]
      unfold entered
      rw [hl]
      constructor
      · rintro rfl; exact ⟨by simp, h1, h2, h3, h4, rfl⟩
      · rintro ⟨_, _, _, _, _, rfl⟩; rfl
    · rename_i hcond
      constructor
      · intro hx; cases hx
      · rintro ⟨_, h1, h2, h3, h4, _⟩; exact absurd ⟨h1, h2, h3, h4⟩ hcond
  | first hg hs hx =>
    subst hs hx
    have hl : (enteredSeats r owner {} []).length = r.call.retained + 1 := by
      unfold enteredSeats clearRows
      rw [Rows.length_set h.seatsSorted, hg, h.retained]; rfl
    by_cases hroom : r.call.retained < maxRetained
    · simp only [Room.retain, if_true, if_pos hroom, Option.bind_some, Room.enter, clearAll]
      split
      · rename_i hcond
        obtain ⟨h1, h2, h3, h4⟩ := hcond
        simp only [Option.some.injEq]
        have e : (Rows.set (r.pages (firstRoom r.call.pages)) owner
            (⟨none, commitment, ({} : Seat).sequence, r.call.epoch + 1⟩ : Presence)).length =
            (r.pages (firstRoom r.call.pages)).length + 1 := by
          rw [Rows.length_set (h.pagesSorted _), h4]; rfl
        rw [e]
        unfold entered
        rw [hl]
        constructor
        · rintro rfl; exact ⟨fun _ => hroom, h1, h2, h3, h4, rfl⟩
        · rintro ⟨_, _, _, _, _, rfl⟩; rfl
      · rename_i hcond
        constructor
        · intro hx; cases hx
        · rintro ⟨_, h1, h2, h3, h4, _⟩; exact absurd ⟨h1, h2, h3, h4⟩ hcond
    · simp only [Room.retain, if_true, if_neg hroom, Option.bind_none]
      constructor
      · intro hx; cases hx
      · rintro ⟨h0, _⟩; exact absurd (h0 trivial) hroom

/-- What an arrival tells about the decisive row and the rows that lose their invitation. -/
theorem Arrival.facts {r : Room} {owner : AccountId} {s : Seat} {others : Rows Seat}
    {fresh : Bool} (ha : Arrival r owner s others fresh) :
    Current r.seats others ∧ owner ∉ others.map (·.1) ∧
      ((Rows.get r.seats owner = some s) ∨ (Rows.get r.seats owner = none ∧ s = {})) := by
  cases ha with
  | again hg hc => exact ⟨hc.tail, (List.nodup_cons.1 hc.distinct).1, .inl hg⟩
  | first hg hs hx => subst hx; exact ⟨⟨by simp, by simp⟩, by simp, .inr ⟨hg, hs⟩⟩

theorem entered_ok {r : Room} (h : r.Ok) (ho : r.call.ended = false) {owner : AccountId} {s : Seat}
    {others : Rows Seat} {fresh : Bool} (ha : Arrival r owner s others fresh) (hp : s.page = none)
    (hh : owner ≠ r.call.host) {commitment : Option Nat} (hcm : commitment.isSome = r.call.isPrivate)
    (hn : Rows.get (r.pages (firstRoom r.call.pages)) owner = none) (now : Nat) :
    (entered r owner s others commitment now).Ok := by
  obtain ⟨hc, hno, hrow⟩ := ha.facts
  obtain ⟨f1, f2, _, _⟩ := clearRows_facts (p := r.call.isPrivate) (d := .invited) h.seatsSorted
    hc.distinct hc.mem
  have hseq : 1 ≤ s.sequence := by
    rcases hrow with hg | ⟨_, rfl⟩
    · exact (h.seat ho owner s hg).sequence
    · exact Nat.le_refl 1
  have hold : Rows.get (clearRows r.call.isPrivate .invited others r.seats) owner =
      Rows.get r.seats owner := by rw [get_clearRows h.seatsSorted hc, if_neg hno]
  have hi := firstRoom_le r.call.pages
  have hget (b : AccountId) : Rows.get (enteredSeats r owner s others) b =
      if b = owner then some { s with page := some (firstRoom r.call.pages), admission := .undecided }
      else Rows.get (clearRows r.call.isPrivate .invited others r.seats) b := Rows.get_set _ _ _ _
  refine ⟨Rows.sorted_set f1 _ _, fun p => ?_, Rows.sorted_modify h.depositsSorted _ _, rfl, ?_,
    fun p => ?_, fun p a e hg => ?_, fun _ => ?_, fun _ a t hg => ?_, fun _ p a e hg => ?_⟩
  · show Rows.Sorted (put r.pages _ _ p)
    unfold put
    split
    · exact Rows.sorted_set (h.pagesSorted _) _ _
    · exact h.pagesSorted p
  · show r.call.openDeposits = (Rows.modify r.deposits owner _).length
    rw [Rows.length_modify h.depositsSorted]; exact h.opened
  · show (put r.pages _ _ p).length = (setPage r.call.pages _ _).getD p 0
    rw [setPage_getD hi]
    unfold put
    split
    · rw [Rows.length_set (h.pagesSorted _), hn]; rfl
    · exact h.counts p
  · change Rows.get (put r.pages _ _ p) a = some e at hg
    unfold put at hg
    split at hg
    · rw [Rows.get_set] at hg
      split at hg
      · cases hg
        exact ⟨⟨Nat.succ_le_succ (Nat.zero_le _), Nat.le_refl _⟩, hseq, hcm⟩
      · have := h.presence _ a e hg
        exact ⟨⟨this.epoch.1, Nat.le_succ_of_le this.epoch.2⟩, this.sequence, this.commitment⟩
    · have := h.presence p a e hg
      exact ⟨⟨this.epoch.1, Nat.le_succ_of_le this.epoch.2⟩, this.sequence, this.commitment⟩
  · show Rows.sum Seat.present (enteredSeats r owner s others) = (setPage r.call.pages _ _).sum
    have h1 := Rows.sum_set f1 Seat.present owner
      { s with page := some (firstRoom r.call.pages), admission := .undecided }
    have h2 := setPage_sum hi ((r.pages (firstRoom r.call.pages)).length + 1)
    rw [← h.counts] at h2
    have h3 : ((Rows.get r.seats owner).map Seat.present).getD 0 = 0 := by
      rcases hrow with hg | ⟨hg, _⟩ <;> simp [hg, Seat.present, hp]
    rw [hold, h3, f2, h.live ho] at h1
    have h4 : ({ s with page := some (firstRoom r.call.pages), admission := .undecided } : Seat).present = 1 :=
      rfl
    unfold enteredSeats
    omega
  · change Rows.get (enteredSeats r owner s others) a = some t at hg
    rw [hget] at hg
    split at hg
    · rename_i e; subst e
      cases hg
      refine ⟨hseq, hh, rfl, fun x => ?_, fun x => ?_, fun p hx => ?_⟩
      · cases x
      · cases x
      · cases hx
        refine ⟨rfl, ⟨none, commitment, s.sequence, r.call.epoch + 1⟩, ?_, rfl⟩
        show Rows.get (put r.pages _ _ _) a = _
        rw [put_at, Rows.get_set, if_pos rfl]
    · rename_i hne
      obtain ⟨s', hs', ht⟩ := get_clearRows_some h.seatsSorted hc hg
      have k : SeatOk r a t := by
        rcases ht with rfl | ht
        · exact h.seat ho a t hs'
        · exact (h.seat ho a s' hs').cleared ht
      refine ⟨k.sequence, k.member, k.useful, k.invited, k.banned, fun p hx => ?_⟩
      obtain ⟨k1, e, k2, k3⟩ := k.live p hx
      refine ⟨k1, e, ?_, k3⟩
      show Rows.get (put r.pages _ _ p) a = _
      unfold put
      split
      · rename_i hpi; rw [Rows.get_set, if_neg hne, ← hpi]; exact k2
      · exact k2
  · change Rows.get (put r.pages _ _ p) a = some e at hg
    show ∃ s', Rows.get (enteredSeats r owner s others) a = some s' ∧ _
    rw [hget]
    unfold put at hg
    split at hg
    · rename_i hpi
      rw [Rows.get_set] at hg
      split at hg
      · rename_i hae; exact ⟨_, if_pos hae, by rw [hpi]⟩
      · rename_i hae
        rw [if_neg hae]
        obtain ⟨s', hs', hp'⟩ := h.owned ho _ a e hg
        exact ⟨s', get_clearRows_live h.seatsSorted hc hs' hp', by rw [hpi]; exact hp'⟩
    · obtain ⟨s', hs', hp'⟩ := h.owned ho p a e hg
      have hae : a ≠ owner := by
        rintro rfl
        rcases hrow with hg' | ⟨hg', _⟩
        · rw [hs'] at hg'; cases hg'; rw [hp] at hp'; cases hp'
        · rw [hs'] at hg'; cases hg'
      rw [if_neg hae]
      exact ⟨s', get_clearRows_live h.seatsSorted hc hs' hp', hp'⟩

/-! ## Leaving -/

/-- The retained row of a member who left. -/
def leftSeat (s : Seat) (decision : Admission) : Seat :=
  { sequence := s.sequence + 1, page := none, admission := decision }

def vacated (r : Room) (owner : AccountId) (s : Seat) (p : Nat) (decision : Admission) (now : Nat) : Room where
  call := { r.call with
    epoch := r.call.epoch + 1
    pages := trim (r.call.pages.set p (Rows.del (r.pages p) owner).length)
    retained := (keepRows r.call.isPrivate r.seats owner (leftSeat s decision)).length }
  pages := put r.pages p (Rows.del (r.pages p) owner)
  seats := keepRows r.call.isPrivate r.seats owner (leftSeat s decision)
  deposits := Rows.modify r.deposits owner (·.depart r.call.closes now)

/-- A live member can always be taken out, as long as the two counters can count. -/
theorem vacate_iff {r r' : Room} (h : r.Ok) (ho : r.call.ended = false) {owner : AccountId} {s : Seat}
    {p : Nat} (hg : Rows.get r.seats owner = some s) (hp : s.page = some p) {decision : Admission}
    {now : Nat} :
    r.vacate owner s decision now = some r' ↔
      r.call.epoch < u64Max ∧ s.sequence < u64Max ∧ r' = vacated r owner s p decision now := by
  obtain ⟨_, e, he, _⟩ := (h.seat ho owner s hg).live p hp
  have hl := h.listed he
  simp only [Room.vacate, hp, Option.bind_some, he]
  by_cases hc : r.call.epoch < u64Max ∧ s.sequence < u64Max
  · rw [if_pos ⟨hl, hc.1, hc.2⟩, keep_eq (old := s) (by exact h.seatsSorted) (by exact h.retained)
      (by exact hg)]
    simp only [Option.map_some, Option.some.injEq]
    constructor
    · rintro rfl; exact ⟨hc.1, hc.2, rfl⟩
    · rintro ⟨_, _, rfl⟩; rfl
  · rw [if_neg (fun x => hc ⟨x.2.1, x.2.2⟩)]
    constructor
    · intro hx; cases hx
    · rintro ⟨h1, h2, _⟩; exact absurd ⟨h1, h2⟩ hc

theorem left_absent (s : Seat) (d : Admission) : (leftSeat s d).present = 0 := rfl

theorem vacated_ok {r : Room} (h : r.Ok) (ho : r.call.ended = false) {owner : AccountId} {s : Seat}
    {p : Nat} (hg : Rows.get r.seats owner = some s) (hp : s.page = some p) {decision : Admission}
    (hi : decision ≠ .invited) (hb : decision = .banned → r.call.authenticated = false) (now : Nat) :
    (vacated r owner s p decision now).Ok := by
  obtain ⟨_, e, he, _⟩ := (h.seat ho owner s hg).live p hp
  have hl := h.listed he
  have hdel : (Rows.del (r.pages p) owner).length + 1 = (r.pages p).length := by
    have := Rows.length_del (h.pagesSorted p) owner
    have hpos := Rows.length_pos_of_get he
    rw [he] at this
    simp only [Option.isSome_some, if_true] at this
    omega
  have hget := get_keepRows (p := r.call.isPrivate) h.seatsSorted owner (s := leftSeat s decision)
  refine ⟨keepRows_sorted h.seatsSorted _ _, fun q => ?_, Rows.sorted_modify h.depositsSorted _ _, rfl, ?_,
    fun q => ?_, fun q a x hx => ?_, fun _ => ?_, fun _ a t ht => ?_, fun _ q a x hx => ?_⟩
  · show Rows.Sorted (put r.pages _ _ q)
    unfold put
    split
    · exact Rows.sorted_del (h.pagesSorted _) _
    · exact h.pagesSorted q
  · show r.call.openDeposits = (Rows.modify r.deposits owner _).length
    rw [Rows.length_modify h.depositsSorted]; exact h.opened
  · show (put r.pages _ _ q).length = (trim (r.call.pages.set p _)).getD q 0
    rw [trim_getD, getD_set _ hl]
    unfold put
    split
    · rfl
    · exact h.counts q
  · have hx' : ∃ q, Rows.get (r.pages q) a = some x := by
      change Rows.get (put r.pages _ _ q) a = some x at hx
      unfold put at hx
      split at hx
      · rw [Rows.get_del (h.pagesSorted p)] at hx
        split at hx
        · cases hx
        · exact ⟨p, hx⟩
      · exact ⟨q, hx⟩
    obtain ⟨q', hq⟩ := hx'
    have := h.presence q' a x hq
    exact ⟨⟨this.epoch.1, Nat.le_succ_of_le this.epoch.2⟩, this.sequence, this.commitment⟩
  · show Rows.sum Seat.present (keepRows _ _ _ _) = (trim (r.call.pages.set p _)).sum
    have h1 := present_keepRows (p := r.call.isPrivate) h.seatsSorted hg (leftSeat s decision)
    have h2 := sum_set r.call.pages hl (Rows.del (r.pages p) owner).length
    rw [← h.counts] at h2
    have h3 : s.present = 1 := by simp [Seat.present, hp]
    rw [h.live ho, left_absent, h3] at h1
    rw [trim_sum]; omega
  · change Rows.get (keepRows _ _ _ _) a = some t at ht
    rw [hget] at ht
    split at ht
    · rename_i hae
      split at ht
      · cases ht
      · rename_i hv
        cases ht
        refine ⟨Nat.succ_le_succ (Nat.zero_le _), hae ▸ (h.seat ho owner s hg).member, by simpa using hv,
          fun x => absurd x hi, hb, fun q hq => by cases hq⟩
    · rename_i hae
      have k := h.seat ho a t ht
      refine ⟨k.sequence, k.member, k.useful, k.invited, k.banned, fun q hq => ?_⟩
      obtain ⟨k1, x, k2, k3⟩ := k.live q hq
      refine ⟨k1, x, ?_, k3⟩
      show Rows.get (put r.pages _ _ q) a = _
      unfold put
      split
      · rename_i hqp; rw [Rows.get_del (h.pagesSorted p), if_neg hae, ← hqp]; exact k2
      · exact k2
  · change Rows.get (put r.pages _ _ q) a = some x at hx
    show ∃ t, Rows.get (keepRows _ _ _ _) a = some t ∧ _
    have key : a ≠ owner ∧ Rows.get (r.pages q) a = some x := by
      unfold put at hx
      split at hx
      · rename_i hqp
        rw [Rows.get_del (h.pagesSorted p)] at hx
        split at hx
        · cases hx
        · rename_i hae; exact ⟨hae, hqp ▸ hx⟩
      · rename_i hqp
        refine ⟨?_, hx⟩
        rintro rfl
        obtain ⟨t, ht, hq⟩ := h.owned ho q a x hx
        rw [hg] at ht; cases ht
        rw [hp] at hq; cases hq; exact hqp rfl
    obtain ⟨t, ht, hq⟩ := h.owned ho q a x key.2
    exact ⟨t, by rw [hget, if_neg key.1]; exact ht, hq⟩

/-- A departure needs no room: whatever the call holds, the header after it is within its bounds. -/
theorem vacated_bounded {r : Room} (h : r.Ok) (hb : r.call.Bounded) (ho : r.call.ended = false)
    {owner : AccountId} {s : Seat} {p : Nat} (hg : Rows.get r.seats owner = some s)
    (hp : s.page = some p) {decision : Admission} (hi : decision ≠ .invited)
    (hd : decision = .banned → r.call.authenticated = false) (now : Nat) :
    (vacated r owner s p decision now).call.Bounded := by
  have hok := vacated_ok h ho hg hp hi hd now
  obtain ⟨_, e, he, _⟩ := (h.seat ho owner s hg).live p hp
  have hl := h.listed he
  have hle : (vacated r owner s p decision now).call.live ≤ r.call.live := by
    show (trim (r.call.pages.set p _)).sum ≤ r.call.pages.sum
    rw [trim_sum]
    have h2 := sum_set r.call.pages hl (Rows.del (r.pages p) owner).length
    rw [← h.counts] at h2
    have h3 := Rows.length_del (h.pagesSorted p) owner
    split at h3 <;> omega
  have hret : (vacated r owner s p decision now).call.retained ≤ r.call.retained := by
    show (keepRows _ _ _ _).length ≤ _
    rw [length_keepRows h.seatsSorted hg, h.retained]; omega
  refine ⟨hb.limit, hb.profile, hb.commitment, ?_, trim_last _, fun n hn => ?_, Nat.le_trans hle hb.live,
    Nat.le_trans hret hb.retained, hb.capacity, .inl ⟨ho, ?_, hok.live_le ho⟩, hb.duration, hb.gas, hb.route, hb.tariff,
    hb.deposits⟩
  · refine Nat.le_trans (trim_length _) ?_
    rw [List.length_set]; exact hb.length
  · rcases List.mem_or_eq_of_mem_set (trim_mem hn) with hm | rfl
    · exact hb.page n hm
    · rw [Rows.length_del (h.pagesSorted p)]
      have : (r.pages p).length ≤ pageSeats := by
        rw [h.counts p, List.getD_eq_getElem?_getD, List.getElem?_eq_getElem hl]
        exact hb.page _ (List.getElem_mem hl)
      split <;> omega
  · rcases hb.status with hx | hx
    · exact hx.2.1
    · rw [ho] at hx; cases hx.1

/-! ## Closing and pruning -/

/-- `r` without its first 256 retained rows. -/
def pruned (r : Room) : Room :=
  { r with
    seats := r.seats.drop pruneSeats
    call := { r.call with retained := (r.seats.drop pruneSeats).length } }

/-- Rows that the header counts can always be removed. -/
theorem prune_eq {r : Room} (h : r.call.retained = r.seats.length) : r.prune = some (pruned r) := by
  have e : r.call.retained - min pruneSeats r.seats.length = (r.seats.drop pruneSeats).length := by
    rw [h, List.length_drop]; omega
  unfold Room.prune
  dsimp only
  rw [if_pos (by rw [h]; exact Nat.min_le_right _ _), e]
  rfl

theorem pruned_ok {r : Room} (h : r.Ok) (ho : r.call.ended = true) : (pruned r).Ok := by
  refine ⟨Rows.sorted_drop h.seatsSorted _, h.pagesSorted, h.depositsSorted, rfl, h.opened, h.counts,
    fun p a e hg => ?_, fun hx => ?_, fun hx => ?_, fun hx => ?_⟩
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  all_goals (have hx : r.call.ended = false := hx; rw [ho] at hx; cases hx)

/-- A closed call keeps every seat row until the retention time has passed. -/
def closed (r : Room) (endedAt : Nat) : Room :=
  { r with
    call := { r.call with
      route := none, pages := [], epoch := r.call.epoch + 1, ended := true, endedAt := some endedAt }
    pages := fun p => if p < r.call.pages.length then [] else r.pages p }

/-- Only a saturated epoch counter could refuse the end of a call. -/
theorem close_iff {r r' : Room} {t : Nat} :
    r.close t = some r' ↔ r.call.epoch < u64Max ∧ r' = closed r t := by
  unfold Room.close
  split
  · rename_i he
    simp only [Option.some.injEq]
    exact ⟨fun x => ⟨he, x.symm⟩, fun x => x.2.symm⟩
  · rename_i he
    exact ⟨fun x => (nomatch x), fun x => absurd x.1 he⟩

theorem closed_pages {r : Room} (h : r.Ok) (t p : Nat) : (closed r t).pages p = [] := by
  show (if p < r.call.pages.length then [] else r.pages p) = []
  split
  · rfl
  · rename_i hl
    have := h.counts p
    rw [List.getD_eq_getElem?_getD, List.getElem?_eq_none (Nat.not_lt.1 hl)] at this
    exact List.length_eq_zero_iff.1 this

theorem closed_ok {r : Room} (h : r.Ok) (t : Nat) : (closed r t).Ok := by
  refine ⟨h.seatsSorted, fun p => ?_, h.depositsSorted, h.retained, h.opened, fun p => ?_,
    fun p a e hg => ?_, fun hx => ?_, fun hx => ?_, fun hx => ?_⟩
  · rw [closed_pages h]; exact Rows.sorted_nil
  · rw [closed_pages h]; rfl
  · rw [closed_pages h] at hg; cases hg
  all_goals cases hx

/-- Closing needs no room either. -/
theorem closed_bounded {r : Room} (hb : r.call.Bounded) {t : Nat} (h1 : r.call.createdAt ≤ t)
    (h2 : t ≤ r.call.expires) (h3 : r.call.duration ≤ t - r.call.createdAt) :
    (closed r t).call.Bounded := by
  refine ⟨hb.limit, hb.profile, hb.commitment, Nat.zero_le _, by simp [closed], ?_, Nat.zero_le _,
    hb.retained, hb.capacity, .inr ⟨rfl, ⟨t, rfl, h1, h2⟩, rfl, rfl⟩, h3, hb.gas, ?_, hb.tariff, hb.deposits⟩
  · intro n hn; cases hn
  · intro m hm; cases hm

/-! ## Media keys -/

theorem setSeatKey_ok {r : Room} (h : r.Ok) (owner : AccountId) (p : Nat) (key : Option Nat) :
    (r.setSeatKey owner p key).Ok := by
  have hget (q : Nat) (a : AccountId) : Rows.get ((r.setSeatKey owner p key).pages q) a =
      if q = p ∧ a = owner then (Rows.get (r.pages p) owner).map
        fun e => { e with mediaKey := key, epoch := r.call.epoch + 1 } else Rows.get (r.pages q) a := by
    show Rows.get (put r.pages p _ q) a = _
    unfold put
    by_cases hq : q = p
    · subst hq; simp [Rows.get_modify]
    · simp [hq]
  have hcase {q : Nat} {a : AccountId} {e : Presence}
      (hg : Rows.get ((r.setSeatKey owner p key).pages q) a = some e) :
      ∃ x, Rows.get (r.pages q) a = some x ∧ (e = x ∨ e = { x with mediaKey := key, epoch := r.call.epoch + 1 }) := by
    rw [hget] at hg
    split at hg
    · rename_i hqa
      obtain ⟨x, hx, rfl⟩ := Option.map_eq_some_iff.1 hg
      exact ⟨x, by rw [hqa.1, hqa.2]; exact hx, .inr rfl⟩
    · exact ⟨e, hg, .inl rfl⟩
  refine ⟨h.seatsSorted, fun q => ?_, h.depositsSorted, h.retained, h.opened, fun q => ?_,
    fun q a e hg => ?_, h.live, fun hx a s hs => ?_, fun hx q a e hg => ?_⟩
  · show Rows.Sorted (put r.pages p _ q)
    unfold put
    split
    · exact Rows.sorted_modify (h.pagesSorted _) _ _
    · exact h.pagesSorted q
  · show (put r.pages p _ q).length = r.call.pages.getD q 0
    unfold put
    split
    · rename_i e; rw [Rows.length_modify (h.pagesSorted p), e]; exact h.counts p
    · exact h.counts q
  · obtain ⟨x, hx, he⟩ := hcase hg
    have k := h.presence q a x hx
    rcases he with rfl | rfl
    · exact ⟨⟨k.epoch.1, Nat.le_succ_of_le k.epoch.2⟩, k.sequence, k.commitment⟩
    · exact ⟨⟨Nat.succ_le_succ (Nat.zero_le _), Nat.le_refl _⟩, k.sequence, k.commitment⟩
  · have k := h.seat hx a s hs
    refine ⟨k.sequence, k.member, k.useful, k.invited, k.banned, fun q hq => ?_⟩
    obtain ⟨k1, e, k2, k3⟩ := k.live q hq
    refine ⟨k1, ?_⟩
    rw [hget]
    split
    · rename_i hqa
      obtain ⟨rfl, rfl⟩ := hqa
      exact ⟨{ e with mediaKey := key, epoch := r.call.epoch + 1 }, by rw [k2]; rfl, k3⟩
    · exact ⟨e, k2, k3⟩
  · obtain ⟨x, hx', _⟩ := hcase hg
    exact h.owned hx q a x hx'

/-- Header fields that neither count rows nor describe the members. -/
theorem Room.Ok.header {r : Room} (h : r.Ok) {c : Call} (h1 : c.retained = r.call.retained)
    (h2 : c.openDeposits = r.call.openDeposits) (h3 : c.pages = r.call.pages)
    (h4 : c.ended = r.call.ended) (h5 : c.host = r.call.host) (h6 : c.isPrivate = r.call.isPrivate)
    (h7 : c.authenticated = r.call.authenticated) (h8 : r.call.epoch ≤ c.epoch) :
    Room.Ok { r with call := c } := by
  refine ⟨h.seatsSorted, h.pagesSorted, h.depositsSorted, h1.trans h.retained, h2.trans h.opened,
    fun p => ?_, fun p a e hg => ?_, fun hx => ?_, fun hx a s hs => ?_, fun hx => h.owned (h4 ▸ hx)⟩
  · show _ = c.pages.getD p 0; rw [h3]; exact h.counts p
  · have := h.presence p a e hg
    exact ⟨⟨this.epoch.1, Nat.le_trans this.epoch.2 h8⟩, this.sequence, this.commitment.trans h6.symm⟩
  · show _ = c.pages.sum; rw [h3]; exact h.live (h4 ▸ hx)
  · have k := h.seat (h4 ▸ hx) a s hs
    exact ⟨k.sequence, by show a ≠ c.host; rw [h5]; exact k.member, by show s.vacant c.isPrivate = _; rw [h6]; exact k.useful,
      fun e => h7.trans (k.invited e), fun e => h7.trans (k.banned e), k.live⟩

end Iroha.Isi.KaigiSession
