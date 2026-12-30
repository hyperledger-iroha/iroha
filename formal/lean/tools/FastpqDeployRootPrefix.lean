import FastpqDeployCalls
import FastpqDeployRootArgs

/-! The first 25 instructions of the deployed square-root routine,
including three nested calls. No live-register premise between calls.
The borrowed argument lies above the root frame. -/
namespace Fastpq.Security.DeployRootPrefix
open StrictField (Fp)
open GuardSave (CPU Bank set)
open WideStack (Stack)
open GuardPowerCopy (rootRegs)
open GuardPowerCaller (save)
open GuardPre (read write)
open GuardPowerSteps (Kept)
open DeployRootArgs (mulResume sqResume mulArgs sqArgs)
open DeployWords (rootEntry productEntry squareNEntry)
open GuardRootFrame (candidate square)
set_option maxHeartbeats 120000
set_option maxRecDepth 16384

def initial (s : Stack) (sp slide : Nat) (r : Bank) :=
  (GuardPowerCopy.rootCall s sp slide r).bind (DeployPower.execute slide)

def atWord (slide i : Nat) (call : Stack → Nat → Nat → Bank → Option CPU) (t : CPU) :=
  if t.pc = slide+rootEntry+4*i then call t.mem t.sp slide t.reg else none

def product (slide : Nat) (t : CPU) :=
  (atWord slide 13 DeployRootArgs.mulCall t).bind (DeployCalls.product slide)

def duplicate (slide : Nat) := atWord slide 17 DeployRootArgs.copy

def squash (slide : Nat) (t : CPU) :=
  (atWord slide 21 DeployRootArgs.sqCall t).bind (DeployCalls.square slide)

def run (s : Stack) (sp slide : Nat) (r : Bank) :=
  (((initial s sp slide r).bind (product slide)).bind (duplicate slide)).bind (squash slide)

/-- Only nested frames and the three 40-byte field slots may change. -/
def Apart (sp i : Nat) := i < sp-512 ∨ sp+120 ≤ i

theorem first (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (low : 512 ≤ sp) (room : sp+224 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (above : sp+224 ≤ (r 1).toNat) (fits : (r 1).toNat+40 ≤ 2^64)
    (h : read s (r 1).toNat = some x) :
    ∃ t, initial s sp slide r = some t ∧ t.sp = sp ∧ t.pc = slide+rootEntry+4*13 ∧
      Kept (rootRegs r sp) t.reg ∧ read t.mem (sp+40) = some (GuardPower.run x) ∧
      read t.mem (r 1).toNat = some x ∧
      ∀ i, Apart sp i → t.mem i = save .root s sp r i := by
  have same : WideStack.get (save .root s sp r) (r 1).toNat 40 = WideStack.get s (r 1).toNat 40 := by
      apply List.map_congr_left
      intro i _
      exact GuardPowerCaller.outside _ _ _ _ _ (.inr (by show sp+224 ≤ _;omega))
  have raw : read (save .root s sp r) (r 1).toNat = some x := by
    rw [GuardPre.read,same]
    exact h
  have ready : GuardPowerCopy.Ready .root sp (rootRegs r sp) :=
    ⟨fits,.inr (by show sp+112 ≤ (r 1).toNat+32;omega)⟩
  obtain ⟨t,call,out⟩ := DeployPower.resumed .root (save .root s sp r) sp slide (rootRegs r sp)
    x low room valid ready (by rw [show GuardPowerCopy.source .root sp (rootRegs r sp) = (r 1).toNat from rfl];exact raw)
  have join : initial s sp slide r = DeployPower.run .root (save .root s sp r) sp slide (rootRegs r sp) := by
    have eq : GuardPowerCopy.rootCall s sp slide r =
        GuardPowerCopy.invoke .root (save .root s sp r) sp slide (rootRegs r sp) := by
      rw [GuardPowerCopy.rootCalled s sp slide r room above fits,
        GuardPowerCopy.copied .root (save .root s sp r) sp slide (rootRegs r sp) room ready]
      have ptr : GuardPowerCopy.source .root sp (rootRegs r sp) = (r 1).toNat := rfl
      rw [ptr,same,GuardPowerCaller.input]
    exact congrArg (fun opt : Option CPU => opt.bind (DeployPower.execute slide)) eq
  have value := DeployCalls.source out
  simp only [GuardPowerCaller.output] at value
  refine ⟨t,join.trans call,out.stack,out.pc,out.bank,value,
    (DeployCalls.unchanged out _ (by omega)
      (by simp only [GuardPowerCaller.input];omega)
      (by simp only [GuardPowerCaller.output];omega)).trans raw,?_⟩
  intro i hi
  unfold Apart at hi
  exact DeployPower.footprint _ _ _ _ _ _ _ out i (by omega)
    (by simp only [GuardPowerCaller.input];omega) (by simp only [GuardPowerCaller.output];omega)

theorem setup (t : CPU) (sp slide : Nat) (stk : t.sp = sp) (pos : t.pc = slide+rootEntry+4*13) :
    atWord slide 13 DeployRootArgs.mulCall t =
      some ⟨sp,slide+productEntry,mulArgs t.reg sp slide,t.mem⟩ := by
  simp only [atWord,pos,↓reduceIte,stk,DeployRootArgs.product]

theorem second (t : CPU) (sp slide : Nat) (x : Fp)
    (low : 512 ≤ sp) (room : sp+224 < 2^64) (valid : slide+productEntry < 2^64)
    (stk : t.sp = sp) (pos : t.pc = slide+rootEntry+4*13)
    (above : sp ≤ (t.reg 20).toNat) (h : read t.mem (sp+40) = some (GuardPower.run x))
    (arg : read t.mem (t.reg 20).toNat = some x) :
    ∃ u, product slide t = some u ∧ u.sp = sp ∧ u.pc = mulResume slide ∧
      Kept t.reg u.reg ∧ read u.mem sp = some (GuardProduct.run (GuardPower.run x) x) ∧
      ∀ i, Apart sp i → u.mem i = t.mem i := by
  obtain ⟨a,b,d,link,keep⟩ := DeployRootArgs.mulPointers t.reg sp slide room valid
  obtain ⟨r,call,k,_⟩ := DeployCalls.multiply
    ⟨sp,slide+productEntry,mulArgs t.reg sp slide,t.mem⟩ slide (sp+40) (t.reg 20).toNat sp
    (mulResume slide) _ _ rfl (by show 16 ≤ sp;omega) a (congrArg UInt64.toNat b) d link
    (Nat.le_add_right ..) above (Nat.le_refl _) h arg
  rw [product,setup t sp slide stk pos,Option.bind_some]
  refine ⟨_,call,rfl,rfl,DeployCalls.kept keep k,GuardPre.stored ..,?_⟩
  intro i hi
  unfold Apart at hi
  exact (GuardPowerLeaves.outside (GuardLeafFrame.save t.mem sp (mulArgs t.reg sp slide))
    sp _ i (by omega)).trans (GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega))

theorem third (u : CPU) (sp slide : Nat) (z : Fp) (stk : u.sp = sp) (pos : u.pc = mulResume slide)
    (h : read u.mem sp = some z) :
    ∃ v, duplicate slide u = some v ∧ v.sp = sp ∧ v.pc = slide+rootEntry+4*21 ∧
      Kept u.reg v.reg ∧ read v.mem sp = some z ∧ read v.mem (sp+80) = some z ∧
      ∀ i, Apart sp i → v.mem i = u.mem i := by
  have atPC : u.pc = slide+rootEntry+4*17 := pos
  simp only [duplicate,atWord,atPC,↓reduceIte,stk,DeployRootArgs.copied,GuardPowerInput.raw h]
  refine ⟨_,rfl,rfl,rfl,?_,?_,GuardPre.stored ..,?_⟩
  · intro i hi ne
    simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte]
  · exact (GuardPre.other u.mem sp (sp+80) z (by omega)).trans h
  · intro i hi
    unfold Apart at hi
    exact GuardPowerLeaves.outside u.mem (sp+80) z i (by omega)

theorem fourth (v : CPU) (sp slide : Nat) (z : Fp)
    (low : 512 ≤ sp) (room : sp+224 < 2^64) (valid : slide+productEntry < 2^64)
    (stk : v.sp = sp) (pos : v.pc = slide+rootEntry+4*21)
    (h : read v.mem sp = some z) (arg : read v.mem (sp+80) = some z) :
    ∃ w, squash slide v = some w ∧ w.sp = sp ∧ w.pc = sqResume slide ∧ Kept v.reg w.reg ∧
      read w.mem sp = some z ∧ read w.mem (sp+40) = some (GuardField.once z) ∧
      read w.mem (sp+80) = some (GuardField.once z) ∧
      ∀ i, Apart sp i → w.mem i = v.mem i := by
  obtain ⟨a,b,c,link,keep⟩ := DeployRootArgs.sqPointers v.reg sp slide room valid
  let r := sqArgs v.reg sp slide
  obtain ⟨last,call,k,_⟩ := DeployCalls.once ⟨sp,slide+squareNEntry,r,v.mem⟩
    slide (sp+80) (sp+40) (sqResume slide) z rfl (by show 16 ≤ sp;omega) b a
    (congrArg UInt64.toNat c) link (Nat.le_add_right ..) (Nat.le_add_right ..) arg
  have setupAt : atWord slide 21 DeployRootArgs.sqCall v =
      some ⟨sp,slide+squareNEntry,r,v.mem⟩ := by
    simp only [atWord,pos,↓reduceIte,stk,DeployRootArgs.square,r]
  rw [squash,setupAt,Option.bind_some]
  refine ⟨_,call,rfl,rfl,DeployCalls.kept keep k,?_,GuardPre.stored ..,?_,?_⟩
  · change read (write (write (GuardLeafFrame.save v.mem sp r) (sp+80) (GuardField.once z))
      (sp+40) (GuardField.once z)) sp = _
    rw [GuardPre.other _ _ _ _ (by omega),GuardPre.other _ _ _ _ (by omega),
      GuardPowerLeaves.afterSave _ _ _ _ (by omega) (by omega),h]
  · exact (GuardPre.other _ (sp+80) (sp+40) (GuardField.once z) (by omega)).trans
      (GuardPre.stored _ _ _)
  · intro i hi
    unfold Apart at hi
    change (write (write (GuardLeafFrame.save v.mem sp r) (sp+80) (GuardField.once z))
      (sp+40) (GuardField.once z)) i = _
    rw [GuardPowerLeaves.outside _ _ _ _ (by omega),GuardPowerLeaves.outside _ _ _ _ (by omega),
      GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega)]

theorem framed (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (low : 512 ≤ sp) (room : sp+224 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (above : sp+224 ≤ (r 1).toNat) (fits : (r 1).toNat+40 ≤ 2^64)
    (h : read s (r 1).toNat = some x) :
    ∃ w, run s sp slide r = some w ∧ w.sp = sp ∧ w.pc = sqResume slide ∧
      Kept (rootRegs r sp) w.reg ∧ w.reg 19 = r 0 ∧ w.reg 20 = r 1 ∧
      read w.mem sp = some (candidate x) ∧ read w.mem (sp+40) = some (square x) ∧
      read w.mem (sp+80) = some (square x) ∧
      ∀ i, Apart sp i → w.mem i = save .root s sp r i := by
  obtain ⟨t,c1,a,b,k,h1,h2,m1⟩ := first s sp slide r x low room valid above fits h
  have src : t.reg 20 = r 1 := k 20 (by decide) (by decide)
  have code : slide+productEntry < 2^64 := by omega
  obtain ⟨u,c2,a2,b2,k2,h3,m2⟩ := second t sp slide x low room code a b
    (by rw [src];omega) h1 (by rw [src];exact h2)
  obtain ⟨v,c3,a3,b3,k3,h4,h5,m3⟩ := third u sp slide _ a2 b2 h3
  obtain ⟨w,c4,a4,b4,k4,u0,u1,u2,m4⟩ := fourth v sp slide _ low room code a3 b3 h4 h5
  have keep := DeployCalls.kept k (DeployCalls.kept k2 (DeployCalls.kept k3 k4))
  refine ⟨w,?_,a4,b4,keep,keep 19 (by decide) (by decide),keep 20 (by decide) (by decide),?_⟩
  · rw [run,c1,Option.bind_some,c2,Option.bind_some,c3,Option.bind_some,c4]
  · refine ⟨u0,u1,u2,?_⟩
    intro i hi
    exact (m4 i hi).trans ((m3 i hi).trans ((m2 i hi).trans (m1 i hi)))

theorem executed (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (low : 512 ≤ sp) (room : sp+224 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (above : sp+224 ≤ (r 1).toNat) (fits : (r 1).toNat+40 ≤ 2^64)
    (h : read s (r 1).toNat = some x) :
    ∃ w, run s sp slide r = some w ∧ w.sp = sp ∧ w.pc = sqResume slide ∧
      Kept (rootRegs r sp) w.reg ∧ w.reg 19 = r 0 ∧ w.reg 20 = r 1 ∧
      read w.mem sp = some (candidate x) ∧ read w.mem (sp+40) = some (square x) ∧
      read w.mem (sp+80) = some (square x) := by
  obtain ⟨w,p,a,b,c,d,e,f,g,j,_⟩ := framed s sp slide r x low room valid above fits h
  exact ⟨w,p,a,b,c,d,e,f,g,j⟩

#print axioms framed

#print axioms first
#print axioms second
#print axioms third
#print axioms fourth
#print axioms executed
end Fastpq.Security.DeployRootPrefix
