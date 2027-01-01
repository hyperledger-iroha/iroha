import FastpqDeployEncodeCode

/-! Run the five generated blocks, with a single byte array for the
four successive writes. Failure of any read, cast or copy, or failure
to reach the return within the fuel bound, yields no normal result. -/
namespace Fastpq.Security.DeployEncode
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open ReturnPoint (Words words limbs)
set_option maxRecDepth 24000
set_option maxHeartbeats 1800000

namespace Wrapper

def finish (s : Store) : Option Bytes := do
  let .wrapped bs := read s 0 | none
  let .point _ := read s 1 | none
  let .uninit := read s 2 | none
  guard ((List.range 53).all fun n =>
    let i := 3+n
    if [13,19,25,31].contains i then
      match read s i with | .unit => true | _ => false
    else match read s i with | .dead => true | _ => false)
  guard (bs.length = 32)
  return bs

def walk (code : List Block) : Nat → Nat → Store → Option Bytes
  | 0,_,_ => none
  | fuel+1,pc,s => do
    let b ← code[pc]?
    let t ← b.body.foldlM op s
    match b.term with
    | .copySlice unit dst src next true =>
      walk code fuel next (← copySlice t unit dst src)
    | .copySlice _ _ _ _ false => none
    | .done => finish t

/-- The four copied words for arbitrary input limbs. The fourth one
uses the low bit of the first limb and the low 63 bits of the last. -/
theorem executed (x y : Words) :
    walk program 5 0 (initial (limbs x ++ limbs y)) =
      some (writeLE 8 y.1.toNat ++ (writeLE 8 y.2.1.toNat ++
        (writeLE 8 y.2.2.1.toNat ++
          writeLE 8 ((y.2.2.2 &&& (0x7fffffffffffffff : UInt64)) ||| (x.1 <<< (63 : UInt64))).toNat))) := by
  rfl

end Wrapper

def call (x y : Nat) : Option Bytes :=
  Wrapper.walk program 5 0 (Wrapper.initial (limbs (words x) ++ limbs (words y)))

#print axioms Wrapper.executed
end Fastpq.Security.DeployEncode
