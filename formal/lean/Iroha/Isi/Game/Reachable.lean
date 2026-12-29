import Iroha.Isi.Game.SoundMoney

/-! The invariant over every reachable state of the game-session instructions (the item
wager included), at arbitrary block heights. -/

namespace Iroha.Isi.Game
variable {caller : AccountId} {entryPolicy : EntryPolicy}
variable {A : Type} {c : Crypto} {net : Nat} {k : Kernel A}

theorem settle_sound {route : SessionRoute} {h time id : Nat} {p : Proof} {o : Outcome}
    {w w' : World (State A)}
    (hk : k.Clean c net) (hS : Sound c net w)
    (hr : (settle ⟨h, time, net, c, k, caller, entryPolicy⟩ route id p o).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, t, m, hs, hg, hp, _, rfl⟩ := settle_ok.1 hr
  have hs' := rooted_lookup hS hs
  have hph : s.phase.closed = false := by
    simp only [settleGuards, List.cons_append, List.nil_append, passed_cons, Bool.or_eq_true,
      beq_iff_eq] at hg
    rcases hg.2.2.1 with (x | x) | x <;> rw [x] <;> rfl
  have tb := withReceipt_tables ⟨h, time, net, c, k, caller, entryPolicy⟩ w.fam p
  have hS' : Sound c net { w with fam := withReceipt ⟨h, time, net, c, k, caller, entryPolicy⟩ w.fam p } :=
    hS.same_tables tb.1 tb.2.1 rfl
  obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩ :=
    hp.sound hk hS' (by show (withReceipt _ w.fam p).sessions s.id = _; rw [tb.1]; exact hs') hph
  refine hS.store (m := { m with fam := withReleases m.fam s o.winners })
    (t := sealed _ (settledSession _ t p o)) hs' (by
      show m.fam.sessions = _; rw [h1]; exact tb.1) (by
      show m.fam.custodyOf = _; rw [h2]; exact tb.2.1) h3 h4 h5
    ⟨fun x => absurd x (by simp [sealed, settledSession, Phase.closed]), fun _ => ⟨h8.1, ?_, h8.2.2⟩⟩ h9 ?_
  · show _ = t.players.length * t.stake
    rw [h7, h6]; exact h8.2.1
  · intro j u hu hj
    exact h10 j u (by show (withReceipt _ w.fam p).sessions j = _; rw [tb.1]; exact hu) hj

theorem expire_sound {h time id : Nat} {w w' : World (State A)}
    (hk : k.Clean c net) (hS : Sound c net w)
    (hr : (expire ⟨h, time, net, c, k, caller, entryPolicy⟩ id).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, t, m, hs, hg, hp, _, _, rfl⟩ := expire_ok.1 hr
  have hs' := rooted_lookup hS hs
  have hph : s.phase.closed = false := by
    simp only [expireGuards, List.cons_append, List.nil_append, passed_cons, Bool.and_eq_true,
      beq_iff_eq] at hg
    rw [hg.1.1.1]; rfl
  have key : m.fam.sessions = w.fam.sessions ∧ m.fam.custodyOf = w.fam.custodyOf ∧
      t.id = s.id ∧ t.custody = s.custody ∧ t.asset = s.asset ∧ t.stake = s.stake ∧
      t.players = s.players ∧
      ((t.claims.map (·.remaining)).sum = t.liability ∧
        (t.claims.map (·.amount)).sum = s.players.length * s.stake ∧
        (∀ x ∈ t.claims, x.remaining ≤ x.amount) ∧ (t.claims.map (·.slot)).Nodup) ∧
      m.ledger.amount (custodyKey s) = t.liability ∧
      ∀ j u, w.fam.sessions j = some u → j ≠ s.id →
        m.ledger.amount (custodyKey u) = w.ledger.amount (custodyKey u) := by
    rcases hp with ⟨h0, rfl, rfl⟩ | ⟨_, hp⟩
    · have ac := (hS.accounted _ _ hs).active hph
      refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, ⟨?_, ?_, ?_, ?_⟩, hS.backed _ _ hs,
        fun _ _ _ _ => rfl⟩ <;> simp [ac.1, ac.2, h0]
    · exact hp.sound hk hS hs' hph
  obtain ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩ := key
  refine hS.store (m := { m with fam := withReleases m.fam s [] })
    (t := sealed _ (cancelledSession _ t)) hs' h1 h2 h3 h4 h5
    ⟨fun x => absurd x (by simp [sealed, cancelledSession, Phase.closed]), fun _ => ⟨h8.1, ?_, h8.2.2⟩⟩ h9 h10
  show _ = t.players.length * t.stake
  rw [h7, h6]; exact h8.2.1

theorem claim_sound {h time : Nat} {who : AccountId} {a : ClaimArgs} {w w' : World (State A)}
    (hk : k.Clean c net) (hS : Sound c net w)
    (hr : (claim ⟨h, time, net, c, k, caller, entryPolicy⟩ who a).run w = .ok ((), w')) : Sound c net w' := by
  obtain ⟨s, p, cl, hs, _, hcl, hph, _, hcust, _, hq, hle⟩ := claim_authority hr
  obtain ⟨s', m, hs', _, hm, _, rfl⟩ := claim_ok.1 hr
  rw [hs] at hs'; cases hs'
  have hs' := rooted_lookup hS hs
  have ac := (hS.accounted _ _ hs).closed hph
  obtain ⟨_, ⟨x, hx⟩, _, _⟩ := hm.frame
  obtain ⟨_, l₁, _, _, hc, hcase⟩ := hm.prepared hk
  obtain ⟨hsafe, hl⟩ : (∀ y ∈ claimLeg s a, custodySafe w.fam (.claim a.slot) y = true) ∧
      replay ((claimLeg s a).map moveEvent) l₁ = .ok m.ledger := by
    rcases hcase with ⟨_, h1, h2⟩ | ⟨hb, _⟩
    · exact ⟨h1, h2⟩
    · cases hb
  have custS : l₁.amount (custodyKey s) = s.liability := by
    rw [hS.key hs, hc, ← hS.key hs]; exact hS.backed _ _ hs
  have deb := replay_debits (k := custodyKey s) hl (by
    intro y hy
    refine ⟨?_, hS.safe_destination hs (by simp) (hsafe y hy)⟩
    simp only [claimLeg, List.mem_singleton] at hy
    subst hy; rfl)
  simp only [claimLeg, List.map_cons, List.map_nil, List.sum_cons, List.sum_nil] at deb
  refine hS.store (m := m) (t := sealed _ (claimed s a)) hs' (by rw [hx]) (by rw [hx]) rfl rfl rfl
    ⟨fun y => absurd (y.symm.trans hph) (by simp), fun _ => ⟨?_, ?_, ?_, ?_⟩⟩ ?_ ?_
  · have := takeFrom_remaining hcl hq
    show ((takeFrom a.slot a.amount s.claims).map (·.remaining)).sum = s.liability - a.amount
    omega
  · show ((takeFrom a.slot a.amount s.claims).map (·.amount)).sum = _
    rw [(takeFrom_amounts ..).1]; exact ac.2.1
  · exact takeFrom_bounded ac.2.2.1
  · show ((takeFrom a.slot a.amount s.claims).map (·.slot)).Nodup
    rw [(takeFrom_amounts ..).2]; exact ac.2.2.2
  · show m.ledger.amount (custodyKey s) = s.liability - a.amount
    omega
  · intro j u hu hj
    rw [replay_moves_frame hl ?_, hS.key hu, hc, ← hS.key hu]
    intro y hy
    refine ⟨?_, hS.safe_destination hu (by simp) (hsafe y hy)⟩
    simp only [claimLeg, List.mem_singleton] at hy
    subst hy
    exact fun e => hj (hS.custody_distinct hu hs' e.symm)

/-- One successful instruction of the family, at any height, block time and committed entry
policy. -/
inductive Step (c : Crypto) (net : Nat) (k : Kernel A) : World (State A) → World (State A) → Prop
  | openS {w v time} (h who policy a) : (openSession ⟨h, time, net, c, k, who, policy⟩ who a).run w = .ok ((), v) → Step c net k w v
  | join {w v time} (h who policy a) : (joinSession ⟨h, time, net, c, k, who, policy⟩ who a).run w = .ok ((), v) → Step c net k w v
  | item {w v time} (h who policy a) : (stakeItem ⟨h, time, net, c, k, who, policy⟩ who a).run w = .ok ((), v) → Step c net k w v
  | start {w v time} (h who policy id) : (start ⟨h, time, net, c, k, who, policy⟩ id).run w = .ok ((), v) → Step c net k w v
  | checkpoint {w v time} (h who policy a) :
      (commitCheckpoint ⟨h, time, net, c, k, who, policy⟩ a).run w = .ok ((), v) → Step c net k w v
  | challenge {w v time} (h who policy id e s g) :
      (challenge ⟨h, time, net, c, k, who, policy⟩ id e s g).run w = .ok ((), v) → Step c net k w v
  | commit {w v time} (h who policy a) : (commitInputs ⟨h, time, net, c, k, who, policy⟩ a).run w = .ok ((), v) → Step c net k w v
  | reveal {w v time} (h who policy a) : (reveal ⟨h, time, net, c, k, who, policy⟩ a).run w = .ok ((), v) → Step c net k w v
  | deadline {w v time} (h who policy id) :
      (advanceDeadline ⟨h, time, net, c, k, who, policy⟩ id).run w = .ok ((), v) → Step c net k w v
  | settle {w v time} (h who policy route id p o) :
      (settle ⟨h, time, net, c, k, who, policy⟩ route id p o).run w = .ok ((), v) → Step c net k w v
  | expire {w v time} (h who policy id) : (expire ⟨h, time, net, c, k, who, policy⟩ id).run w = .ok ((), v) → Step c net k w v
  | claim {w v time} (h who policy a) : (claim ⟨h, time, net, c, k, who, policy⟩ who a).run w = .ok ((), v) → Step c net k w v
  | profile {w v time} (h who policy id) :
      (registerProfile ⟨h, time, net, c, k, who, policy⟩ id).run w = .ok ((), v) → Step c net k w v
  | verify {w v time} (h who policy p) : (verifyProof ⟨h, time, net, c, k, who, policy⟩ p).run w = .ok ((), v) → Step c net k w v

inductive Reachable (c : Crypto) (net : Nat) (k : Kernel A) (w : World (State A)) :
    World (State A) → Prop
  | refl : Reachable c net k w w
  | next {v u} : Reachable c net k w v → Step c net k v u → Reachable c net k w u

theorem step_sound (hk : k.Clean c net) {w v : World (State A)} (hS : Sound c net w)
    (h : Step c net k w v) : Sound c net v := by
  cases h with
  | openS h who _ a hr => exact openSession_sound rfl rfl hS hr
  | join h who _ a hr => exact joinSession_sound hk hS hr
  | item h who _ a hr => exact stakeItem_sound hS hr
  | start h who _ id hr => exact start_sound hS hr
  | checkpoint h who _ a hr => exact commitCheckpoint_sound hS hr
  | challenge h who _ id e s g hr => exact challenge_sound hS hr
  | commit h who _ a hr => exact commitInputs_sound hS hr
  | reveal h who _ a hr => exact reveal_sound hS hr
  | deadline h who _ id hr => exact advanceDeadline_sound hS hr
  | settle h who _ _ id p o hr => exact settle_sound hk hS hr
  | expire h who _ id hr => exact expire_sound hk hS hr
  | claim h who _ a hr => exact claim_sound hk hS hr
  | profile h who _ id hr => exact registerProfile_sound hS hr
  | verify h who _ p hr => exact verifyProof_keeps hS hr

theorem reachable_sound (hk : k.Clean c net) {w v : World (State A)} (hS : Sound c net w)
    (h : Reachable c net k w v) : Sound c net v := by
  induction h with
  | refl => exact hS
  | next _ s ih => exact step_sound hk ih s

/-- The pot: at every reachable state the money already paid out plus the money in custody equals
the sum of the stakes, and custody holds exactly what is still owed. -/
theorem pot_conserved (hk : k.Clean c net) {w v : World (State A)} (hS : Sound c net w)
    (h : Reachable c net k w v) {i : Nat} {s : Session} (hs : v.fam.sessions i = some s) :
    v.ledger.amount (custodyKey s) = s.liability ∧ s.liability ≤ s.players.length * s.stake ∧
    (s.phase.closed = true →
      (s.claims.map (·.amount)).sum = s.players.length * s.stake ∧
      (s.claims.map (·.remaining)).sum = s.liability) := by
  have hv := reachable_sound hk hS h
  have ac := hv.accounted i s hs
  refine ⟨hv.backed i s hs, ?_, fun hc => ⟨(ac.closed hc).2.1, (ac.closed hc).1⟩⟩
  cases hc : s.phase.closed with
  | false => rw [(ac.active hc).2]; exact Nat.le_refl _
  | true =>
    have := ac.closed hc
    rw [← this.1, ← this.2.1]
    have hb := this.2.2.1
    generalize s.claims = cs at hb
    induction cs with
    | nil => exact Nat.le_refl _
    | cons x xs ih =>
      have h1 := hb x (by simp)
      have h2 := ih (fun y hy => hb y (by simp [hy]))
      simp only [List.map_cons, List.sum_cons]; omega

/-- The empty family is sound, so every state reachable from genesis is. -/
theorem genesis_sound {w : World (State A)} (h : ∀ i, w.fam.sessions i = none) :
    Sound c net w :=
  ⟨fun i s hs => (by rw [h i] at hs; cases hs), fun i s hs => (by rw [h i] at hs; cases hs),
    fun i s hs => (by rw [h i] at hs; cases hs)⟩

end Iroha.Isi.Game
