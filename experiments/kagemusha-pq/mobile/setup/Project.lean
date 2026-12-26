import Terminal

/-!
Streaming sumcheck for a weight with 2^k separable terms.
Only row projections occur in the early tape. The high side is
reconstructed from the row point and the original public table.
-/
namespace Setup.Stream
open Lean.Grind
variable {K : Type u} [Field K] {m n k : Nat}

abbrev Rows (K : Type u) (n m : Nat) := Bits n → Table K m
abbrev Terms (K : Type u) (k n : Nat) := Bits k → Table K n

/-- Materialized row × column weights. -/
def mix (b : Terms K k n) (c : Terms K k m) : Rows K n m :=
  fun d i => total k (fun j => b j d * c j i)

/-- The column contraction computed in advance, with one output per term and row. -/
def project (f : Rows K n m) (c : Terms K k m) : Terms K k n :=
  fun j d => dot m (f d) (c j)

/-- Shared dot product of the columns, before and after projection. -/
theorem contract (f : Table K m) (b : Table K k) (c : Terms K k m) :
    dot m f (fun i => total k (fun j => b j * c j i)) =
      total k (fun j => dot m f (c j) * b j) := by
  unfold dot
  simp only [← total_scale]
  rw [total_swap]
  congr 1
  funext j
  have move : (fun i => f i * (b j * c j i)) = (fun i => b j * (f i * c j i)) := by
    funext i
    grind
  rw [move, total_scale]
  grind

theorem block_sub (m n : Nat) (a b : Rows K n m) :
    (fun x => block m n a x - block m n b x) =
    block m n (fun d i => a d i - b d i) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext ⟨x,xs⟩
    exact congrFun (ih (fun d => a (x,d)) (fun d => b (x,d))) xs

theorem block_linear (m n : Nat) (a b : Rows K n m) (s t : K) :
    (fun x => s * block m n a x + t * block m n b x) =
    block m n (fun d i => s * a d i + t * b d i) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext ⟨x,xs⟩
    exact congrFun (ih (fun d => a (x,d)) (fun d => b (x,d))) xs

theorem dot_sub (a b c : Table K m) :
    dot m (fun x => a x - b x) c = dot m a c - dot m b c := by
  unfold dot
  rw [← total_sub]
  congr 1
  funext x
  grind

theorem dot_linear (a b c : Table K m) (s t : K) :
    dot m (fun x => s*a x + t*b x) c = s*dot m a c + t*dot m b c := by
  unfold dot
  rw [← total_scale, ← total_scale, ← total_add]
  congr 1
  funext x
  grind

def rowsFold (r : K) (f : Rows K (n+1) m) : Rows K n m :=
  fun d i => fold n r (fun y => f y i) d

def termsFold (r : K) (b : Terms K k (n+1)) : Terms K k n :=
  fun j => fold n r (b j)

/-- Dense folding contracts only the row coordinate. -/
theorem block_fold (r : K) (f : Rows K (n+1) m) :
    fold (m+n) r (block m (n+1) f) = block m n (rowsFold r f) := by
  exact block_linear m n (fun d => f (false,d)) (fun d => f (true,d)) (1-r) r

/-- Project once and fold the short tables, or fold the dense table first. -/
theorem project_fold (r : K) (f : Rows K (n+1) m) (c : Terms K k m) :
    termsFold r (project f c) = project (rowsFold r f) c := by
  funext j d
  exact (dot_linear (f (false,d)) (f (true,d)) (c j) (1-r) r).symm

theorem mix_fold (r : K) (b : Terms K k (n+1)) (c : Terms K k m) :
    rowsFold r (mix b c) = mix (termsFold r b) c := by
  funext d i
  unfold rowsFold fold mix termsFold
  simp only [fold, ← total_scale, ← total_add]
  congr 1
  funext j
  grind

/-- Equality of the transmitted constant coefficients. -/
theorem same_first (f : Rows K (n+1) m) (b : Terms K k (n+1)) (c : Terms K k m) :
    first (m+n) (block m (n+1) f) (block m (n+1) (mix b c)) =
    total k (fun j => first n (project f c j) (b j)) := by
  change dot (m+n) (block m n (fun d => f (false,d)))
    (block m n (fun d => mix b c (false,d))) = _
  rw [block_dot]
  unfold mix first project
  rw [total_swap n k]
  congr 1
  funext d
  exact contract (f (false,d)) (fun j => b j (false,d)) c

/-- Equality of the transmitted quadratic coefficients. -/
theorem same_second (f : Rows K (n+1) m) (b : Terms K k (n+1)) (c : Terms K k m) :
    second (m+n) (block m (n+1) f) (block m (n+1) (mix b c)) =
    total k (fun j => second n (project f c j) (b j)) := by
  change dot (m+n)
    (fun x => block m n (fun d => f (true,d)) x - block m n (fun d => f (false,d)) x)
    (fun x => block m n (fun d => mix b c (true,d)) x -
              block m n (fun d => mix b c (false,d)) x) = _
  rw [block_sub, block_sub, block_dot]
  unfold mix second project
  rw [total_swap n k]
  congr 1
  funext d
  have delta : (fun i => total k (fun j => b j (true,d) * c j i) -
                         total k (fun j => b j (false,d) * c j i)) =
      (fun i => total k (fun j => (b j (true,d) - b j (false,d)) * c j i)) := by
    funext i
    rw [← total_sub]
    congr 1
    funext j
    grind
  rw [delta, contract _ (fun j => b j (true,d) - b j (false,d)) c]
  simp only [dot_sub]

#print axioms contract
#print axioms same_first
#print axioms same_second
#print axioms project_fold
#print axioms mix_fold
end Setup.Stream
