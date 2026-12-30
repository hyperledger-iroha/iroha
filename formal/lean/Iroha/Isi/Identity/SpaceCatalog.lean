import Iroha.Isi.Identity.SpaceIsi

/-! Reachability, findings and catalog entries of the space directory. -/

namespace Iroha.Isi.Identity.Space
open Iroha.Isi.Nexus

/-- `expire_due_space_directory_manifests` for one record at block start. -/
def due (s : State) (u d : Nat) (now : Nat) : State :=
  match s.record u d with
  | none => s
  | some r =>
    if r.manifest.expiry.any (fun e => decide (e ≤ now)) && r.expired.isNone && r.revoked.isNone then
      rebuild (eventRebuild (rebuild (bind (s.store u d (r.expire (r.manifest.expiry.getD 0))) u)) u)
    else s

inductive Step (w w' : W) : Prop
  | publish (a m) (h : (Publish.exec a m).run w = .ok ((), w'))
  | revoke (a u d e x) (h : (Revoke.exec a u d e x).run w = .ok ((), w'))
  | expire (a u d e) (h : (Expire.exec a u d e).run w = .ok ((), w'))
  | block (u d now) (h : w' = { w with fam := due w.fam u d now })
  /-- The rest of the node; account changes rebuild the bindings of the account's UAID. -/
  | env (h : Grounded w'.fam)

inductive Reachable (start : W) : W → Prop
  | start : Reachable start start
  | step {w w'} : Reachable start w → Step w w' → Reachable start w'

theorem due_grounded {s : State} {u d now : Nat} (h : Grounded s) : Grounded (due s u d now) := by
  unfold due
  split
  · exact h
  · split
    · exact rebuild_grounded (event_grounded (rebuild_grounded (store_grounded h)))
    · exact h

/-- In every reachable state an account is bound to a data space only by an active manifest. -/
theorem Reachable.grounded {s w : W} (hs : Grounded s.fam) (h : Reachable s w) : Grounded w.fam := by
  induction h with
  | start => exact hs
  | step _ hst ih =>
    cases hst with
    | publish a m h => exact Publish.grounded ih h
    | revoke a u d e x h => exact Revoke.grounded ih h
    | expire a u d e h => exact Expire.grounded ih h
    | block u d now h => subst h; exact due_grounded ih
    | env h => exact h

/-- When a rebuild derives at least one policy, every policy with a nonzero root names an active
manifest of its own data space. -/
theorem newest_mem : ∀ {l : List (Nat × Nat × Nat)} {x}, newest l = some x → x ∈ l
  | [], _, h => by cases h
  | y :: t, x, h => by
    unfold newest at h
    split at h
    · cases h; exact List.mem_cons_self
    · rename_i z hz
      split at h
      · cases h; exact List.mem_cons_self
      · cases h; exact List.mem_cons_of_mem _ (newest_mem hz)

theorem rebuild_rooted {s : State} (hd : s.derived = true) (hl : s.worldLanes.isEmpty = false)
    {d : Nat} {p : Axt} (hp : (rebuild s).axt d = some p) : p.root = 0 ∨
      ∃ e ∈ s.manifests, ∃ r, Table.get e.2 d = some r ∧ r.active = true ∧ r.manifest.hash = p.root := by
  unfold rebuild at hp
  simp only [hl, hd, Bool.false_eq_true, if_false, if_true] at hp
  unfold entry at hp
  split at hp
  · cases hp
  · split at hp
    · rename_i c hc
      cases hp
      right
      have hm := newest_mem hc
      unfold candidates at hm
      rw [List.mem_filterMap] at hm
      obtain ⟨e, he, hx⟩ := hm
      split at hx
      · rename_i r hr
        split at hx
        · rename_i hb
          cases hx
          simp only [Record.binds, Bool.and_eq_true] at hb
          exact ⟨e, he, r, hr, hb.1, rfl⟩
        · cases hx
      · cases hx
    · split at hp
      · cases hp; exact Or.inl rfl
      · cases hp

/-! ## Findings -/

/-- Publication ignores both epochs: a manifest scheduled for any future epoch, or already past its
expiry, is active and binds its account at once. -/
theorem Publish.ignores_epochs_counterexample {a} {m : Manifest} {w w' : W} (start : Nat) (stop : Option Nat)
    (h : (Publish.exec a { m with activation := start, expiry := stop }).run w = .ok ((), w')) :
    ∃ r, w'.fam.record m.uaid m.dataspace = some r ∧ r.active = true ∧
      r.manifest.activation = start ∧ r.manifest.expiry = stop :=
  ⟨_, (Publish.stored h).1, (Publish.stored h).2, rfl, rfl⟩

/-- Publishing again clears a revocation, so a revoked manifest can be replayed unchanged. -/
theorem Publish.revives_counterexample {a b m e x} {w w₁ w₂ : W}
    (hr : (Revoke.exec b m.uaid m.dataspace e x).run w = .ok ((), w₁))
    (hp : (Publish.exec a m).run w₁ = .ok ((), w₂)) (hg : Grounded w.fam) :
    (∃ r, w₁.fam.record m.uaid m.dataspace = some r ∧ r.active = false) ∧
    (∃ r, w₂.fam.record m.uaid m.dataspace = some r ∧ r.active = true ∧ r.manifest = m) := by
  obtain ⟨r, h1, h2, _⟩ := Revoke.effective hg hr
  exact ⟨⟨r, h1, h2⟩, _, (Publish.stored hp).1, rfl, rfl⟩

/-- Two published manifests: data space 1 has a lane, data space 2 has none. -/
def sample : W where
  ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
  authz := ⟨fun _ => [publishToken 1], fun _ => [], fun _ => none⟩
  fam :=
    { catalog := [1, 2], domainSpace := fun _ => none, laneMap := [(1, 10)], worldLanes := [(1, 10)]
      slot := 3, uaidAccount := fun u => if u = 5 then some ⟨50⟩ else if u = 6 then some ⟨60⟩ else none
      accounts := fun _ => none, aliases := fun _ => []
      manifests := [(5, [(1, ⟨⟨5, 1, 1, none, 11, 0⟩, some 1, none, none⟩)]),
        (6, [(2, ⟨⟨6, 2, 1, none, 22, 0⟩, some 1, none, none⟩)])]
      bindings := [(5, (⟨50⟩, [1])), (6, (⟨60⟩, [2]))]
      scopes := fun _ => none, axt := fun d => if d = 1 then some ⟨11, 10, 1, 1, 3⟩ else none
      counters := fun d => if d = 1 then some (1, 1) else none }

/-- The sample after the revocation: the record of data space 1 is inactive and unbound. -/
def revokedRow (e : Nat) : Record := ⟨⟨5, 1, 1, none, 11, 0⟩, some 1, none, some (e, none)⟩

structure Stale (e : Nat) (s : State) : Prop where
  lanes : s.worldLanes = [(1, 10)]
  map : s.laneMap = [(1, 10)]
  manifests : s.manifests =
    [(5, [(1, revokedRow e)]), (6, [(2, ⟨⟨6, 2, 1, none, 22, 0⟩, some 1, none, none⟩)])]
  bindings : s.bindings = [(6, (⟨60⟩, [2]))]
  account : s.uaidAccount 5 = some ⟨50⟩
  policy : ∃ p, s.axt 1 = some p ∧ p.lane = 10 ∧ p.root = 11

theorem Stale.rebuild {e : Nat} {s : State} (h : Stale e s) : Stale e (rebuild s) := by
  have hl : s.worldLanes.isEmpty = false := by rw [h.lanes]; rfl
  have hd : s.derived = false := by
    unfold State.derived entry candidates placeholder
    rw [h.lanes, h.manifests, h.bindings]
    rfl
  have ha : s.anyActive = true := by
    unfold State.anyActive
    rw [h.manifests]
    rfl
  have e1 : Space.rebuild s =
      { s with axt := fun d => (s.axt d).filter (fun p => s.worldLanes.any (fun e => e.2 == p.lane)) } := by
    unfold Space.rebuild; simp only [hl, hd, ha, Bool.false_eq_true, if_false, if_true]
  rw [e1]
  obtain ⟨p, hp, hpl, hpr⟩ := h.policy
  refine ⟨h.lanes, h.map, h.manifests, h.bindings, h.account, p, ?_, hpl, hpr⟩
  simp [hp, h.lanes, hpl]

theorem Stale.refresh {e : Nat} {s : State} (h : Stale e s) : Stale e (refresh s) :=
  Stale.rebuild ⟨h.map, h.map, h.manifests, h.bindings, h.account, h.policy⟩

theorem Stale.bind {e : Nat} {s : State} (h : Stale e s) : Stale e (bind s 5) := by
  have hm : s.manifests.get 5 = some [(1, revokedRow e)] := by rw [h.manifests]; rfl
  have hb : (Space.bind s 5).bindings = [(6, (⟨60⟩, [2]))] ∧ (Space.bind s 5).axt = s.axt ∧
      (Space.bind s 5).worldLanes = s.worldLanes ∧ (Space.bind s 5).laneMap = s.laneMap := by
    unfold Space.bind
    rw [h.account, hm]
    refine ⟨?_, rfl, rfl, rfl⟩
    show (if (boundSpaces [(1, revokedRow e)]).isEmpty then s.bindings.del 5
      else s.bindings.put 5 (⟨50⟩, boundSpaces [(1, revokedRow e)])) = _
    rw [h.bindings]
    rfl
  refine ⟨hb.2.2.1.trans h.lanes, hb.2.2.2.trans h.map, by simpa using h.manifests, hb.1,
    by simpa using h.account, ?_⟩
  rw [hb.2.1]; exact h.policy

theorem gate_sample (a : AccountId) : (gate a 1 5 sample).hold := by
  intro g hg
  simp only [gate, List.mem_cons, List.not_mem_nil, or_false] at hg
  rcases hg with rfl | rfl <;> rfl

theorem stale_start (e : Nat) : Stale e (bind (sample.fam.store 5 1 (revokedRow e)) 5) :=
  ⟨rfl, rfl, rfl, rfl, rfl, ⟨11, 10, 1, 1, 3⟩, rfl, rfl, rfl⟩

theorem Stale.finish {e : Nat} {s : State} (h : Stale e s) : Stale e (Revoke.finish 5 s) := by
  unfold Revoke.finish eventRebuild
  exact h.refresh.refresh.bind.rebuild.rebuild

theorem Stale.record {e : Nat} {s : State} (h : Stale e s) : s.record 5 1 = some (revokedRow e) := by
  unfold State.record
  rw [h.manifests]
  rfl

attribute [local irreducible] Revoke.finish Space.bind State.store

/-- Revoking the only manifest whose data space has a lane leaves its AXT policy in force, with the
revoked root, because another active manifest exists in a data space without a lane. -/
theorem Revoke.stale_policy_counterexample (a : AccountId) (e : Nat) :
    ∃ w', (Revoke.exec a 5 1 e none).run sample = .ok ((), w') ∧
      (∃ r, w'.fam.record 5 1 = some r ∧ r.active = false) ∧
      ∃ p, w'.fam.axt 1 = some p ∧ p.root = 11 := by
  obtain ⟨t, ht⟩ : ∃ t, sample.fam.manifests.get 5 = some t := ⟨_, rfl⟩
  have hg : t.get 1 = some ⟨⟨5, 1, 1, none, 11, 0⟩, some 1, none, none⟩ := by
    have : sample.fam.manifests.get 5 = some [(1, ⟨⟨5, 1, 1, none, 11, 0⟩, some 1, none, none⟩)] := rfl
    rw [this] at ht; cases ht; rfl
  have h1 := (stale_start e).finish
  obtain ⟨p, hp, _, hr⟩ := h1.policy
  have hrow : Record.revoke e none ⟨⟨5, 1, 1, none, 11, 0⟩, some 1, none, none⟩ = revokedRow e := rfl
  refine ⟨_, (Revoke.ok_iff a 5 1 e none sample _).2 ⟨gate_sample a, t, ht, _, hg, rfl⟩, ?_, ?_⟩
  · rw [hrow]; exact ⟨_, h1.record, rfl⟩
  · rw [hrow]; exact ⟨p, hp, hr⟩

isi "iroha.instruction.v1::space_directory::PublishSpaceDirectoryManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/space_directory.rs::impl Execute for PublishSpaceDirectoryManifest", "crates/iroha_core/src/smartcontracts/isi/space_directory.rs::fn has_publish_permission(", "crates/iroha_core/src/smartcontracts/isi/space_directory.rs::fn uaid_is_bound_to_account_domain(", "crates/iroha_core/src/state.rs::pub(crate) fn rebuild_space_directory_bindings(&mut self, uaid: UniversalAccountId) {", "crates/iroha_core/src/state.rs::pub(crate) fn rebuild_axt_policies_from_space_directory(", "crates/iroha_core/src/nexus/space_directory.rs::pub fn mark_activated("]
  model := Publish.exec
  characterization := [Publish.ok_iff]
  effects := [Publish.within]
  authority := [Publish.authority]
  invariant := [Publish.grounded]
  property := [Publish.stored, Publish.ignores_epochs_counterexample, Publish.revives_counterexample]

isi "iroha.instruction.v1::space_directory::RevokeSpaceDirectoryManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/space_directory.rs::impl Execute for RevokeSpaceDirectoryManifest", "crates/iroha_core/src/nexus/space_directory.rs::pub fn mark_revoked("]
  model := Revoke.exec
  characterization := [Revoke.ok_iff]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.grounded, Revoke.effective]
  property := [Revoke.stale_policy_counterexample]

isi "iroha.instruction.v1::space_directory::ExpireSpaceDirectoryManifest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/space_directory.rs::impl Execute for ExpireSpaceDirectoryManifest", "crates/iroha_core/src/state.rs::pub(crate) fn expire_space_directory_manifest_record("]
  model := Expire.exec
  characterization := [Expire.ok_iff]
  effects := [Expire.within]
  authority := [Expire.authority]
  invariant := [Expire.grounded, Expire.effective]

end Iroha.Isi.Identity.Space
