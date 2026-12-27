import Fastpq.Security.RuntimeStore

/-! The innermost node is at the head of the thread-local scope chain.
A layer name stands for the identity of its original counter pair. The
eight cached slots hold the first eight visible identities. A walk of
a long chain scans the original slices, including hidden aliases. -/

-- Rust: crates/norito/src/core/budget_scope.rs::fn ptr_eq(&self, other: &Self)
-- Rust: crates/norito/src/core/budget_scope.rs::const VISIBLE_LAYERS:
-- Rust: crates/norito/src/core/budget_scope.rs::fn contains(self, candidate:
-- Rust: crates/norito/src/core/budget_scope.rs::fn get(self, index: usize)
-- Rust: crates/norito/src/core/budget_scope.rs::fn walk(self, index: usize)
-- Rust: crates/norito/src/core/budget_scope.rs::fn chained_node<'a>(
-- Rust: crates/norito/src/core/budget_scope.rs::fn install(node:
-- Rust: crates/norito/src/core/budget_scope.rs::impl Drop for Restore {
-- Rust: crates/norito/src/core/budget_scope.rs::fn with_layers<R>(
-- Rust: crates/norito/src/core/decode_attempt.rs::fn layers_in_order<'a>(

namespace Fastpq.Security.Runtime

abbrev Chain := List (List Address)

/-- Only the first occurrence of a counter in the current slice is
visible, and only if the outer chain did not already contain it. -/
def fresh (prior : List Address) : List Address → List Address
  | [] => []
  | x :: xs =>
    if x ∈ prior then fresh (x :: prior) xs
    else x :: fresh (x :: prior) xs

def visible : Chain → List Address
  | [] => []
  | xs :: rest => visible rest ++ fresh rest.flatten xs

theorem fresh_mem (prior xs : List Address) (i : Address) :
    i ∈ fresh prior xs ↔ i ∈ xs ∧ i ∉ prior := by
  induction xs generalizing prior with
  | nil => simp [fresh]
  | cons x xs ih =>
    rw [fresh]
    split
    · next h =>
      simp only [ih,List.mem_cons]
      by_cases eq : i = x
      · subst i; simp [h]
      · simp [eq]
    · next h =>
      simp only [List.mem_cons,ih]
      by_cases eq : i = x
      · subst i; simp [h]
      · simp [eq]

theorem visible_mem (c : Chain) (i : Address) :
    i ∈ visible c ↔ i ∈ c.flatten := by
  induction c with
  | nil => simp [visible]
  | cons xs rest ih =>
    simp only [visible,List.mem_append,ih,fresh_mem,List.flatten_cons]
    exact ⟨fun h => h.elim Or.inr (fun p => Or.inl p.1),
      fun h => if hi : i ∈ rest.flatten then Or.inl hi else Or.inr ⟨h.resolve_right hi,hi⟩⟩

theorem distinct (c : Chain) : (visible c).Nodup := by
  have aux (prior xs : List Address) : (fresh prior xs).Nodup := by
    induction xs generalizing prior with
    | nil => exact List.nodup_nil
    | cons x xs ih =>
      rw [fresh]
      split
      · exact ih _
      · rw [List.nodup_cons]
        exact ⟨by simp [fresh_mem],ih _⟩
  induction c with
  | nil => exact List.nodup_nil
  | cons xs rest ih =>
    rw [visible,List.nodup_append]
    refine ⟨ih,aux _ _,?_⟩
    rintro i hi j hj rfl
    exact ((fresh_mem _ _ _).mp hj).2 ((visible_mem _ _).mp hi)

/-- The positional walk advances its index only at visible entries. -/
def scan (prior : List Address) : List Address → Nat → Option Address
  | [],_ => none
  | x :: xs,i =>
    if x ∈ prior then scan (x :: prior) xs i
    else if i = 0 then some x else scan (x :: prior) xs (i-1)

private theorem scan_exact (prior xs : List Address) (i : Nat) :
    scan prior xs i = (fresh prior xs)[i]? := by
  induction xs generalizing prior i with
  | nil => simp [scan,fresh]
  | cons x xs ih =>
    rw [scan,fresh]
    split
    · exact ih _ _
    · cases i <;> simp [ih]

def walkChain : Chain → Nat → Option Address
  | [],_ => none
  | xs :: rest,i =>
    let p := (visible rest).length
    if p ≤ i then scan rest.flatten xs (i-p) else walkChain rest i

theorem walk_exact (c : Chain) (i : Nat) : walkChain c i = (visible c)[i]? := by
  induction c with
  | nil => simp [walkChain,visible]
  | cons xs rest ih =>
    rw [walkChain,visible]
    split
    · next h => exact (scan_exact _ _ _).trans (List.getElem?_append_right h).symm
    · next h => exact ih.trans (List.getElem?_append_left (Nat.lt_of_not_ge h)).symm

def lookup (c : Chain) (i : Nat) : Option Address :=
  if (visible c).length ≤ 8 then ((visible c).take 8)[i]? else walkChain c i

theorem lookup_exact (c : Chain) (i : Nat) : lookup c i = (visible c)[i]? := by
  unfold lookup
  split
  · next h =>
    rw [List.getElem?_take]
    split
    · rfl
    · rw [List.getElem?_eq_none (by omega : (visible c).length ≤ i)]
  · exact walk_exact c i

def splitAt (n start : Nat) := if n ≤ 1 then 0 else min start n

def ordered {α : Type} (xs : List α) (split : Nat) := xs.drop split ++ xs.take split

/-- Enumerate the rotated indices before resolving addresses. -/
def indices (c : Chain) (start : Nat) :=
  let n := (visible c).length
  ordered (List.range n) (splitAt n start)

/-- Every expect in the Rust iterator resolves to a visible owner. -/
theorem indices_exact (c : Chain) (start : Nat) :
    (indices c start).map (lookup c) =
      (ordered (visible c) (splitAt (visible c).length start)).map some := by
  have eq : (List.range (visible c).length).map (lookup c) = (visible c).map some := by
    apply List.ext_getElem (by simp)
    intro i hi hj
    have valid : i < (visible c).length := by simpa using hj
    simp [lookup_exact,List.getElem?_eq_getElem valid]
  simp only [indices,ordered,List.map_append,List.map_drop,List.map_take,eq]

def layers (c : Chain) (start : Nat) :=
  (indices c start).filterMap (lookup c)

theorem layers_exact (c : Chain) (start : Nat) :
    layers c start = ordered (visible c) (splitAt (visible c).length start) := by
  have h := congrArg (List.filterMap id) (indices_exact c start)
  simpa [List.filterMap_map,Function.comp_def,layers] using h

theorem layers_nodup (c : Chain) (start : Nat) : (layers c start).Nodup := by
  rw [layers_exact,ordered]
  apply List.perm_append_comm.nodup
  rw [List.take_append_drop]
  exact distinct c

structure Scope where
  head : Chain
  depth : Nat

structure Thread where
  scope : Scope
  store : Store

def install (t : Thread) (ids : List Address) (depth : Nat) : Thread :=
  { t with scope := ⟨ids :: t.scope.head,max t.scope.depth depth⟩ }

def restore (saved : Scope) (t : Thread) := { t with scope := saved }

/-- The body carries its store on both return and unwind. -/
def withLayers {α ε : Type} (t : Thread) (ids : List Address) (depth : Nat)
    (body : Thread → Except ε α × Thread) : Except ε α × Thread :=
  let (out, after) := body (install t ids depth)
  (out,restore t.scope after)

theorem guard_exit {α ε : Type} (t : Thread) (ids : List Address) (depth : Nat)
    (body : Thread → Except ε α × Thread) (out : Except ε α) (after : Thread)
    (h : body (install t ids depth) = (out,after)) :
    withLayers t ids depth body = (out,⟨t.scope,after.store⟩) := by
  rw [withLayers,h]
  rfl

end Fastpq.Security.Runtime
