import Iroha.Isi.Amx.Custody

/-! Two-phase commit over a network: one coordinator and any number of private roots. No transaction
is settled both ways, no escrow is settled twice, and one committed leg implies that every other leg
is escrowed and can only be committed. -/

namespace Iroha.Isi.Amx
variable {A : Type}

theorem settle_moves {W : Record → Prop} {ctx : PCtx A} {a : SettleArgs} {w v : World (PState A)}
    (hb : Books w.fam)
    (hw : ∀ p kept x, w.fam.participant = some p →
      p.tracker.verifyRecord ctx.crypto kept x = true → W x.record)
    (h : (settle ctx a).run w = .ok ((), v)) : Moves W w.fam v.fam := by
  obtain ⟨p, d, hpo, hrec, hver, _⟩ := settle_authority h
  obtain ⟨p', d', m, hs, hr, rfl⟩ := settle_ok.1 h
  have e1 : p = p' := Option.some.inj (hpo.symm.trans hs.participant)
  subst e1
  have e2 : d = d' := by
    have := hs.decision
    unfold SettleArgs.decision at this
    rw [hrec] at this
    exact Option.some.inj this
  subst e2
  have hpart := (original_some hpo).1
  have cert : W (.decision d) := by
    have := hw p _ _ hpart hver
    rwa [hrec] at this
  have hfr : m.fam.written = w.fam.written := by
    rcases hr with ⟨_, rfl⟩ | ⟨_, _, _, _, _, ht, _, _, _, _, rfl⟩
    · rfl
    · exact (transferred_frame ht).2.1
  have hold : escrowsOf w.fam = p.escrows := by simp [escrowsOf, hpart]
  have hnew : escrowsOf (settledState m.fam p d a.proof.block.height) =
      if (p.entry d.tx).isSome ∧ closes p d.tx = true then
        p.escrows.map fun s => if s.tx = d.tx then { s with settled := some d.outcome } else s
      else p.escrows := by
    simp only [escrowsOf, settledState, settledNext, Option.elim_some, Participant.observe, settledRaw]
    cases he : p.entry d.tx with
    | none => simp
    | some e => simp
  by_cases hc : (p.entry d.tx).isSome ∧ closes p d.tx = true
  · rw [if_pos hc] at hnew
    -- The closed escrow was unsettled.
    obtain ⟨s0, hs0, hm0⟩ : ∃ s, p.escrow d.tx = some s ∧ escrowMatches ctx p d.tx s = true := by
      rcases hr with ⟨hf, _⟩ | ⟨_, s, h1, h2, _⟩
      · rw [hc.2] at hf; cases hf
      · exact ⟨s, h1, h2⟩
    have hmem : s0 ∈ p.escrows ∧ s0.tx = d.tx :=
      ⟨List.mem_of_find?_eq_some hs0, by simpa using List.find?_some hs0⟩
    have hunset : s0.settled = none := by
      simp only [escrowMatches, Bool.and_eq_true, Option.isNone_iff_eq_none] at hm0
      exact hm0.1.1.1.1
    have hdist : (p.escrows.map (·.tx)).Nodup := by rw [← hold]; exact hb.distinct
    have htx : (p.escrows.map fun s => if s.tx = d.tx then { s with settled := some d.outcome } else s).map
        (·.tx) = p.escrows.map (·.tx) := by
      rw [List.map_map]
      refine List.map_congr_left (fun s _ => ?_)
      simp only [Function.comp]; split <;> rfl
    refine ⟨⟨by rw [hnew, htx]; exact hdist, fun tx d' eff hr' => ?_⟩, fun s hs' => ?_,
      fun t ht o ho => ?_, fun r hr' => by show r ∈ m.fam.written; rw [hfr]; exact hr'⟩
    · have : Record.prepared ⟨tx, d', some eff⟩ ∈ w.fam.written := by
        rw [← hfr]; exact hr'
      obtain ⟨s, hs', h1, h2⟩ := hb.voted tx d' eff this
      rw [hold] at hs'
      rw [hnew]
      refine ⟨_, List.mem_map_of_mem hs', ?_, ?_⟩ <;> dsimp only <;> split <;> simp [h1, h2]
    · rw [hold] at hs'
      rw [hnew]
      refine ⟨_, List.mem_map_of_mem hs', ?_⟩
      dsimp only
      split
      · rename_i he
        have : s = s0 := distinct_tx hdist hs' hmem.1 (he.trans hmem.2.symm)
        exact ⟨rfl, rfl, rfl, rfl, fun o ho => by rw [this, hunset] at ho; cases ho⟩
      · exact .refl s
    · rw [hnew] at ht
      obtain ⟨s, hs', rfl⟩ := List.mem_map.1 ht
      by_cases he : s.tx = d.tx
      · rw [if_pos he] at ho ⊢
        simp only [Option.some.injEq] at ho
        refine .inr ?_
        show W (.decision ⟨s.tx, o⟩)
        rw [he, ← ho]; exact cert
      · rw [if_neg he] at ho ⊢
        exact .inl ⟨s, by rw [hold]; exact hs', rfl, ho⟩
  · rw [if_neg hc] at hnew
    have : escrowsOf (settledState m.fam p d a.proof.block.height) = escrowsOf w.fam := by
      rw [hnew, hold]
    exact .same hb this hfr

theorem pstep_moves {c : Crypto} {W : Record → Prop} {w v : World (PState A)} (hb : Books w.fam)
    (h : PStep c W w v) : Moves W w.fam v.fam := by
  cases h with
  | register ctx d source h => exact register_moves hb h
  | prepare ctx who a hx hw h => exact prepare_moves hb h
  | settle ctx a hx hw h => exact settle_moves hb (by rw [hx]; exact hw) h
  | handoff ctx d b h => exact handoff_moves hb h

/-! ## The network -/

/-- The coordinator with its block clock, and every private root by data space. -/
structure Sys (A : Type) where
  coordinator : World GState
  height : Nat
  time : Nat
  root : Nat → World (PState A)

/-- The coordinator's trackers are honest: a certified vote was written by its participant's root. -/
def Honest (c : Crypto) (S : Sys A) : Prop :=
  ∀ d t x, S.coordinator.fam.tracker d = some t → t.verifyRecord c [] x = true →
    x.record ∈ (S.root d).fam.written

inductive SysStep (c : Crypto) (S : Sys A) : Sys A → Prop
  | tick (h t : Nat) (hh : S.height ≤ h) (ht : S.time ≤ t) : SysStep c S { S with height := h, time := t }
  | close : SysStep c S { S with
      coordinator := { S.coordinator with fam := closeBlock S.coordinator.fam S.height S.time } }
  | begin (ctx : GCtx) (T : Transaction) (v) (hx : ctx.crypto = c) (h1 : ctx.height = S.height)
      (h2 : ctx.time = S.time) (h : (begin ctx T).run S.coordinator = .ok ((), v)) :
      SysStep c S { S with coordinator := v }
  | expire (ctx : GCtx) (tx : Nat) (v) (h1 : ctx.height = S.height) (h2 : ctx.time = S.time)
      (h : (expire ctx tx).run S.coordinator = .ok ((), v)) : SysStep c S { S with coordinator := v }
  | relay (ctx : GCtx) (x : RecordProof) (v) (hx : ctx.crypto = c) (hh : Honest c S)
      (h1 : ctx.height = S.height) (h2 : ctx.time = S.time)
      (h : (relay ctx x).run S.coordinator = .ok ((), v)) : SysStep c S { S with coordinator := v }
  | handoff (ctx : GCtx) (d : Nat) (b : Block) (v)
      (h : (handoff ctx d b).run S.coordinator = .ok ((), v)) : SysStep c S { S with coordinator := v }
  | register (ctx : GCtx) (who : AccountId) (d inst : Nat) (anchor : Option Epoch) (v)
      (h : (registerDataspace ctx who d inst anchor).run S.coordinator = .ok ((), v)) :
      SysStep c S { S with coordinator := v }
  | root (d : Nat) (v : World (PState A))
      (h : PStep c (fun r => r ∈ S.coordinator.fam.written) (S.root d) v) :
      SysStep c S { S with root := put S.root d v }

/-- A vote is real when its participant's own root wrote it. -/
def Voted (S : Sys A) (p : Prepared) : Prop := Record.prepared p ∈ (S.root p.participant).fam.written

structure Consistent (c : Crypto) (S : Sys A) : Prop where
  coord : Coord c (Voted S) S.coordinator.fam S.height S.time
  books : ∀ d, Books (S.root d).fam
  settled : ∀ d, ∀ s ∈ escrowsOf (S.root d).fam, ∀ o, s.settled = some o →
    Record.decision ⟨s.tx, o⟩ ∈ S.coordinator.fam.written

theorem Coord.mono {c : Crypto} {P Q : Prepared → Prop} {f : GState} {h t : Nat}
    (hC : Coord c P f h t) (hPQ : ∀ p, P p → Q p) : Coord c Q f h t :=
  { hC with
    votes := fun e he => ⟨(hC.votes e he).1, fun y hy =>
      ⟨((hC.votes e he).2 y hy).1, hPQ _ ((hC.votes e he).2 y hy).2⟩⟩
    unanimous := fun tx htx => by
      obtain ⟨b, h1, h2, h3⟩ := hC.unanimous tx htx
      exact ⟨b, h1, h2, fun d hd => (h3 d hd).imp fun _ he => hPQ _ he⟩ }

/-- Coordinator steps that keep entries and records keep the coordinator invariant. -/
theorem Coord.frame {c : Crypto} {P : Prepared → Prop} {f g : GState} {h t : Nat}
    (hC : Coord c P f h t) (he : g.entries = f.entries) (hw : g.written = f.written) :
    Coord c P g h t :=
  ⟨by rw [he]; exact hC.distinct, by rw [he, hw]; exact hC.shape, by rw [he, hw]; exact hC.tracked,
    by rw [hw]; exact hC.decided, by rw [he, hw]; exact hC.pending, by rw [hw]; exact hC.unique,
    by rw [he]; exact hC.votes, by rw [hw]; exact hC.unanimous⟩

end Iroha.Isi.Amx
