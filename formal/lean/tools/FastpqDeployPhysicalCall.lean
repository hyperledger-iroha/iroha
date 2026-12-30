import FastpqDeployPhysicalTag
import FastpqDeployPhysicalCopy

/-! Words 34, 50 and 51 surround the vector copy. Check X8 against
the caller's SP before using the row interpreter, then fetch MOV and BL
from the updated stack image. The original key address passes in X0. -/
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

open DeployWords (canonicalEntry oneEntry)
open DeployDiagnosticBody (Input)
open DeployDalekCaller (Canonical)

def position (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0x9102a3e8 then some (GuardSave.step a (.addSP 8 168)) else none

def issue (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun mov =>
    if mov = 0xaa1303e0 then
      let t := {a with reg := set a.reg 0 (a.reg 19), pc := a.pc+4}
      (fetch t.mem slide t.pc).bind fun w =>
        if w / 2^26 = 37 then
          some {t with pc := GuardControl.target t.pc w, reg := set t.reg 30 (t.pc+4).toUInt64}
        else none
    else none

def moved (a : CPU) (m : Stack) : CPU :=
  {a with pc := a.pc+4*15, mem := m}

def transfer (slide : Nat) (a : CPU) (q : Array Nat) : Option (CPU × Array Nat) :=
  (position slide a).bind fun t =>
    if t.pc = pc slide 35 ∧ (t.reg 8).toNat = t.sp+168 then
      (DeployPhysicalCopy.run slide t.sp t.mem q).bind fun (m,u) =>
        (issue slide (moved t m)).map fun b => (b,u)
    else none

structure Call (slide : Nat) (a c : CPU) (point : Bytes) : Prop extends Frame a c where
  entry : c.pc = slide+canonicalEntry
  link : (c.reg 30).toNat = pc slide 52
  key : c.reg 0 = a.reg 19
  value : get c.mem c.sp 160 = point

def prepared (a : CPU) : CPU :=
  {a with reg := set a.reg 8 (a.sp+168).toUInt64, pc := a.pc+4}

theorem positioned (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (pos : a.pc = pc slide 34) :
    position slide a = some (prepared a) ∧ (prepared a).pc = pc slide 35 ∧
    ((prepared a).reg 8).toNat = (prepared a).sp+168 ∧ Frame a (prepared a) := by
  refine ⟨?_,?_,?_,rfl,?_,fun _ _ => rfl⟩
  · rw [position,pos,h.word 34 (by decide),Option.bind_some]
    rfl
  · change a.pc+4 = _;rw [pos];unfold pc;omega
  · exact GuardPowerBytes.repr (n:=a.sp+168) (by have := h.layout.high;omega)
  · intro i lo _
    simp only [prepared,GuardSave.set,show i ≠ 8 by omega,↓reduceIte]

theorem issued (h : Image disk sp slide a.mem) (pos : a.pc = pc slide 50) :
    ∃ b, issue slide a = some b ∧ Frame a b ∧ b.pc = slide+canonicalEntry ∧
      (b.reg 30).toNat = pc slide 52 ∧ b.reg 0 = a.reg 19 ∧ b.mem = a.mem := by
  have next : a.pc+4 = pc slide 51 := by rw [pos];unfold pc;omega
  have link : pc slide 51+4 = pc slide 52 := by unfold pc;omega
  have site : GuardControl.target (pc slide 51) validate[51]! = slide+canonicalEntry :=
    (DeployDiagnosticBody.sites slide).2.2.1
  have high : pc slide 52 < 2^64 := by have := h.layout.fits;unfold pc validateEntry;omega
  unfold issue
  rw [show fetch a.mem slide a.pc = some validate[50]! by rw [pos,h.word 50 (by decide)]]
  simp only [Option.bind_some,show validate[50]! = 0xaa1303e0 from rfl,↓reduceIte,next,
    h.word 51 (by decide),show validate[51]! / 2^26 = 37 from rfl,site,link]
  refine ⟨_,rfl,⟨rfl,?_,fun _ _ => rfl⟩,rfl,GuardPowerBytes.repr high,rfl,rfl⟩
  intro i lo hi
  simp only [GuardSave.set,show i ≠ 0 by omega,show i ≠ 30 by omega,↓reduceIte]

variable {point : Bytes}

theorem invoked (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (pos : a.pc = pc slide 34) {q u : Array Nat}
    (data : get a.mem (a.sp+176) 160 = point)
    (copy : DeployPhysicalCopy.run slide a.sp a.mem q = some (put a.mem a.sp point,u)) :
    ∃ c, transfer slide a q = some (c,u) ∧ Call slide a c point := by
  obtain ⟨first,next,x,pre⟩ := positioned h stk pos
  have n : point.length = 160 := by rw [← data,KeyStoreOps.width]
  have mem : Keeps a.sp a.mem (put a.mem a.sp point) :=
    fun i hi => WideStack.outside _ _ _ _ (by omega)
  let t := moved (prepared a) (put a.mem a.sp point)
  have at50 : t.pc = pc slide 50 := by change (prepared a).pc+4*15 = _;rw [next];unfold pc;omega
  have before : Frame a t := ⟨pre.stack,pre.regs,mem⟩
  obtain ⟨b,e,f,entry,link,arg,eq⟩ := issued (a:=t) (h.kept stk mem) at50
  have all := before.trans f
  refine ⟨b,?_,all,entry,link,arg.trans (before.regs 19 (by decide) (by decide)),?_⟩
  · rw [transfer,first,Option.bind_some,DeployStrictExit.selected ⟨next,x⟩]
    change (DeployPhysicalCopy.run slide a.sp a.mem q).bind _ = _
    rw [copy,Option.bind_some]
    change (issue slide t).map _ = _
    rw [e];rfl
  · rw [eq,all.stack]
    exact n ▸ WideStack.readBack a.mem a.sp point

theorem canonical (input : Input slide a k) (len : k.length = 32)
    (h : Call slide a c point) :
    ∃ b, DeployCanonical.run slide c = some b ∧ Frame a b ∧ Canonical slide k point a b := by
  have key := (GuardBuffer.slice h.mem _ _ input.sep).trans input.got
  have lit := (GuardBuffer.slice h.mem _ _ input.away).trans input.img
  have low := input.low
  obtain ⟨b,e,stk,lr,x,regs,mem⟩ := DeployCanonical.executed slide c k len h.entry
    (by rw [h.stack];omega) (by rw [h.key];exact input.fits) input.pages
    (by have := input.away;rw [h.stack];omega) lit (by rw [h.key];exact key)
  have f : Frame c b := ⟨stk,fun i lo _ => regs i lo,fun i hi => mem i (by omega)⟩
  have all := h.toFrame.trans f
  have ptr := all.regs 19 (by decide) (by decide)
  refine ⟨b,e,all,all.stack,lr.trans h.link,x,ptr,?_,?_⟩
  · rw [stk,← h.value]
    apply List.map_congr_left
    intro i _
    exact mem _ (by omega)
  · rw [ptr,GuardBuffer.slice all.mem _ _ input.sep,input.got]

#print axioms positioned
#print axioms issued
#print axioms invoked
#print axioms canonical
end Fastpq.Security.DeployPhysical
