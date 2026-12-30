import Iroha.Isi.Runtime.ChangeSetReach

/-! Finished change sets are frozen, certificates are never replayed, and the catalog entries of the
attestation, child-administration and Taira instructions. -/

namespace Iroha.Isi.Runtime.ChangeSets

theorem step_final {c k index} {w w' : World State} (st : Step c k index w w') {id : Nat} {r : Record}
    (hr : w.fam.records id = some r) (f : Final r.status) : w'.fam.records id = some r := by
  have ns : r.status ≠ .scheduled := by intro e; rw [e] at f; exact f
  cases st with
  | @attest w' who a h =>
    obtain ⟨q, hq, sup, rfl⟩ := (attest_ok ..).1 h
    have : id ≠ a.changeSet := by
      intro e; subst e; rw [hr] at hq; cases hq; exact ns sup.scheduled
    show put _ _ _ id = _
    rw [put_ne this]; exact hr
  | @child w' who a h =>
    obtain ⟨m, q, s, rfl⟩ := (attestChild_ok ..).1 h
    have : id ≠ a.changeSet := by
      intro e; subst e; have := s.found; rw [hr] at this; cases this; exact ns s.supports.scheduled
    show (attestAfter a w.fam).records id = _
    rw [attestAfter_records, hr]; simp [this]
  | @authorize w' who cert h =>
    obtain ⟨m, _, ok, rfl⟩ := (authorize_ok ..).1 h
    have act := ok.action
    cases ha : cert.plan.action with
    | schedule cs prov =>
      rw [ha] at act
      have fresh := act ((w.fam.records cs.id).isNone, .alreadyExists) (by simp [actionGuards])
      have : id ≠ cs.id := by intro e; subst e; simp [hr] at fresh
      show put _ _ _ id = _
      rw [put_ne this]; exact hr
    | cancel i =>
      rw [ha] at act
      have sch := act ((w.fam.records i).all (fun r => r.status == .scheduled && ownRoot m r.changeSet), .policy)
        (by simp [actionGuards])
      have : id ≠ i := by
        intro e; subst e; simp [hr] at sch; exact ns sch.1
      show put _ _ _ id = _
      rw [put_ne this]; exact hr
    | rotate p => exact hr
  | @taira w' kind who cert h =>
    obtain ⟨_, e, _, rfl⟩ := (taira_ok ..).1 h
    have : id ≠ cert.changeSet.id := by intro q; subst q; have := e.fresh; rw [hr] at this; cases this
    show put _ _ _ id = _
    rw [put_ne this]; exact hr
  | arm => unfold arm; split <;> exact hr
  | block b =>
    rcases b.records id with e | ⟨q, h, hq, hs, _⟩
    · rw [e]; exact hr
    · rw [hr] at hq; cases hq; exact absurd hs ns

/-- A cancelled, activated or lapsed change set never changes again: no attestation, no second life. -/
theorem reach_final {c k index} {w w' : World State} (h : Reach (Step c k index) w w') {id : Nat}
    {r : Record} (hr : w.fam.records id = some r) (f : Final r.status) : w'.fam.records id = some r := by
  induction h with
  | refl => exact hr
  | next _ st ih => exact step_final st ih f

/-- The administrators of a root stay administrators of that root and the nonce never falls. -/
def NonceAtLeast (root : ChildRoot) (n : Nat) (w : World State) : Prop :=
  ∃ m, w.fam.admin = some m ∧ m.root = root ∧ n ≤ m.nextNonce

theorem step_nonce {c k index} {w w' : World State} (st : Step c k index w w') {root n}
    (h : NonceAtLeast root n w) : NonceAtLeast root n w' := by
  obtain ⟨m, hm, hr, hn⟩ := h
  cases st with
  | attest q => obtain ⟨_, _, _, rfl⟩ := (attest_ok ..).1 q; exact ⟨m, hm, hr, hn⟩
  | child q =>
    obtain ⟨_, _, _, rfl⟩ := (attestChild_ok ..).1 q
    exact ⟨m, by show (attestAfter _ w.fam).admin = _; rw [(attestAfter_admin _ _).1]; exact hm, hr, hn⟩
  | authorize q =>
    obtain ⟨m1, m2, a1, a2, a3, a4, _, _⟩ := authorize_spends q
    rw [hm] at a1; cases a1
    exact ⟨m2, a2, by rw [a3, hr], by omega⟩
  | taira q => obtain ⟨_, _, _, rfl⟩ := (taira_ok ..).1 q; exact ⟨m, hm, hr, hn⟩
  | arm => exact ⟨m, by simp only [arm]; split <;> exact hm, hr, hn⟩
  | block b => exact ⟨m, by rw [b.admin]; exact hm, hr, hn⟩

theorem reach_nonce {c k index} {w w' : World State} (h : Reach (Step c k index) w w') {root n}
    (q : NonceAtLeast root n w) : NonceAtLeast root n w' :=
  h.invariant (P := NonceAtLeast root n) (fun a b => step_nonce b a) q

/-- A certificate executes at most once over the whole history of the root. -/
theorem authorize_once {c k index who cert} {w w' v v' : World State}
    (h : (authorize c k index who cert).run w = .ok ((), w'))
    (later : Reach (Step c k index) w' v) (who' : AccountId) :
    (authorize c k index who' cert).run v ≠ .ok ((), v') := by
  obtain ⟨m, m', _, a2, _, a4, a5, _⟩ := authorize_spends h
  obtain ⟨m2, b1, _, b3⟩ := reach_nonce later (root := m'.root) (n := m'.nextNonce) ⟨m', a2, rfl, Nat.le_refl _⟩
  exact authorize_no_replay b1 (by omega)

theorem schedule_once {c k index who cert cs prov} {w w' v v' : World State}
    (h : (scheduleChild c k index who cert cs prov).run w = .ok ((), w'))
    (later : Reach (Step c k index) w' v) (who' : AccountId) :
    (scheduleChild c k index who' cert cs prov).run v ≠ .ok ((), v') := by
  unfold scheduleChild at h ⊢; exact authorize_once h later who'
theorem cancel_once {c k index who cert id} {w w' v v' : World State}
    (h : (cancelChild c k index who cert id).run w = .ok ((), w'))
    (later : Reach (Step c k index) w' v) (who' : AccountId) :
    (cancelChild c k index who' cert id).run v ≠ .ok ((), v') := by
  unfold cancelChild at h ⊢; exact authorize_once h later who'
theorem rotate_once {c k index who cert p} {w w' v v' : World State}
    (h : (rotateChild c k index who cert p).run w = .ok ((), w'))
    (later : Reach (Step c k index) w' v) (who' : AccountId) :
    (rotateChild c k index who' cert p).run v ≠ .ok ((), v') := by
  unfold rotateChild at h ⊢; exact authorize_once h later who'

theorem attest_sound {c who a} {w w' : World State} (sd : Sound c w.fam)
    (h : (attest c who a).run w = .ok ((), w')) : Sound c w'.fam :=
  step_sound (k := ⟨fun _ => 0, fun _ _ => true, fun _ => true, fun _ => 0, fun _ => 0⟩) (index := []) sd (.attest h)
theorem attestChild_sound {c k who a} {w w' : World State} (sd : Sound c w.fam)
    (h : (attestChild c k who a).run w = .ok ((), w')) : Sound c w'.fam := step_sound (index := []) sd (.child h)
theorem attest_final {c who a id r} {w w' : World State}
    (h : (attest c who a).run w = .ok ((), w')) (hr : w.fam.records id = some r) (f : Final r.status) :
    w'.fam.records id = some r :=
  step_final (k := ⟨fun _ => 0, fun _ _ => true, fun _ => true, fun _ => 0, fun _ => 0⟩) (index := []) (.attest h) hr f
theorem attestChild_final {c k who a id r} {w w' : World State}
    (h : (attestChild c k who a).run w = .ok ((), w')) (hr : w.fam.records id = some r) (f : Final r.status) :
    w'.fam.records id = some r := step_final (index := []) (.child h) hr f

isi "iroha.runtime.support.attest.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for runtime_upgrade::AttestRuntimeSupportV1 {",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn attest(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn record_attestation(",
    "crates/iroha_data_model/src/runtime/lifecycle.rs::pub fn counts_for("]
  model := attest
  characterization := [attest_ok]
  effects := [attest_within]
  authority := [attest_authority, attest_permissionless]
  invariant := [attest_sound, attest_final, attest_idempotent]

isi "iroha.runtime.child_admin.attest.v1" where
  rust := ["crates/iroha_core/src/runtime/child_admin.rs::impl Execute for AttestChildRuntimeSupportV1 {",
    "crates/iroha_core/src/runtime/child_admin.rs::fn committed_authority(",
    "crates/iroha_core/src/runtime/child_admin/direct.rs::pub(super) fn consume(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn check_attestation("]
  model := attestChild
  characterization := [attestChild_ok]
  effects := [attestChild_within]
  authority := [attestChild_authority]
  invariant := [attestChild_sound, attestChild_final, attestChild_once]

isi "iroha.runtime.child_admin.authorize.v1" / "Schedule" where
  rust := ["crates/iroha_core/src/runtime/child_admin.rs::impl Execute for AuthorizeChildRuntimeActionV1 {",
    "crates/iroha_core/src/runtime/child_admin.rs::fn prepare_action(",
    "crates/iroha_core/src/runtime/child_admin.rs::fn committed_authority(",
    "crates/iroha_core/src/runtime/child_admin/direct.rs::pub(super) fn consume(",
    "crates/iroha_data_model/src/runtime/child_admin.rs::pub fn verify_against(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn successor_from_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn notice_for(",
    "crates/iroha_core/src/runtime/containment.rs::pub fn record_review("]
  model := scheduleChild
  characterization := [schedule_ok]
  effects := [schedule_within]
  authority := [schedule_authority]
  invariant := [schedule_spends, schedule_once]
  property := [schedule_notice]

isi "iroha.runtime.child_admin.authorize.v1" / "Cancel" where
  rust := ["crates/iroha_core/src/runtime/child_admin.rs::impl Execute for AuthorizeChildRuntimeActionV1 {",
    "crates/iroha_core/src/runtime/child_admin.rs::fn prepare_action(",
    "crates/iroha_data_model/src/runtime/child_admin.rs::pub fn verify_against("]
  model := cancelChild
  characterization := [cancel_ok]
  effects := [cancel_within]
  authority := [cancel_authority]
  invariant := [cancel_spends, cancel_once]

isi "iroha.runtime.child_admin.authorize.v1" / "RotatePolicy" where
  rust := ["crates/iroha_core/src/runtime/child_admin.rs::impl Execute for AuthorizeChildRuntimeActionV1 {",
    "crates/iroha_core/src/runtime/child_admin.rs::fn prepare_action(",
    "crates/iroha_data_model/src/runtime/child_admin.rs::pub fn verify_against("]
  model := rotateChild
  characterization := [rotate_ok]
  effects := [rotate_within]
  authority := [rotate_authority]
  invariant := [rotate_spends, rotate_once]
  property := [rotate_revision]

isi "iroha.runtime.taira_time_ironwood.schedule.v1" where
  rust := ["crates/iroha_core/src/runtime/taira_activation.rs::impl Execute for ScheduleTairaTimeIronwoodV1 {",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_activation.rs::fn validate_context(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn enact(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover("]
  model := scheduleIronwood
  characterization := [ironwood_ok]
  effects := [ironwood_within]
  authority := [ironwood_authority]
  invariant := [ironwood_records, ironwood_once]

isi "iroha.runtime.taira_read_scope.schedule.v1" where
  rust := ["crates/iroha_core/src/runtime/taira_read_scope.rs::impl Execute for ScheduleTairaReadScopeV1 {",
    "crates/iroha_core/src/runtime/taira_activation.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_read_scope.rs::pub(super) fn validate_context(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn enact(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover("]
  model := scheduleReadScope
  characterization := [readScope_ok]
  effects := [readScope_within]
  authority := [readScope_authority]
  invariant := [readScope_records, readScope_once]

isi "iroha.runtime.taira_keyed_state.schedule.v1" where
  rust := ["crates/iroha_core/src/runtime/taira_keyed_state.rs::impl Execute for ScheduleTairaKeyedStateV1 {",
    "crates/iroha_core/src/runtime/taira_keyed_state.rs::pub(crate) fn prepare_signed_boundary(",
    "crates/iroha_core/src/runtime/taira_keyed_state.rs::fn validate_context(",
    "crates/iroha_core/src/runtime/keyed_state.rs::pub fn taira_next_change_set(",
    "crates/iroha_core/src/runtime/change_set.rs::pub fn enact(",
    "crates/iroha_core/src/runtime/change_set.rs::fn admit_projection<S>(",
    "crates/iroha_data_model/src/block/header.rs::pub const fn is_genesis(",
    "crates/iroha_core/src/runtime/change_set.rs::impl EngineRule {",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_under<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn due_records(",
    "crates/iroha_core/src/runtime/change_set.rs::fn project_ordered_records<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::fn successor_at_projection<S>(",
    "crates/iroha_core/src/runtime/change_set.rs::pub(super) fn checked_support_window(",
    "crates/iroha_core/src/runtime/change_set.rs::fn spartan_cutover("]
  model := scheduleKeyed
  characterization := [keyed_ok]
  effects := [keyed_within]
  authority := [keyed_authority]
  invariant := [keyed_receipt, keyed_preserves_other_receipts]

end Iroha.Isi.Runtime.ChangeSets
