import Iroha.Isi.Amx.Balances
import Iroha.Isi.Registry.MetadataAccount
import Iroha.Isi.Registry.MetadataFeePolicy
import Iroha.Isi.Registry.MetadataReceiptTree

/-! The native enrollment branches of SetKeyValue<Account>. Protected tables below are disjoint
key ranges of smart_contract_state. Account-specific keys include the digest of the displayed ID,
including in the frontier pair (billing month, digest). Existing decodable enrollment is accepted
without consulting the policy, the balance or the receipt head. -/
namespace Iroha.Isi.Registry.Metadata.Retail

def Cell.read : Cell α → Option α | .value x => some x | _ => none
def Cell.decodable : Cell α → Bool | .malformed => false | _ => true

structure Record where
  account : AccountId
  startMs : Nat
  endMs : Nat
  activeFrom : UInt64
  lastAccrual : UInt64
  balanceTime : Nat
  activeTime : UInt64
  minor : Nat
  payments : UInt64
  enrolledAt : UInt64
  closedAt : Option UInt64
  /-- Canonical remainder of the optional maintenance receipt, never inspected here. -/
  lastMaintenance : Option Nat

structure Alias where
  domain : Option String
  space : DataSpaceId

structure Codec where
  classifiers : Classifiers
  tree : TreeCodec
  /-- Canonical UTS-46 domain encoding of the alias domain and catalog data space alias. -/
  domain : String → String → Option Nat
  /-- Typed decode of the domain argument of CanRegisterAccount. -/
  permissionDomain : Perm → Option Nat
  boolValue : String → Option Bool
  accountDigest : AccountId → Nat
  encodeOne : Bool
  encodeRecord : Record → Bool
  encodeHead : Head → Bool

structure Tables where
  time : UInt64
  captureHeight : UInt64
  codec : Codec
  labels : AccountId → Option Alias
  catalog : DataSpaceId → Option String
  /-- Row at the registry parameter key, retaining the embedded parameter ID. -/
  pricing : Option (String × Cell Registry)
  retired : Nat → Bool
  records : Nat → Cell Record
  closedThrough : Cell UInt64
  frontier : Nat × Nat → Cell UInt64
  walletOf : Nat → Cell AccountId
  heads : Nat → Cell Head
  headTree : Tree
  amx : Amx.Balances

namespace ApplicationPoll

def enrollment := "app_poll_register_v1"

structure Registration where
  session : Nat
  opens : UInt64
  closes : UInt64
  commitment : Nat

structure Board where
  opens : UInt64
  closes : UInt64
  seats : List (Nat × Nat)
  hasEntries : Bool

/-- The selector and ballot service queries project errors to false. Once selected,
an error identifying the poll owner is a refusal. The registration decoder includes
the JSON string check, 416 lowercase hex digits and the network-bound session derivation.
Digests and fixed-width commitments are opaque identifiers, with zero preserved. A stored
value denotes a board accepted by Poll::decode. Malformed boards are never reinitialized. -/
structure Polls where
  selected : Bool
  installed : Bool
  mldsaOwner : Option Bool
  /-- Transaction-local authorization for this exact, sole signed self-write. -/
  directEnrollment : Bool
  /-- The ready epoch on this network has ML-DSA validators and, under NPoS, a PQ beacon. -/
  eligibleSchedule : Bool
  decode : String → Option Registration
  signer : AccountId → Nat
  encode : Board → Bool
  boards : Nat → Cell Board

def inactive : Polls :=
  ⟨false, false, none, false, false, fun _ => none, fun _ => 0, fun _ => false, fun _ => .absent⟩

def authorized (s : Polls) : Bool :=
  s.mldsaOwner.any fun required => !required || (s.directEnrollment && s.eligibleSchedule)

/-- Enrollment only changes the seats of an empty ballot board. Its counts are therefore
all zero. An existing board supplies its own window even when registering another seat. -/
def prepare (s : Polls) (now : UInt64) (d : AccountId) (v : String) : Option (Nat × Board) := do
  let r ← s.decode v
  let b ← match s.boards r.session with
    | .absent => some (Board.mk r.opens r.closes [] false)
    | .malformed => none
    | .value b => some b
  guard (now < b.opens ∧ b.opens < b.closes ∧ b.hasEntries = false)
  guard (b.seats.length < 100 ∧ r.commitment ≠ 0)
  guard (!b.seats.any (fun x => x.1 == s.signer d || x.2 == r.commitment))
  let seats := ((s.signer d, r.commitment) :: b.seats).mergeSort (fun x y => x.2 ≤ y.2)
  let next := {b with seats := seats}
  guard (s.encode next)
  return (r.session, next)

def install (s : Polls) (now : UInt64) (d : AccountId) (v : String) : Polls :=
  match prepare s now d v with
  | none => s
  | some (id, b) => {s with
      directEnrollment := if s.mldsaOwner = some true then false else s.directEnrollment
      boards := put s.boards id (.value b)}

end ApplicationPoll

structure State where
  base : Account.State
  retail : Tables
  polls : ApplicationPoll.Polls

def project (w : World State) : World Account.State := ⟨w.ledger,w.authz,w.fam.base⟩

def isIssuer (s : Tables) (authz : Authz) (a : AccountId) (domain : Nat) : Bool :=
  let matchesDomain := fun (p : Perm) => p.name == "CanRegisterAccount" &&
    (match p.scope with | [d] => d == domain | _ => s.codec.permissionDomain p == some domain)
  (authz.direct a).any matchesDomain || (authz.roles a).any (fun r => ((authz.rolePerms r).getD []).any matchesDomain)

def issuerDomain (s : Tables) (d : AccountId) : Option Nat := do
  let label ← s.labels d
  let name ← label.domain
  let space ← s.catalog label.space
  s.codec.domain name space

/-- The native enrollment path returns an invariant violation for a denied issuer and
for a rejected issuer lookup. Only the subsequent direct account lookup returns Find. -/
def issuerGuards (w : World State) (a d : AccountId) : Guards :=
  let s := w.fam.retail
  let dom := issuerDomain s d
  [(a != d, .policy), (w.ledger.account d, .policy),
   ((s.labels d).bind Alias.domain |>.isSome, .policy), (dom.isSome, .policy),
   (w.ledger.account a, .policy), (dom.any (isIssuer s w.authz a), .policy),
   (w.ledger.account d, .notFound)]

def saved (s : Tables) (d : AccountId) : Cell Record := s.records (s.codec.accountDigest d)

def initGuards (w : World State) (a d : AccountId) (v : String) : Guards :=
  let s := w.fam.retail
  [(s.codec.boolValue v == some true, .policy),
   (!s.retired (s.codec.accountDigest d), .policy)] ++ issuerGuards w a d ++
   [((saved s d).decodable, .malformed)]

def selected (w : World State) : Option Policy := do
  let p ← w.fam.retail.pricing
  let r ← p.2.read
  r.effective w.fam.base.ctx.height w.fam.retail.time.toNat

def record (w : World State) (d : AccountId) (p : Policy) : Record :=
  let time := w.fam.retail.time
  let bounds := (monthBounds time.toNat).getD (0,0)
  let q := w.ledger.amount (w.fam.retail.amx.paymentAsset d p.asset)
  ⟨d,bounds.1,bounds.2,time,time,0,0,q/10^26,0,time,none,none⟩

def wallet (s : Tables) (d : AccountId) : AccountId :=
  ((s.walletOf (s.codec.accountDigest d)).read).getD d

def head (s : Tables) (d : AccountId) : Head := ⟨wallet s d,d,0,none,s.captureHeight⟩

def walletKey (s : Tables) (d : AccountId) : Nat := s.codec.accountDigest (wallet s d)

def headChecks (s : Tables) (d : AccountId) : Guards :=
  let current := s.heads (walletKey s d)
  [((s.walletOf (s.codec.accountDigest d)).decodable, .malformed), (current.decodable, .malformed)] ++
    (if current.present then [] else
      [(s.codec.encodeHead (head s d), .malformed),
       ((updateTree s.codec.tree s.headTree (head s d)).isSome, .policy)])

def enrollChecks (w : World State) (d : AccountId) : Guards :=
  let s := w.fam.retail
  if (saved s d).read.isSome then [] else
  let parameter := s.pricing
  let decoded := parameter.bind (fun x => x.2.read)
  [(parameter.isSome, .policy),
   (parameter.any (fun x => x.1 == "iroha:validation_fee_policy_registry_v1"), .malformed),
   (decoded.isSome, .malformed), (decoded.any (Registry.valid s.codec.classifiers), .policy),
   ((selected w).isSome, .policy)] ++
  (match selected w with
  | none => []
  | some p =>
    let q := w.ledger.amount (w.fam.retail.amx.paymentAsset d p.asset)
    let r := record w d p
    [(d != p.treasury, .policy), (!s.amx.retained d, .policy),
     (decide (q % 10^26 = 0 ∧ q/10^26 ≤ u64Max), .arithmetic),
     ((monthBounds s.time.toNat).isSome, .arithmetic),
     (s.closedThrough.decodable, .malformed), (s.closedThrough.read.all (fun closed => closed.toNat < r.startMs), .policy),
     (!(s.frontier (r.startMs,s.codec.accountDigest d)).present, .alreadyExists),
     (s.codec.encodeOne, .malformed), (s.codec.encodeRecord r, .malformed)] ++ headChecks s d)

def afterNew (w : World State) (d : AccountId) (p : Policy) : Tables :=
  let s := w.fam.retail
  let r := record w d p
  let hash := s.codec.accountDigest d
  let newTables := {s with records := put s.records hash (.value r),
                           frontier := put s.frontier (r.startMs,hash) (.value 1)}
  if (s.heads (walletKey s d)).present then newTables else
    {newTables with heads := put s.heads (walletKey s d) (.value (head s d)),
                    headTree := (updateTree s.codec.tree s.headTree (head s d)).getD s.headTree}

def afterEnroll (w : World State) (d : AccountId) : State :=
  if (saved w.fam.retail d).read.isSome then w.fam else
  match selected w with
  | none => w.fam
  | some p => {w.fam with retail := afterNew w d p}

def guards (w : World State) (a d : AccountId) (k v : String) : Guards :=
  if k = Account.enrollment then
    Account.admission (project w) a d k true ++ initGuards w a d v ++ enrollChecks w d
  else if k = ApplicationPoll.enrollment ∧ w.fam.polls.selected then
    Account.admission (project w) a d k true ++
      [(a == d, .policy), (w.fam.polls.installed, .policy),
       (ApplicationPoll.authorized w.fam.polls, .policy),
       ((ApplicationPoll.prepare w.fam.polls w.fam.retail.time d v).isSome, .policy)]
  else Account.ordinaryGuards (project w) a d k (some v)

def successor (w : World State) (d : AccountId) (k v : String) : State :=
  if k = Account.enrollment then afterEnroll w d
  else if k = ApplicationPoll.enrollment ∧ w.fam.polls.selected then
    {w.fam with polls := ApplicationPoll.install w.fam.polls w.fam.retail.time d v}
  else {w.fam with base := Account.after w.fam.base d k (some v)}

def exec (a d : AccountId) (k v : String) : Prog State Unit :=
  update (fun w => guards w a d k v) (fun w => successor w d k v)

theorem ok_iff (a d k v) (w w' : World State) :
    (exec a d k v).run w = .ok ((), w') ↔ (∀ g ∈ guards w a d k v, g.1 = true) ∧
      w' = {w with fam := successor w d k v} := update_ok _ _ _ _

theorem within (a d k v) : (exec a d k v).Within Effects.tables := update_within _ _

/-- Retail enrollment needs the issuer capability of the wallet's primary alias domain.
Every other key passes ordinary admission. Active application polls also require self-enrollment. -/
theorem authority (a d k v) {w w' : World State} (h : (exec a d k v).run w = .ok ((),w')) :
    (k ≠ Account.enrollment → w.fam.base.ctx.genesis = true ∨ a = d ∨
      w.ledger.account a = true ∧ w.authz.holds a ⟨"CanModifyAccountMetadata", [d.id]⟩ = true) ∧
    (k = Account.enrollment → a ≠ d ∧ ∃ domain, issuerDomain w.fam.retail d = some domain ∧
      isIssuer w.fam.retail w.authz a domain = true) := by
  have g := ((ok_iff _ _ _ _ _ _).1 h).1
  constructor
  · intro he
    apply Account.admission_authority (project w) a d k true (by simpa using he)
    intro p hp
    apply g
    rw [guards, if_neg he]
    split
    · exact List.mem_append_left _ hp
    · simp only [Account.ordinaryGuards, List.mem_append]; grind
  · rintro rfl
    have hi : ∀ p ∈ issuerGuards w a d, p.1 = true := fun p hp => g p (by simp [guards, initGuards, hp])
    have hs := hi (a != d, .policy) (by simp [issuerGuards])
    have hp := hi ((issuerDomain w.fam.retail d).any (isIssuer w.fam.retail w.authz a), .policy)
      (by simp [issuerGuards])
    refine ⟨by simpa using hs, ?_⟩
    cases hh : issuerDomain w.fam.retail d with
    | none => simp [hh] at hp
    | some domain => exact ⟨domain, rfl, by simpa [hh] using hp⟩

theorem already_enrolled (a d v) {w w' : World State} (existsRow : (saved w.fam.retail d).read.isSome)
    (h : (exec a d Account.enrollment v).run w = .ok ((),w')) : w' = w := by
  obtain ⟨_, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  simp [successor, afterEnroll, existsRow]

/-- New enrollment records only pre-existing global units, skipping closed months and installing
one unsettled-month frontier marker for this account. -/
theorem first_enrollment (a d v) {w w' : World State} (missing : saved w.fam.retail d = .absent)
    (h : (exec a d Account.enrollment v).run w = .ok ((),w')) :
    ∃ p, selected w = some p ∧
      let r := record w d p
      let hash := w.fam.retail.codec.accountDigest d
      w'.fam.retail.records hash = .value r ∧ w'.fam.retail.frontier (r.startMs,hash) = .value 1 ∧
      r.minor * 10^26 = w.ledger.amount (w.fam.retail.amx.paymentAsset d p.asset) := by
  obtain ⟨g, rfl⟩ := (ok_iff _ _ _ _ _ _).1 h
  have selectedOK := g ((selected w).isSome,.policy) (by simp [guards, enrollChecks, missing, Cell.read])
  cases hs : selected w with
  | none => simp [hs] at selectedOK
  | some p =>
    refine ⟨p,rfl,?_⟩
    let q := w.ledger.amount (w.fam.retail.amx.paymentAsset d p.asset)
    have amt := g (decide (q % 10^26 = 0 ∧ q/10^26 ≤ u64Max), .arithmetic)
      (by simp [guards, enrollChecks, missing, Cell.read, hs, q])
    have hd : q % 10^26 = 0 := (of_decide_eq_true amt).1
    have eq := Nat.mod_add_div q (10^26)
    rw [hd, Nat.zero_add, Nat.mul_comm] at eq
    have changeState : successor w d Account.enrollment v =
        {w.fam with retail := afterNew w d p} := by
      simp [successor, afterEnroll, missing, Cell.read, hs]
    rw [changeState]
    change (afterNew w d p).records _ = _ ∧ (afterNew w d p).frontier _ = _ ∧ _
    refine ⟨?_, ?_, eq⟩ <;>
      by_cases held : (w.fam.retail.heads (walletKey w.fam.retail d)).present = true <;>
      simp only [afterNew, held, Bool.false_eq_true, put, ↓reduceIte]

end Iroha.Isi.Registry.Metadata.Retail
