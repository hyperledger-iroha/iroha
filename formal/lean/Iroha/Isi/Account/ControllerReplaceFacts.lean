import Iroha.Isi.Account.ControllerReplace

/-! What the complete replacement changes. The membership stage registers signatories and
configures roles; it reads owners and retained tables without writing them. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (put)

/-- Tables of the identity change that the membership stage frames. -/
structure Kept (m v : World State) : Prop where
  owners : v.fam.owners = m.fam.owners
  refs : v.fam.refs = m.fam.refs
  retained : v.fam.retained = m.fam.retained
  sellers : v.fam.sellers = m.fam.sellers
  buyers : v.fam.buyers = m.fam.buyers
  reserves : v.fam.reserves = m.fam.reserves
  custody : v.fam.custody = m.fam.custody
  proposals : v.fam.proposals = m.fam.proposals
  assetKeys : v.fam.assetKeys = m.fam.assetKeys
  supply : v.ledger.supply = m.ledger.supply

theorem settled_kept {c who old new r target} {m v : World State}
    (h : MembersSettled c who old new r target m v) : Kept m v := by
  obtain ⟨n,hn,rfl⟩ := h
  exact ⟨rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,rfl,(Members.finish_within c.members who old new r target).supply_eq rfl rfl rfl hn⟩

theorem single_form (c : Members.Codec) (who old active : AccountId) (prior : Option Native.Record) (k : Nat) :
    Members.finish c who old active prior (.single k) = (do
      if prior.isSome then
        modifyFam fun s => {s with native := {s.native with native := put s.native.native old none}}
      Members.reconcile c who active prior none) := rfl

theorem reconcile_none (c : Members.Codec) (who active : AccountId) (prior : Option Native.Record) :
    (Members.reconcile c who active prior none).Within {fam := true, authz := true} := by
  have roles (p : Roles.W → Alias.Check Roles.W) :
      ((Roles.commit p).lift Members.rolesLens).Within {fam := true, authz := true} :=
    Prog.Within.mono (c := Iroha.Isi.Registry.Permissions.bounds) (c' := {fam := true, authz := true})
      (fun _ => rfl) (fun _ => rfl)
      (by intro e; cases e <;> simp [Effects.allows,Iroha.Isi.Registry.Permissions.bounds])
      (Prog.Within.lift _ (Roles.commit_within p))
  unfold Members.reconcile
  effects [Alias.readResult_within,roles]

/-- A change to a single key registers nothing and moves nothing after the identity change. -/
theorem single_ledger {c who old new r k} {m v : World State}
    (h : MembersSettled c who old new r (.single k) m v) : v.ledger = m.ledger := by
  obtain ⟨n,hn,rfl⟩ := h
  rw [single_form] at hn
  have quiet : ∀ {σ α} {p : Prog σ α}, p.Within {fam := true, authz := true} →
      ∀ {w w' : World σ} {a}, p.run w = .ok (a,w') → w'.ledger = w.ledger := by
    intro σ α p hp
    induction p with
    | ret a => intro w w' b h; cases h; rfl
    | fail e => intro w w' b h; cases h
    | view k ih => intro w w' b h; exact ih w (hp w) h
    | setFam s k ih => intro w w' b h; exact ih hp.2 (w := {w with fam := s}) h
    | setAuthz z k ih => intro w w' b h; exact ih hp.2 (w := {w with authz := z}) h
    | ledger e k ih => intro w w' b h; have := hp.1; cases e <;> simp [Effects.allows] at this
  dsimp only at hn
  split at hn
  · obtain ⟨_,x,h1,h2⟩ := bind_ok_iff.1 hn
    have a : x.ledger = m.ledger := by rw [modifyFam_ok_iff.1 h1]; rfl
    exact (quiet (reconcile_none ..) h2).trans a
  · obtain ⟨_,x,h1,h2⟩ := bind_ok_iff.1 hn
    have a : x.ledger = m.ledger := by rw [(pure_ok_iff.1 h1).2]; rfl
    exact (quiet (reconcile_none ..) h2).trans a

theorem replaced_distinct {c who old target} {w v : World State} (h : Replaced c who old target w v) :
    old ≠ c.members.account target := fun e => h.1.changes e.symm

/-- The successor of every replacement, relative to the settled world just before the switch. -/
theorem replaced_moved {c who old target} {w v : World State} (h : Replaced c who old target w v)
    (nd : w.fam.assetKeys.Nodup) : ∃ home m x parts,
      Rekeyed c old (c.members.account target) home w x ∧
      Moved old (c.members.account target) w m x parts ∧ Kept x v := by
  obtain ⟨_,r,_,x,hx,hs⟩ := h
  obtain ⟨m,parts,hm⟩ := rekey_moved hx nd
  exact ⟨_,m,x,parts,hx,hm,settled_kept hs⟩

/-- No balance is overwritten and none is lost: each stored balance of the old identity arrives
at a key of the new identity that was empty when the change was admitted and when it was
written. `m` is the world after the maintenance settlement, `x` the world after the identity
change; only signatory registration follows, and it conserves every total. -/
theorem replaced_balances {c who old target} {w v : World State} (h : Replaced c who old target w v)
    (nd : w.fam.assetKeys.Nodup) (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.assetKeys) :
    v.ledger.supply = w.ledger.supply ∧ ∃ m x : World State, Collections w.ledger m.ledger ∧
      (∀ (p : Partition), (w.ledger.bal (p.key old)).isSome →
        w.ledger.bal (p.key (c.members.account target)) = none ∧
        m.ledger.bal (p.key (c.members.account target)) = none ∧
        x.ledger.bal (p.key old) = none ∧
        x.ledger.bal (p.key (c.members.account target)) = m.ledger.bal (p.key old)) ∧
      (∀ k : AssetKey, k.account ≠ old → k.account ≠ c.members.account target → x.ledger.bal k = m.ledger.bal k) ∧
      (∀ k, target = .single k → v.ledger = x.ledger) := by
  have hd := h
  obtain ⟨_,r,_,x,hx,hs⟩ := hd
  obtain ⟨m,parts,hm⟩ := rekey_moved hx nd
  refine ⟨(settled_kept hs).supply.trans (moved_supply hm),m,x,hm.between.moves,
    fun p held => relocated hm complete p held,others_kept hm,?_⟩
  rintro k rfl
  exact single_ledger hs

/-- Objects with an owner column move exactly once and keep exact owner indexes. -/
theorem replaced_objects {c who old target} {w v : World State} (h : Replaced c who old target w v)
    (exact : Ownership.Exact w.fam.owners) (k : Ownership.Kind) (i : Nat) :
    (w.fam.owners.owner k i = some old → (Ownership.selected w.fam.owners k old).count i = 1 ∧
      v.fam.owners.owner k i = some (c.members.account target)) ∧
    (w.fam.owners.owner k i ≠ some old → v.fam.owners.owner k i = w.fam.owners.owner k i) ∧
    Ownership.Exact v.fam.owners := by
  have ne := replaced_distinct h
  obtain ⟨_,r,_,x,hx,hs⟩ := h
  rw [(settled_kept hs).owners]
  exact objects_moved hx exact ne k i

/-- Authorship of citizen referenda moves with the identity. -/
theorem replaced_referenda {c who old target} {w v : World State} (h : Replaced c who old target w v) :
    w.fam.refs.referenda.Follow old (c.members.account target) v.fam.refs.referenda := by
  have ne := replaced_distinct h
  obtain ⟨_,r,_,x,hx,hs⟩ := h
  obtain ⟨he,clear⟩ := rekey_referenda hx
  rw [(settled_kept hs).refs,he]
  exact References.referenda_follow _ ne clear

/-- Rows that name the account and are neither checked nor migrated. After a change to a single
key the named account no longer exists. -/
theorem replaced_stranded {c who old target} {w v : World State} (h : Replaced c who old target w v)
    (nd : w.fam.assetKeys.Nodup) :
    v.fam.owners.rwaOwner = w.fam.owners.rwaOwner ∧ v.fam.sellers = w.fam.sellers ∧
      v.fam.buyers = w.fam.buyers ∧ v.fam.retained = w.fam.retained ∧ v.fam.reserves = w.fam.reserves ∧
      (∀ k, target = .single k → v.ledger.account old = false) := by
  have hd := h
  obtain ⟨_,r,_,x,hx,hs⟩ := hd
  have kp := settled_kept hs
  have fr := rekey_frame hx
  obtain ⟨m,parts,hm⟩ := rekey_moved hx nd
  refine ⟨by rw [kp.owners,rekey_owners hx]; rfl,kp.sellers.trans fr.sellers,kp.buyers.trans fr.buyers,
    kp.retained.trans fr.retained,kp.reserves.trans fr.reserves,?_⟩
  rintro k rfl
  rw [single_ledger hs,moved_account hm]
  simp [put,distinct hm]

end Iroha.Isi.Account.Rekey.Whole
