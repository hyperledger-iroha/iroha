import Iroha.Isi.SorafsMarket.Token.Gateway
import Iroha.Isi.SorafsMarket.Token.GatewayGrows

/-! # Stream-token gateway: reachable states -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

theorem settle_none {o g0 r e i g'} (h : Gw.settle o g0 r e i none = some g') : g' = g0 := by
  simp only [Gw.settle, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
  obtain ⟨_, _, rfl⟩ := h
  rfl

theorem settle_some {o g0 r e i g g'} (h : Gw.settle o g0 r e i (some g) = some g') :
    g'.head.revision = g0.head.revision + 1 ∧ g'.head.high = g.head.high ∧
      g'.head.acked = g.head.acked ∧ g'.head.last = e.at_ ∧ g'.quotas = g.quotas ∧
      g'.admissions = g.admissions ∧ g'.terminals = g.terminals ∧ g'.contexts = g.contexts ∧
      (Rows g0 g → Rows g0 g') := by
  simp only [Gw.settle, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq] at h
  obtain ⟨_, _, _, _, _, _, rfl⟩ := h
  exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, fun x =>
    ⟨x.contexts, x.admissions, x.identities, x.leases, x.terminals, x.acks, x.policies, x.high,
      x.acked⟩⟩

/-- Delivery sources are permanent; a terminal disposition never changes again. -/
structure Grows (s s' : State) : Prop where
  gws : ∀ k g, s.gws.get k = some g → ∃ g', s'.gws.get k = some g' ∧ Rows g g'
  sources : ∀ k x, s.sources.get k = some x → s'.sources.get k = some x
  dstates : ∀ k d, s.dstates.get k = some d → ∃ d', s'.dstates.get k = some d' ∧
    d'.source = d.source ∧ (d.disp.terminal = true → d' = d)
  watermark : ∀ m, s.watermark = some m → ∃ m', s'.watermark = some m' ∧ m ≤ m'

theorem Grows.refl (s : State) : Grows s s :=
  ⟨fun _ g h => ⟨g, h, Rows.refl g⟩, fun _ _ h => h, fun _ d h => ⟨d, h, rfl, fun _ => rfl⟩,
    fun m h => ⟨m, h, Nat.le_refl _⟩⟩

theorem Grows.trans {a b c : State} (h1 : Grows a b) (h2 : Grows b c) : Grows a c where
  gws k g h := by
    obtain ⟨g1, h, r1⟩ := h1.gws k g h
    obtain ⟨g2, h, r2⟩ := h2.gws k g1 h
    exact ⟨g2, h, r1.trans r2⟩
  sources k x h := h2.sources k x (h1.sources k x h)
  dstates k d h := by
    obtain ⟨d1, h, e1, t1⟩ := h1.dstates k d h
    obtain ⟨d2, h, e2, t2⟩ := h2.dstates k d1 h
    refine ⟨d2, h, e2.trans e1, fun ht => ?_⟩
    have e := t1 ht
    rw [t2 (by rw [e]; exact ht), e]
  watermark m h := by
    obtain ⟨m1, h, l1⟩ := h1.watermark m h
    obtain ⟨m2, h, l2⟩ := h2.watermark m1 h
    exact ⟨m2, h, Nat.le_trans l1 l2⟩

theorem putGw_grows {s : State} {k g g'} (hg : s.gws.get k = some g) (hr : Rows g g') :
    Grows s (s.putGw k g') := by
  refine { Grows.refl s with gws := fun j x hx => ?_ }
  show ∃ y, Table.get (Table.put _ _ _) j = some y ∧ _
  by_cases e : k = j
  · subst e; rw [hg] at hx; cases hx; exact ⟨g', Table.get_put_same _ _ _, hr⟩
  · exact ⟨x, (Table.get_put_ne _ _ e).trans hx, Rows.refl _⟩

theorem current_get {q : Req} {s g r} (h : q.current s = some (g, r)) :
    s.gws.get q.gateway = some g := by
  simp only [Req.current, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq,
    Prod.mk.injEq] at h
  obtain ⟨g0, hg, r0, _, _, _, rfl, _⟩ := h
  exact hg

theorem deliver_spec {s : State} {may e q r s'} (h : s.deliver may e q r = some s') :
    Grows s s' ∧ s'.gws = s.gws ∧ s.sources.get r.slot = none ∧
      (∃ d, s'.dstates.get r.slot = some d ∧ (d.disp = .pending ∨ d.disp = .excluded)) := by
  simp only [State.deliver, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Bool.and_eq_true, Option.isNone_iff_eq_none] at h
  obtain ⟨_, ⟨h1, h2⟩, _, _, p, _, _, _, rfl⟩ := h
  refine ⟨⟨fun k g hg => ⟨g, hg, Rows.refl g⟩, fun k x hk => ?_, fun k d hd => ?_, fun m hm => ?_⟩,
    rfl, h1, ⟨_, Table.get_put_same _ _ _, ?_⟩⟩
  · show Table.get (Table.put _ _ _) k = some x
    rw [Table.get_put_ne _ _ (fun e => by rw [e, hk] at h1; cases h1)]
    exact hk
  · refine ⟨d, ?_, rfl, fun _ => rfl⟩
    show Table.get (Table.put _ _ _) k = some d
    rw [Table.get_put_ne _ _ (fun e => by rw [e, hd] at h2; cases h2)]
    exact hd
  · refine ⟨_, rfl, ?_⟩
    rw [hm]
    exact Nat.le_max_left _ _
  · show (if _ then Disp.pending else Disp.excluded) = _ ∨ _
    split
    · exact Or.inl rfl
    · exact Or.inr rfl

theorem dstate_put {s : State} {k : Nat × Nat} {d d' : DState} (hd : s.dstates.get k = some d)
    (hp : d.disp = .pending) (hs : d'.source = d.source) :
    Grows s { s with dstates := s.dstates.put k d' } := by
  refine { Grows.refl s with dstates := fun j x hx => ?_ }
  show ∃ y, Table.get (Table.put _ _ _) j = some y ∧ _
  by_cases e : k = j
  · subst e
    rw [hd] at hx; cases hx
    exact ⟨d', Table.get_put_same _ _ _, hs, fun ht => by rw [hp] at ht; cases ht⟩
  · exact ⟨x, (Table.get_put_ne _ _ e).trans hx, rfl, fun _ => rfl⟩

theorem delivery_get {s : State} {g r x} (h : s.delivery g r = some x) :
    s.dstates.get r.slot = some x.2 := by
  simp only [State.delivery, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, d, hd, _, _, rfl⟩ := h
  exact hd

theorem ackState_spec {s : State} {g e r x} (h : s.ackState g e r = some x) :
    Grows s x.1 ∧ x.1.gws = s.gws := by
  simp only [State.ackState, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨y, hy, h⟩ := h
  split at h
  · rename_i hp
    simp only [Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨_, _, rfl⟩ := h
    exact ⟨dstate_put (delivery_get hy) hp rfl, rfl⟩
  · simp only [Option.some.injEq] at h
    subst h
    exact ⟨Grows.refl _, rfl⟩

theorem cancel_spec {s : State} {g e q r pol reason s'}
    (h : s.cancel g e q r pol reason = some s') : Grows s s' := by
  simp only [State.cancel, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
  obtain ⟨p, _, _, _, x, hx, d, hd, rfl⟩ := h
  cases d with
  | none => exact Grows.refl _
  | some y =>
    refine dstate_put (delivery_get hx) ?_ rfl
    unfold Disp.cancel at hd
    split at hd
    · assumption
    · cases hd
    · split at hd <;> cases hd
    · cases hd

/-! ## Per action -/

theorem Configure.grows {b c a q p w w'} (h : (Configure.exec b c a q p).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, g, hg, rfl⟩ := (Configure.ok_iff ..).1 h
  cases hc : w.fam.gws.get q.gateway with
  | none =>
    refine { Grows.refl w.fam with gws := fun j x hx => ?_ }
    show ∃ y, Table.get (Table.put _ _ _) j = some y ∧ _
    refine ⟨x, ?_, Rows.refl _⟩
    rw [Table.get_put_ne _ _ (fun e => by rw [e, hx] at hc; cases hc)]
    exact hx
  | some g0 =>
    refine putGw_grows hc ?_
    simp only [configure, hc, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at hg
    obtain ⟨_, _, r, _, _, _, hg⟩ := hg
    split at hg
    · simp only [Option.bind_eq_some_iff, chk_some, Option.some.injEq, Bool.and_eq_true,
        Option.isNone_iff_eq_none] at hg
      obtain ⟨_, ⟨_, hn⟩, rfl⟩ := hg
      exact { Rows.refl g0 with policies := Kept.put hn }
    · simp only [Option.bind_eq_some_iff, Option.some.injEq] at hg
      obtain ⟨_, _, rfl⟩ := hg
      exact Rows.refl _

theorem Admit.grows {b c a q r w w'} (h : (Admit.exec b c a q r).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, _, ⟨g, p⟩, hx, s, hs, rfl⟩ := (Admit.ok_iff ..).1 h
  have hg := current_get hx
  simp only [admitState, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨x, hx, g', hg', hs⟩ := hs
  split at hs
  · rename_i hn
    simp only [Option.map_eq_some_iff] at hs
    obtain ⟨_, _, rfl⟩ := hs
    rw [Option.isNone_iff_eq_none.1 hn] at hg'
    rw [settle_none hg']
    exact putGw_grows hg (Rows.refl _)
  · rename_i hnn
    simp only [Option.map_eq_some_iff] at hs
    obtain ⟨s1, hs1, rfl⟩ := hs
    obtain ⟨h1, h2, _⟩ := deliver_spec hs1
    refine h1.trans (putGw_grows (by rw [h2]; exact hg) ?_)
    obtain ⟨o, rec⟩ := x
    cases o with
    | none => exact absurd rfl hnn
    | some g1 =>
      refine (settle_some hg').2.2.2.2.2.2.2.2 ?_
      simp only [Gw.admit, Option.bind_eq_bind, Option.bind_eq_some_iff] at hx
      obtain ⟨_, _, hx⟩ := hx
      split at hx
      · simp at hx
      · simp only [Option.map_eq_some_iff, Prod.mk.injEq, Option.some.injEq] at hx
        obtain ⟨y, hy, rfl, _⟩ := hx
        exact (admitNew_rows hy).1

theorem Acknowledge.grows {b c a q r w w'}
    (h : (Acknowledge.exec b c a q r).run w = .ok ((), w')) : Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, _, ⟨g, p⟩, hx, s, hs, rfl⟩ := (Acknowledge.ok_iff ..).1 h
  have hg := current_get hx
  simp only [ackedState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨d, hd, x, hx, g', hg', rfl⟩ := hs
  obtain ⟨h1, h2⟩ := ackState_spec hd
  refine h1.trans (putGw_grows (by rw [h2]; exact hg) ?_)
  cases x with
  | none => rw [settle_none hg']; exact Rows.refl _
  | some g1 => exact (settle_some hg').2.2.2.2.2.2.2.2 (acknowledge_rows hx).1

theorem ReleaseLease.grows {b c a q r w w'}
    (h : (ReleaseLease.exec b c a q r).run w = .ok ((), w')) : Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, _, ⟨g, p⟩, hx, s, hs, rfl⟩ := (ReleaseLease.ok_iff ..).1 h
  have hg := current_get hx
  simp only [releasedState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨x, hx, g', hg', rfl⟩ := hs
  refine putGw_grows hg ?_
  cases x with
  | none => rw [settle_none hg']; exact Rows.refl _
  | some g1 =>
    simp only [Gw.release, Option.bind_eq_bind, Option.bind_eq_some_iff] at hx
    obtain ⟨_, _, _, _, _, _, id, _, hx⟩ := hx
    exact (settle_some hg').2.2.2.2.2.2.2.2 (terminate_rows hx).1

theorem Expire.grows {b c a q n w w'} (h : (Expire.exec b c a q n).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, _, ⟨g, p⟩, hx, s, hs, rfl⟩ := (Expire.ok_iff ..).1 h
  have hg := current_get hx
  simp only [expiredState, Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
  obtain ⟨x, hx, g', hg', rfl⟩ := hs
  refine putGw_grows hg ?_
  cases x with
  | none => rw [settle_none hg']; exact Rows.refl _
  | some g1 =>
    simp only [Gw.expire, Option.bind_eq_bind, Option.bind_eq_some_iff] at hx
    obtain ⟨_, _, hx⟩ := hx
    split at hx
    · simp at hx
    · simp only [Option.map_eq_some_iff, Option.some.injEq] at hx
      obtain ⟨y, hy, rfl⟩ := hx
      exact (settle_some hg').2.2.2.2.2.2.2.2 (expireAll_rows hy).1

theorem CancelDelivery.grows {b c a q r pol reason w w'}
    (h : (CancelDelivery.exec b c a q r pol reason).run w = .ok ((), w')) :
    Grows w.fam w'.fam := by
  obtain ⟨e, _, _, _, _, _, _, x, _, s, hs, rfl⟩ := (CancelDelivery.ok_iff ..).1 h
  exact cancel_spec hs

end Iroha.Isi.SorafsMarket.Token.Gateway
