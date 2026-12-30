import Iroha.Isi.Account.ControllerReplaceFacts
import Iroha.Isi.Registry.ControllerAuthority

/-! AddSignatory, RemoveSignatory and SetAccountQuorum: Initial authority by active lineage or
the exact controller token, the strict native record, the edited specification with its quorum
and graph checks, the identity change derived from it, and the membership and role writes.
`authority` projects the alias, lease and continuity rows read before the first write. -/
namespace Iroha.Isi.Registry.Signatory
open Iroha.Isi.Account.Rekey
open Iroha.Isi.Account.Rekey.Whole (Codec nativeWorld membersLens refreshSigners absorbSigners rekey Rekeyed)
open Iroha.Isi.Account.Alias (Check check need put readResult readResult_ok readResult_within)

structure State where
  whole : Whole.State
  authority : Controller.AuthorityState

inductive Edit where
  | add (key : Nat)
  | remove (key : Nat)
  | quorum (q : UInt16) (nonzero : q ≠ 0)

def signer (c : Codec) (key : Nat) : AccountId := c.members.account (.single key)

/-- The map entry order is the canonical account order of the native record. -/
def insert (c : Codec) (ms : List (AccountId × UInt8)) (a : AccountId) : List (AccountId × UInt8) :=
  ((a,1) :: ms).mergeSort (fun x y => c.members.rank x.1 ≤ c.members.rank y.1)

/-- Removing a signer lowers an unreachable quorum to the remaining weight. -/
def edited (c : Codec) (e : Edit) (s : Native.Spec) : Check Native.Spec :=
  match e with
  | .add key => do
    check (!s.signatories.any (·.1 == signer c key)) .malformed
    return {s with signatories := insert c s.signatories (signer c key)}
  | .remove key => do
    check (s.signatories.any (·.1 == signer c key)) .malformed
    let rest := s.signatories.filter (·.1 != signer c key)
    let total := Native.weight {s with signatories := rest}
    if 0 < total && total < s.quorum.toNat then
      check (total < 2^16) .malformed
      return {s with signatories := rest, quorum := UInt16.ofNat total}
    else return {s with signatories := rest}
  | .quorum q _ => .ok {s with quorum := q}

/-- A single-key signer with a stored native record never satisfies that record's own identity
check, so the recursive graph visit reduces to the records of the direct signers. -/
def graph (c : Codec) (w : World Whole.State) : List (AccountId × UInt8) → Check Unit
  | [] => .ok ()
  | (a,_) :: rest => do
    if w.ledger.account a then
      let _ ← Native.read c.members.toNativeCodec (nativeWorld w) a
      graph c w rest
    else graph c w rest

/-- The quorum and single-key checks are those `MultisigPolicy::new` makes when the edit builds the
new policy (`policy_with_signatory`, `policy_without_signatory`, `policy_with_threshold`) or the
registration's policy is decoded, before `validate_registration` visits the signatory graph; the
refusal label is not modelled. -/
def validate (c : Codec) (w : World Whole.State) (s : Native.Spec) : Check Unit := do
  check (s.quorum.toNat ≤ Native.weight s % 2^32) .unauthorized
  check (s.signatories.all fun m => (c.members.single m.1).isSome) .unauthorized
  graph c w s.signatories.reverse

/-- `MultisigPolicy::new`: positive weights, distinct sorted keys, reachable threshold. -/
def controller (c : Native.Codec) (spec : Native.Spec) : Check Admission.Controller := do
  let members ← spec.signatories.mapM fun (account,w) => do
    let key ← need (c.single account) .policy
    check (w != 0)
    let rank ← need (c.keyOrdering key) .malformed
    return (rank,key,w.toUInt16)
  let sorted := members.mergeSort (fun a b => a.1 ≤ b.1)
  check (!sorted.isEmpty && sorted.length ≤ 65535 && spec.quorum != 0)
  check ((sorted.map Prod.fst).eraseDups.length == sorted.length)
  check (spec.quorum.toNat ≤ Native.weight spec)
  return .multisig spec.quorum (sorted.map Prod.snd)

structure Ready where
  prior : Native.Record
  next : Native.Record

/-- Everything read before the first write. -/
def prepared (c : Codec) (e : Edit) (w : World Whole.State) (target : AccountId) : Check Ready := do
  check (w.ledger.account target) .notFound
  let r ← need (← Native.read c.members.toNativeCodec (nativeWorld w) target) .notFound
  let spec ← edited c e r.spec
  validate c w spec
  let ctl ← controller c.members.toNativeCodec spec
  let policy ← need (Admission.cutPolicy w.fam.admission) .policy
  check (Admission.allAdmitted c.members.toCodec policy ctl) .policy
  let new := c.members.account ctl
  if new == target then return ⟨r,⟨target,r.home,spec⟩⟩
  check (!w.ledger.account new) .alreadyExists
  check (Multisig.candidates c.multisig target w.fam.proposals).isEmpty .unauthorized
  return ⟨r,⟨new,r.home,spec⟩⟩

def dropNative (a : AccountId) (s : Whole.State) : Whole.State :=
  {s with native := {s.native with native := put s.native.native a none}}

/-- An unchanged identity needs no rekey and keeps its native row until it is stored again. -/
def identity (c : Codec) (target : AccountId) (r : Ready) : Prog Whole.State Unit :=
  if r.next.account = target then pure () else do
    rekey c target r.next.account r.prior.home
    modifyFam (dropNative target)

def Identity (c : Codec) (target : AccountId) (r : Ready) (w v : World Whole.State) : Prop :=
  (r.next.account = target ∧ v = w) ∨ (r.next.account ≠ target ∧ ∃ m, Rekeyed c target r.next.account r.prior.home w m ∧
    v = {m with fam := dropNative target m.fam})

theorem identity_ok (c target r) (w v : World Whole.State) {u : Unit} :
    (identity c target r).run w = .ok (u,v) ↔ Identity c target r w v := by
  cases u
  unfold identity Identity
  by_cases h : r.next.account = target
  · rw [if_pos h,pure_ok_iff]
    simp [h]
  · rw [if_neg h,bind_ok_iff]
    simp only [Whole.rekey_ok,modifyFam_ok_iff]
    constructor
    · rintro ⟨⟨⟩,m,hm,rfl⟩; exact Or.inr ⟨h,m,hm,rfl⟩
    · rintro (⟨e,_⟩ | ⟨_,m,hm,rfl⟩)
      · exact absurd e h
      · exact ⟨(),m,hm,rfl⟩

/-- Role work after the native record was stored. -/
def membership (c : Members.Codec) (e : Edit) (who : AccountId) (sgn : AccountId) (r : Native.Record) :
    Prog Members.State Unit :=
  match e with
  | .add _ => do
    let w ← view
    let owner ← readResult (Members.domainOwner w.fam r.home r.account)
    seq (r.spec.signatories.map (fun m => Members.registerSigner owner r.account m.1))
    let m ← view
    let owner ← readResult (Members.domainOwner m.fam r.home r.account)
    (Roles.commit (fun v => Roles.configure c.role v owner r.account r.home
      (r.spec.signatories.map Prod.fst))).lift Members.rolesLens
  | .remove _ =>
    (Roles.commit (fun v => do
      check (v.ledger.account sgn) .notFound
      let v ← Roles.revoke v who sgn (c.role r.home r.account)
      Roles.revoke v who r.account (c.role r.home sgn))).lift Members.rolesLens
  | .quorum .. => pure ()

def signerOf (c : Codec) : Edit → AccountId
  | .add k | .remove k => signer c k
  | .quorum .. => ⟨0⟩

def members (c : Codec) (e : Edit) (who : AccountId) (r : Ready) : Prog Whole.State Unit := do
  modifyFam (refreshSigners c)
  (do Members.store c.members (some r.prior) r.next
      membership c.members e who (signerOf c e) r.next : Prog Members.State Unit).lift membersLens
  let v ← view
  setFam (absorbSigners v.ledger v.fam)

def MembersDone (c : Codec) (e : Edit) (who : AccountId) (r : Ready) (w v : World Whole.State) : Prop :=
  ∃ s n, (Members.store c.members (some r.prior) r.next).run
      (Whole.sub membersLens (Whole.refreshed c w)) = .ok ((),s) ∧
    (membership c.members e who (signerOf c e) r.next).run s = .ok ((),n) ∧
    v = ⟨n.ledger,n.authz,absorbSigners n.ledger (membersLens.put (Whole.refreshed c w).fam n.fam)⟩

theorem members_ok (c e who r) (w v : World Whole.State) {u : Unit} :
    (members c e who r).run w = .ok (u,v) ↔ MembersDone c e who r w v := by
  cases u
  simp only [members,bind_ok_iff,modifyFam_ok_iff,Whole.lift_ok,view_ok_iff,setFam_ok_iff]
  constructor
  · rintro ⟨⟨⟩,_,rfl,⟨⟩,_,⟨n,⟨⟨⟩,s,hs,hn⟩,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩
    exact ⟨s,n,hs,hn,rfl⟩
  · rintro ⟨s,n,hs,hn,rfl⟩
    exact ⟨(),_,rfl,(),_,⟨n,⟨(),s,hs,hn⟩,rfl⟩,_,_,⟨rfl,rfl⟩,rfl⟩

end Iroha.Isi.Registry.Signatory
