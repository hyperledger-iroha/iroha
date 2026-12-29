import FastpqDispatchMemcmpCall

/-! For the State and temporary Options, read both tags before
requesting access to either digest. With a missing field there is
no call or requirement to read its uninitialized payload. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
-- Rust: crates/iroha_crypto/src/hash.rs::impl<T> PartialEq for HashOf<T>
namespace Fastpq.Security.DispatchMemcmpOption
open IteratorMapping (Process readR)
open DispatchMemcmpLayout (hashPC argument objectTest field offset)
open DispatchMemcmpCall (Image Borrow Away invoke compared)
open DispatchCompare (Kind Rep read)
open DispatchCopy (Bytes)
open SourceAdmission (Hash)
set_option maxHeartbeats 430000
set_option maxRecDepth 16384
noncomputable section

structure Input (m : Process) (slide : Nat) (x : Bytes) (p : Nat) : Prop where
  tag : readR m p = some (x p).toNat
  valid : p < 2^64
  apart : Away slide p 1
  present : x p = 1 → Borrow m slide x (p+1)

/-- A preflight of the payload call also checks the return address.
The selector observes W0 only on the two-present branch. -/
def test (m : Process) (slide cache : Nat) (lazy : Bool) (k : Kind) (p q : Nat) :
    Option Bool := do
  let a ← readR m p
  let b ← readR m q
  if a % 2 = 0 then return decide (b % 2 ≠ 0)
  if b % 2 = 0 then return true
  let (r,lr) ← invoke m slide cache lazy k (p+1) (q+1)
  guard (lr = slide+(hashPC k+16)+4)
  return decide (UInt32.ofNat r.x0 ≠ 0)

variable {m : Process} {slide cache : Nat} {x y : Bytes} {p q : Nat}
  {l : Option Hash} {r : Hash}

theorem tested (image : Image m slide cache) (lazy : Bool) (k : Kind)
    (left : Input m slide x p) (right : Input m slide y q)
    (a : Rep x p l) (b : Rep y q (some r)) :
    test m slide cache lazy k p q = some (decide (l ≠ some r)) := by
  cases l with
  | none =>
    have zero : x p = 0 := a
    simp only [test,left.tag,right.tag,zero,b.1]
    rfl
  | some s =>
    obtain ⟨z,run,ok,_⟩ := compared image lazy k (left.present a.1) (right.present b.1)
    have iff : UInt32.ofNat z.x0 = 0 ↔ s = r := by
      rw [ok,DispatchMemcmp.contract,← a.2,← b.2]
      constructor
      · intro same
        apply Vector.ext
        intro i hi
        simp only [DispatchCompare.read,Vector.getElem_ofFn,same i hi]
      · intro eq i hi
        simpa only [DispatchCompare.read,Vector.getElem_ofFn] using congrArg (fun v : Hash => v[i]) eq
    simp only [test,left.tag,right.tag,a.1,b.1]
    change (do
      let (out,lr) ← invoke m slide cache lazy k (p+1) (q+1)
      guard (lr = slide+(hashPC k+16)+4)
      return decide (UInt32.ofNat out.x0 ≠ 0)) = _
    simp [run,guard,iff]

/-- At any one of the three comparisons, the stack holds the digest
returned by the same pair of lookups as the selector uses. -/
def Corresponds (c : DispatchOrigin.Context) (sp : Nat) (mem : Bytes)
    (regs : DispatchNative.Data) (stack : Bytes) (answers : DispatchIdentity.Replies)
    (h : Hash) : Prop :=
  ∀ k,
    let b := argument sp regs stack answers k
    objectTest sp mem regs stack answers k = some (decide (field c k ≠ some h)) ∧
    ∀ {m slide cache state n}, Image m slide cache → DispatchMemcmpLayout.View n state c →
      Input m slide n (state+offset k) → Input m slide b (sp+DispatchMemcmpLayout.slot k) →
      ∀ lazy, test m slide cache lazy k (state+offset k) (sp+DispatchMemcmpLayout.slot k) =
        objectTest sp mem regs stack answers k

theorem corresponds {sp : Nat} {a y : DispatchNative.Data} {mem : Bytes}
    {c : DispatchOrigin.Context} (keep : DispatchDecision.Saved sp a y)
    (layout : DispatchDigest.Fields mem (a.reg 0) c) (s : Bytes) (r : DispatchIdentity.Replies)
    (h : Hash) (entry : r.entry (a.reg 1) = h) (second : r.tx (a.reg 1) = h) :
    Corresponds c sp mem y s r h := by
  intro k
  have same : objectTest sp mem y s r k = some (decide (field c k ≠ some h)) := by
    obtain ⟨f,g,j⟩ := DispatchDigest.tests keep layout s r h entry second DispatchMemcmp.contract
    cases k
    · exact f
    · exact g
    · exact j
  refine ⟨same,?_⟩
  intro m slide cache state n image view left right lazy
  exact (tested image lazy k left right (view.rep k)
    (DispatchMemcmpLayout.arguments keep s r h entry second k)).trans
      (DispatchMemcmpLayout.agree keep layout view s r h entry second k).2.symm

#print axioms tested
#print axioms corresponds
end
end Fastpq.Security.DispatchMemcmpOption
