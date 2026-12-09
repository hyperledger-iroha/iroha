import Iroha.Isi.Amx.GlobalHandoff

/-! What one participant instruction does to the escrow table and to the vote records. -/

namespace Iroha.Isi.Amx
variable {A : Type}

def escrowsOf (f : PState A) : List Escrow := f.participant.elim [] (·.escrows)

/-- The same escrow, closed at most further. -/
structure Continues (s t : Escrow) : Prop where
  tx : t.tx = s.tx
  effects : t.effects = s.effects
  leg : t.leg = s.leg
  custody : t.custody = s.custody
  closed : ∀ o, s.settled = some o → t.settled = some o

theorem Continues.refl (s : Escrow) : Continues s s := ⟨rfl, rfl, rfl, rfl, fun _ h => h⟩

/-- One successful instruction of a private root, whose coordinator tracker is honest with respect
to `W`, the records the coordinator really wrote. -/
inductive PStep (c : Crypto) (W : Record → Prop) (w v : World (PState A)) : Prop
  | register (ctx : PCtx A) (d source : Nat)
      (h : (registerParticipant ctx d source).run w = .ok ((), v))
  | prepare (ctx : PCtx A) (who : AccountId) (a : PrepareArgs) (hx : ctx.crypto = c)
      (hw : ∀ p kept x, w.fam.participant = some p → p.tracker.verifyRecord c kept x = true → W x.record)
      (h : (prepare ctx who a).run w = .ok ((), v))
  | settle (ctx : PCtx A) (a : SettleArgs) (hx : ctx.crypto = c)
      (hw : ∀ p kept x, w.fam.participant = some p → p.tracker.verifyRecord c kept x = true → W x.record)
      (h : (settle ctx a).run w = .ok ((), v))
  | handoff (ctx : PCtx A) (d : Nat) (b : Block) (h : (globalHandoff ctx d b).run w = .ok ((), v))

/-- Local custody facts. -/
structure Books (f : PState A) : Prop where
  distinct : ((escrowsOf f).map (·.tx)).Nodup
  voted : ∀ tx d eff, Record.prepared ⟨tx, d, some eff⟩ ∈ f.written →
    ∃ s ∈ escrowsOf f, s.tx = tx ∧ s.effects = eff

theorem original_some {ctx : PCtx A} {f : PState A} {d : Nat} {p : Participant}
    (h : original ctx f d = some p) : f.participant = some p ∧ p.dataspace = d := by
  unfold original at h
  simp only [Option.filter_eq_some_iff, Bool.and_eq_true, beq_iff_eq] at h
  exact ⟨h.1, h.2.1.1.2⟩

theorem transferred_frame {ctx : PCtx A} {b : Bool} {m : Move} {w v : World (PState A)}
    (h : Transferred ctx b m w v) : v.fam.participant = w.fam.participant ∧
      v.fam.written = w.fam.written ∧ v.fam.captured = w.fam.captured := by
  obtain ⟨_, _, _, _, _, _, _, rfl⟩ := h
  exact ⟨rfl, rfl, rfl⟩

theorem distinct_tx {xs : List Escrow} (h : (xs.map (·.tx)).Nodup) {a b : Escrow} (ha : a ∈ xs)
    (hb : b ∈ xs) (he : a.tx = b.tx) : a = b := by
  induction xs with
  | nil => cases ha
  | cons x xs ih =>
    simp only [List.map_cons, List.nodup_cons, List.mem_map, not_exists, not_and] at h
    rcases List.mem_cons.1 ha with p | p <;> rcases List.mem_cons.1 hb with q | q
    · rw [p, q]
    · exact absurd (by rw [← he, p]) (h.1 b q)
    · exact absurd (by rw [he, q]) (h.1 a p)
    · exact ih h.2 p q

/-- The consequences of one step for escrows, votes and settlements. -/
structure Moves (W : Record → Prop) (f g : PState A) : Prop where
  books : Books g
  keeps : ∀ s ∈ escrowsOf f, ∃ t ∈ escrowsOf g, Continues s t
  settled : ∀ t ∈ escrowsOf g, ∀ o, t.settled = some o →
    (∃ s ∈ escrowsOf f, s.tx = t.tx ∧ s.settled = some o) ∨ W (.decision ⟨t.tx, o⟩)
  written : ∀ r ∈ f.written, r ∈ g.written

theorem Moves.same {W : Record → Prop} {f g : PState A} (hb : Books f)
    (he : escrowsOf g = escrowsOf f) (hw : g.written = f.written) : Moves W f g :=
  ⟨⟨by rw [he]; exact hb.distinct, by rw [he, hw]; exact hb.voted⟩,
    fun s hs => ⟨s, by rw [he]; exact hs, .refl s⟩,
    fun t ht o hs => .inl ⟨t, by rw [he] at ht; exact ht, rfl, hs⟩,
    fun r hr => by rw [hw]; exact hr⟩

theorem register_moves {W : Record → Prop} {ctx : PCtx A} {d source : Nat} {w v : World (PState A)}
    (hb : Books w.fam) (h : (registerParticipant ctx d source).run w = .ok ((), v)) :
    Moves W w.fam v.fam := by
  obtain ⟨s, t, _, _, hn, _, _, _, _, _, rfl⟩ := registerParticipant_ok.1 h
  exact .same hb (by simp [escrowsOf, hn, newParticipant]) rfl

theorem handoff_moves {W : Record → Prop} {ctx : PCtx A} {d : Nat} {b : Block} {w v : World (PState A)}
    (hb : Books w.fam) (h : (globalHandoff ctx d b).run w = .ok ((), v)) : Moves W w.fam v.fam := by
  obtain ⟨_, p, f, hp, hf, rfl⟩ := globalHandoff_ok.1 h
  rcases handedOffGlobal_cases hf with rfl | ⟨n, _, _, _, rfl⟩
  · exact .same hb rfl rfl
  · refine .same hb ?_ rfl
    simp only [escrowsOf, (original_some hp).1, Option.elim_some]
    exact (observe_keeps _ _).1

theorem prepare_moves {W : Record → Prop} {ctx : PCtx A} {who : AccountId}
    {a : PrepareArgs} {w v : World (PState A)} (hb : Books w.fam)
    (h : (prepare ctx who a).run w = .ok ((), v)) : Moves W w.fam v.fam := by
  obtain ⟨p, l, m, hp, he, rfl⟩ := prepare_ok.1 h
  have hpart := (original_some hp.participant).1
  have hfr : m.fam.participant = w.fam.participant ∧ m.fam.written = w.fam.written := by
    rcases he with ⟨_, rfl⟩ | ⟨_, _, ht⟩
    · exact ⟨rfl, rfl⟩
    · exact ⟨(transferred_frame ht).1, (transferred_frame ht).2.1⟩
  have hw : (preparedState ctx m.fam p a l (pays ctx w p a l)).written =
      w.fam.written ++ [voteRecord ctx p a l (pays ctx w p a l)] := by
    simp [preparedState, hfr.2]
  have hold : escrowsOf w.fam = p.escrows := by simp [escrowsOf, hpart]
  have hnew : escrowsOf (preparedState ctx m.fam p a l (pays ctx w p a l)) =
      if pays ctx w p a l then p.escrows ++ [newEscrow ctx p a l] else p.escrows := by
    simp [escrowsOf, preparedState, preparedNext, preparedRaw, Participant.observe]
  rcases he with ⟨hy, _⟩ | ⟨hy, hpay, _⟩
  · rw [hy] at hw hnew
    simp only [Bool.false_eq_true, if_false] at hnew
    refine ⟨⟨by rw [hy, hnew, ← hold]; exact hb.distinct, fun tx d eff hr => ?_⟩, fun s hs => ?_,
      fun t ht o ho => ?_, fun r hr => ?_⟩
    · rw [hy] at hr ⊢
      rw [hw] at hr
      rw [hnew, ← hold]
      rcases List.mem_append.1 hr with hr | hr
      · exact hb.voted tx d eff hr
      · simp [voteRecord] at hr
    · rw [hy, hnew, ← hold]; exact ⟨s, hs, .refl s⟩
    · rw [hy, hnew, ← hold] at ht; exact .inl ⟨t, ht, rfl, ho⟩
    · rw [hy, hw]; exact List.mem_append_left _ hr
  · rw [hy] at hw hnew
    simp only [if_true] at hnew
    simp only [payGuards, passed_cons, Option.isNone_iff_eq_none] at hpay
    have hfresh : ∀ s ∈ p.escrows, s.tx ≠ a.id ctx := by
      have := hpay.1
      simp only [Participant.escrow, List.find?_eq_none, beq_iff_eq] at this
      exact this
    refine ⟨⟨?_, fun tx d eff hr => ?_⟩, fun s hs => ?_, fun t ht o ho => ?_, fun r hr => ?_⟩
    · rw [hy, hnew, List.map_append, List.nodup_append]
      refine ⟨by rw [← hold]; exact hb.distinct, by simp, fun x hx' y hy' => ?_⟩
      obtain ⟨s, hs, rfl⟩ := List.mem_map.1 hx'
      simp only [List.map_cons, List.map_nil, List.mem_singleton] at hy'
      subst hy'
      exact hfresh s hs
    · rw [hy] at hr ⊢
      rw [hw] at hr
      rw [hnew]
      rcases List.mem_append.1 hr with hr | hr
      · obtain ⟨s, hs, h1, h2⟩ := hb.voted tx d eff hr
        exact ⟨s, by rw [hold] at hs; exact List.mem_append_left _ hs, h1, h2⟩
      · simp only [voteRecord, List.mem_singleton, Record.prepared.injEq, Prepared.mk.injEq, if_true,
          Option.some.injEq] at hr
        exact ⟨newEscrow ctx p a l, by simp, hr.1.symm, hr.2.2.symm⟩
    · rw [hy, hnew]; rw [hold] at hs
      exact ⟨s, List.mem_append_left _ hs, .refl s⟩
    · rw [hy, hnew] at ht
      rcases List.mem_append.1 ht with ht | ht
      · exact .inl ⟨t, by rw [hold]; exact ht, rfl, ho⟩
      · simp only [List.mem_singleton] at ht
        subst ht
        simp [newEscrow] at ho
    · rw [hy, hw]; exact List.mem_append_left _ hr

end Iroha.Isi.Amx
