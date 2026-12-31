import FastpqDeployPhysicalReturn
import FastpqDeployPhysicalPoint
import FastpqDeployPhysicalExit

/-! Follow the physical TBZ. Only the odd path invokes the point
test. Fetch the status words after both callee returns, including
the write to W8 on the conditional increment path. -/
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

open DeployDalekCaller (Canonical verdict smallCode resume)
open DeployWords (smallOrderEntry)
open DeployPhysicalPoint (normalize)
open DeployDalekCopy (pointEntry)

variable {point : Bytes}

def tailCall (slide : Nat) (v : Volatile) (c : CPU) : Option CPU :=
  if c.pc = slide+smallOrderEntry then
    let x := DeployFlow.inspect c.mem slide (normalize slide c v)
    (land slide .smallOrder c x).bind (DeployPhysicalExit.run slide)
  else DeployPhysicalExit.run slide c

def finish (slide : Nat) (v : Volatile) (b : CPU) : Option CPU :=
  (DeployPhysicalPoint.run slide b).bind (tailCall slide v)

theorem testedPoint (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (f : Frame a b) (g : Frame b c) (v : Volatile)
    (pos : c.pc = slide+smallOrderEntry)
    (eq : normalize slide c v = pointEntry (resume b v)) :
    ∃ d, tailCall slide v c = some d ∧
      Exit slide a d (smallCode (DeployDalekProjection.order (get b.mem b.sp 160))) := by
  obtain ⟨u,run,landed,out⟩ := inspected (h.kept stk f.mem) (f.stack.trans stk) g v
  have keep := (f.trans g).trans landed.toFrame
  have ret := DeployPhysicalExit.at55 (h.kept stk keep.mem).loaded h.layout landed.pc_eq
  have last : Frame u {u with reg := set u.reg 8 (imm 56)} :=
    ⟨rfl,fun i lo _ => by simp only [GuardSave.set,show i ≠ 8 by omega,↓reduceIte],fun _ _ => rfl⟩
  rw [out] at ret
  refine ⟨_,?_,(keep.trans last).exit _⟩
  simp only [tailCall,pos,↓reduceIte,eq,run,Option.bind_some,ret]

theorem finished (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (f : Frame a b) (call : Canonical slide k point a b) (v : Volatile) :
    ∃ d, finish slide v b = some d ∧ Exit slide a d (verdict k point) := by
  have img := h.kept stk f.mem
  obtain ⟨c,e,p⟩ := DeployPhysicalPoint.executed img.loaded h.layout
    (f.stack.trans stk) call.back v
  rw [finish,e,Option.bind_some]
  have g : Frame b c := ⟨p.stack,fun i lo hi => p.saved i (by omega) (by omega),
    fun i _ => congrFun p.mem i⟩
  cases flag : GuardCanonical.run k with
  | false =>
    have pos : c.pc = pc slide 63 := by
      rw [p.even (by rw [call.output,flag];rfl)]
    have diff : c.pc ≠ slide+smallOrderEntry := by
      rw [pos];unfold pc validateEntry smallOrderEntry;omega
    have e := DeployPhysicalExit.at63 (img.kept (f.stack.trans stk) g.mem).loaded h.layout pos
    refine ⟨_,?_,(f.trans g).exit _⟩
    simp only [tailCall,diff,↓reduceIte,e,verdict,flag,Bool.not_false]
  | true =>
    obtain ⟨pos,_,_,eq⟩ := p.odd (by rw [call.output,flag];rfl)
    have pass := testedPoint h stk f g v pos eq
    rw [call.point] at pass
    simpa only [verdict,flag,Bool.not_true,Bool.false_eq_true,↓reduceIte] using pass

#print axioms testedPoint
#print axioms finished
end Fastpq.Security.DeployPhysical
