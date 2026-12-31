import FastpqDeployCallerDecode
import FastpqDeployTapeDigits

/-! Execute the verifier's context copy and length encoding on a local
stack. The address of the frame is used for pointer results. Data accesses
are SP-relative. Only carry is live between the two adding instructions.
The branch terminates this straight-line fragment. -/
namespace Fastpq.Security.DeployCaller
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)
set_option maxRecDepth 18000
set_option maxHeartbeats 900000

structure State where
  mem : Stack
  x : Nat → Nat
  q : Nat → Bytes
  carry : Nat

def set (f : Nat → α) (d : Nat) (v : α) := fun i => if i = d then v else f i

def State.withX (t : State) (d value : Nat) := {t with x := set t.x d value}

def rev64 (n : Nat) := little (writeLE 8 n).reverse

theorem rev_bytes (n : Nat) : writeLE 8 (rev64 n) = (writeLE 8 n).reverse := by
  have eq := DeployTapeDigits.restore (writeLE 8 n).reverse
  rw [List.length_reverse,CompactFields.width] at eq
  exact eq

/-- Paired loads use the same pre-state for both reads. Only ADD
immediate has SP as an integer source in this fragment. -/
def step (base pc : Nat) (t : State) : Op → State
  | .ldrQ d p => {t with q := set t.q d (get t.mem p 16)}
  | .strQ d p => {t with mem := put t.mem p (t.q d)}
  | .ldpQ d e p => {t with q := set (set t.q d (get t.mem p 16)) e (get t.mem (p+16) 16)}
  | .stpQ d e p => {t with mem := put t.mem p (t.q d ++ t.q e)}
  | .ldpX d e p =>
    {t with x := set (set t.x d (little (get t.mem p 8))) e (little (get t.mem (p+8) 8))}
  | .stpX d e p => {t with mem := put t.mem p (writeLE 8 (t.x d) ++ writeLE 8 (t.x e))}
  | .add d n imm => t.withX d (((if n = 31 then base else t.x n) + imm) % 2^64)
  | .lsr d n shift => t.withX d (t.x n / 2^shift)
  | .lsl d n shift => t.withX d (t.x n * 2^shift % 2^64)
  | .adds d n m shift =>
    let total := t.x n + (t.x m * 2^shift % 2^64)
    {t with x := set t.x d (total % 2^64), carry := total / 2^64}
  | .adc d n m => t.withX d ((t.x n + t.x m + t.carry) % 2^64)
  | .rev d n => t.withX d (rev64 (t.x n))
  | .mov d imm => t.withX d imm
  | .bl _ => t.withX 30 (pc+4)

/-- Stop at the branch with its target and link. Require the decoded
stream to end exactly at this transfer of control. -/
def run (base : Nat) : Nat → State → List Op → Option (Nat × State)
  | _, _, [] => none
  | pc, t, (.bl delta)::ops =>
      if ops.isEmpty then some (pc+delta,step base pc t (.bl delta)) else none
  | pc, t, op::ops => run base (pc+4) (step base pc t op) ops

#print axioms rev_bytes
end Fastpq.Security.DeployCaller
