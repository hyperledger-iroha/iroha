import Iroha.Isi.SorafsPin.PinPreserves

/-!
# The pin registry over every reachable state
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

/-- One instruction of the family, or a permitted write of another family. -/
inductive Step (env : Env) : World State → World State → Prop
  | register {a m b parent dg enc w w'}
      (h : (Register.exec env a m b parent dg enc).run w = .ok ((), w')) : Step env w w'
  | approve {a d e c od enc w w'}
      (h : (Approve.exec a d e c od enc).run w = .ok ((), w')) : Step env w w'
  | retire {a d r w w'} (h : (Retire.exec env a d r).run w = .ok ((), w')) : Step env w w'
  | bind {a d b x y w w'} (h : (BindAlias.exec a d b x y).run w = .ok ((), w')) : Step env w w'
  | publication {a x w w'} (h : (Publication.exec a x).run w = .ok ((), w')) : Step env w w'
  /-- A pending order completes or expires now. -/
  | order {w : World State} {id o st} (h : w.fam.orders.get id = some o) (hp : o.status = .pending)
      (hs : st = .completed w.fam.epoch ∨ st = .expired w.fam.epoch) :
      Step env w { w with fam := { w.fam with orders := w.fam.orders.put id { o with status := st } } }
  /-- A manually issued order is added or revised. -/
  | manual {w : World State} {id o} (h : id.auto = false) (hn : o.status.notAfter w.fam.epoch) :
      Step env w { w with fam := { w.fam with orders := w.fam.orders.put id o } }
  /-- The next block, or any write outside the pin tables. -/
  | other {w w' : World State} (h1 : w'.fam.pins = w.fam.pins) (h2 : w'.fam.orders = w.fam.orders)
      (h3 : w'.fam.globalUsage = w.fam.globalUsage) (h4 : w'.fam.cfg = w.fam.cfg)
      (h5 : w.fam.epoch ≤ w'.fam.epoch) : Step env w w'

theorem notAfter_mono {o : OrderStatus} {e e' : Nat} (h : o.notAfter e) (he : e ≤ e') :
    o.notAfter e' := by
  cases o <;> simp only [OrderStatus.notAfter] at h ⊢ <;> omega

theorem order_preserves {s : State} (ok : Ok s) {id : OrderId} {o : Order} {st : OrderStatus}
    (h : s.orders.get id = some o) (hp : o.status = .pending)
    (hs : st = .completed s.epoch ∨ st = .expired s.epoch) :
    Ok { s with orders := s.orders.put id { o with status := st } } := by
  refine ⟨ok.pinKeys, Table.nodup_put ok.orderKeys _ _, ok.counted, ok.empty, ok.history, ?_⟩
  intro j x hx
  simp only [Table.get_put] at hx
  split at hx
  · rename_i hj
    cases hx
    obtain ⟨_, hk⟩ := ok.orders id o h
    refine ⟨by rcases hs with rfl | rfl <;> exact Nat.le_refl _, fun ha => ?_⟩
    obtain ⟨p, hp', hso⟩ := hk (by rw [hj]; exact ha)
    refine ⟨p, hp', ?_⟩
    rw [← hj]
    obtain ⟨hl, hh, _⟩ := autoSound_lifecycle hso
    refine autoSound_transfer hso ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩ hh ⟨st, rfl⟩ ?_
    rw [hp] at hl
    cases hst : p.status <;> simp [lifecycleOk, hst] at hl
    rcases hs with rfl | rfl <;> simp [lifecycleOk, hst]
  · exact ok.orders j x hx

theorem manual_preserves {s : State} (ok : Ok s) {id : OrderId} {o : Order}
    (h : id.auto = false) (hn : o.status.notAfter s.epoch) :
    Ok { s with orders := s.orders.put id o } := by
  refine ⟨ok.pinKeys, Table.nodup_put ok.orderKeys _ _, ok.counted, ok.empty, ok.history, ?_⟩
  intro j x hx
  simp only [Table.get_put] at hx
  split at hx
  · rename_i hj; cases hx
    exact ⟨hn, fun ha => by rw [← hj, h] at ha; cases ha⟩
  · exact ok.orders j x hx

theorem Step.preserves {env} {w w' : World State} (h : Step env w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | register h => exact Register.preserves h ok
  | approve h => exact Approve.preserves h ok
  | retire h => exact Retire.preserves h ok
  | bind h => exact BindAlias.preserves h ok
  | publication h => rw [Publication.readonly h]; exact ok
  | order h hp hs => exact order_preserves ok h hp hs
  | manual h hn => exact manual_preserves ok h hn
  | other h1 h2 h3 h4 h5 =>
    refine ⟨h1 ▸ ok.pinKeys, h2 ▸ ok.orderKeys, ?_, ?_, ?_, ?_⟩
    · rw [h3, h1]; exact ok.counted
    · rw [h3, h1]; exact ok.empty
    · rw [h1]; exact ok.history
    · intro id o ho
      rw [h2] at ho
      obtain ⟨hn, hk⟩ := ok.orders id o ho
      exact ⟨notAfter_mono hn h5, by rw [h1]; exact hk⟩

inductive Reachable (env : Env) (init : World State) : World State → Prop
  | refl : Reachable env init init
  | step {w w'} : Reachable env init w → Step env w w' → Reachable env init w'

theorem Reachable.ok {env} {init w : World State} (hi : Ok init.fam) (h : Reachable env init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- Placement can always read the automatic order table. -/
theorem Reachable.autoOrders {env} {init w : World State} (hi : Ok init.fam)
    (h : Reachable env init w) : autoOrdersOk w.fam = true := (h.ok hi).autoOrders

def rank : Label → Nat
  | .pending => 0
  | .approved => 1
  | .retired => 2

/-- What no instruction changes about a registered manifest, and the direction of its status. -/
structure Later (p q : Pin) : Prop where
  submitter : q.submitter = p.submitter
  cid : q.cid = p.cid
  bytes : q.bytes = p.bytes
  replicas : q.replicas = p.replicas
  retention : q.retention = p.retention
  submitted : q.submitted = p.submitted
  fee : q.fee = p.fee
  successorOf : q.successorOf = p.successorOf
  monotone : rank p.status.label ≤ rank q.status.label
  final : p.status.label = .retired → q = p

theorem Later.refl (p : Pin) : Later p p :=
  ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, fun _ => rfl⟩

theorem Later.trans {p q r : Pin} (h : Later p q) (g : Later q r) : Later p r :=
  ⟨g.1.trans h.1, g.2.trans h.2, g.3.trans h.3, g.4.trans h.4, g.5.trans h.5, g.6.trans h.6,
    g.7.trans h.7, g.8.trans h.8, Nat.le_trans h.9 g.9, fun hp => by
      have := h.final hp; subst this; exact g.final hp⟩

theorem later_put {s : Table Nat Pin} {d : Nat} {p q : Pin} (hp : s.get d = some p)
    (h : Later p q) {j : Nat} {x : Pin} (hx : s.get j = some x) :
    ∃ y, (s.put d q).get j = some y ∧ Later x y := by
  by_cases hj : d = j
  · subst hj; rw [hp] at hx; cases hx; exact ⟨q, by simp, h⟩
  · exact ⟨x, by simp [hj, hx], Later.refl x⟩

theorem Step.later {env} {w w' : World State} (h : Step env w w') {j : Nat} {x : Pin}
    (hx : w.fam.pins.get j = some x) : ∃ y, w'.fam.pins.get j = some y ∧ Later x y := by
  cases h with
  | register h =>
    obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
    refine ⟨x, ?_, Later.refl x⟩
    show (w.fam.pins.put _ _).get j = some x
    rw [Table.get_put]
    split
    · rename_i hj; rw [← hj, g.fresh] at hx; cases hx
    · exact hx
  | approve h =>
    obtain ⟨p0, _, hp0, _, hst, _⟩ := Approve.monotone h
    obtain ⟨p, dg, o, g, rfl⟩ := (Approve.exec_ok_iff ..).1 h
    have := g.stored
    rw [hp0] at this; cases this
    refine later_put (q := approvePin p0 w.fam.epoch dg) hp0 ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, ?_, fun hr => ?_⟩ hx
    · rcases hst with hst | hst <;> simp [hst, approvePin, Status.label, rank]
    · rcases hst with hst | hst <;> simp [hst, Status.label] at hr
  | retire h =>
    obtain ⟨p, c, hc | ⟨g, t, f, rfl⟩⟩ := (Retire.exec_ok_iff ..).1 h
    · obtain ⟨_, _, rfl⟩ := hc; exact ⟨x, hx, Later.refl x⟩
    · obtain ⟨m, rfl⟩ := refreshed_eq f.result
      refine later_put (q := retirePin p w.fam.epoch _) c.stored ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, ?_, fun hr => absurd hr f.live⟩ hx
      cases p.status <;> simp [retirePin, Status.label, rank]
  | bind h =>
    obtain ⟨_, p, e, g, rfl⟩ := (BindAlias.exec_ok_iff ..).1 h
    refine later_put (q := { p with alias := some _ }) g.stored
      ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, fun hr => ?_⟩ hx
    simp [g.approved, Status.label] at hr
  | publication h => rw [Publication.readonly h]; exact ⟨x, hx, Later.refl x⟩
  | order _ _ _ => exact ⟨x, hx, Later.refl x⟩
  | manual _ _ => exact ⟨x, hx, Later.refl x⟩
  | other h1 _ _ _ _ => exact ⟨x, h1 ▸ hx, Later.refl x⟩

/-- A registered manifest keeps its payer, size, retention and fee for ever; its status only moves
forward, and a retired record never changes again. -/
theorem Reachable.later {env} {init w : World State} (h : Reachable env init w) {j : Nat} {x : Pin}
    (hx : init.fam.pins.get j = some x) : ∃ y, w.fam.pins.get j = some y ∧ Later x y := by
  induction h with
  | refl => exact ⟨x, hx, Later.refl x⟩
  | step _ hs ih =>
    obtain ⟨y, hy, h1⟩ := ih
    obtain ⟨z, hz, h2⟩ := hs.later hy
    exact ⟨z, hz, h1.trans h2⟩

end Iroha.Isi.SorafsPin.Pin
