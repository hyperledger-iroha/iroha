import FastpqDeployWideFetch

/-! A64 explicit transfers in the two deployed slices. Keep the whole
branches, exception generation and system major class out of fallthrough.
Reject unsupported encodings there, including indirect calls, indirect
jumps, and returns other than RET X30. This concerns explicit control
transfers. Synchronous faults and asynchronous exceptions are separate. -/
namespace Fastpq.Security.DeployEdges
set_option maxRecDepth 36000
set_option maxHeartbeats 2400000

inductive Region where | verifier | update
  deriving DecidableEq, Repr

def Region.start : Region → Nat
  | .verifier => DeployReloc.entry
  | .update => DeployReloc.updateEntry

def Region.words : Region → List Nat
  | .verifier => DeployReloc.body
  | .update => DeployReloc.update

def Region.count : Region → Nat
  | .verifier => 5822
  | .update => 93

def Region.pc (r : Region) (s i : Nat) := s + (r.start + 4*i)

theorem size (r : Region) : r.words.length = r.count := by
  cases r
  · exact DeployReloc.sizes.1
  · exact DeployReloc.sizes.2

theorem widths (r : Region) : ∀ w ∈ r.words, w < 2^32 := by
  cases r
  · exact DeployReloc.widths.1
  · exact DeployReloc.widths.2

inductive Action where
  | next
  | jump (dst : Nat)
  | call (dst : Nat)
  | cond (cc dst : Nat)
  | compare (wide nonzero : Bool) (reg dst : Nat)
  | ret
  deriving DecidableEq, Repr

def Action.shift (s : Nat) : Action → Action
  | .jump d => .jump (s+d)
  | .call d => .call (s+d)
  | .cond c d => .cond c (s+d)
  | .compare x nz a d => .compare x nz a (s+d)
  | a => a

structure Edge where
  site : Nat
  act : Action
  deriving DecidableEq, Repr

def Edge.shift (s : Nat) (e : Edge) : Edge := ⟨e.site, e.act.shift s⟩

/-- Accept data processing and load/store majors only. In particular,
bits 28..26 = 101 exclude a word even if the decoder has no case for it. -/
def normal (w : Nat) : Bool := decide (4 ≤ w/2^25%16) && w/2^26%8 != 5

def near (pc w : Nat) :=
  let k := w/32%2^19
  if k < 2^18 then pc+4*k else pc+4*k-2^21

/-- Use the same signed imm26 as the deployed BL checker. The condition
uses bit 4 clear for B.cond. CBZ/CBNZ keep both the width and the test. -/
def decode (pc w : Nat) : Option Action :=
  if w ≥ 2^32 then none
  else if normal w then some .next
  else if w/2^26 = 5 then some (.jump (GuardControl.target pc w))
  else if w/2^26 = 37 then some (.call (GuardControl.target pc w))
  else if w/2^24 = 0x54 ∧ w/16%2 = 0 then some (.cond (w%16) (near pc w))
  else if w/2^25%64 = 26 then
    some (.compare (decide (w/2^31 = 1)) (decide (w/2^24%2 = 1)) (w%32) (near pc w))
  else if w = 0xd65f03c0 then some .ret
  else none

theorem direct_only {pc w : Nat} (major : w/2^26%8 = 5) :
    decode pc w ≠ some .next := by
  simp only [decode,normal,major,bne_self_eq_false,Bool.and_false]
  repeat' first | split | contradiction | exact nofun

theorem ret_lr {pc w : Nat} (h : decode pc w = some .ret) : w = 0xd65f03c0 := by
  unfold decode at h
  repeat' first | split at h | contradiction | assumption | cases h

theorem decode_shift (r : Region) (s i w : Nat) :
    decode (r.pc s i) w = (decode (r.pc 0 i) w).map (Action.shift s) := by
  have low : 2^28 ≤ r.pc 0 i := by
    cases r <;> simp only [Region.pc,Region.start,DeployReloc.entry,DeployReloc.updateEntry] <;> omega
  have add : r.pc s i = s + r.pc 0 i := by simp [Region.pc]
  have b : GuardControl.target (r.pc s i) w = s + GuardControl.target (r.pc 0 i) w := by
    rw [add]
    unfold GuardControl.target
    dsimp only
    split <;> omega
  have c : near (r.pc s i) w = s + near (r.pc 0 i) w := by
    rw [add]
    unfold near
    dsimp only
    split <;> omega
  simp only [decode,b,c]
  repeat' first | rfl | split

def candidates (r : Region) := r.words.zipIdx.filter (fun t => !normal t.1)

def read (r : Region) (s : Nat) (t : Nat × Nat) : Option Edge :=
  (decode (r.pc s t.2) t.1).map fun act => ⟨t.2,act⟩

def census (s : Nat) (r : Region) : Option (List Edge) :=
  (candidates r).mapM (read r s)

#print axioms size
#print axioms widths
#print axioms direct_only
#print axioms ret_lr
#print axioms decode_shift
end Fastpq.Security.DeployEdges
