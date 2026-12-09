import Iroha.Core.Witness
import Iroha.Isi.Game.PartClose

/-! Success witnesses of the game-partition instructions. Two roots take part: the source root
(instance 100) and the destination root (instance 200); each installs world 1 under kernel 5 and
registers the other as its peer, and the source root seeds unit `uid` for account 11 (hp 5, work 3).
The plain transfer (export, import) runs with the reserved-transfer service off; the reserved
transfer (request, reserve, export, import, acknowledge, and the two cancellations) with it on. Every
worlds is the model's own successor of the previous instruction. -/

namespace Iroha.Isi.Witness.GamePartition
open Iroha Iroha.Isi.Game Iroha.Isi.Game.Partition

def after {σ : Type} (p : Prog σ Unit) (w : World σ) : World σ :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def host : AccountId := ⟨10⟩
def alice : AccountId := ⟨11⟩

def peerOf' (s : Nat) : Option Peer := if s = 100 ∨ s = 200 then some ⟨s, true, 0, false⟩ else none

def srcCtx : Ctx :=
  ⟨10, false, true, 100, 5, fun w i n => w * 1000000 + i * 1000 + n, fun _ _ _ => true, peerOf'⟩
def dstCtx : Ctx := { srcCtx with inst := 200 }

def uid : Nat := srcCtx.unitId 1 100 1
/-- The seeded unit. -/
def unit0 : GameUnit := ⟨uid, 100, alice, 5, 0, 0, 3⟩

def ledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun a => decide (a = host ∨ a = alice)⟩
def authz : Authz := ⟨fun a => if a = host then [⟨"CanSetParameters", []⟩] else [], fun _ => [], fun _ => none⟩

def empty : State := ⟨fun _ => none, [], [], false, fun _ => none, fun _ _ => false, []⟩
def serviceOn (f : State) : State := { f with captured := true, captureFor := fun _ => some 1, captureLive := fun _ _ => true }

def evidence (h : Nat) : Evidence := ⟨1, true, h⟩

/-! ## Installation, peers, seeding, advancing -/

theorem install_succeeds : (install srcCtx host 1 5).succeeds ⟨ledger, authz, empty⟩ = true := by
  decide +kernel
witness "iroha.game_partition.install.v1" := install_succeeds

def s1 : World State := after (install srcCtx host 1 5) ⟨ledger, authz, empty⟩

theorem registerPeer_succeeds : (registerPeer srcCtx host ⟨1, 200, 2, true, true⟩).succeeds s1 = true := by
  decide +kernel
witness "iroha.game_partition.register_peer.v1" := registerPeer_succeeds

def s2 : World State := after (registerPeer srcCtx host ⟨1, 200, 2, true, true⟩) s1

theorem seed_succeeds : (seed srcCtx host ⟨1, 1, alice, 5, 0, 3⟩).succeeds s2 = true := by decide +kernel
witness "iroha.game_partition.seed.v1" := seed_succeeds

def s3 : World State := after (seed srcCtx host ⟨1, 1, alice, 5, 0, 3⟩) s2

theorem advance_succeeds : (advance srcCtx alice 1 uid).succeeds s3 = true := by decide +kernel
witness "iroha.game_partition.advance.v1" := advance_succeeds

/-! ## Plain transfer -/

theorem export_succeeds : (exportUnit srcCtx alice ⟨1, uid, 200⟩).succeeds s3 = true := by decide +kernel
witness "iroha.game_partition.export.v1" := export_succeeds

/-- The record that source root 100 wrote for the departing unit at height 10. -/
def exported0 : Export := ⟨1, 100, 200, 5, { unit0 with seq := 1 }, 10⟩

def d1 : World State := after (install dstCtx host 1 5) ⟨ledger, authz, empty⟩
def d2 : World State := after (registerPeer dstCtx host ⟨1, 100, 2, true, true⟩) d1

theorem import_succeeds : (importUnit dstCtx ⟨exported0, evidence 10⟩).succeeds d2 = true := by
  decide +kernel
witness "iroha.game_partition.import.v1" := import_succeeds

/-! ## Reserved transfer -/

def c3 : World State := { s3 with fam := serviceOn s3.fam }
def c2 : World State := { d2 with fam := serviceOn d2.fam }

theorem request_succeeds : (request srcCtx alice ⟨1, uid, 200, 7⟩).succeeds c3 = true := by decide +kernel
witness "iroha.game_partition.request_export.v1" := request_succeeds

def requested : World State := after (request srcCtx alice ⟨1, uid, 200, 7⟩) c3

/-- The source's intent: unit departing with sequence 1 to root 200, nonce 7, at height 10. -/
def intent0 : Intent := ⟨1, 100, 200, 5, { unit0 with seq := 1 }, 7, 10⟩

theorem reserve_succeeds : (reserve dstCtx ⟨intent0, evidence 10⟩).succeeds c2 = true := by decide +kernel
witness "iroha.game_partition.reserve_import.v1" := reserve_succeeds

def reservedAt : World State := after (reserve dstCtx ⟨intent0, evidence 10⟩) c2

def reservation0 : Reservation := ⟨intent0, 10⟩

theorem exportReserved_succeeds : (exportReserved srcCtx ⟨reservation0, evidence 10⟩).succeeds requested = true := by
  decide +kernel
witness "iroha.game_partition.export_reserved.v1" := exportReserved_succeeds

def exportedAt : World State := after (exportReserved srcCtx ⟨reservation0, evidence 10⟩) requested

def digest0 : Exported := ⟨reservation0, exported0⟩

theorem importReserved_succeeds : (importReserved dstCtx ⟨digest0, evidence 10⟩).succeeds reservedAt = true := by
  decide +kernel
witness "iroha.game_partition.import_reserved.v1" := importReserved_succeeds

theorem acknowledge_succeeds :
    (acknowledge srcCtx ⟨⟨intent0.id, digest0, 10⟩, evidence 10⟩).succeeds exportedAt = true := by
  decide +kernel
witness "iroha.game_partition.acknowledge_import.v1" := acknowledge_succeeds

theorem cancelRequest_succeeds : (cancelRequest srcCtx alice intent0.id).succeeds requested = true := by
  decide +kernel
witness "iroha.game_partition.cancel_export_request.v1" := cancelRequest_succeeds

theorem cancelReservation_succeeds :
    (cancelReservation dstCtx ⟨⟨intent0, 10⟩, evidence 10⟩).succeeds reservedAt = true := by
  decide +kernel
witness "iroha.game_partition.cancel_import_reservation.v1" := cancelReservation_succeeds

end Iroha.Isi.Witness.GamePartition
