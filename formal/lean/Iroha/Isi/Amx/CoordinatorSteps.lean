import Iroha.Isi.Amx.Coordinator

/-! Decisions, votes and the end of a block preserve the coordinator invariant. -/

namespace Iroha.Isi.Amx
variable {c : Crypto} {P : Prepared → Prop} {f : GState} {h t : Nat}

/-- Deciding an undecided entry with verified votes. -/
theorem Coord.decide' (hC : Coord c P f h t) {e : Entry} {o : Outcome} {yes : List (Nat × Nat)}
    (he : e ∈ f.entries) (hn : e.decided = none)
    (hv : (yes.map (·.1)).Nodup ∧
      ∀ y ∈ yes, y.1 ∈ e.begun.participants ∧ P ⟨e.begun.tx, y.1, some y.2⟩)
    (hu : o = .commit → ∀ d ∈ e.begun.participants, ∃ eff, P ⟨e.begun.tx, d, some eff⟩) :
    Coord c P (decide' f e.begun.tx o h t yes) h t := by
  obtain ⟨T, hT, hbw⟩ := hC.shape e he
  have hw : (Amx.decide' f e.begun.tx o h t yes).written =
      f.written ++ [.decision ⟨e.begun.tx, o⟩] := rfl
  have hent : ∀ x, x ∈ (Amx.decide' f e.begun.tx o h t yes).entries → ∃ y ∈ f.entries,
      x.begun = y.begun ∧ ((y.begun.tx = e.begun.tx ∧ x.yes = yes ∧ x.decided = some (o, h, t)) ∨
        (y.begun.tx ≠ e.begun.tx ∧ x = y)) := by
    intro x hx
    obtain ⟨y, hy, rfl⟩ := List.mem_map.1 hx
    refine ⟨y, hy, ?_⟩
    by_cases hyt : y.begun.tx = e.begun.tx
    · rw [if_pos hyt]; exact ⟨rfl, .inl ⟨hyt, rfl, rfl⟩⟩
    · rw [if_neg hyt]; exact ⟨rfl, .inr ⟨hyt, rfl⟩⟩
  have hdec : ∀ d, Record.decision d ∈ (Amx.decide' f e.begun.tx o h t yes).written ↔
      Record.decision d ∈ f.written ∨ d = ⟨e.begun.tx, o⟩ := fun d => by simp [hw]
  have hbeg : ∀ b, Record.begun b ∈ (Amx.decide' f e.begun.tx o h t yes).written ↔
      Record.begun b ∈ f.written := fun b => by simp [hw]
  refine ⟨?_, fun x hx => ?_, fun b hb => ?_, fun d hd => ?_, fun x hx hxn o' => ?_,
    fun tx o1 o2 h1 h2 => ?_, fun x hx => ?_, fun tx h1 => ?_⟩
  · have : (Amx.decide' f e.begun.tx o h t yes).entries.map (·.begun.tx) =
        f.entries.map (·.begun.tx) := by
      simp only [Amx.decide', List.map_map]
      refine List.map_congr_left (fun y _ => ?_)
      simp only [Function.comp]; split <;> rfl
    rw [this]; exact hC.distinct
  · obtain ⟨y, hy, hb, _⟩ := hent x hx
    obtain ⟨T', h1, h2⟩ := hC.shape y hy
    exact ⟨T', by rw [hb]; exact h1, by rw [hb, hbeg]; exact h2⟩
  · rw [hbeg] at hb
    obtain ⟨h1, h2⟩ := hC.tracked b hb
    refine ⟨h1, h2.imp (fun ⟨y, hy, hb'⟩ => ?_) id⟩
    refine ⟨_, List.mem_map_of_mem hy, ?_⟩
    dsimp only
    split <;> exact hb'
  · rcases (hdec d).1 hd with hd | rfl
    · obtain ⟨b, h1, h2⟩ := hC.decided d hd
      exact ⟨b, (hbeg b).2 h1, h2⟩
    · exact ⟨e.begun, (hbeg _).2 hbw, rfl⟩
  · obtain ⟨y, hy, hb, ⟨_, _, hd⟩ | ⟨hne, rfl⟩⟩ := hent x hx
    · rw [hd] at hxn; cases hxn
    · rw [hdec]
      rintro (hm | hm)
      · exact hC.pending x hy hxn o' hm
      · exact hne (congrArg Decision.tx hm)
  · rcases (hdec _).1 h1 with h1 | h1 <;> rcases (hdec _).1 h2 with h2 | h2
    · exact hC.unique tx o1 o2 h1 h2
    · cases h2; exact absurd h1 (hC.pending e he hn _)
    · cases h1; exact absurd h2 (hC.pending e he hn _)
    · cases h1; cases h2; rfl
  · obtain ⟨y, hy, hb, ⟨htx, hys, _⟩ | ⟨_, rfl⟩⟩ := hent x hx
    · have : y = e := hC.same hy he htx
      subst this
      rw [hys, hb]; exact hv
    · exact hC.votes x hy
  · rcases (hdec _).1 h1 with h1 | h1
    · obtain ⟨b, h2, h3⟩ := hC.unanimous tx h1
      exact ⟨b, (hbeg b).2 h2, h3⟩
    · cases h1
      exact ⟨e.begun, (hbeg _).2 hbw, rfl, hu rfl⟩

/-- Recording a vote without deciding. -/
theorem Coord.recordYes (hC : Coord c P f h t) {e : Entry} {yes : List (Nat × Nat)}
    (he : e ∈ f.entries)
    (hv : (yes.map (·.1)).Nodup ∧
      ∀ y ∈ yes, y.1 ∈ e.begun.participants ∧ P ⟨e.begun.tx, y.1, some y.2⟩) :
    Coord c P (recordYes f e.begun.tx yes) h t := by
  have hent : ∀ x, x ∈ (Amx.recordYes f e.begun.tx yes).entries → ∃ y ∈ f.entries,
      x.begun = y.begun ∧ x.decided = y.decided ∧ ((y.begun.tx = e.begun.tx ∧ x.yes = yes) ∨
        x.yes = y.yes) := by
    intro x hx
    obtain ⟨y, hy, rfl⟩ := List.mem_map.1 hx
    refine ⟨y, hy, ?_⟩
    by_cases hyt : y.begun.tx = e.begun.tx
    · rw [if_pos hyt]; exact ⟨rfl, rfl, .inl ⟨hyt, rfl⟩⟩
    · rw [if_neg hyt]; exact ⟨rfl, rfl, .inr rfl⟩
  refine ⟨?_, fun x hx => ?_, fun b hb => ?_, hC.decided, fun x hx hxn o' => ?_, hC.unique,
    fun x hx => ?_, hC.unanimous⟩
  · have : (Amx.recordYes f e.begun.tx yes).entries.map (·.begun.tx) =
        f.entries.map (·.begun.tx) := by
      simp only [Amx.recordYes, List.map_map]
      refine List.map_congr_left (fun y _ => ?_)
      simp only [Function.comp]; split <;> rfl
    rw [this]; exact hC.distinct
  · obtain ⟨y, hy, hb, _⟩ := hent x hx
    rw [hb]; exact hC.shape y hy
  · obtain ⟨h1, h2⟩ := hC.tracked b hb
    refine ⟨h1, h2.imp (fun ⟨y, hy, hb'⟩ => ⟨_, List.mem_map_of_mem hy, ?_⟩) id⟩
    dsimp only
    split <;> exact hb'
  · obtain ⟨y, hy, hb, hd, _⟩ := hent x hx
    rw [hb]; exact hC.pending y hy (hd ▸ hxn) o'
  · obtain ⟨y, hy, hb, _, ⟨htx, hys⟩ | hys⟩ := hent x hx
    · have : y = e := hC.same hy he htx
      subst this
      rw [hys, hb]; exact hv
    · rw [hys, hb]; exact hC.votes y hy

/-- Counting a vote that its participant's chain really wrote. -/
theorem Coord.counted {ctx : GCtx} (hC : Coord c P f ctx.height ctx.time) {e : Entry} {p : Prepared}
    (he : e ∈ f.entries) (hn : e.decided = none) (ht : p.tx = e.begun.tx) (hP : P p)
    (hm : p.participant ∈ e.begun.participants)
    (hy : e.yes.any (fun y => y.1 == p.participant) = false) :
    Coord c P (counted ctx f e p) ctx.height ctx.time := by
  have hv := hC.votes e he
  unfold Amx.counted
  split
  · rw [ht]
    exact hC.decide' he hn hv (fun h => by cases h)
  · rename_i eff hvote
    have hv' : ((withVote e p.participant eff).map (·.1)).Nodup ∧
        ∀ y ∈ withVote e p.participant eff,
          y.1 ∈ e.begun.participants ∧ P ⟨e.begun.tx, y.1, some y.2⟩ := by
      refine ⟨?_, fun y hy' => ?_⟩
      · simp only [withVote, List.map_append, List.map_cons, List.map_nil]
        rw [List.nodup_append]
        refine ⟨hv.1, by simp, fun a ha b hb => ?_⟩
        simp only [List.mem_singleton] at hb
        subst hb
        obtain ⟨y, hy', rfl⟩ := List.mem_map.1 ha
        have := List.any_eq_false.1 hy y hy'
        simpa using this
      · rcases List.mem_append.1 hy' with hy' | hy'
        · exact hv.2 y hy'
        · simp only [List.mem_singleton] at hy'
          subst hy'
          refine ⟨hm, ?_⟩
          rw [← ht, ← hvote]; exact hP
    split
    · rw [ht]; exact hC.recordYes he hv'
    · rename_i hnot
      rw [ht]
      refine hC.decide' he hn hv' (fun _ d hd => ?_)
      have hlen : e.begun.participants.length ≤ (withVote e p.participant eff).length :=
        Nat.le_of_not_lt (fun h => hnot (.inl h))
      have hcov := votes_cover hv'.1 (fun y hy' => by
        obtain ⟨z, hz, rfl⟩ := List.mem_map.1 hy'
        exact (hv'.2 z hz).1) (by simpa using hlen) d hd
      obtain ⟨z, hz, rfl⟩ := List.mem_map.1 hcov
      exact ⟨z.2, (hv'.2 z hz).2⟩

/-- The end of a block aborts undecided due entries and drops every due entry. -/
theorem Coord.closeBlock (hC : Coord c P f h t) : Coord c P (closeBlock f h t) h t := by
  have hmem : ∀ x, x ∈ (Amx.closeBlock f h t).entries ↔ x ∈ f.entries ∧ x.begun.due h t = false := by
    intro x; simp [Amx.closeBlock]
  have hdec : ∀ d, Record.decision d ∈ (Amx.closeBlock f h t).written ↔ Record.decision d ∈ f.written ∨
      ∃ e ∈ f.entries, e.begun.due h t = true ∧ e.decided = none ∧ d = ⟨e.begun.tx, .abort⟩ := by
    intro d
    simp only [Amx.closeBlock, List.mem_append, List.mem_map, List.mem_filter, Bool.and_eq_true,
      Option.isNone_iff_eq_none, Record.decision.injEq]
    constructor
    · rintro (h | ⟨e, ⟨h1, h2, h3⟩, rfl⟩)
      · exact .inl h
      · exact .inr ⟨e, h1, h2, h3, rfl⟩
    · rintro (h | ⟨e, h1, h2, h3, rfl⟩)
      · exact .inl h
      · exact .inr ⟨e, ⟨h1, h2, h3⟩, rfl⟩
  have hbeg : ∀ b, Record.begun b ∈ (Amx.closeBlock f h t).written ↔ Record.begun b ∈ f.written := by
    intro b; simp [Amx.closeBlock]
  refine ⟨?_, fun x hx => ?_, fun b hb => ?_, fun d hd => ?_, fun x hx hxn o' => ?_,
    fun tx o1 o2 h1 h2 => ?_, fun x hx => hC.votes x ((hmem x).1 hx).1, fun tx h1 => ?_⟩
  · exact hC.distinct.sublist (List.Sublist.map _ List.filter_sublist)
  · obtain ⟨T, h1, h2⟩ := hC.shape x ((hmem x).1 hx).1
    exact ⟨T, h1, (hbeg _).2 h2⟩
  · obtain ⟨h1, h2⟩ := hC.tracked b ((hbeg b).1 hb)
    refine ⟨h1, ?_⟩
    rcases h2 with ⟨e, he, rfl⟩ | h2
    · cases hd : e.begun.due h t with
      | true => exact .inr rfl
      | false => exact .inl ⟨e, (hmem e).2 ⟨he, hd⟩, rfl⟩
    · exact .inr h2
  · rcases (hdec d).1 hd with hd | ⟨e, he, _, _, rfl⟩
    · obtain ⟨b, h1, h2⟩ := hC.decided d hd
      exact ⟨b, (hbeg b).2 h1, h2⟩
    · obtain ⟨_, _, h2⟩ := hC.shape e he
      exact ⟨e.begun, (hbeg _).2 h2, rfl⟩
  · obtain ⟨hx1, hx2⟩ := (hmem x).1 hx
    rw [hdec]
    rintro (hm | ⟨e, he, hd, _, hm⟩)
    · exact hC.pending x hx1 hxn o' hm
    · have := hC.same hx1 he (congrArg Decision.tx hm)
      subst this
      rw [hx2] at hd; cases hd
  · rcases (hdec _).1 h1 with h1 | ⟨e, he, _, hn, h1⟩ <;>
      rcases (hdec _).1 h2 with h2 | ⟨e', he', _, hn', h2⟩
    · exact hC.unique tx o1 o2 h1 h2
    · cases h2; exact absurd h1 (hC.pending e' he' hn' _)
    · cases h1; exact absurd h2 (hC.pending e he hn _)
    · exact (congrArg Decision.outcome h1).trans (congrArg Decision.outcome h2).symm
  · rcases (hdec _).1 h1 with h1 | ⟨e, _, _, _, h1⟩
    · obtain ⟨b, h2, h3⟩ := hC.unanimous tx h1
      exact ⟨b, (hbeg b).2 h2, h3⟩
    · cases h1

end Iroha.Isi.Amx
