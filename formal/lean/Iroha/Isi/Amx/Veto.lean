import Iroha.Isi.Amx.Backing

/-! Settlement keeps custody solvent; and the counterexample that a certified `Commit` can be refused
by the destination's transfer policy for as long as that policy stands. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-- A settlement removes exactly the closed escrow from custody. -/
theorem settle_solvent {ctx : PCtx A} {a : SettleArgs} {w v : World (PState A)} {base : AssetKey → Nat}
    (hk : ctx.kernel.Clean ctx.custody) (hS : Solvent ctx.custody base w)
    (h : (settle ctx a).run w = .ok ((), v)) : Solvent ctx.custody base v := by
  have hm := settle_moves (W := fun _ => True) hS.books (fun _ _ _ _ _ => trivial) h
  obtain ⟨p, d, m, hs, hr, rfl⟩ := settle_ok.1 h
  have hpart := (original_some hs.participant).1
  have hold : escrowsOf w.fam = p.escrows := by simp [escrowsOf, hpart]
  have hnew : escrowsOf (settledState m.fam p d a.proof.block.height) =
      if (p.entry d.tx).isSome ∧ closes p d.tx = true then
        p.escrows.map fun s => if s.tx = d.tx then { s with settled := some d.outcome } else s
      else p.escrows := by
    simp only [escrowsOf, settledState, settledNext, Option.elim_some, Participant.observe, settledRaw]
    cases he : p.entry d.tx with
    | none => simp
    | some e => simp
  have hcl : closes p d.tx = true → (p.entry d.tx).isSome := by
    intro hc
    unfold closes at hc
    cases he : p.entry d.tx with
    | none => simp [he] at hc
    | some e => rfl
  refine ⟨hm.books, fun s hs' => ?_, fun q hq => ?_, fun k hkc => ?_⟩
  · rw [hnew] at hs'
    have old : ∀ s ∈ p.escrows, s.custody = ctx.custody ∧ s.leg.source.account ≠ ctx.custody ∧
        s.leg.destination ≠ ctx.custody := fun s h => hS.legs s (by rw [hold]; exact h)
    split at hs'
    · obtain ⟨x, hx, rfl⟩ := List.mem_map.1 hs'
      have := old x hx
      split <;> exact this
    · exact old s hs'
  · simp only [settledState, Option.some.injEq] at hq
    subst hq
    have : (settledNext p d a.proof.block.height).custody = p.custody := by
      simp only [settledNext, Participant.observe, settledRaw]
      cases p.entry d.tx <;> rfl
    rw [this]; exact hS.owner p hpart
  · rw [hnew]
    rcases hr with ⟨hc, rfl⟩ | ⟨hc, s, hs', hmatch, ht⟩
    · rw [if_neg (by simp [hc]), ← hold]
      exact hS.backed k hkc
    · rw [if_pos ⟨hcl hc, hc⟩]
      have hmem : s ∈ p.escrows ∧ s.tx = d.tx :=
        ⟨List.mem_of_find?_eq_some hs', by simpa using List.find?_some hs'⟩
      obtain ⟨l1, l2, l3⟩ := hS.legs s (by rw [hold]; exact hmem.1)
      have hunset : s.settled = none := by
        simp only [escrowMatches, Bool.and_eq_true, Option.isNone_iff_eq_none] at hmatch
        exact hmatch.1.1.1.1
      have hdst : (releaseMove s d.outcome).2.1.account ≠ ctx.custody := by
        simp only [releaseMove]
        split <;> assumption
      have hsrc : (releaseMove s d.outcome).1.account = ctx.custody := l1
      have hne : (releaseMove s d.outcome).1 ≠ (releaseMove s d.outcome).2.1 :=
        fun e => hdst (by rw [← e]; exact hsrc)
      obtain ⟨hle, ha⟩ := transferred_amount hk ht hne hkc
      have hkd : k ≠ (releaseMove s d.outcome).2.1 := fun e => hdst (by rw [← e]; exact hkc)
      have hcl' := openTotal_close (k := k) (o := d.outcome)
        (by rw [← hold]; exact hS.books.distinct) hmem.1 hunset
      rw [hmem.2] at hcl'
      have hb := hS.backed k hkc
      rw [hold] at hb
      show m.ledger.amount k = _
      rw [ha, if_neg hkd]
      rw [if_pos hsrc] at hle
      by_cases hkk : k = (releaseMove s d.outcome).1
      · rw [if_pos hkk]
        have e1 : custodyOf s.custody s.leg = k := hkk.symm
        rw [if_pos e1] at hcl'
        rw [← hkk] at hle
        show w.ledger.amount k - s.leg.amount = _
        have : s.leg.amount ≤ w.ledger.amount k := by simpa [releaseMove] using hle
        omega
      · rw [if_neg hkk]
        have e1 : ¬ custodyOf s.custody s.leg = k := fun e => hkk e.symm
        rw [if_neg e1] at hcl'
        omega

/-- Custody always covers the open escrows. -/
theorem Solvent.covers {custody : AccountId} {base : AssetKey → Nat} {w : World (PState A)}
    (h : Solvent custody base w) {k : AssetKey} (hk : k.account = custody) :
    openTotal k (escrowsOf w.fam) ≤ w.ledger.amount k := by
  rw [h.backed k hk]; omega

namespace Veto

def crypto : Crypto := ⟨fun _ => 7, fun _ _ _ _ => true, fun _ _ => true, fun _ => true, fun _ _ => true⟩

/-- Funding is admitted; the delivery to the destination is not (a holding limit, a freeze, a usage
or identity policy that the destination's own root enforces). -/
def kernel : PKernel Unit :=
  ⟨fun _ _ _ => true, fun a _ _ => ([], a), fun funding _ _ _ => funding, fun _ _ _ => (),
    fun _ _ _ => true⟩

def custody : AccountId := ⟨99⟩
def leg : TransferLeg := ⟨⟨⟨1⟩, ⟨5⟩, .dataspace ⟨3⟩⟩, ⟨2⟩, 10⟩

def ctx : PCtx Unit :=
  ⟨crypto, kernel, some (0, 3), false, true, custody, true, fun _ => some leg, fun _ => 11,
    fun _ _ => ⟨"CanPrepareAmx", []⟩, fun _ _ => none, fun _ _ _ => 0, fun _ => true⟩

def epoch : Epoch := ⟨0, 1, 1000, 0⟩
def participant : Participant :=
  ⟨3, 0, ⟨0, true, epoch, none⟩, 5, [⟨7, 5, 50, 100, 1000, some 11, none⟩], [], [], custody,
    [⟨7, 11, leg, custody, none⟩]⟩

def world : World (PState Unit) :=
  ⟨⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩,
    ⟨fun _ => [], fun _ => [], fun _ => none⟩,
    ⟨some participant, false, fun _ => none, none, fun _ => true, fun _ _ => true, [], ()⟩⟩

/-- The coordinator's certified `Commit` of the open `Yes` obligation. -/
def args : SettleArgs := ⟨3, ⟨.decision ⟨7, .commit⟩, ⟨0, 0, 6, 60, none⟩⟩⟩

/-- Counterexample. Every protocol check of the settlement passes for a certified `Commit` of an open
escrow, and the instruction is still refused: the leg stays escrowed while the other participants of
the transaction settle. -/
theorem commit_vetoed_counterexample :
    Settles ctx args world participant ⟨7, .commit⟩ ∧ closes participant 7 = true ∧
      ∀ v, (settle ctx args).run world ≠ .ok ((), v) := by
  have hs : Settles ctx args world participant ⟨7, .commit⟩ :=
    ⟨by decide, by decide, rfl, by unfold Passed; decide, rfl⟩
  refine ⟨hs, by decide, fun v h => ?_⟩
  obtain ⟨p, d, m, hs', hr, _⟩ := settle_ok.1 h
  have hp : p = participant := by
    have := (original_some hs'.participant).1
    exact (Option.some.inj this).symm
  have hd : d = ⟨7, .commit⟩ := (Option.some.inj hs'.decision).symm
  subst hp hd
  rcases hr with ⟨hc, _⟩ | ⟨_, s, _, _, _, _, _, _, ha, _⟩
  · exact absurd hc (by decide)
  · cases ha

end Veto
end Iroha.Isi.Amx
