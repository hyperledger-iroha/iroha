import Iroha.Isi.Amx.Decide

/-! The coordinator's safety invariant over every instruction, every end of block and every advance
of the clock: a transaction is decided at most once, `Commit` only after a certified `Yes` of every
participant, and a transaction that left the state can never be begun again. -/

namespace Iroha.Isi.Amx

theorem nodup_subset_length : ∀ {ys ps : List Nat}, ys.Nodup → (∀ y ∈ ys, y ∈ ps) →
    ys.length ≤ ps.length
  | [], _, _, _ => Nat.zero_le _
  | y :: ys, ps, hn, hs => by
    have hy := hs y (by simp)
    rw [List.nodup_cons] at hn
    have : ys.length ≤ (ps.erase y).length := nodup_subset_length hn.2 (fun z hz => by
      have hne : z ≠ y := fun e => hn.1 (e ▸ hz)
      exact (List.mem_erase_of_ne hne).2 (hs z (by simp [hz])))
    rw [List.length_erase_of_mem hy] at this
    have : 0 < ps.length := List.length_pos_of_mem hy
    simp only [List.length_cons]; omega

/-- Distinct votes of participants that are as many as the participants cover them all. -/
theorem votes_cover {ys ps : List Nat} (hn : ys.Nodup) (hs : ∀ y ∈ ys, y ∈ ps)
    (hl : ps.length ≤ ys.length) : ∀ p ∈ ps, p ∈ ys := by
  intro p hp
  refine Classical.byContradiction fun hne => ?_
  have : ys.length ≤ (ps.erase p).length := nodup_subset_length hn (fun z hz => by
    have : z ≠ p := fun e => hne (e ▸ hz)
    exact (List.mem_erase_of_ne this).2 (hs z hz))
  rw [List.length_erase_of_mem hp] at this
  have : 0 < ps.length := List.length_pos_of_mem hp
  omega

/-- `P p`: participant chain `p.participant` really wrote the vote record `p`. -/
structure Coord (c : Crypto) (P : Prepared → Prop) (f : GState) (h t : Nat) : Prop where
  distinct : (f.entries.map (·.begun.tx)).Nodup
  shape : ∀ e ∈ f.entries, ∃ T : Transaction, e.begun = T.begun c ∧ Record.begun e.begun ∈ f.written
  tracked : ∀ b, Record.begun b ∈ f.written → (∃ T : Transaction, b = T.begun c) ∧
    ((∃ e ∈ f.entries, e.begun = b) ∨ b.due h t = true)
  decided : ∀ d, Record.decision d ∈ f.written → ∃ b, Record.begun b ∈ f.written ∧ b.tx = d.tx
  pending : ∀ e ∈ f.entries, e.decided = none → ∀ o, Record.decision ⟨e.begun.tx, o⟩ ∉ f.written
  unique : ∀ tx o o', Record.decision ⟨tx, o⟩ ∈ f.written → Record.decision ⟨tx, o'⟩ ∈ f.written →
    o = o'
  votes : ∀ e ∈ f.entries, (e.yes.map (·.1)).Nodup ∧
    ∀ y ∈ e.yes, y.1 ∈ e.begun.participants ∧ P ⟨e.begun.tx, y.1, some y.2⟩
  unanimous : ∀ tx, Record.decision ⟨tx, .commit⟩ ∈ f.written →
    ∃ b, Record.begun b ∈ f.written ∧ b.tx = tx ∧
      ∀ d ∈ b.participants, ∃ eff, P ⟨tx, d, some eff⟩

theorem entry_mem {f : GState} {tx : Nat} {e : Entry} (h : f.entry tx = some e) :
    e ∈ f.entries ∧ e.begun.tx = tx :=
  ⟨List.mem_of_find?_eq_some h, by simpa using List.find?_some h⟩

theorem openEntry_mem {f : GState} {tx : Nat} {e : Entry} (h : openEntry f tx = some e) :
    e ∈ f.entries ∧ e.begun.tx = tx ∧ e.decided = none := by
  unfold openEntry at h
  simp only [Option.filter_eq_some_iff, Option.isNone_iff_eq_none] at h
  exact ⟨(entry_mem h.1).1, (entry_mem h.1).2, h.2⟩

/-- Entries with the same transaction are the same entry. -/
theorem Coord.same {c : Crypto} {P : Prepared → Prop} {f : GState} {h t : Nat}
    (hC : Coord c P f h t) {e e' : Entry} (he : e ∈ f.entries) (he' : e' ∈ f.entries)
    (ht : e.begun.tx = e'.begun.tx) : e = e' := by
  have hn := hC.distinct
  generalize f.entries = xs at hn he he'
  induction xs with
  | nil => cases he
  | cons x xs ih =>
    simp only [List.map_cons, List.nodup_cons, List.mem_map, not_exists, not_and] at hn
    rcases List.mem_cons.1 he with a | a <;> rcases List.mem_cons.1 he' with b | b
    · rw [a, b]
    · exact absurd (by rw [← ht, a]) (hn.1 e' b)
    · exact absurd (by rw [ht, b]) (hn.1 e a)
    · exact ih hn.2 a b

theorem Coord.tick {c : Crypto} {P : Prepared → Prop} {f : GState} {h t h' t' : Nat}
    (hC : Coord c P f h t) (hh : h ≤ h') (ht : t ≤ t') : Coord c P f h' t' := by
  refine { hC with tracked := fun b hb => ⟨(hC.tracked b hb).1, ?_⟩ }
  rcases (hC.tracked b hb).2 with h1 | h1
  · exact .inl h1
  · refine .inr ?_
    simp only [Begin.due, Bool.or_eq_true, decide_eq_true_eq] at h1 ⊢
    omega

/-- An admitted transaction was never decided and never begun before. -/
theorem Coord.begin {c : Crypto} {P : Prepared → Prop} {ctx : GCtx} {T : Transaction}
    {w w' : World GState} (hinj : ∀ a b, c.txId a = c.txId b → a = b) (hx : ctx.crypto = c)
    (hC : Coord c P w.fam ctx.height ctx.time) (hr : (begin ctx T).run w = .ok ((), w')) :
    Coord c P w'.fam ctx.height ctx.time := by
  have ad := begin_admitted hr
  obtain ⟨_, rfl⟩ := begin_ok.1 hr
  have fresh : ∀ e ∈ w.fam.entries, e.begun.tx ≠ c.txId T := by
    have := ad.fresh
    simp only [GState.entry, hx, List.find?_eq_none, beq_iff_eq] at this
    exact this
  have never : ∀ b, Record.begun b ∈ w.fam.written → b.tx ≠ c.txId T := by
    intro b hb he
    obtain ⟨⟨T', hT⟩, h1⟩ := hC.tracked b hb
    have : T' = T := hinj _ _ (by rw [hT] at he; exact he)
    subst this
    rcases h1 with ⟨e, hm, hb'⟩ | h1
    · exact fresh e hm (by rw [hb']; exact he)
    · have := ad.timely
      rw [hx, ← hT, h1] at this
      cases this
  have nodec : ∀ o, Record.decision ⟨c.txId T, o⟩ ∉ w.fam.written := by
    intro o ho
    obtain ⟨b, hb, ht⟩ := hC.decided _ ho
    exact never b hb ht
  have hw : (begunState ctx w.fam T).written = w.fam.written ++ [.begun (T.begun c)] := by
    simp [begunState, hx]
  have he : (begunState ctx w.fam T).entries = w.fam.entries ++ [newEntry ctx w.fam T] := rfl
  have nb : (newEntry ctx w.fam T).begun = T.begun c := by simp [newEntry, hx]
  have dec : ∀ d, Record.decision d ∈ (begunState ctx w.fam T).written ↔
      Record.decision d ∈ w.fam.written := fun d => by simp [hw]
  refine ⟨?_, fun e hm => ?_, fun b hb => ?_, fun d hd => ?_, fun e hm hn o => ?_,
    fun tx o o' h1 h2 => hC.unique tx o o' ((dec _).1 h1) ((dec _).1 h2), fun e hm => ?_,
    fun tx h1 => ?_⟩
  · rw [he, List.map_append, List.nodup_append]
    refine ⟨hC.distinct, by simp, ?_⟩
    intro a ha b hb
    obtain ⟨e, hm, rfl⟩ := List.mem_map.1 ha
    simp only [List.map_cons, List.map_nil, List.mem_singleton] at hb
    subst hb
    rw [nb]; exact fresh e hm
  · rw [he] at hm
    rcases List.mem_append.1 hm with hm | hm
    · obtain ⟨T', h1, h2⟩ := hC.shape e hm
      exact ⟨T', h1, by rw [hw]; exact List.mem_append_left _ h2⟩
    · simp only [List.mem_singleton] at hm; subst hm
      exact ⟨T, nb, by rw [hw, nb]; simp⟩
  · rw [hw] at hb
    rcases List.mem_append.1 hb with hb | hb
    · obtain ⟨h1, h2⟩ := hC.tracked b hb
      refine ⟨h1, h2.imp (fun ⟨e, hm, hb⟩ => ⟨e, ?_, hb⟩) id⟩
      rw [he]; exact List.mem_append_left _ hm
    · simp only [List.mem_singleton, Record.begun.injEq] at hb; subst hb
      exact ⟨⟨T, rfl⟩, .inl ⟨newEntry ctx w.fam T, by rw [he]; simp, nb⟩⟩
  · obtain ⟨b, h1, h2⟩ := hC.decided d ((dec _).1 hd)
    exact ⟨b, by rw [hw]; exact List.mem_append_left _ h1, h2⟩
  · rw [dec]
    rw [he] at hm
    rcases List.mem_append.1 hm with hm | hm
    · exact hC.pending e hm hn o
    · simp only [List.mem_singleton] at hm; subst hm
      rw [nb]; exact nodec o
  · rw [he] at hm
    rcases List.mem_append.1 hm with hm | hm
    · exact hC.votes e hm
    · simp only [List.mem_singleton] at hm; subst hm
      simp [newEntry]
  · obtain ⟨b, h2, h3⟩ := hC.unanimous tx ((dec _).1 h1)
    exact ⟨b, by rw [hw]; exact List.mem_append_left _ h2, h3⟩

end Iroha.Isi.Amx
