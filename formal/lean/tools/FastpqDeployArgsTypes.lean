import FastpqDeployCallerFinish

/-! Capture the three arguments at each arm64 update call, the branch
target and the link that resumes the verifier. -/
namespace Fastpq.Security.DeployArgs
open ScalarMachine (Caller)
open WideStack (sp)
open PlatformBorrow (sigPtr keyPtr msgPtr)
open DeployReloc (entry updateEntry)

structure Args where
  ctx : Nat
  src : Nat
  len : Nat
  target : Nat
  link : Nat
  deriving DecidableEq, Repr

structure Plan where
  first : Args
  second : Args
  third : Args
  deriving DecidableEq, Repr

def expected (a : Caller) (s : Nat) : Plan :=
  ⟨⟨sp a+96,sigPtr a,32,s+updateEntry,s+entry+4*74⟩,
   ⟨sp a+96,keyPtr a,32,s+updateEntry,s+entry+4*78⟩,
   ⟨sp a+96,msgPtr a,(a.reg 3).toNat,s+updateEntry,s+entry+4*82⟩⟩

end Fastpq.Security.DeployArgs
