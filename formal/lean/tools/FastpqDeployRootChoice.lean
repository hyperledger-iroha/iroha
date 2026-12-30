import FastpqDeployRootPrefix
import FastpqDeployRootCompare
import FastpqDeployRootNeg
import FastpqDeployRootCorrect

/-! Two canonical comparisons over one root frame. The branch PC selects
a direct copy, a product with the image literal, or a zero tag. -/
namespace Fastpq.Security.DeployRootChoice
open StrictField (Fp)
open WideStack (Stack)
open GuardSave (Bank CPU)
open GuardPre (read)
open GuardPowerCopy (rootRegs)
open GuardRootFrame (candidate square)
open DeployRootCorrect (Layout pc)
open GuardPowerSteps (Kept)
set_option maxHeartbeats 200000
set_option maxRecDepth 16384

structure Input (m : Stack) (sp slide : Nat) (r : Bank) (x : Fp) : Prop where
  layout : Layout sp slide
  above : sp+224 ≤ (r 1).toNat
  fits : (r 1).toNat+40 ≤ 2^64
  arg : read m (r 1).toNat = some x

structure Frame (m : Stack) (sp : Nat) (r : Bank) (t : CPU) : Prop where
  stack : t.sp = sp
  regs : Kept (rootRegs r sp) t.reg
  bytes : ∀ i, i < sp-512 ∨ sp+192 ≤ i → t.mem i = GuardPowerCaller.save .root m sp r i

structure Live (m : Stack) (sp : Nat) (r : Bank) (x : Fp) (t : CPU) : Prop extends Frame m sp r t where
  candidateAt : read t.mem sp = some (candidate x)
  squareAt : read t.mem (sp+40) = some (square x)

variable {m : Stack} {sp slide : Nat} {r : Bank} {x : Fp} {t : CPU}

theorem Frame.outside (a : Frame m sp r t) (i : Nat) (h : i < sp-512 ∨ sp+224 ≤ i) :
    t.mem i = m i := by
  rw [a.bytes i (by omega)]
  exact GuardPowerCaller.outside .root m sp r i
    (by simp only [GuardPowerCaller.frame,GuardPowerCaller.scratch];omega)

theorem Live.inputs (h : Live m sp r x t) (l : Input m sp slide r x) :
    (t.reg 29).toNat = t.sp+208 ∧ t.sp+224 ≤ (t.reg 20).toNat ∧
    (t.reg 20).toNat+40 ≤ 2^64 ∧ read t.mem (t.reg 20).toNat = some x := by
  have above := l.above
  have room := l.layout.room
  have same : WideStack.get t.mem (r 1).toNat 40 = WideStack.get m (r 1).toNat 40 := by
    apply List.map_congr_left
    intro i _
    exact h.outside _ (.inr (by omega))
  have p : t.reg 20 = r 1 := h.regs 20 (by decide) (by decide)
  have f : t.reg 29 = (sp+208).toUInt64 := h.regs 29 (by decide) (by decide)
  rw [p,f,h.stack,GuardPowerBytes.repr (by omega),GuardPre.read,same]
  exact ⟨rfl,above,l.fits,l.arg⟩

theorem Live.advance (h : Live m sp r x t) {u : CPU} (stk : u.sp = t.sp)
    (k : Kept t.reg u.reg)
    (eq : ∀ i, i < t.sp+80 ∨ t.sp+192 ≤ i → u.mem i = t.mem i) : Live m sp r x u := by
  rw [h.stack] at eq
  have same (p : Nat) (bound : p+40 ≤ sp+80) : read u.mem p = read t.mem p := by
    have a : WideStack.get u.mem p 40 = WideStack.get t.mem p 40 := by
      apply List.map_congr_left
      intro i hi
      have := List.mem_range.mp hi
      exact eq _ (.inl (by omega))
    rw [GuardPre.read,a]
    rfl
  exact ⟨⟨stk.trans h.stack,DeployCalls.kept h.regs k,fun i hi =>
    (eq i (by omega)).trans (h.bytes i hi)⟩,
    (same sp (by omega)).trans h.candidateAt,(same (sp+40) (by omega)).trans h.squareAt⟩

def first (slide : Nat) := DeployRootCompare.run false slide
def second (slide : Nat) (s : CPU) :=
  (DeployRootNeg.run slide s).bind (DeployRootCompare.run true slide)

def choose (slide : Nat) (s : CPU) :=
  (first slide s).bind fun u => if u.pc = pc slide 40 then second slide u else some u

def word (x : Fp) : Nat :=
  if GuardCompare.run (square x) x then 91
  else if GuardCompare.run (square x) (GuardCarry.neg x) then 97 else 89

theorem alternate (l : Input m sp slide r x) (h : Live m sp r x t) (pos : t.pc = pc slide 40) :
    ∃ v, second slide t = some v ∧ Live m sp r x v ∧
      v.pc = pc slide (if GuardCompare.run (square x) (GuardCarry.neg x) then 97 else 89) := by
  obtain ⟨_,lo,hi,a⟩ := h.inputs l
  have room := l.layout.room
  obtain ⟨u,neg,stk,whereAt,k,mem⟩ := DeployRootNeg.negated slide t x pos
    (by rw [h.stack];exact room) l.layout.code lo hi a
  have live := h.advance stk k (by
    intro i hi
    rw [mem]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega))
  have fp := (live.inputs l).1
  have y : read u.mem (u.sp+80) = some (GuardCarry.neg x) := by
    rw [mem,stk]
    exact GuardPre.stored ..
  obtain ⟨v,ret,sv,pv,kv,eq⟩ := DeployRootCompare.compared true slide u (square x)
    (GuardCarry.neg x) whereAt fp (by rw [live.stack];exact room) l.layout.code
    (by simp) (by simp) (by rw [live.stack];exact live.squareAt) y
  exact ⟨v,by rw [second,neg,Option.bind_some,ret],live.advance sv kv eq,pv⟩

private theorem yes {p : Prop} [Decidable p] (h : p) {a b : α} : (if p then a else b) = a := by
  simp [h]

private theorem no {p : Prop} [Decidable p] (h : ¬ p) {a b : α} : (if p then a else b) = b := by
  simp [h]

theorem chosen (l : Input m sp slide r x) (h : Live m sp r x t) (pos : t.pc = pc slide 25) :
    ∃ u, choose slide t = some u ∧ Live m sp r x u ∧ u.pc = pc slide (word x) := by
  obtain ⟨fp,lo,hi,a⟩ := h.inputs l
  obtain ⟨u,ret,stk,p,k,eq⟩ := DeployRootCompare.compared false slide t (square x) x pos fp
    (by rw [h.stack];exact l.layout.room) l.layout.code (fun _ => lo) (fun _ => hi)
    (by rw [h.stack];exact h.squareAt) a
  have live := h.advance stk k eq
  change u.pc = pc slide (if GuardCompare.run (square x) x then 91 else 40) at p
  rw [choose,first,ret,Option.bind_some,word]
  split at p
  · rename_i matchEq
    have diff : u.pc ≠ pc slide 40 := by rw [p];unfold pc;omega
    rw [no diff,yes matchEq]
    exact ⟨u,rfl,live,p⟩
  · rename_i failed
    rw [yes p,no failed]
    exact alternate l live p

def run (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployRootPrefix.run m sp slide r).bind (choose slide)

theorem selected (l : Input m sp slide r x) :
    ∃ u, run m sp slide r = some u ∧ Live m sp r x u ∧ u.pc = pc slide (word x) := by
  obtain ⟨s,c,a,b,k,_,_,v,y,_,e⟩ := DeployRootPrefix.framed m sp slide r x
    l.layout.low l.layout.room l.layout.code l.above l.fits l.arg
  have live : Live m sp r x s := ⟨⟨a,k,fun i hi => e i (by unfold DeployRootPrefix.Apart;omega)⟩,v,y⟩
  rw [run,c,Option.bind_some]
  exact chosen l live b

#print axioms Live.advance
#print axioms alternate
#print axioms chosen
#print axioms selected
end Fastpq.Security.DeployRootChoice
