import Iroha.Core.Witness
import Iroha.Isi.Amx.PrivateAnchor

/-! Success witnesses of the private data space registry: account 10 holds the active alias lease 7 of
data space 7 on parent root 3 and registers the private root, whose first certified block is then
anchored. Every committee certificate is accepted. -/

namespace Iroha.Isi.Witness.AmxPrivate
open Iroha Iroha.Isi.Amx.Private

def owner : AccountId := ⟨10⟩

def pctx : Ctx := ⟨3, 10, 100, fun _ => true, fun a => a⟩

def lease : Name := ⟨7, owner, 1, false, none, 1000, 1000, 1000, 7⟩

def pstate : State :=
  ⟨[], [lease], fun _ => none, fun _ => none, fun _ => none, [], [], [], 10, 5, true, true, []⟩

def pledger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun a => decide (a = owner)⟩
def pauthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def pworld : World State := ⟨pledger, pauthz, pstate⟩

/-- Parent 3, data space 7, child chain 20 whose genesis block 1 has hash 20 and result 5. -/
def registration : Registration := ⟨3, 7, 20, 9, ⟨1, 20, 5⟩, 1, 1⟩

def args : RegisterArgs := ⟨7, some registration, 1⟩

theorem register_succeeds : (register pctx owner args).succeeds pworld = true := by decide +kernel
witness "iroha.private_dataspace.register.v1" := register_succeeds

def registeredWorld : World State :=
  match (register pctx owner args).run pworld with
  | .ok (_, w) => w
  | .error _ => pworld

/-- The child's block 2 extends the genesis cursor. -/
def next : Anchor := ⟨3, 7, 20, ⟨2, 21, 6⟩, 20, 5, 1⟩

theorem anchor_succeeds : (anchor pctx (fun _ _ => true) owner 7 (some next)).succeeds registeredWorld
    = true := by decide +kernel
witness "iroha.private_dataspace.anchor.v1" := anchor_succeeds

end Iroha.Isi.Witness.AmxPrivate
