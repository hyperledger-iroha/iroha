import Iroha.Isi.Witness.AccountSigning
import Iroha.Isi.Account.CodeFinalize
import Iroha.Isi.Account.CodeManifests

/-! Base world of the contract-code instructions: alice exists, controls public key 11 and may
manage contract code; the artifact verifier accepts every byte string as hash 7 within 10 cycles
and the C10 host (id 3, version 1) is active. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account.Code

def art : Artifact := ⟨5, 7⟩
def codeBytes : Bytes := [1, 2, 3]

def verified (p : Profile) : Verified :=
  ⟨10, false, 7, ⟨some 7, some (if p = .c10 then 2 else 1), 0⟩, false⟩

def codeRuntime : Runtime :=
  ⟨[1], 1, [3], fun id => if id = 3 then some ⟨1, 2⟩ else none, fun _ => none, 5, 3,
   fun p => if p = .c10 then 2 else 1⟩

def codeVerify : Verifiers :=
  ⟨fun _ => none, fun p _ _ => some (verified p), fun _ _ _ => true⟩

def codeState : Iroha.Isi.Account.Code.State :=
  ⟨none, 2 ^ 64 - 1, 2 ^ 30, false, 1000, 100, codeRuntime, codeVerify,
   fun a => if a = alice then [11] else [], fun _ => none, fun _ => none, fun _ => none,
   fun _ => none, [], fun _ => {}, fun _ _ _ => none⟩

def codeAuthz : Authz :=
  {emptyAuthz with direct := fun a => if a = alice then [⟨"CanManageSmartContractCode", []⟩] else []}

def codeWorld : World Iroha.Isi.Account.Code.State := ⟨ledger1, codeAuthz, codeState⟩

def manifest : Manifest := ⟨⟨some 7, some 1, 0⟩, some (11, 12)⟩
def manifestC10 : Manifest := ⟨⟨some 7, some 2, 0⟩, some (11, 12)⟩

end Iroha.Isi.Witness.Account
