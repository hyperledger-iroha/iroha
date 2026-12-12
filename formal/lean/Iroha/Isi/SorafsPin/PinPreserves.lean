import Iroha.Isi.SorafsPin.PinInvariant

/-!
# Approval, retirement and alias binding preserve the pin registry invariant
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

theorem autoSound_lifecycle {d p id o} (h : autoSound d p id o = true) :
    lifecycleOk p o.status = true ∧ p.history = true ∧ p.approved = some o.issued := by
  simp only [autoSound, Bool.and_eq_true, beq_iff_eq] at h
  exact ⟨h.1.1.1.1.2, h.1.1.1.1.1.1.1.1.1.1.1.1.1.2, h.1.1.1.1.1.2⟩

/-- Replacing the pin stored under `d` keeps every order sound if the orders of `d` stay sound. -/
theorem orders_put {s t : State} {d : Nat} {p q : Pin} (hp : s.pins.get d = some p)
    (ht : t.pins = s.pins.put d q) (he : t.epoch = s.epoch) {id : OrderId} {o : Order}
    (ok : OrderOk s id o)
    (hd : o.manifest = d → id.auto = true → autoSound d p id o = true → autoSound d q id o = true) :
    OrderOk t id o := by
  obtain ⟨hn, hk⟩ := ok
  refine ⟨he ▸ hn, fun ha => ?_⟩
  obtain ⟨x, hx, hs⟩ := hk ha
  by_cases hm : d = o.manifest
  · subst hm
    rw [hp] at hx; cases hx
    exact ⟨q, by simp [ht], hd rfl ha hs⟩
  · exact ⟨x, by simp [ht, hm, hx], hs⟩

theorem Approve.preserves {a d e claimed od enc} {w w' : World State}
    (h : (Approve.exec a d e claimed od enc).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨p0, _, hp0, _, hst, _⟩ := Approve.monotone h
  obtain ⟨p, dg, o, g, rfl⟩ := (Approve.exec_ok_iff ..).1 h
  have := g.stored
  rw [hp0] at this; cases this
  have hnew : (approvePin p0 w.fam.epoch dg).history = true := by
    simp [approvePin, Pin.history, g.after, g.before]
  have hord : ∀ x, o = some x → w.fam.orders.get (autoId d) = none ∧
      autoSound d (approvePin p0 w.fam.epoch dg) (autoId d) x = true ∧ x.manifest = d ∧
      x.status = .pending := by
    intro x hx
    have := g.order
    unfold approvalOrder at this
    split at this
    · rw [hx] at this
      simp only [Option.map_eq_some_iff, Option.some.injEq] at this
      obtain ⟨y, hy, rfl⟩ := this
      exact autoOrder_sound hy
    · rw [hx] at this; simp at this
  have old : ∀ id x, w.fam.orders.get id = some x →
      OrderOk (approvedState w.fam a d p0 (approvePin p0 w.fam.epoch dg) o) id x := by
    intro id x hx
    refine orders_put (t := approvedState w.fam a d p0 (approvePin p0 w.fam.epoch dg) o)
      (q := approvePin p0 w.fam.epoch dg) hp0 rfl rfl (ok.orders id x hx)
      (fun _ _ hs => ?_)
    obtain ⟨hl, hh, hi⟩ := autoSound_lifecycle hs
    rcases hst with hst | hst
    · simp [lifecycleOk, hst] at hl
    · have hap : p0.approved = some w.fam.epoch := by
        simp [Pin.history, hst] at hh; exact hh.1.1.1
      refine autoSound_transfer hs ⟨rfl, rfl, rfl, by rw [hap]; rfl, rfl, rfl⟩ hnew ⟨x.status, rfl⟩ ?_
      revert hl
      cases x.status <;> simp [lifecycleOk, hst, approvePin]
  refine ⟨Table.nodup_put ok.pinKeys _ _, ?_, ?_, ?_, ?_, ?_⟩
  · show (match o with | some x => w.fam.orders.put (autoId d) x | none => w.fam.orders).keys.Nodup
    cases o with
    | none => exact ok.orderKeys
    | some x => exact Table.nodup_put ok.orderKeys _ _
  · intro u hu
    obtain ⟨h1, h2⟩ := ok.counted u hu
    simp only [approvedState]
    rw [length_put_old _ _ _ _ hp0]
    refine ⟨h1, ?_⟩
    have := Table.sum_put_old liveBytes w.fam.pins d p0 (approvePin p0 w.fam.epoch dg) hp0
    have hb : liveBytes p0 = liveBytes (approvePin p0 w.fam.epoch dg) := by
      rcases hst with hst | hst <;> simp [liveBytes, hst, approvePin, Status.label]
    omega
  · intro hn
    have := ok.empty hn
    rw [this] at hp0; simp at hp0
  · intro j q hq
    simp only [approvedState, Table.get_put] at hq
    split at hq
    · cases hq; exact hnew
    · exact ok.history j q hq
  · intro id x hx
    cases o with
    | none => exact old id x hx
    | some y =>
      simp only [approvedState, Table.get_put] at hx
      split at hx
      · rename_i hid
        cases hx
        obtain ⟨_, hs, hm, hs'⟩ := hord x rfl
        exact ⟨by rw [hs']; trivial, fun _ => ⟨_, by rw [hm]; simp [approvedState]; rfl,
          by rw [← hid, hm]; exact hs⟩⟩
      · exact old id x hx

theorem retire_history {p : Pin} {epoch : Nat} {r : Option Reason} (h : p.history = true)
    (h1 : p.submitted ≤ epoch) (h2 : p.status.notAfter epoch = true)
    (h3 : p.status.label ≠ .retired) : (retirePin p epoch r).history = true := by
  unfold Pin.history at h
  cases hs : p.status with
  | pending =>
    rw [hs] at h; simp at h
    simp [retirePin, Pin.history, h1, h.1.1, h.1.2]
  | approved e =>
    rw [hs] at h h2; simp [Status.notAfter] at h h2
    simp [retirePin, Pin.history, h1, h.1.1.1, h.1.1.2, h.1.2, h2]
  | retired e => rw [hs] at h3; exact absurd rfl h3

theorem retire_lifecycle {p : Pin} {epoch : Nat} {r : Option Reason} {o : Order} {d : Nat}
    (hm : o.manifest = d) (hn : o.status.notAfter epoch)
    (hl : lifecycleOk p o.status = true) (hlive : p.status.label ≠ .retired)
    (hpr : ∀ c, o.status = .completed c → p.retention ≤ epoch) :
    lifecycleOk (retirePin p epoch r)
      (if pendingOf d o then closeOrder epoch o else o).status = true := by
  cases hs : o.status with
  | pending =>
    have : pendingOf d o = true := by simp [pendingOf, hm, hs]
    simp only [this, if_true, closeOrder]
    split <;> simp [lifecycleOk, retirePin]
  | completed c =>
    have : pendingOf d o = false := by simp [pendingOf, hs]
    have hp := hpr c hs
    rw [hs] at hn
    simp only [this, Bool.false_eq_true, if_false, hs]
    simp [lifecycleOk, retirePin, hp]; exact hn
  | expired c =>
    have : pendingOf d o = false := by simp [pendingOf, hs]
    rw [hs] at hn
    simp only [this, Bool.false_eq_true, if_false, hs]
    simp [lifecycleOk, retirePin]; exact hn
  | cancelled c =>
    rw [hs] at hl
    cases hst : p.status <;> simp [lifecycleOk, hst, Status.label] at hl hlive

theorem Retire.preserves {env a d r} {w w' : World State}
    (h : (Retire.exec env a d r).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨p, c, hc | ⟨g, t, f, rfl⟩⟩ := (Retire.exec_ok_iff ..).1 h
  · obtain ⟨_, _, rfl⟩ := hc; exact ok
  obtain ⟨mus, rfl⟩ := refreshed_eq f.result
  have hp := c.stored
  have hrel := f.released
  simp only [release, Option.bind_eq_bind, Option.bind_eq_some_iff] at hrel
  obtain ⟨g1, ⟨u0, hu0, hg1⟩, u1, _, hrel⟩ := hrel
  have hg : g.1 = g1 := by
    split at hrel
    · cases hrel; rfl
    · cases hrel
  obtain ⟨hu, hle⟩ := Usage.release_some hg1
  have hhist := retire_history (r := r) (ok.history d p hp) c.after c.notAfter f.live
  refine ⟨Table.nodup_put ok.pinKeys _ _, ?_, ?_, ?_, ?_, ?_⟩
  · show (closeOrders w.fam.orders d w.fam.epoch).keys.Nodup
    rw [keys_closeOrders]; exact ok.orderKeys
  · intro u hx
    simp only [retiredState, Option.some.injEq] at hx
    obtain ⟨h1, h2⟩ := ok.counted u0 hu0
    subst hx
    simp only [retiredState]
    rw [length_put_old _ _ _ _ hp, hg, hu]
    refine ⟨h1, ?_⟩
    have := Table.sum_put_old liveBytes w.fam.pins d p (retirePin p w.fam.epoch r) hp
    have hb : liveBytes p = p.bytes := by simp [liveBytes, f.live]
    have hb' : liveBytes (retirePin p w.fam.epoch r) = 0 := by simp [liveBytes, retirePin, Status.label]
    show u0.bytes - p.bytes = _
    omega
  · intro hn; simp [retiredState] at hn
  · intro j q hq
    simp only [retiredState, Table.get_put] at hq
    split at hq
    · cases hq; exact hhist
    · exact ok.history j q hq
  · intro id x hx
    simp only [retiredState, get_closeOrders, Option.map_eq_some_iff] at hx
    obtain ⟨y, hy, rfl⟩ := hx
    obtain ⟨hn, hk⟩ := ok.orders id y hy
    have hman : (if pendingOf d y then closeOrder w.fam.epoch y else y).manifest = y.manifest := by
      split <;> rfl
    refine ⟨?_, fun ha => ?_⟩
    · show OrderStatus.notAfter w.fam.epoch _
      split
      · unfold closeOrder; dsimp only; split <;> exact Nat.le_refl _
      · exact hn
    · obtain ⟨q, hq, hs⟩ := hk ha
      rw [hman]
      by_cases hm : d = y.manifest
      · have hpq : q = p := by rw [← hm, hp] at hq; exact (Option.some.inj hq).symm
        subst hpq
        obtain ⟨hl, _, _⟩ := autoSound_lifecycle hs
        have hid : id = autoId d := by
          simp only [autoSound, Bool.and_eq_true, decide_eq_true_eq] at hs
          rw [hs.1.1.1.1.1.1.1.1.1.1.2, hm]
        refine ⟨retirePin q w.fam.epoch r, by simp [retiredState, hm], ?_⟩
        refine autoSound_transfer hs ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩ hhist ?_ ?_
        · split
          · exact ⟨_, rfl⟩
          · exact ⟨y.status, rfl⟩
        · refine retire_lifecycle hm.symm hn hl f.live (fun k hc => ?_)
          have hd : delivered w.fam d = true := by
            rw [hid] at hy
            unfold delivered
            rw [hy]; simp [hc, hm]
          have := f.promise
          simp [hd] at this; exact this
      · have hnp : pendingOf d y = false := by simp [pendingOf, Ne.symm hm]
        refine ⟨q, by simp [retiredState, hm, hq], ?_⟩
        simp [hnp]; exact hs

theorem BindAlias.preserves {a d b bound expiry} {w w' : World State}
    (h : (BindAlias.exec a d b bound expiry).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨_, p, e, g, rfl⟩ := (BindAlias.exec_ok_iff ..).1 h
  have hp := g.stored
  refine ⟨Table.nodup_put ok.pinKeys _ _, ok.orderKeys, ?_, ?_, ?_, ?_⟩
  · intro u hu
    obtain ⟨h1, h2⟩ := ok.counted u hu
    simp only [boundState]
    rw [length_put_old _ _ _ _ hp]
    refine ⟨h1, ?_⟩
    have := Table.sum_put_old liveBytes w.fam.pins d p { p with alias := some b } hp
    have hb : liveBytes p = liveBytes { p with alias := some b } := rfl
    omega
  · intro hn
    have := ok.empty hn
    rw [this] at hp; simp at hp
  · intro j q hq
    simp only [boundState, Table.get_put] at hq
    split at hq
    · cases hq; exact ok.history d p hp
    · exact ok.history j q hq
  · intro id x hx
    exact orders_put (t := boundState w.fam a d p b bound expiry) (q := { p with alias := some b })
      hp rfl rfl (ok.orders id x hx)
      (fun _ _ hs => autoSound_transfer hs ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩ (ok.history d p hp) ⟨x.status, rfl⟩
        (autoSound_lifecycle hs).1)

end Iroha.Isi.SorafsPin.Pin
