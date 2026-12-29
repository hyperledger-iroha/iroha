import Iroha.Isi.Game.Reachable

/-! The end of a session is final: in every later state its phase, result, items and award amounts
are unchanged and the unpaid parts only shrink. Revisions strictly increase. -/

namespace Iroha.Isi.Game
variable {A : Type} {c : Crypto} {net : Nat} {k : Kernel A}

/-- What a closed record keeps. -/
structure Final (o s : Session) : Prop where
  phase : s.phase = o.phase
  result : s.result = o.result
  items : s.items = o.items
  resources : s.resources = o.resources
  terminal : s.terminalAt = o.terminalAt
  amounts : s.claims.map (fun c => (c.slot, c.amount)) = o.claims.map (fun c => (c.slot, c.amount))
  shrink : ∀ p ∈ List.zip o.claims s.claims, p.2.remaining ≤ p.1.remaining

theorem zip_self_le : ∀ (cs : List Claim), ∀ p ∈ List.zip cs cs, p.2.remaining ≤ p.1.remaining
  | [], p, h => by simp at h
  | c :: cs, p, h => by
    rcases List.mem_cons.1 h with rfl | h
    · exact Nat.le_refl _
    · exact zip_self_le cs p h

theorem Final.refl (s : Session) : Final s s :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, zip_self_le _⟩

theorem final_of_stable {o s : Session} (h : closedStable o s = true) : Final o s := by
  simp only [closedStable, claimsOnlyShrink, Bool.and_eq_true, beq_iff_eq, List.all_eq_true,
    decide_eq_true_eq] at h
  obtain ⟨⟨⟨⟨⟨h1, h2⟩, h3⟩, h4⟩, h5⟩, h6, h7⟩ := h
  exact ⟨h1.symm, h5.symm, h2.symm, h3.symm, h4.symm, h6.symm, h7⟩

/-- Saving any record cannot reopen or rewrite a closed one. -/
theorem stored_final {ctx : Ctx A} {f : State A} {t o : Session} {i : Nat}
    (hv : Savable ctx f t) (ho : f.sessions i = some o) (hc : o.phase.closed = true) :
    ∃ s, (stored f (sealed ctx t)).sessions i = some s ∧ Final o s := by
  by_cases hi : i = t.id
  · subst hi
    exact ⟨sealed ctx t, by simp [stored], final_of_stable (hv.closed_fixed ho hc)⟩
  · refine ⟨o, ?_, .refl o⟩
    simp only [stored, sealed_id]
    rw [put_other _ _ hi]; exact ho

theorem movement_sessions {ctx : Ctx A} {p : Purpose} {who : AccountId} {id : Nat}
    {legs : List Move} {w m : World (State A)} {b : Bool}
    (h : Movement ctx p who id legs w b m) : m.fam.sessions = w.fam.sessions := by
  obtain ⟨_, ⟨a, ha⟩, _⟩ := h.frame
  rw [ha]

theorem funded_sessions {ctx : Ctx A} {s : Session} {who : AccountId} {w m : World (State A)}
    (h : Funded ctx s who w m) : m.fam.sessions = w.fam.sessions := by
  rcases h with ⟨_, rfl⟩ | ⟨_, h⟩
  · rfl
  · exact movement_sessions h

theorem paidOut_sessions {ctx : Ctx A} {s t : Session} {rs : List Nat} {rf : Bool}
    {w m : World (State A)} (h : PaidOut ctx s rs rf w t m) : m.fam.sessions = w.fam.sessions := by
  rcases h with ⟨_, _, rfl⟩ | ⟨_, _, _, _, _, _, hm, _⟩
  · rfl
  · exact movement_sessions hm

theorem step_final {w v : World (State A)} (h : Step c net k w v) {i : Nat} {o : Session}
    (ho : w.fam.sessions i = some o) (hc : o.phase.closed = true) :
    ∃ s, v.fam.sessions i = some s ∧ Final o s := by
  cases h with
  | openS h who _ a hr =>
    obtain ⟨_, sc, _, _, _, hv, rfl⟩ := openSession_ok.1 hr
    exact stored_final hv (by exact ho) hc
  | join h who _ a hr =>
    obtain ⟨s, m, _, _, hf, hv, rfl⟩ := joinSession_ok.1 hr
    exact stored_final hv (by rw [← ho, ← funded_sessions hf]; rfl) hc
  | item h who _ a hr =>
    obtain ⟨s, sl, it, _, _, _, _, _, _, hv, rfl⟩ := stakeItem_ok.1 hr
    exact stored_final hv (by exact ho) hc
  | start h who _ id hr =>
    obtain ⟨s, r, image, d, _, _, _, _, _, hv, rfl⟩ := start_ok.1 hr
    exact stored_final hv ho hc
  | checkpoint h who _ a hr =>
    obtain ⟨s, image, d, _, _, _, _, hv, rfl⟩ := commitCheckpoint_ok.1 hr
    exact stored_final hv ho hc
  | challenge h who _ id e s g hr =>
    obtain ⟨s, d, _, _, _, hv, rfl⟩ := challenge_ok.1 hr
    exact stored_final hv ho hc
  | commit h who _ a hr =>
    obtain ⟨s, d, _, _, _, hv, rfl⟩ := commitInputs_ok.1 hr
    exact stored_final hv ho hc
  | reveal h who _ a hr =>
    obtain ⟨s, t, _, _, _, hv, rfl⟩ := reveal_ok.1 hr
    exact stored_final hv ho hc
  | deadline h who _ id hr =>
    obtain ⟨s, t, _, _, _, hv, rfl⟩ := advanceDeadline_ok.1 hr
    exact stored_final hv ho hc
  | settle h who _ _ id p oc hr =>
    obtain ⟨s, t, m, _, _, hp, hv, rfl⟩ := settle_ok.1 hr
    refine stored_final hv ?_ hc
    show m.fam.sessions i = some o
    rw [paidOut_sessions hp]
    show (withReceipt _ w.fam p).sessions i = some o
    rw [(withReceipt_tables ..).1]; exact ho
  | expire h who _ id hr =>
    obtain ⟨s, t, m, _, _, hp, _, hv, rfl⟩ := expire_ok.1 hr
    refine stored_final hv ?_ hc
    show m.fam.sessions i = some o
    rcases hp with ⟨_, _, rfl⟩ | ⟨_, hp⟩
    · exact ho
    · rw [paidOut_sessions hp]; exact ho
  | claim h who _ a hr =>
    obtain ⟨s, m, _, _, hm, hv, rfl⟩ := claim_ok.1 hr
    exact stored_final hv (by rw [movement_sessions hm]; exact ho) hc
  | profile h who _ id hr =>
    obtain ⟨_, rfl⟩ := registerProfile_ok.1 hr
    exact ⟨o, ho, .refl o⟩
  | verify h who _ p hr =>
    obtain ⟨_, _, _, rfl⟩ := verifyProof_ok.1 hr
    refine ⟨o, ?_, .refl o⟩
    show (withReceipt _ _ p).sessions i = some o
    rw [(withReceipt_tables ..).1]; exact ho

theorem zip_trans : ∀ {xs ys zs : List Claim},
    xs.map (fun c => (c.slot, c.amount)) = ys.map (fun c => (c.slot, c.amount)) →
    (∀ p ∈ List.zip xs ys, p.2.remaining ≤ p.1.remaining) →
    (∀ p ∈ List.zip ys zs, p.2.remaining ≤ p.1.remaining) →
    ∀ p ∈ List.zip xs zs, p.2.remaining ≤ p.1.remaining
  | [], _, _, _, _, _ => by simp
  | x :: xs, [], zs, h, _, _ => by simp at h
  | x :: xs, y :: ys, [], _, _, _ => by simp
  | x :: xs, y :: ys, z :: zs, h, h1, h2 => by
    intro p hp
    simp only [List.map_cons, List.cons.injEq] at h
    rcases List.mem_cons.1 hp with rfl | hp
    · exact Nat.le_trans (h2 (y, z) (by simp)) (h1 (x, y) (by simp))
    · exact zip_trans h.2 (fun q hq => h1 q (by simp [hq])) (fun q hq => h2 q (by simp [hq])) p hp

theorem Final.trans {a b d : Session} (h1 : Final a b) (h2 : Final b d) : Final a d :=
  ⟨h2.phase.trans h1.phase, h2.result.trans h1.result, h2.items.trans h1.items,
    h2.resources.trans h1.resources, h2.terminal.trans h1.terminal, h2.amounts.trans h1.amounts,
    zip_trans h1.amounts.symm h1.shrink h2.shrink⟩

/-- Settlement and cancellation are final in every reachable continuation. -/
theorem closed_forever {w v : World (State A)} (h : Reachable c net k w v) {i : Nat} {o : Session}
    (ho : w.fam.sessions i = some o) (hc : o.phase.closed = true) :
    ∃ s, v.fam.sessions i = some s ∧ Final o s ∧ s.phase.closed = true := by
  induction h with
  | refl => exact ⟨o, ho, .refl o, hc⟩
  | next _ st ih =>
    obtain ⟨s, hs, hf, hc'⟩ := ih
    obtain ⟨t, ht, hf'⟩ := step_final st hs hc'
    exact ⟨t, ht, hf.trans hf', by rw [hf'.phase]; exact hc'⟩

/-- A deferred settlement may still have collected maintenance charges: the ledger after the
deferral is the replay of those charges, not the ledger before the instruction. -/
theorem deferred_settlement_ledger {ctx : Ctx A} {who : AccountId} {id : Nat} {legs : List Move}
    {w m : World (State A)} (h : Movement ctx .settlement who id legs w false m) :
    replay ((ctx.kernel.settle w.fam.asset w.ledger legs).1.map moveEvent) w.ledger
      = .ok m.ledger := by
  obtain ⟨s, l₁, _, _, hl, h | ⟨_, _, _, rfl⟩⟩ := h
  · cases h.1
  · exact hl

end Iroha.Isi.Game
