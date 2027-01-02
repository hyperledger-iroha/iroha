import Iroha.Isi.Registry.MetadataAccountSet

/-! The application poll branch of SetKeyValue<Account>, and the complete boxed handler.

While the governed poll addition is selected without a restriction, the key `app_poll_register_v1`
is an enrollment request instead of metadata. The account enrolls itself: metadata permissions and
the genesis exception do not replace its own authority. Without the addition the key is ordinary
metadata. Every other key keeps the model of `Metadata.Retail`.

Poll boards are the `sc/application_poll_v1/<session>` rows of smart_contract_state, a key range
disjoint from those of `Retail.Tables`. A `.value` cell is a row that the native decoder accepts,
which `Board.Valid` restates, and the codec projections denote only typed decoding. The session
digest binds the network, the application, the subject and both times. Every native refusal of this
branch is an invariant violation. Casting a ballot is not an instruction and has no model here.

Both ML-DSA owners accept an enrollment only as the sole instruction of a transaction that an
ML-DSA account signed itself, on an eligible schedule for this network. The threshold owner is
fixed at genesis. It also bounds the requested registration and voting periods. The executor
marks the signed instruction before it runs. An enrollment uses the mark up, so that no nested
call can enroll with it. -/
namespace Iroha.Isi.Registry.Metadata.Poll

def enrollKey := "app_poll_register_v1"

/-- Most voters of one board. -/
def limit : Nat := 100

/-- One enrolled voter: the digest of the account identity, and the 128-byte credential commitment
read as a big-endian number, so that numeric order is the native bytewise order. -/
structure Seat where
  holder : Nat
  commitment : Nat
  deriving DecidableEq

/-- One counted ballot. Enrollment never adds or reads its fields. -/
structure Ballot where
  nullifier : Nat
  choice : Nat
  record : Nat
  deriving DecidableEq

structure Board where
  opens : UInt64
  closes : UInt64
  seats : List Seat
  entries : List Ballot
  counts : Nat × Nat × Nat

/-- The decoded 208-byte enrollment payload, with the session digest of its first 80 bytes. -/
structure Request where
  session : Nat
  opens : UInt64
  closes : UInt64
  commitment : Nat

structure Codec where
  /-- Typed decode of the JSON value as a string. -/
  text : String → Option String
  /-- Exactly 416 lowercase hexadecimal digits. -/
  request : String → Option Request
  holder : AccountId → Nat
  encodes : Board → Bool

/-- Only the kind of the authenticated beacon binding enters enrollment. -/
inductive Beacon | bootstrap | installed | pqV1 deriving DecidableEq

structure Epoch where
  sameNetwork : Bool
  npos : Bool
  beacon : Beacon
  /-- One result per committee seat, true exactly for a readable ML-DSA public key. -/
  mldsa : List Bool

structure Tables where
  /-- The addition is selected, and no restriction other than deprecation covers it. -/
  enabled : Bool
  /-- The anonymous ballot entry point is installed. -/
  ballots : Bool
  /-- Whether the selected owner requires ML-DSA. An unresolved owner refuses enrollment. -/
  strict : Option Bool
  /-- The executor's mark: this is the sole instruction of a transaction on this network, signed by
  the enrolling account, whose single key is an ML-DSA key. -/
  direct : Bool
  /-- The separate threshold-owner lookup, absent on catalog error. -/
  threshold : Option Bool
  /-- The epoch at the current block height, absent if the schedule is not ready. -/
  epoch : Option Epoch
  /-- Block time in milliseconds. -/
  now : UInt64
  codec : Codec
  boards : Nat → Retail.Cell Board

/-- The standard ML-DSA owner reads the first key of the validated committee through
`validator_algorithm`. The threshold owner explicitly checks every key and accepts only the
bootstrap and installed threshold beacon bindings under NPoS. -/
def Tables.schedule (t : Tables) : Bool :=
  t.epoch.any fun e => e.sameNetwork &&
    ((t.threshold == some false && e.mldsa.head? == some true && (!e.npos || e.beacon == .pqV1)) ||
     (t.threshold == some true && e.npos && (e.beacon == .bootstrap || e.beacon == .installed) &&
      !e.mldsa.isEmpty && e.mldsa.all id))

structure State where
  base : Retail.State
  polls : Tables

def inner (w : World State) : World Retail.State := ⟨w.ledger, w.authz, w.fam.base⟩

/-- The handler takes the poll branch. -/
def taken (w : World State) (k : String) : Bool := k == enrollKey && w.fam.polls.enabled

def tally (entries : List Ballot) (choice : Nat) : Nat :=
  (entries.filter (fun e => e.choice == choice)).length

/-- What the native decoder requires of a stored board. It compares the first commitment with zero,
which the order extends to every seat. -/
structure Board.Valid (b : Board) : Prop where
  window : b.opens < b.closes
  occupied : b.seats ≠ []
  bound : b.seats.length ≤ limit
  ballots : b.entries.length ≤ b.seats.length
  ordered : b.seats.Pairwise (fun x y => x.commitment < y.commitment)
  nonzero : ∀ s ∈ b.seats, s.commitment ≠ 0
  holders : b.seats.Pairwise (fun x y => x.holder ≠ y.holder)
  nullifiers : b.entries.Pairwise (fun x y => x.nullifier < y.nullifier)
  choices : ∀ e ∈ b.entries, e.choice < 3
  counted : b.counts = (tally b.entries 0, tally b.entries 1, tally b.entries 2)

/-- Add a seat at its place in commitment order. The native code appends the seat and sorts. For
distinct commitments the sorted arrangement is unique, and `place_perm` and `place_ordered` show
that this is the same list. -/
def place (s : Seat) : List Seat → List Seat
  | [] => [s]
  | x :: xs => if s.commitment < x.commitment then s :: x :: xs else x :: place s xs

theorem place_perm (s : Seat) (l : List Seat) : (place s l).Perm (s :: l) := by
  induction l with
  | nil => exact List.Perm.refl _
  | cons x xs ih =>
    unfold place
    split
    · exact List.Perm.refl _
    · exact (ih.cons x).trans (List.Perm.swap s x xs)

theorem mem_place (s x : Seat) (l : List Seat) : x ∈ place s l ↔ x = s ∨ x ∈ l := by
  rw [(place_perm s l).mem_iff, List.mem_cons]

theorem place_ordered (s : Seat) (l : List Seat)
    (ordered : l.Pairwise (fun x y => x.commitment < y.commitment))
    (fresh : ∀ x ∈ l, x.commitment ≠ s.commitment) :
    (place s l).Pairwise (fun x y => x.commitment < y.commitment) := by
  induction l with
  | nil => simp [place]
  | cons x xs ih =>
    obtain ⟨first, rest⟩ := List.pairwise_cons.1 ordered
    unfold place
    split
    · rename_i before
      refine List.pairwise_cons.2 ⟨?_, ordered⟩
      intro y hy
      rcases List.mem_cons.1 hy with rfl | hy
      · exact before
      · exact Nat.lt_trans before (first y hy)
    · rename_i after
      have other := fresh x (List.mem_cons_self ..)
      refine List.pairwise_cons.2 ⟨?_, ih rest (fun y hy => fresh y (List.mem_cons_of_mem _ hy))⟩
      intro y hy
      rcases (mem_place s y xs).1 hy with rfl | hy
      · omega
      · exact first y hy

/-- The stored board of the session, or an empty one with the requested times. -/
def board (t : Tables) (r : Request) : Board :=
  ((t.boards r.session).read).getD ⟨r.opens, r.closes, [], [], (0, 0, 0)⟩

def seat (t : Tables) (d : AccountId) (r : Request) : Seat := ⟨t.codec.holder d, r.commitment⟩

def enrolled (t : Tables) (d : AccountId) (r : Request) : Board :=
  {board t r with seats := place (seat t d r) (board t r).seats}

/-- The tables after the signer took its seat. The strict owner has used the mark up. -/
def seated (t : Tables) (d : AccountId) (r : Request) : Tables :=
  {t with boards := put t.boards r.session (.value (enrolled t d r)),
          direct := t.direct && t.strict == some false}

def requested (t : Tables) (v : String) : Option Request := (t.codec.text v).bind t.codec.request

/-- Milliseconds in one protocol day. -/
def dayMs : Nat := 86_400_000

/-- The handler resolves the threshold owner even outside strict mode. It checks the decoded
request before looking up any existing board. Strict time order makes the native subtractions
exact, including when the closing time is the largest representable timestamp. -/
def registrationWindow (t : Tables) (r : Request) : Bool :=
  t.threshold == some false || (t.threshold == some true &&
    decide (t.now < r.opens ∧ r.opens < r.closes ∧
      r.opens.toNat - t.now.toNat ≤ 30 * dayMs ∧ r.closes.toNat - r.opens.toNat ≤ 90 * dayMs))

def boardGuards (t : Tables) (d : AccountId) (r : Request) : Guards :=
  let b := board t r
  [(registrationWindow t r, .policy),
   ((t.boards r.session).decodable, .policy), (decide (t.now < b.opens), .policy),
   (decide (b.opens < b.closes), .policy), (b.entries.isEmpty, .policy),
   (decide (b.seats.length < limit), .policy), (r.commitment != 0, .policy),
   (b.seats.all (fun s => s.holder != t.codec.holder d && s.commitment != r.commitment), .policy),
   (t.codec.encodes (enrolled t d r), .policy)]

def ownerAllows (t : Tables) : Bool :=
  t.strict == some false || (t.strict == some true && (t.direct && t.schedule))

def enrollGuards (t : Tables) (a d : AccountId) (v : String) : Guards :=
  [((t.codec.text v).isSome, .policy), (a == d, .policy), (t.ballots, .policy),
   (ownerAllows t, .policy), ((requested t v).isSome, .policy)] ++
  (match requested t v with | none => [] | some r => boardGuards t d r)

def afterEnroll (t : Tables) (d : AccountId) (v : String) : Tables :=
  match requested t v with
  | none => t
  | some r => seated t d r

def guards (w : World State) (a d : AccountId) (k v : String) : Guards :=
  if taken w k then
    Account.admission (Retail.project (inner w)) a d k true ++ enrollGuards w.fam.polls a d v
  else Retail.guards (inner w) a d k v

def successor (w : World State) (d : AccountId) (k v : String) : State :=
  if taken w k then {w.fam with polls := afterEnroll w.fam.polls d v}
  else {w.fam with base := Retail.successor (inner w) d k v}

def exec (a d : AccountId) (k v : String) : Prog State Unit :=
  update (fun w => guards w a d k v) (fun w => successor w d k v)

theorem ok_iff (a d k v) (w w' : World State) :
    (exec a d k v).run w = .ok ((), w') ↔ (∀ g ∈ guards w a d k v, g.1 = true) ∧
      w' = {w with fam := successor w d k v} := update_ok _ _ _ _

theorem within (a d k v) : (exec a d k v).Within Effects.tables := update_within _ _

/-! ### The branch that the poll addition does not take -/

theorem retail_key (w : World State) : taken w Account.enrollment = false := by
  have other : (Account.enrollment == enrollKey) = false := by decide
  simp [taken, other]

/-- A refusal depends only on the guards, not on the state they were read from. -/
theorem checks_error {σ τ : Type} (g : Guards) (w : World σ) (x : World τ) (e : Err)
    (h : (checks g).run w = .error e) : (checks g).run x = .error e := by
  induction g with
  | nil => simp [checks] at h
  | cons p ps ih =>
    obtain ⟨passed, reason⟩ := p
    cases passed with
    | false => simpa [checks] using h
    | true => exact (by simpa [checks] using ih (by simpa [checks] using h))

/-- Outside the poll branch the handler is the retail-aware handler, with the boards unchanged. -/
theorem outside {w : World State} {k : String} (other : taken w k = false) (a d v) (w' : World State) :
    (exec a d k v).run w = .ok ((), w') ↔
      (Retail.exec a d k v).run (inner w) = .ok ((), inner w') ∧ w'.fam.polls = w.fam.polls := by
  rw [ok_iff, Retail.ok_iff]
  simp only [guards, successor, other, Bool.false_eq_true, if_false]
  constructor
  · rintro ⟨g, rfl⟩
    exact ⟨⟨g, rfl⟩, rfl⟩
  · rintro ⟨⟨g, same⟩, polls⟩
    refine ⟨g, ?_⟩
    cases w with | mk l z s =>
      cases w' with | mk l' z' s' =>
        cases s with | mk b t =>
          cases s' with | mk b' t' =>
            simp only [inner, World.mk.injEq] at same
            obtain ⟨rfl, rfl, rfl⟩ := same
            cases polls
            rfl

theorem outside_error {w : World State} {k : String} (other : taken w k = false) (a d v) {e : Err}
    (h : (Retail.exec a d k v).run (inner w) = .error e) : (exec a d k v).run w = .error e := by
  have same : guards w a d k v = Retail.guards (inner w) a d k v := by simp [guards, other]
  cases found : (checks (Retail.guards (inner w) a d k v)).run (inner w) with
  | ok r =>
    obtain ⟨u, x⟩ := r
    obtain ⟨g, rfl⟩ := (checks_ok _ _ _).1 found
    rw [(Retail.ok_iff a d k v _ _).2 ⟨g, rfl⟩] at h
    cases h
  | error e' =>
    have inside : (Retail.exec a d k v).run (inner w) = .error e' := by
      simp [Retail.exec, update, found]
    rw [inside] at h
    cases h
    have here := checks_error _ _ w _ found
    simp [exec, update, same, here]

/-! ### Authority -/

/-- An enrollment is always the account's own instruction. Both strict owners require a direct
ML-DSA enrollment on an eligible schedule. Outside the poll branch a retail enrollment needs the
issuer capability of the wallet's primary alias domain, and every other key needs ownership or
the exact metadata permission. -/
theorem authority (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w')) :
    (taken w k = true → a = d ∧ w.fam.polls.ballots = true ∧
      (w.fam.polls.strict = some false ∨ (w.fam.polls.strict = some true ∧
        w.fam.polls.direct = true ∧ w.fam.polls.schedule = true))) ∧
    (taken w k = false →
      (k ≠ Account.enrollment → w.fam.base.base.ctx.genesis = true ∨ a = d ∨
        w.ledger.account a = true ∧ w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩ = true) ∧
      (k = Account.enrollment → a ≠ d ∧ ∃ domain,
        Retail.issuerDomain w.fam.base.retail d = some domain ∧
        Retail.isIssuer w.fam.base.retail w.authz a domain = true)) := by
  constructor
  · intro branch
    have g := ((ok_iff _ _ _ _ _ _).1 h).1
    rw [guards, if_pos branch] at g
    refine ⟨?_, ?_, ?_⟩
    · simpa using g (a == d, .policy) (by simp [enrollGuards])
    · exact g (w.fam.polls.ballots, .policy) (by simp [enrollGuards])
    · simpa [ownerAllows] using g (ownerAllows w.fam.polls, .policy) (by simp [enrollGuards])
  · intro other
    exact Retail.authority a d k v ((outside other a d v w').1 h).1

/-- A successful strict enrollment resolves the owner and uses the current network's ready
epoch. The NPoS beacon bindings of the two strict owners are disjoint. -/
theorem strict_schedule (a d v) {w w' : World State} (on : w.fam.polls.enabled = true)
    (strict : w.fam.polls.strict = some true) (h : (exec a d enrollKey v).run w = .ok ((), w')) :
    ∃ e, w.fam.polls.epoch = some e ∧ e.sameNetwork = true ∧
      ((w.fam.polls.threshold = some false ∧ e.mldsa.head? = some true ∧
        (e.npos = false ∨ e.beacon = .pqV1)) ∨
       (w.fam.polls.threshold = some true ∧ e.npos = true ∧
        (e.beacon = .bootstrap ∨ e.beacon = .installed) ∧
        e.mldsa ≠ [] ∧ ∀ seat ∈ e.mldsa, seat = true)) := by
  have branch : taken w enrollKey = true := by simp [taken, on]
  have allowed := ((authority a d enrollKey v h).1 branch).2.2
  simp [strict] at allowed
  simpa [Tables.schedule, Option.any_eq_true, List.all_eq_true, and_assoc] using allowed.2

/-! ### Enrollment -/

/-- Every successful enrollment resolves the owner. For a threshold poll the requested opening
is at most 30 days ahead and the voting period lasts at most 90 days. -/
theorem registration_window (a d v) {w w' : World State} {r : Request}
    (on : w.fam.polls.enabled = true) (h : (exec a d enrollKey v).run w = .ok ((), w'))
    (named : requested w.fam.polls v = some r) :
    w.fam.polls.threshold = some false ∨
      (w.fam.polls.threshold = some true ∧ w.fam.polls.now < r.opens ∧ r.opens < r.closes ∧
       r.opens.toNat - w.fam.polls.now.toNat ≤ 30 * dayMs ∧
       r.closes.toNat - r.opens.toNat ≤ 90 * dayMs) := by
  have branch : taken w enrollKey = true := by simp [taken, on]
  have g := ((ok_iff _ _ _ _ _ _).1 h).1
  rw [guards, if_pos branch] at g
  simpa [registrationWindow] using g (registrationWindow w.fam.polls r, .policy)
    (by simp [enrollGuards, named, boardGuards])

/-- The exact result of a successful enrollment: one new seat for the signer on a board that has
not opened, with the ledger, the permissions, the metadata and the retail tables unchanged. -/
theorem enrolls (a d v) {w w' : World State} (on : w.fam.polls.enabled = true)
    (h : (exec a d enrollKey v).run w = .ok ((), w')) :
    ∃ r, requested w.fam.polls v = some r ∧ a = d ∧
      w.fam.polls.now < (board w.fam.polls r).opens ∧ (board w.fam.polls r).entries = [] ∧
      (board w.fam.polls r).seats.length < limit ∧
      w' = {w with fam := {w.fam with polls := seated w.fam.polls d r}} := by
  have branch : taken w enrollKey = true := by simp [taken, on]
  have self := ((authority a d enrollKey v h).1 branch).1
  obtain ⟨g, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  rw [guards, if_pos branch] at g
  have some' := g ((requested w.fam.polls v).isSome, .policy) (by simp [enrollGuards])
  cases found : requested w.fam.polls v with
  | none => simp [found] at some'
  | some r =>
    have inside : ∀ p ∈ boardGuards w.fam.polls d r, p.1 = true := fun p hp =>
      g p (by simp [enrollGuards, found, hp])
    refine ⟨r, rfl, self, ?_, ?_, ?_, ?_⟩
    · simpa using inside (decide (w.fam.polls.now < (board w.fam.polls r).opens), .policy)
        (by simp [boardGuards])
    · simpa using inside ((board w.fam.polls r).entries.isEmpty, .policy) (by simp [boardGuards])
    · simpa using inside (decide ((board w.fam.polls r).seats.length < limit), .policy)
        (by simp [boardGuards])
    · simp [successor, branch, afterEnroll, found]

/-- The new seat belongs to no other enrolled account, and its commitment is new and nonzero. -/
theorem fresh_seat (a d v) {w w' : World State} {r : Request} (on : w.fam.polls.enabled = true)
    (h : (exec a d enrollKey v).run w = .ok ((), w')) (named : requested w.fam.polls v = some r) :
    (board w.fam.polls r).opens < (board w.fam.polls r).closes ∧ r.commitment ≠ 0 ∧
      ∀ s ∈ (board w.fam.polls r).seats,
        s.holder ≠ w.fam.polls.codec.holder d ∧ s.commitment ≠ r.commitment := by
  have branch : taken w enrollKey = true := by simp [taken, on]
  have g := ((ok_iff _ _ _ _ _ _).1 h).1
  rw [guards, if_pos branch] at g
  have inside : ∀ p ∈ boardGuards w.fam.polls d r, p.1 = true := fun p hp =>
    g p (by simp [enrollGuards, named, hp])
  refine ⟨?_, ?_, ?_⟩
  · simpa using inside
      (decide ((board w.fam.polls r).opens < (board w.fam.polls r).closes), .policy)
      (by simp [boardGuards])
  · simpa using inside (r.commitment != 0, .policy) (by simp [boardGuards])
  · simpa using inside ((board w.fam.polls r).seats.all (fun s =>
      s.holder != w.fam.polls.codec.holder d && s.commitment != r.commitment), .policy)
      (by simp [boardGuards])

/-- Nobody enrolls once the board's opening time has come: the list of voters is then final. -/
theorem closed_at_opening (a d v) {w w' : World State} {r : Request} {b : Board}
    (on : w.fam.polls.enabled = true) (named : requested w.fam.polls v = some r)
    (stored : w.fam.polls.boards r.session = .value b) (opened : b.opens ≤ w.fam.polls.now) :
    (exec a d enrollKey v).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨q, found, _, before, _⟩ := enrolls a d v on h
  rw [named] at found
  cases found
  have same : board w.fam.polls r = b := by simp [board, stored, Retail.Cell.read]
  rw [same] at before
  exact absurd before (UInt64.not_lt.2 opened)

/-- An account holds at most one seat of a board, whatever it submits later for that session. -/
theorem one_seat (a d v v') {w w' w'' : World State} {r r' : Request}
    (on : w.fam.polls.enabled = true) (h : (exec a d enrollKey v).run w = .ok ((), w'))
    (named : requested w.fam.polls v = some r) (again : requested w.fam.polls v' = some r')
    (same : r'.session = r.session) : (exec a d enrollKey v').run w' ≠ .ok ((), w'') := by
  intro h'
  obtain ⟨q, found, _, _, _, _, next⟩ := enrolls a d v on h
  rw [named] at found
  cases found
  have tables : w'.fam.polls = seated w.fam.polls d r := by rw [next]
  have held := (fresh_seat a d v' (by rw [tables]; exact on) h' (by rw [tables]; exact again)).2.2
    (seat w.fam.polls d r)
    (by simp [tables, board, same, seated, put, Retail.Cell.read, enrolled, mem_place])
  exact held.1 (by rw [tables]; rfl)

/-- Under the strict owner one marked instruction enrolls at most once, for whatever session: a
second enrollment before the executor marks another instruction is refused. -/
theorem mark_used_once (a a' d d' v v') {w w' w'' : World State} (on : w.fam.polls.enabled = true)
    (strict : w.fam.polls.strict = some true) (h : (exec a d enrollKey v).run w = .ok ((), w')) :
    (exec a' d' enrollKey v').run w' ≠ .ok ((), w'') := by
  intro h'
  obtain ⟨r, _, _, _, _, _, next⟩ := enrolls a d v on h
  have tables : w'.fam.polls = seated w.fam.polls d r := by rw [next]
  have branch : taken w' enrollKey = true := by simp [taken, tables, seated, on]
  have marked := ((authority a' d' enrollKey v' h').1 branch).2.2
  simp [tables, seated, strict] at marked

/-! ### Invariants -/

/-- Every stored board stays readable: an enrollment stores only what the native decoder accepts,
and no other key touches a board. -/
theorem boards_valid (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w'))
    (valid : ∀ s b, w.fam.polls.boards s = .value b → b.Valid) :
    ∀ s b, w'.fam.polls.boards s = .value b → b.Valid := by
  by_cases branch : taken w k = true
  · obtain ⟨key, on⟩ : k = enrollKey ∧ w.fam.polls.enabled = true := by simpa [taken] using branch
    subst key
    obtain ⟨r, named, _, _, empty, room, rfl⟩ := enrolls a d v on h
    obtain ⟨window, nonzero, free⟩ := fresh_seat a d v on h named
    intro s b stored
    by_cases hit : s = r.session
    · have here : b = enrolled w.fam.polls d r := by
        simpa [seated, put, hit, eq_comm] using stored
      subst here
      have before : (board w.fam.polls r).seats.Pairwise (fun x y => x.commitment < y.commitment) ∧
          (∀ x ∈ (board w.fam.polls r).seats, x.commitment ≠ 0) ∧
          (board w.fam.polls r).seats.Pairwise (fun x y => x.holder ≠ y.holder) ∧
          (board w.fam.polls r).counts = (0, 0, 0) := by
        cases row : w.fam.polls.boards r.session with
        | value old =>
          have ok := valid _ _ row
          have same : board w.fam.polls r = old := by simp [board, row, Retail.Cell.read]
          rw [same] at empty ⊢
          exact ⟨ok.ordered, ok.nonzero, ok.holders, by simpa [empty, tally] using ok.counted⟩
        | absent => simp [board, row, Retail.Cell.read]
        | malformed => simp [board, row, Retail.Cell.read]
      have size := (place_perm (seat w.fam.polls d r) (board w.fam.polls r).seats).length_eq
      refine ⟨window, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_, ?_⟩
      · intro none
        have gone : (place (seat w.fam.polls d r) (board w.fam.polls r).seats) = [] := none
        simp [gone] at size
      · change (place _ _).length ≤ limit
        rw [size]
        exact room
      · change (board w.fam.polls r).entries.length ≤ _
        simp [empty]
      · exact place_ordered _ _ before.1 (fun x hx => (free x hx).2)
      · intro x hx
        rcases (mem_place _ _ _).1 hx with rfl | hx
        · exact nonzero
        · exact before.2.1 x hx
      · refine ((place_perm _ _).pairwise_iff (fun {x y} different => Ne.symm different)).2 ?_
        exact List.pairwise_cons.2 ⟨fun x hx => Ne.symm (free x hx).1, before.2.2.1⟩
      · change (board w.fam.polls r).entries.Pairwise _
        simp [empty]
      · intro e he
        have gone : e ∈ (board w.fam.polls r).entries := he
        simp [empty] at gone
      · change (board w.fam.polls r).counts = _
        rw [before.2.2.2]
        change _ = (tally (board w.fam.polls r).entries 0, tally (board w.fam.polls r).entries 1,
          tally (board w.fam.polls r).entries 2)
        simp [empty, tally]
    · exact valid s b (by simpa [seated, put, hit] using stored)
  · have same := ((outside (by simpa using branch) a d v w').1 h).2
    rw [same]
    exact valid

/-- No account metadata instruction removes a seat or changes the times, ballots or counts of a
stored board. -/
theorem preserves_board (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w'))
    (s : Nat) (b : Board) (old : w.fam.polls.boards s = .value b) :
    ∃ b', w'.fam.polls.boards s = .value b' ∧ b'.opens = b.opens ∧ b'.closes = b.closes ∧
      b'.entries = b.entries ∧ b'.counts = b.counts ∧ ∀ x ∈ b.seats, x ∈ b'.seats := by
  by_cases branch : taken w k = true
  · obtain ⟨key, on⟩ : k = enrollKey ∧ w.fam.polls.enabled = true := by simpa [taken] using branch
    subst key
    obtain ⟨r, _, _, _, _, _, rfl⟩ := enrolls a d v on h
    by_cases hit : s = r.session
    · subst hit
      have same : board w.fam.polls r = b := by simp [board, old, Retail.Cell.read]
      refine ⟨enrolled w.fam.polls d r, by simp [seated, put], ?_, ?_, ?_, ?_, ?_⟩ <;>
        simp only [enrolled, same]
      intro x hx
      exact (mem_place _ _ _).2 (Or.inr hx)
    · exact ⟨b, by simpa [seated, put, hit] using old, rfl, rfl, rfl, rfl, fun _ hx => hx⟩
  · have same := ((outside (by simpa using branch) a d v w').1 h).2
    exact ⟨b, by rw [same]; exact old, rfl, rfl, rfl, rfl, fun _ hx => hx⟩

theorem preserves_record (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((), w'))
    (key : Nat) (r : Retail.Record) (old : w.fam.base.retail.records key = .value r) :
    w'.fam.base.retail.records key = .value r := by
  by_cases branch : taken w k = true
  · obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
    simpa [successor, branch] using old
  · exact Retail.preserves_record a d k v ((outside (by simpa using branch) a d v w').1 h).1 key r old

/-! ### Retail enrollment through the complete handler -/

theorem already_enrolled (a d v) {w w' : World State}
    (existsRow : (Retail.saved w.fam.base.retail d).read.isSome)
    (h : (exec a d Account.enrollment v).run w = .ok ((), w')) : w' = w := by
  obtain ⟨run, polls⟩ := (outside (retail_key w) a d v w').1 h
  have same := Retail.already_enrolled a d v existsRow run
  cases w with | mk l z s =>
    cases w' with | mk l' z' s' =>
      cases s with | mk b t =>
        cases s' with | mk b' t' =>
          simp only [inner, World.mk.injEq] at same
          obtain ⟨rfl, rfl, rfl⟩ := same
          cases polls
          rfl

theorem first_enrollment (a d v) {w w' : World State}
    (missing : Retail.saved w.fam.base.retail d = .absent)
    (h : (exec a d Account.enrollment v).run w = .ok ((), w')) :
    ∃ p, Retail.selected (inner w) = some p ∧
      let r := Retail.record (inner w) d p
      let hash := w.fam.base.retail.codec.accountDigest d
      w'.fam.base.retail.records hash = .value r ∧
      w'.fam.base.retail.frontier (r.startMs, hash) = .value 1 ∧
      r.minor * 10^26 = w.ledger.amount (w.fam.base.retail.amx.paymentAsset d p.asset) :=
  Retail.first_enrollment a d v missing ((outside (retail_key w) a d v w').1 h).1

theorem wrong_issuer_refused (w : World State) (a d : AccountId) (v : String)
    (denied : (Retail.issuerDomain w.fam.base.retail d).any
      (Retail.isIssuer w.fam.base.retail w.authz a) = false) :
    (exec a d Account.enrollment v).run w = .error .policy :=
  outside_error (retail_key w) a d v (Retail.wrong_issuer_refused (inner w) a d v denied)

theorem issuer_token_enrolls (w : World State) (a d : AccountId) (domain : Nat) (v : String)
    (separate : a ≠ d) (existsA : w.ledger.account a = true) (existsD : w.ledger.account d = true)
    (primary : Retail.issuerDomain w.fam.base.retail d = some domain)
    (token : w.authz.direct a = [⟨"CanRegisterAccount", [domain]⟩])
    (enabled : (w.fam.base.retail.codec.boolValue v == some true) = true)
    (active : w.fam.base.retail.retired (w.fam.base.retail.codec.accountDigest d) = false)
    (readable : (Retail.saved w.fam.base.retail d).decodable = true)
    (remaining : ∀ g ∈ Retail.enrollChecks (inner w) d, g.1 = true) :
    (exec a d Account.enrollment v).run w =
      .ok ((), {w with fam := {w.fam with base := Retail.afterEnroll (inner w) d}}) :=
  (outside (retail_key w) a d v _).2 ⟨Retail.issuer_token_enrolls (inner w) a d domain v separate
    existsA existsD primary token enabled active readable remaining, rfl⟩

/-! ### Every history of account metadata instructions -/

/-- Removal never takes the poll branch: with or without the addition, the poll key is then an
ordinary key. -/
def erase (a d : AccountId) (k : String) : Prog State Unit :=
  update (fun w => Account.ordinaryGuards (Retail.project (inner w)) a d k none)
    (fun w => {w.fam with base :=
      {w.fam.base with base := Account.after w.fam.base.base d k none}})

/-- The next instruction can run in a later block, with a new mark, schedule and selection. The
boards are the same. -/
def context (w : World State) (t : Tables) : World State :=
  {w with fam := {w.fam with polls := {t with boards := w.fam.polls.boards, codec := w.fam.polls.codec}}}

inductive Step : World State → World State → Prop
  | context (t : Tables) : Step w (context w t)
  | set (a d k v) (h : (exec a d k v).run w = .ok ((), w')) : Step w w'
  | remove (a d k) (h : (erase a d k).run w = .ok ((), w')) : Step w w'

/-- Boards stay readable, and retail enrollment records stay in place, in every history. -/
theorem reachable {w w' : World State} (h : Reach Step w w')
    (valid : ∀ s b, w.fam.polls.boards s = .value b → b.Valid) :
    (∀ s b, w'.fam.polls.boards s = .value b → b.Valid) ∧
      ∀ key r, w.fam.base.retail.records key = .value r →
        w'.fam.base.retail.records key = .value r := by
  induction h with
  | refl => exact ⟨valid, fun _ _ old => old⟩
  | next _ hs ih =>
    cases hs with
    | context t => exact ih
    | set a d k v ex =>
      exact ⟨boards_valid a d k v ex ih.1,
        fun key r old => preserves_record a d k v ex key r (ih.2 key r old)⟩
    | remove a d k ex =>
      obtain ⟨_, rfl⟩ := (update_ok _ _ _ _).1 ex
      exact ih

isi "iroha.set_key_value" / "Account" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/account.rs::impl Execute for SetKeyValue<Account>",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) const ENROLL: &str",
    "crates/iroha_core/src/governance/application_poll.rs::const PREFIX:",
    "crates/iroha_core/src/governance/application_poll.rs::const LIMIT: usize",
    "crates/iroha_core/src/governance/application_poll.rs::const MAX_STORED_POLL_BYTES:",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn selected(",
    "crates/iroha_core/src/governance/application_poll.rs::fn available(",
    "crates/iroha_core/src/governance/application_poll.rs::fn threshold(",
    "crates/iroha_core/src/governance/application_poll/history.rs::const DAY_MS:",
    "crates/iroha_core/src/governance/application_poll/history.rs::pub(super) fn valid_window(",
    "crates/iroha_core/src/governance/application_poll.rs::pub(crate) fn enroll(",
    "crates/iroha_core/src/governance/application_poll.rs::fn registration(",
    "crates/iroha_core/src/governance/application_poll.rs::fn digest(",
    "crates/iroha_core/src/governance/application_poll.rs::fn key(",
    "crates/iroha_core/src/governance/application_poll.rs::impl Poll {",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn required(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(crate) fn direct_enrollment(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::fn eligible_epoch(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::fn eligible_threshold_epoch(",
    "crates/iroha_data_model/src/sumeragi/epoch.rs::pub fn validator_algorithm(",
    "crates/iroha_data_model/src/sumeragi/epoch.rs::fn committee_algorithm(",
    "crates/iroha_core/src/governance/application_poll/mldsa.rs::pub(super) fn eligible_schedule(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub fn application_polls_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn mldsa_poll_owner(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn threshold_poll_owner(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const MLDSA_THRESHOLD_POLLS: Addition",
    "crates/iroha_core/src/tx.rs::pub(crate) fn anonymous_ballot_entrypoint_installed(",
    "crates/iroha_core/src/runtime.rs::pub(crate) fn parliament_anonymous_installed(",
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
  invariant := [boards_valid, preserves_board, preserves_record, already_enrolled]
  property := [enrolls, fresh_seat, one_seat, mark_used_once, strict_schedule, registration_window, closed_at_opening,
    outside, first_enrollment, wrong_issuer_refused, issuer_token_enrolls]

end Iroha.Isi.Registry.Metadata.Poll
