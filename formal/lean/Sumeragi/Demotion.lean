import Sumeragi.Committee

/-! # Load-attested demotion (§2.1)

A fresh header first proposed in view `v ≥ 1` of height `h` and justified by `TC(v − 1)` names
in `skipped_leaders` the leaders `L(h, x)` of the views `x < min(v, a_h)` whose slot is covered by
the signed load attestation (the run `[loaded_since, TC view]`, `message::run_covers`) of at least
`f + 1` of the TC's entries (`topology::Topology::skipped_leaders`, with
`message::TimeoutCert::load_count` as `c(x)`). Validators recompute the list from the carried TC
(`message::Proposal::header_defect`, `Defect::SkippedLeaders`). `D_h` ranks every member named in
the headers of the window `J_h` by (`last` descending, canonical index ascending) and keeps the
first `f` (`topology::demoted_set_by`).

What an entry's attestation means (`LoadAttestation.runCovers_iff`), and what a faulty minority
can do with the attestations, is the subject of `Sumeragi.LoadAttestation`; this file is about the
header rule and `D_h`:

* `mem_skipped_iff`: `m` is named exactly when it led a failed view and `c(m) ≥ f + 1`.
* `not_named_of_count_le`, `named_of_count_gt`: the threshold, composed with
  `LoadAttestation.idle_count` (requirement (a)) and `LoadAttestation.loaded_count`
  (requirement (b′)).
* `skipped_sub_failed`: a header names a sublist of the previous rule's list (every failed
  leader), so load attestation never names a leader the previous rule did not.
* (d) agreement: `skipped_eq_of_entries_eq` — the list is a function of the justifying TC's
  entries, so every validator recomputes the same list; `valid_unique` — two headers that pass
  validation against the same TC name the same members; `demoted_eq_of_headers_eq` — `D_h` is a
  function of the window's committed headers. These three hold by definition (a Lean function
  returns one value for equal arguments) and are not linked to the Rust code: no MIR projection
  connects `Topology::skipped_leaders` or `topology::demoted_set` to `skipped` or `demoted` (only
  a reviewed source digest in `sumeragi_contract.py` names them), so agreement of the compiled
  rule rests on the differential tests and vectors.
* (e) liveness of the honest proposer: `honest_header_valid` — the header an honest proposer
  builds from the TC it attaches passes every validator's recomputation.
* `demoted_of_unnamed`: a window whose headers name nobody (an idle period) demotes nobody, and
  appending such headers never displaces a demoted member (`demoted_append_unnamed`).
* `length_demoted`: at most `f` members are demoted.

Member identities are canonical indices `0 … n−1`; an identity `≥ n` is a key outside the current
committee, which is never a candidate. A TC's entries are represented by their signed loads, each
the list of members whose slot the entry's attested run covers. -/
namespace Sumeragi.Demotion

/-! ## The header rule -/

/-- `c(m)`: the number of TC entries whose attested run covers `m`'s slot
(`TimeoutCert::load_count`). -/
def count (loads : List (List Nat)) (m : Nat) : Nat := loads.countP (fun load => decide (m ∈ load))

/-- `skipped_leaders` of a fresh header: the failed leaders `[L(h, x) for x in 0..min(v, a_h)]`
filtered by `c(m) ≥ f + 1` (`Topology::skipped_leaders`). -/
def skipped (f : Nat) (failed : List Nat) (loads : List (List Nat)) : List Nat :=
  failed.filter (fun m => decide (f + 1 ≤ count loads m))

/-- The validator check of `Defect::SkippedLeaders` for a fresh header. -/
def valid (f : Nat) (failed : List Nat) (loads : List (List Nat)) (header : List Nat) : Bool :=
  decide (header = skipped f failed loads)

theorem mem_skipped_iff (f : Nat) (failed : List Nat) (loads : List (List Nat)) (m : Nat) :
    m ∈ skipped f failed loads ↔ m ∈ failed ∧ f + 1 ≤ count loads m := by
  simp [skipped]

/-- A leader attested by at most `f` entries is not named (with `LoadAttestation.idle_count`:
an idle leader is never named, requirement (a)). -/
theorem not_named_of_count_le {f : Nat} {failed : List Nat} {loads : List (List Nat)} {m : Nat}
    (few : count loads m ≤ f) : m ∉ skipped f failed loads := by
  rw [mem_skipped_iff]
  omega

/-- A failed leader attested by more than `f` entries is named (with
`LoadAttestation.loaded_count`: a leader that failed while `2f + 1` honest members held work is
named, requirement (b′)). -/
theorem named_of_count_gt {f : Nat} {failed : List Nat} {loads : List (List Nat)} {m : Nat}
    (led : m ∈ failed) (many : f < count loads m) : m ∈ skipped f failed loads :=
  (mem_skipped_iff f failed loads m).mpr ⟨led, many⟩

/-- Load attestation only removes names from the previous rule's list. -/
theorem skipped_sub_failed (f : Nat) (failed : List Nat) (loads : List (List Nat)) :
    (skipped f failed loads).Sublist failed :=
  List.filter_sublist

/-- (d) The list depends only on the entries' loads (as a multiset of counts). -/
theorem skipped_eq_of_entries_eq {f : Nat} {failed : List Nat} {loads loads' : List (List Nat)}
    (same : ∀ m ∈ failed, count loads m = count loads' m) :
    skipped f failed loads = skipped f failed loads' := by
  unfold skipped
  apply List.filter_congr
  intro m mem
  rw [same m mem]

/-- (d) Two headers that pass validation against the same TC name the same members. -/
theorem valid_unique {f : Nat} {failed : List Nat} {loads : List (List Nat)} {a b : List Nat}
    (va : valid f failed loads a = true) (vb : valid f failed loads b = true) : a = b := by
  simp only [valid, decide_eq_true_eq] at va vb
  rw [va, vb]

/-- (e) The header an honest proposer builds from the TC it attaches always passes validation. -/
theorem honest_header_valid (f : Nat) (failed : List Nat) (loads : List (List Nat)) :
    valid f failed loads (skipped f failed loads) = true := by
  simp [valid]

/-! ## `D_h` -/

/-- The demotion fields of a committed header: its height and the identities it names. -/
structure Record where
  height : Nat
  skipped : List Nat
  deriving DecidableEq, Repr

/-- The window test `lo ≤ height ≤ hi` of `demoted_set_by`. -/
def inWindow (lo hi : Nat) (r : Record) : Bool := decide (lo ≤ r.height) && decide (r.height ≤ hi)

/-- The headers `demoted_set_by` ranks: every header of the window. -/
def used (lo hi : Nat) (rs : List Record) : List Record := rs.filter (inWindow lo hi)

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
  ((rank (candidates n (used lo hi rs))).take f).map Prod.fst

/-- (d) `D_h` is a function of the window's committed headers. -/
theorem demoted_eq_of_headers_eq {n f lo hi : Nat} {rs rs' : List Record}
    (same : used lo hi rs = used lo hi rs') : demoted n f lo hi rs = demoted n f lo hi rs' := by
  unfold demoted
  rw [same]

private theorem last_append_unnamed (rs extra : List Record) (m : Nat)
    (unnamed : ∀ r ∈ extra, r.skipped = []) : last (rs ++ extra) m = last rs m := by
  unfold last
  rw [List.foldl_append]
  generalize rs.foldl _ none = acc
  induction extra generalizing acc with
  | nil => rfl
  | cons r rest ih =>
    simp only [List.foldl_cons]
    rw [unnamed r (by simp)]
    simp only [List.not_mem_nil, if_false]
    exact ih (fun r' mem => unnamed r' (by simp [mem])) acc

/-- Appending headers that name nobody (an idle period after a crash) never displaces a member. -/
theorem demoted_append_unnamed (n f lo hi : Nat) (rs extra : List Record)
    (unnamed : ∀ r ∈ extra, r.skipped = []) :
    demoted n f lo hi (rs ++ extra) = demoted n f lo hi rs := by
  unfold demoted used
  rw [List.filter_append]
  have kept : ∀ r ∈ extra.filter (inWindow lo hi), r.skipped = [] :=
    fun r mem => unnamed r (List.mem_filter.mp mem).1
  have same : (fun m => (last (rs.filter (inWindow lo hi) ++ extra.filter (inWindow lo hi)) m).map
      (fun l => (m, l))) = (fun m => (last (rs.filter (inWindow lo hi)) m).map (fun l => (m, l))) := by
    funext m
    rw [last_append_unnamed _ _ m kept]
  unfold candidates
  rw [same]

theorem demoted_nil (n f lo hi : Nat) : demoted n f lo hi [] = [] := by
  have none : ∀ l : List Nat, l.filterMap (fun _ => (none : Option (Nat × Nat))) = [] := by
    intro l
    induction l <;> simp_all
  simp [demoted, used, candidates, last, none, rank]

/-- A window whose headers name nobody (an all-honest idle period under load attestation)
demotes nobody. -/
theorem demoted_of_unnamed (n f lo hi : Nat) (rs : List Record)
    (unnamed : ∀ r ∈ rs, r.skipped = []) : demoted n f lo hi rs = [] := by
  have := demoted_append_unnamed n f lo hi [] rs unnamed
  simpa [demoted_nil] using this

/-- At most `f` members are demoted. -/
theorem length_demoted (n f lo hi : Nat) (rs : List Record) : (demoted n f lo hi rs).length ≤ f := by
  simp only [demoted, List.length_map, List.length_take]
  exact Nat.min_le_left _ _

/-! ## Rust vectors

`topology::tests::skipped_leaders_list` (n = 7, `f = 2`, failed leaders `[4, 5]` of views 0, 1),
`det_l7b_every_named_leader_is_a_candidate` and `golden_demotion_set` (n = 7, `f = 2`,
`J_15 = [1, 13]` for `W = 128`; `key(k)` is index `k − 1`, `key(9)` is not a member), and the
reproductions of `machine::tests::idle_demotion` (n = 4, `f = 1`, `J_3 = [1, 1]`). -/

-- Every entry attests: both failed leaders are named.
example : skipped 2 [4, 5] (List.replicate 5 [0, 1, 2, 3, 4, 5, 6]) = [4, 5] := by decide
-- c(4) = 3 ≥ f + 1, c(5) = 2 = f: only 4.
example : skipped 2 [4, 5] [[4, 5], [4, 5], [4], [], []] = [4] := by decide
-- An idle TC names nobody; bits of other members never count.
example : skipped 2 [4, 5] [[], [], [0, 1], [6], []] = [] := by decide
-- n = 4 idle arrival within f views: L(1, 0) = 1 failed while nobody held work.
example : skipped 1 [1] [[], [], []] = [] := by decide
-- n = 4 crash of L(1, 0) under load: the three live members attest.
example : skipped 1 [1] [[1], [1], [1]] = [1] := by decide
-- The f + 1 … 2f band at n = 4: two honest holders carried, or one with a faulty denial.
example : skipped 1 [1] [[1], [1], []] = [1] := by decide
example : skipped 1 [1] [[1], [], []] = [] := by decide
-- D_h ranks every named member.
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩] = [4, 5] := by decide
example : demoted 7 2 1 13 [⟨11, [0, 1, 4]⟩] = [0, 1] := by decide
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨12, [0, 1, 2, 3, 4, 5, 6]⟩] = [0, 1] := by decide
example : demoted 4 1 1 13 [⟨12, [1, 2]⟩] = [1] := by decide
-- Idle heights name nobody and demote nobody.
example : demoted 4 1 1 1 [⟨1, []⟩] = [] := by decide
example : demoted 4 1 1 1 [⟨1, [1]⟩] = [1] := by decide
-- The golden set: J_15 = [1, 13] and, for W = 3, [11, 13].
example : demoted 7 2 1 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [2, 4] := by
  decide
example : demoted 7 2 11 13 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [2, 4] := by
  decide
example : demoted 7 2 1 14 [⟨10, [2]⟩, ⟨11, [4, 5]⟩, ⟨12, [2]⟩, ⟨13, [8]⟩, ⟨14, [0]⟩] = [0, 2] := by
  decide

end Sumeragi.Demotion
