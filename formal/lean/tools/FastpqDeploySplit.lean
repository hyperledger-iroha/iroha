import FastpqDeployDemand

/-! iroha_allocation unit 0, e3ab3bf1dc1a. try_partition_bytes and
try_split share an inlined take_bytes. The owner is the exact Shared
refund route, including an attempt's route. It need not equal the root
pool pointer. The atomic input is the old count observed by this call's
monotonic RMW. Separate calls may observe intervening operations.

The events give LLVM program order, not cross-thread visibility.
TODO: derive defined, disjoint live views, valid Rust layouts, legal
observations of the reference count and the actual materializer's call
sequence. A process abort has no returned reservation. -/

-- Rust: crates/iroha_allocation/src/lib.rs::impl AllocationReservation
-- Rust: crates/iroha_allocation/src/shared.rs::impl<T, Charge> Clone for Shared<T, Charge>
namespace Fastpq.Security.DeploySplit

open DeployResult (Image)
open DeployContext (read64)
set_option maxHeartbeats 160000
set_option maxRecDepth 4096

structure Account where
  owner : Nat
  remaining : Nat
  deriving DecidableEq, Repr

def fromImage (x : Image) : Account := ⟨read64 x 0,read64 x 8⟩

inductive Request where
  | partition (bytes : Nat)
  | split (align bytes : Nat)
  deriving DecidableEq, Repr

def Request.bytes : Request → Nat
  | .partition n | .split _ n => n

def Request.alignment : Request → Nat
  | .partition _ => 0
  | .split align _ => align

/-- Only the nonzero niche of the LLVM Layout alignment is needed to
distinguish the two return variants. This is not a Layout constructor. -/
def Request.Valid : Request → Prop
  | .partition _ => True
  | .split align _ => align ≠ 0

inductive Value where
  | zero | one | alignment | owner | available | asked
  deriving DecidableEq, Repr

abbrev Writes := List (Nat × Value)

structure Program where
  balance : Nat
  increment : Nat
  limit : Nat
  partitionErr : Writes
  partitionOk : Writes
  splitErr : Writes
  splitOk : Writes
  deriving Repr, DecidableEq

/-- Stores in IR order. The shared partition return block writes +16
before writing the discriminant. The split layout occupies +0 and +8. -/
def program : Program := ⟨8,1,9223372036854775806,
  [(8,.asked),(16,.available),(0,.one)], [(8,.owner),(16,.asked),(0,.zero)],
  [(8,.asked),(16,.available),(0,.zero)], [(0,.alignment),(8,.asked),(16,.owner)]⟩

def value (a : Account) (r : Request) : Value → Nat
  | .zero => 0
  | .one => 1
  | .alignment => r.alignment
  | .owner => a.owner
  | .available => a.remaining
  | .asked => r.bytes

structure Row where
  first : Nat
  second : Nat
  third : Nat
  deriving DecidableEq, Repr

def store (w : Row) (off x : Nat) : Row :=
  if off = 0 then {w with first := x}
  else if off = 8 then {w with second := x}
  else if off = 16 then {w with third := x}
  else w

inductive Event where
  | readBalance (offset count : Nat)
  | debit (offset count : Nat)
  | readOwner (ptr : Nat)
  | addMonotonic (ptr old addend new : Nat)
  | write (offset payload : Nat)
  | ret | abort
  deriving DecidableEq, Repr

structure Step where
  account : Account
  strong : Nat
  result : Option Row
  events : List Event
  deriving DecidableEq, Repr

def finish (a : Account) (r : Request) (after : Account) (count : Nat)
    (prior : List Event) (writes : Writes) : Step :=
  let stores := writes.map fun w => (w.1, value a r w.2)
  let row := stores.foldl (fun acc w => store acc w.1 w.2) ⟨0,0,0⟩
  ⟨after,count,some row, prior ++ stores.map (fun w => .write w.1 w.2) ++ [.ret]⟩

def step (a : Account) (r : Request) (old : Nat) : Step :=
  let read := [Event.readBalance program.balance a.remaining]
  if a.remaining < r.bytes then
    finish a r a old read (match r with
      | .partition _ => program.partitionErr
      | .split _ _ => program.splitErr)
  else
    let after := {a with remaining := a.remaining - r.bytes}
    let count := (old + program.increment) % 18446744073709551616
    let prior := read ++ [.debit program.balance after.remaining, .readOwner a.owner,
      .addMonotonic a.owner old program.increment count]
    if old > program.limit then ⟨after,count,none,prior ++ [.abort]⟩
    else finish a r after count prior (match r with
      | .partition _ => program.partitionOk
      | .split _ _ => program.splitOk)

def failureTag : Request → Nat
  | .partition _ => 1
  | .split _ _ => 0

theorem refusal (a : Account) (r : Request) (old : Nat) (short : a.remaining < r.bytes) :
    step a r old =
      ⟨a,old,some ⟨failureTag r,r.bytes,a.remaining⟩,
       [.readBalance 8 a.remaining,.write 8 r.bytes,.write 16 a.remaining,
        .write 0 (failureTag r),.ret]⟩ := by
  unfold step
  simp only [short,ite_true]
  cases r <;> rfl

/-- The debit and atomic increment precede the overflow check. Even if
the RMW wrapped, control cannot reach the return stores in this branch. -/
theorem abort (a : Account) (r : Request) (old : Nat) (fits : r.bytes ≤ a.remaining)
    (high : 9223372036854775807 ≤ old) :
    let updated := (old + 1) % 18446744073709551616
    step a r old =
      ⟨⟨a.owner,a.remaining-r.bytes⟩,updated,none,
       [.readBalance 8 a.remaining,.debit 8 (a.remaining-r.bytes),.readOwner a.owner,
        .addMonotonic a.owner old 1 updated,.abort]⟩ := by
  intro updated
  have bound : old > program.limit := by unfold program; dsimp; omega
  unfold step
  simp only [Nat.not_lt.mpr fits,ite_false,bound,ite_true]
  rfl

def successRow (a : Account) : Request → Row
  | .partition n => ⟨0,a.owner,n⟩
  | .split align n => ⟨align,n,a.owner⟩

def successStores (a : Account) : Request → List Event
  | .partition n => [.write 8 a.owner,.write 16 n,.write 0 0,.ret]
  | .split align n => [.write 0 align,.write 8 n,.write 16 a.owner,.ret]

theorem issued (a : Account) (r : Request) (old : Nat) (fits : r.bytes ≤ a.remaining)
    (low : old < 9223372036854775807) :
    step a r old =
      ⟨⟨a.owner,a.remaining-r.bytes⟩,old+1,some (successRow a r),
        [.readBalance 8 a.remaining,.debit 8 (a.remaining-r.bytes),.readOwner a.owner,
         .addMonotonic a.owner old 1 (old+1)] ++ successStores a r⟩ := by
  have bound : ¬ old > program.limit := by unfold program; dsimp; omega
  have count : (old + program.increment) % 18446744073709551616 = old + 1 :=
    Nat.mod_eq_of_lt (show old+1 < 18446744073709551616 by omega)
  unfold step
  simp only [Nat.not_lt.mpr fits,ite_false,bound,count]
  cases r <;> rfl

inductive Outcome where
  | abort
  | charge (child : Account)
  | refused (requested available : Nat)
  deriving DecidableEq, Repr

/-- Read the actual three returned words. Success for split uses the
nonzero alignment niche, while partition has an explicit tag. -/
def decode (r : Request) (s : Step) : Outcome :=
  match s.result with
  | none => .abort
  | some w =>
    match r with
    | .partition _ => if w.first = 0 then .charge ⟨w.second,w.third⟩
                      else .refused w.second w.third
    | .split _ _ => if w.first = 0 then .refused w.second w.third
                    else .charge ⟨w.third,w.second⟩

theorem one (a : Account) (r : Request) (old : Nat) (valid : r.Valid) :
    let s := step a r old
    match decode r s with
    | .abort => s.result = none
    | .refused asked left => s.account = a ∧ asked = r.bytes ∧ left = a.remaining
    | .charge child => s.account.owner = a.owner ∧ child = ⟨a.owner,r.bytes⟩ ∧
      s.account.remaining + child.remaining = a.remaining ∧ s.strong = old + 1 := by
  dsimp only
  by_cases short : a.remaining < r.bytes
  · rw [refusal _ _ _ short]
    cases r <;> exact ⟨rfl,rfl,rfl⟩
  have fits := Nat.le_of_not_gt short
  by_cases low : old < 9223372036854775807
  · rw [issued _ _ _ fits low]
    cases r with
    | partition n => exact ⟨rfl,rfl,Nat.sub_add_cancel fits,rfl⟩
    | split align n =>
        change align ≠ 0 at valid
        simp [decode,successRow,valid,Request.bytes]
        exact Nat.sub_add_cancel fits
  · rw [abort _ _ _ fits (Nat.le_of_not_gt low)]
    rfl

structure Batch where
  account : Account
  issued : List Account
  refused : List (Nat × Nat)
  deriving DecidableEq, Repr

def spent (b : Batch) : Nat := (b.issued.map Account.remaining).sum

/-- The caller can retry after a refusal. An abort cannot be followed
by further calls. The second input in each pair is this call's RMW
observation and is unused on an insufficient balance. -/
def run (a : Account) : List (Request × Nat) → Option Batch
  | [] => some ⟨a,[],[]⟩
  | (r,old) :: rest =>
    let s := step a r old
    match decode r s with
    | .abort => none
    | .charge child =>
        (run s.account rest).map fun b => {b with issued := child :: b.issued}
    | .refused asked left =>
        (run s.account rest).map fun b => {b with refused := (asked,left) :: b.refused}

theorem conservation (a : Account) (xs : List (Request × Nat)) (b : Batch)
    (valid : ∀ x ∈ xs, x.1.Valid) (ok : run a xs = some b) :
    b.account.owner = a.owner ∧ b.account.remaining + spent b = a.remaining ∧
    (∀ child ∈ b.issued, child.owner = a.owner) ∧
    b.issued.length + b.refused.length = xs.length := by
  induction xs generalizing a b with
  | nil =>
    rw [run] at ok
    cases ok
    simp [spent]
  | cons head rest ih =>
    obtain ⟨r,old⟩ := head
    have law := one a r old (valid (r,old) (by simp))
    have tailValid : ∀ x ∈ rest, x.1.Valid := fun x hx => valid x (List.mem_cons_of_mem _ hx)
    rw [run] at ok
    dsimp only at law ok
    generalize step a r old = s at law ok
    cases branch : decode r s with
    | abort =>
      simp only [branch] at ok
      contradiction
    | charge child =>
      simp only [branch] at law ok
      obtain ⟨owner,hchild,balance,_⟩ := law
      cases later : run s.account rest with
      | none =>
        rw [later] at ok
        cases ok
      | some tail =>
        rw [later] at ok
        cases ok
        obtain ⟨same,paid,identity,number⟩ := ih _ _ tailValid later
        refine ⟨same.trans owner,?_,?_,?_⟩
        · change tail.account.remaining + (child.remaining + spent tail) = a.remaining
          omega
        · intro x hx
          cases List.mem_cons.mp hx with
          | inl h => rw [h,hchild]
          | inr h => exact (identity x h).trans owner
        · simp only [List.length_cons]
          omega
    | refused asked left =>
      simp only [branch] at law ok
      obtain ⟨same,_,_⟩ := law
      cases later : run s.account rest with
      | none =>
        rw [later] at ok
        cases ok
      | some tail =>
        rw [later] at ok
        cases ok
        rw [same] at later
        obtain ⟨owner,paid,identity,number⟩ := ih _ _ tailValid later
        refine ⟨owner,paid,identity,?_⟩
        simp only [List.length_cons]
        omega

theorem readEqual (x y : Image) (off base width : Nat)
    (eq : ∀ i, i < width → x (off+i) = y (base+i)) :
    DeployContext.read x off width = DeployContext.read y base width := by
  induction width generalizing off base with
  | zero => rfl
  | succ k ih =>
    have first := eq 0 (by omega)
    have rest (i : Nat) (hi : i < k) : x (off+1+i) = y (base+1+i) := by
      rw [show off+1+i = off+(i+1) by omega,show base+1+i = base+(i+1) by omega]
      exact eq _ (by omega)
    simp only [DeployContext.read]
    rw [ih _ _ rest]
    exact congrArg (fun z : Option UInt8 => (z.getD 0).toNat + 256 *
      DeployContext.read y (base+1) k) first

theorem fromWindow (x : Image) (off : Nat) :
    fromImage (DeployPrepare.window x off 16) =
      ⟨read64 x off,read64 x (off+8)⟩ := by
  rfl

theorem returnedReservation (prepared updated : Image)
    (copied : ∀ i : Fin 16, prepared (552 + i.val) = updated i.val) :
    fromImage (DeployPrepare.window prepared 552 16) = fromImage updated := by
  have owner : read64 prepared 552 = read64 updated 0 := by
    refine readEqual prepared updated 552 0 8 ?_
    intro i hi
    rw [Nat.zero_add]
    exact copied ⟨i,by omega⟩
  have left : read64 prepared (552+8) = read64 updated 8 := by
    refine readEqual prepared updated (552+8) 8 8 ?_
    intro i hi
    rw [Nat.add_assoc]
    exact copied ⟨8+i,by omega⟩
  rw [fromWindow,owner,left]
  rfl

/-- Block 175 supplies the reservation payload from +8 of the successful
reserve result. The prepared return at +552 holds the two updated words
after the materializer, independently of how much it spent internally. -/
theorem preparation (m : DeployPrepare.Words) (bytes : Nat → UInt8) (image : Nat → Image)
    (owner index : Nat) (c : DeployPrepare.Calls) (p v prepared : Image)
    (ok : DeployPrepare.run m bytes image owner index c p v = some prepared) :
    ∃ e, DeployPrepare.selectEntry m (DeployPrepare.archiveEntry m bytes) owner index = some e ∧
      let amount := DeployDemand.total (DeployPrepare.wire c p v e)
      let reply := c.reserve e.pool amount
      amount ≤ DeployPrepare.maxWord ∧ read64 reply 0 = DeployPrepare.maxWord ∧
      fromImage (DeployPrepare.window reply 8 16) = ⟨read64 reply 8,read64 reply 16⟩ ∧
      fromImage (DeployPrepare.window prepared 552 16) =
        fromImage (DeployDemand.work c p v e amount).2 := by
  obtain ⟨e,sel,bound,_,_,returned,_,_,_,_,copied⟩ :=
    DeployDemand.success m bytes image owner index c p v prepared ok
  exact ⟨e,sel,bound,returned,fromWindow _ _,returnedReservation _ _ copied⟩

#print axioms refusal
#print axioms abort
#print axioms issued
#print axioms one
#print axioms conservation
#print axioms readEqual
#print axioms fromWindow
#print axioms returnedReservation
#print axioms preparation
end Fastpq.Security.DeploySplit
