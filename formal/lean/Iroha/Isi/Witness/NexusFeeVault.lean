import Iroha.Core.Witness
import Iroha.Isi.Nexus.FeeCatalog

/-! Success witnesses of the fee sponsor vault instructions: funding, withdrawing and registering a
verified relay allocation. The movement kernel charges no maintenance, and the verifier accepts the
one envelope the decoder returns. -/

namespace Iroha.Isi.Witness.NexusFeeVault
open Iroha Iroha.Isi.Nexus Iroha.Isi.Nexus.Fee

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩
def carol : AccountId := ⟨3⟩
def usd : AssetDefId := ⟨4⟩

def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def aliceKey : AssetKey := ⟨alice, usd, .global⟩
def carolKey : AssetKey := ⟨carol, usd, .global⟩

/-- Alice holds 500 and the custody account carol holds 300 of the unrestricted asset 4. -/
def ledger : Ledger :=
  ⟨fun d => if d = usd then some ⟨none⟩ else none,
   fun k => if k = aliceKey then some 500 else if k = carolKey then some 300 else none,
   fun _ => 800, fun a => decide (a = alice ∨ a = bob ∨ a = carol)⟩

def K : Kernel := ⟨fun _ _ t _ _ _ => some ([], t)⟩

def pid : ProgramId := ⟨alice, 1⟩

def rev : Revision :=
  ⟨pid, 1, false, [⟨1, true, [.native 5 false true none]⟩], [⟨usd, 10, 100, 1000, 50, 0, 0⟩]⟩

def st : State :=
  { height := 100, genesis := false, dataspace := some ⟨4⟩, custody := some carol
    global := fun d => decide (d = usd), routeDefaults := [], wires := [5], contracts := fun _ => none
    axt := some [(⟨7⟩, 888)], programs := [], revisions := [((pid, 1), rev)], enrollments := []
    vaults := [], allocs := [], executed := fun _ => 0, settled := fun _ => 0, counters := []
    assetTables := 0 }

def mk (f : State) : World State := ⟨ledger, emptyAuthz, f⟩

def program (l : Lifecycle) : Program := ⟨pid, bob, l, some 1, none, none⟩

/-- The sponsor funds an active program with 200 of its own units. -/
theorem fund_succeeds : (Fund.exec K alice pid usd 200).succeeds
    (mk { st with programs := [(pid, program .active)] }) = true := by decide +kernel
witness "nexus::FundFeeSponsorProgram" := fund_succeeds

/-- The sponsor withdraws 100 of a 300 vault from a paused program to its payout account. -/
theorem withdraw_succeeds : (Withdraw.exec K alice pid usd 100).succeeds
    (mk { st with programs := [(pid, program .paused)], vaults := [((pid, usd), 300)] }) = true := by
  decide +kernel
witness "nexus::WithdrawFeeSponsorProgram" := withdraw_succeeds

def C : Fee.Crypto :=
  ⟨fun _ _ _ _ _ _ => 555, fun _ => 4242, fun r => r, fun p => p, 100,
   fun p => if p = 1 then some ⟨⟨7⟩, 888, false, none, some ⟨1, 7, true, 888, 4242, some usd⟩⟩ else none,
   fun _ _ => some ⟨90, 4242, 1, 2⟩⟩

/-- A lease of 500 over the 1000 vault, anchored at source height 90 and valid to height 200. -/
def msg : Msg := ⟨⟨pid, 1, usd, 500, ⟨7⟩, 90, 555, 200, 9⟩, 888, 1, 10, some 200⟩

theorem register_succeeds : (Register.exec C alice msg).succeeds
    (mk { st with programs := [(pid, program .active)], vaults := [((pid, usd), 1000)] }) = true := by
  decide +kernel
witness "nexus::RegisterVerifiedFeeSponsorVaultAllocation" := register_succeeds

end Iroha.Isi.Witness.NexusFeeVault
