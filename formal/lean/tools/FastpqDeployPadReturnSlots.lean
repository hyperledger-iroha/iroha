import FastpqDeployPadReturnWrite
import FastpqDeployPadReturnAccess

/-! Saved pairs in the padding frame. The two live incoming registers
are the caller's result pointer in X21 and the return link in X30. -/
namespace Fastpq.Security.DeployPadReturn

def slots (ptr lr : Nat) : Nat → Option (Nat × Nat) := fun i =>
  if i = 448 then some (0,lr)
  else if i = 432 then some (0,0)
  else if i = 416 then some (0,ptr)
  else if i = 400 then some (0,0)
  else if i = 384 then some (0,0)
  else none

end Fastpq.Security.DeployPadReturn
