import Iroha.Isi.Witness.RegistryRetireBase
import Iroha.Isi.Registry.AccountCreationCatalog

/-! Success witness of `Register<Account>` with every optional extension: alice registers carol
with the primary label `carol@dsp` (data space 5, leased to carol; alice manages the aliases of
that data space), the universal account id 1000 and the opaque identifier 55, revealing carol's
single-key controller, which binds to her ID and uses an admitted algorithm. The manifest of
1000 grants data space 5, whose only lane is lane 4, so the registration also rebuilds the
membership and the cross-space policy of that data space. A single-key registration pays no
implicit-creation fee. The second theorem shows the rows and the controller record. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry Iroha.Isi.Account

def emptyCreation : AccountCreation.State := by fill_state

def carol : AccountId := ⟨3⟩
def dsp : DataSpaceId := ⟨5⟩
def carolLabel : Alias.Label := ⟨"carol", none, dsp⟩
def carolTarget : Alias.Target := ⟨"dsp", dsp, .account "carol" none⟩

/-- Carol's active lease. -/
def carolRecord : Alias.Record :=
  ⟨carolTarget.selector, 77, carol, 1, [], .active, 0, 0, 1000, 2000, 3000, none, [], none⟩

def carolSns : Alias.Directory :=
  ⟨10, [("dsp", dsp)], [((Alias.acct, 77), some carolRecord)], fun _ => 77, fun n => ⟨n⟩, some,
    fun _ => true⟩

def dspManifest : Rekey.Directory.Manifest := ⟨1000, dsp, 500, 500, 2, some 2, none, none⟩

def dspLane : Rekey.Directory.Lane := ⟨4, dsp, true, "lane", [], none, none, false, none⟩

def creationDirectory : Rekey.Directory.State :=
  {emptyCreation.dir with
    bindings := {emptyCreation.dir.bindings with directory := carolSns},
    accounts := fun a => a = alice,
    manifests := [(1000, [(dsp, dspManifest)])],
    routes := {emptyCreation.dir.routes with
      catalog := [dspLane], entries := [(4, dsp)], tolerance := fun d => if d = dsp then some 1 else none},
    time := 10000, slotLength := 1000}

/-- A single key `k` binds to the account `k`; every key uses algorithm 0. -/
def creationControllers : Rekey.Admission.Codec :=
  ⟨fun | .single k => ⟨k⟩ | .multisig .. => ⟨0⟩, fun _ => "", fun _ => some 0⟩

def creationState : AccountCreation.State :=
  {emptyCreation with
    ctx := ⟨5, 3, none⟩, beforePolicy := some [0], accountClass := fun _ => .singleKey (some 0),
    controllers := creationControllers,
    dir := creationDirectory, codec := ⟨fun _ => true⟩,
    maintenance := {emptyCreation.maintenance with wallets := fun _ => .ok none}}

def creationAuthz : Authz :=
  {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageAccountAlias", [0, 5]⟩] else []}

def creationWorld : World AccountCreation.State := ⟨aliceLedger, creationAuthz, creationState⟩

def carolPayload : AccountCreation.Payload :=
  ⟨⟨carol, [("note", "merchant")], some 1000, [55]⟩, some carolLabel, some (.single 3)⟩

/-- No fee program runs for a single-key registration. -/
def noFee : AccountCreation.Charge := fun _ _ _ => pure ()

theorem register_account_succeeds :
    (AccountCreation.exec noFee alice carolPayload).succeeds creationWorld = true := by
  decide +kernel

def accountRegistered (v : World AccountCreation.State) : Bool :=
  let b := v.fam.dir.bindings
  v.ledger.account carol && (v.fam.details carol).isSome && v.fam.opaqueUaid 55 == some 1000 &&
    b.owner carolLabel == some carol && b.primaryLabel carol == some carolLabel &&
    b.byOwner carol == [carolLabel] && (b.history carolLabel).any (·.active == carol) &&
    b.uaidSpaces 1000 == [(dsp, [carol])] && v.fam.dir.uaidAccounts 1000 == some carol &&
    (v.fam.dir.policies.lookup dsp).any (fun e => e.root == 500 && e.lane == 4) &&
    v.fam.records carol == some (.single 3)

theorem register_account_effect :
    (match (AccountCreation.exec noFee alice carolPayload).run creationWorld with
      | .ok ((), v) => accountRegistered v | .error _ => false) = true := by decide +kernel

/-- Run a direct registration and observe its refusal or the number of charged creations. -/
private def directMultisig (root : Option AccountCreation.ExecutionRoot)
    (members : List (Nat × UInt16))
    (policy : Alias.Check (Option Iroha.Isi.Asset.Admission.Policy) := .ok none)
    (genesis : Bool := false) : Err ⊕ Nat :=
  let ctl := Rekey.Admission.Controller.multisig 1 members
  let id := creationControllers.account ctl
  let i : AccountCreation.Payload := ⟨⟨id, [], none, []⟩, none, some ctl⟩
  let s := {creationState with
    accountClass := fun _ => .multisig, validPolicy := fun _ _ => true, recordBound := fun _ _ => true
    executionRoot := root, admission := policy, initialGenesis := genesis}
  let unpaid : AccountCreation.Charge := fun _ _ _ => .fail .arithmetic
  match (AccountCreation.exec unpaid alice i).run {creationWorld with fam := s} with
  | .error e => .inl e
  | .ok (_, v) => .inr v.fam.createdTx

/-- A weight of two still names one member. Only implicit receipt with fewer than two
members needs a root read. Genesis bypasses even the admission policy read. -/
theorem direct_multisig_admission :
    directMultisig (some .dataspace) [(1, 2)] = .inl .policy ∧
    directMultisig (some .dataspace) [(1, 1), (3, 1)] = .inr 1 ∧
    directMultisig (some .global) [(1, 2)] = .inr 1 ∧
    directMultisig (some .dataspace) [(1, 2)] (.ok (some {implicitReceive := false})) = .inr 1 ∧
    directMultisig none [(1, 2)] = .inl .invalidParameter ∧
    directMultisig none [(1, 1), (3, 1)] = .inr 1 ∧
    directMultisig none [(1, 2)] (.ok (some {implicitReceive := false})) = .inr 1 ∧
    directMultisig none [(1, 2)] (.error .policy) = .inl .policy ∧
    directMultisig none [(1, 2)] (.error .policy) true = .inr 0 := by
  decide +kernel

/-- The member check runs before an unpaid fee, which in turn precedes an exhausted quota. -/
theorem direct_multisig_refusal_order :
    let p : Iroha.Isi.Asset.Admission.Policy := {fee := some ⟨gold, 1, none⟩, txCap := 0}
    directMultisig (some .dataspace) [(1, 2)] (.ok (some p)) = .inl .policy ∧
    directMultisig (some .global) [(1, 2)] (.ok (some p)) = .inl .arithmetic := by
  decide +kernel

witness "iroha.register" / "Account" := register_account_succeeds

end Iroha.Isi.Witness.Registry
