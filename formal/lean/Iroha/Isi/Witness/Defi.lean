import Iroha.Core.Witness
import Iroha.Isi.Finance.DefiIntents
import Iroha.Isi.Finance.DefiMarkets

/-! Success witnesses of the metadata-backed DeFi instructions.

Every definition has an unrestricted numeric spec, every account exists, and the DeFi lot table
holds lot 3. The JSON codec reports ten bytes for every document and the metadata table is empty,
except for one open intent of account 1 that the settlement witness fills. -/

namespace Iroha.Isi.Witness.Defi
open Iroha.Isi.Finance.Defi

def codec : Codec := ⟨fun _ => ⟨10, by decide⟩, fun _ => none⟩

def ledger : Ledger := ⟨fun _ => some ⟨none⟩, fun _ => none, fun _ => 0, fun _ => true⟩
def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def alice : AccountId := ⟨1⟩
def bob : AccountId := ⟨2⟩

def openIntent : SubmitIntent := ⟨"i1", ⟨0⟩, ⟨1⟩, 5, 3, 30, 100, 7⟩

def empty : World State := ⟨ledger, authz, ⟨fun _ _ => none, fun n => n == 3, none, codec⟩⟩

/-- The same world after alice submitted `openIntent`. -/
def withIntent : World State :=
  {empty with fam := {empty.fam with metadata := fun a k =>
    if a = alice ∧ k = (Key.intent "i1") then some (Doc.submitted alice openIntent) else none}}

theorem submit_succeeds : (SubmitIntent.exec alice openIntent).succeeds empty = true := by decide +kernel
witness "iroha.defi" / "SubmitIntent" := submit_succeeds

theorem settle_succeeds :
    (SettleIntent.exec bob ⟨alice, "i1", bob, 4, 50, "filled"⟩).succeeds withIntent = true := by
  decide +kernel
witness "iroha.defi" / "SettleIntent" := settle_succeeds

theorem vault_succeeds :
    (RegisterVault.exec alice ⟨"v1", ⟨0⟩, ⟨1⟩, "carry", true⟩).succeeds empty = true := by decide +kernel
witness "iroha.defi" / "RegisterVault" := vault_succeeds

theorem vaultRequest_succeeds :
    (VaultRequest.exec alice ⟨"v1", "r1", alice, 9, 12, "deposit"⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "VaultRequest" := vaultRequest_succeeds

theorem operator_succeeds :
    (RegisterOperator.exec alice ⟨alice, "relay", ⟨0⟩, 100⟩).succeeds empty = true := by decide +kernel
witness "iroha.defi" / "RegisterOperator" := operator_succeeds

theorem heartbeat_succeeds :
    (OperatorHeartbeat.exec alice ⟨alice, "relay", 5, 9000, 12⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "OperatorHeartbeat" := heartbeat_succeeds

theorem hook_succeeds :
    (ConfigureAmmHook.exec alice ⟨"p1", "h1", bob, "before_swap", 30, true⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "ConfigureAmmHook" := hook_succeeds

theorem hookExecution_succeeds :
    (HookExecution.exec alice ⟨"p1", "h1", "o1", 100, 98, 30, 5⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "HookExecution" := hookExecution_succeeds

theorem margin_succeeds :
    (RegisterMarginMarket.exec alice ⟨"m1", "perp", ⟨0⟩, 5000, 8000⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "RegisterMarginMarket" := margin_succeeds

theorem marginAccount_succeeds :
    (UpdateMarginAccount.exec alice ⟨alice, "m1", 100, -20, 9000, "healthy"⟩).succeeds empty = true := by
  decide +kernel
witness "iroha.defi" / "UpdateMarginAccount" := marginAccount_succeeds

theorem rwaMarket_succeeds :
    (RegisterRwaMarket.exec alice ⟨"r1", 3, ⟨0⟩, bob, ⟨1⟩⟩).succeeds empty = true := by decide +kernel
witness "iroha.defi" / "RegisterRwaMarket" := rwaMarket_succeeds

theorem nav_succeeds :
    (ReportRwaNav.exec alice ⟨"r1", 1000, 50, 7, "fresh"⟩).succeeds empty = true := by decide +kernel
witness "iroha.defi" / "ReportRwaNav" := nav_succeeds

end Iroha.Isi.Witness.Defi
