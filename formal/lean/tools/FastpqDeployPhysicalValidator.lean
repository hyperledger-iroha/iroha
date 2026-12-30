import FastpqDeployPhysicalRoute
import FastpqDeployPhysicalExitFrame

/-! Run all refusal paths from the strict decision through the four
epilogue fetches. The strict success case already returns to the
caller and skips every diagnostic instruction. -/
namespace Fastpq.Security.DeployPhysical
open WideStack (Stack get put)
open GuardSave (Bank CPU set)
open GuardBuffer (Keeps)
open NoritoProof (Bytes)
open DeployMapped (Placement Argument)
open DeployFile (Ready fetch)
open DeployDalekMachine (State)
open DeployDalekCaller (Volatile overlay)
open DeployDalekCalls (top tag payload)
open DeployDiagnosticBody (pc Exit imm done)
open DeployWords (validate validateEntry)
set_option maxRecDepth 18000
set_option maxHeartbeats 450000

variable {disk m : Stack} {sp slide : Nat} {a b c : CPU} {s : State} {k : Bytes}

open DeployOpeningReject (Diagnostic)
open DeployDiagnosticBody (Input)
open DeployDalekCaller (status)
open DeployValidatorStatus (Returned)
open DeployWords (weightsEntry)
variable {r : Bank}

def body (slide : Nat) (v w : Volatile) (a : CPU) :=
  if a.pc = pc slide 59 then DeployPhysicalExit.run slide a
  else (DeployFlowStage.run slide a v).bind (diagnose slide w)

def refusal (slide : Nat) (v w : Volatile) (a : CPU) :=
  ((DeployDiagnosticZero.run slide a).bind (body slide v w)).bind (DeployPhysicalExit.leave slide)

def run (v w : Volatile) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (DeployValidatorDecision.run m sp slide r).bind fun a =>
    if a.reg 0 = 0 then refusal slide v w a else some a

theorem routed (h : Image disk sp slide m) (arg : Argument k m sp r)
    (d : Diagnostic m sp slide r a) (stk : b.sp = a.sp) (mem : b.mem = a.mem)
    (regs : ∀ i, 19 ≤ i → i ≤ 30 → b.reg i = a.reg i)
    (pos : b.pc = pc slide (if k.all (· == 0) then 59 else 27)) (v w : Volatile) :
    ∃ c, body slide v w b = some c ∧ Exit slide b c (status k false) ∧
      Ready disk slide c.mem := by
  have p := h.layout
  have l := p.layout
  have loaded := DeployMapped.loaded h.loaded.literals arg
  have base := stk.trans d.stack
  have same (i : Nat) (lo : slide+0x100000000 ≤ i) (hi : i < slide+0x118d08000) :
      b.mem i = m i := by
    rw [mem];exact d.outside i (by have := p.apart;omega)
  have img : Image disk sp slide b.mem :=
    ⟨h.file,p,(h.loaded.imageBytes.afterReturn same).ready h.file p⟩
  rw [DeployDalekCaller.refusal]
  cases z : k.all (· == 0) with
  | true =>
    rw [z] at pos
    have ret := DeployPhysicalExit.at59 img.loaded p pos
    refine ⟨_,by simp only [body,pos,↓reduceIte,ret],(Frame.refl b).exit _,img.loaded⟩
  | false =>
    rw [z] at pos
    simp only [Bool.false_eq_true,↓reduceIte] at pos ⊢
    have diff : b.pc ≠ pc slide 59 := by rw [pos];unfold pc;omega
    obtain ⟨u,entry⟩ := DeployFlow.stage h.loaded p arg d stk mem regs pos v
    have ptr : b.reg 19 = r 0 := (regs 19 (by decide) (by decide)).trans (d.restored 19 (by decide) (by decide))
    have input : Input slide b k := by
      have cap := l.safeWeights
      have sep := l.oneSep
      refine ⟨?_,by rw [base];exact l.deep,l.pages,?_,?_,?_,?_,?_,?_⟩
      · rw [base,regs 29 (by decide) (by decide),d.restored 29 (by decide) (by decide)]
        exact GuardPowerBytes.repr (n:=sp+816+384) (by have := p.high; omega)
      · unfold pc validateEntry;unfold weightsEntry at cap;omega
      · rw [ptr];exact arg.fits
      · rw [ptr,base];have := arg.apart;omega
      · rw [base];omega
      · exact img.loaded.literals.one
      · rw [ptr,mem]
        exact (loaded.kept l (fun i hi => d.outside i (by omega))).1
    obtain ⟨t,e,out⟩ := diagnosed img base input arg.width entry w
    refine ⟨t,?_,out,(img.kept base out.mem).loaded⟩
    rw [body,otherwise diff,entry.steps,Option.bind_some,e]

theorem refused (h : Image disk sp slide m) (arg : Argument k m sp r)
    (d : Diagnostic m sp slide r a) (v w : Volatile) :
    ∃ u, refusal slide v w a = some u ∧ Returned m sp r u (status k false) := by
  have l := h.layout.layout
  have keep (i : Nat) (hi : i < sp+816-2176 ∨ sp+1216 ≤ i) := d.outside i (by omega)
  obtain ⟨key,weights⟩ := (DeployMapped.loaded h.loaded.literals arg).kept l keep
  have ptr : a.reg 19 = r 0 := d.restored 19 (by decide) (by decide)
  obtain ⟨b,e,pos,stk,mem,regs⟩ := DeployDiagnosticZero.executed l.pages d.pc arg.width
    (by rw [ptr];exact key) weights
  obtain ⟨c,exec,out,img⟩ := routed h arg d stk mem regs pos v w
  obtain ⟨u,leave,ret⟩ := DeployValidatorStatus.exit d stk mem regs out
  exact ⟨u,by rw [refusal,e,Option.bind_some,exec,Option.bind_some,
    DeployPhysicalExit.leave_eq img,leave],ret⟩

theorem validator (h : Image disk sp slide m) (arg : Argument k m sp r) (v w : Volatile) :
    ∃ t, run v w m sp slide r = some t ∧ Returned m sp r t (DeployDalekTotal.status k) := by
  have loaded := DeployMapped.loaded h.loaded.literals arg
  obtain ⟨a,step,result,_⟩ :=
    DeployValidatorDecision.executed h.layout.layout.toOpening arg.width loaded.input
  rw [run,step,Option.bind_some]
  simp only [DeployDalekTotal.status,GuardDecision.result,arg.width,↓reduceIte,
    GuardZero.correct k arg.width]
  generalize GuardDecision.strict k = test at result ⊢
  cases result with
  | refused d =>
    rw [DeployStrictExit.selected d.tag]
    exact refused h arg d v w
  | passed d =>
    rw [d.tag]
    exact ⟨a,rfl,d.sp_eq,d.pc,d.tag,d.restored,fun i hi => d.outside i (by omega)⟩

#print axioms routed
#print axioms refused
#print axioms validator
end Fastpq.Security.DeployPhysical
