import Iroha.Core.Witness
import Iroha.Isi.Governance.SccpToken

/-! A permissionless registration with exactly ten XOR left for the registry charge. -/
namespace Iroha.Isi.Witness.SccpToken
open Iroha.Isi.Governance.Sccp.Token

def signerId : AccountId := ⟨3⟩
def ctx : Context :=
  ⟨true, 14, ⟨1⟩, ⟨2⟩, ⟨5⟩, ⟨4⟩, true, fun _ => true, true⟩

def sample (balance : Nat) (scale : Nat := 9) : World State where
  ledger := {
    spec := fun _ => some ⟨some scale⟩
    bal := fun k => if k = key ctx signerId then some balance else none
    supply := fun d => if d = ctx.xorAsset then balance else 0
    account := fun a => a == signerId || a == ctx.sink }
  authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
  fam := ⟨true, fun _ => true, fun _ => none, none⟩

/-- A signer without permissions can pay for the missing KUSD entry. -/
theorem registered : (exec ctx signerId ctx.kusd).succeeds (sample fee) = true := by
  decide +kernel
witness "iroha.sccp.register_token.v1" := registered

/-- A user-defined token may register independently of the fixed KUSD decimals. -/
example : (exec ctx signerId ⟨17⟩).succeeds (sample fee 2) = true := by decide +kernel

example : (exec ctx signerId ctx.kusd).succeeds (sample fee 8) = false := by decide +kernel
example : (exec ctx signerId ctx.kusd).succeeds (sample (fee - 10 ^ 19)) = false := by
  decide +kernel
example : (exec {ctx with sink := signerId} signerId ctx.kusd).succeeds (sample fee) = false := by
  decide +kernel
example : (exec {ctx with selected := false} signerId ctx.kusd).succeeds (sample fee) = false := by
  decide +kernel

end Iroha.Isi.Witness.SccpToken
