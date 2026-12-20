import Iroha.Isi.Privacy.WalletRecords
import Iroha.Isi.Privacy.WorldProofHistory
import Iroha.Isi.Asset.NumericState

/-! Runtime selection, byte quotas, and authenticated installation originals shared by the
three Spartan instructions. Wire names and definition identities are represented by their
equality classes. Published descriptors are finite association lists. The manifest signature,
canonical decoding, original-program authentication and finality verification are cryptographic
boundaries. Local cache slots and local storage availability are execution context. -/

namespace Iroha.Isi.Privacy.Spartan
open Wallet

inductive Wire | install | activate | unload | wallet | other (id : Nat)
  deriving DecidableEq, Inhabited

structure Descriptor where
  interface : Option Wire
  dependencies : List Nat
  deriving Inhabited

/-- A compiled Spartan addition introduces three interfaces and rebinds the wallet ledger. -/
structure Composition where
  install : Nat
  activate : Nat
  unload : Nat
  wallet : Nat

structure Selection where
  bindings : List (Wire × Nat × Nat)
  active : List Nat
  storage : List Nat
  disabled : List Nat
  kernel : Nat
  commitment : Nat
  services : Nat
  definitions : List (Nat × Descriptor)
  /-- The release catalog's added and rebound interfaces for each compiled Spartan implementation. -/
  composition : Nat → Option Composition
  spartanModule : Nat → Bool
  spartanStorage : Option Nat

def owner (s : Selection) (w : Wire) := (s.bindings.lookup w).map Prod.snd

def selects (s : Selection) (w : Wire) : Bool := Id.run do
  let some id := owner s .wallet | return false
  let some composition := s.composition id | return false
  let required : List (Wire × Nat) :=
    [(.install, composition.install), (.activate, composition.activate),
     (.unload, composition.unload), (.wallet, composition.wallet)]
  return s.spartanModule id && owner s w == some id &&
    required.all (fun (wire, interface) => s.bindings.contains (wire, interface, id)) &&
    s.spartanStorage.any s.storage.contains

def executes (s : Selection) (id : Nat) : Bool :=
  ([s.kernel,s.commitment,s.services].contains id || s.active.contains id || s.storage.contains id) &&
  !s.disabled.contains id

/-- Every simple path through the finite published graph is bounded by its row count.
A repeated node has already passed its checks on this path. -/
def accessible (s : Selection) (seen : List Nat) (id : Nat) : Nat → Bool
  | 0 => seen.contains id
  | fuel+1 => seen.contains id || (executes s id && (s.definitions.lookup id).any (fun d =>
    let next := d.dependencies ++ (((d.interface.bind (owner s)).toList))
    next.all (fun dep => accessible s (id::seen) dep fuel)))

def canAdmitWithCompletion (s : Selection) (wire : Wire) : Bool :=
  (s.bindings.lookup wire).any fun (i,m) =>
    executes s i && executes s m && (s.disabled.isEmpty ||
      [s.kernel,s.commitment,s.services,i,m].all (fun d => accessible s [] d (s.definitions.length+1)))

def redemption (s : Selection) : Bool := canAdmitWithCompletion s .unload

structure Install where
  scheme : Nat
  asset : Nat
  pin : Nat
  manifest : List UInt8
  signature : Nat
  programs : List UInt8
  deriving DecidableEq, Inhabited

structure Request where
  scheme : Nat
  asset : Nat
  pin : Nat
  claim : List UInt8
  deriving Inhabited

structure Activation where
  wallet : Nat
  account : Nat
  package : Nat
  deriving Inhabited

structure Payout where
  nullifier : Nat
  source : Nat
  amount : Nat
  tx : Nat
  deriving DecidableEq, Inhabited

structure Unload where
  nullifier : Nat
  source : Nat
  amount : Nat
  account : AccountId
  charge : Option (AccountId × Nat)
  deriving Inhabited

structure Crypto extends Wallet.Hashes where
  frameLength : Install → Option Nat
  manifestDigest : List UInt8 → Nat
  programDigest : List UInt8 → Nat
  /-- Signature and canonical producer program manifest, returning the signed network and chain. -/
  manifestIdentity : Install → Wallet.Scheme → Option (Nat × Nat)
  genesisHash : Nat → Nat
  genesisNetwork : Nat → Nat
  /-- Verifies the signed genesis roster, its proofs of possession and commit verifier. -/
  finality : Nat → Nat → Bool
  /-- Cold import of the signed originals returns their manifest digest and relation identity. -/
  importPrograms : Install → Wallet.Scheme → Nat → Option (Nat × Nat)
  accountDigest : AccountId → Option Nat
  activationProof : Install → Wallet.Scheme → Request → Option Activation
  unloadProof : Install → Wallet.Scheme → Request → Option Unload
  payoutFrame : Nat → Payout → Option (List UInt8)
  movementBinding : Nat → Nat → Nat → List UInt8 → Option (List UInt8)
  movementHash : Nat → Nat → Option UInt64 → List UInt8 → AccountId →
    List (AssetKey × AssetKey × Nat) → Option Nat

structure Slot where
  key : Nat × Nat × Nat
  /-- Whether this slot contains previously authenticated parameters. -/
  warm : Bool
  idle : Bool

structure State extends Wallet.State where
  selected : Selection
  chain : Nat
  blockHash0 : Option Nat
  genesisBody : Option Nat
  cache : List Slot
  /-- Availability of cache index/slot mutexes and local original storage. -/
  cacheAvailable : Bool
  originalPack : Nat → Bool
  programs : Nat → Option Install
  quota : WorldProofs.Quota
  payouts : Nat × Nat → Wallet.Cell Payout
  numeric : Iroha.Isi.Asset.Numeric.State
  headerHash : Nat
  entrypoint : Option UInt64

def project (w : World State) : World Wallet.State := ⟨w.ledger,w.authz,w.fam.toState⟩

def originalChecks (c : Crypto) (i : Install) : List (Bool × Err) :=
  [(!i.manifest.isEmpty && decide (i.manifest.length ≤ 16384) && !i.programs.isEmpty &&
    decide (i.programs.length ≤ 10*1024*1024) && i.scheme != 0 && i.asset != 0 && i.pin != 0,.malformed),
   ((c.frameLength i).any (· ≤ 10*1024*1024),.malformed), (c.manifestDigest i.manifest == i.pin,.verification)]

def mountChecks (c : Crypto) (s : State) (r : Registration) (i : Install) : List (Bool × Err) :=
  let slot := s.cache.find? (fun x => x.key == (i.pin,c.programDigest i.programs,i.signature))
  [(Wallet.validRegistration c.toHashes i.scheme i.asset r,.policy), (!s.originalPack i.scheme,.alreadyExists)] ++
  originalChecks c i ++
  [(c.manifestIdentity i r.scheme == some (s.network,s.chain),.verification),
   (s.blockHash0.any (fun h => c.genesisNetwork h == s.network),.policy),
   (s.cacheAvailable && (slot.isSome || decide (s.cache.length < 2) || s.cache.any Slot.idle),.notFound)] ++
  if slot.any Slot.warm then [] else
    [(s.genesisBody.isSome,.notFound), (s.genesisBody.any (fun b => c.genesisNetwork (c.genesisHash b) == s.network),.policy),
     (s.genesisBody.any (fun b => c.finality b s.chain),.verification),
     (s.genesisBody.any (fun b => c.importPrograms i r.scheme b == some (i.pin,r.scheme.relation)),.verification)]

def quotaChecks (q : WorldProofs.Quota) (n : Nat) : List (Bool × Err) :=
  let within := fun (limit x : Nat) => limit == 0 || decide (x ≤ limit)
  [(within q.maxProofSize n,.policy), (decide (q.ops + 1 ≤ u32Max),.arithmetic),
   (decide (q.calls+2 ≤ u32Max),.arithmetic), (within q.maxTxCalls (q.calls+2),.policy),
   (decide (q.blockCalls+q.calls+2 ≤ u32Max),.arithmetic), (within q.maxBlockCalls (q.blockCalls+q.calls+2),.policy),
   (decide (q.blockOps+q.ops+1 ≤ u32Max),.arithmetic), (within q.maxBlockOps (q.blockOps+q.ops+1),.policy),
   (decide (n ≤ u64Max ∧ q.bytes+n ≤ u64Max ∧ q.blockBytes+q.bytes+n ≤ u64Max),.arithmetic),
   (within q.maxBlockBytes (q.blockBytes+q.bytes+n),.policy)]

def charge (q : WorldProofs.Quota) (n : Nat) : WorldProofs.Quota :=
  {q with calls := q.calls+2, ops := q.ops+1, bytes := q.bytes+n}

def sources (c : Crypto) (w : World State) (q : Request) :=
  (Wallet.registration c.toHashes (project w) q.scheme q.asset, w.fam.programs q.scheme)

def entryChecks (c : Crypto) (w : World State) (q : Request) (wallet : Option Nat) : WorldChecks.Checks :=
  let (r,i) := sources c w q
  let activate := wallet.isSome
  [(wallet.all (· != 0) && !q.claim.isEmpty &&
    decide (q.claim.length ≤ if activate then 32768 else 16384),Err.verification),
   (selects w.fam.selected (if activate then .activate else .unload) &&
    (!activate || redemption w.fam.selected),.policy),
   (w.fam.tx.isSome,.policy), (r.isSome,.notFound)] ++
  quotaChecks w.fam.quota q.claim.length ++ [(i.isSome,Err.notFound)] ++
  match r,i with
  | some r,some i => [(i.asset == q.asset && i.pin == q.pin,Err.policy)] ++ mountChecks c w.fam r i
  | _,_ => []

def result (verify : Install → Wallet.Scheme → Request → Option α)
    (c : Crypto) (w : World State) (q : Request) : Option α := do
  let (r,i) := sources c w q
  let reg ← r
  let installed ← i
  verify installed reg.scheme q

end Iroha.Isi.Privacy.Spartan
