import FastpqDeployRootReturn
import FastpqDeployRootBranch

/-! From either strict caller's first argument instruction to its next
control-flow edge, including the complete root and its result stores. -/
namespace Fastpq.Security.DeployRootRun
open StrictField (Fp)
open WideStack (Stack get)
open GuardSave (Bank CPU)
open GuardRootFrame (candidate square)
open DeployRootCorrect (Mapped pc)
open DeployRootReturn (Ready Done tag output)
open DeployRootSites (Site args issue input link)
open DeployWords (strictEntry correctionEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 210000

def finish (slide : Nat) (t : CPU) :=
  if t.pc = pc slide 91 then DeployRootReturn.copy slide t
  else if t.pc = pc slide 97 then DeployRootReturn.correct slide t
  else DeployRootExit.refuse slide t

def tail (slide : Nat) (t : CPU) := (DeployRootChoice.choose slide t).bind (finish slide)

def run (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployRootPrefix.run m sp slide r).bind (tail slide)

private theorem dispatch (slide : Nat) (t : CPU) :
    (t.pc = pc slide 91 → finish slide t = DeployRootReturn.copy slide t) ∧
    (t.pc = pc slide 97 → finish slide t = DeployRootReturn.correct slide t) ∧
    (t.pc = pc slide 89 → finish slide t = DeployRootExit.refuse slide t) := by
  have a : pc slide 97 ≠ pc slide 91 := by unfold pc;omega
  have b : pc slide 89 ≠ pc slide 91 := by unfold pc;omega
  have c : pc slide 89 ≠ pc slide 97 := by unfold pc;omega
  exact ⟨fun p => by simp only [finish,p,↓reduceIte],
    fun p => by simp only [finish,p,a,↓reduceIte],
    fun p => by simp only [finish,p,b,c,↓reduceIte]⟩

theorem returned {m sp slide r x t} (l : Ready m sp slide r x)
    (f : DeployRootChoice.Live m sp r x t) (p : t.pc = pc slide (DeployRootChoice.word x)) :
    ∃ u, finish slide t = some u ∧ Done m sp r (GuardField.probe x) u := by
  let v := if GuardCompare.run (square x) x then some (candidate x)
    else if GuardCompare.run (square x) (GuardCarry.neg x)
      then some (GuardProduct.run (candidate x) GuardConstants.correction) else none
  change ∃ u, finish slide t = some u ∧ Done m sp r v u
  unfold v
  unfold DeployRootChoice.word at p
  split
  · rename_i h
    simp only [h,↓reduceIte] at p
    rw [(dispatch slide t).1 p]
    exact DeployRootReturn.direct l f p
  · rename_i h
    simp only [h] at p
    split
    · rename_i j
      simp only [j,↓reduceIte] at p
      rw [(dispatch slide t).2.1 p]
      exact DeployRootReturn.adjusted l f p
    · rename_i j
      simp only [j] at p
      rw [(dispatch slide t).2.2 p]
      exact DeployRootReturn.refuse l f.toFrame p

theorem executed {m sp slide r x} (l : Ready m sp slide r x) :
    ∃ u, run m sp slide r = some u ∧ Done m sp r (GuardField.probe x) u := by
  obtain ⟨t,c,f,p⟩ := DeployRootChoice.selected l.toInput
  have eq : run m sp slide r = (DeployRootChoice.run m sp slide r).bind (finish slide) := by
    rw [DeployRootChoice.run,Option.bind_assoc];rfl
  rw [eq,c,Option.bind_some]
  exact returned l f p

structure Layout (sp slide : Nat) : Prop where
  low : 736 ≤ sp
  room : sp+816 < 2^64
  pages : slide%4096 = 0
  safe : slide+correctionEntry+40 ≤ 2^64
  sep : slide+correctionEntry+40 ≤ sp-736 ∨ sp+816 ≤ slide+correctionEntry

variable {sp slide : Nat}

theorem Layout.inner (l : Layout sp slide) : DeployRootCorrect.Layout (sp-224) slide := by
  have := l.low
  have := l.room
  have := l.sep
  exact ⟨by omega,by omega,l.pages,l.safe,by omega⟩

def call (k : Site) (slide : Nat) (s : CPU) :=
  (DeployRootSites.run k slide s).bind (tail slide)

theorem called (k : Site) (s : CPU) (x : Fp) (l : Layout sp slide)
    (pos : s.pc = DeployRootSites.pc k slide) (stk : s.sp = sp)
    (fp : s.reg 29 = (sp+800).toUInt64) (img : Mapped slide s.mem)
    (arg : GuardPre.read s.mem (sp+input k) = some x) :
    ∃ t, call k slide s = some t ∧ t.sp = sp ∧ t.pc = link k slide ∧
      (∀ i, 19 ≤ i → i ≤ 29 → t.reg i = s.reg i) ∧
      ∀ i, i < sp-736 ∨ sp ≤ i → t.mem i = output s.mem (sp+336) (GuardField.probe x) i := by
  obtain ⟨d,a,ret,_,keep⟩ := DeployRootSites.pointers k s.reg sp slide fp l.room l.inner.code
  have low := l.low
  have room := l.room
  have bound : input k ≤ 584 := by cases k <;> decide
  have ready : Ready s.mem (sp-224) slide (args k s.reg sp slide) x :=
    ⟨⟨l.inner,by rw [a];omega,by rw [a];omega,by rw [a];exact arg⟩,img,
      by rw [d];omega,by rw [d];omega⟩
  obtain ⟨t,halt,res⟩ := executed ready
  have p := res.link.trans ret
  have eq := res.bytes
  rw [d] at eq
  refine ⟨t,?_,res.stack.trans (by omega),p,?_,fun i h => eq i (by omega)⟩
  · rw [call,DeployRootSites.run,DeployRootSites.issued k s sp slide pos stk fp,Option.bind_some]
    simp only [DeployRootSites.enter,show 224 ≤ sp by omega,and_self,↓reduceIte]
    exact halt
  · intro i lo hi
    exact (res.regs i lo (by omega)).trans (keep i lo (by omega))

def branch (k : Site) (slide : Nat) (s : CPU) :=
  (call k slide s).bind (DeployRootBranch.run k slide)

def next (k : Site) (slide : Nat) (ok : Bool) :=
  if ok then link k slide+8 else slide+strictEntry+4*492

theorem resumed (k : Site) (s : CPU) (x : Fp) (l : Layout sp slide)
    (pos : s.pc = DeployRootSites.pc k slide) (stk : s.sp = sp)
    (fp : s.reg 29 = (sp+800).toUInt64) (img : Mapped slide s.mem)
    (arg : GuardPre.read s.mem (sp+input k) = some x) :
    ∃ u, branch k slide s = some u ∧ u.sp = sp ∧
      u.pc = next k slide (GuardField.probe x).isSome ∧
      (∀ i, 19 ≤ i → i ≤ 29 → u.reg i = s.reg i) ∧
      ∀ i, i < sp-736 ∨ sp ≤ i → u.mem i = output s.mem (sp+336) (GuardField.probe x) i := by
  obtain ⟨t,halt,a,p,keep,mem⟩ := called k s x l pos stk fp img arg
  have val : get t.mem (t.sp+336) 8 = tag (GuardField.probe x) := by
    rw [a]
    refine Eq.trans ?_ (DeployRootReturn.tagAt s.mem (sp+336) _)
    apply List.map_congr_left
    intro i _
    exact mem _ (.inr (by omega))
  obtain ⟨u,b,c,d,e,f⟩ := DeployRootBranch.branched k slide t (GuardField.probe x).isSome p
    (by rw [a];exact l.room) val
  exact ⟨u,by rw [branch,halt,Option.bind_some,b],c.trans a,d,
    fun i lo hi => (f i lo (by omega)).trans (keep i lo hi),fun i h => by rw [e];exact mem i h⟩

#print axioms returned
#print axioms executed
#print axioms called
#print axioms resumed
end Fastpq.Security.DeployRootRun
