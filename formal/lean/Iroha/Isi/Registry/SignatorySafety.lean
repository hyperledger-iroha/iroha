import Iroha.Isi.Registry.SignatoryRecords

/-! Safety of the three signatory edits, over one step and over every history. -/
namespace Iroha.Isi.Registry.Signatory
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens Kept)
open Iroha.Isi.Account.Alias (put)

theorem authority {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    Controller.Authorized (authorityWorld w) who target := ((exec_ok ..).1 h).1

/-- A different live account needs the exact controller token of the edited account. -/
theorem foreign_needs_token {c e who target} {w v : World State}
    (h : (exec c e who target).run w = .ok ((),v)) (ng : Controller.genesis w.fam.authority = false)
    (live : w.ledger.account who = true) (ne : who ≠ target) :
    w.authz.holds who (Controller.token target) = true := by
  obtain ⟨ha,r,hr,_⟩ := (exec_ok ..).1 h
  exact Controller.distinct_live_requires_token
    ((Controller.check_ok who target (authorityWorld w) (authorityWorld w) (u := ())).2 ⟨ha,rfl⟩) ng live
    (prepared_ok hr).exists_ ne

/-- The stored record: the edited specification at the derived identity, with a positive quorum
that its members can reach, the same home domain, and no live proposal left behind. -/
theorem record {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    ∃ r, prepared c e (wholeWorld w) target = .ok r ∧
      edited c e r.prior.spec = .ok r.next.spec ∧ r.next.home = r.prior.home ∧
      v.fam.whole.native.native r.next.account = some (some r.next) ∧
      r.next.spec.quorum ≠ 0 ∧ r.next.spec.quorum.toNat ≤ Native.weight r.next.spec ∧
      (r.next.account ≠ target → w.ledger.account r.next.account = false ∧
        Multisig.candidates c.multisig target w.fam.whole.proposals = []) := by
  obtain ⟨_,r,hr,m,_,n,hn,rfl⟩ := (exec_ok ..).1 h
  have p := prepared_ok hr
  obtain ⟨ctl,hc,_⟩ := p.derived
  obtain ⟨q1,q2⟩ := controller_quorum hc
  refine ⟨r,hr,p.spec,p.home,?_,q1,q2,p.changed⟩
  show n.fam.native.native _ = _
  rw [done_native hn]
  simp [put]

theorem conservation {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    v.ledger.supply = w.ledger.supply := (exec_within ..).supply_eq rfl rfl rfl h

/-- Either the identity is unchanged, or every stored balance of the old identity arrives at an
empty key of the new one, which did not exist. -/
theorem balances {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v))
    (nd : w.fam.whole.assetKeys.Nodup)
    (complete : ∀ k, (w.ledger.bal k).isSome → k ∈ w.fam.whole.assetKeys) :
    ∃ r, prepared c e (wholeWorld w) target = .ok r ∧ (r.next.account = target ∨
      ∃ m x : World Whole.State, Collections w.ledger m.ledger ∧
      ∀ (p : Partition), (w.ledger.bal (p.key target)).isSome →
        w.ledger.bal (p.key r.next.account) = none ∧ m.ledger.bal (p.key r.next.account) = none ∧
        x.ledger.bal (p.key target) = none ∧
        x.ledger.bal (p.key r.next.account) = m.ledger.bal (p.key target)) := by
  obtain ⟨_,r,hr,m,hm,_⟩ := (exec_ok ..).1 h
  refine ⟨r,hr,?_⟩
  rcases hm with ⟨same,_⟩ | ⟨_,x,hx,_⟩
  · exact Or.inl same
  · obtain ⟨y,parts,hy⟩ := Whole.rekey_moved hx nd
    exact Or.inr ⟨y,x,hy.between.moves,fun p held => Whole.relocated hy complete p held⟩

theorem step_kept {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    ∃ r m, prepared c e (wholeWorld w) target = .ok r ∧ Identity c target r (wholeWorld w) m ∧
      Kept m ⟨v.ledger,v.authz,v.fam.whole⟩ ∧
      v.fam.whole.native.native = put m.fam.native.native r.next.account (some (some r.next)) := by
  obtain ⟨_,r,hr,m,hm,n,hn,rfl⟩ := (exec_ok ..).1 h
  exact ⟨r,m,hr,hm,members_kept hn,done_native hn⟩

theorem identity_objects {c target r} {w m : World Whole.State} (h : Identity c target r w m)
    (exact : Ownership.Exact w.fam.owners) : Ownership.Exact m.fam.owners := by
  rcases h with ⟨_,rfl⟩ | ⟨ne,x,hx,rfl⟩
  · exact exact
  · exact (Whole.objects_moved hx exact (Ne.symm ne) .nft 0).2.2

theorem objects {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v))
    (exact : Ownership.Exact w.fam.whole.owners) : Ownership.Exact v.fam.whole.owners := by
  obtain ⟨r,m,_,hm,kp,_⟩ := step_kept h
  have := identity_objects hm exact
  rw [← kp.owners] at this
  exact this

/-- Every stored native record has a positive quorum its members can reach. -/
def RecordsOk (s : Whole.State) : Prop := ∀ a r, s.native.native a = some (some r) →
  r.spec.quorum ≠ 0 ∧ r.spec.quorum.toNat ≤ Native.weight r.spec

theorem records {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v))
    (good : RecordsOk w.fam.whole) : RecordsOk v.fam.whole := by
  obtain ⟨r,m,hr,hm,_,hn⟩ := step_kept h
  obtain ⟨t,ht,_,_,_,q1,q2,_⟩ := record h
  rw [hr] at ht
  cases ht
  have base : RecordsOk m.fam := by
    rcases hm with ⟨_,rfl⟩ | ⟨_,x,hx,rfl⟩
    · exact good
    · intro a y hy
      have hy' : put x.fam.native.native target none a = some (some y) := hy
      by_cases e : a = target
      · simp [put,e] at hy'
      · simp only [put,if_neg e] at hy'
        rw [(Whole.rekey_frame hx).nativeRows] at hy'
        exact good a y hy'
  intro a y hy
  rw [hn] at hy
  by_cases e : a = r.next.account
  · simp only [put,if_pos e,Option.some.injEq] at hy
    subst hy
    exact ⟨q1,q2⟩
  · simp only [put,if_neg e] at hy
    exact base a y hy

theorem backed {c e who target} {w v : World State} {ks : List AssetKey}
    (h : (exec c e who target).run w = .ok ((),v))
    (covers : ∀ k ∈ touchedKeys ((exec c e who target).trace w), k ∈ ks) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) : v.ledger.Backed ks := run_backed h nd covers initial

inductive Step (c : Codec) (ks : List AssetKey) : World State → World State → Prop
  | edit (e who target) (h : (exec c e who target).run w = .ok ((),v))
      (covers : ∀ k ∈ touchedKeys ((exec c e who target).trace w), k ∈ ks) : Step c ks w v

inductive Reach (c : Codec) (ks : List AssetKey) (w : World State) : World State → Prop
  | refl : Reach c ks w w
  | next : Reach c ks w m → Step c ks m v → Reach c ks w v

/-- In every history of signatory edits totals equal balances and never change, owner indexes
stay exact, and every native record keeps a reachable positive quorum. -/
theorem reach_invariant {c ks} {w v : World State} (steps : Reach c ks w v) (nd : ks.Nodup)
    (initial : w.ledger.Backed ks) (exact : Ownership.Exact w.fam.whole.owners)
    (good : RecordsOk w.fam.whole) :
    v.ledger.Backed ks ∧ v.ledger.supply = w.ledger.supply ∧ Ownership.Exact v.fam.whole.owners ∧
      RecordsOk v.fam.whole := by
  induction steps with
  | refl => exact ⟨initial,rfl,exact,good⟩
  | next _ step ih =>
    cases step with
    | edit e who target h covers =>
      exact ⟨run_backed h nd covers ih.1,(conservation h).trans ih.2.1,objects h ih.2.2.1,records h ih.2.2.2⟩

/-- An edit that changes the account identity moves its open citizen referendum and is refused if
the new identity already has one. Any other edit leaves every proposer as it was. -/
theorem referenda {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    ∃ r, prepared c e (wholeWorld w) target = .ok r ∧
      ((r.next.account = target ∧ v.fam.whole.refs.referenda = w.fam.whole.refs.referenda) ∨
        (r.next.account ≠ target ∧
          w.fam.whole.refs.referenda.Follow target r.next.account v.fam.whole.refs.referenda)) := by
  obtain ⟨r,m,hr,hm,kp,_⟩ := step_kept h
  have k : v.fam.whole.refs = m.fam.refs := kp.refs
  refine ⟨r,hr,?_⟩
  rw [k]
  rcases hm with ⟨same,rfl⟩ | ⟨ne,x,hx,rfl⟩
  · exact .inl ⟨same,rfl⟩
  · obtain ⟨he,clear⟩ := Whole.rekey_referenda hx
    have q := References.referenda_follow _ (Ne.symm ne) clear
    rw [← he] at q
    exact .inr ⟨ne,q⟩

/-- Escrow parties, lots, protocol configuration and reserve markers are neither checked nor
moved when the edit changes the account identity. -/
theorem stranded {c e who target} {w v : World State} (h : (exec c e who target).run w = .ok ((),v)) :
    v.fam.whole.owners.rwaOwner = w.fam.whole.owners.rwaOwner ∧ v.fam.whole.sellers = w.fam.whole.sellers ∧
      v.fam.whole.buyers = w.fam.whole.buyers ∧ v.fam.whole.retained = w.fam.whole.retained ∧
      v.fam.whole.reserves = w.fam.whole.reserves := by
  obtain ⟨r,m,_,hm,kp,_⟩ := step_kept h
  have k1 : v.fam.whole.owners = m.fam.owners := kp.owners
  have k2 : v.fam.whole.sellers = m.fam.sellers := kp.sellers
  have k3 : v.fam.whole.buyers = m.fam.buyers := kp.buyers
  have k4 : v.fam.whole.retained = m.fam.retained := kp.retained
  have k5 : v.fam.whole.reserves = m.fam.reserves := kp.reserves
  rw [k1,k2,k3,k4,k5]
  rcases hm with ⟨_,rfl⟩ | ⟨_,x,hx,rfl⟩
  · exact ⟨rfl,rfl,rfl,rfl,rfl⟩
  · have f := Whole.rekey_frame hx
    have o : x.fam.owners.rwaOwner = w.fam.whole.owners.rwaOwner := by rw [Whole.rekey_owners hx]; rfl
    exact ⟨o,f.sellers,f.buyers,f.retained,f.reserves⟩

end Iroha.Isi.Registry.Signatory
