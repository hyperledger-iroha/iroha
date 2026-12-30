import FastpqDeployOpeningCarry
import FastpqGuardWiring

/-! Two sequences in the deployed strict predicate. The first leaves
the low part of each of two limbs on the stack and the unmasked
values in X24 and X23. The second uses the registers for UBFX and the
spill for LDR. Both sequences operate on a byte-addressed stack. -/
namespace Fastpq.Security.DeployLiftWords
open StrictField (Fp Limbs B)
open GuardInlineOps (Op encode load insert)
open GuardCarry (plus next twice umadd)
open DeployRootNeg (step view bytes)
open DeployOpeningCarry (start finish)
open GuardSave (CPU)
open WideStack (Stack get put)
open DeployWords (strictEntry productEntry)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 22000
set_option maxHeartbeats 440000

abbrev Frame := DeployRootNeg.State
abbrev Registers := Nat → Nat

/-- Additional shifted ADD, logical-mask and bitfield forms. The fallback
checks each other encoding using the existing strict arithmetic decoder. -/
def decode (w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let op ←
    if w/2^21 = 0x8b000000/2^21 && w/1024%64 = 1 then
      some (Op.left d n (w/65536%32))
    else if w/1024 = 0xd37ff800/1024 then some (.lsl d n)
    else if w/1024 = 0x927fc400/1024 then some (.even d n)
    else if w/1024 = 0xd37fc400/1024 then some (.ubfiz d n 50)
    else if w/1024 = 0xd372c800/1024 then some (.ubfx d n)
    else if w/1024 = 0xb37fc400/1024 then some (.bfi d n)
    else DeployRootNeg.decode w
  if encode op = w then some op else none

def a : List Op := [
  .lsr 8 24 50,.lsr 9 27 50,.lsr 10 22 50,.left 10 10 28,.lsr 11 10 51,
  .left 11 11 25,.ubfiz 12 19 50,.lsr 13 11 51,.mov19 14,.umaddl 24 13 14 12,
  .mov19 14,.bfi 8 23,.right 23 8 24 51,.mask 8 24,.str 8 31 40,
  .mask 8 23,.str 8 31 32,.bfi 9 22,.right 8 9 23 51,.str 8 31 48,
  .mask 27 10,.mask 8 11,.stp 8 27 31 1]

def b : List Op := [
  .ldp 8 9 31 58,.ldp 10 11 31 60,.ldr 12 31 496,.lsl 8 8,.lsl 9 9,
  .right 9 9 8 51,.lsr 13 9 51,.left 10 13 10,.lsr 13 10 51,.left 11 13 11,
  .lsr 13 11 51,.left 12 13 12,.even 8 8,.lsr 13 12 51,.umaddl 8 13 14 8,
  .mask 9 9,.right 9 9 8 51,.mask 25 8,.str 26 31 24,.mask 26 9,
  .mask 8 10,.right 19 8 9 51,.mask 22 11,.mask 28 12]

def c : List Op := [
  .ldp 8 9 31 42,.add 8 8 25,.add 9 26 9,.ldp 10 11 31 44,.add 10 19 10,
  .add 11 11 22,.ldr 12 31 368,.add 12 12 28,.right 9 9 8 51,.right 10 10 9 51,
  .right 11 11 10 51,.right 12 12 11 51,.mask 8 8,.lsr 13 12 51,.mov19 14,
  .umaddl 8 13 14 8,.mask 9 9,.right 19 9 8 51,.mask 22 8,.mask 26 10,
  .mask 28 11,.mask 25 12]

def d : List Op := [
  .ubfx 8 24,.ubfx 9 23,.ldr 15 31 48,.lsr 10 15 50,.left 10 10 27,
  .lsr 11 10 51,.ldr 27 31 8,.left 11 11 27,.ubfiz 12 24 50,.lsr 13 11 51,
  .umaddl 12 13 14 12,.bfi 8 23,.right 8 8 12 51,.mask 12 12,.mask 13 8,
  .bfi 9 15,.right 8 9 8 51,.mask 9 10,.stp 12 13 31 42,.mask 10 11,
  .stp 8 9 31 44,.str 10 31 368]

def code (late : Bool) := if late then c ++ d else a ++ b
def atWord (late : Bool) := if late then 254 else 192
def count (late : Bool) := if late then 44 else 47
def words (late : Bool) := (DeployWords.strict.drop (atWord late)).take (count late)

theorem decoded (late : Bool) : (words late).mapM decode = some (code late) := by
  cases late <;> rfl

theorem linked (late : Bool) : words late = (code late).map encode ∧
    (code late).length = count late := by cases late <;> exact ⟨rfl,rfl⟩

def run (late : Bool) (slide : Nat) (s : CPU) : Option CPU := do
  guard (s.pc = slide+strictEntry+4*atWord late ∧ s.pc+4*count late < 2^64 ∧ s.sp+816 < 2^64)
  let ops ← (words late).mapM decode
  return finish s ops.length (ops.foldl (step s.sp) (start s))

def blocks (sp : Nat) (ops : List Op) (f : Frame) := ops.foldl (step sp) f
def mid (late : Bool) (s : CPU) :=
  blocks s.sp (if late then c else a) (start s)
def endFrame (late : Bool) (s : CPU) :=
  blocks s.sp (if late then d else b) (mid late s)
def final (late : Bool) (s : CPU) := finish s (count late) (endFrame late s)

theorem issued (late : Bool) (slide : Nat) (s : CPU)
    (pos : s.pc = slide+strictEntry+4*atWord late) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) :
    run late slide s = some (final late s) := by
  have safe : s.pc+4*count late < 2^64 := by
    unfold strictEntry at pos
    unfold productEntry at valid
    cases late <;> simp only [count,atWord,Bool.false_eq_true,↓reduceIte] at * <;> omega
  unfold run guard
  split
  · simp only [decoded,bind,pure,Option.bind_some,(linked late).2,final,endFrame,mid,blocks]
    cases late <;> simp only [code,↓reduceIte,Bool.false_eq_true,List.foldl_append]
  · rename_i h
    exact False.elim (h ⟨pos,safe,room⟩)

theorem preserved (late : Bool) (s : CPU) :
    (final late s).reg 20 = s.reg 20 ∧
    (final late s).reg 21 = s.reg 21 ∧
    (final late s).reg 29 = s.reg 29 := by
  have same (i : Nat) : ((start s).r i).toUInt64 = s.reg i := by simp [start]
  cases late <;> exact ⟨same 20,same 21,same 29⟩

def field (sp : Nat) (f : Frame) (p : Nat) := load (view sp f) p
def read8 (m : Stack) (p : Nat) := little (get m p 8)
theorem loaded (sp : Nat) (f : Frame) (p : Nat) (x : Fp)
    (h : GuardPre.read f.mem (sp+p) = some x) : field sp f p = x.raw := by
  have eq : field sp f p = GuardConstants.read (get f.mem (sp+p) 40) := by
    simp only [field,load,view,← Nat.add_assoc]
    rfl
  rw [eq]
  simp only [GuardPre.read,GuardPre.parse] at h
  split at h
  · cases h;rfl
  · contradiction

#print axioms linked
#print axioms decoded
#print axioms issued
#print axioms preserved
#print axioms loaded
end Fastpq.Security.DeployLiftWords
