import FastpqDeployPhysicalCall
import FastpqDeployPhysicalCopyVectors
import FastpqDeployPhysicalFinish

/-! Only the nonzero tag reaches the vector copy. The canonical
routine receives the resulting memory. It preserves that point for
the optional final call. -/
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

open DeployDalekCaller (Decoded reason)
open DeployDiagnosticBody (Input)
open DeployDalekCalls (decompressed)
open DeployFlowStage (Machine normalize)
open DeployFlow (Handoff)

def decideTag (slide : Nat) (v : Volatile) (q : Array Nat) (a : CPU) : Option CPU :=
  if a.pc = pc slide 34 then
    (transfer slide a q).bind fun (t,_) =>
      (DeployCanonical.run slide t).bind (finish slide v)
  else DeployPhysicalExit.run slide a

def follow (slide : Nat) (v : Volatile) (a : CPU) (s : State) : Option CPU :=
  (land slide .decompress a s).bind fun b =>
    (branch slide b).bind (decideTag slide v s.q)

theorem passed (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (input : Input slide a k) (len : k.length = 32) (f : Frame a b)
    (pos : b.pc = pc slide 34) {u : State} (d : Decoded k u s)
    (q : s.q.size = 32) (nz : tag s ≠ 0)
    (point : get b.mem (b.sp+176) 160 = payload (decompressed k)) (v : Volatile) :
    ∃ c, decideTag slide v s.q b = some c ∧
      Exit slide a c (DeployDalekCaller.verdict k (payload (decompressed k))) := by
  have base := f.stack.trans stk
  have img := h.kept stk f.mem
  have endp := d.done.ended
  have src : DeployDalekCopy.Source s := ⟨endp.ok,endp.width,q,endp.sp,endp.capacity,
    (DeployDalekMemory.ready ..).mp (d.done.complete.status.resolve_left nz).2⟩
  have data := point.trans (d.result.point nz).symm
  rw [base] at data
  have mv := DeployPhysicalCopy.executedVectors img.loaded h.layout src data
  rw [← base,point] at mv
  obtain ⟨t,exec,args⟩ := invoked img base pos point mv
  have lift : Call slide a t (payload (decompressed k)) :=
    ⟨f.trans args.toFrame,args.entry,args.link,
      args.key.trans (f.regs 19 (by decide) (by decide)),args.value⟩
  obtain ⟨r,eq,kept,ret⟩ := canonical input len lift
  obtain ⟨out,e,ok⟩ := finished h stk kept ret v
  exact ⟨out,by simp only [decideTag,pos,↓reduceIte,exec,Option.bind_some,eq,e],ok⟩

theorem tagBytes (slide : Nat) (c : CPU) (x : Nat) (pt : Bytes)
    (data : get c.mem (c.sp+176) 160 = pt) :
    get (tested slide c x).mem ((tested slide c x).sp+176) 160 = pt := data

theorem otherwise {condition : Prop} [Decidable condition] (no : ¬condition) {α : Type} {x y : α} :
    (if condition then x else y) = y := by simp [no]

theorem followed (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (input : Input slide a k) (len : k.length = 32) (f : Frame a b)
    {u : State} (d : Decoded k u s) (q : s.q.size = 32)
    (run : land slide .decompress b s = some c) (l : Landed slide 32 b s c) (v : Volatile) :
    ∃ t, follow slide v b s = some t ∧ Exit slide a t (reason k) := by
  obtain ⟨e,keep,point⟩ := selected (h.kept stk f.mem) (f.stack.trans stk) l d
  rw [follow,run,Option.bind_some,e,Option.bind_some,reason,← d.result.same]
  have all := f.trans keep
  by_cases z : tag s = 0
  · have pos : (tested slide c (tag s)).pc = pc slide 61 := by simp [tested,z]
    have diff : (tested slide c (tag s)).pc ≠ pc slide 34 := by rw [pos];unfold pc;omega
    have ret := DeployPhysicalExit.at61 (h.kept stk all.mem).loaded h.layout pos
    rw [DeployStrictExit.selected z,decideTag,otherwise diff]
    exact ⟨_,ret,all.exit _⟩
  · have pos : (tested slide c (tag s)).pc = pc slide 34 := by simp [tested,z]
    rw [otherwise z]
    have bytes := tagBytes slide c (tag s) (payload (decompressed k)) (point z)
    exact passed h stk input len all pos d q z bytes v

def diagnose (slide : Nat) (w : Volatile) (u : Machine) :=
  follow slide w u.cpu (DeployFlow.unpack u.cpu.mem slide (normalize slide u))

theorem diagnosed (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (input : Input slide a k) (len : k.length = 32) {v : Volatile} {u : Machine}
    (entry : Handoff k slide a v u) (w : Volatile) :
    ∃ t, diagnose slide w u = some t ∧ Exit slide a t (reason k) := by
  obtain ⟨d,width,_,e,l⟩ := decoded h stk input len entry
  exact followed h stk input len (staged entry) d width e l w

#print axioms passed
#print axioms tagBytes
#print axioms otherwise
#print axioms followed
#print axioms diagnosed
end Fastpq.Security.DeployPhysical
