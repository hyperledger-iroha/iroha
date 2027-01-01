import Std

/-!
Linear map of the source support, with field values already embedded
in the evaluation field. The placement hypothesis is the ordinary
word rank rule in point::scatter. No table or commitment is public.
-/
namespace Gap.Support
open Lean.Grind

def size : Nat := 2^20
def free : Nat := size - 64
def words : Nat := 983704
def core : Nat := words - 2*173
def anchor (k : Nat) := 983778 + k

abbrev Spot := Nat × Option Nat

/-- Order is immaterial here. Labels are identified by physical position. -/
def early : List Spot :=
  (List.range 20).flatMap fun i =>
    let j := if i = 0 then 0 else 2^i
    (List.range 2).flatMap fun k =>
      if i = 0 ∨ i = 19 then [(j+k,some (anchor 0))]
      else [(j+k,none), (3*j+k,some (anchor 0))]

def tail : List Spot :=
  (List.range 16).map fun k =>
    (size-16+k, if k%4 = (k/4)%2 then some (anchor (k/8)) else none)

def spots := early ++ tail
def before (i : Nat) := spots.countP fun p => decide (p.1 < i)

set_option maxRecDepth 8000 in
set_option maxHeartbeats 2000000 in
theorem labels :
    early.length = 76 ∧ spots.length = 92 ∧
    (spots.map Prod.fst).Nodup ∧
    (spots.map Prod.snd).count (some (anchor 0)) = 42 ∧
    (spots.map Prod.snd).count (some (anchor 1)) = 2 ∧
    (spots.map Prod.snd).count none = 48 ∧
    (∀ p ∈ early, p.1 < words-2) ∧
    (∀ p ∈ tail, size-16 ≤ p.1) ∧
    (∀ p ∈ spots, p.1 < size ∧ ∀ j ∈ p.2, j < free) := by decide +kernel

theorem width (occupied : Nat) (small : occupied + 456 ≤ 2^19) :
    occupied ≤ core ∧ occupied + (words-core) + spots.length + 18 ≤ 2^19 ∧
    433563 + (words-core) + spots.length + 18 = 434019 := by
  rw [labels.2.1]
  unfold core words
  omega

/-- Each ordinary slot skips exactly the labels strictly below it. -/
def Layout (pos : Nat → Nat) : Prop :=
  ∀ j, j < words → pos j = j + before (pos j) ∧ pos j ∉ spots.map Prod.fst

theorem bounded {pos : Nat → Nat} (ok : Layout pos) (j : Nat) (h : j < words) :
    j ≤ pos j ∧ pos j < free := by
  have m := (ok j h).1
  have n : before (pos j) ≤ 92 := by
    rw [← labels.2.1]
    exact List.countP_le_length
  unfold words at h
  unfold free size
  omega

theorem physical {pos : Nat → Nat} (ok : Layout pos) (k : Nat) (hk : k < 2) :
    pos (words-2+k) = anchor k := by
  let j := words-2+k
  have hj : j < words := by unfold j words; omega
  obtain ⟨lo,hi⟩ := bounded ok j hj
  obtain ⟨ne,_,_,_,_,_,e,t,_⟩ := labels
  have a : early.countP (fun p => decide (p.1 < pos j)) = early.length := by
    apply List.countP_eq_length.mpr
    intro p hp
    exact decide_eq_true (Nat.lt_of_lt_of_le (e p hp) (Nat.le_trans (Nat.le_add_right _ k) lo))
  have b : tail.countP (fun p => decide (p.1 < pos j)) = 0 := by
    apply List.countP_eq_zero.mpr
    intro p hp
    have := t p hp
    rw [decide_eq_true_eq]
    unfold free at hi
    omega
  have s := (ok j hj).1
  unfold before spots at s
  rw [List.countP_append,a,b,ne] at s
  unfold j words at s
  unfold anchor words
  omega

theorem distinct {pos : Nat → Nat} (ok : Layout pos) (i j : Nat)
    (hi : i < words) (hj : j < words) (eq : pos i = pos j) : i = j := by
  have a := (ok i hi).1
  have b := (ok j hj).1
  rw [eq] at a
  omega

theorem block_separate {pos : Nat → Nat} (ok : Layout pos) (k : Nat) (hk : k < 18) :
    free+k < size ∧ free+k ∉ spots.map Prod.fst ∧
      ∀ i, i < words → pos i < free+k := by
  obtain ⟨_,_,_,_,_,_,e,t,_⟩ := labels
  refine ⟨by unfold free size; omega, ?_, fun i hi => Nat.lt_of_lt_of_le (bounded ok i hi).2
    (Nat.le_add_right _ _)⟩
  intro h
  obtain ⟨p,hp,whereAt⟩ := List.mem_map.mp h
  unfold free size at whereAt
  rcases List.mem_append.mp hp with he|ht
  · have lt := e p he
    unfold words at lt
    omega
  · have ge := t p ht
    unfold size at ge
    omega

variable {E : Type} [Field E]
abbrev Cell (E : Type) := Spot × E

def bump (p : Nat) (v : E) (i : Nat) : E := if i = p then v else 0

/-- Many distinct label positions can subtract from the same anchor. -/
def entry (p : Spot) (v : E) (i : Nat) :=
  match p.2 with
  | none => bump p.1 v i
  | some j => bump p.1 v i - bump j v i

def weight (w : Nat → E) (p : Spot) :=
  match p.2 with
  | none => w p.1
  | some j => w p.1 - w j

def expand : List (Cell E) → Nat → E
  | [], _ => 0
  | (p,v)::xs, i => entry p v i + expand xs i

def project (w : Nat → E) : List (Cell E) → E
  | [] => 0
  | (p,v)::xs => weight w p * v + project w xs

def dot (w x : Nat → E) : Nat → E
  | 0 => 0
  | n+1 => dot w x n + w n * x n

private theorem dotAdd (w x y : Nat → E) (n : Nat) :
    dot w (fun i => x i + y i) n = dot w x n + dot w y n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

private theorem dotSub (w x y : Nat → E) (n : Nat) :
    dot w (fun i => x i - y i) n = dot w x n - dot w y n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

private theorem single (w : Nat → E) (p : Nat) (v : E) (n : Nat) :
    dot w (bump p v) n = if p < n then w p * v else 0 := by
  induction n with
  | zero => simp [dot]
  | succ n ih =>
    rw [dot,ih,bump]
    split <;> split <;> split <;> grind

def safe (p : Spot) := p.1 < size ∧ ∀ j ∈ p.2, j < free

theorem transpose (w : Nat → E) (xs : List (Cell E))
    (inRange : ∀ p ∈ xs, safe p.1) :
    dot w (expand xs) size = project w xs := by
  induction xs with
  | nil =>
    change dot w (fun _ => 0) size = 0
    suffices ∀ n, dot w (fun _ => 0) n = 0 from this size
    intro n
    induction n with
    | zero => rfl
    | succ n ih => rw [dot,ih]; grind
  | cons a xs ih =>
    obtain ⟨⟨p,j⟩,v⟩ := a
    obtain ⟨bound,anchorBound⟩ := inRange _ List.mem_cons_self
    have rest := ih fun x h => inRange x (List.mem_cons_of_mem _ h)
    change dot w (fun i => entry (p,j) v i + expand xs i) size =
      weight w (p,j) * v + project w xs
    rw [dotAdd,rest]
    change p < size at bound
    cases j with
    | none =>
      change dot w (bump p v) size + project w xs = w p * v + project w xs
      rw [single,if_pos bound]
    | some j =>
      have h : j < size := Nat.lt_trans (anchorBound j rfl) (by decide : free < size)
      change dot w (fun i => bump p v i - bump j v i) size + project w xs =
        (w p - w j) * v + project w xs
      rw [dotSub,single,single,if_pos bound,if_pos h]
      grind

def raw (pos : Nat → Nat) (v : Nat → E) (start count : Nat) : List (Cell E) :=
  (List.range' start count).map fun i => ((pos i, none), v i)

def extra (p b : Nat → E) : List (Cell E) :=
  spots.map (fun s => (s,p s.1)) ++
    (List.range 18).map fun i => ((free+i,none),b i)

def compact (pos : Nat → Nat) (o : Nat) (v p b : Nat → E) :=
  raw pos v 0 o ++ raw pos v core (words-core) ++ extra p b

omit [Field E] in
theorem compact_length (pos : Nat → Nat) (o : Nat) (v p b : Nat → E) :
    (compact pos o v p b).length = o + 456 := by
  simp only [compact,raw,extra,List.length_append,List.length_map,List.length_range',
    List.length_range,labels.2.1]
  unfold core words
  omega

omit [Field E] in
theorem compact_range {pos : Nat → Nat} (ok : Layout pos) (o : Nat) (v p b : Nat → E)
    (small : o ≤ core) : ∀ c ∈ compact pos o v p b, safe c.1 := by
  have bound (s n : Nat) (lim : s+n ≤ words) :
      ∀ c ∈ raw pos v s n, safe c.1 := by
    intro c hc
    obtain ⟨i,hi,rfl⟩ := List.mem_map.mp hc
    obtain ⟨k,hk,e⟩ := List.mem_range'.mp hi
    have hh := (bounded ok i (by omega)).2
    exact ⟨Nat.lt_trans hh (by decide : free < size), by simp⟩
  intro c hc
  simp only [compact,List.mem_append] at hc
  rcases hc with (h|h)|h
  · exact bound 0 o (by unfold core at small; omega) c h
  · exact bound core (words-core) (by unfold core; omega) c h
  · rcases List.mem_append.mp h with h|h
    · obtain ⟨s,hs,rfl⟩ := List.mem_map.mp h
      exact labels.2.2.2.2.2.2.2.2 s hs
    · obtain ⟨i,hi,rfl⟩ := List.mem_map.mp h
      have := List.mem_range.mp hi
      change safe (free+i,none)
      exact ⟨by unfold free size; omega, by simp⟩

private theorem omit_zeros (xs ys : List (Cell E)) (pos : Nat → Nat) (v : Nat → E)
    (indices : List Nat) (zero : ∀ j ∈ indices, v j = 0) :
    expand (xs ++ indices.map (fun i => ((pos i,none),v i)) ++ ys) = expand (xs ++ ys) := by
  induction xs with
  | nil =>
    rw [List.nil_append,List.nil_append]
    induction indices with
    | nil => rfl
    | cons i is ih =>
      funext j
      rw [List.map_cons,List.cons_append,expand,ih (fun k h => zero k (List.mem_cons_of_mem i h)),
        zero i List.mem_cons_self]
      simp only [entry,bump,ite_self]
      grind
  | cons x xs ih =>
    obtain ⟨p,t⟩ := x
    funext j
    simp only [List.cons_append,expand,ih]

theorem complete {pos : Nat → Nat} (ok : Layout pos) (o : Nat) (v p b w : Nat → E)
    (small : o ≤ core) (zero : ∀ j, o ≤ j → j < core → v j = 0) :
    let full := raw pos v 0 words ++ extra p b
    let kept := compact pos o v p b
    expand full = expand kept ∧ dot w (expand full) size = project w kept := by
  have split : List.range' 0 words =
      List.range' 0 o ++ List.range' o (core-o) ++ List.range' core (words-core) := by
    have h := List.range'_append_1 (s := 0) (m := o) (n := core-o)
    rw [Nat.zero_add,Nat.add_sub_of_le small] at h
    rw [h]
    have f := List.range'_append_1 (s := 0) (m := core) (n := words-core)
    rw [Nat.zero_add,Nat.add_sub_of_le (show core ≤ words by unfold core; omega)] at f
    exact f.symm
  have eq : expand (raw pos v 0 words ++ extra p b) = expand (compact pos o v p b) := by
    unfold compact raw
    rw [split,List.map_append,List.map_append,List.append_assoc _ _ (extra p b),
      List.append_assoc _ _ (extra p b)]
    apply omit_zeros
    intro j hj
    obtain ⟨k,hk,e⟩ := List.mem_range'.mp hj
    exact zero j (by omega) (by omega)
  dsimp only
  exact ⟨eq,by rw [eq,transpose w _ (compact_range ok o v p b small)]⟩

end Gap.Support
#print axioms Gap.Support.transpose
#print axioms Gap.Support.compact_length
#print axioms Gap.Support.complete
#print axioms Gap.Support.labels
#print axioms Gap.Support.physical
#print axioms Gap.Support.block_separate
