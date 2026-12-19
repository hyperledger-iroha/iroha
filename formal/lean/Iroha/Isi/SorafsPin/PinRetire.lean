import Iroha.Isi.SorafsPin.PinApprove

/-!
# Pin retirement

`RetirePinManifest`, also run by the block-start expiry sweep with the submitter as authority. The
Musubi projection check and refresh are opaque (`Env`).
-/

namespace Iroha.Isi.SorafsPin.Pin
open Pricing

structure Reason where
  id : Nat
  /-- Nonempty, bounded, trimmed and control-free. -/
  ok : Bool

/-- The active Musubi location backed by the pin. -/
def activeLocation (s : State) (d : Nat) : Option Nat :=
  (s.musubiByPin d).bind (fun r => if r.2 then some r.1 else none)

def pendingOf (d : Nat) (o : Order) : Bool := o.manifest == d && decide (o.status = .pending)

/-- Status a pending order receives when its manifest retires. -/
def closeOrder (epoch : Nat) (o : Order) : Order :=
  { o with status := if epoch ≤ o.deadline then .cancelled epoch else .expired epoch }

def closeOrders (t : Table OrderId Order) (d epoch : Nat) : Table OrderId Order :=
  t.map (fun e => (e.1, if pendingOf d e.2 then closeOrder epoch e.2 else e.2))

/-- The automatic order already delivered its replicas. -/
def delivered (s : State) (d : Nat) : Bool :=
  (s.orders.get (autoId d)).any (fun o => o.manifest == d &&
    (match o.status with | .completed _ => true | _ => false))

/-- `prepare_pin_retirement_accounting`: released global and authority usage. -/
def release (s : State) (d : Nat) (p : Pin) (epoch : Nat) : Option (Usage × Usage) := do
  let g ← s.globalUsage.bind (·.release p.bytes)
  let u ← (s.usage p.submitter).bind (·.release p.bytes)
  if (s.lineage d).isSome ∧ transitionOk s d p.status (.retired epoch) = true ∧
      (∀ q, p.successorOf = some q → ∃ l, s.lineage q = some l ∧ l.successors ≠ 0) then
    some (g, u)
  else none

def retirePin (p : Pin) (epoch : Nat) (r : Option Reason) : Pin :=
  { p with status := .retired epoch, reason := r.map Reason.id }

/-- Everything written before the Musubi refresh. -/
def retiredState (s : State) (d : Nat) (p : Pin) (r : Option Reason) (g u : Usage) : State :=
  { s with
    orders := closeOrders s.orders d s.epoch
    aliases := match p.alias with
      | some b => dropAlias s.aliases b.name d
      | none => s.aliases
    pins := s.pins.put d (retirePin p s.epoch r)
    globalUsage := some g
    usage := upd s.usage p.submitter (some u)
    expiry := fun e x => if e = p.retention ∧ x = d then false else s.expiry e x
    marker := transitionMarkers s d p.status (.retired s.epoch) }

/-- Refresh the projection of the pin's active location. -/
def refreshed (env : Env) (s : State) : Option Nat → Option State
  | none => some s
  | some loc => (env.refresh s loc).map (fun m => { s with musubi := m })

def Status.notAfter (epoch : Nat) : Status → Bool
  | .approved e => decide (e ≤ epoch)
  | _ => true

/-- `RetirePinManifest`. -/
def Retire.exec (env : Env) (a : AccountId) (d : Nat) (r : Option Reason) : Prog State Unit := do
  let w ← view
  let s := w.fam
  let p ← expect (s.pins.get d) .notFound
  require (p.submitter == a) .unauthorized
  require (decide (p.submitted ≤ s.epoch)) .policy
  require (p.status.notAfter s.epoch) .policy
  require (r.all Reason.ok) .malformed
  if p.status = .retired s.epoch ∧ p.reason = r.map Reason.id then pure () else do
    require (decide (p.status.label ≠ .retired)) .policy
    require (!(decide (s.epoch < p.retention) && delivered s d)) .policy
    let g ← expect (release s d p s.epoch) .policy
    require ((activeLocation s d).all (env.mayInvalidate s)) .policy
    require (s.orders.all (fun e => !pendingOf d e.2 || decide (e.2.issued ≤ s.epoch))) .policy
    let t ← expect (refreshed env (retiredState s d p r g.1 g.2) (activeLocation s d)) .policy
    setFam t

structure Retire.Common (s : State) (a : AccountId) (d : Nat) (r : Option Reason) (p : Pin) :
    Prop where
  stored : s.pins.get d = some p
  owner : p.submitter = a
  after : p.submitted ≤ s.epoch
  notAfter : p.status.notAfter s.epoch = true
  reason : r.all Reason.ok = true

structure Retire.Fresh (env : Env) (s : State) (d : Nat) (r : Option Reason) (p : Pin)
    (g : Usage × Usage) (t : State) : Prop where
  live : p.status.label ≠ .retired
  promise : (decide (s.epoch < p.retention) && delivered s d) = false
  released : release s d p s.epoch = some g
  musubi : (activeLocation s d).all (env.mayInvalidate s) = true
  issued : (s.orders.all fun e => !pendingOf d e.2 || decide (e.2.issued ≤ s.epoch)) = true
  result : refreshed env (retiredState s d p r g.1 g.2) (activeLocation s d) = some t

theorem Retire.exec_ok_iff (env : Env) (a : AccountId) (d : Nat) (r : Option Reason)
    (w w' : World State) :
    (Retire.exec env a d r).run w = .ok ((), w') ↔
      ∃ p, Retire.Common w.fam a d r p ∧
        ((p.status = .retired w.fam.epoch ∧ p.reason = r.map Reason.id ∧ w' = w) ∨
         (∃ g t, Retire.Fresh env w.fam d r p g t ∧ w' = { w with fam := t })) := by
  isi_ok [Retire.exec, ite_ok_iff]
  constructor
  · rintro ⟨p, h1, h2, h3, h4, h5, h⟩
    refine ⟨p, ⟨h1, h2, h3, h4, h5⟩, ?_⟩
    rcases h with ⟨h6, h7, h8⟩ | ⟨_, h6, h7, g, h8, h9, h10, t, h11, h12⟩
    · exact Or.inl ⟨h6, h7, h8⟩
    · exact Or.inr ⟨g, t, ⟨h6, h7, h8, h9, h10, h11⟩, h12⟩
  · rintro ⟨p, ⟨h1, h2, h3, h4, h5⟩, h⟩
    refine ⟨p, h1, h2, h3, h4, h5, ?_⟩
    rcases h with ⟨h6, h7, h8⟩ | ⟨g, t, ⟨h6, h7, h8, h9, h10, h11⟩, h12⟩
    · exact Or.inl ⟨h6, h7, h8⟩
    · refine Or.inr ⟨fun hc => h6 (by rw [hc.1]; rfl), h6, h7, g, h8, h9, h10, t, h11, h12⟩

theorem Retire.exec_within (env : Env) (a : AccountId) (d : Nat) (r : Option Reason) :
    (Retire.exec env a d r).Within Effects.tables := by
  unfold Retire.exec; effects

variable {env : Env} {a : AccountId} {d : Nat} {r : Option Reason} {w w' : World State}

/-- Only the submitter retires a manifest. -/
theorem Retire.authority (h : (Retire.exec env a d r).run w = .ok ((), w')) :
    ∃ p, w.fam.pins.get d = some p ∧ p.submitter = a := by
  obtain ⟨p, c, _⟩ := (Retire.exec_ok_iff ..).1 h
  exact ⟨p, c.stored, c.owner⟩

/-- A refreshed retirement differs from `retiredState` only in the Musubi projection. -/
theorem refreshed_eq {s t : State} {loc : Option Nat} (h : refreshed env s loc = some t) :
    ∃ m, t = { s with musubi := m } := by
  cases loc with
  | none => cases h; exact ⟨s.musubi, rfl⟩
  | some l =>
    simp only [refreshed, Option.map_eq_some_iff] at h
    obtain ⟨m, _, rfl⟩ := h
    exact ⟨m, rfl⟩

/-- After success the manifest is retired at this second, and an earlier retirement is unchanged. -/
theorem Retire.final (h : (Retire.exec env a d r).run w = .ok ((), w')) :
    ∃ p, w'.fam.pins.get d = some p ∧ p.status = .retired w.fam.epoch := by
  obtain ⟨p, c, hc | ⟨g, t, f, rfl⟩⟩ := (Retire.exec_ok_iff ..).1 h
  · obtain ⟨h1, _, rfl⟩ := hc; exact ⟨p, c.stored, h1⟩
  · obtain ⟨m, rfl⟩ := refreshed_eq f.result
    exact ⟨retirePin p w.fam.epoch r, by simp [retiredState], rfl⟩

/-- A retirement recorded at another second cannot be replayed or rewritten. -/
theorem Retire.no_replay {p : Pin} {x : Nat} (hp : w.fam.pins.get d = some p)
    (hs : p.status = .retired x) (hx : x ≠ w.fam.epoch) :
    ¬ ∃ v, (Retire.exec env a d r).run w = .ok ((), v) := by
  rintro ⟨v, hv⟩
  obtain ⟨p', c, h | ⟨g, t, f, _⟩⟩ := (Retire.exec_ok_iff ..).1 hv
  · have := c.stored; rw [hp] at this; cases this
    rw [hs] at h; exact hx (by injection h.1)
  · have := c.stored; rw [hp] at this; cases this
    exact f.live (by rw [hs]; rfl)

/-- A delivered manifest cannot retire before its promised retention. -/
theorem Retire.keeps_promise (h : (Retire.exec env a d r).run w = .ok ((), w')) {p : Pin}
    (hp : w.fam.pins.get d = some p) (hl : p.status.label ≠ .retired)
    (hd : delivered w.fam d = true) : p.retention ≤ w.fam.epoch := by
  obtain ⟨p', c, hc | ⟨g, t, f, _⟩⟩ := (Retire.exec_ok_iff ..).1 h
  · have := c.stored; rw [hp] at this; cases this
    exact absurd (by rw [hc.1]; rfl) hl
  · have := c.stored; rw [hp] at this; cases this
    have := f.promise
    simp [hd] at this; exact this

end Iroha.Isi.SorafsPin.Pin
