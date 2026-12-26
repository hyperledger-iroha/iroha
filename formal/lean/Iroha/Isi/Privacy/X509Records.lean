import Iroha.Isi.Privacy.Governance

/-! Immutable trust-anchor and certificate-policy records and the current, replaceable CRL.
A commitment key is stored separately from its value so restoration checks can detect mismatches.
A B-tree range is represented by its finite list of distinct keys. Selecting a lineage sorts
revisions by the key epoch, independently of the record contents. -/
namespace Iroha.Isi.Privacy.X509

inductive Kind | anchor | policy | crl deriving DecidableEq, Inhabited
inductive Op | register | rotate | revoke deriving DecidableEq, Inhabited

structure Header where
  anchorId : Nat
  epoch : Nat
  previous : Option Nat
  active : Bool
  digest : Nat
  deriving DecidableEq, Inhabited

structure Anchor where
  store : Nat
  root : Nat
  rootEpoch : Nat
  deriving DecidableEq, Inhabited

structure CertPolicy where
  id : Nat
  policyDigest : Nat
  usage : Fin 16
  extended : List (Fin 3)
  disclosed : List UInt8
  deriving DecidableEq, Inhabited

structure Crl where
  policyId : Nat
  number : Nat
  der : Nat
  issuerSpki : Nat
  thisUpdate : Nat
  nextUpdate : Nat
  deriving DecidableEq, Inhabited

inductive Content
  | anchor (a : Anchor)
  | policy (p : CertPolicy)
  | crl (c : Crl)
  deriving DecidableEq, Inhabited

structure Record extends Header where
  content : Content
  deriving DecidableEq, Inhabited

def Record.kind (r : Record) : Kind :=
  match r.content with | .anchor _ => .anchor | .policy _ => .policy | .crl _ => .crl

def Record.policyId (r : Record) : Nat :=
  match r.content with | .anchor _ => 0 | .policy p => p.id | .crl c => c.policyId

structure Key where
  kind : Kind
  anchorId : Nat
  policyId : Nat
  /-- Only immutable histories carry an epoch in their key. CRLs occupy their current slot. -/
  epoch : Option Nat
  deriving DecidableEq, Inhabited

def Record.key (r : Record) : Key :=
  ⟨r.kind, r.anchorId, r.policyId, if r.kind == .crl then none else some r.epoch⟩

structure Crypto where
  /-- SHA-256 of the record fields (self-digest removed). -/
  recordHash : Header → Content → Nat
  publicationHash : Nat → Nat → Nat → Option Nat
  frame : Op → Record → Option Nat → Option Nat

def Record.valid (r : Record) (c : Crypto) : Bool :=
  r.anchorId != 0 &&
  (match r.content with
   | .anchor a => a.store != 0 && a.root != 0 && a.rootEpoch != 0 &&
     (if r.active then a.rootEpoch == r.epoch else decide (a.rootEpoch < r.epoch))
   | .policy p => p.id != 0 && p.policyDigest != 0 && p.usage.val.testBit 0 &&
     !p.extended.isEmpty && decide (p.extended.length ≤ 3) && decide (p.extended.Pairwise (· < ·)) &&
     decide (p.disclosed.length ≤ 4) && p.disclosed.all (· < 4) && decide (p.disclosed.Pairwise (· < ·))
   | .crl x => x.policyId != 0 && x.der != 0 && x.issuerSpki != 0 && decide (x.thisUpdate < x.nextUpdate)) &&
  r.epoch != 0 && decide (r.epoch ≤ u64Max) &&
  (if r.epoch == 1 then r.previous.isNone else r.previous.any (· != 0)) &&
  r.digest != 0 && c.recordHash {r.toHeader with digest := 0} r.content == r.digest

def Record.initial (r : Record) (c : Crypto) : Bool :=
  r.valid c && r.epoch == 1 && r.previous.isNone && r.active

def transition (c : Crypto) (old new : Record) (active : Bool) : Bool :=
  old.valid c && new.valid c && new.anchorId == old.anchorId && new.policyId == old.policyId &&
  (match old.content, new.content with
   | .crl x, .crl y => y.issuerSpki == x.issuerSpki
   | .anchor _, .anchor _ | .policy _, .policy _ => true
   | _, _ => false) &&
  old.active && decide (old.epoch < u64Max) && new.epoch == old.epoch+1 &&
  new.previous == some old.digest && new.active == active &&
  match old.content, new.content with
  | .anchor x, .anchor y => if active then x.store != y.store && x.root != y.root else x == y
  | .policy x, .policy y => if active then x != y else x == y
  | .crl x, .crl y => if active then decide (x.thisUpdate < y.thisUpdate && x.number < y.number) &&
                         x.der != y.der else x == y
  | _, _ => false

def Crl.fresh (x : Crl) (timestampMs : Nat) : Bool :=
  let now := timestampMs / 1000
  decide (x.thisUpdate ≤ now ∧ now < x.nextUpdate ∧ now ≤ x.thisUpdate + 300 ∧ now ≤ 253402300799)

structure Cell where
  key : Key
  /-- None identifies foreign provenance under a key in the X.509 range. -/
  record : Option Record
  height : Nat

def Cell.valid (row : Cell) (c : Crypto) : Bool :=
  row.height != 0 && row.record.any (fun r => r.valid c && r.key == row.key)

def lineage (rows : List Cell) (k : Kind) (a p : Nat) : List Cell :=
  (rows.filter (fun v => v.key.kind == k && v.key.anchorId == a && v.key.policyId == p)).mergeSort
    (fun x y => decide (x.key.epoch.getD 0 ≤ y.key.epoch.getD 0))

def latest (rows : List Cell) (k : Kind) (a p : Nat) : Option Record :=
  (lineage rows k a p).getLast?.bind Cell.record

def chain (c : Crypto) (old : Record) : List Record → Bool
  | [] => true
  | next :: rest => transition c old next next.active && chain c next rest

def lineageValid (c : Crypto) (rows : List Cell) (r : Cell) : Bool :=
  let line := lineage rows r.key.kind r.key.anchorId r.key.policyId
  let parent := latest rows .anchor r.key.anchorId 0
  let policy := latest rows .policy r.key.anchorId r.key.policyId
  match r.key.kind with
  | .crl => line.length == 1 && policy.isSome &&
      (r.record.all (fun crl => !crl.active || (policy.any (·.active) && parent.any (·.active))))
  | kind =>
    (kind == .anchor || parent.isSome) && decide (line.length ≤ 64) &&
    (match line.filterMap Cell.record with
     | [] => false
     | first :: rest => first.initial c && chain c first rest) &&
    (kind == .anchor || policy.all (fun pol => !pol.active || parent.any (·.active)))

def count (rows : List Cell) (k : Kind) := (rows.filter (fun r => r.key.kind == k)).length

/-- The index loader scans all three ranges, validates provenance and lineages, and joins every
active child to its active parent, including unrelated lineages. -/
def indexValid (c : Crypto) (rows : List Cell) : Bool :=
  [Kind.anchor, .policy, .crl].all (fun k =>
    decide (count rows k ≤ 4096) && (rows.filter (fun r => r.key.kind == k)).all (fun r => r.valid c)) &&
    rows.all (lineageValid c rows)

def noChildren (rows : List Cell) (k : Kind) (a p : Nat) : Bool :=
  rows.all fun row =>
    row.key.anchorId != a ||
    match k, row.key.kind with
    | .anchor, .policy | .anchor, .crl =>
      (latest rows row.key.kind a row.key.policyId).all (fun r => !r.active)
    | .policy, .crl => row.key.policyId != p || row.record.all (fun r => !r.active)
    | _, _ => true

end Iroha.Isi.Privacy.X509
