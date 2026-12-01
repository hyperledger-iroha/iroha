import Iroha.Isi.Account.AliasRepair

namespace Iroha.Isi.Account.Alias.Ensure

def grantAfter (i : Intent) (w : World State) : World State :=
  let ps := w.authz.direct i.owner
  let missing := (bundle i).filter (fun p => !ps.contains p)
  if missing.isEmpty then w else
    {w with
      authz := {w.authz with direct := put w.authz.direct i.owner (ps ++ missing)}
      fam := {w.fam with dirtyPermissions := put w.fam.dirtyPermissions i.owner true}}

theorem grant_ok (i w v u) : (grantBundle i).run w = .ok (u,v) ↔
    w.ledger.account i.owner = true ∧ v = grantAfter i w := by
  cases u
  cases h : ((bundle i).filter (fun p => !(w.authz.direct i.owner).contains p)).isEmpty <;>
    isi_ok [grantBundle,grantAfter,h,if_true,if_false,reduceCtorEq]

def Created (a : AccountId) (w v : World State) : Prop :=
  registerChecks w a = .ok () ∧
  ∃ l, (LedgerEvent.account a true).apply w.ledger = .ok l ∧
  ∃ m, ((Iroha.Isi.Account.Reopen.exec w.fam.reopenSource a).lift maintenanceLens).run
      ⟨l,w.authz,inserted w.fam a⟩ = .ok ((),m) ∧ v = {m with fam := refreshed m.fam a}

theorem create_ok (a w v u) : (createAccount a).run w = .ok (u,v) ↔ Created a w v := by
  cases u
  isi_ok [createAccount,Created,readResult_ok]
  have hu (x : Check Unit) : (∃ u, x = .ok u) ↔ x = .ok () := by grind
  simp only [hu]
  grind

def Resource (i : Intent) (w v : World State) : Prop :=
  match i with
  | .dataspace .. => v = w
  | .domain n _ _ a => ∃ s, repairDomain w.fam i.target n a = .ok s ∧ v = {w with fam := s}
  | .account r a _ p => ∃ m, (if w.ledger.account a then m = w else Created a w m) ∧
      ∃ s, repairAccount m r a p = .ok s ∧ v = {m with fam := s}

def Repaired (i : Intent) (w v : World State) : Prop :=
  ∃ m, Resource i w m ∧ m.ledger.account i.owner = true ∧ v = grantAfter i m

theorem repair_ok (i w v u) : (repair i).run w = .ok (u,v) ↔ Repaired i w v := by
  cases u
  cases i with
  | dataspace n d a => isi_ok [repair,Repaired,Resource,grant_ok]
  | domain n t d a =>
    isi_ok [repair,Repaired,Resource,grant_ok,readResult_ok]
    grind
  | account r a c p =>
    cases h : w.ledger.account a <;>
      isi_ok [repair,Repaired,Resource,grant_ok,readResult_ok,create_ok,h,if_true,if_false,reduceCtorEq]
    all_goals grind

end Iroha.Isi.Account.Alias.Ensure
