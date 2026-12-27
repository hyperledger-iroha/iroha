import Std

/-!
Finite classical random-oracle experiment for a salted precommitment.
The private input, salt and table are independent. One auxiliary output
is sampled uniformly alongside the table. The real experiment ignores
this auxiliary output. No instantiation of an oracle by a hash is proved.
-/
namespace ClassicalTable
open scoped Classical
noncomputable section

variable {X Y : Type}

/-- Unnormalized count or sum over a finite experiment. -/
def total : List X → (X → Nat) → Nat
  | [], _ => 0
  | x :: xs, f => f x + total xs f

theorem congrTotal (xs : List X) {a b : X → Nat}
    (same : ∀ x ∈ xs, a x = b x) : total xs a = total xs b := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [total,total,same x (by simp),ih (fun y hy => same y (by simp [hy]))]

theorem mapTotal (xs : List X) (f : X → Y) (g : Y → Nat) :
    total (xs.map f) g = total xs (fun x => g (f x)) := by
  induction xs with
  | nil => rfl
  | cons x xs ih => rw [List.map_cons,total,total,ih]

theorem permTotal {xs ys : List X} (p : xs.Perm ys) (f : X → Nat) :
    total xs f = total ys f := by
  induction p with
  | nil => rfl
  | cons x _ ih => rw [total,total,ih]
  | swap x y l => simp only [total]; omega
  | trans _ _ ih jh => exact ih.trans jh

private theorem addTotal (xs : List X) (f g : X → Nat) :
    total xs (fun x => f x + g x) = total xs f + total xs g := by
  induction xs with
  | nil => rfl
  | cons x xs ih => rw [total,total,total,ih]; omega

theorem swapTotal (xs : List X) (ys : List Y) (f : X → Y → Nat) :
    total xs (fun x => total ys (f x)) = total ys (fun y => total xs (fun x => f x y)) := by
  induction xs with
  | nil =>
    simp only [total]
    induction ys with
    | nil => rfl
    | cons y ys ih => rw [total,← ih]
  | cons x xs ih =>
    simp only [total]
    rw [ih,addTotal]

/-- Symmetric difference bound on the two acceptance counts. -/
def Near (a b budget : Nat) : Prop := a ≤ b + budget ∧ b ≤ a + budget

private theorem combine {a b c x y : Nat} (ab : Near a b x) (bc : Near b c y) :
    Near a c (x + y) := by
  unfold Near at *
  omega

private theorem allNear (xs : List X) (a b : X → Nat) (n : Nat)
    (each : ∀ x, Near (a x) (b x) n) : Near (total xs a) (total xs b) (xs.length*n) := by
  induction xs with
  | nil => simp [Near,total]
  | cons x xs ih =>
    have h := each x
    rw [total,total,List.length_cons,Nat.succ_mul]
    unfold Near at *
    omega

/-- A deterministic adaptive classical procedure with at most q reads. -/
inductive Test (I D : Type) : Nat → Type where
  | done {q : Nat} (out : Bool) : Test I D q
  | read {q : Nat} (index : I) (next : D → Test I D q) : Test I D (q+1)

variable {I D S M : Type} {q : Nat}

def Test.eval : {n : Nat} → Test I D n → (I → D) → Bool
  | _, .done b, _ => b
  | _, .read x next, h => (next (h x)).eval h

def mark (b : Bool) := if b then 1 else 0

def put (h : I → D) (i : I) (d : D) : I → D :=
  fun x => if x = i then d else h x

/-- Injective placement means at most one salt can be exceptional for a
    fixed read, even if the observer already knows the rest of the input. -/
private theorem oneRead (salts : List S) (unique : salts.Nodup)
    (index : S → I) (inj : Function.Injective index) (x : I)
    (a b : S → Bool) (same : ∀ s, x ≠ index s → a s = b s) :
    Near (total salts (fun s => mark (a s))) (total salts (fun s => mark (b s))) 1 := by
  induction salts with
  | nil => simp [total,Near]
  | cons s rest ih =>
    obtain ⟨absent,nd⟩ := List.nodup_cons.mp unique
    rw [total,total]
    by_cases eq : x = index s
    · have tail : total rest (fun r => mark (a r)) = total rest (fun r => mark (b r)) := by
        apply congrTotal
        intro r hr
        simp only [same r (fun h => absent ((inj (eq.symm.trans h)).symm ▸ hr))]
      rw [tail]
      cases a s <;> cases b s <;> simp [Near,mark] <;> omega
    · have h := ih nd
      rw [same s eq]
      unfold Near at *
      omega

/-- Resampling one location indexed by the independent salt can change
    the acceptance count by at most q over the entire salt enumeration. -/
theorem adaptive (salts : List S) (unique : salts.Nodup)
    (index : S → I) (inj : Function.Injective index)
    (h : I → D) (d : D) (t : Test I D q) :
    Near (total salts (fun s => mark (t.eval (put h (index s) d))))
      (total salts (fun _ => mark (t.eval h))) q := by
  induction t with
  | done b => simp [Test.eval,Near]
  | @read n x next ih =>
    simp only [Test.eval]
    rw [Nat.add_comm n 1]
    refine combine ?_ (ih (h x))
    apply oneRead salts unique index inj x
    intro s away
    simp only [put,if_neg away]

/-- The full oracle table and one independent auxiliary output. -/
abbrev World (I D : Type) := (I → D) × D

def exchange (i : I) (w : World I D) : World I D :=
  (put w.1 i w.2, w.1 i)

theorem exchangeTwice (i : I) (w : World I D) : exchange i (exchange i w) = w := by
  apply Prod.ext
  · funext j
    by_cases h : j = i <;> simp [exchange,put,h]
  · simp [exchange,put]

theorem exchangeUniform (i : I) (worlds : List (World I D))
    (once : worlds.Nodup) (every : ∀ w, w ∈ worlds) :
    (worlds.map (exchange i)).Perm worlds := by
  apply List.perm_iff_count.mpr
  intro t
  have equal (w : World I D) : (exchange i w == t) = (w == exchange i t) := by
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    constructor <;> rintro rfl <;> rw [exchangeTwice]
  rw [List.count_eq_countP,List.countP_map]
  change worlds.countP (fun w => exchange i w == t) = _
  simp only [equal,← List.count_eq_countP]
  rw [once.count,once.count,if_pos (every _),if_pos (every _)]

variable (worlds : List (World I D)) (salts : List S) (masks : List M)
    (observe : D → Y → Test I D q) (index : M → S → I) (msg : D → M → Y)

/-- The actual digest is read at the salted private address. This game
    ignores the auxiliary output. -/
def real : Nat :=
  total masks fun p => total salts fun s => total worlds fun w =>
    let d := w.1 (index p s)
    mark ((observe d (msg d p)).eval w.1)

/-- An independent digest and independent oracle. The public transcript
    and the observer may both depend on this digest. -/
def ideal : Nat :=
  total worlds fun w => total masks fun p => total salts fun _ =>
    mark ((observe w.2 (msg w.2 p)).eval w.1)

variable (once : worlds.Nodup) (every : ∀ w, w ∈ worlds)
    (unique : salts.Nodup) (inj : ∀ p, Function.Injective (index p))

include once every in
theorem reindexed :
    real worlds salts masks observe index msg =
      total worlds fun w => total masks fun p => total salts fun s =>
        mark ((observe w.2 (msg w.2 p)).eval (put w.1 (index p s) w.2)) := by
  unfold real
  rw [swapTotal worlds masks]
  apply congrTotal
  intro p _
  rw [swapTotal worlds salts]
  apply congrTotal
  intro s _
  rw [← permTotal (exchangeUniform (index p s) worlds once every),mapTotal]
  simp only [exchange,put,if_true]

include once every unique inj in
/-- One real experiment versus its independent-digest hybrid. Divide by
    |worlds| |masks| |salts| to obtain q / |salts|. -/
theorem hybrid :
    Near (real worlds salts masks observe index msg)
      (ideal worlds salts masks observe msg) (worlds.length*(masks.length*q)) := by
  rw [reindexed worlds salts masks observe index msg once every]
  unfold ideal
  apply allNear
  intro w
  apply allNear
  intro p
  exact adaptive salts unique (index p) (inj p) w.1 w.2 (observe w.2 (msg w.2 p))

/-- Exact mixture for an arbitrary prior over public prefixes (the list
    can repeat), with a separate message permutation at each prefix. -/
theorem mixture (other : D → M → Y)
    (law : ∀ d, (masks.map (msg d)).Perm (masks.map (other d))) :
    ideal worlds salts masks observe msg = ideal worlds salts masks observe other := by
  unfold ideal
  apply congrTotal
  intro w _
  have h := permTotal (law w.2) (fun y => total salts (fun _ => mark ((observe w.2 y).eval w.1)))
  simpa only [mapTotal] using h

include once every unique inj in
/-- The two witnesses may use different private addresses and different
    deterministic message computations. -/
theorem both (otherIndex : M → S → I) (other : D → M → Y)
    (inj' : ∀ p, Function.Injective (otherIndex p))
    (law : ∀ d, (masks.map (msg d)).Perm (masks.map (other d))) :
    Near (real worlds salts masks observe index msg)
      (real worlds salts masks observe otherIndex other)
      (2 * (worlds.length * (masks.length*q))) := by
  have a := hybrid worlds salts masks observe index msg once every unique inj
  have b := hybrid worlds salts masks observe otherIndex other once every unique inj'
  rw [mixture worlds salts masks observe msg other law] at a
  rw [Nat.two_mul]
  exact combine a ⟨b.2,b.1⟩

#print axioms adaptive
#print axioms exchangeUniform
#print axioms reindexed
#print axioms hybrid
#print axioms mixture
#print axioms both
end
end ClassicalTable
