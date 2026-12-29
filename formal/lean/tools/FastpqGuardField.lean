import FastpqGuardConstants
import FastpqGuardCarry
import FastpqGuardCompare

/-! Branches of strict_point, its two root probes and its final
preimage check. Numbers in local names denote offsets above SP. Products, squares,
byte conversions and comparisons run their instruction projections.
TODO: derive every field-call argument and return from one byte-level frame. -/
namespace Fastpq.Security.GuardField
open StrictField (Fp)
open GuardCarry (add sub double)
local notation "mul" => GuardProduct.run
open GuardCompare (run)
open GuardConstants (unit zero curve slope difference coefficient correction negative)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def once (z : Fp) := GuardSquare.run z 1
theorem once_eq (z : Fp) : once z = FiatPoint.sq z := GuardSquare.once_eq z

/-- Words 39 and 88 branch to different successful stores. Both set
the option tag at 102. Failure skips the value store. -/
def probe (z : Fp) : Option Fp :=
  let s40 := GuardPower.run z
  let s0 := mul s40 z
  let s40 := once s0
  if run s40 z then some s0
  else if run s40 (GuardCarry.neg z) then some (mul s0 correction)
  else none

theorem probe_eq (z : Fp) : probe z = FiatPoint.sqrt z := by
  simp only [probe,FiatPoint.sqrt,GuardPower.correct,GuardProduct.correct,once_eq,GuardCompare.correct,
    GuardCarry.neg_eq,GuardConstants.correction_eq]

def finalTest (up wp e : Fp) : Bool :=
  let s120 := add up (once (double e))
  let s40 := mul up wp
  let s80 := mul (mul slope e) s120
  let s0 := sub s40 s80
  let s80 := once (mul s0 s120)
  let s40 := mul s80 s120
  let s80 := GuardPower.run s40
  run (mul (once s80) s40) unit

theorem final_eq (up wp e : Fp) : finalTest up wp e = FiatPoint.preimage up wp e := by
  simp only [finalTest,FiatPoint.preimage,GuardPower.correct,GuardProduct.correct,once_eq,GuardCompare.correct,
    GuardCarry.add_eq,GuardCarry.sub_eq,GuardCarry.double_eq,GuardConstants.slope_eq,GuardConstants.unit_eq]

/-- The first CBZ and the second TBZ inspect the same output slot.
A failed first probe returns before the second input product. -/
def continueAt (u e : Fp) (first : Option Fp) (second : Unit → Option Fp) :=
  match first with
  | none => false
  | some ru =>
    match second () with
    | none => false
    | some s256 =>
      let twice := double e
      let s304 := mul coefficient (once e)
      let sum := add (double u) s304
      let s304 := double twice
      let s400 := mul s304 s256
      finalTest (sub sum s400) (double ru) e

theorem continue_eq (u e : Fp) (first : Option Fp) (second : Unit → Option Fp) :
    continueAt u e first second = FiatPoint.candidate u e first second := by
  cases first with
  | none => rfl
  | some ru =>
    simp only [continueAt,FiatPoint.candidate]
    cases second () with
    | none => rfl
    | some rp =>
      simp only [final_eq,GuardProduct.correct,once_eq,GuardCarry.add_eq,GuardCarry.sub_eq,
        GuardCarry.double_eq,GuardConstants.coeff_eq]

def member (s56 : Fp) :=
  let s96 := once s56
  let s136 := sub unit s96
  let s176 := add unit (mul curve s96)
  if run s136 zero then false else
  if run s56 zero then false else
  let s216 := sub unit s56
  let u := mul difference s136
  continueAt u s216 (probe u) (fun _ => probe (mul negative s176))

private theorem eitherZero (a b t : Bool) :
    (if a then false else if b then false else t) = (if a || b then false else t) := by
  cases a <;> cases b <;> rfl

theorem member_eq (y : Fp) : member y = FiatPoint.member y := by
  simp only [member,FiatPoint.member,GuardProduct.correct,once_eq,GuardCompare.correct,GuardConstants.zero_eq,
    GuardCarry.add_eq,GuardCarry.sub_eq,GuardConstants.unit_eq,GuardConstants.curve_eq,GuardConstants.diff_eq,
    GuardConstants.neg_eq,continue_eq,probe_eq,FiatPoint.roots,eitherZero]

end Fastpq.Security.GuardField
