import FastpqGuardLeafBridge

/-! Leaf calls made by pow58. Read each operand through the live bank
after the 16-byte save, run the existing arithmetic register program and
return through the two decoded epilogues. The repeated square writes a
temporary and a destination, including for counts greater than one. -/
namespace Fastpq.Security.GuardPowerLeaves
open StrictField (Fp)
open WideStack (Stack get put)
open GuardSave (Bank CPU)
open GuardLeafLink (start productState productLast)
open GuardLeafFrame (save reload)
open GuardPre (read write)
set_option maxHeartbeats 1200000
set_option maxRecDepth 16384

def multiply (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU := do
  let pre ← GuardLeafFrame.enter .product s sp slide r
  let x ← read pre.mem (pre.reg 0).toNat
  let y ← read pre.mem (pre.reg 1).toNat
  let post := productState pre.reg x y
  let mem := put pre.mem (pre.reg 8).toNat (GuardHandoff.packed (GuardMulOps.output post))
  GuardLeafFrame.leave .product mem sp slide (GuardLeafLink.project post.cpu)

def repeatSquare (s : Stack) (sp slide : Nat) (r : Bank) : Option CPU := do
  let pre ← GuardLeafFrame.enter .squareN s sp slide r
  let x ← read pre.mem (pre.reg 1).toNat
  let t ← GuardSquare.loop (GuardSquare.enter (start pre.reg) x.raw) (pre.reg 2).toNat
  let out := GuardSquare.leave (start pre.reg) t
  let tmp := put pre.mem (t.r 1) (GuardHandoff.packed out.temp)
  let mem := put tmp (t.r 0) (GuardHandoff.packed out.result)
  GuardLeafFrame.leave .squareN mem sp slide (GuardLeafLink.project t)

/-- Pointers that remain available for following calls. X19 and X20
come back from the stack. The arithmetic programs preserve X21 and
higher, including the continuation in X30. -/
def Preserved (r t : Bank) := ∀ i, 19 ≤ i → t i = r i

theorem restored {r t : Bank} (same : ∀ i, 21 ≤ i → t i = r i) :
    Preserved r (reload t r) := by
  intro i hi
  by_cases a : i = 19
  · subst i; rfl
  by_cases b : i = 20
  · subst i; rfl
  simp only [reload,GuardSave.set,a,b,↓reduceIte,same i (by omega)]

theorem outside (s : Stack) (p : Nat) (x : Fp) (i : Nat) (h : i < p ∨ p+40 ≤ i) :
    write s p x i = s i := WideStack.outside _ _ _ _ (by rw [GuardPre.width];exact h)

theorem afterSave (s : Stack) (sp : Nat) (r : Bank) (p : Nat) (room : 16 ≤ sp)
    (above : sp ≤ p) : read (save s sp r) p = read s p := by
  rw [GuardPre.read,GuardLeafFrame.outside _ _ _ _ _ room (.inr above)]
  rfl

theorem product (s : Stack) (sp slide : Nat) (r : Bank) (x y : Fp)
    (room : 16 ≤ sp) (a : sp ≤ (r 0).toNat) (b : sp ≤ (r 1).toNat)
    (d : sp ≤ (r 8).toNat)
    (left : read s (r 0).toNat = some x) (right : read s (r 1).toNat = some y) :
    let out := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
    ∃ last, multiply s sp slide r = some ⟨sp,(r 30).toNat,last,out⟩ ∧ Preserved r last := by
  let m := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
  have intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i :=
    fun i _ hi => outside _ _ _ _ (.inl (Nat.lt_of_lt_of_le hi d))
  have done := GuardLeafLink.product_resumed s m sp slide r x y room intact
  refine ⟨reload (productLast r x y) r,?_,restored (GuardLeafLink.product_preserved r x y)⟩
  simp only [multiply,GuardLeafFrame.entered,bind,Option.bind_some,afterSave s sp r _ room a,
    afterSave s sp r _ room b,left,right,GuardLeafLink.product_result]
  exact done.1

theorem loop (r : Bank) (x : Fp) (n : Nat) (count : (r 2).toNat = n)
    (positive : 0 < n) (fits : n < 2^32) :
    ∃ t, GuardSquare.loop (GuardSquare.enter (start r) x.raw) n = some t ∧
      GuardSquare.Done (GuardSquare.enter (start r) x.raw) t (GuardSquare.run x n) ∧
      ∀ i, 21 ≤ i → GuardLeafLink.project t i = r i := by
  cases n with
  | zero => cases positive
  | succ n =>
    have ready : GuardSquare.Ready (GuardSquare.enter (start r) x.raw) x (n+1) :=
      ⟨rfl,count,rfl,rfl⟩
    obtain ⟨t,halt,out⟩ := GuardSquare.exactCount _ _ n ready fits
    have eq := halt (n+1)
    simp at eq
    refine ⟨t,eq,out,?_⟩
    intro i h
    have keep := (GuardLeafLink.square_loop _ _ _ eq i h).trans
      (GuardLeafLink.square_loads (start r) x.raw i h)
    exact (congrArg Nat.toUInt64 keep).trans (congrFun (GuardLeafLink.project_start r) i)

theorem square (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (n : Nat)
    (room : 16 ≤ sp) (d : sp ≤ (r 0).toNat) (a : sp ≤ (r 1).toNat)
    (count : (r 2).toNat = n) (positive : 0 < n) (fits : n < 2^32)
    (left : read s (r 1).toNat = some x) :
    let z := GuardSquare.run x n
    let out := write (write (save s sp r) (r 1).toNat z) (r 0).toNat z
    ∃ last, repeatSquare s sp slide r = some ⟨sp,(r 30).toNat,last,out⟩ ∧ Preserved r last := by
  obtain ⟨t,steps,got,high⟩ := loop r x n count positive fits
  let z := GuardSquare.run x n
  let m := write (write (save s sp r) (r 1).toNat z) (r 0).toNat z
  have intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i := by
    intro i _ hi
    unfold m
    rw [outside _ _ _ _ (.inl (Nat.lt_of_lt_of_le hi d)),outside _ _ _ _ (.inl (Nat.lt_of_lt_of_le hi a))]
  have done := GuardLeafFrame.resumed .squareN s m sp slide r (GuardLeafLink.project t) room (high 30 (by decide)) intact
  have src : t.r 1 = (r 1).toNat := got.src
  have dst : t.r 0 = (r 0).toNat := got.dst
  have temp : (GuardSquare.leave (start r) t).temp = z.raw := got.limbs
  have val : (GuardSquare.leave (start r) t).result = z.raw := got.limbs
  refine ⟨reload (GuardLeafLink.project t) r,?_,restored high⟩
  simp only [repeatSquare,GuardLeafFrame.entered,bind,Option.bind_some,afterSave s sp r _ room a,
    left,count,steps,temp,val,src,dst]
  exact done.1

#print axioms product
#print axioms loop
#print axioms square
end Fastpq.Security.GuardPowerLeaves
