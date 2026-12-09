import Std

/-! # Load attestations in timeout certificates: what a header rule can achieve (§15 Q9)

A timeout for view `w` of height `h` would sign, besides `hq`, one bit per member `m`: whether
the signer held includable work at its check point of some view `x ≤ w` led by `m`. A fresh
header justified by `TC(v−1)` records `m` exactly when at least `threshold` of the TC's `q`
entries set that bit. Faulty signers set any bit; honest signers set it exactly when they held
work. The aggregator of the TC chooses which `q` of the timeouts it holds to carry.

* `idle_count`: if no honest member held work, at most `|faulty| ≤ f` entries set the bit, so
  the threshold `f + 1` never records an idle member (requirement (a)).
* `loaded_count`: if `holders` are honest members that held work, the TC carries at least
  `|holders| − (n − q)` of them, so with `q = n − f` the threshold `f + 1` records the member
  whenever `|holders| ≥ 2f + 1` (requirement (b) for `2f + 1` holders).
* `no_rule_for_f_plus_one_holders`: no rule over the carried entries records the member
  whenever `f + 1` honest members held work and never records it when no honest member did:
  at `n = 4, f = 1` two executions produce the same certificate entries. So requirement (b) as
  stated for `f + 1` holders cannot hold together with (a). -/
namespace Sumeragi.LoadAttestation

/-- One failed view's attestations as committed data sees them, and the hidden facts. -/
structure Scenario where
  /-- Canonical member indices `0 … n−1`. -/
  n : Nat
  f : Nat
  /-- The view's leader. -/
  leader : Nat
  faulty : List Nat
  /-- Honest members that held work at their check point of the view. -/
  holders : List Nat
  /-- The signers the TC carries, in canonical order. -/
  carried : List Nat
  /-- The bit each carried signer signed. -/
  bit : Nat → Bool
  deriving Inhabited

/-- The scenario respects the model: at most `f` faulty members, an exact-q TC of distinct
members, holders honest, and every honest carried signer truthful. -/
def Scenario.valid (s : Scenario) : Prop :=
  s.faulty.length ≤ s.f ∧ s.carried.Nodup ∧ s.carried.length = s.n - s.f ∧
  (∀ p ∈ s.carried, p < s.n) ∧ (∀ p ∈ s.holders, p ∉ s.faulty) ∧
  (∀ p ∈ s.carried, p ∉ s.faulty → s.bit p = decide (p ∈ s.holders))

/-- What committed data shows: the carried signers with their bits. -/
def Scenario.entries (s : Scenario) : List (Nat × Bool) := s.carried.map (fun p => (p, s.bit p))

/-- The number of carried entries that set the bit. -/
def Scenario.count (s : Scenario) : Nat := s.carried.countP s.bit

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

/-- (a) With no honest holder, only faulty carried signers set the bit. -/
theorem idle_count (s : Scenario) (valid : s.valid) (idle : s.holders = []) :
    s.count ≤ s.f := by
  obtain ⟨bound, distinct, -, -, -, truthful⟩ := valid
  have sub : s.carried.filter s.bit ⊆ s.faulty := by
    intro p hp
    obtain ⟨mem, set⟩ := List.mem_filter.mp hp
    apply Classical.byContradiction
    intro honest
    have := truthful p mem honest
    simp [idle] at this
    simp [this] at set
  have := length_le_of_nodup_subset (distinct.filter _) sub
  unfold Scenario.count
  rw [List.countP_eq_length_filter]
  omega

/-- (b) Every honest holder the TC carries sets the bit, and the TC omits only `n − q` members. -/
theorem loaded_count (s : Scenario) (valid : s.valid) (holdersDistinct : s.holders.Nodup)
    (holdersMembers : ∀ p ∈ s.holders, p < s.n) :
    s.holders.length ≤ s.count + s.f := by
  obtain ⟨-, distinct, size, members, honest, truthful⟩ := valid
  -- Holders outside the TC are among the `n − q = f` uncarried members.
  let outside := (List.range s.n).filter (fun a => decide ¬decide (a ∈ s.carried) = true)
  have outsideSize : outside.length ≤ s.f := by
    have total := List.length_eq_countP_add_countP (fun p => decide (p ∈ s.carried))
      (l := List.range s.n)
    rw [List.countP_eq_length_filter, List.countP_eq_length_filter] at total
    have a : (List.range s.n).filter (fun p => decide (p ∈ s.carried)) ⊆ s.carried := by
      intro p hp; simpa using (List.mem_filter.mp hp).2
    have b : s.carried ⊆ (List.range s.n).filter (fun p => decide (p ∈ s.carried)) := by
      intro p hp; exact List.mem_filter.mpr ⟨List.mem_range.mpr (members p hp), by simpa using hp⟩
    have la := length_le_of_nodup_subset ((List.nodup_range).filter _) a
    have lb := length_le_of_nodup_subset distinct b
    rw [List.length_range] at total
    have : outside.length =
        ((List.range s.n).filter (fun a => decide ¬decide (a ∈ s.carried) = true)).length := rfl
    omega
  have split : s.holders ⊆ s.carried.filter s.bit ++ outside := by
    intro p hp
    by_cases c : p ∈ s.carried
    · apply List.mem_append_left
      apply List.mem_filter.mpr
      refine ⟨c, ?_⟩
      rw [truthful p c (honest p hp)]
      simpa using hp
    · apply List.mem_append_right
      exact List.mem_filter.mpr ⟨List.mem_range.mpr (holdersMembers p hp), by simp [c]⟩
  have disjoint : (s.carried.filter s.bit ++ outside).Nodup := by
    apply List.nodup_append.mpr
    refine ⟨distinct.filter _, (List.nodup_range).filter _, ?_⟩
    intro a ha b hb same
    subst same
    have := (List.mem_filter.mp ha).1
    have := (List.mem_filter.mp hb).2
    simp_all
  have := length_le_of_nodup_subset holdersDistinct split
  rw [List.length_append] at this
  unfold Scenario.count
  rw [List.countP_eq_length_filter]
  omega

/-- With `f + 1 = q − f` honest holders out of `2f + 1` honest members, threshold `f + 1`
holds whenever at least `2f + 1` honest members held work. -/
theorem recorded_of_quorum_holders (s : Scenario) (valid : s.valid) (holdersDistinct : s.holders.Nodup)
    (holdersMembers : ∀ p ∈ s.holders, p < s.n) (enough : 2 * s.f + 1 ≤ s.holders.length) :
    s.f + 1 ≤ s.count := by
  have := loaded_count s valid holdersDistinct holdersMembers
  omega

/-- Execution 1 (n = 4, f = 1): member 0 is faulty and signs the bit; nobody honest held work.
The view's leader is member 1, honest and idle. -/
def idleRun : Scenario :=
  { n := 4, f := 1, leader := 1, faulty := [0], holders := [], carried := [0, 1, 2],
    bit := fun p => p == 0 }

/-- Execution 2: member 1, the view's leader, is faulty and withholds; honest members 0 and 3
(`f + 1` of them) held work; the aggregator carries 0, 1, 2 and omits 3; member 1 lies. -/
def loadedRun : Scenario :=
  { n := 4, f := 1, leader := 1, faulty := [1], holders := [0, 3], carried := [0, 1, 2],
    bit := fun p => p == 0 }

theorem idleRun_valid : idleRun.valid := by
  refine ⟨by decide, by decide, by decide, by decide, by decide, ?_⟩
  intro p hp honest
  simp only [idleRun, List.mem_cons, List.not_mem_nil, or_false] at hp honest ⊢
  rcases hp with rfl | rfl | rfl <;> simp_all

theorem loadedRun_valid : loadedRun.valid := by
  refine ⟨by decide, by decide, by decide, by decide, by decide, ?_⟩
  intro p hp honest
  simp only [loadedRun, List.mem_cons, List.not_mem_nil, or_false] at hp honest ⊢
  rcases hp with rfl | rfl | rfl <;> simp_all

theorem same_entries : idleRun.entries = loadedRun.entries := by decide

/-- No rule over committed entries meets (a) and (b) for `f + 1` honest holders. -/
theorem no_rule_for_f_plus_one_holders :
    ¬ ∃ record : List (Nat × Bool) → Bool,
        (∀ s : Scenario, s.valid → s.leader ∉ s.faulty → s.holders = [] →
          record s.entries = false) ∧
        (∀ s : Scenario, s.valid → s.f + 1 ≤ s.holders.length → record s.entries = true) := by
  rintro ⟨record, idle, loaded⟩
  have no := idle idleRun idleRun_valid (by decide) rfl
  have yes := loaded loadedRun loadedRun_valid (by decide)
  rw [same_entries] at no
  rw [no] at yes
  exact Bool.false_ne_true yes

end Sumeragi.LoadAttestation
