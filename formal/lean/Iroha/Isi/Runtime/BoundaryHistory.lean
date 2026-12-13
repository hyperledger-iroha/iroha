import Iroha.Isi.Runtime.BoundaryReach

/-! The history boundary (highest boundary in force) never moves back, the anchor is permanent, and
the catalog entries of both instructions. -/

namespace Iroha.Isi.Runtime.Boundary

/-- `history_boundary`: the highest boundary in force, or zero. -/
def hist (now : Nat) : List Boundary → Nat
  | [] => 0
  | b :: l => if b.inForce now then max b.height (hist now l) else hist now l

theorem le_hist {now : Nat} {b : Boundary} {l : List Boundary} (h : b ∈ l) (f : b.inForce now = true) :
    b.height ≤ hist now l := by
  induction l with
  | nil => cases h
  | cons x xs ih =>
    unfold hist
    rcases List.mem_cons.1 h with rfl | h
    · simp only [f, if_true]; omega
    · have := ih h; split <;> omega

theorem hist_le {now n : Nat} {l : List Boundary}
    (h : ∀ b ∈ l, b.inForce now = true → b.height ≤ n) : hist now l ≤ n := by
  induction l with
  | nil => exact Nat.zero_le _
  | cons x xs ih =>
    unfold hist
    have := ih (fun b hb => h b (List.mem_cons_of_mem _ hb))
    split
    · have := h x List.mem_cons_self (by assumption); omega
    · exact this

theorem hist_mono {now now' : Nat} {l l' : List Boundary}
    (h : ∀ b ∈ l, b.inForce now = true → ∃ b' ∈ l', b'.inForce now' = true ∧ b.height ≤ b'.height) :
    hist now l ≤ hist now' l' := by
  refine hist_le fun b hb f => ?_
  obtain ⟨b', hb', f', le⟩ := h b hb f
  exact Nat.le_trans le (le_hist hb' f')

theorem inForce_later {now now' : Nat} (h : now ≤ now') {b : Boundary} (f : b.inForce now = true) :
    b.inForce now' = true := by
  cases b with
  | anchor => rfl
  | floor g => simp only [Boundary.inForce, decide_eq_true_eq] at *; omega

theorem step_hist {c : Crypto} {w w' : World State} (sh : Shape w.fam.boundaries) (st : Step c w w') :
    hist w.fam.nowMs w.fam.boundaries ≤ hist w'.fam.nowMs w'.fam.boundaries := by
  cases st with
  | ratify h =>
    obtain ⟨_, e, _, _, _, _, _, _, rfl⟩ := (ratify_ok ..).1 h
    rw [e]; exact Nat.zero_le _
  | @raise w' a f ss h =>
    obtain ⟨⟨p, ok⟩, rfl⟩ := (raise_ok ..).1 h
    obtain ⟨a, fs, e, hr, _, below⟩ := sh
    obtain ⟨t, _, flo⟩ := raise_table ok e hr below
    refine hist_mono fun b hb f => ?_
    rw [t]
    rw [e] at hb
    rcases List.mem_append.1 hb with hb | hb
    · exact ⟨b, List.mem_append.2 (Or.inl hb), f, Nat.le_refl _⟩
    · obtain ⟨g, hg, rfl⟩ := List.mem_map.1 hb
      cases hl : fs.getLast? with
      | none => rw [List.getLast?_eq_none_iff] at hl; subst hl; cases hg
      | some l =>
        have kl := (kept_le hr).2.2.2 l hl
        have ml : l ∈ kept fs := by rw [kl]; exact List.mem_singleton.2 rfl
        refine ⟨.floor l, List.mem_append.2 (Or.inr ?_), ?_, (rising_last hr hl g hg).1⟩
        · exact List.mem_map.2 ⟨l, List.mem_append.2 (Or.inl ml), rfl⟩
        · have := (flo l ml).2
          simp only [Boundary.inForce, decide_eq_true_eq]; exact this
  | block _ hn => exact hist_mono fun b hb f => ⟨b, hb, inForce_later hn f, Nat.le_refl _⟩

/-- No release ever re-executes a block that an earlier state had put behind the boundary. -/
theorem reach_hist {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (sh : Shape w.fam.boundaries) :
    hist w.fam.nowMs w.fam.boundaries ≤ hist w'.fam.nowMs w'.fam.boundaries := by
  induction h with
  | refl => exact Nat.le_refl _
  | next r st ih => exact Nat.le_trans ih (step_hist (reach_shape r sh) st)

theorem step_anchor {c : Crypto} {w w' : World State} (sh : Shape w.fam.boundaries)
    (st : Step c w w') {r : Record} {ss : List Statement} (m : Boundary.anchor r ss ∈ w.fam.boundaries) :
    Boundary.anchor r ss ∈ w'.fam.boundaries := by
  cases st with
  | ratify h =>
    obtain ⟨_, e, _⟩ := (ratify_ok ..).1 h
    rw [e] at m; cases m
  | raise h =>
    obtain ⟨⟨p, ok⟩, rfl⟩ := (raise_ok ..).1 h
    obtain ⟨a, fs, e, hr, _, below⟩ := sh
    obtain ⟨t, _, _⟩ := raise_table ok e hr below
    rw [t]
    rw [e] at m
    rcases List.mem_append.1 m with m | m
    · exact List.mem_append.2 (Or.inl m)
    · obtain ⟨g, _, q⟩ := List.mem_map.1 m; cases q
  | block => exact m

/-- A ratified adoption anchor never changes and never leaves the table. -/
theorem reach_anchor {c : Crypto} {w w' : World State} (h : Reach (Step c) w w')
    (sh : Shape w.fam.boundaries) {r : Record} {ss : List Statement}
    (m : Boundary.anchor r ss ∈ w.fam.boundaries) : Boundary.anchor r ss ∈ w'.fam.boundaries := by
  induction h with
  | refl => exact m
  | next h st ih => exact step_anchor (reach_shape h sh) st ih

theorem raise_hist {c a f ss} {w w' : World State} (sh : Shape w.fam.boundaries)
    (h : (raise c a f ss).run w = .ok ((), w')) :
    hist w.fam.nowMs w.fam.boundaries ≤ hist w'.fam.nowMs w'.fam.boundaries := step_hist sh (.raise h)

theorem raise_keeps_anchor {c a f ss} {w w' : World State} (sh : Shape w.fam.boundaries)
    (h : (raise c a f ss).run w = .ok ((), w')) {r : Record} {rs : List Statement}
    (m : Boundary.anchor r rs ∈ w.fam.boundaries) : Boundary.anchor r rs ∈ w'.fam.boundaries :=
  step_anchor sh (.raise h) m

/-- The raised floor is strictly above the anchor and every floor already in the table, and the
notice separates raising from effect. -/
theorem raise_strict {c a f ss} {w w' : World State} (sh : Shape w.fam.boundaries)
    (h : (raise c a f ss).run w = .ok ((), w')) :
    (∀ b ∈ w.fam.boundaries, b.height < f.height) ∧
      ∃ p, policyOf w.fam = some p ∧
        Boundary.floor ⟨f, w.fam.nowMs + p.notice, ss⟩ ∈ w'.fam.boundaries := by
  obtain ⟨⟨p, ok⟩, rfl⟩ := (raise_ok ..).1 h
  obtain ⟨a, fs, e, hr, _, below⟩ := sh
  obtain ⟨t, anc, flo⟩ := raise_table ok e hr below
  refine ⟨?_, p, ok.policy, ?_⟩
  · intro b hb
    rw [e] at hb
    rcases List.mem_append.1 hb with hb | hb
    · cases a with
      | none => cases hb
      | some q => simp at hb; subst hb; exact anc q rfl
    · obtain ⟨g, hg, rfl⟩ := List.mem_map.1 hb
      cases hl : fs.getLast? with
      | none => rw [List.getLast?_eq_none_iff] at hl; subst hl; cases hg
      | some l =>
        have kl := (kept_le hr).2.2.2 l hl
        have := flo l (by rw [kl]; exact List.mem_singleton.2 rfl)
        have q := rising_last hr hl g hg
        simp only [Boundary.height]; omega
  · have he : effective w.fam = w.fam.nowMs + p.notice := by simp [effective, ok.policy]
    rw [t, ← he]
    exact List.mem_append.2 (Or.inr (List.mem_map.2 ⟨_, List.mem_append.2 (Or.inr (List.mem_singleton.2 rfl)), rfl⟩))

/-- Unanimous signatures cannot authorize a replay boundary on a World-only root. -/
theorem ratify_requires_keyed (c a r ss) {w : World State} (hk : w.fam.keyed = false) :
    (ratify c a r ss).run w = .error .policy := by
  simp [ratify, update, anchorGuards, enforce, hk]

/-- Even an otherwise valid policy and floor cannot replace genesis replay. -/
theorem raise_requires_keyed (c a f ss) {w : World State} (hk : w.fam.keyed = false) :
    (raise c a f ss).run w = .error .policy := by
  simp [raise, update, raiseGuards, enforce, hk]

isi "iroha.runtime.boundary.anchor.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_boundary.rs::impl Execute for RatifyRuntimeAdoptionAnchorV1 {",
    "crates/iroha_core/src/runtime/checkpoint.rs::fn approved_record(",
    "crates/iroha_data_model/src/runtime/adoption.rs::pub fn from_approval_parameter(",
    "crates/iroha_data_model/src/runtime/adoption.rs::pub fn approval_parameter(",
    "crates/iroha_core/src/runtime/keyed_state.rs::pub fn selected(",
    "crates/iroha_core/src/runtime/checkpoint.rs::fn require_keyed(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub(crate) fn ratify_anchor(",
    "crates/iroha_core/src/runtime/checkpoint.rs::fn committed_chain<'a>(",
    "crates/iroha_data_model/src/runtime/checkpoint.rs::pub fn check_ratification(",
    "crates/iroha_data_model/src/runtime/checkpoint.rs::fn committed_block(",
    "crates/iroha_data_model/src/runtime/checkpoint.rs::fn covered<S>("]
  model := ratify
  characterization := [ratify_ok]
  effects := [ratify_within]
  authority := [ratify_approved, ratify_authority, ratify_permissionless]
  invariant := [ratify_once, ratify_shape]
  property := [ratify_requires_keyed]

isi "iroha.runtime.boundary.floor.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/runtime_boundary.rs::impl Execute for RaiseRuntimeStartupFloorV1 {",
    "crates/iroha_core/src/runtime/keyed_state.rs::pub fn selected(",
    "crates/iroha_core/src/runtime/checkpoint.rs::fn require_keyed(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub(crate) fn raise_floor(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub fn latest_floor(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub fn committed_anchor(",
    "crates/iroha_core/src/runtime/checkpoint.rs::pub fn committed_policy(",
    "crates/iroha_data_model/src/runtime/checkpoint.rs::pub fn raise(",
    "crates/iroha_data_model/src/parameter/runtime_checkpoint_policy.rs::pub const fn recoverable(",
    "crates/iroha_data_model/src/parameter/runtime_checkpoint_policy.rs::pub const fn floor_effective_ms("]
  model := raise
  characterization := [raise_ok]
  effects := [raise_within]
  authority := [raise_authority, raise_permissionless]
  invariant := [raise_shape, raise_hist, raise_keeps_anchor]
  property := [raise_strict, raise_requires_keyed]

end Iroha.Isi.Runtime.Boundary
