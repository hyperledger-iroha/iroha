import FastpqDeployPhysicalTag

/-! Both diagnostic calls return into the validator's active frame.
The incoming physical FP is recovered from X29 at each return, using
the convention of the corresponding entry. -/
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

open DeployFlowStage (Machine normalize pair)
open DeployDalekCaller (Decoded retained resume beginCall Tested)
open DeployFlow (Handoff unpack inspect)
open DeployDalekCopy (pointEntry)
open DeployDiagnosticBody (Input)

variable {v : Volatile} {u : Machine}

theorem staged (h : Handoff k slide a v u) : Frame a u.cpu := by
  refine ⟨h.entered.sp,fun i lo hi => h.entered.saved i (by omega) (by omega) (by omega),?_⟩
  rw [h.entered.memory]
  intro i hi
  exact WideStack.outside _ _ _ _ (by rw [KeyStoreOps.width];omega)

theorem preservedKey (entry : Handoff k slide a v u) (input : Input slide a k)
    (d : Decoded k (normalize slide u) s) :
    Preserved .decompress u.cpu s := by
  have frame := staged entry
  have keep := d.done.complete.preserved
  rw [entry.entered.localState] at keep
  have eq : (beginCall a (pair a v).vectors v.c v.z).x 29 = top+384 := by
    exact Eq.trans (DeployDalekCaller.frameRead (r:=DeployDalekCaller.stagedBank a.reg)
      (data:=DeployDalekCaller.snapshot (DeployDalekCaller.stage a))
      (q:=(pair a v).vectors) (c:=v.c) (z:=v.z) 29 (by decide)) rfl
  have saved := (DeployDalekCaller.original a (pair a v)).next keep
  refine ⟨fun i lo hi => (saved i lo hi).trans (frame.regs i lo (by omega)).symm,?_⟩
  change (u.cpu.sp-top+s.x 29).toUInt64 = _
  rw [frame.stack,frame.regs 29 (by decide) (by decide),DeployDalekCaller.retained keep 29 (by decide) (by decide),eq]
  have l : top ≤ a.sp := input.low
  rw [show a.sp-top+(top+384) = a.sp+384 by omega,← input.fp]
  simp

theorem preservedPoint (v : Volatile) (f : Frame a b)
    (test : Tested (get a.mem a.sp 160) (resume a v)) :
    Preserved .smallOrder b (DeployDalekCaller.inspect (pointEntry (resume a v))) := by
  have e := (DeployDalekCaller.resumed a v).1
  have saved := DeployDalekCaller.reentered (a:=a) (b:=a) v (fun _ _ _ => rfl)
  have keep := saved.inspected e test
  refine ⟨fun i lo hi => (keep i lo hi).trans (f.regs i lo (by omega)).symm,?_⟩
  change (0+(DeployDalekCaller.inspect (pointEntry (resume a v))).x 29).toUInt64 = _
  rw [Nat.zero_add,DeployDalekCaller.retained test.inspected.preserved 29 (by decide) (by decide),
    f.regs 29 (by decide) (by decide)]
  have x := DeployDalekCopy.point _ e.sp e.width
  change ((pointEntry (resume a v)).raw 29).toUInt64 = _
  rw [x.same 29 (by decide) (by decide),resume,
    DeployDalekReturn.other _ 31 29 _ (by decide),DeployDalekCaller.frameRead 29 (by decide)]
  simp

theorem decoded (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (input : Input slide a k) (len : k.length = 32) (entry : Handoff k slide a v u) :
    let x := unpack u.cpu.mem slide (normalize slide u)
    Decoded k (normalize slide u) x ∧ x.q.size = 32 ∧
      ∃ b, land slide .decompress u.cpu x = some b ∧ Landed slide 32 u.cpu x b := by
  have f := staged entry
  have img := h.kept stk f.mem
  obtain ⟨d,r⟩ := DeployFlowReturn.decompression img.loaded h.layout input len entry
  refine ⟨d,?_,landed img (f.stack.trans stk) (by decide) (by decide)
    (preservedKey entry input d) r.stack r.link⟩
  rw [DeployFlow.unpack_eq img.loaded h.layout,DeployFileCalls.unpack_eq img.loaded.blocks,
    entry.entered.localState]
  exact (DeployDalekAbi.decompressQ _).trans (pair a v).width

theorem inspected (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (f : Frame a b) (v : Volatile) :
    let x := inspect b.mem slide (pointEntry (resume a v))
    ∃ c, land slide .smallOrder b x = some c ∧ Landed slide 55 b x c ∧
      (c.reg 0).toUInt32 = DeployDalekProjection.order (get a.mem a.sp 160) := by
  have low : top ≤ a.sp := by have := h.layout.low;unfold top;omega
  have img := h.kept stk f.mem
  obtain ⟨r,bit⟩ := DeployFlowReturn.inspection img.loaded h.layout a v low
  have keep := preservedPoint v f (DeployDalekCaller.tested a v low)
  have same : inspect b.mem slide = DeployDalekCaller.inspect := by
    rw [DeployFlow.inspect_eq img.loaded h.layout,DeployFileCalls.inspect_eq img.loaded.blocks]
  rw [← same] at keep
  obtain ⟨c,e,l⟩ := landed img (f.stack.trans stk) (by decide) (by decide) keep r.stack r.link
  refine ⟨c,e,l,?_⟩
  rw [l.x0,← bit];simp

#print axioms staged
#print axioms preservedKey
#print axioms preservedPoint
#print axioms decoded
#print axioms inspected
end Fastpq.Security.DeployPhysical
