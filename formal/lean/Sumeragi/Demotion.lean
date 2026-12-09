import Sumeragi.Committee

/-! # Demotion evidence (§2.1)

`D_h` ranks the members named in the `skipped_leaders` of the committed headers of the window
`J_h`. A header is used only when it is *evidence*: `topology::skip_is_evidence`, that is when it
names at most `f` members, checked by `topology::demoted_set_by` before ranking. Candidates are
ranked by (`last` descending, canonical index ascending) and the first `f` are demoted.

An idle chain proposes nothing (§6.10), so its views end in timeout certificates and the first
block after it names the leaders of those views although none of them failed. The results:

* `evidence_iff`: a duplicate-free list of committee members consists of faulty members for some
  fault assignment within the bound exactly when it names at most `f` members. The rule keeps
  every list a crash or a Byzantine withholding can produce and drops every other list, so no
  rule over the list alone keeps all of the former and drops more.
* `honest_of_rejected`: a rejected header names an honest member.
* `used_of_faulty`: when only faulty leaders are skipped, every header of the window is used, so
  `D_h` is the one of the rule without the evidence test.
* `demoted_eq_of_evidence_eq`, `demoted_append_rejected`, `demoted_of_rejected`: rejected headers
  never change `D_h`; in particular they never displace a demoted member.
* `length_demoted`: at most `f` members are demoted.

Work that arrives within the first `f` views of an idle height commits the same header as a
crash of those views' leaders, so every rule over committed headers demotes them; separating the
two needs signed load attestations, which this model does not cover.

Member identities are canonical indices `0 … n−1`; an identity `≥ n` is a key outside the current
committee, which counts towards the header's length (as in Rust) but is never a candidate. -/
namespace Sumeragi.Demotion

/-- The demotion fields of a committed header: its height and the identities its
`skipped_leaders` name. -/
structure Record where
  height : Nat
  skipped : List Nat
  deriving DecidableEq, Repr

/-- `skip_is_evidence(skipped.len(), f)`. -/
def evidence (f : Nat) (r : Record) : Bool := decide (r.skipped.length ≤ f)

/-- The window test `lo ≤ height ≤ hi` of `demoted_set_by`. -/
def inWindow (lo hi : Nat) (r : Record) : Bool := decide (lo ≤ r.height) && decide (r.height ≤ hi)

/-- The headers `demoted_set_by` ranks. -/
def used (f lo hi : Nat) (rs : List Record) : List Record :=
  rs.filter (fun r => inWindow lo hi r && evidence f r)

/-- `last(m)`: the highest height of the given headers naming `m`. -/
def last (rs : List Record) (m : Nat) : Option Nat :=
  rs.foldl (fun acc r => if m ∈ r.skipped then some (max (acc.getD 0) r.height) else acc) none

/-- The candidates `(index, last)` in canonical index order. -/
def candidates (n : Nat) (rs : List Record) : List (Nat × Nat) :=
  (List.range n).filterMap (fun m => (last rs m).map (fun l => (m, l)))

/-- `sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)))`: `a` goes first. -/
def before (a b : Nat × Nat) : Bool := decide (b.2 < a.2) || (decide (a.2 = b.2) && decide (a.1 ≤ b.1))

/-- Insertion into a ranked list. -/
def insert (a : Nat × Nat) : List (Nat × Nat) → List (Nat × Nat)
  | [] => [a]
  | b :: bs => if before a b then a :: b :: bs else b :: insert a bs

/-- The ranking (the comparator is total and candidates have distinct indices, so it is the
order `sort_by` produces). -/
def rank : List (Nat × Nat) → List (Nat × Nat)
  | [] => []
  | a :: as => insert a (rank as)

/-- `D_h` for a committee of `n` members with fault bound `f` and window `[lo, hi]`. -/
def demoted (n f lo hi : Nat) (rs : List Record) : List Nat :=
  ((rank (candidates n (used f lo hi rs))).take f).map Prod.fst

/-! ## Exactness of the evidence test -/

private theorem length_le_of_nodup_subset {xs ys : List Nat} (distinct : xs.Nodup)
    (subset : xs ⊆ ys) : xs.length ≤ ys.length := by
  induction xs generalizing ys with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨absent, tailUnique⟩ := List.nodup_cons.mp distinct
    have hx : x ∈ ys := subset (by simp)
    have tail : xs ⊆ ys.erase x := by
      intro y hy
      apply (List.mem_erase_of_ne (by rintro rfl; exact absent hy)).2
      exact subset (by simp [hy])
    have shorter := ih tailUnique tail
    rw [List.length_erase_of_mem hx] at shorter
    have positive := List.length_pos_of_mem hx
    simp only [List.length_cons]
    omega

/-- A list of distinct committee members can be entirely faulty, under some assignment of at
most `f` faulty members, exactly when it names at most `f` members. -/
theorem evidence_iff (c : Committee) {S : List Nat} (distinct : S.Nodup) (members : S ⊆ c.members) :
    S.length ≤ c.f ↔
      ∃ F : Nat → Bool, c.members.countP F ≤ c.f ∧ ∀ p ∈ S, F p = true := by
  constructor
  · intro short
    refine ⟨fun p => decide (p ∈ S), ?_, fun p hp => by simp [hp]⟩
    rw [List.countP_eq_length_filter]
    have sub : c.members.filter (fun p => decide (p ∈ S)) ⊆ S := by
      intro p hp
      simpa using (List.mem_filter.mp hp).2
    have := length_le_of_nodup_subset (c.unique.filter _) sub
    omega
  · rintro ⟨F, bound, all⟩
    have sub : S ⊆ c.members.filter F := by
      intro p hp
      exact List.mem_filter.mpr ⟨members hp, all p hp⟩
    have := length_le_of_nodup_subset distinct sub
    rw [List.countP_eq_length_filter] at bound
    omega

/-- A header whose skipped leaders are all faulty names at most `f` members: it is evidence. -/
theorem kept_of_faulty (c : Committee) {S : List Nat} (distinct : S.Nodup)
    (members : S ⊆ c.members) (faulty : ∀ p ∈ S, c.faulty p = true) : S.length ≤ c.f :=
  (evidence_iff c distinct members).mpr ⟨c.faulty, c.faultBound, faulty⟩

/-- A header naming more than `f` distinct members names an honest member. -/
theorem honest_of_rejected (c : Committee) {S : List Nat} (distinct : S.Nodup)
    (members : S ⊆ c.members) (more : c.f < S.length) : ∃ p ∈ S, c.Honest p := by
  apply Classical.byContradiction
  intro none
  have faulty : ∀ p ∈ S, c.faulty p = true := by
    intro p hp
    cases h : c.faulty p with
    | true => rfl
    | false => exact False.elim (none ⟨p, hp, h⟩)
  have := kept_of_faulty c distinct members faulty
  omega

/-- When every header of `rs` skipped only faulty members, all headers of the window are used:
`D_h` is the one of the rule without the evidence test. -/
theorem used_of_faulty (c : Committee) (lo hi : Nat) (rs : List Record)
    (faulty : ∀ r ∈ rs, r.skipped.Nodup ∧ r.skipped ⊆ c.members ∧
      ∀ p ∈ r.skipped, c.faulty p = true) :
    used c.f lo hi rs = rs.filter (inWindow lo hi) := by
  unfold used
  apply List.filter_congr
  intro r mem
  obtain ⟨distinct, members, all⟩ := faulty r mem
  have := kept_of_faulty c distinct members all
  simp [evidence, this]

/-! ## Rejected headers never change `D_h` -/

theorem used_eq (f lo hi : Nat) (rs : List Record) :
    used f lo hi rs = (rs.filter (evidence f)).filter (inWindow lo hi) := by
  unfold used
  rw [List.filter_filter]

/-- `D_h` depends only on the evidence headers, in order. -/
theorem demoted_eq_of_evidence_eq {n f lo hi : Nat} {rs rs' : List Record}
    (same : rs.filter (evidence f) = rs'.filter (evidence f)) :
    demoted n f lo hi rs = demoted n f lo hi rs' := by
  unfold demoted
  rw [used_eq, used_eq, same]

/-- Appending rejected headers (an idle height after a crash) never displaces a member. -/
theorem demoted_append_rejected (n f lo hi : Nat) (rs extra : List Record)
    (rejected : ∀ r ∈ extra, evidence f r = false) :
    demoted n f lo hi (rs ++ extra) = demoted n f lo hi rs := by
  apply demoted_eq_of_evidence_eq
  rw [List.filter_append]
  have none : extra.filter (evidence f) = [] := by
    apply List.filter_eq_nil_iff.mpr
    intro r mem
    simp [rejected r mem]
  simp [none]

theorem demoted_nil (n f lo hi : Nat) : demoted n f lo hi [] = [] := by
  have none : ∀ l : List Nat, l.filterMap (fun _ => (none : Option (Nat × Nat))) = [] := by
    intro l
    induction l <;> simp_all
  simp [demoted, used, candidates, last, none, rank]

/-- A window of rejected headers only (an all-honest idle period) demotes nobody. -/
theorem demoted_of_rejected (n f lo hi : Nat) (rs : List Record)
    (rejected : ∀ r ∈ rs, evidence f r = false) : demoted n f lo hi rs = [] := by
  have := demoted_append_rejected n f lo hi [] rs rejected
  simpa [demoted_nil] using this

/-- At most `f` members are demoted. -/
theorem length_demoted (n f lo hi : Nat) (rs : List Record) : (demoted n f lo hi rs).length ≤ f := by
  simp only [demoted, List.length_map, List.length_take]
  exact Nat.min_le_left _ _

/-! ## Rust vectors

The committed headers of the reproductions in `machine::tests::idle_demotion` (n = 4, `f = 1`,
`D_3` uses `J_3 = [1, 1]`) and of `topology::tests::det_l7b_idle_heights_are_not_evidence` and
`golden_demotion_set` (n = 7, `f = 2`, `J_15 = [1, 13]` for `W = 128`; `key(k)` is index `k − 1`,
`key(9)` is not a member). -/

-- Idle until view 5, work, block 1 at origin view 5 names every member: nobody is demoted.
example : demoted 4 1 1 1 [⟨1, [1, 0, 3, 2]⟩] = [] := by decide
-- Work in view 1 of an idle height, or a crash of L(1, 0) under load: the same header.
example : demoted 4 1 1 1 [⟨1, [1]⟩] = [1] := by decide
-- Accepted at the bound, rejected above it.
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩] = [4, 5] := by decide
example : demoted 7 2 1 13 [⟨11, [0, 1, 4]⟩] = [] := by decide
-- A crashed member stays demoted after an idle run of every member; f names would displace it.
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨12, [0, 1, 2, 3, 4, 5, 6]⟩] = [2] := by decide
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨12, [0, 1]⟩] = [0, 1] := by decide
example : demoted 4 1 1 13 [⟨12, [1]⟩] = [1] := by decide
example : demoted 4 1 1 13 [⟨12, [1, 2]⟩] = [] := by decide
-- The former golden set: J_15 = [1, 13] and, for W = 3, [11, 13].
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [2, 4] := by
  decide
example : demoted 7 2 11 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [2, 4] := by
  decide
example : demoted 7 2 1 14 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [0, 2] := by
  decide

end Sumeragi.Demotion
