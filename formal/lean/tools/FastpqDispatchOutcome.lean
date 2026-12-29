import FastpqDispatchResult
import FastpqDispatchPanic

/-! The direct lifecycle return and the outer catch result share an epilogue.
The direct callback returns into the meter's output buffer. On the wrapped
path the setter must return and preserve the private spills and output
object. Normal return includes inner validation errors.
A panic takes a distinct arm and saves both words before refusing.
TODO: verify the setter, refusal, drop glue and resume_unwind bodies
and derive the inner enum's layout from the compiler. -/

-- Rust: crates/iroha_core/src/state/trigger_lifecycle.rs::pub(crate) fn with_trigger_lifecycle_origin<
namespace Fastpq.Security.DispatchOutcome
open DispatchUnwind (l out Words)
open DispatchCopy (Bytes word copy byte_copy)
open DispatchNative (Cpu Data put store restore destination)
open DispatchCapture (lifeDirect lifeDirectPC lifeResume lifeResumePC lifeResult lifeResultPC)
open DispatchPanic (niche)
set_option maxHeartbeats 700000
set_option maxRecDepth 12288

/-- The lifecycle prologue saves both pairs before any call. -/
theorem saved {l : Nat} {m y : Data}
    (entry : DispatchCapture.enter (l+608) DispatchCapture.lifeEntry m = some (l,y)) :
    y.slot 576 = m.reg 28 ∧ y.slot 584 = m.reg 27 ∧
    y.slot 592 = m.reg 29 ∧ y.slot 600 = m.reg 30 := by
  let first := DispatchNative.save (store (store m 576 (m.reg 28)) 584 (m.reg 27)) 592
  let z := (DispatchCapture.exec l m.slot (DispatchCapture.lifeEntry.drop 4)
    (put first 29 (l+592))).getD first
  have h : DispatchCapture.enter (l+608) DispatchCapture.lifeEntry m = some (l,z) := by
    have ok : 608 ≤ l+608 := by omega
    have base : l+608-32-576 = l := by omega
    have fp : l+608-32+16 = l+592 := by omega
    unfold DispatchCapture.enter DispatchCapture.lifeEntry
    simp only [guard,ok,↓reduceIte,pure_bind,base,fp]
    rfl
  have eq := (Prod.mk.inj (Option.some.inj (entry.symm.trans h))).2
  rw [eq]
  exact ⟨rfl,rfl,rfl,rfl⟩

/-- ADD SP,#576, LDP X29,X30,[SP,#16], LDP X28,X27,[SP],#32 and RET.
Slot offsets are relative to the lifecycle frame base. SP is absolute. -/
def epilogue (l pc : Nat) (m : Data) : Option Cpu := do
  guard (pc = lifeResultPC+34*4)
  match lifeResult.drop 34 with
  | [0x910903ff,0xa9417bfd,0xa8c26ffc,0xd65f03c0] =>
    let offset := 576
    let pair := restore m (offset+16)
    let z := put (put pair 28 (pair.slot offset)) 27 (pair.slot (offset+8))
    return ⟨z,z.reg 30,l+offset+32⟩
  | _ => none

/-- B from the callback return address, then B back to the shared epilogue.
The destination decoder sign-extends both 26-bit word displacements. -/
def directReturn (l : Nat) (m : Data) : Option Cpu := do
  guard (lifeDirect[11]?.map (· / 2^26) = some 5 ∧ lifeResume[0]?.map (· / 2^26) = some 5)
  let pc ← lifeDirect[11]?.map (destination (lifeDirectPC+44))
  guard (pc = lifeResumePC)
  let target ← lifeResume[0]?.map (destination pc)
  epilogue l target m

/-- On normal callback return, only the four saved words are needed.
All return registers and other slots may vary independently. -/
def Direct (l : Nat) (y : Data) : Prop :=
  ∀ (regs slots : Words), (∀ k, k = 576 ∨ k = 584 ∨ k = 592 ∨ k = 600 → slots k = y.slot k) →
    ∃ z, directReturn l ⟨regs,slots⟩ = some z ∧
      z.pc = y.slot 600 ∧ z.sp = l+608 ∧ z.reg 29 = y.slot 592 ∧ z.reg 30 = y.slot 600 ∧
      z.reg 28 = y.slot 576 ∧ z.reg 27 = y.slot 584 ∧ z.reg 0 = regs 0 ∧ z.reg 1 = regs 1

theorem direct (l : Nat) (y : Data) : Direct l y := by
  intro regs slots kept
  let z := put (put (restore ⟨regs,slots⟩ 592) 28 (slots 576)) 27 (slots 584)
  have lr := kept 600 (by decide)
  refine ⟨⟨z,slots 600,l+608⟩,?_,lr,rfl,kept 592 (by decide),lr,
    kept 576 (by decide),kept 584 (by decide),rfl,rfl⟩
  obtain ⟨first,second⟩ := DispatchCapture.directResume
  unfold directReturn
  rw [first]
  change (lifeResume[0]?.map (destination lifeResumePC)).bind
    (fun pc => epilogue l pc ⟨regs,slots⟩) = _
  rw [second]
  rfl

/-- LDR X9,[SP,#168], zero X8, ADDS X9,X9,#2, CSINC NE and TBNZ.
Only the modular zero case selects the panic payload. -/
def select (v : Bytes) (sp : Nat) : Option Nat := do
  guard (lifeResult.take 4 = [0xf94057e9,0xd2800008,0xb1000929,0x9a9f1508])
  let x8 := if (word v (sp+168)+2) % 2^64 = 0 then 1 else 0
  DispatchCapture.branch lifeResult 4 x8

theorem route (v : Bytes) (sp : Nat) :
    select v sp = some (if word v (sp+168) = niche then 6 else 19) := by
  have width := DispatchCopy.word_lt v (sp+168)
  have z : (word v (sp+168)+2) % 2^64 = 0 ↔ word v (sp+168) = niche := by
    unfold niche
    omega
  unfold select
  by_cases h : word v (sp+168) = niche <;> simp only [z,h,↓reduceIte] <;> rfl

/-- X10, X9 receive the panic payload from offsets 176,184. Both
frame-pointer stores precede the lookup of the trigger state. -/
def stash (sp : Nat) (v : Bytes) (m : Data) : Option Data := do
  guard ((lifeResult.drop 6).take 8 =
    [0xf94027e8,0x381be3bf,0x52800029,0x381bc3a9,0xf9405bea,0xf9405fe9,0xf81a83aa,0xf81b03a9])
  let flags := put (store (put m 8 (m.slot 72)) 526 0) 9 ((lifeResult[8]! >>> 5) % 65536)
  let a := store flags 524 (flags.reg 9 % 256)
  let b := put (put a 10 (word v (sp+176))) 9 (word v (sp+184))
  return store (store b 504 (b.reg 10)) 512 (b.reg 9)

/-- The two external copies on the normal arm are sequenced through
SP+384. Preserve the saved return pointer, frame record and spill map
across both calls. -/
def normal (sp : Nat) (scratch : Nat → Words) (m : Data) (v : Bytes) :
    Option (Cpu × Bytes) := do
  guard (lifeResult[19]? = some 0x381bd3bf ∧ lifeResult[26]? = some 0x94000000 ∧
    lifeResult[30]? = some 0x94000000)
  let a ← DispatchUnwind.run sp (lifeResultPC+80) scratch ((lifeResult.drop 20).take 6)
    ⟨store m 525 0,[]⟩
  let tmp := copy v (a.reg 0) (a.reg 1) (a.reg 2)
  let b ← DispatchCapture.exec sp (scratch 0) ((lifeResult.drop 27).take 3)
    ⟨scratch (lifeResultPC+104),a.slot⟩
  let final := copy tmp (b.reg 0) (b.reg 1) (b.reg 2)
  guard ((lifeResult.drop 31).take 3 = [0x381bd3bf,0x381be3bf,0x14000001])
  let endFrame := store (store ⟨scratch (lifeResultPC+120),b.slot⟩ 525 0) 526 0
  let pc ← lifeResult[33]?.map (destination (lifeResultPC+33*4))
  let z ← epilogue sp pc endFrame
  return (z,final)

def returned (t : Nat) (v : Bytes) :=
  copy (copy v (l t+384) (l t+168) 120) (l t+608+6464) (l t+384) 120

theorem result (t : Nat) (m : Data) (scratch : Nat → Words) (v : Bytes)
    (fp : m.reg 29 = l t+592) (dst : m.slot 64 = l t+608+6464) :
    ∃ g, normal (l t) scratch m v = some (g,returned t v) ∧
      g.pc = m.slot 600 ∧ g.sp = l t+608 ∧ g.reg 29 = m.slot 592 ∧ g.reg 30 = m.slot 600 := by
  let g := (normal (l t) scratch m v).getD (⟨m,0,0⟩,v)
  have ran : normal (l t) scratch m v = some g := rfl
  refine ⟨g.1,?_,rfl,rfl,rfl,rfl⟩
  rw [ran]
  apply congrArg some
  refine Prod.ext rfl ?_
  change copy (copy v (m.reg 29-208) (l t+168) 120) (m.slot 64) (m.reg 29-208) 120 = _
  rw [fp,dst,show l t+592-208 = l t+384 by omega]
  rfl

theorem storage (t : Nat) (v : Bytes) (i : Nat) (bound : i < 120) :
    returned t (DispatchResult.transfer t v) (l t+608+6464+i) = v (out t+i) := by
  unfold returned
  rw [byte_copy _ (l t+608+6464) (l t+384) 120 i (by omega) bound,
      byte_copy _ (l t+384) (l t+168) 120 i (by omega) bound]
  exact DispatchResult.bytes t v i bound

def Verified (t : Nat) (y : Data) : Prop :=
  (∀ (v : Bytes) (scratch : Nat → Words), word v (out t) ≠ niche →
    let moved := DispatchResult.transfer t v
    select moved (l t) = some 19 ∧
    ∃ g dst, normal (l t) scratch y moved = some (g,dst) ∧
      g.pc = y.slot 600 ∧ g.sp = l t+608 ∧ g.reg 29 = y.slot 592 ∧ g.reg 30 = y.slot 600 ∧
      ∀ i, i < 120 → dst (l t+608+6464+i) = v (out t+i)) ∧
  (∀ {m lo hi z mem}, DispatchPanic.Returned t m lo hi z mem →
    select mem (l t) = some 6 ∧
    ∃ g, stash (l t) mem y = some g ∧ g.slot 504 = lo ∧ g.slot 512 = hi ∧
      g.reg 8 = y.slot 72 ∧ g.slot 524 = 1 ∧ g.slot 526 = 0)

theorem verified (t : Nat) (y : Data)
    (fp : y.reg 29 = l t+592) (dst : y.slot 64 = l t+608+6464) : Verified t y := by
  constructor
  · intro v scratch inner
    obtain ⟨g,ran,pc,sp,f,b⟩ := result t y scratch (DispatchResult.transfer t v) fp dst
    exact ⟨by rw [route,DispatchResult.first]; simp [inner],
      g,_,ran,pc,sp,f,b,storage t v⟩
  · intro m lo hi z mem panic
    let x := (stash (l t) mem y).getD y
    have tag : word mem (l t+168) = niche := panic.tag
    exact ⟨by rw [route,tag]; rfl,x,rfl,panic.first,panic.second,rfl,rfl,rfl⟩

#print axioms saved
#print axioms direct
#print axioms route
#print axioms result
#print axioms storage
#print axioms verified

end Fastpq.Security.DispatchOutcome
