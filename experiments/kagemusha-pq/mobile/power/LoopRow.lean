import LoopMasks
import LoopWeights
import PageCross

/-!
The two branches of Plan.row, composed with the in-place contraction.
An arbitrary list of 256-word rows suffices. Its order is immaterial
for the arithmetic. Digest construction is a separate operation.
-/
namespace LoopRow
open Lean.Grind AffinePull PageRank LoopMasks LoopFold LoopWeights
variable {K : Type} [Field K]

structure Input (K : Type) where
  left : Nat → K
  raw : Nat → K

variable (c : Core K)

def coreAt (j k : Nat) :=
  if j%2=0 then c.a (230*(j/2)+k) else c.b (230*(j/2)+k)

def rapid (v : Input K) (j : Nat) :=
  v.raw (240+j) +
    if j < 4 then sum (fun k => coreAt c j k * v.raw k) (List.range 230)
    else if j < 14 then v.raw (230+(j-4)) else 0

def full (v : Input K) (j : Nat) :=
  sum (fun k => column c k j * v.raw k) (List.range 256)

theorem last (v : Input K) (j : Nat) (hj : j < 16) :
    sum (fun k => column c (240+k) j * v.raw (240+k)) (List.range 16) = v.raw (240+j) := by
  have h : (fun k => column c (240+k) j * v.raw (240+k)) = atKey j (v.raw (240+j)) := by
    funext k
    rw [column,if_neg (by omega),if_neg (by omega),show 240+k-240=k by omega]
    by_cases a : k=j
    · subst k
      simp only [atKey,if_true,Semiring.one_mul]
    · simp only [atKey,if_neg a,if_neg (Ne.symm a),Semiring.zero_mul]
  rw [h,sum_single _ List.nodup_range,if_pos (List.mem_range.mpr hj)]

theorem mid (v : Input K) (j : Nat) :
    sum (fun k => column c (230+k) j * v.raw (230+k)) (List.range 10) =
      if 4 ≤ j ∧ j < 14 then v.raw (230+(j-4)) else 0 := by
  have h : sum (fun k => column c (230+k) j * v.raw (230+k)) (List.range 10) =
      sum (atKey (j-4) (if 4 ≤ j then v.raw (230+(j-4)) else 0)) (List.range 10) := by
    apply sumBy
    intro k hk
    rw [column,if_neg (by omega),if_pos (by omega),show 230+k-230=k by omega]
    by_cases a : j=4+k
    · subst j
      simp only [atKey,if_true,show 4+k-4=k by omega,if_pos (show 4≤4+k by omega),Semiring.one_mul]
    · rw [atKey,if_neg a,Semiring.zero_mul,atKey]
      split <;> try rfl
      rw [if_neg (by omega)]
  rw [h,sum_single _ List.nodup_range]
  simp only [List.mem_range]
  grind

theorem first (v : Input K) (j : Nat) :
    sum (fun k => column c k j * v.raw k) (List.range 230) =
      if j < 4 then sum (fun k => coreAt c j k * v.raw k) (List.range 230) else 0 := by
  split
  · rename_i h
    apply sumBy
    intro k hk
    rw [column,if_pos hk,if_pos h]
    rfl
  · rename_i h
    rw [← sum_zero (K:=K) (List.range 230)]
    apply sumBy
    intro k hk
    rw [column,if_pos hk,if_neg h,Semiring.zero_mul]

theorem optimized (v : Input K) (j : Nat) (hj : j < 16) :
    rapid c v j = full c v j := by
  rw [full,splitSum 240 16,last _ _ _ hj,splitSum 230 10,mid,first,rapid]
  split <;> split <;> first | grind | omega

/-- A zero row can be skipped even when its public coefficients are nonzero. -/
theorem zeroRow (v : Input K) (hz : ∀ k, k < 256 → v.raw k = 0) (j : Nat) (hj : j < 16) :
    rapid c v j = 0 := by
  rw [optimized c v j hj,full,← sum_zero (K:=K) (List.range 256)]
  apply sumBy
  intro k hk
  rw [hz k hk,Semiring.mul_zero]

def entry (v : Input K) (k : Nat) : PageCross.Entry K := ⟨v.left,k,v.raw k⟩

def entries (l : List (Input K)) := l.flatMap fun v => (List.range 256).map (entry v)

def gram (l : List (Input K)) (i j : Nat) :=
  sum (fun v => v.left i * rapid c v j) l

theorem expanded (l : List (Input K)) (i j : Nat) (hj : j < 16) :
    gram c l i j = PageCross.cross c (entries l) i j := by
  unfold gram PageCross.cross entries
  induction l with
  | nil => rfl
  | cons v l ih =>
    rw [List.flatMap_cons,sum_append,sum_map,sum,ih,optimized c v j hj,full,← sum_times]
    congr 1
    apply sumBy
    intro k _
    simp only [entry,PageCross.cell]
    grind

theorem diagonal (l : List (Input K)) :
    count 16 (fun i => gram c l i i) = PageCross.query c (entries l) := by
  rw [← PageCross.diagonal,PageCross.tr,count]
  apply sumBy
  intro i hi
  exact expanded c l i i hi

theorem flip {A B : Type} (xs : List A) (ys : List B) (f : A → B → K) :
    sum (fun i => sum (f i) ys) xs = sum (fun j => sum (fun i => f i j) xs) ys := by
  induction xs with
  | nil => simp only [sum,sum_zero]
  | cons a xs ih => simp only [sum,sum_plus,ih]

theorem timesRight {A : Type} (xs : List A) (f : A → K) (b : K) :
    sum (fun i => f i * b) xs = sum f xs * b := by
  induction xs with
  | nil => rw [sum,sum,Semiring.zero_mul]
  | cons i xs ih => rw [sum,sum,ih]; grind

def combine (b : Nat → K) (k : Nat) :=
  sum (fun j => column c k j * b j) (List.range 16)

def inner (v : Input K) (b : Nat → K) :=
  sum (fun k => combine c b k * v.raw k) (List.range 256)

theorem byColumns (v : Input K) (b : Nat → K) :
    sum (fun j => b j * rapid c v j) (List.range 16) = inner c v b := by
  have h : sum (fun j => b j * rapid c v j) (List.range 16) =
      sum (fun j => sum (fun k => column c k j * b j * v.raw k)
        (List.range 256)) (List.range 16) := by
    apply sumBy
    intro j hj
    rw [optimized c v j hj,full,← sum_times]
    apply sumBy
    intro k _
    grind
  rw [h,flip _ _ (fun j k => column c k j * b j * v.raw k),inner]
  apply sumBy
  intro k _
  rw [timesRight,combine]

def single (l : List (Input K)) (a b : Nat → K) :=
  sum (fun v => pairing a v.left * inner c v b) l

def evaluated (l : List (Input K)) (a b : Nat → K) :=
  sum (fun i => a i * sum (fun j => b j * gram c l i j) (List.range 16)) (List.range 16)

theorem each (v : Input K) (a b : Nat → K) :
    sum (fun i => a i * sum (fun j => b j * (v.left i * rapid c v j)) (List.range 16))
      (List.range 16) = pairing a v.left * inner c v b := by
  rw [pairing,← timesRight]
  apply sumBy
  intro i _
  rw [← byColumns,← sum_times,← sum_times]
  apply sumBy
  intro j _
  grind

theorem streaming (l : List (Input K)) (a b : Nat → K) :
    evaluated c l a b = single c l a b := by
  induction l with
  | nil => simp only [evaluated,gram,single,sum,Semiring.mul_zero,sum_zero]
  | cons v l ih =>
    unfold evaluated gram single at ih ⊢
    simp only [sum,Semiring.left_distrib,sum_plus,each,ih]

/-- First pass uses the specialized dot, second the full combined columns.
    Both concern the identical ordered row sequence, with no restrictions
    on the entries, no claimed preimage and no public acceptance. -/
theorem bothPasses (l : List (Input K)) (rs : Setup.Vec K 4) :
    consume 4 (PageCross.query c (entries l)) (packets 4 (gram c l) rs) rs =
      single c l (lvec 4 rs) (rvec 4 rs) := by
  rw [← diagonal,← concrete]
  exact streaming c l (lvec 4 rs) (rvec 4 rs)

#print axioms optimized
#print axioms zeroRow
#print axioms diagonal
#print axioms streaming
#print axioms bothPasses
end LoopRow
