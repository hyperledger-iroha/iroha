import FastpqDeployValidatorReturn

/-! Formation of the final operand on the strict caller's own stack.
The square updates both its argument and destination. The second factor
survives all three calls immediately below the first packed buffer. -/
namespace Fastpq.Security.DeployStrictPrepare
open DeployStrictTail (pc code issue sub top)
open GuardPowerBytes (repr)
open GuardSave (CPU Bank set)
open GuardPre (read write)
open DeployWords (strictEntry productEntry squareNEntry)
open DeployValidatorFrames (Layout Cut)
open StrictField (Fp)
open WideStack (Stack)
local notation "prod" => GuardProduct.run
set_option maxHeartbeats 220000
set_option maxRecDepth 16384

theorem sites :
    code 448 = some [.base (.add 8 336),.base (.add 0 504),.base (.sub 1 176),
      .base (.bl 147720)] ∧
    code 452 = some [.base (.sub 0 216),.base (.add 1 336),.movz 2 1,
      .base (.bl 71036)] ∧
    code 456 = some [.base (.sub 8 256),.base (.sub 0 216),.base (.sub 1 176),
      .base (.bl 147688)] := ⟨rfl,rfl,rfl⟩

def args (r : Bank) (d p q link : Nat) :=
  set (set (set (set r 8 d.toUInt64) 0 p.toUInt64) 1 q.toUInt64) 30 link.toUInt64

def sq (r : Bank) (sp slide : Nat) :=
  set (set (set (set r 0 (sp+584).toUInt64) 1 (sp+336).toUInt64) 2 1) 30 (pc slide 456).toUInt64

theorem first (s : CPU) (sp slide : Nat) (stk : s.sp = sp) (pos : s.pc = pc slide 448)
    (fp : s.reg 29 = (sp+800).toUInt64) :
    issue s 448 = some ⟨sp,slide+productEntry,
      args s.reg (sp+336) (sp+504) (sp+624) (pc slide 452),s.mem⟩ := by
  rw [issue,sites.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployStrictTail.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,stk,pos,
    show (0:Nat) ≠ 31 by decide,show (8:Nat) ≠ 31 by decide,↓reduceIte]
  have f : set (set s.reg 8 (sp+336).toUInt64) 0 (sp+504).toUInt64 29 = (sp+800).toUInt64 := fp
  rw [f,sub (sp+624) 176]
  simp only [args,pc,productEntry,strictEntry,Nat.add_assoc]

theorem second (s : CPU) (sp slide : Nat) (stk : s.sp = sp) (pos : s.pc = pc slide 452)
    (fp : s.reg 29 = (sp+800).toUInt64) :
    issue s 452 = some ⟨sp,slide+squareNEntry,sq s.reg sp slide,s.mem⟩ := by
  rw [issue,sites.2.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployStrictTail.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,stk,pos,
    show (1:Nat) ≠ 31 by decide,↓reduceIte]
  rw [fp,sub (sp+584) 216]
  simp only [sq,pc,squareNEntry,strictEntry,Nat.add_assoc]
  rfl

theorem third (s : CPU) (sp slide : Nat) (stk : s.sp = sp) (pos : s.pc = pc slide 456)
    (fp : s.reg 29 = (sp+800).toUInt64) :
    issue s 456 = some ⟨sp,slide+productEntry,
      args s.reg (sp+544) (sp+584) (sp+624) (pc slide 460),s.mem⟩ := by
  rw [issue,sites.2.2]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,DeployStrictTail.step,
    GuardPowerCaller.step,GuardSave.step,GuardPowerFrame.subStep,stk,pos]
  have a (v) : set s.reg 8 v 29 = (sp+800).toUInt64 := fp
  have b (v w) : set (set s.reg 8 v) 0 w 29 = (sp+800).toUInt64 := fp
  rw [b,a,fp,sub (sp+544) 256,sub (sp+584) 216,sub (sp+624) 176]
  simp only [args,pc,productEntry,strictEntry,Nat.add_assoc]

def keep (sp : Nat) (s t : Stack) :=
  ∀ i, (i < sp-16 ∨ sp ≤ i) → (i < sp+336 ∨ sp+376 ≤ i) →
    (i < sp+544 ∨ sp+624 ≤ i) → t i = s i

theorem keep.read {sp s t} (h : keep sp s t) :
    GuardPre.read t (sp+624) = GuardPre.read s (sp+624) := by
  unfold GuardPre.read
  apply congrArg GuardPre.parse
  apply List.map_congr_left
  intro i hi
  exact h _ (by omega) (by omega) (by omega)

def call (slide i : Nat) (s : CPU) := (issue s i).bind (DeployCalls.product slide)
def square (slide : Nat) (s : CPU) := (issue s 452).bind (DeployCalls.square slide)

structure At (s : CPU) (sp slide i : Nat) : Prop where
  pos : s.pc = pc slide i
  stk : s.sp = sp
  ready : GuardPowerCopy.Ready .strict sp s.reg

theorem multiply (s : CPU) (sp slide i d p : Nat) (x v : Fp)
    (l : Layout sp slide) (a : At s sp slide i) (link : i+4 ≤ 475)
    (dst : d = sp+336 ∨ d = sp+544) (src : p = sp+504 ∨ p = sp+584)
    (setup : issue s i = some ⟨sp,slide+productEntry,
      args s.reg d p (sp+624) (pc slide (i+4)),s.mem⟩)
    (u : read s.mem p = some x) (y : read s.mem (sp+624) = some v) :
    ∃ t, call slide i s = some t ∧ At t sp slide (i+4) ∧
      read t.mem d = some (prod x v) ∧ keep sp s.mem t.mem := by
  have lo := l.low
  have hi := l.room
  let r := args s.reg d p (sp+624) (pc slide (i+4))
  obtain ⟨w,ran,k,_⟩ := DeployCalls.multiply ⟨sp,slide+productEntry,r,s.mem⟩
    slide p (sp+624) d (pc slide (i+4)) x v rfl (by show 16 ≤ sp;omega)
    (repr (by omega)) (repr (by omega)) (repr (by omega)) (repr (top l.strict.code.1 _ link))
    (by show sp ≤ p;omega) (Nat.le_add_right ..) (by show sp ≤ d;omega) u y
  rw [call,setup,Option.bind_some]
  refine ⟨_,ran,⟨rfl,rfl,⟨(k 20 (by decide) (by decide)).trans a.ready.1,
    (k 29 (by decide) (by decide)).trans a.ready.2⟩⟩,GuardPre.stored ..,?_⟩
  intro j ja jb jc
  exact (GuardPowerLeaves.outside _ d _ j (by omega)).trans
    (GuardLeafFrame.outside_byte _ sp _ j (by omega) (by omega))

theorem squared (s : CPU) (sp slide : Nat) (x : Fp) (l : Layout sp slide) (a : At s sp slide 452)
    (u : read s.mem (sp+336) = some x) :
    ∃ t, square slide s = some t ∧ At t sp slide 456 ∧
      read t.mem (sp+584) = some (GuardField.once x) ∧ keep sp s.mem t.mem := by
  have lo := l.low
  have hi := l.room
  let r := sq s.reg sp slide
  obtain ⟨w,ran,k,_⟩ := DeployCalls.once ⟨sp,slide+squareNEntry,r,s.mem⟩
    slide (sp+336) (sp+584) (pc slide 456) x rfl (by show 16 ≤ sp;omega)
    (repr (by omega)) (repr (by omega)) rfl (repr (top l.strict.code.1 _ (by decide)))
    (Nat.le_add_right ..) (Nat.le_add_right ..) u
  rw [square,second s sp slide a.stk a.pos a.ready.2,Option.bind_some]
  refine ⟨_,ran,⟨rfl,rfl,⟨(k 20 (by decide) (by decide)).trans a.ready.1,
    (k 29 (by decide) (by decide)).trans a.ready.2⟩⟩,GuardPre.stored ..,?_⟩
  intro j ja jb jc
  exact (GuardPowerLeaves.outside _ (sp+584) _ j (by omega)).trans
    ((GuardPowerLeaves.outside _ (sp+336) _ j jb).trans
    (GuardLeafFrame.outside_byte _ sp _ j (by omega) (by omega)))

def operand (line v : Fp) := prod (GuardField.once (prod line v)) v

def run (slide : Nat) (s : CPU) :=
  if s.pc = pc slide 448 then
    ((call slide 448 s).bind (square slide)).bind (call slide 456)
  else none

structure Before (a s : CPU) (sp slide : Nat) (line v : Fp) : Prop where
  start : At s sp slide 448
  left : read s.mem (sp+504) = some line
  right : read s.mem (sp+624) = some v
  kept : ∀ i, i < sp-736 ∨ sp+720 ≤ i → s.mem i = a.mem i

theorem possible (a : CPU) (sp slide : Nat) (line v : Fp) :
    ∃ s, Before a s sp slide line v := by
  let m := write (write a.mem (sp+504) line) (sp+624) v
  let r := set (set a.reg 20 (sp+288).toUInt64) 29 (sp+800).toUInt64
  refine ⟨⟨sp,pc slide 448,r,m⟩,⟨rfl,rfl,⟨rfl,rfl⟩⟩,?_,GuardPre.stored ..,?_⟩
  · exact (GuardPre.other _ (sp+504) (sp+624) v (by omega)).trans (GuardPre.stored ..)
  · intro i hi
    exact (GuardPowerLeaves.outside _ (sp+624) v i (by omega)).trans
      (GuardPowerLeaves.outside _ (sp+504) line i (by omega))

theorem executed (a s : CPU) (sp slide : Nat) (line v : Fp)
    (l : Layout sp slide) (h : Before a s sp slide line v) :
    ∃ t, run slide s = some t ∧ Cut a t sp slide (operand line v) := by
  obtain ⟨t,ra,b,xy,ka⟩ := multiply s sp slide 448 (sp+336) (sp+504) line v
    l h.start (by decide) (.inl rfl) (.inl rfl)
    (first s sp slide h.start.stk h.start.pos h.start.ready.2) h.left h.right
  obtain ⟨u,rb,c,sq,kb⟩ := squared t sp slide _ l b xy
  obtain ⟨w,rc,d,last,kc⟩ := multiply u sp slide 456 (sp+544) (sp+584) _ v
    l c (by decide) (.inr rfl) (.inr rfl) (third u sp slide c.stk c.pos c.ready.2) sq
    (kb.read.trans (ka.read.trans h.right))
  refine ⟨w,?_,d.pos,d.stk,d.ready,last,?_⟩
  · rw [run,DeployStrictExit.selected h.start.pos,ra,Option.bind_some,rb,Option.bind_some,rc]
  · intro i hi
    exact (kc i (by omega) (by omega) (by omega)).trans
      ((kb i (by omega) (by omega) (by omega)).trans
      ((ka i (by omega) (by omega) (by omega)).trans (h.kept i hi)))

#print axioms possible
#print axioms executed
#print axioms sites
#print axioms first
#print axioms second
#print axioms third
#print axioms multiply
#print axioms squared
end Fastpq.Security.DeployStrictPrepare
