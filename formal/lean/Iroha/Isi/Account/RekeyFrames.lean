import Iroha.Isi.Account.RekeyFacts

/-! Tables after a successful identity change: the rows that follow the account, the direct
grants it ends with, and the retained references that neither block the change nor move. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (put)

theorem indexes_authz {parts old new ps} {a b : World Indexes.State}
    (h : (Indexes.rows parts old new ps).run a = .ok ((),b)) : b.authz = a.authz :=
  (Indexes.rows_within parts old new ps).authz_eq rfl h

/-- Rows the identity change leaves exactly as they were. -/
structure Framed (w v : World State) : Prop where
  retained : v.fam.retained = w.fam.retained
  sellers : v.fam.sellers = w.fam.sellers
  buyers : v.fam.buyers = w.fam.buyers
  reserves : v.fam.reserves = w.fam.reserves
  custody : v.fam.custody = w.fam.custody
  privacy : v.fam.privacy = w.fam.privacy
  receipts : v.fam.receipts = w.fam.receipts
  proposals : v.fam.proposals = w.fam.proposals
  memberships : v.fam.memberships = w.fam.memberships
  fees : v.fam.fees = w.fam.fees
  admission : v.fam.admission = w.fam.admission
  assetKeys : v.fam.assetKeys = w.fam.assetKeys
  nativeRows : v.fam.native.native = w.fam.native.native

theorem rekey_frame {c old new home} {w v : World State} (h : Rekeyed c old new home w v) :
    Framed w v := by
  obtain ⟨r,_,m,hm,n,_,t,_,rs,_,rfl⟩ := h
  have f := (settled_between hm).frame
  have h0 : m.fam.retained = w.fam.retained := by rw [f]
  have h1 : m.fam.sellers = w.fam.sellers := by rw [f]
  have h2 : m.fam.buyers = w.fam.buyers := by rw [f]
  have h3 : m.fam.reserves = w.fam.reserves := by rw [f]
  have h4 : m.fam.custody = w.fam.custody := by rw [f]
  have h5 : m.fam.privacy = w.fam.privacy := by rw [f]
  have h6 : m.fam.receipts = w.fam.receipts := by rw [f]
  have h7 : m.fam.proposals = w.fam.proposals := by rw [f]
  have h8 : m.fam.memberships = w.fam.memberships := by rw [f]
  have h9 : m.fam.fees = w.fam.fees := by rw [f]
  have h10 : m.fam.admission = w.fam.admission := by rw [f]
  have h11 : m.fam.assetKeys = w.fam.assetKeys := by rw [f]
  have hn : m.fam.native.native = w.fam.native.native := by rw [f]
  exact ⟨h0,h1,h2,h3,h4,h5,h6,h7,h8,h9,h10,h11,hn⟩

theorem rekey_owners {c old new home} {w v : World State} (h : Rekeyed c old new home w v) :
    v.fam.owners = Ownership.after w.fam.owners old new := by
  obtain ⟨r,_,m,hm,n,_,t,_,rs,_,rfl⟩ := h
  have f := (settled_between hm).frame
  show Ownership.after m.fam.owners old new = _
  rw [f]

/-- The authorship rows change exactly as `replace_account_id_in_citizen_referenda` writes them, and
the new ID had no open referendum. -/
theorem rekey_referenda {c old new home} {w v : World State} (h : Rekeyed c old new home w v) :
    v.fam.refs.referenda = References.referendaAfter old new w.fam.refs.referenda ∧
      w.fam.refs.referenda.openOf new = none := by
  obtain ⟨r,hp,m,hm,n,_,t,_,rs,_,rfl⟩ := h
  have f := (settled_between hm).frame
  refine ⟨References.after_referenda _ _ _ _ _ ?_,(scan_ok hp.scan).2.2.2.2.2.2⟩
  show m.fam.refs.referenda = _
  rw [f]

theorem rekey_data {c old new home} {w v : World State} (h : Rekeyed c old new home w v)
    (ne : old ≠ new) : v.fam.data new = w.fam.data old ∧ v.fam.data old = none := by
  obtain ⟨r,_,m,hm,n,_,t,_,rs,_,rfl⟩ := h
  have f := (settled_between hm).frame
  show AccountRows.copy m.fam.data old new new = _ ∧ AccountRows.copy m.fam.data old new old = _
  rw [f]
  simp [AccountRows.copy,put,ne]

/-- An NFT, domain or asset definition of the predecessor is enumerated once and changes owner;
every other object of those classes keeps its owner. -/
theorem objects_moved {c old new home} {w v : World State} (h : Rekeyed c old new home w v)
    (exact : Ownership.Exact w.fam.owners) (ne : old ≠ new) (k : Ownership.Kind) (i : Nat) :
    (w.fam.owners.owner k i = some old → (Ownership.selected w.fam.owners k old).count i = 1 ∧
      v.fam.owners.owner k i = some new) ∧
    (w.fam.owners.owner k i ≠ some old → v.fam.owners.owner k i = w.fam.owners.owner k i) ∧
    Ownership.Exact v.fam.owners := by
  rw [rekey_owners h]
  refine ⟨fun hi => ?_,fun hi => Ownership.other_owner exact k hi,Ownership.preserves_exact exact _ _ ne⟩
  obtain ⟨a,b,_,_⟩ := Ownership.moved_once exact k ne hi
  exact ⟨a,b⟩

/-- Lots, escrow parties, protocol configuration and reserve markers keep naming an account that
no longer exists. -/
theorem stranded {c old new home} {w v : World State} (h : Rekeyed c old new home w v)
    (nd : w.fam.assetKeys.Nodup) :
    v.ledger.account old = false ∧ v.fam.owners.rwaOwner = w.fam.owners.rwaOwner ∧
      v.fam.sellers old = w.fam.sellers old ∧ v.fam.buyers old = w.fam.buyers old ∧
      v.fam.retained = w.fam.retained ∧ v.fam.reserves old = w.fam.reserves old ∧
      v.fam.reserves new = w.fam.reserves new := by
  obtain ⟨m,parts,mv⟩ := rekey_moved h nd
  have fr := rekey_frame h
  refine ⟨?_,by rw [rekey_owners h]; rfl,by rw [fr.sellers],by rw [fr.buyers],fr.retained,
    by rw [fr.reserves],by rw [fr.reserves]⟩
  rw [moved_account mv]
  simp [put,distinct mv]

theorem final_authz {c old new home} {w v : World State} (h : Rekeyed c old new home w v) :
    ∃ r : Ready, ∃ t u, v.authz = (Permissions.restoreCapabilities old new r.grantees
      (Permissions.migrate old new r.plan.oldRole r.plan.newRole
        (Permissions.clean c.decoder old w.authz w.fam.roles.toTables).1 t).1 u).1 := by
  obtain ⟨r,_,m,hm,n,hn,_,_,_,_,rfl⟩ := h
  have b := settled_between hm
  have a : n.authz = (switched c r old new m).authz := indexes_authz hn
  have fr : m.fam.roles = w.fam.roles := by rw [b.frame]
  refine ⟨r,(Permissions.clean c.decoder old w.authz w.fam.roles.toTables).2,
    (switched c r old new m).fam.roles.toTables,?_⟩
  show (Permissions.restoreCapabilities old new r.grantees n.authz
    (switched c r old new m).fam.roles.toTables).1 = _
  rw [a]
  show (Permissions.restoreCapabilities old new r.grantees (Permissions.migrate old new r.plan.oldRole r.plan.newRole
    (Permissions.clean c.decoder old m.authz m.fam.roles.toTables).1
    (Permissions.clean c.decoder old m.authz m.fam.roles.toTables).2).1
    (switched c r old new m).fam.roles.toTables).1 = _
  rw [b.authz,fr]

/-- Direct grants afterwards: the predecessor has none, the successor inherits the predecessor's
surviving grants, and the only new token is the migrated global trigger capability. -/
theorem direct_origin {c old new home} {w v : World State} (h : Rekeyed c old new home w v)
    (b : AccountId) (p : Perm) (held : p ∈ v.authz.direct b) :
    p = Permissions.global new ∨
      (Permissions.associated c.decoder old p = false ∧
        ((b ≠ old ∧ p ∈ w.authz.direct b) ∨ (b = new ∧ p ∈ w.authz.direct old))) := by
  obtain ⟨r,t,u,hz⟩ := final_authz h
  rw [hz] at held
  have back : p = Permissions.global new ∨ p ∈ (Permissions.migrate old new r.plan.oldRole r.plan.newRole
      (Permissions.clean c.decoder old w.authz w.fam.roles.toTables).1 t).1.direct b := by
    simp only [Permissions.restoreCapabilities] at held
    split at held
    · rcases List.mem_cons.1 held with rfl | hp
      · exact Or.inl rfl
      · exact Or.inr hp
    · exact Or.inr held
  refine back.imp_right fun hp => ?_
  have hp' : p ∈ (if b = new && t.directRow old then
      (Permissions.clean c.decoder old w.authz w.fam.roles.toTables).1.direct old else
      if b = old then [] else (Permissions.clean c.decoder old w.authz w.fam.roles.toTables).1.direct b) := hp
  split at hp'
  · rename_i hb
    simp only [Bool.and_eq_true,decide_eq_true_eq] at hb
    obtain ⟨x,y⟩ := (Permissions.cleaned_tokens ..).1 hp'
    exact ⟨y,Or.inr ⟨hb.1,x⟩⟩
  · split at hp'
    · cases hp'
    · rename_i hb
      obtain ⟨x,y⟩ := (Permissions.cleaned_tokens ..).1 hp'
      exact ⟨y,Or.inl ⟨hb,x⟩⟩

end Iroha.Isi.Account.Rekey.Whole
