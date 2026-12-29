import Iroha.Isi.Witness.AccountRekeyBase
import Iroha.Isi.Witness.AccountRekeySort
import Iroha.Isi.Registry.MultisigRegisterTakeover

/-! Success witnesses of multisig registration. Bob submits a 2-of-2 specification of alice and carol
with universal identity 6. Under either selection a registration naming the identity the
specification derives creates it, revealing the policy as its controller, recording it, paying the
(default, absent) implicit-creation fee and counting one creation; one naming the unregistered
account 50 is refused. Carol's account,
the native record, the two postings and the multisig and signatory roles are created. The derived
account then replays its registration to change the TTL of its native record. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey Iroha.Isi.Registry

def registerArgs : MultisigRegister.Args := ⟨⟨50⟩, none, specOf [alice, carol] 2, some 6⟩

def creation : AccountCreation.State :=
  {(by fill_empty : AccountCreation.State) with
    beforePolicy := some [1], accountClass := fun _ => .multisig, recordBound := fun _ _ => true
    executionRoot := some .global}

/-- The fee program; the default admission policy charges no fee. -/
def noFee : AccountCreation.Charge := fun _ _ _ => pure ()

def registerWorld : World MultisigRegister.State :=
  ⟨ledgerOf [] alice, noAuthz,
   ⟨{base with dir := {base.dir with accounts := (ledgerOf [] alice).account}}, creation, false⟩⟩

/-- The world whose root selects the successor. -/
def successorWorld : World MultisigRegister.State :=
  {registerWorld with fam := {registerWorld.fam with derived := true}}

/-- The registration of the identity the specification derives. -/
def derivedArgs : MultisigRegister.Args := {registerArgs with account := idOf registerArgs.spec}

theorem multisig_register_succeeds :
    (MultisigRegister.exec noFee codec bob derivedArgs).succeeds registerWorld = true := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.create MultisigRegister.payload MultisigRegister.admitted
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

theorem derived_register_succeeds :
    (MultisigRegister.exec noFee codec bob derivedArgs).succeeds successorWorld = true := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.create MultisigRegister.payload MultisigRegister.admitted
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

/-- A registration naming another identity is refused under either selection. -/
theorem foreign_register_refused :
    (MultisigRegister.exec noFee codec bob registerArgs).succeeds registerWorld = false ∧
    (MultisigRegister.exec noFee codec bob registerArgs).succeeds successorWorld = false := by
  unfold MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh MultisigRegister.create MultisigRegister.payload MultisigRegister.admitted
    MultisigRegister.members Signatory.controller Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

private def weightedMember : Native.Spec := ⟨[(alice, 2)], 2, 3600⟩

private def registerSpec (s : Native.Spec) : Prog MultisigRegister.State Unit :=
  MultisigRegister.exec noFee codec bob ⟨idOf s, none, s, none⟩

private def privateCreation : AccountCreation.State := {creation with executionRoot := some .dataspace}

private def privateWorld : World MultisigRegister.State :=
  {registerWorld with fam := {registerWorld.fam with creation := privateCreation}}

/-- The nested registration applies the same member count independently of threshold.
An existing native record can still be replayed on a private root with implicit receipt. -/
theorem nested_multisig_admission :
    (registerSpec weightedMember).succeeds registerWorld = true ∧
    (registerSpec weightedMember).succeeds privateWorld = false ∧
    (registerSpec (specOf [alice, carol] 1)).succeeds privateWorld = true ∧
    (registerSpec weightedMember).succeeds
      ⟨ledgerOf [idOf weightedMember] (idOf weightedMember), msAuthz weightedMember,
       ⟨msState weightedMember, privateCreation, true⟩⟩ = true := by
  unfold registerSpec MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh
    MultisigRegister.create MultisigRegister.payload MultisigRegister.admitted MultisigRegister.members
    MultisigRegister.replayed MultisigRegister.reconcile Signatory.controller Members.reconcile
    Members.store Members.sync Native.read Native.derive
  simp only [mergeSort_eq]
  decide +kernel

/-- Register the derived identity, read its native TTL, then replay as its owner and read again. -/
def ownerReplayTtls : Prog MultisigRegister.State (Option UInt64 × Option UInt64) := do
  let storedTtl (w : World MultisigRegister.State) :=
    ((w.fam.whole.native.native derivedArgs.account).join).map (·.spec.ttl)
  MultisigRegister.exec noFee codec bob derivedArgs
  let before ← view
  let updated := {derivedArgs with spec := {derivedArgs.spec with ttl := 7200}}
  MultisigRegister.exec noFee codec derivedArgs.account updated
  let afterReplay ← view
  return (storedTtl before, storedTtl afterReplay)

/-- Both selections admit registration, and the owner's replay changes the stored successor TTL. -/
theorem registration_and_owner_replay_succeed :
    (MultisigRegister.exec noFee codec bob derivedArgs).succeeds registerWorld = true ∧
    (MultisigRegister.exec noFee codec bob derivedArgs).succeeds successorWorld = true ∧
    ((ownerReplayTtls.run successorWorld).toOption.map Prod.fst) = some (some 3600, some 7200) := by
  refine ⟨multisig_register_succeeds, derived_register_succeeds, ?_⟩
  unfold ownerReplayTtls MultisigRegister.exec MultisigRegister.anchored MultisigRegister.fresh
    MultisigRegister.create MultisigRegister.payload MultisigRegister.admitted MultisigRegister.members MultisigRegister.replayed MultisigRegister.reconcile
    Signatory.controller Members.reconcile Members.store Members.sync Native.read Native.derive
  simp only [mergeSort_eq]
  decide +kernel

witness "iroha.custom" / "Register" := registration_and_owner_replay_succeed

end Iroha.Isi.Witness.AccountRekey
