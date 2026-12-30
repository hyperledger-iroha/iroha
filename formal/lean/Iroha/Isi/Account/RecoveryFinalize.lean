import Iroha.Isi.Account.RecoveryState
import Iroha.Isi.Registry.MultisigTerminal

/-! Finalization through invalidation of outstanding native proposals. The subsequent controller
replacement has its own ledger and ownership effects. `finish` is the write after that call
returns successfully. These phases alone do not constitute a complete catalog entry. -/
namespace Iroha.Isi.Account.Recovery.Finalize
open Iroha.Isi.Account.Alias (readResult readResult_ok readResult_within put)
abbrev ProposalTables := Iroha.Isi.Registry.Multisig.State

structure Ready where
  owner : AccountId
  policy : Policy
  request : Request

def prepare (n : Name) (gen : Nat) : Prog Recovery.State Ready := do
  let w ← view
  let a ← readResult (active w n)
  let p ← expect (w.fam.policies n) .notFound
  let r ← expect (w.fam.requests n) .notFound
  require (r.generation == gen) .policy
  require (r.status == .pending) .policy
  require (p.reached r.approvals) .policy
  require (r.executeAfter ≤ w.fam.directory.now) .policy
  readResult (lineage w r a)
  pure ⟨a,p,r⟩

def Eligible (w : World Recovery.State) (n : Name) (gen : Nat) (v : Ready) : Prop :=
  active w n = .ok v.owner ∧ w.fam.policies n = some v.policy ∧
  w.fam.requests n = some v.request ∧ v.request.generation = gen ∧ v.request.status = .pending ∧
  v.policy.reached v.request.approvals = true ∧ v.request.executeAfter ≤ w.fam.directory.now ∧
  lineage w v.request v.owner = .ok ()

theorem prepare_ok (n : Name) (gen : Nat) (v : Ready) (w z : World Recovery.State) :
    (prepare n gen).run w = .ok (v,z) ↔ Eligible w n gen v ∧ z = w := by
  cases v with
  | mk owner policy request =>
    isi_ok [prepare,Eligible,readResult_ok,exists_unit_ok,Ready.mk.injEq]
    constructor
    · rintro ⟨a,ha,p,hp,r,hr,hg,hs,hq,ht,hl,rfl,rfl,rfl,rfl⟩
      exact ⟨ha,hp,hr,hg,hs,hq,ht,hl,rfl⟩
    · rintro ⟨ha,hp,hr,hg,hs,hq,ht,hl,rfl⟩
      exact ⟨owner,ha,policy,hp,request,hr,hg,hs,hq,ht,hl,rfl,rfl,rfl,rfl⟩

theorem prepare_within (n : Name) (gen : Nat) : (prepare n gen).Within Effects.none := by
  unfold prepare
  effects [readResult_within]

open Iroha.Isi.Registry.Multisig in
/-- Recovery calls the internal invalidation helper. It does not invoke the owner-only
InvalidateOutstanding instruction. Both use the same scan, deterministic sort and evidence writes. -/
def invalidate (c : Codec) (a : AccountId) : Prog ProposalTables (List Nat) := do
  let w ← view
  Iroha.Isi.Registry.Metadata.checks ((candidates c a w.fam).flatMap (rowGuards c))
  let ps := proposals c a w.fam
  batch c a ps
  pure (ps.map (·.id))

open Iroha.Isi.Registry.Multisig in
theorem invalidate_ok (c : Codec) (a : AccountId) (ids : List Nat) (w z : World ProposalTables) :
    (invalidate c a).run w = .ok (ids,z) ↔
    (∀ g ∈ (candidates c a w.fam).flatMap (rowGuards c), g.1 = true) ∧
    BatchOK c a (proposals c a w.fam) w.fam ∧ ids = (proposals c a w.fam).map (·.id) ∧
    z = {w with fam := batchAfter c a (proposals c a w.fam) w.fam} := by
  isi_ok [invalidate,Iroha.Isi.Registry.Metadata.checks_ok,batch_ok]

open Iroha.Isi.Registry.Multisig in
theorem invalidate_within (c : Codec) (a : AccountId) : (invalidate c a).Within Effects.tables := by
  unfold invalidate
  effects [Iroha.Isi.Registry.Metadata.checks_within, batch_within]

open Iroha.Isi.Registry.Multisig in
theorem invalidated_at_expiry (s : ProposalTables) (p : Proposal) :
    (terminalFor s p).status = .expired ↔ p.expires ≤ s.now := by
  simp only [terminalFor]
  split <;> simp_all

def terminal (r : Request) (ids : List Nat) :=
  {r with invalidated := ids, status := .finalized}

def finish (n : Name) (r : Request) (ids : List Nat) : Prog Recovery.State Unit :=
  modifyFam (fun s => setRequest s n (terminal r ids))

theorem finish_ok (n : Name) (r : Request) (ids : List Nat) (w z : World Recovery.State) :
    (finish n r ids).run w = .ok ((),z) ↔ z = {w with fam := setRequest w.fam n (terminal r ids)} := by
  isi_ok [finish]

theorem quorum_and_timelock (h : (prepare n gen).run w = .ok (v,z)) :
    v.request.generation = gen ∧ v.request.status = .pending ∧
    v.policy.quorum.toNat ≤ v.policy.weight v.request.approvals ∧
    v.request.executeAfter ≤ w.fam.directory.now := by
  obtain ⟨⟨_,_,_,hg,hs,hq,ht,_⟩,_⟩ := (prepare_ok ..).1 h
  exact ⟨hg,hs,by simpa [Policy.reached] using hq,ht⟩

theorem requires_live_lease (h : (prepare n gen).run w = .ok (v,z)) :
    ∃ row, lease w.fam n = .ok row ∧ w.fam.directory.now < row.expiry := by
  have ha := ((prepare_ok ..).1 h).1.1
  obtain ⟨r,hr,hs,_⟩ := active_lease ha
  exact ⟨r,hr,Nat.lt_of_not_ge (fun h => expired_inactive r _ h hs)⟩

end Iroha.Isi.Account.Recovery.Finalize
