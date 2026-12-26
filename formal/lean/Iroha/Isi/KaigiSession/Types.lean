import Iroha.Isi.Kaigi.Health
import Iroha.Isi.KaigiSession.Rows

/-! Typed Kaigi calls (`iroha.kaigi.sessions.v1`): the bounded header, seats, deposits, tariff and
price. Times are ledger milliseconds, hashes and keys are naturals, quantities are exact `10^-28`
units. Every bound is the one of `KaigiCallV1::check_bounds`. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest)

/-! ## Bounds -/

/-- `KAIGI_MAX_PARTICIPANTS_V1`. -/
def maxMembers : Nat := 4096
/-- `KAIGI_ROSTER_PAGE_SEATS_V1`. -/
def pageSeats : Nat := 256
/-- `KAIGI_ROSTER_MAX_PAGES_V1`. -/
def maxPages : Nat := 16
/-- `KAIGI_RETAINED_SEATS_MAX_V1`. -/
def maxRetained : Nat := 65536
/-- `KAIGI_OPEN_DEPOSITS_MAX_V1`. -/
def maxDeposits : Nat := 65536
/-- `KAIGI_CALL_PROFILE_MAX_BYTES_V1`. -/
def maxProfile : Nat := 8192
/-- `KAIGI_PRUNE_SEATS_V1`. -/
def pruneSeats : Nat := 256
/-- `KAIGI_CALL_LIFETIME_MS_V1`. -/
def lifetime : Nat := 86400000
/-- `KAIGI_CLOSED_RETENTION_MS_V1`. -/
def retention : Nat := 604800000
/-- `KAIGI_CLAIM_WINDOW_MIN_MS_V1`, `KAIGI_CLAIM_WINDOW_MAX_MS_V1`. -/
def minWindow : Nat := 600000
def maxWindow : Nat := 86400000
/-- `MS_PER_MINUTE`. -/
def minute : Nat := 60000

/-- `u64::saturating_add`. -/
def sat (n m : Nat) : Nat := min u64Max (n + m)

/-! ## Rows -/

/-- `KaigiLiveSeatV1` without the owner, which keys it. -/
structure Presence where
  mediaKey : Option Nat
  commitment : Option Nat
  sequence : Nat
  epoch : Nat
  deriving DecidableEq, Repr

/-- `KaigiAdmissionV1`. -/
inductive Admission where
  | undecided | invited | banned
  deriving DecidableEq, Repr

/-- `KaigiSeatV1`. -/
structure Seat where
  sequence : Nat := 1
  page : Option Nat := none
  admission : Admission := .undecided
  deriving DecidableEq, Repr

/-- `KaigiSeatV1::is_vacant`. -/
def Seat.vacant (s : Seat) (isPrivate : Bool) : Bool :=
  s.page.isNone && s.admission == .undecided && (s.sequence == 1 || !isPrivate)

/-- One for a live seat. -/
def Seat.present (s : Seat) : Nat := if s.page.isSome then 1 else 0

/-- `KaigiTariffV1`. -/
structure Tariff where
  asset : AssetDefId
  price : Nat
  window : Nat
  deriving DecidableEq, Repr

/-- `KaigiTariffV1::check`. -/
def Tariff.check (t : Tariff) : Bool :=
  t.price != 0 && decide (minWindow ≤ t.window ∧ t.window ≤ maxWindow)

/-- `KaigiDepositV1`. -/
structure Deposit where
  serial : Nat
  voucherKey : Nat
  funded : Nat
  paid : Nat
  claimed : Nat
  metered : Nat
  since : Option Nat
  departed : Option Nat
  deriving DecidableEq, Repr

/-- `KaigiCallV1`. The route keeps the hash of every relay key. -/
structure Call where
  id : CallId
  inst : Nat
  host : AccountId
  hostMediaKey : Option Nat
  hostCommitment : Option Nat
  /-- Title, description, metadata and advertised start. -/
  rest : Nat
  /-- Bytes of title, description and encoded metadata. -/
  profile : Nat
  limit : Nat
  rate : Nat
  isPrivate : Bool
  authenticated : Bool
  route : Option Manifest
  ended : Bool
  createdAt : Nat
  endedAt : Option Nat
  epoch : Nat
  pages : List Nat
  retained : Nat
  duration : Nat
  gas : Nat
  segments : Nat
  tariff : Option Tariff
  nextDeposit : Nat
  openDeposits : Nat
  deriving DecidableEq, Repr

namespace Call
/-- `expires_at_ms`. -/
def expires (c : Call) : Nat := sat c.createdAt lifetime
/-- `closes_at_ms`. -/
def closes (c : Call) : Nat := c.endedAt.getD c.expires
/-- `live_seats`. -/
def live (c : Call) : Nat := c.pages.sum

/-- `cumulative_usage_gas`: a report rounds the cumulative time up to the next unit. -/
def gasFor (c : Call) (ms : Nat) : Nat := (ms * c.rate + 59999) / 60000

/-- `check_bounds`. -/
def check (c : Call) : Bool :=
  decide (1 ≤ c.limit ∧ c.limit ≤ maxMembers) && decide (c.profile ≤ maxProfile) &&
  c.hostCommitment.isSome == c.isPrivate &&
  decide (c.pages.length ≤ maxPages) && decide (c.pages.getLast? ≠ some 0) &&
  c.pages.all (fun n => decide (n ≤ pageSeats)) && decide (c.live ≤ c.limit) &&
  decide (c.retained ≤ maxRetained) && decide (c.openDeposits ≤ maxDeposits) &&
  (match c.ended, c.endedAt with
    | false, none => decide (c.live ≤ c.retained)
    | true, some t => decide (c.createdAt ≤ t ∧ t ≤ c.expires) && c.pages.isEmpty && c.route.isNone
    | _, _ => false) &&
  decide (c.duration ≤ c.closes - c.createdAt) && c.gas == c.gasFor c.duration &&
  c.route.all (fun m => decide (3 ≤ m.hops.length ∧ m.hops.length ≤ 8)) &&
  (match c.tariff with
    | some t => t.check
    | none => c.nextDeposit == 0 && c.openDeposits == 0) &&
  decide (c.openDeposits ≤ c.nextDeposit)

/-- What `check_bounds` establishes. -/
structure Bounded (c : Call) : Prop where
  limit : 1 ≤ c.limit ∧ c.limit ≤ maxMembers
  profile : c.profile ≤ maxProfile
  commitment : c.hostCommitment.isSome = c.isPrivate
  length : c.pages.length ≤ maxPages
  trailing : c.pages.getLast? ≠ some 0
  page : ∀ n ∈ c.pages, n ≤ pageSeats
  live : c.live ≤ c.limit
  retained : c.retained ≤ maxRetained
  capacity : c.openDeposits ≤ maxDeposits
  status : (c.ended = false ∧ c.endedAt = none ∧ c.live ≤ c.retained) ∨
    (c.ended = true ∧ (∃ t, c.endedAt = some t ∧ c.createdAt ≤ t ∧ t ≤ c.expires) ∧
      c.pages = [] ∧ c.route = none)
  duration : c.duration ≤ c.closes - c.createdAt
  gas : c.gas = c.gasFor c.duration
  route : ∀ m, c.route = some m → 3 ≤ m.hops.length ∧ m.hops.length ≤ 8
  tariff : (∃ t, c.tariff = some t ∧ t.check = true) ∨
    (c.tariff = none ∧ c.nextDeposit = 0 ∧ c.openDeposits = 0)
  deposits : c.openDeposits ≤ c.nextDeposit

theorem check_iff {c : Call} : c.check = true ↔ c.Bounded := by
  simp only [check, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq, List.all_eq_true,
    Option.all_eq_true]
  constructor
  · rintro ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩, h8⟩, h8'⟩, h9⟩, h10⟩, h11⟩, h12⟩, h13⟩, h14⟩
    refine ⟨h1, h2, h3, h4, h5, h6, h7, h8, h8', ?_, h10, h11, h12, ?_, h14⟩
    · split at h9
      · rename_i a b; exact .inl ⟨a, b, by simpa using h9⟩
      · rename_i t a b
        simp only [Bool.and_eq_true, decide_eq_true_eq, List.isEmpty_iff,
          Option.isNone_iff_eq_none] at h9
        exact .inr ⟨a, ⟨t, b, h9.1.1⟩, h9.1.2, h9.2⟩
      · cases h9
    · split at h13
      · rename_i t a; exact .inl ⟨t, a, h13⟩
      · rename_i a; simp only [Bool.and_eq_true, beq_iff_eq] at h13; exact .inr ⟨a, h13⟩
  · rintro ⟨h1, h2, h3, h4, h5, h6, h7, h8, h8', h9, h10, h11, h12, h13, h14⟩
    refine ⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6⟩, h7⟩, h8⟩, h8'⟩, ?_⟩, h10⟩, h11⟩, h12⟩, ?_⟩, h14⟩
    · rcases h9 with ⟨a, b, c⟩ | ⟨a, ⟨t, b, c⟩, d, e⟩
      · simp [a, b, c]
      · simp [a, b, c, d, e]
    · rcases h13 with ⟨t, a, b⟩ | ⟨a, b, c⟩
      · simp [a, b]
      · simp [a, b, c]
end Call

/-! ## Price -/

/-- One unit of the last decimal place of a scale. -/
def quantum (s : Nat) : Nat := 10 ^ (maxScale - s)

/-- `price_per_minute × ms / 60000`, rounded down to `s` decimal places. -/
def priceOf (price ms s : Nat) : Nat := price * ms / (minute * quantum s) * quantum s

/-- `KaigiTariffV1::charge`: refused when the canonical result leaves the numeric domain. -/
def Tariff.charge (t : Tariff) (ms s : Nat) : Option Nat :=
  if representable (priceOf t.price ms s) then some (priceOf t.price ms s) else none

theorem priceOf_le (price ms s : Nat) : priceOf price ms s * minute ≤ price * ms := by
  unfold priceOf
  calc price * ms / (minute * quantum s) * quantum s * minute
      = price * ms / (minute * quantum s) * (minute * quantum s) := by
        rw [Nat.mul_assoc, Nat.mul_comm (quantum s)]
    _ ≤ _ := Nat.div_mul_le_self _ _

theorem priceOf_mono {price ms ms' s : Nat} (h : ms ≤ ms') :
    priceOf price ms s ≤ priceOf price ms' s :=
  Nat.mul_le_mul_right _ (Nat.div_le_div_right (Nat.mul_le_mul_left _ h))

theorem charge_eq_some {t : Tariff} {ms s q : Nat} :
    t.charge ms s = some q ↔ representable (priceOf t.price ms s) = true ∧
      q = priceOf t.price ms s := by
  unfold Tariff.charge
  generalize priceOf t.price ms s = v
  generalize representable v = r
  cases r <;> simp [eq_comm]

/-! ## Deposits -/

namespace Deposit
/-- `held`. -/
def held (d : Deposit) : Option Nat := checkedSub d.funded d.paid

/-- `metered_until`. -/
def meteredUntil (d : Deposit) (closes now : Nat) : Nat :=
  sat d.metered (d.since.elim 0 fun t => min now closes - t)

/-- `earned`: the credited time and the most the host has earned with it. -/
def earned (d : Deposit) (t : Tariff) (closes cumulative now s : Nat) : Option (Nat × Nat) :=
  let credited := min cumulative (d.meteredUntil closes now)
  (t.charge credited s).map fun q => (credited, min q d.funded)

/-- `depart`. -/
def depart (d : Deposit) (closes now : Nat) : Deposit :=
  { d with metered := d.meteredUntil closes now, since := none, departed := some (min now closes) }

/-- `resume`. -/
def resume (d : Deposit) (now : Nat) : Deposit := { d with since := some now, departed := none }

/-- `refundable_at_ms`. -/
def refundableAt (d : Deposit) (c : Call) : Nat :=
  sat (min (d.departed.getD c.closes) c.closes) (c.tariff.elim maxWindow (·.window))
end Deposit

/-! ## Page counts -/

/-- Pop empty pages at the end of the header's list. -/
def trim : List Nat → List Nat
  | [] => []
  | n :: ns => if trim ns = [] ∧ n = 0 then [] else n :: trim ns

/-- First page with room, or the number of pages. -/
def firstRoom : List Nat → Nat
  | [] => 0
  | n :: ns => if n < pageSeats then 0 else firstRoom ns + 1

/-- Record the length of one page, appending the page when it is new. -/
def setPage (ps : List Nat) (i n : Nat) : List Nat := (if i = ps.length then ps ++ [0] else ps).set i n

theorem trim_sum (ns : List Nat) : (trim ns).sum = ns.sum := by
  induction ns with
  | nil => rfl
  | cons n ns ih =>
    unfold trim
    split
    · rename_i h; rw [h.1] at ih; simp at ih ⊢; omega
    · simp [ih]

theorem trim_getD (ns : List Nat) (i : Nat) : (trim ns).getD i 0 = ns.getD i 0 := by
  induction ns generalizing i with
  | nil => rfl
  | cons n ns ih =>
    unfold trim
    split
    · rename_i h
      rw [h.1] at ih
      cases i with
      | zero => simp [h.2]
      | succ i => simpa using ih i
    · cases i with
      | zero => simp
      | succ i => simpa using ih i

theorem trim_length (ns : List Nat) : (trim ns).length ≤ ns.length := by
  induction ns with
  | nil => simp [trim]
  | cons n ns ih => unfold trim; split <;> simp; omega

theorem trim_mem {ns : List Nat} {x : Nat} (h : x ∈ trim ns) : x ∈ ns := by
  induction ns with
  | nil => cases h
  | cons n ns ih =>
    unfold trim at h
    split at h
    · cases h
    · rcases List.mem_cons.1 h with rfl | h
      · exact List.mem_cons_self
      · exact List.mem_cons_of_mem _ (ih h)

theorem trim_last (ns : List Nat) : (trim ns).getLast? ≠ some 0 := by
  induction ns with
  | nil => simp [trim]
  | cons n ns ih =>
    unfold trim
    split
    · simp
    · rename_i h
      cases ht : trim ns with
      | nil => simp only [ht, true_and] at h; simp [h]
      | cons m ms => rw [ht] at ih; simpa [List.getLast?_cons_cons] using ih

theorem firstRoom_le (ps : List Nat) : firstRoom ps ≤ ps.length := by
  induction ps with
  | nil => simp [firstRoom]
  | cons n ns ih => unfold firstRoom; split <;> simp; omega

theorem firstRoom_lt (ps : List Nat) : ps.getD (firstRoom ps) 0 < pageSeats := by
  induction ps with
  | nil => simp [firstRoom, pageSeats]
  | cons n ns ih =>
    unfold firstRoom
    split
    · simpa
    · simpa using ih

/-- Sixteen full pages hold the largest permitted room. -/
theorem firstRoom_full {ps : List Nat} (h : firstRoom ps = ps.length) :
    ps.length * pageSeats ≤ ps.sum := by
  induction ps with
  | nil => simp
  | cons n ns ih =>
    unfold firstRoom at h
    split at h
    · simp at h
    · rename_i hn
      have := ih (by simpa using h)
      simp only [List.length_cons, List.sum_cons, Nat.add_mul, Nat.one_mul]; omega

theorem sum_set (ps : List Nat) {i : Nat} (h : i < ps.length) (n : Nat) :
    (ps.set i n).sum + ps.getD i 0 = ps.sum + n := by
  induction ps generalizing i with
  | nil => simp at h
  | cons m ns ih =>
    cases i with
    | zero => simp; omega
    | succ i =>
      have := ih (i := i) (by simpa using h)
      simp only [List.set_cons_succ, List.sum_cons, List.getD_cons_succ]; omega

theorem getD_set (ps : List Nat) {i : Nat} (h : i < ps.length) (n j : Nat) :
    (ps.set i n).getD j 0 = if j = i then n else ps.getD j 0 := by
  simp only [List.getD_eq_getElem?_getD, List.getElem?_set]
  by_cases e : i = j
  · subst e; simp [h]
  · simp [e, Ne.symm e]

theorem setPage_sum {ps : List Nat} {i : Nat} (h : i ≤ ps.length) (n : Nat) :
    (setPage ps i n).sum + ps.getD i 0 = ps.sum + n := by
  unfold setPage
  split
  · rename_i e
    have := sum_set (ps ++ [0]) (i := i) (by simp [e]) n
    simp only [List.sum_append, List.sum_cons, List.sum_nil] at this
    have h1 : (ps ++ [0]).getD i 0 = 0 := by subst e; simp
    have h2 : ps.getD i 0 = 0 := by subst e; simp
    omega
  · exact sum_set ps (by omega) n

theorem setPage_getD {ps : List Nat} {i : Nat} (h : i ≤ ps.length) (n j : Nat) :
    (setPage ps i n).getD j 0 = if j = i then n else ps.getD j 0 := by
  unfold setPage
  split
  · rename_i e
    rw [getD_set _ (by simp [e])]
    split
    · rfl
    · rename_i hj
      simp only [List.getD_eq_getElem?_getD, List.getElem?_append]
      split
      · rfl
      · rename_i hl
        have : ps[j]? = none := List.getElem?_eq_none (by omega)
        rw [this]
        have : [0][j - ps.length]? = none := List.getElem?_eq_none (by simp; omega)
        rw [this]
  · exact getD_set ps (by omega) n j

theorem setPage_length {ps : List Nat} {i : Nat} (n : Nat) :
    (setPage ps i n).length ≤ max ps.length (i + 1) := by
  unfold setPage
  split
  · rename_i e; simp [e]
  · simp; omega

theorem setPage_mem {ps : List Nat} {i n x : Nat} (h : x ∈ setPage ps i n) :
    x = n ∨ x ∈ ps ∨ x = 0 := by
  unfold setPage at h
  have := List.mem_or_eq_of_mem_set h
  rcases this with h | h
  · split at h
    · rcases List.mem_append.1 h with h | h
      · exact .inr (.inl h)
      · exact .inr (.inr (by simpa using h))
    · exact .inr (.inl h)
  · exact .inl h

/-- A page that receives a seat leaves no empty page at the end. -/
theorem setPage_last {ps : List Nat} {i n : Nat} (hn : n ≠ 0) (hp : ps.getLast? ≠ some 0) :
    (setPage ps i n).getLast? ≠ some 0 := by
  unfold setPage
  split
  · rename_i e
    subst e
    simp [List.getLast?_append, hn]
  · rename_i e
    intro hl
    rw [List.getLast?_eq_getElem?, List.length_set, List.getElem?_set] at hl
    split at hl
    · split at hl
      · simp at hl; exact hn hl
      · cases hl
    · exact hp (by rw [List.getLast?_eq_getElem?]; exact hl)

end Iroha.Isi.KaigiSession
