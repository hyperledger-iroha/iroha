import Iroha.Core.Catalog

/-! RWA lots have quantities of their own and do not comprise the numeric asset ledger.
The three membership indexes model the nonempty buckets extensionally. Events (including
Created, Split and Merged) and telemetry are output. Keys denote decoded identifiers, metadata
values retain their encoded UTF-8 text. Hashing the purpose, call hash and ordinal is abstract. -/

namespace Iroha.Isi.Finance.Rwa

structure Id where
  domain : Nat
  hash : Nat
  deriving DecidableEq, Inhabited

/-- The wire decoder already enforced canonical nonnegative quantity. -/
abbrev Quantity := { n : Nat // representable n = true }

structure Ref where
  id : Id
  quantity : Quantity

structure Controls where
  accounts : List AccountId := []
  roles : List RoleId := []
  freeze : Bool := false
  hold : Bool := false
  forceTransfer : Bool := false
  redeem : Bool := false
  deriving Inhabited

/-- Metadata in canonical key order, compared extensionally by lookup. -/
abbrev Fields := List (String × String)
structure Lot where
  quantity : Nat
  spec : NumericSpec
  reference : String
  status : Option String
  metadata : Fields
  parents : List Ref
  controls : Controls
  owner : AccountId
  frozen : Bool := false
  held : Nat := 0

inductive Purpose where | register | transfer | forceTransfer | merge

structure Tables where
  rows : Id → Option Lot
  byOwner : AccountId × Id → Bool
  byStatus : Option String × Id → Bool
  byFrozen : Bool × Id → Bool
  domain : Nat → Bool
  metadataLimit : Option UInt64
  callHash : Option Nat
  ordinal : UInt64
  hashId : Purpose → Nat → UInt64 → Nat

def put [DecidableEq α] (t : α → β) (k : α) (v : β) (i : α) := if i = k then v else t i

def Tables.write (s : Tables) (id : Id) (r : Lot) := {s with rows := put s.rows id (some r)}

def Tables.insertFresh (s : Tables) (id : Id) (r : Lot) : Tables :=
  {s.write id r with
   byOwner := put s.byOwner (r.owner,id) true
   byStatus := put s.byStatus (r.status,id) true
   byFrozen := put s.byFrozen (r.frozen,id) true}

/-- Both index paths track the incoming owner, including self-transfer. -/
def Tables.changeOwner (s : Tables) (id : Id) (r : Lot) (dst : AccountId) : Tables :=
  {s.write id {r with owner := dst} with
   byOwner := put (put s.byOwner (r.owner,id) false) (dst,id) true}

def Tables.freeze (s : Tables) (id : Id) (r : Lot) (b : Bool) : Tables :=
  if r.frozen = b then s else
    {s.write id {r with frozen := b} with byFrozen := put (put s.byFrozen (r.frozen,id) false) (b,id) true}

def Tables.next (s : Tables) : Tables :=
  {s with ordinal := if s.ordinal = (18446744073709551615 : UInt64) then s.ordinal else s.ordinal + 1}

def Tables.generated (s : Tables) (d : Nat) (p : Purpose) : Id :=
  ⟨d, s.hashId p (s.callHash.getD 0) s.ordinal⟩

def Tables.fits (s : Tables) (v : String) : Bool :=
  v.utf8ByteSize ≤ (s.metadataLimit.map UInt64.toNat).getD 1048576

def controller (z : Authz) (a : AccountId) (r : Lot) : Bool :=
  r.controls.accounts.contains a || (z.roles a).any r.controls.roles.contains

def authorized (z : Authz) (a : AccountId) (r : Lot) : Bool := a == r.owner || controller z a r
def thawed (z : Authz) (a : AccountId) (r : Lot) : Bool := !r.frozen || controller z a r

abbrev Guards := List (Bool × Err)
def Passed (gs : Guards) := ∀ p ∈ gs, p.1 = true

def checks : Guards → Prog σ Unit
  | [] => pure ()
  | (c,e) :: gs => do require c e; checks gs

theorem checks_ok (gs : Guards) (w w' : World σ) (u : Unit) :
    (checks gs).run w = .ok (u,w') ↔ Passed gs ∧ w' = w := by
  cases u
  induction gs generalizing w w' with
  | nil => simp only [checks, Passed, pure_ok_iff, List.not_mem_nil, false_implies, implies_true, true_and]
  | cons g gs ih =>
    cases g
    simp only [checks, bind_ok_iff, require_ok_iff, ih, Passed, List.forall_mem_cons,
      exists_and_left, exists_eq_left, exists_const, and_assoc]

theorem checks_within (gs : Guards) : (checks gs : Prog σ Unit).Within c := by
  induction gs with
  | nil => exact Prog.Within.pure _
  | cons g gs ih => cases g; unfold checks; effects [ih]

def generatedGuards (s : Tables) (d : Nat) (p : Purpose) : Guards :=
  [(s.callHash.isSome,.policy), ((s.rows (s.generated d p)).isNone,.alreadyExists)]

/-- Success of Quantity::checked_sub checks both the lower bound and canonical representability. -/
def subOK (x y : Nat) : Bool := decide (y ≤ x) && representable (x-y)

def availability (r : Lot) (q : Nat) : Guards :=
  [(subOK r.quantity r.held,.arithmetic), (decide (q ≤ r.quantity-r.held),.policy)]

def HeldCovered (s : Tables) := ∀ id r, s.rows id = some r → r.held ≤ r.quantity

theorem HeldCovered.write {s : Tables} (h : HeldCovered s) (id : Id) (r : Lot)
    (hr : r.held ≤ r.quantity) : HeldCovered (s.write id r) := by
  intro k v hv
  by_cases hk : k = id
  · subst k; simp [Tables.write, put] at hv; subst v; exact hr
  · exact h _ _ (by simpa [Tables.write, put, hk] using hv)

theorem HeldCovered.insertFresh {s : Tables} (h : HeldCovered s) (id : Id) (r : Lot)
    (hr : r.held ≤ r.quantity) : HeldCovered (s.insertFresh id r) := h.write id r hr

theorem HeldCovered.next {s : Tables} (h : HeldCovered s) : HeldCovered s.next := h

theorem HeldCovered.changeOwner {s : Tables} (h : HeldCovered s) (id : Id) (r : Lot)
    (e : s.rows id = some r) (dst : AccountId) : HeldCovered (s.changeOwner id r dst) :=
  h.write id _ (h id r e)

theorem HeldCovered.freeze {s : Tables} (h : HeldCovered s) (id : Id) (r : Lot)
    (e : s.rows id = some r) (b : Bool) : HeldCovered (s.freeze id r b) := by
  unfold Tables.freeze
  split
  · exact h
  · exact h.write id _ (h id r e)

end Iroha.Isi.Finance.Rwa
