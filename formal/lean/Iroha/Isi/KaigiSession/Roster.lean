import Iroha.Isi.KaigiSession.State

/-! Changes of one call's roster and retained seats: taking and lifting decisions, entering, leaving,
closing and pruning. Each function returns `none` exactly where the Rust helper refuses. -/

namespace Iroha.Isi.KaigiSession

/-! ## Transitions -/

/-- `keep_or_drop_seat`. -/
def Room.keep (r : Room) (a : AccountId) (s : Seat) : Option Room :=
  if s.vacant r.call.isPrivate = true then
    if r.call.retained = 0 then none
    else some { r with
      seats := Rows.del r.seats a
      call := { r.call with retained := r.call.retained - 1 } }
  else some { r with seats := Rows.set r.seats a s }

/-- Withdraw one kind of decision from every absent row of a list: `cancel_invitations`, and the
loop of `invite` that lifts bans. -/
def clearAll (d : Admission) : Rows Seat → Room → Option Room
  | [], r => some r
  | (a, s) :: xs, r =>
    if s.page = none ∧ s.admission = d then
      (r.keep a { s with admission := .undecided }).bind (clearAll d xs)
    else clearAll d xs r

/-- `retain_seat`. -/
def Room.retain (r : Room) (fresh : Bool) : Option Room :=
  if fresh = true then
    if r.call.retained < maxRetained then
      some { r with call := { r.call with retained := r.call.retained + 1 } }
    else none
  else some r

/-- The end of `join`: use up the other invitations, take the first place, resume the deposit. -/
def Room.enter (r : Room) (owner : AccountId) (s : Seat) (others : Rows Seat)
    (commitment : Option Nat) (now : Nat) : Option Room :=
  (clearAll .invited others r).bind fun r =>
    let i := firstRoom r.call.pages
    if r.call.epoch < u64Max ∧ (i = r.call.pages.length → i < maxPages) ∧
        (r.pages i).length < pageSeats ∧ Rows.get (r.pages i) owner = none then
      let page := Rows.set (r.pages i) owner ⟨none, commitment, s.sequence, r.call.epoch + 1⟩
      some {
        call := { r.call with
          epoch := r.call.epoch + 1
          pages := setPage r.call.pages i page.length }
        pages := put r.pages i page
        seats := Rows.set r.seats owner { s with page := some i, admission := .undecided }
        deposits := Rows.modify r.deposits owner (·.resume now) }
    else none

/-- `vacate`. -/
def Room.vacate (r : Room) (owner : AccountId) (s : Seat) (decision : Admission) (now : Nat) :
    Option Room :=
  s.page.bind fun p => (Rows.get (r.pages p) owner).bind fun _ =>
    if p < r.call.pages.length ∧ r.call.epoch < u64Max ∧ s.sequence < u64Max then
      let page := Rows.del (r.pages p) owner
      let left : Room := { r with
        call := { r.call with
          epoch := r.call.epoch + 1
          pages := trim (r.call.pages.set p page.length) }
        pages := put r.pages p page }
      (left.keep owner { sequence := s.sequence + 1, page := none, admission := decision }).map
        fun r => { r with deposits := Rows.modify r.deposits owner (·.depart r.call.closes now) }
    else none

/-- `prune_seats`: at most 256 rows, in owner order. -/
def Room.prune (r : Room) : Option Room :=
  let removed := min pruneSeats r.seats.length
  if removed ≤ r.call.retained then
    some { r with
      seats := r.seats.drop pruneSeats
      call := { r.call with retained := r.call.retained - removed } }
  else none

/-- The part of `end` after the authorization. Deposits keep the presence they had, and the seat rows
keep a page number that no longer means anything. -/
def Room.close (r : Room) (endedAt : Nat) : Option Room :=
  if r.call.epoch < u64Max then
    some {
      r with
      call := { r.call with
        route := none, pages := [], epoch := r.call.epoch + 1, ended := true, endedAt := some endedAt }
      pages := fun p => if p < r.call.pages.length then [] else r.pages p }
  else none

/-- The roster part of `SetKaigiMediaKeyV1` for a member. -/
def Room.setSeatKey (r : Room) (owner : AccountId) (p : Nat) (key : Option Nat) : Room :=
  { r with
    call := { r.call with epoch := r.call.epoch + 1 }
    pages := put r.pages p
      (Rows.modify (r.pages p) owner fun e => { e with mediaKey := key, epoch := r.call.epoch + 1 }) }

/-! ## Structure of a stored call

These are the facts that `restore.rs` checks for a restored call. -/

/-- One retained row of an open call. -/
structure SeatOk (r : Room) (a : AccountId) (s : Seat) : Prop where
  sequence : 1 ≤ s.sequence
  member : a ≠ r.call.host
  useful : s.vacant r.call.isPrivate = false
  invited : s.admission = .invited → r.call.authenticated = true
  banned : s.admission = .banned → r.call.authenticated = false
  live : ∀ p, s.page = some p → s.admission = .undecided ∧
    ∃ e, Rows.get (r.pages p) a = some e ∧ e.sequence = s.sequence

/-- One live seat. -/
structure PresenceOk (r : Room) (e : Presence) : Prop where
  epoch : 1 ≤ e.epoch ∧ e.epoch ≤ r.call.epoch
  sequence : 1 ≤ e.sequence
  commitment : e.commitment.isSome = r.call.isPrivate

structure Room.Ok (r : Room) : Prop where
  seatsSorted : Rows.Sorted r.seats
  pagesSorted : ∀ p, Rows.Sorted (r.pages p)
  depositsSorted : Rows.Sorted r.deposits
  retained : r.call.retained = r.seats.length
  opened : r.call.openDeposits = r.deposits.length
  counts : ∀ p, (r.pages p).length = r.call.pages.getD p 0
  presence : ∀ p a e, Rows.get (r.pages p) a = some e → PresenceOk r e
  live : r.call.ended = false → Rows.sum Seat.present r.seats = r.call.pages.sum
  seat : r.call.ended = false → ∀ a s, Rows.get r.seats a = some s → SeatOk r a s
  owned : r.call.ended = false → ∀ p a e, Rows.get (r.pages p) a = some e →
    ∃ s, Rows.get r.seats a = some s ∧ s.page = some p

theorem present_le_one (s : Seat) : s.present ≤ 1 := by unfold Seat.present; split <;> omega

/-- The header's members are at most its retained rows. -/
theorem Room.Ok.live_le {r : Room} (h : r.Ok) (ho : r.call.ended = false) :
    r.call.live ≤ r.call.retained := by
  rw [Call.live, ← h.live ho, h.retained]
  exact Rows.sum_le_length present_le_one

/-- The page of a live seat is one the header lists. -/
theorem Room.Ok.listed {r : Room} (h : r.Ok) {p : Nat} {a : AccountId} {e : Presence}
    (hg : Rows.get (r.pages p) a = some e) : p < r.call.pages.length := by
  have := Rows.length_pos_of_get hg
  rw [h.counts p] at this
  rcases Nat.lt_or_ge p r.call.pages.length with hl | hl
  · exact hl
  · rw [List.getD_eq_getElem?_getD, List.getElem?_eq_none hl] at this
    simp at this

/-! ## Rows after `keep` -/

def keepRows (isPrivate : Bool) (seats : Rows Seat) (a : AccountId) (s : Seat) : Rows Seat :=
  if s.vacant isPrivate = true then Rows.del seats a else Rows.set seats a s

theorem keepRows_sorted {b : Bool} {seats : Rows Seat} (hs : Rows.Sorted seats) (a : AccountId) (s : Seat) :
    Rows.Sorted (keepRows b seats a s) := by
  unfold keepRows
  split
  · exact Rows.sorted_del hs a
  · exact Rows.sorted_set hs a s

theorem get_keepRows {p : Bool} {seats : Rows Seat} (hs : Rows.Sorted seats) (a b : AccountId) (s : Seat) :
    Rows.get (keepRows p seats a s) b =
      if b = a then (if s.vacant p = true then none else some s) else Rows.get seats b := by
  unfold keepRows
  split
  · rw [Rows.get_del hs]
  · rw [Rows.get_set]

theorem vacant_absent {s : Seat} {b : Bool} (h : s.vacant b = true) : s.present = 0 := by
  simp only [Seat.vacant, Bool.and_eq_true, Option.isNone_iff_eq_none] at h
  simp [Seat.present, h.1.1]

theorem present_keepRows {p : Bool} {seats : Rows Seat} (hs : Rows.Sorted seats) {a : AccountId} {old : Seat}
    (hg : Rows.get seats a = some old) (s : Seat) :
    Rows.sum Seat.present (keepRows p seats a s) + old.present = Rows.sum Seat.present seats + s.present := by
  unfold keepRows
  split
  · rename_i hv
    have := Rows.sum_del hs Seat.present a
    simp only [hg, Option.map_some, Option.getD_some] at this
    rw [vacant_absent hv]; omega
  · have := Rows.sum_set hs Seat.present a s
    simpa [hg] using this

theorem length_keepRows {p : Bool} {seats : Rows Seat} (hs : Rows.Sorted seats) {a : AccountId} {old : Seat}
    (hg : Rows.get seats a = some old) (s : Seat) :
    (keepRows p seats a s).length = seats.length - (if s.vacant p = true then 1 else 0) := by
  unfold keepRows
  split
  · simp [Rows.length_del hs, hg]
  · simp [Rows.length_set hs, hg]

/-- A row that exists can always be rewritten or dropped. -/
theorem keep_eq {r : Room} (hs : Rows.Sorted r.seats) (hr : r.call.retained = r.seats.length)
    {a : AccountId} {old : Seat} (hg : Rows.get r.seats a = some old) (s : Seat) :
    r.keep a s = some { r with
      seats := keepRows r.call.isPrivate r.seats a s
      call := { r.call with retained := (keepRows r.call.isPrivate r.seats a s).length } } := by
  have hp := Rows.length_pos_of_get hg
  have hl := length_keepRows (p := r.call.isPrivate) hs hg s
  unfold Room.keep
  split
  · rename_i hv
    rw [if_neg (by omega)]
    rw [if_pos hv] at hl
    rw [hl]
    simp [keepRows, hv, hr]
  · rename_i hv
    rw [if_neg hv] at hl
    rw [hl]
    simp [keepRows, hv, ← hr]

/-! ## Withdrawn decisions -/

/-- One absent row after a decision was withdrawn. -/
def cleared (p : Bool) (d : Admission) (s : Seat) : Option Seat :=
  if s.page = none ∧ s.admission = d then
    (if ({ s with admission := .undecided } : Seat).vacant p = true then none
      else some { s with admission := .undecided })
  else some s

def clearRows (p : Bool) (d : Admission) : Rows Seat → Rows Seat → Rows Seat
  | [], seats => seats
  | (a, s) :: xs, seats =>
    clearRows p d xs
      (if s.page = none ∧ s.admission = d then keepRows p seats a { s with admission := .undecided }
        else seats)

theorem clearRows_facts {p : Bool} {d : Admission} {xs seats : Rows Seat} (hs : Rows.Sorted seats)
    (hx : (xs.map (·.1)).Nodup) (hm : ∀ a s, (a, s) ∈ xs → Rows.get seats a = some s) :
    Rows.Sorted (clearRows p d xs seats) ∧
    Rows.sum Seat.present (clearRows p d xs seats) = Rows.sum Seat.present seats ∧
    (clearRows p d xs seats).length ≤ seats.length ∧
    ∀ b, Rows.get (clearRows p d xs seats) b =
      if b ∈ xs.map (·.1) then (Rows.get seats b).bind (cleared p d) else Rows.get seats b := by
  induction xs generalizing seats with
  | nil => simp [clearRows, hs]
  | cons x xs ih =>
    obtain ⟨a, s⟩ := x
    simp only [List.map_cons, List.nodup_cons] at hx
    have ha := hm a s List.mem_cons_self
    unfold clearRows
    by_cases hc : s.page = none ∧ s.admission = d
    · simp only [if_pos hc]
      have hs' := keepRows_sorted (b := p) hs a { s with admission := .undecided }
      have hm' : ∀ b t, (b, t) ∈ xs → Rows.get (keepRows p seats a { s with admission := .undecided }) b = some t := by
        intro b t ht
        have : b ≠ a := by
          rintro rfl; exact hx.1 (List.mem_map.2 ⟨_, ht, rfl⟩)
        rw [get_keepRows hs, if_neg this]
        exact hm b t (List.mem_cons_of_mem _ ht)
      obtain ⟨h1, h2, h3, h4⟩ := ih hs' hx.2 hm'
      refine ⟨h1, ?_, ?_, fun b => ?_⟩
      · have := present_keepRows (p := p) hs ha { s with admission := .undecided }
        have e : ({ s with admission := .undecided } : Seat).present = s.present := rfl
        rw [h2]; omega
      · have := length_keepRows (p := p) hs ha { s with admission := .undecided }
        omega
      · rw [h4]
        by_cases hb : b = a
        · subst hb
          rw [if_neg hx.1, get_keepRows hs, if_pos rfl]
          simp [ha, cleared, hc]
        · have e : (b ∈ (((a, s) :: xs).map (·.1))) = (b ∈ xs.map (·.1)) := by simp [hb]
          simp only [e, get_keepRows hs, if_neg hb]
    · simp only [if_neg hc]
      obtain ⟨h1, h2, h3, h4⟩ := ih hs hx.2 (fun b t ht => hm b t (List.mem_cons_of_mem _ ht))
      refine ⟨h1, h2, h3, fun b => ?_⟩
      rw [h4]
      by_cases hb : b = a
      · subst hb
        rw [if_neg hx.1]
        simp [ha, cleared, hc]
      · have e : (b ∈ (((a, s) :: xs).map (·.1))) = (b ∈ xs.map (·.1)) := by simp [hb]
        simp only [e]

/-- Decisions about retained rows can always be withdrawn. -/
theorem clearAll_eq {d : Admission} {xs : Rows Seat} {r : Room} (hs : Rows.Sorted r.seats)
    (hr : r.call.retained = r.seats.length) (hx : (xs.map (·.1)).Nodup)
    (hm : ∀ a s, (a, s) ∈ xs → Rows.get r.seats a = some s) :
    clearAll d xs r = some { r with
      seats := clearRows r.call.isPrivate d xs r.seats
      call := { r.call with retained := (clearRows r.call.isPrivate d xs r.seats).length } } := by
  induction xs generalizing r with
  | nil => simp [clearAll, clearRows, ← hr]
  | cons x xs ih =>
    obtain ⟨a, s⟩ := x
    simp only [List.map_cons, List.nodup_cons] at hx
    have ha := hm a s List.mem_cons_self
    unfold clearAll clearRows
    by_cases hc : s.page = none ∧ s.admission = d
    · simp only [if_pos hc]
      rw [keep_eq hs hr ha, Option.bind_some, ih]
      · exact keepRows_sorted hs _ _
      · rfl
      · exact hx.2
      · intro b t ht
        have : b ≠ a := by rintro rfl; exact hx.1 (List.mem_map.2 ⟨_, ht, rfl⟩)
        show Rows.get (keepRows _ _ _ _) b = _
        rw [get_keepRows hs, if_neg this]
        exact hm b t (List.mem_cons_of_mem _ ht)
    · simp only [if_neg hc]
      exact ih hs hr hx.2 (fun b t ht => hm b t (List.mem_cons_of_mem _ ht))

/-- A withdrawn decision is gone, and nothing else about the row changed. -/
theorem cleared_some {p : Bool} {d : Admission} {s t : Seat} (h : cleared p d s = some t) :
    t.sequence = s.sequence ∧ t.page = s.page ∧
      (t = s ∧ ¬(s.page = none ∧ s.admission = d) ∨
        s.page = none ∧ s.admission = d ∧ t.admission = .undecided ∧ t.vacant p = false) := by
  unfold cleared at h
  split at h
  · rename_i hc
    split at h
    · cases h
    · rename_i hv
      cases h
      exact ⟨rfl, rfl, .inr ⟨hc.1, hc.2, rfl, by simpa using hv⟩⟩
  · rename_i hc
    cases h
    exact ⟨rfl, rfl, .inl ⟨rfl, hc⟩⟩

end Iroha.Isi.KaigiSession
