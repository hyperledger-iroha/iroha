import Iroha.Isi.SorafsPin.PinRegisterFacts
import Iroha.Isi.SorafsPin.PinAlias

/-!
# Pin registry invariant: accounting, approval history and automatic orders
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

/-- Content bytes a record still charges. -/
def liveBytes (p : Pin) : Nat := if p.status.label = .retired then 0 else p.bytes

def OrderStatus.notAfter (epoch : Nat) : OrderStatus → Prop
  | .pending => True
  | .completed e | .expired e | .cancelled e => e ≤ epoch

/-- An automatic order matches its pin and closed no later than now. -/
def OrderOk (s : State) (id : OrderId) (o : Order) : Prop :=
  o.status.notAfter s.epoch ∧
  (id.auto = true → ∃ p, s.pins.get o.manifest = some p ∧ autoSound o.manifest p id o = true)

structure Ok (s : State) : Prop where
  pinKeys : s.pins.keys.Nodup
  orderKeys : s.orders.keys.Nodup
  counted : ∀ u, s.globalUsage = some u → u.count = s.pins.length ∧ u.bytes = s.pins.sum liveBytes
  empty : s.globalUsage = none → s.pins = []
  history : ∀ d p, s.pins.get d = some p → p.history = true
  orders : ∀ id o, s.orders.get id = some o → OrderOk s id o

theorem length_put_new {κ α : Type} [DecidableEq κ] (t : Table κ α) (j : κ) (v : α)
    (h : t.get j = none) : (t.put j v).length = t.length + 1 := by
  induction t with
  | nil => simp [Table.put]
  | cons e t ih =>
    obtain ⟨x, u⟩ := e
    by_cases hx : x = j
    · simp [Table.get, hx] at h
    · simp only [Table.get, hx, if_false] at h
      simp [Table.put, hx, ih h]

theorem length_put_old {κ α : Type} [DecidableEq κ] (t : Table κ α) (j : κ) (u v : α)
    (h : t.get j = some u) : (t.put j v).length = t.length := by
  induction t with
  | nil => simp at h
  | cons e t ih =>
    obtain ⟨x, y⟩ := e
    by_cases hx : x = j
    · simp [Table.put, hx]
    · simp only [Table.get, hx, if_false] at h
      simp [Table.put, hx, ih h]

theorem get_closeOrders (t : Table OrderId Order) (d e : Nat) (id : OrderId) :
    (closeOrders t d e).get id =
      (t.get id).map (fun o => if pendingOf d o then closeOrder e o else o) := by
  induction t with
  | nil => rfl
  | cons x t ih =>
    obtain ⟨k, o⟩ := x
    by_cases hk : k = id
    · simp [closeOrders, Table.get, hk]
    · simpa [closeOrders, Table.get, hk] using ih

theorem keys_closeOrders (t : Table OrderId Order) (d e : Nat) :
    (closeOrders t d e).keys = t.keys := by
  simp [closeOrders, Table.keys, List.map_map, Function.comp_def]

/-- The invariant implies the guard every placement evaluates, so placement is never blocked by a
corrupt automatic order. -/
theorem Ok.autoOrders {s : State} (ok : Ok s) : autoOrdersOk s = true := by
  unfold autoOrdersOk
  rw [List.all_eq_true]
  intro e he
  have hg := Table.get_of_mem ok.orderKeys (j := e.1) (v := e.2) he
  obtain ⟨_, h⟩ := ok.orders e.1 e.2 hg
  by_cases ha : e.1.auto = true
  · obtain ⟨p, hp, hs⟩ := h ha
    simp [hp, hs]
  · simp [ha]

/-- Two pins that agree on what `autoSound` reads. -/
structure SameShape (p q : Pin) : Prop where
  bytes : q.bytes = p.bytes
  replicas : q.replicas = p.replicas
  cid : q.cid = p.cid
  approved : q.approved = p.approved
  retention : q.retention = p.retention
  profile : q.profile = p.profile

theorem autoSound_transfer {d : Nat} {p q : Pin} {id : OrderId} {o o' : Order}
    (hs : autoSound d p id o = true) (h : SameShape p q) (hh : q.history = true)
    (ho : ∃ st, o' = { o with status := st }) (hl : lifecycleOk q o'.status = true) :
    autoSound d q id o' = true := by
  obtain ⟨st, rfl⟩ := ho
  simp only [autoSound, h.bytes, h.replicas, h.cid, h.approved, h.retention, h.profile,
    Bool.and_eq_true] at hs ⊢
  simp only [hs, hh, hl, and_self]

theorem register_usage {s : State} {a : AccountId} {d : Nat} {par : Option Nat} {bytes : Nat}
    {l : Label} {g u : Usage} {c : Lineage} {up : Option (Nat × Lineage)}
    (h : admission s a d par bytes l = some (g, u, c, up)) : chargedGlobal s bytes = some g := by
  simp only [admission, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨x, hx, h⟩ := h
  split at h
  · simp only [Option.bind_eq_some_iff] at h
    obtain ⟨v, _, h⟩ := h
    split at h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨y, _, h⟩ := h
      split at h
      · simp only [Option.some.injEq, Prod.mk.injEq] at h; rw [hx, h.1]
      · cases h
    · cases h
  · cases h

theorem chargedGlobal_some {s : State} {bytes : Nat} {g : Usage} (ok : Ok s)
    (h : chargedGlobal s bytes = some g) :
    g.count = s.pins.length + 1 ∧ g.bytes = s.pins.sum liveBytes + bytes := by
  unfold chargedGlobal at h
  cases hg : s.globalUsage with
  | some u =>
    rw [hg] at h
    obtain ⟨h1, h2⟩ := ok.counted u hg
    rw [Usage.charge_some h]; exact ⟨by simp [h1], by simp [h2]⟩
  | none =>
    rw [hg] at h
    have he := ok.empty hg
    simp only [he, List.isEmpty_nil, if_true] at h
    rw [Usage.charge_some h]; simp [he, Table.sum]

theorem newPin_history {s : State} {a : AccountId} {m : Manifest} {b : Option Binding}
    {par : Option Nat} {f : Option Fee} (h : s.epoch < m.retention) :
    ({ newPin s a m b par with fee := f } : Pin).history = true := by
  unfold newPin Pin.history
  cases s.cfg.requireCouncil <;> simp [h]

theorem Register.preserves {env a m b parent digest encodes} {w w' : World State}
    (h : (Register.exec env a m b parent digest encodes).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := by
  obtain ⟨p, l, g, _, rfl⟩ := (Register.exec_ok_iff ..).1 h
  obtain ⟨h1, h2⟩ := chargedGlobal_some ok (register_usage g.admitted)
  have hord : ∀ o, p.order = some o → w.fam.orders.get (autoId m.digest) = none ∧
      autoSound m.digest (newPin w.fam a m b parent) (autoId m.digest) o = true ∧
      o.manifest = m.digest ∧ o.status = .pending := by
    intro o ho
    have := g.ordered
    unfold orderPlan at this
    split at this
    · rw [ho] at this; simp at this
    · rw [ho] at this
      simp only [Option.map_eq_some_iff, Option.some.injEq] at this
      obtain ⟨x, hx, rfl⟩ := this
      exact autoOrder_sound hx
  refine ⟨Table.nodup_put ok.pinKeys _ _, ?_, ?_, ?_, ?_, ?_⟩
  · show (match p.order with | some o => w.fam.orders.put (autoId m.digest) o | none => w.fam.orders).keys.Nodup
    cases p.order with
    | none => exact ok.orderKeys
    | some o => exact Table.nodup_put ok.orderKeys _ _
  · intro u hu
    simp only [registered, Option.some.injEq] at hu
    subst hu
    simp only [registered]
    rw [length_put_new _ _ _ g.fresh, Table.sum_put_new _ _ _ _ g.fresh]
    refine ⟨h1, ?_⟩
    rw [h2]
    simp only [newPin, liveBytes]
    cases w.fam.cfg.requireCouncil <;> simp [Status.label]
  · intro hn; simp [registered] at hn
  · intro d q hq
    simp only [registered, Table.get_put] at hq
    split at hq
    · cases hq; exact newPin_history g.retention
    · exact ok.history d q hq
  · intro id o ho
    have old : ∀ id o, w.fam.orders.get id = some o →
        OrderOk (registered w.fam a m b parent p) id o := by
      intro id o ho
      obtain ⟨hn, hk⟩ := ok.orders id o ho
      refine ⟨hn, fun ha => ?_⟩
      obtain ⟨q, hq, hs⟩ := hk ha
      refine ⟨q, ?_, hs⟩
      have : ¬ m.digest = o.manifest := fun he => by rw [← he, g.fresh] at hq; cases hq
      simp [registered, this, hq]
    cases hp : p.order with
    | none =>
      simp only [registered, hp] at ho
      exact old id o ho
    | some x =>
      simp only [registered, hp, Table.get_put] at ho
      split at ho
      · rename_i hid
        cases ho
        obtain ⟨_, hs, hm, hst⟩ := hord o hp
        refine ⟨by rw [hst]; trivial, fun _ => ⟨_, by rw [hm]; simp [registered]; rfl, ?_⟩⟩
        rw [← hid, hm]
        refine autoSound_transfer hs ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩ (newPin_history g.retention) ⟨o.status, rfl⟩ ?_
        simp only [autoSound, Bool.and_eq_true] at hs
        exact hs.1.1.1.1.2
      · exact old id o ho

end Iroha.Isi.SorafsPin.Pin
