import FastpqWriteOrder
import FastpqWritePermits

/-! Numeric checks in Core's quantity capture. Inputs are the projections
of the two Worlds, with missing quantities read as zero. The pre-state
loop carries one prior write. The post-state loop peeks one row ahead.
The lifecycle and retirement checks run separately. No equality of the
two World projections is required at a key absent from this plan. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_pre_state_matches(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn quantity_post_state_matches(
namespace Fastpq.Security.WriteProjection
open WritePermits (Write)
set_option maxHeartbeats 700000

variable {K : Type}

/-- Link each occurrence to the value produced by its predecessor. -/
def continuous : Nat → List (Write K) → Prop
  | _, [] => True
  | start, x :: xs => x.before = start ∧ continuous x.after xs

def Chain (start finish : Nat) (xs : List (Write K)) : Prop :=
  continuous start xs ∧ ∀ x, xs.getLast? = some x → x.after = finish

variable [DecidableEq K]

def rows (k : K) (xs : List (Write K)) := xs.filter fun x => decide (x.key = k)

def expected (initial : K → Nat) (previous : Option (K × Nat)) (k : K) :=
  match previous with
  | none => initial k
  | some (prior,after) => if prior = k then after else initial k

def pre (initial : K → Nat) : Option (K × Nat) → List (Write K) → Bool
  | _, [] => true
  | previous, x :: xs =>
    decide (x.before = expected initial previous x.key) && pre initial (some (x.key,x.after)) xs

def peek (k : K) : List (Write K) → Bool
  | [] => false
  | x :: _ => decide (x.key = k)

def post (final : K → Nat) : List (Write K) → Bool
  | [] => true
  | x :: xs => (peek x.key xs || decide (x.after = final x.key)) && post final xs

def check (rank : K → Nat) (initial final : K → Nat) (xs : List (Write K)) : Bool :=
  let order := WriteOrder.ordered (fun x => rank x.key) xs
  pre initial none order && post final order

variable {rank : K → Nat} {initial final : K → Nat} {xs : List (Write K)} {x : Write K}

private theorem same (x : Write K) (xs : List (Write K)) :
    rows x.key (x :: xs) = x :: rows x.key xs := by simp [rows]

private theorem other {k : K} (ne : x.key ≠ k) :
    rows k (x :: xs) = rows k xs := by simp [rows,ne]

private theorem occurs {k : K} (nonempty : rows k xs ≠ []) :
    ∃ y ∈ xs, y.key = k := by
  apply Classical.byContradiction
  intro absent
  apply nonempty
  apply List.filter_eq_nil_iff.mpr
  exact fun y mem hit => absent ⟨y,mem,of_decide_eq_true hit⟩

/-- Whenever the loop leaves a key, sorting ensures that the next row
cannot inherit a value for that key from the earlier run. -/
private theorem forward {previous : Option (K × Nat)} {k : K}
    (inj : Function.Injective rank) (ne : x.key ≠ k)
    (below : ∀ p, previous = some p → rank p.1 ≤ rank x.key)
    (above : ∀ y ∈ xs, rank x.key ≤ rank y.key) :
    continuous (expected initial (some (x.key,x.after)) k) (rows k xs) ↔
      continuous (expected initial previous k) (rows k xs) := by
  by_cases empty : rows k xs = []
  · simp [empty,continuous]
  obtain ⟨y,mem,eq⟩ := occurs empty
  have le := above y mem
  rw [eq] at le
  cases previous with
  | none => simp [expected,ne]
  | some p =>
    have neq : p.1 ≠ k := by
      intro equal
      have lo := below p rfl
      rw [equal] at lo
      exact ne (inj (Nat.le_antisymm le lo))
    simp [expected,ne,neq]

private theorem previous_iff {previous : Option (K × Nat)}
    (inj : Function.Injective rank)
    (ordered : xs.Pairwise fun a b => rank a.key ≤ rank b.key)
    (lower : ∀ p, previous = some p → ∀ x ∈ xs, rank p.1 ≤ rank x.key) :
    pre initial previous xs = true ↔
      ∀ k, continuous (expected initial previous k) (rows k xs) := by
  induction xs generalizing previous with
  | nil => simp [pre,rows,continuous]
  | cons x xs ih =>
    obtain ⟨above,tail⟩ := List.pairwise_cons.mp ordered
    have below := fun p h => lower p h x List.mem_cons_self
    have next : ∀ p, some (x.key,x.after) = some p → ∀ y ∈ xs, rank p.1 ≤ rank y.key := by
      rintro _ eq
      cases eq
      exact above
    rw [pre,Bool.and_eq_true,decide_eq_true_eq,ih tail next]
    constructor
    · rintro ⟨head,rest⟩ k
      by_cases eq : x.key = k
      · subst k
        rw [same,continuous]
        exact ⟨head,by simpa [expected] using rest x.key⟩
      · rw [other eq]
        exact (forward inj eq below above).mp (rest k)
    · intro full
      have head := full x.key
      rw [same,continuous] at head
      refine ⟨head.1,fun k => ?_⟩
      by_cases eq : x.key = k
      · subst k
        simpa [expected] using head.2
      · exact (forward inj eq below above).mpr (by rw [← other eq];exact full k)

private theorem peek_iff (inj : Function.Injective rank)
    (ordered : (x :: xs).Pairwise fun a b => rank a.key ≤ rank b.key) :
    peek x.key xs = true ↔ rows x.key xs ≠ [] := by
  cases xs with
  | nil => simp [peek,rows]
  | cons y ys =>
    rw [peek,decide_eq_true_eq]
    constructor
    · intro eq
      simp [rows,eq]
    · intro nonempty
      obtain ⟨z,mem,eq⟩ := occurs nonempty
      rcases List.mem_cons.mp mem with rfl|later
      · exact eq
      · obtain ⟨le,tail⟩ := List.pairwise_cons.mp ordered
        have upper := (List.pairwise_cons.mp tail).1 z later
        rw [eq] at upper
        exact inj (Nat.le_antisymm upper (le y List.mem_cons_self))

private def ends (final : K → Nat) (xs : List (Write K)) :=
  ∀ k w, (rows k xs).getLast? = some w → w.after = final k

private theorem ends_cons : ends final (x :: xs) ↔
    (rows x.key xs ≠ [] ∨ x.after = final x.key) ∧ ends final xs := by
  constructor
  · intro h
    constructor
    · by_cases empty : rows x.key xs = []
      · exact .inr (h x.key x (by simp [same,empty]))
      · exact .inl empty
    · intro k w last
      apply h k w
      by_cases eq : x.key = k
      · subst k
        rw [same,List.getLast?_cons_of_ne_nil (by intro empty; simp [empty] at last)]
        exact last
      · rw [other eq];exact last
  · rintro ⟨head,tail⟩ k w last
    by_cases eq : x.key = k
    · subst k
      rw [same] at last
      by_cases empty : rows x.key xs = []
      · simp [empty] at last
        subst w
        exact head.resolve_left (by simp [empty])
      · rw [List.getLast?_cons_of_ne_nil empty] at last
        exact tail _ _ last
    · rw [other eq] at last
      exact tail _ _ last

private theorem post_iff (inj : Function.Injective rank)
    (ordered : xs.Pairwise fun a b => rank a.key ≤ rank b.key) :
    post final xs = true ↔ ends final xs := by
  induction xs with
  | nil => simp [post,ends,rows]
  | cons x xs ih =>
    rw [post,Bool.and_eq_true,Bool.or_eq_true,decide_eq_true_eq,peek_iff inj ordered,
      ih ordered.of_cons,ends_cons]

theorem ordered_rows (inj : Function.Injective rank) (xs : List (Write K)) (k : K) :
    rows k (WriteOrder.ordered (fun x => rank x.key) xs) = rows k xs := by
  simpa only [rows,inj.eq_iff] using
    WriteOrder.subsequence (fun x : Write K => rank x.key) xs (rank k)

/-- Each touched key starts at the projected initial quantity. Every
subsequent write in business order consumes its predecessor's output,
and the final occurrence supplies the projected post-state. -/
theorem check_iff (inj : Function.Injective rank) :
    check rank initial final xs = true ↔ ∀ k, Chain (initial k) (final k) (rows k xs) := by
  have order := WriteOrder.sorted (fun x : Write K => rank x.key) xs
  simp only [check,Bool.and_eq_true,previous_iff (previous := none) inj order (by simp),post_iff inj order,
    ends,expected,ordered_rows inj,Chain]
  exact ⟨fun ⟨a,b⟩ k => ⟨a k,b k⟩,fun h => ⟨fun k => (h k).1,fun k => (h k).2⟩⟩

theorem first {k : K} (inj : Function.Injective rank) (ok : check rank initial final xs = true)
    (hit : (rows k xs).head? = some x) : x.before = initial k := by
  have h := ((check_iff inj).mp ok k).1
  cases e : rows k xs with
  | nil => simp [e] at hit
  | cons w ws =>
    rw [e] at hit h
    cases hit
    exact h.1

theorem last {k : K} (inj : Function.Injective rank) (ok : check rank initial final xs = true)
    (hit : (rows k xs).getLast? = some x) : x.after = final k :=
  ((check_iff inj).mp ok k).2 x hit

theorem adjacent {k : K} {left right : List (Write K)} {y : Write K}
    (inj : Function.Injective rank) (ok : check rank initial final xs = true)
    (hit : rows k xs = left ++ x :: y :: right) : x.after = y.before := by
  have h := ((check_iff inj).mp ok k).1
  rw [hit] at h
  suffices ∀ n, continuous n (left ++ x :: y :: right) → x.after = y.before from this _ h
  clear h hit
  induction left with
  | nil => exact fun _ run => run.2.1.symm
  | cons w ws ih => exact fun _ run => ih w.after run.2

end Fastpq.Security.WriteProjection
