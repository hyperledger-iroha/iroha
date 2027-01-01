import FastpqCarriedAdmission

/-! The pending-buffer call lands at the second branch island.
Follow that B, the ADRP/LDR/BR stub, and the already resolved slot.
The destination comes from the slot in this image. -/
namespace Fastpq.Security.PendingCopy.Route
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployBind (Fetched jump)
open DeployFile (instructions)
open DecoderRefinement (little)
set_option maxRecDepth 18000
set_option maxHeartbeats 600000

def indirect (m : Stack) (s pc : Nat) : Option Nat := do
  let stub ← jump m s pc
  ContextStubs.stub stub (← instructions m s stub 3)

def via (m : Stack) (s pc : Nat) : Option Nat := do
  let p ← indirect m s pc
  return little (get m p 8)

variable {disk m : Stack} {s cache h : Nat}

private theorem step {pc w dst : Nat} (h : instructions m s (s+pc) 1 = some [w])
    (safe : pc ≥ 2^28) (op : w/2^26 = 5) (toDst : GuardControl.target pc w = dst) :
    jump m s (s+pc) = some (s+dst) := by
  rw [jump,h]
  simp only [Option.bind_eq_bind,Option.bind_some,op,guard,↓reduceIte,GuardControl.shifted s pc w safe,toDst]
  rfl

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β}
    {out : Option β} (e : x = some y) (rest : f y = out) : x.bind f = out := by
  rw [e]
  exact rest

theorem slot (f : Fetched m s) (page : s%16384 = 0) :
    indirect m s (s+0x10f820a4c) = some (s+0x117e8c4f0) := by
  have branch := step (dst:=0x11209dedc) f.c₁ (by decide) (by decide) (by decide)
  unfold indirect
  refine chain branch ?_
  exact chain f.c₂ (DeployBind.addresses page).2.1

private theorem readAt {pc p t : Nat} (q : DeployBind.via m s pc = some p)
    (r : DeployBind.tail m s pc = some t) : little (get m p 8) = t := by
  rw [DeployBind.tail,q] at r
  exact Option.some.inj r

theorem resolved (ready : DeployAdmission.Ready disk m s cache) :
    little (get m (s+0x117e8c4f0) 8) = ImportLoader.entry cache .copy :=
  readAt ready.1.cSlot ready.1.cTarget

theorem routed (ok : DeployFlow.Normal.HashReturn.check disk = true)
    (img : Image disk m h s) (ready : DeployAdmission.Ready disk m s cache)
    (loc : Locations s cache) :
    via m s (s+0x10f820a4c) = some (ImportLoader.entry cache .copy) := by
  have check := DeployAdmission.base (DeployFlow.Normal.base
    (DeployFlow.Normal.Copy.base (DeployFlow.Normal.HashReturn.base ok).2))
  have code := DeployBind.fetched check img.text loc.page loc.fit
  unfold via
  refine chain (slot code loc.page) ?_
  exact congrArg some (resolved ready)

#print axioms slot
#print axioms resolved
#print axioms routed
end Fastpq.Security.PendingCopy.Route
