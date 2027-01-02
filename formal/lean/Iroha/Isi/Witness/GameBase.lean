import Iroha.Core.Witness
import Iroha.Isi.Game.ClaimPayout

/-! Base world of the game-session success witnesses: a two-player paid game (stake 100 of asset 1,
winner takes the pool) between accounts 11 and 12, played under the concrete adapter profile 0.
Every hash is a fixed number, every signature verifies and the asset kernel admits every movement;
these are the opaque parts of the model. -/

namespace Iroha.Isi.Witness.Game
open Iroha Iroha.Isi.Game

/-- The program's successor world, or the start world when it refuses. -/
def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

/-- A list of guards that all hold. -/
theorem passed_of_all {gs : Guards} (h : gs.all (·.1) = true) : Passed gs := by
  intro g hg
  exact List.all_eq_true.1 h g hg

def host : AccountId := ⟨10⟩
def alice : AccountId := ⟨11⟩
def bob : AccountId := ⟨12⟩
def usd : AssetDefId := ⟨1⟩
def keyA : Key := ⟨1, .ed25519⟩
def keyB : Key := ⟨2, .ed25519⟩
def sig : Sig := ⟨64, 0⟩

def crypto : Crypto where
  manifestHash _ _ := 9
  rosterHash _ _ _ := 5
  disputeRoot _ _ _ _ _ _ := 6
  emptyHash := 0
  initialTranscript _ := 11
  checkpointHash _ _ := 12
  stockProfile := 1
  stockWallet a := a == alice || a == bob || a == host
  inputAccount k := ⟨100 + k.id⟩
  stockCheckpointHash _ _ _ _ _ := 22
  initialStockState _ _ := none
  acceptStockCheckpoint _ _ _ := none
  advanceStockState _ := none
  stockEnvelopeBytes p := 384 + p.payload.length
  stockFromState _ := none
  stockFromReplay _ := none
  frontierHash _ _ _ _ _ _ := 13
  challengeHash _ _ _ _ := 14
  inputHash _ _ _ _ _ _ := 15
  commitment _ _ _ _ _ _ _ := 16
  invitationHash _ _ _ _ _ := 0
  outcomeHash _ _ := 17
  statementHash _ _ := 18
  receiptHash _ _ _ := 19
  proofHash _ := 20
  verify _ _ _ := true
  custody _ i _ := ⟨1000 + i⟩
  nftCustody _ i _ n := ⟨2000 + i + n.name⟩
  metadataHash x := x
  sizes := ⟨fun _ => true, fun _ => true, fun _ => true, fun _ => true, fun _ => true⟩
  compiled _ := some ⟨0, true⟩
  validManifest _ := true
  requirements _ _ := some []
  validInput _ _ := true
  initialRoot _ _ _ := some 21
  verifyHistory _ _ _ _ := true
  verifyExecution _ := true

def kernel : Kernel Unit := ⟨fun _ _ _ => ([], ()), fun _ _ _ _ => true, fun _ _ _ => (), fun _ _ _ => true⟩
/-- An asset family that defers every settlement (the claims then stay open). -/
def deferring : Kernel Unit :=
  ⟨fun _ _ _ => ([], ()), fun p _ _ _ => p != .settlement, fun _ _ _ => (), fun _ _ _ => true⟩

def ctx : Ctx Unit := ⟨10, 0, 0, crypto, kernel, host, ⟨none, .dormant⟩⟩
def at_ (h : Nat) : Ctx Unit := { ctx with height := h }

def manifest : Manifest := ⟨1, 0, 0, [], 2, 2, 1, 2, 1, 1, .anyone, .equalWinnersOrRefund⟩
def openArgs : OpenArgs := ⟨3, manifest, usd, 100, 20⟩

/-- Accounts of the players, the host and the nft owner exist; both players hold 1000 units. -/
def ledger : Ledger :=
  ⟨fun d => if d = usd then some ⟨none⟩ else none,
   fun k => if k = ⟨alice, usd, .global⟩ ∨ k = ⟨bob, usd, .global⟩ then some 1000 else none,
   fun _ => 2000, fun a => decide (a = host ∨ a = alice ∨ a = bob)⟩

def authz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def fam0 : State Unit where
  sessions _ := none
  custodyOf _ := none
  accountRefs _ := 0
  assetRefs _ := 0
  profiles _ := none
  verifications _ := none
  nft := ⟨fun n => if n = ⟨5, 5⟩ then some ⟨alice, 7⟩ else none, fun _ _ => false, fun _ => none,
    fun _ => none, fun _ => 0, fun _ => 0⟩
  globalScoped _ := true
  poolReserve _ := some false
  asset := ()

def w0 : World (State Unit) := ⟨ledger, authz, fam0⟩

/-- The world `openSession` produces from `w0` (see `open_succeeds`). -/
def opened : World (State Unit) :=
  ⟨withCustody w0.ledger (openCustody ctx openArgs), w0.authz,
    stored (withProfile ctx w0.fam 0) (sealed ctx (newSession ctx ((openScale w0.fam w0.ledger openArgs).getD 0) openArgs))⟩

def joinArgs (k : Key) : JoinArgs := ⟨3, 9, usd, 100, k, [0], none, []⟩

end Iroha.Isi.Witness.Game
