import Project

/-!
Equality of the entire dense and streamed transcripts. Both calculations
use the same round coordinates. No challenge randomness is required here.
-/
namespace Setup.Stream
open Lean.Grind
variable {K : Type u} [Field K] {m n k : Nat}

/-- Low-axis messages from the projection arrays alone. The case k = 0
    is the single-product compression of the high axis. -/
def compress (k : Nat) : (n : Nat) → Terms K k n → Terms K k n →
    Vec K n → Vec (K × K) n
  | 0, _, _, _ => PUnit.unit
  | n+1, a, b, (r,rs) =>
    ((total k (fun j => first n (a j) (b j)), total k (fun j => second n (a j) (b j))),
     compress k n (termsFold r a) (termsFold r b) rs)

/-- The high-axis pass has exactly one pair of inputs. -/
theorem single (n : Nat) (a b : Table K n) (xs : Vec K n) :
    compress 0 n (fun _ => a) (fun _ => b) xs = messages n a b xs := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := xs
    rw [compress, messages]
    exact congrArg (fun u => ((first n a b,second n a b),u))
      (ih (fold n r a) (fold n r b) rs)

/-- At the low/high boundary, recompute one field value per high position
    by contracting the original public rows against the low equality row. -/
def collapseRows (f : Rows K n m) (x : Vec K n) : Table K m :=
  fun i => mle n (fun d => f d i) x

/-- The values left in low[0] are the collapsed row factors. -/
def restore (b : Terms K k n) (c : Terms K k m) (x : Vec K n) : Table K m :=
  fun i => total k (fun j => collapse n (b j) x * c j i)

theorem restore_mle (b : Terms K k n) (c : Terms K k m) (x : Vec K n) :
    restore b c x = collapseRows (mix b c) x := by
  funext i
  unfold restore collapseRows mix
  simp only [collapse_mle]
  unfold mle dot
  have right (h : Nat) (a : Table K h) (s : K) :
      total h a * s = total h (fun j => a j * s) := by
    have e : (fun j => a j * s) = (fun j => s * a j) := by funext j; grind
    rw [e, total_scale]
    grind
  simp only [right]
  rw [total_swap]
  congr 1
  funext j
  congr 1
  funext d
  grind

/-- Low-axis projections, followed by a fresh contraction of the original
    columns and a one-term pass over the high coordinates. -/
def streamed (f : Rows K n m) (b : Terms K k n) (c : Terms K k m)
    (x : Vec K n) (y : Vec K m) :=
  plus m n (compress k n (project f c) b x)
    (compress 0 m (fun _ => collapseRows f x) (fun _ => restore b c x) y)

theorem combine (f : Rows K n m) (b : Terms K k n) (c : Terms K k m)
    (x : Vec K n) (y : Vec K m) :
    streamed f b c x y =
      messages (m+n) (block m n f) (block m n (mix b c)) (plus m n x y) := by
  induction n with
  | zero =>
    unfold streamed
    rw [single]
    have h : collapseRows f x = f PUnit.unit := by
      funext i
      change f PUnit.unit i * 1 = f PUnit.unit i
      grind
    rw [h]
    rfl
  | succ n ih =>
    obtain ⟨r,rs⟩ := x
    have low : collapseRows f (r,rs) = collapseRows (rowsFold r f) rs := by
      funext i
      exact (fold_mle n r (fun d => f d i) rs).symm
    have high : restore b c (r,rs) = restore (termsFold r b) c rs := by rfl
    unfold streamed
    rw [compress, project_fold, low, high, plus, plus]
    change _ = messages ((m+n)+1) (block m (n+1) f) (block m (n+1) (mix b c))
      (r,plus m n rs y)
    rw [messages, same_first, same_second, block_fold, block_fold, mix_fold]
    exact congrArg (fun u =>
      ((total k (fun j => first n (project f c j) (b j)),
        total k (fun j => second n (project f c j) (b j))),u))
      (ih (rowsFold r f) (termsFold r b) rs)

theorem output (f : Rows K n m) (x : Vec K n) (y : Vec K m) :
    collapse m (collapseRows f x) y = mle (m+n) (block m n f) (plus m n x y) := by
  rw [collapse_mle, mle_block, mle_swap]
  rfl

theorem final_weight (b : Terms K k n) (c : Terms K k m) (x : Vec K n) (y : Vec K m) :
    collapse m (restore b c x) y = mle (m+n) (block m n (mix b c)) (plus m n x y) := by
  rw [restore_mle, output]

#print axioms single
#print axioms restore_mle
#print axioms combine
#print axioms output
#print axioms final_weight
end Setup.Stream
