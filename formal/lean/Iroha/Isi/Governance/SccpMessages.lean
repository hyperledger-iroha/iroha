import Iroha.Isi.Governance.SccpReach

/-! Reachability of the message registers. -/

namespace Iroha.Isi.Governance.Sccp
variable {P : Type}

inductive Moves (e : Env P) : World (State P) → World (State P) → Prop
  | record {a n r q x} : (Record.exec e a n r q x).run w = .ok ((), w') → Moves e w w'
  | inbound {v a n r b p} : (SubmitInbound.exec e v a n r b p).run w = .ok ((), w') → Moves e w w'
  | settle {v a t} : (Settle.exec e v a t).run w = .ok ((), w') → Moves e w w'
  | void {c n r p} : (Void.exec e c n r p).run w = .ok ((), w') → Moves e w w'
  | forged {m n r p} : (ProveForgedMint.exec m n r p).run w = .ok ((), w') → Moves e w w'
  /-- Blocks, governance and keeper work that leave the message registers alone. -/
  | other : w'.fam.inbound = w.fam.inbound → w'.fam.outbound = w.fam.outbound → Moves e w w'

theorem kept_congr {s s' : State P} (hi : s'.inbound = s.inbound) (ho : s'.outbound = s.outbound) : Kept s s' :=
  ⟨fun i m h _ => by rw [hi]; exact h, fun i m h => ⟨m, by rw [hi]; exact h⟩,
    fun j o h => ⟨o, by rw [ho]; exact h, Nat.le_refl _, rfl, rfl⟩⟩

theorem kept_record {e : Env P} {a n r q x} {w w' : World (State P)}
    (h : (Record.exec e a n r q x).run w = .ok ((), w')) : Kept w.fam w'.fam := by
  obtain ⟨_, ⟨hc, t, p, l, _, _, rfl⟩, _⟩ := (Record.ok_iff ..).1 h
  have hok := hc (outboundOk e w.fam n r q a x, .policy) (by simp [Record.checks])
  simp only [outboundOk, Bool.and_eq_true, Option.isNone_iff_eq_none] at hok
  have hfree : w.fam.outbound (outId e w.fam n r q a x) = none := hok.2
  refine ⟨fun i m hm _ => ?_, fun i m hm => ⟨m, ?_⟩, fun j o hj => ⟨o, ?_, Nat.le_refl _, rfl, rfl⟩⟩
  · simp only [writeOutbound, credit, setRev_inbound]; exact hm
  · simp only [writeOutbound, credit, setRev_inbound]; exact hm
  · simp only [writeOutbound, setRev_outbound, credit_outId']
    have hne : j ≠ outId e { w.fam with pol := p } n r q a x := fun he => by
      have : outId e { w.fam with pol := p } n r q a x = outId e w.fam n r q a x := rfl
      rw [he, this, hfree] at hj; cases hj
    rw [put_ne _ _ hne]
    simp only [credit, setRev_outbound]
    exact hj

theorem charge_outbound (v : Wire) (a : AccountId) (i : Nat) (s : State P) :
    (Settle.charge v a i s).outbound = s.outbound := by
  unfold Settle.charge
  split
  · dsimp only; split <;> rfl
  · rfl

/-- The self-claim fee charge touches only a pending record. -/
theorem kept_charge (v : Wire) (a : AccountId) (i : Nat) (s : State P) : Kept s (Settle.charge v a i s) := by
  refine ⟨fun j m hm hp => ?_, fun j m hm => ?_, fun j o ho => ⟨o, by rw [charge_outbound]; exact ho, Nat.le_refl _, rfl, rfl⟩⟩
  · unfold Settle.charge
    cases hx : s.inbound i with
    | none => exact hm
    | some x =>
      dsimp only
      split
      · rename_i hc
        have hne : j ≠ i := fun he => by
          subst he; rw [hm] at hx; cases hx; simp [hp] at hc
        simp only [put_ne _ _ hne]; exact hm
      · exact hm
  · unfold Settle.charge
    cases hx : s.inbound i with
    | none => exact ⟨m, hm⟩
    | some x =>
      dsimp only
      split
      · by_cases he : j = i
        · subst he; exact ⟨_, put_same ..⟩
        · exact ⟨m, by simp only [put_ne _ _ he]; exact hm⟩
      · exact ⟨m, hm⟩

theorem moves_kept {e : Env P} {w w' : World (State P)} (h : Moves e w w') : Kept w.fam w'.fam := by
  cases h with
  | other hi ho => exact kept_congr hi ho
  | record h => exact kept_record h
  | forged h =>
    obtain ⟨_, rfl⟩ := (ProveForgedMint.ok_iff ..).1 h
    exact kept_congr rfl rfl
  | void h =>
    obtain ⟨hi, ho⟩ := Void.forward h
    exact ⟨fun i m hm _ => by rw [hi]; exact hm, fun i m hm => ⟨m, by rw [hi]; exact hm⟩, ho⟩
  | settle h =>
    rename_i v a t
    obtain ⟨_, hd, _⟩ := (Settle.ok_iff ..).1 h
    cases t with
    | inbound i => exact (kept_charge v a i w.fam).trans (kept_settled (w := { w with fam := Settle.charge v a i w.fam }) hd)
    | refund n r k =>
      obtain ⟨i, b, _, hr, _⟩ := hd
      exact kept_refunded hr
  | inbound h =>
    rename_i v a n r bytes proof
    obtain ⟨_, ⟨hc, p, b, hp, hs⟩, _⟩ := (SubmitInbound.ok_iff ..).1 h
    have hn := hc ((v.decode n r bytes).all (fun p => (w.fam.inbound p.id).isNone), .alreadyExists)
      (by simp [SubmitInbound.checks])
    have hn : w.fam.inbound p.id = none := by simpa [hp] using hn
    refine Kept.trans ?_ (kept_settled hs)
    refine ⟨fun i m hm _ => ?_, fun i m hm => ⟨m, ?_⟩, fun j o ho => ⟨o, ho, Nat.le_refl _, rfl, rfl⟩⟩
    all_goals
      have hne : i ≠ p.id := fun he => by rw [he, hn] at hm; cases hm
      simp only [SubmitInbound.proven, learn, put_ne _ _ hne]; exact hm

inductive Reach (e : Env P) (start : World (State P)) : World (State P) → Prop
  | start : Reach e start start
  | step : Reach e start w → Moves e w w' → Reach e start w'

/-- Applied at most once: a released, bounced or stranded inbound message keeps its final record for
ever, a known message identifier stays known (so it is never proven again), and an outbound message
is never refunded twice or returned to `Recorded`. -/
theorem reach_kept {e : Env P} {start w : World (State P)} (h : Reach e start w) : Kept start.fam w.fam := by
  induction h with
  | start => exact Kept.refl _
  | step _ hm ih => exact ih.trans (moves_kept hm)

end Iroha.Isi.Governance.Sccp
