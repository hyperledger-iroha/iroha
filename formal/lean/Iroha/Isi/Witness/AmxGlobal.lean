import Iroha.Core.Witness
import Iroha.Isi.Amx.Participant

/-! Success witnesses of the global-root AMX instructions (register a data space, begin, expire, relay
a vote, relay a handoff), and the shared cryptographic stand-ins of the AMX witnesses: every
certificate, inclusion and epoch check accepts, and the transaction identity is its nonce. -/

namespace Iroha.Isi.Witness.Amx
open Iroha Iroha.Isi.Amx

/-- The program's successor world, or the start world when it refuses. -/
def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def crypto : Crypto where
  txId := fun t => t.nonce
  certified := fun _ _ _ _ => true
  included := fun _ _ => true
  epochValid := fun _ => true
  successor := fun _ _ => true

def epoch1 : Epoch := ⟨1, 1, 100, 7⟩
def epoch2 : Epoch := ⟨2, 101, 200, 8⟩
def tracker1 : Tracker := ⟨9, false, epoch1, none⟩

def noLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => false⟩
def noAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩
def operator : AccountId := ⟨10⟩
/-- The operator holds `CanSetParameters`. -/
def operatorAuthz : Authz :=
  ⟨fun a => if a = operator then [⟨"CanSetParameters", []⟩] else [], fun _ => [], fun _ => none⟩

def gctx : GCtx := ⟨crypto, false, 10, 1000, fun _ _ _ _ _ => 0⟩

def gbase : GState :=
  ⟨[], [], false, fun _ => none, none, fun _ => true, fun _ _ => true, 1000, []⟩

/-- Data spaces 1 and 2 are registered. -/
def twoSpaces : GState := { gbase with dataspaces := [(1, tracker1), (2, tracker1)] }

def tx : Transaction := ⟨[⟨1, [1]⟩, ⟨2, [2]⟩], 50, 5000, 3⟩
def txBegun : Begin := tx.begun crypto

theorem register_succeeds : (registerDataspace gctx operator 5 9 (some epoch1)).succeeds
    ⟨noLedger, operatorAuthz, gbase⟩ = true := by decide +kernel
witness "iroha.sumeragi.amx.register_dataspace.v1" := register_succeeds

theorem begin_succeeds : (begin gctx tx).succeeds ⟨noLedger, noAuthz, twoSpaces⟩ = true := by
  decide +kernel
witness "iroha.sumeragi.amx.begin.v1" := begin_succeeds

/-- A transaction that began at height 4, whose deadline 5 has passed at height 10. -/
def overdue : GState :=
  { twoSpaces with entries := [⟨⟨3, [1, 2], 5, 5000⟩, 4, 100, 1000, [], none⟩] }

theorem expire_succeeds : (expire gctx 3).succeeds ⟨noLedger, noAuthz, overdue⟩ = true := by
  decide +kernel
witness "iroha.sumeragi.amx.expire.v1" := expire_succeeds

/-- A live transaction of both data spaces, no vote yet. -/
def live : GState :=
  { twoSpaces with entries := [⟨txBegun, 4, 100, 1000, [], none⟩] }

def block1 : Block := ⟨1, 1, 50, 100, none⟩

/-- Data space 1 certifies a `Yes` vote with effects hash 77. -/
def voteProof : RecordProof := ⟨.prepared ⟨3, 1, some 77⟩, block1⟩

theorem relay_succeeds : (relay gctx voteProof).succeeds ⟨noLedger, noAuthz, live⟩ = true := by
  decide +kernel
witness "iroha.sumeragi.amx.relay_prepared.v1" := relay_succeeds

/-- The last block of epoch 1 certifies the hand-over to epoch 2. -/
def boundary : Block := ⟨2, 1, 100, 100, some epoch2⟩

theorem handoff_succeeds : (handoff gctx 1 boundary).succeeds ⟨noLedger, noAuthz, twoSpaces⟩ = true := by
  decide +kernel
witness "iroha.sumeragi.amx.relay_handoff.v1" := handoff_succeeds

end Iroha.Isi.Witness.Amx
