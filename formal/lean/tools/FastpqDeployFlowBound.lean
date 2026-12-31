import FastpqDeployFlowReturn

/-! The decompression return starts with the actual strict refusal and
nonzero input. The inspection result is universal over the canonical
routine's return states with room for the private frame. -/
namespace Fastpq.Security.DeployFlowBound
open DeployFlowReturn (Restored)
open DeployFlow (Handoff unpack inspect)
open DeployFile (Ready Source load check)
open DeployMach (fileSize)
open DeployFlowStage (normalize Stable)
open DeployDalekCaller (Volatile Decoded resume)
open DeployDalekCopy (pointEntry)
open DeployDalekCalls (top)
open DeployMapped (Argument Placement)
open DeployDiagnosticBody (pc)
open DeployWords (oneEntry weightsEntry)
open WideStack (Stack get put)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open AuthenticatedExecution (Evidence)
set_option maxHeartbeats 480000
set_option maxRecDepth 19000

variable {disk m : Stack} {sp slide : Nat} {k : Bytes} {r : Bank}

def Calls (k : Bytes) (disk m : Stack) (sp slide : Nat) (r : Bank) : Prop :=
  (GuardDecision.strict k = false → k.all (· == 0) = false →
    ∀ v : Volatile, ∃ a t u,
      DeployValidatorDecision.run m sp slide r = some a ∧ a.reg 0 = 0 ∧
      DeployDiagnosticZero.run slide a = some t ∧ t.pc = pc slide 27 ∧
      Handoff k slide t v u ∧ Ready disk slide u.cpu.mem ∧
      let initial := normalize slide u
      let out := unpack u.cpu.mem slide initial
      out = unpack m slide initial ∧ Decoded k initial out ∧
      Restored u.cpu.mem slide .decompress out 32) ∧
  (∀ b : CPU, ∀ v : Volatile, top ≤ b.sp →
    let out := inspect m slide (pointEntry (resume b v))
    Restored m slide .smallOrder out 55 ∧
    (out.x 0).toUInt32 = DeployDalekProjection.order (get b.mem b.sp 160))

theorem calls (h : Ready disk slide m) (p : Placement sp slide) (arg : Argument k m sp r)
    (ok : check fileSize disk = true) : Calls k disk m sp slide r := by
  refine ⟨?_,DeployFlowReturn.inspection h p⟩
  intro refused nz v
  have l := p.layout
  have loaded := DeployMapped.loaded h.literals arg
  obtain ⟨a,strict,result,bytes⟩ :=
    DeployValidatorDecision.executed l.toOpening arg.width loaded.input
  rw [refused] at result
  cases result with
  | refused d =>
    have eq (i : Nat) (hi : i < sp+816-2176 ∨ sp+1216 ≤ i) := d.outside i (by omega)
    have weights := (loaded.kept l eq).2
    have ptr : a.reg 19 = r 0 := d.restored 19 (by decide) (by decide)
    obtain ⟨t,ht,pos,stk,mem,regs⟩ := DeployDiagnosticZero.executed l.pages d.pc arg.width
      (by rw [ptr];exact bytes) weights
    rw [nz] at pos
    have atCall : t.pc = pc slide 27 := pos
    have stable : Stable m sp t.mem := by
      rw [mem];intro i hi;exact d.outside _ (by omega)
    obtain ⟨u,call⟩ := DeployFlow.stage h p arg d stk mem regs atCall v
    obtain ⟨ready,same⟩ := DeployFlowReturn.afterStore h p
      (DeployFile.observed ok).2.1 stable (stk.trans d.stack) call
    have stack := stk.trans d.stack
    have x19 := (regs 19 (by decide) (by decide)).trans ptr
    have input : DeployDiagnosticBody.Input slide t k := by
      have cap := l.safeWeights
      have sep := l.oneSep
      refine ⟨?_,by rw [stack];exact l.deep,l.pages,?_,?_,?_,?_,?_,?_⟩
      · rw [stack,regs 29 (by decide) (by decide),d.restored 29 (by decide) (by decide)]
        exact GuardPowerBytes.repr (n:=sp+816+384) (by have := p.high; omega)
      · unfold pc DeployWords.validateEntry;unfold weightsEntry at cap;omega
      · rw [x19];exact arg.fits
      · rw [x19,stack];have := arg.apart;omega
      · rw [stack];omega
      · rw [mem]
        refine Eq.trans ?_ h.literals.one
        apply List.map_congr_left
        intro i hi
        have := List.mem_range.mp hi
        exact eq _ (by omega)
      · rw [x19,mem];exact bytes
    exact ⟨a,t,u,strict,d.tag,ht,atCall,call,ready,congrFun same _,
      DeployFlowReturn.decompression ready p input arg.width call⟩

def Checked (disk : Stack) (k : Bytes) :=
  ∀ sp slide, Placement sp slide → ∀ m resolve,
    ∃ t, load fileSize disk slide m resolve = some t ∧
      (∀ r, Argument k t sp r → Calls k disk t sp slide r) ∧
      ∀ r, Source sp slide r → Calls k disk (put t (r 0).toNat k) sp slide r

theorem checked (ok : check fileSize disk = true) (width : k.length = 32) :
    Checked disk k := by
  intro sp slide p m resolve
  obtain ⟨t,e,ready,_,copied⟩ := DeployFile.validator ok width sp slide p m resolve
  refine ⟨t,e,fun _ a => calls ready p a ok,fun r src => ?_⟩
  exact calls (copied r src).1 p (DeployFile.stage ready.imageBytes src width).2 ok

structure Session (raw : Bytes) (d : Evidence) : Prop where
  validation : DeployFlow.Session raw d
  returns : ∀ disk (key : Bytes), check fileSize disk = true → key.length = 32 → Checked disk key

theorem session {raw : Bytes} {d : Evidence} (h : SignatureRoute.Bound raw d) : Session raw d :=
  ⟨DeployFlow.session h,fun _ _ ok w => checked ok w⟩

#print axioms calls
#print axioms checked
#print axioms session
end Fastpq.Security.DeployFlowBound
