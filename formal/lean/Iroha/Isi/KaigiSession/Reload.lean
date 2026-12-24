import Iroha.Isi.KaigiSession.Op

/-! A node checks the typed tables again when it restores a snapshot (`session/restore.rs`). A State that
the handlers reach must pass, or one account could keep nodes from restoring. The checks of one call
follow from the invariant, and from one more fact that `Readable.lean` proves: what a deposit still holds
is a valid amount. Relay registrations, relay reports, the domain's own metadata and the check of two
seats in one lineage read other tables and are not part of this statement. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId)

variable {A : Type}

/-- `check_deposit`. -/
structure Deposit.Reloads (r : Room) (now : Nat) (a : AccountId) (d : Deposit) : Prop where
  tariff : ∃ t, r.call.tariff = some t ∧ t.price ≤ d.funded
  serial : d.serial < r.call.nextDeposit
  held : d.held.isSome = true
  presence : (∃ t, d.since = some t ∧ d.departed = none ∧ r.call.createdAt ≤ t ∧ t ≤ r.call.closes ∧ t ≤ now) ∨
    ∃ t, d.since = none ∧ d.departed = some t ∧ r.call.createdAt ≤ t ∧ t ≤ r.call.closes ∧ t ≤ now
  roster : r.call.ended = false →
    d.since.isSome = (Rows.get r.seats a).any (·.page.isSome)
  time : d.claimed ≤ d.meteredUntil r.call.closes now ∧
    d.meteredUntil r.call.closes now ≤ r.call.closes - r.call.createdAt

/-- `KaigiRosterPageV1::check` and the link to the retained row, for one live seat. -/
structure Presence.Reloads (r : Room) (p : Nat) (a : AccountId) (e : Presence) : Prop where
  member : a ≠ r.call.host
  commitment : e.commitment.isSome = r.call.isPrivate
  sequence : 1 ≤ e.sequence
  epoch : 1 ≤ e.epoch ∧ e.epoch ≤ r.call.epoch
  row : ∃ s, Rows.get r.seats a = some s ∧ s.page = some p ∧ s.sequence = e.sequence ∧
    s.admission = .undecided

/-- What `index_calls` checks for one call at the ledger time `now`. -/
structure Room.Reloads (r : Room) (now : Nat) : Prop where
  bounds : r.call.check = true
  time : r.call.createdAt ≤ now ∧ (∀ t, r.call.endedAt = some t → t ≤ now) ∧
    r.call.duration ≤ now - r.call.createdAt
  counts : ∀ p, (r.pages p).length = r.call.pages.getD p 0
  sorted : ∀ p, Rows.Sorted (r.pages p)
  live : ∀ p a e, Rows.get (r.pages p) a = some e → e.Reloads r p a
  seats : r.call.ended = false → ∀ a s, Rows.get r.seats a = some s →
    a ≠ r.call.host ∧ s.sequence ≠ 0 ∧ s.vacant r.call.isPrivate = false ∧
      (s.admission = .invited → r.call.authenticated = true) ∧
      (s.admission = .banned → r.call.authenticated = false)
  deposits : ∀ a d, Rows.get r.deposits a = some d → d.Reloads r now a
  serials : ∀ a b d e, Rows.get r.deposits a = some d → Rows.get r.deposits b = some e →
    d.serial = e.serial → a = b
  totals : r.seats.length = r.call.retained ∧ r.deposits.length = r.call.openDeposits ∧
    (r.call.ended = false → Rows.sum Seat.present r.seats = r.call.pages.sum)

theorem DepositOk.reloads {r : Room} {now : Nat} {a : AccountId} {d : Deposit} (h : DepositOk r now a d)
    (held : d.held.isSome = true) : d.Reloads r now a := by
  obtain ⟨t, h1, h2, h3, h4⟩ := h.seen
  refine ⟨?_, h.serial, held, ?_, fun ho => ?_, h.claimed, ?_⟩
  · obtain ⟨t, a, b, _⟩ := h.tariff
    exact ⟨t, a, b⟩
  · rcases h4 with ⟨a, b⟩ | ⟨a, b⟩
    · exact .inl ⟨t, a, b, h1, by omega, by omega⟩
    · exact .inr ⟨t, a, b, h1, by omega, by omega⟩
  · rw [Bool.eq_iff_iff, h.present ho, Option.any_eq_true]
  · unfold Deposit.meteredUntil sat
    rcases h4 with ⟨a, _⟩ | ⟨a, _⟩ <;> simp only [a, Option.elim] <;> omega

/-- A call that the handlers left behind passes the restore checks, if every deposit is readable. -/
theorem Room.Good.reloads {r : Room} {now : Nat} (h : r.Good now)
    (held : ∀ a d, Rows.get r.deposits a = some d → d.held.isSome = true) : r.Reloads now where
  bounds := Call.check_iff.2 h.bounded
  time := ⟨h.created, h.closed, h.reported⟩
  counts := h.rows.counts
  sorted := h.rows.pagesSorted
  live := fun p a e he => by
    have k := h.rows.presence p a e he
    have ho : r.call.ended = false := by
      rcases h.bounded.status with ⟨o, _⟩ | ⟨_, _, hp, _⟩
      · exact o
      · have hl := h.rows.counts p
        rw [hp] at hl
        have hn : r.pages p = [] := List.length_eq_zero_iff.1 (by simpa using hl)
        rw [hn] at he
        cases he
    obtain ⟨s, h1, h2⟩ := h.rows.owned ho p a e he
    have hs := h.rows.seat ho a s h1
    obtain ⟨h3, e', h4, h5⟩ := hs.live p h2
    rw [he] at h4
    cases h4
    exact ⟨hs.member, k.commitment, k.sequence, k.epoch, s, h1, h2, h5.symm, h3⟩
  seats := fun ho a s hs => by
    have k := h.rows.seat ho a s hs
    exact ⟨k.member, by have := k.sequence; omega, k.useful, k.invited, k.banned⟩
  deposits := fun a d hd => (h.deposit a d hd).reloads (held a d hd)
  serials := h.serials
  totals := ⟨h.rows.retained.symm, h.rows.opened.symm, h.rows.live⟩

/-- Every call of a State that the handlers reach passes, if every deposit is readable. The header and
its rows also belong together: no row is left without its header. -/
theorem Sound.reloads {f : State A} {now : Nat} (h : Sound f now)
    (held : ∀ id a d, Rows.get (f.deposits id) a = some d → d.held.isSome = true) :
    (∀ id c, f.calls id = some c → c.id = id ∧ (f.room c).Reloads now) ∧
      ∀ id, f.calls id = none → f.seats id = [] ∧ f.deposits id = [] ∧ ∀ p, f.roster id p = [] :=
  ⟨fun id c hc => ⟨h.keyed id c hc, (h.good id c hc).reloads fun a d hd => held c.id a d hd⟩, h.owned⟩

end Iroha.Isi.KaigiSession
