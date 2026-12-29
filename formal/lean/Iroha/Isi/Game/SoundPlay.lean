import Iroha.Isi.Game.Sound

/-! Opening, play and item wagers preserve the family invariant. -/

namespace Iroha.Isi.Game
variable {A : Type} {c : Crypto} {net : Nat} {k : Kernel A}

theorem Sound.same_tables {w m : World (State A)} (h : Sound c net w)
    (hs : m.fam.sessions = w.fam.sessions) (hc : m.fam.custodyOf = w.fam.custodyOf)
    (hb : m.ledger.bal = w.ledger.bal) : Sound c net m := by
  refine ⟨fun i s hi => ?_, fun i s hi => ?_, fun i s hi => ?_⟩
  · rw [hs] at hi
    have := h.rooted i s hi
    exact ⟨this.id, this.custody, by rw [hc]; exact this.index⟩
  · rw [hs] at hi; exact h.accounted i s hi
  · rw [hs] at hi
    have := h.backed i s hi
    simpa [Ledger.amount, hb] using this

theorem registerProfile_sound {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : Sound c net w) (hr : (registerProfile ctx id).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨_, rfl⟩ := registerProfile_ok.1 hr
  exact h.same_tables rfl rfl rfl

theorem withReceipt_tables (ctx : Ctx A) (f : State A) (p : Proof) :
    (withReceipt ctx f p).sessions = f.sessions ∧ (withReceipt ctx f p).custodyOf = f.custodyOf ∧
    (withReceipt ctx f p).nft = f.nft ∧ (withReceipt ctx f p).asset = f.asset := by
  unfold withReceipt; dsimp only; split <;> simp

theorem verifyProof_keeps {ctx : Ctx A} {p : Proof} {w w' : World (State A)}
    (h : Sound c net w) (hr : (verifyProof ctx p).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨_, _, _, rfl⟩ := verifyProof_ok.1 hr
  have := withReceipt_tables ctx (withProfile ctx w.fam p.profile) p
  exact h.same_tables (by rw [this.1]; rfl) (by rw [this.2.1]; rfl) rfl

/-- A new session starts with an empty custody account and zero liability. -/
theorem openSession_sound {ctx : Ctx A} {who : AccountId} {a : OpenArgs} {w w' : World (State A)}
    (hn : ctx.network = net) (hx : ctx.crypto = c)
    (h : Sound c net w) (hr : (openSession ctx who a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨hg, scale, _, he, _, hv, rfl⟩ := openSession_ok.1 hr
  simp only [openGuards, passed_cons, Option.isNone_iff_eq_none] at hg
  have fresh := hg.2.1
  have lb := (withCustody_bal w.ledger (openCustody ctx a)).1
  have hzero : w.ledger.amount ⟨openCustody ctx a, a.asset, .global⟩ = 0 := by
    simp [Ledger.amount, he ⟨openCustody ctx a, a.asset, .global⟩ rfl]
  have look : ∀ j u, (stored (withProfile ctx w.fam a.manifest.profile)
      (sealed ctx (newSession ctx scale a))).sessions j = some u →
      (j = a.id ∧ u = sealed ctx (newSession ctx scale a)) ∨
      (j ≠ a.id ∧ w.fam.sessions j = some u) := by
    intro j u hu
    have e : (newSession ctx scale a).id = a.id := rfl
    simp only [stored, sealed_id, withProfile, e] at hu
    by_cases hj : j = a.id
    · subst hj
      rw [put_at, Option.some.injEq] at hu
      exact .inl ⟨rfl, hu.symm⟩
    · rw [put_other _ _ hj] at hu; exact .inr ⟨hj, hu⟩
  refine ⟨fun j u hu => ?_, fun j u hu => ?_, fun j u hu => ?_⟩
  · rcases look j u hu with ⟨rfl, rfl⟩ | ⟨hj, hu'⟩
    · refine ⟨rfl, ?_, by simp [stored]⟩
      simp [sealed, newSession, openCustody, hn, hx]
    · have hu₀ := h.rooted j u hu'
      refine ⟨hu₀.id, hu₀.custody, ?_⟩
      by_cases hc' : u.custody = openCustody ctx a
      · have := hv.custody_exclusive u.id (by
          show w.fam.custodyOf (openCustody ctx a) = _
          rw [← hc']; exact hu₀.index)
        exact absurd (hu₀.id.symm.trans this) hj
      · simp only [stored]
        rw [put_other _ _ (show u.custody ≠ (sealed ctx (newSession ctx scale a)).custody from hc')]
        exact hu₀.index
  · rcases look j u hu with ⟨_, rfl⟩ | ⟨_, hu'⟩
    · exact ⟨fun _ => ⟨rfl, by simp [sealed, newSession]⟩, fun hc => by cases hc⟩
    · exact h.accounted j u hu'
  · have am : ∀ q, (withCustody w.ledger (openCustody ctx a)).amount q = w.ledger.amount q :=
      fun q => by simp [Ledger.amount, lb]
    show (withCustody w.ledger (openCustody ctx a)).amount _ = _
    rw [am]
    rcases look j u hu with ⟨_, rfl⟩ | ⟨_, hu'⟩
    · exact hzero
    · exact h.backed j u hu'

theorem rooted_lookup {w : World (State A)} (h : Sound c net w) {i : Nat} {s : Session}
    (hs : w.fam.sessions i = some s) : w.fam.sessions s.id = some s := by
  rw [(h.rooted i s hs).id]; exact hs

theorem start_sound {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : Sound c net w) (hr : (start ctx id).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, r, image, d, hs, hg, _, _, _, _, rfl⟩ := start_ok.1 hr
  simp only [startGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  exact h.store_free (m := w) (t := sealed ctx (started ctx s r image d)) (rooted_lookup h hs)
    rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl (by simp [sealed, started, hg.1.1.1, Phase.closed])

theorem commitCheckpoint_sound {ctx : Ctx A} {a : CheckpointArgs} {w w' : World (State A)}
    (h : Sound c net w) (hr : (commitCheckpoint ctx a).run w = .ok ((), w')) :
    Sound c net w' := by
  obtain ⟨s, image, d, hs, hg, _, _, _, rfl⟩ := commitCheckpoint_ok.1 hr
  simp only [checkpointGuards, passed_cons, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at hg
  refine h.store_free (m := w) (t := sealed ctx (checkpointed s a image d)) (rooted_lookup h hs)
    rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl ?_
  rcases hg.1 with ((hp | ⟨hp, _⟩) | hp) | hp <;>
    cases ht : a.checkpoint.body.terminal <;>
    simp [sealed, checkpointed, Session.forced, hp, ht, Phase.closed]

theorem challenge_sound {ctx : Ctx A} {id epoch slot : Nat} {g : Sig} {w w' : World (State A)}
    (h : Sound c net w) (hr : (challenge ctx id epoch slot g).run w = .ok ((), w')) :
    Sound c net w' := by
  obtain ⟨s, d, hs, hg, _, _, rfl⟩ := challenge_ok.1 hr
  simp only [challengeGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  exact h.store_free (m := w) (t := sealed ctx (challenged s d)) (rooted_lookup h hs)
    rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl (by simp [sealed, challenged, hg.1.1, Phase.closed])

theorem commitInputs_sound {ctx : Ctx A} {a : InputCommit} {w w' : World (State A)}
    (h : Sound c net w) (hr : (commitInputs ctx a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, d, hs, hg, _, _, rfl⟩ := commitInputs_ok.1 hr
  simp only [commitGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  have hp := hg.1.1.1.1
  refine h.store_free (m := w) (t := sealed ctx (committed s a d)) (rooted_lookup h hs)
    rfl rfl rfl ?_ ?_ ?_ ?_ ?_ ?_ ?_ ?_ <;>
  · simp only [sealed, committed]
    split <;> simp [withCommitment, hp, Phase.closed]

/-- A resolved batch keeps the money and the roster size. -/
theorem advanceBatch_frame {ctx : Ctx A} {s t : Session} {e : Bool}
    (h : advanceBatch ctx s e = some t) :
    t.id = s.id ∧ t.custody = s.custody ∧ t.asset = s.asset ∧ t.stake = s.stake ∧
    t.liability = s.liability ∧ t.claims = s.claims ∧ t.players.length = s.players.length ∧
    t.phase.closed = false := by
  unfold advanceBatch at h
  split at h
  · split at h
    · simp only [Option.bind_eq_some_iff, Option.map_eq_some_iff] at h
      obtain ⟨an, _, result, _, d, _, rfl⟩ := h
      refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, by simp [batchDone, batchRecorded, markDnf], ?_⟩
      simp only [batchDone]
      split <;> rfl
    · cases h
  · cases h

theorem reveal_sound {ctx : Ctx A} {a : InputReveal} {w w' : World (State A)}
    (h : Sound c net w) (hr : (reveal ctx a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, t, hs, hg, ht, _, rfl⟩ := reveal_ok.1 hr
  simp only [revealGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  have hp := hg.1.1.1.1.1
  have hf : t.id = s.id ∧ t.custody = s.custody ∧ t.asset = s.asset ∧ t.stake = s.stake ∧
      t.liability = s.liability ∧ t.claims = s.claims ∧ t.players.length = s.players.length ∧
      t.phase.closed = false := by
    unfold revealed at ht
    dsimp only at ht
    split at ht
    · exact advanceBatch_frame (s := withReveal s a) ht
    · simp only [Option.some.injEq] at ht; subst ht
      simp [withReveal, hp, Phase.closed]
  obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩ := hf
  exact h.store_free (m := w) (t := sealed ctx t) (rooted_lookup h hs) rfl rfl rfl
    h1 h2 h3 h4 h5 h6 h7 (by rw [sealed_phase, h8, hp]; rfl)

theorem advanceDeadline_sound {ctx : Ctx A} {id : Nat} {w w' : World (State A)}
    (h : Sound c net w) (hr : (advanceDeadline ctx id).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, t, hs, _, ht, _, rfl⟩ := advanceDeadline_ok.1 hr
  have hf : t.id = s.id ∧ t.custody = s.custody ∧ t.asset = s.asset ∧ t.stake = s.stake ∧
      t.liability = s.liability ∧ t.claims = s.claims ∧ t.players.length = s.players.length ∧
      t.phase.closed = s.phase.closed := by
    unfold afterDeadline at ht
    cases hp : s.phase <;> simp only [hp] at ht
    case reveal =>
      obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩ := advanceBatch_frame ht
      exact ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩
    case selecting =>
      split at ht
      · simp only [Option.some.injEq] at ht; subst ht; simp [Phase.closed]
      · split at ht <;>
        · simp only [Option.map_eq_some_iff] at ht
          obtain ⟨d, _, rfl⟩ := ht
          simp [Phase.closed]
    case playing | commit =>
      simp only [Option.map_eq_some_iff] at ht
      obtain ⟨d, _, rfl⟩ := ht
      simp [Phase.closed]
    all_goals cases ht
  obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8⟩ := hf
  exact h.store_free (m := w) (t := sealed ctx t) (rooted_lookup h hs) rfl rfl rfl
    h1 h2 h3 h4 h5 h6 h7 (by rw [sealed_phase, h8])

theorem stakeItem_sound {ctx : Ctx A} {who : AccountId} {a : ItemArgs} {w w' : World (State A)}
    (h : Sound c net w) (hr : (stakeItem ctx who a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, slot, i, hs, _, _, _, _, _, _, rfl⟩ := stakeItem_ok.1 hr
  exact h.store_free (m := wagerWorld ctx s who a i w) (t := sealed ctx (wagered ctx s slot a i))
    (rooted_lookup h hs) rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl

end Iroha.Isi.Game
