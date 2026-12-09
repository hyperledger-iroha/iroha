import Iroha.Isi.Registry.PermissionMutations
import Iroha.Isi.Registry.MultisigIdentity
import Iroha.Isi.Registry.ControllerMutation

/-! The existing-account branch of baseline multisig registration. A replay with a different
home, universal identity, signatory map or quorum is rejected before touching any posting.
A successful registration may refresh the transaction TTL. It writes no role: the owner of the
home domain and every signatory must still resolve, and the role tables are unchanged. -/
namespace Iroha.Isi.Registry.MultisigRegisterExisting
open Metadata
open MultisigIdentity (Row)
open MultisigPersistence (Codecs)

def members (r : MultisigIdentity.Row) := (r.spec.members.map Prod.fst).eraseDups

def resolve (w : World Permissions.State) (r : MultisigIdentity.Row) : Guards :=
  (members r).map (fun a => (w.ledger.account a,Err.notFound))

structure State where
  store : MultisigPersistence.State
  permissions : Permissions.State
  uaid : AccountId → Option Nat
  domains : Nat → Option AccountId

def viewRoles (w : World State) : World Permissions.State := ⟨w.ledger,w.authz,w.fam.permissions⟩

def previous (c : Codecs) (w : World State) (r : Row) :=
  (MultisigIdentity.lookup c.toCodecs w.fam.store.names r.account).getD default

def prefixGuards (c : Codecs) (w : World State) (r : Row) : Guards :=
  [(decide (r.spec.quorum.toNat ≤ ControllerPolicy.weight r.spec.members),.policy),
   (r.spec.members.all (fun (a,_) => (c.single a).isSome),.policy)] ++
    ControllerMutation.graphChecks c.toCodecs w.fam.store.names w.ledger r.spec

def existingChecks (c : Codecs) (w : World State) (r : Row) (u : Option Nat) : Guards :=
  let old := previous c w r
  prefixGuards c w r ++ [(w.ledger.account r.account,.notFound)] ++
  MultisigIdentity.policyChecks c.toCodecs r.spec ++
    [(c.deriveAccount r.spec.quorum (MultisigIdentity.encodedMembers c.toCodecs r.spec) == r.account,.policy),
     (w.fam.uaid r.account == u,.policy)] ++
    MultisigIdentity.read c.toCodecs w.fam.store.names w.ledger r.account ++
    [(old.home == r.home,.policy),(old.spec.members == r.spec.members && old.spec.quorum == r.spec.quorum,.policy)] ++
    resolve (viewRoles w) old ++ resolve (viewRoles w) r

def postingGuards (c : Codecs) (old next : Row) (s : MultisigPersistence.State) : List AccountId → Guards
  | [] => []
  | a :: xs => MultisigPersistence.postingChecks c s (some old) next a ++
      postingGuards c old next (MultisigPersistence.post c s (some old) next a) xs

theorem postingGuards_iff (c old next s xs) :
    (∀ g ∈ postingGuards c old next s xs, g.1 = true) ↔ MultisigPersistence.CanSync c (some old) next xs s := by
  induction xs generalizing s with
  | nil => simp [postingGuards,MultisigPersistence.CanSync]
  | cons a xs ih => simp only [postingGuards,MultisigPersistence.CanSync,List.forall_mem_append,ih]

def persisted (c : Codecs) (s : State) (old next : Row) :=
  MultisigPersistence.image c (some old) next (MultisigPersistence.keys (some old) next)
    (MultisigPersistence.record c s.store next)

/-- The owner of the home domain, which must resolve; a domainless multisig needs none. -/
def homeOwner (s : State) (r : Row) : Option AccountId :=
  match r.home with | none => some r.account | some d => s.domains d

def guards (c : Codecs) (w : World State) (r : Row) (u : Option Nat) : Guards :=
  let old := previous c w r
  let start := MultisigPersistence.record c w.fam.store r
  existingChecks c w r u ++ [(w.ledger.account r.account,.notFound),((c.encodeRow r).isSome,.malformed)] ++
    postingGuards c old r start (MultisigPersistence.keys (some old) r) ++
    [((homeOwner w.fam r).isSome,.notFound)] ++ resolve (viewRoles w) r

def after (c : Codecs) (w : World State) (r : Row) : World State :=
  {w with fam := {w.fam with store := persisted c w.fam (previous c w r) r}}

def existing (c : Codecs) (_caller : AccountId) (r : Row) (u : Option Nat) : Prog State Unit := do
  let w ← view
  checks (guards c w r u)
  let v := after c w r
  setAuthz v.authz
  setFam v.fam

theorem existing_ok (c a r u) (w v : World State) :
    (existing c a r u).run w = .ok ((),v) ↔ (∀ g ∈ guards c w r u, g.1 = true) ∧ v = after c w r := by
  isi_ok [existing,checks_ok,after]

/-- Registration of an existing multisig leaves the role tables and the permission state as
they were. -/
theorem existing_writes_no_role {c a r u w v} (h : (existing c a r u).run w = .ok ((),v)) :
    v.authz = w.authz ∧ v.fam.permissions = w.fam.permissions := by
  obtain ⟨_,rfl⟩ := (existing_ok ..).1 h
  exact ⟨rfl,rfl⟩

theorem existing_within (c a r u) : (existing c a r u).Within Permissions.bounds := by
  exact Prog.Within.bind Prog.Within.view (fun _ => Prog.Within.bind (checks_within _)
    (fun _ => Prog.Within.bind (Prog.Within.setAuthz rfl _) (fun _ => Prog.Within.setFam rfl _)))

theorem existing_permissionless {c a r u w v} (h : (existing c a r u).run w = .ok ((),v)) (b : AccountId) :
    (existing c b r u).run w = .ok ((),v) := h

theorem immutable_registration {c a r u w v} (h : (existing c a r u).run w = .ok ((),v)) :
    let old := previous c w r
    w.fam.uaid r.account = u ∧ old.home = r.home ∧ old.spec.members = r.spec.members ∧
      old.spec.quorum = r.spec.quorum ∧ v.ledger = w.ledger := by
  obtain ⟨hs,rfl⟩ := (existing_ok ..).1 h
  have hu := hs (w.fam.uaid r.account == u,.policy) (by simp [guards,existingChecks])
  have hh := hs ((previous c w r).home == r.home,.policy) (by simp [guards,existingChecks])
  have hp := hs ((previous c w r).spec.members == r.spec.members && (previous c w r).spec.quorum == r.spec.quorum,.policy)
    (by simp [guards,existingChecks])
  exact ⟨beq_iff_eq.mp hu, beq_iff_eq.mp hh, beq_iff_eq.mp (Bool.and_eq_true_iff.mp hp).1,
    beq_iff_eq.mp (Bool.and_eq_true_iff.mp hp).2, rfl⟩

end Iroha.Isi.Registry.MultisigRegisterExisting
