import FastpqDeployPowerDecode
import FastpqGuardPowerCopy
import FastpqGuardPowerReturn

/-! Both deployed sites, from the first copy through return to the
instruction after BL. The helper and each nested callee have independent
preferred addresses and a common load slide. -/
namespace Fastpq.Security.DeployPower
open StrictField (Fp)
open GuardSave (Bank CPU)
open WideStack (Stack get put)
open GuardPowerCaller (Site frame input output parameters resume slots)
open GuardPowerCopy (Ready source)
open DeployWords (pow58Entry squareNEntry productEntry pow58)
set_option maxHeartbeats 220000
set_option maxRecDepth 16384

def targets (slide : Nat) : GuardPowerSteps.Targets :=
  ⟨slide+squareNEntry-GuardText.squareNEntry,slide+productEntry-GuardText.productEntry⟩

theorem targetsAt (slide : Nat) :
    (targets slide).sqSlide + GuardLeafFrame.entry .squareN = slide+squareNEntry ∧
    (targets slide).mulSlide + GuardLeafFrame.entry .product = slide+productEntry ∧
    GuardLeafFrame.words .squareN = DeployWords.squareN ∧
    GuardLeafFrame.words .product = DeployWords.product := by
  refine ⟨?_,?_,DeployPowerDecode.square.symm,DeployPowerDecode.product.symm⟩
  all_goals simp only [targets,GuardLeafFrame.entry,squareNEntry,productEntry,
    GuardText.squareNEntry,GuardText.productEntry] <;> omega

def enter (s : CPU) : Option CPU := do
  let t ← GuardSave.run s (pow58.take 7)
  (pow58[7]?.bind GuardPowerFrame.decodeSub).map (GuardPowerFrame.subStep t)

def execute (slide : Nat) (s : CPU) : Option CPU := do
  let ops ← GuardPowerDecode.decodeAt s.pc (slide+squareNEntry) (slide+productEntry)
    ((pow58.drop 8).take 117)
  let head ← enter s
  let t ← ops.foldlM (GuardPowerSteps.step (targets slide)) head
  GuardSave.run t (pow58.drop 125)

theorem lowered (slide : Nat) (s : CPU) (valid : slide+productEntry+520 < 2^64)
    (room : 496 ≤ s.sp) (pc : s.pc = slide+pow58Entry) :
    execute slide s = GuardPowerReturn.run (targets slide) GuardPower.body s := by
  have entry : enter s = GuardPowerFrame.enterAt s.mem (s.sp-496) s.pc s.reg := by
    unfold GuardPowerFrame.enterAt
    rw [Nat.sub_add_cancel room]
    rfl
  unfold execute
  rw [pc,DeployPowerDecode.decoded slide valid,entry,DeployPowerDecode.closing]
  simp only [GuardPowerReturn.run,bind,Option.bind_some]

def run (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) :=
  (GuardPowerCopy.invoke k s sp slide r).bind (execute slide)

def copied (k : Site) (s : Stack) (sp : Nat) (r : Bank) :=
  put s (sp+input k) (get s (source k sp r) 40)

def effect (k : Site) (s : Stack) (sp : Nat) (r : Bank) (x : Fp) :=
  GuardPre.write (copied k s sp r) (sp+output k) (GuardPower.run x)

structure Resumed (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (t : CPU) : Prop where
  stack : t.sp = sp
  pc : t.pc = resume k slide
  link : (t.reg 30).toNat = resume k slide
  bank : GuardPowerSteps.Kept r t.reg
  bytes : get t.mem (sp+output k) 40 = GuardPre.bytes (FiatPoint.pow58 x)
  memory : ∀ i, i < sp-512 ∨ sp ≤ i → t.mem i = effect k s sp r x i

theorem resumed (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (low : 512 ≤ sp) (room : sp+frame k < 2^64) (valid : slide+productEntry+520 < 2^64)
    (ready : Ready k sp r) (raw : GuardPre.read s (source k sp r) = some x) :
    ∃ t, run k s sp slide r = some t ∧ Resumed k s sp slide r x t := by
  obtain ⟨a,b,c,d,apart,e⟩ := slots k sp
  let area : GuardPowerBytes.Area :=
    ⟨sp-496,sp+input k,sp+output k,by omega,by omega,by omega,apart,by omega,by omega⟩
  let call : CPU := ⟨sp,slide+pow58Entry,parameters k r sp slide,copied k s sp r⟩
  have code : slide+pow58Entry+520 < 2^64 := by
    unfold DeployWords.pow58Entry
    unfold DeployWords.productEntry at valid
    omega
  obtain ⟨left,right,link,others⟩ := GuardPowerCaller.pointers k r sp slide room (by omega)
  have src : GuardPre.read call.mem area.src = some x :=
    (GuardPowerCopy.read k s sp r).trans raw
  obtain ⟨t,halt,out⟩ := GuardPowerReturn.returned (targets slide) area call x
    (Nat.sub_add_cancel (by show 496 ≤ sp;omega)).symm left right code src
  refine ⟨t,?_,out.sp,out.pc.trans link,?_,?_,out.out,?_⟩
  · rw [run,GuardPowerCopy.copied k s sp slide r room ready]
    rw [Option.bind_some]
    exact (lowered slide call valid (by show 496 ≤ sp;omega) rfl).trans halt
  · rw [out.reg 30 (by decide)];exact link
  · intro i hi ne
    rw [out.reg i hi]; exact others i (by omega) (by omega) ne
  · unfold effect
    rw [GuardPower.correct]
    exact out.mem

theorem footprint (k : Site) (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (t : CPU)
    (h : Resumed k s sp slide r x t) (i : Nat) (outside : i < sp-512 ∨ sp ≤ i)
    (a : i < sp+input k ∨ sp+input k+40 ≤ i)
    (b : i < sp+output k ∨ sp+output k+40 ≤ i) : t.mem i = s i := by
  rw [h.memory i outside,effect,GuardPowerLeaves.outside _ _ _ _ b,copied]
  exact WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];exact a)

#print axioms targetsAt
#print axioms lowered
#print axioms resumed
#print axioms footprint
end Fastpq.Security.DeployPower
