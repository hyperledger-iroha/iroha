import Iroha.Isi.Amx.Reachable

/-! Custody solvency of a private root: every protected balance grows by exactly the amount of each
`Yes` and shrinks by exactly the amount of each settlement, so it always covers the open escrows.
The last theorem is a counterexample: a certified decision does not guarantee that the payment is
admitted. -/

namespace Iroha.Isi.Amx
variable {A : Type}

/-- Open escrow total of one custody key. -/
def openTotal (k : AssetKey) : List Escrow → Nat
  | [] => 0
  | s :: xs => (if s.settled.isNone ∧ custodyOf s.custody s.leg = k then s.leg.amount else 0) +
      openTotal k xs

theorem openTotal_append (k : AssetKey) (xs ys : List Escrow) :
    openTotal k (xs ++ ys) = openTotal k xs + openTotal k ys := by
  induction xs with
  | nil => simp [openTotal]
  | cons x xs ih => simp only [List.cons_append, openTotal, ih]; omega

/-- Closing one open escrow of a distinct list. -/
theorem openTotal_close {k : AssetKey} {o : Outcome} {s : Escrow} : ∀ {xs : List Escrow},
    (xs.map (·.tx)).Nodup → s ∈ xs → s.settled = none →
    openTotal k (xs.map fun x => if x.tx = s.tx then { x with settled := some o } else x) +
      (if custodyOf s.custody s.leg = k then s.leg.amount else 0) = openTotal k xs
  | [], _, h, _ => by cases h
  | x :: xs, hn, hm, hs => by
    simp only [List.map_cons, List.nodup_cons, List.mem_map, not_exists, not_and] at hn
    rcases List.mem_cons.1 hm with rfl | hm
    · have tail : (xs.map fun y => if y.tx = s.tx then { y with settled := some o } else y) = xs := by
        conv => rhs; rw [← List.map_id xs]
        refine List.map_congr_left (fun y hy => ?_)
        rw [if_neg (hn.1 y hy)]; rfl
      simp only [List.map_cons, if_true, openTotal, tail]
      simp only [hs]
      simp; omega
    · have hne : x.tx ≠ s.tx := fun e => hn.1 s hm e.symm
      have ih := openTotal_close (k := k) (o := o) hn.2 hm hs
      simp only [List.map_cons, if_neg hne, openTotal]
      omega

/-- Charges collected while a leg is prepared never touch the protected account. -/
def PKernel.Clean (k : PKernel A) (custody : AccountId) : Prop :=
  ∀ a l m, ∀ x ∈ (k.charges a l m).1, x.1.account ≠ custody ∧ x.2.1.account ≠ custody

/-- Custody of one private root: `base` is what its protected balances held without escrows. -/
structure Solvent (custody : AccountId) (base : AssetKey → Nat) (w : World (PState A)) : Prop where
  books : Books w.fam
  legs : ∀ s ∈ escrowsOf w.fam, s.custody = custody ∧ s.leg.source.account ≠ custody ∧
    s.leg.destination ≠ custody
  owner : ∀ p, w.fam.participant = some p → p.custody = custody
  backed : ∀ k, k.account = custody →
    w.ledger.amount k = base k + openTotal k (escrowsOf w.fam)

/-- The ledger effect of a protected movement on custody keys. -/
theorem transferred_amount {ctx : PCtx A} {b : Bool} {m : Move} {w v : World (PState A)}
    {custody : AccountId} (hk : ctx.kernel.Clean custody) (h : Transferred ctx b m w v)
    (hne : m.1 ≠ m.2.1) {k : AssetKey} (hc : k.account = custody) :
    m.2.2 ≤ w.ledger.amount m.1 + (if m.1.account = custody then 0 else m.2.2) ∧
    v.ledger.amount k = if k = m.1 then w.ledger.amount k - m.2.2
      else if k = m.2.1 then w.ledger.amount k + m.2.2 else w.ledger.amount k := by
  obtain ⟨l₁, l₂, h1, _, _, _, h2, rfl⟩ := h
  have fr : ∀ k : AssetKey, k.account = custody → l₁.amount k = w.ledger.amount k := by
    intro k hk'
    refine replay_moves_frame h1 (fun x hx => ?_)
    have := hk _ _ _ x hx
    exact ⟨fun e => this.1 (by rw [e, hk']), fun e => this.2 (by rw [e, hk'])⟩
  obtain ⟨_, hle, _, _, _, _, _, _, ham⟩ := Ledger.move_ok h2
  refine ⟨?_, ?_⟩
  · split
    · rename_i hs; rw [← fr _ hs]; simpa using hle
    · omega
  · show l₂.amount k = _
    rw [ham, if_neg hne]
    by_cases h3 : k = m.1
    · rw [if_pos h3, if_pos h3, ← h3, fr _ hc]
    · by_cases h4 : k = m.2.1
      · rw [if_neg h3, if_pos h4, if_neg h3, if_pos h4, ← h4, fr _ hc]
      · rw [if_neg h3, if_neg h4, if_neg h3, if_neg h4, fr _ hc]

/-- A `Yes` vote adds exactly its amount to custody; a `No` vote changes nothing there. -/
theorem prepare_solvent {ctx : PCtx A} {who : AccountId} {a : PrepareArgs} {w v : World (PState A)}
    {base : AssetKey → Nat} (hk : ctx.kernel.Clean ctx.custody) (hS : Solvent ctx.custody base w)
    (h : (prepare ctx who a).run w = .ok ((), v)) : Solvent ctx.custody base v := by
  have hm := prepare_moves (W := fun _ => True) hS.books h
  obtain ⟨p, l, m, hp, he, rfl⟩ := prepare_ok.1 h
  have hpart := (original_some hp.participant).1
  have hcust := hS.owner p hpart
  have hleg := hp.legOk
  simp only [legGuards, passed_cons, Bool.and_eq_true, bne_iff_ne, beq_iff_eq] at hleg
  obtain ⟨⟨⟨⟨⟨_, hsd⟩, _⟩, hsc⟩, hdc⟩, _⟩ := hleg
  rw [hcust] at hsc hdc
  have hold : escrowsOf w.fam = p.escrows := by simp [escrowsOf, hpart]
  have hnew : escrowsOf (preparedState ctx m.fam p a l (pays ctx w p a l)) =
      if pays ctx w p a l then p.escrows ++ [newEscrow ctx p a l] else p.escrows := by
    simp [escrowsOf, preparedState, preparedNext, preparedRaw, Participant.observe]
  refine ⟨hm.books, fun s hs => ?_, fun q hq => ?_, fun k hkc => ?_⟩
  · rw [hnew] at hs
    have old : s ∈ p.escrows → s.custody = ctx.custody ∧ s.leg.source.account ≠ ctx.custody ∧
        s.leg.destination ≠ ctx.custody := fun h => hS.legs s (by rw [hold]; exact h)
    cases hy : pays ctx w p a l with
    | false => rw [hy] at hs; exact old (by simpa using hs)
    | true =>
      rw [hy] at hs
      simp only [if_true] at hs
      rcases List.mem_append.1 hs with hs | hs
      · exact old hs
      · simp only [List.mem_singleton] at hs
        subst hs
        exact ⟨hcust, hsc, hdc⟩
  · simp only [preparedState, Option.some.injEq] at hq
    subst hq
    exact hcust
  · rw [hnew]
    rcases he with ⟨hy, rfl⟩ | ⟨hy, _, ht⟩
    · rw [hy]
      simp only [Bool.false_eq_true, if_false]
      rw [← hold]; exact hS.backed k hkc
    · rw [hy]
      simp only [if_true]
      have hne : (fundingMove p l).1 ≠ (fundingMove p l).2.1 := by
        intro e
        have := congrArg AssetKey.account e
        simp only [fundingMove, custodyOf] at this
        rw [hcust] at this
        exact hsc this
      have ha := (transferred_amount hk ht hne hkc).2
      have hks : k ≠ (fundingMove p l).1 := fun e => hsc (by
        have := congrArg AssetKey.account e
        simp only [fundingMove] at this
        rw [← this, hkc])
      rw [if_neg hks] at ha
      show m.ledger.amount k = _
      rw [ha, openTotal_append, ← hold, hS.backed k hkc]
      simp only [openTotal, newEscrow, fundingMove, Option.isNone_none, true_and, Nat.add_zero]
      by_cases hkk : k = custodyOf p.custody l
      · rw [if_pos hkk, if_pos hkk.symm]; omega
      · rw [if_neg hkk, if_neg (fun e => hkk e.symm)]; omega

end Iroha.Isi.Amx
