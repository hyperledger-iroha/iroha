import Std

/-!
Literal placement for a 2^20 table. The recursion starts at the two
last-row indices. Lifting a supported index j always uses 2*j, and
the only corrections are at slots 0, 1, 2 and 3. The induction below
models precisely that rule. All finite checks use kernel reduction.
-/
namespace TerminalAnchor
def support : Nat → List Nat
  | 0 => [0,1]
  | i+1 => 1 :: 3 :: (support i).map (2*·)

theorem firstTwo (i : Nat) : 0 ∈ support i ∧ 1 ∈ support i := by
  induction i with
  | zero => decide
  | succ i ih =>
    constructor
    · have h0 : 0 ∈ (support i).map (2*·) := List.mem_map.mpr ⟨0, ih.1, rfl⟩
      simp [support, h0]
    · simp [support]

theorem liftIndex {j i : Nat} (h : j ∈ support i) : 2*j ∈ support (i+1) := by
  have h' : 2*j ∈ (support i).map (2*·) := List.mem_map.mpr ⟨j, h, rfl⟩
  simp [support, h']

theorem corrections (i : Nat) :
    0 ∈ support (i+1) ∧ 1 ∈ support (i+1) ∧
    2 ∈ support (i+1) ∧ 3 ∈ support (i+1) := by
  have h := firstTwo (i+1)
  exact ⟨h.1, h.2, liftIndex (firstTwo i).2, by simp [support]⟩

def cells : List Nat := (support 18).flatMap fun i => [2*i,2*i+1]

def pair (i label : Nat) : List (Nat × Nat) := [(i,label),(i+1,label)]
def positions : List (Nat × Nat) :=
  pair 0 1 ++
  ((List.range 18).flatMap fun i => pair (2^(i+1)) 0 ++ pair (3*2^(i+1)) 1) ++
  pair (2^19) 1
def patches : List Nat := [1,0,0,0, 0,1,0,0, 2,0,0,0, 0,2,0,0]
def pads : List (Nat × Nat) :=
  positions ++ ((patches.zipIdx (2^20 - 16)).map Prod.swap)

set_option maxHeartbeats 6000000 in
set_option maxRecDepth 4096 in
theorem accounting :
    (support 18).length = 38 ∧
    positions.length = 76 ∧
    pads.length = 92 ∧
    (pads.map Prod.fst).Nodup ∧
    (pads.map Prod.fst).all (· < 2^20) = true ∧
    cells.all (fun i => (positions.map Prod.fst).contains i) = true ∧
    2^20 - 983704 - pads.length = 64780 := by
  decide +kernel

/-- Label 1 maps to C, label 0 to zero. At simultaneous zero challenges,
the first four folded weights have shape (C,0,*,C). -/
def uses (i label : Nat) := positions.contains (i,label)
def validWindow (i : Nat) : Bool :=
  uses 0 1 && uses (2^i) 0 && (uses (2*2^i) 0 || uses (2*2^i) 1) && uses (3*2^i) 1

set_option maxHeartbeats 6000000 in
set_option maxRecDepth 4096 in
theorem constants :
    (List.range 18).all (fun i => validWindow (i+1)) = true ∧
    uses 0 1 = true ∧ uses (2^19) 1 = true := by
  decide +kernel

end TerminalAnchor
