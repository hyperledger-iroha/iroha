import Iroha.Isi.Account.AliasDirectory

/-! Account guards in producer_finance/{office,bindings}.rs. Assume authenticated
motion digests (round included), the decoded mandates, exact World reads and
canonical sorted, distinct recusal vectors. Membership abstracts the BTreeSet
order. Arithmetic inputs are u64 values. The per-account restore projection is
over all recorded economic attempts, including closed ones. -/
namespace Iroha.Isi.Account.EconomicRetention

/-- Office identifier and holder. Only an in-force mandate supplies held pairs. -/
abbrev Office := Nat × AccountId

def required (proposer : AccountId) (terms held : List Office) : List AccountId :=
  (terms.filter (fun p => decide (p ∉ held ∧ p.2 ≠ proposer))).map Prod.snd

theorem required_iff {a proposer terms held} : a ∈ required proposer terms held ↔
    ∃ p ∈ terms, p ∉ held ∧ p.2 ≠ proposer ∧ p.2 = a := by
  simp [required, and_assoc]

/-- The proposer signs the motion. Incumbency in another role does not waive consent. -/
theorem new_office {p : Office} {terms held proposer} (new : p ∈ terms)
    (changed : p ∉ held) (other : p.2 ≠ proposer) :
    p.2 ∈ required proposer terms held :=
  required_iff.mpr ⟨p,new,changed,other,rfl⟩

structure Signature where
  motion : Nat
  signer : AccountId
  timeMs : Nat
  height : Nat

/-- One immutable acceptance per (motion, signer). Signing by itself makes no change to the retention index. -/
def accept (named : List AccountId) (occupied : Bool) (row : Signature) : Option Signature :=
  if row.signer ∈ named ∧ occupied = false then some row else none

theorem accept_iff {named occupied row} : accept named occupied row = some row ↔
    row.signer ∈ named ∧ occupied = false := by
  simp [accept]

def timely (motion : Nat) (a : AccountId) (opened : Nat) (started : Option Nat)
    (record : Option Signature) : Bool :=
  record.any fun row => decide (row.motion = motion ∧ row.signer = a ∧ row.timeMs ≤ opened)
    && started.all fun start => decide (row.height < start)

theorem timely_iff {motion a opened started record} :
    timely motion a opened started record = true ↔
      ∃ row, record = some row ∧ row.motion = motion ∧ row.signer = a ∧
        row.timeMs ≤ opened ∧ ∀ start ∈ started, row.height < start := by
  cases record <;> cases started <;> simp [timely, and_assoc]

/-- Admission requires every named signer to still exist. A later attempt
checks the same acceptance against its own opening and eventual review. -/
def admit (named : List AccountId) (motion opened : Nat)
    (read : Nat → AccountId → Option Signature) (existsAtOpen : AccountId → Bool) : Bool :=
  named.all fun a => timely motion a opened none (read motion a) && existsAtOpen a

theorem admission_requires_signature_and_account {named motion opened read existsAtOpen a}
    (ok : admit named motion opened read existsAtOpen = true) (new : a ∈ named) :
    existsAtOpen a = true ∧ ∃ row, read motion a = some row ∧ row.motion = motion ∧
      row.signer = a ∧ row.timeMs ≤ opened := by
  simp only [admit, List.all_eq_true, Bool.and_eq_true] at ok
  obtain ⟨signed,existsNow⟩ := ok a new
  obtain ⟨row,hit,id,who,whenSigned,_⟩ := timely_iff.mp signed
  exact ⟨existsNow,row,hit,id,who,whenSigned⟩

theorem refusal {named motion opened read existsAtOpen a} (new : a ∈ named)
    (bad : existsAtOpen a = false ∨ read motion a = none) :
    admit named motion opened read existsAtOpen = false := by
  cases ok : admit named motion opened read existsAtOpen with
  | false => rfl
  | true =>
    obtain ⟨registered,row,hit,_⟩ := admission_requires_signature_and_account ok new
    simp [registered,hit] at bad

def windowMs : Nat := 90 * 24 * 60 * 60 * 1000

/-- Checked on every opening, even if an older hold is already present. -/
def keep (old : Option Nat) (opened : Nat) : Option Nat :=
  if opened + windowMs < 2^64 then some (max (old.getD 0) (opened + windowMs)) else none

theorem keep_overflow {old opened} (large : 2^64 ≤ opened + windowMs) :
    keep old opened = none := by
  exact if_neg (Nat.not_lt.mpr large)

theorem keep_bounds {old opened limit} (ok : keep old opened = some limit) :
    old.getD 0 ≤ limit ∧ opened + windowMs ≤ limit := by
  unfold keep at ok
  split at ok
  · cases ok
    exact ⟨Nat.le_max_left .., Nat.le_max_right ..⟩
  · contradiction

/-- An opening at a later stage or on retry resets the full ninety days.
A still longer hold (e.g. from another motion) always survives. -/
theorem retry {first next} (later : first ≤ next) (fits : next + windowMs < 2^64) :
    keep (some (first + windowMs)) next = some (next + windowMs) := by
  unfold keep
  rw [if_pos fits]
  exact congrArg some (Nat.max_eq_right (Nat.add_le_add_right later windowMs))

def latest : List Nat → Nat
  | [] => 0
  | opened :: rest => max (opened + windowMs) (latest rest)

theorem latest_covers {times : List Nat} {opened} (h : opened ∈ times) :
    opened + windowMs ≤ latest times := by
  induction times with
  | nil => contradiction
  | cons t ts ih =>
    rcases List.mem_cons.mp h with rfl | member
    · exact Nat.le_max_left ..
    · exact Nat.le_trans (ih member) (Nat.le_max_right ..)

/-- Once checked clock addition succeeds, check_kept supplies a lower bound
for each opening and restore_nominees checks each stored row against the census. -/
def restoreOk (times : List Nat) (stored : Option Nat) : Prop :=
  (∀ opened ∈ times, ∃ limit, stored = some limit ∧ opened + windowMs ≤ limit) ∧
  (∀ limit, stored = some limit → times ≠ [] ∧ limit = latest times)

theorem restore_exact {times stored} : restoreOk times stored ↔
    stored = if times = [] then none else some (latest times) := by
  cases times with
  | nil => cases stored <;> simp [restoreOk]
  | cons t ts =>
    rw [if_neg (List.cons_ne_nil t ts)]
    constructor
    · rintro ⟨needs,exactRow⟩
      obtain ⟨limit,hit,_⟩ := needs t List.mem_cons_self
      exact hit.trans (congrArg some (exactRow limit hit).2)
    · rintro rfl
      refine ⟨fun opened h => ⟨_,rfl,latest_covers h⟩, ?_⟩
      intro limit hit
      exact ⟨List.cons_ne_nil t ts, (Option.some.inj hit).symm⟩

structure Attempt where
  id : Nat
  /-- None for every non-economic proposal. -/
  recusals : Option (List AccountId)
  /-- Citizenship-bond retention on the attempt at this cut. -/
  bound : AccountId → Bool

structure State where
  /-- None denotes lookup failure. Empty records give some false. -/
  party : AccountId → Option Bool
  due : List Nat
  read : Nat → Option Attempt
  nowMs : Nat
  /-- None denotes lookup failure. A missing row gives some none. -/
  nominee : AccountId → Option (Option Nat)

def pending (s : State) (a : AccountId) (key : Nat) : Bool :=
  match s.read key with
  | none => true
  | some row => row.id != key || row.recusals.any (fun excluded =>
      decide (a ∈ excluded) || row.bound a)

def timed (nowMs : Nat) (read : Option (Option Nat)) : Bool :=
  match read with
  | none => true
  | some stored => stored.any (fun limit => decide (nowMs < limit))

/-- kept_account, the shared refusal condition for account removal and rekey. -/
def retained (s : State) (a : AccountId) : Bool :=
  s.party a != some false || decide (s.due.length > 16) || s.due.any (pending s a)
    || timed s.nowMs (s.nominee a)

/-- A successful read of an empty index is distinct from a failed lookup.
This is the economic cut used by the account lifecycle success witnesses. -/
def vacant : State where
  party _ := some false
  due := []
  read _ := none
  nowMs := 0
  nominee _ := some none

theorem vacant_unheld (a : AccountId) : retained vacant a = false := by
  simp [retained, vacant, timed]

theorem indexed {s : State} {a} (h : s.party a = some true) : retained s a = true := by
  simp [retained,h]

theorem unreadable {s : State} {a} (h : s.party a = none ∨ s.nominee a = none) :
    retained s a = true := by
  rcases h with h|h <;> simp [retained,h,timed]

theorem bad_due {s : State} {a} (h : s.due.length > 16 ∨
    ∃ key ∈ s.due, ∀ row, s.read key = some row → row.id ≠ key) : retained s a = true := by
  rcases h with tooMany|⟨key,isDue,bad⟩
  · simp [retained,tooMany]
  · have found : s.due.any (pending s a) = true := by
      refine List.any_eq_true.mpr ⟨key,isDue,?_⟩
      cases hit : s.read key with
      | none => simp [pending,hit]
      | some row => simp [pending,hit,bad row hit]
    simp [retained,found]

theorem nominee_held {s : State} {a old opened limit}
    (ok : keep old opened = some limit) (hit : s.nominee a = some (some limit))
    (before : s.nowMs < opened + windowMs) : retained s a = true := by
  have live := Nat.lt_of_lt_of_le before (keep_bounds ok).2
  simp [retained,timed,hit,live]

/-- Each historic opening still inside its own window blocks both operations
after restore, irrespective of other motions or the current due index. -/
theorem restored_nominee_held {s : State} {a times stored opened}
    (ok : restoreOk times stored) (hit : s.nominee a = some stored)
    (openedHere : opened ∈ times) (live : s.nowMs < opened + windowMs) :
    retained s a = true := by
  obtain ⟨limit,rfl,covered⟩ := ok.1 opened openedHere
  have before := Nat.lt_of_lt_of_le live covered
  simp [retained,timed,hit,before]

/-- Equality ends only the time guard. An open attempt can still keep the account. -/
theorem expired {s : State} {a limit} (hit : s.nominee a = some (some limit))
    (over : limit ≤ s.nowMs) :
    retained s a = (s.party a != some false || decide (s.due.length > 16) ||
      s.due.any (pending s a)) := by
  simp [retained,timed,hit,Nat.not_lt.mpr over]

theorem pending_member {s : State} {a key row excluded} (due : key ∈ s.due)
    (hit : s.read key = some row) (economic : row.recusals = some excluded)
    (member : a ∈ excluded ∨ row.bound a = true) : retained s a = true := by
  have h : s.due.any (pending s a) = true := by
    refine List.any_eq_true.mpr ⟨key,due,?_⟩
    rcases member with member|member <;> simp [pending,hit,economic,member]
  simp [retained,h]

/-- check_recusals compares the canonical vectors. For membership this is
the union of the proposer and every office in both mandates, including
offices under a terminated predecessor. No seat or unexpired clock is needed. -/
theorem pending_recused {s : State} {a key row excluded proposer} {terms prior : List Office}
    (due : key ∈ s.due) (hit : s.read key = some row) (economic : row.recusals = some excluded)
    (checked : ∀ who, who ∈ excluded ↔ who = proposer ∨
      ∃ p ∈ terms ++ prior, p.2 = who)
    (role : a = proposer ∨ ∃ p, (p ∈ terms ∨ p ∈ prior) ∧ p.2 = a) :
    retained s a = true := by
  apply pending_member due hit economic
  left
  simpa [checked] using role

/-- Local subtraction precedes addition, with no saturation at either boundary. -/
def adjust (total before after : Nat) : Option Nat :=
  if before ≤ total ∧ total - before + after < 2^64 then some (total - before + after) else none

theorem other_owners_keep_their_hold {total before after n}
    (ok : adjust total before after = some n) (other : before < total) : 0 < n := by
  unfold adjust at ok
  split at ok
  · injection ok
    omega
  · contradiction

end Iroha.Isi.Account.EconomicRetention
