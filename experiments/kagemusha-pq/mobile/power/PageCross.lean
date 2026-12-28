import PageRank

/-!
The 16 by 16 cross table. Its trace equals the query on the ordinary
words and the mask components. Reserved rows and columns place an
additional eight hidden extension words off the diagonal.
-/
namespace PageCross
open Lean.Grind AffinePull PageRank
variable {K : Type} [Field K]

structure Entry (K : Type) where
  left : Nat → K
  col : Nat
  value : K

def cell (c : Core K) (v : Entry K) (i j : Nat) :=
  v.left i * v.value * column c v.col j

def cross (c : Core K) (l : List (Entry K)) (i j : Nat) :=
  sum (fun v => cell c v i j) l

def tr (matrix : Nat → Nat → K) := sum (fun i => matrix i i) (List.range 16)

def query (c : Core K) (l : List (Entry K)) :=
  sum (fun v => v.value * pairing v.left (column c v.col)) l

/-- The list may contain repeated contributions. Row traversal order
does not impose any algebraic restriction. -/
theorem diagonal (c : Core K) (l : List (Entry K)) :
    tr (cross c l) = query c l := by
  unfold tr query cross
  induction l with
  | nil => simp only [sum,sum_zero]
  | cons v l ih =>
    have h : (fun i => cell c v i i) = fun i => v.value * (v.left i * column c v.col i) := by
      funext i
      unfold cell
      grind
    simp only [sum,sum_plus,ih,h,sum_times,pairing]

/-- One off-diagonal coefficient with its two base components. -/
structure Pad (K : Type) where
  a : Nat
  b : Nat
  lo : K
  hi : K

def special (omega : K) (p : Pad K) : List (Entry K) :=
  [⟨atKey p.a 1,240+p.b,p.lo⟩,⟨atKey p.a omega,240+p.b,p.hi⟩]

theorem unit (c : Core K) (p : Pad K) (omega : K) (i j : Nat) :
    cross c (special omega p) i j =
      if i=p.a ∧ j=p.b then p.lo + omega*p.hi else 0 := by
  have h : column c (240+p.b) j = atKey p.b 1 j := by
    rw [column,if_neg (by omega),if_neg (by omega),show 240+p.b-240=p.b by omega]
  by_cases a : i=p.a <;> by_cases b : j=p.b <;>
    simp only [cross,special,sum,cell,h,atKey] <;> split <;> split <;> grind

theorem offDiagonal (c : Core K) (omega : K) (p : Pad K) (ne : p.a ≠ p.b) :
    query c (special omega p) = 0 := by
  rw [← diagonal,tr]
  have f : (fun i => cross c (special omega p) i i) = fun _ => 0 := by
    funext i
    rw [unit, if_neg (by grind)]
  rw [f,sum_zero]

def bank (omega : K) (pads : List (Pad K)) := pads.flatMap (special omega)

theorem unchanged (c : Core K) (l : List (Entry K)) (omega : K) (pads : List (Pad K))
    (ne : ∀ p ∈ pads, p.a ≠ p.b) :
    tr (cross c (l ++ bank omega pads)) = query c l := by
  have h : query c (bank omega pads) = 0 := by
    induction pads with
    | nil => rfl
    | cons p t ih =>
      have h₁ := offDiagonal c omega p (ne _ List.mem_cons_self)
      have h₂ := ih (fun a ha => ne a (List.mem_cons_of_mem _ ha))
      unfold query bank at h₂ ⊢
      unfold query at h₁
      rw [List.flatMap_cons,sum_append,h₁,h₂,Semiring.add_zero]
  rw [diagonal]
  unfold query at h ⊢
  rw [sum_append,h,Semiring.add_zero]

def coords : List (Nat × Nat) :=
  (List.range 4).flatMap (fun j => [(0,2^j),(2^j,0)])

theorem indices : coords.length = 8 ∧ coords.Nodup ∧
    ∀ p ∈ coords, p.1 ≠ p.2 ∧ p.1 < 16 ∧ p.2 < 16 := by decide

def pairAt (lo hi : Nat → Nat → K) (ix : Nat × Nat) : Pad K :=
  ⟨ix.1,ix.2,lo ix.1 ix.2,hi ix.1 ix.2⟩

theorem eight (c : Core K) (l : List (Entry K)) (omega : K) (lo hi : Nat → Nat → K) :
    tr (cross c (l ++ bank omega (coords.map (pairAt lo hi)))) = query c l := by
  apply unchanged
  intro p hp
  obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hp
  exact (indices.2.2 i hi).1

/-- Each selected slot receives precisely one of the eight pads. -/
theorem insertion (c : Core K) (l : List (Entry K)) (omega : K)
    (lo hi : Nat → Nat → K) (i j : Nat) :
    cross c (l ++ bank omega (coords.map (pairAt lo hi))) i j = cross c l i j +
      if (i,j) ∈ coords then lo i j + omega*hi i j else 0 := by
  have one (u : Nat × Nat) :
      cross c (special omega (pairAt lo hi u)) i j =
        atKey (i,j) (lo i j + omega*hi i j) u := by
    rw [unit,atKey]
    cases u
    simp only [pairAt,Prod.mk.injEq]
    split <;> split <;> grind
  have items (s : List (Nat × Nat)) :
      cross c (bank omega (s.map (pairAt lo hi))) i j =
        sum (atKey (i,j) (lo i j + omega*hi i j)) s := by
    induction s with
    | nil => rfl
    | cons u s ih =>
      have part := one u
      unfold cross bank at ih ⊢
      unfold cross at part
      rw [List.map_cons,List.flatMap_cons,sum_append,part,ih,sum]
  have endSum := items coords
  rw [sum_single _ indices.2.1] at endSum
  unfold cross at endSum ⊢
  rw [sum_append,endSum]
  split <;> simp_all

#print axioms diagonal
#print axioms unit
#print axioms eight
#print axioms insertion
end PageCross
