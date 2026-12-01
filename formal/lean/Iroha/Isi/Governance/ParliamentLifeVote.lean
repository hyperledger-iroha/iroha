import Iroha.Isi.Governance.ParliamentLife

/-! Ballot steps, and the lifecycle theorem of every transition. -/

namespace Iroha.Isi.Governance.Parliament

theorem life_registerBallot (v a id body i q t k b r) :
    Gated a id (registerBallot v a id body i q t k b r).1 ∧
      Core a (registerBallot v a id body i q t k b r).2.1 := by
  unfold registerBallot
  cases a.bodies.get body with
  | none => exact ⟨gated_missing a id, Core.refl a⟩
  | some x => exact ⟨gated_of (by simp), rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩

theorem life_join (v a l id i who r) : Gated a id (joinBallot v a l id i who r).1 ∧
    Core a (joinBallot v a l id i who r).2.1 := by
  unfold joinBallot
  exact step_ballot fun b x => ⟨gated_of (by simp [ballotChecks]), Core.refl a⟩

theorem life_close (v a l id i) : Gated a id (closeBallot v a l id i).1 ∧
    Core a (closeBallot v a l id i).2.1 := by
  unfold closeBallot
  exact step_ballot fun b x => ⟨gated_of (by simp [ballotChecks]), by dsimp only [putBallot]; core⟩

theorem life_drop (v a l id i who) : Gated a id (dropBallot v a l id i who).1 ∧
    Core a (dropBallot v a l id i who).2.1 := by
  unfold dropBallot
  exact step_ballot fun b x => ⟨gated_of (by simp [ballotChecks]), Core.refl a⟩

theorem life_freeze (v a l id i) : Gated a id (freezeBallot v a l id i).1 ∧
    Core a (freezeBallot v a l id i).2.1 := by
  unfold freezeBallot
  exact step_ballot fun b x => ⟨gated_of (by simp [ballotChecks]), by dsimp only [putBallot]; core⟩

theorem life_chunk (v a l id i rs) : Gated a id (sealChunk v a l id i rs).1 ∧
    Core a (sealChunk v a l id i rs).2.1 := by
  unfold sealChunk
  exact step_ballot fun b x => ⟨gated_of (by simp [ballotChecks]), by dsimp only [putBallot]; core⟩

theorem life_opening (v a id ids b r p) : Gated a id (beginOpening v a id ids b r p).1 ∧
    Core a (beginOpening v a id ids b r p).2.1 :=
  ⟨gated_of (by simp [beginOpening]), by unfold beginOpening; dsimp only; core⟩

theorem life_failBallot (v a id i) : Gated a id (failBallot v a id i).1 ∧
    Core a (failBallot v a id i).2.1 := by
  unfold failBallot
  exact step_ballot fun b x => ⟨gated_of (by simp), by dsimp only [putBallot]; core⟩

theorem core_decided (v a b x t) : Core a (decided v a b x t) := by
  unfold decided
  dsimp only [putBallot]
  split
  · exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inl rfl⟩
  · exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inr (.inl rfl)⟩

theorem core_certify {v a} (h : ∀ g ∈ (certify v a).1, g.1 = true) : Core a (certify v a).2 := by
  have hn := h (a.certificate.isNone && decide (a.bindings.length = a.required.length), .policy)
    (by simp [certify])
  simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at hn
  refine ⟨rfl, rfl, rfl, Nat.le_refl _, fun hs => ?_, .inr (.inr rfl)⟩
  rw [hn.1] at hs; cases hs

theorem life_finalize {v req a l id i g} (h : ∀ x ∈ (finalize v req a l id i g).1, x.1 = true) :
    a.isActive id = true ∧ Core a (finalize v req a l id i g).2.1 := by
  unfold finalize withBallot at h ⊢
  cases hb : a.ballots.get i with
  | none => rw [hb] at h; exact absurd (h (false, .notFound) (by simp [VStep.missing])) (by simp)
  | some b =>
    rw [hb] at h
    dsimp only at h ⊢
    cases hx : a.bodies.get b.body with
    | none => rw [hx] at h; exact absurd (h (false, .notFound) (by simp [VStep.missing])) (by simp)
    | some x =>
      rw [hx] at h
      dsimp only at h ⊢
      split at h
      · rename_i hc
        rw [if_pos hc]
        refine ⟨h (a.isActive id, .policy) (by simp), ?_⟩
        exact ⟨rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl, .inr (.inl rfl)⟩
      · rename_i hc
        rw [if_neg hc]
        split at h
        · rename_i hd
          rw [if_pos hd]
          refine ⟨h (a.isActive id, .policy) (by simp), ?_⟩
          exact (core_decided ..).trans (core_registerAll ..)
        · rename_i hd
          rw [if_neg hd]
          split at h
          · rename_i he
            rw [if_pos he]
            refine ⟨h (a.isActive id, .policy) (by simp), (core_decided ..).trans (core_certify ?_)⟩
            exact fun y hy => h y (List.mem_append_right _ hy)
          · rename_i he
            rw [if_neg he]
            exact ⟨h (a.isActive id, .policy) (by simp), core_decided ..⟩

/-- Every accepted transition acted on the active attempt it names and only moved it forward. -/
theorem dispatch_life {s who id a t} (h : ∀ g ∈ (dispatch s who id a t).1, g.1 = true) :
    a.isActive id = true ∧ Core a (dispatch s who id a t).2.1 := by
  have pair : ∀ {gs : List (Bool × Err)} {b : Attempt}, Gated a id gs ∧ Core a b →
      (∀ g ∈ gs, g.1 = true) → a.isActive id = true ∧ Core a b := fun h₁ h₂ => ⟨h₁.1 h₂, h₁.2⟩
  cases t with
  | escalateRisk t => exact life_escalate h
  | completeQualification => exact pair (life_qualify _ _) h
  | registerInitialSortition => exact pair (life_initial _ _ _ _) h
  | registerSortitionRequest rs => exact pair (life_retry _ _ _ _) h
  | consumeSortitionPulseBatch => exact pair (life_consume _ _ _ _ _ _ _) h
  | beginInvitationAcceptance => exact pair (life_begin _ _ _ _) h
  | failBodyElectionNoRoster => exact pair (life_fail _ _ _ _) h
  | sealBodyRoster => exact pair (life_seal _ _ _ _) h
  | recordInvitationResponse => exact pair (life_respond _ _ _ _ _ _ _) h
  | advanceBodyPhase => exact pair (life_phase _ _ _ _ _) h
  | recordAttemptAbsence => exact pair (life_absence _ _ _ _ _ _) h
  | endorsePublicFinding => exact pair (life_endorse _ _ _ _ _ _) h
  | failPublicFindingNoResult => exact pair (life_failFinding _ _ _ _) h
  | registerBallotAttempt => exact pair (life_registerBallot _ _ _ _ _ _ _ _ _ _) h
  | registerBallotParticipant => exact pair (step_life fun l => life_join _ _ l _ _ _ _) h
  | closeBallotRegistration => exact pair (step_life fun l => life_close _ _ l _ _) h
  | recordBallotDropout => exact pair (step_life fun l => life_drop _ _ l _ _ _) h
  | freezeBallotSurvivors => exact pair (step_life fun l => life_freeze _ _ l _ _) h
  | freezeTimedOvnCorpus => exact pair (step_life fun l => life_chunk _ _ l _ _ _) h
  | beginBallotOpeningBatch => exact pair (life_opening _ _ _ _ _ _ _) h
  | failBallotNoResult => exact pair (life_failBallot _ _ _ _) h
  | finalizeOpenedBallot i g =>
    revert h
    simp only [dispatch, withLife]
    cases s.lifecycles i with
    | none => intro h; exact absurd (h (false, .notFound) (by simp [VStep.missing])) (by simp)
    | some l => exact fun h => life_finalize h

end Iroha.Isi.Governance.Parliament
