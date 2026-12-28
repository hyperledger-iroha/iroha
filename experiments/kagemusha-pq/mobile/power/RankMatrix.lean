import RankFold
import Tensor

/-!
The private matrix is a table with 28 row bits and 8 column bits.
The rank indices have four bits. For each rank pair the sparse
extension pad is represented by two separate stored base coordinates.
-/
namespace RankMatrix
open Setup Lean.Grind RankFold
open scoped Classical
variable {K : Type} [Field K]

abbrev Grid (K : Type) (h w : Nat) := Bits h → Table K w

def contract (h w : Nat) (x : Grid K h w) (a : Table K h) : Table K w :=
  fun j => dot h a (fun i => x i j)

def pull (n h w : Nat) (x : Grid K h w) (a : Rows K n h) : Rows K n w :=
  fun i => contract h w x (a i)

def project (n h w : Nat) (x : Grid K h w) (a : Rows K n h) (b : Rows K n w) : Mat K n :=
  matrix n w (pull n h w x a) b

theorem commute (n h w : Nat) (x : Grid K h w) (a : Rows K (n+1) h) (r : K) :
    left n w (pull (n+1) h w x a) r = pull n h w x (left n h a r) := by
  funext i j
  simp only [pull,contract,left,dot,← total_scale,← total_add]
  congr 1
  funext t
  grind

theorem collapse (n h w : Nat) (x : Grid K h w) (a : Rows K n h) (r : Vec K n) :
    allLeft w n (pull n h w x a) r = contract h w x (allLeft h n a r) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := r
    rw [allLeft,commute,allLeft,ih]

theorem terminalMatrix (n h w : Nat) (x : Grid K h w)
    (a : Rows K n h) (b : Rows K n w) (r : Vec K n) :
    let m := project n h w x a b
    read n (diag n m) (record n m r) r =
      dot w (contract h w x (allLeft h n a r)) (allRight w n b r) := by
  dsimp only [project]
  rw [terminal,collapse]

/-- A single selected point of a table. -/
noncomputable def atOne (n : Nat) (index : Bits n) (value : K) : Table K n :=
  fun i => if i = index then value else 0

private theorem zeroDot (n : Nat) (a : Table K n) :
    dot n a (fun _ => 0) = 0 := by
  have zero (n : Nat) : total n (fun _ => (0:K)) = 0 := by
    induction n with
    | zero => rfl
    | succ n ih => rw [total,ih,Semiring.add_zero]
  simp only [dot,Semiring.mul_zero,zero]

theorem select (n : Nat) (a : Table K n) (index : Bits n) (value : K) :
    dot n a (atOne n index value) = a index * value := by
  induction n with
  | zero =>
    cases index
    simp only [dot,total,atOne,if_true]
  | succ n ih =>
    obtain ⟨b,i⟩ := index
    change dot n (fun j => a (false,j)) (fun j => atOne (n+1) (b,i) value (false,j)) +
           dot n (fun j => a (true,j)) (fun j => atOne (n+1) (b,i) value (true,j)) = _
    cases b
    · have lo : (fun j => atOne (n+1) (false,i) value (false,j)) = atOne n i value := by
        funext j
        simp [atOne] <;> grind
      have hi : (fun j => atOne (n+1) (false,i) value (true,j)) = fun _ => 0 := by
        funext j
        simp [atOne] <;> grind
      rw [lo,hi,ih,zeroDot,Semiring.add_zero]
    · have lo : (fun j => atOne (n+1) (true,i) value (false,j)) = fun _ => 0 := by
        funext j
        simp [atOne] <;> grind
      have hi : (fun j => atOne (n+1) (true,i) value (true,j)) = atOne n i value := by
        funext j
        simp [atOne] <;> grind
      rw [lo,hi,ih,zeroDot]
      grind

theorem symmetric (n : Nat) (a b : Table K n) : dot n a b = dot n b a := by
  unfold dot
  congr 1
  funext i
  grind

theorem commuteSum (n h : Nat) (a : Table K h) (v : Rows K n h) :
    dot h a (fun t => total n (fun i => v i t)) =
    total n (fun i => dot h a (v i)) := by
  simp only [dot,← total_scale]
  exact total_swap n h _

structure Basis (K : Type) (n h w : Nat) [Field K] where
  a : Rows K n h
  b : Rows K n w
  lo : Bits n → Bits h
  hi : Bits n → Bits h
  col : Bits n → Bits w
  omega : K
  low : ∀ i j, a i (lo j) = atOne n i 1 j
  high : ∀ i j, a i (hi j) = atOne n i omega j
  columns : ∀ i j, b i (col j) = atOne n i 1 j

variable {n h w : Nat} (basis : Basis K n h w)

/-- Insert a base-coordinate table at the given sparse column slots. -/
noncomputable def columns (v : Table K n) : Table K w :=
  fun c => total n fun j => atOne w (basis.col j) (v j) c

theorem columnsDot (j : Bits n) (v : Table K n) :
    dot w (basis.b j) (columns basis v) = v j := by
  unfold columns
  rw [commuteSum n w _ (fun i => atOne w (basis.col i) (v i))]
  simp only [select,basis.columns]
  change dot n (atOne n j 1) v = _
  rw [symmetric,select,Semiring.mul_one]

noncomputable def rows (addr : Bits n → Bits h) (v : Mat K n) : Grid K h w :=
  fun t c => total n fun i => atOne h (addr i) (columns basis (v i) c) t

theorem rowsDot (addr : Bits n → Bits h) (v : Mat K n) (i : Bits n)
    (weight : K) (given : ∀ j, basis.a i (addr j) = atOne n i weight j) (c : Bits w) :
    contract h w (rows basis addr v) (basis.a i) c =
      weight * columns basis (v i) c := by
  unfold contract rows
  rw [commuteSum n h _ (fun j => atOne h (addr j) (columns basis (v j) c))]
  simp only [select,given]
  change dot n (atOne n i weight) (fun j => columns basis (v j) c) = _
  rw [symmetric,select]
  grind

noncomputable def store (x : Grid K h w) (lo hi : Mat K n) : Grid K h w :=
  fun t c => x t c + rows basis basis.lo lo t c + rows basis basis.hi hi t c

theorem stored (x : Grid K h w) (lo hi : Mat K n) (i j : Bits n) :
    project n h w (store basis x lo hi) basis.a basis.b i j =
      project n h w x basis.a basis.b i j + (lo i j + basis.omega * hi i j) := by
  have term (c : Bits w) :
      contract h w (store basis x lo hi) (basis.a i) c =
      contract h w x (basis.a i) c + columns basis (lo i) c +
        basis.omega * columns basis (hi i) c := by
    unfold contract store
    rw [dot_add,dot_add]
    have a := rowsDot basis basis.lo lo i 1 (basis.low i) c
    have b := rowsDot basis basis.hi hi i basis.omega (basis.high i) c
    unfold contract at a b
    rw [a,b,Semiring.one_mul]
  unfold project matrix pull
  rw [symmetric, funext term, dot_add,dot_add,dot_scale,columnsDot,columnsDot,
    symmetric w (basis.b j)]
  grind

/-- A concrete 2^28-by-256 matrix, with the eight nonzero positions
specified in RankFold.addPads and stored using separate base limbs.
Only the folded dot product on the right remains to authenticate. -/
theorem finalQuery (basis : Basis K 4 28 8) (x : Grid K 28 8) (lo hi : Mat K 4)
    (p : Tape K 4) (rs : Vec K 4)
    (layout : ∀ i j, lo i j + basis.omega * hi i j = addPads 4 0 1 p i j) :
    let m := project 4 28 8 (store basis x lo hi) basis.a basis.b
    read 4 (diag 4 (project 4 28 8 x basis.a basis.b)) (record 4 m rs) rs =
      dot 8 (contract 28 8 (store basis x lo hi) (allLeft 28 4 basis.a rs))
        (allRight 8 4 basis.b rs) := by
  have diagEq : diag 4 (project 4 28 8 (store basis x lo hi) basis.a basis.b) =
      diag 4 (project 4 28 8 x basis.a basis.b) := by
    have same : project 4 28 8 (store basis x lo hi) basis.a basis.b =
        masked 4 (project 4 28 8 x basis.a basis.b) 0 1 p := by
      funext i j
      rw [stored,layout]
      rfl
    rw [same,unchanged,Semiring.add_zero]
  dsimp only
  rw [← diagEq]
  exact terminalMatrix _ _ _ _ _ _ _

#print axioms terminalMatrix
#print axioms stored
#print axioms finalQuery
end RankMatrix
