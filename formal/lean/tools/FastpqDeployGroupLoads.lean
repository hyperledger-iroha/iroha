import FastpqDeployGroupField

/-! The four LDPs in each final product read the low halves of X23 and
X24, then the high halves in reverse order. The arithmetic between loads
uses registers. Only the ordered memory accesses are modeled here. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open GroupScan (Field)
open PlatformProcess (allow bytes)
open ChallengeStack (word)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

/-- Select every offset-mode 64-bit LDP by bits 31–22 and retain each
full instruction word and verifier index in execution order. -/
theorem loadInputs_words {ws : List Nat}
    (code : (ws.drop 2126).take 206 = GroupSites.finish) :
    (((ws.drop 2126).take 206).zipIdx 2371).filter
        (fun wi => wi.1 / 2^22 == 0xa9400000 / 2^22) =
      [(0xa94012e3,2374),(0xa9402307,2375),(0xa9412b09,2381),(0xa9411ae5,2389),
       (0xa94012e3,2477),(0xa9402307,2478),(0xa9412b09,2484),(0xa9411ae5,2492)] := by
  rw [code]
  decide +kernel

def inputPair (m : Process) (p : Nat) : Option GroupScan.Pair := do
  guard (allow m false p 16)
  return ((word (bytes m) p).toNat,(word (bytes m) (p+8)).toNat)

def loadInputs (m : Process) (x r : Nat) : Option (Field × Field) := do
  let x3_4 ← inputPair m x
  let x7_8 ← inputPair m r
  let x9_10 ← inputPair m (r+16)
  let x5_6 ← inputPair m (x+16)
  return ((x3_4,x5_6),(x7_8,x9_10))

private theorem halves {m : Process} {p : Nat} {f : Field} (ok : getField m p = some f) :
    inputPair m p = some f.1 ∧ inputPair m (p+16) = some f.2 := by
  cases lo : allow m false p 16 <;> cases hi : allow m false (p+16) 16 <;>
    simp only [getField,guard,lo,hi,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some] at ok <;> try contradiction
  rw [← Option.some.inj ok]
  simp only [inputPair,guard,lo,hi,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
    Option.bind_some]
  constructor <;> trivial

theorem loadInputs_eq {m : Process} {x r : Nat} {a b : Field}
    (hx : getField m x = some a) (hr : getField m r = some b) :
    loadInputs m x r = some (a,b) := by
  obtain ⟨xlo,xhi⟩ := halves hx
  obtain ⟨rlo,rhi⟩ := halves hr
  simp only [loadInputs,xlo,rlo,rhi,xhi,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

#print axioms loadInputs_words
#print axioms loadInputs_eq
end Fastpq.Security.DeployGroup
