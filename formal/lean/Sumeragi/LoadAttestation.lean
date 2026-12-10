import Std

/-! # Load attestations in timeout certificates: what a header rule can achieve (§2.1, §15 Q9)

A timeout for view `w` of height `h` carries, besides `hq`, an optional `loaded_since = s`: the
signer was loaded (held includable work, or had accepted the view's proposal) at its anchor of
every view `s ≤ y ≤ w`, signed as `load_preimage(h, w, s)` and aggregated into the timeout's own
signature. For a failed view slot `x` with leader `m = L(h, x)`, an entry *sets the bit* of `m`
when its run `[s, w]` contains a view `y ≡ x (mod a_h)` (`run_covers`, `runCovers_iff` below);
such a view is led by `m`. A fresh header justified by `TC(v−1)` names `m` exactly when at least
`threshold` of the TC's `q` entries set that bit. Faulty signers attest any run inside the load
window; honest signers attest the run they sampled, clamped to its last `LOAD_WINDOW = 64` views
(`pacemaker::run_since`, `runSince` below). Verification refuses a start outside
`[w − 63, w]` before any signature check (`message::load_in_window`, `loadInWindow`). The aggregator of the TC chooses which `q` of the
timeouts it holds to carry, but cannot strip or alter an attestation: it is part of the
signer's one signature.

The scenario below is per slot: `holders` are the honest members whose run reaches the TC's
view from a view led by `m` (`H_m`), and `bit p` is whether carried signer `p`'s run covers the
slot. Its bounds therefore hold for the run encoding unchanged.

* `idle_count`: if no honest member held work, at most `|faulty| ≤ f` entries set the bit, so
  the threshold `f + 1` never records an idle member (requirement (a)).
* `loaded_count`: if `holders` are honest members that held work, the TC carries at least
  `|holders| − (n − q)` of them, so with `q = n − f` the threshold `f + 1` records the member
  whenever `|holders| ≥ 2f + 1` (requirement (b′)).
* `no_rule_for_f_plus_one_holders`: no rule over the carried entries records the member
  whenever `f + 1` honest members held work and never records it when no honest member did:
  at `n = 4, f = 1` two executions produce the same certificate entries. So requirement (b) as
  stated for `f + 1` holders cannot hold together with (a).
* `runCovers_iff`: the arithmetic of `message::run_covers` (over `Nat`; the Rust `checked_add`
  overflow case is `> view` as well) is exactly "the run contains a view congruent to `x`".
* The load window: `runSince_inWindow`, an honest attestation is never refused by the window
  check, so the window costs an honest signer nothing; `runSince_truthful`, the clamped run
  covers only slots the sampled run covers, so the per-slot scenario above (with `holders` the
  honest members whose attested run covers the slot) holds unchanged; `runSince_keeps_slots`,
  for a rotation period `a ≤ 64` the clamp drops no slot the sampled run covers, so it changes a
  naming verdict only when more than 64 members rotate (never in the first release, `n ≤ 31`). -/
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

/-- `message::run_covers(since, view, x, a)` over `Nat`: the smallest `y ≥ since` with
`y ≡ x (mod a)` is `since + (x mod a + (a − since mod a)) mod a`; the run covers `x` when that
view is at most `view`. -/
def runCovers (since view x a : Nat) : Bool :=
  if view < since ∨ a = 0 then false
  else decide (since + (x % a + (a - since % a)) % a ≤ view)

/-- The run `[since, view]` covers slot `x` of a rotation of period `a > 0` exactly when it
contains a view congruent to `x`, that is a view led by `L(h, x)`. -/
theorem runCovers_iff (since view x a : Nat) (positive : 0 < a) :
    runCovers since view x a = true ↔
      ∃ y, since ≤ y ∧ y ≤ view ∧ y % a = x % a := by
  have hr : since % a < a := Nat.mod_lt _ positive
  have ht : x % a < a := Nat.mod_lt _ positive
  generalize hu : (x % a + (a - since % a)) % a = u
  have hu' := Nat.div_add_mod (x % a + (a - since % a)) a
  rw [hu] at hu'
  have huLt : u < a := hu ▸ Nat.mod_lt _ positive
  generalize hq3 : (x % a + (a - since % a)) / a = q3 at hu'
  -- `q3 ≤ 1`: the sum is below `2a`.
  have q3le : q3 ≤ 1 := by
    rcases Nat.lt_or_ge q3 2 with h | h
    · omega
    · have : a * 2 ≤ a * q3 := Nat.mul_le_mul_left a h
      omega
  -- `since + u ≡ x (mod a)`.
  have hs := Nat.div_add_mod since a
  have target : (since + u) % a = x % a := by
    have key : since + u = a * (since / a + 1 - q3) + x % a := by
      rcases Nat.le_one_iff_eq_zero_or_eq_one.mp q3le with h | h
      · subst h
        have : a * (since / a + 1 - 0) = a * (since / a) + a := by
          rw [Nat.sub_zero, Nat.mul_add, Nat.mul_one]
        rw [Nat.mul_zero] at hu'
        omega
      · subst h
        have : a * (since / a + 1 - 1) = a * (since / a) := by rw [Nat.add_sub_cancel]
        rw [Nat.mul_one] at hu'
        omega
    rw [key, Nat.mul_add_mod, Nat.mod_eq_of_lt ht]
  unfold runCovers
  constructor
  · intro h
    by_cases c : view < since ∨ a = 0
    · simp [c] at h
    · simp only [c, if_false, decide_eq_true_eq] at h
      rw [hu] at h
      exact ⟨since + u, by omega, h, target⟩
  · rintro ⟨y, low, high, congruent⟩
    have notc : ¬(view < since ∨ a = 0) := by omega
    simp only [notc, if_false, decide_eq_true_eq]
    rw [hu]
    -- `y` and `since + u` share their residue and `since + u − since < a`, so `since + u ≤ y`.
    apply Classical.byContradiction
    intro above
    have hy := Nat.div_add_mod y a
    have hsu := Nat.div_add_mod (since + u) a
    rw [congruent] at hy
    rw [target] at hsu
    have below : a * (y / a) < a * ((since + u) / a) := by omega
    have order : y / a < (since + u) / a := (Nat.mul_lt_mul_left positive).mp below
    have step : a * (y / a + 1) ≤ a * ((since + u) / a) := Nat.mul_le_mul_left a order
    rw [Nat.mul_add, Nat.mul_one] at step
    omega

/-- A run never covers anything past its own view or with no rotation. -/
theorem runCovers_false_of_late (since view x a : Nat) (late : view < since) :
    runCovers since view x a = false := by
  simp [runCovers, late]

/-! ## The load window -/

/-- `message::load_in_window(since, view)` over `Nat`, with `window = LOAD_WINDOW`:
`view − (window − 1) ≤ since ≤ view`. -/
def loadInWindow (window since view : Nat) : Bool :=
  decide (since ≤ view ∧ view - since < window)

/-- `message::load_outside_window(since, view)`: no attestation is never outside. Both
`verify_timeout_signature` and `verify_tc_inner` refuse an entry for which this holds
(`CertError::HqAboveView`) before any signature check. -/
def loadOutsideWindow (window : Nat) (since : Option Nat) (view : Nat) : Bool :=
  match since with
  | some s => !loadInWindow window s view
  | none => false

/-- `pacemaker::run_since(run, height, w)` over `Nat`: the run `(h, since, last)` reaches `w` at
`height`, and its start is clamped to the last `window` views (`w.saturating_sub(window − 1)`
is truncated subtraction). -/
def runSince (window : Nat) (run : Option (Nat × Nat × Nat)) (height w : Nat) : Option Nat :=
  match run with
  | some (h, since, last) =>
    if h = height ∧ last = w then some (max since (w - (window - 1))) else none
  | none => none

theorem runSince_some {window height w s : Nat} {run : Option (Nat × Nat × Nat)}
    (some_ : runSince window run height w = some s) :
    ∃ since, run = some (height, since, w) ∧ s = max since (w - (window - 1)) := by
  cases run with
  | none => simp [runSince] at some_
  | some r =>
    obtain ⟨h, since, last⟩ := r
    simp only [runSince] at some_
    split at some_
    · rename_i c
      obtain ⟨rfl, rfl⟩ := c
      exact ⟨since, rfl, (Option.some.inj some_).symm⟩
    · cases some_

/-- **An honest attestation passes the window check.** A run never starts after its last view
(`extend_run` starts it at the view it samples and only extends it), so the clamped start lies
in `[w − (window − 1), w]`. -/
theorem runSince_inWindow {window height w s : Nat} {run : Option (Nat × Nat × Nat)}
    (positive : 0 < window)
    (ordered : ∀ h since last, run = some (h, since, last) → since ≤ last)
    (some_ : runSince window run height w = some s) :
    loadInWindow window s w = true ∧ loadOutsideWindow window (some s) w = false := by
  obtain ⟨since, hrun, rfl⟩ := runSince_some some_
  have le := ordered _ _ _ hrun
  have inside : loadInWindow window (max since (w - (window - 1))) w = true := by
    unfold loadInWindow
    simp only [decide_eq_true_eq]
    constructor <;> omega
  exact ⟨inside, by simp [loadOutsideWindow, inside]⟩

/-- **The clamp never claims load the signer did not sample**: a run starting later covers only
slots that the run from `since` covers. -/
theorem runSince_truthful (since start view x a : Nat) (later : since ≤ start)
    (covers : runCovers start view x a = true) : runCovers since view x a = true := by
  rcases Nat.eq_zero_or_pos a with zero | positive
  · simp [runCovers, zero] at covers
  · obtain ⟨y, low, high, congruent⟩ := (runCovers_iff start view x a positive).mp covers
    exact (runCovers_iff since view x a positive).mpr ⟨y, by omega, high, congruent⟩

/-- **For a rotation period of at most `window` views, the clamp keeps every slot**: the run
from `since` covers `x` exactly when the clamped run does. -/
theorem runSince_keeps_slots (window since view x a : Nat) (positive : 0 < a)
    (short : a ≤ window) :
    runCovers (max since (view - (window - 1))) view x a = runCovers since view x a := by
  apply Bool.eq_iff_iff.mpr
  constructor
  · exact runSince_truthful since _ view x a (Nat.le_max_left _ _)
  · intro covers
    by_cases kept : view - (window - 1) ≤ since
    · rwa [Nat.max_eq_left kept]
    · -- The clamp moved the start to `view − (window − 1)`; the window holds `window ≥ a`
      -- consecutive views, so the first view of residue `x mod a` in it is at most `view`.
      rw [Nat.max_eq_right (by omega)]
      obtain ⟨y, low, high, _⟩ := (runCovers_iff since view x a positive).mp covers
      have hu : (x % a + (a - (view - (window - 1)) % a)) % a < a := Nat.mod_lt _ positive
      unfold runCovers
      have notc : ¬(view < view - (window - 1) ∨ a = 0) := by omega
      simp only [notc, if_false, decide_eq_true_eq]
      omega

end Sumeragi.LoadAttestation
