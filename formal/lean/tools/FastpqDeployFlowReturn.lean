import FastpqDeployFlowSession

/-! The top two diagnostic returns use X30 from the state produced by
the callee. Reconstruct its virtual address and fetch the continuation
from the same image. The proof of the decompression return also allows
the five entry instructions to update the caller's memory first. -/
namespace Fastpq.Security.DeployFlowReturn
open WideStack (Stack get)
open GuardSave (CPU Bank)
open NoritoProof (Bytes)
open DeployDalekCaller (Volatile resume)
open DeployDalekCopy (site pointEntry)
open DeployDalekGraph (Fn)
open DeployDalekMachine (State)
open DeployDalekCalls (top)
open DeployDiagnosticBody (pc)
open DeployFile (Ready fetch)
open DeployMapped (Argument Placement)
open DeployWords (validate validateEntry)
open DeployFlowStage (Machine normalize)
open DeployFlow (Handoff unpack inspect)
set_option maxRecDepth 18000
set_option maxHeartbeats 500000

def resumeAt (read : Nat → Option Nat) : Option Nat → Option (Nat × Nat)
  | none => none
  | some a => (read a).map fun w => (a,w)

def back (m : Stack) (slide : Nat) (f : Fn) (s : State) :=
  resumeAt (fetch m slide)
    (DeployFlowLinks.ret m slide (DeployFlowLinks.lastPC slide f) (slide+s.x 30).toUInt64)

theorem nextWord {read : Nat → Option Nat} {dst w : Nat} {a : Option Nat}
    (jump : a = some dst) (word : read dst = some w) :
    resumeAt read a = some (dst,w) := by rw [jump,resumeAt,word]; rfl

structure Restored (m : Stack) (slide : Nat) (f : Fn) (s : State) (i : Nat) : Prop where
  stack : s.sp = top
  link : slide+s.x 30 = pc slide i
  issued : ∃ w, validate[i]? = some w ∧ back m slide f s = some (pc slide i,w)

variable {disk m : Stack} {sp slide : Nat} {k : Bytes} {r : Bank}
  {t b : CPU} {v : Volatile} {u : Machine} {s : State}

theorem restored (h : Ready disk slide m) (p : Placement sp slide) (f : Fn)
    (ordinary : f ≠ .ctEq) (i : Nat) (hi : i < validate.length)
    (stack : s.sp = top) (link : s.x 30 = site i) : Restored m slide f s i := by
  have dst : slide+s.x 30 = pc slide i := by rw [link]; unfold site pc; omega
  have cap : pc slide i < 2^64 := by
    have := p.fits
    rw [show validate.length = 68 from rfl] at hi
    unfold pc validateEntry; omega
  have step : fetch m slide (pc slide i) = some validate[i] :=
    h.executable validateEntry validate (by decide) i hi
  refine ⟨stack,dst,validate[i],List.getElem?_eq_getElem hi,?_⟩
  have reached := DeployFlowLinks.ordinary h f ordinary (slide+s.x 30).toUInt64
  have same : (slide+s.x 30).toUInt64.toNat = pc slide i :=
    (congrArg (fun x : Nat => x.toUInt64.toNat) dst).trans (GuardPowerBytes.repr cap)
  exact nextWord (reached.trans (congrArg some same)) step

theorem decompression (h : Ready disk slide m) (p : Placement sp slide)
    (input : DeployDiagnosticBody.Input slide t k) (width : k.length = 32)
    (a : Handoff k slide t v u) :
    let out := unpack m slide (normalize slide u)
    DeployDalekCaller.Decoded k (normalize slide u) out ∧ Restored m slide .decompress out 32 := by
  have init := (DeployDalekCaller.started input _ (DeployFlowStage.pair t v).width v.c v.z).1
  have call := DeployDalekCaller.decoded init width
  simp only [a.entered.localState,DeployFlow.unpack_eq h p,DeployFileCalls.unpack_eq h.blocks]
  exact ⟨call,restored h p _ (by decide) _ (by decide) call.done.ended.sp call.lr⟩

theorem inspection (h : Ready disk slide m) (p : Placement sp slide)
    (b : CPU) (v : Volatile) (low : top ≤ b.sp) :
    let out := inspect m slide (pointEntry (resume b v))
    Restored m slide .smallOrder out 55 ∧
      (out.x 0).toUInt32 = DeployDalekProjection.order (get b.mem b.sp 160) := by
  have call := DeployDalekCaller.tested b v low
  simp only [DeployFlow.inspect_eq h p,DeployFileCalls.inspect_eq h.blocks]
  exact ⟨restored h p _ (by decide) _ (by decide) call.inspected.ended.sp call.lr,call.result⟩

theorem afterStore (h : Ready disk slide m) (p : Placement sp slide)
    (ok : DeployFile.matchesFile disk = true) (mem : DeployFlowStage.Stable m sp t.mem)
    (stk : t.sp = sp+816) (a : Handoff k slide t v u) :
    Ready disk slide u.cpu.mem ∧ unpack u.cpu.mem slide = unpack m slide := by
  have same : DeployFlowStage.Stable m sp u.cpu.mem := by
    rw [a.entered.memory,stk,← (GuardCopy.arguments ..).2.2.1]
    exact DeployFlowStage.writeStable mem
  have loaded := (h.imageBytes.afterReturn (u:=u.cpu.mem)
    (fun i lo hi => same i (by have := p.apart;omega))).ready ok p
  exact ⟨loaded,by rw [DeployFlow.unpack_eq loaded p,DeployFlow.unpack_eq h p,
    DeployFileCalls.unpack_eq loaded.blocks,DeployFileCalls.unpack_eq h.blocks]⟩

#print axioms nextWord
#print axioms restored
#print axioms decompression
#print axioms inspection
#print axioms afterStore
end Fastpq.Security.DeployFlowReturn
