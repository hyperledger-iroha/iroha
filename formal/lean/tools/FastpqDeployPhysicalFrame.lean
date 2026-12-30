import FastpqDeployFlowBound

/-! Translate the returned SP, FP and link from the two diagnostic machines.
Both the RET and its continuation see the caller's memory after the callee's
writes. The decompressor receives a local FP. The point test receives the
canonical routine's absolute FP. -/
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

open DeployDalekGraph (Fn)
open DeployFlowLinks (ret lastPC)

structure Image (disk : Stack) (sp slide : Nat) (m : Stack) : Prop where
  file : DeployFile.matchesFile disk = true
  layout : Placement sp slide
  loaded : Ready disk slide m

structure Frame (a b : CPU) : Prop where
  stack : b.sp = a.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i
  mem : Keeps a.sp a.mem b.mem

theorem Frame.refl (a : CPU) : Frame a a := ⟨rfl,fun _ _ _ => rfl,fun _ _ => rfl⟩

theorem Frame.trans (f : Frame a b) (g : Frame b c) : Frame a c := by
  have mem := g.mem
  rw [f.stack] at mem
  exact ⟨g.stack.trans f.stack,fun i lo hi => (g.regs i lo hi).trans (f.regs i lo hi),
    f.mem.thenKept mem⟩

theorem Frame.exit (f : Frame a b) (x : UInt64) : Exit slide a (done slide b x) x := by
  have e := DeployDiagnosticBody.ended slide b x
  exact ⟨e.at64,e.stack.trans f.stack,e.value,fun i lo hi =>
    (e.regs i lo hi).trans (f.regs i lo hi),f.mem⟩

theorem Image.kept (h : Image disk sp slide m) {t : Stack} {base : Nat}
    (stk : base = sp+816) (keep : Keeps base m t) : Image disk sp slide t := by
  have txt := h.loaded.imageBytes.afterReturn (u:=t) (fun i lo hi =>
    keep i (by have := h.layout.apart;omega))
  exact ⟨h.file,h.layout,txt.ready h.file h.layout⟩

theorem Image.word (h : Image disk sp slide m) (i : Nat) (hi : i < 68) :
    fetch m slide (pc slide i) = some validate[i]! := by
  have cap : i < validate.length := hi
  rw [getElem!_pos validate i cap]
  exact h.loaded.executable validateEntry validate (by decide) i cap

def bank (slide origin : Nat) (s : State) : Bank := fun i =>
  if i = 30 then (slide+s.x i).toUInt64
  else if i = 29 then (origin+s.x i).toUInt64
  else (s.x i).toUInt64

def land (slide : Nat) (f : Fn) (a : CPU) (s : State) : Option CPU :=
  let r := bank slide (if f = .decompress then a.sp-top else 0) s
  let m := overlay a s
  (ret m slide (lastPC slide f) (r 30)).map fun addr =>
    ⟨a.sp-top+s.sp,addr,r,m⟩

def Preserved (f : Fn) (a : CPU) (s : State) :=
  DeployDalekCaller.Saved a s ∧
  ((if f = .decompress then a.sp-top else 0)+s.x 29).toUInt64 = a.reg 29

structure Landed (slide i : Nat) (a : CPU) (s : State) (b : CPU) : Prop extends Frame a b where
  pc_eq : b.pc = pc slide i
  x0 : b.reg 0 = (s.x 0).toUInt64
  data : b.mem = overlay a s

theorem landed (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    {f : Fn} (ordinary : f ≠ .ctEq) {i : Nat} (hi : i < 68)
    (keep : Preserved f a s) (stack : s.sp = top) (link : slide+s.x 30 = pc slide i) :
    ∃ b, land slide f a s = some b ∧ Landed slide i a s b := by
  have cap : pc slide i < 2^64 := by have := h.layout.fits; unfold pc validateEntry;omega
  have low : top ≤ a.sp := by have := h.layout.low;unfold top;omega
  have mem : Keeps a.sp a.mem (overlay a s) := by
    intro j hj
    have outside : ¬(a.sp-top ≤ j ∧ j < a.sp+368) := by unfold top;omega
    simp only [overlay,outside,↓reduceIte]
  have img := h.kept stk mem
  let r := bank slide (if f = .decompress then a.sp-top else 0) s
  have regs (j : Nat) (lo : 19 ≤ j) (up : j ≤ 29) : r j = a.reg j := by
    by_cases e : j = 29
    · subst j; exact keep.2
    simp only [r,bank,e,show j ≠ 30 by omega,↓reduceIte]
    exact keep.1 j lo (by omega)
  have addr : (r 30).toNat = pc slide i := by
    change (slide+s.x 30).toUInt64.toNat = _
    rw [link,GuardPowerBytes.repr cap]
  simp only [land]
  rw [DeployFlowLinks.ordinary img.loaded _ ordinary,Option.map_some]
  exact ⟨_,rfl,⟨by change a.sp-top+s.sp = a.sp;omega,regs,mem⟩,addr,rfl,rfl⟩

theorem projected (stk : top ≤ a.sp) (j n : Nat) (cap : j+n ≤ 368)
    (ready : DeployDalekMemory.Ready s.mem (top+j) n) :
    get (overlay a s) (a.sp+j) n = DeployDalekMachine.bytes s.mem (top+j) n := by
  apply List.map_congr_left
  intro i hi
  have lt := List.mem_range.mp hi
  have present := ready i lt
  simp only [overlay,show a.sp-top ≤ a.sp+j+i ∧ a.sp+j+i < a.sp+368 by omega,
    show a.sp+j+i-(a.sp-top) = top+j+i by omega]
  cases e : DeployDalekMachine.read s.mem (top+j+i) with
  | none => rw [e] at present;cases present
  | some x => rfl

#print axioms Frame.refl
#print axioms Frame.trans
#print axioms Frame.exit
#print axioms Image.kept
#print axioms Image.word
#print axioms landed
#print axioms projected
end Fastpq.Security.DeployPhysical
