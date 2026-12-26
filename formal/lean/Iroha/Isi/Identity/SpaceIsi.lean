import Iroha.Isi.Identity.Space

/-! `PublishSpaceDirectoryManifest`, `RevokeSpaceDirectoryManifest`, `ExpireSpaceDirectoryManifest`. -/

namespace Iroha.Isi.Identity.Space
open Iroha.Isi.Nexus

def State.record (s : State) (u d : Nat) : Option Record := (s.manifests.get u).bind (·.get d)

def State.store (s : State) (u d : Nat) (r : Record) : State :=
  { s with manifests := s.manifests.put u (Table.put ((s.manifests.get u).getD []) d r) }

theorem record_store (s : State) (u d : Nat) (r : Record) :
    (s.store u d r).record u d = some r := by
  simp [State.record, State.store]

theorem store_other (s : State) {u d v e : Nat} (r : Record) (h : ¬ (u = v ∧ d = e)) :
    (s.store u d r).record v e = s.record v e := by
  unfold State.record State.store
  simp only [Table.get_put]
  split
  · rename_i hu
    subst hu
    have hd : d ≠ e := fun x => h ⟨rfl, x⟩
    cases s.manifests.get u <;> simp [hd]
  · rfl

def gate (a : AccountId) (d u : Nat) (w : W) : Guards :=
  [(w.fam.catalog.contains d, .malformed), (mayPublish w a d u, .unauthorized)]

/-! ## Publish -/

def Publish.record (m : Manifest) : Record := Record.activate ⟨m, none, none, none⟩ m.activation

/-- Upsert, two binding and policy rebuilds, then the activation event. -/
def Publish.after (m : Manifest) (s : State) : State :=
  eventRebuild (refresh (refresh (bind (s.store m.uaid m.dataspace (record m)) m.uaid))) m.uaid

def Publish.exec (a : AccountId) (m : Manifest) : Prog State Unit := do
  let w ← view
  checkAll (gate a m.dataspace m.uaid w)
  setFam (Publish.after m w.fam)

theorem Publish.ok_iff (a : AccountId) (m : Manifest) (w w' : W) :
    (Publish.exec a m).run w = .ok ((), w') ↔
      (gate a m.dataspace m.uaid w).hold ∧ w' = { w with fam := Publish.after m w.fam } := by
  isi_ok [Publish.exec, checkAll_ok]

theorem Publish.within (a : AccountId) (m : Manifest) :
    (Publish.exec a m).Within Effects.tables := by
  unfold Publish.exec; effects [checkAll_within]

theorem Publish.authority {a m} {w w' : W} (h : (Publish.exec a m).run w = .ok ((), w')) :
    mayPublish w a m.dataspace m.uaid = true := ((ok_iff ..).1 h).1.nth 1 rfl

theorem Publish.manifests (m : Manifest) (s : State) :
    (after m s).manifests = (s.store m.uaid m.dataspace (record m)).manifests := by
  simp [after, eventRebuild]

/-! ## Revoke and expire -/

/-- A change of an existing record by its publisher. -/
def changed (f : Record → Record) (fin : State → State) (a : AccountId) (u d : Nat) :
    Prog State Unit := do
  let w ← view
  checkAll (gate a d u w)
  let t ← expect (w.fam.manifests.get u) .notFound
  let r ← expect (t.get d) .notFound
  setFam (fin (bind (w.fam.store u d (f r)) u))

theorem changed_ok {f fin a u d} {w w' : W} : (changed f fin a u d).run w = .ok ((), w') ↔
    (gate a d u w).hold ∧ ∃ t, w.fam.manifests.get u = some t ∧ ∃ r, t.get d = some r ∧
      w' = { w with fam := fin (bind (w.fam.store u d (f r)) u) } := by
  isi_ok [changed, checkAll_ok]

theorem changed_within {f fin a u d} : (changed f fin a u d).Within Effects.tables := by
  unfold changed; effects [checkAll_within]

def Record.revoke (epoch : Nat) (reason : Option Nat) (r : Record) : Record :=
  { r with revoked := some (epoch, reason) }

def Record.expire (epoch : Nat) (r : Record) : Record := { r with expired := some epoch }

/-- Two policy rebuilds, then the revocation event. -/
def Revoke.finish (u : Nat) (s : State) : State := eventRebuild (refresh (refresh s)) u

/-- The rebuild with the lanes the world last saw, the expiry event, then a full refresh. -/
def Expire.finish (u : Nat) (s : State) : State := refresh (eventRebuild (rebuild s) u)

def Revoke.exec (a : AccountId) (u d epoch : Nat) (reason : Option Nat) : Prog State Unit :=
  changed (Record.revoke epoch reason) (Revoke.finish u) a u d

def Expire.exec (a : AccountId) (u d epoch : Nat) : Prog State Unit :=
  changed (Record.expire epoch) (Expire.finish u) a u d

theorem Revoke.ok_iff (a : AccountId) (u d epoch : Nat) (reason : Option Nat) (w w' : W) :
    (Revoke.exec a u d epoch reason).run w = .ok ((), w') ↔
    (gate a d u w).hold ∧ ∃ t, w.fam.manifests.get u = some t ∧ ∃ r, t.get d = some r ∧
      w' = { w with fam :=
        Revoke.finish u (bind (w.fam.store u d (r.revoke epoch reason)) u) } := changed_ok

theorem Expire.ok_iff (a : AccountId) (u d epoch : Nat) (w w' : W) :
    (Expire.exec a u d epoch).run w = .ok ((), w') ↔
    (gate a d u w).hold ∧ ∃ t, w.fam.manifests.get u = some t ∧ ∃ r, t.get d = some r ∧
      w' = { w with fam := Expire.finish u (bind (w.fam.store u d (r.expire epoch)) u) } := changed_ok

theorem Revoke.within (a : AccountId) (u d epoch : Nat) (reason : Option Nat) :
    (Revoke.exec a u d epoch reason).Within Effects.tables := changed_within

theorem Expire.within (a : AccountId) (u d epoch : Nat) :
    (Expire.exec a u d epoch).Within Effects.tables := changed_within

theorem Revoke.authority {a u d e x} {w w' : W}
    (h : (Revoke.exec a u d e x).run w = .ok ((), w')) : mayPublish w a d u = true :=
  ((ok_iff ..).1 h).1.nth 1 rfl

theorem Expire.authority {a u d e} {w w' : W}
    (h : (Expire.exec a u d e).run w = .ok ((), w')) : mayPublish w a d u = true :=
  ((ok_iff ..).1 h).1.nth 1 rfl

@[simp] theorem Revoke.finish_manifests (u : Nat) (s : State) :
    (finish u s).manifests = s.manifests := by simp [finish, eventRebuild]
@[simp] theorem Expire.finish_manifests (u : Nat) (s : State) :
    (finish u s).manifests = s.manifests := by simp [finish, eventRebuild]

/-! ## Binding invariant -/

/-- An account is bound to a data space only through an active manifest of its own UAID. -/
def Grounded (s : State) : Prop := ∀ u a ds, s.bindings.get u = some (a, ds) →
  s.uaidAccount u = some a ∧ ∀ d ∈ ds, ∃ r, s.record u d = some r ∧ r.active = true

/-- A rebuilt binding row is grounded in the current manifests. -/
theorem bindRow_grounded {s : State} {u a ds} (h : bindRow s u = some (a, ds)) :
    s.uaidAccount u = some a ∧ ∀ d ∈ ds, ∃ r, s.record u d = some r ∧ r.active = true := by
  unfold bindRow at h
  split at h
  · rename_i b t h1 h2
    split at h
    · cases h
    · cases h
      refine ⟨h1, fun d hd => ?_⟩
      have hb := (List.mem_filter.1 hd).2
      unfold State.record
      rw [h2]
      cases hg : Table.get t d with
      | none => rw [hg] at hb; cases hb
      | some r =>
        rw [hg] at hb
        simp only [Option.any_some, Record.binds, Bool.and_eq_true] at hb
        exact ⟨r, by simp [hg], hb.1⟩
  · cases h

theorem bind_grounded {s : State} {u : Nat} (h : ∀ v a ds, u ≠ v → s.bindings.get v = some (a, ds) →
    s.uaidAccount v = some a ∧ ∀ d ∈ ds, ∃ r, s.record v d = some r ∧ r.active = true) :
    Grounded (bind s u) := by
  intro v a ds hv
  rw [bind_get] at hv
  have hrec : ∀ v d, (bind s u).record v d = s.record v d := by
    intro v d; simp [State.record]
  simp only [bind_accounts, hrec]
  split at hv
  · rename_i he; subst he; exact bindRow_grounded hv
  · rename_i he; exact h v a ds he hv

theorem grounded_congr {s t : State} (h : Grounded s) (hm : t.manifests = s.manifests)
    (hb : t.bindings = s.bindings) (ha : t.uaidAccount = s.uaidAccount) : Grounded t := by
  intro u a ds hu
  rw [hb] at hu
  have := h u a ds hu
  unfold State.record at *
  rw [hm, ha]
  exact this

theorem store_grounded {s : State} {u d : Nat} {r : Record} (h : Grounded s) :
    Grounded (bind (s.store u d r) u) := by
  refine bind_grounded (fun v a ds hne hv => ?_)
  obtain ⟨h1, h2⟩ := h v a ds hv
  refine ⟨h1, fun e he => ?_⟩
  rw [store_other s r (fun x => hne x.1)]
  exact h2 e he

theorem rebind_grounded {s : State} {u : Nat} (h : Grounded s) : Grounded (bind s u) :=
  bind_grounded (fun v a ds _ hv => h v a ds hv)

theorem rebuild_grounded {s : State} (h : Grounded s) : Grounded (rebuild s) :=
  grounded_congr h (rebuild_manifests s) (rebuild_bindings s) (rebuild_accounts s)

theorem refresh_grounded {s : State} (h : Grounded s) : Grounded (refresh s) :=
  rebuild_grounded (grounded_congr h rfl rfl rfl)

theorem event_grounded {s : State} {u : Nat} (h : Grounded s) : Grounded (eventRebuild s u) :=
  rebuild_grounded (rebuild_grounded (rebind_grounded h))

theorem Publish.grounded {a m} {w w' : W} (hg : Grounded w.fam)
    (h : (Publish.exec a m).run w = .ok ((), w')) : Grounded w'.fam := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  exact event_grounded (refresh_grounded (refresh_grounded (store_grounded hg)))

theorem Revoke.grounded {a u d e x} {w w' : W} (hg : Grounded w.fam)
    (h : (Revoke.exec a u d e x).run w = .ok ((), w')) : Grounded w'.fam := by
  obtain ⟨_, t, _, r, _, rfl⟩ := (ok_iff ..).1 h
  exact event_grounded (refresh_grounded (refresh_grounded (store_grounded hg)))

theorem Expire.grounded {a u d e} {w w' : W} (hg : Grounded w.fam)
    (h : (Expire.exec a u d e).run w = .ok ((), w')) : Grounded w'.fam := by
  obtain ⟨_, t, _, r, _, rfl⟩ := (ok_iff ..).1 h
  exact refresh_grounded (event_grounded (rebuild_grounded (store_grounded hg)))

/-- A grounded state binds nothing through an inactive record. -/
theorem Grounded.unbound {s : State} {u d : Nat} {r : Record} (h : Grounded s)
    (hr : s.record u d = some r) (hi : r.active = false) :
    ∀ a ds, s.bindings.get u = some (a, ds) → d ∉ ds := by
  intro a ds hb hd
  obtain ⟨q, hq, ha⟩ := (h u a ds hb).2 d hd
  rw [hr] at hq; cases hq
  rw [hi] at ha; cases ha

/-- Revocation is immediate: the record is inactive and the account unbound, whatever epoch is given. -/
theorem Revoke.effective {a u d e x} {w w' : W} (hg : Grounded w.fam)
    (h : (Revoke.exec a u d e x).run w = .ok ((), w')) : ∃ r, w'.fam.record u d = some r ∧
      r.active = false ∧ ∀ b ds, w'.fam.bindings.get u = some (b, ds) → d ∉ ds := by
  have hg' := Revoke.grounded hg h
  obtain ⟨_, t, _, r, _, rfl⟩ := (ok_iff ..).1 h
  have hr : State.record (finish u (bind (w.fam.store u d (r.revoke e x)) u)) u d =
      some (r.revoke e x) := by
    unfold State.record
    rw [finish_manifests, bind_manifests]
    exact record_store w.fam u d _
  have hi : (r.revoke e x).active = false := by simp [Record.active, Record.revoke]
  exact ⟨_, hr, hi, hg'.unbound hr hi⟩

theorem Expire.effective {a u d e} {w w' : W} (hg : Grounded w.fam)
    (h : (Expire.exec a u d e).run w = .ok ((), w')) : ∃ r, w'.fam.record u d = some r ∧
      r.active = false ∧ ∀ b ds, w'.fam.bindings.get u = some (b, ds) → d ∉ ds := by
  have hg' := Expire.grounded hg h
  obtain ⟨_, t, _, r, _, rfl⟩ := (ok_iff ..).1 h
  have hr : State.record (finish u (bind (w.fam.store u d (r.expire e)) u)) u d =
      some (r.expire e) := by
    unfold State.record
    rw [finish_manifests, bind_manifests]
    exact record_store w.fam u d _
  have hi : (r.expire e).active = false := by simp [Record.active, Record.expire]
  exact ⟨_, hr, hi, hg'.unbound hr hi⟩

/-- Publication stores exactly the submitted manifest as active. -/
theorem Publish.stored {a m} {w w' : W} (h : (Publish.exec a m).run w = .ok ((), w')) :
    w'.fam.record m.uaid m.dataspace = some (record m) ∧ (record m).active = true := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  refine ⟨?_, rfl⟩
  unfold State.record
  rw [Publish.manifests]
  exact record_store w.fam _ _ _

end Iroha.Isi.Identity.Space
