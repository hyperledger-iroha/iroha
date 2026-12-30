import Iroha.Isi.Witness.PrivacySettlement
import Iroha.Isi.Privacy.SettlementPrepare
import Iroha.Isi.Privacy.SettlementFinalize
import Iroha.Isi.Privacy.SettlementReachable

/-! Success witnesses of registering an atomic Prepare and of finalizing the bundle: two legs, in two
data spaces, each anchored at its pool's activation root, append three outputs to their pool and
spend two nullifiers. The pools are the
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

/-- An `IPH1` note of the exact hybrid length. -/
def ciphertext (n : UInt8) : List UInt8 := [73, 80, 72, 49] ++ List.replicate 1308 n

/-- A leg anchored at its pool's activation root (epoch 1); finalization appends its outputs. -/
def delta (k : PoolKey) (ordinal : Nat) (outs : List Nat) (recipients : List Nat) : Delta :=
  ⟨1, 55, ordinal, k, 7, (poolOf k).root, 1, [101 + ordinal, 111 + ordinal],
    outs, (outs.zip recipients).map fun (o, r) => ⟨r, r + 1000, o, ciphertext 1⟩, 3, 4, 5, 2, 1, none⟩

def delta0 : Delta := delta key1 0 [201, 202, 203] [301, 302, 303]
def delta1 : Delta := delta key2 1 [211, 212, 213] [311, 312, 313]

def leg (k : PoolKey) (i : Nat) : Leg := ⟨i, k, 7, 2, 2, 17, 2⟩

def bundleManifest : Manifest :=
  ⟨1, 1, 55, 6, 20, gov, none, ⟨none, [], none⟩, 7, 2, 0, [leg key1 0, leg key2 1]⟩

def roster : Roster := ⟨0, [1, 2, 3, 4], List.replicate 4 (List.replicate 96 1)⟩
def catalog : Catalog := ⟨[roster], [0, 0]⟩

def body (i : Nat) (k : PoolKey) (commit : Bool) (prepared : Nat) : Body :=
  ⟨1, 55, 66, i, k.route, 17, 5, prepared, commit, 6, 20⟩

def prepareCert (i : Nat) (k : PoolKey) : Cert := ⟨i, body i k false 1, 7, .bls (List.replicate 96 1)⟩

def barrier : Barrier :=
  ⟨1, bundleManifest, catalog, [delta0, delta1], [prepareCert 0 key1, prepareCert 1 key2], 70⟩

def bundleWire : Wire :=
  { wire with deltaHash := fun _ => some 17, authorityHash := fun _ _ => some 5, preparedHash := fun _ _ _ _ => some 70 }

def bundleMaterial : Material :=
  { material with toWire := bundleWire, prepareHash := fun _ _ => some 80 }

def bundleCarrier : CarrierState :=
  ⟨pools.fam, 1, none, policy, some ⟨70, 80, 100, 100, true, false⟩, [], fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, fun _ => none, fun _ => if true then roster.validators.zip roster.pops else [],
    fun peer => [(true, peer)], fun _ => some ⟨false, 1, none⟩, fun _ p => p.isNone, fun _ => (0, []), fun _ => none, 0⟩

def bundleWorld : World CarrierState := ⟨emptyLedger, govAuthz, bundleCarrier⟩

theorem prepare_succeeds : (prepare bundleMaterial gov barrier none).succeeds bundleWorld = true := by
  decide +kernel
witness "iroha.private_settlement.register_atomic_prepare.v1" := prepare_succeeds

/-! ## Finalize -/

def commitCert (i : Nat) (k : PoolKey) : Cert := ⟨i, body i k true 70, 7, .bls (List.replicate 96 1)⟩

def commit : Commit := ⟨barrier, [commitCert 0 key1, commitCert 1 key2]⟩

def finalMaterial : Material :=
  { bundleMaterial with
    commitPayloadHash := fun _ => some 90, commitInstructionHash := fun _ _ => some 91,
    receiptHash := fun _ => some 92, receiptLength := fun _ => some 1000, referenceEncoding := fun _ => 5 }

/-- The prepared bundle (its locks staged) with a fresh carrier binding for the commit. -/
def prepared : World CarrierState :=
  let w := run' (prepare bundleMaterial gov barrier none) bundleWorld
  { w with fam := { w.fam with binding := some ⟨90, 91, 100, 100, true, false⟩ } }

theorem finalize_succeeds : (finalize finalMaterial gov commit none).succeeds prepared = true := by
  decide +kernel
witness "iroha.private_settlement.finalize_atomic_bundle.v1" := finalize_succeeds

/-! ## ML-DSA-65 committees

The same bundle on a committee of ML-DSA-65 validators. The roster carries no proofs of possession
although the lane record does, and every certificate holds the three signers' own signatures. A
certificate in the other suite is refused. -/

def mldsaRoster : Roster := ⟨0, [1, 2, 3, 4], []⟩

def mldsaQuorum : Quorum := .mldsa (List.replicate 3 (List.replicate 3309 1))

def mldsaMaterial : Material :=
  { finalMaterial with toWire := { bundleWire with keySuite := fun _ => some .mldsa } }

def mldsaBarrier : Barrier :=
  { barrier with
    catalog := ⟨[mldsaRoster], [0, 0]⟩
    prepares := barrier.prepares.map ({ · with signature := mldsaQuorum }) }

def mldsaCommit : Commit :=
  ⟨mldsaBarrier, commit.commits.map ({ · with signature := mldsaQuorum })⟩

theorem mldsa_prepare_succeeds :
    (prepare mldsaMaterial gov mldsaBarrier none).succeeds bundleWorld = true := by
  decide +kernel

def mldsaPrepared : World CarrierState :=
  let w := run' (prepare mldsaMaterial gov mldsaBarrier none) bundleWorld
  { w with fam := { w.fam with binding := some ⟨90, 91, 100, 100, true, false⟩ } }

theorem mldsa_finalize_succeeds :
    (finalize mldsaMaterial gov mldsaCommit none).succeeds mldsaPrepared = true := by
  decide +kernel

/-- Aggregate certificates do not stand for an ML-DSA-65 committee, nor do its signatures for a
BLS-normal one. -/
theorem other_suite_prepare_refused :
    (prepare mldsaMaterial gov { mldsaBarrier with prepares := barrier.prepares } none).succeeds
      bundleWorld = false ∧
    (prepare bundleMaterial gov { barrier with prepares := mldsaBarrier.prepares } none).succeeds
      bundleWorld = false := by
  decide +kernel

/-- An ML-DSA-65 roster that carries proofs of possession, and a BLS-normal one without them, are
refused. -/
theorem misshapen_pops_refused :
    (prepare mldsaMaterial gov { mldsaBarrier with catalog := catalog } none).succeeds
      bundleWorld = false ∧
    (prepare bundleMaterial gov { barrier with catalog := ⟨[mldsaRoster], [0, 0]⟩ } none).succeeds
      bundleWorld = false := by
  decide +kernel

/-! ## The account path

A bridge bundle with one debit and one credit per leg, the shape Rust's authorization requires
(a plan must have exactly as many debits and credits as the bundle has legs). Payer 61 pays 700
of asset 41 to payer 62, who pays 800 of asset 42 back. Both funding locks are live, unexpired and
bound to the plan's evidence, and their custody accounts hold exactly the locked amounts. These
theorems show that the account path of Register and Finalize can succeed, that Register pins both
locks, that a generic escrow mutation then refuses them, and that Finalize and the expiry sweep
release them. -/

def bridgeUsd : AssetDefId := ⟨41⟩
def bridgeJpy : AssetDefId := ⟨42⟩
def bridgePayerA : AccountId := ⟨61⟩
def bridgePayerB : AccountId := ⟨62⟩

def bridgePlan : AccountPlan :=
  ⟨1, [⟨1, ⟨bridgePayerA, bridgeUsd, .global⟩, 700⟩, ⟨2, ⟨bridgePayerB, bridgeJpy, .global⟩, 800⟩],
    [⟨3, ⟨bridgePayerB, bridgeUsd, .global⟩, 700⟩, ⟨4, ⟨bridgePayerA, bridgeJpy, .global⟩, 800⟩]⟩

/-- The plan digest is 33; a debit's lock id is its ticket; custody of lock `id` is account
`id + 500`. -/
def bridgeMaterial : Material :=
  { finalMaterial with
    planDigest := fun _ _ => some 33, lockId := fun _ ticket => ticket,
    lockEvidence := fun _ digest => digest + 1000, custodyAccount := fun _ id _ => ⟨id + 500⟩ }

def bridgeBarrier : Barrier :=
  { barrier with deltas := [{ delta0 with account := some 33 }, { delta1 with account := some 33 }] }

def bridgeCommit : Commit := ⟨bridgeBarrier, [commitCert 0 key1, commitCert 1 key2]⟩

def fundingLock (payer : AccountId) (asset : AssetDefId) (id amount : Nat) : AccountLock :=
  ⟨payer, asset, ⟨id + 500⟩, amount, amount, some payer, some payer, some 10000, [1033], true⟩

def bridgeLedger : Ledger :=
  ⟨fun d => if d = bridgeUsd ∨ d = bridgeJpy then some ⟨none⟩ else none,
    fun k => if k = ⟨⟨501⟩, bridgeUsd, .global⟩ then some 700
      else if k = ⟨⟨502⟩, bridgeJpy, .global⟩ then some 800 else none,
    fun d => if d = bridgeUsd then 700 else if d = bridgeJpy then 800 else 0,
    fun a => a == bridgePayerA || a == bridgePayerB⟩

def bridgeWorld : World CarrierState :=
  ⟨bridgeLedger, govAuthz,
    { bundleCarrier with
      escrows := fun id => if id = 1 then some (fundingLock bridgePayerA bridgeUsd 1 700)
        else if id = 2 then some (fundingLock bridgePayerB bridgeJpy 2 800) else none }⟩

theorem prepare_account_succeeds :
    (prepare bridgeMaterial gov bridgeBarrier (some bridgePlan)).succeeds bridgeWorld = true := by
  decide +kernel

/-- The registered bridge bundle with a fresh carrier binding for the commit. -/
def bridgePrepared : World CarrierState :=
  let w := run' (prepare bridgeMaterial gov bridgeBarrier (some bridgePlan)) bridgeWorld
  { w with fam := { w.fam with binding := some ⟨90, 91, 100, 100, true, false⟩ } }

theorem finalize_account_succeeds :
    (finalize bridgeMaterial gov bridgeCommit (some bridgePlan)).succeeds bridgePrepared = true := by
  decide +kernel

/-- The successful Finalize credits exactly the plan and empties both custody balances. -/
theorem finalize_account_pays_the_plan :
    (match (finalize bridgeMaterial gov bridgeCommit (some bridgePlan)).run bridgePrepared with
      | .ok (_, w) =>
        w.ledger.amount ⟨bridgePayerB, bridgeUsd, .global⟩ == 700 &&
          w.ledger.amount ⟨bridgePayerA, bridgeJpy, .global⟩ == 800 &&
          w.ledger.amount ⟨⟨501⟩, bridgeUsd, .global⟩ == 0 &&
          w.ledger.amount ⟨⟨502⟩, bridgeJpy, .global⟩ == 0
      | .error _ => false) = true := by
  decide +kernel

/-- Register pins both funding locks. -/
theorem prepare_account_pins_locks :
    (pinned bridgePrepared.fam.staged 1 && pinned bridgePrepared.fam.staged 2) = true := by
  decide +kernel

/-- While pinned, a generic escrow mutation of a funding lock (here the payer's cancel) is refused. -/
theorem escrow_step_refuses_pinned_lock :
    (escrowStep 1 none ⟨⟨501⟩, bridgeUsd, .global⟩ ⟨bridgePayerA, bridgeUsd, .global⟩ 700).succeeds
      bridgePrepared = false := by
  decide +kernel

/-- Finalize releases both pins with the bundle's other rows. -/
theorem finalize_account_releases_pins :
    (match (finalize bridgeMaterial gov bridgeCommit (some bridgePlan)).run bridgePrepared with
      | .ok (_, w) => !pinned w.fam.staged 1 && !pinned w.fam.staged 2
      | .error _ => false) = true := by
  decide +kernel

/-- The registered bundle one block after its manifest expired. -/
def bridgeExpired : World CarrierState :=
  { bridgePrepared with
    fam := { bridgePrepared.fam with
      ctx := { bridgePrepared.fam.ctx with height := bridgeBarrier.manifest.expiry + 1 } } }

/-- The block-start sweep releases both pins of the expired bundle, after which the payer's
escrow mutation is admitted again. -/
theorem sweep_releases_account_pins :
    (match (sweep bridgeMaterial).run bridgeExpired with
      | .ok (_, w) => !pinned w.fam.staged 1 && !pinned w.fam.staged 2 &&
          (escrowStep 1 none ⟨⟨501⟩, bridgeUsd, .global⟩ ⟨bridgePayerA, bridgeUsd, .global⟩ 700).succeeds w
      | .error _ => false) = true := by
  decide +kernel

end Iroha.Isi.Witness.PrivacySettlement
