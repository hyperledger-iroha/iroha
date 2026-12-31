import FastpqDeployDalekGraph
import FastpqDeployDalekPack

/-! The two BLs in ctEq call the same serializer. Execute the deployed
words at their preferred addresses, including X30 setup and the caller's
post-call preservation check. Graph membership also holds under a slide. -/
namespace Fastpq.Security.DeployDalekPackCalls
open DeployDalekWords (ctEq ctEqEntry packEntry)
open DeployDalekMachine (State size write)
open DeployDalekDecode (decode)
open DeployDalekCalls (next leaves preserved invoke)
open DeployDalekReturn (sized other changed)
open DeployDalekPack (Input)
open StrictField (Limbs value)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16000
set_option maxHeartbeats 500000

def pc (i : Nat) := ctEqEntry+4*i
def frame (i : Nat) (s : State) := s.put 30 (pc i+4)
def run (i : Nat) (s : State) := next leaves (pc i) ctEq[i]! s

theorem sites (slide i : Nat) :
    (i,slide+packEntry) ∈ GuardControl.invokes (slide+ctEqEntry) ctEq ↔ i = 6 ∨ i = 9 := by
  have eq := DeployDalekGraph.closed slide .ctEq .pack i
  refine eq.trans ?_
  simp [DeployDalekGraph.calls]

theorem branch (i : Nat) (site : i = 6 ∨ i = 9) :
    i < ctEq.length ∧ decode ctEq[i]! = .bl ∧ ctEq[i]! >>> 26 = 37 ∧
    GuardControl.target (pc i) ctEq[i]! = packEntry ∧ pc i+4 < size := by
  rcases site with rfl|rfl <;> exact ⟨by decide,rfl,rfl,rfl,by decide⟩

theorem frameRegs (i : Nat) (s : State) : (frame i s).g.size = s.g.size :=
  sized s 30 (pc i+4)

theorem frameSP (i : Nat) (s : State) : (frame i s).sp = s.sp :=
  other s 30 31 (pc i+4) (by decide)

theorem frameX (i : Nat) (s : State) (j : Nat) (h : 30 ≠ j) :
    (frame i s).x j = s.x j := by
  simp only [frame,State.put,show (30:Nat) ≠ 31 by decide,↓reduceIte,
    State.x,other _ _ _ _ h]

theorem input (i : Nat) (s : State) (x : Limbs) (h : Input s x) :
    Input (frame i s) x := by
  have a := frameX i s 0 (by decide)
  have b := frameX i s 8 (by decide)
  refine ⟨h.ok,(frameRegs i s).trans h.regs,?_,?_,?_,?_,?_,?_,?_,?_,?_,h.loose⟩
  · rw [frameSP]; exact h.align
  · rw [a]; exact h.srcEnd
  · rw [b]; exact h.dstEnd
  · rw [b]; exact h.fits
  · rw [a]; exact h.a
  · rw [a]; exact h.b
  · rw [a]; exact h.c
  · rw [a]; exact h.d
  · rw [a]; exact h.e

theorem routed (i : Nat) (site : i = 6 ∨ i = 9) (s : State) :
    let f := frame i s
    let t := DeployDalekPack.run f
    run i s = t.check (preserved f t) := by
  obtain ⟨_,d,w,target,_⟩ := branch i site
  have dst : leaves packEntry = DeployDalekPack.run := by rfl
  simp only [run,next,d,invoke,w,beq_self_eq_true,↓reduceIte,target,dst,frame]

private theorem checked (t : State) : t.check true = t := by simp [State.check]

theorem returned (i : Nat) (site : i = 6 ∨ i = 9) (s : State)
    (regs : s.g.size = 32) (align : s.sp%16 = 0) :
    run i s = DeployDalekPack.run (frame i s) := by
  have keep := DeployDalekPack.restored (frame i s)
    ((frameRegs i s).trans regs) (by rw [frameSP];exact align)
  rw [routed i site s,keep,checked]

theorem linked (i : Nat) (site : i = 6 ∨ i = 9) (s t : State)
    (regs : s.g.size = 32) (keep : preserved (frame i s) t = true) :
    t.x 30 = pc i+4 := by
  simp only [preserved,Bool.and_eq_true,List.all_eq_true,beq_iff_eq] at keep
  have eq : (frame i s).x 30 = t.x 30 := keep.2 12 (by decide)
  rw [← eq]
  have safe := (branch i site).2.2.2.2
  simp only [frame,State.put,State.x,show (30:Nat) ≠ 31 by decide,↓reduceIte,
    changed _ 30 _ (by omega : 30 < s.g.size),Nat.mod_eq_of_lt safe]

theorem executed (i : Nat) (site : i = 6 ∨ i = 9) (s : State) (x : Limbs) (h : Input s x) :
    (run i s).ok = true ∧ preserved (frame i s) (run i s) = true ∧
    (run i s).g.size = 32 ∧ (run i s).mem = write s.mem (s.x 8) (writeLE 32 (value x)) ∧
    (run i s).x 30 = pc i+4 := by
  have a := DeployDalekPack.executed (frame i s) x (input i s x h)
  rw [← returned i site s h.regs h.align,frameX i s 8 (by decide)] at a
  exact ⟨a.1,a.2.1,a.2.2.1,a.2.2.2,linked i site s _ h.regs a.2.1⟩

#print axioms sites
#print axioms input
#print axioms returned
#print axioms executed
end Fastpq.Security.DeployDalekPackCalls
