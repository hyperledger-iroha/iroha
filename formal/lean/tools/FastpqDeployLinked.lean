import FastpqDeployNativeCredit

/-! The stripped arm64 deploy image at e3ab3bf1dc1a.
Reproduce the constants below from the pinned executable with
checks/credit/ordered/linked/extract.py. We decode the five relocated
BLs and both branch islands before using the object decoders.
PCs in the normalized decoder are relative to the object's text.
The arithmetic uses mathematical addresses with a common load slide.

TODO: derive the actual mapped bytes, validity of the loaded addresses,
dynamic binding, intervening register states and callee contracts. -/

namespace Fastpq.Security.DeployLinked

def cursor : List (Nat × List Nat) := [
  (0x10601c510, [0x91404c29, 0x910e8134, 0xf9414297]),
  (0x10601c64c, [0xf940147c]),
  (0x10601c6c0, [0xf9000bfc]),
  (0x10601c6d4, [0x9102e3e8]),
  (0x10601c6e4, [0x97b60b69, 0x394467ea, 0xa94bdbe9, 0xf94067e8, 0xf90017e8]),
  (0x10601c804, [0x91401ffa, 0x911b835a]),
  (0x10601cb7c, [0x9102e3e8, 0xf94027e9, 0x91004120, 0x91401fe3, 0x91244063, 0x9108a145,
     0xaa1603e1, 0xf94017e2, 0xf9400be9, 0xd63f0120]),
  (0x10601cba4, [0xa94bd7f9, 0xa94cabeb, 0xf9406ffb, 0x394483e8, 0x39088348, 0x3cce03e0,
     0x9102e3e8, 0x3cc38101, 0xad0f0740, 0x3cc48100, 0x3cc58101, 0xad100740,
     0x394487ec, 0xb846a108, 0x79424fe9, 0x7903bb49, 0xb901db48, 0xb100073f,
     0x540006e0, 0x9102e3e8, 0x91401fe9, 0x911b8129, 0x9101c120, 0x9101c101,
     0x52802d02, 0xaa0a03f8, 0xaa0b03fc, 0xb90053ec, 0x946fd526, 0xad4f0740,
     0x3c828340, 0x3c838341, 0xad500740, 0x3c848340, 0xf93b7bfc, 0xf93b7ff8,
     0xf93b83fb, 0x39488348, 0x91401fe9, 0x910f4129, 0x390de128, 0x3c858341,
     0xb94053e8, 0x3901a748, 0xb941db48, 0x7943bb49, 0x7900df49, 0xb806a348,
     0xf93b77f5, 0xf93b73f9, 0xf97c57e8, 0xf94017e9, 0xeb09011f, 0x54000481,
     0x910006e8, 0xf9014288])]

def credit : List (Nat × List Nat) := [
  (0x1074aa3a4, [0xaa0003f3]),
  (0x1074aa684, [0x910083e8, 0xaa1503e0, 0x963cca9b]),
  (0x1074aa690, [0xa94227ea, 0xf9401be8, 0xb100055f, 0x54000860]),
  (0x1074aa7a8, [0x9112c3ea, 0xa90123e9, 0x3cc38300, 0x3d812fe0, 0xf9402719, 0x3dc01700,
     0x3c818140, 0xad4006e0, 0xad1187e0, 0xf94012e8, 0xf9012be8, 0xf90263f9,
     0x910083e8, 0x9112c3e2, 0x9108c3e3, 0x910043e5, 0xaa1403e0, 0xaa1603e1,
     0xaa1503e4, 0x9633ba40]),
  (0x1074aaaec, [0x91008260, 0x910aa3e1, 0x52804102, 0x941d9d6d]),
  (0x1074aaafc, [0xa94127e8, 0xa900527a, 0xa9015676, 0xf9011668, 0xf9011a69, 0x39095e7c])]

def islandOne : Nat × Nat := (0x107c120ac, 0x15f03a68)
def islandTwo : Nat × Nat := (0x10f820a4c, 0x14a1f524)

end Fastpq.Security.DeployLinked

namespace Fastpq.Security.DeployLinked
set_option maxHeartbeats 750000
set_option maxRecDepth 8192

abbrev Windows := List (Nat × List Nat)

/-- The signed 26-bit immediate is in instruction units. -/
def target (pc word : Nat) : Int :=
  let n : Nat := word % 2^26
  (pc : Int) + 4 * (if n < 2^25 then (n : Int) else (n : Int) - 2^26)

def calls (pc : Nat) : List Nat → List (Nat × Int)
  | [] => []
  | w :: rest =>
    if w / 2^26 = 37 then (pc, target pc w) :: calls (pc+4) rest
    else calls (pc+4) rest

def branches (xs : Windows) := xs.flatMap fun z => calls z.1 z.2

theorem destinations :
    branches cursor = [(0x10601c6e4,0x104d9f488),(0x10601cc14,0x107c120ac)] ∧
    branches credit = [(0x1074aa68c,0x1003dd0f8),(0x1074aa7f4,0x1001990f4),
      (0x1074aaaf8,0x107c120ac)] := by decide +kernel

theorem slide (pc w s : Nat) :
    target (pc+s) w = target pc w + (s : Int) := by
  dsimp only [target]
  omega

/-- The calls share the same two unconditional branches to the import
stub. A B, unlike a BL, does not replace the link register. -/
theorem islands (s : Nat) :
    islandOne.1 = 0x107c120ac ∧ islandOne.2 / 2^26 = 5 ∧ islandTwo.2 / 2^26 = 5 ∧
    target (islandOne.1+s) islandOne.2 = (islandTwo.1 : Int) + s ∧
    target (islandTwo.1+s) islandTwo.2 = 0x11209dedc + (s : Int) := by
  rw [slide,slide]
  have one : target islandOne.1 islandOne.2 = (islandTwo.1 : Int) := by decide
  have two : target islandTwo.1 islandTwo.2 = 0x11209dedc := by decide
  exact ⟨rfl,by decide,by decide,congrArg (· + (s : Int)) one,congrArg (· + (s : Int)) two⟩

def normalize (linked object : Nat) (xs : Windows) : Windows :=
  xs.map fun z =>
    (object + (z.1-linked), z.2.map fun w => if w / 2^26 = 37 then 0x94000000 else w)

def atCursor := normalize 0x10601c4b4 0x12d8f4 cursor
def atCredit := normalize 0x1074aa378 0x146538 credit

theorem normalized : atCursor = DeployNativeCursor.windows ∧
    atCredit = DeployNativeCredit.windows := by decide +kernel

theorem traces : DeployNativeCursor.trace atCursor = some DeployNativeCursor.expected ∧
    DeployNativeCredit.traceCredit atCredit = some DeployNativeCredit.summary := by
  rw [normalized.1,normalized.2]
  exact ⟨DeployNativeCursor.decoded,DeployNativeCredit.decoded⟩

open DeployNativeCursor in
theorem store {c o r s slot} (normal : DeployDurable.Normal c o r s slot)
    (m : View) (rep : Represents m o) (ready : DeployRecover.Ready o)
    (done : o.verifyReturned = true) (position : o.cursor < o.count) (bound : o.count < 2^64) :
    (trace atCursor).bind (resolve m) = some (.write 79392 8 (o.cursor+1)) ↔
    DeployGate.Passed (DeployArtifact.pass (DeployBinding.frame c o)) DeployGate.checks ∧
    DeployContext.read64 (DeployArtifact.result (DeployBinding.frame c o)) 456 =
      DeployContext.read64 o.record 16 := by
  rw [normalized.1]
  exact exactStore normal m rep ready done position bound

#print axioms destinations
#print axioms slide
#print axioms islands
#print axioms normalized
#print axioms traces
#print axioms store
end Fastpq.Security.DeployLinked
