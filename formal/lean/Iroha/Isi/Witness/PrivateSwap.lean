import Iroha.Isi.Witness.PrivacyBase
import Iroha.Isi.PrivateSwap.Catalog

/-! Success witnesses of the five private-swap instructions on one run: an LP registers a swap pool
between note pools in two data spaces and moves its book once; the sponsor registers a priced
Prepare barrier of two legs with nine locks each; one Commit certificate is recorded, and the second
completes the settlement. A second branch releases the registered bundle after its expiry. Every
verifier accepts, and the note relation advances each pool by one epoch. -/

namespace Iroha.Isi.Witness.PrivateSwap
open Iroha.Isi.Privacy Iroha.Isi.Privacy.Settlement Iroha.Isi.PrivateSwap Iroha.Isi.Witness.Privacy

def crypto : Crypto :=
  ⟨fun _ => true, true, some 5, fun _ _ v => some (v + 100), 2, fun l a b => a + b + l + 3⟩

def route1 : Route := ⟨1, 1, 3⟩
def route2 : Route := ⟨2, 2, 3⟩
def key1 : PoolKey := ⟨route1, 4⟩
def key2 : PoolKey := ⟨route2, 4⟩

def revision : Revision := ⟨2, 1, 1, 5, none, 9⟩

def notes : Iroha.Isi.Privacy.Settlement.State :=
  ⟨ctx, fun _ => none,
    fun l => if l = 1 then some ⟨1, 3, 1, none⟩ else if l = 2 then some ⟨2, 3, 1, none⟩ else none,
    fun k => if k = key1 ∨ k = key2 then some ⟨1, k, 7, revision, []⟩ else none,
    fun k => if k = key1 ∨ k = key2 then some ⟨1, k, 9, 1, 50, ⟨1, some 1, []⟩⟩ else none,
    fun _ => none, [], []⟩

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
  apply p _ _ _ _ _ := some {p with epoch := p.epoch + 1, root := p.root + 1}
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
  ⟨r, 4, 1, 50, [base + 1, base + 2], [base + 11, base + 12, base + 13],
    [⟨base + 21, 0⟩, ⟨base + 22, 0⟩, ⟨base + 23, 0⟩], 0⟩

def barrier : Barrier :=
  ⟨55, 70, 1, gov, 6, 20, ⟨42, 77, booked⟩, some ⟨2, 31, 502⟩, [route1, route2],
    [delta route1 100, delta route2 200], 0⟩

def updated : World Iroha.Isi.PrivateSwap.State :=
  next .registerPrepare 3 2 (run (updatePool rules gov update) registeredPool)

theorem registerPrepare_succeeds : (registerPrepare rules gov barrier).succeeds updated = true := by
  decide +kernel
witness "iroha.private_swap.register_priced_prepare.v1" := registerPrepare_succeeds

def cert (ordinal : Nat) : Cert := ⟨55, 1, ordinal⟩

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

theorem releaseExpired_succeeds : (releaseExpired rules gov 55 70).succeeds expired = true := by
  decide +kernel
witness "iroha.private_swap.release_expired.v1" := releaseExpired_succeeds

end Iroha.Isi.Witness.PrivateSwap
