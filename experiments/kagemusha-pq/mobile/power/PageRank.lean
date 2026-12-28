import PageLayout
import MergedPull

/-!
A sixteen-term factorization for the two-row layout. A and B are the
two page-local bases. Arbitrary contributions to six final z words
and four raw positions in each row are carried by ten more coordinates.
The last two coordinates are zero on all ordinary rows.
-/
namespace PageRank
open Lean.Grind AffinePull

variable {K J : Type} [Field K]

structure Core (K : Type) where
  a : Nat → K
  b : Nat → K

structure Row (K : Type) where
  half : Nat
  e : K
  r : K
  special : Nat → K

/-- Coefficients of A and B are selected by the half of the page. -/
def row (s : Row K) (i : Nat) : K :=
  if i < 4 then
    if i = 2*s.half then s.r*s.e else if i = 2*s.half+1 then s.r else 0
  else if i < 14 then s.special (i-4) else 0

/-- The 16 trailing columns are the standard basis. -/
def column (c : Core K) (j i : Nat) : K :=
  if j < 230 then
    if i < 4 then
      if i%2 = 0 then c.a (230*(i/2)+j) else c.b (230*(i/2)+j)
    else 0
  else if j < 240 then atKey (4+(j-230)) 1 i
  else atKey (j-240) 1 i

def pairing (x y : Nat → K) := sum (fun i => x i * y i) (List.range 16)

theorem standard (x : Nat → K) (k : Nat) (hk : k < 16) :
    pairing x (atKey k 1) = x k := by
  have h : (fun i => x i * atKey k (1:K) i) = atKey k (x k) := by
    funext i
    by_cases e : i=k <;> simp [atKey,e,Semiring.mul_one,Semiring.mul_zero]
  rw [pairing,h,sum_single _ List.nodup_range,if_pos (List.mem_range.mpr hk)]

theorem ordinary (s : Row K) (c : Core K) (j : Nat) (hh : s.half < 2) (hj : j < 230) :
    pairing (row s) (column c j) =
    s.r * (s.e * c.a (230*s.half+j) + c.b (230*s.half+j)) := by
  have hy : 2*s.half < 4 := by omega
  have hz : 2*s.half+1 < 4 := by omega
  have h : (fun i => row s i * column c j i) = (fun i =>
      atKey (2*s.half) (s.r*s.e*c.a (230*s.half+j)) i +
      atKey (2*s.half+1) (s.r*c.b (230*s.half+j)) i) := by
    funext i
    by_cases he : i = 2*s.half
    · subst i
      have a : 2*s.half ≠ 2*s.half+1 := by omega
      have b : 2*s.half%2 = 0 := by omega
      have f : 2*s.half/2 = s.half := by omega
      simp only [row,column,atKey,if_pos hj,if_pos hy,if_neg a,b,f,ite_true,Semiring.add_zero]
    by_cases ho : i = 2*s.half+1
    · subst i
      have b : (2*s.half+1)%2 ≠ 0 := by omega
      have f : (2*s.half+1)/2 = s.half := by omega
      simp only [row,column,atKey,if_pos hj,if_pos hz,if_neg he,if_neg b,f,ite_true]
      grind
    by_cases hi : i < 4 <;> simp [row,column,atKey,hj,he,ho,hi,Semiring.mul_zero,Semiring.zero_mul,Semiring.add_zero]
  rw [pairing,h,sum_plus,sum_single _ List.nodup_range,sum_single _ List.nodup_range,
      if_pos (List.mem_range.mpr (show 2*s.half < 16 by omega)),
      if_pos (List.mem_range.mpr (show 2*s.half+1 < 16 by omega))]
  grind

theorem exception (s : Row K) (c : Core K) (j : Nat) (hj : j < 10) :
    pairing (row s) (column c (230+j)) = s.special j := by
  have e : column c (230+j) = atKey (4+j) 1 := by
    funext i
    rw [column,if_neg (by omega),if_pos (by omega),show 230+j-230=j by omega]
  rw [e,standard _ _ (by omega),row,if_neg (by omega),if_pos (by omega)]
  congr 1
  omega

theorem reserved (x : Nat → K) (c : Core K) (j : Nat) (hj : j < 16) :
    pairing x (column c (240+j)) = x j := by
  have e : column c (240+j) = atKey j 1 := by
    funext i
    rw [column,if_neg (by omega),if_neg (by omega),show 240+j-240=j by omega]
  rw [e,standard _ _ hj]

theorem lastTwo (s : Row K) (i : Nat) (hi : 14 ≤ i) : row s i = 0 := by
  rw [row,if_neg (by omega),if_neg (by omega)]

/-- The 14 rows for the original 136 mask components have no core contribution. -/
def mask (coeff : Nat → K) (n : Nat) : Row K :=
  ⟨0,0,0,fun j => coeff (10*n+j)⟩

theorem maskCols (c : Core K) (coeff : Nat → K) (i : Nat) (hi : i < 136) :
    (PageLayout.blind i).1 < PageLayout.start + 14 ∧
    pairing (row (mask coeff (i/10))) (column c (PageLayout.blind i).2) = coeff i := by
  refine ⟨(PageLayout.masks i hi).2.1,?_⟩
  change pairing (row (mask coeff (i/10))) (column c (230+i%10)) = _
  rw [exception _ _ _ (by omega)]
  change coeff (10*(i/10)+i%10) = _
  congr 1
  omega

variable [DecidableEq J]
def fromProgram (t : K) (ops : List (PowerPull.Act J K)) (core : Nat → J) : Core K :=
  ⟨fun i => (PowerPull.basisA t ops).w (core i),fun i => (PowerPull.basisB t ops).w (core i)⟩

private theorem reverseZero (j : J) (a : Form J K) :
    reverseWrite j a (const 0) = const 0 := by
  simp only [reverseWrite,add,const,scale,Semiring.zero_mul,Semiring.add_zero]

private theorem zero (ops : List (PowerPull.Act J K)) :
    PowerPull.outgoing ops (const 0) = const 0 := by
  unfold PowerPull.outgoing
  induction ops with
  | nil => rfl
  | cons op ops ih =>
    cases op <;> simp only [PowerPull.program,pull,ih,reverseZero]
    simp only [add,const,Semiring.add_zero]

/-- Core weights against arbitrary stored words, including all correction
    terms induced by affine mixing within a permutation. -/
theorem program (t : K) (ops : List (PowerPull.Act J K)) (s : Row K)
    (core : Nat → J) (j : Nat) (hh : s.half < 2) (hj : j < 230) :
    pairing (row s) (column (fromProgram t ops core) j) =
    (PowerPull.page t s.e s.r ops (const 0)).w (core (230*s.half+j)) := by
  rw [ordinary _ _ _ hh hj,PowerPull.page,zero]
  simp only [fromProgram,add,scale,const,Semiring.add_zero]

#print axioms ordinary
#print axioms exception
#print axioms reserved
#print axioms lastTwo
#print axioms maskCols
#print axioms program
end PageRank
