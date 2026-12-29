import FastpqChallengeStack

/-! The two register save areas in Graviola's arm64 verification entry.
Each STP stores two little-endian words. Each LDP reads both words
back from the actual addresses after writes to the other stack slots. -/
namespace Fastpq.Security.ReturnSave
open WideStack (Stack get put)
open ChallengeStack (word pair)
open DecoderRefinement (writeLE)
open ScalarMachine (Caller)
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

abbrev Row := UInt64 × UInt64

def store (s : Stack) (p : Nat) (r : Row) := pair s p r.1 r.2

def load (s : Stack) (p : Nat) : Row := (word s p,word s (p+8))

private theorem hit (s : Stack) (p : Nat) (x : UInt64) :
    word (put s p (writeLE 8 x.toNat)) p = x := by
  rw [word,AffineFrame.read _ _ _ _ (CompactFields.width ..),
    CompactFields.little_write 8 _ x.toNat_lt]
  simp

theorem stored (s : Stack) (p : Nat) (r : Row) : load (store s p r) p = r := by
  rw [store,load,pair,hit]
  have first (t : Stack) : word (put t (p+8) (writeLE 8 r.2.toNat)) p = word t p := by
    rw [word,AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
    rfl
  rw [first,hit]

theorem disjoint (s : Stack) (p q : Nat) (r : Row) (sep : p+16 ≤ q ∨ q+16 ≤ p) :
    load (store s q r) p = load s p := by
  simp (disch := simp only [CompactFields.width]; omega) only
    [load,store,pair,word,AffineFrame.apart]

theorem elsewhere (s : Stack) (p n q : Nat) (r : Row) (sep : p+n ≤ q ∨ q+16 ≤ p) :
    get (store s q r) p n = get s p n := by
  rw [store,pair,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega),
    AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)]

/-- Arbitrary contents in a half-open interval reserved for scratch data. -/
def scratch (s t : Stack) (lo hi : Nat) : Stack := fun i =>
  if lo ≤ i ∧ i < hi then t i else s i

theorem clear (s t : Stack) (lo hi p n : Nat) (away : p+n ≤ lo ∨ hi ≤ p) :
    get (scratch s t lo hi) p n = get s p n := by
  apply List.map_congr_left
  intro i h
  have bound := List.mem_range.mp h
  rw [scratch]; split <;> first | omega | rfl

theorem safe (s t : Stack) (lo hi p : Nat) (away : p+16 ≤ lo ∨ hi ≤ p) :
    load (scratch s t lo hi) p = load s p := by
  simp (disch := omega) only [load,word,clear]

/-- Fields are in the order in which LDP restores them. -/
structure Outer where
  fp_lr : Row
  x20_19 : Row
  x22_21 : Row
  x24_23 : Row
  x26_25 : Row

def outer (a : Caller) : Outer :=
  ⟨(a.reg 29,a.reg 30),(a.reg 20,a.reg 19),(a.reg 22,a.reg 21),
    (a.reg 24,a.reg 23),(a.reg 26,a.reg 25)⟩

/-- The first STP decrements SP by 80. The remaining four use positive
offsets from that new address p. -/
def enter (s : Stack) (p : Nat) (o : Outer) : Stack :=
  let s := store s p o.x26_25
  let s := store s (p+16) o.x24_23
  let s := store s (p+32) o.x22_21
  let s := store s (p+48) o.x20_19
  store s (p+64) o.fp_lr

def leave (s : Stack) (p : Nat) : Outer :=
  ⟨load s (p+64),load s (p+48),load s (p+32),load s (p+16),load s p⟩

theorem outerRoundtrip (s : Stack) (p : Nat) (o : Outer) :
    leave (enter s p o) p = o := by
  simp (disch := omega) only [leave,enter,stored,disjoint]

/-- The prologue uses exactly the spills already read by the scalar model. -/
theorem scalar (a : Caller) (sig : NoritoProof.Bytes) (s : Stack) :
    (ScalarMachine.save a sig).spills =
      [a.sp-80,a.sp-80+16,a.sp-80+32,a.sp-80+48,a.sp-80+64].map
        (fun p => (p,load (enter s (a.sp-80) (outer a)) p)) := by
  simp (disch := omega) only [ScalarMachine.save,List.map_cons,List.map_nil,
    outer,enter,disjoint,stored,Nat.add_zero]

structure Inner where
  x25_lr : Row
  x23_24 : Row
  x21_22 : Row
  x19_20 : Row

/-- X19 holds the pointer passed in X1. X21 holds the output pointer.
lr is the current link register, distinct from the caller's saved X30. -/
def inner (a : Caller) (lr : UInt64) : Inner :=
  ⟨(a.reg 25,lr),(a.reg 23,a.reg 24),((WideStack.src a).toUInt64,a.reg 2),
    (a.reg 1,a.reg 0)⟩

/-- Four successive pre-indexed STPs at the group entry.
p is SP after the last store. -/
def push (s : Stack) (p : Nat) (i : Inner) : Stack :=
  let s := store s (p+48) i.x19_20
  let s := store s (p+32) i.x21_22
  let s := store s (p+16) i.x23_24
  store s p i.x25_lr

def pop (s : Stack) (p : Nat) : Inner :=
  ⟨load s p,load s (p+16),load s (p+32),load s (p+48)⟩

theorem innerRoundtrip (s : Stack) (p : Nat) (i : Inner) :
    pop (push s p i) p = i := by
  simp (disch := omega) only [pop,push,stored,disjoint]

theorem innerApart (s : Stack) (p q : Nat) (i : Inner) (h : p+64 ≤ q) :
    leave (push s p i) q = leave s q := by
  simp (disch := omega) only [leave,push,disjoint]

theorem outerApart (s : Stack) (p n q : Nat) (o : Outer) (away : p+n ≤ q ∨ q+80 ≤ p) :
    get (enter s q o) p n = get s p n := by
  simp (disch := omega) only [enter,elsewhere]

theorem pushedApart (s : Stack) (p n q : Nat) (i : Inner) (away : p+n ≤ q ∨ q+64 ≤ p) :
    get (push s q i) p n = get s p n := by
  simp (disch := omega) only [push,elsewhere]

theorem keptOuter (s t : Stack) (lo hi p : Nat) (h : hi ≤ p) :
    leave (scratch s t lo hi) p = leave s p := by
  simp (disch := omega) only [leave,safe]

theorem keptInner (s t : Stack) (lo hi p : Nat) (h : hi ≤ p) :
    pop (scratch s t lo hi) p = pop s p := by
  simp (disch := omega) only [pop,safe]

end Fastpq.Security.ReturnSave
