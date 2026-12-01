import Iroha.Isi.SorafsPin.Dispute

/-!
# Capacity disputes over every reachable state
-/

namespace Iroha.Isi.SorafsPin.Dispute

/-- Every dispute has exactly the journal entries its lifecycle says, and no entry is orphaned. -/
structure Ok (s : State) : Prop where
  stored : ∀ id d, s.disputes id = some d → ∃ o, openedFor s id d = some o
  orphan : ∀ id, s.disputes id = none → s.opened id = none ∧ s.terminal id = none

theorem openedFor_some {s : State} {id : Nat} {d : Dispute} {o : Opened}
    (h : openedFor s id d = some o) : s.opened id = some o ∧ agrees d o (s.terminal id) = true := by
  unfold openedFor at h
  split at h
  · rename_i x hx
    split at h
    · rename_i ha; cases h; exact ⟨hx, ha⟩
    · cases h
  · cases h

theorem openedFor_mk {s : State} {id : Nat} {d : Dispute} {o : Opened} (h1 : s.opened id = some o)
    (h2 : agrees d o (s.terminal id) = true) : openedFor s id d = some o := by
  simp [openedFor, h1, h2]

variable {env : Env} {a : AccountId} {w w' : World State}

theorem Register.preserves {x c} (h : (Register.exec env a x c).run w = .ok ((), w'))
    (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨cm, ⟨_, rfl⟩ | ⟨hn, p, hp, hk, rfl⟩⟩ := (Register.exec_ok_iff ..).1 h
  · exact ok
  obtain ⟨_, ht⟩ := ok.orphan _ hn
  simp only [openOk, Bool.and_eq_true, decide_eq_true_eq] at hk
  refine ⟨fun id d hd => ?_, fun id hd => ?_⟩
  · by_cases hid : id = x.hash
    · subst hid
      simp only [opened, upd_apply, if_true, Option.some.injEq] at hd
      subst hd
      refine ⟨_, openedFor_mk (o := ⟨a, p.digest, x.provider, x.kind, x.evidence, w.fam.nowMs⟩)
        (by simp [opened]) ?_⟩
      simp [agrees, Payload.record, opened, ht, hk.1.1.1.1.2]
    · simp only [opened, upd_apply, if_neg hid] at hd
      obtain ⟨o, ho⟩ := ok.stored id d hd
      obtain ⟨h1, h2⟩ := openedFor_some ho
      exact ⟨o, openedFor_mk (by simp [opened, hid, h1]) h2⟩
  · by_cases hid : id = x.hash
    · subst hid; simp [opened] at hd
    · simp only [opened, upd_apply, if_neg hid] at hd ⊢
      exact ok.orphan id hd

theorem Resolve.preserves {q} (h : (Resolve.exec env a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := by
  obtain ⟨d, cm, ⟨hs, p, hp, hk, rfl⟩ | ⟨_, _, rfl⟩⟩ := (Resolve.exec_ok_iff ..).1 h
  rotate_left
  · exact ok
  refine ⟨fun id e he => ?_, fun id he => ?_⟩
  · by_cases hid : id = q.id
    · subst hid
      simp only [resolved, upd_apply, if_true, Option.some.injEq] at he
      subst he
      obtain ⟨o, ho⟩ := ok.stored _ d cm.stored
      obtain ⟨h1, h2⟩ := openedFor_some ho
      refine ⟨o, openedFor_mk h1 ?_⟩
      simp only [agrees, Bool.and_eq_true] at h2
      simp [agrees, resolved, h2.1]
    · simp only [resolved, upd_apply, if_neg hid] at he
      obtain ⟨o, ho⟩ := ok.stored id e he
      obtain ⟨h1, h2⟩ := openedFor_some ho
      exact ⟨o, openedFor_mk h1 (by simpa [resolved, hid] using h2)⟩
  · by_cases hid : id = q.id
    · subst hid; simp [resolved] at he
    · simp only [resolved, upd_apply, if_neg hid] at he ⊢
      exact ok.orphan id he

inductive Step (env : Env) : World State → World State → Prop
  | register {a x c w w'} (h : (Register.exec env a x c).run w = .ok ((), w')) : Step env w w'
  | resolve {a q w w'} (h : (Resolve.exec env a q).run w = .ok ((), w')) : Step env w w'
  | other {w w' : World State} (h1 : w'.fam.disputes = w.fam.disputes)
      (h2 : w'.fam.opened = w.fam.opened) (h3 : w'.fam.terminal = w.fam.terminal) : Step env w w'

theorem Step.preserves (h : Step env w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | register h => exact Register.preserves h ok
  | resolve h => exact Resolve.preserves h ok
  | other h1 h2 h3 =>
    refine ⟨fun id d hd => ?_, fun id hd => ?_⟩
    · rw [h1] at hd
      obtain ⟨o, ho⟩ := ok.stored id d hd
      obtain ⟨g1, g2⟩ := openedFor_some ho
      exact ⟨o, openedFor_mk (by rw [h2]; exact g1) (by rw [h3]; exact g2)⟩
    · rw [h1] at hd; rw [h2, h3]; exact ok.orphan id hd

inductive Reachable (env : Env) (init : World State) : World State → Prop
  | refl : Reachable env init init
  | step {m n : World State} : Reachable env init m → Step env m n → Reachable env init n

theorem Reachable.ok {init : World State} (hi : Ok init.fam) (h : Reachable env init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- The status never returns to pending and a resolution never changes. -/
theorem Step.final (h : Step env w w') {id : Nat} {d : Dispute} (hd : w.fam.disputes id = some d) :
    ∃ e, w'.fam.disputes id = some e ∧ e.same d = true ∧ (d.status ≠ .pending → e = d) := by
  cases h with
  | register h =>
    obtain ⟨cm, ⟨hr, rfl⟩ | ⟨hn, p, hp, hk, rfl⟩⟩ := (Register.exec_ok_iff ..).1 h
    · exact ⟨d, hd, by simp [Dispute.same], fun _ => rfl⟩
    · refine ⟨d, ?_, by simp [Dispute.same], fun _ => rfl⟩
      rename_i x c
      have : id ≠ x.hash := fun he => by rw [he, hn] at hd; cases hd
      simp [opened, this, hd]
  | resolve h =>
    obtain ⟨e, cm, ⟨hs, p, hp, hk, rfl⟩ | ⟨hs, ht, rfl⟩⟩ := (Resolve.exec_ok_iff ..).1 h
    · rename_i q
      by_cases hid : id = q.id
      · subst hid
        have := cm.stored
        rw [hd] at this; cases this
        exact ⟨_, by simp [resolved]; rfl, by simp [Dispute.same], fun hne => absurd hs hne⟩
      · exact ⟨d, by simp [resolved, hid, hd], by simp [Dispute.same], fun _ => rfl⟩
    · exact ⟨d, hd, by simp [Dispute.same], fun _ => rfl⟩
  | other h1 _ _ => exact ⟨d, by rw [h1]; exact hd, by simp [Dispute.same], fun _ => rfl⟩

/-- The intake holds the filing permission, is the governed recorder, and names this very second. -/
theorem Register.authority {x c} (h : (Register.exec env a x c).run w = .ok ((), w')) :
    w.authz.holds a filePerm = true ∧
    (w.fam.disputes x.hash = none → ∃ p, w.fam.policy = some p ∧ p.recorder = a ∧
      x.submitted = w.fam.nowMs / 1000) := by
  obtain ⟨cm, hc⟩ := (Register.exec_ok_iff ..).1 h
  refine ⟨cm.permitted, fun hn => ?_⟩
  rcases hc with ⟨⟨d, _, hd, _⟩, _⟩ | ⟨_, p, hp, hk, _⟩
  · rw [hn] at hd; cases hd
  · simp only [openOk, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hk
    exact ⟨p, hp, hk.1.1.1.2, hk.1.1.1.1.2⟩

/-- Filing the same payload again changes nothing. -/
theorem Register.idempotent {x c} {b : AccountId} {c'}
    (h : (Register.exec env a x c).run w = .ok ((), w')) :
    ∀ v, (Register.exec env b x c').run w' = .ok ((), v) → v = w' := by
  intro v hv
  have hd : w'.fam.disputes x.hash ≠ none := by
    obtain ⟨_, ⟨⟨d, _, hd, _⟩, rfl⟩ | ⟨_, p, _, _, rfl⟩⟩ := (Register.exec_ok_iff ..).1 h
    · rw [hd]; simp
    · simp [opened]
  obtain ⟨_, ⟨_, hv⟩ | ⟨hn, _⟩⟩ := (Register.exec_ok_iff ..).1 hv
  · exact hv
  · exact absurd hn hd

theorem Resolve.authority {q} (h : (Resolve.exec env a q).run w = .ok ((), w')) :
    w.authz.holds a resolvePerm = true := by
  obtain ⟨d, cm, _⟩ := (Resolve.exec_ok_iff ..).1 h
  exact cm.permitted

/-- The first decision is final: a resolved dispute accepts only an exact, effect-free replay. -/
theorem Resolve.final {q} (h : (Resolve.exec env a q).run w = .ok ((), w'))
    {d : Dispute} (hd : w.fam.disputes q.id = some d) (hs : d.status ≠ .pending) : w' = w := by
  obtain ⟨e, cm, ⟨he, _⟩ | ⟨_, _, hw⟩⟩ := (Resolve.exec_ok_iff ..).1 h
  · have := cm.stored; rw [hd] at this; cases this; exact absurd he hs
  · exact hw

theorem Resolve.no_replay {q q'} {b : AccountId} (h : (Resolve.exec env a q).run w = .ok ((), w'))
    (hq : q'.id = q.id) : ∀ v, (Resolve.exec env b q').run w' = .ok ((), v) → v = w' := by
  intro v hv
  obtain ⟨d, cm, ⟨_, p, _, _, rfl⟩ | ⟨hs, _, rfl⟩⟩ := (Resolve.exec_ok_iff ..).1 h
  · exact Resolve.final hv (d := { d with status := .resolved (w.fam.nowMs / 1000) q.outcome q.rationale })
      (by simp [resolved, hq]) (by simp)
  · exact Resolve.final hv (d := d) (by rw [hq]; exact cm.stored) hs

isi "iroha.instruction.v1::sorafs::RegisterCapacityDispute" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RegisterCapacityDispute",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn capacity_dispute_immutable_fields_match(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::pub(super) fn validate_capacity_dispute_opened_replay(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::pub(super) fn append_capacity_dispute_opened("]
  model := Register.exec
  characterization := [Register.exec_ok_iff]
  effects := [Register.exec_within]
  authority := [Register.authority]
  invariant := [Register.preserves, Register.idempotent]

isi "iroha.instruction.v1::sorafs::ResolveSorafsCapacityDispute" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::impl Execute for ResolveSorafsCapacityDispute",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn opened_dispute_entry(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn resolved_dispute_replay_matches(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn prepare_validated_entry("]
  model := Resolve.exec
  characterization := [Resolve.exec_ok_iff]
  effects := [Resolve.exec_within]
  authority := [Resolve.authority]
  invariant := [Resolve.preserves, Resolve.final, Resolve.no_replay]

end Iroha.Isi.SorafsPin.Dispute
