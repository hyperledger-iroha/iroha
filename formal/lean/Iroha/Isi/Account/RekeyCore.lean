import Iroha.Isi.Account.RekeyState

/-! `rekey_account_id`: all reads and refusals, the retail settlement between the destination
check and the writes, and every table write in order. Permission-cache invalidation, quantity
capture and lifecycle journals follow the phase models. -/
namespace Iroha.Isi.Account.Rekey.Whole
open Iroha.Isi.Account.Alias (Bindings Check check readResult readResult_ok readResult_within)

/-- Reads between the destination check and the settlement. -/
structure Ready where
  plan : Preflight.Plan
  grantees : List AccountId
  triggers : Triggers.State

def prepare (c : Codec) (old new : AccountId) (home : Option Nat) : Prog State Ready := do
  let w ← view
  let plan ← readResult (Preflight.scan c.pre (preflightView w) old new home)
  checkDestinations new plan.assets
  let (pairs,t) ← readResult (Triggers.plan c.filters w.fam.triggers old new)
  return ⟨plan,Permissions.migratedGrantees old w.authz pairs,t⟩

structure Prepared (c : Codec) (old new : AccountId) (home : Option Nat) (w : World State) (r : Ready) : Prop where
  scan : Preflight.scan c.pre (preflightView w) old new home = .ok r.plan
  clear : ∀ p ∈ r.plan.assets, w.ledger.bal (p.key new) = none
  triggers : ∃ pairs, Triggers.plan c.filters w.fam.triggers old new = .ok (pairs,r.triggers) ∧
    r.grantees = Permissions.migratedGrantees old w.authz pairs

theorem prepare_ok (c old new home) (w v : World State) (r : Ready) :
    (prepare c old new home).run w = .ok (r,v) ↔ Prepared c old new home w r ∧ v = w := by
  simp only [prepare,bind_ok_iff,view_ok_iff,readResult_ok,pure_ok_iff]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,plan,_,⟨hs,rfl⟩,⟨⟩,_,hc,⟨pairs,t⟩,_,⟨ht,rfl⟩,rfl,rfl⟩
    obtain ⟨clear,rfl⟩ := (checkDestinations_ok ..).1 hc
    exact ⟨⟨hs,clear,pairs,ht,rfl⟩,rfl⟩
  · rintro ⟨⟨hs,hc,pairs,ht,hg⟩,rfl⟩
    obtain ⟨plan,grantees,triggers⟩ := r
    exact ⟨_,_,⟨rfl,rfl⟩,plan,_,⟨hs,rfl⟩,(),_,(checkDestinations_ok ..).2 ⟨hc,rfl⟩,
      (pairs,triggers),_,⟨ht,rfl⟩,by rw [← hg],rfl⟩

/-- Retail settlement, reward-beneficiary revision with its evidence budget, and the mandatory
governance-source capacity. The settlement is the only phase before the switch that moves value. -/
def settle (c : Codec) (old new : AccountId) : Prog State Unit := do
  let w ← view
  (Retail.prepare c.retail w.fam.fees old new).lift retailLens
  (Rewards.exec c.rewards old new).lift rewardsLens
  let m ← view
  readResult (Evidence.validate c.evidence c.rewards m.fam.rewards m.ledger)
  (Fastpq.exec c.fastpq old new).lift fastpqLens

structure Settled (c : Codec) (old new : AccountId) (w v : World State) : Prop where
  steps : ∃ n, (Retail.prepare c.retail w.fam.fees old new).run (sub retailLens w) = .ok ((),n) ∧
    ∃ r, Rewards.plan c.rewards (sub rewardsLens (merge retailLens w n)) old new = .ok r ∧
      v = ⟨n.ledger,n.authz,{w.fam with retail := n.fam, rewards := r}⟩
  evidence : Evidence.validate c.evidence c.rewards v.fam.rewards v.ledger = .ok ()
  frozen : Fastpq.validate c.fastpq v.fam.fastpq.frozen v.fam.fastpq.groups old new = .ok ()
  current : Fastpq.validate c.fastpq v.fam.fastpq.current v.fam.fastpq.groups old new = .ok ()

theorem settle_ok (c old new) (w v : World State) {u : Unit} :
    (settle c old new).run w = .ok (u,v) ↔ Settled c old new w v := by
  cases u
  simp only [settle,bind_ok_iff,view_ok_iff,lift_ok,readResult_ok]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨n,hn,rfl⟩,⟨⟩,_,⟨_,hx,rfl⟩,_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨he,rfl⟩,_,hf,rfl⟩
    obtain ⟨r,hr,rfl⟩ := (Rewards.exec_ok ..).1 hx
    obtain ⟨f,g,rfl⟩ := (Fastpq.exec_ok ..).1 hf
    exact ⟨⟨n,hn,r,hr,rfl⟩,he,f,g⟩
  · rintro ⟨⟨n,hn,r,hr,rfl⟩,he,hf,hg⟩
    exact ⟨_,_,⟨rfl,rfl⟩,(),_,⟨n,hn,rfl⟩,(),_,⟨_,(Rewards.exec_ok ..).2 ⟨r,hr,rfl⟩,rfl⟩,_,_,⟨rfl,rfl⟩,(),_,
      ⟨he,rfl⟩,_,(Fastpq.exec_ok ..).2 ⟨hf,hg,rfl⟩,rfl⟩

/-- Trigger rows, inbound permissions, the account row, aliases, continuity, leases, UAID
memberships, the transaction sequence, direct grants and roles. -/
def switched (c : Codec) (r : Ready) (old new : AccountId) (w : World State) : World State :=
  let s := w.fam
  let (z,t) := Permissions.clean c.decoder old w.authz s.roles.toTables
  let l := AccountRows.accounts w.ledger old new
  let rows := AccountRows.copied ⟨s.data,s.dir.bindings,s.native,s.sequence⟩ old new
  let (leases,b) := Leases.applyPlan l s.leases rows.aliases new r.plan.jobs r.plan.histories
  let dir := Directory.rebuild {s.dir with bindings := b} old new (b.uaid new)
  let seq := AccountRows.sequences old new rows
  let (z,t) := Permissions.migrate old new r.plan.oldRole r.plan.newRole z t
  ⟨l,z,{s with triggers := r.triggers, data := rows.data, native := rows.native
               leases, dir, sequence := seq.sequence, roles := {s.roles with toTables := t}}⟩

def switch (c : Codec) (r : Ready) (old new : AccountId) : Prog State Unit := do
  let w ← view
  let v := switched c r old new w
  ledger (.account old false)
  ledger (.account new true)
  setAuthz v.authz
  setFam v.fam

theorem switch_ok (c r old new) (w v : World State) {u : Unit} :
    (switch c r old new).run w = .ok (u,v) ↔ v = switched c r old new w := by
  cases u
  show (Except.ok ((),_) : Except Err _) = _ ↔ _
  simp only [Except.ok.injEq,Prod.mk.injEq,true_and]
  exact eq_comm

/-- Objects with an owner column and the rows updated before the bond entitlements. -/
def owned (c : Codec) (old new : AccountId) (s : State) : State :=
  {s with owners := Ownership.after s.owners old new, refs := References.beforeBonds c.order old new s.refs}

/-- Remaining reference rows and the migrated global-trigger capability. -/
def referenced (c : Codec) (r : Ready) (old new : AccountId) (w : World State) : World State :=
  let (z,t) := Permissions.restoreCapabilities old new r.grantees w.authz w.fam.roles.toTables
  ⟨w.ledger,z,{w.fam with refs := References.afterBonds c.order old new w.fam.refs
                          roles := {w.fam.roles with toTables := t}}⟩

def finish (c : Codec) (r : Ready) (old new : AccountId) : Prog State Unit := do
  (Indexes.rows r.plan.assets old new r.plan.assets).lift indexLens
  let w ← view
  (Retail.finish c.retail w.fam.fees old new).lift retailLens
  modifyFam (owned c old new)
  (Bonds.moveRights old new).lift bondsLens
  let m ← view
  setAuthz (referenced c r old new m).authz
  setFam (referenced c r old new m).fam

def Finished (c : Codec) (r : Ready) (old new : AccountId) (w v : World State) : Prop :=
  ∃ n, (Indexes.rows r.plan.assets old new r.plan.assets).run (sub indexLens w) = .ok ((),n) ∧
  ∃ t, Retail.finishPlan c.retail w.fam.fees w.fam.retail old new = .ok t ∧
  ∃ rs, Bonds.applyEntitlements new (Bonds.toMove w.fam.bonds old) w.fam.bonds.rights = .ok rs ∧
    v = referenced c r old new ⟨n.ledger,n.authz,{owned c old new {w.fam with indexes := n.fam, retail := t} with
      bonds := {w.fam.bonds with bonds := Bonds.nextBonds w.fam.bonds old new, rights := rs}}⟩

theorem finish_ok (c r old new) (w v : World State) {u : Unit} :
    (finish c r old new).run w = .ok (u,v) ↔ Finished c r old new w v := by
  cases u
  simp only [finish,bind_ok_iff,view_ok_iff,lift_ok,modifyFam_ok_iff,setAuthz_ok_iff,setFam_ok_iff]
  constructor
  · rintro ⟨⟨⟩,_,⟨n,hn,rfl⟩,_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨_,hf,rfl⟩,_,_,rfl,⟨⟩,_,⟨_,hb,rfl⟩,_,_,⟨rfl,rfl⟩,_,_,rfl,rfl⟩
    obtain ⟨t,ht,rfl⟩ := (Retail.finish_ok ..).1 hf
    obtain ⟨rs,hr,rfl⟩ := (Bonds.moveRights_ok ..).1 hb
    exact ⟨n,hn,t,ht,rs,hr,rfl⟩
  · rintro ⟨n,hn,t,ht,rs,hr,rfl⟩
    exact ⟨(),_,⟨n,hn,rfl⟩,_,_,⟨rfl,rfl⟩,(),_,⟨_,(Retail.finish_ok ..).2 ⟨t,ht,rfl⟩,rfl⟩,(),_,rfl,(),_,
      ⟨_,(Bonds.moveRights_ok ..).2 ⟨rs,hr,rfl⟩,rfl⟩,_,_,⟨rfl,rfl⟩,(),_,rfl,rfl⟩

def rekey (c : Codec) (old new : AccountId) (home : Option Nat) : Prog State Unit := do
  let r ← prepare c old new home
  settle c old new
  switch c r old new
  finish c r old new

/-- Exact condition and result of `rekey_account_id`. -/
def Rekeyed (c : Codec) (old new : AccountId) (home : Option Nat) (w v : World State) : Prop :=
  ∃ r, Prepared c old new home w r ∧ ∃ m, Settled c old new w m ∧
    Finished c r old new (switched c r old new m) v

theorem rekey_ok (c old new home) (w v : World State) {u : Unit} :
    (rekey c old new home).run w = .ok (u,v) ↔ Rekeyed c old new home w v := by
  cases u
  simp only [rekey,bind_ok_iff,prepare_ok,settle_ok,switch_ok,finish_ok,Rekeyed]
  constructor
  · rintro ⟨r,_,⟨hp,rfl⟩,⟨⟩,m,hm,⟨⟩,_,rfl,hf⟩
    exact ⟨r,hp,m,hm,hf⟩
  · rintro ⟨r,hp,m,hm,hf⟩
    exact ⟨r,_,⟨hp,rfl⟩,(),m,hm,(),_,rfl,hf⟩

def bounds : Effects := {fam := true, authz := true, moves := true, registers := true}

theorem transfers_within {p : Prog σ α} (h : p.Within Effects.transfers) : p.Within bounds :=
  Prog.Within.mono (c := Effects.transfers) (c' := bounds) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [Effects.transfers,bounds,Effects.allows]) h

theorem tables_within {p : Prog σ α} (h : p.Within Effects.tables) : p.Within bounds :=
  Prog.Within.mono (c := Effects.tables) (c' := bounds) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [Effects.tables,bounds,Effects.allows]) h

theorem none_within {p : Prog σ α} (h : p.Within Effects.none) : p.Within bounds :=
  Prog.Within.mono (c := Effects.none) (c' := bounds) (fun _ => rfl) (fun _ => rfl)
    (by intro e; cases e <;> simp [Effects.none,bounds,Effects.allows]) h

end Iroha.Isi.Account.Rekey.Whole
