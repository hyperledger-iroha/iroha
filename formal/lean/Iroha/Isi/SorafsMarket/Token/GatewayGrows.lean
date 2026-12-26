import Iroha.Isi.SorafsMarket.Token.GatewayLease

/-! # Stream-token gateway: permanent rows are never replaced by any transition -/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

/-- Entries of `t` survive in `t'`. -/
def Kept {α : Type} (t t' : Table Nat α) : Prop := ∀ k v, t.get k = some v → t'.get k = some v

theorem Kept.refl {α : Type} (t : Table Nat α) : Kept t t := fun _ _ h => h
theorem Kept.trans {α : Type} {a b c : Table Nat α} (h1 : Kept a b) (h2 : Kept b c) : Kept a c :=
  fun k v h => h2 k v (h1 k v h)

theorem Kept.put {α : Type} {t : Table Nat α} {k : Nat} {v : α} (h : t.get k = none) :
    Kept t (t.put k v) := by
  intro j u hj
  rw [Table.get_put_ne _ _ (fun e => by rw [e, hj] at h; cases h)]
  exact hj

/-- Rows that no transition may replace, and the sequences that only advance. -/
structure Rows (g g' : Gw) : Prop where
  contexts : Kept g.contexts g'.contexts
  admissions : Kept g.admissions g'.admissions
  identities : Kept g.identities g'.identities
  leases : Kept g.leases g'.leases
  terminals : Kept g.terminals g'.terminals
  acks : Kept g.acks g'.acks
  policies : Kept g.policies g'.policies
  high : g.head.high ≤ g'.head.high
  acked : g.head.acked ≤ g'.head.acked

theorem Rows.refl (g : Gw) : Rows g g :=
  ⟨Kept.refl _, Kept.refl _, Kept.refl _, Kept.refl _, Kept.refl _, Kept.refl _, Kept.refl _,
    Nat.le_refl _, Nat.le_refl _⟩

theorem Rows.trans {a b c : Gw} (h1 : Rows a b) (h2 : Rows b c) : Rows a c :=
  ⟨h1.contexts.trans h2.contexts, h1.admissions.trans h2.admissions,
    h1.identities.trans h2.identities, h1.leases.trans h2.leases, h1.terminals.trans h2.terminals,
    h1.acks.trans h2.acks, h1.policies.trans h2.policies, Nat.le_trans h1.high h2.high,
    Nat.le_trans h1.acked h2.acked⟩

theorem claim_rows {g : Gw} {scope i g'} (h : g.claim scope i = some g') :
    Rows g g' ∧ g'.head = g.head ∧ (g'.identities.get scope).isSome = true ∧
      (g.identities.get scope = none → g'.identities.get scope = some i) := by
  unfold Gw.claim at h
  split at h
  · rename_i x hx; cases h
    exact ⟨Rows.refl _, rfl, by rw [hx]; rfl, fun hn => by rw [hx] at hn; cases hn⟩
  · rename_i hn
    split at h
    · cases h
      refine ⟨{ Rows.refl g with identities := Kept.put hn }, rfl, ?_, fun _ => ?_⟩
      · show (Table.get (Table.put _ _ _) _).isSome = true
        rw [Table.get_put_same]; rfl
      · exact Table.get_put_same _ _ _
    · cases h

theorem opened_rows {g : Gw} {p scope prev x} (h : g.opened p scope prev = some x) :
    Rows g x.1 ∧ x.1.head.high = g.head.high ∧ x.1.head.acked = g.head.acked ∧
      x.1.leases = g.leases := by
  unfold Gw.opened at h
  split at h
  · cases h; exact ⟨{ Rows.refl g with }, rfl, rfl, rfl⟩
  · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨_, _, l, _, n, _, rfl⟩ := h
    exact ⟨{ Rows.refl g with }, rfl, rfl, rfl⟩

theorem granted_rows {g : Gw} {scope id q l g'} (h : g.granted scope id q l = some g') :
    Rows g g' ∧ g'.head = g.head ∧ g'.leases.get id = some l := by
  simp only [Gw.granted, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
    Option.isNone_iff_eq_none] at h
  obtain ⟨_, _, _, h1, _, _, rfl⟩ := h
  exact ⟨{ Rows.refl g with leases := Kept.put h1 }, rfl, Table.get_put_same _ _ _⟩

theorem lease_rows {o g p i rec req expiry now x}
    (h : Gw.lease o g p i rec req expiry now = some x) :
    Rows g x.1 ∧ x.1.head.high = g.head.high ∧ x.1.head.acked = g.head.acked := by
  simp only [Gw.lease, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
  obtain ⟨_, _, prev, _, _, _, _, _, h⟩ := h
  cases hv : ((basis prev now).roll now).violation i req now with
  | some v =>
    simp only [hv, Option.some.injEq] at h
    subst h; exact ⟨Rows.refl _, rfl, rfl⟩
  | none =>
    simp only [hv, Option.bind_eq_some_iff, Option.some.injEq] at h
    obtain ⟨y, hy, g2, hg2, rfl⟩ := h
    obtain ⟨r1, e1, e2, _⟩ := opened_rows hy
    obtain ⟨r2, e3, _⟩ := granted_rows hg2
    exact ⟨r1.trans r2, by show g2.head.high = _; rw [e3, e1], by show g2.head.acked = _; rw [e3, e2]⟩

theorem classify_rows {o g p r rec now x} (h : Gw.classify o g p r rec now = some x) :
    Rows g x.1 ∧ x.1.head.high = g.head.high ∧ x.1.head.acked = g.head.acked := by
  unfold Gw.classify at h
  split at h
  · simp only [Gw.admitQuota, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
    obtain ⟨i, _, q, _, _, _, _, _, h⟩ := h
    split at h
    · simp only [Option.some.injEq] at h
      subst h; exact ⟨Rows.refl _, rfl, rfl⟩
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨g1, h1, h2⟩ := h
      obtain ⟨r1, e1, _⟩ := claim_rows h1
      obtain ⟨r2, e2, e3⟩ := lease_rows h2
      exact ⟨r1.trans r2, by rw [e2, e1], by rw [e3, e1]⟩
  · simp only [Option.some.injEq] at h
    subst h; exact ⟨Rows.refl _, rfl, rfl⟩

/-- A new admission takes exactly the next sequence, writes vacant permanent rows only, and stays
below the governed pending capacity. -/
theorem admitNew_rows {o g p e r x} (h : Gw.admitNew o g p e r = some x) :
    Rows g x.1 ∧ x.1.head.high = g.head.high + 1 ∧ x.1.head.acked = g.head.acked ∧
      g.head.high - g.head.acked < p.qual.maxPending ∧ g.contexts.get r.context = none ∧
      (x.1.contexts.get r.context).isSome = true ∧
      x.1.admissions.get (g.head.high + 1) = some ⟨r, x.2, e⟩ := by
  simp only [Gw.admitNew, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, decide_eq_true_eq, Bool.and_eq_true, Option.isNone_iff_eq_none] at h
  obtain ⟨_, _, _, hp, n, ⟨_, rfl⟩, y, hy, _, _, _, ⟨h1, h2⟩, rfl⟩ := h
  obtain ⟨r1, e1, e2⟩ := classify_rows hy
  refine ⟨r1.trans { Rows.refl y.1 with
    contexts := Kept.put h1, admissions := Kept.put h2, high := ?_ }, rfl, e2, hp, ?_, ?_, ?_⟩
  · show y.1.head.high ≤ g.head.high + 1; omega
  · cases hc : g.contexts.get r.context with
    | none => rfl
    | some v => have := r1.contexts _ _ hc; rw [h1] at this; cases this
  · show (Table.get (Table.put _ _ _) _).isSome = true
    rw [Table.get_put_same]; rfl
  · exact Table.get_put_same _ _ _

theorem acknowledge_rows {o g p e r d g'} (h : Gw.acknowledge o g p e r d = some (some g')) :
    Rows g g' ∧ g'.head.high = g.head.high ∧ g'.head.acked = g.head.acked + 1 := by
  obtain ⟨h1, h2, _, _, rfl⟩ := acknowledge_spec h
  exact ⟨{ Rows.refl g with acks := Kept.put h2, acked := by show _ ≤ r.seq; omega }, rfl, h1⟩

theorem terminate_rows {o g p e id x g'} (h : Gw.terminate o g p e id x = some (some g')) :
    Rows g g' ∧ g'.head = g.head := by
  obtain ⟨l, q, _, _, h1, _, _, rfl⟩ := terminate_spec h
  exact ⟨{ Rows.refl g with terminals := Kept.put h1 }, rfl⟩

theorem expireOne_rows {o g p e d g'} (h : Gw.expireOne o g p e d = some g') :
    Rows g g' ∧ g'.head.high = g.head.high ∧ g'.head.acked = g.head.acked := by
  simp only [Gw.expireOne, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some] at h
  obtain ⟨_, _, h⟩ := h
  split at h
  · simp only [Option.bind_eq_some_iff, chk_some] at h
    obtain ⟨l, _, _, _, y, hy, rfl⟩ := h
    obtain ⟨r, e⟩ := terminate_rows hy
    exact ⟨r, by rw [e], by rw [e]⟩
  · simp only [Option.bind_eq_some_iff, chk_some, Option.some.injEq] at h
    obtain ⟨_, _, q, _, _, _, rfl⟩ := h
    exact ⟨{ Rows.refl g with }, rfl, rfl⟩

theorem expireAll_rows {o p e} : ∀ {l g g'}, Gw.expireAll o p e g l = some g' →
    Rows g g' ∧ g'.head.high = g.head.high ∧ g'.head.acked = g.head.acked
  | [], g, g', h => by
    simp only [Gw.expireAll, Option.some.injEq] at h
    subst h; exact ⟨Rows.refl _, rfl, rfl⟩
  | d :: t, g, g', h => by
    simp only [Gw.expireAll, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨g1, h1, h2⟩ := h
    obtain ⟨r1, a1, b1⟩ := expireOne_rows h1
    obtain ⟨r2, a2, b2⟩ := expireAll_rows h2
    exact ⟨r1.trans r2, by rw [a2, a1], by rw [b2, b1]⟩

end Iroha.Isi.SorafsMarket.Token.Gateway
