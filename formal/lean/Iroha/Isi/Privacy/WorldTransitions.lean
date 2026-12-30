import Iroha.Isi.Privacy.WorldAssets

/-! Confidential policy transitions. The block index and its per-height counts are separate
tables. An index member without a positive count violates the Rust storage invariant; where Rust
expects that invariant the model classifies failed arithmetic/lookup as arithmetic refusal.
The metadata event is omitted, but its persisted zk.policy value is retained. -/
namespace Iroha.Isi.Privacy.WorldAssets
open WorldChecks WorldKeys

def allowedPair (src dst : Mode) :=
  (src == .convertible && dst == .shielded) || (src == .shielded && dst == .convertible)

def validWindow (t : Transition) :=
  t.effective > 0 && (if t.target == .shielded then t.window.any (fun n => 0 < n && n ≤ t.effective)
                       else t.window.isNone)

def duePolicy (p : Policy) (height : UInt64) (supply : Nat) : Policy :=
  match p.pending with
  | none => p
  | some t =>
    if t.previous != p.mode || !allowedPair p.mode t.target ||
       (height ≥ t.effective && t.target == .shielded && supply > 0) || !validWindow t then
      {p with pending := none}
    else if height ≥ t.effective then {p with mode := t.target, pending := none} else p

def untrack (id : AssetDefId) (height : UInt64) (s : State) : State :=
  if s.index (height,id) then
    let n := (s.counts height).getD 0
    {s with index := overwrite s.index (height,id) false,
            counts := overwrite s.counts height (if n == 1 then none else some (n-1))}
  else s

def track (id : AssetDefId) (height : UInt64) (s : State) : State :=
  if s.index (height,id) then s else
    {s with index := overwrite s.index (height,id) true,
            counts := overwrite s.counts height (some ((s.counts height).getD 0 + 1))}

def untrackChecks (id : AssetDefId) (height : UInt64) (s : State) : Checks :=
  if s.index (height,id) then [((s.counts height).any (0 < ·),.arithmetic)] else []

def dueChecks (id : AssetDefId) (w : World State) : Checks :=
  let p := w.fam.policies id
  if (duePolicy p w.fam.height (w.ledger.supply id)) != p then
    p.pending.elim [] (fun t => untrackChecks id t.effective w.fam)
  else []

def applied (h : Hashes) (id : AssetDefId) (w : World State) : State :=
  let s := w.fam
  let p := s.policies id
  let candidate := duePolicy p s.height (w.ledger.supply id)
  if p == candidate then s else
    let removed := p.pending.elim s (fun t => untrack id t.effective s)
    writePolicy h id candidate ((s.assets id).bind Tree.binding) removed

structure ScheduleArgs where
  asset : AssetDefId
  target : Mode
  effective : UInt64
  transitionId : Digest
  window : Option UInt64

def scheduleChecks (h : Hashes) (a : AccountId) (x : ScheduleArgs) (w : World State) : Checks :=
  let s := applied h x.asset w
  let p := s.policies x.asset
  let lead := x.effective.toNat - s.height.toNat
  authChecks a x.asset w ++
  [(decide ((w.fam.counts x.effective).getD 0 < w.fam.maxPerHeight), .policy)] ++ dueChecks x.asset w ++
  [(p.pending.isNone,.policy), ((s.assets x.asset).isSome,.notFound), (x.target != p.mode,.policy),
   (allowedPair p.mode x.target,.policy), (decide (s.height < x.effective),.policy),
   (decide (s.delay.toNat ≤ lead),.policy)] ++
  if x.target == .shielded then
    [(decide (s.notice.toNat ≤ lead),.policy), (x.window.isSome,.policy),
     (x.window.any (0 < ·),.policy), (x.window.any (s.notice ≤ ·),.policy),
     (x.window.any (fun n => n.toNat ≤ lead),.policy)]
  else [(x.window.isNone,.policy)]

def scheduled (h : Hashes) (x : ScheduleArgs) (w : World State) : State :=
  let s := applied h x.asset w
  let p := s.policies x.asset
  let t := ⟨x.target,p.mode,x.effective,x.transitionId,x.window⟩
  writePolicy h x.asset {p with pending := some t} ((s.assets x.asset).bind Tree.binding) (track x.asset x.effective s)

def cancelChecks (h : Hashes) (a : AccountId) (id : AssetDefId) (tid : Digest) (w : World State) : Checks :=
  let s := applied h id w
  let pending := (s.policies id).pending
  authChecks a id w ++ dueChecks id w ++ [(pending.isSome,.notFound), (pending.any (·.id == tid),.policy)] ++
    pending.elim [] (fun t => untrackChecks id t.effective s)

def cancelled (h : Hashes) (id : AssetDefId) (w : World State) : State :=
  let s := applied h id w
  let p := s.policies id
  let removed := p.pending.elim s (fun t => untrack id t.effective s)
  writePolicy h id {p with pending := none} ((s.assets id).bind Tree.binding) removed

def schedule (h : Hashes) (a : AccountId) (x : ScheduleArgs) : Prog State Unit :=
  applyTables (scheduleChecks h a x) (scheduled h x)
def cancel (h : Hashes) (a : AccountId) (id : AssetDefId) (tid : Digest) : Prog State Unit :=
  applyTables (cancelChecks h a id tid) (cancelled h id)
theorem schedule_ok (h a x) (w w' : World State) : (schedule h a x).run w = .ok ((),w') ↔
    Pass (scheduleChecks h a x w) ∧ w' = {w with fam := scheduled h x w} := tables_ok _ _ _ _
theorem cancel_ok (h a id tid) (w w' : World State) : (cancel h a id tid).run w = .ok ((),w') ↔
    Pass (cancelChecks h a id tid w) ∧ w' = {w with fam := cancelled h id w} := tables_ok _ _ _ _
theorem schedule_auth (h a x) (w w' : World State) (suc : (schedule h a x).run w = .ok ((),w')) :
    authority a x.asset w := ((schedule_ok _ _ _ _ _).mp suc).1 (authority a x.asset w,.unauthorized)
      (by simp [scheduleChecks,authChecks])
theorem cancel_auth (h a id tid) (w w' : World State) (suc : (cancel h a id tid).run w = .ok ((),w')) :
    authority a id w := ((cancel_ok _ _ _ _ _ _).mp suc).1 (authority a id w,.unauthorized)
      (by simp [cancelChecks,authChecks])
theorem schedule_effects (h a x) : (schedule h a x).Within Effects.tables := tables_within _ _
theorem cancel_effects (h a id tid) : (cancel h a id tid).Within Effects.tables := tables_within _ _

theorem scheduled_future (h a x) (w w' : World State) (suc : (schedule h a x).run w = .ok ((),w')) :
    (applied h x.asset w).height < x.effective ∧
    ((w'.fam.policies x.asset).pending.map Transition.id) = some x.transitionId := by
  obtain ⟨cs,rfl⟩ := (schedule_ok _ _ _ _ _).mp suc
  exact ⟨of_decide_eq_true (cs (decide ((applied h x.asset w).height < x.effective),.policy)
    (by simp [scheduleChecks])), by simp [scheduled,writePolicy,overwrite]⟩
theorem cancel_clears (h a id tid) (w w' : World State) (suc : (cancel h a id tid).run w = .ok ((),w')) :
    (w'.fam.policies id).pending = none := by
  obtain ⟨_,rfl⟩ := (cancel_ok _ _ _ _ _ _).mp suc
  simp [cancelled,writePolicy,overwrite]

isi "zk::ScheduleConfidentialPolicyTransition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::ScheduleConfidentialPolicyTransition {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_modify_confidential_policy(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_policy_if_due(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn metadata_context_from_state(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn persist_policy_metadata(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_policy_transition(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_effective_height(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_notice_window(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_transition_allowed(",
    "crates/iroha_core/src/state.rs::fn untrack_confidential_policy_transition(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn apply_if_due(",
    "crates/iroha_core/src/state.rs::fn track_confidential_policy_transition(",
    "crates/iroha_core/src/state.rs::fn confidential_policy_transition_count("]
  model := schedule
  characterization := [schedule_ok]
  authority := [schedule_auth]
  effects := [schedule_effects]
  invariant := [scheduled_future]

isi "zk::CancelConfidentialPolicyTransition" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::CancelConfidentialPolicyTransition {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_modify_confidential_policy(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn apply_policy_if_due(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn metadata_context_from_state(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn persist_policy_metadata(",
    "crates/iroha_core/src/state.rs::fn untrack_confidential_policy_transition(",
    "crates/iroha_data_model/src/asset/definition.rs::pub fn apply_if_due("]
  model := cancel
  characterization := [cancel_ok]
  authority := [cancel_auth]
  effects := [cancel_effects]
  invariant := [cancel_clears]

end Iroha.Isi.Privacy.WorldAssets
