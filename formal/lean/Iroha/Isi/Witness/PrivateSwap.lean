import Iroha.Isi.Witness.PrivacySettlementBundle
import Iroha.Isi.PrivateSwap.Catalog

/-! Success witnesses of the five private-swap instructions on one run: an LP registers a swap pool
between note pools in two data spaces and moves its book once; the sponsor registers a priced
Prepare barrier of two legs with eight locks each. One Commit certificate is recorded, and the second
completes the settlement. A second branch releases the registered bundle after its expiry. Every
verifier accepts, and the note relation advances each pool by one epoch. -/

namespace Iroha.Isi.Witness.PrivateSwap
open Iroha.Isi.Privacy Iroha.Isi.PrivateSwap Iroha.Isi.Witness.Privacy
open Iroha.Isi.Privacy.Settlement (Route PoolKey)
open Iroha.Isi.Witness.PrivacySettlement
  (crypto poolOf bridgePrepared bridgeCommit bridgeMaterial bridgePlan)

def route1 : Route := ⟨1, 1, 3⟩
def route2 : Route := ⟨2, 2, 3⟩
def key1 : PoolKey := ⟨route1, 4⟩
def key2 : PoolKey := ⟨route2, 4⟩

def notes := PrivacySettlement.pools.fam

def rules : Rules where
  crypto := crypto
  poolIdentity _ := some 1
  updateIdentity _ := some 2
  prepareIdentity _ := some 3
  commitIdentity x := some (4 + x.evidence)
  releaseIdentity _ _ := some 6
  carrierBytes _ := some 1000000
  continuation _ := true
  registerValid _ := true
  poolId _ _ _ := some 42
  ladder _ := true
  configDigest _ := 77
  recordValid _ _ := true
  updateValid _ := true
  successorValid _ _ := true
  barrierVerified _ := true
  sponsorValid _ := true
  admits _ _ := true
  manifestAgrees _ _ := true
  statementOk _ _ := true
  authority _ i := some i
  quorumEquivalent a b := a == b
  registrationValid _ := true
  certShape _ := true
  commitOrdinal _ x := some x.evidence
  bodyDigest _ := some 5
  receiptValid _ := true
  receiptDigest _ := some 88
  releaseValid _ := true
  reference _ := 3

def start : Iroha.Isi.PrivateSwap.State :=
  ⟨notes, 1, some 0, some 99, some ⟨.registerPool, 1, 100, false⟩, fun _ _ => true, fun _ => none,
    fun _ => none, fun _ => none, [], fun _ => none, fun _ => false, fun _ => none, fun _ => none,
    fun _ => none, fun _ => none, []⟩

def world (s : Iroha.Isi.PrivateSwap.State) : World Iroha.Isi.PrivateSwap.State :=
  ⟨emptyLedger, govAuthz, s⟩

def run (p : Prog Iroha.Isi.PrivateSwap.State Unit) (w : World Iroha.Isi.PrivateSwap.State) :
    World Iroha.Isi.PrivateSwap.State :=
  match p.run w with
  | .ok (_, w') => w'
  | .error _ => w

/-- The next signed carrier, at the next entrypoint of the block. -/
def next (kind : Kind) (instruction index : Nat) (w : World Iroha.Isi.PrivateSwap.State) :
    World Iroha.Isi.PrivateSwap.State :=
  {w with fam := {w.fam with carrier := some ⟨kind, instruction, 100, false⟩, index := some index}}

def side (r : Route) : Side := ⟨r, 4, 7⟩
def config : Config := ⟨42, side route1, side route2, 0⟩
def initial : Head := ⟨0, 32, 500⟩
def pool : RegisterPool := ⟨config, 3, initial⟩

theorem registerPool_succeeds : (registerPool rules gov pool).succeeds (world start) = true := by
  decide +kernel
witness "iroha.private_swap.register_pool.v1" := registerPool_succeeds

def booked : Head := ⟨1, 32, 501⟩
def update : UpdatePool := ⟨42, 77, initial, some booked⟩

def registeredPool : World Iroha.Isi.PrivateSwap.State :=
  next .updatePool 2 1 (run (registerPool rules gov pool) (world start))

theorem updatePool_succeeds : (updatePool rules gov update).succeeds registeredPool = true := by
  decide +kernel
witness "iroha.private_swap.update_pool.v1" := updatePool_succeeds

def delta (r : Route) (base : Nat) : Delta :=
  let outputs := [base + 11, base + 12, base + 13]
  let ciphertext : List UInt8 := [73, 80, 78, 69] ++ List.replicate 220 1
  ⟨1, 56, r.space - 1, ⟨r, 4⟩, 7, (poolOf ⟨r, 4⟩).root, 1, [base + 1, base + 2], outputs,
    outputs.map fun v => ⟨v + 10, v + 20, v, ciphertext⟩, 3, 4, 5, 2, 1, none⟩

def barrier : Barrier :=
  ⟨56, 70, 1, gov, 6, 20, ⟨42, 77, booked⟩, some ⟨2, 31, 502⟩, [route1, route2],
    [delta route1 300, delta route2 400], 0⟩

def updated : World Iroha.Isi.PrivateSwap.State :=
  next .registerPrepare 3 2 (run (updatePool rules gov update) registeredPool)

theorem registerPrepare_succeeds : (registerPrepare rules gov barrier).succeeds updated = true := by
  decide +kernel
witness "iroha.private_swap.register_priced_prepare.v1" := registerPrepare_succeeds

def cert (ordinal : Nat) : Cert := ⟨56, 1, ordinal⟩

def prepared : World Iroha.Isi.PrivateSwap.State := run (registerPrepare rules gov barrier) updated

def oneRecorded : World Iroha.Isi.PrivateSwap.State :=
  next .recordCommit 5 4 (run (recordCommit rules gov (cert 0)) (next .recordCommit 4 3 prepared))

/-- The first certificate is recorded and the second completes the settlement. -/
theorem recordCommit_succeeds :
    (recordCommit rules gov (cert 0)).succeeds (next .recordCommit 4 3 prepared) = true ∧
      (recordCommit rules gov (cert 1)).succeeds oneRecorded = true := by
  decide +kernel
witness "iroha.private_swap.record_priced_commit.v1" := recordCommit_succeeds

/-- The registered bundle at height 25, past its expiry 20. -/
def expired : World Iroha.Isi.PrivateSwap.State :=
  let w := next .releaseExpired 6 0 prepared
  {w with fam := {w.fam with notes := {w.fam.notes with ctx := ⟨25, 24⟩}}}

theorem releaseExpired_succeeds : (releaseExpired rules gov 56 70).succeeds expired = true := by
  decide +kernel
witness "iroha.private_swap.release_expired.v1" := releaseExpired_succeeds

/-- The priced carrier cannot authorize an account batch, even if every verifier accepts. -/
theorem priced_refuses_account_plan :
    (registerPrepare rules gov
      {barrier with deltas := barrier.deltas.map fun d => {d with account := some 33}}).succeeds
        updated = false := by
  decide +kernel

/-- Removing the retained roots alone prevents priced registration. -/
theorem priced_requires_anchor :
    (registerPrepare rules gov barrier).succeeds
      {updated with fam := {updated.fam with notes := {notes with origins := fun _ => none}}} = false := by
  decide +kernel

/-- Read the shared note tables and the derived owner count after an ordinary instruction. -/
def readNotes (s : Iroha.Isi.PrivateSwap.State) (a : Settlement.CarrierState) :
    Iroha.Isi.PrivateSwap.State :=
  {s with
    notes := a.toState
    staged := a.staged
    nullifiers := a.nullifiers
    outputs := a.outputs
    recipients := a.recipients
    counts := fun id => match Settlement.ownedCount a.staged id with
      | 0 => none
      | n => some n
    terminals := fun id => (a.receipts id).isSome || (a.aborts id).isSome}

def together : World Iroha.Isi.PrivateSwap.State :=
  run (registerPrepare rules gov barrier)
    ⟨bridgePrepared.ledger, govAuthz, readNotes updated.fam bridgePrepared.fam⟩

/-- Two legs and two funding pins plus the ordinary barrier, then sixteen priced resource rows.
Only the swap book has an exclusive head lock. -/
theorem account_and_priced_register :
    together.fam.staged.length = 35 ∧ (together.fam.headLocks 42).isSome = true := by
  decide +kernel

def redeemed : World Settlement.CarrierState :=
  PrivacySettlement.run' (Settlement.finalize bridgeMaterial gov bridgeCommit (some bridgePlan))
    {bridgePrepared with fam := Settlement.withLocks bridgePrepared.fam together.fam.staged}

def afterAccount : World Iroha.Isi.PrivateSwap.State :=
  ⟨redeemed.ledger, govAuthz, readNotes together.fam redeemed.fam⟩

def settled : World Iroha.Isi.PrivateSwap.State :=
  let first := run (recordCommit rules gov (cert 0)) (next .recordCommit 4 4 afterAccount)
  run (recordCommit rules gov (cert 1)) (next .recordCommit 5 5 first)

/-- The account redemption advances both heads first. The original priced certificates still
complete, advancing both again and releasing the last locks. -/
theorem priced_appends_after_account :
    (redeemed.fam.pools key1).map (·.epoch) = some 2 ∧
    (settled.fam.notes.pools key1).map (·.epoch) = some 3 ∧
    (settled.fam.notes.pools key2).map (·.epoch) = some 3 ∧
    settled.fam.staged.length = 0 ∧ (settled.fam.headLocks 42).isNone = true := by
  decide +kernel

end Iroha.Isi.Witness.PrivateSwap
