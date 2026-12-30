import Iroha.Isi.Witness.AccountSigning
import Iroha.Isi.Account.CodeFinalize
import Iroha.Isi.Account.CodeManifests

/-! Base world of the contract-code instructions: alice exists, controls public key 11 and may
manage contract code. The fixture advertises the ordinary ABI V1 hash and has no ZK trace.
The C10 service is selected without activating a named host. Services profile 1 has no receipt
service, and the paired host has its own metering schedule. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.Code

def art : Artifact := ⟨5, 7⟩
def codeBytes : Bytes := [1, 2, 3]

def codeRuntime : Runtime :=
  ⟨[1], ⟨0, 0, 1, [], [10, 11, 12, 13], [⟨codeWire, 10, 11⟩, ⟨triggerWire, 12, 13⟩], [], []⟩,
   [11, 13], fun _ => none,
   fun | .abiV1 => 3 | .lifecycle => 4 | .genericCarrier => 6 | .oracle => 7 | .axtPair => 8,
   fun | .abiV1 => 1 | .lifecycle => 2 | .genericCarrier => 3 | .oracle => 4 | .axtPair => 5,
   fun | .oracle => 7 | .axtPair => 6 | _ => 5,
   [(1, .services [])], ⟨9, 0, 20⟩⟩

def verified (p : Profile) : Verified :=
  ⟨0, false, 7, ⟨some 7, some (codeRuntime.abiHash p), 0⟩, false⟩

def codeVerify : Verifiers :=
  ⟨fun _ => some 1, fun p _ _ => some (verified p), fun _ _ _ => true⟩

def codeState : Iroha.Isi.Account.Code.State :=
  ⟨none, 2 ^ 64 - 1, false, 1000, 100, codeRuntime, codeVerify,
   fun a => if a = alice then [11] else [], fun _ => none, fun _ => none, fun _ => none,
   fun _ => none, [], fun _ => {}, fun _ _ _ => none⟩

def codeAuthz : Authz :=
  {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageSmartContractCode", []⟩] else []}

def codeWorld : World Iroha.Isi.Account.Code.State := ⟨ledger1, codeAuthz, codeState⟩

def manifest : Manifest := ⟨⟨some 7, some 1, 0⟩, some (11, 12)⟩

end Iroha.Isi.Witness.Account
