import Iroha.Isi.Account.AliasDirectory

/-! Recovery tables and the strict SNS lookup shared by proposal, voting and finalization.
Account IDs intern canonical controllers; constructing an account from its proposed controller
therefore supplies the proposed canonical ID. List order in provenance is oldest first. -/
namespace Iroha.Isi.Account.Recovery
open Iroha.Isi.Account.Alias (Directory Target Record Check need check readResult put)

structure Name where
  label : String
  domain : Option String
  space : DataSpaceId
  deriving DecidableEq, Inhabited

structure History where
  label : Name
  current : AccountId
  previous : List AccountId
  /-- True exactly for AccountIdRekey. Other transition kinds end continuity. -/
  transitions : List Bool

structure Guardian where
  account : AccountId
  weight : UInt16
  deriving DecidableEq

structure Policy where
  guardians : List Guardian
  quorum : UInt16
  delay : {n : UInt64 // n ≠ 0}

def Policy.guardian (p : Policy) (who : AccountId) : Bool :=
  p.guardians.any (·.account == who)

/-- Release arithmetic of the Rust u32 accumulator. On sums below 2^32 this is exact. -/
def Policy.weight (p : Policy) (votes : AccountId → Bool) : Nat :=
  ((p.guardians.filter (fun g => votes g.account)).map (·.weight.toNat)).sum % 2^32

def Policy.reached (p : Policy) (votes : AccountId → Bool) : Bool :=
  p.quorum.toNat ≤ p.weight votes

/-- The constructor checks weight and duplicate identity at each entry, then the total. -/
def validate (p : Policy) : Check Unit := do
  check (!p.guardians.isEmpty)
  check (p.quorum != 0)
  let mut seen := []
  let mut total : UInt32 := 0
  for g in p.guardians do
    check (g.weight != 0)
    check (!seen.contains g.account)
    seen := g.account :: seen
    total := total + g.weight.toUInt32
  check (p.quorum.toNat ≤ total.toNat)

inductive Status where
  | pending | cancelled | finalized
  deriving DecidableEq

structure Request where
  name : Name
  generation : Nat
  original : AccountId
  candidate : AccountId
  approvals : AccountId → Bool
  cancellations : AccountId → Bool
  invalidated : List Nat
  proposer : AccountId
  executeAfter : Nat
  status : Status

structure State where
  directory : Directory
  genesis : Bool
  labels : AccountId → Option Name
  aliases : Name → Option AccountId
  history : Name → Option History
  policies : Name → Option Policy
  requests : Name → Option Request

/-- Resolve from the numeric data space ID. This read does not require a forward-catalog entry. -/
def lease (s : State) (n : Name) : Check Record := do
  let space ← need (← s.directory.reverse n.space)
  let target : Target := ⟨space,n.space,.account n.label n.domain⟩
  let sel ← s.directory.selector target
  need (← s.directory.record sel)

def active (w : World State) (n : Name) : Check AccountId := do
  let r ← lease w.fam n
  check (r.effective w.fam.directory.now == .active)
  let who ← need (w.fam.aliases n)
  let record ← need (w.fam.history n)
  check (who == record.current && who == r.owner)
  check (w.ledger.account who)
  return r.owner

def stable (w : World State) (account : AccountId) : Check Name := do
  check (w.ledger.account account) .notFound
  let n ← need (w.fam.labels account)
  check ((← active w n) == account)
  return n

/-- The last non-rekey edge cuts off older predecessors, which have no authorizing effect. -/
def predecessors (h : History) : List AccountId :=
  h.previous.drop (h.previous.length - (h.transitions.reverse.takeWhile id).length)

def lineage (w : World State) (r : Request) (current : AccountId) : Check Unit := do
  let a ← active w r.name
  let h ← need (w.fam.history r.name)
  check (h.label == r.name && h.current == a)
  check (1 + h.previous.length ≤ 4096)
  check (h.transitions.length == h.previous.length)
  let past := predecessors h
  let mut seen := []
  for pred in past do
    check (pred != a && !seen.contains pred && !w.ledger.account pred)
    seen := pred :: seen
  check (r.original == a || past.contains r.original)
  check (a == current)

/-- The initial executor's authority check precedes the set/clear policy handler. -/
def manages (w : World State) (who account : AccountId) : Bool :=
  w.fam.genesis || who == account ||
    (w.ledger.account who && w.authz.holds who ⟨"CanReplaceAccountController",[account.id]⟩)

def pending (r : Option Request) := r.any (·.status == .pending)

def nextGen (r : Option Request) := ((r.map Request.generation).getD 0)+1

def newRequest (s : State) (n : Name) (gen : Nat) (current candidate who : AccountId)
    (p : Policy) : Request :=
  ⟨n,gen,current,candidate,fun _ => false,fun _ => false,[],who,
    min (2^64-1) (s.directory.now + p.delay.val.toNat),.pending⟩

theorem exists_unit_ok (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by
  constructor
  · rintro ⟨⟨⟩, h⟩; exact h
  · exact fun h => ⟨(), h⟩

def setPolicy (s : State) (n : Name) (p : Option Policy) : State :=
  {s with policies := put s.policies n p}

def setRequest (s : State) (n : Name) (r : Request) : State :=
  {s with requests := put s.requests n (some r)}

def voted (r : Request) (who : AccountId) : Request :=
  {r with approvals := put r.approvals who true}

def cancelled (r : Request) (p : Policy) (who current : AccountId) : Request :=
  if who = current then {r with status := .cancelled} else
    let votes := put r.cancellations who true
    {r with approvals := put r.approvals who false, cancellations := votes,
            status := if p.reached votes then .cancelled else r.status}

theorem active_lease {w : World State} {n who} (h : active w n = .ok who) :
    ∃ row, lease w.fam n = .ok row ∧ row.effective w.fam.directory.now = .active ∧
      row.owner = who ∧ w.fam.aliases n = some who ∧ w.ledger.account who = true := by
  unfold active at h
  cases hl : lease w.fam n with
  | error e => simp [hl,Bind.bind,Except.bind] at h
  | ok row =>
    cases ha : w.fam.aliases n <;> cases hh : w.fam.history n <;>
      simp [hl,ha,hh,need,check,Bind.bind,Except.bind] at h <;>
      (repeat' split at h) <;> simp_all [Pure.pure,Except.pure]

theorem active_unique {w : World State} {n a b} (ha : active w n = .ok a)
    (hb : active w n = .ok b) : a = b := by rw [ha] at hb; exact Except.ok.inj hb

theorem expired_inactive (r : Record) (now : Nat) (h : r.expiry ≤ now) :
    r.effective now ≠ .active := by
  cases hs : r.status <;> simp [Record.effective,hs,h] <;> (repeat' split) <;> simp_all [Id.run, Pure.pure]

end Iroha.Isi.Account.Recovery
