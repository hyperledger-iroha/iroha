import Reduction

/-!
Three physical arrays and the 49 zero data columns together cover
both faces. All concrete sorting checks use kernel reduction.
-/
namespace RankTwo.Packed.Layout
open Setup

/-- Least significant bit first, as in adjacent-pair folding. -/
def digits : (n : Nat) → Nat → Bits n
  | 0, _ => PUnit.unit
  | n+1, i => (decide (i % 2 = 1), digits n (i / 2))

def number : (n : Nat) → Bits n → Nat
  | 0, _ => 0
  | n+1, (b,x) => (if b then 1 else 0) + 2 * number n x

theorem bounded (n : Nat) (x : Bits n) : number n x < 2^n := by
  induction n with
  | zero => simp [number]
  | succ n ih =>
    obtain ⟨b,x⟩ := x
    specialize ih x
    rw [number,Nat.pow_succ]
    cases b <;> simp only [Bool.false_eq_true,if_true,if_false] <;> omega

theorem invert (n : Nat) (x : Bits n) : digits n (number n x) = x := by
  induction n with
  | zero => cases x; rfl
  | succ n ih =>
    obtain ⟨b,x⟩ := x
    have h : ((if b then 1 else 0) + 2 * number n x) / 2 = number n x := by
      cases b <;> simp only [Bool.false_eq_true,if_true,if_false] <;> omega
    rw [number,digits,h,ih]
    congr 1
    cases b <;> simp <;> omega

def encode (i : Index 7) := if i.1 then 128 + number 7 i.2 else number 7 i.2
def decode (i : Nat) : Index 7 :=
  if i < 128 then (false,digits 7 i) else (true,digits 7 (i-128))

theorem restore (i : Index 7) : decode (encode i) = i := by
  obtain ⟨b,x⟩ := i
  have h : number 7 x < 128 := bounded 7 x
  cases b
  · simp only [encode,decode,Bool.false_eq_true,if_false,h,if_true,invert]
  · simp only [encode,decode,if_true]
    rw [if_neg (by omega),show 128 + number 7 x - 128 = number 7 x from by omega,invert]

/-- The phase-specific address formula of the three-array prover. -/
def address (phase i : Nat) :=
  if phase = 3 ∧ 32 ≤ i then
    if i < 79 then 128 + i - 32 else 254 + i - 79
  else
    let width := if phase = 1 then 53 else if phase = 2 then 10 else 16
    let start := if phase = 1 then 47 else if phase = 2 then 100 else 110
    start + i % width + 128 * (i / width)

/-- Global private groups 12 through 81, payload lanes 1 through 3. -/
def loc (g k : Nat) : Option Nat :=
  let p := if g < 48 then 1 else if g < 55 then 2 else 3
  let off := if p = 1 then 12 else if p = 2 then 48 else 55
  let i := 3 * (g - off) + k - 1
  let width := if p = 1 then 106 else if p = 2 then 20 else 81
  if i < width then some (address p i) else none

def physical : List Nat → List Nat
  | [] => []
  | g::gs => (loc g 1).toList ++
      ((loc g 2).toList ++ ((loc g 3).toList ++ physical gs))

def groups := (List.range 70).map (fun i => i+12)
def missing := List.range 47 ++ [126,127]
def live := physical groups
def faceCodes := (all 7).map encode

set_option maxRecDepth 8192
set_option maxHeartbeats 1500000

theorem counts : live.length = 207 ∧ missing.length = 49 ∧
    (physical (List.range 36 |>.map (·+12))).length = 106 ∧
    (physical (List.range 7 |>.map (·+48))).length = 20 ∧
    (physical (List.range 27 |>.map (·+55))).length = 81 := by decide +kernel

/-- A stable binary partition in each high-to-low bit. We only need
    that this computation preserves every entry and its multiplicity. -/
def radix : Nat → List Nat → List Nat
  | 0, xs => xs
  | n+1, xs =>
    let p := fun i : Nat => (i / 2^n) % 2 == 0
    radix n (xs.filter p) ++ radix n (xs.filter (fun i => !p i))

theorem radix_perm (n : Nat) (xs : List Nat) : (radix n xs).Perm xs := by
  induction n generalizing xs with
  | zero => exact List.Perm.refl _
  | succ n ih =>
    simp only [radix]
    exact ((ih _).append (ih _)).trans (List.filter_append_perm _ _)

theorem layout_sorted : radix 8 (live ++ missing) = List.range 256 := by
  decide +kernel

theorem cube_sorted : radix 8 faceCodes = List.range 256 := by
  decide +kernel

theorem permutation : (live ++ missing).Perm faceCodes := by
  apply (radix_perm 8 (live ++ missing)).symm.trans
  rw [layout_sorted,← cube_sorted]
  exact radix_perm 8 faceCodes

variable {K : Type u}

def group (noise : Nat → List K) (g : Nat) : Group K 7 :=
  ⟨noise g, (loc g 1).map decode, (loc g 2).map decode, (loc g 3).map decode⟩

theorem option_decode (a : Option Nat) :
    single (a.map decode) = a.toList.map decode := by
  cases a <;> rfl

theorem payload (noise : Nat → List K) (gs : List Nat) :
    entries 7 (gs.map (group noise)) = (physical gs).map decode := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    rw [List.map_cons,entries,ih,physical]
    simp only [List.map_append,group,option_decode]

/-- The exact coverage premise for the seven-round theorem, independently
    of all seventy lane-zero blinding polynomials. -/
theorem cover (noise : Nat → List K) :
    (entries 7 (groups.map (group noise)) ++ missing.map decode).Perm (all 7) := by
  rw [payload, ← List.map_append]
  have e : faceCodes.map decode = all 7 := by
    unfold faceCodes
    rw [List.map_map]
    have inv : decode ∘ encode = id := by funext i; exact restore i
    rw [inv,List.map_id]
  exact e ▸ (permutation.map decode)

theorem shifted : encode (false,i100) = 100 ∧ encode (false,i101) = 101 := by
  decide +kernel

#print axioms bounded
#print axioms invert
#print axioms restore
#print axioms counts
#print axioms radix_perm
#print axioms layout_sorted
#print axioms cube_sorted
#print axioms permutation
#print axioms option_decode
#print axioms payload
#print axioms cover
#print axioms shifted
end RankTwo.Packed.Layout
