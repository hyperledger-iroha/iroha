import Iroha.Isi.Witness.AmxGlobal
import Iroha.Isi.Amx.GlobalHandoff

/-! Success witnesses of the private-participant AMX instructions: register the participant of data
space 1 under parent root 3, prepare a `Yes` vote that escrows 40 units, settle the committed
transaction, and follow the coordinator's epoch hand-over. The asset policy (`A := Unit`) admits
every movement and charges no fee. -/

namespace Iroha.Isi.Witness.Amx
open Iroha Iroha.Isi.Amx

def kernelOk : PKernel Unit where
  supported := fun _ _ _ => some true
  projected := fun _ l k => l.bal k
  delivery := fun _ _ _ => some true
  charges := fun _ _ _ => ([], ())
  fundingAllowed := fun _ _ _ => true
  apply := fun _ _ _ => ()
  transcript := fun _ _ _ => true
  collect := fun a _ => some a

def custody : AccountId := ⟨50⟩
def payee : AccountId := ⟨20⟩
def payerKey : AssetKey := ⟨operator, ⟨1⟩, .dataspace ⟨1⟩⟩

def leg : TransferLeg := ⟨payerKey, payee, none, 40⟩

def pctx : PCtx Unit where
  crypto := crypto
  kernel := kernelOk
  scope := some (3, 1)
  signedGenesis := true
  owned := true
  custody := custody
  decode := fun _ => some leg
  effects := fun l => l.amount
  approval := fun tx k => ⟨"AmxDebit", [tx, k.definition.id]⟩
  coordinator := fun _ _ => some { tracker1 with global := true }
  opening := fun _ _ _ => 0
  graphOk := fun _ => true

/-- Accounts 10 and 20 exist; the operator holds 100 units of definition 1 in data space 1. -/
def pledger : Ledger :=
  ⟨fun d => if d = ⟨1⟩ then some ⟨none⟩ else none,
   fun k => if k = payerKey then some 100 else none, fun _ => 100,
   fun a => decide (a = operator ∨ a = payee)⟩

/-- The operator holds the exact debit approval of transaction 3. -/
def pauthz : Authz := ⟨fun _ => [⟨"AmxDebit", [3, 1]⟩], fun _ => [], fun _ => none⟩

def pbase : World (PState Unit) :=
  ⟨pledger, pauthz, ⟨none, false, fun _ => none, none, fun _ => true, fun _ _ => true, [], ()⟩⟩

theorem registerParticipant_succeeds : (registerParticipant pctx 1 7).succeeds pbase = true := by
  decide +kernel
witness "iroha.sumeragi.amx.register_participant.v1" := registerParticipant_succeeds

def registered : World (PState Unit) := after (registerParticipant pctx 1 7) pbase

/-- The coordinator's certified `Begin` of the transaction, at height 10. -/
def beginBlock : Block := ⟨1, 1, 10, 100, none⟩

def prepareArgs : PrepareArgs := ⟨1, tx, ⟨.begun txBegun, beginBlock⟩⟩

theorem prepare_succeeds : (prepare pctx operator prepareArgs).succeeds registered = true := by
  decide +kernel
witness "iroha.sumeragi.amx.prepare.v1" := prepare_succeeds

def prepared : World (PState Unit) := after (prepare pctx operator prepareArgs) registered

/-- The coordinator's certified `Commit` at height 20. -/
def commitArgs : SettleArgs := ⟨1, ⟨.decision ⟨3, .commit⟩, ⟨2, 1, 20, 200, none⟩⟩⟩

theorem settle_succeeds : (settle pctx commitArgs).succeeds prepared = true := by decide +kernel
witness "iroha.sumeragi.amx.settle.v1" := settle_succeeds

theorem globalHandoff_succeeds : (globalHandoff pctx 1 boundary).succeeds registered = true := by
  decide +kernel
witness "iroha.sumeragi.amx.relay_global_handoff.v1" := globalHandoff_succeeds

end Iroha.Isi.Witness.Amx
