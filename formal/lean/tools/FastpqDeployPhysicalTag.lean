import FastpqDeployPhysicalFrame

/-! The LDR reads all eight bytes of the decompressor's option tag.
CBZ X8 uses the entire value. Only a nonzero tag makes the next
160 bytes a point. -/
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

open DecoderRefinement (little)
open DeployDalekMachine (size sext)

def tagStep (slide : Nat) (a : CPU) : Option CPU :=
  (fetch a.mem slide a.pc).bind fun w =>
    if w = 0xf94057e8 ∧ a.sp+176 ≤ 2^64 then
      let x := (little (get a.mem (a.sp+168) 8)).toUInt64
      some {a with reg := set a.reg 8 x, pc := a.pc+4}
    else if w >>> 24 = 0xb4 ∧ w%32 = 8 then
      let offset := sext ((w >>> 5)%2^19) 19 * 4
      some {a with pc := (a.pc + (if a.reg 8 = 0 then offset else 4))%size}
    else none

def branch (slide : Nat) (a : CPU) :=
  (tagStep slide a).bind (tagStep slide)

def tested (slide : Nat) (a : CPU) (x : Nat) : CPU :=
  {a with pc := pc slide (if x = 0 then 61 else 34), reg := set a.reg 8 x.toUInt64}

theorem tagged (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (pos : a.pc = pc slide 32) {x : Nat} (bound : x < size)
    (key : little (get a.mem (a.sp+168) 8) = x) :
    branch slide a = some (tested slide a x) ∧ Frame a (tested slide a x) := by
  have nz : x.toUInt64 = 0 ↔ x = 0 := by
    constructor
    · intro e
      have := GuardPowerBytes.repr (n:=x) bound
      rw [e] at this
      exact this.symm
    · rintro rfl;rfl
  have cap : a.sp+176 ≤ 2^64 := by have := h.layout.high;omega
  have first : tagStep slide a =
      some {a with reg := set a.reg 8 x.toUInt64, pc := pc slide 33} := by
    have next : pc slide 32+4 = pc slide 33 := by unfold pc;omega
    rw [tagStep,pos,h.word 32 (by decide),Option.bind_some]
    simp only [show validate[32]! = 0xf94057e8 from rfl,cap,and_self,↓reduceIte,key,next]
  constructor
  · rw [branch,first,Option.bind_some,tagStep]
    simp only [h.word 33 (by decide),Option.bind_some,
      show validate[33]! ≠ 0xf94057e8 by decide, false_and,
      show validate[33]! >>> 24 = 0xb4 from rfl,show validate[33]!%32 = 8 from rfl,
      and_self,↓reduceIte,GuardSave.set,nz,
      show sext ((validate[33]! >>> 5)%2^19) 19 * 4 = 112 from rfl]
    have dest : (pc slide 33 + (if x = 0 then 112 else 4))%size =
        pc slide (if x = 0 then 61 else 34) := by
      have := h.layout.fits
      unfold pc validateEntry size
      split <;> rw [Nat.mod_eq_of_lt (by omega)] <;> omega
    rw [dest];rfl
  · exact ⟨rfl,fun i lo _ => by simp only [tested,GuardSave.set,show i ≠ 8 by omega,↓reduceIte],
      fun _ _ => rfl⟩

theorem selected (h : Image disk sp slide a.mem) (stk : a.sp = sp+816)
    (l : Landed slide 32 a s b) {u : State} (d : DeployDalekCaller.Decoded k u s) :
    branch slide b = some (tested slide b (tag s)) ∧
    Frame a (tested slide b (tag s)) ∧
    (tag s ≠ 0 → get b.mem (b.sp+176) 160 = payload (DeployDalekCalls.decompressed k)) := by
  have img := h.kept stk l.mem
  have low : top ≤ a.sp := by have := h.layout.low; unfold top; omega
  have read : little (get b.mem (b.sp+168) 8) = tag s := by
    rw [l.data,l.stack,projected low 168 8 (by decide)
      ((DeployDalekMemory.ready ..).mp d.done.complete.option),tag,DeployDalekMemory.loadValue]
  obtain ⟨e,f⟩ := tagged img (l.stack.trans stk) l.pc_eq (DeployDalekCopy.tagWidth _) read
  refine ⟨e,l.toFrame.trans f,fun nz => ?_⟩
  rw [l.data,l.stack,projected low 176 160 (by decide)
    ((DeployDalekMemory.ready ..).mp (d.done.complete.status.resolve_left nz).2)]
  exact d.result.point nz

#print axioms tagged
#print axioms selected
end Fastpq.Security.DeployPhysical
