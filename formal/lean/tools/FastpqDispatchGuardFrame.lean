import FastpqDispatchFootprint
import FastpqDispatchFlags
import FastpqDispatchSlot

/-! Preserve the selector's input bytes through fee construction.
Each protected range must miss both the constructor stack and the fee
object. The ranges may be in different allocations. The state object
and the signed transaction use the layout of the retained Core build.
TODO: derive allocation and lifetime of the input objects from the host. -/

-- Rust: crates/iroha_core/src/executor.rs::pub(crate) fn new(transaction: &'a SignedTransaction)
-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn direct_trigger_lifecycle_origin(
namespace Fastpq.Security.DispatchGuardFrame
open DispatchConstructor (Cpu Layout returned)
open DispatchCopy (Bytes word readLE same_read)
open DispatchFootprint (Outside preserved)
open DispatchJournal (Valid Represents journal world)
open DispatchOriginLayout (unpack read)
open DispatchHandoff (Words)
open DispatchScope (State)
open DispatchOrigin (Context)
set_option maxHeartbeats 450000
set_option maxRecDepth 16384

/-- The three live reads may lie on either side of either modified range.
They need not reside in a single allocation. -/
def Disjoint (m : Cpu) (state : Nat) : Prop :=
  let j := journal m.mem state
  (∀ i, i < 8 → Outside m (state+0x2168+i)) ∧
  (∀ i, i < 8 → Outside m (j+i)) ∧
  (∀ i, i < 12 → Outside m (j+336+i))

private theorem unpackEq {a b c d : Nat} (low : a = b) (high : c = d) :
    unpack a c = unpack b d := by rw [low,high]

theorem unchanged {σ : Type} (s : State σ) (init : Nat → Words) (m : Cpu) (state : Nat)
    (ok : Layout m) (valid : Valid m.mem state) (rep : Represents m.mem (journal m.mem state) s)
    (apart : Disjoint m state) :
    let n := (returned init m).mem
    journal n state = journal m.mem state ∧ Valid n state ∧
    Represents n (journal n state) s ∧
    read n (journal n state+336) = read m.mem (journal m.mem state+336) := by
  let n := (returned init m).mem
  let j := journal m.mem state
  obtain ⟨ptr,tag,field⟩ := apart
  have w : world n state = world m.mem state :=
    same_read _ _ _ _ 8 (fun i hi => preserved init m ok _ (ptr i hi))
  have address : journal n state = j := by unfold j journal; rw [w]
  have header : word n j = word m.mem j :=
    same_read _ _ _ _ 8 (fun i hi => preserved init m ok _ (tag i hi))
  have body : read n (j+336) = read m.mem (j+336) := by
    unfold DispatchOriginLayout.read
    apply unpackEq
    · exact same_read _ _ _ _ 8 (fun i hi => preserved init m ok _ (field i (by omega)))
    · apply same_read
      intro i hi
      rw [Nat.add_assoc]
      exact preserved init m ok _ (field (8+i) (by omega))
  refine ⟨address,?_,?_,?_⟩
  · unfold Valid
    rw [w,address]
    exact valid
  · unfold Represents
    rw [address,header,body]
    exact rep
  · rw [address]
    exact body

/-- In addition to the journal prefix the code reads the seal, a u16
depth, the discriminant of Option<u64> and the signed body header. -/
structure Protected (m : Cpu) (state : Nat) : Prop where
  original : Disjoint m state
  sealed : Outside m (journal m.mem state + 601)
  depth : ∀ i, i < 2 → Outside m (state+9788+i)
  index : ∀ i, i < 8 → Outside m (state+320+i)
  body : ∀ i, i < 24 → Outside m (m.reg 0+160+i)

variable {σ : Type}

theorem flags {m : Cpu} {state : Nat} {s : State σ} {c : Context}
    (init : Nat → Words) (ok : Layout m) (safe : Protected m state)
    (f : DispatchFlags.Fields m.mem state s c) :
    let n := (returned init m).mem
    journal n state = journal m.mem state ∧ DispatchFlags.Fields n state s c := by
  let n := (returned init m).mem
  obtain ⟨addr,v,rep,_⟩ := unchanged s init m state ok f.valid f.rep safe.original
  have depth : readLE n (state+9788) 2 = readLE m.mem (state+9788) 2 :=
    same_read _ _ _ _ _ (fun i hi => preserved init m ok _ (safe.depth i hi))
  have idx : word n (state+320) = word m.mem (state+320) :=
    same_read _ _ _ _ 8 (fun i hi => preserved init m ok _ (safe.index i hi))
  refine ⟨addr,v,rep,?_,?_,?_⟩
  · unfold DispatchOptions.Seal
    rw [addr,preserved init m ok _ safe.sealed]
    exact f.seal
  · rw [depth]
    exact f.depth
  · unfold DispatchOptions.Index
    rw [idx]
    exact f.index

theorem body {m : Cpu} {state base len : Nat} (init : Nat → Words) (ok : Layout m)
    (safe : Protected m state) (layout : DispatchSlot.Layout m.mem (m.reg 0) base len) :
    DispatchSlot.Layout (returned init m).mem (m.reg 0) base len := by
  have keep : ∀ p, m.reg 0+160 ≤ p → p+8 ≤ m.reg 0+184 →
      word (returned init m).mem p = word m.mem p := by
    intro p lo hi
    apply same_read
    intro i bound
    have out := safe.body (p+i-(m.reg 0+160)) (by omega)
    rw [show m.reg 0+160+(p+i-(m.reg 0+160)) = p+i by omega] at out
    exact preserved init m ok _ out
  refine ⟨(keep _ (by omega) (by omega)).trans layout.tag,?_,layout.ptr,layout.limit,layout.room⟩
  unfold DispatchSlice.Vec
  rw [keep _ (by omega) (by omega),keep _ (by omega) (by omega)]
  exact layout.vec

#print axioms unchanged
#print axioms flags
#print axioms body
end Fastpq.Security.DispatchGuardFrame
