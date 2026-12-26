import Iroha.Isi.Witness.AccountRekeyBase
import Iroha.Isi.Witness.AccountRekeySort
import Iroha.Isi.Witness.AccountRecoveryBase
import Iroha.Isi.Account.RecoveryFinalizeCatalog

/-! Success witnesses of the two instructions that replace an account's controller.

* `ReplaceAccountController`: alice, who controls a single key, holds 50 units of definition 10 and
  owns NFT 7, hands her account to a 2-of-2 multisig of bob and of carol, whose account is registered
  on the way. Balance, NFT, metadata and sequence move to the identity derived from the new policy.
* `FinalizeAccountRecovery`: the 1-of-1 multisig 1111 of alice holds the alias `alice@wonder.dsp`, 50
  units and one live proposal. Its guardian bob approved the pending request for account 9 and the
  timelock has passed. Finalization closes the proposal, moves balance, alias and lease to account 9
  and retires the multisig record, the posting and the memberships of the multisig role. -/

namespace Iroha.Isi.Witness.AccountRekey
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Rekey

/-! ### Controller replacement -/

def replaceState : Whole.State :=
  {base with
    assetKeys := [key alice]
    data := fun a => if a = alice then some ⟨[("k", "v")], []⟩ else none
    sequence := fun a => if a = alice then some 4 else none
    dir := {base.dir with accounts := (ledgerOf [] alice).account}
    owners := {base.owners with
      owner := fun k i => if k = .nft ∧ i = 7 then some alice else none
      bucket := fun k a => if k = .nft ∧ a = alice then [7] else []}}

def replaceWorld : World Whole.State := ⟨ledgerOf [] alice, noAuthz, replaceState⟩

/-- 2-of-2 policy of the keys of bob and carol. -/
def jointPolicy : Admission.Controller := .multisig 2 [(2, 1), (3, 1)]

theorem controller_replace_succeeds :
    (Whole.replace codec alice alice jointPolicy).succeeds replaceWorld = true := by
  unfold Whole.replace Whole.replaceController Whole.settleMembers Members.finish Members.next
    Members.toSpec Members.reconcile Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

def payeeWorld (m : Iroha.Isi.Registry.AccountRemoval.Monetary) : World Whole.State :=
  {replaceWorld with fam := {replaceState with retained := {replaceState.retained with monetary := m}}}

/-- The same replacement is refused while either parameter cut names alice as fee sink, sponsor
vault, stake escrow or slash sink. A claim-fee exemption does not refuse it. -/
theorem controller_replace_payees_refused :
    let m := replaceState.retained.monetary
    let ok := fun m => (Whole.replace codec alice alice jointPolicy).succeeds (payeeWorld m)
    ok {m with pending := {m.pending with fees := some ⟨alice, bob, []⟩}} = false ∧
    ok {m with predecessor := {m.predecessor with fees := some ⟨bob, alice, []⟩}} = false ∧
    ok {m with predecessor := {m.predecessor with staking := some ⟨alice, bob, ""⟩}} = false ∧
    ok {m with pending := {m.pending with legacyGenesis := some ⟨bob, alice, ""⟩}} = false ∧
    ok {m with pending := {m.pending with fees := some ⟨bob, bob, [alice]⟩}} = true := by
  unfold Whole.replace Whole.replaceController Whole.settleMembers Members.finish Members.next
    Members.toSpec Members.reconcile Members.store Members.sync
  simp only [mergeSort_eq]
  decide +kernel

witness "iroha.account.controller.replace" := controller_replace_succeeds

/-! ### Recovery -/

/-- 1-of-1 multisig of alice. -/
def lost : AccountId := idOf (specOf [alice] 1)

def aliasLabel : Alias.Label := ⟨"alice", some "wonder", ⟨5⟩⟩
def aliasName : Recovery.Name := ⟨"alice", some "wonder", ⟨5⟩⟩

def aliasLease : Leases.Lease :=
  ⟨Account.aliasTarget.selector, 77, lost, 1, [⟨.account, some lost.id, none, 0⟩], .active, 1000,
   2000, 3000, 0⟩

def aliasBindings : Alias.Bindings :=
  {blank.dir.bindings with
    directory := {Account.snsDirectory with
      rows := [((Alias.acct, 77), some {Account.aliasRecord with owner := lost})]}
    primaryLabel := fun a => if a = lost then some aliasLabel else none
    owner := fun l => if l = aliasLabel then some lost else none
    byOwner := fun a => if a = lost then [aliasLabel] else []
    history := fun l => if l = aliasLabel then some ⟨aliasLabel, lost, [], []⟩ else none
    byHistory := fun a => if a = lost then [aliasLabel] else []}

/-- The live proposal of the lost account; its stored bytes are `[9]`. -/
def liveProposal : Iroha.Isi.Registry.Multisig.Proposal :=
  ⟨0, lost, 1, 77, 99, none, [[1, 2]], 10, 3610, []⟩

def recoveryCodec : Recovery.Finalize.Codec :=
  ⟨{codec with multisig := {proposalCodec with
      decode := fun b => if b = [9] then some liveProposal else none}},
   fun a => .single a.id⟩

def lostState : Whole.State :=
  let s := msState (specOf [alice] 1)
  {s with
    historyKeys := ⟨[aliasLabel], [lost]⟩
    leases := ⟨[((Alias.acct, 77), some aliasLease)], [("dsp", ⟨5⟩)]⟩
    proposals := {s.proposals with height := 5, now := 20, live := [((lost.id, "77"), [9])]}
    dir := {s.dir with bindings := aliasBindings}}

def recoveryPolicy : Recovery.Policy := ⟨[⟨bob, 1⟩], 1, ⟨3600, by decide⟩⟩

/-- Executable from time 5; the directory clock is at 10. -/
def recoveryRequest : Recovery.Request :=
  ⟨aliasName, 1, lost, ⟨9⟩, fun a => a == bob, fun _ => false, [], bob, 5, .pending⟩

def recoveryWorld : World Recovery.Finalize.Full :=
  ⟨ledgerOf [lost] lost, msAuthz (specOf [alice] 1),
   ⟨lostState, fun n => if n = aliasName then some recoveryPolicy else none,
    fun n => if n = aliasName then some recoveryRequest else none⟩⟩

theorem recovery_finalize_succeeds :
    (Recovery.Finalize.exec recoveryCodec bob aliasName 1).succeeds recoveryWorld = true := by
  decide +kernel

witness "iroha.account.recovery.finalize" := recovery_finalize_succeeds

end Iroha.Isi.Witness.AccountRekey
