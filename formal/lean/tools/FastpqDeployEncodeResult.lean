import FastpqDeployEncodeCall

/-! The final masked word agrees with BFI, and the four MIR copies
serialize exactly the value packed by the linked return code. -/
namespace Fastpq.Security.DeployEncode
open DecoderRefinement (writeLE)
open ReturnPoint (Words words limbs encoding bfi memory stored)
set_option maxRecDepth 24000
set_option maxHeartbeats 1200000

theorem high (x y : UInt64) :
    (y &&& (0x7fffffffffffffff : UInt64)) ||| (x <<< (63 : UInt64)) = bfi x y := by
  apply UInt64.toNat_inj.mp
  rw [bfi,UInt64.toNat_or,UInt64.toNat_or,Nat.or_comm]

theorem packed (x y : Nat) :
    call x y = some (memory (stored (fun _ => 0) (encoding (words x) (words y))) 512) := by
  rw [call,Wrapper.executed,high]
  rfl

theorem result (x y : Nat) :
    call x y = some (writeLE 32 (y%2^255 + x%2*2^255)) := by
  rw [packed,ReturnPoint.readBack,← ReturnPoint.encoded]
  rfl

#print axioms high
#print axioms packed
#print axioms result
end Fastpq.Security.DeployEncode
