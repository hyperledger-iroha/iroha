import FastpqGuardLeafSite
import FastpqGuardLeafLink
import FastpqGuardRootFrame
import FastpqGuardChild

/-! Relate the arithmetic registers and the absolute save, store and
return instructions to the three leaf calls in the decoded root plan. -/
namespace Fastpq.Security.GuardLeafBridge
open StrictField (Fp Limbs)
open GuardSave (Bank)
open WideStack (Stack put)
open GuardRootCall (Context)
open GuardLeafSite (Site kind Live args link Operands issue)
open GuardLeafLink (productState productLast squareState squareLast)
open GuardChildFrame (localize)
open GuardChild (place placed)
set_option maxRecDepth 16384
set_option maxHeartbeats 35000

def op : Site → GuardRootPlan.Op
  | .candidate => .product 80 120 GuardRootOps.input
  | .square => .square 120 160 1
  | .correction => .product 616 80 GuardText.correctionEntry

def Inputs (s : Stack) (arg : Nat) (x y : Fp) : Site → Prop
  | .candidate => GuardPre.read s 120 = some x ∧ GuardPre.read s arg = some y
  | .square => GuardPre.read s 160 = some x
  | .correction => GuardPre.read s 80 = some x ∧ y = GuardConstants.correction

def last (r : Bank) (x y : Fp) : Site → Bank
  | .square => squareLast r x
  | _ => productLast r x y

def store (s : Stack) (p : Nat) (raw : Limbs) := put s p (GuardHandoff.packed raw)

/-- The square loop stores its final limbs through X1 and then X0. -/
def body (origin : Nat) (s : Stack) (r : Bank) (x y : Fp) : Site → Stack
  | .candidate => store s (origin+80) (GuardMulOps.output (productState r x y))
  | .square =>
    let z := GuardOps.view (squareState r x)
    store (store s (origin+160) z) (origin+120) z
  | .correction => store s (origin+616) (GuardMulOps.output (productState r x y))

def result (origin : Nat) (s : Stack) (r : Bank) (x y : Fp) (site : Site) :=
  body origin (GuardLeafFrame.save s (origin+80) r) r x y site

theorem saved (c : Context) (arg : Nat) (s : Stack) (a : Bank) (live : Live c arg a) :
    GuardLeafFrame.save s 80 a = GuardRootFrame.spill c.origin arg s := by
  rw [GuardLeafFrame.save,live.1,live.2]
  rfl

theorem applied (c : Context) (arg : Nat) (s : Stack) (a : Bank) (x y : Fp) (site : Site)
    (live : Live c arg a) (h : Inputs s arg x y site) :
    GuardRootFrame.applyOp c.origin id arg s (op site) = some (result 0 s a x y site) := by
  cases site <;> simp only [Inputs] at h
  · simp only [op,GuardRootFrame.applyOp,GuardRootFrame.source,GuardRootOps.input,
      GuardText.correctionEntry,Nat.reduceEqDiff,↓reduceIte,id_eq,h.1,h.2,bind,Option.bind_some,
      result,body,saved c arg s a live,GuardLeafLink.product_result]
    rfl
  · simp only [op,GuardRootFrame.applyOp,GuardRootFrame.source,GuardRootOps.input,
      GuardText.correctionEntry,Nat.reduceEqDiff,↓reduceIte,h,bind,Option.bind_some,
      result,body,saved c arg s a live,GuardLeafLink.square_result]
    rfl
  · simp only [op,GuardRootFrame.applyOp,GuardRootFrame.source,GuardRootOps.input,
      GuardText.correctionEntry,Nat.reduceEqDiff,↓reduceIte,h.1,h.2,bind,Option.bind_some,
      result,body,saved c arg s a live,GuardLeafLink.product_result]
    rfl

theorem read_inputs (origin arg : Nat) (s t : Stack) (site : Site)
    (done : GuardRootFrame.applyOp origin id arg s (op site) = some t) :
    ∃ x y, Inputs s arg x y site := by
  cases site <;> simp only [op,GuardRootFrame.applyOp,GuardRootFrame.source,
    GuardRootOps.input,GuardText.correctionEntry,Nat.reduceEqDiff,↓reduceIte,id_eq,
    bind,Option.bind_eq_some_iff] at done
  · obtain ⟨x,h,y,g,_⟩ := done
    exact ⟨x,y,h,g⟩
  · obtain ⟨x,h,_⟩ := done
    exact ⟨x,x,h⟩
  · obtain ⟨x,h,_⟩ := done
    exact ⟨x,GuardConstants.correction,h,rfl⟩

theorem localized (origin : Nat) (s : Stack) (r : Bank) (x y : Fp) (site : Site) :
    localize origin (result origin s r x y site) = result 0 (localize origin s) r x y site := by
  have once (t : Stack) (d : Nat) (z : Limbs) :
      localize origin (store t (origin+d) z) = store (localize origin t) d z := by
    funext i
    simp only [localize,store,WideStack.put,Nat.add_le_add_iff_left,Nat.add_sub_add_left]
  cases site <;> simp only [result,body,once,GuardLeafFrame.localize_save _ 80 _ _ (by decide),
    Nat.zero_add]

theorem untouched (s : Stack) (a : Bank) (x y : Fp) (site : Site) (i : Nat) (hi : i < 80) :
    result 0 s a x y site i = GuardLeafFrame.save s 80 a i := by
  have keep (v : Stack) (p : Nat) (z : Limbs) (h : i < p) : store v p z i = v i :=
    WideStack.outside _ _ _ _ (Or.inl h)
  cases site <;> simp (disch := omega) only [result,body,keep,Nat.zero_add]

theorem high (a : Bank) (x y : Fp) (site : Site) (i : Nat) (hi : 21 ≤ i) :
    last a x y site i = a i := by
  cases site
  · exact GuardLeafLink.product_preserved a x y i hi
  · exact GuardLeafLink.square_preserved a x i hi
  · exact GuardLeafLink.product_preserved a x y i hi

theorem reloaded (c : Context) (arg : Nat) (a regs : Bank) (live : Live c arg a) :
    Live c arg (GuardLeafFrame.reload regs a) := ⟨live.1,live.2⟩

def RoundTrip (ambient : Stack) (c : Context) (arg : Nat) (s t : Stack)
    (v : Bank) (site : Site) (x y : Fp) : Prop :=
  let a := args c site v
  let base := place ambient c.origin s
  let m := result c.origin base a x y site
  let k := kind site
  let regs := last a x y site
  Inputs s arg x y site ∧
  issue c site base v = some ⟨c.origin+80,c.slide+GuardLeafFrame.entry k,a,base⟩ ∧
  Operands c arg a site ∧ (a 30).toNat = link c.slide site ∧
  GuardLeafFrame.enter k base (c.origin+80) c.slide a =
    some ⟨c.origin+80-16,c.slide+GuardLeafFrame.entry k+4,a,GuardLeafFrame.save base (c.origin+80) a⟩ ∧
  localize c.origin (GuardLeafFrame.save base (c.origin+80) a) = GuardRootFrame.spill c.origin arg s ∧
  localize c.origin m = t ∧
  GuardLeafFrame.Returned k m (c.origin+80) c.slide a regs ∧
  Live c arg (GuardLeafFrame.reload regs a)

theorem through (ambient : Stack) (c : Context) (arg : Nat) (s t : Stack)
    (v : Bank) (site : Site) (live : Live c arg v)
    (whereAt : arg = 744 ∨ arg = 664) (room : c.origin+896 < 2^64) (valid : ScalarLink.Valid c.slide)
    (done : GuardRootFrame.applyOp c.origin id arg s (op site) = some t) :
    ∃ x y, RoundTrip ambient c arg s t v site x y := by
  obtain ⟨x,y,h⟩ := read_inputs c.origin arg s t site done
  let a := args c site v
  have held := GuardLeafSite.retained c arg site v live
  obtain ⟨ptr,lr⟩ := GuardLeafSite.pointers c arg site v live whereAt room valid
  refine ⟨x,y,h,GuardLeafSite.issued ..,ptr,lr,GuardLeafFrame.entered ..,?_,?_,?_,reloaded c arg a _ held⟩
  · rw [GuardLeafFrame.localize_save _ _ _ _ (by decide),placed,saved c arg s a held]
  · rw [localized,placed]
    exact Option.some.inj ((applied c arg s a x y site held h).symm.trans done)
  · apply GuardLeafFrame.from_local _ (place ambient c.origin s) _ c.origin 80 _ a _
      (by decide) (high a x y site 30 (by decide))
    intro i _ hi
    rw [localized]
    exact untouched _ _ _ _ _ i hi

structure Checked : Prop where
  frame : GuardLeafFrame.Checked
  code : GuardLeafSite.Checked
  arithmetic : GuardLeafLink.Checked
  calls : ∀ ambient c arg s t v site, Live c arg v → (arg = 744 ∨ arg = 664) →
    c.origin+896 < 2^64 → ScalarLink.Valid c.slide →
    GuardRootFrame.applyOp c.origin id arg s (op site) = some t →
    ∃ x y, RoundTrip ambient c arg s t v site x y

theorem checked : Checked :=
  ⟨GuardLeafFrame.checked,GuardLeafSite.checked,GuardLeafLink.checked,through⟩

end Fastpq.Security.GuardLeafBridge
