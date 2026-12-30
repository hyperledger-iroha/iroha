import FastpqDeployGuardWords
import FastpqGuardPowerDecode

/-! Decode the measured deployment at its preferred address and at every
slide preserving the instruction and branch ranges. Entry, return and both
field callees are compared with their unchanged release projections. -/
namespace Fastpq.Security.DeployPowerDecode
open GuardPowerDecode (targetAt offset relative call invoked instruction stepAt step_fields
  walk decodeAt covered Trace)
open GuardPower (Op)
set_option maxRecDepth 32768
set_option maxHeartbeats 2500000

/-- The signed BL displacement is unchanged when the source and destination
move together. Both the link PC and the destination remain in range. -/
theorem target_slide {base i w dest : Nat} (slide : Nat)
    (ok : targetAt base i w = some dest)
    (pc : slide + base + 4*i + 4 < 2^64) (dst : slide + dest < 2^64) :
    targetAt (slide+base) i w = some (slide+dest) := by
  obtain ⟨op,_,_,eq⟩ := relative ok
  have off : offset (slide+base+4*i) (w % 2^26) (2^26) 4 = some (slide+dest) := by
    unfold offset
    change (if (if w % 2^26 < 2^25 then 0 else 2^28) ≤ slide+base+4*i+w%2^26*4
            then some (slide+base+4*i+w%2^26*4-(if w % 2^26 < 2^25 then 0 else 2^28))
            else none) = some (slide+dest)
    generalize (if w % 2^26 < 2^25 then 0 else 2^28) = delta at eq ⊢
    split
    · rw [Option.some.injEq]; omega
    · omega
  simp [targetAt,guard,op,pc,off,dst]

private theorem instruction_slide {base sq mul i n : Nat} {ws : List Nat} {op : Op}
    (slide : Nat) (ok : instruction base sq mul i ws = some (op,n))
    (pc : slide+base+4*(i+3)+4 < 2^64)
    (hs : slide+sq < 2^64) (hm : slide+mul < 2^64) :
    instruction (slide+base) (slide+sq) (slide+mul) i ws = some (op,n) := by
  match ws with
  | [] | [_] | [_,_] | [_,_,_] => contradiction
  | a::b::c::d::rest =>
    by_cases vector : a/2^22 = 0x2b5 ∨ a/2^21 = 0x1e6
    · simp [instruction,vector] at ok ⊢
      exact ok
    · simp [instruction,vector] at ok
      obtain ⟨dest,bl,ok⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨o,action,ok⟩ := Option.bind_eq_some_iff.mp ok
      cases ok
      have dst : slide+dest < 2^64 := by
        have setup := invoked action
        cases op with
        | copy x => exact False.elim setup
        | sq d x n => exact setup.1.symm ▸ hs
        | mul d x y => exact setup.1.symm ▸ hm
      have same : call (slide+sq) (slide+mul) (slide+dest) a b c = call sq mul dest a b c := by
        simp only [call,Nat.add_left_cancel_iff]
      simp [instruction,vector,target_slide slide bl pc dst,same,action]

theorem step_slide {base sq mul i n : Nat} {ws : List Nat} {op : Op}
    (slide : Nat) (ok : stepAt base sq mul i ws = some (op,n))
    (endPC : slide+base+4*(i+ws.length) < 2^64)
    (hs : slide+sq < 2^64) (hm : slide+mul < 2^64) :
    stepAt (slide+base) (slide+sq) (slide+mul) i ws = some (op,n) := by
  obtain ⟨neq,inst,safe,size,fit⟩ := step_fields ok
  have new := instruction_slide slide inst (by omega) hs hm
  simp [stepAt,guard,neq,new,safe,size,fit]

/-- A successful walk over a fixed instruction image has the same operations,
indices and consumed widths under any common in-range slide. -/
theorem walk_slide {base sq mul fuel i : Nat} {ws : List Nat} {ops : List Op}
    (slide : Nat) (ok : walk base sq mul fuel i ws = some ops)
    (endPC : slide+base+4*(i+ws.length) < 2^64)
    (hs : slide+sq < 2^64) (hm : slide+mul < 2^64) :
    walk (slide+base) (slide+sq) (slide+mul) fuel i ws = some ops := by
  induction fuel generalizing i ws ops with
  | zero =>
    cases ws <;> rw [walk] at ok ⊢ <;> exact ok
  | succ n ih =>
    cases ws with
    | nil => rw [walk] at ok ⊢; exact ok
    | cons w ws =>
      rw [walk] at ok ⊢
      obtain ⟨⟨op,k⟩,first,rest⟩ := Option.bind_eq_some_iff.mp ok
      obtain ⟨tail,next,eq⟩ := Option.bind_eq_some_iff.mp rest
      have fit := (step_fields first).2.2.2.2
      have shifted := step_slide slide first endPC hs hm
      have suffix := ih next (by rw [List.length_drop]; omega)
      exact Option.bind_eq_some_iff.mpr ⟨(op,k),shifted,Option.bind_eq_some_iff.mpr ⟨tail,suffix,eq⟩⟩

theorem width : DeployWords.pow58.length = 130 := rfl
theorem opening : DeployWords.pow58.take 8 = GuardText.pow58.take 8 := rfl
theorem closing : DeployWords.pow58.drop 125 = GuardText.pow58.drop 125 := rfl
theorem square : DeployWords.squareN = GuardText.squareN := rfl
theorem product : DeployWords.product = GuardText.product := rfl

theorem pinned : decodeAt DeployWords.pow58Entry DeployWords.squareNEntry DeployWords.productEntry
    ((DeployWords.pow58.drop 8).take 117) = some GuardPower.body := by
  rfl

theorem decoded (slide : Nat) (valid : slide+DeployWords.productEntry+520 < 2^64) :
    decodeAt (slide+DeployWords.pow58Entry) (slide+DeployWords.squareNEntry)
      (slide+DeployWords.productEntry) ((DeployWords.pow58.drop 8).take 117) =
      some GuardPower.body := by
  unfold DeployWords.productEntry at valid
  apply walk_slide slide pinned
  · rw [List.length_take,List.length_drop,width]
    unfold DeployWords.pow58Entry
    omega
  · unfold DeployWords.squareNEntry
    omega
  · unfold DeployWords.productEntry
    omega

theorem trace (slide : Nat) (valid : slide+DeployWords.productEntry+520 < 2^64) :
    Trace (slide+DeployWords.pow58Entry) (slide+DeployWords.squareNEntry)
      (slide+DeployWords.productEntry) 8 ((DeployWords.pow58.drop 8).take 117)
      GuardPower.body 125 := covered (decoded slide valid)

#print axioms target_slide
#print axioms step_slide
#print axioms walk_slide
#print axioms width
#print axioms opening
#print axioms closing
#print axioms square
#print axioms product
#print axioms pinned
#print axioms decoded
#print axioms trace
end Fastpq.Security.DeployPowerDecode
