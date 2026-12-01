import Iroha.Isi.Witness.PrivacySettlement
import Iroha.Isi.Privacy.SettlementPrepare
import Iroha.Isi.Privacy.SettlementFinalize

/-! Success witnesses of registering an atomic Prepare and of finalizing the bundle: two legs, in two
data spaces, each advance their pool by three outputs and spend two nullifiers. The pools are the
activated pools of `PrivacySettlement`; a roster of four validators signs with a three-member quorum, and
every verification accepts. -/

namespace Iroha.Isi.Witness.PrivacySettlement
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Settlement Iroha.Isi.Witness.Privacy

def run' (p : Prog CarrierState Unit) (w : World CarrierState) : World CarrierState :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

def key1 : PoolKey := ⟨⟨1, 1, 3⟩, 4⟩
def key2 : PoolKey := ⟨⟨2, 2, 3⟩, 4⟩

def bundleStart : State :=
  { start with
    lanes := fun l => if l = 1 then some ⟨1, 3, 1, none⟩ else if l = 2 then some ⟨2, 3, 1, none⟩ else none }

def gov1 : Governance := ⟨1, key1, 7, revision, []⟩
def gov2 : Governance := ⟨1, key2, 7, revision, []⟩

/-- Both pools activated with the initial commitments 10 and 20. -/
def pools : World State :=
  run (activate crypto gov gov2 [10, 20]) (run (activate crypto gov gov1 [10, 20]) (world bundleStart))

def poolOf (k : PoolKey) : Pool := ((pools.fam.pools k).getD default)

/-- The pool's frontier after appending the three outputs. -/
def grown (k : PoolKey) (outs : List Nat) : Frontier :=
  (outs.foldlM (appendLeaf crypto 5 k.id) (poolOf k).frontier).getD default

def ciphertext (n : UInt8) : List UInt8 := [73, 80, 78, 69] ++ List.replicate 220 n

def delta (k : PoolKey) (ordinal : Nat) (outs : List Nat) (recipients : List Nat) : Delta :=
  ⟨1, 55, ordinal, k, 7, (poolOf k).root, crypto.root (grown k outs), 1, 2, [101 + ordinal, 111 + ordinal],
    outs, (outs.zip recipients).map fun (o, r) => ⟨r, r + 1000, o, ciphertext 1⟩, 3, 4, 5, 2, 1⟩

def delta0 : Delta := delta key1 0 [201, 202, 203] [301, 302, 303]
def delta1 : Delta := delta key2 1 [211, 212, 213] [311, 312, 313]

def leg (k : PoolKey) (i : Nat) : Leg := ⟨i, k, 7, 2, 2, 17, 2⟩

def bundleManifest : Manifest :=
  ⟨1, 1, 55, 6, 20, gov, ⟨none, [], none⟩, 7, 2, 0, [leg key1 0, leg key2 1]⟩

def roster : Roster := ⟨0, [1, 2, 3, 4], List.replicate 4 (List.replicate 96 1)⟩
def catalog : Catalog := ⟨[roster], [0, 0]⟩

def body (i : Nat) (k : PoolKey) (commit : Bool) (prepared : Nat) : Body :=
  ⟨1, 55, 66, i, k.route, 17, 5, prepared, commit, 6, 20⟩

def prepareCert (i : Nat) (k : PoolKey) : Cert := ⟨i, body i k false 1, 7, List.replicate 96 1⟩

def barrier : Barrier :=
  ⟨1, bundleManifest, catalog, [delta0, delta1], [prepareCert 0 key1, prepareCert 1 key2], 70⟩

def bundleWire : Wire :=
  { wire with deltaHash := fun _ => some 17, authorityHash := fun _ _ => some 5, preparedHash := fun _ _ _ _ => some 70 }

def bundleMaterial : Material :=
  { material with toWire := bundleWire, prepareHash := fun _ => some 80 }

def bundleCarrier : CarrierState :=
  ⟨pools.fam, 1, none, policy, some ⟨70, 80, 100, 100, true, false⟩, [], fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun _ => none, fun _ => if true then roster.validators.zip roster.pops else [],
    fun peer => [(true, peer)], fun _ => some ⟨false, 1, none⟩, fun _ => none⟩

def bundleWorld : World CarrierState := ⟨emptyLedger, govAuthz, bundleCarrier⟩

theorem prepare_succeeds : (prepare bundleMaterial gov barrier).succeeds bundleWorld = true := by
  decide +kernel
witness "iroha.private_settlement.register_atomic_prepare.v1" := prepare_succeeds

/-! ## Finalize -/

def commitCert (i : Nat) (k : PoolKey) : Cert := ⟨i, body i k true 70, 7, List.replicate 96 1⟩

def commit : Commit := ⟨barrier, [commitCert 0 key1, commitCert 1 key2]⟩

def finalMaterial : Material :=
  { bundleMaterial with
    commitPayloadHash := fun _ => some 90, commitInstructionHash := fun _ => some 91,
    receiptHash := fun _ => some 92, receiptLength := fun _ => some 1000, referenceEncoding := fun _ => 5 }

/-- The prepared bundle (its locks staged) with a fresh carrier binding for the commit. -/
def prepared : World CarrierState :=
  let w := run' (prepare bundleMaterial gov barrier) bundleWorld
  { w with fam := { w.fam with binding := some ⟨90, 91, 100, 100, true, false⟩ } }

theorem finalize_succeeds : (finalize finalMaterial gov commit).succeeds prepared = true := by
  decide +kernel
witness "iroha.private_settlement.finalize_atomic_bundle.v1" := finalize_succeeds

end Iroha.Isi.Witness.PrivacySettlement
