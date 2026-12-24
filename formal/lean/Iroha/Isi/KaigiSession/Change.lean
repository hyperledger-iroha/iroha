import Iroha.Isi.KaigiSession.Calls

/-! What accepted instructions do to one call. `Change` lists every way in which the header and rows of
a stored call can change, with the conditions under which it happens. The theorems about epochs,
bounds, admission, sequences and deposits are proved once for this list. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs)

variable {A : Type}

/-! ## Decisions about absent accounts -/

/-- `r` with one retained row written, which the header counts. -/
def seated (r : Room) (owner : AccountId) (s : Seat) : Room :=
  { r with
    seats := Rows.set r.seats owner s
    call := { r.call with retained := (Rows.set r.seats owner s).length } }

/-- Writing a decision needs room only for a new row. -/
theorem retain_keep_iff {r n : Room} (h : r.Ok) {owner : AccountId} {s s' : Seat} {others : Rows Seat}
    {fresh : Bool} (ha : Arrival r owner s others fresh) (hv : s'.vacant r.call.isPrivate = false) :
    ((r.retain fresh).bind fun q => q.keep owner s') = some n ↔
      (fresh = true → r.call.retained < maxRetained) ∧ n = seated r owner s' := by
  cases ha with
  | again hg hc =>
    simp only [Room.retain, Bool.false_eq_true, if_false, Option.bind_some, false_implies, true_and]
    rw [keep_eq h.seatsSorted h.retained hg]
    simp [keepRows, hv, seated, eq_comm]
  | first hg hs hx =>
    by_cases hroom : r.call.retained < maxRetained
    · simp only [Room.retain, if_true, Option.bind_some, Room.keep, hv, Bool.false_eq_true,
        if_false, Option.some.injEq, hroom, implies_true, true_and]
      have hl : (Rows.set r.seats owner s').length = r.call.retained + 1 := by
        rw [Rows.length_set h.seatsSorted, hg, h.retained]; rfl
      unfold seated
      rw [hl]
      exact eq_comm
    · simp only [Room.retain, if_true, if_neg hroom, Option.bind_none]
      exact ⟨fun hx => (nomatch hx), fun hx => absurd (hx.1 trivial) hroom⟩

theorem seated_ok {r : Room} (h : r.Ok) {owner : AccountId} {s : Seat}
    {others : Rows Seat} {fresh : Bool} (ha : Arrival r owner s others fresh) (hp : s.page = none)
    (hh : owner ≠ r.call.host) {d : Admission} (hd : d ≠ .undecided)
    (h1 : d = .invited → r.call.authenticated = true) (h2 : d = .banned → r.call.authenticated = false) :
    (seated r owner { s with admission := d }).Ok := by
  obtain ⟨_, _, hrow⟩ := ha.facts
  have hget (b : AccountId) := Rows.get_set r.seats owner b { s with admission := d }
  refine ⟨Rows.sorted_set h.seatsSorted _ _, h.pagesSorted, h.depositsSorted, rfl, h.opened, h.counts,
    fun p a e hg => ?_, fun ho => ?_, fun ho a t ht => ?_, fun ho p a e hg => ?_⟩
  · have := h.presence p a e hg; exact ⟨this.epoch, this.sequence, this.commitment⟩
  · show Rows.sum Seat.present (Rows.set r.seats owner _) = _
    have h3 := Rows.sum_set h.seatsSorted Seat.present owner { s with admission := d }
    have h4 : ((Rows.get r.seats owner).map Seat.present).getD 0 = 0 := by
      rcases hrow with hg | ⟨hg, _⟩ <;> simp [hg, Seat.present, hp]
    have h5 : ({ s with admission := d } : Seat).present = 0 := by simp [Seat.present, hp]
    have h6 := h.live ho
    show _ = r.call.pages.sum
    omega
  · change Rows.get (Rows.set r.seats owner _) a = some t at ht
    rw [hget] at ht
    split at ht
    · rename_i e
      cases ht
      refine ⟨?_, e ▸ hh, ?_, h1, h2, fun p hx => ?_⟩
      · rcases hrow with hg | ⟨_, rfl⟩
        · exact (h.seat ho owner s hg).sequence
        · exact Nat.le_refl 1
      · simp [Seat.vacant, hd]
      · rw [show ({ s with admission := d } : Seat).page = s.page from rfl, hp] at hx; cases hx
    · have k := h.seat ho a t ht
      exact ⟨k.sequence, k.member, k.useful, k.invited, k.banned, k.live⟩
  · obtain ⟨t, ht, hq⟩ := h.owned ho p a e hg
    refine ⟨t, ?_, hq⟩
    show Rows.get (Rows.set r.seats owner _) a = some t
    rw [hget, if_neg, ht]
    rintro rfl
    rcases hrow with hg' | ⟨hg', _⟩
    · rw [ht] at hg'; cases hg'; rw [hp] at hq; cases hq
    · rw [ht] at hg'; cases hg'

/-! ## The list of changes -/

/-- A successful instruction at time `now` turns the stored call `r` into the given one and brings the
index entries of the listed accounts in line. The first index lists the rows for which the host decided
in favour: an invitation, or the end of a ban. -/
inductive Change (now : Nat) (r : Room) : List AccountId → Room → List AccountId → Prop
  /-- `JoinKaigi` by the participant. -/
  | enter {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool} {commitment : Option Nat}
      (ho : openAt now r.call = true) (ha : Arrival r owner s others fresh) (hp : s.page = none)
      (hd : admits r.call.authenticated s.admission = true) (hs : r.call.live < r.call.limit)
      (hh : owner ≠ r.call.host) (hc : commitment.isSome = r.call.isPrivate)
      (he : r.call.epoch < u64Max)
      (hn : Rows.get (r.pages (firstRoom r.call.pages)) owner = none) :
      Change now r [] (entered r owner s others commitment now) [owner]
  /-- `JoinKaigi` by the host of an authenticated room. -/
  | invite {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool}
      (ho : openAt now r.call = true) (ha : Arrival r owner s others fresh) (hp : s.page = none)
      (hd : s.admission = .undecided) (hr : r.call.authenticated = true) (hh : owner ≠ r.call.host) :
      Change now r [owner] (seated r owner { s with admission := .invited }) []
  /-- `JoinKaigi` by the host of a public room. -/
  | lift {xs : Rows Seat} (ho : openAt now r.call = true) (hr : r.call.authenticated = false)
      (hx : Current r.seats xs) : Change now r (xs.map (·.1)) (withdrawn r .banned xs) []
  /-- `LeaveKaigi` by the member. -/
  | depart {owner : AccountId} {s : Seat} {p : Nat} (ho : openAt now r.call = true)
      (hg : Rows.get r.seats owner = some s) (hp : s.page = some p) (he : r.call.epoch < u64Max)
      (hq : s.sequence < u64Max) : Change now r [] (vacated r owner s p .undecided now) [owner]
  /-- `LeaveKaigi` by the host, for a member who is in the call. -/
  | evict {owner : AccountId} {s : Seat} {p : Nat} {xs : Rows Seat} (ho : openAt now r.call = true)
      (hx : Current r.seats xs) (hg : Rows.get r.seats owner = some s) (hp : s.page = some p)
      (he : r.call.epoch < u64Max) (hq : s.sequence < u64Max) :
      Change now r [] (vacated (withdrawn r .invited xs) owner s p (evictDecision r) now) [owner]
  /-- `LeaveKaigi` by the host, for an invited account. -/
  | uninvite {xs : Rows Seat} (ho : openAt now r.call = true) (hx : Current r.seats xs) :
      Change now r [] (withdrawn r .invited xs) []
  /-- `LeaveKaigi` by the host of a public room, for an account that is not in the call. -/
  | ban {owner : AccountId} {s : Seat} {others : Rows Seat} {fresh : Bool} (ho : openAt now r.call = true)
      (ha : Arrival r owner s others fresh) (hp : s.page = none) (hr : r.call.authenticated = false)
      (hh : owner ≠ r.call.host) :
      Change now r [] (seated r owner { s with admission := .banned }) []
  /-- `EndKaigi`, by the host or after the cutoff. -/
  | close {t : Nat} (ho : r.call.ended = false) (ht : t = min now r.call.expires)
      (he : r.call.epoch < u64Max) : Change now r [] (closed r t) r.parties
  /-- `PruneKaigiV1` that keeps the header. -/
  | prune (ho : r.call.ended = true) (hd : pastRetention now r.call = true) : Change now r [] (pruned r) []
  /-- `SetKaigiMediaKeyV1` by the host. -/
  | hostKey {key : Option Nat} (ho : openAt now r.call = true) (hk : r.call.hostMediaKey ≠ key)
      (he : r.call.epoch < u64Max) :
      Change now r [] { r with call := { r.call with hostMediaKey := key, epoch := r.call.epoch + 1 } } []
  /-- `SetKaigiMediaKeyV1` by a member. -/
  | seatKey {owner : AccountId} {p : Nat} {e : Presence} {key : Option Nat} (ho : openAt now r.call = true)
      (hg : Rows.get (r.pages p) owner = some e) (hk : e.mediaKey ≠ key) (he : r.call.epoch < u64Max) :
      Change now r [] (r.setSeatKey owner p key) []
  /-- `RecordKaigiUsage`. -/
  | usage {a : UsageArgs} (ho : openAt now r.call = true)
      (hd : (reportedCall r.call a).duration ≤ now - r.call.createdAt) :
      Change now r [] { r with call := reportedCall r.call a } []
  /-- `SetKaigiRelayManifest`. -/
  | route {m : Option Manifest} (ho : openAt now r.call = true) :
      Change now r [] { r with call := { r.call with route := m } }
        (r.call.host :: hopsOf r.call.route ++ hopsOf m)
  /-- `SetKaigiTariffV1`. -/
  | tariff {t : Tariff} (ho : openAt now r.call = true) (hn : r.call.tariff = none) :
      Change now r [] { r with call := { r.call with tariff := some t } } []
  /-- `FundKaigiUsageV1` for a member without an open deposit. -/
  | first {owner : AccountId} {s : Seat} {t : Tariff} {key q : Nat} (ho : openAt now r.call = true)
      (hg : Rows.get r.seats owner = some s) (hp : s.page.isSome = true) (ht : r.call.tariff = some t)
      (hn : Rows.get r.deposits owner = none) (hq : t.price ≤ q) :
      Change now r [] (counted (withDeposit r owner ⟨r.call.nextDeposit, key, q, 0, 0, 0, some now, none⟩))
        [owner, r.call.host]
  /-- `FundKaigiUsageV1` for an open deposit. -/
  | topUp {owner : AccountId} {d : Deposit} {q : Nat} (ho : openAt now r.call = true)
      (hg : Rows.get r.deposits owner = some d) :
      Change now r [] (withDeposit r owner { d with funded := d.funded + q }) []
  /-- `ClaimKaigiUsageV1`. -/
  | claim {owner : AccountId} {d : Deposit} {t : Tariff} {cumulative credited owed s : Nat}
      (hg : Rows.get r.deposits owner = some d) (ht : r.call.tariff = some t)
      (he : d.earned t r.call.closes cumulative now s = some (credited, owed)) :
      Change now r [] (withDeposit r owner (claimedRow d credited owed)) []
  /-- `RefundKaigiUsageV1`. -/
  | refund {owner : AccountId} {d : Deposit} (hg : Rows.get r.deposits owner = some d) :
      Change now r [] (released r owner) [owner, r.call.host]

/-! ## The invariant of a stored call -/

/-- One open deposit at time `now`. -/
structure DepositOk (r : Room) (now : Nat) (a : AccountId) (d : Deposit) : Prop where
  tariff : ∃ t, r.call.tariff = some t ∧ t.price ≤ d.funded ∧ d.paid * minute ≤ t.price * d.claimed
  serial : d.serial < r.call.nextDeposit
  paid : d.paid ≤ d.funded
  claimed : d.claimed ≤ d.meteredUntil r.call.closes now
  /-- The last time the ledger saw the member come or go, and what it had counted by then. -/
  seen : ∃ t, r.call.createdAt ≤ t ∧ t ≤ min now r.call.closes ∧ d.metered ≤ t - r.call.createdAt ∧
    ((d.since = some t ∧ d.departed = none) ∨ (d.since = none ∧ d.departed = some t))
  present : r.call.ended = false →
    (d.since.isSome = true ↔ ∃ s, Rows.get r.seats a = some s ∧ s.page.isSome = true)

/-- A stored call and its rows at ledger time `now`. -/
structure Room.Good (r : Room) (now : Nat) : Prop where
  rows : r.Ok
  bounded : r.call.Bounded
  created : r.call.createdAt ≤ now
  closed : ∀ t, r.call.endedAt = some t → t ≤ now
  reported : r.call.duration ≤ now - r.call.createdAt
  deposit : ∀ a d, Rows.get r.deposits a = some d → DepositOk r now a d
  serials : ∀ a b d e, Rows.get r.deposits a = some d → Rows.get r.deposits b = some e →
    d.serial = e.serial → a = b

theorem sat_mono {n m k : Nat} (h : m ≤ k) : sat n m ≤ sat n k := by unfold sat; omega

theorem meteredUntil_mono {d : Deposit} {c n m : Nat} (h : n ≤ m) :
    d.meteredUntil c n ≤ d.meteredUntil c m := by
  unfold Deposit.meteredUntil
  refine sat_mono ?_
  cases d.since with
  | none => exact Nat.le_refl _
  | some t => simp only [Option.elim]; omega

theorem Room.Good.later {r : Room} {now t : Nat} (h : r.Good now) (hle : now ≤ t) : r.Good t := by
  refine ⟨h.rows, h.bounded, Nat.le_trans h.created hle, fun x hx => Nat.le_trans (h.closed x hx) hle,
    Nat.le_trans h.reported (Nat.sub_le_sub_right hle _), fun a d hd => ?_, h.serials⟩
  have k := h.deposit a d hd
  obtain ⟨x, h1, h2, h3, h4⟩ := k.seen
  exact ⟨k.tariff, k.serial, k.paid, Nat.le_trans k.claimed (meteredUntil_mono hle),
    ⟨x, h1, by omega, h3, h4⟩, k.present⟩

theorem open_facts {now : Nat} {c : Call} (h : openAt now c = true) :
    c.ended = false ∧ now < c.expires := by simpa [openAt] using h

theorem expires_le (c : Call) : c.expires ≤ c.createdAt + lifetime := by
  unfold Call.expires sat
  exact Nat.min_le_right _ _

theorem closes_open {c : Call} (h : c.endedAt = none) : c.closes = c.expires := by
  unfold Call.closes; rw [h, Option.getD_none]

theorem closes_ended {c : Call} {t : Nat} (h : c.endedAt = some t) : c.closes = t := by
  unfold Call.closes; rw [h, Option.getD_some]

theorem Room.Good.active {r : Room} {now : Nat} (h : r.Good now) (ho : r.call.ended = false) :
    r.call.endedAt = none ∧ r.call.closes = r.call.expires := by
  rcases h.bounded.status with hx | hx
  · exact ⟨hx.2.1, closes_open hx.2.1⟩
  · exact absurd (ho.symm.trans hx.1) Bool.false_ne_true

theorem closes_le {c : Call} (h : c.Bounded) : c.closes ≤ c.expires := by
  rcases h.status with hx | ⟨_, ⟨t, h1, _, h2⟩, _⟩
  · exact Nat.le_of_eq (closes_open hx.2.1)
  · rw [closes_ended h1]; exact h2

theorem created_le_closes {r : Room} {now : Nat} (h : r.Good now) (hn : now ≤ u64Max) :
    r.call.createdAt ≤ r.call.closes := by
  rcases h.bounded.status with hx | ⟨_, ⟨t, h1, h2, _⟩, _⟩
  · rw [closes_open hx.2.1]
    unfold Call.expires sat
    exact Nat.le_min.2 ⟨Nat.le_trans h.created hn, Nat.le_add_right _ _⟩
  · rw [closes_ended h1]; exact h2

/-- The ledger never counts more than the time since the call began, nor more than 24 hours. -/
theorem DepositOk.metered_le {r : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d) :
    d.meteredUntil r.call.closes now ≤ min now r.call.closes - r.call.createdAt := by
  obtain ⟨t, h1, h2, h3, h4⟩ := h.seen
  unfold Deposit.meteredUntil sat
  rcases h4 with ⟨h4, _⟩ | ⟨h4, _⟩ <;> rw [h4] <;> simp only [Option.elim] <;> omega

theorem DepositOk.metered_day {r : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d)
    (hb : r.call.Bounded) : d.meteredUntil r.call.closes now ≤ lifetime := by
  have h1 := h.metered_le
  have h2 := closes_le hb
  have h3 := expires_le r.call
  omega

end Iroha.Isi.KaigiSession
