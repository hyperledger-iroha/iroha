import FastpqDeployLiftInputs

/-! Five instruction ranges inside the deployed strict lift. X29 is
relative to SP while executing each local range. No other register
is rebased. All stores use absolute byte addresses. -/
namespace Fastpq.Security.DeployLiftCode
open StrictField (B Fp Limbs)
open GuardSave (CPU)
open GuardCarry (next)
open GuardInlineOps (Op encode)
open DeployWords (strictEntry productEntry)
open DeployRootNeg (State view bytes)
open WideStack (Stack get put)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 440000

inductive Site where
  | up | root | copy | sum | diff
  deriving DecidableEq, Repr

def index : Site → Nat
  | .up => 302 | .root => 337 | .copy => 364 | .sum => 374 | .diff => 413

def count : Site → Nat
  | .up => 35 | .root => 27 | .copy => 6 | .sum => 26 | .diff => 35

def dest : Site → Nat
  | .up => 384 | .root => 424 | .copy => 336 | .sum => 624 | .diff => 504

def folded : List Op := [
  .mask 8 8,.lsr 13 12 51,.umaddl 8 13 28 8,.mask 9 9,.right 9 9 8 51,
  .mask 8 8,.mask 13 9,.mask 10 10,.right 9 10 9 51,.mask 10 11]

def front : Site → List Op
  | .up => [
    .ldp 8 9 29 106,.add 10 22 21,.sub 8 10 8,.mask 10 19,.sub 9 10 9,
    .right 9 9 8 51,.ldp 10 11 29 108,.sub 11 28 11,.movTop 23,.add 9 9 23,
    .right 12 26 19 51,.sub 10 12 10,.right 10 10 9 51,.add 10 10 23,
    .right 11 11 10 51,.ldur 12 29 144,.sub 12 25 12,.add 11 11 23,
    .right 12 12 11 51,.add 12 12 23,.mask 8 8,.lsr 13 12 51,.mov19 14,
    .umaddl 8 13 14 8,.mask 9 9,.right 9 9 8 51,.mask 19 8,.mask 22 9,
    .mask 8 10,.right 25 8 9 51,.mask 26 11,.mask 24 12]
  | .root => [
    .ldp 9 8 31 7,.lsl 8 8,.lsl 9 9,.right 9 9 8 51,.lsr 10 9 51,
    .ldp 11 12 31 9,.left 10 10 11,.lsr 11 10 51,.left 11 11 12,.lsr 12 11 51,
    .ldr 13 31 24,.left 12 12 13,.even 8 8,.lsr 13 12 51,.umaddl 8 13 14 8,
    .mov19 28,.mask 9 9,.right 9 9 8 51,.mask 8 8,.mask 13 9]
  | .copy => [.ldp 8 9 31 4]
  | .sum => [
    .ldp 8 9 29 101,.add 8 8 19,.add 9 9 22,.ldp 10 11 29 103,.add 10 10 25,
    .add 11 11 26,.ldur 12 29 184,.add 12 12 24,.right 9 9 8 51,
    .right 10 10 9 51,.right 11 11 10 51,.right 12 12 11 51] ++ folded
  | .diff => [
    .ldp 8 9 29 96,.ldp 10 11 29 101,.add 8 8 21,.sub 8 8 10,.sub 9 9 11,
    .right 9 9 8 51,.ldp 10 11 29 98,.ldp 12 13 29 103,.sub 10 10 12,
    .add 9 9 23,.right 10 10 9 51,.sub 11 11 13,.add 10 10 23,
    .right 11 11 10 51,.ldur 12 29 224,.ldur 13 29 184,.sub 12 12 13,
    .add 11 11 23,.right 12 12 11 51,.add 12 12 23] ++ folded

def back : Site → List Op
  | .up => [.stp 19 22 31 48,.stp 25 26 31 50,.str 24 31 416]
  | .root => [.stp 8 13 31 53,.mask 8 10,.right 8 8 9 51,.mask 9 11,
      .stp 8 9 31 55,.mask 8 12,.str 8 31 456]
  | .copy => [.stp 9 8 31 42,.ldr 9 31 48,.ldr 8 31 16,.stp 9 8 31 44,.str 27 31 368]
  | .sum => [.stp 8 13 29 106,.mask 8 12,.stp 9 10 29 108,.stur 8 29 144]
  | .diff => [.stp 8 13 31 63,.mask 8 12,.str 9 31 520,.str 10 31 528,.str 8 31 536]

def code (k : Site) := front k ++ back k
def words (k : Site) := (DeployWords.strict.drop (index k)).take (count k)

/-- The unscaled forms here have negative offsets. Re-encoding excludes
pre/post-indexed variants, shifted forms with other counts and bad masks. -/
def decode (w : Nat) : Option Op := do
  let d := w%32
  let n := w/32%32
  let m := w/65536%32
  let op ←
    if w/2^21 = 0xf8400000/2^21 ∧ 256 ≤ w/4096%512 then
      some (Op.ldur d n (512-w/4096%512))
    else if w/2^21 = 0xf8000000/2^21 ∧ 256 ≤ w/4096%512 then
      some (.stur d n (512-w/4096%512))
    else if w/1024 = 0xd37ff800/1024 then some (.lsl d n)
    else if w/1024 = 0x927fc400/1024 then some (.even d n)
    else if w/2^21 = 0x8b000000/2^21 ∧ w/1024%64 = 1 then some (.left d n m)
    else DeployRootNeg.decode w
  if encode op = w then some op else none

theorem decoded (k : Site) : (words k).mapM decode = some (code k) := by
  cases k <;> rfl

theorem linked (k : Site) : words k = (code k).map encode ∧ (code k).length = count k := by
  cases k <;> exact ⟨rfl,rfl⟩

def step (sp : Nat) (u : State) (o : Op) : State :=
  match o with
  | .stur d n i =>
    ⟨u.r,put u.mem (sp+(GuardInlineOps.addr (view sp u) n-i)) (writeLE 8 (u.r d))⟩
  | _ => DeployRootNeg.step sp u o

def start (s : CPU) : State :=
  ⟨fun i => if i = 29 then (s.reg i).toNat-s.sp else (s.reg i).toNat,s.mem⟩

def finish (s : CPU) (n : Nat) (u : State) : CPU :=
  ⟨s.sp,s.pc+4*n,fun i => (if i = 29 then s.sp+u.r i else u.r i).toUInt64,u.mem⟩

def run (k : Site) (slide : Nat) (s : CPU) : Option CPU := do
  guard (s.pc = slide+strictEntry+4*index k ∧ s.pc+4*count k < 2^64 ∧
    s.sp+816 < 2^64 ∧ (s.reg 29).toNat = s.sp+800)
  let ops ← (words k).mapM decode
  return finish s ops.length (ops.foldl (step s.sp) (start s))

def result (k : Site) (s : CPU) :=
  finish s (count k) ((code k).foldl (step s.sp) (start s))

def entry (s : CPU) := view s.sp (start s)
def prefixRun (k : Site) (q : GuardInlineOps.State) := GuardInlineOps.run q (front k)
def slots (k : Site) (v : GuardInlineOps.State) : Limbs :=
  match k with
  | .up => ⟨v.r 19,v.r 22,v.r 25,v.r 26,v.r 24⟩
  | .root => ⟨v.r 8,v.r 13,next (v.r 10%B) (v.r 9),v.r 11%B,v.r 12%B⟩
  | .copy => ⟨v.r 9,v.r 8,v.mem 48,v.mem 16,v.r 27⟩
  | .sum | .diff => ⟨v.r 8,v.r 13,v.r 9,v.r 10,v.r 12%B⟩

def readonly : Op → Bool
  | .stp .. | .str .. | .stur .. => false
  | _ => true

theorem readOnly (k : Site) : (front k).all readonly = true := by cases k <;> rfl

private theorem advance (sp : Nat) (u : State) (o : Op) (h : readonly o = true) :
    view sp (step sp u o) = GuardInlineOps.step (view sp u) o ∧ (step sp u o).mem = u.mem := by
  cases o
  case stp => cases h
  case str => cases h
  case stur => cases h
  all_goals exact ⟨rfl,rfl⟩

theorem advanceAll (sp : Nat) (u : State) (ops : List Op) (h : ops.all readonly = true) :
    let t := ops.foldl (step sp) u
    view sp t = GuardInlineOps.run (view sp u) ops ∧ t.mem = u.mem := by
  induction ops generalizing u with
  | nil => exact ⟨rfl,rfl⟩
  | cons o os ih =>
    simp only [List.all_cons,Bool.and_eq_true] at h
    obtain ⟨a,b⟩ := advance sp u o h.1
    obtain ⟨c,d⟩ := ih (step sp u o) h.2
    rw [a] at c
    exact ⟨c,d.trans b⟩

theorem issued (k : Site) (slide : Nat) (s : CPU)
    (pos : s.pc = slide+strictEntry+4*index k) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64) :
    run k slide s = some (result k s) := by
  have safe : s.pc+4*count k < 2^64 := by
    unfold strictEntry at pos
    unfold productEntry at valid
    cases k <;> simp only [index,count] at * <;> omega
  have live : (s.reg 29).toNat = s.sp+800 := by rw [fp];exact GuardPowerBytes.repr (by omega)
  unfold run guard
  split
  · simp only [decoded,bind,pure,Option.bind_some,(linked k).2,result]
  · rename_i h
    exact False.elim (h ⟨pos,safe,room,live⟩)

#print axioms decoded
#print axioms linked
#print axioms readOnly
#print axioms advanceAll
#print axioms issued
end Fastpq.Security.DeployLiftCode
