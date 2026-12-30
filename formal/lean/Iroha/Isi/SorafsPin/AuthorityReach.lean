import Iroha.Isi.SorafsPin.AuthorityAttempt

/-!
# SoraFS authority governance: attempts, budgets and reachable states
-/

namespace Iroha.Isi.SorafsPin.Authority

theorem Create.exec_ok_iff (a : AccountId) (p : Proposal) (seq : Nat) (w w' : World AState) :
    (Create.exec a p seq).run w = .ok ((), w') ↔
      ∃ r x, Create.Guards a p seq w r x ∧ w' = { w with fam := created w.fam r seq x } := by
  isi_ok [Create.exec, Option.isNone_iff_eq_none]
  constructor
  · rintro ⟨h1, h2, h3, r, h4, h5, h6, h7, x, h8, h⟩
    exact ⟨r, x, ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩, h⟩
  · rintro ⟨r, x, ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩, h⟩
    exact ⟨h1, h2, h3, r, h4, h5, h6, h7, x, h8, h⟩

theorem Create.exec_within (a : AccountId) (p : Proposal) (seq : Nat) :
    (Create.exec a p seq).Within Effects.tables := by
  unfold Create.exec; effects

/-- What an accepted attempt satisfies. -/
theorem attempt_some {s : AState} {r : Record} {seq : Nat} {x : Attempt} (h : attempt s r seq = some x) :
    ∃ expected before, previous s r.proposal.id seq = some (expected, before) ∧
      x = ⟨.active, before, before, true⟩ ∧ recordOk s.toState r expected = true ∧
      s.attempts r.proposal.id seq = none ∧ lineage (s.attempts r.proposal.id) seq = some before ∧
      noLater (s.attempts r.proposal.id) seq = true ∧
      units (withAttempt s.attempts r.proposal.id seq x) s.proposals r.proposal ≤ familyUnits := by
  unfold attempt at h
  split at h
  · cases h
  · rename_i expected before hp
    dsimp only at h
    split at h
    · rename_i hc
      cases h
      exact ⟨expected, before, hp, rfl, hc.1, hc.2.1, hc.2.2.2.2.2.2.2.1, hc.2.2.2.2.2.2.1,
        hc.2.2.2.2.2.2.2.2⟩
    · cases h

variable {a : AccountId} {p : Proposal} {seq : Nat} {w w' : World AState}

/-- Attempts are created by a Parliament manager for exactly the admitted content, while its deadline
is open. -/
theorem Create.authority (h : (Create.exec a p seq).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ w.fam.active = true ∧
    ∃ r d, w.fam.proposals.get p.id = some r ∧ r.proposal = p ∧ r.closure = none ∧
      deadline p = some d ∧ w.fam.height < d ∧ w.fam.standalone p.id = false := by
  obtain ⟨r, x, g, _⟩ := (Create.exec_ok_iff ..).1 h
  obtain ⟨e, b, _, _, hr, _⟩ := attempt_some g.attempt
  have hc := g.content
  subst hc
  simp only [recordOk, Bool.and_eq_true, Option.any_eq_true, decide_eq_true_eq, Bool.not_eq_true'] at hr
  obtain ⟨d, hd, hlt⟩ := hr.1.1.1.1.1.2
  exact ⟨g.permitted, g.active, r, d, g.stored, rfl, g.opened, hd, hlt, hr.2⟩

/-- A retry needs a terminal, non-enacted predecessor with unspent randomness; every sequence is used
once and the family budget is respected. -/
theorem Create.budget (h : (Create.exec a p seq).run w = .ok ((), w')) :
    seq ≤ maxRetries ∧ w.fam.attempts p.id seq = none ∧
    (∃ x, w'.fam.attempts p.id seq = some x ∧ x.status = .active) ∧
    units w'.fam.attempts w.fam.proposals p ≤ familyUnits ∧
    (∀ n, seq = n + 1 → ∃ y, w.fam.attempts p.id n = some y ∧ y.status.retryable = true ∧ y.used < maxRedraws) := by
  obtain ⟨r, x, g, rfl⟩ := (Create.exec_ok_iff ..).1 h
  obtain ⟨e, b, hp, hx, _, hn, _, _, hu⟩ := attempt_some g.attempt
  have hc := g.content
  subst hc
  refine ⟨g.retries, hn, ⟨x, by simp [created, withAttempt], by rw [hx]⟩, hu, fun n hs => ?_⟩
  subst hs
  simp only [previous] at hp
  split at hp
  · rename_i y hy
    split at hp
    · rename_i hg; exact ⟨y, hy, hg.1, hg.2⟩
    · cases hp
  · cases hp

/-- One sequence creates one attempt. -/
theorem Create.no_replay {b : AccountId} (h : (Create.exec a p seq).run w = .ok ((), w')) :
    ¬ ∃ v, (Create.exec b p seq).run w' = .ok ((), v) := by
  obtain ⟨_, _, ⟨x, hx, _⟩, _⟩ := Create.budget h
  rintro ⟨v, hv⟩
  have := (Create.budget hv).2.1
  rw [hx] at this; cases this

/-- Creating an attempt grants nothing. -/
theorem Create.no_escalation (h : (Create.exec a p seq).run w = .ok ((), w')) : w'.authz = w.authz :=
  (Create.exec_within a p seq).authz_eq rfl h

/-- Every stored proposal is keyed by its own identity, and no attempt exists without a proposal. -/
structure Ok (s : AState) : Prop where
  keyed : ∀ id r, s.proposals.get id = some r → r.proposal.id = id
  hosted : ∀ id n, s.attempts id n ≠ none → s.proposals.get id ≠ none
  bounded : ∀ id n, s.attempts id n ≠ none → n ≤ maxRetries

theorem Create.preserves (h : (Create.exec a p seq).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨r, x, g, rfl⟩ := (Create.exec_ok_iff ..).1 h
  have hc := g.content
  refine ⟨fun id q hq => ?_, fun id n hn => ?_, fun id n hn => ?_⟩
  · simp only [created, Table.get_put] at hq
    split at hq
    · rename_i hid; cases hq; exact hid
    · exact ok.keyed id q hq
  · simp only [created, Table.get_put]
    split
    · simp
    · rename_i hid
      refine ok.hosted id n (fun h0 => hn ?_)
      simp [created, withAttempt, Ne.symm hid, h0]
  · simp only [created, withAttempt] at hn
    split at hn
    · rename_i hid; rw [hid.2]; exact g.retries
    · exact ok.bounded id n hn

/-- The proposal family embeds in the attempt state. -/
def lens : Lens AState State where
  get := AState.toState
  put s t := { s with toState := t }
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

inductive Step : World AState → World AState → Prop
  | propose {b : AccountId} {q : Proposal} {m n : World AState}
      (h : ((Propose.exec b q).lift lens).run m = .ok ((), n)) : Step m n
  | create {b : AccountId} {q : Proposal} {k : Nat} {m n : World AState}
      (h : (Create.exec b q k).run m = .ok ((), n)) : Step m n
  /-- Reducer transitions of stored attempts, proposal status updates and other families. -/
  | other {m n : World AState} (h1 : ∀ id, (n.fam.proposals.get id).map Record.proposal =
        (m.fam.proposals.get id).map Record.proposal)
      (h2 : ∀ id k, n.fam.attempts id k ≠ none → m.fam.attempts id k ≠ none) : Step m n

theorem Step.preserves {m n : World AState} (h : Step m n) (ok : Ok m.fam) : Ok n.fam := by
  cases h with
  | create h => exact Create.preserves h ok
  | propose h =>
    rw [Prog.run_lift] at h
    split at h
    · cases h
    · rename_i u v hv
      simp only [Except.ok.injEq, Prod.mk.injEq] at h
      obtain ⟨_, rfl⟩ := h
      cases u
      obtain ⟨_, _, _, _, ⟨_, _, _, rfl⟩ | ⟨hn, rfl⟩⟩ := (Propose.exec_ok_iff ..).1 hv
      · exact ok
      · refine ⟨fun id q hq => ?_, fun id k hk => ?_, ok.bounded⟩
        · simp only [lens, proposed, Table.get_put] at hq
          split at hq
          · rename_i hid; cases hq; exact hid
          · exact ok.keyed id q hq
        · simp only [lens, proposed, Table.get_put]
          split
          · simp
          · exact ok.hosted id k hk
  | other h1 h2 =>
    refine ⟨fun id q hq => ?_, fun id k hk hn => ?_, fun id k hk => ok.bounded id k (h2 id k hk)⟩
    · have := h1 id
      rw [hq] at this
      cases hm : m.fam.proposals.get id with
      | none => rw [hm] at this; simp at this
      | some r =>
        rw [hm] at this
        simp only [Option.map_some, Option.some.injEq] at this
        rw [this]; exact ok.keyed id r hm
    · have := h1 id
      rw [hn] at this
      exact ok.hosted id k (h2 id k hk) (by simpa using this.symm)

inductive Reachable (init : World AState) : World AState → Prop
  | refl : Reachable init init
  | step {m n : World AState} : Reachable init m → Step m n → Reachable init n

theorem Reachable.ok {init v : World AState} (hi : Ok init.fam) (h : Reachable init v) : Ok v.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

isi "iroha.sorafs.authority.propose.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world_authority_host.rs::impl Execute for iroha_data_model::isi::sorafs_authority::ProposeSorafsAuthorityGovernanceV1",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn validate_proposal(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::fn validate_eligibility(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::fn effective_predecessor(",
    "crates/iroha_data_model/src/isi/sorafs_authority.rs::pub fn invariant_error(&self)",
    "crates/iroha_data_model/src/isi/sorafs_authority.rs::pub fn window(self, term: u64)"]
  model := Propose.exec
  characterization := [Propose.exec_ok_iff]
  effects := [Propose.exec_within]
  authority := [Propose.authority, Propose.no_escalation]
  invariant := [Propose.predecessor, Propose.immutable, Propose.idempotent]

isi "iroha.sorafs.authority.attempt.create.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world_authority_host.rs::impl Execute for iroha_data_model::isi::sorafs_authority::CreateSorafsAuthorityParliamentAttemptV1",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn create_parliament_host_attempt(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn parliament_sortition_pulse_epoch_length_v1(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_authority.rs::pub(crate) fn family_randomness_units(",
    "crates/iroha_core/src/state.rs::pub(crate) fn put_parliament_attempt("]
  model := Create.exec
  characterization := [Create.exec_ok_iff]
  effects := [Create.exec_within]
  authority := [Create.authority, Create.no_escalation]
  invariant := [Create.budget, Create.no_replay, Create.preserves]

end Iroha.Isi.SorafsPin.Authority
