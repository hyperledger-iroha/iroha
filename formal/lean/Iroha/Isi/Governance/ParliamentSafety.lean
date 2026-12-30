import Iroha.Isi.Governance.ParliamentLifeVote

/-! Voting safety of the plain Parliament family, and the withholding veto. -/

namespace Iroha.Isi.Governance.Parliament

/-- A seated member endorses with its own seat, once, inside the window, and never after an
absence. -/
theorem endorse_once {env a id i root who x} (hx : a.bodies.get i = some x)
    (h : ∀ g ∈ (endorse env a id i root who).1, g.1 = true) :
    ∃ s, x.members.find? (·.member == who) = some s ∧ s.member = who ∧
      x.excluded.contains s.assignment = false ∧ x.endorsements.get s.assignment = none ∧
      x.status = .deliberating 5 := by
  unfold endorse withBody at h
  rw [hx] at h
  dsimp only at h
  have h₁ := h ((x.members.find? (·.member == who)).isSome, .unauthorized) (by simp)
  obtain ⟨s, hs⟩ := Option.isSome_iff_exists.1 h₁
  have h₂ := h _ (show (!x.excluded.contains (((x.members.find? (·.member == who)).map
    Seat.assignment).getD 0) && (x.endorsements.get (((x.members.find? (·.member == who)).map
    Seat.assignment).getD 0)).isNone, Err.alreadyExists) ∈ _ by simp)
  have h₃ := h (x.status == .deliberating 5, .policy) (by simp)
  simp only [hs, Option.map_some, Option.getD_some, Bool.and_eq_true, Bool.not_eq_true',
    Option.isNone_iff_eq_none, beq_iff_eq] at h₂ h₃
  have hm := List.find?_some hs
  exact ⟨s, hs, by simpa using hm, h₂.1, h₂.2, h₃⟩

theorem body_exists {a : Attempt} {i : Nat} {f : BodyState → Step}
    (h : ∀ g ∈ (withBody a i f).1, g.1 = true) : ∃ x, a.bodies.get i = some x := by
  unfold withBody at h
  cases hx : a.bodies.get i with
  | some x => exact ⟨x, rfl⟩
  | none => rw [hx] at h; exact absurd (h (false, .notFound) (by simp [Step.missing])) (by simp)

/-- A public finding is final only with two thirds of the immutable seats behind one root. -/
theorem endorse_quorum {env a id i root who x} (hx : a.bodies.get i = some x)
    (hf : ((endorse env a id i root who).2.bodies.get i).map BodyState.status = some .approved)
    (hs : x.status ≠ .approved) :
    ∃ e : Table Nat Nat, (∃ k, e = x.endorsements.set k root) ∧
      quorum x.seats ≤ (e.filter (fun p => p.2 == root)).length := by
  refine ⟨x.endorsements.set (((x.members.find? (·.member == who)).map Seat.assignment).getD 0) root,
    ⟨_, rfl⟩, Nat.le_of_not_lt fun hn => ?_⟩
  unfold endorse withBody at hf
  rw [hx] at hf
  dsimp only at hf
  rw [if_pos hn] at hf
  split at hf <;> simp only [putBody, Table.get_set, if_true, Option.map_some, Option.some.injEq,
    reduceCtorEq] at hf
  exact hs hf

/-- A participant joins a hidden ballot with its own unexcluded seat, at most once, before the
frozen close. -/
theorem join_once {v a l id i who r} (h : ∀ g ∈ (joinBallot v a l id i who r).1, g.1 = true) :
    ∃ b x, a.ballots.get i = some b ∧ a.bodies.get b.body = some x ∧ seated x who = true ∧
      l.participants.contains (v.crypto.participant i who) = false ∧ v.env.height < b.closeAt := by
  unfold joinBallot withBallot at h
  cases hb : a.ballots.get i with
  | none => rw [hb] at h; exact absurd (h (false, .notFound) (by simp [VStep.missing])) (by simp)
  | some b =>
    rw [hb] at h
    dsimp only at h
    cases hx : a.bodies.get b.body with
    | none => rw [hx] at h; exact absurd (h (false, .notFound) (by simp [VStep.missing])) (by simp)
    | some x =>
      rw [hx] at h
      dsimp only at h
      have h₁ := h (seated x who, .unauthorized) (by simp)
      have h₂ := h (!l.participants.contains (v.crypto.participant i who), .alreadyExists) (by simp)
      have h₃ := of_decide_eq_true (h (decide (b.registeredAt ≤ v.env.height ∧
        v.env.height < b.closeAt), .policy) (by simp))
      exact ⟨b, x, rfl, hx, h₁, by simpa using h₂, h₃.2⟩

/-- A corpus is sealed only with exactly one verified record per surviving participant. -/
theorem chunk_complete {v a l id i rs l'} (h : (sealChunk v a l id i rs).2.2 = some l')
    (hs : l'.phase = .sealed) : l'.records = l.survivors.length := by
  unfold sealChunk withBallot at h
  cases hb : a.ballots.get i with
  | none => rw [hb] at h; simp [VStep.missing] at h
  | some b =>
    rw [hb] at h
    dsimp only at h
    cases hx : a.bodies.get b.body with
    | none => rw [hx] at h; simp [VStep.missing] at h
    | some x =>
      rw [hx] at h
      simp only [Option.some.injEq] at h
      subst h
      simp only at hs
      split at hs
      · rename_i hc; simpa using hc
      · cases hs

/-- The withholding veto: one survivor who never submits its record keeps the corpus below the
survivor count, so the ballot stays in `TimedCommitment`; after the commitment deadline anyone may
end it without a result, and on the last permitted sequence that rejects the whole attempt. -/
theorem withholding_veto_counterexample {v a id i b x} (ha : a.isActive id = true)
    (hb : a.ballots.get i = some b) (hx : a.bodies.get b.body = some x)
    (hi : a.activeBallot b.body = some b.id) (hs : b.status = .commitment)
    (hf : b.frozenAt = some b.freezeAt) (hh : b.commitAt < v.env.height)
    (hl : b.sequence = b.policy.retries) :
    (∀ g ∈ (failBallot v a id i).1, g.1 = true) ∧ (failBallot v a id i).2.1.status = .rejected := by
  unfold failBallot withBallot
  simp only [hb, hx, hl, beq_self_eq_true, Bool.true_or, if_true, and_true]
  intro g hg
  simp only [List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl | rfl
  · exact ha
  · simp [expired, hs, hf, hh]
  · simp [hi]

/-- A finalized approval carries quorum of the immutable seats and a strict decisive majority. -/
theorem decided_approved {v a b x t} (hv : t.valid = true)
    (ho : outcomeOf a x t = .approved) : quorum t.seats ≤ t.accepted ∧ t.nay < t.aye ∧
      (a.risk = 3 → x.body = .policy → quorum t.seats ≤ t.aye) ∧
      ((decided v a b x t).status = a.status) := by
  unfold outcomeOf at ho
  split at ho
  · cases ho
  · rename_i hn
    obtain ⟨h₁, h₂, _⟩ := Tally.approved hv ho
    refine ⟨h₁, h₂, fun hr hb => ?_, ?_⟩
    · exact Nat.le_of_not_lt fun hlt => hn ⟨hr, hb, ho, hlt⟩
    · have : outcomeOf a x t = .approved := by unfold outcomeOf; rw [if_neg hn]; exact ho
      simp [decided, this, putBallot]

/-- A vote that is not approved ends the attempt. -/
theorem decided_rejected {v a b x t} (ho : outcomeOf a x t ≠ .approved) :
    (decided v a b x t).status = .rejected := by simp [decided, ho]

/-- The certificate is bound to the block of the final result and enacts strictly later. -/
theorem certify_bound {v a} (h : ∀ g ∈ (certify v a).1, g.1 = true) : ∃ c,
    (certify v a).2.certificate = some c ∧ c.certifiedAt = v.env.height ∧
      c.certifiedAt < c.enactAt ∧ c.bindings = a.required.map (·.1) := by
  have := of_decide_eq_true (h (decide (v.env.minDelay ≠ 0 ∧
    v.env.height + v.env.minDelay ≤ u64Max), .arithmetic) (by simp [certify]))
  exact ⟨_, rfl, rfl, Nat.lt_add_of_pos_right (Nat.pos_of_ne_zero this.1), rfl⟩

end Iroha.Isi.Governance.Parliament
