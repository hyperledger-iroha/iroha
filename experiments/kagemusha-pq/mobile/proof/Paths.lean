import Adaptive

/-!
An explicit product of all per-answer groups on one complete path.
Coordinates are indexed by occurrence. Repeated queries are not collapsed.
-/

namespace UniformMask.Adaptive
open Lean.Grind

variable {M : Type u} {I : Type v} {Y : Type z} [AddCommGroup M] [AddCommGroup Y]

/-- A vector of coordinates indexed by round. -/
structure Coords (n : Nat) (Y : Type z) where
  atIndex : Fin n → Y

omit [AddCommGroup Y] in
theorem Coords.ext {n : Nat} {a b : Coords n Y}
    (h : ∀ k, a.atIndex k = b.atIndex k) : a = b := by
  exact congrArg Coords.mk (funext h)

instance {n : Nat} : AddCommGroup (Coords n Y) where
  zero := ⟨fun _ => 0⟩
  add a b := ⟨fun k => a.atIndex k + b.atIndex k⟩
  neg a := ⟨fun k => -a.atIndex k⟩
  sub a b := ⟨fun k => a.atIndex k - b.atIndex k⟩
  add_zero _ := Coords.ext (fun _ => AddCommMonoid.add_zero _)
  add_comm _ _ := Coords.ext (fun _ => AddCommMonoid.add_comm _ _)
  add_assoc _ _ _ := Coords.ext (fun _ => AddCommMonoid.add_assoc _ _ _)
  neg_add_cancel _ := Coords.ext (fun _ => AddCommGroup.neg_add_cancel _)
  sub_eq_add_neg _ _ := Coords.ext (fun _ => AddCommGroup.sub_eq_add_neg _ _)

def linear (rs : List (Row M I Y)) (m : M) : Coords rs.length Y :=
  ⟨fun k => (rs.get k).1.linear m⟩

def offset (rs : List (Row M I Y)) (i : I) : Coords rs.length Y :=
  ⟨fun k => (rs.get k).1.offset i⟩

def wanted (rs : List (Row M I Y)) : Coords rs.length Y :=
  ⟨fun k => (rs.get k).2⟩

theorem additive (rs : List (Row M I Y)) (m n : M) :
    linear rs (m+n) = linear rs m + linear rs n :=
  Coords.ext (fun k => (rs.get k).1.additive m n)

variable (p : Strategy M I Y)

/-- Equality of the transcript is exactly one simultaneous system of
equations on the original mask, even before assuming surjectivity. -/
theorem Strategy.event {t : List Y} {rs : List (Row M I Y)}
    (h : p.rows t = some rs) (i : I) (m : M) :
    p.run i m = t ↔ linear rs m + offset rs i = wanted rs := by
  rw [p.run_iff, h, matchesRows]
  constructor
  · intro all
    exact Coords.ext (fun k => all _ (rs.get_mem k))
  · intro eq r hr
    obtain ⟨k, rfl⟩ := List.mem_iff_get.mp hr
    exact congrArg (fun x => x.atIndex k) eq

theorem Strategy.event_sub {t : List Y} {rs : List (Row M I Y)}
    (h : p.rows t = some rs) (i : I) (m : M) :
    p.run i m = t ↔ linear rs m = wanted rs - offset rs i := by
  rw [p.event h, eq_comm (a := linear rs m), AddCommGroup.sub_eq_iff, eq_comm]

/-- Construct the path certificate from the actual row choices. -/
def Strategy.certificate {t : List Y} {rs : List (Row M I Y)}
    (h : p.rows t = some rs) (onto : Function.Surjective (linear rs)) :
    Certificate p.run t (Coords rs.length Y) where
  joint := ⟨linear rs, additive rs, onto⟩
  offset := offset rs
  wanted := wanted rs
  event := p.event h

/-- For lengths inconsistent with the stopping policy, every input gives
probability zero. No surjectivity hypothesis is needed in this case. -/
theorem Strategy.impossible [DecidableEq Y] {t : List Y} (h : p.rows t = none)
    (s : Enumeration M) (i : I) : (s.values.map (p.run i)).count t = 0 := by
  apply List.count_eq_zero.mpr
  intro ht
  obtain ⟨m, _, hm⟩ := List.mem_map.mp ht
  have bad := (p.run_iff i m t).mp hm
  rw [h, matchesRows] at bad
  exact bad

/-- A single path needs only its own joint surjectivity. -/
theorem Strategy.path_count [DecidableEq Y] (t : List Y)
    (onto : ∀ rs, p.rows t = some rs → Function.Surjective (linear rs))
    (s : Enumeration M) (i j : I) :
    (s.values.map (p.run i)).count t = (s.values.map (p.run j)).count t := by
  cases h : p.rows t with
  | none => rw [p.impossible h, p.impossible h]
  | some rs => exact (p.certificate h (onto rs h)).path_count s i j

/-- Equality of the restricted histograms when only selected paths
are certified. The list of draws is not resampled or renormalized. -/
theorem Strategy.selected (keep : List Y → Bool)
    (cover : ∀ t, keep t = true → ∀ rs, p.rows t = some rs → Function.Surjective (linear rs))
    (s : Enumeration M) (i j : I) :
    ((s.values.map (p.run i)).filter keep).Perm ((s.values.map (p.run j)).filter keep) := by
  classical
  apply List.perm_iff_count.mpr
  intro t
  by_cases h : keep t = true
  · rw [List.count_filter h, List.count_filter h]
    exact p.path_count t (cover t h) s i j
  · have zero (xs : List (List Y)) : (xs.filter keep).count t = 0 :=
      List.count_eq_zero.mpr (fun ht => h (List.mem_filter.mp ht).2)
    rw [zero, zero]

/-- Complete-law result for all paths consistent with the public decision tree. -/
theorem Strategy.complete
    (cover : ∀ t rs, p.rows t = some rs → Function.Surjective (linear rs))
    (s : Enumeration M) (i j : I) :
    (s.values.map (p.run i)).Perm (s.values.map (p.run j)) := by
  classical
  exact List.perm_iff_count.mpr (fun t => p.path_count t (cover t) s i j)

end UniformMask.Adaptive
