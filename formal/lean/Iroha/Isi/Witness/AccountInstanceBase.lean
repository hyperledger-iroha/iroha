import Iroha.Isi.Witness.AccountCodeBase
import Iroha.Isi.Witness.RegistryTriggerRegister
import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Account.CodeActivate

/-! Base world of the contract instance witnesses. Artifact hashes 6 and 7 of data space 5 are
registered with manifests; the one-byte code `[h]` verifies as hash `h`. The instance at address
100 (subject account 7, owned by alice, revision 1) runs hash 6 and has the by-call trigger 3 of
that manifest registered; the manifest of hash 7 declares the by-call trigger 4 and a `hajimari`
and a `kaizen` entrypoint. The trigger tables are those of the trigger registration witness. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Registry Iroha.Isi.Account Iroha.Isi.Account.Activation

def instSubject : AccountId := ⟨7⟩
def instNext : AccountId := ⟨8⟩

def instLedger : Ledger := {ledger1 with account := fun a => a = alice || a = instSubject}

def running : Contract.Lifecycle :=
  ⟨1, .direct alice, .account alice, none, false, some 6, some 6, 1, none⟩

def instBinding : Contract.State :=
  ⟨fun a => if a = 100 then some ⟨instSubject, running⟩ else none,
   fun a => if a = 100 then some 6 else none, fun a => if a = 100 then instSubject else instNext⟩

def instContent (hash : Nat) : Code.Content := ⟨some hash, some 1, 0⟩

def verifyByte (b : Code.Bytes) : Option Code.Verified :=
  match b with
  | [h] => some ⟨0, false, h.toNat, instContent h.toNat, false⟩
  | _ => none

def instArtifacts : Code.State :=
  {codeState with
    verify := {codeVerify with artifact := fun _ _ b => verifyByte b},
    code := fun k => if k = ⟨5, 6⟩ then some [6] else if k = ⟨5, 7⟩ then some [7] else none,
    manifests := fun k =>
      if k.space = 5 ∧ (k.hash = 6 ∨ k.hash = 7) then some ⟨instContent k.hash, some (11, 12)⟩ else none,
    instances := [(some 5, 6)]}

def instDescriptor (id : Nat) : Instance.Descriptor :=
  ⟨id, "main", none, none, {}, none, some .byCall, 0, none⟩

/-- The registered row of trigger 3. -/
def oldTriggerRow : TriggerRegistration.Row :=
  ⟨instSubject, none, none, none, .byCall, 0, {}, .single ⟨100, "main", 6, none⟩, none⟩

def instTriggers : TriggerRegistration.State :=
  {Registry.regState with
    instances := instBinding.instances,
    ids := fun id => if id = 3 then some .byCall else none,
    rows := fun k => if k = .byCall then ({} : Std.TreeMap Nat TriggerRegistration.Row).insert 3 oldTriggerRow else {},
    active := fun k id => k = .byCall ∧ id = 3, generation := 1,
    generations := fun id => if id = 3 then some 1 else none}

def instCore : Instance.State :=
  ⟨instBinding, instArtifacts, instTriggers, fun _ => none,
   fun a => if a = 100 ∨ a = 200 then some 5 else none,
   fun c => if c.codeHash = some 6 then [instDescriptor 3] else if c.codeHash = some 7 then [instDescriptor 4] else []⟩

/-- Alice's permission over trigger 3 is revoked together with the trigger. -/
def runTrigger3 : Perm := ⟨"CanExecuteTrigger", [3]⟩

def instAuthz : Authz :=
  {emptyAuthz with direct := fun a =>
    if a = alice then [⟨"CanManageAccountAlias", [0, 5]⟩, runTrigger3] else []}

def instInterface : Interface :=
  ⟨[("main", .kotoage), ("setup", .hajimari), ("upgrade", .kaizen)], [⟨"total", 1, false⟩]⟩

/-- The SNS directory only knows data space 5 (`dsp`); `String.trimAscii` does not reduce in the
kernel, so the opaque canonical-label function is a constant. -/
def instSns : Alias.Directory :=
  ⟨10, [("dsp", ⟨5⟩)], [], fun _ => 88, fun n => ⟨n⟩, fun _ => some "dsp", fun _ => true⟩

def vault : ContractAlias.Name := ⟨"vault", none, "dsp"⟩

def instAliases : ContractAlias.State :=
  ⟨instSns, fun a => (instCore.addressSpace a).map DataSpaceId.mk, instBinding.instances,
   fun n => if n = vault then some 100 else none,
   fun a => if a = 100 then some ⟨vault, none, none, 5⟩ else none,
   fun _ => true, fun _ => true, fun _ _ => true, fun _ => .ok, false⟩

def instContext : Context :=
  ⟨instCore, instAliases, fun a => if a = instSubject then some 100 else none, fun _ => none, 0, 1,
   fun _ _ _ _ _ => 60, fun _ => instInterface⟩

/-- Retired code can be replaced, but missing code gives no exemption and an
unregistered replacement is refused even when its predecessor was retired. -/
theorem retired_predecessor_requires_complete_stamp_and_registered_replacement :
    let stamp := retiredStamps.headD (0, [])
    let prior : Code.Bytes := [0x49, 0x56, 0x4d, 0] ++ List.replicate (stamp.1 - 37) 0 ++ (1 :: stamp.2)
    let ctx := fun (b : Code.Bytes) =>
      let a := {instArtifacts with
        code := fun k => if k = ⟨5, 6⟩ then some b else instArtifacts.code k}
      {instContext with core := {instCore with artifacts := a}}
    let s := ctx prior
    (upgrade s 100 6 7).isOk = true ∧ (upgrade s 100 8 7).isOk = false ∧
      (upgrade s 100 6 8).isOk = false ∧
      (upgrade (ctx (prior.take (stamp.1 - 1))) 100 6 7).isOk = false := by
  decide +kernel

def instCodecs : Codecs :=
  ⟨fun _ => none, fun _ => none, fun _ _ => none, id, some, fun _ => "addr", fun _ => "hash",
   fun _ => "trigger", fun n _ => n, fun _ _ => some [("main", .kotoage)]⟩

def instEnv : Environment := ⟨instCodecs, some none⟩

end Iroha.Isi.Witness.Account
