import Iroha.Isi.Registry.MetadataAccountSet

/-! Account metadata writes on a root that may have application polls. There the key
`app_poll_register_v1` enrolls its own signer in one poll and writes no metadata. Every other key,
and this key on a root without polls, takes the retail-aware handler unchanged.

The codec projects the Norito string, its 208 hexadecimal bytes and the session digest over the
network, the application, the opening and the closing. Account digests are opaque. A board keeps
only whether it has ballots: a proof adds them, never this instruction. -/
namespace Iroha.Isi.Registry.Metadata.Poll
open Retail (Cell)

def selector := "app_poll_register_v1"

def dayMs : Nat := 86_400_000
/-- The opening is at most this far ahead of an enrollment. -/
def notice : Nat := 30 * dayMs
def duration : Nat := 90 * dayMs
/-- A board keeps its row this long after its closing. -/
def retention : Nat := 7 * dayMs
def boardSeats : Nat := 100
def totalSeats : Nat := 65536
def accountSeats : Nat := 16
/-- Successful enrollments of the whole network, and of one account, in any 24 hours. -/
def dailySeats : Nat := 200
def dailyOwner : Nat := 4

structure Seat where
  owner : Nat
  commitment : Nat
  height : Nat
  deriving DecidableEq

structure Board where
  opens : Nat
  closes : Nat
  bits : Nat
  /-- In the order of the commitments. -/
  seats : List Seat
  voted : Bool

structure Request where
  session : Nat
  opens : Nat
  closes : Nat
  commitment : Nat

structure Codec where
  request : String → Option Request
  owner : AccountId → Nat
  encodes : Board → Bool

/-- Only the kind of the authenticated beacon binding enters an enrollment. -/
inductive Beacon | bootstrap | installed | pqV1 deriving DecidableEq

structure Epoch where
  sameNetwork : Bool
  npos : Bool
  beacon : Beacon
  /-- One result per committee seat, true exactly for a readable ML-DSA public key. -/
  mldsa : List Bool

/-- Rows below `sc/application_poll_v1/`, which no contract can write, and the block. -/
structure Tables where
  /-- `application_polls_enabled` on the executing selection. -/
  selected : Bool
  /-- `anonymous_ballot_entrypoint_installed`. -/
  installed : Bool
  /-- `direct_application_enrollment`: this is the sole instruction that its account signed. -/
  direct : Bool
  /-- `mldsa::required`: the executing selection has an ML-DSA poll owner. -/
  strict : Bool
  /-- `direct_mldsa_poll_enrollment`: this is the sole instruction of a transaction on this
  network, signed by the enrolling account, whose single key is an ML-DSA key. -/
  mldsaDirect : Bool
  /-- `threshold_poll_owner`, absent on a catalog error. -/
  threshold : Option Bool
  /-- The epoch at the height of this block, absent if the schedule is not ready. -/
  epoch : Option Epoch
  codec : Codec
  now : Nat
  height : Nat
  /-- The stamp policy, if it is valid. -/
  stamp : Option Nat
  boards : Nat → Cell Board
  /-- Deadline index, by deadline and session. -/
  expiry : Nat × Nat → Bool
  total : Cell Nat
  held : Nat → Cell Nat
  next : Cell Nat
  /-- Time and account of the latest successful enrollments, by slot. -/
  recent : Nat → Cell (Nat × Nat)

/-- `mldsa::eligible_schedule`. The ordinary ML-DSA owner reads the key of the validated committee
through `validator_algorithm` and needs the PQ beacon under NPoS. The strict owner of the founding
checks every key and accepts each beacon that an NPoS network can have. -/
def Tables.schedule (s : Tables) : Bool :=
  s.epoch.any fun e => e.sameNetwork &&
    ((s.threshold == some false && e.mldsa.head? == some true && (!e.npos || e.beacon == .pqV1)) ||
     (s.threshold == some true && e.npos && !e.mldsa.isEmpty && e.mldsa.all id))

structure State where
  base : Retail.State
  polls : Tables

def project (w : World State) : World Retail.State := ⟨w.ledger, w.authz, w.fam.base⟩

/-- An absent counter is zero, and zero is stored as an absent row. -/
def count (c : Cell Nat) : Nat := c.read.getD 0
def store (n : Nat) : Cell Nat := if n = 0 then .absent else .value n

def board (s : Tables) (r : Request) : Option Board :=
  match s.boards r.session with
  | .value b => some b
  | .absent => s.stamp.map fun bits => ⟨r.opens, r.closes, bits, [], false⟩
  | .malformed => none

/-- A slot is taken until 24 hours after its enrollment. -/
def live (s : Tables) (slot : Nat) : Bool :=
  (s.recent slot).read.any fun row => decide (s.now - row.1 < dayMs)

def liveOf (s : Tables) (owner : Nat) : Nat :=
  (List.range dailySeats).countP fun slot =>
    live s slot && (s.recent slot).read.any fun row => row.2 == owner

def earlier (x y : Seat) : Bool := decide (x.commitment ≤ y.commitment)

def joined (s : Tables) (b : Board) (owner commitment : Nat) : Board :=
  {b with seats := (⟨owner, commitment, s.height⟩ :: b.seats).mergeSort earlier}

/-- `Poll::register`. -/
def boardChecks (s : Tables) (b : Board) (owner commitment : Nat) : Guards :=
  [(decide (s.now < b.opens), .policy), (decide (b.opens - s.now ≤ notice), .policy),
   (decide (b.opens < b.closes), .policy), (decide (b.closes - b.opens ≤ duration), .policy),
   (decide (b.closes + retention < 2^64), .policy), (!b.voted, .policy),
   (decide (b.seats.length < boardSeats), .policy), (commitment != 0, .policy),
   (b.seats.all fun x => x.owner != owner && x.commitment != commitment, .policy),
   (s.codec.encodes (joined s b owner commitment), .policy)]

/-- The seat counters and the window of the last 24 hours, `next_seat`. -/
def seatChecks (s : Tables) (owner : Nat) : Guards :=
  [(s.total.decodable, .policy), ((s.held owner).decodable, .policy),
   (decide (count s.total < totalSeats), .policy),
   (decide (count (s.held owner) < accountSeats), .policy),
   (s.next.decodable, .policy), (decide (count s.next < dailySeats), .policy),
   ((List.range dailySeats).all fun slot => (s.recent slot).decodable, .policy),
   (!live s (count s.next), .policy), (decide (liveOf s owner < dailyOwner), .policy)]

def requestChecks (s : Tables) (owner : Nat) : Option Request → Guards
  | none => [(false, .policy)]
  | some r => [((board s r).isSome, .policy)] ++ seatChecks s owner ++
      match board s r with
      | none => []
      | some b => boardChecks s b owner r.commitment

/-- The executor admits the write as ordinary metadata of its target. The poll owner then asks for
the one-use mark of a direct instruction and for the target's own signature. An ML-DSA owner also
asks for the one-use mark of a direct ML-DSA signature and for a committee of ML-DSA keys. -/
def enrollGuards (w : World State) (a d : AccountId) (v : String) : Guards :=
  let s := w.fam.polls
  Account.admission (Retail.project (project w)) a d selector true ++
    [(s.direct, .policy), (a == d, .policy), (s.installed, .policy),
      (!s.strict || (s.mldsaDirect && s.schedule), .policy)] ++
    requestChecks s (s.codec.owner a) (s.codec.request v)

/-- The first seat indexes the opening. The third makes a quorum and moves that deadline. -/
def deadlines (s : Tables) (r : Request) (seats : Nat) : Nat × Nat → Bool :=
  if seats = 1 then put s.expiry (r.opens, r.session) true
  else if seats = 3 then
    put (put s.expiry (r.opens, r.session) false) (r.closes + retention, r.session) true
  else s.expiry

def seated (s : Tables) (owner : Nat) (r : Request) (b : Board) : Tables :=
  let after := joined s b owner r.commitment
  {s with
    direct := false
    mldsaDirect := s.mldsaDirect && !s.strict
    boards := put s.boards r.session (.value after)
    expiry := deadlines s r after.seats.length
    recent := put s.recent (count s.next) (.value (s.now, owner))
    next := store ((count s.next + 1) % dailySeats)
    total := store (count s.total + 1)
    held := put s.held owner (store (count (s.held owner) + 1))}

def enrolled (s : Tables) (a : AccountId) (v : String) : Tables :=
  match s.codec.request v with
  | none => s
  | some r => match board s r with
    | none => s
    | some b => seated s (s.codec.owner a) r b

/-- Whether this write is an enrollment in a poll. -/
def enrolls (w : World State) (k : String) : Bool := k == selector && w.fam.polls.selected

def guards (w : World State) (a d : AccountId) (k v : String) : Guards :=
  if enrolls w k then enrollGuards w a d v else Retail.guards (project w) a d k v

def successor (w : World State) (a d : AccountId) (k v : String) : State :=
  if enrolls w k then {w.fam with polls := enrolled w.fam.polls a v}
  else {w.fam with base := Retail.successor (project w) d k v}

def exec (a d : AccountId) (k v : String) : Prog State Unit :=
  update (fun w => guards w a d k v) (fun w => successor w a d k v)

theorem ok_iff (a d k v) (w w' : World State) :
    (exec a d k v).run w = .ok ((), w') ↔ (∀ g ∈ guards w a d k v, g.1 = true) ∧
      w' = {w with fam := successor w a d k v} := update_ok _ _ _ _

theorem within (a d k v) : (exec a d k v).Within Effects.tables := update_within _ _

/-! ## Every other write -/

/-- A write that enrolls in no poll is exactly the retail-aware write, and it leaves every poll. -/
theorem ordinary_ok (a d k v) {w w' : World State} (ordinary : enrolls w k = false) :
    (exec a d k v).run w = .ok ((), w') ↔
      (Retail.exec a d k v).run (project w) = .ok ((), project w') ∧
        w'.fam.polls = w.fam.polls := by
  rw [ok_iff, Retail.ok_iff]
  simp only [guards, successor, ordinary, Bool.false_eq_true, ↓reduceIte]
  constructor
  · rintro ⟨g, rfl⟩
    exact ⟨⟨g, rfl⟩, rfl⟩
  · rintro ⟨⟨g, hp⟩, hr⟩
    refine ⟨g, ?_⟩
    cases w with | mk l z s => cases w' with | mk l' z' s' =>
      cases s with | mk b t => cases s' with | mk b' t' =>
        simp only [project, World.mk.injEq] at hp
        obtain ⟨rfl, rfl, rfl⟩ := hp
        cases hr
        rfl

theorem retail_ordinary (w : World State) : enrolls w Account.enrollment = false := by
  have : (Account.enrollment == selector) = false := by decide
  simp [enrolls, this]

/-- The result of ordered guards does not depend on the tables that they were read from. -/
theorem checks_error {σ τ : Type} (g : Guards) (w : World σ) (x : World τ) {e : Err}
    (h : (checks g).run w = .error e) : (checks g).run x = .error e := by
  induction g with
  | nil => simp [checks] at h
  | cons p ps ih =>
    obtain ⟨passed, reason⟩ := p
    cases passed with
    | false => simpa [checks] using h
    | true => exact (Retail.checks_passed reason ps x).trans (ih (by simpa [Retail.checks_passed] using h))

/-! ## Authority -/

/-- A seat in a poll needs the signature of the account that takes it, in a transaction that does
nothing else. Under an ML-DSA poll owner that is an ML-DSA signature, and every validator of the
block votes with an ML-DSA key. Every other write keeps the authority of the retail-aware
handler. -/
theorem authority (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w')) :
    (enrolls w k = true → a = d ∧ w.fam.polls.direct = true ∧
      (w.fam.polls.strict = true →
        w.fam.polls.mldsaDirect = true ∧ w.fam.polls.schedule = true)) ∧
    (enrolls w k = false →
      (k ≠ Account.enrollment → w.fam.base.base.ctx.genesis = true ∨ a = d ∨
        w.ledger.account a = true ∧ w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩ = true) ∧
      (k = Account.enrollment → a ≠ d ∧ ∃ domain,
        Retail.issuerDomain w.fam.base.retail d = some domain ∧
          Retail.isIssuer w.fam.base.retail w.authz a domain = true)) := by
  constructor
  · intro poll
    have g := ((ok_iff _ _ _ _ _ _).1 h).1
    simp only [guards, poll, ↓reduceIte] at g
    have direct := g (w.fam.polls.direct, .policy) (by simp [enrollGuards])
    have self := g (a == d, .policy) (by simp [enrollGuards])
    have strong := g (!w.fam.polls.strict || (w.fam.polls.mldsaDirect && w.fam.polls.schedule),
      .policy) (by simp [enrollGuards])
    exact ⟨by simpa using self, direct, fun strict => by simpa [strict] using strong⟩
  · intro ordinary
    exact Retail.authority a d k v ((ordinary_ok a d k v ordinary).1 h).1

/-! ## Enrollment in a poll -/

/-- What a successful enrollment found and wrote. -/
theorem enrolled_ok (a d v) {w w' : World State} (polls : w.fam.polls.selected = true)
    (h : (exec a d selector v).run w = .ok ((), w')) :
    ∃ r b, w.fam.polls.codec.request v = some r ∧ board w.fam.polls r = some b ∧
      (∀ g ∈ seatChecks w.fam.polls (w.fam.polls.codec.owner a), g.1 = true) ∧
      (∀ g ∈ boardChecks w.fam.polls b (w.fam.polls.codec.owner a) r.commitment, g.1 = true) ∧
      w' = {w with fam := {w.fam with
        polls := seated w.fam.polls (w.fam.polls.codec.owner a) r b}} := by
  have poll : enrolls w selector = true := by simp [enrolls, polls]
  obtain ⟨g, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  simp only [guards, poll, ↓reduceIte, enrollGuards] at g
  have inner : ∀ p ∈ requestChecks w.fam.polls (w.fam.polls.codec.owner a)
      (w.fam.polls.codec.request v), p.1 = true := fun p hp => g p (List.mem_append_right _ hp)
  cases hr : w.fam.polls.codec.request v with
  | none => simp [hr, requestChecks] at inner
  | some r =>
    rw [hr] at inner
    cases hb : board w.fam.polls r with
    | none => simp [requestChecks, hb] at inner
    | some b =>
      simp only [requestChecks, hb] at inner
      refine ⟨r, b, rfl, hb, fun p hp => inner p ?_, fun p hp => inner p ?_, ?_⟩
      · exact List.mem_append_left _ (List.mem_append_right _ hp)
      · exact List.mem_append_right _ hp
      · simp [successor, poll, enrolled, hr, hb]

/-- A successful enrollment found its owner: the ML-DSA owner an eligible schedule, and every owner
a poll that opens within 30 days of this block and lasts at most 90 days, also on a board that
already stands. -/
theorem registration_window (a d v) {w w' : World State} (polls : w.fam.polls.selected = true)
    (h : (exec a d selector v).run w = .ok ((), w')) :
    (w.fam.polls.strict = true → w.fam.polls.threshold ≠ none) ∧
    ∃ r b, w.fam.polls.codec.request v = some r ∧ board w.fam.polls r = some b ∧
      w.fam.polls.now < b.opens ∧ b.opens - w.fam.polls.now ≤ notice ∧
      b.opens < b.closes ∧ b.closes - b.opens ≤ duration := by
  refine ⟨fun strict missing => ?_, ?_⟩
  · have ready := (((authority a d selector v h).1 (by simp [enrolls, polls])).2.2 strict).2
    simp only [Tables.schedule, missing, Option.any_eq_true] at ready
    obtain ⟨e, _, fits⟩ := ready
    simp at fits
  · obtain ⟨r, b, request, found, _, fits, _⟩ := enrolled_ok a d v polls h
    have at' := fun p hp => fits p hp
    refine ⟨r, b, request, found, ?_, ?_, ?_, ?_⟩
    · simpa using at' (decide (w.fam.polls.now < b.opens), .policy) (by simp [boardChecks])
    · simpa using at' (decide (b.opens - w.fam.polls.now ≤ notice), .policy) (by simp [boardChecks])
    · simpa using at' (decide (b.opens < b.closes), .policy) (by simp [boardChecks])
    · simpa using at' (decide (b.closes - b.opens ≤ duration), .policy) (by simp [boardChecks])

/-- An enrollment writes no metadata and no retail record, moves no value and grants no right. -/
theorem enroll_frame (a d v) {w w' : World State} (polls : w.fam.polls.selected = true)
    (h : (exec a d selector v).run w = .ok ((), w')) :
    w'.fam.base = w.fam.base ∧ w'.ledger = w.ledger ∧ w'.authz = w.authz := by
  obtain ⟨_, _, _, _, _, _, rfl⟩ := enrolled_ok a d v polls h
  exact ⟨rfl, rfl, rfl⟩

/-- Before the opening and before any ballot, the signer gets one new seat, and nobody else a
seat or a change. No account and no commitment sits twice. -/
theorem enroll_seat (a d v) {w w' : World State} (polls : w.fam.polls.selected = true)
    (h : (exec a d selector v).run w = .ok ((), w')) :
    ∃ r b after, w.fam.polls.codec.request v = some r ∧ board w.fam.polls r = some b ∧
      w'.fam.polls.boards r.session = .value after ∧
      (∀ other, other ≠ r.session → w'.fam.polls.boards other = w.fam.polls.boards other) ∧
      (∀ x, x ∈ after.seats ↔
        x = ⟨w.fam.polls.codec.owner a, r.commitment, w.fam.polls.height⟩ ∨ x ∈ b.seats) ∧
      after.seats.length = b.seats.length + 1 ∧ after.seats.length ≤ boardSeats ∧
      (∀ x ∈ b.seats, x.owner ≠ w.fam.polls.codec.owner a ∧ x.commitment ≠ r.commitment) ∧
      w.fam.polls.now < after.opens ∧ after.voted = false := by
  obtain ⟨r, b, hr, hb, _, g, rfl⟩ := enrolled_ok a d v polls h
  have early := g (decide (w.fam.polls.now < b.opens), .policy) (by simp [boardChecks])
  have room := g (decide (b.seats.length < boardSeats), .policy) (by simp [boardChecks])
  have unvoted := g (!b.voted, .policy) (by simp [boardChecks])
  have fresh := g (b.seats.all fun x => x.owner != w.fam.polls.codec.owner a &&
    x.commitment != r.commitment, .policy) (by simp [boardChecks])
  refine ⟨r, b, joined w.fam.polls b (w.fam.polls.codec.owner a) r.commitment, hr, hb,
    by simp [seated, put], fun other ne => by simp [seated, put, ne], fun x => ?_, ?_, ?_, ?_,
    by simpa [joined] using early, by simpa [joined] using unvoted⟩
  · simp [joined, List.mem_mergeSort]
  · simp [joined, List.length_mergeSort]
  · have := of_decide_eq_true room
    simp only [joined, List.length_mergeSort, List.length_cons]
    omega
  · intro x hx
    simpa using (List.all_eq_true.1 fresh) x hx

/-- Once the opening has come, no seat is given, whoever signs. -/
theorem opened_refused (a d v) (w : World State) (polls : w.fam.polls.selected = true)
    {r : Request} {b : Board} (hr : w.fam.polls.codec.request v = some r)
    (hb : board w.fam.polls r = some b) (opened : b.opens ≤ w.fam.polls.now) (w' : World State) :
    (exec a d selector v).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨r', b', hr', hb', _, g, _⟩ := enrolled_ok a d v polls h
  rw [hr] at hr'; cases hr'
  rw [hb] at hb'; cases hb'
  have := of_decide_eq_true (g (decide (w.fam.polls.now < b.opens), .policy) (by simp [boardChecks]))
  omega

/-- The mark of the direct instruction is used up, so nothing nested in it can enroll again. -/
theorem enroll_once (a d v) {w w' : World State} (polls : w.fam.polls.selected = true)
    (h : (exec a d selector v).run w = .ok ((), w')) (a₂ d₂ : AccountId) (v₂ : String)
    (w₂ : World State) : (exec a₂ d₂ selector v₂).run w' ≠ .ok ((), w₂) := by
  obtain ⟨_, _, _, _, _, _, rfl⟩ := enrolled_ok a d v polls h
  intro second
  have := ((authority a₂ d₂ selector v₂ second).1 (by simp [enrolls, seated, polls])).2.1
  simp [seated] at this

/-! ## Every write -/

/-- Seats are bounded for the network and for each account. -/
def Bounded (s : Tables) : Prop :=
  count s.total ≤ totalSeats ∧ ∀ owner, count (s.held owner) ≤ accountSeats

theorem count_store (n : Nat) : count (store n) = n := by
  unfold store
  split <;> simp_all [count, Cell.read]

theorem exec_bounded (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w'))
    (before : Bounded w.fam.polls) : Bounded w'.fam.polls := by
  cases way : enrolls w k with
  | false => rw [((ordinary_ok a d k v way).1 h).2]; exact before
  | true =>
    have both : k = selector ∧ w.fam.polls.selected = true := by simpa [enrolls] using way
    obtain ⟨rfl, polls⟩ := both
    obtain ⟨r, b, _, _, g, _, rfl⟩ := enrolled_ok a d v polls h
    have total := of_decide_eq_true
      (g (decide (count w.fam.polls.total < totalSeats), .policy) (by simp [seatChecks]))
    have own := of_decide_eq_true
      (g (decide (count (w.fam.polls.held (w.fam.polls.codec.owner a)) < accountSeats), .policy)
        (by simp [seatChecks]))
    refine ⟨?_, fun owner => ?_⟩
    · simp only [seated, count_store]; omega
    · by_cases same : owner = w.fam.polls.codec.owner a
      · subst same; simp only [seated, put, ↓reduceIte, count_store]; omega
      · simpa [seated, put, same] using before.2 owner

/-- No metadata write, poll enrollments included, changes a decodable retail record. -/
theorem preserves_record (a d k v) {w w' : World State}
    (h : (exec a d k v).run w = .ok ((), w')) (key : Nat) (r : Retail.Record)
    (old : w.fam.base.retail.records key = .value r) :
    w'.fam.base.retail.records key = .value r := by
  cases way : enrolls w k with
  | false => exact Retail.preserves_record a d k v ((ordinary_ok a d k v way).1 h).1 key r old
  | true =>
    have both : k = selector ∧ w.fam.polls.selected = true := by simpa [enrolls] using way
    obtain ⟨rfl, polls⟩ := both
    rw [(enroll_frame a d v polls h).1]; exact old

inductive Step : World State → World State → Prop
  | set (a d k v) (h : (exec a d k v).run w = .ok ((), w')) : Step w w'
  | remove (a d k) (h : (Retail.erase a d k).run (project w) = .ok ((), project w'))
      (frame : w'.fam.polls = w.fam.polls) : Step w w'

/-- Every account metadata history keeps the retail records and the seat bounds. -/
theorem reachable_sound {w w' : World State} (h : Reach Step w w')
    (bounded : Bounded w.fam.polls) (key : Nat) (r : Retail.Record)
    (old : w.fam.base.retail.records key = .value r) :
    Bounded w'.fam.polls ∧ w'.fam.base.retail.records key = .value r := by
  induction h with
  | refl => exact ⟨bounded, old⟩
  | next _ hs ih =>
    cases hs with
    | set a d k v ex =>
      exact ⟨exec_bounded a d k v ex ih.1, preserves_record a d k v ex key r ih.2⟩
    | remove a d k ex frame =>
      refine ⟨by rw [frame]; exact ih.1, ?_⟩
      have same := ((Retail.erase_eq _ _ _ _ _).1 ex).2
      have : _ = _ := congrArg (fun t => t.records key) same
      exact this.trans ih.2

/-! ## Retail enrollment through this handler -/

theorem already_enrolled (a d v) {w w' : World State}
    (existsRow : (Retail.saved w.fam.base.retail d).read.isSome)
    (h : (exec a d Account.enrollment v).run w = .ok ((), w')) : w' = w := by
  obtain ⟨retail, polls⟩ := (ordinary_ok a d _ v (retail_ordinary w)).1 h
  have same := Retail.already_enrolled a d v (w := project w) existsRow retail
  cases w with | mk l z s => cases w' with | mk l' z' s' =>
    cases s with | mk b t => cases s' with | mk b' t' =>
      simp only [project, World.mk.injEq] at same
      obtain ⟨rfl, rfl, rfl⟩ := same
      cases polls
      rfl

theorem first_enrollment (a d v) {w w' : World State}
    (missing : Retail.saved w.fam.base.retail d = .absent)
    (h : (exec a d Account.enrollment v).run w = .ok ((), w')) :
    ∃ p, Retail.selected (project w) = some p ∧
      let r := Retail.record (project w) d p
      let hash := w.fam.base.retail.codec.accountDigest d
      w'.fam.base.retail.records hash = .value r ∧
      w'.fam.base.retail.frontier (r.startMs, hash) = .value 1 ∧
      r.minor * 10^26 = w.ledger.amount (w.fam.base.retail.amx.paymentAsset d p.asset) :=
  Retail.first_enrollment a d v (w := project w) (w' := project w') missing
    ((ordinary_ok a d _ v (retail_ordinary w)).1 h).1

theorem wrong_issuer_refused (w : World State) (a d : AccountId) (v : String)
    (denied : (Retail.issuerDomain w.fam.base.retail d).any
      (Retail.isIssuer w.fam.base.retail w.authz a) = false) :
    (exec a d Account.enrollment v).run w = .error .policy := by
  have retail := Retail.wrong_issuer_refused (project w) a d v denied
  have refused : (checks (Retail.guards (project w) a d Account.enrollment v)).run (project w) =
      .error .policy := by
    cases hc : (checks (Retail.guards (project w) a d Account.enrollment v)).run (project w) with
    | ok out => simp [Retail.exec, update, hc] at retail
    | error e => simpa [Retail.exec, update, hc] using retail
  have here := checks_error _ (project w) w refused
  simp [exec, update, guards, retail_ordinary w, here]

theorem issuer_token_enrolls (w : World State) (a d : AccountId) (domain : Nat) (v : String)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : Retail.issuerDomain w.fam.base.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩])
    (enabled : (w.fam.base.retail.codec.boolValue v == some true) = true)
    (active : w.fam.base.retail.retired (w.fam.base.retail.codec.accountDigest d) = false)
    (readable : (Retail.saved w.fam.base.retail d).decodable = true)
    (remaining : ∀ g ∈ Retail.enrollChecks (project w) d, g.1 = true) :
    (exec a d Account.enrollment v).run w =
      .ok ((), {w with fam := {w.fam with base := Retail.afterEnroll (project w) d}}) :=
  (ordinary_ok a d _ v (retail_ordinary w)).2
    ⟨Retail.issuer_token_enrolls (project w) a d domain v separate existsA existsD primary token
      enabled active readable remaining, rfl⟩

isi "iroha.set_key_value" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for SetKeyValue<Account>",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) const ENROLL:",
    "crates/iroha_core/src/governance/application_poll.rs::const PREFIX:",
    "crates/iroha_core/src/governance/application_poll.rs::const LIMIT:",
    "crates/iroha_core/src/governance/application_poll.rs::const MAX_STORED_POLL_BYTES:",
    "crates/iroha_core/src/governance/application_poll.rs::const TOTAL_SEATS:",
    "crates/iroha_core/src/governance/application_poll.rs::const ACCOUNT_SEATS:",
    "crates/iroha_core/src/governance/application_poll.rs::const DAY:",
    "crates/iroha_core/src/governance/application_poll.rs::const NOTICE:",
    "crates/iroha_core/src/governance/application_poll.rs::const DURATION:",
    "crates/iroha_core/src/governance/application_poll.rs::const DAILY_SEATS:",
    "crates/iroha_core/src/governance/application_poll.rs::const DAILY_OWNER:",
    "crates/iroha_core/src/governance/application_poll.rs::const RETENTION:",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/governance/application_poll.rs::fn available(",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/governance/application_poll.rs::fn registration(",
    "crates/iroha_core/src/governance/application_poll.rs::fn next_seat(",
    "crates/iroha_core/src/governance/application_poll.rs::fn counter(",
    "crates/iroha_core/src/governance/application_poll.rs::fn set_counter(",
    "crates/iroha_core/src/governance/application_poll.rs::fn stamp(",
    "crates/iroha_core/src/governance/application_poll.rs::fn decode(session: Id, bytes: &[u8])",
    "crates/iroha_core/src/governance/application_poll.rs::fn register(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn required(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(crate) fn direct_enrollment(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(crate) fn eligible_strict_poll_epoch(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::fn eligible_epoch(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn eligible_schedule(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub fn application_polls_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn mldsa_poll_owner(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn threshold_poll_owner(",
    "crates/iroha_core/src/tx.rs::pub(crate) fn anonymous_ballot_entrypoint_installed(",
    "crates/iroha_core/src/executor.rs::fn direct_instruction_of_type<",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_modify_account_metadata(",
    "crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
    "crates/iroha_core/src/executor.rs::fn extract_account_metadata_target(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn is_reserved_multisig_metadata_key(",
    "crates/iroha_core/src/smartcontracts/limits.rs::pub fn enforce_json_size(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/retail_fee.rs::fn world_read_error(",
    "crates/iroha_core/src/retail_fee.rs::fn invalid(",
    "crates/iroha_core/src/retail_fee.rs::pub(crate) fn ensure_not_rekeyed(",
    "crates/iroha_core/src/retail_fee.rs::pub fn is_account_issuer_for_primary_alias(",
    "crates/iroha_data_model/src/account/rekey.rs::pub fn domain_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn account_state(",
    "crates/iroha_data_model/src/parameter/custom/collection.rs::pub fn get_by_name(",
    "crates/iroha_core/src/retail_fee.rs::fn registry(",
    "crates/iroha_core/src/retail_fee.rs::pub fn policy_at(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeePolicyV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::fn validate_registry_entry_authorization(",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeParliamentAuthorizationV1 {",
    "crates/iroha_data_model/src/validation_fee.rs::impl ValidationFeeTreasuryPayoutBindingV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyRegistryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeePayoutPolicyEntryV1 {",
    "crates/iroha_data_model/src/validation_fee/payout.rs::impl ValidationFeeRewardCustodyV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::impl RetailFeeScheduleV1 {",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn validate_retail_activation(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn honiara_month_bounds(",
    "crates/iroha_data_model/src/validation_fee/retail.rs::pub fn enroll(account_id: AccountId,",
    "crates/iroha_core/src/retail_fee.rs::fn stored_balance(",
    "crates/iroha_core/src/retail_fee.rs::pub fn write_account(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub(super) fn update(",
    "crates/iroha_core/src/retail_fee/reward_history.rs::pub fn ensure_reward_history_open(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_wallet_id(",
    "crates/iroha_core/src/retail_fee.rs::pub fn receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn initialize_receipt_head(",
    "crates/iroha_core/src/retail_fee.rs::fn write_receipt_head(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::pub fn update_receipt_head_tree(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn update(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn store_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn read_branch(",
    "crates/iroha_core/src/validation_fee_rewards/head_tree.rs::fn expand("]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [exec_bounded, preserves_record, enroll_frame, enroll_seat, enroll_once,
    already_enrolled]
  property := [ordinary_ok, registration_window, opened_refused, first_enrollment, wrong_issuer_refused,
    issuer_token_enrolls]


end Iroha.Isi.Registry.Metadata.Poll
