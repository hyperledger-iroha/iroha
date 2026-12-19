import Iroha.Core.Catalog

/-! SNS storage keys, lease lifecycle and two-way data space lookup used by alias instructions.
The read-only helpers use `Except` to retain the first refusal. `readResult` lifts a completed
read into the instruction program. SNS rows are enumerated in storage order. Canonical
decoding, Unicode canonicalization and name hashing are parameters of the model. -/
namespace Iroha.Isi.Account.Alias

abbrev Check := Except Err

def check (p : Bool) (e : Err := .policy) : Check Unit :=
  if p then .ok () else .error e

def need (x : Option α) (e : Err := .notFound) : Check α :=
  match x with | none => .error e | some v => .ok v

def readResult (x : Check α) : Prog σ α :=
  match x with | .ok v => pure v | .error e => fail e

theorem readResult_ok (x : Check α) (v : α) (w w' : World σ) :
    (readResult x).run w = .ok (v, w') ↔ x = .ok v ∧ w' = w := by
  cases x <;> simp [readResult, eq_comm]

theorem readResult_within (x : Check α) (c : Effects) :
    (readResult (σ := σ) x).Within c := by
  cases x <;> unfold readResult <;> effects

def put [DecidableEq κ] (m : κ → α) (key : κ) (val : α) : κ → α :=
  fun k => if k = key then val else m k

structure Selector where
  version : Nat := 1
  suffix : Nat
  label : String
  deriving DecidableEq, Inhabited

inductive TargetKind
  | dataspace | domain (stem : String) | account (name : String) (domain : Option String)
  deriving DecidableEq, Inhabited

structure Target where
  space : String
  id : DataSpaceId
  kind : TargetKind
  deriving DecidableEq, Inhabited

def ds := 0x1003
def dom := 0x1002
def acct := 0x1001

def Target.selector (t : Target) : Selector :=
  match t.kind with
  | .dataspace => ⟨1, ds, t.space⟩
  | .domain d => ⟨1, dom, d ++ "." ++ t.space⟩
  | .account a d => ⟨1, acct, a ++ "@" ++ (d.map (· ++ ".")).getD "" ++ t.space⟩

inductive Status
  | active | grace | redemption | frozen (untilMs : Nat) | tombstone (reason : String)
  deriving DecidableEq, Inhabited

structure Auction where
  opened : Nat
  closes : Nat
  asset : String
  floor : Nat
  commitment : Option Nat
  settlement : Option Nat
  deriving DecidableEq, Inhabited

set_option maxSynthPendingDepth 64 in
structure Record where
  selector : Selector
  nameHash : Nat
  owner : AccountId
  generation : Nat
  controllers : List Nat
  status : Status
  tier : Nat
  registered : Nat
  expiry : Nat
  grace : Nat
  redemption : Nat
  /-- Numeric metadata, malformed JSON, or absent. -/
  spaceMeta : Option (Option DataSpaceId)
  /-- Remaining metadata key/value encodings. -/
  otherMetadata : List (String × Nat)
  /-- Dutch auction opening, closing, floor asset/price, commitment and settlement hash. -/
  auction : Option Auction
  deriving DecidableEq, Inhabited

def Record.effective (r : Record) (now : Nat) : Status :=
  match r.status with
  | .tombstone reason => .tombstone reason
  | st => Id.run do
    if let .frozen untilMs := st then
      if now < untilMs then return st
    if now ≥ r.redemption then return .tombstone "expired"
    if now ≥ r.grace then return .redemption
    if now ≥ r.expiry then return .grace
    return .active

abbrev Key := Nat × Nat

structure Directory where
  now : Nat
  catalog : List (String × DataSpaceId)
  /-- Each key represents an SNS record path, including rows that fail Norito decoding. -/
  rows : List (Key × Option Record)
  hash : Selector → Nat
  fromHash : Nat → DataSpaceId
  canonicalLabel : String → Option String
  canonicalAccount : Target → Bool

def Directory.selector (d : Directory) (t : Target) : Check Selector := do
  let s := t.selector
  match t.kind with
  | .account .. => check (d.canonicalAccount t) .malformed; return s
  | _ => let text ← need (d.canonicalLabel s.label) .malformed; return {s with label := text}

def Directory.key (d : Directory) (s : Selector) : Key := (s.suffix, d.hash s)

def Directory.record (d : Directory) (s : Selector) : Check (Option Record) := do
  let some (_, bytes) := d.rows.find? (·.1 == d.key s) | return none
  let r ← need bytes .malformed
  check (r.selector == s && r.nameHash == d.hash s) .malformed
  return some r

def Directory.byName (d : Directory) (s : String) : Option DataSpaceId :=
  (d.catalog.find? (·.1 == s)).map Prod.snd

def Directory.byId (d : Directory) (id : DataSpaceId) : Option String :=
  (d.catalog.find? (·.2 == id)).map Prod.fst

def Directory.derived (d : Directory) (name : String) : Check DataSpaceId := do
  let text ← need (d.canonicalLabel name) .malformed
  return if text = "universal" then ⟨0⟩ else d.fromHash (d.hash ⟨1, ds, text⟩)

def Directory.recordId (d : Directory) (r : Record) : Check DataSpaceId :=
  match r.spaceMeta with
  | some n => need n .malformed
  | none => d.derived r.selector.label

/-- Scan *all* rows in the data space namespace, including malformed unrelated records. -/
def Directory.reverse (d : Directory) (id : DataSpaceId) : Check (Option String) := do
  let mut result := d.byId id
  if let some name := result then check (name.utf8ByteSize ≤ 255)
  for (key, row) in d.rows do
    if key.1 == ds then
      let r ← need row .malformed
      check (r.selector.label.utf8ByteSize ≤ 255) .malformed
      check (r.selector.suffix == ds && r.nameHash == d.hash r.selector &&
        d.key r.selector == key) .malformed
      if r.effective d.now == .active then
        let dynamic ← d.recordId r
        if let some s := d.byName r.selector.label then
          check (s == dynamic || (s != id && dynamic != id))
        if dynamic == id then
          check (result.all (· == r.selector.label))
          result := some r.selector.label
  return result

def Directory.forward (d : Directory) (name : String) : Check (Option DataSpaceId) := do
  let text ← need (d.canonicalLabel name.trimAscii.toString) .malformed
  let stat := d.byName text
  let row ← d.record ⟨1, ds, text⟩
  let mut dynId := none
  if let some r := row then
    if r.effective d.now == .active then dynId := some (← d.recordId r)
  if let some s := stat then check (dynId.all (· == s))
  let some id := stat.orElse (fun _ => dynId) | return none
  let rev ← d.reverse id
  let some rev := rev | return none
  check (rev == text)
  return some id

def Directory.validate (d : Directory) (t : Target) : Check Bool := do
  match ← d.forward t.space with
  | some id => check (id == t.id); return true
  | none =>
    check (t.kind == .dataspace) .notFound
    check ((← d.derived t.space) == t.id)
    check ((← d.reverse t.id).isNone)
    return false

def Directory.active (d : Directory) (t : Target) : Check Record := do
  let _ ← d.validate t
  let sel ← d.selector t
  let row ← need (← d.record sel)
  check (row.effective d.now == .active)
  return row

/-- Encode a string in a single natural for the Core permission scope. The leading one
distinguishes empty and zero-prefixed UTF-8 byte sequences. -/
def atom (s : String) : Nat := s.toUTF8.data.foldl (fun n b => 256*n + b.toNat) 1

def Target.scope (t : Target) : List Nat :=
  match t.kind with
  | .domain d | .account _ (some d) => [1, atom d, atom t.space]
  | _ => [0, t.id.id]

def Target.exactScope (t : Target) : List Nat :=
  [2, atom t.selector.label, t.id.id]

def Target.management (t : Target) (auth : Authz) (a : AccountId) : Bool :=
  let exact := match t.kind with
    | .account .. => auth.holds a ⟨"CanManageAccountAlias", t.exactScope⟩
    | _ => false
  exact || auth.holds a ⟨"CanManageAccountAlias", t.scope⟩

end Iroha.Isi.Account.Alias
