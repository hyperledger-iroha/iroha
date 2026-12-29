import Iroha.Isi.Game.SoundPlay

/-! Entry funding, awards, refunds and claims preserve the family invariant. -/

namespace Iroha.Isi.Game
variable {caller : AccountId} {entryPolicy : EntryPolicy}
variable {A : Type} {c : Crypto} {net : Nat} {k : Kernel A}

theorem Sound.key {w : World (State A)} (h : Sound c net w) {i : Nat} {s : Session}
    (hs : w.fam.sessions i = some s) :
    custodyKey s = ⟨c.custody net s.id s.asset, s.asset, .global⟩ := by
  rw [← (h.rooted i s hs).custody]; rfl

/-- A destination accepted by the custody guard is nobody's custody key. -/
theorem Sound.safe_destination {w : World (State A)} (h : Sound c net w) {i : Nat} {s : Session}
    (hs : w.fam.sessions i = some s) {p : Purpose} (hp : p ≠ .funding) {m : Move}
    (hm : custodySafe w.fam p m = true) : m.2.1 ≠ custodyKey s := by
  intro he
  simp only [custodySafe, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq, hp, false_or,
    Option.isNone_iff_eq_none] at hm
  have := hm.1.2
  rw [he] at this
  change w.fam.custodyOf s.custody = none at this
  rw [(h.rooted i s hs).index] at this
  cases this

/-- A funded wallet is nobody's custody key for the moved asset. -/
theorem Sound.safe_source {w : World (State A)} (h : Sound c net w) {i : Nat} {s : Session}
    (hs : w.fam.sessions i = some s) {m : Move} (hm : custodySafe w.fam .funding m = true) :
    m.1 ≠ custodyKey s := by
  intro he
  simp only [custodySafe, Bool.and_eq_true, Bool.or_eq_true, bne_self_eq_false,
    Bool.false_eq_true, false_or] at hm
  have hr := h.rooted i s hs
  have := hm.2
  rw [he] at this
  simp only [custodyKey, hr.index, Option.bind_some, hr.id, hs, Option.all_some, bne_iff_ne,
    ne_eq, not_true_eq_false] at this

/-- Entry funding adds exactly the stake to the session's custody and touches no other custody. -/
theorem Funded.sound {h time : Nat} {s : Session} {who : AccountId} {w m : World (State A)}
    (hk : k.Clean c net) (hS : Sound c net w) (hs : w.fam.sessions s.id = some s)
    (hne : who ≠ s.custody) (hf : Funded ⟨h, time, net, c, k, caller, entryPolicy⟩ s who w m) :
    m.fam.sessions = w.fam.sessions ∧ m.fam.custodyOf = w.fam.custodyOf ∧
    m.ledger.amount (custodyKey s) = s.liability + s.stake ∧
    ∀ j u, w.fam.sessions j = some u → j ≠ s.id →
      m.ledger.amount (custodyKey u) = w.ledger.amount (custodyKey u) := by
  rcases hf with ⟨h0, rfl⟩ | ⟨_, hm⟩
  · exact ⟨rfl, rfl, by rw [h0]; exact hS.backed _ _ hs, fun _ _ _ _ => rfl⟩
  obtain ⟨_, ⟨a, ha⟩, _, _⟩ := hm.frame
  obtain ⟨s', l₁, _, _, hc, hcase⟩ := hm.prepared hk
  obtain ⟨hsafe, hl⟩ : (∀ x ∈ fundingLeg s who, custodySafe w.fam .funding x = true) ∧
      replay ((fundingLeg s who).map moveEvent) l₁ = .ok m.ledger := by
    rcases hcase with ⟨_, h1, h2⟩ | ⟨hb, _⟩
    · exact ⟨h1, h2⟩
    · cases hb
  have safe := hsafe (walletKey who s, custodyKey s, s.stake) (by simp [fundingLeg])
  simp only [fundingLeg, List.map_cons, List.map_nil, replay, moveEvent, LedgerEvent.apply] at hl
  have nw : walletKey who s ≠ custodyKey s := fun e => hne (congrArg AssetKey.account e)
  cases hmv : l₁.move (walletKey who s) (custodyKey s) s.stake with
  | error e => rw [hmv] at hl; cases hl
  | ok l₂ =>
    rw [hmv] at hl
    simp only [Except.ok.injEq] at hl
    obtain ⟨_, _, _, _, _, _, _, _, ham⟩ := Ledger.move_ok hmv
    refine ⟨by rw [ha], by rw [ha], ?_, ?_⟩
    · rw [← hl, ham, if_neg nw, if_neg (Ne.symm nw), if_pos rfl, hS.key hs, hc, ← hS.key hs,
        hS.backed _ _ hs]
    · intro j u hu hj
      have n1 : custodyKey u ≠ custodyKey s := fun e => hj ((hS.custody_distinct hu hs e))
      have n2 : custodyKey u ≠ walletKey who s := fun e => hS.safe_source hu safe e.symm
      rw [← hl, ham, if_neg nw, if_neg n2, if_neg n1, hS.key hu, hc, ← hS.key hu]

theorem joinSession_sound {h time : Nat} {who : AccountId} {a : JoinArgs} {w w' : World (State A)}
    (hk : k.Clean c net) (hS : Sound c net w)
    (hr : (joinSession ⟨h, time, net, c, k, caller, entryPolicy⟩ who a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, m, hs, hg, hf, _, rfl⟩ := joinSession_ok.1 hr
  have hs' := rooted_lookup hS hs
  simp only [joinGuards, List.cons_append, passed_cons, beq_iff_eq, bne_iff_ne] at hg
  have hph := hg.2.2.2.2.1
  have hne := hg.2.2.2.2.2.1
  obtain ⟨h1, h2, h3, h4⟩ := hf.sound hk hS hs' hne
  have ac := (hS.accounted _ _ hs).active (by rw [hph]; rfl)
  refine hS.store (m := equipped _ s who a m) (t := sealed _ (joined _ s who a)) hs'
    h1 h2 rfl rfl rfl ⟨fun _ => ⟨ac.1, ?_⟩, fun hc => ?_⟩ h3 h4
  · simp [sealed, joined, ac.2, Nat.add_mul]
  · simp [sealed, joined, hph, Phase.closed] at hc

/-- Exact effect of an initial award on the family's accounting and on every custody balance. -/
theorem PaidOut.sound {h time : Nat} {s t : Session} {rs : List Nat} {rf : Bool}
    {w m : World (State A)} (hk : k.Clean c net) (hS : Sound c net w)
    (hs : w.fam.sessions s.id = some s) (hph : s.phase.closed = false)
    (hp : PaidOut ⟨h, time, net, c, k, caller, entryPolicy⟩ s rs rf w t m) :
    m.fam.sessions = w.fam.sessions ∧ m.fam.custodyOf = w.fam.custodyOf ∧
    t.id = s.id ∧ t.custody = s.custody ∧ t.asset = s.asset ∧ t.stake = s.stake ∧
    t.players = s.players ∧
    ((t.claims.map (·.remaining)).sum = t.liability ∧
      (t.claims.map (·.amount)).sum = s.players.length * s.stake ∧
      (∀ x ∈ t.claims, x.remaining ≤ x.amount) ∧ (t.claims.map (·.slot)).Nodup) ∧
    m.ledger.amount (custodyKey s) = t.liability ∧
    ∀ j u, w.fam.sessions j = some u → j ≠ s.id →
      m.ledger.amount (custodyKey u) = w.ledger.amount (custodyKey u) := by
  have ac := (hS.accounted _ _ hs).active hph
  by_cases hz : s.liability = 0
  · rcases hp with ⟨_, rfl, rfl⟩ | ⟨hne, _⟩
    · refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, ⟨?_, ?_, ?_, ?_⟩, hS.backed _ _ hs,
        fun _ _ _ _ => rfl⟩
      · simp [ac.1, hz]
      · have := ac.2; simp [ac.1]; omega
      · simp [ac.1]
      · simp [ac.1]
    · exact absurd hz hne
  have acc := hp.accounting hz
  rcases hp with ⟨h0, _⟩ | ⟨_, _, am, paid, ha, _, hm, rfl⟩
  · exact absurd h0 hz
  obtain ⟨_, ⟨x, hx⟩, _, _⟩ := hm.frame
  obtain ⟨_, l₁, _, _, hc, hcase⟩ := hm.prepared hk
  have custS : l₁.amount (custodyKey s) = s.liability := by
    rw [hS.key hs, hc, ← hS.key hs]; exact hS.backed _ _ hs
  refine ⟨by rw [hx], by rw [hx], rfl, rfl, rfl, rfl, rfl,
    ⟨acc.2.1, by rw [acc.1, ac.2], acc.2.2.1, acc.2.2.2.1⟩, ?_, ?_⟩
  · rcases hcase with ⟨hb, hsafe, hl⟩ | ⟨hb, hl⟩
    · have := replay_debits (k := custodyKey s) hl (by
        intro y hy
        refine ⟨?_, hS.safe_destination hs (by simp) (hsafe y hy)⟩
        simp only [awardLegs, List.mem_map] at hy
        obtain ⟨z, _, rfl⟩ := hy
        rfl)
      have e1 : ((awardLegs s (awards rs am)).map (·.2.2)).sum = s.liability := by
        have hps := payoutAmounts_sum ha
        simp only [awardLegs, List.map_map, Function.comp_def]
        rw [← hps.1, ← awards_sum (rs := rs) hps.2]
      simp only [awarded, hb, if_true]
      omega
    · simp only [awarded, hb, Bool.false_eq_true, if_false]
      rw [hl, custS]
  · intro j u hu hj
    rcases hcase with ⟨hb, hsafe, hl⟩ | ⟨hb, hl⟩
    · rw [replay_moves_frame hl ?_, hS.key hu, hc, ← hS.key hu]
      intro y hy
      refine ⟨?_, hS.safe_destination hu (by simp) (hsafe y hy)⟩
      simp only [awardLegs, List.mem_map] at hy
      obtain ⟨z, _, rfl⟩ := hy
      exact fun e => hj (hS.custody_distinct hu hs e.symm)
    · rw [hl, hS.key hu, hc, ← hS.key hu]

end Iroha.Isi.Game
