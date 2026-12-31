import FastpqDeployFlowCalls
import FastpqDeployFlowStage

/-! Start the loaded decompression at the state produced by the five
validator instructions. The strict success and zero-key exits skip
this call. Both diagnostic trees read instructions from the image. -/
namespace Fastpq.Security.DeployFlow
open DeployFile (Ready)
open DeployMapped (Placement Argument)
open DeployDalekCaller (Volatile)
open DeployDiagnosticBody (pc done imm)
open DeployFlowStage (Machine AtEntry Stable pair normalize)
open WideStack (Stack get)
open GuardSave (CPU Bank)
open NoritoProof (Bytes)
set_option maxHeartbeats 440000
set_option maxRecDepth 18000

variable {disk m : Stack} {sp slide : Nat} {r : Bank} {k : Bytes} {a t : CPU}

/-- Connect entry to the same external key consumed by the strict
check, including the validator's stack and register changes on refusal. -/
structure Handoff (k : Bytes) (slide : Nat) (t : CPU) (v : Volatile) (u : Machine) : Prop where
  steps : DeployFlowStage.run slide t v = some u
  entered : AtEntry slide t v u
  key : get u.cpu.mem (u.cpu.reg 0).toNat 32 = k
  preserved : get u.cpu.mem (t.reg 19).toNat 32 = k

theorem stage (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (d : DeployOpeningReject.Diagnostic m sp slide r a) (stack : t.sp = a.sp)
    (mem : t.mem = a.mem) (regs : ∀ i, 19 ≤ i → i ≤ 30 → t.reg i = a.reg i)
    (pos : t.pc = pc slide 27) (v : Volatile) :
    ∃ u, Handoff k slide t v u := by
  have stk := stack.trans d.stack
  have ptr : t.reg 19 = r 0 := (regs 19 (by decide) (by decide)).trans
    (d.restored 19 (by decide) (by decide))
  have fp : (t.reg 29).toNat = t.sp+384 := by
    rw [stk,regs 29 (by decide) (by decide),d.restored 29 (by decide) (by decide)]
    exact GuardPowerBytes.repr (n:=sp+816+384) (by have := p.high; omega)
  have stable : Stable m sp t.mem := by
    rw [mem]; intro i hi; exact d.outside i (by omega)
  have call := DeployFlowStage.executed h p pos stk stable fp (by rw [ptr];exact arg.fits) v
  have atCall := DeployFlowStage.entered p stk fp v
  have keep {buf : Stack} (ok : Stable m sp buf) : get buf (t.reg 19).toNat 32 = k := by
    rw [ptr,← arg.value]
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    have := arg.apart
    exact ok _ (by omega)
  refine ⟨_,call,atCall,?_,?_⟩
  · rw [atCall.input,atCall.memory,keep stable]
    exact arg.width ▸ WideStack.readBack t.mem (t.sp+336) k
  · apply keep
    change Stable m sp (GuardCopy.stage t.mem t.sp (t.reg 19).toNat)
    rw [stk]
    exact DeployFlowStage.writeStable stable

def process (x y : DeployFileDriver.Routine) (slide : Nat) (t : CPU) (v w : Volatile) : Option CPU :=
  if t.pc = pc slide 59 then some (done slide t (imm 59))
  else if t.pc = pc slide 27 then
    (DeployFlowStage.run slide t v).bind fun u =>
      DeployFileDriver.follow y slide t (x (normalize slide u)) w
  else none

def execute (x y : DeployFileDriver.Routine) (v w : Volatile) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidatorDecision.run m sp slide r).bind fun a =>
    if a.reg 0 = 0 then
      ((DeployDiagnosticZero.run slide a).bind (fun t => process x y slide t v w)).bind
        (DeployValidate.leave slide)
    else some a

def run (v w : Volatile) (m : Stack) (sp slide : Nat) (r : Bank) :=
  execute (unpack m slide) (inspect m slide) v w m sp slide r

theorem body (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (d : DeployOpeningReject.Diagnostic m sp slide r a) (stack : t.sp = a.sp)
    (mem : t.mem = a.mem) (regs : ∀ i, 19 ≤ i → i ≤ 30 → t.reg i = a.reg i)
    (x y : DeployFileDriver.Routine) (v w : Volatile) :
    process x y slide t v w = DeployFileDriver.body x y slide t (pair t v) w := by
  by_cases pos : t.pc = pc slide 27
  · obtain ⟨u,call⟩ := stage h p arg d stack mem regs pos v
    have ne : t.pc ≠ pc slide 59 := by rw [pos]; unfold pc; omega
    have eq : normalize slide u =
        DeployDalekCaller.beginCall t (pair t v).vectors (pair t v).c (pair t v).z :=
      call.entered.localState
    simp only [process,DeployFileDriver.body,ne,↓reduceIte]
    rw [DeployStrictExit.selected pos,DeployStrictExit.selected pos,call.steps,Option.bind_some,eq]
  · simp only [process,DeployFileDriver.body,pos,↓reduceIte]

theorem executes (x y : DeployFileDriver.Routine) (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (v w : Volatile) :
    ∃ q, execute x y v w m sp slide r = DeployFileDriver.run x y q w m sp slide r := by
  have l := p.layout
  have loaded := DeployMapped.loaded h.literals arg
  obtain ⟨a,strict,result,_⟩ :=
    DeployValidatorDecision.executed l.toOpening arg.width loaded.input
  generalize GuardDecision.strict k = pass at result
  cases result with
  | passed ok =>
    refine ⟨v,?_⟩
    simp only [execute,DeployFileDriver.run,strict,Option.bind_some,ok.tag]
    rfl
  | refused d =>
    have eq (i : Nat) (hi : i < sp+816-2176 ∨ sp+1216 ≤ i) := d.outside i (by omega)
    obtain ⟨bytes,weights⟩ := loaded.kept l eq
    have ptr : a.reg 19 = r 0 := d.restored 19 (by decide) (by decide)
    obtain ⟨t,ht,_,stk,mem,regs⟩ := DeployDiagnosticZero.executed l.pages d.pc arg.width
      (by rw [ptr];exact bytes) weights
    refine ⟨pair t v,?_⟩
    simp only [execute,DeployFileDriver.run,strict,Option.bind_some,d.tag,↓reduceIte,ht,
      body h p arg d stk mem regs x y]

theorem agrees (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (v w : Volatile) :
    ∃ q, run v w m sp slide r = DeployDalekCaller.run q w m sp slide r := by
  obtain ⟨q,e⟩ := executes (unpack m slide) (inspect m slide) h p arg v w
  rw [driver h p] at e
  exact ⟨q,e⟩

#print axioms stage
#print axioms executes
#print axioms body
#print axioms agrees
end Fastpq.Security.DeployFlow
