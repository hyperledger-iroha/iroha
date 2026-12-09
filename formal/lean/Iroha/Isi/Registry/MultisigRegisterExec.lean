import Iroha.Isi.Registry.AccountCreation
import Iroha.Isi.Registry.SignatorySafety

/-! MultisigRegister. An existing account is reconciled only with an identical policy, home and
universal identity. A new one is registered under the *named* identity by any signer and then
rekeyed to the identity derived from the specification. `derived` says whether the root selects the
release addition `iroha.multisig.derived_registration.v1`: the named identity must then be the
derived one, and only the account itself changes its TTL. `creation` is refreshed from the shared
tables before the nested registration and absorbed afterwards. -/
namespace Iroha.Isi.Registry.MultisigRegister
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens refreshSigners absorbSigners bounds Kept)
open Iroha.Isi.Account.Alias (Check check need readResult readResult_ok readResult_within)
open Signatory (Ready controller)

structure State where
  whole : Whole.State
  creation : AccountCreation.State
  derived : Bool

structure Args where
  account : AccountId
  home : Option Nat
  spec : Native.Spec
  uaid : Option Nat

def refresh (s : State) : State := {s with creation := {s.creation with
  retiredRetail := fun a => (s.whole.retail.retired a).isSome
  details := fun a => (s.whole.data a).map fun d => ⟨a,d.metadata,s.whole.dir.bindings.uaid a,d.opaqueIds⟩
  dir := s.whole.dir, maintenance := s.whole.retail.m, reopen := s.whole.fees}}

def absorb (s : State) : State := {s with whole := {s.whole with
  dir := s.creation.dir, retail := {s.whole.retail with m := s.creation.maintenance}
  data := fun a => match s.creation.details a with
    | some i => some ((s.whole.data a).getD ⟨i.metadata,i.opaqueIds⟩)
    | none => s.whole.data a}}

def creationLens : Lens State AccountCreation.State where
  get := State.creation
  put s c := {s with creation := c}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def wholeLens : Lens State Whole.State where
  get := State.whole
  put s w := {s with whole := w}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def wholeWorld (w : World State) : World Whole.State := ⟨w.ledger,w.authz,w.fam.whole⟩

/-- The successor's condition on the named identity. -/
def anchored (c : Codec) (i : Args) (selected : Bool) : Check Unit :=
  if selected then do
    let ctl ← controller c.members.toNativeCodec i.spec
    check (c.members.account ctl == i.account) .unauthorized
  else .ok ()

/-- Reads of the replay branch. -/
def replayed (c : Codec) (who : AccountId) (i : Args) (selected : Bool) (w : World Whole.State) :
    Check Native.Record := do
  let ctl ← controller c.members.toNativeCodec i.spec
  check (c.members.account ctl == i.account) .unauthorized
  check (w.fam.dir.bindings.uaid i.account == i.uaid) .unauthorized
  let r ← need (← Native.read c.members.toNativeCodec (nativeWorld w) i.account) .unauthorized
  check (r.home == i.home) .unauthorized
  check (r.spec.signatories == i.spec.signatories && r.spec.quorum == i.spec.quorum) .unauthorized
  check (!selected || r.spec.ttl == i.spec.ttl || who == i.account) .unauthorized
  return r

def reconcile (c : Codec) (who : AccountId) (i : Args) (r : Native.Record) : Prog Whole.State Unit := do
  modifyFam (refreshSigners c)
  (Members.reconcile c.members who i.account (some r) (some ⟨i.account,i.home,i.spec⟩)).lift membersLens
  let v ← view
  setFam (absorbSigners v.ledger v.fam)

/-- `rekey_multisig_account` on the account that was just registered. -/
def derived (c : Codec) (i : Args) (w : World Whole.State) : Check Ready := do
  check (i.spec.signatories.all fun m => (c.members.single m.1).isSome) .unauthorized
  let ctl ← controller c.members.toNativeCodec i.spec
  let policy ← need (Admission.cutPolicy w.fam.admission) .policy
  check (Admission.allAdmitted c.members.toCodec policy ctl) .policy
  let new := c.members.account ctl
  let next : Native.Record := ⟨new,i.home,i.spec⟩
  if new == i.account then return ⟨next,next⟩
  check (!w.ledger.account new) .alreadyExists
  check (Multisig.candidates c.multisig i.account w.fam.proposals).isEmpty .unauthorized
  return ⟨next,next⟩

/-- First native record and signatories of the registered account. No role is written. -/
def members (c : Codec) (who : AccountId) (r : Native.Record) : Prog Whole.State Unit := do
  modifyFam (refreshSigners c)
  (do Members.store c.members none r
      Signatory.membership c.members (.add 0) who ⟨0⟩ r : Prog Members.State Unit).lift membersLens
  let v ← view
  setFam (absorbSigners v.ledger v.fam)

def payload (i : Args) : AccountCreation.Payload := ⟨⟨i.account,[],i.uaid,[]⟩,none⟩

def create (who : AccountId) (i : Args) : Prog State Unit := do
  modifyFam refresh
  (AccountCreation.exec who (payload i)).lift creationLens
  modifyFam absorb

def fresh (c : Codec) (who : AccountId) (i : Args) : Prog State Unit := do
  create who i
  let m ← view
  let r ← readResult (derived c i (wholeWorld m))
  (Signatory.identity c i.account r).lift wholeLens
  (members c who r.next).lift wholeLens

def exec (c : Codec) (who : AccountId) (i : Args) : Prog State Unit := do
  let w ← view
  readResult (Signatory.validate c (wholeWorld w) i.spec)
  readResult (anchored c i w.fam.derived)
  if w.ledger.account i.account then do
    let r ← readResult (replayed c who i w.fam.derived (wholeWorld w))
    (reconcile c who i r).lift wholeLens
  else fresh c who i

/-- The nested registration, relative to refreshed tables. -/
def Created (who : AccountId) (i : Args) (w v : World State) : Prop :=
  ∃ n, AccountCreation.Registered who (payload i) ⟨w.ledger,w.authz,(refresh w.fam).creation⟩ n ∧
    v = ⟨n.ledger,n.authz,absorb {refresh w.fam with creation := n.fam}⟩

theorem create_ok (who i) (w v : World State) {u : Unit} :
    (create who i).run w = .ok (u,v) ↔ Created who i w v := by
  cases u
  simp only [create,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok]
  constructor
  · rintro ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,hn,rfl⟩,rfl⟩
    exact ⟨n,(AccountCreation.ok ..).1 hn,rfl⟩
  · rintro ⟨n,hn,rfl⟩
    exact ⟨(),_,rfl,(),_,⟨n,(AccountCreation.ok ..).2 hn,rfl⟩,rfl⟩

/-- A new registration: the named identity is created, rekeyed and populated. -/
def Fresh (c : Codec) (who : AccountId) (i : Args) (w v : World State) : Prop :=
  ∃ m, Created who i w m ∧ ∃ r, derived c i (wholeWorld m) = .ok r ∧
  ∃ x, Signatory.Identity c i.account r (wholeWorld m) x ∧
  ∃ y, (members c who r.next).run x = .ok ((),y) ∧ v = ⟨y.ledger,y.authz,{m.fam with whole := y.fam}⟩

theorem fresh_ok (c who i) (w v : World State) {u : Unit} :
    (fresh c who i).run w = .ok (u,v) ↔ Fresh c who i w v := by
  cases u
  simp only [fresh,bind_ok_iff,view_ok_iff,readResult_ok,Whole.lift_ok]
  constructor
  · rintro ⟨⟨⟩,m,hm,_,_,⟨rfl,rfl⟩,r,_,⟨hr,rfl⟩,⟨⟩,_,⟨x,hx,rfl⟩,y,hy,rfl⟩
    exact ⟨_,(create_ok ..).1 hm,r,hr,x,(Signatory.identity_ok ..).1 hx,y,hy,rfl⟩
  · rintro ⟨m,hm,r,hr,x,hx,y,hy,rfl⟩
    exact ⟨(),m,(create_ok ..).2 hm,_,_,⟨rfl,rfl⟩,r,_,⟨hr,rfl⟩,(),_,
      ⟨x,(Signatory.identity_ok ..).2 hx,rfl⟩,y,hy,rfl⟩

def Done (c : Codec) (who : AccountId) (i : Args) (w v : World State) : Prop :=
  Signatory.validate c (wholeWorld w) i.spec = .ok () ∧ anchored c i w.fam.derived = .ok () ∧
  ((w.ledger.account i.account = true ∧ ∃ r, replayed c who i w.fam.derived (wholeWorld w) = .ok r ∧
      ∃ x, (reconcile c who i r).run (wholeWorld w) = .ok ((),x) ∧
        v = ⟨x.ledger,x.authz,{w.fam with whole := x.fam}⟩) ∨
   (w.ledger.account i.account = false ∧ Fresh c who i w v))

theorem exec_ok (c who i) (w v : World State) :
    (exec c who i).run w = .ok ((),v) ↔ Done c who i w v := by
  simp only [exec,bind_ok_iff,view_ok_iff,readResult_ok,Done]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨hv,rfl⟩,⟨⟩,_,⟨ha,rfl⟩,h⟩
    refine ⟨hv,ha,?_⟩
    split at h
    · rename_i live
      obtain ⟨r,_,hp,hl⟩ := bind_ok_iff.1 h
      obtain ⟨hr,rfl⟩ := (readResult_ok ..).1 hp
      obtain ⟨x,hx,rfl⟩ := Whole.lift_ok.1 hl
      exact Or.inl ⟨live,r,hr,x,hx,rfl⟩
    · rename_i live
      exact Or.inr ⟨by simpa using live,(fresh_ok ..).1 h⟩
  · rintro ⟨hv,ha,h⟩
    refine ⟨w,w,⟨rfl,rfl⟩,(),w,⟨hv,rfl⟩,(),w,⟨ha,rfl⟩,?_⟩
    rcases h with ⟨live,r,hr,x,hx,rfl⟩ | ⟨live,h⟩
    · rw [if_pos live]
      exact bind_ok_iff.2 ⟨r,w,(readResult_ok ..).2 ⟨hr,rfl⟩,Whole.lift_ok.2 ⟨x,hx,rfl⟩⟩
    · rw [if_neg (by simp [live])]
      exact (fresh_ok ..).2 h

end Iroha.Isi.Registry.MultisigRegister
