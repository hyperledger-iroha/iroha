import FastpqDeploySpillCodec

/-! Save the four pairs emitted by the update prologue. On return,
obtain new slot values from the supplied memory image, then execute
the four paired loads, stack adjustment and return at the current PC. -/
namespace Fastpq.Security.DeploySpill
open ContextUpdate (Saved CPU Receipt step text)
open NoritoProof (Bytes)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000

def slots (r : CPU) : Option Bytes := do
  let (x24,x23) ← r.spill128
  let (x22,x21) ← r.spill144
  let (x20,x19) ← r.spill160
  let (x29,x30) ← r.spill176
  return encode ⟨x19,x20,x21,x22,x23,x24,x29,x30⟩

private def loads (code : List Nat) (r : CPU) : Nat → Option Receipt
  | 0 => do
    let op ← code[r.pc]?
    guard (op = 0xd65f03c0)
    return ⟨r.sp,r.s,r.mem,r.transfers⟩
  | n+1 => do
    let op ← code[r.pc]?
    let t ← step [] 0 (fun _ => {}) r op
    loads code t n

def resume (code : List Nat) (r : CPU) (raw : Bytes) : Option Receipt := do
  let s ← decode raw
  loads code {r with
    spill128 := some (s.x24,s.x23), spill144 := some (s.x22,s.x21),
    spill160 := some (s.x20,s.x19), spill176 := some (s.x29,s.x30)} 5

theorem resumed (r : CPU) (s : Saved) (pc : r.pc = 77) (sp : r.sp = 0) :
    resume text r (encode s) = some ⟨192,normalize s,r.mem,r.transfers⟩ := by
  cases r
  dsimp only at pc sp
  subst_vars
  rw [resume,roundtrip]
  rfl

#print axioms resumed
end Fastpq.Security.DeploySpill
