import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.Privacy.Pgc

/-! Success witness of the PGC account bootstrap through an original signed invocation: sixteen
accounts with ascending keys, a one-slot action bound to the invocation, and an accepting verifier. -/

namespace Iroha.Isi.Witness.PrivacyPgc
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Pgc Iroha.Isi.Witness.Privacy

def group : RootGroup := ⟨.pgc, .pool 1, .pgc⟩

def accounts : List Account := (List.range 16).map fun i => ⟨i + 1, 100, 200⟩

def payload : Payload := ⟨group, 1, 99, 5, accounts⟩

def request : Request := ⟨payload, 0, 0⟩

def action : Action :=
  ⟨4, none, "iroha.privacy.bootstrap_pgc_accounts.v1", true, 7, [⟨0, 10, true, true⟩]⟩

def invocation : Invocation :=
  ⟨true, 4, gov, gov, some 1, 9, fun i => if i = 0 then some action else none, fun _ => some [1, 2, 3],
    [], [], []⟩

def state : State :=
  ⟨ctx, some 1, 1, fun _ => none, policy, budget, invocation, fun _ => none, fun _ => [], fun _ => [],
    fun _ => none⟩

def crypto : Crypto :=
  ⟨fun _ => some 100, fun _ => some 7, fun _ => true, fun _ _ _ _ => some 99, fun _ => true,
    fun _ => some 5, fun _ _ => some 6, fun _ => some 8, fun b _ _ _ _ => some ⟨b.supply, b.accounts.length, 8⟩,
    fun _ => some 3⟩

theorem bootstrap_succeeds : (exec crypto request).succeeds ⟨emptyLedger, govAuthz, state⟩ = true := by
  decide +kernel
witness "iroha.privacy.bootstrap_pgc_accounts.v1" / "OriginalSignedInvocation" := bootstrap_succeeds

end Iroha.Isi.Witness.PrivacyPgc
