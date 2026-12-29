import Iroha.Isi.Registry.AccountCreation
import Iroha.Isi.Registry.SignatorySafety

/-! MultisigRegister. Under every selection the named identity must be the one the specification
derives, checked before anything else; no registration rekeys. An existing account is reconciled only
with an identical policy, home and universal identity. A new one is registered under the named
identity by any signer, with the policy as its controller, which the committed admission policy must
admit. Outside initial genesis the nested registration (`register_account` with reserved record gas)
checks the member count before charging any implicit-creation fee and counting the creation.
A successful registration records the controller. `derived` says whether the root selects the release addition
`iroha.multisig.derived_registration.v1`, which keeps only its TTL rule: only the account itself
changes its TTL. `Native.read` projects the policy of the account's controller record and the TTL of
its native state. `creation` is refreshed from the shared tables before the nested registration and
absorbed afterwards. -/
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

/-- The binding of the named identity, under every selection: the revealed policy derives it. -/
def anchored (c : Codec) (i : Args) : Check Unit := do
  let ctl ← controller c.members.toNativeCodec i.spec
  check (c.members.account ctl == i.account) .unauthorized

/-- Reads of the replay branch. -/
def replayed (c : Codec) (who : AccountId) (i : Args) (selected : Bool) (w : World Whole.State) :
    Check Native.Record := do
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

/-- The controller check of the nested registration (`ensure_registration_controller`), made
before it writes: the binding, then every algorithm of the policy under the committed admission
policy. The record is stored under the named identity. The nested registration then continues
after its controller checks (`AccountCreation.register`); its reserved-metadata and duplicate
checks pass, as the payload has no metadata and the account is absent. -/
def admitted (c : Codec) (i : Args) (w : World Whole.State) : Check Native.Record := do
  let ctl ← controller c.members.toNativeCodec i.spec
  check (c.members.account ctl == i.account) .unauthorized
  let policy ← need (Admission.cutPolicy w.fam.admission) .policy
  check (Admission.allAdmitted c.members.toCodec policy ctl) .policy
  return ⟨i.account,i.home,i.spec⟩

/-- First native record, signatories and roles of the registered account. -/
def members (c : Codec) (who : AccountId) (r : Native.Record) : Prog Whole.State Unit := do
  modifyFam (refreshSigners c)
  (do Members.store c.members none r
      Signatory.membership c.members (.add 0) who ⟨0⟩ r : Prog Members.State Unit).lift membersLens
  let v ← view
  setFam (absorbSigners v.ledger v.fam)

/-- The nested registration reveals the policy's controller. -/
def payload (c : Codec) (i : Args) : AccountCreation.Payload :=
  ⟨⟨i.account,[],i.uaid,[]⟩,none,(controller c.members.toNativeCodec i.spec).toOption⟩

def create (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args) :
    Prog State Unit := do
  modifyFam refresh
  (AccountCreation.register charge who (payload c i)).lift creationLens
  modifyFam absorb

def fresh (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args) :
    Prog State Unit := do
  let w ← view
  let r ← readResult (admitted c i (wholeWorld w))
  create charge c who i
  (members c who r).lift wholeLens

def exec (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args) :
    Prog State Unit := do
  let w ← view
  readResult (anchored c i)
  readResult (Signatory.validate c (wholeWorld w) i.spec)
  if w.ledger.account i.account then do
    let r ← readResult (replayed c who i w.fam.derived (wholeWorld w))
    (reconcile c who i r).lift wholeLens
  else fresh charge c who i

/-- The nested registration, relative to refreshed tables. -/
def Created (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args)
    (w v : World State) : Prop :=
  ∃ n, AccountCreation.Admitted charge who (payload c i) ⟨w.ledger,w.authz,(refresh w.fam).creation⟩ n ∧
    v = ⟨n.ledger,n.authz,absorb {refresh w.fam with creation := n.fam}⟩

theorem create_ok (charge c who i) (w v : World State) {u : Unit} :
    (create charge c who i).run w = .ok (u,v) ↔ Created charge c who i w v := by
  cases u
  simp only [create,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok]
  constructor
  · rintro ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,hn,rfl⟩,rfl⟩
    exact ⟨n,(AccountCreation.register_ok ..).1 hn,rfl⟩
  · rintro ⟨n,hn,rfl⟩
    exact ⟨(),_,rfl,(),_,⟨n,(AccountCreation.register_ok ..).2 hn,rfl⟩,rfl⟩

/-- A new registration: the named identity is admitted, created and populated. -/
def Fresh (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args)
    (w v : World State) : Prop :=
  ∃ r, admitted c i (wholeWorld w) = .ok r ∧ ∃ m, Created charge c who i w m ∧
  ∃ y, (members c who r).run (wholeWorld m) = .ok ((),y) ∧ v = ⟨y.ledger,y.authz,{m.fam with whole := y.fam}⟩

theorem fresh_ok (charge c who i) (w v : World State) {u : Unit} :
    (fresh charge c who i).run w = .ok (u,v) ↔ Fresh charge c who i w v := by
  cases u
  simp only [fresh,bind_ok_iff,view_ok_iff,readResult_ok,Whole.lift_ok]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,r,_,⟨hr,rfl⟩,⟨⟩,m,hm,y,hy,rfl⟩
    exact ⟨r,hr,m,(create_ok ..).1 hm,y,hy,rfl⟩
  · rintro ⟨r,hr,m,hm,y,hy,rfl⟩
    exact ⟨w,w,⟨rfl,rfl⟩,r,w,⟨hr,rfl⟩,(),m,(create_ok ..).2 hm,y,hy,rfl⟩

def Done (charge : AccountCreation.Charge) (c : Codec) (who : AccountId) (i : Args)
    (w v : World State) : Prop :=
  anchored c i = .ok () ∧ Signatory.validate c (wholeWorld w) i.spec = .ok () ∧
  ((w.ledger.account i.account = true ∧ ∃ r, replayed c who i w.fam.derived (wholeWorld w) = .ok r ∧
      ∃ x, (reconcile c who i r).run (wholeWorld w) = .ok ((),x) ∧
        v = ⟨x.ledger,x.authz,{w.fam with whole := x.fam}⟩) ∨
   (w.ledger.account i.account = false ∧ Fresh charge c who i w v))

theorem exec_ok (charge c who i) (w v : World State) :
    (exec charge c who i).run w = .ok ((),v) ↔ Done charge c who i w v := by
  simp only [exec,bind_ok_iff,view_ok_iff,readResult_ok,Done]
  constructor
  · rintro ⟨_,_,⟨rfl,rfl⟩,⟨⟩,_,⟨ha,rfl⟩,⟨⟩,_,⟨hv,rfl⟩,h⟩
    refine ⟨ha,hv,?_⟩
    split at h
    · rename_i live
      obtain ⟨r,_,hp,hl⟩ := bind_ok_iff.1 h
      obtain ⟨hr,rfl⟩ := (readResult_ok ..).1 hp
      obtain ⟨x,hx,rfl⟩ := Whole.lift_ok.1 hl
      exact Or.inl ⟨live,r,hr,x,hx,rfl⟩
    · rename_i live
      exact Or.inr ⟨by simpa using live,(fresh_ok ..).1 h⟩
  · rintro ⟨ha,hv,h⟩
    refine ⟨w,w,⟨rfl,rfl⟩,(),w,⟨ha,rfl⟩,(),w,⟨hv,rfl⟩,?_⟩
    rcases h with ⟨live,r,hr,x,hx,rfl⟩ | ⟨live,h⟩
    · rw [if_pos live]
      exact bind_ok_iff.2 ⟨r,w,(readResult_ok ..).2 ⟨hr,rfl⟩,Whole.lift_ok.2 ⟨x,hx,rfl⟩⟩
    · rw [if_neg (by simp [live])]
      exact (fresh_ok ..).2 h

end Iroha.Isi.Registry.MultisigRegister
