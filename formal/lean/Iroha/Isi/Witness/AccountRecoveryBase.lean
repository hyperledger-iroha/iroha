import Iroha.Isi.Witness.AccountSigning
import Iroha.Isi.Account.RecoveryFinalizeExec

/-! Base world of the account-recovery witnesses. Alice's primary alias `alice@wonder.dsp`
(data space 5, named `dsp`) is an active SNS record owned by her and bound to her account with a
one-entry rekey-only history; bob is her recovery guardian (weight 1, quorum 1, delay 3600). -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account Iroha.Isi.Account.Alias Iroha.Isi.Account.Recovery

def bob : AccountId := ⟨2⟩
def aliceName : Recovery.Name := ⟨"alice", some "wonder", ⟨5⟩⟩

def aliasTarget : Alias.Target := ⟨"dsp", ⟨5⟩, .account "alice" (some "wonder")⟩

def aliasRecord : Alias.Record :=
  ⟨aliasTarget.selector, 77, alice, 1, [], .active, 0, 0, 1000, 2000, 3000, none, [], none⟩

def snsDirectory : Alias.Directory :=
  ⟨10, [("dsp", ⟨5⟩)], [((Alias.acct, 77), some aliasRecord)],
   fun s => if s.suffix = Alias.acct then 77 else 88, fun n => ⟨n⟩, fun s => some s, fun _ => true⟩

def guardianPolicy : Recovery.Policy := ⟨[⟨bob, 1⟩], 1, ⟨3600, by decide⟩⟩

def recoveryState : Recovery.State :=
  ⟨snsDirectory, false, fun a => if a = alice then some aliceName else none,
   fun n => if n = aliceName then some alice else none,
   fun n => if n = aliceName then some ⟨aliceName, alice, [], []⟩ else none,
   fun _ => none, fun _ => none⟩

def recoveryWorld : World Recovery.State := ⟨ledger1, emptyAuthz, recoveryState⟩

end Iroha.Isi.Witness.Account
