import FastpqHeapBuild
import Fastpq.Security.RuntimeStorage

/-! The sibling pushes of MultiproofPlan::new on a 64-bit target.
Each element represents a pair of usize fields. The input list records
the missing siblings in traversal order. Other plan operations are
outside this projection. Grants describe the allocator responses for
one vector, including successful reallocations that preserve old slots. -/

-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::pub(super) fn new(
namespace Fastpq.Security.HeapGrowth
open Runtime.Storage (Buffer image push push_exact slice slice_exact deallocate release_exact)
open HeapBuild (grow growth)
variable {α : Type}

/-- Old and requested backing sizes in bytes. -/
abbrev Grant := Nat → Nat → Bool

inductive Reason where
  | arithmetic
  | limit
  | layout
  | denied (asked : Nat)

def reserve (g : Grant) (limit n cap : Nat) : Except Reason Nat :=
  if 2^64 ≤ n+1 then .error .arithmetic
  else if limit < n+1 then .error .limit
  else if n < cap then .ok cap
  else
    let next := max (Runtime.Vec.minimum 16) (max (2*cap) (n+1))
    if next*16 < 2^63 then
      if g (cap*16) (next*16) then .ok next else .error (.denied (next*16))
    else .error .layout

/-- The layout and grant are needed only at full capacity. -/
def Allows (g : Grant) (limit n : Nat) : Prop :=
  n+1 < 2^64 ∧ n+1 ≤ limit ∧
  (n = grow n → grow (n+1)*16 < 2^63 ∧ g (grow n*16) (grow (n+1)*16) = true)

def Ready (g : Grant) (limit n : Nat) : Prop := ∀ i, i < n → Allows g limit i

theorem reserved (g : Grant) (limit n : Nat) (ok : Allows g limit n) :
    reserve g limit n (grow n) = .ok (grow (n+1)) := by
  have bound := (growth n).1
  have good := ok.2.2
  simp only [reserve,Nat.not_le_of_gt ok.1,Nat.not_lt_of_ge ok.2.1,↓reduceIte,
    show Runtime.Vec.minimum 16 = 4 from rfl]
  by_cases space : n < grow n
  · simp [grow,space]
  · obtain ⟨fit,grant⟩ := good (by omega)
    simp only [grow,space,↓reduceIte] at fit grant ⊢
    simp [fit,grant]

/-- A growing allocation transfers the old capacity's slots, leaving
new slots uninitialized. -/
def move (old next : Nat) (b : Buffer α) : Buffer α :=
  if old = next then b else ⟨b.len,fun i => if i < old then b.slot i else none⟩

theorem moved (old next : Nat) (xs : List α) (room : xs.length ≤ old) :
    move old next (image xs) = image xs := by
  unfold move
  split
  · rfl
  simp only [image,Buffer.mk.injEq,true_and]
  funext i
  split
  · rfl
  · rw [List.getElem?_eq_none (by omega)]

inductive Outcome (α : Type) where
  | returned (capacity : Nat) (contents : Buffer α)
  | stopped (why : Reason) (released : Nat) (dropped : List (Option α))

def feed (g : Grant) (limit : Nat) : Nat → Buffer α → List α → Option (Outcome α)
  | cap,b,[] => some (.returned cap b)
  | cap,b,x::xs =>
    match reserve g limit b.len cap with
    | .error why => some (.stopped why (deallocate cap 16) (slice b))
    | .ok next => (push next (move cap next b) x).bind fun b' => feed g limit next b' xs

def run (g : Grant) (limit : Nat) (xs : List α) :=
  feed g limit 0 (image []) xs

theorem prefix_run (g : Grant) (limit : Nat) (done xs tail : List α)
    (ok : ∀ i, done.length ≤ i → i < done.length + xs.length → Allows g limit i) :
    feed g limit (grow done.length) (image done) (xs ++ tail) =
      feed g limit (grow (done ++ xs).length) (image (done ++ xs)) tail := by
  induction xs generalizing done with
  | nil => simp
  | cons x xs ih =>
    have yes := ok done.length (Nat.le_refl _) (by simp)
    have free : done.length < grow (done.length+1) := (growth _).1
    rw [List.cons_append,feed,show (image done).len = done.length from rfl,reserved _ _ _ yes]
    simp only [moved _ _ _ (growth _).1,push_exact _ _ _ free,Option.bind_some]
    have more := ih (done ++ [x]) (by
      intro i hi hj
      simp only [List.length_append,List.length_singleton] at hi hj
      apply ok i (by omega)
      simp only [List.length_cons]
      omega)
    simpa only [List.length_append,List.length_nil,List.append_assoc,List.singleton_append,
      List.length_cons,Nat.add_assoc,Nat.add_comm 1] using more

theorem appended (g : Grant) (limit : Nat) (xs tail : List α)
    (ok : Ready g limit xs.length) :
    run g limit (xs ++ tail) = feed g limit (grow xs.length) (image xs) tail := by
  simpa only [run,List.length_nil,grow,List.nil_append] using
    prefix_run g limit [] xs tail (by intro i _ h; apply ok; simpa using h)

theorem success (g : Grant) (limit : Nat) (xs : List α) (ok : Ready g limit xs.length) :
    run g limit xs = some (.returned (grow xs.length) (image xs)) := by
  simpa only [List.append_nil,feed] using appended g limit xs [] ok

/-- The failed item and suffix are absent from drop. The old allocation
is released at full capacity, even if only partially initialized. -/
theorem refusal (g : Grant) (limit : Nat) (xs : List α) (x : α) (tail : List α)
    (why : Reason) (ok : Ready g limit xs.length)
    (fail : reserve g limit xs.length (grow xs.length) = .error why) :
    run g limit (xs ++ x::tail) = some (.stopped why (grow xs.length*16) (xs.map some)) := by
  rw [appended _ _ _ _ ok,feed,show (image xs).len = xs.length from rfl,fail]
  simp only [release_exact,slice_exact]

private theorem rejected (g : Grant) (limit n : Nat) (bad : ¬ Allows g limit n) :
    ∃ why, reserve g limit n (grow n) = .error why := by
  simp only [reserve,show Runtime.Vec.minimum 16 = 4 from rfl]
  split
  · exact ⟨_,rfl⟩
  split
  · exact ⟨_,rfl⟩
  by_cases space : n < grow n
  · exact False.elim (bad ⟨by omega,by omega,fun _ => by omega⟩)
  simp only [space,↓reduceIte]
  split
  · split
    · apply False.elim
      apply bad
      refine ⟨by omega,by omega,fun _ => ?_⟩
      simp only [grow,space,↓reduceIte]
      exact ⟨by assumption,by assumption⟩
    · exact ⟨_,rfl⟩
  · exact ⟨_,rfl⟩

/-- Any grant pattern either admits the entire vector or stops at the
first rejected item. There is no further allocation inside push. -/
theorem complete (g : Grant) (limit : Nat) (ys : List α) :
    (Ready g limit ys.length ∧ run g limit ys = some (.returned (grow ys.length) (image ys))) ∨
    ∃ xs x tail why, ys = xs ++ x::tail ∧ Ready g limit xs.length ∧
      reserve g limit xs.length (grow xs.length) = .error why ∧
      run g limit ys = some (.stopped why (grow xs.length*16) (xs.map some)) := by
  suffices ∀ (tail done : List α), ys = done ++ tail → Ready g limit done.length →
      Ready g limit ys.length ∨
      ∃ xs x rest why, ys = xs ++ x::rest ∧ Ready g limit xs.length ∧
        reserve g limit xs.length (grow xs.length) = .error why by
    rcases this ys [] (by simp) (by intro i hi; simp at hi) with ok | ⟨xs,x,rest,why,e,ok,fail⟩
    · exact .inl ⟨ok,success _ _ _ ok⟩
    · exact .inr ⟨xs,x,rest,why,e,ok,fail,e.symm ▸ refusal g limit xs x rest why ok fail⟩
  intro tail
  induction tail with
  | nil =>
    intro done e ok
    simp only [List.append_nil] at e
    exact .inl (e.symm ▸ ok)
  | cons x rest ih =>
    intro done e ok
    by_cases yes : Allows g limit done.length
    · apply ih (done ++ [x]) (by simp [e])
      intro i hi
      simp only [List.length_append,List.length_singleton] at hi
      by_cases eq : i = done.length
      · exact eq.symm ▸ yes
      · exact ok i (by omega)
    · obtain ⟨why,fail⟩ := rejected _ _ _ yes
      exact .inr ⟨done,x,rest,why,e,ok,fail⟩

example : run (fun _ size => decide (size ≤ 64)) 9 [0,1,2,3,4,5] =
    some (.stopped (.denied 128) 64 [some 0,some 1,some 2,some 3]) := by rfl

example : run (fun _ _ => true) 2 [0,1,2] =
    some (.stopped .limit 64 [some 0,some 1]) := by rfl

end Fastpq.Security.HeapGrowth
