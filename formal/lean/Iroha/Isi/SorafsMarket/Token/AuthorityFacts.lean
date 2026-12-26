import Iroha.Isi.SorafsMarket.Token.Authority

/-! # Stream-token operation authority: exclusivity, single completion, and lifetime capacity -/

namespace Iroha.Isi.SorafsMarket.Token.Authority

theorem applied_spec {s b q next s'} (h : applied s b q next = some s') :
    ∃ c hd n, q.custody s b = some c ∧ s.head q.provider = some hd ∧ next c hd = some n ∧
      n.row.valid s.op q.provider = true ∧ s.recs.get (q.provider, hd.revision + 1) = none ∧
      (n.first = true → s.admissions.get (q.provider, n.row.reviewed.id) = none) ∧
      s' = s.publish q.provider (n.record q hd) (n.head s.op q hd) n.first := by
  simp only [applied, State.stage, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Option.isNone_iff_eq_none] at h
  obtain ⟨_, _, c, hc, hd, hh, n, hn, _, h1, _, h2, _, h3, rfl⟩ := h
  refine ⟨c, hd, n, hc, hh, hn, h1, h2, fun hf => ?_, rfl⟩
  rw [if_pos hf, Bool.and_eq_true, Option.isNone_iff_eq_none] at h3
  exact h3.1

theorem record_spec {s : State} {p rev r} (h : s.record p rev = some r) :
    s.recs.get (p, rev) = some r ∧ r.revision = rev := by
  simp only [State.record, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, beq_iff_eq] at h
  obtain ⟨_, _, r0, h0, _, ⟨⟨⟨h1, _⟩, _⟩, _⟩, rfl⟩ := h
  exact ⟨h0, h1⟩

/-- A stored head is read as itself; its audit is that of the row it names. -/
theorem head_spec {s : State} {p h} (hh : s.head p = some h) :
    (s.heads.get p = none ∧ h = Head.empty) ∨
    (s.heads.get p = some h ∧ ∃ r, s.record p h.revision = some r ∧ h.audit = r.audit) := by
  unfold State.head at hh
  cases hg : s.heads.get p with
  | none =>
    simp only [hg] at hh
    split at hh
    · cases hh; exact Or.inl ⟨rfl, rfl⟩
    · cases hh
  | some x =>
    simp only [hg, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
      Bool.and_eq_true, beq_iff_eq] at hh
    obtain ⟨_, _, r, hr, _, ⟨⟨⟨_, ha⟩, _⟩, _⟩, _, _, _, _, _, _, rfl⟩ := hh
    exact Or.inr ⟨rfl, r, hr, ha⟩

/-- The open row is the one the head names. -/
theorem openRow_spec {s : State} {p id h x} (hh : s.head p = some h)
    (hx : s.openRow p id h = some x) :
    h.active = some id ∧ x.row.outcome = .reserved ∧ x.row.reviewed.id = id ∧
      s.recs.get (p, h.revision) = some x ∧ x.row.reviewed.prev = h.audit := by
  simp only [State.openRow, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, beq_iff_eq] at hx
  obtain ⟨o, ho, ⟨y, z⟩, rfl, _, ⟨⟨h1, h2⟩, h3⟩, rfl⟩ := hx
  unfold State.slot at ho
  cases hs : s.slots.get (p, id) with
  | none => simp only [hs] at ho; split at ho <;> simp at ho
  | some rev =>
    simp only [hs, State.history, hh, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.map_eq_some_iff, chk_some, Option.some.injEq] at ho
    obtain ⟨⟨y', z'⟩, ⟨_, rfl, _, _, z0, hz0, n, _, x0, _, _, hp, rfl, rfl⟩, e⟩ := ho
    cases e
    obtain ⟨hg, hrev⟩ := record_spec hz0
    have hrev' : rev = h.revision := by rw [← hrev]; exact h3
    subst hrev'
    simp only [paired, Bool.and_eq_true, beq_iff_eq] at hp
    refine ⟨h1, h2, hp.1.1.1.1.1.1.1.1, hg, ?_⟩
    rcases head_spec hh with ⟨_, rfl⟩ | ⟨_, r, hr, ha⟩
    · exact absurd h1 (by simp [Head.empty])
    · rw [hz0] at hr; cases hr
      rw [ha]
      simp only [Rec.audit]
      rw [h2]

/-! ## Authority -/

theorem Reserve.authority {b c a q r w w'} (h : (Reserve.exec b c a q r).run w = .ok ((), w')) :
    w.fam.custody.owners.get q.provider = some a ∧ w.ledger.account a = true ∧
      w.authz.holds a (operate q.provider) = true := by
  obtain ⟨_, _, ha, _⟩ := (Reserve.ok_iff ..).1 h
  simp only [operates, owns, has, Bool.and_eq_true, beq_iff_eq] at ha
  exact ⟨ha.1, ha.2.1, ha.2.2⟩

theorem Expire.authority {b c a q k w w'} (h : (Expire.exec b c a q k).run w = .ok ((), w')) :
    w.ledger.account a = true ∧
      (w.fam.custody.owners.get q.provider = some a ∧ w.authz.holds a (operate q.provider) = true ∨
       w.authz.holds a (manage q.provider) = true) := by
  obtain ⟨_, _, ha, _⟩ := (Expire.ok_iff ..).1 h
  simp only [operates, owns, has, Bool.and_eq_true, Bool.or_eq_true, beq_iff_eq] at ha
  rcases ha with ⟨h1, h2, h3⟩ | ⟨h2, h3⟩
  · exact ⟨h2, Or.inl ⟨h1, h3⟩⟩
  · exact ⟨h2, Or.inr h3⟩

/-! ## What each action does -/

/-- One reservation at a time, under a fresh fence, for an identifier that was never admitted, with a
deadline at most one minute away. -/
theorem Reserve.exclusive {b c a q r w w'} (h : (Reserve.exec b c a q r).run w = .ok ((), w')) :
    ∃ hd hd', w.fam.head q.provider = some hd ∧ hd.active = none ∧ hd.total < 65536 ∧
      w.fam.admissions.get (q.provider, r.id) = none ∧
      (w'.fam.admissions.get (q.provider, r.id)).isSome = true ∧
      w'.fam.heads.get q.provider = some hd' ∧ hd'.active = some r.id ∧ hd'.fence = hd.fence + 1 ∧
      hd'.total = hd.fence + 1 ∧ hd'.revision = hd.revision + 1 ∧
      ∃ x, w'.fam.recs.get (q.provider, hd.revision + 1) = some x ∧
        b.nowMs < x.row.reservation.expires ∧ x.row.reservation.expires ≤ b.nowMs + 60000 := by
  obtain ⟨e, he, _, s, hs, rfl⟩ := (Reserve.ok_iff ..).1 h
  obtain ⟨k, hd, n, hk, hh, hn, _, _, hf, rfl⟩ := applied_spec hs
  simp only [nextReserve, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hn
  obtain ⟨_, hr, rfl⟩ := hn
  simp only [reserveOk, Bool.and_eq_true, decide_eq_true_eq, Option.isNone_iff_eq_none] at hr
  have hat : e.at_ = b.nowMs := by
    simp only [Ctx.exec, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at he
    obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := he
    rfl
  have hdl : deadline w.fam.op r k e.at_ ≤ e.at_ + 60000 :=
    Nat.le_trans (Nat.min_le_left _ _) (Nat.min_le_left _ _)
  refine ⟨hd, _, hh, hr.1.1.1.1.1.2, hr.1.1.1.2, hf rfl, ?_, Table.get_put_same _ _ _, rfl, rfl, rfl,
    rfl, _, Table.get_put_same _ _ _, ?_, ?_⟩
  · show (Table.get (Table.put _ _ _) _).isSome = true
    have : ((q.provider, r.id) : Nat × Nat) = (q.provider, (reserveRow w.fam q r k hd e).reviewed.id) :=
      rfl
    simp only [Next.record]
    rw [← this, Table.get_put_same]; rfl
  · show b.nowMs < deadline w.fam.op r k e.at_
    rw [← hat]; exact hr.1.2
  · show deadline w.fam.op r k e.at_ ≤ b.nowMs + 60000
    rw [← hat]; exact hdl

/-- Only the reserving account completes, in a later block and before the deadline; the audit advances
by exactly one and the slot closes. -/
theorem Complete.authority {b c a q k w w'} (h : (Complete.exec b c a q k).run w = .ok ((), w')) :
    w.fam.custody.owners.get q.provider = some a ∧ w.authz.holds a (operate q.provider) = true ∧
    ∃ hd hd' x, w.fam.head q.provider = some hd ∧ hd.active = some k.reviewed.id ∧
      w.fam.recs.get (q.provider, hd.revision) = some x ∧ x.row.outcome = .reserved ∧
      x.row.reserved.by_ = a ∧ x.row.reserved.height < b.height ∧
      b.nowMs < x.row.reservation.expires ∧
      w'.fam.heads.get q.provider = some hd' ∧ hd'.active = none ∧
      hd'.audit.seq = hd.audit.seq + 1 ∧ hd'.fence = hd.fence := by
  obtain ⟨e, he, ha, s, hs, rfl⟩ := (Complete.ok_iff ..).1 h
  obtain ⟨y, hd, n, hk, hh, hn, _, _, _, rfl⟩ := applied_spec hs
  simp only [nextComplete, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hn
  obtain ⟨x, hx, _, hc, rfl⟩ := hn
  obtain ⟨h1, h2, _, h4, h5⟩ := openRow_spec hh hx
  simp only [completable, Bool.and_eq_true, decide_eq_true_eq, beq_iff_eq] at hc
  simp only [operates, owns, has, Bool.and_eq_true, beq_iff_eq] at ha
  have hat : e.at_ = b.nowMs ∧ e.by_ = a ∧ e.height = b.height := by
    simp only [Ctx.exec, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at he
    obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := he
    exact ⟨rfl, rfl, rfl⟩
  have c1 := hc.1.1.1.1.1.1.1.1.1.1.1.1.1.1.2
  have c2 := hc.1.1.1.1.1.1.1.1.1.1.1.1.1.2
  have c3 := hc.1.1.1.1.1.1.1.1.1.1.1.1.2
  have c4 := hc.1.1.1.1.1.1.1.1.1.2
  have c5 := hc.1.1.1.1.2
  refine ⟨ha.1, ha.2.2, hd, _, x, hh, h1, h4, h2, c1.trans hat.2.1, by rw [← hat.2.2]; exact c2,
    by rw [← hat.1]; exact c3, Table.get_put_same _ _ _, rfl, ?_, rfl⟩
  show k.audit.seq = hd.audit.seq + 1
  rw [c5, c4, h5]

/-- Expiry keeps the audit and closes the slot; a live reservation under unchanged, unrevoked custody
cannot be expired early. -/
theorem Expire.discipline {b c a q k w w'} (h : (Expire.exec b c a q k).run w = .ok ((), w')) :
    ∃ hd hd' x y, w.fam.head q.provider = some hd ∧ hd.active = some k.id ∧
      w.fam.recs.get (q.provider, hd.revision) = some x ∧ q.custody w.fam b = some y ∧
      w'.fam.heads.get q.provider = some hd' ∧ hd'.active = none ∧ hd'.audit = hd.audit ∧
      (x.row.crev ≠ y.revision ∨ x.row.cdig ≠ w.fam.custody.op.digest y ∨ y.state.sRev = true ∨
        y.state.aRev = true ∨ x.row.reservation.expires ≤ b.nowMs) := by
  obtain ⟨e, he, ha, s, hs, rfl⟩ := (Expire.ok_iff ..).1 h
  obtain ⟨y, hd, n, hk, hh, hn, _, _, _, rfl⟩ := applied_spec hs
  simp only [nextExpire, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at hn
  obtain ⟨x, hx, _, hc, rfl⟩ := hn
  obtain ⟨h1, _, _, h4, _⟩ := openRow_spec hh hx
  have hat : e.at_ = b.nowMs := by
    simp only [Ctx.exec, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at he
    obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := he
    rfl
  simp only [expirable, Bool.and_eq_true, Bool.or_eq_true, decide_eq_true_eq, bne_iff_ne,
    ne_eq] at hc
  refine ⟨hd, _, x, y, hh, h1, h4, hk, Table.get_put_same _ _ _, rfl, rfl, ?_⟩
  rw [← hat]
  rcases hc.2 with (((h | h) | h) | h) | h
  · exact Or.inl h
  · exact Or.inr (Or.inl h)
  · exact Or.inr (Or.inr (Or.inl h))
  · exact Or.inr (Or.inr (Or.inr (Or.inl h)))
  · exact Or.inr (Or.inr (Or.inr (Or.inr h)))

end Iroha.Isi.SorafsMarket.Token.Authority
